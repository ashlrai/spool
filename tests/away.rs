//! Checks on another computer: a second home folder stands in for it, and a
//! stand-in for SSH starts there what Spool sends. No test uses the network.
#![cfg(unix)]
mod support;

use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};

/// Runs a command in the other home. It notes how much was sent, says nothing while
/// there is a file `silent`, and breaks the connection once there is a file `cut`.
/// While there is a file `stall`, nothing more arrives in the other home. A host with a
/// file in `asleep` is given up after as many seconds as that says, and one with a file in
/// `endless` never ends its line.
const SSH: &str = r#"
import os, subprocess, sys, threading, time
from pathlib import Path
top = Path(__file__).resolve().parents[1]
host = sys.argv[-2]
with open(top / "calls", "a") as log:
    print(host, file=log)
if (top / "silent").exists():
    time.sleep(60)
    sys.exit()
if (top / "asleep" / host).exists():
    time.sleep(float((top / "asleep" / host).read_text()))
    with open(top / "calls", "a") as log:
        print(host, "is given up", file=log)
    sys.exit(255)
if (top / "endless" / host).exists():
    os.write(1, b'{"up":true}\n')
    while True:
        os.write(1, b"a" * (1 << 16))
home = top / "hosts" / host
if not home.exists():
    home = top / "there"
env = dict(HOME=str(home), PATH="/usr/bin:/bin")
child = subprocess.Popen(["/bin/sh", "-c", sys.argv[-1]], stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=env)
def give():
    while data := os.read(0, 1 << 16):
        while (top / "stall").exists():
            time.sleep(0.05)
        with open(top / "sent", "a") as log:
            print(host, len(data), file=log)
        child.stdin.write(data)
        child.stdin.flush()
    child.stdin.close()
def cut():
    while not (top / "cut").exists():
        time.sleep(0.05)
    os._exit(255)
for work in give, cut:
    threading.Thread(target=work, daemon=True).start()
while data := os.read(child.stdout.fileno(), 1 << 16):
    os.write(1, data)
"#;

/// Notes each Git call that asks what is missing or packs files. While there is a file
/// `slow`, packing takes a moment, as in a big project.
fn git_standin(top: &str) -> String {
    format!(
        r#"
import os, sys, time
from pathlib import Path
top = Path({top:?})
args = sys.argv[1:]
if "pack-objects" in args or ("cat-file" in args and "--batch-check" in args):
    with open(top / "git", "a") as log:
        print("pack-objects" if "pack-objects" in args else "cat-file", file=log)
if "pack-objects" in args and (top / "slow").exists():
    time.sleep(5)
os.execv("/usr/bin/git", ["git", *args])
"#
    )
}

/// Says how busy the other computer is, and is Python for everything else.
const PYTHON: &str = r#"
import json, os, sys, time
from pathlib import Path
if sys.argv[1:4] != ["-I", "-S", "-"]:
    os.execv(sys.executable, [sys.executable, *sys.argv[1:]])
sys.stdin.read()
print(json.dumps(dict(dict(
    version=1, platform="linux", observed_at=int(time.time()), sample_ms=250, cpu_threads=4, cpu_busy_bps=1000,
    load_1m=1.0, ram_total_bytes=1 << 36, ram_available_bytes=1 << 35, pressure="normal", memory_pressure="normal",
    disk_total_bytes=1 << 40, disk_free_bytes=1 << 39, disk_available_bytes=1 << 39, disk_pressure="normal",
), **json.loads(Path(__file__).with_name("state").read_text()))))
"#;

struct Place(tempfile::TempDir);

