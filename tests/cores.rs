//! Work in the background gives way: it has a low priority, and all Spool programs
//! of a computer together use only the cores that a person allows. The home, the
//! cache and the temp folder lie in one temporary folder.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{
    ffi::OsStr,
    fs::{self, File},
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

/// Says how it was started, and takes a moment.
/// `ps` would tell its priority too, but not in a sandbox.
const NOTE: &str = r#"echo "$0 $SPOOL_CORES $(perl -e 'print getpriority 0, 0')" >> "$LOG"; "#;

struct Place(tempfile::TempDir);

impl Place {
    /// A project and a factory. The factory is not in the temp folder that Spool
    /// sees, where it would be a trial that leaves other programs alone.
    fn new() -> Self {
        let place = Self(tempfile::tempdir().unwrap());
        for name in ["home", "tmp", "bin", "app", "pool"] {
            fs::create_dir(place.path(name)).unwrap();
        }
        // A shift measures its computer and cleans it. Not in a test.
        let python = place.path("bin/python3");
        fs::write(&python, "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(python, fs::Permissions::from_mode(0o755)).unwrap();

        let check = [NOTE, "sleep 0.2; echo end >> \"$LOG\""].concat();
        let groups = json!([{"id":"c","each":"{name}.txt","needs":["*.txt"],"env":["LOG"],
            "run":["sh","-c",check,"check"]}]);
        let files = json!({"version":1,"groups":groups}).to_string();
        for (name, text) in [("checks.json", &*files), ("a.txt", "a"), ("b.txt", "b")] {
            fs::write(place.path("app").join(name), text).unwrap();
        }
        let git = Command::new("git")
            .args(["init", "-q"])
            .current_dir(place.path("app"))
            .status();
        assert!(git.unwrap().success());

        let worker = [
            NOTE,
            r#"cat > /dev/null; echo '{"brief":"","edits":{"code":"fixed"}}'"#,
        ];
        let pool = json!({"version":1,"default":"only","actions":{"only":{"writer":"only"}},
            "groups":{"plan":{"billing":"subscription","slots":1,"limit":9}},
            "resources":{"only":{"group":"plan","units":1,"context_bytes":8192,"env":["LOG"],
                "command":["sh","-c",worker.concat(),"worker"]}}});
        fs::write(place.path("pool/pool.json"), pool.to_string()).unwrap();
        fs::write(place.path("pool/code"), "broken\n").unwrap();
        let log = place.path("log");
        let check = [NOTE, "grep -qx fixed code"]
            .concat()
            .replace("$LOG", log.to_str().unwrap());
        let mission = json!({"version":1,"family":"fix","goal":"fix it","root":".","files":["code"],
            "writable":["code"],"verify":["sh","-c",check,"check"],"budget":1,"timeout_ms":20000});
        fs::write(place.path("pool/job.json"), mission.to_string()).unwrap();
        place
    }

    /// The real path. On a Mac it starts with /private.
    fn path(&self, name: &str) -> PathBuf {
        self.0.path().canonicalize().unwrap().join(name)
    }

    fn set(&self, command: &mut Command, dir: &str, args: &[&str]) {
        let path = std::env::var("PATH").unwrap();
        command
            .args(args)
            .current_dir(self.path(dir))
            .env("PATH", format!("{}:{path}", self.path("bin").display()))
            .env("HOME", self.path("home"))
            .env("TMPDIR", self.path("tmp"))
            .env("XDG_CACHE_HOME", self.path("cache"))
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("LOG", self.path("log"))
            // Set when this very test runs in a check of Spool, or on GitHub.
            .env_remove("SPOOL_CORES")
            .env_remove("CI")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
    }

    fn start(&self, dir: &str, args: &[&str]) -> Child {
        let mut command = Command::new(env!("CARGO_BIN_EXE_spool"));
        self.set(&mut command, dir, args);
        command.spawn().unwrap()
    }

    fn json(&self, dir: &str, args: &[&str]) -> Value {
        end(self.start(dir, args))
    }

    fn log(&self) -> Vec<String> {
        let log = fs::read_to_string(self.path("log")).unwrap_or_default();
        log.lines().map(str::to_owned).collect()
    }

    /// Keeps a core busy, as another Spool program would.
    fn hold(&self, core: &str) -> File {
        let dir = self.path("cache/spool/cores");
        fs::create_dir_all(&dir).unwrap();
        let core = File::create(dir.join(core)).unwrap();
        core.lock().unwrap();
        core
    }
}

fn end(child: Child) -> Value {
    let out = child.wait_with_output().unwrap();
    let told = String::from_utf8(out.stderr).unwrap();
    assert!(out.status.success(), "{told}");
    let mut said: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{told}"));
    said["told"] = json!(told);
    said
}

fn until(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(20), "no {what}");
        thread::sleep(Duration::from_millis(20));
    }
}

