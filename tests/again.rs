#![cfg(unix)]
//! A shift or a loop that ended without being told to is named at once and started
//! again, and neither ends with the program that started it. Real processes, whose
//! agents have nothing to do.
mod support;

use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const SPOOL: &str = env!("CARGO_BIN_EXE_spool");

struct Factory(tempfile::TempDir);

impl Factory {
    fn new() -> Self {
        let f = Self(tempfile::tempdir().unwrap());
        let group = json!({"billing":"local","slots":1,"limit":100});
        let worker =
            |group: &str| json!({"group":group,"units":1,"context_bytes":8192,"command":["true"]});
        let pool = json!({"version":1,"default":"a","groups":{"a":group,"b":group},
            "resources":{"a":worker("a"),"b":worker("b")},
            "actions":{"a":{"writer":"a"},"b":{"writer":"b"}}});
        fs::write(f.root().join("pool.json"), pool.to_string()).unwrap();
        let app = f.root().join("app");
        fs::create_dir(&app).unwrap();
        fs::write(app.join("sum.py"), "total = 1\n").unwrap();
        fs::write(app.join("test.py"), "import sum\n").unwrap();
        let checks = json!({"version":1,"groups":[{"id":"all","run":["true"],"needs":["*.py"]}]});
        fs::write(app.join("checks.json"), checks.to_string()).unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["add", "."],
            &["commit", "-qm", "Start"],
        ] {
            let mut git = Command::new("git");
            git.args(["-c", "user.name=Op", "-c", "user.email=op@localhost"]);
            git.args(["-c", "commit.gpgsign=false"]).current_dir(&app);
            assert!(git.args(args).status().unwrap().success());
        }
        let program = json!({"version":1,"repo":"app","budget":9,
            "areas":[{"id":"sum","files":["sum.py"],"tests":["test.py"],"test":["true"]}]});
        fs::write(f.root().join("improve.json"), program.to_string()).unwrap();
        // It looks and asks for nothing.
        assert!(f.cli(&["improve", "pause"]).status.success());
        f
    }

    fn root(&self) -> &Path {
        self.0.path()
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut spool = Command::new(SPOOL);
        spool.arg("--pool").arg(self.root().join("pool.json"));
        spool.args(args).current_dir(self.root());
        spool.env("HOME", self.root());
        spool
    }

    fn cli(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn json(&self, args: &[&str]) -> Value {
        let out = self.cli(args);
        let error = String::from_utf8_lossy(&out.stderr);
        serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{error}"))
    }

    /// The first line of everything that says how it is.
    fn says(&self) -> String {
        let still = self.json(&["queue", "status"])["still"][0].clone();
        still["says"].as_str().unwrap_or("").to_owned()
    }

    fn working(&self) -> bool {
        self.json(&["queue", "status"])["consumer_active"] == true
    }

    fn improving(&self) -> bool {
        self.json(&["improve", "status"])["running"] == true
    }

    /// The processes of this factory with these words.
    fn processes(&self, words: &str) -> Vec<String> {
        let all = Command::new("ps").args(["-Awwo", "pid=,args="]).output();
        let all = String::from_utf8(all.unwrap().stdout).unwrap();
        let own = format!("{}/pool.json {words}", self.root().display());
        let own = all.lines().filter(|line| line.contains(&own));
        own.map(|line| line.trim().to_owned()).collect()
    }

    /// As a computer without memory does it, or whoever wants room.
    fn kill(&self, words: &str) {
        for line in self.processes(words) {
            let pid = line.split(' ').next().unwrap();
            // One that ended meanwhile cannot be killed, and that is as good.
            Command::new("kill").args(["-9", pid]).output().unwrap();
        }
    }
}

impl Drop for Factory {
    fn drop(&mut self) {
        self.cli(&["queue", "stop"]);
        self.kill("");
    }
}

fn soon(what: &str, done: impl Fn() -> bool) {
    let began = Instant::now();
    while !done() {
        assert!(began.elapsed() < Duration::from_secs(40), "{what}");
        thread::sleep(Duration::from_millis(50));
    }
}

const SHIFT: [&str; 7] = [
    "queue",
    "work",
    "--jobs",
    "3",
    "--for-seconds",
    "3000",
    "--background",
];
const LOOP: [&str; 7] = [
    "improve",
    "run",
    "improve.json",
    "--interval-seconds",
    "1",
    "--for-seconds",
    "3000",
];

