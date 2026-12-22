//! A person at a terminal reads text. A program in a pipe reads JSON.
#![cfg(unix)]
use serde_json::Value;
use std::process::Command;

#[test]
fn a_terminal_gets_words_and_a_pipe_gets_json() {
    let dir = tempfile::tempdir().unwrap();
    let demo = dir.path().join("demo");
    let terminal = r#"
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
    let run = |terminal: Option<&str>, args: &[&str]| {
        let spool = env!("CARGO_BIN_EXE_spool");
        let mut command = Command::new(if terminal.is_some() { "python3" } else { spool });
        if let Some(script) = terminal {
            command.args(["-c", script, spool]);
        }
        let out = command.args(args).current_dir(dir.path()).output().unwrap();
        let text = [out.stdout, out.stderr].concat();
        (out.status.code().unwrap(), String::from_utf8(text).unwrap())
    };

    let (code, shown) = run(Some(terminal), &["up", "demo"]);
    assert_eq!(code, 0, "{shown}");
    let (story, next) = shown.split_once("\nPrint it as a Git patch:\n").unwrap();
    assert!(next.starts_with("  cd demo\n  spool patch next/mission.json --id next\n"));
    assert!(story.contains("\n  One quick writer            fixed 1 of 3 for 3 units\n"));
    assert!(story.contains("The test passed:\n\n def solve(times):\n-    return min("));

    let pool = demo.join("pool.json");
    let pool = ["--pool", pool.to_str().unwrap()];
    let with = |args: &[&'static str]| [&pool[..], args].concat();
    let (_, shown) = run(Some(terminal), &with(&["pool"]));
    assert!(shown.starts_with("Default  solo\n\nActions\n"), "{shown}");
    let (_, shown) = run(Some(terminal), &with(&["status"]));
    assert!(shown.starts_with("Spool"), "{shown}");
    let (_, shown) = run(Some(terminal), &with(&["activity"]));
    assert!(shown.starts_with("Done lately\n  Agent"), "{shown}");
    let (code, shown) = run(Some(terminal), &with(&["status", "nope"]));
    assert_eq!(
        (code, shown.as_str()),
        (2, "spool: there is no run called nope\n")
    );
    let (_, shown) = run(
        Some(terminal),
        &with(&["patch", "gone.json", "--id", "next"]),
    );
    assert!(shown.starts_with("spool: cannot find gone.json"), "{shown}");

    let json = |shown: &str| serde_json::from_str::<Value>(shown).unwrap();
    let (_, piped) = run(None, &with(&["pool"]));
    let (_, forced) = run(Some(terminal), &with(&["pool", "--json"]));
    assert_eq!(json(&piped)["default"], "solo");
    assert_eq!(json(&piped), json(&forced));
    let (code, error) = run(None, &["pool"]);
    assert_eq!(code, 2);
    let error = json(&error)["error"].as_str().unwrap().to_owned();
    assert!(
        error.starts_with("cannot open pool.json. Make a factory with"),
        "{error}"
    );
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
