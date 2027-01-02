//! A person at a terminal reads text. A program in a pipe reads JSON.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

const TERMINAL: &str = r#"
import fcntl, os, select, struct, subprocess, sys, termios
# Both ends stay open here. A Mac can drop what the last program wrote when it
# closes the terminal.
ours, theirs = os.openpty()
fcntl.ioctl(theirs, termios.TIOCSWINSZ, struct.pack("4H", 40, 90, 0, 0))
run = subprocess.Popen(sys.argv[1:], stdin=theirs, stdout=theirs, stderr=theirs)
out, over = b"", False
while not over:
    over = run.poll() is not None
    while select.select([ours], [], [], 0.01)[0]: out += os.read(ours, 4096)
print(out.decode().replace("\r\n", "\n"), end="")
raise SystemExit(run.returncode)
"#;

fn run(dir: &Path, terminal: bool, args: &[&str]) -> (i32, String) {
    let spool = env!("CARGO_BIN_EXE_spool");
    let mut command = Command::new(if terminal { "python3" } else { spool });
    if terminal {
        command.args(["-c", TERMINAL, spool]);
    }
    command.env("XDG_CONFIG_HOME", dir.join("config"));
    // What counts in every project stands here, and a test must not change it for a person.
    command.env("HOME", dir.join("home"));
    // An agent at a terminal gets words too, and no picture that goes on.
    command.env("TERM", "dumb").env_remove("SPOOL_WORKER");
    let out = command.args(args).current_dir(dir).output().unwrap();
    let text = [out.stdout, out.stderr].concat();
    (out.status.code().unwrap(), String::from_utf8(text).unwrap())
}

#[test]
fn the_demo_checks_python_before_creating_a_folder() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let python = dir.path().join("python3");
    fs::write(&python, "#!/bin/sh\nexit 1\n").unwrap();
    fs::set_permissions(&python, fs::Permissions::from_mode(0o755)).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["up", "demo"])
        .env("PATH", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join("config"))
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).contains("Python 3.9 or newer")
    );
    assert!(!dir.path().join("demo").exists());
}

#[test]
fn a_terminal_gets_words_and_a_pipe_gets_json() {
    let dir = tempfile::tempdir().unwrap();
    let demo = dir.path().join("demo");
    let run = |terminal, args: &[&str]| run(dir.path(), terminal, args);

    let (code, shown) = run(true, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let (story, next) = shown.split_once("\nPrint it as a Git patch:\n").unwrap();
    assert!(next.starts_with("  cd demo\n  spool patch next/mission.json --id next\n"));
    assert!(story.contains("\n  One quick writer            fixed 1 of 3 for 3 units\n"));
    assert!(story.contains("The test passed:\n\n def solve(times):\n-    return min("));

    // Inside a project, none of it goes into the next commit.
    let ignored = fs::read_to_string(demo.join(".gitignore")).unwrap();
    assert_eq!(ignored, "*\n");

    let again = "spool: demo is already there. Delete it or name another folder.\n\
                 More with spool docs start#2-see-it-work\n";
    assert_eq!(run(true, &["up", "demo"]), (2, again.into()));

    let pool = demo.join("pool.json");
    let pool = ["--pool", pool.to_str().unwrap()];
    let with = |args: &[&'static str]| [&pool[..], args].concat();
    let (_, shown) = run(true, &with(&["pool"]));
    assert!(
        shown.starts_with("4 agents on.\n") && shown.contains("\nDefault      solo\nPool sha256  "),
        "{shown}"
    );
    let (_, shown) = run(true, &with(&["status"]));
    assert!(shown.starts_with("Spool"), "{shown}");
    // Whoever runs the tests has a terminal of their own kind.
    let (_, shown) = run(true, &with(&["activity", "--all"]));
    assert!(shown.starts_with("Done lately\n  Agent"), "{shown}");
    let (_, shown) = run(true, &with(&["activity"]));
    assert!(shown.starts_with("Done lately\n  Agent"), "{shown}");
    let more = " older with spool activity --minutes 60 --all\n";
    assert!(shown.ends_with(more), "{shown}");
    assert!(!shown.contains("Older runs"), "{shown}");
    let (code, shown) = run(true, &with(&["status", "nope"]));
    let gone = "spool: there is no run called nope\nMore with spool docs protocol\n";
    assert_eq!((code, shown.as_str()), (2, gone));
    let (_, shown) = run(true, &with(&["patch", "gone.json", "--id", "next"]));
    assert!(shown.starts_with("spool: cannot find gone.json"), "{shown}");

    let (_, shown) = run(true, &["community", "list"]);
    assert!(shown.contains("\nalias-1 "), "{shown}");

    let json = |shown: &str| serde_json::from_str::<Value>(shown).unwrap();
    // These two go into a file as they are.
    let (_, shown) = run(true, &["schema", "pool"]);
    assert_eq!(json(&shown)["title"], "Pool");
    run(false, &with(&["team", "init", "--share-all"]));
    let (_, shown) = run(true, &with(&["mcp", "--agent", "quick", "--config"]));
    assert!(json(&shown)["mcpServers"].is_object(), "{shown}");
    let (_, piped) = run(false, &with(&["pool"]));
    let (_, forced) = run(true, &with(&["pool", "--json"]));
    assert_eq!(json(&piped)["default"], "solo");
    assert_eq!(json(&piped), json(&forced));
    let (code, error) = run(false, &["pool"]);
    assert_eq!(code, 2);
    assert_eq!(
        json(&error)["docs"],
        "spool docs providers#choose-the-accounts"
    );
    let error = json(&error)["error"].as_str().unwrap().to_owned();
    assert!(
        error.starts_with("cannot open pool.json. Make a factory with"),
        "{error}"
    );
}

#[test]
fn the_community_guide_shows_the_case_digest_in_a_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let guide = include_str!("../examples/community/README.md");
    let (_, sample) = guide.split_once("```json\n").unwrap();
    let (case, _) = sample.split_once("```").unwrap();
    fs::write(dir.path().join("case.json"), case).unwrap();

    let command = guide
        .split('`')
        .find(|s| s.starts_with("spool community check case.json"))
        .unwrap();
    let args: Vec<_> = command.split_whitespace().skip(1).collect();
    // Run only this read-only replay, with or without the output flag.
    assert!(["community", "check", "case.json", "--json"].starts_with(&args));
    let (code, shown) = run(dir.path(), true, &args);
    assert_eq!(code, 0, "{shown}");
    let record: Value = serde_json::from_str(&shown).unwrap();
    assert_eq!(record["case_sha256"].as_str().unwrap().len(), 64);
    assert_eq!(record["evidence"]["before"], json!([2, 1]));
    assert_eq!(record["evidence"]["after"], json!([2, 2]));
}

#[test]
fn a_person_reads_what_happened_in_a_run_and_a_program_gets_every_event() {
    let dir = tempfile::tempdir().unwrap();
    run(dir.path(), false, &["up", "demo"]);
    let pool = dir.path().join("demo/pool.json");
    let with = |args: &[&'static str]| [&["--pool", pool.to_str().unwrap()], args].concat();

    let (code, raw) = run(dir.path(), false, &with(&["trace", "next"]));
    assert_eq!(code, 0, "{raw}");
    let events: Vec<Value> = raw
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(events[0]["event"], "plan");
    let (_, asked) = run(dir.path(), true, &with(&["trace", "next", "--json"]));
    assert_eq!(asked, raw);

    let (code, shown) = run(dir.path(), true, &with(&["trace", "next"]));
    assert_eq!(code, 0, "{shown}");
    let place = |text: &str| {
        shown
            .find(text)
            .unwrap_or_else(|| panic!("{text}: {shown}"))
    };
    let order = [
        place("next: verified, "),
        place("0s       Chose "),
        place("The check failed before anything was changed, as it should\n"),
        place(" to read. It answered after "),
        place(" to write. It answered after "),
        place("The check passed"),
    ];
    assert!(order.is_sorted(), "{shown}");
    assert!(!shown.contains('{') && !shown.contains("sha256"), "{shown}");
}

#[test]
fn a_person_reads_why_a_check_failed_and_a_program_gets_the_same_as_json() {
    let dir = tempfile::tempdir().unwrap();
    let memory = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(dir.path())
            .output();
        assert!(out.unwrap().status.success());
    };
    git(&["init", "-q"]);
    let list = json!({"version":1,"groups":[
        {"id":"words","run":["sh","-c","echo first; echo 'say \"why\"'; exit 1"],"needs":["**"]},
        {"id":"fine","run":["true"],"needs":["**"]}]});
    fs::write(dir.path().join("checks.json"), list.to_string()).unwrap();
    git(&["add", "."]);
    let check = |terminal, args: &[&str]| {
        let memory = ["check", "--memory", memory.path().to_str().unwrap()];
        run(dir.path(), terminal, &[&memory, args].concat())
    };
    let (code, shown) = check(true, &[]);
    assert_eq!(code, 1, "{shown}");
    let (before, after) = shown.split_once("\nwords failed:\n\n").expect(&shown);
    assert!(
        before.contains("Status") && before.contains("failed"),
        "{shown}"
    );
    assert!(
        after.starts_with("  first\n  say \"why\"\n\nAll that it said is in "),
        "{shown}"
    );
    assert!(!shown.contains('{'), "{shown}");
    for (terminal, args) in [(true, &["--json"][..]), (false, &[])] {
        let (code, raw) = check(terminal, args);
        assert_eq!(code, 1, "{raw}");
        // Beside it is what stderr says, before or after.
        let from = &raw[raw.find("{\n").unwrap()..];
        let mut values = serde_json::Deserializer::from_str(from).into_iter::<Value>();
        let said = values.next().unwrap().unwrap();
        assert_eq!(said["failed"][0]["id"], "words");
    }
}

/// Presses a key once the picture is there. Prints all that was written, whether the
/// terminal is as it was, and how Spool ended.
const PICTURE: &str = r#"
import fcntl, json, os, select, signal, struct, subprocess, sys, termios
ours, theirs = os.openpty()
size = lambda rows, columns: fcntl.ioctl(theirs, termios.TIOCSWINSZ, struct.pack("4H", rows, columns, 0, 0))
size(30, 90)
before = termios.tcgetattr(theirs)
# Ctrl-C reaches whoever is in front in this terminal. It belongs to this program, as a Mac
# takes it away with the end of its owner. A handler, as an ignored signal would stay so.
signal.signal(signal.SIGINT, lambda *_: None)
os.setsid()
fcntl.ioctl(theirs, termios.TIOCSCTTY, 0)
run = subprocess.Popen(sys.argv[2:], stdin=theirs, stdout=theirs, stderr=theirs)
out = b""
def until(text, since=0):
    while text not in out[since:]:
        if not select.select([ours], [], [], 30)[0]: raise SystemExit(repr(out))
        globals()["out"] += os.read(ours, 4096)
until(b"q leaves")
os.write(ours, b"\x1b[A")
seen = len(out)
size(30, 70)
until(b"q leaves", seen)
os.write(ours, sys.argv[1].encode())
over = False
while not over:
    over = run.poll() is not None
    while select.select([ours], [], [], 0.01)[0]: out += os.read(ours, 4096)
print(json.dumps([out.decode(), termios.tcgetattr(theirs) == before, run.returncode]))
"#;

/// A folder with one worker, which writes `edit` into a.txt, and a mission for it.
fn small_factory(dir: &Path, goal: &str, mark: &str) {
    let edit = json!({"brief":"done","edits":{"a.txt":"b\n"}}).to_string();
    let mission = json!({"version":1,"family":"fix","goal":goal,"root":".","files":["a.txt"],
        "writable":["a.txt"],"verify":["grep","-q","b","a.txt"],"budget":1,"timeout_ms":5000});
    let worker = json!({"group":"cpu","units":1,"context_bytes":8192,
        "command":["printf","%s",edit]});
    let pool = json!({"version":1,"default":"one","groups":{"cpu":{"billing":"local","slots":1,"limit":5}},
        "resources":{"one":worker},"actions":{"one":{"writer":"one"}}});
    fs::write(dir.join("a.txt"), "a\n").unwrap();
    fs::write(dir.join("mission.json"), format!("{mark}{mission}")).unwrap();
    fs::write(dir.join("pool.json"), format!("{mark}{pool}")).unwrap();
}

#[test]
fn a_run_that_is_not_there_and_a_look_that_is_off_are_named() {
    let dir = tempfile::tempdir().unwrap();
    small_factory(dir.path(), "Fix the file.", "");
    let said = |args: &[&str]| {
        let (code, said) = run(dir.path(), false, args);
        assert_eq!(code, 2, "{said}");
        let said: Value = serde_json::from_str(&said).unwrap_or_else(|_| panic!("{said}"));
        said["error"].as_str().unwrap().to_owned()
    };
    let none = said(&["resume", "mission.json", "--id", "nothing"]);
    assert_eq!(none, "there is no run called nothing");
    assert_eq!(run(dir.path(), false, &["outside", "--off"]).0, 0);
    let off = said(&["outside", "--brief", "any"]);
    assert!(
        off.contains("does not look") && off.contains("spool outside --on"),
        "{off}"
    );
    // Agents read lines there, and a program that asks for JSON gets JSON.
    let whose = said(&["hands", "open", "Demo", "--json"]);
    assert_eq!(
        run(dir.path(), false, &["hands", "open", "Demo"]).1.trim(),
        whose
    );
}

#[test]
fn a_goal_with_two_spaces_between_its_sentences_can_be_read() {
    let dir = tempfile::tempdir().unwrap();
    let goal = "The report of the week leaves out the last day.  It should end with Sunday, and \
                count the hours up to midnight.  Keep every other number as it is.";
    small_factory(dir.path(), goal, "");
    run(
        dir.path(),
        true,
        &["queue", "add", "mission.json", "--id", "it"],
    );
    let (_, shown) = run(dir.path(), true, &["queue", "describe", "it"]);
    let lines = "
Goal      The report of the week leaves out the last day.  It should end with Sunday, and
          count the hours up to midnight.  Keep every other number as it is.
";
    assert!(shown.contains(lines), "{shown}");
    // It may be as long as this, and then two spaces can be anywhere.
    let long = "x".repeat(65_525) + "  ab cd ef";
    small_factory(dir.path(), &long, "");
    run(
        dir.path(),
        true,
        &["queue", "add", "mission.json", "--id", "long"],
    );
    let (code, shown) = run(dir.path(), true, &["queue", "describe", "long"]);
    assert!(
        code == 0 && shown.contains("ab cd ef\n"),
        "{code} {}",
        shown.len()
    );
}

#[test]
fn a_pool_and_a_mission_may_begin_with_a_byte_order_mark() {
    // Windows PowerShell begins each file with one.
    let dir = tempfile::tempdir().unwrap();
    let hash = |mark: &str| {
        small_factory(dir.path(), "Fix it.", mark);
        let (code, shown) = run(dir.path(), false, &["pool"]);
        assert_eq!(code, 0, "{shown}");
        let pool: Value = serde_json::from_str(&shown).unwrap();
        pool["pool_sha256"].as_str().unwrap().to_owned()
    };
    // It stays the same pool, so nothing that waits has to begin again.
    assert_eq!(hash(""), hash("\u{feff}"));
    let (code, said) = run(dir.path(), false, &["run", "mission.json", "--id", "now"]);
    assert_eq!(code, 0, "{said}");
    run(
        dir.path(),
        false,
        &["queue", "add", "mission.json", "--id", "it"],
    );
    let (code, said) = run(dir.path(), false, &["queue", "work"]);
    assert!(code == 0 && said.contains("\"verified\":1"), "{said}");
}

#[test]
fn every_command_that_takes_a_mission_names_a_missing_root() {
    let dir = tempfile::tempdir().unwrap();
    small_factory(dir.path(), "Fix it.", "");
    let path = dir.path().join("mission.json");
    let mission = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        mission.replace("\"root\":\".\"", "\"root\":\"gone\""),
    )
    .unwrap();
    for words in [&["plan"][..], &["queue", "inspect"]] {
        let (code, said) = run(dir.path(), true, &[words, &["mission.json"]].concat());
        assert_eq!(code, 2);
        assert!(said.starts_with("spool: root: cannot find "), "{said}");
    }
}

