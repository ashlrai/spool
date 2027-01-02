#![cfg(unix)]
//! A shift keeps its computers awake and lets go of them however it ends.
//! A fake SSH client stands in for the peer. Nothing leaves this computer.
#[path = "support/fenced.rs"]
mod fenced;

use fenced::{fenced, skipped};
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const SSH: &str = r#"#!/bin/sh
args="$*"
while [ "$1" != "--" ]; do shift; done
echo "$2" >> "$SPOOL_FAKE/hosts"
shift 2
case "$*" in
  *caffeinate*)
    echo "$args" >> "$SPOOL_FAKE/options"
    [ -e "$SPOOL_FAKE/down" ] && exit 255
    [ -e "$SPOOL_FAKE/killed" ] && kill -9 $$
    printf 'Welcome to the \377 peer\n'
    [ -e "$SPOOL_FAKE/banner" ] && { head -c 65501 /dev/zero; echo; }
    [ -e "$SPOOL_FAKE/prompt" ] && printf 'peer: '
    [ -e "$SPOOL_FAKE/leak" ] && { sleep 60 & }
    [ -e "$SPOOL_FAKE/plain" ] && exit 1
    [ -e "$SPOOL_FAKE/posing" ] && echo held && exit 1
    [ -e "$SPOOL_FAKE/forged" ] && echo spool held && exit 1
    PATH="$SPOOL_FAKE/linux:$PATH" sh -c "$*"
    touch "$SPOOL_FAKE/released";;
  *) exec sh -c "$*";;
esac
"#;

// The peer runs Linux, which may refuse to ignore the lid, or to block sleep.
const INHIBIT: &str = r#"#!/bin/sh
echo "$1" >> "$SPOOL_FAKE/asked"
[ -e "$SPOOL_FAKE/lid-killed" ] && kill -9 $$
case "$1" in *lid*) exit 1;; esac
[ -e "$SPOOL_FAKE/strict" ] && exit 1
while [ -e "$SPOOL_FAKE/gate" ]; do /bin/sleep 0.1; done
touch "$SPOOL_FAKE/holding"
if [ -e "$SPOOL_FAKE/flood" ]; then
  while [ "$1" != /bin/sh ]; do shift; done
  fifo="$SPOOL_FAKE/line"
  mkfifo "$fifo"
  # What runs in the background gets an empty input otherwise. Then it would let go at once.
  exec 3<>"$fifo" 4<&0
  "$@" <&4 > "$fifo" &
  IFS= read -r line <&3
  printf '%s\n' "$line"
  py=$(command -v python3 2>/dev/null || true)
  [ -n "$py" ] || { [ -x /usr/bin/python3 ] && py=/usr/bin/python3; }
  [ -n "$py" ] || { [ -x /opt/homebrew/bin/python3 ] && py=/opt/homebrew/bin/python3; }
  [ -n "$py" ] || exit 1
  "$py" -c '
import os, fcntl, time
path = "$SPOOL_FAKE/flood-bytes"
fd = 1
fl = fcntl.fcntl(fd, fcntl.F_GETFL)
fcntl.fcntl(fd, fcntl.F_SETFL, fl | os.O_NONBLOCK)
total = 0
chunk = b"x" * 8192
target = 4 * 1024 * 1024
stalls = 0
while total < target:
    try:
        total += os.write(fd, chunk)
        stalls = 0
    except BlockingIOError:
        stalls += 1
        if stalls >= 100:
            break
        time.sleep(0.02)
    except OSError:
        break
tmp = path + ".tmp"
open(tmp, "w").write(str(total))
os.rename(tmp, path)
'
  wait
  exit $?
fi
# With the banner, an empty line and "spool held" this is exactly as much as
# Spool reads of it. Padding would end an unfinished banner line, so skip it then.
[ -e "$SPOOL_FAKE/prompt" ] || { head -c 65501 /dev/zero; echo; }
while [ "$1" != /bin/sh ]; do shift; done
exec "$@"
"#;

const SLEEP: &str = "#!/bin/sh\ntouch \"$SPOOL_FAKE/lingered-$1\"\n";

