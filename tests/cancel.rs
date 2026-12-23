//! What happens to the agent of a job that somebody cancels while it works. The worker
//! is the real one. Its agent, and the way to another computer, are made up.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// Works for a minute, as does the server that it starts in a group of its own.
const AGENT: &str = r#"#!/usr/bin/env python3
import os, pathlib, subprocess, sys, time
home = pathlib.Path(os.environ["HOME"])
server = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)"], start_new_session=True)
(home / "new").write_text(f"{os.getpid()} {server.pid}")
(home / "new").rename(home / "works")
time.sleep(60)
"#;

/// Like SSH: what runs there has a session of its own, and only its pipes end when the
/// connection does.
const SSH: &str = r#"#!/usr/bin/env python3
import os, shlex, subprocess, sys, threading
line = shlex.split(" ".join(sys.argv[sys.argv.index("computer") + 1:]))
there = subprocess.Popen(line, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
    start_new_session=True, env={**os.environ, "SSH_CONNECTION": "made up"})
def pour(source, target):
    while data := os.read(source.fileno(), 65536):
        os.write(target, data)
threading.Thread(target=pour, args=(there.stderr, 2), daemon=True).start()
there.stdin.write(sys.stdin.buffer.read())
there.stdin.close()
pour(there.stdout, 1)
sys.exit(there.wait())
"#;

fn now() -> u64 {
    let time = SystemTime::now().duration_since(UNIX_EPOCH);
    time.unwrap().as_secs()
}

fn until(what: &str, seconds: u64, mut is: impl FnMut() -> bool) {
    let start = Instant::now();
    while !is() {
        let late = start.elapsed() > Duration::from_secs(seconds);
        assert!(!late, "{what} takes too long");
        thread::sleep(Duration::from_millis(50));
    }
}

struct Factory(tempfile::TempDir);

impl Factory {
    fn new(elsewhere: bool) -> Self {
        let factory = Self(tempfile::tempdir().unwrap());
        let root = factory.0.path();
        // Over SSH a worker looks here first, so it never finds a real agent.
        fs::create_dir_all(root.join(".local/bin")).unwrap();
        for (name, text) in [(".local/bin/codex", AGENT), (".local/bin/ssh", SSH)] {
            fs::write(root.join(name), text).unwrap();
            fs::set_permissions(root.join(name), fs::Permissions::from_mode(0o700)).unwrap();
        }
        let worker = Path::new(env!("CARGO_MANIFEST_DIR")).join("adapters/worker.py");
        let mut agent = json!({"group":"plan","units":1,"context_bytes":65536,"env":["HOME"],
            "command":["python3","-I",worker,"codex","--allow-remote"]});
        if elsewhere {
            agent["host"] = json!("computer");
            // Its variables are set there.
            agent.as_object_mut().unwrap().remove("env");
        }
        let pool = json!({"version":1,"default":"only","actions":{"only":{"writer":"agent"}},
            "groups":{"plan":{"slots":1,"limit":20,"billing":"local"}},
            "resources":{"agent":agent}});
        let mission = json!({"version":1,"root":".","files":["code"],"writable":["code"],
            "family":"test","goal":"repair","timeout_ms":1_200_000,"budget":3,"attempts":3,
            "verify":["false"]});
        fs::write(root.join("code"), "old").unwrap();
        fs::write(root.join("pool.json"), pool.to_string()).unwrap();
        fs::write(root.join("m.json"), mission.to_string()).unwrap();
        factory.cli(&["queue", "add", "m.json", "--id", "long"]);
        factory
    }

    fn command(&self, args: &[&str]) -> Command {
        let path = std::env::var("PATH").unwrap();
        let bin = self.0.path().join(".local/bin");
        let mut spool = Command::new(env!("CARGO_BIN_EXE_spool"));
        spool.current_dir(self.0.path()).args(args);
        spool.env("PATH", format!("{}:{path}", bin.display()));
        spool.env("HOME", self.0.path());
        spool
    }