#[test]
fn a_new_job_an_empty_list_and_a_missing_file_say_what_to_do() {
    let dir = tempfile::tempdir().unwrap();
    let at = |name: &str| dir.path().join(name);
    let mission = json!({"version":1,"family":"fix","goal":"Fix it.","root":".","files":["a.txt"],
        "writable":["a.txt"],"verify":["false"],"budget":1,"timeout_ms":5000});
    let worker = json!({"group":"cpu","units":1,"context_bytes":8192,"command":["true"]});
    let pool = json!({"version":1,"default":"one","groups":{"cpu":{"billing":"local","slots":1,"limit":5}},
        "resources":{"one":worker},"actions":{"one":{"writer":"one"}}});
    fs::write(at("a.txt"), "a\n").unwrap();
    fs::write(at("mission.json"), mission.to_string()).unwrap();
    fs::write(at("pool.json"), pool.to_string()).unwrap();
    let run = |args: &[&str]| run(dir.path(), true, args);

    let add = |id| run(&["queue", "add", "mission.json", "--id", id]);
    let next = "`spool queue work --all-in --live` starts a shift.\n";
    assert_eq!(add("one"), (0, format!("one is in the queue. {next}")));
    // Who adds it again sees how far it is.
    let (code, again) = add("one");
    assert!(
        code == 0 && again.contains("Duplicate          yes\n"),
        "{again}"
    );
    run(&["queue", "pause"]);
    let (_, paused) = add("two");
    assert!(paused.contains("`spool queue resume`"), "{paused}");

    let (code, said) = run(&["improve", "run", "improve.json", "--plan"]);
    assert_eq!(code, 2);
    assert!(
        said.starts_with("spool: cannot find improve.json: "),
        "{said}"
    );

    let (code, off) = run(&["outside", "--off"]);
    assert_eq!(code, 0);
    assert_eq!(
        off,
        "Spool does not look. `spool outside --on` turns it on again.\n"
    );
}

#[test]
fn a_picture_leaves_the_terminal_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    run(dir.path(), false, &["up", "demo"]);
    for (key, code) in [("q", 0), ("\u{3}", -2)] {
        let out = Command::new("python3")
            .args(["-c", PICTURE, key, env!("CARGO_BIN_EXE_spool"), "activity"])
            .env("TERM", "xterm-256color")
            .env("LC_ALL", "en_US.UTF-8")
            .env("XDG_CONFIG_HOME", dir.path().join("config"))
            .env_remove("NO_COLOR")
            .env_remove("COLORTERM")
            .env_remove("WT_SESSION")
            .env_remove("CLAUDECODE")
            .env_remove("CODEX_SANDBOX")
            .env_remove("CODEX_THREAD_ID")
            .env_remove("GEMINI_CLI")
            .env_remove("CURSOR_AGENT")
            .env_remove("AI_AGENT")
            .current_dir(dir.path().join("demo"))
            .output()
            .unwrap();
        let errors = String::from_utf8_lossy(&out.stderr);
        let told: Value = serde_json::from_slice(&out.stdout).expect(&errors);
        let shown = told[0].as_str().unwrap();
        assert_eq!(
            (&told[1], &told[2]),
            (&json!(true), &json!(code)),
            "{shown}"
        );
        let (picture, after) = shown.split_once("\u{1b}[?1049l").unwrap();
        assert!(picture.starts_with("\u{1b}[?1049h\u{1b}[?25l"), "{picture}");
        assert!(picture.ends_with("\u{1b}[?7h\u{1b}[?25h"), "{picture}");
        assert!(
            picture.contains("No agent at work, 8 jobs passed"),
            "{picture}"
        );
        assert!(picture.contains("\u{1b}[38;5;"), "{picture}");
        // Whoever leaves finds the list below the command.
        assert_eq!(after.contains("Done lately"), key == "q", "{after}");
    }
}

#[test]
fn one_picture_goes_into_a_file_without_colors() {
    let dir = tempfile::tempdir().unwrap();
    run(dir.path(), false, &["up", "demo"]);
    let (code, shown) = run(&dir.path().join("demo"), false, &["activity", "--still"]);
    assert_eq!(code, 0, "{shown}");
    assert!(shown.contains("No agent at work, 8 jobs passed"), "{shown}");
    assert!(
        !shown.contains('\u{1b}') && shown.lines().count() == 36,
        "{shown}"
    );
}