/// The priority of this very test, which everything it starts inherits.
fn nice() -> i32 {
    let out = Command::new("perl")
        .args(["-e", "print getpriority 0, 0"])
        .output();
    let out = String::from_utf8(out.unwrap().stdout).unwrap();
    out.trim().parse().unwrap()
}

#[test]
fn all_programs_together_use_the_cores_a_person_allows() {
    let place = Place::new();
    let said = place.json("pool", &["compute", "--cores", "1"]);
    assert_eq!(said["spool"]["cores_allowed"], 1);
    let both = [0, 1].map(|_| place.start("app", &["check", "--all"]));
    for child in both {
        assert_eq!(end(child)["ran"], 2);
    }
    let start = format!("check 1 {}", nice().max(5));
    let one_by_one = [&*start, "end"].repeat(4);
    assert_eq!(place.log(), one_by_one, "each waited for the one before");
}

#[test]
fn a_check_with_its_own_number_of_cores_waits_for_nobody() {
    let place = Place::new();
    place.json("pool", &["compute", "--cores", "1"]);
    let core = place.hold("0");
    let waits = place.start("app", &["check", "--all"]);
    let spool = || place.json("pool", &["compute"])["spool"].clone();
    until("waiting check", || spool()["work_waits"] == true);
    assert_eq!(spool()["cores_in_use"], 1);
    assert!(place.log().is_empty());
    let own = place.json("app", &["check", "--all", "--jobs", "2"]);
    assert_eq!(own["ran"], 2);
    let ran = place.log().len();
    assert_eq!(ran, 4, "the other one still waits");
    drop(core);
    let waits = end(waits);
    assert_eq!(waits["ran"], 2);
    // Whoever started it did not have to take the silence for a hang.
    let others = "Other checks here use 1 of 1 cores.";
    let told = [&waits, &own].map(|said| said["told"].as_str().unwrap().contains(others));
    assert_eq!(told, [true, false]);
    assert_eq!(
        spool(),
        json!({"cores_in_use":0,"cores_allowed":1,"work_waits":false,
        "cores_left":std::thread::available_parallelism().unwrap().get() - 1})
    );
}

#[test]
fn a_check_in_a_terminal_or_in_ci_keeps_its_priority_and_does_not_wait() {
    let place = Place::new();
    place.json("pool", &["compute", "--cores", "1"]);
    let _core = place.hold("0");
    let mut ci = Command::new(env!("CARGO_BIN_EXE_spool"));
    place.set(&mut ci, "app", &["check", "--all"]);
    assert_eq!(end(ci.env("CI", "true").spawn().unwrap())["ran"], 2);
    let mut terminal = Command::new("/usr/bin/env");
    let script = "import pty, sys; pty.spawn(sys.argv[1:])";
    let spool = env!("CARGO_BIN_EXE_spool");
    // The stand-in for Python is only for Spool.
    let python = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|dir| dir.join("python3"))
        .find(|path| path.is_file())
        .unwrap();
    let args = [
        python.to_str().unwrap(),
        "-c",
        script,
        spool,
        "check",
        "--all",
    ];
    place.set(&mut terminal, "app", &args);
    let out = terminal.output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let log = place.log();
    let start = log.iter().filter(|line| line.starts_with("check"));
    let same = start.filter(|line| line.ends_with(&format!(" {}", nice())));
    assert_eq!(same.count(), 4, "{log:?}");
}

