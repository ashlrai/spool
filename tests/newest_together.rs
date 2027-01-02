//! The shift and the loop at work together, while both go on as the newest version and back.
//! The build is a copy of the program under test, so nothing is compiled here.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const SPOOL: &str = env!("CARGO_BIN_EXE_spool");
/// Knows only how the checks of a commit went.
const GH: &str = "#!/bin/sh\ncase \"$*\" in */check-runs*) cat \"$(dirname \"$0\")/../checks\";; *) exit 1;; esac\n";
/// One byte more, or it would be the program that runs already.
const BUILD: &str = "import os, shutil\nos.makedirs('out')\nshutil.copy(os.environ['SPOOL_SOURCE'], 'out/spool')\nopen('out/spool', 'ab').write(b'\\n')\n";
/// A version that nothing works with.
const BROKEN: &str = "import os\nos.makedirs('out')\nopen('out/spool', 'w').write('#!/bin/sh\\necho this state is too old >&2\\nexit 3\\n')\nos.chmod('out/spool', 0o755)\n";

struct Factory(tempfile::TempDir);

impl Factory {
    fn new(build: &str) -> Self {
        let f = Self(tempfile::tempdir().unwrap());
        let group = json!({"billing":"local","spare":false,"slots":2,"limit":100});
        let worker =
            |group: &str| json!({"group":group,"units":1,"context_bytes":8192,"command":["true"]});
        let pool = json!({"version":1,"default":"a","groups":{"a":group,"b":group},
            "resources":{"a":worker("a"),"b":worker("b")},
            "actions":{"a":{"writer":"a"},"b":{"writer":"b"}}});
        fs::write(f.root().join("pool.json"), pool.to_string()).unwrap();
        fs::create_dir(f.root().join("bin")).unwrap();
        fs::write(f.root().join("bin/gh"), GH).unwrap();
        fs::set_permissions(f.root().join("bin/gh"), fs::Permissions::from_mode(0o755)).unwrap();
        let app = f.root().join("app");
        fs::create_dir_all(app.join("src")).unwrap();
        fs::write(app.join("src/sum.py"), "total = 1\n").unwrap();
        fs::write(app.join("test.py"), "import sum\n").unwrap();
        fs::write(app.join("build.py"), build).unwrap();
        let checks = json!({"version":1,"groups":[{"id":"all","run":["true"],"needs":["*.py"]}]});
        fs::write(app.join("checks.json"), checks.to_string()).unwrap();
        f.git(&["init", "-q", "-b", "main"]);
        f.git(&["add", "."]);
        f.git(&["commit", "-qm", "Start"]);
        let hub = f.root().join("hub.git");
        f.git(&["clone", "-q", "--bare", ".", hub.to_str().unwrap()]);
        f.git(&["remote", "add", "origin", hub.to_str().unwrap()]);
        let program = json!({"version":1,"repo":"app","budget":9,"ship":{},
            "newest":{"build":["python3","-B","build.py"],"program":"out/spool"},
            // Its test fails without a change, so nobody is asked for one. The loop stays for
            // an issue, because a paused one explains a bad hour.
            "issues":"ready",
            "areas":[{"id":"sum","files":["src/sum.py"],"tests":["test.py"],"test":["false"]}]});
        fs::write(f.root().join("improve.json"), program.to_string()).unwrap();
        f
    }

    fn root(&self) -> &Path {
        self.0.path()
    }

    fn git(&self, args: &[&str]) {
        let mut git = Command::new("git");
        git.args(["-c", "user.name=Op", "-c", "user.email=op@localhost"]);
        git.args(["-c", "commit.gpgsign=false"]).args(args);
        git.current_dir(self.root().join("app"));
        assert!(git.status().unwrap().success());
    }