#[test]
fn a_shift_outlives_its_starter_and_a_killed_one_is_named_and_started_again() {
    let f = Factory::new();
    // The app that starts it, which then ends with all in its group.
    let mut app = Command::new("sh");
    app.args(["-c", "\"$@\"; sleep 60", "app"]);
    let shift = f.command(&SHIFT);
    app.arg(shift.get_program()).args(shift.get_args());
    app.current_dir(f.root()).env("HOME", f.root());
    std::os::unix::process::CommandExt::process_group(&mut app, 0);
    let mut app = app
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    soon("the shift works", || f.working());
    let group = format!("-{}", app.id());
    assert!(
        Command::new("kill")
            .args(["-9", "--", &group])
            .status()
            .unwrap()
            .success()
    );
    app.wait().unwrap();
    assert!(f.working());
    assert_eq!(f.says(), "");

    f.kill("queue work");
    soon("the shift is gone", || !f.working());
    assert_eq!(
        f.says(),
        "The shift ended 1 minute ago: nobody told it to, and it left no word. Nothing runs \
         that could start it again. spool queue again does."
    );

    // The loop comes, and nobody has to do anything.
    let mut watch = f
        .command(&LOOP)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    soon("it starts again", || f.working());
    assert_eq!(f.says(), "");
    assert_eq!(f.json(&["status"])["again"], 1);
    let shift = &f.processes("queue work")[0];
    assert!(shift.contains("--jobs 3"), "{shift}");
    let left = shift.rsplit(' ').next().unwrap().parse::<u64>().unwrap();
    assert!((2900..=3000).contains(&left), "{shift}");

    // Somebody ends both, and that is an end.
    assert!(f.cli(&["queue", "stop"]).status.success());
    assert!(watch.wait().unwrap().success());
    soon("the shift ends", || !f.working());
    assert_eq!(f.says(), "");
    assert_eq!(f.json(&["queue", "again"])["started"], json!([]));
    assert!(!f.working());
    // A stop that was asked for is not a restart.
    assert_eq!(f.json(&["status"])["again"], 1);
}

#[test]
fn a_shift_ends_with_the_folder_of_its_factory_and_goes_on_where_that_is_now() {
    let f = Factory::new();
    let (old, new) = (f.root().to_owned(), f.root().with_extension("new"));
    let began = f.cli(&SHIFT);
    assert!(began.status.success(), "{began:?}");
    // It works before it writes down what starts it again.
    let note = old.join(".spool/again/queue.json");
    soon("the shift works", || f.working() && note.exists());
    fs::rename(&old, &new).unwrap();
    soon("the shift is gone", || f.processes("queue work").is_empty());
    assert!(!old.exists(), "it began a new factory under the old name");

    let there = |args: &[&str]| {
        let mut spool = Command::new(SPOOL);
        spool.arg("--pool").arg(new.join("pool.json"));
        spool.args(args).current_dir(&new).env("HOME", &new);
        let out = spool.output().unwrap();
        let error = String::from_utf8_lossy(&out.stderr);
        serde_json::from_slice::<Value>(&out.stdout).unwrap_or_else(|_| panic!("{error}"))
    };
    let works = || there(&["queue", "status"])["consumer_active"] == true;
    // A program that ends lets go of its locks a moment after its name is gone.
    soon("nobody works there", || !works());
    assert_eq!(there(&["queue", "again"])["started"], json!(["queue"]));
    soon("it works there", works);
    assert!(!old.exists());
    there(&["queue", "stop"]);
    soon("the shift ends", || !works());
    fs::rename(&new, &old).unwrap();
}