#[test]
fn a_job_that_waits_for_cores_does_not_keep_its_agent() {
    let place = Place::new();
    place.json("pool", &["compute", "--cores", "1"]);
    let core = place.hold("0");
    for id in ["one", "two"] {
        place.json("pool", &["queue", "add", "job.json", "--id", id]);
    }
    let work = ["queue", "work", "--all-in", "--allow-sleep", "--jobs", "2"];
    let shift = place.start("pool", &work);
    let status = |id: &str| place.json("pool", &["queue", "status", id])["status"].clone();
    // The only agent takes one job at a time.
    until("second job", || {
        ["one", "two"].iter().all(|id| status(id) == "running")
    });
    assert!(place.log().is_empty());
    drop(core);
    end(shift);
    assert_eq!([status("one"), status("two")], ["verified", "verified"]);
    let nice = nice().max(5);
    let mut log = place.log();
    log.sort();
    let check = format!("check 1 {nice}");
    let worker = format!("worker  {nice}");
    assert_eq!(log, [&*check, &check, &check, &check, &worker, &worker]);
}

#[test]
fn zero_given_cores_does_not_make_ci_wait_for_shared_cores() {
    let place = Place::new();
    place.json("pool", &["compute", "--cores", "1"]);
    let _core = place.hold("0");
    let mut ci = Command::new(env!("CARGO_BIN_EXE_spool"));
    place.set(&mut ci, "app", &["check", "--all"]);
    let mut child = ci
        .env("CI", "true")
        .env("SPOOL_CORES", "0")
        .spawn()
        .unwrap();
    let start = Instant::now();
    let done = loop {
        if child.try_wait().unwrap().is_some() {
            break true;
        }
        if start.elapsed() > Duration::from_secs(5) {
            let _ = child.kill();
            break false;
        }
        thread::sleep(Duration::from_millis(20));
    };
    assert!(done, "CI check with SPOOL_CORES=0 waited for shared cores");
    assert_eq!(end(child)["ran"], 2);
}

#[test]
fn falsy_ci_env_still_gives_way_and_waits_for_shared_cores() {
    let place = Place::new();
    place.json("pool", &["compute", "--cores", "1"]);
    let core = place.hold("0");
    let mut check = Command::new(env!("CARGO_BIN_EXE_spool"));
    place.set(&mut check, "app", &["check", "--all"]);
    let waits = check.env("CI", "false").spawn().unwrap();
    let spool = || place.json("pool", &["compute"])["spool"].clone();
    until("waiting check", || spool()["work_waits"] == true);
    assert!(place.log().is_empty());
    drop(core);
    assert_eq!(end(waits)["ran"], 2);
    let start = format!("check 1 {}", nice().max(5));
    assert_eq!(place.log(), [&*start, "end", &*start, "end"]);
}

#[test]
fn non_unicode_ci_env_keeps_priority_and_does_not_wait() {
    let place = Place::new();
    place.json("pool", &["compute", "--cores", "1"]);
    let _core = place.hold("0");
    let mut ci = Command::new(env!("CARGO_BIN_EXE_spool"));
    place.set(&mut ci, "app", &["check", "--all"]);
    let mut child = ci.env("CI", OsStr::from_bytes(b"\xff")).spawn().unwrap();
    let start = Instant::now();
    let done = loop {
        if child.try_wait().unwrap().is_some() {
            break true;
        }
        if start.elapsed() > Duration::from_secs(5) {
            let _ = child.kill();
            break false;
        }
        thread::sleep(Duration::from_millis(20));
    };
    assert!(done, "non-Unicode CI check waited for shared cores");
    assert_eq!(end(child)["ran"], 2);
    let log = place.log();
    let start = log.iter().filter(|line| line.starts_with("check"));
    let same = start.filter(|line| line.ends_with(&format!(" {}", nice())));
    assert_eq!(same.count(), 2, "{log:?}");
}