#[test]
fn words_from_elsewhere_cannot_steer_the_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let worker = dir.path().join("worker.py");
    let edit = r#"print('{"brief":"","edits":{"code":"new \\u001b[8mhidden \\u202eback\\n"}}')"#;
    fs::write(&worker, edit).unwrap();
    let pool = json!({"version":1,"default":"solo","actions":{"solo":{"writer":"solo"}},
        "groups":{"here":{"billing":"local","slots":1,"limit":9}},
        "resources":{"solo":{"group":"here","units":1,"context_bytes":32768,"command":["python3","-I",worker]}}});
    let job = json!({"version":1,"family":"repair","goal":"Fix \u{1b}[2J\rthis.","root":".","files":["code"],
        "writable":["code"],"verify":["grep","-q","new","code"],"budget":1,"timeout_ms":30000});
    for (name, text) in [
        ("code", "old\r\n".into()),
        ("pool.json", pool.to_string()),
        ("job.json", job.to_string()),
        (
            "plan.json",
            json!({"version":1,"missions":["job.json"],"budget":1}).to_string(),
        ),
        ("odd.json", json!({"\u{1b}[2J\u{202e}":1}).to_string()),
    ] {
        fs::write(dir.path().join(name), text).unwrap();
    }
    let run = |terminal, args: &[&str]| run(dir.path(), terminal, args);
    let patch = ["patch", "job.json", "--id", "it"];
    let plan = ["queue", "advance", "plan.json", "--id", "it", "--patch"];
    for args in [
        &["run", "job.json", "--id", "it"][..],
        &plan[..5],
        &["queue", "work"],
        &plan[..5],
    ] {
        assert_eq!(run(false, args).0, 0);
    }
    let shown = "-old\n+new \u{fffd}[8mhidden \u{fffd}back\n";
    for (args, said) in [
        (
            &["queue", "describe", "seq-it-1"][..],
            "Fix \u{fffd}[2J\u{fffd}this.",
        ),
        (
            &["queue", "add", "odd.json", "--id", "odd"],
            "know `\u{fffd}[2J\u{fffd}`",
        ),
        (
            &["queue", "add", "odd.json", "--id", "odd", "--json"],
            "know `\\u001b[2J\u{fffd}`",
        ),
        (&patch, shown),
        (&plan, shown),
    ] {
        let (_, shown) = run(true, args);
        assert!(shown.contains(said), "{shown:?}");
    }
    // So does a program that reads the error.
    let (_, piped) = run(false, &["queue", "add", "odd.json", "--id", "odd"]);
    assert!(piped.contains("[2J\u{202e}`"), "{piped:?}");
    // Git needs every byte.
    for args in [&patch[..], &plan] {
        let (_, piped) = run(false, args);
        assert!(piped.contains("-old\r\n+new \u{1b}[8mhidden \u{202e}back\n"));
    }
}

#[test]
fn help_and_mistakes_lead_to_the_next_command() {
    let dir = tempfile::tempdir().unwrap();
    let run = |terminal, args: &[&str]| run(dir.path(), terminal, args);
    let json = |shown: &str| serde_json::from_str::<Value>(shown).unwrap();

    let (code, shown) = run(false, &["--help"]);
    assert_eq!(code, 0);
    assert!(
        shown.contains("\n\nStart:\n  up            Start here"),
        "{shown}"
    );
    assert!(shown.contains("\n\nFor programs:\n  schema  "), "{shown}");
    let (_, shown) = run(false, &["queue", "land", "--help"]);
    let read = "\n\nRead more:\n  spool docs queue#land-finished-changes-together\n";
    assert!(shown.ends_with(read), "{shown}");
    // A terminal gets no line that it would have to cut.
    let (_, shown) = run(true, &["run", "--help"]);
    for line in shown.lines() {
        let parts = line.split('\x1b').enumerate();
        let bare = parts.map(|(at, part)| match part.split_once('m') {
            Some((_, text)) if at > 0 => text,
            _ => part,
        });
        assert!(bare.collect::<String>().chars().count() <= 90, "{line}");
    }

    let next = |terminal, pool: &str| run(terminal, &["--pool", pool]);
    let (code, shown) = next(true, "pool.json");
    assert_eq!(code, 0, "{shown}");
    assert!(shown.contains("\n  spool up\n"), "{shown}");
    assert_eq!(json(&next(false, "pool.json").1)["next"], "spool up");
    // It names the agents that are installed, and so does the demo at its end.
    use std::os::unix::fs::PermissionsExt;
    let codex = dir.path().join("codex");
    fs::write(&codex, "#!/bin/sh\nexit 99\n").unwrap();
    fs::set_permissions(&codex, fs::Permissions::from_mode(0o755)).unwrap();
    let unexecutable = dir.path().join("grok");
    fs::write(&unexecutable, "#!/bin/sh\nexit 99\n").unwrap();
    fs::set_permissions(&unexecutable, fs::Permissions::from_mode(0o600)).unwrap();
    let relative = dir.path().join("relative-bin");
    fs::create_dir(&relative).unwrap();
    let claude = relative.join("claude");
    fs::write(&claude, "#!/bin/sh\nexit 99\n").unwrap();
    fs::set_permissions(&claude, fs::Permissions::from_mode(0o755)).unwrap();
    let search = std::env::join_paths([dir.path(), Path::new("relative-bin")]).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    for tool in ["git", "python3"] {
        let mut all = std::env::split_paths(&path).map(|dir| dir.join(tool));
        let real = all.find(|p| p.is_file()).unwrap();
        std::os::unix::fs::symlink(real, dir.path().join(tool)).unwrap();
    }
    for args in [&[][..], &["up", "first"]] {
        let mut spool = Command::new(env!("CARGO_BIN_EXE_spool"));
        let out = spool.args(args).env("PATH", &search);
        let out = out.current_dir(dir.path());
        let hello: Value = serde_json::from_slice(&out.output().unwrap().stdout).unwrap();
        let init = "\n  spool init factory --all-in --track codex --connect codex\n";
        let said = format!("{}\n", hello["summary"].as_str().unwrap());
        assert!(said.contains(init), "{said}");
    }
    fs::set_permissions(&codex, fs::Permissions::from_mode(0o600)).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .env("PATH", &search)
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(out.status.success());
    let hello: Value = serde_json::from_slice(&out.stdout).unwrap();
    let said = hello["summary"].as_str().unwrap();
    assert!(
        said.contains("Spool found no claude, codex, agy or grok"),
        "{said}"
    );
    assert!(!said.contains("--connect"), "{said}");
    assert_eq!(run(false, &["up", "demo"]).0, 0);
    let (code, shown) = next(true, "demo/pool.json");
    assert_eq!(code, 0, "{shown}");
    assert!(shown.contains("\nWorkers: 4. Jobs: none yet.\n"), "{shown}");
    assert_eq!(
        json(&next(false, "demo/pool.json").1)["next"],
        "spool status"
    );

    let (code, shown) = run(true, &["statu"]);
    let expected = "spool: there is no command statu. The closest is spool status.\n\n  \
                    spool status\n\nMore with spool status --help and spool docs protocol\n";
    assert_eq!((code, shown.as_str()), (2, expected));
    let (code, shown) = run(false, &["statu"]);
    assert_eq!(code, 2);
    assert_eq!(
        json(&shown),
        json!({"error": "there is no command statu", "closest": "spool status",
            "example": "spool status", "help": "spool status --help",
            "docs": "spool docs protocol"})
    );
    // A group alone shows a person what is in it. A program made a mistake.
    let (code, shown) = run(true, &["queue"]);
    assert_eq!(code, 2);
    assert!(
        shown.contains("Print the fingerprints of a mission"),
        "{shown}"
    );
    let (code, shown) = run(false, &["queue"]);
    assert_eq!(code, 2);
    let example = "spool queue add mission.json --id first";
    assert_eq!(json(&shown)["example"], example);
}

#[test]
fn a_mistyped_command_cannot_steer_the_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), true, &["\u{1b}[2J\u{202e}zzz"]);
    assert_eq!(code, 2, "{shown:?}");
    let said = "there is no command \u{fffd}[2J\u{fffd}zzz";
    assert!(shown.contains(said), "{shown:?}");
    assert!(!shown.contains(['\u{1b}', '\u{202e}']), "{shown:?}");
}

#[test]
fn an_option_that_only_spool_itself_uses_is_never_the_closest_one() {
    let dir = tempfile::tempdir().unwrap();
    let closest = |args: &[&str]| {
        let (code, shown) = run(dir.path(), false, args);
        assert_eq!(code, 2, "{shown}");
        serde_json::from_str::<Value>(&shown).unwrap()["closest"].clone()
    };
    // Before, each of these was told to take --kept, and a shift with that ends at once.
    for args in [
        &["queue", "work", "--all-in", "--live", "--keep"][..],
        &["team", "promote", "--id", "x", "--expect", "y"],
        &["team", "sharing", "all", "--expect", "1"],
    ] {
        assert_eq!(closest(args), Value::Null, "{args:?}");
    }
    assert_eq!(closest(&["queue", "work", "--lern"]), "--learn");
    assert_eq!(closest(&["queue", "work", "--all-inn"]), "--all-in");
}

#[test]
fn two_wrong_letters_in_a_command_still_lead_to_the_closest_one() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["statid"]);
    assert_eq!(code, 2);
    let wrong = serde_json::from_str::<Value>(&shown).unwrap();
    assert_eq!(wrong["closest"], "spool status");
    assert_eq!(wrong["example"], "spool status");
}

#[test]
fn a_mistake_in_an_option_shows_an_example_of_that_option() {
    let dir = tempfile::tempdir().unwrap();
    // Many examples of other team commands come before the first with it.
    let (code, shown) = run(dir.path(), false, &["team", "--expect-pool"]);
    assert_eq!(code, 2, "{shown}");
    let wrong = serde_json::from_str::<Value>(&shown).unwrap();
    let example = "spool team --expect-pool=DIGEST promote --id ask \
                   --mission mission.json --revision 1";
    assert_eq!(wrong["example"], example, "{shown}");
}