#[test]
fn a_loop_that_ends_with_an_error_says_why_and_is_tried_again() {
    let f = Factory::new();
    assert!(f.cli(&SHIFT).status.success());
    let mut improve = f.command(&LOOP);
    let mut improve = improve
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let note = f.root().join(".spool/again/improve-main.json");
    soon("the loop looks", || note.exists());
    // What it reads in each round is damaged.
    let tree = f.root().join(".spool/improve/main/tree");
    let away = f.root().join("tree");
    fs::rename(&tree, &away).unwrap();
    fs::write(&tree, "").unwrap();
    assert_eq!(improve.wait().unwrap().code(), Some(2));
    let says = f.says();
    assert!(
        says.starts_with("The improvement loop ended 1 minute ago: ") && !says.contains("no word"),
        "{says}"
    );

    // The shift tries it at once, and then not all the time.
    // Each try works for a moment before it reads that, and says at its end what it was.
    let said = note.with_extension("log");
    soon("it is tried again and ends again", || {
        fs::read(&said).is_ok_and(|said| !said.is_empty()) && !f.improving()
    });
    let says = f.says();
    assert!(
        says.ends_with(". Spool tries it again every few minutes."),
        "{says}"
    );
    let still = f.json(&["status"])["still"][0].clone();
    assert_eq!(
        (&still["kind"], &still["key"]),
        (&json!("ended"), &json!("improve-main"))
    );
    assert_eq!(still["evidence"]["tries"], 1);
    assert_eq!(still["helps"][0], json!({"run":["queue","again"]}));

    // Whoever has repaired it need not wait for that.
    fs::remove_file(&tree).unwrap();
    fs::rename(&away, &tree).unwrap();
    assert_eq!(
        f.json(&["queue", "again"])["started"],
        json!(["improve-main"])
    );
    assert!(f.improving());
    assert_eq!(f.says(), "");
}

/// Nothing can be written for some seconds, in the middle of what both do.
#[test]
fn a_shift_and_a_loop_wait_for_a_disk_that_is_full_for_some_seconds() {
    let f = Factory::new();
    let left = f.root().join("left");
    let start = |args: &[&str]| {
        let mut spool = f.command(args);
        spool.env("SPOOL_TEST_DISK_LEFT", &left);
        spool.stdout(Stdio::null()).stderr(Stdio::null());
        spool.spawn().unwrap()
    };
    assert!(start(&SHIFT).wait().unwrap().success());
    let mut improve = start(&LOOP);
    let begun = f.root().join(".spool/again/improve-main.json");
    soon("both work", || f.working() && begun.exists());
    let both = || (f.processes("queue work"), f.processes("improve run"));
    let before = both();
    assert_eq!((before.0.len(), before.1.len()), (1, 1));

    let writes = || {
        let look = fs::read(f.root().join(".spool/still.json")).unwrap_or_default();
        let look: Value = serde_json::from_slice(&look).unwrap_or_default();
        look["as_of"].as_u64()
    };
    soon("the shift looks", || writes().is_some());
    fs::write(&left, "0").unwrap();
    // Longer than from one look to the next, so both have met it.
    thread::sleep(Duration::from_secs(12));
    let full = writes();
    thread::sleep(Duration::from_secs(1));
    assert_eq!(writes(), full);
    let mut status = f.command(&["queue", "status"]);
    let status = status.env("SPOOL_TEST_DISK_LEFT", &left).output().unwrap();
    let status: Value = serde_json::from_slice(&status.stdout).unwrap();
    let says = status["still"][0]["says"].as_str().unwrap();
    assert!(says.starts_with("The disk has been full for "), "{status}");

    fs::remove_file(&left).unwrap();
    soon("the shift looks again", || writes() > full);
    // They are the same as before, and nobody had to start them again.
    assert_eq!(both(), before);
    assert_eq!(f.says(), "");
    assert_eq!(f.json(&["status"])["again"], 0);
    assert!(f.cli(&["queue", "stop"]).status.success());
    assert!(improve.wait().unwrap().success());
}

#[test]
fn a_made_up_record_with_two_restarts_shows_two_and_a_stop_is_not_counted() {
    let f = Factory::new();
    let dir = f.root().join(".spool/again");
    fs::create_dir_all(&dir).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let yesterday = now.saturating_sub(86_400);
    let record = format!(
        "{{\"at\":{now},\"which\":\"shift\"}}\n\
         {{\"at\":{now},\"which\":\"loop\"}}\n\
         {{\"at\":{yesterday},\"which\":\"shift\"}}\n"
    );
    fs::write(dir.join("restarts.jsonl"), record).unwrap();
    assert_eq!(f.json(&["status"])["again"], 2);

    // A stop that was asked for is not counted.
    assert!(f.cli(&SHIFT).status.success());
    soon("the shift works", || f.working());
    assert!(f.cli(&["queue", "stop"]).status.success());
    soon("the shift ends", || !f.working());
    assert_eq!(f.json(&["status"])["again"], 2);
    let kept = fs::read_to_string(dir.join("restarts.jsonl")).unwrap();
    assert_eq!(kept.lines().count(), 3);
}

