//! A call on another computer whose shift is gone. A stand-in for SSH runs the
//! worker here. No test uses the network.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{
    env, fs,
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// Runs the command Spool sends. It stays up if Spool is killed, as a leftover
/// `ssh` can.
const SSH: &str = r#"#!/bin/sh
trap '' HUP
while [ "$1" != "--" ]; do shift; done
shift
shift
exec /bin/sh -c "$*"
"#;

const WORKER: &str = r#"
import json, os, sys, time
from pathlib import Path
root = Path(sys.argv[1])
ends = sys.argv[2] == "ends"
if "--probe" in sys.argv:
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
    sys.exit(0)
json.load(sys.stdin)
if sys.argv[2] == "here":
    print(json.dumps(dict(brief="read")))
    sys.exit(0)
if os.environ.get("LC_SPOOL_TRACE") == "1":
    step = dict(n=1, kind="waiting", at=0)
    if ends:
        step["ends"] = True
    print(json.dumps(step), file=sys.stderr, flush=True)
(root / "started").touch()
# The test ends while this one works, and it is in no group that ends with the test.
until = time.monotonic() + 300
while root.exists() and not (root / "release").exists() and time.monotonic() < until:
    time.sleep(0.02)
print(json.dumps(dict(brief="done", edits={"code": "fixed\n"})))
"#;

fn real_python() -> PathBuf {
    env::split_paths(&env::var_os("PATH").unwrap())
        .map(|dir| dir.join("python3"))
        .find(|path| path.is_file())
        .unwrap()
}

struct Place(tempfile::TempDir);

impl Place {
    fn new(ends: bool) -> Self {
        Self::with(ends, |_, _| ())
    }

    fn with(ends: bool, edit: impl FnOnce(&mut Value, &mut Value)) -> Self {
        let place = Self(tempfile::tempdir().unwrap());
        for name in ["bin", "pool"] {
            fs::create_dir(place.path(name)).unwrap();
        }
        place.program("bin/ssh", SSH);
        let worker = format!("#!{}\n{}", real_python().display(), WORKER);
        place.write("worker.py", worker);
        fs::set_permissions(place.path("worker.py"), fs::Permissions::from_mode(0o700)).unwrap();
        let command = |mode: &str| {
            json!([
                "python3",
                "-I",
                "-S",
                place.path("worker.py"),
                place.path(""),
                mode
            ])
        };
        let mut pool = json!({
            "version": 1,
            "default": "there",
            "groups": {"cpu": {"billing": "local", "slots": 1, "limit": 10}},
            "resources": {"there": {
                "host": "studio",
                "group": "cpu",
                "units": 1,
                "context_bytes": 8192,
                "probe": true,
                "command": command(if ends { "ends" } else { "stays" })
            }},
            "actions": {"there": {"writer": "there"}}
        });
        let mut mission = json!({
            "version": 1,
            "family": "repair",
            "goal": "fix",
            "root": ".",
            "files": ["code"],
            "writable": ["code"],
            "verify": ["grep", "-qx", "fixed", "code"],
            "budget": 2,
            "timeout_ms": 20000,
            "allow_resources": ["there"]
        });
        edit(&mut pool, &mut mission);
        place.write("pool/pool.json", pool.to_string());
        place.write("pool/code", "broken\n");
        place.write("pool/m.json", mission.to_string());
        place.json(&["queue", "add", "m.json", "--id", "job"]);
        place
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path().canonicalize().unwrap().join(name)
    }

    fn write(&self, name: &str, text: impl AsRef<[u8]>) {
        fs::create_dir_all(self.path(name).parent().unwrap()).unwrap();
        fs::write(self.path(name), text).unwrap();
    }

