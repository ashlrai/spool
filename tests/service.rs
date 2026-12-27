#![cfg(unix)]
//! What `spool service` keeps goes on until somebody stops it, whatever ends
//! the command, its supervisor or the computer. A script stands in for launchd
//! and systemd, so nothing here comes near the real sign-in of this computer.
mod support;

use serde_json::{Value, json};
use std::{
    fs::{self, File},
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

/// Reads an entry as the real one does, and starts what it says with hardly
/// any environment. Once that has ended, it ends all that is in the same group.
/// `sign-in` and `power-off` are for these tests alone.
const SYSTEM: &str = r#"#!/usr/bin/env python3
import json, os, plistlib, re, signal, subprocess, sys, time
from pathlib import Path

root, home = Path(__file__).parent.parent, Path(os.environ["HOME"])
tool, args = Path(sys.argv[0]).name, sys.argv[1:]
jobs, agents = root / "jobs", home / "Library/LaunchAgents"
units = home / ".config/systemd/user"
links = units / "default.target.wants"

def agent(path):
    assert path.stat().st_mode & 0o22 == 0, "others can write to it"
    job = plistlib.loads(path.read_bytes())
    name, argv = job.pop("Label"), job.pop("ProgramArguments")
    assert path.name == name + ".plist"
    assert job.pop("ProcessType") == "Interactive" and job.pop("RunAtLoad") is True
    again = job.pop("KeepAlive") == dict(SuccessfulExit=False)
    assert not job, job
    return name, argv, again

def unit(path):
    text, argv = path.read_text(), []
    assert "Environment" not in text
    line, = re.findall("^ExecStart=(.*)$", text, re.M)
    for quoted, plain in re.findall(r'"((?:[^"\\]|\\.)*)"|(\S+)', line):
        word = re.sub(r"\\(.)", r"\1", quoted) or plain
        assert "%" not in word.replace("%%", ""), "a specifier"
        word = word.replace("%%", "%")
        if argv:
            assert "$" not in word.replace("$$", ""), "a variable"
            word = word.replace("$$", "$")
        argv.append(word)
    return path.name, argv, "Restart=on-failure" in text

def load(name, argv, again):
    if (jobs / name).exists():
        sys.exit("Bootstrap failed: 5: Input/output error")
    (jobs / name).touch()
    with (root / "said").open("a") as said:
        subprocess.Popen([sys.executable, __file__, "keep", name, json.dumps([argv, again])],
            stdin=subprocess.DEVNULL, stdout=said, stderr=said, start_new_session=True)

def keep(name, argv, again):
    child = None
    def end(*_):
        if child:
            child.terminate()
        os._exit(0)
    signal.signal(signal.SIGTERM, end)
    env = dict(HOME=str(home), PATH=f"{root}/bin:" + os.environ["PLAIN_PATH"])
    while True:
        child = subprocess.Popen(argv, env=env, cwd="/", start_new_session=True)
        new = root / "job"
        new.write_text(json.dumps([os.getpid(), child.pid]))
        new.rename(jobs / name)
        code = child.wait()
        try:
            os.killpg(child.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        with (root / "ended").open("a") as log:
            print(code, file=log)
        if code == 0 or not again:
            signal.pause()
        time.sleep(0.5)

def unload(name, how=signal.SIGTERM):
    here = jobs / name
    if not here.exists():
        sys.exit("Boot-out failed: 3: No such process")
    while not (text := here.read_text()):
        time.sleep(0.05)
    here.unlink()
    keeper, child = json.loads(text)
    os.kill(keeper, how)
    if how == signal.SIGKILL:
        try:
            os.kill(child, how)
        except ProcessLookupError:
            pass

if args[0] == "keep":
    keep(args[1], *json.loads(args[2]))
elif args[0] == "power-off":
    for job in list(jobs.iterdir()):
        unload(job.name, signal.SIGKILL)
elif args[0] == "sign-in":
    for path in agents.glob("*.plist"):
        load(*agent(path))
    for path in links.glob("*"):
        load(*unit(path))
elif (root / "refuses").exists():
    sys.exit((root / "refuses").read_text())
elif tool == "launchctl":
    domain, _, name = args[1].partition(f"gui/{os.getuid()}")
    assert domain == "", args
    if args[0] == "bootstrap":
        load(*agent(Path(args[2])))
    else:
        assert args[0] == "bootout", args
        unload(name[1:])
else:
    assert args.pop(0) == "--user", args
    if args[0] == "enable":
        links.mkdir(exist_ok=True)
        if not (links / args[1]).is_symlink():
            (links / args[1]).symlink_to(units / args[1])
    elif args[0] == "restart":
        if (jobs / args[1]).exists():
            unload(args[1])
        load(*unit(units / args[1]))
    elif args[0] == "stop":
        unload(args[1])
    else:
        assert args[0] in ("show", "daemon-reload"), args
"#;

/// Found only through the `PATH` that `start` had. It works for as long as the
/// file `hold` is there.
const HELPER: &str = r#"#!/usr/bin/env python3
import json, sys, time
from pathlib import Path
root = Path(sys.argv[1])
if "--probe" in sys.argv:
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
    sys.exit(0)
json.load(sys.stdin)
(root / "started").touch()
while (root / "hold").exists():
    time.sleep(0.05)
print(json.dumps(dict(brief="done", edits={"code":"fixed\n"})))
"#;

/// A newer Spool. It notes each call and then does what the old one did. While
/// it looks after the tools, nothing that is kept may run.
const NEWER: &str = r#"#!/bin/sh
here=${0%/*}
alone() {
    for pid in $(cat "$here/kept"); do
        if kill -0 "$pid" 2>/dev/null; then echo "$pid" >> "$here/together"; fi
    done
}
printf '%s\t%s\t%s\t%s\t%s\n' "$$" "$(umask)" "$PWD" "$PATH" "$*" >> "$here/calls"
case "$*" in
*" --kept "*) echo "$$" >> "$here/kept";;
*" upkeep "*)
    alone
    "$here/real" "$@"
    code=$?
    sleep 1
    alone
    exit $code;;
esac
exec "$here/real" "$@"
"#;

struct Place(tempfile::TempDir);

impl Place {
    fn new() -> Self {
        let place = Self(tempfile::tempdir().unwrap());
        let root = place.0.path();
        for folder in ["bin", "agents", "home", "jobs", "tmp"] {
            fs::create_dir(root.join(folder)).unwrap();
        }
        fs::create_dir(place.pool()).unwrap();
        fs::create_dir(place.tools()).unwrap();
        executable(&root.join("bin/launchctl"), SYSTEM);
        symlink("launchctl", root.join("bin/systemctl")).unwrap();
        executable(&root.join("agents/helper"), HELPER);
        // Its own file, because a test puts another one in its place.
        if fs::hard_link(env!("CARGO_BIN_EXE_spool"), place.program()).is_err() {
            support::install_cli(&place.program());
        }
        symlink(env!("CARGO_BIN_EXE_spool"), place.tools().join("real")).unwrap();
        let pool = json!({"version":1,"default":"solo",
            "resources":{"solo":{"group":"here","units":1,"context_bytes":8192,"probe":true,
                "command":["helper",place.pool()]}},
            "groups":{"here":{"billing":"local","slots":1,"limit":30}},
            "actions":{"solo":{"writer":"solo"}}});
        fs::write(place.at("pool.json"), pool.to_string()).unwrap();
        fs::write(place.at("code"), "broken\n").unwrap();
        let mission = json!({"version":1,"family":"repair","goal":"Fix it.","root":".",
            "files":["code"],"writable":["code"],"verify":["grep","-qx","fixed","code"],
            "budget":2,"timeout_ms":300_000});
        fs::write(place.at("m.json"), mission.to_string()).unwrap();
        place
    }

    /// All of these mean something to a shell, to XML or to systemd.
    fn pool(&self) -> PathBuf {
        self.0.path().join(r#"home/it's <50%h> & a "Größe" $HOME"#)
    }
    fn at(&self, name: &str) -> PathBuf {
        self.pool().join(name)
    }
    fn tools(&self) -> PathBuf {
        self.0.path().join(r#"100% of "Größe" & $PATH's <bin>"#)
    }
    fn program(&self) -> PathBuf {
        self.tools().join("spool")
    }

    fn command(&self, program: &Path, args: &[&str]) -> Command {
        let (root, path) = (self.0.path(), std::env::var("PATH").unwrap());
        let (bin, agents) = (root.join("bin"), root.join("agents"));
        let mut command = Command::new(program);
        command
            .current_dir(self.pool())
            .env("HOME", root.join("home"))
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_CACHE_HOME")
            .env("PLAIN_PATH", &path)
            .env(
                "PATH",
                format!("{}:{}:{path}", bin.display(), agents.display()),
            )
            .env("PROVIDER_API_KEY", "never-write-this")
            // Nothing is kept going among temporary files, and all of this is.
            .env("TMPDIR", root.join("tmp"))
            .args(args);
        command
    }
    fn run(&self, args: &[&str]) -> std::process::Output {
        self.command(&self.program(), args).output().unwrap()
    }
    fn json(&self, args: &[&str]) -> Value {
        let out = self.run(args);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?}: {err}");
        serde_json::from_slice(&out.stdout).unwrap()
    }
    fn error(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let said: Value = serde_json::from_slice(&out.stderr).unwrap();
        said["error"].as_str().unwrap().to_owned()
    }
    fn start(&self, command: &str) -> Value {
        let mut args = vec!["service", "start"];
        args.extend(command.split(' '));
        self.json(&args)
    }
    fn status(&self) -> Value {
        self.json(&["service", "status"])
    }
    /// What the app knows about it.
    fn kept_queue(&self) -> Value {
        self.json(&["status", "--jobs"])["queue"]["kept"].take()
    }
    fn kept(&self) -> Vec<String> {
        let commands = self.status()["commands"].take();
        commands.as_object().unwrap().keys().cloned().collect()
    }
    /// What the system does when nobody asks it.
    fn system(&self, what: &str) {
        let tool = self.0.path().join("bin/launchctl");
        let out = self.command(&tool, &[what]).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{what}: {err}");
    }
    /// All that the system would start at the next sign-in.
    fn entries(&self) -> Vec<PathBuf> {
        let home = self.0.path().join("home");
        let folder = home.join(if cfg!(target_os = "macos") {
            "Library/LaunchAgents"
        } else {
            ".config/systemd/user/default.target.wants"
        });
        let files = fs::read_dir(folder).into_iter().flatten();
        files.map(|file| file.unwrap().path()).collect()
    }
    fn supervisor(&self) -> i32 {
        let mut found = 0;
        self.until("a supervisor", || {
            let job = fs::read_dir(self.0.path().join("jobs")).unwrap().next();
            let text = job.and_then(|job| fs::read(job.unwrap().path()).ok());
            let pids: Option<[i32; 2]> = text.and_then(|raw| serde_json::from_slice(&raw).ok());
            found = pids.map_or(0, |pids| pids[1]);
            found > 0
        });
        found
    }

    /// The rows of the log about one kind of event.
    fn events(&self, kind: &str) -> Vec<Value> {
        let log = fs::read_to_string(self.at(".spool/service.log")).unwrap_or_default();
        let rows = log.lines().map(|row| serde_json::from_str(row).unwrap());
        rows.filter(|row: &Value| row["event"] == kind).collect()
    }
    /// The process that was started last under this name.
    fn pid(&self, name: &str) -> i32 {
        let rows = self.events("started");
        let row = rows.iter().rfind(|row| row["name"] == name).unwrap();
        row["pid"].as_i64().unwrap().try_into().unwrap()
    }
    /// What each supervisor ended with, one line for one.
    fn ended(&self) -> String {
        fs::read_to_string(self.0.path().join("ended")).unwrap_or_default()
    }
    fn until(&self, what: &str, mut done: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(300);
        while !done() {
            let log = || fs::read_to_string(self.at(".spool/service.log"));
            assert!(Instant::now() < end, "no {what}: {:?}", log());
            thread::sleep(Duration::from_millis(50));
        }
    }
    fn until_status(&self, name: &str, status: &str) -> Value {
        let mut row = Value::Null;
        self.until(&format!("{name} {status}"), || {
            row = self.status()["commands"][name].take();
            row["status"] == status
        });
        row
    }

    /// Lets the time pass that a command has to wait.
    fn hurry(&self) {
        let lock = File::open(self.at(".spool/service-edit.lock")).unwrap();
        lock.lock().unwrap();
        let mut book = self.record();
        for kept in book["commands"].as_object_mut().unwrap().values_mut() {
            kept["next_at"] = json!(1);
        }
        fs::write(self.at(".spool/service.json"), book.to_string()).unwrap();
    }
    fn record(&self) -> Value {
        serde_json::from_slice(&fs::read(self.at(".spool/service.json")).unwrap()).unwrap()
    }

    /// Another program at the same path, as an update leaves it.
    fn update(&self) {
        let new = self.tools().join("newer");
        fs::write(self.tools().join("kept"), "").unwrap();
        executable(&new, NEWER);
        fs::rename(new, self.program()).unwrap();
    }
    /// How the newer program was called: process, umask, folder, `PATH` and
    /// arguments.
    fn calls(&self, part: &str) -> Vec<[String; 5]> {
        let calls = fs::read_to_string(self.tools().join("calls")).unwrap_or_default();
        let calls = calls.lines().map(|line| {
            let mut fields = line.split('\t').map(str::to_owned);
            [(); 5].map(|()| fields.next().unwrap())
        });
        calls.filter(|call| call[4].contains(part)).collect()
    }

    /// A job that is at work until `hold` is removed.
    fn hold(&self) {
        fs::write(self.at("hold"), "").unwrap();
        self.json(&["queue", "add", "m.json", "--id", "job"]);
    }
    fn job(&self) -> String {
        let job = self.json(&["queue", "status", "job"]);
        job["status"].as_str().unwrap_or_default().to_owned()
    }

    /// Stops all of it. Nothing may be left, now and after the next sign-in.
    fn end(self) {
        self.json(&["service", "stop"]);
        assert_eq!(self.entries(), [] as [PathBuf; 0]);
        self.until("end of the supervisor", || {
            fs::read_dir(self.0.path().join("jobs")).unwrap().count() == 0
        });
        assert!(!self.at(".spool/service.json").exists());
        let status = self.status();
        assert_eq!(status["commands"], json!({}));
        assert_eq!(
            (&status["running"], &status["starts_at_sign_in"]),
            (&json!(false), &json!(false))
        );
        self.system("sign-in");
        assert_eq!(fs::read_dir(self.0.path().join("jobs")).unwrap().count(), 0);
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        // After a failed test something can still run. What was kept ends by
        // itself once its supervisor is gone.
        let _ = fs::remove_file(self.at("hold"));
        let tool = self.0.path().join("bin/launchctl");
        let mut off = self.command(&tool, &["power-off"]);
        let _ = off.current_dir("/").output();
    }
}

fn executable(path: &Path, text: &str) {
    fs::write(path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

/// Zero asks whether a process that this test started is still there.
fn kill(pid: i32, signal: i32) -> bool {
    // SAFETY: plain call without memory.
    unsafe { libc::kill(pid, signal) == 0 }
}

fn says(row: &Value, field: &str, words: &str) -> bool {
    row[field].as_str().unwrap_or_default().contains(words)
}

fn pause(row: &Value) -> u64 {
    row["next_at"].as_u64().unwrap() - row["ended_at"].as_u64().unwrap()
}

#[test]
fn each_round_starts_all_of_them_again_and_the_tools_are_renewed_in_between() {
    let place = Place::new();
    let first = place.start("queue work --live --all-in --for-seconds 1");
    assert_eq!(first["command"], "spool queue work --live --all-in");
    let linger = says(&first, "summary", "loginctl enable-linger");
    assert_eq!(linger, cfg!(target_os = "linux"));
    // Another pool in the same folder has the same supervisor.
    fs::copy(place.at("pool.json"), place.at("other.json")).unwrap();
    let phone = "--pool other.json service start --name phone remote serve --port 0";
    place.json(&phone.split(' ').collect::<Vec<_>>());
    assert_eq!(place.entries().len(), 1);
    let supervisor = place.supervisor();
    assert_eq!(place.events("renewed").len(), 0);
    place.update();
    let before = place.events("upkeep").len();
    place.until("three more rounds", || {
        place.events("upkeep").len() >= before + 3
    });

    // One that has no end of its own ends with the others, so nothing ran.
    assert!(!place.tools().join("together").exists());
    for name in ["queue", "phone"] {
        let rows = place.events("started");
        let count = rows.iter().filter(|row| row["name"] == name).count();
        assert!(count >= 3, "{name}: {count}");
        assert_eq!(place.record()["commands"][name]["pause"], 0);
    }
    let [_, mask, _, path, args] = &place.calls(" upkeep ")[0];
    assert!(args.ends_with("upkeep maintain --if-due --all-in --live"));
    assert!(path.contains("/agents:"));
    assert_eq!(place.events("upkeep")[0]["status"], "disabled");

    let phone = &place.calls(" --kept remote ")[0];
    assert!(phone[4].contains("other.json --kept remote"), "{phone:?}");

    // The same process became the new program, which the system cannot notice.
    let renewed = &place.calls(" service run")[0];
    assert_eq!(renewed[0], supervisor.to_string());
    assert_eq!(place.ended(), "");

    // An agent finds what it would find after `start`, and others may read what
    // it writes if they may read what this person writes.
    let work = &place.calls(" --kept queue work ")[0];
    let own = Command::new("sh").args(["-c", "umask"]).output().unwrap();
    let own = String::from_utf8(own.stdout).unwrap();
    assert_eq!([mask, &renewed[1], &work[1]], [own.trim(); 3]);
    assert_eq!(Path::new(&work[2]), place.pool().canonicalize().unwrap());
    assert!(work[3].contains("/agents:"));

    // Only `start` knew where agents are. Nobody wrote down what else it knew.
    assert!(!renewed[3].contains("/agents:"));
    let entry = fs::read_to_string(&place.entries()[0]).unwrap();
    let record = place.record().to_string();
    assert!(record.contains("/agents:") && !entry.contains("/agents"));
    assert!(!record.contains("never-write-this") && !entry.contains("never-write-this"));
    place.end();
}

#[test]
fn a_crash_ends_nothing_for_good() {
    let place = Place::new();
    place.hold();
    place.start("queue work --live");
    place.until("worker", || place.at("started").exists());
    let seconds = &place.events("started")[0]["seconds"];
    assert_eq!(seconds, 14400, "a round takes four hours if nobody says");

    // The one that supervises. What it left behind finishes its job alone, and
    // the next one waits for that.
    let old = place.supervisor();
    assert!(kill(old, libc::SIGKILL));
    let row = place.until_status("queue", "waiting");
    assert!(says(&row, "error", "busy"));
    assert_eq!(pause(&row), 60, "another one at work is no failure");
    assert_ne!(place.supervisor(), old);
    fs::remove_file(place.at("hold")).unwrap();
    place.until("end of the shift", || {
        place.json(&["status", "--jobs"])["queue"]["consumer_active"] == false
    });
    assert_eq!(place.job(), "verified");
    place.hurry();
    place.until_status("queue", "running");

    // The one that is kept. What it printed last is not why it ended.
    place.start("remote serve --port 0");
    for wait in [10, 20] {
        assert!(kill(place.pid("remote"), libc::SIGKILL));
        let row = place.until_status("remote", "failed");
        assert!(says(&row, "error", "signal: 9"), "{row}");
        assert_eq!(pause(&row), wait);
        place.hurry();
        place.until_status("remote", "running");
    }
    let now = place.status();
    assert!(says(&now, "summary", "Before that it failed: signal: 9"));
    assert_eq!(now["commands"]["queue"]["status"], "running");

    // Nobody has to start the shift after this one. As long as the supervisor
    // is held, it has not begun.
    let supervisor = place.supervisor();
    assert!(kill(supervisor, libc::SIGSTOP));
    assert!(kill(place.pid("queue"), libc::SIGKILL));
    place.json(&["queue", "add", "m.json", "--id", "next"]);
    let mut now = Value::Null;
    place.until("end of the shift", || {
        now = place.json(&["status"]);
        now["queue"]["consumer_active"] == false
    });
    assert_eq!(now["next"], "between_shifts");
    assert!(kill(supervisor, libc::SIGCONT));
    place.end();
}

#[test]
fn it_goes_on_after_a_restart_and_the_next_sign_in() {
    let place = Place::new();
    place.start("queue work --live --for-seconds=1");
    place.start("usage --watch 60");
    let old = place.supervisor();
    place.system("power-off");
    place.until("end of the old one", || !kill(old, 0));
    let off = place.status();
    assert_eq!(off["running"], false);
    assert_eq!(off["starts_at_sign_in"], true);
    assert_eq!(off["commands"]["queue"]["status"], "off");
    assert!(place.kept_queue().is_null());
    let answer = place.json(&["service", "stop", "usage"]);
    assert_eq!(answer["finishing"], json!([]));
    place.system("sign-in");
    let count = place.events("started").len();
    place.until("two more rounds", || {
        place.events("started").len() >= count + 2
    });
    assert_eq!(place.kept(), ["queue"]);
    place.end();
}

#[test]
fn a_command_that_cannot_do_its_work_waits_longer_each_time() {
    let place = Place::new();
    let start = || {
        let out = place.run(&["service", "start", "improve", "run", "missing.json"]);
        assert_eq!(out.status.code(), Some(1));
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let row = start();
    assert_eq!((&row["status"], pause(&row)), (&json!("failed"), 10));
    assert!(says(&row, "error", "cannot find missing.json"));
    assert!(says(&row, "summary", "starts again in"));
    assert!(says(&row, "summary", "cannot find missing.json"));
    // The next try has only what is left of the round.
    thread::sleep(Duration::from_secs(1));
    for (starts, wait) in [(2, 20), (3, 40)] {
        place.hurry();
        place.until("another try", || {
            place.status()["commands"]["improve"]["starts"] == starts
        });
        assert_eq!(pause(&place.until_status("improve", "failed")), wait);
    }
    let seconds = |at: usize| place.events("started")[at]["seconds"].as_u64();
    assert!(seconds(1) < seconds(0));
    // Whoever asks again does not want to wait.
    assert_eq!(pause(&start()), 10);

    // It cannot even start.
    let folder = place.at("folder");
    fs::create_dir(&folder).unwrap();
    let args = "--pool ../pool.json service start queue work --live";
    let args: Vec<_> = args.split(' ').collect();
    let mut other = place.command(&place.program(), &args);
    let other = other.current_dir(&folder).stdout(Stdio::null());
    assert!(other.status().unwrap().success());
    fs::remove_dir(&folder).unwrap();
    assert!(kill(place.pid("queue"), libc::SIGKILL));
    place.until_status("queue", "failed");
    place.hurry();
    place.until("word of the folder", || {
        says(&place.kept_queue(), "error", "cannot start")
    });
    place.end();
}

#[test]
fn status_does_not_promise_a_long_wait_after_the_clock_moves_back() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    let life = File::create(place.at(".spool/service.lock")).unwrap();
    life.lock().unwrap();
    let record = json!({"version":1,"commands":{
        "usage":{"args":["usage","--watch","60"],"ended_at":1,"next_at":u64::MAX}
    }});
    fs::write(place.at(".spool/service.json"), record.to_string()).unwrap();

    let status = place.status();
    assert!(
        says(&status, "summary", "starts again with the next round"),
        "{status}"
    );
}

#[test]
fn a_large_saved_pause_stays_bounded_after_a_failure() {
    let place = Place::new();
    let out = place.run(&["service", "start", "improve", "run", "missing.json"]);
    assert_eq!(out.status.code(), Some(1));
    let old = place.supervisor();
    place.system("power-off");
    place.until("end of the old one", || !kill(old, 0));

    let mut book = place.record();
    book["commands"]["improve"]["starts"] = json!(u64::MAX);
    book["commands"]["improve"]["pause"] = json!(1_u64 << 63);
    book["commands"]["improve"]["next_at"] = json!(1);
    fs::write(place.at(".spool/service.json"), book.to_string()).unwrap();
    place.system("sign-in");
    place.until("another failure", || {
        place.record()["commands"]["improve"]["pause"] == 600
    });
    assert_eq!(place.record()["commands"]["improve"]["starts"], u64::MAX);
    place.end();
}

#[test]
fn stop_lets_the_work_finish_and_answers_at_once() {
    let place = Place::new();
    place.hold();
    place.start("remote serve --port 0");
    let queue = place.start("--allow-sleep queue work --live");
    assert_eq!(queue["command"], "spool --allow-sleep queue work --live");
    place.until("worker", || place.at("started").exists());

    let answer = place.json(&["service", "stop", "queue"]);
    assert_eq!(answer["stopped"], json!(["queue"]));
    assert_eq!(answer["finishing"], json!(["queue"]));
    assert_eq!(place.status()["commands"]["queue"]["status"], "stopping");
    place.until("word of it where everyone looks", || {
        place.json(&["status", "--jobs"])["queue"]["stopping"] == true
    });
    assert_eq!(place.entries().len(), 1, "the phone is still served");

    // Somebody changes their mind. The old one has to finish first.
    let again = place.start("queue work --live");
    assert_eq!(
        (&again["status"], &again["starts"]),
        (&json!("waiting"), &json!(0))
    );
    assert_eq!(place.events("started").len(), 2);
    fs::remove_file(place.at("hold")).unwrap();
    place.until_status("queue", "running");
    assert_eq!(place.job(), "verified");

    // Somebody else is so quick that the supervisor cannot have seen the stop.
    let old = place.pid("queue");
    place.json(&["service", "stop", "queue"]);
    place.start("queue work --live");
    place.until("a new one", || place.pid("queue") != old);
    place.until_status("queue", "running");

    // Now for good. The other one never noticed.
    place.json(&["service", "stop", "queue"]);
    place.until("end of the queue", || place.kept() == ["remote"]);
    assert_eq!(place.until_status("remote", "running")["starts"], 1);
    let error = place.error(&["service", "stop", "queue"]);
    assert!(error.contains("This is: remote"), "{error}");
    assert!(
        error.contains("To see their status: spool service status"),
        "{error}"
    );

    // The last one takes the entry along at once. Until the supervisor is
    // gone, a new command finds it at work.
    place.json(&["service", "stop"]);
    assert_eq!(place.entries().len(), 0);
    place.start("queue work --live");
    assert_eq!(place.entries().len(), 1);
    place.until_status("queue", "running");
    place.end();
}

#[test]
fn whoever_stops_the_queue_means_it() {
    let place = Place::new();
    place.start("remote serve --port 0");
    assert!(place.kept_queue().is_null());
    let first = place.start("--name nights queue work --live");
    let same = place.start("--name nights queue work --live");
    assert_eq!(
        same["since"], first["since"],
        "the same again changes nothing"
    );
    let ended = place.events("ended").len();
    assert_eq!(ended, 0, "it waits for jobs if nobody says how long");
    assert_eq!(place.kept_queue(), json!({"error":null}));
    place.json(&["queue", "stop"]);
    assert!(place.kept_queue().is_null());
    place.until("end of the queue", || place.kept() == ["remote"]);
    assert!(kill(place.supervisor(), libc::SIGKILL));
    place.until("next supervisor", || place.events("began").len() == 2);
    // The run from before the kill can still look running until the new
    // supervisor starts this command again.
    place.until("remote started again", || {
        place.status()["commands"]["remote"]["starts"] == 2
    });
    let row = place.until_status("remote", "running");
    assert_eq!(row["ended"], "cut off", "nobody saw how it ended");
    assert_eq!(place.kept(), ["remote"]);

    // That stop is over for whoever starts it now.
    place.start("queue work --live");
    place.json(&["service", "stop", "remote"]);
    place.until_status("queue", "running");
    place.json(&["queue", "stop"]);
    place.until("end of all", || place.entries().is_empty());
    place.end();
}

#[test]
fn there_is_never_a_second_supervisor() {
    let place = Place::new();
    let start = |name| {
        let args = ["service", "start", "--name", name, "usage", "--watch", "60"];
        place
            .command(&place.program(), &args)
            .stdout(Stdio::null())
            .spawn()
            .unwrap()
    };
    let all = ["a", "b", "c"];
    for mut one in all.map(start) {
        assert!(one.wait().unwrap().success());
    }
    assert_eq!(place.kept(), all);
    assert_eq!(place.events("began").len(), 1);

    let mut other = place
        .command(&place.program(), &["service", "run"])
        .spawn()
        .unwrap();
    place.start("--name a queue work --live --for-seconds 1");
    place.json(&["service", "stop", "b"]);
    place.json(&["service", "stop", "c"]);
    let count = place.events("upkeep").len();
    place.until("two more rounds", || {
        place.events("upkeep").len() >= count + 2
    });
    assert_eq!(place.events("began").len(), 1);
    assert!(other.try_wait().unwrap().is_none());

    // It goes on once the first one is gone.
    place.system("power-off");
    place.until("the other one", || place.events("began").len() == 2);
    place.until_status("a", "running");
    place.json(&["service", "stop"]);
    assert!(other.wait().unwrap().success());
    place.end();
}

#[test]
fn it_sorts_itself_out_after_a_power_failure() {
    let place = Place::new();
    let record = place.at(".spool/service.json");
    let begin = || {
        place.start("queue work --live --for-seconds 1");
        place.system("power-off");
    };

    // Half a record, and one that nobody knows. The system must not try again
    // and again.
    for (count, text) in [(1, r#"{"version":1,"comm"#), (2, r#"{"version":2}"#)] {
        begin();
        fs::write(&record, text).unwrap();
        place.system("sign-in");
        place.until("end", || place.ended() == "0\n".repeat(count));
        assert_eq!(place.events("unreadable").len(), count);
        let status = place.status();
        assert!(says(&status, "error", "service.json"));
        assert!(says(&status, "summary", "spool service start"));
    }
    place.json(&["service", "stop"]);
    assert!(place.entries().is_empty() && !record.exists());

    // One that cannot be read right now, such as on a bad disk. Here the system
    // has to try again.
    fs::create_dir(&record).unwrap();
    assert!(place.error(&["service", "run"]).contains("service.json"));
    fs::remove_dir(&record).unwrap();

    // An entry without a record.
    begin();
    fs::remove_file(&record).unwrap();
    place.system("sign-in");
    place.until("end", || place.entries().is_empty() && !record.exists());

    // A record without an entry.
    begin();
    fs::remove_file(&place.entries()[0]).unwrap();
    let status = place.status();
    assert_eq!(status["starts_at_sign_in"], false);
    assert!(says(&status, "summary", "does not know"));
    place.start("queue work --live --for-seconds 1");
    assert_eq!(place.status()["starts_at_sign_in"], true);
    place.end();
}

#[test]
fn a_deleted_pool_stays_deleted_and_a_late_disk_is_waited_for() {
    let place = Place::new();
    place.start("queue work --live");
    let shift = place.pid("queue");
    let away = place.0.path().join("away");
    fs::rename(place.pool(), &away).unwrap();
    place.until("end", || place.ended().ends_with("0\n") && !kill(shift, 0));
    assert!(!place.pool().exists());

    // The folder for a disk can be there before the disk.
    let disk = place.0.path().join("disk");
    fs::create_dir(&disk).unwrap();
    let pool = disk.join("factory/pool.json");
    let args = ["--pool", pool.to_str().unwrap(), "service", "run"];
    let mut late = place.command(&place.program(), &args);
    let mut late = late.current_dir("/").spawn().unwrap();
    thread::sleep(Duration::from_secs(1));
    assert!(late.try_wait().unwrap().is_none());
    fs::remove_file(away.join(".spool/service.json")).unwrap();
    fs::rename(&away, disk.join("factory")).unwrap();
    assert!(late.wait().unwrap().success());

    // A folder that is there but closed can be opened, so the system has to
    // try again. macOS asks the person first.
    let closed = |mode| fs::set_permissions(disk.join("factory"), fs::Permissions::from_mode(mode));
    closed(0o000).unwrap();
    let mut command = place.command(&place.program(), &args);
    support::like_anyone(&mut command);
    let code = command
        .current_dir("/")
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .code();
    closed(0o700).unwrap();
    assert_eq!(code, Some(2));
}

#[test]
fn a_system_that_refuses_leaves_nothing_behind() {
    let place = Place::new();
    let why = "Failed to connect to bus: No medium found";
    fs::write(place.0.path().join("refuses"), why).unwrap();
    let error = place.error(&["service", "start", "queue", "work", "--live"]);
    assert!(error.contains(why), "{error}");
    assert_eq!(error.contains("needs systemd"), cfg!(target_os = "linux"));
    assert!(place.entries().is_empty() && place.events("began").is_empty());
    assert!(!place.at(".spool/service.json").exists());
}

#[test]
fn only_what_can_run_for_long_is_kept() {
    let place = Place::new();
    place.status();
    assert!(!place.at(".spool").exists(), "to look changes nothing");
    for (command, why) in [
        ("queue wrk", "there is no command wrk"),
        ("queue work --jobs many", "invalid value 'many'"),
        ("improve run", "<PROGRAM>"),
        ("status", "spool status ends by itself"),
        ("usage", "spool usage ends by itself"),
        ("usage", "usage --watch 60"),
        ("remote devices", "spool remote devices ends by itself"),
        ("improve run improve.json --plan", "--plan only shows"),
        (
            "improve run improve.json --plan",
            "To see the plan, run spool improve run with --plan",
        ),
        (
            "queue work --pool a.json",
            "spool --pool POOL service start queue work",
        ),
        ("--name a/b queue work", "identifier"),
    ] {
        let args: Vec<_> = ["service", "start"]
            .into_iter()
            .chain(command.split(' '))
            .collect();
        let error = place.error(&args);
        assert!(error.contains(why), "{command}: {error}");
    }
    // All other tests of Spool are in the usual place for temporary files, so
    // no mistake in one can add anything to the sign-in of this computer.
    let args = ["service", "start", "queue", "work"];
    let mut usual = place.command(&place.program(), &args);
    let out = usual.env("TMPDIR", place.0.path()).output().unwrap();
    assert!(String::from_utf8_lossy(&out.stderr).contains("temporary files"));
    assert!(place.entries().is_empty() && !place.at(".spool/service.json").exists());
}

#[test]
fn a_kept_command_ends_kindly_once_nobody_holds_its_input() {
    let place = Place::new();
    for command in [
        "queue work --live --for-seconds 600",
        "remote serve --port 0",
        "usage --watch 60",
    ] {
        let args: Vec<_> = ["--kept"].into_iter().chain(command.split(' ')).collect();
        let mut kept = place.command(&place.program(), &args);
        let mut kept = kept
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        thread::sleep(Duration::from_secs(1));
        assert!(kept.try_wait().unwrap().is_none(), "{command}");
        drop(kept.stdin.take());
        assert!(kept.wait().unwrap().success(), "{command}");
    }
}

#[test]
fn a_superseded_run_does_not_write_the_record_when_it_ends() {
    let place = Place::new();
    place.hold();
    place.start("queue work --live");
    place.until("worker", || place.at("started").exists());
    let next = place.start("--name queue usage --watch 60");
    assert_eq!(next["status"], "waiting");
    fs::remove_file(place.at("hold")).unwrap();
    place.until_status("queue", "running");
    place.json(&["service", "stop"]);
    place.until("end of the supervisor", || {
        !place.events("finished").is_empty()
    });
    let finished = &place.events("finished")[0];
    // Both starts and only the last end change the record.
    assert_eq!(finished["record_writes"], 3, "{finished}");
    place.end();
}

#[test]
fn starting_a_waiting_command_again_keeps_it_waiting() {
    let place = Place::new();
    place.hold();
    place.start("queue work --live");
    place.until("worker", || place.at("started").exists());

    let first = place.start("queue work --live --all-in");
    assert_eq!(first["status"], "waiting");
    let second = place.start("queue work --live --all-in");
    assert_eq!(second["status"], "waiting");
    let stop = place.json(&["service", "stop", "queue"]);
    assert_eq!(stop["finishing"], json!(["queue"]));

    fs::remove_file(place.at("hold")).unwrap();
    place.until("end of the queue", || place.kept().is_empty());
    place.end();
}

#[test]
fn starting_the_same_command_again_leaves_the_sign_in_entry_in_place() {
    let place = Place::new();
    place.start("usage --watch 60");
    let entry = place.entries()[0].clone();
    let record = place.at(".spool/service.json");
    let stamp = |path: &Path| fs::metadata(path).unwrap().modified().unwrap();
    let mut inode = fs::metadata(&entry).unwrap().ino();
    let mut written = stamp(&record);
    let (mut replacements, mut writes) = (0, 0);
    for _ in 0..2 {
        place.start("usage --watch 60");
        let now = fs::metadata(&entry).unwrap().ino();
        replacements += usize::from(now != inode);
        inode = now;
        // The same again changes nothing, so the record is not written either.
        let at = stamp(&record);
        writes += usize::from(at != written);
        written = at;
    }
    assert_eq!((replacements, writes), (0, 0));
    place.end();
}

#[test]
fn start_reads_the_record_once_while_it_waits_for_the_first_run() {
    let place = Place::new();
    let row = place.start("usage --watch 60");
    assert_eq!(row["status"], "running");
    assert_eq!(row["record_reads"], json!(1));
    place.end();
}

#[test]
fn a_quiet_round_is_not_read_again_and_again() {
    let place = Place::new();
    place.start("usage --watch 60");
    thread::sleep(Duration::from_secs(4));
    place.json(&["service", "stop"]);
    place.until("end of the supervisor", || {
        !place.events("finished").is_empty()
    });
    let finished = &place.events("finished")[0];
    let reads = finished["record_reads"].as_u64().unwrap();
    assert!(reads <= 5, "{finished}");
    assert_eq!(finished["stop_checks"], json!(0));
    place.end();
}

#[test]
fn a_running_queue_is_not_checked_for_stops_at_every_look() {
    let place = Place::new();
    place.start("queue work --live");
    thread::sleep(Duration::from_secs(4));
    place.json(&["service", "stop"]);
    place.until("end of the supervisor", || {
        !place.events("finished").is_empty()
    });
    let finished = &place.events("finished")[0];
    let checks = finished["stop_checks"].as_u64().unwrap();
    assert!((1..=3).contains(&checks), "{finished}");
    place.end();
}

#[test]
fn a_paused_command_is_not_checked_for_queue_stops() {
    let place = Place::new();
    let out = place.run(&["service", "start", "improve", "run", "missing.json"]);
    assert_eq!(out.status.code(), Some(1));
    let old = place.supervisor();
    place.system("power-off");
    place.until("end of the old one", || !kill(old, 0));

    let mut book = place.record();
    let next_at = book["commands"]["improve"]["next_at"].as_u64().unwrap();
    book["commands"]["improve"]["next_at"] = json!(next_at + 60);
    fs::write(place.at(".spool/service.json"), book.to_string()).unwrap();
    place.system("sign-in");
    place.until("next supervisor", || place.events("began").len() == 2);
    thread::sleep(Duration::from_secs(2));
    place.json(&["service", "stop"]);
    place.until("end of the supervisor", || {
        !place.events("finished").is_empty()
    });
    let finished = &place.events("finished")[0];
    assert_eq!(finished["stop_checks"], json!(0), "{finished}");
    place.end();
}

#[test]
fn stopping_an_unknown_command_explains_an_empty_service() {
    let place = Place::new();
    let error = place.error(&["service", "stop", "other"]);
    assert!(error.contains("Nothing is kept going."), "{error}");
    assert!(error.contains("spool service status"), "{error}");
}

#[test]
fn stop_does_not_list_a_stopping_command_as_kept_going() {
    let place = Place::new();
    place.hold();
    place.start("queue work --live");
    place.until("worker", || place.at("started").exists());

    place.json(&["service", "stop", "queue"]);
    let error = place.error(&["service", "stop", "other"]);
    assert!(error.contains("Nothing is"), "{error}");

    fs::remove_file(place.at("hold")).unwrap();
    place.until("end of the queue", || place.kept().is_empty());
    place.end();
}

#[test]
fn repeated_stops_leave_an_empty_record_in_place() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    let life = File::create(place.at(".spool/service.lock")).unwrap();
    life.lock().unwrap();
    let record = place.at(".spool/service.json");
    fs::write(&record, r#"{"version":1,"commands":{}}"#).unwrap();

    let mut inode = fs::metadata(&record).unwrap().ino();
    let mut replacements = 0;
    for _ in 0..20 {
        let answer = place.json(&["service", "stop"]);
        assert_eq!(answer["stopped"], json!([]));
        let now = fs::metadata(&record).unwrap().ino();
        replacements += usize::from(now != inode);
        inode = now;
    }
    assert_eq!(replacements, 0);
}

#[test]
fn repeated_stops_leave_the_record_in_place_while_work_finishes() {
    let place = Place::new();
    place.hold();
    place.start("queue work --live");
    place.until("worker", || place.at("started").exists());
    let stop = || place.json(&["service", "stop", "queue"]);
    assert_eq!(stop()["stopped"], json!(["queue"]));

    let record = place.at(".spool/service.json");
    let mut inode = fs::metadata(&record).unwrap().ino();
    let mut replacements = 0;
    for _ in 0..20 {
        let answer = stop();
        assert_eq!(answer["already"], json!(["queue"]));
        assert_eq!(answer["finishing"], json!(["queue"]));
        let now = fs::metadata(&record).unwrap().ino();
        replacements += usize::from(now != inode);
        inode = now;
    }
    assert_eq!(replacements, 0);
    fs::remove_file(place.at("hold")).unwrap();
    place.end();
}

#[test]
fn stop_says_when_the_record_cannot_be_removed() {
    let place = Place::new();
    let state = place.at(".spool");
    fs::create_dir(&state).unwrap();
    for lock in ["service.lock", "service-edit.lock"] {
        fs::write(state.join(lock), "").unwrap();
    }
    let record = r#"{"version":1,"commands":{"usage":{"args":["usage","--watch","60"]}}}"#;
    fs::write(state.join("service.json"), record).unwrap();
    let closed = |mode| fs::set_permissions(&state, fs::Permissions::from_mode(mode)).unwrap();
    closed(0o500);
    let mut command = place.command(&place.program(), &["service", "stop"]);
    support::like_anyone(&mut command);
    let out = command.output().unwrap();
    closed(0o700);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("service.json"));
}

#[test]
fn a_stopped_command_has_no_next_start() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    let life = File::create(place.at(".spool/service.lock")).unwrap();
    life.lock().unwrap();
    let record = json!({"version":1,"commands":{
        "usage":{"args":["usage","--watch","60"],"next_at":123}
    }});
    fs::write(place.at(".spool/service.json"), record.to_string()).unwrap();

    assert_eq!(place.status()["commands"]["usage"]["next_at"], 123);
    place.json(&["service", "stop", "usage"]);
    let row = &place.status()["commands"]["usage"];
    assert_eq!(row["status"], "stopping");
    assert!(row["next_at"].is_null(), "{row}");
}

#[test]
fn a_repeated_stop_says_what_was_already_stopped() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    let record = json!({"version":1,"commands":{
        "improve":{"args":["improve","run","missing.json"],"stopped":true},
        "remote":{"args":["remote","serve","--port","0"]}
    }});
    fs::write(place.at(".spool/service.json"), record.to_string()).unwrap();

    let answer = place.json(&["service", "stop", "improve"]);

    assert_eq!(answer["stopped"], json!([]));
    assert_eq!(answer["already"], json!(["improve"]));
    assert_eq!(answer["summary"], "Already stopped: improve");
    assert!(place.record()["commands"]["remote"].is_object());
}

#[test]
fn a_yes_to_other_projects_is_kept_going_until_it_is_taken_back() {
    let place = Place::new();
    let gh = place.0.path().join("bin/gh");
    executable(&gh, "#!/bin/sh\necho operator\n");
    let mut pool: Value =
        serde_json::from_slice(&fs::read(place.at("pool.json")).unwrap()).unwrap();
    pool["resources"]["solo"]["command"] = json!(["python3", "worker.py", "claude"]);
    fs::write(place.at("pool.json"), pool.to_string()).unwrap();
    let yes = place.at(".spool/leftovers.json");
    // Without --accounts, only plans would take part, and there is none.
    let nobody = place.error(&["contribute", "--weekly", "--yes"]);
    assert!(
        nobody.contains("no worker of this pool can help"),
        "{nobody}"
    );

    let begin = ["contribute", "--weekly", "--accounts", "here", "--yes"];
    fs::write(place.0.path().join("refuses"), "not today").unwrap();
    assert_eq!(place.run(&begin).status.code(), Some(2));
    assert!(!yes.exists());
    fs::remove_file(place.0.path().join("refuses")).unwrap();

    let on = place.json(&begin);
    let said = on["summary"].as_str().unwrap();
    assert!(
        said.contains("goes to ashlrai/spool, at most 50% of each"),
        "{said}"
    );
    assert!(said.contains("spool contribute --stop"), "{said}");
    assert_eq!(
        (&on["runs"], place.kept()),
        (&json!(true), vec!["contribute".into()])
    );
    assert_eq!(
        place.json(&["status"])["leftovers"]["yes"]["accounts"],
        json!(["here"])
    );

    place.json(&["contribute", "--stop"]);
    assert!(!yes.exists());
    place.until("end of the round", || place.kept().is_empty());

    // Taken back while nothing runs, it does not begin again at the next sign-in either.
    place.json(&begin);
    place.system("power-off");
    place.json(&["contribute", "--stop"]);
    assert_eq!(place.kept(), Vec::<String>::new());
    assert_eq!(place.entries(), Vec::<PathBuf>::new());
    let off = place.json(&["contribute", "--results"]);
    assert!(
        off["summary"]
            .as_str()
            .unwrap()
            .contains("spool contribute --weekly")
    );
}

#[test]
fn a_failed_command_says_how_to_try_again_now() {
    let place = Place::new();
    let out = place.run(&[
        "service",
        "start",
        "improve",
        "run",
        "--for-seconds",
        "70",
        "missing.json",
    ]);
    assert_eq!(out.status.code(), Some(1));
    let row: Value = serde_json::from_slice(&out.stdout).unwrap();
    let hint =
        "To try now: spool service start --name improve improve run missing.json --for-seconds 70";
    assert!(says(&row, "summary", hint), "{row}");
    let status = place.status();
    assert!(says(&status, "summary", hint), "{status}");
    place.end();
}

#[test]
fn upkeep_does_not_take_flags_from_positional_arguments() {
    let place = Place::new();
    let out = place.run(&[
        "service",
        "start",
        "improve",
        "run",
        "--for-seconds",
        "1",
        "--",
        "--all-in",
    ]);
    assert_eq!(out.status.code(), Some(1));
    place.update();
    place.until("an upkeep", || !place.calls(" upkeep ").is_empty());
    let args = &place.calls(" upkeep ")[0][4];
    assert!(!args.contains("--all-in"), "{args}");
    place.end();
}

#[test]
fn stopping_one_command_does_not_report_another_as_finishing() {
    let place = Place::new();
    place.hold();
    place.start("queue work --live");
    place.start("remote serve --port 0");
    place.until("worker", || place.at("started").exists());

    place.json(&["service", "stop", "queue"]);
    let answer = place.json(&["service", "stop", "remote"]);
    assert_eq!(answer["stopped"], json!(["remote"]));
    assert_eq!(answer["finishing"], json!(["remote"]));

    fs::remove_file(place.at("hold")).unwrap();
    place.until("end of the queue", || place.kept().is_empty());
    place.end();
}

#[test]
fn upkeep_logs_plain_errors_when_it_fails() {
    let place = Place::new();
    place.start("queue work --live --for-seconds 1");
    let broken = r#"#!/bin/sh
here=${0%/*}
case "$*" in
*" upkeep "*) echo "disk full" >&2; exit 1;;
esac
exec "$here/real" "$@"
"#;
    let new = place.tools().join("broken");
    executable(&new, broken);
    fs::rename(new, place.program()).unwrap();
    let before = place.events("upkeep").len();
    place.until("two more upkeeps", || {
        place.events("upkeep").len() >= before + 2
    });
    let last = place.events("upkeep").pop().unwrap();
    assert!(says(&last, "error", "disk full"), "{last}");
    place.end();
}

#[test]
fn a_silent_system_failure_reports_its_exit_status() {
    let place = Place::new();
    fs::write(place.0.path().join("refuses"), "").unwrap();
    let error = place.error(&["service", "start", "queue", "work", "--live"]);
    assert!(error.contains("ended with"), "{error}");
    assert!(place.entries().is_empty() && !place.at(".spool/service.json").exists());
}

#[test]
fn for_seconds_stays_before_positional_arguments() {
    let place = Place::new();
    let out = place.run(&[
        "service",
        "start",
        "improve",
        "run",
        "--for-seconds",
        "1",
        "--",
        "--for-seconds=9",
    ]);
    assert_eq!(out.status.code(), Some(1));
    let row: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(row["command"], "spool improve run -- --for-seconds=9");
    assert!(says(&row, "error", "cannot find --for-seconds=9"), "{row}");
    place.end();
}

#[test]
fn a_rotated_log_stays_whole_for_whoever_was_reading_it() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    let log = place.at(".spool/service.log");
    let row = format!("{}\n", json!({"old":" ".repeat(90)}));
    fs::write(&log, row.repeat((1 << 20) / row.len() + 1)).unwrap();
    let reading = place.at(".spool/reading");
    fs::hard_link(&log, &reading).unwrap();
    let before = fs::read(&reading).unwrap();

    place.start("usage --watch 60");

    assert_eq!(fs::read(&reading).unwrap(), before);
    place.end();
}

#[test]
fn stopping_with_an_unreadable_record_says_how_to_begin_again() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    fs::write(place.at(".spool/service.json"), r#"{"version":1,"comm"#).unwrap();

    let answer = place.json(&["service", "stop"]);

    assert!(
        says(&answer, "summary", "The record cannot be read"),
        "{answer}"
    );
    assert!(says(&answer, "summary", "spool service start"), "{answer}");
    assert!(!place.at(".spool/service.json").exists());
}

#[test]
fn stopping_one_command_with_an_unreadable_record_says_so() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    fs::write(place.at(".spool/service.json"), r#"{"version":1,"comm"#).unwrap();

    let error = place.error(&["service", "stop", "queue"]);

    assert!(error.contains("the record cannot be read"), "{error}");
    assert!(error.contains("spool service stop"), "{error}");
    assert!(place.at(".spool/service.json").exists());
}

#[test]
fn an_unreadable_record_is_not_mistaken_for_an_empty_one() {
    let place = Place::new();
    place.start("usage --watch 60");
    let old = place.supervisor();
    place.system("power-off");
    place.until("end of the old one", || !kill(old, 0));

    let record = place.at(".spool/service.json");
    let before = fs::read(&record).unwrap();
    fs::remove_file(&record).unwrap();
    fs::create_dir(&record).unwrap();
    let error = place.error(&["service", "stop"]);
    assert!(error.contains("service.json"), "{error}");
    assert_eq!(place.entries().len(), 1);

    fs::remove_dir(&record).unwrap();
    fs::write(&record, before).unwrap();
    place.end();
}

#[test]
fn a_named_stop_keeps_other_stopped_commands_in_the_record() {
    let place = Place::new();
    place.hold();
    place.start("queue work --live");
    place.start("remote serve --port 0");
    place.start("usage --watch 60");
    place.until("worker", || place.at("started").exists());

    place.json(&["service", "stop", "queue"]);
    place.system("power-off");
    let answer = place.json(&["service", "stop", "remote"]);
    assert_eq!(answer["stopped"], json!(["remote"]));
    assert_eq!(answer["finishing"], json!([]));

    let commands = place.record()["commands"].take();
    assert_eq!(commands["queue"]["stopped"], json!(true));
    assert_eq!(commands["remote"], Value::Null);
    assert_eq!(commands["usage"]["stopped"], json!(false));

    fs::remove_file(place.at("hold")).unwrap();
    place.end();
}

#[test]
fn the_log_does_not_write_through_a_link() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    let target = place.at("target");
    fs::write(&target, "untouched\n").unwrap();
    symlink(&target, place.at(".spool/service.log")).unwrap();

    place.start("usage --watch 60");

    assert_eq!(fs::read_to_string(&target).unwrap(), "untouched\n");
    place.end();
}

#[test]
fn the_log_does_not_write_to_a_pipe() {
    use std::{io::Read, os::unix::fs::OpenOptionsExt};

    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    let log = place.at(".spool/service.log");
    let made = Command::new("mkfifo").arg(&log).status().unwrap();
    assert!(made.success());
    let mut reader = File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(&log)
        .unwrap();

    assert!(place.run(&["service", "run"]).status.success());

    let mut text = String::new();
    reader.read_to_string(&mut text).unwrap();
    assert!(text.is_empty(), "{text}");
}

#[test]
fn the_log_does_not_write_to_a_file_others_can_change() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    let log = place.at(".spool/service.log");
    fs::write(&log, "untouched\n").unwrap();
    fs::set_permissions(&log, fs::Permissions::from_mode(0o666)).unwrap();

    place.start("usage --watch 60");

    assert_eq!(fs::read_to_string(&log).unwrap(), "untouched\n");
    place.end();
}

#[test]
fn the_log_does_not_write_through_a_hard_link() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    let target = place.at("target");
    fs::write(&target, "untouched\n").unwrap();
    fs::hard_link(&target, place.at(".spool/service.log")).unwrap();

    place.start("usage --watch 60");

    assert_eq!(fs::read_to_string(&target).unwrap(), "untouched\n");
    place.end();
}

#[test]
fn a_rotated_log_keeps_a_line_that_starts_at_the_midpoint() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    let log = place.at(".spool/service.log");
    let row = format!("{}\n", json!({"event":"old","text":"x".repeat(1 << 19)}));
    fs::write(&log, row.repeat(2)).unwrap();

    place.start("usage --watch 60");

    assert_eq!(place.events("old").len(), 1);
    place.end();
}

#[test]
fn a_rotated_log_drops_a_line_that_was_not_finished() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    let log = place.at(".spool/service.log");
    let row = format!("{}\n", json!({"old":" ".repeat(90)}));
    let mut text = row.repeat((1 << 20) / row.len() + 1);
    text.push_str(&row[..row.len() - 2]);
    fs::write(&log, text).unwrap();

    place.start("usage --watch 60");

    let text = fs::read_to_string(&log).unwrap();
    let rows = text
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap());
    assert_eq!(rows.filter(|row| row["event"] == "began").count(), 1);
    place.end();
}

#[test]
fn an_unreadable_record_is_written_to_the_log() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    fs::create_dir(place.at(".spool/service.json")).unwrap();

    let error = place.error(&["service", "run"]);

    assert!(error.contains("service.json"), "{error}");
    let rows = place.events("unreadable");
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(says(&rows[0], "error", "service.json"), "{rows:?}");
}

#[test]
fn upkeep_does_not_take_flags_from_another_pool() {
    let place = Place::new();
    place.start("usage --watch 60");
    fs::copy(place.at("pool.json"), place.at("other.json")).unwrap();
    let other = "--pool other.json service start queue work --live --all-in --for-seconds 1";
    place.json(&other.split(' ').collect::<Vec<_>>());
    place.update();
    place.until("an upkeep", || !place.calls(" upkeep ").is_empty());
    let args = &place.calls(" upkeep ")[0][4];
    assert!(
        !args.contains("--all-in") && !args.contains("--live"),
        "{args}"
    );
    place.end();
}

#[test]
fn upkeep_does_not_take_path_from_another_pool() {
    let place = Place::new();
    place.start("usage --watch 60");
    fs::copy(place.at("pool.json"), place.at("other.json")).unwrap();
    let other = "--pool other.json service start queue work --live --for-seconds 1";
    let args: Vec<_> = other.split(' ').collect();
    let root = place.0.path();
    let extra = format!(
        "{}:{}:{}:{}",
        root.join("bin").display(),
        root.join("other-path").display(),
        root.join("agents").display(),
        std::env::var("PATH").unwrap()
    );
    let out = place
        .command(&place.program(), &args)
        .env("PATH", extra)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    place.update();
    place.until("an upkeep", || !place.calls(" upkeep ").is_empty());
    let path = &place.calls(" upkeep ")[0][3];
    assert!(!path.contains("other-path"), "{path}");
    assert!(path.contains("/agents:"), "{path}");
    place.end();
}

#[test]
fn a_deleted_pool_found_through_a_link_is_not_waited_for() {
    let place = Place::new();
    let link = place.0.path().join("link");
    symlink(place.pool(), &link).unwrap();
    let pool = link.join("pool.json");
    fs::rename(place.pool(), place.0.path().join("home/away")).unwrap();
    let args = ["--pool", pool.to_str().unwrap(), "service", "run"];
    let mut command = place.command(&place.program(), &args);
    let mut run = command
        .current_dir("/")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    let mut done = run.try_wait().unwrap();
    while done.is_none() && Instant::now() < end {
        thread::sleep(Duration::from_millis(50));
        done = run.try_wait().unwrap();
    }
    if done.is_none() {
        let _ = run.kill();
    }
    let status = run.wait().unwrap();
    assert!(done.is_some(), "service run is still waiting");
    assert!(status.success());
}

#[test]
fn a_deleted_pool_found_through_a_relative_link_is_not_waited_for() {
    let place = Place::new();
    let outside = place.0.path().join("outside");
    fs::create_dir(&outside).unwrap();
    let link = outside.join("link");
    let target = Path::new("../home").join(place.pool().file_name().unwrap());
    symlink(&target, &link).unwrap();
    let pool = link.join("pool.json");
    fs::rename(place.pool(), place.0.path().join("home/away")).unwrap();
    let args = ["--pool", pool.to_str().unwrap(), "service", "run"];
    let mut command = place.command(&place.program(), &args);
    let mut run = command
        .current_dir("/")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    let mut done = run.try_wait().unwrap();
    while done.is_none() && Instant::now() < end {
        thread::sleep(Duration::from_millis(50));
        done = run.try_wait().unwrap();
    }
    if done.is_none() {
        let _ = run.kill();
    }
    let status = run.wait().unwrap();
    assert!(done.is_some(), "service run is still waiting");
    assert!(status.success());
}

#[test]
fn a_signal_is_reported_even_after_a_json_error() {
    let place = Place::new();
    place.start("usage --watch 60");
    let noisy = r#"#!/bin/sh
here=${0%/*}
case "$*" in
*" --kept "*)
    echo '{"status":"error","error":"stale json error"}'
    touch "$here/printed"
    exec sleep 60;;
esac
exec "$here/real" "$@"
"#;
    let new = place.tools().join("noisy");
    executable(&new, noisy);
    fs::rename(new, place.program()).unwrap();

    assert!(kill(place.pid("usage"), libc::SIGKILL));
    place.until_status("usage", "failed");
    place.hurry();
    place.until_status("usage", "running");
    place.until("json output", || place.tools().join("printed").exists());

    assert!(kill(place.pid("usage"), libc::SIGKILL));
    let row = place.until_status("usage", "failed");
    assert!(says(&row, "error", "signal: 9"), "{row}");
    assert!(row["ended"].is_null(), "{row}");
    place.end();
}

#[test]
fn one_long_name_does_not_pad_every_line_of_status() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    let long = "x".repeat(1024);
    let mut commands = serde_json::Map::new();
    let usage = json!({"args":["usage","--watch","60"]});
    commands.insert(long.clone(), usage.clone());
    for i in 0..32 {
        commands.insert(format!("u{i:02}"), usage.clone());
    }
    let record = json!({"version":1,"commands":commands});
    fs::write(place.at(".spool/service.json"), record.to_string()).unwrap();

    let status = place.status();
    let text = status["summary"].as_str().unwrap();
    assert!(text.contains(&long));
    assert_eq!(text.matches("spool usage --watch 60").count(), 33);
    let spaces = text.matches(' ').count();
    assert!(spaces < 3000, "{spaces} spaces");
}

#[test]
fn a_stopped_supervisor_does_not_say_a_failure_was_before_a_running_one() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    let record = json!({"version":1,"commands":{
        "remote":{"args":["remote","serve","--port","0"],"starts":2,"since":1,"error":"signal: 9"}
    }});
    fs::write(place.at(".spool/service.json"), record.to_string()).unwrap();

    let status = place.status();
    assert_eq!(status["commands"]["remote"]["status"], "off");
    assert!(status["commands"]["remote"]["since"].is_null());
    assert!(says(&status, "summary", "signal: 9"), "{status}");
    assert!(
        !says(&status, "summary", "Before that it failed:"),
        "{status}"
    );
}

#[test]
fn a_supervisor_does_not_reread_its_own_record_writes() {
    let place = Place::new();
    place.start("queue work --live --for-seconds 1");
    place.until("three rounds", || place.events("upkeep").len() >= 3);
    place.json(&["service", "stop"]);
    place.until("end of the supervisor", || {
        !place.events("finished").is_empty()
    });
    let rounds = place.events("upkeep").len() as u64 + 1;
    let finished = &place.events("finished")[0];
    let reads = finished["record_reads"].as_u64().unwrap();
    assert!(
        reads <= rounds + 1,
        "reads={reads} rounds={rounds}: {finished}"
    );
    place.end();
}

#[test]
fn a_dangling_record_link_is_not_mistaken_for_an_empty_record() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    symlink("missing.json", place.at(".spool/service.json")).unwrap();

    let status = place.status();
    assert!(says(&status, "error", "service.json"), "{status}");
    assert!(says(&status, "summary", "cannot be read"), "{status}");
}

#[test]
fn status_names_the_record_when_a_link_points_to_itself() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    symlink("service.json", place.at(".spool/service.json")).unwrap();

    let status = place.status();
    assert!(says(&status, "error", "service.json"), "{status}");
    assert!(says(&status, "summary", "service.json"), "{status}");
}

#[test]
fn status_gives_the_whole_line_to_start_a_command_the_system_forgot() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    let record = json!({"version":1,"commands":{
        "nights":{"args":["queue","work","--live"],"seconds":600,
            "folder":place.pool(),"pool":place.at("pool.json")}
    }});
    fs::write(place.at(".spool/service.json"), record.to_string()).unwrap();

    let status = place.status();
    let line = ": spool service start --name nights queue work --live --for-seconds 600";
    assert!(says(&status, "summary", line), "{status}");
}

#[test]
fn status_says_why_an_unreadable_record_could_not_be_read() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    fs::write(place.at(".spool/service.json"), r#"{"version":2}"#).unwrap();

    let status = place.status();
    assert!(says(&status, "summary", "service.json"), "{status}");
    assert!(says(&status, "summary", "unknown form"), "{status}");
    assert!(says(&status, "summary", "spool service start"), "{status}");
}

#[test]
fn upkeep_caps_json_errors_in_the_log() {
    let place = Place::new();
    place.start("queue work --live --for-seconds 1");
    let long = "x".repeat(700);
    let broken = format!(
        r#"#!/bin/sh
here=${{0%/*}}
case "$*" in
*" upkeep "*) printf '%s\n' '{{"error":"{long}"}}' >&2; exit 1;;
esac
exec "$here/real" "$@"
"#
    );
    let new = place.tools().join("broken");
    executable(&new, &broken);
    fs::rename(new, place.program()).unwrap();
    let before = place.events("upkeep").len();
    place.until("two more upkeeps", || {
        place.events("upkeep").len() >= before + 2
    });
    let last = place.events("upkeep").pop().unwrap();
    let error = last["error"].as_str().unwrap();
    assert_eq!(error.chars().count(), 500, "{last}");
    place.end();
}

#[test]
fn starting_and_stopping_many_commands_batches_record_writes() {
    let place = Place::new();
    place.start("usage --watch 60");
    let old = place.supervisor();
    place.system("power-off");
    place.until("end of the old one", || !kill(old, 0));

    let mut book = place.record();
    let template = book["commands"]["usage"].clone();
    let commands = book["commands"].as_object_mut().unwrap();
    commands.clear();
    for i in 0..20 {
        let mut entry = template.clone();
        entry["starts"] = json!(0);
        entry["since"] = Value::Null;
        commands.insert(format!("u{i}"), entry);
    }
    fs::write(place.at(".spool/service.json"), book.to_string()).unwrap();

    place.system("sign-in");
    place.until("all twenty running", || {
        let status = place.status();
        let commands = status["commands"].as_object().unwrap();
        commands.len() == 20 && commands.values().all(|row| row["status"] == "running")
    });
    place.json(&["service", "stop"]);
    place.until("end of the supervisor", || {
        !place.events("finished").is_empty()
    });
    let finished = &place.events("finished")[0];
    let writes = finished["record_writes"].as_u64().unwrap();
    assert!(writes <= 4, "writes={writes}: {finished}");
    assert_eq!(finished["order_checks"], 20, "{finished}");
    place.end();
}

#[test]
fn upkeep_reports_its_exit_status_when_the_json_error_is_empty() {
    let place = Place::new();
    place.start("queue work --live --for-seconds 1");
    let broken = r#"#!/bin/sh
here=${0%/*}
case "$*" in
*" upkeep "*) printf '%s\n' '{"error":""}'; exit 1;;
esac
exec "$here/real" "$@"
"#;
    let new = place.tools().join("broken");
    executable(&new, broken);
    fs::rename(new, place.program()).unwrap();
    let before = place.events("upkeep").len();
    place.until("two more upkeeps", || {
        place.events("upkeep").len() >= before + 2
    });
    let last = place.events("upkeep").pop().unwrap();
    assert!(says(&last, "error", "exit status"), "{last}");
    place.end();
}

#[test]
fn upkeep_logs_stdout_errors_when_stderr_is_empty() {
    let place = Place::new();
    place.start("queue work --live --for-seconds 1");
    let broken = r#"#!/bin/sh
here=${0%/*}
case "$*" in
*" upkeep "*) printf '%s\n' '{"status":"failed","error":"cannot reach release"}'; exit 1;;
esac
exec "$here/real" "$@"
"#;
    let new = place.tools().join("broken");
    executable(&new, broken);
    fs::rename(new, place.program()).unwrap();
    let before = place.events("upkeep").len();
    place.until("two more upkeeps", || {
        place.events("upkeep").len() >= before + 2
    });
    let last = place.events("upkeep").pop().unwrap();
    assert_eq!(last["status"], "failed", "{last}");
    assert!(says(&last, "error", "cannot reach release"), "{last}");
    place.end();
}

#[test]
fn started_commands_are_recorded_even_when_a_later_begin_fails() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    let vanish = place.tools().join("vanish");
    executable(
        &vanish,
        "#!/bin/sh\nmv \"$TMPDIR\" \"$TMPDIR.gone\" 2>/dev/null\n",
    );
    let mut commands = serde_json::Map::new();
    for i in 0..100 {
        commands.insert(
            format!("u{i:02}"),
            json!({
                "args": ["usage", "--watch", "60"],
                "folder": place.pool(),
                "pool": place.at("pool.json"),
                "path": std::env::var("PATH").unwrap(),
                "turn": 1,
            }),
        );
    }
    let record = json!({
        "version": 1,
        "program": vanish,
        "commands": commands,
    });
    fs::write(place.at(".spool/service.json"), record.to_string()).unwrap();

    let tmp = place.0.path().join("vanish-tmp");
    fs::create_dir(&tmp).unwrap();
    let out = place
        .command(&place.program(), &["service", "run"])
        .env("TMPDIR", &tmp)
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(2),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let started = place.events("started");
    assert!(!started.is_empty());
    let commands = place.record()["commands"].take();
    for row in started {
        let name = row["name"].as_str().unwrap();
        assert_eq!(
            commands[name]["starts"],
            json!(1),
            "{name}: {}",
            commands[name]
        );
        assert!(
            commands[name]["since"].is_u64(),
            "{name}: {}",
            commands[name]
        );
    }
}

#[test]
fn the_log_starts_a_new_line_after_an_unfinished_write() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    let log = place.at(".spool/service.log");
    fs::write(&log, r#"{"event":"cut""#).unwrap();

    place.start("usage --watch 60");

    let text = fs::read_to_string(&log).unwrap();
    let rows: Vec<Value> = text
        .lines()
        .skip(1)
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(rows.iter().any(|row| row["event"] == "began"), "{text}");
    place.end();
}

#[test]
fn edits_reuse_the_unchanged_record() {
    let place = Place::new();
    place.start("queue work --live --for-seconds 1");
    place.until("four rounds", || place.events("upkeep").len() >= 4);
    place.json(&["service", "stop"]);
    place.until("end of the supervisor", || {
        !place.events("finished").is_empty()
    });
    let finished = &place.events("finished")[0];
    let reads = finished["edit_reads"].as_u64().unwrap();
    assert!(reads <= 1, "edit_reads={reads}: {finished}");
    place.end();
}

#[test]
fn a_missing_record_at_start_is_not_created_by_the_supervisor() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();

    assert!(place.run(&["service", "run"]).status.success());
    assert!(!place.at(".spool/service.json").exists());
}

#[test]
fn a_supervisor_does_not_reread_the_record_between_rounds() {
    let place = Place::new();
    place.start("queue work --live --for-seconds 1");
    place.until("four rounds", || place.events("upkeep").len() >= 4);
    place.json(&["service", "stop"]);
    place.until("end of the supervisor", || {
        !place.events("finished").is_empty()
    });
    let finished = &place.events("finished")[0];
    let reads = finished["record_reads"].as_u64().unwrap();
    assert!(reads <= 3, "reads={reads}: {finished}");
    place.end();
}

#[test]
fn a_failed_command_of_another_pool_names_that_pool_in_its_hint() {
    let place = Place::new();
    fs::copy(place.at("pool.json"), place.at("other.json")).unwrap();
    let out = place.run(&[
        "--pool",
        "other.json",
        "service",
        "start",
        "improve",
        "run",
        "--for-seconds",
        "70",
        "missing.json",
    ]);
    assert_eq!(out.status.code(), Some(1));
    let row: Value = serde_json::from_slice(&out.stdout).unwrap();
    let hint = "To try now: spool --pool other.json service start --name improve improve run missing.json --for-seconds 70";
    assert!(says(&row, "summary", hint), "{row}");
    let status = place.status();
    assert!(says(&status, "summary", hint), "{status}");
    place.end();
}

#[test]
fn a_failed_command_quotes_its_pool_in_the_retry_hint() {
    let place = Place::new();
    let pool = "other ' $HOME.json";
    fs::copy(place.at("pool.json"), place.at(pool)).unwrap();
    let out = place.run(&[
        "--pool",
        pool,
        "service",
        "start",
        "improve",
        "run",
        "missing.json",
    ]);
    assert_eq!(out.status.code(), Some(1));
    let row: Value = serde_json::from_slice(&out.stdout).unwrap();
    let status = place.status();
    for row in [&row, &status] {
        let line = row["summary"]
            .as_str()
            .unwrap()
            .lines()
            .find_map(|line| line.trim().strip_prefix("To try now: "))
            .unwrap();
        let script = format!("spool() {{ printf '%s\\n' \"$@\"; }}; {line}");
        let out = Command::new("sh").args(["-c", &script]).output().unwrap();
        assert!(out.status.success());
        let words = String::from_utf8(out.stdout).unwrap();
        assert_eq!(words.lines().nth(1), Some(pool));
    }
    place.end();
}

#[test]
fn upkeep_and_kept_commands_cap_status_in_the_log_and_record() {
    let place = Place::new();
    place.start("queue work --live --for-seconds 1");
    let long = "x".repeat(700);
    let noisy = format!(
        r#"#!/bin/sh
here=${{0%/*}}
case "$*" in
*" --kept "*) printf '%s\n' '{{"status":"{long}"}}'; exit 0;;
*" upkeep "*) printf '%s\n' '{{"status":"{long}"}}'; exit 0;;
esac
exec "$here/real" "$@"
"#
    );
    let new = place.tools().join("noisy");
    executable(&new, &noisy);
    fs::rename(new, place.program()).unwrap();
    let before = place.events("upkeep").len();
    place.until("two more upkeeps", || {
        place.events("upkeep").len() >= before + 2
    });
    let upkeep = place.events("upkeep").pop().unwrap();
    assert_eq!(
        upkeep["status"].as_str().unwrap().chars().count(),
        500,
        "{upkeep}"
    );
    let ended = place.events("ended").pop().unwrap();
    assert_eq!(
        ended["status"].as_str().unwrap().chars().count(),
        500,
        "{ended}"
    );
    let record = place.record();
    let kept = record["commands"]["queue"]["ended"].as_str().unwrap();
    assert_eq!(kept.chars().count(), 500, "{record}");
    place.end();
}

#[test]
fn upkeep_prefers_plain_stderr_over_stdout_json_error() {
    let place = Place::new();
    place.start("queue work --live --for-seconds 1");
    let broken = r#"#!/bin/sh
here=${0%/*}
case "$*" in
*" upkeep "*)
    printf '%s\n' '{"status":"failed","error":"from stdout"}'
    echo "disk full" >&2
    exit 1;;
esac
exec "$here/real" "$@"
"#;
    let new = place.tools().join("broken");
    executable(&new, broken);
    fs::rename(new, place.program()).unwrap();
    let before = place.events("upkeep").len();
    place.until("two more upkeeps", || {
        place.events("upkeep").len() >= before + 2
    });
    let last = place.events("upkeep").pop().unwrap();
    assert_eq!(last["status"], "failed", "{last}");
    assert!(says(&last, "error", "disk full"), "{last}");
    place.end();
}

#[test]
fn a_paused_command_does_not_run_empty_rounds_and_upkeep() {
    let place = Place::new();
    let out = place.run(&[
        "service",
        "start",
        "improve",
        "run",
        "--for-seconds",
        "1",
        "missing.json",
    ]);
    assert_eq!(out.status.code(), Some(1));
    let old = place.supervisor();
    place.system("power-off");
    place.until("end of the old one", || !kill(old, 0));

    let mut book = place.record();
    let next_at = book["commands"]["improve"]["next_at"].as_u64().unwrap();
    book["commands"]["improve"]["next_at"] = json!(next_at + 60);
    fs::write(place.at(".spool/service.json"), book.to_string()).unwrap();
    let before = place.events("upkeep").len();
    place.system("sign-in");
    place.until("next supervisor", || place.events("began").len() == 2);
    thread::sleep(Duration::from_secs(4));
    place.json(&["service", "stop"]);
    place.until("end of the supervisor", || {
        !place.events("finished").is_empty()
    });
    assert_eq!(place.events("upkeep").len(), before);
    place.end();
}

#[test]
fn a_paused_short_command_does_not_restart_endless_commands_every_second() {
    let place = Place::new();
    place.start("usage --watch 60");
    let out = place.run(&[
        "service",
        "start",
        "improve",
        "run",
        "--for-seconds",
        "1",
        "missing.json",
    ]);
    assert_eq!(out.status.code(), Some(1));
    let old = place.supervisor();
    place.system("power-off");
    place.until("end of the old one", || !kill(old, 0));

    let mut book = place.record();
    let next_at = book["commands"]["improve"]["next_at"].as_u64().unwrap();
    book["commands"]["improve"]["next_at"] = json!(next_at + 60);
    fs::write(place.at(".spool/service.json"), book.to_string()).unwrap();

    let before = place.events("upkeep").len();
    place.system("sign-in");
    place.until("next supervisor", || place.events("began").len() == 2);
    place.until_status("usage", "running");
    let pid = place.pid("usage");
    thread::sleep(Duration::from_secs(4));
    assert_eq!(place.pid("usage"), pid);
    assert_eq!(place.events("upkeep").len(), before);
    place.end();
}

#[test]
fn a_running_supervisor_stops_cleanly_if_its_record_becomes_unreadable() {
    let place = Place::new();
    place.start("usage --watch 60");
    let child = place.pid("usage");
    fs::write(place.at(".spool/service.json"), r#"{"version":1,"comm"#).unwrap();
    place.until("end", || !place.ended().is_empty() && !kill(child, 0));
    assert_eq!(place.ended(), "0\n");
    let rows = place.events("unreadable");
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(says(&rows[0], "error", "service.json"), "{rows:?}");
    place.end();
}

#[test]
fn a_command_from_status_can_be_given_to_start_with_its_leading_spool() {
    let place = Place::new();
    place.start("usage --watch 60");
    let old = place.supervisor();
    place.system("power-off");
    place.until("end of the old one", || !kill(old, 0));

    let status = place.status();
    let line = status["commands"]["usage"]["command"].as_str().unwrap();
    assert_eq!(line, "spool usage --watch 60");
    let row = place.start(line);
    assert_eq!(row["name"], "usage");
    assert_eq!(row["command"], "spool usage --watch 60");
    assert_eq!(place.kept(), ["usage"]);

    assert!(
        place
            .error(&["service", "start", "spool"])
            .contains("spool")
    );
    place.end();
}

#[test]
fn a_large_turn_does_not_overwrite_the_record() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    let record = json!({"version":1,"commands":{
        "usage":{"args":["usage","--watch","60"],"turn":u64::MAX}
    }});
    fs::write(place.at(".spool/service.json"), record.to_string()).unwrap();

    let error = place.error(&["service", "start", "usage", "--watch", "60"]);
    assert!(error.contains("service turn is too large"), "{error}");
    assert_eq!(place.record(), record);
    assert!(place.entries().is_empty());
}

#[test]
fn a_failed_command_names_its_working_folder_for_retry() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    let life = File::create(place.at(".spool/service.lock")).unwrap();
    life.lock().unwrap();
    let record = json!({"version":1,"commands":{
        "improve":{"args":["improve","run","missing.json"],
            "folder":place.pool(),"error":"cannot find missing.json"}
    }});
    fs::write(place.at(".spool/service.json"), record.to_string()).unwrap();

    let status = place.status();
    assert!(says(&status, "summary", "To try now:"), "{status}");
    assert!(says(&status, "summary", "Run in:"), "{status}");
    assert!(says(&status, "summary", "Größe"), "{status}");
}

#[test]
fn a_failed_command_quotes_its_arguments_in_the_retry_hint() {
    let place = Place::new();
    let arg = "missing 'x' $HOME $(touch touched).json";
    let out = place.run(&["service", "start", "improve", "run", arg]);
    assert_eq!(out.status.code(), Some(1));
    let row: Value = serde_json::from_slice(&out.stdout).unwrap();
    let status = place.status();
    for row in [&row, &status] {
        let line = row["summary"]
            .as_str()
            .unwrap()
            .lines()
            .find_map(|line| line.trim().strip_prefix("To try now: "))
            .unwrap();
        let script = format!("spool() {{ printf '%s\\n' \"$@\"; }}; {line}");
        let out = Command::new("sh")
            .current_dir(place.pool())
            .args(["-c", &script])
            .output()
            .unwrap();
        assert!(out.status.success(), "{line}");
        let words = String::from_utf8(out.stdout).unwrap();
        assert!(words.lines().any(|word| word == arg), "{words}");
    }
    let line = status["commands"]["improve"]["command"].as_str().unwrap();
    let script = format!("set -- {line}; printf '%s\\n' \"$@\"");
    let out = Command::new("sh")
        .current_dir(place.pool())
        .args(["-c", &script])
        .output()
        .unwrap();
    assert!(out.status.success(), "{line}");
    let words = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        words.lines().collect::<Vec<_>>(),
        ["spool", "improve", "run", arg]
    );
    assert!(!place.at("touched").exists());
    place.end();
}

#[test]
fn start_names_and_quotes_another_pool_in_its_stop_hint() {
    let place = Place::new();
    let pool = "other ' $HOME.json";
    fs::copy(place.at("pool.json"), place.at(pool)).unwrap();
    let row = place.json(&["--pool", pool, "service", "start", "usage", "--watch", "60"]);
    let line = row["summary"]
        .as_str()
        .unwrap()
        .lines()
        .find_map(|line| line.trim().strip_prefix("To end it: "))
        .unwrap();
    let script = format!("spool() {{ printf '%s\\n' \"$@\"; }}; {line}");
    let out = Command::new("sh").args(["-c", &script]).output().unwrap();
    assert!(out.status.success(), "{line}");
    let words = String::from_utf8(out.stdout).unwrap();
    let words: Vec<_> = words.lines().collect();
    assert_eq!(words, ["--pool", pool, "service", "stop", "usage"]);
    place.end();
}

#[test]
fn a_pool_name_starting_with_a_dash_stays_a_value_in_service_hints() {
    let place = Place::new();
    fs::copy(place.at("pool.json"), place.at("-other.json")).unwrap();
    let status = place.json(&["--pool", "./-other.json", "service", "status"]);
    assert!(says(
        &status,
        "summary",
        "spool --pool=-other.json service start"
    ));
    assert_eq!(
        place.json(&["--pool=-other.json", "service", "status"]),
        status
    );
}

#[test]
fn status_and_stop_name_and_quote_another_pool_in_their_hints() {
    let place = Place::new();
    let pool = "other ' $HOME.json";
    fs::copy(place.at("pool.json"), place.at(pool)).unwrap();
    let words = |line: &str| {
        let script = format!("spool() {{ printf '%s\\n' \"$@\"; }}; {line}");
        let out = Command::new("sh").args(["-c", &script]).output().unwrap();
        assert!(out.status.success(), "{line}");
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };

    let empty = place.json(&["--pool", pool, "service", "status"]);
    let begin = empty["summary"]
        .as_str()
        .unwrap()
        .split_once("To begin: ")
        .unwrap()
        .1;
    assert_eq!(
        words(begin),
        [
            "--pool", pool, "service", "start", "queue", "work", "--all-in", "--live", "--learn"
        ]
    );

    fs::create_dir(place.at(".spool")).unwrap();
    fs::write(place.at(".spool/service.json"), r#"{"version":1,"comm"#).unwrap();
    let error = place.error(&["--pool", pool, "service", "stop", "queue"]);
    let stop = error.split_once("To stop all of it: ").unwrap().1;
    assert_eq!(words(stop), ["--pool", pool, "service", "stop"]);

    let bad = place.json(&["--pool", pool, "service", "status"]);
    let cleared = place.json(&["--pool", pool, "service", "stop"]);
    for row in [&bad, &cleared] {
        let line = row["summary"]
            .as_str()
            .unwrap()
            .split_once("Give each command to ")
            .unwrap()
            .1
            .strip_suffix(" again.")
            .unwrap();
        assert_eq!(words(line), ["--pool", pool, "service", "start"]);
    }
}

#[test]
fn start_replaces_a_sign_in_entry_that_others_can_change() {
    let place = Place::new();
    place.start("usage --watch 60");
    let entry = fs::canonicalize(&place.entries()[0]).unwrap();
    let copy = place.at("entry-copy");
    fs::copy(&entry, &copy).unwrap();
    let check = || {
        place.start("usage --watch 60");
        let file = fs::symlink_metadata(&entry).unwrap();
        assert!(file.file_type().is_file());
        assert_eq!(file.nlink(), 1);
        assert_eq!(file.mode() & 0o22, 0);
    };

    fs::remove_file(&entry).unwrap();
    symlink(&copy, &entry).unwrap();
    check();

    fs::remove_file(&entry).unwrap();
    fs::hard_link(&copy, &entry).unwrap();
    check();

    fs::set_permissions(&entry, fs::Permissions::from_mode(0o666)).unwrap();
    check();
    place.end();
}

#[test]
fn status_tells_a_person_how_the_last_run_ended() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    let record = r#"{"version":1,"commands":{"usage":{"args":["usage"],"since":2,"ended_at":1,"ended":"cut off"}}}"#;
    fs::write(place.at(".spool/service.json"), record).unwrap();

    let status = place.status();
    assert!(
        says(&status, "summary", "Last run ended: cut off"),
        "{status}"
    );
}

#[test]
fn a_saved_command_name_cannot_control_service_status() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    let record = json!({"version":1,"commands":{
        "usage\u{1b}[2J":{"args":["usage"]}
    }});
    fs::write(place.at(".spool/service.json"), record.to_string()).unwrap();

    let status = place.status();
    let summary = status["summary"].as_str().unwrap();
    assert!(summary.contains("usage�[2J"), "{summary}");
    assert!(!summary.contains('\u{1b}'), "{summary}");
    assert_eq!(place.record(), record);
}

#[test]
fn a_saved_command_argument_cannot_control_the_terminal() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    let record = json!({"version":1,"commands":{
        "usage":{"args":["usage","--watch","60\u{1b}[2J"]}
    }});
    fs::write(place.at(".spool/service.json"), record.to_string()).unwrap();

    let status = place.status();
    let summary = status["summary"].as_str().unwrap();
    assert!(summary.contains("60�[2J"), "{summary}");
    assert!(!summary.contains('\u{1b}'), "{summary}");
    assert_eq!(place.record(), record);
}

#[test]
fn last_run_status_cannot_control_the_terminal() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    let record = json!({"version":1,"commands":{
        "usage":{"args":["usage"],"ended":"done\u{1b}[2J"}
    }});
    fs::write(place.at(".spool/service.json"), record.to_string()).unwrap();

    let status = place.status();
    let summary = status["summary"].as_str().unwrap();
    assert!(summary.contains("Last run ended: done�[2J"), "{summary}");
    assert!(!summary.contains('\u{1b}'), "{summary}");
}

#[test]
fn service_error_cannot_control_the_terminal() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    let record = json!({"version":1,"commands":{
        "usage":{"args":["usage"],"error":"failed\u{1b}[2J"}
    }});
    fs::write(place.at(".spool/service.json"), record.to_string()).unwrap();

    let status = place.status();
    let summary = status["summary"].as_str().unwrap();
    assert!(summary.contains("failed�[2J"), "{summary}");
    assert!(!summary.contains('\u{1b}'), "{summary}");
}

#[test]
fn start_replaces_a_matching_entry_owned_by_another_user() {
    let place = Place::new();
    place.start("usage --watch 60");
    let entry = fs::canonicalize(&place.entries()[0]).unwrap();
    let owner = fs::metadata(&entry).unwrap().uid();
    fs::set_permissions(&entry, fs::Permissions::from_mode(0o644)).unwrap();
    // Changing the owner requires permission even on a file we created.
    if let Err(err) = std::os::unix::fs::chown(&entry, Some(owner ^ 1), None) {
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
        place.end();
        return;
    }
    let old = fs::metadata(&entry).unwrap();
    assert_ne!(old.uid(), owner);
    place.start("usage --watch 60");
    let new = fs::symlink_metadata(&entry).unwrap();
    assert_ne!(new.ino(), old.ino());
    assert_eq!(new.uid(), owner);
    assert_eq!(new.mode() & 0o077, 0);
    place.end();
}

#[test]
fn upkeep_uses_a_kept_pool_after_the_first_pool_is_stopped() {
    let place = Place::new();
    place.start("usage --watch 60");
    fs::copy(place.at("pool.json"), place.at("other.json")).unwrap();
    let other = "--pool other.json service start queue work --live --all-in --for-seconds 1";
    place.json(&other.split(' ').collect::<Vec<_>>());
    place.json(&["service", "stop", "usage"]);
    place.until("end of usage", || place.kept() == ["queue"]);
    place.update();
    place.until("an upkeep", || !place.calls(" upkeep ").is_empty());
    let args = &place.calls(" upkeep ")[0][4];
    assert!(
        args.contains("other.json upkeep maintain --if-due --all-in --live"),
        "{args}"
    );
    place.end();
}

#[test]
fn a_large_saved_start_time_does_not_overflow() {
    let place = Place::new();
    place.start("usage --watch 60");
    {
        let lock = File::open(place.at(".spool/service-edit.lock")).unwrap();
        lock.lock().unwrap();
        let mut book = place.record();
        book["commands"]["usage"]["since"] = json!(u64::MAX);
        book["commands"]["usage"]["error"] = json!("signal: 9");
        fs::write(place.at(".spool/service.json"), book.to_string()).unwrap();
    }

    let status = place.json(&["status"]);
    assert!(status.is_object(), "{status}");
    let row = place.start("usage --watch 60");
    assert_eq!(row["status"], "running", "{row}");
    assert_eq!(row["since"], json!(u64::MAX), "{row}");
    place.end();
}

#[test]
fn a_failed_command_without_an_end_time_does_not_invent_its_age() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    let life = File::create(place.at(".spool/service.lock")).unwrap();
    life.lock().unwrap();
    let record = json!({"version":1,"commands":{
        "improve":{"args":["improve","run","missing.json"],"error":"cannot find missing.json"}
    }});
    fs::write(place.at(".spool/service.json"), record.to_string()).unwrap();

    let status = place.status();
    assert!(
        says(
            &status,
            "summary",
            "failed, starts again with the next round"
        ),
        "{status}"
    );
    assert!(!says(&status, "summary", "ago"), "{status}");
}

#[test]
fn status_omits_missing_folder_and_pool_in_retry_hints() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    let record = json!({"version":1,"commands":{
        "improve":{"args":["improve","run","missing.json"],"error":"cannot find missing.json"}
    }});
    fs::write(place.at(".spool/service.json"), record.to_string()).unwrap();

    let off = place.status();
    let expected =
        "To set it up again, run: spool service start --name improve improve run missing.json";
    assert!(says(&off, "summary", expected), "{off}");
    assert!(!says(&off, "summary", "''"), "{off}");

    let life = File::create(place.at(".spool/service.lock")).unwrap();
    life.lock().unwrap();
    let failed = place.status();
    assert!(
        says(
            &failed,
            "summary",
            "To try now: spool service start --name improve improve run missing.json"
        ),
        "{failed}"
    );
    assert!(!says(&failed, "summary", "Run in:"), "{failed}");
    assert!(!says(&failed, "summary", "''"), "{failed}");
}

#[test]
fn a_record_without_a_program_runs_with_the_current_spool() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    let record = json!({
        "version": 1,
        "commands": {
            "usage": {
                "args": ["usage", "--watch", "60"],
                "folder": place.pool(),
                "pool": place.at("pool.json"),
                "turn": 1,
            }
        }
    });
    fs::write(place.at(".spool/service.json"), record.to_string()).unwrap();

    let mut run = place
        .command(&place.program(), &["service", "run"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut row = Value::Null;
    place.until("usage started or failed", || {
        row = place.status()["commands"]["usage"].take();
        matches!(row["status"].as_str(), Some("running" | "failed"))
    });
    place.json(&["service", "stop"]);
    let status = run.wait().unwrap();
    assert!(status.success());
    assert_eq!(row["status"], "running", "{row}");
}

#[test]
fn a_copy_uses_the_original_when_the_record_has_no_program() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    let original = place.tools().join("original");
    executable(
        &original,
        "#!/bin/sh\ntouch \"${0%/*}/original-used\"\nexec \"${0%/*}/real\" \"$@\"\n",
    );
    let record = json!({"version":1,"commands":{
        "usage":{"args":["usage","--watch","60"],"folder":place.pool(),
            "pool":place.at("pool.json"),"turn":1}
    }});
    fs::write(place.at(".spool/service.json"), record.to_string()).unwrap();
    let mut run = place
        .command(&place.program(), &["service", "run", "--copied"])
        .env("SPOOL_SERVICE_ORIGINAL", &original)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    place.until_status("usage", "running");
    place.json(&["service", "stop"]);
    assert!(run.wait().unwrap().success());
    assert!(place.tools().join("original-used").exists());
}

#[test]
fn a_finished_queue_is_not_checked_for_stops_while_a_round_wraps_up() {
    let place = Place::new();
    place.start("queue work --live --for-seconds 1");
    place.start("usage --watch 60");
    let old = place.supervisor();
    place.system("power-off");
    place.until("end of the old one", || !kill(old, 0));

    fs::write(place.tools().join("hold"), "").unwrap();
    let slow = r#"#!/bin/sh
here=${0%/*}
case "$*" in
*" --kept usage "*)
    touch "$here/holding"
    while [ -f "$here/hold" ]; do sleep 0.05; done
    exit 0;;
esac
exec "$here/real" "$@"
"#;
    let new = place.tools().join("slow");
    executable(&new, slow);
    fs::rename(new, place.program()).unwrap();

    let ended = place.events("ended").len();
    place.system("sign-in");
    place.until("usage holding", || place.tools().join("holding").exists());
    place.until("queue ended", || place.events("ended").len() > ended);
    thread::sleep(Duration::from_secs(4));
    place.json(&["service", "stop"]);
    fs::remove_file(place.tools().join("hold")).unwrap();
    place.until("end of the supervisor", || {
        !place.events("finished").is_empty()
    });
    let finished = &place.events("finished")[0];
    let checks = finished["stop_checks"].as_u64().unwrap();
    assert!(checks <= 2, "stop_checks={checks}: {finished}");
    place.end();
}

#[test]
fn repeated_stops_do_not_call_the_system_when_no_entry_exists() {
    let place = Place::new();
    place.start("usage --watch 60");
    let old = place.supervisor();
    place.system("power-off");
    place.until("end of the old one", || !kill(old, 0));

    let tool = place.0.path().join("bin/launchctl");
    let script = fs::read_to_string(&tool).unwrap();
    let logged = script.replace(
        "tool, args = Path(sys.argv[0]).name, sys.argv[1:]",
        "tool, args = Path(sys.argv[0]).name, sys.argv[1:]\nwith (root / \"system_calls\").open(\"a\") as log:\n    print(tool, *args, file=log)",
    );
    assert_ne!(logged, script);
    executable(&tool, &logged);

    for _ in 0..20 {
        place.json(&["service", "stop"]);
    }
    let calls = fs::read_to_string(place.0.path().join("system_calls"))
        .unwrap_or_default()
        .lines()
        .count();
    let expected = if cfg!(target_os = "macos") { 1 } else { 2 };
    assert_eq!(calls, expected);
    assert!(place.entries().is_empty());
}

#[test]
fn a_retried_stop_unloads_after_a_partial_entry_removal() {
    let place = Place::new();
    place.start("usage --watch 60");
    let child = place.pid("usage");
    fs::write(place.at(".spool/service.json"), r#"{"version":1,"comm"#).unwrap();
    place.until("end", || !place.ended().is_empty() && !kill(child, 0));

    let entry = fs::canonicalize(&place.entries()[0]).unwrap();
    fs::remove_file(&entry).unwrap();
    fs::create_dir(&entry).unwrap();

    let error = place.error(&["service", "stop"]);
    assert!(error.contains("cannot remove"), "{error}");
    assert_eq!(
        fs::read_dir(place.0.path().join("jobs")).unwrap().count(),
        1
    );

    fs::remove_dir(&entry).unwrap();
    place.json(&["service", "stop"]);
    assert_eq!(
        fs::read_dir(place.0.path().join("jobs")).unwrap().count(),
        0
    );
    assert!(place.entries().is_empty());
    place.end();
}

#[test]
fn a_short_command_does_not_restart_if_its_end_cannot_be_saved() {
    let place = Place::new();
    fs::create_dir(place.at(".spool")).unwrap();
    fs::write(place.at("hold"), "").unwrap();
    let fast = r#"#!/bin/sh
case "$*" in
*" --kept usage "*) exec cat >/dev/null;;
esac
sleep 1
while [ -f hold ]; do sleep 0.05; done
echo '{"status":"done"}'
"#;
    let program = place.tools().join("fast");
    executable(&program, fast);
    let book = json!({"version":1,"program":program,"commands":{
        "long":{"args":["usage","--watch","60"],"seconds":600,
            "folder":place.pool(),"pool":place.at("pool.json")},
        "queue":{"args":["queue","work","--live"],"seconds":1,
            "folder":place.pool(),"pool":place.at("pool.json")}
    }});
    fs::write(place.at(".spool/service.json"), book.to_string()).unwrap();
    let mut run = place
        .command(&place.program(), &["service", "run"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    place.until("first shift", || {
        place.record()["commands"]["queue"]["starts"] == 1
    });

    let lock = place.at(".spool/service-edit.lock");
    fs::remove_file(&lock).unwrap();
    symlink("service-edit.lock", &lock).unwrap();
    fs::remove_file(place.at("hold")).unwrap();

    let status = run.wait().unwrap();
    assert_eq!(status.code(), Some(2));
    assert_eq!(place.events("ended")[0]["status"], "done");
    assert_eq!(place.events("started").len(), 2);
}

#[test]
fn restarting_a_short_command_during_a_longer_round_batches_record_writes() {
    let place = Place::new();
    place.start("queue work --live --for-seconds 1");
    let old = place.supervisor();
    place.system("power-off");
    place.until("end of the old one", || !kill(old, 0));

    let mut book = place.record();
    let mut long = book["commands"]["queue"].clone();
    long["args"] = json!(["usage", "--watch", "60"]);
    long["seconds"] = json!(600);
    long["stops"] = Value::Null;
    for entry in [&mut long, &mut book["commands"]["queue"]] {
        entry["starts"] = json!(0);
        entry["since"] = Value::Null;
        entry["ended_at"] = Value::Null;
        entry["ended"] = Value::Null;
        entry["error"] = Value::Null;
        entry["next_at"] = Value::Null;
        entry["pause"] = json!(0);
        entry["stopped"] = json!(false);
        entry["after"] = json!(false);
    }
    book["commands"]["long"] = long;
    fs::write(place.at(".spool/service.json"), book.to_string()).unwrap();

    let fast = r#"#!/bin/sh
here=${0%/*}
case "$*" in
*" --kept usage "*) exec cat >/dev/null;;
*" --kept queue "*) sleep 1; exit 0;;
esac
exec "$here/real" "$@"
"#;
    let new = place.tools().join("fast");
    executable(&new, fast);
    fs::rename(new, place.program()).unwrap();

    let before = place
        .events("started")
        .into_iter()
        .filter(|row| row["name"] == "queue")
        .count();
    place.system("sign-in");
    place.until("five shifts in one round", || {
        place
            .events("started")
            .into_iter()
            .filter(|row| row["name"] == "queue")
            .count()
            >= before + 5
    });
    place.json(&["service", "stop"]);
    place.until("end of the supervisor", || {
        !place.events("finished").is_empty()
    });
    let shifts = place
        .events("started")
        .into_iter()
        .filter(|row| row["name"] == "queue")
        .count() as u64
        - before as u64;
    let finished = &place.events("finished")[0];
    let writes = finished["record_writes"].as_u64().unwrap();
    assert!(
        writes <= shifts + 3,
        "writes={writes} shifts={shifts}: {finished}"
    );
    place.end();
}