#[test]
fn waiting_check_tells_how_to_skip_the_wait_or_raise_the_limit() {
    let place = Place::new();
    place.json("pool", &["compute", "--cores", "1"]);
    let core = place.hold("0");
    let waits = place.start("app", &["check", "--all"]);
    let spool = || place.json("pool", &["compute"])["spool"].clone();
    until("waiting check", || spool()["work_waits"] == true);
    drop(core);
    let waits = end(waits);
    let told = waits["told"].as_str().unwrap();
    assert!(told.contains("--jobs"), "{told}");
    assert!(told.contains("spool compute --cores"), "{told}");
}

#[test]
fn a_single_check_only_creates_the_core_locks_it_needs() {
    let place = Place::new();
    fs::remove_file(place.path("app/b.txt")).unwrap();
    let all = std::thread::available_parallelism().unwrap().get();
    place.json("pool", &["compute", "--cores", &all.to_string()]);
    assert_eq!(place.json("app", &["check", "--all"])["ran"], 1);
    let locks = fs::read_dir(place.path("cache/spool/cores"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .filter(|name| name != "door")
        .count();
    assert!(
        locks <= all.div_ceil(2),
        "created {locks} core lock files for {all} allowed cores"
    );
}

#[test]
fn a_broken_core_limit_uses_only_one_core() {
    let place = Place::new();
    place.json("pool", &["compute", "--cores", "1"]);

    fn cores_file(dir: &Path) -> Option<PathBuf> {
        for entry in fs::read_dir(dir).ok()?.flatten() {
            let path = entry.path();
            if path.file_name() == Some(OsStr::new("cores.json")) {
                return Some(path);
            }
            if path.is_dir() {
                if let Some(found) = cores_file(&path) {
                    return Some(found);
                }
            }
        }
        None
    }

    let file = cores_file(place.0.path()).unwrap();
    fs::write(file, "{").unwrap();
    let said = place.json("pool", &["compute"]);
    assert_eq!(said["spool"]["cores_allowed"], 1);
}

#[test]
fn a_check_hears_only_the_cores_set_aside_for_it() {
    let place = Place::new();
    let all = std::thread::available_parallelism().unwrap().get();
    place.json("pool", &["compute", "--cores", &all.to_string()]);
    let file = place.path("app/checks.json");
    let mut checks: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    checks["groups"][0]["cores"] = json!(all);
    fs::write(&file, checks.to_string()).unwrap();
    assert_eq!(place.json("app", &["check", "--all"])["ran"], 2);
    let start = format!("check {} {}", all.div_ceil(2), nice().max(5));
    let log = place.log();
    let starts: Vec<_> = log
        .iter()
        .filter(|line| line.starts_with("check"))
        .collect();
    assert_eq!(starts.len(), 2);
    assert!(starts.iter().all(|line| *line == &start), "{log:?}");
}

#[test]
fn padded_given_cores_keeps_priority_and_does_not_wait() {
    let place = Place::new();
    place.json("pool", &["compute", "--cores", "1"]);
    let _core = place.hold("0");
    let mut check = Command::new(env!("CARGO_BIN_EXE_spool"));
    place.set(&mut check, "app", &["check", "--all"]);
    let mut child = check.env("SPOOL_CORES", " 2 ").spawn().unwrap();
    let start = Instant::now();
    let done = loop {
        if child.try_wait().unwrap().is_some() {
            break true;
        }
        if start.elapsed() > Duration::from_secs(5) {
            let _ = child.kill();
            break false;
        }
        thread::sleep(Duration::from_millis(20));
    };
    assert!(
        done,
        "check with padded SPOOL_CORES waited for shared cores"
    );
    assert_eq!(end(child)["ran"], 2);
    let log = place.log();
    let start = log.iter().filter(|line| line.starts_with("check"));
    let same = start.filter(|line| line.ends_with(&format!(" {}", nice())));
    assert_eq!(same.count(), 2, "{log:?}");
}