#[test]
fn a_stopped_shift_restarts_after_the_clock_moves_back() {
    let f = Factory::new();
    // The app that starts it, which then ends with all in its group.
    let mut app = Command::new("sh");
    app.args(["-c", "\"$@\"; sleep 60", "app"]);
    let shift = f.command(&SHIFT);
    app.arg(shift.get_program()).args(shift.get_args());
    app.current_dir(f.root()).env("HOME", f.root());
    std::os::unix::process::CommandExt::process_group(&mut app, 0);
    let mut app = app
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    soon("the shift works", || f.working());
    let group = format!("-{}", app.id());
    assert!(
        Command::new("kill")
            .args(["-9", "--", &group])
            .status()
            .unwrap()
            .success()
    );
    app.wait().unwrap();
    assert!(f.working());

    f.kill("queue work");
    soon("the shift is gone", || !f.working());

    let note = f.root().join(".spool/again/queue.json");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let later = now + 2 * 86_400;
    let mut run: Value = serde_json::from_slice(&fs::read(&note).unwrap()).unwrap();
    run["tries"] = json!(6);
    run["tried"] = json!(later);
    run["back"] = json!(later);
    fs::write(&note, run.to_string()).unwrap();

    // The loop comes, and looks at what ended.
    let mut watch = f
        .command(&LOOP)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    soon("the saved times come back", || {
        let Ok(raw) = fs::read(&note) else {
            return false;
        };
        let Ok(run) = serde_json::from_slice::<Value>(&raw) else {
            return false;
        };
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        run["back"] == 0 && run["tried"].as_u64().is_some_and(|tried| tried <= at)
    });
    let run: Value = serde_json::from_slice(&fs::read(&note).unwrap()).unwrap();
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let tried = run["tried"].as_u64().unwrap();
    assert!(tried <= at && at - tried < 60, "{run}");
    assert_eq!(run["back"], 0);
    assert!(!f.working());

    // Six tries wait the last of the restart pauses.
    let pause = 10 * 60;
    let mut run: Value = serde_json::from_slice(&fs::read(&note).unwrap()).unwrap();
    run["tried"] = json!(tried.saturating_sub(pause));
    fs::write(&note, run.to_string()).unwrap();
    soon("it starts again", || f.working());
    assert_eq!(f.says(), "");

    // Somebody ends both, and that is an end.
    assert!(f.cli(&["queue", "stop"]).status.success());
    assert!(watch.wait().unwrap().success());
    soon("the shift ends", || !f.working());
    assert_eq!(f.says(), "");
    assert_eq!(f.json(&["queue", "again"])["started"], json!([]));
    assert!(!f.working());
}

/// The hours of a shift are those that the computer is awake. The clock can say anything.
#[test]
fn a_shift_keeps_the_time_it_had_whatever_the_clock_did() {
    let f = Factory::new();
    let note = f.root().join(".spool/again/queue.json");
    let read = || serde_json::from_slice::<Value>(&fs::read(&note).ok()?).ok();
    let now = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
    };
    let change = |ends: u64, seen: SystemTime| {
        let mut run = read().unwrap();
        run["ends"] = json!(ends);
        fs::write(&note, run.to_string()).unwrap();
        let note = fs::File::options().append(true).open(&note).unwrap();
        note.set_modified(seen).unwrap();
    };
    let left = || read().map_or(0, |run| run["ends"].as_u64().unwrap().saturating_sub(now()));

    // While it works the computer sleeps past the hour in the note.
    assert!(f.cli(&SHIFT).status.success());
    soon("the shift works", || f.working());
    change(now() - 60, SystemTime::now());
    soon("the note knows what is left", || left() > 2900);
    assert!(left() <= 3000);

    // It falls, and then the clock goes back a day.
    f.kill("queue work");
    soon("the shift is gone", || !f.working());
    let day = 86_400;
    let ahead = SystemTime::now() + Duration::from_secs(day);
    change(now() + day + 2000, ahead);
    let mut watch = f.command(&LOOP);
    let watch = watch.stdout(Stdio::null()).stderr(Stdio::null());
    let mut watch = watch.spawn().unwrap();
    soon("it starts again", || f.working());
    let shift = &f.processes("queue work")[0];
    let seconds = shift.rsplit(' ').next().unwrap().parse::<u64>().unwrap();
    assert!((1900..=2000).contains(&seconds), "{shift}");
    assert!(f.cli(&["queue", "stop"]).status.success());
    assert!(watch.wait().unwrap().success());
}