const WORKER: &str = r#"
import json, sys, time
from pathlib import Path
root = Path(sys.argv[1])
if "--probe" in sys.argv:
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
    sys.exit(0)
json.load(sys.stdin)
(root / "started").touch()
deadline = time.monotonic() + 20
while not (root / "release").exists() and time.monotonic() < deadline:
    time.sleep(0.02)
print(json.dumps(dict(brief="done", edits={"code":"fixed\n"})))
"#;

struct Shift(tempfile::TempDir);

impl Shift {
    fn new() -> Self {
        use std::os::unix::fs::PermissionsExt;
        let shift = Self(tempfile::tempdir().unwrap());
        let root = shift.root();
        fs::create_dir(root.join("bin")).unwrap();
        fs::create_dir(root.join("linux")).unwrap();
        for (name, text) in [
            ("bin/ssh", SSH),
            ("linux/systemd-inhibit", INHIBIT),
            ("linux/sleep", SLEEP),
        ] {
            // The transport clears the environment, so each carries its own path.
            let text = text.replace("$SPOOL_FAKE", root.to_str().unwrap());
            fs::write(root.join(name), text).unwrap();
            fs::set_permissions(root.join(name), fs::Permissions::from_mode(0o700)).unwrap();
        }
        fs::write(root.join("worker.py"), WORKER).unwrap();
        fs::write(root.join("code"), "broken\n").unwrap();
        let command = json!(["python3", "-I", "-S", root.join("worker.py"), root]);
        let pool = json!({"version":1,"default":"peer",
            "resources":{
                "peer":{"host":"studio","group":"shared","units":1,"context_bytes":8192,"probe":true,"command":command},
                "off":{"host":"attic","disabled":true,"group":"shared","units":1,"context_bytes":8192,"probe":true,"command":command}},
            "groups":{"shared":{"billing":"local","slots":1,"limit":30}},
            "actions":{"peer":{"writer":"peer"}}});
        fs::write(root.join("pool.json"), pool.to_string()).unwrap();
        fs::write(
            root.join("m.json"),
            json!({"version":1,"family":"repair","goal":"fix","root":".","files":["code"],
            "writable":["code"],"verify":["grep","-qx","fixed","code"],"budget":2,"timeout_ms":30000})
            .to_string(),
        )
        .unwrap();
        shift.json(&["queue", "add", "m.json", "--id", "job"]);
        shift
    }

    fn root(&self) -> &Path {
        self.0.path()
    }

    fn command(&self, args: &[&str]) -> Command {
        let path = std::env::var("PATH").unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_spool"));
        cmd.current_dir(self.root())
            .env(
                "PATH",
                format!("{}:{path}", self.root().join("bin").display()),
            )
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    }

    fn json(&self, args: &[&str]) -> Value {
        let out = self.command(args).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?}: {err}");
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn work(&self, flags: &[&str]) -> Child {
        let mut args = vec!["queue", "work", "--allow", "ssh"];
        args.extend(flags);
        self.command(&args).spawn().unwrap()
    }

    fn until(&self, what: &str, done: impl Fn() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(20), "no {what}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn file(&self, name: &str) {
        self.until(name, || self.root().join(name).exists());
    }

    fn awake(&self) -> Value {
        self.json(&["queue", "status"])["awake"].clone()
    }

    fn finish(&self, mut work: Child) {
        fs::write(self.root().join("release"), "").unwrap();
        assert!(work.wait().unwrap().success());
        assert_eq!(self.json(&["queue", "status", "job"])["status"], "verified");
    }
}

#[test]
fn a_live_shift_holds_its_peers_and_releases_them_when_it_ends() {
    let shift = Shift::new();
    let work = shift.work(&["--live"]);
    shift.file("holding");
    shift.file("started");
    shift.until("held peer", || shift.awake()["hosts"]["studio"] == "held");
    // A disabled worker's computer is not part of this shift.
    let hosts = fs::read_to_string(shift.root().join("hosts")).unwrap();
    assert!(!hosts.contains("attic"));
    if cfg!(target_os = "macos") {
        shift.until("local hold", || shift.awake()["here"] == "held");
    }
    // Spool lets go of a holder it cannot hear any more within 200 ms.
    thread::sleep(Duration::from_millis(400));
    assert_eq!(shift.awake()["hosts"]["studio"], "held");
    assert_eq!(shift.json(&["status"])["queue"]["awake"], shift.awake());
    assert!(!shift.root().join("released").exists());
    shift.finish(work);
    shift.file("released");
    assert!(!shift.root().join("lingered-600").exists());
    assert_eq!(shift.awake(), Value::Null);
    assert_eq!(
        fs::read_to_string(shift.root().join("asked")).unwrap(),
        "--what=idle:sleep:handle-lid-switch\n--what=idle:sleep\n"
    );
}