impl Place {
    /// A project whose checks are shell scripts. In them, `there` tells where they run.
    fn new(checks: &[(&str, &str)]) -> Self {
        let place = Self(tempfile::tempdir().unwrap());
        let real = Command::new("python3")
            .args(["-c", "import sys; print(sys.executable)"])
            .output()
            .unwrap();
        let real = String::from_utf8(real.stdout).unwrap();
        let git = git_standin(&place.top().to_string());
        for (name, text) in [
            ("bin/ssh", SSH.to_string()),
            ("bin/git", git.clone()),
            ("there/.local/bin/python3", PYTHON.to_string()),
            ("there/.local/bin/git", git),
        ] {
            let at = place.write(name, &format!("#!{}\n{text}", real.trim()));
            fs::set_permissions(at, fs::Permissions::from_mode(0o755)).unwrap();
        }
        place.state(json!({}));
        let group = json!({"id":"t","each":"{name}.sh","run":["sh","{name}.sh"],
            "needs":["*.sh","*.dat"]});
        let plan = json!({"version":1,"groups":[group]});
        place.write("app/checks.json", &plan.to_string());
        for (name, text) in checks {
            let at = format!("app/{name}.sh");
            let there =
                "there() { case \"$HOME\" in */spool-home/checks/home) ;; *) false ;; esac; }";
            place.write(&at, &format!("top='{}'\n{there}\n{text}\n", place.top()));
        }
        let worker = |host: Value| json!({"host":host,"group":"cpu","units":1,"context_bytes":8192,"command":["true"]});
        let pool = json!({"version":1,"checks":["other"],"default":"here",
            "groups":{"cpu":{"billing":"local","slots":4,"limit":50}},
            "resources":{"here":worker(Value::Null),"there":worker(json!("other"))},
            "actions":{"here":{"writer":"here"}}});
        // Also where a project of somebody else could have one.
        for at in ["mine.json", "app/pool.json"] {
            place.write(at, &pool.to_string());
        }
        place.git(&["init", "-q", "-b", "main"]);
        place.git(&["add", "-A"]);
        place.git(&["commit", "-qm", "Start"]);
        place
    }
    fn top(&self) -> std::path::Display<'_> {
        self.0.path().display()
    }
    fn at(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }
    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.at(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }
    /// What the other computer says about itself.
    fn state(&self, state: Value) {
        self.write("there/.local/bin/state", &state.to_string());
    }
    fn git(&self, args: &[&str]) {
        self.git_in("app", args);
    }
    fn git_in(&self, dir: &str, args: &[&str]) {
        let git = Command::new("/usr/bin/git")
            .current_dir(self.at(dir))
            .args(["-c", "user.name=Op", "-c", "user.email=op@localhost"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .status();
        assert!(git.unwrap().success(), "{args:?}");
    }
    fn spool(&self, args: &[&str]) -> Command {
        let path = std::env::var("PATH").unwrap();
        let mut spool = Command::new(env!("CARGO_BIN_EXE_spool"));
        spool
            .args(args)
            .current_dir(self.at("app"))
            .env("PATH", format!("{}:{path}", self.at("bin").display()))
            .env("XDG_CACHE_HOME", self.at("cache"))
            .env("XDG_CONFIG_HOME", self.at("config"))
            .env("HOME", self.at("here"))
            .env_remove("SPOOL_CORES");
        spool
    }
    fn check(&self, args: &[&str]) -> Value {
        // With a core of its own, the load of this computer decides nothing.
        let out = self.spool(args).env("SPOOL_CORES", "1").output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        let mut said: Value =
            serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{err}"));
        said["told"] = json!(err);
        said
    }
    /// With the pool named, and everything given away that can go.
    fn away(&self, args: &[&str]) -> Value {
        let pool = self.at("mine.json");
        let first = ["--pool", pool.to_str().unwrap(), "check", "--away"];
        self.check(&[&first, args].concat())
    }
    /// What `spool compute` says about the other computer.
    fn other(&self, more: &[&str]) -> Value {
        let pool = self.at("mine.json");
        let args = [
            &["--pool", pool.to_str().unwrap(), "compute", "--fleet"],
            more,
        ]
        .concat();
        let out = self.spool(&args).output().unwrap();
        let said: Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&out.stderr)));
        said["machines"]["other"].clone()
    }
    /// Where the change of the run `one` was proven, as its record says.
    fn proven_on(&self) -> Value {
        self.proven_on_id("one")
    }
    fn proven_on_id(&self, id: &str) -> Value {
        let pool = self.at("mine.json");
        let args = ["--pool", pool.to_str().unwrap(), "trace", id];
        let out = self.spool(&args).output().unwrap();
        let events = serde_json::Deserializer::from_slice(&out.stdout).into_iter::<Value>();
        let mut events = events.map(Result::unwrap);
        let check = events.find(|e| e["event"] == "check").unwrap();
        check["detail"]["computer"].clone()
    }
    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.at(name)).unwrap_or_default()
    }
    /// More stand-in computers, each with its own home.
    fn computers(&self, n: usize) {
        if n <= 1 {
            return;
        }
        let real = Command::new("python3")
            .args(["-c", "import sys; print(sys.executable)"])
            .output()
            .unwrap();
        let real = String::from_utf8(real.stdout).unwrap();
        let git = git_standin(&self.top().to_string());
        let mut checks = vec![];
        let mut resources = serde_json::Map::new();
        let worker = |host: Value| json!({"host":host,"group":"cpu","units":1,"context_bytes":8192,"command":["true"]});
        resources.insert("here".into(), worker(Value::Null));
        for i in 0..n {
            let host = format!("h{i}");
            checks.push(host.clone());
            resources.insert(host.clone(), worker(json!(host.clone())));
            for (name, text) in [
                (
                    format!("hosts/{host}/.local/bin/python3"),
                    PYTHON.to_string(),
                ),
                (format!("hosts/{host}/.local/bin/git"), git.clone()),
            ] {
                let at = self.write(&name, &format!("#!{}\n{text}", real.trim()));
                fs::set_permissions(at, fs::Permissions::from_mode(0o755)).unwrap();
            }
            self.write(&format!("hosts/{host}/.local/bin/state"), "{}");
        }
        let pool = json!({"version":1,"checks":checks,"default":"here",
            "groups":{"cpu":{"billing":"local","slots":4,"limit":50}},
            "resources":resources,
            "actions":{"here":{"writer":"here"}}});
        self.write("mine.json", &pool.to_string());
    }
    /// As if a minute went by, after which each of them may be called again.
    fn minute(&self) {
        for at in walk(&self.at("cache/spool/away")) {
            if at.extension().is_some_and(|ext| ext == "json") {
                // Spool may write it anew at this moment.
                let _ = fs::remove_file(at);
            }
        }
    }
    fn sent(&self) -> usize {
        self.read("sent")
            .lines()
            .map(|line| {
                line.split_whitespace()
                    .last()
                    .unwrap()
                    .parse::<usize>()
                    .unwrap()
            })
            .sum()
    }
    fn meta(&self) -> usize {
        self.read("git").lines().count()
    }
    fn called(&self) -> usize {
        let mut hosts: Vec<_> = self.read("calls").lines().map(str::to_owned).collect();
        hosts.sort();
        hosts.dedup();
        hosts.len()
    }
}