    fn spool(&self, args: &[&str]) -> Command {
        let mut spool = Command::new(SPOOL);
        let path = std::env::var("PATH").unwrap();
        spool.args(args).current_dir(self.root());
        spool.env("HOME", self.root()).env("SPOOL_SOURCE", SPOOL);
        // Long ago, because a computer that has just started explains one too.
        spool.env("SPOOL_TEST_STARTED", "1");
        spool.env("PATH", format!("{}/bin:{path}", self.root().display()));
        spool
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        spool
    }

    fn start(&self, args: &[&str]) -> Child {
        let mut spool = self.spool(args);
        spool.args(["--for-seconds", "600"]).spawn().unwrap()
    }

    fn start_loop(&self) -> Child {
        self.start(&["improve", "run", "improve.json", "--interval-seconds", "1"])
    }

    fn checks(&self, said: &str) {
        fs::write(self.root().join("checks"), said).unwrap();
    }

    fn file(&self, name: &str) -> Value {
        let read = fs::read(self.root().join(".spool").join(name)).unwrap_or_default();
        serde_json::from_slice(&read).unwrap_or_default()
    }

    fn record(&self) -> Value {
        self.file("newest/record.json")
    }

    /// As if this stage had begun hours ago, and the hour before had given this.
    fn later(&self, before: Value) {
        let mut record = self.record();
        record["since"] = json!(record["since"].as_u64().unwrap() - 3 * 3600);
        record["before"] = before;
        self.write(&record);
    }

    fn write(&self, record: &Value) {
        let path = self.root().join(".spool/newest/record.json");
        fs::write(path.with_extension("test"), record.to_string()).unwrap();
        fs::rename(path.with_extension("test"), path).unwrap();
    }

    /// What the shift and the loop run now, and nothing for one that is just changing.
    fn run(&self) -> [PathBuf; 2] {
        ["again/queue.json", "again/improve-main.json"].map(|name| {
            let note = self.file(name);
            let works = note["back"] == 0;
            let program = note["program"].as_str().filter(|_| works);
            let program = PathBuf::from(program.unwrap_or_default());
            program.canonicalize().unwrap_or_default()
        })
    }

    fn shift_changes(&self) {
        self.until("changed", || {
            let record = self.record();
            let to = PathBuf::from(record["to"].as_str().unwrap_or_default());
            record["stage"] == "shift" && self.run()[0] == to
        });
    }

    fn until(&self, what: &str, done: impl Fn() -> bool) {
        let start = Instant::now();
        while !done() {
            let late = start.elapsed() > Duration::from_secs(90);
            assert!(!late, "never {what}: {} {:?}", self.record(), self.run());
            thread::sleep(Duration::from_millis(100));
        }
    }
}

#[test]
fn the_shift_changes_first_then_the_loop_and_both_go_back_together() {
    let f = Factory::new(BUILD);
    let old = PathBuf::from(SPOOL).canonicalize().unwrap();
    // One check still runs, so nobody knows whether this commit is good.
    f.checks("Linux\tsuccess\nmacOS\t\n");
    let mut shift = f.start(&["queue", "work"]);
    let mut improve = f.start_loop();
    f.until("looked", || f.record()["looked"].as_u64() > Some(0));
    thread::sleep(Duration::from_secs(2));
    assert_eq!(
        (&f.record()["commit"], f.run()),
        (&json!(""), [old.clone(), old.clone()])
    );
    // Now it has passed.
    f.checks("Linux\tsuccess\nmacOS\tskipped\n");
    let mut record = f.record();
    record["looked"] = json!(1);
    f.write(&record);
    f.shift_changes();
    let new = PathBuf::from(f.record()["to"].as_str().unwrap());
    assert_eq!(f.run(), [new.clone(), old.clone()]);

    // The hour after was as good as the one before.
    f.later(json!({"landed":0,"calls":0,"failed":0,"accounts":2}));
    f.until("followed", || f.run() == [new.clone(), new.clone()]);
    assert_eq!(f.record()["stage"], "loop");
    // Its own hour was much worse, and nothing else can be the reason.
    f.later(json!({"landed":9,"calls":9,"failed":0,"accounts":2}));
    f.until("went back", || f.run() == [old.clone(), old.clone()]);
    let record = f.record();
    assert_eq!(
        (&record["stage"], &record["bad"]),
        (&json!("back"), &json!([record["commit"]]))
    );
    let status = f
        .spool(&["status"])
        .stdout(Stdio::piped())
        .output()
        .unwrap();
    let status = String::from_utf8(status.stdout).unwrap();
    let says = "Spool went back to its former version 1 minute ago: 0 changes landed in an hour, and 9 before.";
    assert!(status.contains(says), "{status}");

    // Neither was a new process, so whoever started them still waits for them.
    assert!(f.spool(&["queue", "stop"]).status().unwrap().success());
    assert!(shift.wait().unwrap().success() && improve.wait().unwrap().success());
}