#[test]
fn without_an_agent_the_first_step_is_a_local_model() {
    let dir = tempfile::tempdir().unwrap();
    let mut spool = Command::new(env!("CARGO_BIN_EXE_spool"));
    let out = spool.env("PATH", dir.path()).current_dir(dir.path());
    let hello: Value = serde_json::from_slice(&out.output().unwrap().stdout).unwrap();
    let summary = hello["summary"].as_str().unwrap();
    let init = "\n  spool init factory --model qwen3:4b\n";
    assert!(summary.contains(init), "{hello}");
    assert!(summary.contains("Install one"), "{hello}");
    // Nothing that is not installed can be connected.
    assert!(!summary.contains("--connect"), "{hello}");
}

#[test]
fn the_demo_says_what_is_missing_without_git() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let mut python = std::env::split_paths(&path).map(|dir| dir.join("python3"));
    let python = python.find(|file| file.is_file()).unwrap();
    std::os::unix::fs::symlink(python, bin.join("python3")).unwrap();
    let mut spool = Command::new(env!("CARGO_BIN_EXE_spool"));
    let out = spool.args(["up", "demo"]).env("PATH", &bin);
    let out = out
        .env("XDG_CONFIG_HOME", dir.path().join("config"))
        .current_dir(dir.path())
        .output()
        .unwrap();
    let said = String::from_utf8(out.stdout).unwrap();
    let said: Value = serde_json::from_str(&said).unwrap();
    let said = said["summary"].as_str().unwrap();
    assert!(said.contains("The test passed.\n\nGit is not installed here."));
    assert!(!said.contains("The test passed:"), "{said}");
}

#[test]
fn fixed_routes_do_not_offer_all_in() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["experiment", "cycle"] {
        let (code, shown) = run(dir.path(), false, &[name, "--help"]);
        assert_eq!(code, 0, "{shown}");
        assert!(shown.contains("--live"), "{shown}");
        assert!(!shown.contains("--all-in"), "{shown}");
        // The parser refuses it before anything looks for a pool.
        let args = [name, "spec.json", "--out", "out", "--all-in"];
        let (code, shown) = run(dir.path(), false, &args);
        assert_eq!(code, 2, "{shown}");
        assert!(!shown.contains("cannot open pool.json"), "{shown}");
    }
}

#[test]
fn a_queue_that_waits_says_so_and_how_to_end_it() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let queue = |terminal, args: &[&str]| {
        let args = [&["--pool", "demo/pool.json", "queue"], args].concat();
        run(dir.path(), terminal, &args)
    };
    let shift = ["work", "--for-seconds", "1"];
    let (code, shown) = queue(true, &shift);
    assert_eq!(code, 0, "{shown}");
    let line = "Taking jobs for 1s. In another terminal, spool queue status shows them\n\
                and spool queue stop ends this after those that run.\n";
    assert!(shown.starts_with(line), "{shown}");
    // A program gets its answer and nothing else.
    let (_, shown) = queue(false, &shift);
    assert!(serde_json::from_str::<Value>(&shown).is_ok(), "{shown}");
    // A kept queue rests between two rounds, and this ends it all the same.
    let nothing = "No queue is running now. If spool service or spool improve was going to start \
                   one, it no longer does.\n";
    assert_eq!(queue(true, &["stop"]), (0, nothing.into()));
    // Nobody should learn only at the end of a long shift that a job is skipped. A step of
    // a plan is, because it was approved for the pool as it was.
    let (code, shown) = queue(false, &["add", "demo/next/mission.json", "--id", "early"]);
    assert_eq!(code, 0, "{shown}");
    let receipt = dir.path().join("demo/.spool/queue/jobs/early/receipt.json");
    let mut job: Value = serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
    job["plan"] = json!("steps");
    fs::write(&receipt, job.to_string()).unwrap();
    let pool = dir.path().join("demo/pool.json");
    let mut edited: Value = serde_json::from_slice(&fs::read(&pool).unwrap()).unwrap();
    edited["groups"]["cpu"]["limit"] = json!(99);
    fs::write(&pool, edited.to_string()).unwrap();
    let (_, shown) = queue(true, &shift);
    let note = "Some plans, finds or team messages are skipped, because they were approved for \
                the pool\nas it was. Approve them again, or undo the edit.\n";
    assert!(shown.starts_with(&format!("{line}{note}")), "{shown}");
}

#[test]
fn who_works_and_for_how_much_is_for_a_person_to_choose() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let home = tempfile::tempdir().unwrap();
    let agent = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_spool"))
            .args(["--pool", "demo/pool.json", "pool"])
            .args(args)
            .current_dir(dir.path())
            .env("HOME", home.path())
            .env("XDG_CONFIG_HOME", home.path().join("config"))
            .env("SPOOL_WORKER", "1")
            .output()
            .unwrap()
    };
    let shown = agent(&[]);
    let pool: Value = serde_json::from_slice(&shown.stdout).unwrap();
    let id = pool["resources"]
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap();
    // Anybody can stop something.
    assert!(agent(&["--off", id]).status.success());
    for args in [
        &["--on", id][..],
        &["--use", "all"],
        &["--connect", "grok"],
        &["--trust", "safe"],
    ] {
        let out = agent(args);
        let why = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?} {why}");
        assert!(why.contains("for a person"), "{args:?} {why}");
    }
    // Whether updates are trusted is no secret.
    let told: Value = serde_json::from_slice(&agent(&["--trust-policy"]).stdout).unwrap();
    assert_eq!(told["auto_trust_safe_updates"], false);
    let after: Value = serde_json::from_slice(&agent(&[]).stdout).unwrap();
    assert_eq!(after["ledger"]["off"], json!([id]), "{after}");
}

#[test]
fn a_worker_cannot_be_switched_off_and_on_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let pool = |args: &[&str]| {
        let args = [&["--pool", "demo/pool.json", "pool"], args].concat();
        let (code, shown) = run(dir.path(), false, &args);
        (code, serde_json::from_str::<Value>(&shown).unwrap())
    };
    let (code, before) = pool(&[]);
    assert_eq!(code, 0, "{before}");
    let workers = before["resources"].as_object().unwrap();
    let id = workers.keys().next().unwrap().as_str();

    let (code, shown) = pool(&["--off", id, "--on", id]);
    assert_eq!(code, 2, "{shown}");
    let expected = format!("cannot switch {id} both off and on");
    assert_eq!(shown["error"], expected.as_str());
    // A refused command changes nothing.
    assert_eq!(pool(&[]).1["ledger"]["off"], before["ledger"]["off"]);
}

#[test]
fn a_long_report_is_one_write() {
    // Each write to this socket is a message of its own.
    let (ours, theirs) = std::os::unix::net::UnixDatagram::pair().unwrap();
    let done = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["schema", "observation"])
        .stdout(std::os::fd::OwnedFd::from(theirs))
        .status();
    assert!(done.unwrap().success());
    let mut message = [0; 4096];
    let size = ours.recv(&mut message).unwrap();
    serde_json::from_slice::<Value>(&message[..size]).unwrap();
    assert!(size > 1024, "a short report proves nothing");
}

#[test]
fn a_reader_that_left_does_not_fail_the_command() {
    let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
    drop(ours);
    let done = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["schema", "observation"])
        .stdout(std::os::fd::OwnedFd::from(theirs))
        .output()
        .unwrap();
    let error = String::from_utf8(done.stderr).unwrap();
    assert_eq!((done.status.code(), error.as_str()), (Some(0), ""));
}

#[test]
fn a_reader_that_left_ends_a_watch_without_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    // The first report meets a reader that is already gone.
    let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
    drop(ours);
    let done = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["--pool", "demo/pool.json", "usage", "--watch", "60"])
        .env("XDG_CONFIG_HOME", dir.path().join("config"))
        .current_dir(dir.path())
        .stdout(std::os::fd::OwnedFd::from(theirs))
        .output()
        .unwrap();
    let error = String::from_utf8(done.stderr).unwrap();
    assert_eq!((done.status.code(), error.as_str()), (Some(0), ""));
}

#[test]
fn a_watch_writes_one_line_per_json_report() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let (mut ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
    let mut watch = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["--pool", "demo/pool.json", "usage", "--watch", "60"])
        .env("XDG_CONFIG_HOME", dir.path().join("config"))
        .current_dir(dir.path())
        .stdout(std::os::fd::OwnedFd::from(theirs))
        .spawn()
        .unwrap();
    use std::io::Read;
    ours.set_read_timeout(Some(std::time::Duration::from_secs(1)))
        .unwrap();
    let mut report = Vec::new();
    let mut byte = [0];
    while ours.read(&mut byte).unwrap() == 1 {
        if byte[0] == b'\n' {
            break;
        }
        report.push(byte[0]);
    }
    serde_json::from_slice::<Value>(&report).unwrap();
    let extra = ours.read(&mut byte).unwrap_or(0);
    watch.kill().unwrap();
    watch.wait().unwrap();
    assert_eq!(extra, 0, "the report is followed by more output");
}

#[test]
fn a_watch_table_report_ends_with_a_blank_line() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let (mut ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
    let mut watch = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args([
            "--pool",
            "demo/pool.json",
            "usage",
            "--watch",
            "60",
            "--table",
        ])
        .env("XDG_CONFIG_HOME", dir.path().join("config"))
        .current_dir(dir.path())
        .stdout(std::os::fd::OwnedFd::from(theirs))
        .spawn()
        .unwrap();
    use std::io::Read;
    ours.set_read_timeout(Some(std::time::Duration::from_secs(1)))
        .unwrap();
    let mut report = Vec::new();
    let mut chunk = [0; 4096];
    while let Ok(read) = ours.read(&mut chunk) {
        if read == 0 {
            break;
        }
        report.extend_from_slice(&chunk[..read]);
        if report.ends_with(b"\n\n") {
            break;
        }
    }
    watch.kill().unwrap();
    watch.wait().unwrap();
    let shown = String::from_utf8(report).unwrap();
    assert!(shown.ends_with("\n\n"), "{shown:?}");
}

#[test]
fn a_mistake_with_a_closed_error_stream_still_returns_the_error_code() {
    let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
    drop(ours);
    let done = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["statu"])
        .stderr(std::os::fd::OwnedFd::from(theirs))
        .output()
        .unwrap();
    assert_eq!(done.status.code(), Some(2));
}