/// Whoever stops the queue reads that nothing starts any more. That holds for one that was
/// about to start, too.
#[test]
fn a_stop_also_reaches_what_is_just_being_started_again() {
    let f = Factory::new();
    let slow = f.root().join("slow-start");
    let script = format!("#!/bin/sh\n'{SPOOL}' queue stop > stopped 2>&1\nexec '{SPOOL}' \"$@\"\n");
    fs::write(&slow, script).unwrap();
    fs::set_permissions(&slow, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    for (args, name) in [(&SHIFT[..], "queue"), (&LOOP[..], "improve-main")] {
        let works = || match name {
            "queue" => f.working(),
            _ => f.improving(),
        };
        let shift = f
            .command(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let mut shift = shift.unwrap();
        let note = f.root().join(format!(".spool/again/{name}.json"));
        soon("it works", || works() && note.exists());
        f.kill(&args[..2].join(" "));
        let _ = shift.wait();
        soon("it is gone", || !works());
        let mut run: Value = serde_json::from_slice(&fs::read(&note).unwrap()).unwrap();
        run["program"] = json!(slow);
        fs::write(&note, run.to_string()).unwrap();
        assert_eq!(f.json(&["queue", "again"])["started"], json!([name]));
        assert!(f.root().join("stopped").exists());
        soon("it ends", || !works());
        assert!(!note.exists(), "it comes back");
        fs::remove_file(f.root().join("stopped")).unwrap();
    }
}

/// Both ended, and the loop looks after the shift as soon as it works.
#[test]
fn what_the_other_one_has_started_again_meanwhile_is_no_error() {
    let f = Factory::new();
    assert!(f.cli(&SHIFT).status.success());
    let mut improve = f.command(&LOOP);
    improve.stdout(Stdio::null()).stderr(Stdio::null());
    let mut improve = improve.spawn().unwrap();
    let notes = ["queue", "improve-main"].map(|name| {
        let note = f.root().join(format!(".spool/again/{name}.json"));
        soon("it works", || note.exists());
        note
    });
    let read = |note: &Path| -> Value { serde_json::from_slice(&fs::read(note).unwrap()).unwrap() };
    f.kill("");
    improve.wait().unwrap();
    soon("both are gone", || !f.working() && !f.improving());
    // So here the shift works before anybody can see that the loop does.
    let shift = f.command(&SHIFT);
    let shift: Vec<_> = shift.get_args().map(|arg| arg.to_str().unwrap()).collect();
    let first = f.root().join("first");
    let script = format!(
        "#!/bin/sh\n'{SPOOL}' '{}' >&2 && exec '{SPOOL}' \"$@\"\n",
        shift.join("' '")
    );
    support::executable(&first, &script);
    let mut run = read(&notes[1]);
    run["program"] = json!(first);
    fs::write(&notes[1], run.to_string()).unwrap();

    let out = f.cli(&["queue", "again"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(f.working() && f.improving());
    // What the one that works now wrote about itself is still there.
    assert_eq!(read(&notes[0])["ended"], Value::Null);
    assert_eq!(read(&notes[0])["tries"], 0);
}

/// Whoever types Ctrl-C ends it for good, also when something else gets what it says.
#[test]
fn a_shift_that_is_ended_in_its_terminal_does_not_come_back() {
    let f = Factory::new();
    let shift = f.command(&SHIFT[..SHIFT.len() - 1]);
    let script = r#"
import os, pty, sys
pid, terminal = pty.fork()
if pid == 0:
    os.execvp("sh", ["sh", "-c", '"$@" 2>&1 | cat > said', "sh"] + sys.argv[1:])
sys.stdin.read()
os.write(terminal, b"\x03")
# A Mac does not let a program end while its terminal holds words that nobody read.
try:
    while os.read(terminal, 1024):
        pass
except OSError:
    pass
os.waitpid(pid, 0)
"#;
    let mut terminal = Command::new("python3");
    terminal.args(["-c", script]).arg(shift.get_program());
    terminal.args(shift.get_args()).current_dir(f.root());
    terminal.env("HOME", f.root()).stdin(Stdio::piped());
    let mut terminal = terminal.spawn().unwrap();
    soon("the shift works", || f.working());
    drop(terminal.stdin.take());
    assert!(terminal.wait().unwrap().success());
    soon("the shift ends", || !f.working());
    assert_eq!(f.says(), "");
    assert_eq!(f.json(&["queue", "again"])["started"], json!([]));
}

#[test]
fn a_shift_starts_again_after_an_update_took_its_folder_away() {
    let f = Factory::new();
    // PREFIX/bin/spool is a link into the folder of this version, as Homebrew has it.
    let version = |name: &str| {
        let bin = f.root().join("Cellar/spool").join(name).join("bin");
        fs::create_dir_all(&bin).unwrap();
        support::install_cli(&bin.join("spool"));
    };
    let link = f.root().join("bin/spool");
    fs::create_dir(f.root().join("bin")).unwrap();
    version("0.1.1");
    std::os::unix::fs::symlink("../Cellar/spool/0.1.1/bin/spool", &link).unwrap();
    let shift = f.command(&SHIFT);
    let mut old = Command::new(&link);
    old.args(shift.get_args()).current_dir(f.root());
    assert!(old.env("HOME", f.root()).status().unwrap().success());
    soon("the shift works", || f.working());

    version("0.1.2");
    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink("../Cellar/spool/0.1.2/bin/spool", &link).unwrap();
    f.kill("queue work");
    fs::remove_dir_all(f.root().join("Cellar/spool/0.1.1")).unwrap();
    soon("the shift is gone", || !f.working());
    assert_eq!(f.json(&["queue", "again"])["started"], json!(["queue"]));
    let note = fs::read(f.root().join(".spool/again/queue.json")).unwrap();
    let note: Value = serde_json::from_slice(&note).unwrap();
    assert_eq!(note["program"], json!(link));

    // A note of an older Spool names a folder that is gone.
    f.kill("queue work");
    soon("the shift is gone", || !f.working());
    let mut note = note;
    note["program"] = json!(f.root().join("Cellar/spool/0.1.1/bin/spool"));
    let path = f.root().join(".spool/again/queue.json");
    fs::write(path, note.to_string()).unwrap();
    assert_eq!(f.json(&["queue", "again"])["started"], json!(["queue"]));
}

#[test]
fn a_shift_that_comes_back_without_a_key_of_its_terminal_says_so() {
    let f = Factory::new();
    let pool = f.root().join("pool.json");
    let mut all: Value = serde_json::from_slice(&fs::read(&pool).unwrap()).unwrap();
    all["resources"]["a"]["env"] = json!(["MAKER_API_KEY", "NEVER_SET_API_KEY"]);
    fs::write(&pool, all.to_string()).unwrap();
    let mut shift = f.command(&SHIFT);
    // The note has the name of the folder as well, and that has six letters by chance.
    let key = "value-of-the-key";
    assert!(shift.env("MAKER_API_KEY", key).status().unwrap().success());
    soon("the shift works", || f.working());
    assert_eq!(f.says(), "");
    let again = |key: Option<&str>| {
        f.kill("queue work");
        soon("the shift is gone", || !f.working());
        let mut again = f.command(&["queue", "again"]);
        again.envs(key.map(|key| ("MAKER_API_KEY", key)));
        assert!(again.output().unwrap().status.success());
        assert!(f.working());
    };
    // It is at work a moment before it has written down which keys it lacks.
    let says = |what: &str| soon(what, || f.says() == what);
    // Whoever starts it does not know the key, now and the next time.
    for _ in 0..2 {
        again(None);
        let lacks = "The shift goes on without the key MAKER_API_KEY for 1 minute: it was set only \
             where it first began, and agents that need it fail. Keep it with spool vault set \
             MAKER_API_KEY, or start it again where it is set.";
        says(lacks);
    }
    let notes = fs::read_dir(f.root().join(".spool/again")).unwrap();
    for note in notes {
        let text = fs::read_to_string(note.unwrap().path()).unwrap();
        assert!(!text.contains(key), "a value was kept: {text}");
    }

    // The vault has it by now, and each call looks there.
    let config = f.root().join("config");
    fs::create_dir_all(config.join("spool")).unwrap();
    let list = json!({"version":1,"keys":{"MAKER_API_KEY":{"hosts":[],"kept":"file","since":1}}});
    fs::write(config.join("spool/vault.json"), list.to_string()).unwrap();
    let mut status = f.command(&["queue", "status"]);
    let said = status.env("XDG_CONFIG_HOME", &config).output().unwrap();
    let said: Value = serde_json::from_slice(&said.stdout).unwrap();
    assert_eq!(said["still"], Value::Null, "{said}");

    // Or it starts again from where the key is set.
    again(Some("k2"));
    says("");
}