#[test]
fn whoever_takes_it_out_of_the_program_gets_the_former_version_back() {
    let f = Factory::new(BUILD);
    let old = PathBuf::from(SPOOL).canonicalize().unwrap();
    f.checks("Linux\tsuccess\n");
    let mut shift = f.start(&["queue", "work"]);
    let mut improve = f.start_loop();
    f.shift_changes();
    let path = f.root().join("improve.json");
    let mut program: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    program.as_object_mut().unwrap().remove("newest");
    fs::write(&path, program.to_string()).unwrap();
    assert!(f.spool(&["queue", "stop"]).status().unwrap().success());
    assert!(shift.wait().unwrap().success() && improve.wait().unwrap().success());

    let mut shift = f.start(&["queue", "work"]);
    let mut improve = f.start_loop();
    f.until("went back", || {
        f.record()["stage"] == "back" && f.run() == [old.clone(), old.clone()]
    });
    // It was somebody's wish, so it is no news and the commit is not a bad one.
    let record = f.record();
    assert_eq!((&record["why"], &record["bad"]), (&Value::Null, &json!([])));
    assert!(f.spool(&["queue", "stop"]).status().unwrap().success());
    assert!(shift.wait().unwrap().success() && improve.wait().unwrap().success());
}

#[test]
fn a_new_version_that_ends_gives_its_place_back_and_one_that_cannot_read_gets_none() {
    let f = Factory::new(BUILD);
    let old = PathBuf::from(SPOOL).canonicalize().unwrap();
    f.checks("Linux\tsuccess\n");
    let mut shift = f.start(&["queue", "work"]);
    let mut improve = f.start_loop();
    f.shift_changes();
    let _ = shift.kill();
    let _ = shift.wait();
    f.until("went back", || f.run() == [old.clone(), old.clone()]);
    let record = f.record();
    assert_eq!(record["why"], "its shift ended without being told to");
    assert_eq!(record["stage"], "back");

    // The next one does not even get through its trial.
    fs::write(f.root().join("app/build.py"), BROKEN).unwrap();
    fs::write(f.root().join("app/src/sum.py"), "total = 2\n").unwrap();
    f.git(&["commit", "-qam", "Break it"]);
    f.git(&["push", "-q", "origin", "main"]);
    // It gets a second try, because the first can have gone wrong by chance.
    for bad in [1, 2] {
        let mut record = f.record();
        record["looked"] = json!(1);
        f.write(&record);
        f.until("refused", || {
            let record = f.record();
            record["bad"].as_array().unwrap().len() == bad
                && record["failed"] != ""
                && record["looked"] != 1
        });
    }
    let record = f.record();
    let why = record["why"].as_str().unwrap();
    assert!(why.contains("failed: this state is too old"), "{why}");
    assert_eq!(
        (record["stage"].as_str(), f.run()),
        (Some("back"), [old.clone(), old])
    );
    assert!(f.spool(&["queue", "stop"]).status().unwrap().success());
    assert!(improve.wait().unwrap().success());
}