#[test]
fn activity_says_when_a_run_cannot_be_read_or_is_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), true, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let mut folders = vec![dir.path().to_path_buf()];
    let mut runs = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                if path.file_name() == Some(std::ffi::OsStr::new("runs")) {
                    runs.push(path.clone());
                }
                folders.push(path);
            }
        }
    }
    assert!(!runs.is_empty(), "the demo made no runs");
    for folder in runs {
        let bad = folder.join("bad");
        fs::create_dir_all(&bad).unwrap();
        fs::write(bad.join("record.json"), "{").unwrap();
        // An older record that is larger than one scan may read.
        let big = folder.join("big");
        fs::create_dir_all(&big).unwrap();
        let file = fs::File::create(big.join("record.json")).unwrap();
        file.set_len(64 * 1024 * 1024 + 1).unwrap();
        let older = std::time::SystemTime::now() - std::time::Duration::from_secs(1800);
        file.set_modified(older).unwrap();
        let oldest = std::time::SystemTime::now() - std::time::Duration::from_secs(1860);
        let at = oldest
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let events = json!([
            {"event":"dispatch","at":at,"detail":{"step":1,"role":"writer","workers":["a"]}},
            {"event":"reply","at":at,"detail":{"step":1,"worker":"a","elapsed_ms":0}},
        ]);
        let record = json!({
            "id":"q-old","input_sha256":"","pool_sha256":"","policy_sha256":"","action":"",
            "status":"running","units":1,"events":events,"candidate_sha256":null,"replies":{}
        });
        let old = folder.join("old");
        fs::create_dir_all(&old).unwrap();
        let path = old.join("record.json");
        fs::write(&path, record.to_string()).unwrap();
        let file = fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(oldest).unwrap();
    }
    let pool = dir.path().join("demo").join("pool.json");
    let pool = ["--pool", pool.to_str().unwrap()];
    let with = |args: &[&'static str]| [&pool[..], args].concat();
    let (code, shown) = run(dir.path(), true, &with(&["activity"]));
    assert_eq!(code, 0, "{shown}");
    assert!(shown.contains("Unreadable runs"), "{shown}");
    assert!(shown.contains("Older runs"), "{shown}");
    let (code, piped) = run(dir.path(), false, &with(&["activity", "--all"]));
    assert_eq!(code, 0, "{piped}");
    let report: Value = serde_json::from_str(&piped).unwrap();
    let old = report["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["run"] == "q-old")
        .unwrap_or_else(|| panic!("{piped}"));
    assert_eq!(old["calls"][0]["outcome"], "replied");
    assert_eq!(report["unreadable"].as_u64(), Some(2), "{report}");
}

#[test]
fn runs_that_are_too_large_use_nothing_of_the_scan_limit() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let activity = || {
        let args = ["--pool", "demo/pool.json", "activity", "--all"];
        let (code, shown) = run(dir.path(), false, &args);
        assert_eq!(code, 0, "{shown}");
        serde_json::from_str::<Value>(&shown).unwrap()
    };
    let before = activity();
    assert!(!before["runs"].as_array().unwrap().is_empty(), "{before}");
    let mut folders = vec![dir.path().to_path_buf()];
    let mut runs = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            }
        }
        if folder.ends_with("runs") {
            runs.push(folder);
        }
    }
    // The newest four together are exactly as large as one scan may read.
    for folder in &runs {
        for n in 0..4 {
            let big = folder.join(format!("big-{n}"));
            fs::create_dir_all(&big).unwrap();
            let file = fs::File::create(big.join("record.json")).unwrap();
            file.set_len(16 * 1024 * 1024).unwrap();
        }
    }
    let after = activity();
    assert_eq!(after["unreadable"], 4, "{after}");
    assert_eq!(after["truncated"], false, "{after}");
    assert_eq!(after["runs"], before["runs"]);
    for folder in &runs {
        for n in 4..500 {
            let big = folder.join(format!("big-{n}"));
            fs::create_dir_all(&big).unwrap();
            let file = fs::File::create(big.join("record.json")).unwrap();
            file.set_len(16 * 1024 * 1024).unwrap();
        }
    }
    let crowded = activity();
    assert_eq!(crowded["unreadable"], 500, "{crowded}");
    assert_eq!(crowded["truncated"], false, "{crowded}");
    assert_eq!(crowded["runs"], before["runs"]);
}

#[test]
fn activity_says_why_the_last_failed_call_ended_and_where_to_look() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let mut folders = vec![dir.path().to_path_buf()];
    let mut runs = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            }
        }
        if folder.ends_with("runs") {
            runs.push(folder);
        }
    }
    assert!(!runs.is_empty(), "the demo made no runs");
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 2;
    for folder in runs {
        for n in 0..10 {
            let worker = format!("w{n}");
            let id = format!("q-slow-{n}");
            let slow = folder.join(&id);
            let events = json!([
                {"event":"dispatch","at":at,
                    "detail":{"step":1,"role":"writer","workers":[worker.clone()]}},
                {"event":"worker_stopped","at":at,
                    "detail":{"step":1,"worker":worker,"elapsed_ms":0,"stage":"deadline"}},
            ]);
            let record = json!({
                "id":id,"input_sha256":"","pool_sha256":"","policy_sha256":"","action":"",
                "status":"running","units":1,"events":events,"candidate_sha256":null,"replies":{}
            });
            fs::create_dir_all(&slow).unwrap();
            fs::write(slow.join("record.json"), record.to_string()).unwrap();
        }
    }
    // The demo has more calls than a short list, and they can end in the same second.
    let args = ["--pool", "demo/pool.json", "activity", "--all"];
    let (code, shown) = run(dir.path(), true, &args);
    assert_eq!(code, 0, "{shown}");
    let told = "w9: it ran out of time (see spool status q-slow-9)";
    assert!(shown.contains(told), "{shown}");
    let reasons = shown.matches("it ran out of time").count();
    assert!(reasons >= 10, "{shown}");
}

#[test]
fn an_answer_that_is_missing_or_unknown_shows_which_there_are() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let inbox = |args: &[&str]| {
        let args = [&["--pool", "demo/pool.json"], args].concat();
        run(dir.path(), true, &args)
    };
    let ask = [
        "ask",
        "Which name?",
        "--choice",
        "quiet",
        "--from",
        "builder",
    ];
    assert_eq!(inbox(&ask).0, 0);
    let list = run(dir.path(), false, &["--pool", "demo/pool.json", "inbox"]);
    let list: Value = serde_json::from_str(&list.1).unwrap();
    let id = list["entries"][0]["id"].as_str().unwrap();
    // Without an answer it used to wait for JSON and say nothing.
    let (code, shown) = inbox(&["inbox", "answer", id]);
    assert_eq!(code, 2, "{shown}");
    let ways = "choose an answer: 1 (quiet), 2 (You decide), your own words in quotes";
    assert!(shown.contains(ways), "{shown}");
    let (code, shown) = inbox(&["inbox", "answer", "question-0", "1"]);
    assert_eq!(code, 2, "{shown}");
    let none = "nothing waits as question-0. `spool inbox` shows what does";
    assert!(shown.contains(none), "{shown}");

    // What was turned off is still there to be turned on.
    assert_eq!(inbox(&["inbox", "always", "held"]).0, 0);
    let (_, shown) = inbox(&["inbox", "always"]);
    assert!(shown.contains("inbox always held --off  "), "{shown}");
    assert_eq!(inbox(&["inbox", "always", "held", "--off"]).0, 0);
    let (_, shown) = inbox(&["inbox", "always"]);
    assert!(shown.contains("inbox always held      "), "{shown}");
}

#[test]
fn removing_a_name_that_was_not_added_shows_which_can_be_removed() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let words = |args: &[&str]| {
        let args = [&["--pool", "demo/pool.json", "words"], args].concat();
        run(dir.path(), false, &args)
    };
    let (code, shown) = words(&["remove", "Github"]);
    assert_eq!(code, 2, "{shown}");
    let none = "you have not added Github. Names you can remove: none.";
    assert!(shown.contains(none), "{shown}");

    let (code, shown) = words(&["add", "GitHub", "--heard", "git hub"]);
    assert_eq!(code, 0, "{shown}");
    let (code, shown) = words(&["remove", "Github"]);
    assert_eq!(code, 2, "{shown}");
    assert!(shown.contains("Names you can remove: GitHub."), "{shown}");
    assert!(shown.contains("your Lexicon or this project"), "{shown}");
    // The name as the message has it works.
    let (code, shown) = words(&["remove", "GitHub"]);
    assert_eq!(code, 0, "{shown}");
}

#[test]
fn a_closed_error_stream_still_returns_the_error_code() {
    let dir = tempfile::tempdir().unwrap();
    let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
    drop(ours);
    let done = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["pool"])
        .current_dir(dir.path())
        .stderr(std::os::fd::OwnedFd::from(theirs))
        .output()
        .unwrap();
    assert_eq!(done.status.code(), Some(2));
}

#[test]
fn the_docs_are_markdown_in_a_pipe_words_in_a_terminal_and_json_if_asked() {
    let dir = tempfile::tempdir().unwrap();
    let run = |terminal, args: &[&str]| run(dir.path(), terminal, args);
    let json = |shown: &str| serde_json::from_str::<Value>(shown).unwrap();

    let (code, page) = run(false, &["docs", "queue#keep-it-running"]);
    assert_eq!(code, 0, "{page}");
    assert!(page.starts_with("## Keep it running\n\n"), "{page}");
    assert!(page.contains("\n```sh\nspool "), "{page}");
    let (_, shown) = run(true, &["docs", "queue#keep-it-running"]);
    let words = shown.contains("Keep it running") && !shown.contains("## ");
    assert!(words, "{shown}");
    assert!(shown.contains("\n  spool "), "{shown}");
    assert!(!shown.contains("```"), "{shown}");
    let (_, data) = run(true, &["docs", "queue#keep-it-running", "--json"]);
    assert_eq!(json(&data)["text"], page);

    // A person and an agent get the same list.
    let (_, list) = run(false, &["docs"]);
    assert!(list.starts_with("Start:\n  start         "), "{list}");
    let (_, data) = run(false, &["docs", "--json"]);
    assert_eq!(json(&data)["groups"][0]["pages"][0]["page"], "start");

    // What it finds is a matter of the pages. A test in `src/docs.rs` asks them.
    let (_, found) = run(false, &["docs", "--find", "free", "claude", "reset"]);
    assert!(found.contains("\n\nFrom `spool docs "), "{found}");
    assert!(found.contains("\n## Commands\n\n- `spool "), "{found}");

    let (code, wrong) = run(false, &["docs", "nothing"]);
    assert_eq!(code, 2);
    let said = "there is no page called nothing. `spool docs` lists them";
    assert!(json(&wrong)["error"].as_str().unwrap().starts_with(said));
}