#[test]
fn a_killed_shift_cannot_leave_a_computer_awake() {
    if fenced() {
        return skipped("a sandbox hides the other processes");
    }
    let shift = Shift::new();
    let mut work = shift.work(&["--live"]);
    // Killed any sooner, the peer finds nobody to tell and lets go at once.
    shift.until("held peer", || shift.awake()["hosts"]["studio"] == "held");
    // Look for the real macOS holder too, not only the fake peer.
    let parent = work.id().to_string();
    let holder = || {
        let out = Command::new("pgrep")
            .args(["-P", &parent, "-f", "caffeinate -i"])
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    let mut local = String::new();
    if cfg!(target_os = "macos") {
        shift.until("local holder", || !holder().is_empty());
        local = holder();
    }
    work.kill().unwrap();
    work.wait().unwrap();
    // A peer cannot tell this from a short gap in the network, so it holds on
    // for ten minutes and then lets go by itself.
    shift.file("lingered-600");
    shift.file("released");
    for pid in local.lines() {
        shift.until("local release", || {
            !Command::new("kill")
                .args(["-0", pid])
                .stderr(Stdio::null())
                .status()
                .unwrap()
                .success()
        });
    }
    fs::write(shift.root().join("release"), "").unwrap();
}

#[test]
fn sleep_can_be_allowed_and_an_offline_shift_contacts_no_peer() {
    for (flags, here) in [(&["--live", "--allow-sleep"][..], "allowed"), (&[], "")] {
        let shift = Shift::new();
        let work = shift.work(flags);
        shift.file("started");
        let awake = shift.awake();
        assert_eq!(awake["hosts"], json!({}));
        if !here.is_empty() {
            assert_eq!(awake["here"], here);
        }
        shift.finish(work);
        assert!(!shift.root().join("holding").exists());
    }
}

#[test]
fn a_banner_without_a_final_newline_cannot_hide_a_held_peer() {
    let shift = Shift::new();
    fs::write(shift.root().join("prompt"), "").unwrap();
    let work = shift.work(&["--live"]);
    shift.file("started");
    shift.until("held peer", || shift.awake()["hosts"]["studio"] == "held");
    shift.finish(work);
    shift.file("released");
}

#[test]
fn a_holder_forwards_nothing_to_its_peer() {
    let shift = Shift::new();
    let work = shift.work(&["--live"]);
    shift.file("started");
    shift.until("held peer", || shift.awake()["hosts"]["studio"] == "held");
    let args = fs::read_to_string(shift.root().join("options")).unwrap();
    let options = args.split(" -- ").next().unwrap();
    for off in [
        "-oForwardAgent=no",
        "-oForwardX11=no",
        "-oClearAllForwardings=yes",
    ] {
        assert!(options.contains(off), "{off}: {options}");
    }
    shift.finish(work);
    shift.file("released");
}

#[test]
fn a_banner_cannot_answer_for_the_holder() {
    let shift = Shift::new();
    fs::write(shift.root().join("forged"), "").unwrap();
    let work = shift.work(&["--live"]);
    shift.file("started");
    // Taken for an answer, the banner would make this "held", then "unreachable".
    shift.until("unsupported peer", || {
        shift.awake()["hosts"]["studio"] == "unsupported"
    });
    shift.finish(work);
}

#[test]
fn a_held_peer_is_reported_after_its_first_save_failed() {
    let shift = Shift::new();
    let gate = shift.root().join("gate");
    fs::write(&gate, "").unwrap();
    let work = shift.work(&["--live"]);
    shift.file("started");
    // Let this computer settle first, so that only the peer has news to save.
    shift.until("settled states", || {
        let awake = shift.awake();
        awake["hosts"]["studio"] == "starting" && awake["here"] != "starting"
    });
    let mut paths = vec![shift.root().to_path_buf()];
    let status = loop {
        let path = paths.pop().expect("a status file");
        if let Ok(entries) = fs::read_dir(&path) {
            paths.extend(entries.flatten().map(|entry| entry.path()));
            continue;
        }
        let text = fs::read(&path).unwrap_or_default();
        let value: Value = serde_json::from_slice(&text).unwrap_or_default();
        if value["hosts"]["studio"] == "starting" {
            break path;
        }
    };
    // No file can replace a directory, so the save of "held" fails.
    fs::remove_file(&status).unwrap();
    fs::create_dir(&status).unwrap();
    fs::remove_file(&gate).unwrap();
    shift.file("holding");
    thread::sleep(Duration::from_secs(1));
    fs::remove_dir(&status).unwrap();
    shift.until("held peer", || shift.awake()["hosts"]["studio"] == "held");
    shift.finish(work);
}

#[test]
fn output_left_open_cannot_hold_up_the_end_of_a_shift() {
    let shift = Shift::new();
    fs::write(shift.root().join("leak"), "").unwrap();
    let work = shift.work(&["--live"]);
    shift.file("started");
    shift.until("held peer", || shift.awake()["hosts"]["studio"] == "held");
    let ending = Instant::now();
    shift.finish(work);
    // The holder is gone, but a process it started still has its output.
    assert!(ending.elapsed() < Duration::from_secs(15));
}

#[test]
fn output_left_open_while_starting_cannot_hold_up_the_end_of_a_shift() {
    let shift = Shift::new();
    fs::write(shift.root().join("leak"), "").unwrap();
    fs::write(shift.root().join("gate"), "").unwrap();
    let work = shift.work(&["--live"]);
    shift.file("started");
    shift.file("asked");
    let ending = Instant::now();
    shift.finish(work);
    // The holder never finished starting, and a child still has its output.
    assert!(ending.elapsed() < Duration::from_secs(15));
}

#[test]
fn output_left_open_cannot_hide_why_a_holder_exited() {
    let shift = Shift::new();
    fs::write(shift.root().join("leak"), "").unwrap();
    fs::write(shift.root().join("plain"), "").unwrap();
    let work = shift.work(&["--live"]);
    shift.file("started");
    shift.until("settled peer", || {
        shift.awake()["hosts"]["studio"] != "starting"
    });
    assert_eq!(shift.awake()["hosts"]["studio"], "unsupported");
    shift.finish(work);
}

#[test]
fn a_killed_inhibit_is_not_reported_as_refused() {
    let shift = Shift::new();
    fs::write(shift.root().join("lid-killed"), "").unwrap();
    let work = shift.work(&["--live"]);
    shift.file("started");
    shift.until("settled peer", || {
        shift.awake()["hosts"]["studio"] != "starting"
    });
    assert_eq!(shift.awake()["hosts"]["studio"], "killed");
    assert_eq!(
        shift.awake()["next"]["killed"],
        "Check what ended the sleep lock, or turn off automatic sleep on each such computer."
    );
    assert_eq!(
        fs::read_to_string(shift.root().join("asked")).unwrap(),
        "--what=idle:sleep:handle-lid-switch\n"
    );
    shift.finish(work);
}

#[test]
fn a_peer_that_cannot_stay_awake_is_reported_and_still_works() {
    for (file, state) in [
        ("down", "unreachable"),
        ("killed", "unreachable"),
        ("plain", "unsupported"),
        // Its banner says "held", but no holder ever ran.
        ("posing", "unsupported"),
        ("strict", "refused"),
    ] {
        let shift = Shift::new();
        fs::write(shift.root().join(file), "").unwrap();
        let work = shift.work(&["--live"]);
        shift.file("started");
        shift.until(state, || shift.awake()["hosts"]["studio"] == state);
        // The state alone does not tell a person what to do about it.
        let next = shift.awake()["next"][state].to_string();
        let word = if state == "unreachable" {
            "ssh"
        } else {
            "sleep"
        };
        assert!(next.contains(word), "{state}: {next}");
        let ending = Instant::now();
        shift.finish(work);
        // A pending retry must not hold up the end of the shift.
        assert!(ending.elapsed() < Duration::from_secs(15));
    }
}

#[test]
fn output_after_a_peer_is_held_is_not_read() {
    let shift = Shift::new();
    fs::write(shift.root().join("flood"), "").unwrap();
    let work = shift.work(&["--live"]);
    shift.file("started");
    shift.until("unread output", || {
        shift.awake()["hosts"]["studio"] == "held" && shift.root().join("flood-bytes").exists()
    });
    let got: u64 = fs::read_to_string(shift.root().join("flood-bytes"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // The peer offers 4 MiB after it is held. One tenth of that is the most
    // that may sit in the pipe once Spool has stopped reading.
    assert!(got < 4 * 1024 * 1024 / 10, "{got}");
    shift.finish(work);
    shift.file("released");
}

#[test]
fn a_full_banner_cannot_truncate_a_refused_answer() {
    let shift = Shift::new();
    fs::write(shift.root().join("banner"), "").unwrap();
    fs::write(shift.root().join("strict"), "").unwrap();
    let work = shift.work(&["--live"]);
    shift.file("started");
    shift.until("settled peer", || {
        shift.awake()["hosts"]["studio"] != "starting"
    });
    assert_eq!(shift.awake()["hosts"]["studio"], "refused");
    shift.finish(work);
}

#[test]
fn a_local_sleep_lock_that_never_answers_ends_with_the_shift() {
    use std::os::unix::fs::PermissionsExt;
    let shift = Shift::new();
    let (inhibit, hangs) = (
        shift.root().join("bin/systemd-inhibit"),
        shift.root().join("hangs"),
    );
    let script = format!(
        "#!/bin/sh\necho $$ > '{}'\nexec /bin/sleep 60\n",
        hangs.display()
    );
    fs::write(&inhibit, script).unwrap();
    fs::set_permissions(&inhibit, fs::Permissions::from_mode(0o700)).unwrap();
    let work = shift.work(&["--live"]);
    shift.file("started");
    shift.until("its number", || {
        fs::read_to_string(&hangs).is_ok_and(|text| text.ends_with('\n'))
    });
    shift.finish(work);
    let id = fs::read_to_string(&hangs).unwrap();
    let lives = || {
        let out = Command::new("kill").args(["-0", id.trim()]).output();
        out.unwrap().status.success()
    };
    let start = Instant::now();
    // Whoever takes in its end can need a moment.
    while lives() && start.elapsed() < Duration::from_secs(3) {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(!lives(), "it still holds on");
}

#[test]
fn a_lost_local_sleep_lock_is_not_reported_as_unreachable() {
    use std::os::unix::fs::PermissionsExt;
    let shift = Shift::new();
    let inhibit = shift.root().join("bin/systemd-inhibit");
    let script = format!(
        "#!/bin/sh\n\
         exec 3<&0\n\
         while [ \"$1\" != /bin/sh ]; do shift; done\n\
         \"$@\" <&3 &\n\
         pid=$!\n\
         while kill -0 \"$pid\" 2>/dev/null && [ ! -e \"{}/drop-here\" ]; do /bin/sleep 0.05; done\n\
         kill -9 \"$pid\" 2>/dev/null\n\
         wait \"$pid\" 2>/dev/null\n\
         exit 0\n",
        shift.root().display()
    );
    fs::write(&inhibit, script).unwrap();
    fs::set_permissions(&inhibit, fs::Permissions::from_mode(0o700)).unwrap();
    let work = shift.work(&["--live"]);
    shift.file("started");
    shift.until("local hold", || shift.awake()["here"] == "held");
    fs::write(shift.root().join("drop-here"), "").unwrap();
    shift.until("lost local hold", || shift.awake()["here"] != "held");
    assert_eq!(shift.awake()["here"], "lost");
    let next = shift.awake()["next"]["lost"].as_str().unwrap().to_owned();
    assert!(next.contains("sleep"), "{next}");
    assert!(!next.contains("ssh"), "{next}");
    shift.finish(work);
}