#[test]
fn a_newer_version_takes_the_place_of_one_whose_hours_say_nothing() {
    let f = Factory::new(BUILD);
    let old = PathBuf::from(SPOOL).canonicalize().unwrap();
    f.checks("Linux\tsuccess\n");
    let mut shift = f.start(&["queue", "work"]);
    let mut improve = f.start_loop();
    f.shift_changes();
    let first = f.record();
    // Something else is the reason for each bad hour, and that can go on for days.
    let usual = json!({"landed":9,"calls":9,"failed":0,"accounts":2});
    assert!(f.spool(&["queue", "pause"]).status().unwrap().success());
    f.later(usual.clone());
    f.until("excused", || f.record()["not_before"].as_u64() > Some(0));
    assert_eq!(f.record()["stage"], "shift");

    // The repair of that lands.
    fs::write(f.root().join("app/src/sum.py"), "total = 2\n").unwrap();
    f.git(&["commit", "-qam", "Repair what stands still"]);
    f.git(&["push", "-q", "origin", "main"]);
    let mut record = f.record();
    record["looked"] = json!(1);
    f.write(&record);
    f.until("built", || f.record()["commit"] != first["commit"]);
    f.shift_changes();
    let record = f.record();
    assert_ne!(record["to"], first["to"]);
    assert_eq!(f.run()[1], old);
    // The one before was not bad, and the last usual hour still says what is usual.
    assert_eq!((&record["bad"], &record["before"]), (&json!([]), &usual));
    assert!(f.spool(&["queue", "stop"]).status().unwrap().success());
    assert!(shift.wait().unwrap().success() && improve.wait().unwrap().success());
}

#[test]
fn what_is_about_to_go_on_as_another_version_is_not_taken_for_one_that_fell() {
    let old = PathBuf::from(SPOOL).canonicalize().unwrap();
    let time = fs::metadata(&old).unwrap().modified().unwrap();
    let seconds = |at: SystemTime| at.duration_since(UNIX_EPOCH).unwrap().as_secs();
    for (shift, note, stage) in [
        (true, "again/queue.json", "ready"),
        (false, "again/improve-main.json", "loop_ready"),
    ] {
        let f = Factory::new(BUILD);
        let new = f.root().canonicalize().unwrap().join("new");
        fs::copy(&old, &new).unwrap();
        let mut run = match shift {
            true => f.start(&["queue", "work"]),
            false => f.start_loop(),
        };
        let said = |args: &[&str]| -> Value {
            let said = f.spool(args).stdout(Stdio::piped()).output().unwrap();
            serde_json::from_slice(&said.stdout).unwrap()
        };
        let works = || match shift {
            true => said(&["queue", "status"])["consumer_active"] == true,
            false => said(&["improve", "status"])["running"] == true,
        };
        f.until("began", || f.file(note)["back"] == 0 && works());
        // The loop looks for a newer commit first, and writes down that there is none. In the
        // middle of that it would wait for the list below and never let go.
        f.until("looked", || shift || f.record()["trouble"].is_string());
        // Another version is ready. Somebody else has the list of them for a while, so this one
        // has let go of its place and cannot change yet.
        let folder = f.root().join(".spool/newest");
        fs::create_dir_all(&folder).unwrap();
        let hold = fs::File::create(folder.join("lock")).unwrap();
        hold.lock().unwrap();
        let now = seconds(SystemTime::now());
        f.write(
            &json!({"stage":stage,"since":now,"looked":now,"commit":"c0ffee","to":new,
            "former":[[old, seconds(time)]]}),
        );
        f.until("let go", || !works());
        let fell = said(&["queue", "status"])["still"].take();
        let ended = |row: &&Value| row["kind"] == "ended";
        let fell: Vec<_> = fell
            .as_array()
            .into_iter()
            .flatten()
            .filter(ended)
            .collect();
        assert!(fell.is_empty(), "{fell:?}");
        drop(hold);
        f.until("changed", || f.run()[usize::from(!shift)] == new && works());
        assert_eq!(f.record()["bad"], json!([]));
        assert!(f.spool(&["queue", "stop"]).status().unwrap().success());
        assert!(run.wait().unwrap().success());
    }
}