#[test]
fn the_changelog_starts_after_the_version_that_worked_here_before() {
    let dir = tempfile::tempdir().unwrap();
    let ask = |args: &[&str]| run(dir.path(), false, args).1;
    let heads = |text: &str| -> Vec<String> {
        let heads = text.lines().filter_map(|line| line.strip_prefix("## v"));
        heads
            .map(|head| head.split(' ').next().unwrap().into())
            .collect()
    };
    let json = |shown: &str| serde_json::from_str::<Value>(shown).unwrap();
    let all = heads(&ask(&["changelog", "--all"]));
    assert!(all.ends_with(&["0.1.10".into(), "0.1.9".into(), "0.1.8".into()]));
    // Nobody knows which one was here.
    let first = ask(&["changelog"]);
    assert_eq!(heads(&first), all[..1]);
    assert!(
        first.ends_with("\nEvery version: `spool changelog --all`\n"),
        "{first}"
    );
    assert_eq!(heads(&ask(&["changelog", "v0.1.9"])), ["0.1.9"]);
    let wrong = json(&ask(&["changelog", "0.1"]))["error"].to_string();
    assert!(
        wrong.contains("the changelog has no 0.1. It has "),
        "{wrong}"
    );

    // A factory that works notes the version.
    let file = dir.path().join("config/spool/version.json");
    assert_eq!(
        run(dir.path(), false, &["init", "team", "--model", "tiny"]).0,
        0
    );
    let now = env!("CARGO_PKG_VERSION");
    let noted = || json(&fs::read_to_string(&file).unwrap());
    assert_eq!(noted(), json!({"now": now, "before": null}));
    // This is what an older one left behind.
    fs::write(&file, r#"{"now":"0.1.8","before":"0.1.7"}"#).unwrap();
    let since = json(&ask(&["changelog", "--json"]));
    assert_eq!(since["before"], "0.1.8");
    assert_eq!(since["releases"].as_array().unwrap().len(), all.len() - 1);
    assert_eq!(since["older"], 1);
    assert_eq!(
        run(dir.path(), false, &["init", "other", "--model", "tiny"]).0,
        0
    );
    assert_eq!(noted(), json!({"now": now, "before": "0.1.8"}));
}

#[test]
fn an_unclosed_call_before_a_new_dispatch_is_marked_lost() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let mut folders = vec![dir.path().to_path_buf()];
    let mut runs = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            }
        }
        if folder.ends_with("runs") {
            runs.push(folder);
        }
    }
    assert!(!runs.is_empty(), "the demo made no runs");
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let events = json!([
        {"event":"dispatch","at":at - 60,"detail":{"step":1,"role":"writer","workers":["a"]}},
        {"event":"dispatch","at":at,"detail":{"step":2,"role":"writer","workers":["b"]}},
    ]);
    let record = json!({
        "id":"q-live","input_sha256":"","pool_sha256":"","policy_sha256":"","action":"",
        "status":"running","units":1,"events":events,"candidate_sha256":null,"replies":{}
    });
    let mut locks = Vec::new();
    for folder in runs {
        let live = folder.join("q-live");
        fs::create_dir_all(&live).unwrap();
        fs::write(live.join("record.json"), record.to_string()).unwrap();
        let lock = fs::File::create(live.join("lock")).unwrap();
        lock.lock().unwrap();
        locks.push(lock);
    }
    let args = ["--pool", "demo/pool.json", "activity", "--all"];
    let (code, piped) = run(dir.path(), false, &args);
    assert_eq!(code, 0, "{piped}");
    let report: Value = serde_json::from_str(&piped).unwrap();
    let live = report["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["run"] == "q-live")
        .unwrap_or_else(|| panic!("{piped}"));
    let calls = live["calls"].as_array().unwrap();
    assert_eq!(calls[0]["worker"], "a");
    assert_eq!(calls[0]["outcome"], "lost");
    assert_eq!(calls[0]["end"], at - 60);
    assert_eq!(calls[0]["why"], "Spool went on without its answer");
    assert_eq!(calls[1]["worker"], "b");
    assert_eq!(calls[1]["outcome"], "working");
    assert!(calls[1]["end"].is_null());
    drop(locks);

    let (code, piped) = run(dir.path(), false, &args);
    assert_eq!(code, 0, "{piped}");
    let report: Value = serde_json::from_str(&piped).unwrap();
    let live = report["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["run"] == "q-live")
        .unwrap_or_else(|| panic!("{piped}"));
    assert_eq!(live["status"], "interrupted");
    assert_eq!(live["calls"][1]["outcome"], "lost");
    assert_eq!(live["calls"][1]["why"], "nobody is working on it");
    let (code, shown) = run(dir.path(), true, &args);
    assert_eq!(code, 0, "{shown}");
    let told = "b: nobody is working on it (see spool status q-live)";
    assert!(shown.contains(told), "{shown}");
}

#[test]
fn changelog_rejects_malformed_versions() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["changelog", "0.1.9.foo"]);
    assert_eq!(code, 2, "{shown}");
    let wrong = serde_json::from_str::<Value>(&shown).unwrap()["error"].to_string();
    assert!(
        wrong.contains("the changelog has no 0.1.9.foo. It has "),
        "{wrong}"
    );
    let (code, shown) = run(dir.path(), false, &["changelog", "0.01.9"]);
    assert_eq!(code, 2, "{shown}");
    let wrong = serde_json::from_str::<Value>(&shown).unwrap()["error"].to_string();
    assert!(
        wrong.contains("the changelog has no 0.01.9. It has "),
        "{wrong}"
    );
    let file = dir.path().join("config/spool/version.json");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, r#"{"now":"bad","before":null}"#).unwrap();
    let (code, shown) = run(dir.path(), false, &["changelog", "--json"]);
    assert_eq!(code, 0, "{shown}");
    let report = serde_json::from_str::<Value>(&shown).unwrap();
    assert_eq!(report["releases"].as_array().unwrap().len(), 1, "{report}");
}

#[test]
fn the_changelog_says_when_it_cannot_read_which_version_worked_here_before() {
    let dir = tempfile::tempdir().unwrap();
    let (code, first) = run(dir.path(), false, &["changelog"]);
    assert_eq!(code, 0, "{first}");
    let said = "so nobody knows which version worked here before.\n";
    // No file is a first start, and that is not worth a word.
    assert!(!first.contains(said), "{first}");
    let (_, shown) = run(dir.path(), false, &["changelog", "--json"]);
    assert_eq!(
        serde_json::from_str::<Value>(&shown).unwrap()["unreadable"],
        Value::Null
    );
    // One that a computer stopped in the middle of a write.
    let file = dir.path().join("config/spool/version.json");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, r#"{"now":"0.1.8","bef"#).unwrap();
    let (code, shown) = run(dir.path(), false, &["changelog"]);
    assert_eq!(code, 0, "{shown}");
    assert!(shown.contains("spool cannot read "), "{shown}");
    assert!(shown.contains(said), "{shown}");
    let all = "Every version: `spool changelog --all`\n";
    assert!(shown.ends_with(all), "{shown}");
    let (code, shown) = run(dir.path(), true, &["changelog"]);
    assert_eq!(code, 0, "{shown}");
    assert!(shown.contains("spool cannot read"), "{shown}");
    // A program learns it too.
    let (_, shown) = run(dir.path(), false, &["changelog", "--json"]);
    let report: Value = serde_json::from_str(&shown).unwrap();
    let path = report["unreadable"].as_str().unwrap();
    assert!(path.ends_with("version.json"), "{report}");
    assert_eq!(report["before"], Value::Null);
}

#[test]
fn blank_lines_and_comments_in_lexicon_are_not_aliases() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let lexicon = dir.path().join("config/lexicon/lexicon.yaml");
    fs::create_dir_all(lexicon.parent().unwrap()).unwrap();
    fs::write(
        &lexicon,
        "- canonical: Ashlr.AI\n  aliases:\n    - ashler ai\n    # a note\n    - # another note\n\n- canonical: GitHub\n",
    )
    .unwrap();
    let words = |args: &[&str]| {
        let args = [&["--pool", "demo/pool.json", "words"], args].concat();
        let (code, shown) = run(dir.path(), false, &args);
        assert_eq!(code, 0, "{shown}");
        serde_json::from_str::<Value>(&shown).unwrap()
    };
    let list = words(&[]);
    assert_eq!(list["names"]["Ashlr.AI"], json!(["ashler ai"]));
    let fixed = words(&["fix", "ask ashler ai - now"]);
    assert_eq!(fixed["text"], "ask Ashlr.AI - now");
}

#[test]
fn empty_lexicon_entries_do_not_erase_words() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let lexicon = dir.path().join("config/lexicon/lexicon.yaml");
    fs::create_dir_all(lexicon.parent().unwrap()).unwrap();
    fs::write(
        &lexicon,
        "- canonical:\n  aliases:\n    - orphan\n- canonical: Ashlr.AI\n  aliases:\n    - \"\"\n    - ashler ai\n",
    )
    .unwrap();
    let words = |args: &[&str]| {
        let args = [&["--pool", "demo/pool.json", "words"], args].concat();
        let (code, shown) = run(dir.path(), false, &args);
        assert_eq!(code, 0, "{shown}");
        serde_json::from_str::<Value>(&shown).unwrap()
    };
    let list = words(&[]);
    assert!(list["names"].get("").is_none(), "{list}");
    assert_eq!(list["names"]["Ashlr.AI"], json!(["ashler ai"]));
    let fixed = words(&["fix", "ask orphan and ashler ai"]);
    assert_eq!(fixed["text"], "ask orphan and Ashlr.AI");
}

#[test]
fn a_broken_pool_symlink_is_reported_as_an_error() {
    let dir = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink("missing.json", dir.path().join("pool.json")).unwrap();
    let (code, shown) = run(dir.path(), false, &[]);
    assert_eq!(code, 2, "{shown}");
    let wrong = serde_json::from_str::<Value>(&shown).unwrap();
    let error = wrong["error"].as_str().unwrap();
    assert!(error.contains("pool.json"), "{error}");
}