    fn cli(&self, args: &[&str]) -> Value {
        let out = self.command(args).output().unwrap();
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?} {error}");
        serde_json::from_slice(&out.stdout).unwrap()
    }

    /// A shift whose agent works by now.
    fn works(&self) -> (Child, [i32; 2]) {
        let mut shift = self.command(&["queue", "work", "--for-seconds", "300", "--allow", "ssh"]);
        let shift = shift.stdout(Stdio::null()).spawn().unwrap();
        let note = self.0.path().join("works");
        until("the start of the agent", 30, || note.exists());
        let ids = fs::read_to_string(note).unwrap();
        let mut ids = ids.split(' ').map(|id| id.parse().unwrap());
        (shift, [ids.next().unwrap(), ids.next().unwrap()])
    }

    fn job(&self) -> Value {
        self.cli(&["queue", "status", "long"])
    }

    fn stop(&self, mut shift: Child) {
        self.cli(&["queue", "stop"]);
        until("the end of the shift", 20, || {
            shift.try_wait().unwrap().is_some()
        });
    }
}

fn runs(id: &i32) -> bool {
    let state = Command::new("ps")
        .args(["-o", "stat=", "-p", &id.to_string()])
        .output();
    let state = String::from_utf8(state.unwrap().stdout).unwrap();
    !state.is_empty() && !state.starts_with('Z')
}

#[test]
fn a_job_at_work_is_cancelled_and_its_agent_ends_with_all_it_started() {
    let factory = Factory::new(false);
    let (shift, agents) = factory.works();
    let told = factory.cli(&["queue", "cancel", "long"]);
    let when = told["cancels"].as_str().unwrap();
    assert!(
        when.starts_with("Its agent ends within a few seconds"),
        "{when}"
    );
    until("the end of the job", 25, || {
        factory.job()["status"] == "cancelled"
    });
    assert!(!agents.iter().any(runs));
    // Nobody else got it, and nothing of it says that the agent is unreliable.
    let job = factory.job();
    assert_eq!(job["units"], 1);
    let ledger = fs::read(factory.0.path().join(".spool/capacity.json")).unwrap();
    let ledger: Value = serde_json::from_slice(&ledger).unwrap();
    assert_eq!(ledger["pending"], json!({}));
    assert!(
        ledger["rests"].as_object().is_none_or(|all| all.is_empty()),
        "{ledger}"
    );
    factory.stop(shift);
}

#[test]
fn a_call_on_another_computer_ends_too_and_its_place_is_free_after_a_minute() {
    // One took half an hour, twice, and a shift that was to stop had to wait for it.
    let factory = Factory::new(true);
    let (shift, agents) = factory.works();
    factory.cli(&["queue", "stop"]);
    factory.cli(&["queue", "cancel", "long"]);
    until("the end of the agent", 25, || !agents.iter().any(runs));
    until("the end of the call", 10, || {
        factory.job()["status"] == "uncertain"
    });
    let left = factory.job()["until"]
        .as_u64()
        .unwrap()
        .saturating_sub(now());
    assert!(left <= 60, "{left}");
    factory.stop(shift);
    // Somebody who asks again hears how long it can take.
    let told = factory.cli(&["queue", "cancel", "long"]);
    let when = told["cancels"].as_str().unwrap();
    assert!(when.ends_with("in 1 minute at the latest"), "{when}");
    assert_eq!(factory.job()["cancels"], true);
    // That minute is over. The next shift asks nobody else.
    let path = factory.0.path().join(".spool/capacity.json");
    let mut ledger: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    ledger["pending"]["q-long"]["until"] = json!(now() - 1);
    fs::write(path, ledger.to_string()).unwrap();
    factory.cli(&["queue", "work", "--allow", "ssh"]);
    let job = factory.job();
    assert_eq!(
        (&job["status"], &job["units"]),
        (&json!("cancelled"), &json!(1))
    );
}

#[test]
fn a_worker_that_does_not_say_that_it_ends_keeps_its_place_for_the_whole_call() {
    let factory = Factory::new(true);
    // One of an older version, or somebody's own.
    let ssh = SSH.replace(
        "os.write(target, data)",
        "os.write(target, data.replace(b'\"ends\":true', b'\"more\":true'))",
    );
    fs::write(factory.0.path().join(".local/bin/ssh"), ssh).unwrap();
    let (shift, _) = factory.works();
    factory.cli(&["queue", "cancel", "long"]);
    until("the end of the call", 25, || {
        factory.job()["status"] == "uncertain"
    });
    let left = factory.job()["until"]
        .as_u64()
        .unwrap()
        .saturating_sub(now());
    assert!(left > 1000, "{left}");
    factory.stop(shift);
}