    fn program(&self, name: &str, text: &str) {
        self.write(name, text);
        fs::set_permissions(self.path(name), fs::Permissions::from_mode(0o700)).unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut path = self.path("bin").into_os_string();
        path.push(":");
        path.push(env::var_os("PATH").unwrap());
        let mut command = Command::new(env!("CARGO_BIN_EXE_spool"));
        command
            .current_dir(self.path("pool"))
            .args(args)
            .env("PATH", path)
            .env("TMPDIR", self.path(""))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn json(&self, args: &[&str]) -> Value {
        let out = self.command(args).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?}: {err}");
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn status(&self) -> Value {
        self.json(&["queue", "status", "job"])
    }

    fn work(&self) -> Child {
        self.command(&["queue", "work", "--allow", "ssh", "--live"])
            .spawn()
            .unwrap()
    }

    /// Whether the shift has written down the first word of its worker.
    fn heard(&self) -> bool {
        let steps = fs::read_dir(self.path("pool/.spool/runs/q-job/steps"));
        let mut steps = steps.into_iter().flatten().flatten();
        steps.any(|file| {
            fs::read_to_string(file.path())
                .is_ok_and(|text| text.contains("\"waiting\"") && text.ends_with('\n'))
        })
    }

    /// Also until the shift has heard of it, because most tests kill it right after this, and
    /// what the worker said decides what the next one does.
    fn wait_started(&self) {
        let start = Instant::now();
        while !self.path("started").exists() || !self.heard() {
            assert!(
                start.elapsed() < Duration::from_secs(15),
                "the call did not start"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn ledger(&self) -> Value {
        let path = self.path("pool/.spool/capacity.json");
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    fn until(&self) -> u64 {
        let ledger = self.ledger();
        ledger["pending"]["q-job"]["until"].as_u64().expect("until")
    }

    fn ends(&self, at: u64) {
        let mut ledger = self.ledger();
        ledger["pending"]["q-job"]["until"] = json!(at);
        self.write("pool/.spool/capacity.json", ledger.to_string());
    }

    fn left(&self) -> u64 {
        self.until().saturating_sub(now())
    }

    fn link(&self) -> PathBuf {
        let steps = self.path("pool/.spool/runs/q-job/steps");
        fs::read_dir(steps)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.extension().is_some_and(|ext| ext == "link"))
            .expect("ssh group")
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// The number of the group, and when it began.
fn group(note: &Path) -> (i32, String) {
    let note = fs::read_to_string(note).unwrap();
    let (id, began) = note.split_once(' ').unwrap();
    (id.parse().unwrap(), began.into())
}

fn group_alive(note: &Path) -> bool {
    unsafe { libc::killpg(group(note).0, 0) == 0 }
}

/// Nothing of a group is left. That takes a moment after its end.
fn until_gone(note: &Path) {
    let start = Instant::now();
    while group_alive(note) {
        assert!(start.elapsed() < Duration::from_secs(15), "it stayed alive");
        thread::sleep(Duration::from_millis(20));
    }
}

fn kill_shift(shift: &mut Child) {
    shift.kill().unwrap();
    shift.wait().unwrap();
}

#[test]
fn a_call_over_ssh_whose_shift_is_gone_frees_its_place_after_a_minute() {
    let place = Place::new(true);
    let mut shift = place.work();
    place.wait_started();
    let held = place.status();
    assert_eq!(held["pending"], true);
    // Elsewhere a call may last 90 seconds, and a minute more.
    assert!(place.left() > 90, "{}", place.left());
    // The connection is still open, so the place stays taken.
    assert!(group_alive(&place.link()));
    kill_shift(&mut shift);
    // Nobody has looked since. The hour is still what the ledger says.
    assert_eq!(place.status()["pending"], true);
    assert!(place.left() > 90, "{}", place.left());

    let mut next = place.work();
    let start = Instant::now();
    while place.left() > 70 {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "until stayed {}",
            place.left()
        );
        thread::sleep(Duration::from_millis(20));
    }
    assert!(place.left() <= 60, "{}", place.left());
    until_gone(&place.link());
    assert_eq!(place.status()["pending"], true);
    kill_shift(&mut next);

    // As if all but a second of that minute had passed.
    place.ends(now() + 1);
    let mut last = place.work();
    let start = Instant::now();
    // If that second is over as soon as this shift begins, the job goes on at once and
    // takes the place again.
    let taken = |job: Value| job["pending"] == true && job["units"] == 1;
    while taken(place.status()) {
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "the place stayed taken: {}",
            place.status()
        );
        thread::sleep(Duration::from_millis(50));
    }
    kill_shift(&mut last);
}

#[test]
fn a_worker_that_did_not_say_ends_keeps_its_until() {
    let place = Place::new(false);
    let mut shift = place.work();
    place.wait_started();
    let before = place.until();
    assert!(place.left() > 90, "{}", place.left());
    kill_shift(&mut shift);

    let mut next = place.work();
    thread::sleep(Duration::from_millis(400));
    assert_eq!(place.status()["pending"], true);
    assert_eq!(place.until(), before);
    assert!(place.left() > 90, "{}", place.left());
    kill_shift(&mut next);
}

/// Two agents read first, one here and one on another computer. The one here answers.
#[test]
fn a_call_with_one_worker_here_and_one_elsewhere_frees_its_place_too() {
    let place = Place::with(true, |pool, mission| {
        let mut here = pool["resources"]["there"].clone();
        here.as_object_mut().unwrap().remove("host");
        here["group"] = json!("near");
        *here["command"].as_array_mut().unwrap().last_mut().unwrap() = json!("here");
        pool["resources"]["here"] = here;
        pool["groups"]["near"] = pool["groups"]["cpu"].clone();
        pool["actions"]["there"]["readers"] = json!(["here", "there"]);
        mission["budget"] = json!(4);
        mission["allow_resources"] = json!(["here", "there"]);
    });
    let mut shift = place.work();
    place.wait_started();
    let link = place.link();
    let here = fs::read_dir(link.parent().unwrap()).unwrap();
    let mut here = here.map(|entry| entry.unwrap().path());
    let here = here
        .find(|path| path.extension().is_some_and(|ext| ext == "group"))
        .expect("an agent here");
    until_gone(&here);
    kill_shift(&mut shift);
    assert!(place.left() > 70 && group_alive(&link));

    let mut next = place.work();
    let start = Instant::now();
    while place.left() > 60 {
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "until stayed {}",
            place.left()
        );
        thread::sleep(Duration::from_millis(20));
    }
    until_gone(&link);
    kill_shift(&mut next);
}

/// An older Spool wrote no note, and a full disk takes none. Then nobody can end the
/// connection, and as long as it is open the worker behind it goes on.
#[test]
fn a_connection_that_nobody_noted_keeps_its_place() {
    let place = Place::new(true);
    let mut shift = place.work();
    place.wait_started();
    let before = place.until();
    kill_shift(&mut shift);
    let link = place.link();
    let (id, _) = group(&link);
    fs::remove_file(link).unwrap();

    let look = ["queue", "work", "--allow", "ssh", "--live"];
    place.json(&[&look[..], &["--for-seconds", "1"]].concat());
    assert_eq!(place.status()["pending"], true);
    assert_eq!(place.until(), before);
    assert_eq!(unsafe { libc::killpg(id, libc::SIGKILL) }, 0);
}

/// After a power cut the connection is gone here, and nobody told the worker there. So it goes on,
/// and its place stays taken. The numbers of programs begin again when a computer starts, so by
/// then the one that Spool noted for the connection can be that of any other program.
#[test]
fn a_connection_that_spool_did_not_end_keeps_its_place() {
    let place = Place::new(true);
    let mut shift = place.work();
    place.wait_started();
    let before = place.until();
    kill_shift(&mut shift);
    let link = place.link();
    let (id, began) = group(&link);
    assert_eq!(unsafe { libc::killpg(id, libc::SIGKILL) }, 0);
    until_gone(&link);
    let look = ["queue", "work", "--allow", "ssh", "--live"];
    let look = [&look[..], &["--for-seconds", "1"]].concat();
    place.json(&look);
    assert_eq!(place.until(), before);

    let mut other = Command::new("sleep");
    let mut other = other.arg("60").process_group(0).spawn().unwrap();
    fs::write(&link, format!("{} {began}", other.id())).unwrap();
    place.json(&look);
    assert_eq!(place.until(), before);
    let job = place.status();
    assert_eq!((&job["pending"], &job["units"]), (&json!(true), &json!(1)));
    assert!(other.try_wait().unwrap().is_none(), "Spool ended it");
    other.kill().unwrap();
    other.wait().unwrap();
}
