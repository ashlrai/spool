//! A person at a terminal reads text. A program in a pipe reads JSON.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

const TERMINAL: &str = r#"
import fcntl, os, pty, struct, sys, termios
pid, fd = pty.fork()
if pid == 0:
    fcntl.ioctl(1, termios.TIOCSWINSZ, struct.pack("4H", 40, 90, 0, 0))
    os.execv(sys.argv[1], sys.argv[1:])
out = b""
try:
    while got := os.read(fd, 4096): out += got
except OSError: pass
print(out.decode().replace("\r\n", "\n"), end="")
raise SystemExit(os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1]))
"#;

fn run(dir: &Path, terminal: bool, args: &[&str]) -> (i32, String) {
    let spool = env!("CARGO_BIN_EXE_spool");
    let mut command = Command::new(if terminal { "python3" } else { spool });
    if terminal {
        command.args(["-c", TERMINAL, spool]);
    }
    let out = command.args(args).current_dir(dir).output().unwrap();
    let text = [out.stdout, out.stderr].concat();
    (out.status.code().unwrap(), String::from_utf8(text).unwrap())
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

    let pool = demo.join("pool.json");
    let pool = ["--pool", pool.to_str().unwrap()];
    let with = |args: &[&'static str]| [&pool[..], args].concat();
    let (_, shown) = run(true, &with(&["pool"]));
    assert!(shown.starts_with("Default  solo\n\nActions\n"), "{shown}");
    let (_, shown) = run(true, &with(&["status"]));
    assert!(shown.starts_with("Spool"), "{shown}");
    let (_, shown) = run(true, &with(&["activity"]));
    assert!(shown.starts_with("Done lately\n  Agent"), "{shown}");
    let (code, shown) = run(true, &with(&["status", "nope"]));
    assert_eq!(
        (code, shown.as_str()),
        (2, "spool: there is no run called nope\n")
    );
    let (_, shown) = run(true, &with(&["patch", "gone.json", "--id", "next"]));
    assert!(shown.starts_with("spool: cannot find gone.json"), "{shown}");

    let json = |shown: &str| serde_json::from_str::<Value>(shown).unwrap();
    let (_, piped) = run(false, &with(&["pool"]));
    let (_, forced) = run(true, &with(&["pool", "--json"]));
    assert_eq!(json(&piped)["default"], "solo");
    assert_eq!(json(&piped), json(&forced));
    let (code, error) = run(false, &["pool"]);
    assert_eq!(code, 2);
    let error = json(&error)["error"].as_str().unwrap().to_owned();
    assert!(
        error.starts_with("cannot open pool.json. Make a factory with"),
        "{error}"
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
        ("odd.json", json!({"\u{1b}[2J":1}).to_string()),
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
            "field `\u{fffd}[2J`",
        ),
        (&patch, shown),
        (&plan, shown),
    ] {
        let (_, shown) = run(true, args);
        assert!(shown.contains(said), "{shown:?}");
    }
    // Git needs every byte.
    for args in [&patch[..], &plan] {
        let (_, piped) = run(false, args);
        assert!(piped.contains("-old\r\n+new \u{1b}[8mhidden \u{202e}back\n"));
    }
}
