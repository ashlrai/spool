#![cfg(unix)]
//! What `spool service` keeps goes on until somebody stops it, whatever ends
//! the command, its supervisor or the computer. A script stands in for launchd
//! and systemd, so nothing here comes near the real sign-in of this computer.
mod support;

use serde_json::{Value, json};
use std::{
    fs::{self, File},
    net::TcpListener,
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant, SystemTime},
};
use support::executable;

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

def alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    return True

def unload(name, how=signal.SIGTERM):
    here = jobs / name
    if not here.exists():
        sys.exit("Boot-out failed: 3: No such process")
    end = time.monotonic() + 10
    while not (text := here.read_text()) and time.monotonic() < end:
        time.sleep(0.05)
    here.unlink()
    if not text:
        return  # Nothing could start its program.
    keeper, child = json.loads(text)
    os.kill(keeper, how)
    if how == signal.SIGKILL:
        try:
            os.kill(child, how)
        except ProcessLookupError:
            pass
        # A process that is killed still ends the write it is in. So nothing
        # may change its files before it is gone.
        for pid in (keeper, child):
            while alive(pid):
                time.sleep(0.01)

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

/// Whoever waits for longer than this waits for nothing. It has to be over before the
/// check itself is, because that one cannot say what it was.
const LONG: Duration = Duration::from_secs(120);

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
            .env_remove("HTTPS_PROXY")
            .env_remove("https_proxy")
            .env_remove("ALL_PROXY")
            .env_remove("all_proxy")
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
    /// What it said, or all that is known about this place if it does not end.
    fn output(&self, mut command: Command) -> Output {
        command.stdin(Stdio::null()).stdout(Stdio::piped());
        let child = command.stderr(Stdio::piped()).spawn().unwrap();
        let (pid, (done, ended)) = (child.id().try_into().unwrap(), mpsc::channel());
        let late = thread::spawn(move || ended.recv_timeout(LONG).is_err() && kill(pid, 9));
        let out = child.wait_with_output().unwrap();
        let _ = done.send(());
        let late = late.join().unwrap();
        let args: Vec<_> = command.get_args().collect();
        assert!(!late, "{args:?} did not end\n{}", self.known());
        out
    }
    /// One line for each file that says how things stand.
    fn known(&self) -> String {
        let (root, own) = (self.0.path(), self.at(".spool"));
        let jobs = fs::read_dir(root.join("jobs")).into_iter().flatten();
        let files = jobs.map(|job| job.unwrap().path()).chain([
            root.join("said"),
            root.join("ended"),
            own.join("service.json"),
            own.join("service.log"),
        ]);
        let line = |file: PathBuf| {
            let name = file.file_name().unwrap().display();
            format!("{name}: {:?}", fs::read_to_string(&file))
        };
        files.map(line).collect::<Vec<_>>().join("\n")
    }
    fn run(&self, args: &[&str]) -> Output {
        self.output(self.command(&self.program(), args))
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
        let out = self.output(self.command(&tool, &[what]));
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
        let end = Instant::now() + LONG;
        while !done() {
            assert!(Instant::now() < end, "no {what}\n{}", self.known());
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

    fn until_failed(&self, name: &str) {
        let failed = || self.record()["commands"][name]["error"].is_string();
        self.until("a failure", failed);
    }
    /// One with a second for each run fails, and waits a minute for the next supervisor.
    fn pause_a_short_command(&self) {
        let command = ["improve", "run", "--for-seconds", "1", "missing.json"];
        self.run(&[&["service", "start"][..], &command].concat());
        self.until_failed("improve");
        let old = self.supervisor();
        self.system("power-off");
        self.until("end of the old one", || !kill(old, 0));
        let mut book = self.record();
        // On a busy computer it needs all of its second to fail. Then it has no wait of its own.
        let minute = SystemTime::now() + Duration::from_secs(60);
        let minute = minute.duration_since(SystemTime::UNIX_EPOCH).unwrap();
        book["commands"]["improve"]["next_at"] = json!(minute.as_secs());
        fs::write(self.at(".spool/service.json"), book.to_string()).unwrap();
    }
    /// Lets the time pass that a command has to wait.
    fn hurry(&self) {
        self.long_ago("next_at");
    }
    fn long_ago(&self, what: &str) {
        let lock = File::open(self.at(".spool/service-edit.lock")).unwrap();
        lock.lock().unwrap();
        let mut book = self.record();
        for kept in book["commands"].as_object_mut().unwrap().values_mut() {
            kept[what] = json!(1);
        }
        // The supervisor reads it at any moment, and half of it says nothing.
        let (new, file) = (self.at(".spool/new.json"), self.at(".spool/service.json"));
        fs::write(&new, book.to_string()).unwrap();
        fs::rename(new, file).unwrap();
    }
    fn record(&self) -> Value {
        serde_json::from_slice(&fs::read(self.at(".spool/service.json")).unwrap()).unwrap()
    }

    /// Another program at the same path, as an update leaves it.
    fn update(&self) {
        self.update_from(SystemTime::now());
    }
    fn update_from(&self, date: SystemTime) {
        let new = self.tools().join("newer");
        fs::write(self.tools().join("kept"), "").unwrap();
        executable(&new, NEWER);
        // Open only to read, for the same reason for which another program writes it.
        File::open(&new).unwrap().set_modified(date).unwrap();
        fs::rename(new, self.program()).unwrap();
    }
    /// How the newer program was called: process, umask, folder, `PATH` and
    /// arguments.
    fn calls(&self, part: &str) -> Vec<[String; 5]> {
        let calls = fs::read_to_string(self.tools().join("calls")).unwrap_or_default();
        // Some are still starting. The last line can be one that is not whole yet.
        let whole = calls.rfind('\n').map_or("", |end| &calls[..end]);
        let calls = whole.lines().map(|line| {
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
    /// Another account, `other`, whose calls never wait for `hold`.
    fn second_account(&self) {
        fs::create_dir(self.at("free")).unwrap();
        let mut pool: Value =
            serde_json::from_slice(&fs::read(self.at("pool.json")).unwrap()).unwrap();
        let mut other = pool["resources"]["solo"].clone();
        other["group"] = json!("there");
        other["command"] = json!(["helper", self.at("free")]);
        pool["resources"]["other"] = other;
        pool["groups"]["there"] = pool["groups"]["here"].clone();
        pool["actions"]["other"] = json!({"writer":"other"});
        fs::write(self.at("pool.json"), pool.to_string()).unwrap();
    }
    /// What an answer has to pass, too.
    fn guard(&self, command: &Value) {
        let mut mission: Value =
            serde_json::from_slice(&fs::read(self.at("m.json")).unwrap()).unwrap();
        mission["guards"] = json!([{"verify":command,"timeout_ms":60_000}]);
        fs::write(self.at("m.json"), mission.to_string()).unwrap();
    }
    /// A job that only this account may do.
    fn add(&self, id: &str, who: &str) {
        let mut mission: Value =
            serde_json::from_slice(&fs::read(self.at("m.json")).unwrap()).unwrap();
        mission["allow_resources"] = json!([who]);
        let file = format!("{id}-mission.json");
        fs::write(self.at(&file), mission.to_string()).unwrap();
        self.json(&["queue", "add", &file, "--id", id]);
    }
    fn state(&self, id: &str) -> String {
        let job = self.json(&["queue", "status", id]);
        job["status"].as_str().unwrap_or_default().to_owned()
    }
    /// The process that was started first under this name.
    fn first_pid(&self, name: &str) -> i32 {
        let rows = self.events("started");
        let row = rows.iter().find(|row| row["name"] == name).unwrap();
        row["pid"].as_i64().unwrap().try_into().unwrap()
    }
    /// How many shifts have let go of the queue and only end their calls.
    fn older(&self) -> usize {
        let files = fs::read_dir(self.at(".spool/queue/older"));
        let files = files.into_iter().flatten().flatten();
        files.filter(|f| f.path().extension().is_none()).count()
    }
    /// A job whose first answer does not pass the check. Each answer waits until the test
    /// wants it.
    fn job_in_two_calls(&self) {
        executable(
            &self.0.path().join("agents/helper"),
            &HELPER
                .replace(
                    "json.load(sys.stdin)",
                    "json.load(sys.stdin)\nturn = len(list(root.glob('call-*'))) + 1",
                )
                .replace(r#"(root / "started")"#, r#"(root / f"call-{turn}")"#)
                .replace(
                    r#"(root / "hold").exists()"#,
                    r#"not (root / f"go-{turn}").exists()"#,
                )
                .replace(r#""fixed\n""#, r#""fixed\n" if turn > 1 else "worse\n""#),
        );
        let mission = fs::read(self.at("m.json")).unwrap();
        let mut mission: Value = serde_json::from_slice(&mission).unwrap();
        mission["attempts"] = json!(2);
        fs::write(self.at("m.json"), mission.to_string()).unwrap();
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

/// Zero asks whether a process that this test started is still there.
fn kill(pid: i32, signal: i32) -> bool {
    // SAFETY: plain call without memory.
    unsafe { libc::kill(pid, signal) == 0 }
}

fn says(row: &Value, field: &str, words: &str) -> bool {
    row[field].as_str().unwrap_or_default().contains(words)
}

/// Lets a stopped process run again, also when the test fails.
struct Wake(i32);
impl Drop for Wake {
    fn drop(&mut self) {
        let _ = kill(self.0, libc::SIGCONT);
    }
}

/// What two jobs say.
fn said(one: &str, other: &str) -> (String, String) {
    (one.into(), other.into())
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
    // the next one takes the queue.
    let (old, shift) = (place.supervisor(), place.pid("queue"));
    assert!(kill(old, libc::SIGKILL));
    place.until("the next shift", || {
        let row = &place.status()["commands"]["queue"];
        if row["status"] == "waiting" {
            // It came before the old one had let go. That is no failure.
            assert!(says(row, "error", "busy"));
            place.hurry();
        }
        place.pid("queue") != shift && row["status"] == "running"
    });
    assert_ne!(place.supervisor(), old);
    assert_eq!(place.job(), "running", "its worker goes on");
    fs::remove_file(place.at("hold")).unwrap();
    place.until("end of the job", || place.job() == "verified");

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
fn another_pool_that_was_tried_in_the_same_folder_is_not_missed_at_the_next_sign_in() {
    let place = Place::new();
    place.start("usage --watch 60");
    // The system knows one pool for each folder, the one that was named last.
    let other = place.at("try.json");
    fs::copy(place.at("pool.json"), &other).unwrap();
    let args = "--pool try.json service start --name try usage --watch 60";
    place.json(&args.split(' ').collect::<Vec<_>>());
    place.json(&["service", "stop", "try"]);
    place.until("end of the other one", || place.kept() == ["usage"]);
    fs::remove_file(other).unwrap();
    let old = place.supervisor();
    place.system("power-off");
    place.until("end of the old one", || !kill(old, 0));
    assert_eq!(place.status()["starts_at_sign_in"], true);
    place.system("sign-in");
    place.until_status("usage", "running");
    place.end();
}

#[test]
fn a_factory_that_is_moved_keeps_its_name_and_leaves_nothing_at_the_sign_in() {
    let place = Place::new();
    let mut pool: Value =
        serde_json::from_slice(&fs::read(place.at("pool.json")).unwrap()).unwrap();
    // `spool init` names its own scripts by their whole path.
    let root = place.pool().canonicalize().unwrap();
    pool["resources"]["solo"]["command"] = json!(["python3", "-I", "-S", root.join("worker.py")]);
    fs::write(place.at("pool.json"), pool.to_string()).unwrap();
    for name in ["worker.py", "watch.py"] {
        fs::write(place.at(name), "").unwrap();
    }
    place.json(&["factories", "--name", "Night shift"]);
    place.start("usage --watch 60");
    let old = place.supervisor();
    place.system("power-off");
    place.until("end of the old one", || !kill(old, 0));

    let new = place.0.path().join("home/new place");
    fs::rename(place.pool(), &new).unwrap();
    let there = |args: &[&str]| -> Value {
        let mut command = place.command(&place.program(), args);
        command.current_dir(&new);
        serde_json::from_slice(&place.output(command).stdout).unwrap()
    };
    let moved = there(&["pool", "--moved"]);
    assert_eq!(moved["moved_from"], json!([root]), "{moved}");
    let known = there(&["factories"]);
    let known = known["factories"].as_array().unwrap();
    assert_eq!(known.len(), 1, "{known:?}");
    assert_eq!(known[0]["name"], "Night shift");
    assert_eq!(place.entries(), [] as [PathBuf; 0]);
    fs::rename(&new, place.pool()).unwrap();
    place.end();
}

#[test]
fn what_cannot_start_at_the_next_sign_in_says_so() {
    let place = Place::new();
    place.start("usage --watch 60");
    let old = place.supervisor();
    place.system("power-off");
    place.until("end of the old one", || !kill(old, 0));
    // Somebody installed Spool in another folder and removed the first one.
    let program = place.tools().join("new place");
    fs::rename(place.program(), &program).unwrap();
    let ask = |args: &[&str]| -> Value {
        let out = place.output(place.command(&program, args));
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let status = ask(&["service", "status"]);
    assert_eq!(status["starts_at_sign_in"], false);
    let gone = format!("because {} is gone", place.program().display());
    assert!(says(&status, "summary", &gone), "{status}");
    let again = "spool service start --name usage usage --watch 60";
    assert!(says(&status, "summary", again), "{status}");
    let inbox = ask(&["inbox"]);
    let entries = inbox["entries"].as_array().unwrap();
    let entry = entries.iter().find(|entry| entry["kind"] == "failing");
    let entry = entry.unwrap_or_else(|| panic!("{inbox}"));
    assert_eq!(entry["ask"], "Look at why usage cannot run.");
    assert!(says(entry, "why", "is gone"), "{entry}");

    ask(&[
        "service", "start", "--name", "usage", "usage", "--watch", "60",
    ]);
    let status = ask(&["service", "status"]);
    assert_eq!(status["starts_at_sign_in"], true, "{status}");
    assert!(!says(&ask(&["inbox"]), "summary", "cannot run"));
    fs::hard_link(&program, place.program()).unwrap();
    // The same for the pool, while another one in that folder still asks.
    place.system("power-off");
    let pool = place.at("pool.json").canonicalize().unwrap();
    fs::rename(&pool, place.at("new.json")).unwrap();
    let status = place.json(&["--pool", "new.json", "service", "status"]);
    let gone = format!("because {} is gone", pool.display());
    assert!(says(&status, "summary", &gone), "{status}");
    fs::rename(place.at("new.json"), pool).unwrap();
    place.system("sign-in");
    place.end();
}

#[cfg(target_os = "linux")]
#[test]
fn an_update_in_the_moment_of_the_start_leaves_a_program_that_can_start() {
    let place = Place::new();
    let args = ["service", "start", "usage", "--watch", "60"];
    let typed = place.command(&place.program(), &args);
    let out = place.output(support::replaced(&typed, &place.program()));
    assert!(out.status.success(), "{out:?}");
    assert_eq!(place.record()["program"], json!(place.program()));
    place.until_status("usage", "running");
    place.end();
}

/// `spool service status` says to give such a line to `spool service start`.
#[test]
fn a_kept_command_is_shown_as_somebody_would_type_it() {
    let place = Place::new();
    fs::write(place.at("my loop.json"), "{}").unwrap();
    // It fails, because that file is no program, and is kept all the same.
    place.run(&["service", "start", "improve", "run", "my loop.json"]);
    let row = place.status()["commands"]["improve"].clone();
    assert_eq!(row["command"], "spool improve run 'my loop.json'");
    place.end();
}

/// The folder of a factory was copied, and the first one was stopped for good.
#[test]
fn a_copy_of_a_factory_starts_nothing_in_the_first_one() {
    let place = Place::new();
    place.start("usage --watch 60");
    place.system("power-off");
    let record = place.at(".spool/service.json");
    let mut book: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    let first = tempfile::tempdir().unwrap();
    fs::copy(place.at("pool.json"), first.path().join("pool.json")).unwrap();
    let order = &mut book["commands"]["usage"];
    order["folder"] = json!(first.path());
    order["pool"] = json!(first.path().join("pool.json"));
    fs::write(&record, book.to_string()).unwrap();
    place.system("sign-in");
    let says = || place.status()["commands"]["usage"]["error"].clone();
    place.until("the reason", || says().is_string());
    let why = format!(
        "it is of the factory in {}. To keep it going in this one too: \
         spool service start usage --watch 60",
        first.path().display()
    );
    assert_eq!(says(), json!(why));
    assert!(!first.path().join(".spool").exists());
    place.start("usage --watch 60");
    place.until_status("usage", "running");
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
        let queue = place.json(&["status", "--jobs"])["queue"].take();
        // It lets go of the queue at once. Then its jobs are those that a shift finishes.
        queue["stopping"] == true || queue["finishing"] == 1
    });
    assert_eq!(place.entries().len(), 1, "the phone is still served");

    // Somebody changes their mind. The new one begins while the old one finishes its job.
    let old = place.pid("queue");
    place.start("queue work --live");
    place.until("a new one beside it", || {
        place.pid("queue") != old && place.status()["commands"]["queue"]["status"] == "running"
    });
    assert_eq!(place.job(), "running");
    assert!(kill(old, 0));
    fs::remove_file(place.at("hold")).unwrap();
    place.until("end of the job", || place.job() == "verified");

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
fn what_was_stopped_is_not_started_again_by_anything_else() {
    let place = Place::new();
    place.start("queue work --live");
    // It just fell, and its supervisor waits before the next try.
    assert!(kill(place.pid("queue"), libc::SIGKILL));
    place.until_status("queue", "failed");
    place.json(&["service", "stop", "queue"]);
    let started = || place.json(&["queue", "again"])["started"].take();
    assert_eq!(started(), json!([]));
    place.until("end of the queue", || place.kept().is_empty());

    // It still finishes its job, and falls then.
    place.hold();
    place.start("queue work --live");
    place.until("worker", || place.at("started").exists());
    place.json(&["service", "stop"]);
    assert!(kill(place.pid("queue"), libc::SIGKILL));
    place.until("end of the shift", || {
        place.json(&["status", "--jobs"])["queue"]["consumer_active"] == false
    });
    assert_eq!(started(), json!([]));
    fs::remove_file(place.at("hold")).unwrap();
    place.end();
}

#[test]
fn a_command_that_waits_for_its_next_try_is_off_once_the_queue_is_stopped() {
    let place = Place::new();
    place.start("remote serve --port 0");
    let out = place.run(&["service", "start", "improve", "run", "missing.json"]);
    assert_eq!(out.status.code(), Some(1));
    let waits = place.until_status("improve", "failed");
    assert!(
        says(&place.status(), "summary", "starts again in"),
        "{waits}"
    );
    // Its supervisor looks at it again only when the next try is due.
    let supervisor = place.supervisor();
    assert!(kill(supervisor, libc::SIGSTOP));
    let _wake = Wake(supervisor);
    place.json(&["queue", "stop"]);
    let now = place.status();
    assert_eq!(now["commands"]["improve"]["status"], "stopping", "{now}");
    assert!(says(&now, "summary", "improve  stays off"), "{now}");
    assert_eq!(now["commands"]["remote"]["status"], "running");
    assert!(kill(supervisor, libc::SIGCONT));
    place.end();
}

impl Place {
    /// A schedule that is due all the time, with the mission as it is now or as nobody approved it.
    fn nights(&self, approved: bool) {
        let sum =
            "import hashlib,sys; print(hashlib.sha256(open(sys.argv[1],'rb').read()).hexdigest())";
        let out = Command::new("python3")
            .args(["-c", sum])
            .arg(self.at("m.json"))
            .output();
        let sha = match approved {
            true => String::from_utf8(out.unwrap().stdout).unwrap(),
            false => "0".repeat(64),
        };
        let nights = json!({"version":1,"schedules":[{
            "name":"tidy","enabled":true,"mission":"m.json","mission_sha256":sha.trim(),
            "schedule":{"kind":"hourly","minute":0},"daily_limit":24,"precheck":["true"]}]});
        fs::write(self.at("nights.json"), nights.to_string()).unwrap();
    }
}

#[test]
fn a_kept_schedule_that_adds_nothing_says_so_until_it_can() {
    let place = Place::new();
    place.nights(false);
    place.start("--name nights queue schedule nights.json");
    let asks = |ask: &str| {
        let inbox = place.json(&["inbox"]);
        let entries = inbox["entries"].as_array().unwrap().iter();
        entries.filter(|entry| entry["ask"] == ask).count()
    };
    let stands = "Look at why the schedule tidy adds no job.";
    let why = "is not the one that was approved";
    place.until("a question", || asks(stands) == 1);
    let status = place.status();
    assert!(says(&status, "summary", why), "{status}");
    let row = &status["commands"]["nights"];
    assert_eq!(row["status"], "running");
    assert!(says(&row["stuck"], "tidy", why), "{status}");

    place.nights(true);
    place.until("no question", || asks(stands) == 0);
    assert!(!says(&place.status(), "summary", why));
    let all = place.json(&["queue", "status", "--all"]);
    assert_eq!(all["jobs"].as_array().unwrap().len(), 1);

    // The file itself can be broken. One bad look can be an edit that goes on.
    place.until("an end", || {
        let mut file = fs::OpenOptions::new();
        let mut file = file.append(true).open(place.at("nights.json")).unwrap();
        std::io::Write::write_all(&mut file, b"{").unwrap();
        std::thread::sleep(Duration::from_secs(3));
        asks("Look at why nights cannot run.") == 1
    });
    place.json(&["queue", "stop"]);
    place.end();
}

#[test]
fn a_schedule_is_kept_going_beside_the_shift() {
    let place = Place::new();
    place.nights(true);

    // It is no shift, so nobody may take it for one.
    place.start("queue schedule nights.json");
    assert_eq!(place.kept(), ["schedule"]);
    assert!(place.kept_queue().is_null());
    // Nor does the shift take its place.
    place.start("queue work --live");
    assert_eq!(place.kept(), ["queue", "schedule"]);
    assert_eq!(place.kept_queue(), json!({"error":null}));
    place.until("the mission done by the shift", || {
        let all = place.json(&["queue", "status", "--all"]);
        let done = |job: &Value| {
            job["id"].as_str().unwrap().starts_with("tidy-") && job["status"] == "verified"
        };
        all["jobs"].as_array().unwrap().iter().any(done)
    });
    place.json(&["queue", "stop"]);
    place.until("end of both", || place.entries().is_empty());
    place.end();
}

#[test]
fn a_round_ends_after_the_call_that_runs_and_the_next_one_goes_on_with_the_job() {
    let place = Place::new();
    place.job_in_two_calls();
    place.start("queue work --live --for-seconds 5");
    let starts = || {
        let row = &place.status()["commands"]["queue"];
        row["starts"].as_u64().unwrap()
    };
    place.until("the first call", || place.at("call-1").exists());
    let first = starts();
    // By now the time of that round is over.
    thread::sleep(Duration::from_secs(6));
    fs::write(place.at("go-1"), "").unwrap();
    place.until("the second call", || place.at("call-2").exists());
    assert!(
        starts() > first,
        "all other places waited for the whole job"
    );
    let row = &place.status()["commands"]["queue"];
    assert!(row["failed_at"].is_null(), "{row}");
    fs::write(place.at("go-2"), "").unwrap();
    place.until("the job", || place.job() == "verified");
    assert!(!place.at("call-3").exists(), "it began anew");
    place.end();
}

#[test]
fn the_next_round_begins_although_an_older_shift_still_has_a_job() {
    let place = Place::new();
    place.job_in_two_calls();
    place.start("remote serve --port 0");
    place.start("queue work --live --for-seconds 10");
    place.until("the first call", || place.at("call-1").exists());
    let old = place.pid("queue");
    // With other options a new shift begins, and the old one keeps its job.
    place.start("queue work --live --for-seconds 10 --jobs 3");
    place.until("the new options", || {
        place.pid("queue") != old && place.status()["commands"]["queue"]["status"] == "running"
    });
    let (new, phone) = (place.pid("queue"), place.pid("remote"));
    // By now the time of that round is over. The next one begins beside the call that is left.
    place.until("end of the new one", || !kill(new, 0));
    place.until("the next round", || {
        place.pid("remote") != phone && place.pid("queue") != new
    });
    assert!(kill(old, 0));
    assert!(
        kill(place.pid("remote"), 0),
        "the phone is served all the time"
    );
    // The time of the older one is counted in whole seconds from its own start, so it can end
    // after that of the round. Until it has seen its end it makes the next call itself.
    let started = place.events("started");
    let row = started.iter().find(|row| row["pid"] == old).unwrap();
    let end = row["at"].as_u64().unwrap() + row["seconds"].as_u64().unwrap();
    place.until("the end of its time", || {
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        now.unwrap().as_secs() >= end + 3
    });
    fs::write(place.at("go-1"), "").unwrap();
    place.until("the second call", || place.at("call-2").exists());
    place.until("end of the older one, without the whole job", || {
        !kill(old, 0)
    });
    assert_ne!(place.pid("queue"), new);
    fs::write(place.at("go-2"), "").unwrap();
    place.until("the job", || place.job() == "verified");
    assert!(!place.at("call-3").exists(), "it began anew");
    place.end();
}

/// What the system starts has none of the variables of a terminal.
#[test]
fn a_kept_shift_reaches_what_the_terminal_reached() {
    let place = Place::new();
    let told = "names = 'HTTPS_PROXY NO_PROXY HTTP_PROXY XDG_CONFIG_HOME'.split()\n\
         import os\n(root / 'told').write_text(json.dumps([os.environ.get(n) for n in names]))\n";
    let helper = HELPER.replace(
        "json.load(sys.stdin)\n",
        &format!("json.load(sys.stdin)\n{told}"),
    );
    executable(&place.0.path().join("agents/helper"), &helper);
    let mut pool: Value =
        serde_json::from_slice(&fs::read(place.at("pool.json")).unwrap()).unwrap();
    pool["resources"]["solo"]["env"] = json!(["XDG_CONFIG_HOME"]);
    fs::write(place.at("pool.json"), pool.to_string()).unwrap();
    place.json(&["queue", "add", "m.json", "--id", "job"]);

    let settings = place.0.path().join("home/settings");
    let proxy = "http://proxy.example:3128";
    let mut start = place.command(
        &place.program(),
        &["service", "start", "queue", "work", "--all-in"],
    );
    start
        .env("XDG_CONFIG_HOME", &settings)
        .env("HTTPS_PROXY", proxy)
        .env("NO_PROXY", "localhost")
        // A model on this computer would be asked through it.
        .env("HTTP_PROXY", proxy);
    let out = place.output(start);
    assert!(out.status.success(), "{out:?}");
    place.until("answer", || place.job() == "verified");
    let told = fs::read(place.at("told")).unwrap();
    let told: Value = serde_json::from_slice(&told).unwrap();
    assert_eq!(told, json!([proxy, "localhost", null, settings]));
    place.end();
}

/// As a version manager does with each new version of Node.
#[test]
fn a_kept_shift_whose_agents_moved_says_how_it_finds_them() {
    let place = Place::new();
    place.start("queue work --all-in");
    assert!(!says(&place.status(), "summary", "does not find"));
    let (old, new) = (place.0.path().join("agents"), place.0.path().join("newer"));
    fs::rename(&old, &new).unwrap();
    place.json(&["queue", "add", "m.json", "--id", "job"]);
    // The terminal of this test does not find it either, so it has nothing to say.
    assert!(!says(&place.status(), "summary", "does not find"));

    let path = place.command(&place.program(), &[]);
    let path = path.get_envs().find(|(name, _)| *name == "PATH").unwrap().1;
    let path = path.unwrap().to_str().unwrap();
    let path = path.replace(old.to_str().unwrap(), new.to_str().unwrap());
    let there = |args: &[&str]| -> Value {
        let mut command = place.command(&place.program(), args);
        command.env("PATH", &path);
        let out = place.output(command);
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let again = "spool service start --name queue queue work --all-in";
    let status = there(&["service", "status"]);
    assert!(says(&status, "summary", "queue does not find helper"));
    assert!(says(&status, "summary", again), "{status}");
    assert_eq!(status["commands"]["queue"]["finds_no"], json!(["helper"]));
    let waits = there(&["inbox"]);
    let waits = waits["entries"].as_array().unwrap();
    let entry = waits.iter().find(|entry| entry["kind"] == "blind").unwrap();
    assert!(says(entry, "why", again), "{entry}");

    there(&[
        "service", "start", "--name", "queue", "queue", "work", "--all-in",
    ]);
    place.until("answer", || place.job() == "verified");
    assert!(!says(
        &there(&["service", "status"]),
        "summary",
        "does not find"
    ));
    place.end();
}

/// As when somebody goes home from an office with a proxy.
#[test]
fn a_kept_shift_whose_proxy_is_gone_says_so() {
    let place = Place::new();
    let door = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy = door.local_addr().unwrap().to_string();
    let mut start = place.command(
        &place.program(),
        &["service", "start", "queue", "work", "--all-in"],
    );
    start.env("HTTPS_PROXY", format!("http://ann:hunter2@{proxy}/"));
    assert!(place.output(start).status.success());
    assert!(!says(&place.status(), "summary", "proxy"));
    let entries = |kind: &str| {
        let inbox = place.json(&["inbox"]);
        let mut all = inbox["entries"].as_array().unwrap().clone();
        all.retain(|entry| entry["kind"] == kind);
        all
    };
    drop(door);
    let status = place.status();
    let told = format!("queue reaches the internet through the proxy {proxy}, and that gives no");
    assert!(says(&status, "summary", &told), "{status}");
    assert_eq!(status["commands"]["queue"]["cannot_reach"], json!(proxy));
    let again = "spool service start --name queue queue work --all-in";
    assert!(says(&status, "summary", again), "{status}");
    assert!(!status.to_string().contains("hunter2"));
    // Nobody is asked before a call broke off.
    assert!(entries("proxy").is_empty());
    let helper = place.0.path().join("agents/helper");
    executable(
        &helper,
        &HELPER.replace("json.load(sys.stdin)\n", "sys.exit(68)\n"),
    );
    place.json(&["queue", "add", "m.json", "--id", "job"]);
    place.until("the end of its calls", || place.job() == "held");
    let entry = entries("proxy").remove(0);
    assert!(says(&entry, "why", again), "{entry}");

    // This terminal has none, and then the shift has none either.
    place.json(&[
        "service", "start", "--name", "queue", "queue", "work", "--all-in",
    ]);
    assert!(!says(&place.status(), "summary", "proxy"));
    assert!(entries("proxy").is_empty());
    place.end();
}

/// The next round, or the next version, gives out jobs while the last one ends its call.
#[test]
fn the_next_round_does_not_wait_for_a_call_that_runs() {
    let place = Place::new();
    place.second_account();
    place.hold();
    place.start("queue work --live --for-seconds 3");
    place.until("the call", || place.at("started").exists());
    let old = place.first_pid("queue");
    place.until("the next round", || place.pid("queue") != old);
    place.add("other", "other");
    place.until("another job", || place.state("other") == "verified");
    // The account that works has one place, so its next job waits for that.
    place.add("next", "solo");
    thread::sleep(Duration::from_secs(4));
    assert_eq!(
        (place.job(), place.state("next")),
        said("running", "queued")
    );
    assert!(place.at("hold").exists() && kill(old, 0));
    let row = &place.status()["commands"]["queue"];
    assert!(
        row["error"].is_null() && row["failed_at"].is_null(),
        "{row}"
    );
    fs::remove_file(place.at("hold")).unwrap();
    place.until("both", || {
        (place.job(), place.state("next")) == said("verified", "verified")
    });
    for id in ["job", "next", "other"] {
        assert_eq!(place.json(&["queue", "status", id])["units"], 1, "{id}");
    }
    place.until("end of the older one", || !kill(old, 0));
    assert_eq!(place.older(), 0);
    place.end();
}

#[test]
fn a_shift_that_cannot_keep_its_program_makes_all_wait_for_its_call() {
    let place = Place::new();
    place.second_account();
    place.hold();
    // Nothing can be written there, as on a full disk or in a folder of somebody else.
    fs::create_dir_all(place.at(".spool/queue")).unwrap();
    fs::write(place.at(".spool/queue/older"), "").unwrap();
    place.add("other", "other");
    place.start("queue work --live --for-seconds 3");
    place.until("the call", || place.at("started").exists());
    let old = place.first_pid("queue");
    place.until("the job that began in time", || {
        place.state("other") == "verified"
    });
    thread::sleep(Duration::from_secs(5));
    place.add("late", "other");
    thread::sleep(Duration::from_secs(2));
    assert_eq!(
        (place.job(), place.state("late")),
        said("running", "queued")
    );
    assert_eq!(place.pid("queue"), old);
    fs::remove_file(place.at("hold")).unwrap();
    place.until("both", || {
        (place.job(), place.state("late")) == said("verified", "verified")
    });
    place.end();
}

/// What somebody allowed for a moment of rest gets one.
#[test]
fn a_round_waits_for_a_call_when_the_tools_are_to_be_looked_after() {
    let place = Place::new();
    place.second_account();
    place.hold();
    place.json(&["upkeep", "configure", "--cleanup"]);
    place.start("queue work --live --for-seconds 3");
    place.until("the call", || place.at("started").exists());
    let old = place.first_pid("queue");
    thread::sleep(Duration::from_secs(6));
    assert_eq!(place.pid("queue"), old);
    fs::remove_file(place.at("hold")).unwrap();
    place.until("the pass", || {
        place
            .events("upkeep")
            .iter()
            .any(|row| row["status"] == "complete")
    });
    // The next one is hours away, so a round does not wait again.
    fs::write(place.at("hold"), "").unwrap();
    place.add("next", "solo");
    place.until("the next call", || place.state("next") == "running");
    let old = place.pid("queue");
    place.until("the next round", || place.pid("queue") != old);
    assert_eq!(place.state("next"), "running");
    fs::remove_file(place.at("hold")).unwrap();
    place.until("the next job", || place.state("next") == "verified");
    place.end();
}

#[test]
fn a_shift_that_ends_its_call_goes_on_with_its_own_program_also_after_a_stop() {
    let place = Place::new();
    // A check can need Spool itself.
    place.guard(&json!([
        place.program().canonicalize().unwrap(),
        "--version"
    ]));
    place.hold();
    place.start("queue work --live --for-seconds 3");
    place.until("the call", || place.at("started").exists());
    let old = place.first_pid("queue");
    place.until("a round without it", || place.older() == 1);
    // As the installer leaves it, which finds nobody at work now.
    place.update();
    let supervisor = place.supervisor();
    place.until("a shift of the new program", || {
        !place.calls(" --kept queue work ").is_empty()
    });
    assert_eq!(place.calls(" service run")[0][0], supervisor.to_string());
    assert_eq!((place.job().as_str(), kill(old, 0)), ("running", true));

    // The supervisor stays until the last call has ended, or the system would end that too.
    place.json(&["service", "stop"]);
    thread::sleep(Duration::from_secs(3));
    assert!(kill(old, 0) && kill(supervisor, 0));
    fs::remove_file(place.at("hold")).unwrap();
    place.until("the job", || place.job() == "verified");
    assert!(
        place.calls("--version").is_empty(),
        "the new one checked it"
    );
    place.until("end of all", || !kill(supervisor, 0));
    assert!(!kill(old, 0), "it was cleared away");
    assert_eq!(place.older(), 0);
    place.end();
}

/// A loop that builds Spool changes the shift in the middle of a round.
#[test]
fn a_version_that_the_loop_built_works_while_the_former_one_ends_its_call() {
    let place = Place::new();
    place.second_account();
    place.hold();
    place.start("queue work --live");
    place.until("the call", || place.at("started").exists());
    let old = place.first_pid("queue");
    let former = place.program().canonicalize().unwrap();
    let time = fs::metadata(&former).unwrap().modified().unwrap();
    let time = time.duration_since(SystemTime::UNIX_EPOCH).unwrap();
    let new = place.at(".spool/newest/spool-12345678");
    fs::create_dir_all(new.parent().unwrap()).unwrap();
    fs::copy(&former, &new).unwrap();
    let new = new.canonicalize().unwrap();
    let record = json!({"stage":"ready","since":1,"commit":"12345678","to":new,
        "former":[[former, time.as_secs()]]});
    let file = place.at(".spool/newest/record.json");
    fs::write(file.with_extension("new"), record.to_string()).unwrap();
    fs::rename(file.with_extension("new"), &file).unwrap();
    let record = || -> Value { serde_json::from_slice(&fs::read(&file).unwrap()).unwrap() };
    place.until("the change", || record()["stage"] == "shift");
    place.add("other", "other");
    place.until("a job of the new one", || {
        place.state("other") == "verified"
    });
    let works: Value =
        serde_json::from_slice(&fs::read(place.at(".spool/again/queue.json")).unwrap()).unwrap();
    assert_eq!(works["program"], json!(new));
    assert_eq!((place.job().as_str(), kill(old, 0)), ("running", true));
    fs::remove_file(place.at("hold")).unwrap();
    place.until("the job", || place.job() == "verified");
    assert_eq!(record()["stage"], "shift");
    place.end();
}

#[test]
fn a_kept_shift_stays_in_sight_whatever_somebody_typed() {
    let place = Place::new();
    let queue = place.start("queue work --live --background --wait");
    assert_eq!(queue["command"], "spool queue work --live");
    place.until_status("queue", "running");
    // It would be over by now if it had begun another one and left.
    thread::sleep(Duration::from_secs(1));
    assert_eq!(place.until_status("queue", "running")["starts"], 1);
    place.json(&["service", "stop", "queue"]);
    place.until("end of the shift", || {
        place.json(&["status", "--jobs"])["queue"]["consumer_active"] == false
    });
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
    place.json(&["service", "stop", "c"]);
    let count = place.events("upkeep").len();
    place.until("two more rounds", || {
        place.events("upkeep").len() >= count + 2
    });
    assert_eq!(place.events("began").len(), 1);
    assert!(other.try_wait().unwrap().is_none());

    // It goes on once the first one is gone. One that ended by itself a moment ago, such as
    // `a`, begins again only after a minute.
    let starts = place.until_status("b", "running")["starts"].as_u64();
    place.system("power-off");
    place.until("the other one", || place.events("began").len() == 2);
    place.until("the same command", || {
        let row = &place.status()["commands"]["b"];
        row["status"] == "running" && row["starts"].as_u64() > starts
    });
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
        ("remote devices", "spool remote devices ends by itself"),
        ("improve run improve.json --plan", "--plan only shows"),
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
fn what_people_ask_for_elsewhere_is_looked_for_again() {
    let place = Place::new();
    let asked = place.0.path().join("asked");
    let gh = "#!/bin/sh\necho \"$*\" >> \"$HOME/../asked\"\necho '[]'\n";
    executable(&place.0.path().join("bin/gh"), gh);
    // A path of the person begins in the folder where they typed it.
    place.start("--name wishes requests github o/r --mention m.json");
    place.until("a look at GitHub", || asked.exists());
    let row = place.status()["commands"]["wishes"].take();
    assert_eq!(
        row["command"], "spool requests github o/r --mention m.json",
        "{row}"
    );
    place.json(&["service", "stop"]);
}

/// It is said where a person looks, and only for as long as it is so.
#[test]
fn a_kept_reader_that_cannot_look_says_so_until_it_can() {
    let place = Place::new();
    let open = place.0.path().join("open");
    let gh =
        "#!/bin/sh\n[ -e \"$HOME/../open\" ] || { echo 'no such host' >&2; exit 1; }\necho '[]'\n";
    executable(&place.0.path().join("bin/gh"), gh);
    let args = "service start --name wishes requests github o/r --mention m.json";
    let out = place.run(&args.split(' ').collect::<Vec<_>>());
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let asks = || {
        let inbox = place.json(&["inbox"]);
        let asks = inbox["entries"].as_array().unwrap().iter();
        asks.filter(|entry| entry["ask"] == "Look at why wishes cannot run.")
            .count()
    };
    place.hurry();
    place.until("a second failure", || {
        place.status()["commands"]["wishes"]["failed_in_a_row"] == 2
    });
    let row = place.status()["commands"]["wishes"].take();
    let why = row["error"].as_str().unwrap();
    assert!(why.contains("could not read the repository"), "{row}");
    assert_eq!(asks(), 1);

    fs::write(&open, "").unwrap();
    place.hurry();
    place.until_status("wishes", "running");
    // A look ends within this minute.
    place.long_ago("since");
    assert_eq!(asks(), 0);
    place.json(&["service", "stop"]);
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
    // No check runs here, and not every computer has a sandbox.
    pool["check_inside"] = json!(["env"]);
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
fn status_says_when_a_command_last_failed_how_often_in_a_row_and_when_it_tries_again() {
    let place = Place::new();
    let fails = ["service", "start", "improve", "run", "missing.json"];
    assert_eq!(place.run(&fails).status.code(), Some(1));
    place.start("queue work --live");
    for (times, words) in [
        (1, "ago, starts again in"),
        (2, "ago, 2 times in a row, starts"),
    ] {
        let row = place.until_status("improve", "failed");
        assert_eq!(row["failed_in_a_row"], times, "{row}");
        assert_eq!(row["failed_at"], row["ended_at"], "{row}");
        assert!(row["next_at"].as_u64() > row["failed_at"].as_u64(), "{row}");
        let status = place.status();
        assert!(says(&status, "summary", words), "{status}");
        // This one never failed.
        let queue = &status["commands"]["queue"];
        assert_eq!(queue["failed_in_a_row"], 0, "{queue}");
        assert!(
            queue["failed_at"].is_null() && queue["starts"] == 1,
            "{queue}"
        );
        place.hurry();
        place.until("another try", || {
            place.status()["commands"]["improve"]["starts"] == times + 1
        });
    }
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
    // `start` says so only of one that fails within a second or two.
    assert!([Some(0), Some(1)].contains(&out.status.code()), "{out:?}");
    place.until_failed("improve");
    place.update();
    place.until("an upkeep", || !place.calls(" upkeep ").is_empty());
    let args = &place.calls(" upkeep ")[0][4];
    assert!(!args.contains("--all-in"), "{args}");
    place.end();
}

#[test]
fn what_homebrew_brought_goes_on_after_its_folder_is_gone() {
    let place = Place::new();
    // PREFIX/bin/spool is a link into the folder of this version.
    let prefix = place.0.path();
    let version = |name: &str| {
        let bin = prefix.join("Cellar/spool").join(name).join("bin");
        fs::create_dir_all(&bin).unwrap();
        bin.join("spool")
    };
    let (old, new) = (version("0.1.1"), version("0.1.2"));
    fs::rename(place.program(), &old).unwrap();
    let link = prefix.join("bin/spool");
    symlink("../Cellar/spool/0.1.1/bin/spool", &link).unwrap();
    let args = ["service", "start", "usage", "--watch", "60"];
    let out = place.output(place.command(&link, &args));
    assert!(out.status.success(), "{out:?}");
    assert_eq!(place.record()["program"], json!(link));

    // brew upgrade
    let old_run = place.pid("usage");
    support::install_cli(&new);
    symlink("../Cellar/spool/0.1.2/bin/spool", prefix.join("bin/next")).unwrap();
    fs::rename(prefix.join("bin/next"), &link).unwrap();
    fs::remove_dir_all(prefix.join("Cellar/spool/0.1.1")).unwrap();
    place.until("usage from the new folder", || {
        place.pid("usage") != old_run
    });
    symlink(&link, place.program()).unwrap();
    place.until_status("usage", "running");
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

    // The supervisor sees the new program and starts it by itself.
    place.until("json output", || {
        place.tools().join("printed").exists() && place.events("started").len() == 2
    });

    assert!(kill(place.pid("usage"), libc::SIGKILL));
    let row = place.until_status("usage", "failed");
    assert!(says(&row, "error", "signal: 9"), "{row}");
    assert!(row["ended"].is_null(), "{row}");
    place.end();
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
    // The temporary folder is still there then, but nobody can write into it. The name of the
    // link changes its meaning in one step: the first `mv` is for Linux, the other for a Mac.
    let nobodys = ["/proc", "/"]
        .into_iter()
        .find(|dir| Path::new(dir).is_dir());
    let nobodys = nobodys.unwrap();
    executable(
        &vanish,
        &format!(
            "#!/bin/sh\nln -s {nobodys} \"$TMPDIR.$$\"\nmv -fT \"$TMPDIR.$$\" \"$TMPDIR\" 2>/dev/null \
             || mv -fh \"$TMPDIR.$$\" \"$TMPDIR\"\n"
        ),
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
    std::os::unix::fs::symlink(std::env::temp_dir(), &tmp).unwrap();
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
    place.pause_a_short_command();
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
    place.pause_a_short_command();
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
    assert!(!place.at("touched").exists());
    place.end();
}

#[test]
fn an_update_hands_kept_commands_over_while_a_job_goes_on() {
    let place = Place::new();
    place.hold();
    place.start("queue work --live");
    place.start("usage --watch 60");
    place.until("worker", || place.at("started").exists());
    let old_usage = place.pid("usage");
    place.update();

    // The round still has hours left. The new program has to take over anyway.
    place.until("queue on the new program", || {
        !place.calls(" --kept queue work ").is_empty()
            && place.status()["commands"]["queue"]["status"] == "running"
    });
    place.until("usage on the new program", || {
        !kill(old_usage, 0)
            && place.pid("usage") != old_usage
            && !place.calls(" --kept usage ").is_empty()
    });
    assert_eq!(
        place.job(),
        "running",
        "the job that ran stays with its worker"
    );
    assert!(place.at("hold").exists());
    assert!(kill(place.pid("queue"), 0));

    // The next version can come while the first shift still finishes its job.
    let second = place.pid("queue");
    place.update();
    place.until("queue on the version after it", || {
        place.pid("queue") != second && place.status()["commands"]["queue"]["status"] == "running"
    });
    assert_eq!(place.job(), "running");

    fs::remove_file(place.at("hold")).unwrap();
    place.until("end of the job", || place.job() == "verified");
    place.end();
}

#[test]
fn new_options_begin_at_once_while_a_job_goes_on() {
    let place = Place::new();
    place.hold();
    place.start("queue work --live");
    place.until("worker", || place.at("started").exists());
    let old = place.pid("queue");
    place.start("queue work --live --jobs 3");
    place.until("the new options", || {
        let queue = &place.status()["commands"]["queue"];
        place.pid("queue") != old && queue["status"] == "running"
    });
    assert_eq!(place.job(), "running", "its worker goes on");
    fs::remove_file(place.at("hold")).unwrap();
    place.until("end of the job", || place.job() == "verified");
    place.end();
}

#[test]
fn each_update_starts_a_kept_command_again_once() {
    let place = Place::new();
    place.start("usage --watch 60");
    place.until_status("usage", "running");
    for update in 1..=2 {
        let old = place.pid("usage");
        place.update();
        place.until("usage on the new program", || place.pid("usage") != old);
        // The round goes on for hours, and what runs the new program has nothing to do again.
        thread::sleep(Duration::from_secs(3));
        assert_eq!(place.events("started").len(), 1 + update);
        assert!(kill(place.pid("usage"), 0));
    }
    place.end();
}

#[test]
fn an_update_ends_no_shift_that_somebody_else_started() {
    let place = Place::new();
    place.hold();
    let shift = ["queue", "work", "--live", "--for-seconds", "600"];
    // From another file, so the update of the kept program does not concern it.
    let mut shift = place.command(Path::new(env!("CARGO_BIN_EXE_spool")), &shift);
    let mut shift = shift.stdout(Stdio::null()).spawn().unwrap();
    place.until("worker", || place.at("started").exists());
    place.start("usage --watch 60");
    place.until_status("usage", "running");
    let old = place.pid("usage");
    place.update();
    place.until("usage on the new program", || place.pid("usage") != old);

    // One that is kept waits for it, and that is no failure.
    place.start("queue work --live");
    let row = place.until_status("queue", "waiting");
    assert!(says(&row, "error", "busy"), "{row}");
    assert_eq!(pause(&row), 60);

    let queue = place.json(&["queue", "status"]);
    assert_eq!(
        (&queue["consumer_active"], &queue["stopping"]),
        (&json!(true), &json!(false))
    );
    assert!(shift.try_wait().unwrap().is_none());
    fs::remove_file(place.at("hold")).unwrap();
    place.until("end of the job", || place.job() == "verified");
    place.json(&["queue", "stop"]);
    shift.wait().unwrap();
    place.end();
}

#[test]
fn status_names_the_older_process_a_kept_command_waits_on() {
    let place = Place::new();
    place.start("usage --watch 60");
    let old = place.pid("usage");
    assert!(kill(old, libc::SIGSTOP));
    let _wake = Wake(old);
    // An installer keeps the date of the download.
    place.update_from(SystemTime::now() - Duration::from_secs(3600));

    let mut status = Value::Null;
    place.until("word of the older process", || {
        status = place.status();
        !status["commands"]["usage"]["waiting_on"].is_null()
    });
    let version = cfg!(target_os = "linux").then_some(env!("CARGO_PKG_VERSION"));
    let row = &status["commands"]["usage"]["waiting_on"];
    assert_eq!(row, &json!({"pid":old,"version":version}));
    let who = version.map_or("an older Spool".into(), |version| {
        format!("Spool {version}")
    });
    let line = format!("waits on {who} (pid {old}), then starts on this version");
    assert!(says(&status, "summary", &line), "{status}");

    assert!(kill(old, libc::SIGCONT));
    place.until("usage on the new program", || {
        !kill(old, 0) && place.pid("usage") != old
    });
    assert!(place.status()["commands"]["usage"]["waiting_on"].is_null());
    place.end();
}