#[test]
fn a_broken_version_symlink_is_reported_as_unreadable_in_changelog() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("config/spool/version.json");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink("missing.json", &file).unwrap();
    let (code, shown) = run(dir.path(), false, &["changelog"]);
    assert_eq!(code, 0, "{shown}");
    assert!(shown.contains("spool cannot read "), "{shown}");
    assert!(
        shown.contains("so nobody knows which version worked here before.\n"),
        "{shown}"
    );
    let (code, shown) = run(dir.path(), false, &["changelog", "--json"]);
    assert_eq!(code, 0, "{shown}");
    let report: Value = serde_json::from_str(&shown).unwrap();
    let path = report["unreadable"].as_str().unwrap();
    assert!(path.ends_with("version.json"), "{report}");
}

#[test]
fn a_version_symlink_is_neither_read_nor_written() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("elsewhere.json");
    let said = r#"{"now":"0.1.8","before":null}"#;
    fs::write(&target, said).unwrap();
    let file = dir.path().join("config/spool/version.json");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&target, &file).unwrap();
    let (code, shown) = run(dir.path(), false, &["changelog", "--json"]);
    assert_eq!(code, 0, "{shown}");
    let report: Value = serde_json::from_str(&shown).unwrap();
    assert_eq!(report["before"], Value::Null);
    assert!(
        report["unreadable"]
            .as_str()
            .unwrap()
            .ends_with("version.json")
    );
    assert_eq!(
        run(dir.path(), false, &["init", "team", "--model", "tiny"]).0,
        0
    );
    assert_eq!(fs::read_to_string(&target).unwrap(), said);
}

#[test]
fn a_broken_words_symlink_is_reported_as_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let file = dir.path().join("config/spool/words.json");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink("missing.json", &file).unwrap();
    let (code, shown) = run(dir.path(), false, &["--pool", "demo/pool.json", "words"]);
    assert_eq!(code, 2, "{shown}");
    let wrong = serde_json::from_str::<Value>(&shown).unwrap();
    let error = wrong["error"].as_str().unwrap();
    assert!(error.contains("words.json"), "{error}");
}

#[test]
fn a_words_symlink_is_neither_read_nor_written() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let target = dir.path().join("elsewhere.json");
    fs::write(&target, "{}").unwrap();
    let file = dir.path().join("config/spool/words.json");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&target, &file).unwrap();
    let words = |args: &[&str]| {
        let args = [&["--pool", "demo/pool.json", "words"], args].concat();
        run(dir.path(), false, &args)
    };
    let (code, shown) = words(&[]);
    assert_eq!(code, 2, "{shown}");
    assert!(shown.contains("cannot read"), "{shown}");
    assert!(shown.contains("words.json"), "{shown}");
    let (code, shown) = words(&["add", "GitHub", "--heard", "git hub"]);
    assert_eq!(code, 2, "{shown}");
    assert_eq!(fs::read_to_string(&target).unwrap(), "{}");
}

#[test]
fn a_words_path_that_cannot_be_read_is_reported_as_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let config = dir.path().join("config");
    fs::create_dir_all(&config).unwrap();
    let spool_home = config.join("spool");
    if spool_home.is_dir() {
        fs::remove_dir_all(&spool_home).unwrap();
    }
    fs::write(&spool_home, "not a folder").unwrap();
    let args = ["--pool", "demo/pool.json", "words"];
    let (code, shown) = run(dir.path(), false, &args);
    assert_eq!(code, 2, "{shown}");
    let wrong = serde_json::from_str::<Value>(&shown).unwrap();
    let error = wrong["error"].as_str().unwrap();
    assert!(error.contains("cannot read"), "{error}");
    assert!(error.contains("words.json"), "{error}");
}

#[test]
fn a_dot_or_underscore_is_not_a_space_between_words() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let words = |args: &[&str]| {
        let args = [&["--pool", "demo/pool.json", "words"], args].concat();
        let (code, shown) = run(dir.path(), false, &args);
        assert_eq!(code, 0, "{shown}");
        serde_json::from_str::<Value>(&shown).unwrap()
    };
    words(&["add", "GitHub", "--heard", "git hub"]);
    words(&["add", "fix-auth", "--heard", "fix auth"]);
    let fixed = words(&["fix", "see git.hub and fix_auth, then git hub"]);
    assert_eq!(fixed["text"], "see git.hub and fix_auth, then GitHub");
}

#[test]
fn added_spaces_do_not_keep_four_words_from_becoming_a_name() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let words = |args: &[&str]| {
        let args = [&["--pool", "demo/pool.json", "words"], args].concat();
        let (code, shown) = run(dir.path(), false, &args);
        assert_eq!(code, 0, "{shown}");
        serde_json::from_str::<Value>(&shown).unwrap()
    };
    words(&["add", "LongName", "--heard", "one two three four"]);
    let fixed = words(&["fix", "ask one  two three four  now"]);
    assert_eq!(fixed["text"], "ask LongName  now");
}

#[test]
fn a_plain_name_written_as_one_word_is_heard_in_several_words() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let words = |args: &[&str]| {
        let args = [&["--pool", "demo/pool.json", "words"], args].concat();
        let (code, shown) = run(dir.path(), false, &args);
        assert_eq!(code, 0, "{shown}");
        serde_json::from_str::<Value>(&shown).unwrap()
    };
    words(&["add", "fixauth", "--heard", "fix auth"]);
    let fixed = words(&["fix", "please fix auth now"]);
    assert_eq!(fixed["text"], "please fixauth now");
    let fixed = words(&["fix", "Fixauth is a word"]);
    assert_eq!(fixed["text"], "Fixauth is a word");
    words(&["add", "fix2", "--heard", "fix two"]);
    let fixed = words(&["fix", "Fix2 is a word and fix two"]);
    assert_eq!(fixed["text"], "Fix2 is a word and fix2");
}

#[test]
fn a_trailing_slash_in_origin_url_still_names_the_project() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let demo = dir.path().join("demo");
    for args in [
        &["init", "-q"][..],
        &[
            "config",
            "remote.origin.url",
            "https://example.com/org/my-project/",
        ],
    ] {
        let status = Command::new("git")
            .args(args)
            .current_dir(&demo)
            .status()
            .unwrap();
        assert!(status.success());
    }
    let words = |args: &[&str]| {
        let args = [&["--pool", "demo/pool.json", "words"], args].concat();
        let (code, shown) = run(dir.path(), false, &args);
        assert_eq!(code, 0, "{shown}");
        serde_json::from_str::<Value>(&shown).unwrap()
    };
    let list = words(&[]);
    assert!(list["names"].get("my-project").is_some(), "{list}");
    let fixed = words(&["fix", "open my project"]);
    assert_eq!(fixed["text"], "open my-project");
}

#[test]
fn bare_list_markers_in_lexicon_are_not_aliases() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let lexicon = dir.path().join("config/lexicon/lexicon.yaml");
    fs::create_dir_all(lexicon.parent().unwrap()).unwrap();
    fs::write(
        &lexicon,
        "- canonical: Ashlr.AI\n  aliases:\n    -\n    - ashler ai\n",
    )
    .unwrap();
    let args = ["--pool", "demo/pool.json", "words"];
    let (code, shown) = run(dir.path(), false, &args);
    assert_eq!(code, 0, "{shown}");
    let list: Value = serde_json::from_str(&shown).unwrap();
    assert_eq!(list["names"]["Ashlr.AI"], json!(["ashler ai"]));
}

#[test]
fn inline_comments_in_lexicon_are_not_part_of_names_or_aliases() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let lexicon = dir.path().join("config/lexicon/lexicon.yaml");
    fs::create_dir_all(lexicon.parent().unwrap()).unwrap();
    fs::write(
        &lexicon,
        "- canonical: Ashlr.AI # the project\n  aliases:\n    - ashler ai # how it is heard\n",
    )
    .unwrap();
    let words = |args: &[&str]| {
        let args = [&["--pool", "demo/pool.json", "words"], args].concat();
        let (code, shown) = run(dir.path(), false, &args);
        assert_eq!(code, 0, "{shown}");
        serde_json::from_str::<Value>(&shown).unwrap()
    };
    let list = words(&[]);
    assert_eq!(list["names"]["Ashlr.AI"], json!(["ashler ai"]));
    let fixed = words(&["fix", "ask ashler ai"]);
    assert_eq!(fixed["text"], "ask Ashlr.AI");
}

#[test]
fn lexicon_entry_without_canonical_does_not_add_aliases_to_previous_name() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let lexicon = dir.path().join("config/lexicon/lexicon.yaml");
    fs::create_dir_all(lexicon.parent().unwrap()).unwrap();
    fs::write(
        &lexicon,
        "- canonical: Ashlr.AI\n  aliases:\n    - ashler ai\n- note: draft\n  aliases:\n    - draft alias\n",
    )
    .unwrap();
    let args = ["--pool", "demo/pool.json", "words"];
    let (code, shown) = run(dir.path(), false, &args);
    assert_eq!(code, 0, "{shown}");
    let list: Value = serde_json::from_str(&shown).unwrap();
    assert_eq!(list["names"]["Ashlr.AI"], json!(["ashler ai"]));
}

#[test]
fn a_bare_dash_starts_a_new_lexicon_entry() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let lexicon = dir.path().join("config/lexicon/lexicon.yaml");
    fs::create_dir_all(lexicon.parent().unwrap()).unwrap();
    fs::write(
        &lexicon,
        "- canonical: Ashlr.AI\n  aliases:\n    - ashler ai\n-\n  aliases:\n    - stray alias\n",
    )
    .unwrap();
    let words = |args: &[&str]| {
        let args = [&["--pool", "demo/pool.json", "words"], args].concat();
        let (code, shown) = run(dir.path(), false, &args);
        assert_eq!(code, 0, "{shown}");
        serde_json::from_str::<Value>(&shown).unwrap()
    };
    let list = words(&[]);
    assert_eq!(list["names"]["Ashlr.AI"], json!(["ashler ai"]));
    let fixed = words(&["fix", "ask stray alias"]);
    assert_eq!(fixed["text"], "ask stray alias");
}