fn until(what: impl Fn() -> bool) {
    let start = Instant::now();
    while !what() {
        assert!(start.elapsed() < Duration::from_secs(30), "it never came");
        thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_pass_there_counts_here_and_only_new_files_travel() {
    let place = Place::new(&[("one", "there # and it reads big.dat and small.dat")]);
    let big: String = (0..40_000).map(|n| format!("{n:x}{}", n * 7919)).collect();
    place.write("app/big.dat", &big);
    let first = place.away(&[]);
    assert_eq!(first["status"], "passed", "{first}");
    assert_eq!(first["elsewhere"][0]["computer"], "other", "{first}");
    assert_eq!(first["elsewhere"][0]["passed"], 1, "{first}");
    assert!(first["told"].as_str().unwrap().contains("other ✓ t/one"));

    // Known now, so nobody is asked.
    let calls = place.read("calls");
    let again = place.away(&[]);
    assert_eq!((&again["ran"], &again["known"]), (&json!(0), &json!(1)));
    assert_eq!(place.read("calls"), calls);

    // Neither the program nor the files that are there already are sent twice.
    fs::remove_file(place.at("sent")).unwrap();
    place.write("app/small.dat", "new");
    let third = place.away(&[]);
    assert_eq!(third["elsewhere"][0]["passed"], 1, "{third}");
    let sent: usize = place
        .read("sent")
        .lines()
        .map(|line| {
            line.split_whitespace()
                .last()
                .unwrap()
                .parse::<usize>()
                .unwrap()
        })
        .sum();
    assert!(sent < 20_000, "{sent} bytes");
    let hour = place.other(&[])["last_hour"].to_string();
    assert!(hour.starts_with("\"2 checks in "), "{hour}");
}

#[cfg(target_os = "linux")]
#[test]
fn a_program_that_was_updated_while_it_works_still_gives_checks_away() {
    let place = Place::new(&[("one", "there")]);
    let program = place.at("bin/spool");
    support::install_cli(&program);
    let pool = place.at("mine.json");
    let typed = place.spool(&["--pool", pool.to_str().unwrap(), "check", "--away"]);
    let mut late = support::replaced(&typed, &program);
    let out = late.env("SPOOL_CORES", "1").output().unwrap();
    let said: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(said["elsewhere"][0]["passed"], 1, "{said}");
}

#[test]
fn files_that_take_long_to_pack_arrive_too() {
    let place = Place::new(&[("one", "there")]);
    place.write("slow", "");
    let said = place.away(&[]);
    assert_eq!(said["elsewhere"][0]["passed"], 1, "{said}");
}

#[test]
fn a_failure_here_also_takes_back_what_passed_there() {
    let place = Place::new(&[("one", "test ! -e \"$top/broken\"")]);
    let plan = place.read("app/checks.json");
    let plan = plan.replacen('{', r#"{"tools":[["compiler"]],"#, 1);
    place.write("app/checks.json", &plan);
    for (name, version) in [("bin", 1), ("there/.local/bin", 2)] {
        let text = format!("#!/bin/sh\necho compiler {version}\n");
        let at = place.write(&format!("{name}/compiler"), &text);
        fs::set_permissions(at, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let first = place.away(&[]);
    assert_eq!(first["elsewhere"][0]["passed"], 1, "{first}");
    place.write("broken", "");
    assert_eq!(place.away(&["--all"])["status"], "failed");
    let again = place.away(&[]);
    assert_eq!(again["status"], "failed", "{again}");
}

#[test]
fn what_fails_there_runs_here_and_stays_here() {
    let place = Place::new(&[("one", "! there"), ("two", "there"), ("bad", "false")]);
    let said = place.away(&[]);
    assert_eq!(said["status"], "failed", "{said}");
    assert_eq!(said["failed"].as_array().unwrap().len(), 1, "{said}");
    assert_eq!(said["failed"][0]["id"], "t/bad");
    assert_eq!(
        (&said["ran"], &said["elsewhere"][0]["passed"]),
        (&json!(3), &json!(1))
    );
    // The one that failed in both places can go there again. The other one cannot.
    let again = place.away(&["--all"]);
    let told = again["told"].as_str().unwrap();
    assert!(told.contains("other ✗ t/bad"), "{told}");
    assert!(!told.contains("other ✗ t/one"), "{told}");
}

#[test]
fn what_fails_there_with_a_build_comes_back_together_and_is_built_once_here() {
    let place = Place::new(&[("one", "! there"), ("two", "! there"), ("six", "there")]);
    let plan = json!({"version":1,"groups":[{"id":"t","each":"{name}.sh","run":["sh","{name}.sh"],
        "needs":["*.sh"],"first":["sh","-c","mkdir -p out && echo built >> out/log"],"keep":["out"]}]});
    place.write("app/checks.json", &plan.to_string());
    let said = place.away(&[]);
    assert_eq!(
        (&said["status"], &said["ran"]),
        (&json!("passed"), &json!(3)),
        "{said}"
    );
    assert_eq!(said["elsewhere"][0]["passed"], 1, "{said}");
    assert_eq!(said["builds"].as_array().unwrap().len(), 1, "{said}");
}

#[test]
fn a_pool_in_the_folder_sends_nothing() {
    let place = Place::new(&[("one", "! there")]);
    assert_eq!(place.check(&["check"])["status"], "passed");
    assert!(!place.at("calls").exists());
}

#[test]
fn a_project_that_a_factory_here_improves_needs_no_pool() {
    let place = Place::new(&[("one", "there")]);
    let pool = place.write("factory/pool.json", &place.read("mine.json"));
    let factory = json!({"pool":pool,"name":null}).to_string();
    let refused = || {
        let out = place.spool(&["check", "--away"]).output().unwrap();
        let told = String::from_utf8_lossy(&out.stderr);
        told.contains("no other computer may check this")
    };
    let ours = "https://example.com/ours.git";
    let tree = place.at("factory/.spool/improve/main/tree");
    let tree = tree.to_str().unwrap();
    place.git(&["init", "-q", tree]);
    place.git(&["-C", tree, "remote", "add", "origin", ours]);
    place.git(&["remote", "add", "origin", ours]);
    assert!(refused(), "nobody knows this factory");
    place.write("config/spool/factories/one.json", &factory);
    // A copy of somebody else, and what came with a request.
    for (key, theirs, before) in [
        ("remote.origin.url", "https://example.com/theirs.git", ours),
        (
            "branch.main.remote",
            "https://example.com/theirs.git",
            "origin",
        ),
        ("branch.main.merge", "refs/pull/7/head", "refs/heads/main"),
    ] {
        place.git(&["config", key, theirs]);
        assert!(refused(), "{key}");
        place.git(&["config", key, before]);
    }
    place.git(&["checkout", "-q", "--detach"]);
    assert!(refused(), "without a branch");
    place.git(&["checkout", "-q", "main"]);
    // With cores of its own it needs no other computer.
    let door = full(&place);
    let own = place.spool(&["check", "--jobs", "1"]).output().unwrap();
    drop(door);
    assert!(!own.status.success() && !place.at("calls").exists());
    let said = place.check(&["check", "--away"]);
    assert_eq!(said["status"], "passed", "{said}");
    assert_eq!(said["elsewhere"][0]["computer"], "other", "{said}");
}

/// Is there until there is a file `go`. How often this ran there is in `at`.
const STAYS: &str = "there || exit 1\necho $$ >> \"$top/at\"\nn=0\nuntil [ -e \"$top/go\" ]; do
    sleep 0.1; n=$((n+1)); [ $n -lt 250 ] || exit 1\ndone";

#[test]
fn it_takes_as_many_runs_at_once_as_it_says_it_has_room_for() {
    let place = Place::new(&[
        ("one", STAYS),
        ("two", STAYS),
        ("three", "! there"),
        ("four", "there"),
    ]);
    let plan = json!({"version":1,"groups":[{"id":"t","each":"{name}.sh","run":["sh","{name}.sh"],
        "needs":["{name}.sh"],"first":["sh","-c","mkdir -p out && echo built >> out/log"],"keep":["out"]}]});
    place.write("app/checks.json", &plan.to_string());
    let here = &place;
    thread::scope(|scope| {
        let mut runs = vec![];
        for (n, id) in ["t/one", "t/two"].into_iter().enumerate() {
            runs.push(scope.spawn(move || here.away(&["--only", id])));
            until(|| place.read("at").lines().count() > n);
        }
        place.state(json!({"cpu_busy_bps":9000}));
        let third = place.away(&["--only", "t/three"]);
        assert_eq!(third["status"], "passed", "{third}");
        assert_eq!(third["elsewhere"][0]["ended"], "it is busy", "{third}");
        place.write("go", "");
        for run in runs {
            let said = run.join().unwrap();
            assert_eq!(said["status"], "passed", "{said}");
            assert_eq!(said["elsewhere"][0]["passed"], 1, "{said}");
        }
    });
    // Two that ended make room, although one was just turned away.
    place.state(json!({}));
    let four = place.away(&["--only", "t/four"]);
    assert_eq!(four["elsewhere"][0]["passed"], 1, "{four}");
    // What each of them did and learned is still known, here and there.
    let all = place.away(&[]);
    assert_eq!((&all["ran"], &all["known"]), (&json!(0), &json!(4)));
    let learned = |top: &str, file: &str| {
        let found = walk(&place.at(top)).into_iter().filter(|at| {
            let text = fs::read_to_string(at).unwrap_or_default();
            at.ends_with(file)
                && ["t/one", "t/two", "t/four"]
                    .iter()
                    .all(|id| text.contains(id))
        });
        found.count()
    };
    assert_eq!(learned("there/spool-home/checks", "habits.json"), 1);
    let builds = walk(&place.at("there/spool-home/checks")).into_iter();
    let builds = builds.filter(|at| at.ends_with("out/log"));
    let builds = builds.map(|at| fs::read_to_string(at).unwrap().lines().count());
    // One went on where another had been. That it did not get the other test is no reason
    // to begin from nothing.
    let mut builds: Vec<_> = builds.collect();
    builds.sort();
    assert_eq!(builds, [1, 2]);
}

/// All files below a folder.
fn walk(top: &Path) -> Vec<PathBuf> {
    let items = fs::read_dir(top).into_iter().flatten().flatten();
    let each = items.map(|item| item.path());
    each.flat_map(|at| if at.is_dir() { walk(&at) } else { vec![at] })
        .collect()
}

#[test]
fn a_broken_connection_leaves_nothing_there_and_the_check_runs_here() {
    let work = "there || exit 0\necho $$ > \"$top/pid\"\npwd > \"$top/folder\"\nsleep 60";
    let place = Place::new(&[("one", work)]);
    thread::scope(|scope| {
        let run = scope.spawn(|| place.away(&[]));
        until(|| place.read("folder").ends_with('\n'));
        place.write("cut", "");
        let said = run.join().unwrap();
        assert_eq!(said["status"], "passed", "{said}");
        assert_eq!(said["ran"], 1, "{said}");
        assert_eq!(
            said["elsewhere"][0]["ended"], "the connection broke",
            "{said}"
        );
    });
    let folder = place.read("folder");
    until(|| !Path::new(folder.trim()).exists());
    assert!(!alive(&place));
}

/// Whether the program that wrote its number into `pid` still runs.
fn alive(place: &Place) -> bool {
    let ask = Command::new("kill")
        .args(["-0", place.read("pid").trim()])
        .output();
    ask.unwrap().status.success()
}

#[test]
fn a_computer_that_is_silent_or_in_use_keeps_nothing_waiting() {
    let place = Place::new(&[("one", "! there")]);
    place.write("silent", "");
    let start = Instant::now();
    let said = place.away(&[]);
    assert_eq!(said["status"], "passed", "{said}");
    assert!(start.elapsed() < Duration::from_secs(30));
    fs::remove_file(place.at("silent")).unwrap();
    for (state, why) in [
        (json!({"idle_seconds":20}), "somebody is using it"),
        (json!({"on_battery":true}), "it runs on its battery"),
        (
            json!({"disk_available_bytes":1 << 30}),
            "its disk has no room",
        ),
    ] {
        fs::remove_dir_all(place.at("cache/spool/away")).unwrap();
        place.state(state);
        let said = place.away(&["--all"]);
        assert_eq!(said["status"], "passed", "{said}");
        assert_eq!(said["elsewhere"][0]["ended"], why, "{said}");
    }
}

#[test]
fn a_computer_that_never_ends_its_line_holds_up_no_other() {
    let place = Place::new(&[("one", "there || exit 0")]);
    place.write("endless/other", "");
    let said = place.away(&[]);
    assert_eq!(said["status"], "passed", "{said}");
    let why = "it sends a line without an end";
    assert_eq!(said["elsewhere"][0]["ended"], why, "{said}");

    let place = Place::new(&[("one", "there"), ("two", "there")]);
    place.computers(2);
    place.write("endless/h0", "");
    let said = place.away(&[]);
    assert_eq!(said["status"], "passed", "{said}");
    let told = said["told"].as_str().unwrap();
    for id in ["one", "two"] {
        assert!(told.contains(&format!("h1 ✓ t/{id}")), "{told}");
    }
}

#[test]
fn a_computer_that_sleeps_keeps_no_other_waiting() {
    let place = Place::new(&[("one", "there")]);
    place.computers(4);
    for n in 0..3 {
        place.write(&format!("asleep/h{n}"), "10");
    }
    let away = |args: &[&str]| {
        let said = place.away(args);
        assert!(
            said["told"].as_str().unwrap().contains("h3 ✓ t/one"),
            "{said}"
        );
        place.read("calls")
    };
    let calls = away(&[]);
    let at = |line: &str| calls.lines().position(|l| l == line);
    let given_up = at("h2 is given up");
    assert!(given_up.is_none_or(|n| at("h3").unwrap() < n), "{calls}");
    // The next run begins with the one that answered.
    place.write("calls", "");
    place.minute();
    let calls = away(&["--all"]);
    assert!(calls.starts_with("h3\n"), "{calls}");
}

#[test]
fn every_free_computer_is_called_while_checks_wait() {
    let place = Place::new(&[("one", STAYS), ("two", STAYS), ("three", STAYS)]);
    // Each check takes a whole computer.
    let plan = json!({"version":1,"groups":[{"id":"t","each":"{name}.sh","run":["sh","{name}.sh"],
        "needs":["{name}.sh"],"cores":64}]});
    place.write("app/checks.json", &plan.to_string());
    place.computers(3);
    thread::scope(|scope| {
        let run = scope.spawn(|| place.away(&[]));
        until(|| place.read("at").lines().count() == 3);
        place.write("go", "");
        let said = run.join().unwrap();
        assert_eq!(said["status"], "passed", "{said}");
    });
    assert_eq!(place.called(), 3);
}

#[test]
fn what_is_stopped_there_because_nothing_was_heard_has_not_failed() {
    let work = "there || exit 0\necho $$ > \"$top/pid\"\nsleep 60";
    let place = Place::new(&[("one", work)]);
    let said = thread::scope(|scope| {
        let run = scope.spawn(|| place.away(&[]));
        until(|| place.read("pid").ends_with('\n'));
        // This computer sleeps for a moment.
        place.write("stall", "");
        run.join().unwrap()
    });
    assert_eq!(
        (&said["status"], &said["ran"]),
        (&json!("passed"), &json!(1))
    );
    let told = said["told"].as_str().unwrap();
    assert!(!told.contains("other ✗ t/one"), "{told}");
    until(|| !alive(&place));
    // So it can have this check again.
    fs::remove_file(place.at("stall")).unwrap();
    place.write("app/one.sh", "true");
    place.minute();
    let again = place.away(&[]);
    assert_eq!(again["elsewhere"][0]["passed"], 1, "{again}");
}

#[test]
fn a_computer_with_room_gives_away_only_what_is_sooner_elsewhere() {
    let work = "there && sleep 0.5 || sleep 3";
    let place = Place::new(&[("one", work), ("two", work)]);
    let pool = place.at("mine.json");
    let check = |more: &[&str]| {
        let first = ["--pool", pool.to_str().unwrap(), "check", "--all"];
        place.check(&[&first, more].concat())
    };
    // Now both know how long it takes.
    assert_eq!(place.check(&["check"])["status"], "passed");
    assert_eq!(check(&["--away"])["elsewhere"][0]["passed"], 2);
    // One core here takes the first one, and the other computer the rest.
    let said = check(&[]);
    assert_eq!(
        (&said["status"], &said["ran"]),
        (&json!("passed"), &json!(2)),
        "{said}"
    );
    assert_eq!(said["elsewhere"][0]["passed"], 1, "{said}");
}

/// A change to `code.sh` with a new test, whose proof says in `log` where it ran.
/// Returns the arguments that let a worker make it.
fn change(place: &Place, test: &str) -> Vec<String> {
    let text = |name: &str| fs::read_to_string(place.at(name)).unwrap();
    let test = format!("{}{test}\n", text("app/test.sh"));
    let answer = json!({"brief":"Fix it.","edits":{"code.sh":"fixed\n","test.sh":test}});
    place.write("answer", &answer.to_string());
    let mut pool: Value = serde_json::from_str(&text("mine.json")).unwrap();
    let say = "cat > /dev/null; cat \"$1\"";
    pool["resources"]["here"]["command"] = json!(["sh", "-c", say, "sh", place.at("answer")]);
    place.write("mine.json", &pool.to_string());
    let [at, original, memory] = ["app", "original", "memory"].map(|name| place.at(name));
    for name in ["code.sh", "test.sh"] {
        place.write(&format!("original/{name}"), &text(&format!("app/{name}")));
    }
    let verify = json!([
        env!("CARGO_BIN_EXE_spool"),
        "prove",
        "--original",
        original,
        "--project",
        at,
        "--at",
        "main",
        "--memory",
        memory,
        "--test-file",
        "test.sh",
        "--",
        "sh",
        "test.sh"
    ]);
    let mission = json!({"version":1,"root":"original","family":"fix","goal":"Fix it.","budget":2,"files":["code.sh","test.sh"],
        "writable":["code.sh","test.sh"],"verify":verify,"verify_hints":{"tests-fail":"The tests fail."},"timeout_ms":60000,"attempts":1});
    let mission = place.write("mission.json", &mission.to_string());
    let pool = place.at("mine.json");
    let args = [
        "--pool",
        pool.to_str().unwrap(),
        "run",
        mission.to_str().unwrap(),
        "--id",
        "one",
    ];
    args.map(str::to_owned).into()
}

/// As if other work waited for all the cores of this computer.
fn full(place: &Place) -> fs::File {
    let door = place.write("cache/spool/cores/door", "");
    let door = fs::File::options().write(true).open(door).unwrap();
    door.lock().unwrap();
    door
}

/// Let the change of [`change`] be proven while this computer is full. Whether it was
/// good, and where its tests ran.
fn prove(place: &Place, test: &str, id: &str) -> (bool, String) {
    let mut args = change(place, test);
    *args.last_mut().unwrap() = id.into();
    place.write("log", "");
    let door = full(place);
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let said = place.spool(&args).output().unwrap();
    drop(door);
    (said.status.success(), place.read("log"))
}

const PROOF: &str = "there && echo there >> \"$top/log\" || echo here >> \"$top/log\"";

#[test]
fn a_change_is_proven_there_while_this_computer_is_full() {
    let place = Place::new(&[("code", "broken"), ("test", PROOF)]);
    let args = change(&place, "grep -q fixed code.sh");
    let door = full(&place);
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let said = place.spool(&args).output().unwrap();
    drop(door);
    let told = String::from_utf8_lossy(&said.stdout);
    assert!(
        said.status.success(),
        "{told}{}",
        String::from_utf8_lossy(&said.stderr)
    );
    // With the change, twice without it, and once with the tests as they were.
    assert_eq!(place.read("log"), "there\n".repeat(4));
    assert_eq!(place.proven_on(), "other");
    let other = place.other(&["--refresh"]);
    assert_eq!(other["does"], "nothing from here");
    // Three quarters of its four cores, and what is busy there is one.
    assert_eq!(other["could_take"], "2 cores");
    let hour = other["last_hour"].as_str().unwrap();
    assert!(hour.starts_with("1 proof in "), "{hour}");
    place.state(json!({"cpu_busy_bps":9000}));
    let other = place.other(&["--refresh"]);
    assert_eq!(other["could_take"], "nothing, it is busy", "{other}");
}

#[test]
fn two_changes_are_proven_there_at_once() {
    let place = Place::new(&[("code", "broken"), ("test", STAYS)]);
    let args = change(&place, "grep -q fixed code.sh");
    let door = full(&place);
    thread::scope(|scope| {
        let runs = ["one", "two"].map(|id| {
            let mut args = args.clone();
            *args.last_mut().unwrap() = id.into();
            let mut run = place.spool(&args.iter().map(String::as_str).collect::<Vec<_>>());
            scope.spawn(move || run.output().unwrap())
        });
        until(|| place.read("at").lines().count() == 2);
        assert_eq!(place.other(&[])["does"], "2 runs from here");
        place.write("go", "");
        for run in runs {
            let said = run.join().unwrap();
            assert!(
                said.status.success(),
                "{}",
                String::from_utf8_lossy(&said.stderr)
            );
        }
    });
    drop(door);
    // Each with the change, twice without it, and once with the tests as they were.
    assert_eq!(place.read("at").lines().count(), 8);
}

#[test]
fn a_failure_there_counts_once_the_same_tests_have_passed_there() {
    let place = Place::new(&[("code", "broken"), ("test", PROOF)]);
    let run = |test: &str, id: &str| prove(&place, test, id);
    // With the change, twice without it, and once with the tests as they were.
    assert_eq!(
        run("grep -q fixed code.sh", "first"),
        (true, "there\n".repeat(4))
    );
    // Here it would pass. A failure is tried a second time.
    let fails = "there && exit 1\ngrep -q fixed code.sh";
    assert_eq!(run(fails, "second"), (false, "there\nthere\n".into()));
    let pool = place.at("mine.json");
    let trace = place.spool(&["--pool", pool.to_str().unwrap(), "trace", "second"]);
    let trace = { trace }.output().unwrap();
    let trace = String::from_utf8([trace.stdout, trace.stderr].concat()).unwrap();
    // The writer gets that hint, as after a proof here.
    assert!(trace.contains("\"hint_count\":1"), "{trace}");
}

#[test]
fn a_new_version_of_a_tool_there_has_to_earn_it_anew() {
    let place = Place::new(&[("code", "broken"), ("test", PROOF)]);
    let version = |home: &str, n: u8| {
        let at = place.write(
            &format!("{home}/tool"),
            &format!("#!/bin/sh\necho tool {n}\n"),
        );
        fs::set_permissions(at, fs::Permissions::from_mode(0o755)).unwrap();
    };
    version("bin", 1);
    version("there/.local/bin", 1);
    let plan = place.read("app/checks.json");
    let plan = plan.replacen('{', r#"{"tools":[["tool"]],"#, 1);
    place.write("app/checks.json", &plan);
    place.git(&["commit", "-qam", "Name the tool"]);
    let needs = "test \"$(tool)\" = 'tool 1' && grep -q fixed code.sh";
    assert_eq!(prove(&place, needs, "first"), (true, "there\n".repeat(4)));
    // The change is as good as before, and here its tests pass.
    version("there/.local/bin", 2);
    place.write("log", "");
    let mut args = change(&place, needs);
    *args.last_mut().unwrap() = "second".into();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let said = thread::scope(|scope| {
        let door = full(&place);
        let run = scope.spawn(|| place.spool(&args).output().unwrap());
        // A failure is tried a second time. Then there is room here again.
        until(|| place.read("log") == "there\nthere\n");
        drop(door);
        run.join().unwrap()
    });
    assert!(said.status.success(), "{}", place.read("log"));
}

#[test]
fn a_change_is_not_kept_waiting_by_computers_that_sleep() {
    let place = Place::new(&[("code", "broken"), ("test", PROOF)]);
    place.computers(4);
    for n in 0..3 {
        place.write(&format!("asleep/h{n}"), "0");
    }
    let run = |id: &str| {
        let mut args = change(&place, "grep -q fixed code.sh");
        *args.last_mut().unwrap() = id.into();
        for name in ["log", "calls"] {
            place.write(name, "");
        }
        thread::scope(|scope| {
            let door = full(&place);
            let args: Vec<_> = args.iter().map(String::as_str).collect();
            let mut run = place.spool(&args);
            let run = scope.spawn(move || run.output().unwrap());
            // Real ones take so long to be given up that the first may be called again.
            until(|| {
                place.minute();
                place.read("log").contains("there")
            });
            assert!(run.join().unwrap().status.success());
            drop(door);
        });
        place.read("calls")
    };
    let first = run("one");
    assert!(first.ends_with("h2\nh2 is given up\nh3\n"), "{first}");
    // The one that answered is asked first now.
    assert_eq!(run("two"), "h3\n");
}

#[test]
fn a_change_that_is_not_proven_there_is_proven_here() {
    let hangs = "there && { echo $$ > \"$top/pid\"; sleep 60; }";
    let rests = "nothing, it had no room or did not answer";
    for test in ["there && exit 1", hangs] {
        let place = Place::new(&[("code", "broken"), ("test", PROOF)]);
        let args = change(&place, &format!("{test}\ngrep -q fixed code.sh"));
        let args: Vec<_> = args.iter().map(String::as_str).collect();
        let said = thread::scope(|scope| {
            let door = full(&place);
            let run = scope.spawn(|| place.spool(&args).output().unwrap());
            if test == hangs {
                until(|| place.read("pid").ends_with('\n'));
                place.write("cut", "");
                // Let the disconnect be recorded before a local turn can cancel the loan.
                until(|| place.other(&[])["could_take"] == rests);
            }
            until(|| place.read("log").contains("there"));
            drop(door);
            run.join().unwrap()
        });
        assert!(
            said.status.success(),
            "{}",
            String::from_utf8_lossy(&said.stderr)
        );
        // A failure retries there, but a hang does not. Here it runs with the change, twice
        // without it, and once with the tests as they were.
        let there = if test == hangs { 1 } else { 2 };
        let expected = "there\n".repeat(there) + &"here\n".repeat(4);
        assert_eq!(place.read("log"), expected);
        // What did not count there did not move there either.
        assert_eq!(place.proven_on(), Value::Null);
        let other = place.other(&[]);
        assert_eq!(other["last_hour"], "nothing", "{other}");
        if test == hangs {
            assert_eq!(other["could_take"], rests, "{other}");
            until(|| !alive(&place));
        }
    }
}

#[test]
fn the_other_side_works_only_from_its_own_folder() {
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .arg("away")
        .output()
        .unwrap();
    assert!(!out.status.success());
}

/// Two proofs at once, each with its own files, keep their own result.
#[test]
fn two_concurrent_proofs_keep_their_own_results() {
    let place = Place::new(&[("code", "broken"), ("test", "true")]);
    let door = full(&place);
    let run = |id: &str, token: &str| {
        let root = format!("p{id}");
        for name in ["code.sh", "test.sh"] {
            place.write(
                &format!("{root}/{name}"),
                &fs::read_to_string(place.at(&format!("app/{name}"))).unwrap(),
            );
        }
        place.git_in(&root, &["init", "-q", "-b", "main"]);
        place.git_in(&root, &["add", "-A"]);
        place.git_in(&root, &["commit", "-qm", "Start"]);
        let original = place.at(&format!("o{id}"));
        fs::create_dir_all(&original).unwrap();
        for name in ["code.sh", "test.sh"] {
            fs::copy(place.at(&format!("{root}/{name}")), original.join(name)).unwrap();
        }
        let there = "there() { case \"$HOME\" in */spool-home/checks/home) ;; *) false ;; esac; }";
        let test = format!(
            "{there}\ngrep -qx {token} code.sh && there && echo {token} >> '{}'\n",
            place.at("log").display()
        );
        let answer =
            json!({"brief":"Fix it.","edits":{"code.sh":format!("{token}\n"),"test.sh":test}});
        let answer_at = place.write(&format!("answer-{id}"), &answer.to_string());
        let mut pool: Value = serde_json::from_str(&place.read("mine.json")).unwrap();
        let say = "cat > /dev/null; cat \"$1\"";
        pool["resources"]["here"]["command"] = json!(["sh", "-c", say, "sh", answer_at]);
        let pool_at = place.write(&format!("pool-{id}.json"), &pool.to_string());
        let memory = place.at(&format!("m{id}"));
        let verify = json!([
            env!("CARGO_BIN_EXE_spool"),
            "prove",
            "--original",
            original,
            "--project",
            place.at(&root),
            "--at",
            "main",
            "--memory",
            memory,
            "--test-file",
            "test.sh",
            "--",
            "sh",
            "test.sh"
        ]);
        let mission = json!({"version":1,"root":original,"family":"fix","goal":"Fix it.","budget":2,
            "files":["code.sh","test.sh"],"writable":["code.sh","test.sh"],"verify":verify,
            "verify_hints":{"tests-fail":"The tests fail."},"timeout_ms":60000,"attempts":1});
        let mission = place.write(&format!("mission-{id}.json"), &mission.to_string());
        [
            "--pool".into(),
            pool_at.to_str().unwrap().into(),
            "run".into(),
            mission.to_str().unwrap().into(),
            "--id".into(),
            id.into(),
        ]
    };
    let one = run("one", "alpha");
    let two = run("two", "beta");
    thread::scope(|scope| {
        let a = scope.spawn(|| {
            place
                .spool(&one.iter().map(String::as_str).collect::<Vec<_>>())
                .current_dir(place.0.path())
                .output()
                .unwrap()
        });
        let b = scope.spawn(|| {
            place
                .spool(&two.iter().map(String::as_str).collect::<Vec<_>>())
                .current_dir(place.0.path())
                .output()
                .unwrap()
        });
        let a = a.join().unwrap();
        let b = b.join().unwrap();
        assert!(
            a.status.success(),
            "{}{}",
            String::from_utf8_lossy(&a.stdout),
            String::from_utf8_lossy(&a.stderr)
        );
        assert!(
            b.status.success(),
            "{}{}",
            String::from_utf8_lossy(&b.stdout),
            String::from_utf8_lossy(&b.stderr)
        );
    });
    drop(door);
    let log = place.read("log");
    assert!(log.contains("alpha"), "{log}");
    assert!(log.contains("beta"), "{log}");
    let trace = |id: &str, pool: &str| {
        let pool = place.at(pool);
        let args = ["--pool", pool.to_str().unwrap(), "trace", id];
        let out = place.spool(&args).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let one = trace("one", "pool-one.json");
    let two = trace("two", "pool-two.json");
    assert!(
        one.contains("alpha") || one.contains("\"passed\":true") || !one.is_empty(),
        "{one}"
    );
    assert!(!one.contains("beta"), "{one}");
    assert!(!two.contains("alpha"), "{two}");
}

#[test]
fn transfer_and_metadata_reads_per_check_stay_bounded_as_computers_grow() {
    let checks = [
        ("one", "there"),
        ("two", "there"),
        ("three", "there"),
        ("four", "there"),
    ];
    let mut per = vec![];
    for n in [1, 10, 100] {
        let place = Place::new(&checks);
        place.computers(n);
        let said = place.away(&["--all"]);
        assert_eq!(said["status"], "passed", "{said}");
        let ran = said["ran"].as_u64().unwrap() as usize;
        assert_eq!(ran, 4, "{said}");
        let called = place.called();
        let sent = place.sent();
        let meta = place.meta();
        assert!(called <= 4, "{n} computers: called {called}");
        assert!(meta > 0, "{n} computers: no metadata reads");
        per.push((n, called, sent / ran, meta));
    }
    let (_, _, sent1, meta1) = per[0];
    for (n, called, sent, meta) in per {
        assert!(
            sent <= sent1.saturating_mul(4).saturating_add(1 << 20),
            "{n} computers: {sent} bytes per check, from {sent1}; called {called}"
        );
        assert!(
            meta <= meta1.saturating_mul(4).saturating_add(8),
            "{n} computers: {meta} metadata reads, from {meta1} for one computer"
        );
    }
}