#[test]
fn spaces_around_added_names_and_comma_separated_heard_phrases_are_trimmed() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let words = |args: &[&str]| {
        let args = [&["--pool", "demo/pool.json", "words"], args].concat();
        let (code, shown) = run(dir.path(), false, &args);
        assert_eq!(code, 0, "{shown}");
        serde_json::from_str::<Value>(&shown).unwrap()
    };
    let added = words(&["add", " GitHub ", "--heard", "git hub, get hub"]);
    assert_eq!(added["names"]["GitHub"], json!(["get hub", "git hub"]));
    let fixed = words(&["fix", "push to git hub and get hub"]);
    assert_eq!(fixed["text"], "push to GitHub and GitHub");
}

#[test]
fn a_lexicon_symlink_is_not_read() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let elsewhere = dir.path().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    let target = elsewhere.join("lexicon.yaml");
    fs::write(
        &target,
        "- canonical: Secret.Name\n  aliases:\n    - secret name\n",
    )
    .unwrap();
    let lexicon_dir = dir.path().join("config/lexicon");
    let lexicon = lexicon_dir.join("lexicon.yaml");
    fs::create_dir_all(&lexicon_dir).unwrap();
    std::os::unix::fs::symlink(&target, &lexicon).unwrap();
    let words = || {
        let args = ["--pool", "demo/pool.json", "words"];
        let (code, shown) = run(dir.path(), false, &args);
        assert_eq!(code, 0, "{shown}");
        serde_json::from_str::<Value>(&shown).unwrap()
    };
    let list = words();
    assert!(list["names"].get("Secret.Name").is_none(), "{list}");

    fs::remove_dir_all(&lexicon_dir).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &lexicon_dir).unwrap();
    let list = words();
    assert!(list["names"].get("Secret.Name").is_none(), "{list}");
}

#[test]
fn the_project_name_is_read_without_starting_git() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let demo = dir.path().join("demo");
    for args in [
        &["init", "-q"][..],
        &[
            "config",
            "remote.origin.url",
            "https://example.com/org/my-project",
        ],
    ] {
        let status = Command::new("git")
            .args(args)
            .current_dir(&demo)
            .status()
            .unwrap();
        assert!(status.success());
    }
    let config = demo.join(".git/config");
    let text = fs::read_to_string(&config).unwrap();
    let bare = "url = https://example.com/org/my-project";
    assert!(text.contains(bare), "{text}");
    let quoted = "url = \"https://example.com/org/my-project\"";
    fs::write(&config, text.replace(bare, quoted)).unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let calls = dir.path().join("calls");
    let git = bin.join("git");
    fs::write(
        &git,
        format!(
            "#!/bin/sh\necho git >> '{}'\necho 'https://example.com/org/my-project'\n",
            calls.display(),
        ),
    )
    .unwrap();
    fs::set_permissions(&git, fs::Permissions::from_mode(0o755)).unwrap();
    for _ in 0..10 {
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .args([
                "--pool",
                "demo/pool.json",
                "words",
                "fix",
                "open my project",
            ])
            .env("PATH", &bin)
            .env("XDG_CONFIG_HOME", dir.path().join("config"))
            .env("TERM", "dumb")
            .current_dir(dir.path())
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(0), "{error}");
        let fixed: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(fixed["text"], "open my-project");
    }
    let calls = fs::read_to_string(&calls)
        .unwrap_or_default()
        .lines()
        .count();
    assert_eq!(calls, 0);
}

#[test]
fn a_run_that_ended_does_not_have_its_actions_counted_again() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let mut folders = vec![dir.path().to_path_buf()];
    let mut runs = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            }
        }
        if folder.ends_with("runs") {
            runs.push(folder);
        }
    }
    assert!(!runs.is_empty(), "the demo made no runs");
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let actions = 17;
    let line = json!({"at":at,"event":"hands","detail":{"worker":"a","did":"press","app":"Notes","failed":null}});
    let log = format!("{line}\n").repeat(actions);
    let write_run = |folder: &Path, id: &str, status: &str, events: Value| {
        let record = json!({
            "id":id,"input_sha256":"","pool_sha256":"","policy_sha256":"","action":"",
            "status":status,"units":1,"events":events,"candidate_sha256":null,"replies":{}
        });
        let run_dir = folder.join(id);
        fs::create_dir_all(&run_dir).unwrap();
        fs::write(run_dir.join("record.json"), record.to_string()).unwrap();
        fs::write(run_dir.join("hands.jsonl"), &log).unwrap();
        run_dir
    };
    let mut locks = Vec::new();
    for folder in runs {
        let ended = json!([
            {"event":"dispatch","at":at,"detail":{"step":1,"role":"writer","workers":["a"]}},
            {"event":"reply","at":at,"detail":{"step":1,"worker":"a","elapsed_ms":0}},
        ]);
        write_run(&folder, "q-done", "verified", ended);
        let working = json!([
            {"event":"dispatch","at":at,"detail":{"step":1,"role":"writer","workers":["a"]}},
        ]);
        let live = write_run(&folder, "q-live", "running", working);
        let lock = fs::File::create(live.join("lock")).unwrap();
        lock.lock().unwrap();
        locks.push(lock);
    }
    let args = ["--pool", "demo/pool.json", "activity", "--all"];
    let (code, shown) = run(dir.path(), false, &args);
    assert_eq!(code, 0, "{shown}");
    let report: Value = serde_json::from_str(&shown).unwrap();
    let rows = report["runs"].as_array().unwrap();
    let done = rows
        .iter()
        .find(|row| row["run"] == "q-done")
        .unwrap_or_else(|| panic!("{report}"));
    assert!(done.get("hands").is_none(), "{done}");
    let live = rows
        .iter()
        .find(|row| row["run"] == "q-live")
        .unwrap_or_else(|| panic!("{report}"));
    assert_eq!(live["hands"]["actions"], json!(actions));
    drop(locks);
}

#[test]
fn a_heard_phrase_cannot_be_added_for_two_names() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let words = |args: &[&str]| {
        let args = [&["--pool", "demo/pool.json", "words"], args].concat();
        run(dir.path(), false, &args)
    };
    let (code, shown) = words(&["add", "GitHub", "--heard", "git hub"]);
    assert_eq!(code, 0, "{shown}");
    let (code, shown) = words(&["add", "GitLab", "--heard", "git hub"]);
    assert_eq!(code, 2, "{shown}");
    let said = "git hub already means GitHub. Remove GitHub or use other words";
    assert!(shown.contains(said), "{shown}");
    let (_, shown) = words(&[]);
    let list: Value = serde_json::from_str(&shown).unwrap();
    assert!(list["names"].get("GitLab").is_none(), "{list}");
}

#[test]
fn a_page_opens_in_one_call_however_its_name_is_capitalized() {
    let dir = tempfile::tempdir().unwrap();
    let open = |name: &str| run(dir.path(), false, &["docs", name]);
    let expected = open("queue#keep-it-running");
    assert_eq!(expected.0, 0, "{}", expected.1);
    for name in ["Queue#Keep-It-Running", "QUEUE.md#keep-it-running"] {
        assert_eq!(open(name), expected, "{name}");
    }
}

#[test]
fn a_quoted_alias_may_contain_a_colon() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let lexicon = dir.path().join("config/lexicon/lexicon.yaml");
    fs::create_dir_all(lexicon.parent().unwrap()).unwrap();
    fs::write(
        &lexicon,
        "- canonical: Ashlr.AI\n  aliases:\n    - 'say: ashler'\n",
    )
    .unwrap();
    let args = ["--pool", "demo/pool.json", "words", "fix", "ask say ashler"];
    let (code, shown) = run(dir.path(), false, &args);
    assert_eq!(code, 0, "{shown}");
    let fixed: Value = serde_json::from_str(&shown).unwrap();
    assert_eq!(fixed["text"], "ask Ashlr.AI");
}

#[test]
fn a_lock_symlink_or_fifo_does_not_mark_a_run_alive_or_hang_activity() {
    let dir = tempfile::tempdir().unwrap();
    let (code, shown) = run(dir.path(), false, &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let mut folders = vec![dir.path().to_path_buf()];
    let mut runs = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            }
        }
        if folder.ends_with("runs") {
            runs.push(folder);
        }
    }
    assert!(!runs.is_empty(), "the demo made no runs");
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let events = json!([
        {"event":"dispatch","at":at,"detail":{"step":1,"role":"writer","workers":["a"]}},
    ]);
    let target = dir.path().join("elsewhere.lock");
    let held = fs::File::create(&target).unwrap();
    held.lock().unwrap();
    for folder in runs {
        for (id, kind) in [("q-link", "link"), ("q-fifo", "fifo")] {
            let run_dir = folder.join(id);
            fs::create_dir_all(&run_dir).unwrap();
            let record = json!({
                "id":id,"input_sha256":"","pool_sha256":"","policy_sha256":"","action":"",
                "status":"running","units":1,"events":events,"candidate_sha256":null,"replies":{}
            });
            fs::write(run_dir.join("record.json"), record.to_string()).unwrap();
            let lock = run_dir.join("lock");
            if kind == "link" {
                std::os::unix::fs::symlink(&target, &lock).unwrap();
            } else {
                assert!(
                    Command::new("mkfifo")
                        .arg(&lock)
                        .status()
                        .unwrap()
                        .success()
                );
            }
        }
    }
    let mut child = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["--pool", "demo/pool.json", "activity", "--all"])
        .env("XDG_CONFIG_HOME", dir.path().join("config"))
        .current_dir(dir.path())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    for _ in 0..150 {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    if child.try_wait().unwrap().is_none() {
        let _ = child.kill();
        let _ = child.wait();
        panic!("spool activity waited on a lock fifo");
    }
    let done = child.wait_with_output().unwrap();
    let shown = String::from_utf8([done.stdout, done.stderr].concat()).unwrap();
    assert_eq!(done.status.code(), Some(0), "{shown}");
    let report: Value = serde_json::from_str(&shown).unwrap();
    let rows = report["runs"].as_array().unwrap();
    for id in ["q-link", "q-fifo"] {
        let row = rows
            .iter()
            .find(|row| row["run"] == id)
            .unwrap_or_else(|| panic!("{report}"));
        assert_eq!(row["status"], "interrupted", "{row}");
        assert_eq!(row["calls"][0]["outcome"], "lost", "{row}");
    }
    drop(held);
}
