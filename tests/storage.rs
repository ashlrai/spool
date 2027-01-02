//! Disks that fill: what `spool storage` tells and frees, what a program leaves
//! behind, and where a shift starts no new job. The home, the cache and the temp
//! folder lie in one temporary folder. Where a disk has to be full, stand-ins for
//! Python and SSH answer, so no test cleans or fills this computer.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    env,
    fs::{self, File},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime},
};

const GIB: u64 = 1 << 30;

/// Answers for the two scripts that Spool sends to `python3 -`, and is Python
/// for everything else.
const PYTHON: &str = r#"#!REAL -IS
import json, os, sys, time
from pathlib import Path
root, args = Path("ROOT"), sys.argv[1:]
if args[:3] != ["-I", "-S", "-"]:
    os.execv("REAL", ["REAL", *args])
script, host = sys.stdin.read(), os.environ.get("COMPUTER", "local")
file = root / f"disk-{host}.json"
disk, now = json.loads(file.read_text()), int(time.time())
free = disk.get("free", disk["left"])
if "disk_available_bytes" in script:
    left = disk["left"]
    if args[3:] == ["--disk-only"]:
        (root / "disk-ready").touch()
    else:
        if host == "local" and (root / "fail-sample").exists():
            sys.exit(1)
        if host == "local" and (root / "gate-sample").exists():
            while not (root / "called").exists():
                time.sleep(0.02)
            (root / "sample-ready").touch()
        with open(root / "reads", "a") as log:
            print(host, file=log)
    pressure = "critical" if left < 5 << 30 else "elevated" if left < 20 << 30 else "normal"
    print(json.dumps(dict(
        version=1, platform="linux", observed_at=now, sample_ms=250, cpu_threads=8, cpu_busy_bps=1000, load_1m=1.0,
        ram_total_bytes=1 << 36, ram_available_bytes=1 << 35, pressure="normal", memory_pressure="normal",
        disk_total_bytes=1 << 40, disk_free_bytes=free, disk_available_bytes=left, disk_pressure=pressure)))
    sys.exit()
with open(root / "places", "w") as log:
    log.write(next(line for line in script.splitlines() if line.startswith("OLLAMA = ")))
with open(root / "sweeps", "a") as log:
    print(host, *args[3:], "after a call" if (root / "called").exists() else "before any call", file=log)
while (root / "wait").exists():
    time.sleep(0.02)
free += disk.get("free_frees", disk["frees"])
file.write_text(json.dumps(dict(left=disk["left"] + disk["frees"], free=free, frees=0)))
kind = lambda size, freed: dict(items=3, bytes=size, removable=freed, freed=freed)
print(json.dumps(dict(version=1, observed_at=disk.get("observed_at", now), complete=True, busy=disk.get("busy", False), refused=disk.get("refused", {}), models=disk.get("models", []), before=disk.get("before"), kinds=dict(
    checks=kind(disk.get("checks", 62 << 30), disk["frees"]), caches=kind(disk.get("caches", 0), disk.get("idle", 0)), work=kind(0, 0), leftovers=dict(items=3, bytes=disk.get("leftovers", 210 << 30), removable=disk.get("old", 0), freed=0)))))
"#;

const SSH: &str = r#"#!/bin/sh
while [ "$1" != "--" ]; do shift; done
COMPUTER=$2; export COMPUTER; shift 2
exec sh -c "$*"
"#;

const WORKER: &str = r#"
import json, sys
from pathlib import Path
if "--probe" in sys.argv:
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
    sys.exit(0)
json.load(sys.stdin)
Path(sys.argv[1], "called").touch()
print(json.dumps(dict(brief="done", edits={"code":"fixed\n"})))
"#;

fn real_python() -> PathBuf {
    env::split_paths(&env::var_os("PATH").unwrap())
        .map(|dir| dir.join("python3"))
        .find(|path| path.is_file())
        .unwrap()
}

struct Place(tempfile::TempDir);

impl Place {
    fn new() -> Self {
        Self::below(env::temp_dir())
    }

    fn below(temp: impl AsRef<Path>) -> Self {
        let place = Self(tempfile::tempdir_in(temp).unwrap());
        for name in ["home", "cache", "tmp", "bin", "pool"] {
            fs::create_dir(place.path(name)).unwrap();
        }
        place
    }

    /// The real path. On a Mac it starts with /private, so Spool keeps its work
    /// folders in this temp folder and not in /tmp.
    fn path(&self, name: &str) -> PathBuf {
        self.0.path().canonicalize().unwrap().join(name)
    }

    fn write(&self, name: &str, text: impl AsRef<[u8]>) {
        fs::create_dir_all(self.path(name).parent().unwrap()).unwrap();
        fs::write(self.path(name), text).unwrap();
    }

    fn program(&self, name: &str, text: &str) {
        let text = text
            .replace("REAL", real_python().to_str().unwrap())
            .replace("ROOT", self.path("").to_str().unwrap());
        self.write(name, text);
        fs::set_permissions(self.path(name), fs::Permissions::from_mode(0o700)).unwrap();
    }

    /// A pool in a folder of its own. In the temp folder it would be a trial.
    fn pool(&self, more: Value) {
        let command = json!(["python3", "-IS", self.path("worker.py"), self.path("")]);
        let worker = |host: Value| json!({"host":host,"group":"cpu","units":1,"context_bytes":8192,"probe":true,"command":command});
        let mut pool = json!({"version":1,"default":"here",
            "groups":{"cpu":{"billing":"local","slots":4,"limit":50}},
            "resources":{"here":worker(Value::Null),"there":worker(json!("studio"))},
            "actions":{"here":{"writer":"here"},"there":{"writer":"there"}}});
        for (key, value) in more.as_object().unwrap() {
            pool[key] = value.clone();
        }
        self.write("pool/pool.json", pool.to_string());
    }

    /// Stand-ins for everything that reads or cleans a disk.
    fn stand_ins(&self) {
        self.program("bin/python3", PYTHON);
        // A peer looks for Python in its own home first.
        self.program("home/.local/bin/python3", PYTHON);
        self.program("bin/ssh", SSH);
        self.write("worker.py", WORKER);
        self.pool(json!({}));
    }

    fn disk(&self, host: &str, left: u64, frees: u64) {
        let text = json!({"left":left * GIB,"frees":frees * GIB}).to_string();
        self.write(&format!("disk-{host}.json"), text);
    }

    fn command(&self, dir: &str, args: &[&str]) -> Command {
        let mut path = self.path("bin").into_os_string();
        path.push(":");
        path.push(env::var_os("PATH").unwrap());
        let mut command = Command::new(env!("CARGO_BIN_EXE_spool"));
        command
            .current_dir(self.path(dir))
            .args(args)
            .env("PATH", path)
            .env("HOME", self.path("home"))
            .env("XDG_CACHE_HOME", self.path("cache"))
            .env("OLLAMA_MODELS", self.path("cache"))
            .env("TMPDIR", self.path("tmp"))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn json(&self, dir: &str, args: &[&str]) -> Value {
        let out = self.command(dir, args).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?}: {err}");
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn add(&self, id: &str, worker: &str) {
        self.write("pool/code", "broken\n");
        let mission = json!({"version":1,"family":"repair","goal":"fix","root":".","files":["code"],
            "writable":["code"],"verify":["grep","-qx","fixed","code"],"budget":2,"timeout_ms":30000,
            "allow_resources":[worker]});
        self.write("pool/m.json", mission.to_string());
        self.json("pool", &["queue", "add", "m.json", "--id", id]);
    }

    fn shift(&self, more: &[&str]) -> Command {
        let args = ["queue", "work", "--live", "--allow", "ssh", "--allow-sleep"];
        self.command("pool", &[&args, more].concat())
    }

    fn work(&self, more: &[&str]) -> Child {
        self.shift(more).spawn().unwrap()
    }

    fn job(&self, id: &str) -> (Value, Value) {
        let job = self.json("pool", &["queue", "status", id]);
        (job["status"].clone(), job["reason"].clone())
    }

    fn sweeps(&self) -> Vec<String> {
        let text = fs::read_to_string(self.path("sweeps")).unwrap_or_default();
        text.lines().map(Into::into).collect()
    }
}

fn until(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(30), "no {what}");
        thread::sleep(Duration::from_millis(20));
    }
}

fn names(dir: &Path) -> Vec<String> {
    let names = fs::read_dir(dir).into_iter().flatten().flatten();
    let mut names: Vec<_> = names
        .map(|item| item.file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// A repository whose check keeps a build of three megabytes and says where its
/// temporary files went.
fn project(place: &Place, run: &str) {
    let checks = json!({"version":1,"groups":[{"id":"c","needs":["*"],"keep":["out"],
        "first":["sh","-c","mkdir -p out; dd if=/dev/zero of=out/big bs=1024 count=3000 2>&1"],
        "run":["sh","-c",run]}]});
    place.write("app/checks.json", checks.to_string());
    commit(&place.path("app"));
}

/// All that is in this folder as the first commit of a repository.
fn commit(dir: &Path) {
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["add", "-A"],
        &["commit", "-qm", "Start"],
    ] {
        let out = Command::new("git")
            .current_dir(dir)
            .args(["-c", "user.name=Op", "-c", "user.email=op@localhost"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}");
    }
}

#[test]
fn kept_builds_are_told_go_when_asked_and_come_back_when_needed() {
    let place = Place::new();
    place.pool(json!({"storage":{"local":{"caches":["~/work", "/gone"]}}}));
    project(&place, "test -s out/big");
    let precious = "home/work/app/target/notes.txt";
    place.write(precious, "mine");
    assert_eq!(place.json("app", &["check"])["ran"], 1);
    let cache = place.path("cache/spool/checks");
    let cache = cache.join(&names(&cache)[0]);
    let record = fs::read_to_string(cache.join("repository")).unwrap();
    assert_eq!(record, place.path("app/.git/objects").to_str().unwrap());

    let told = place.json("pool", &["storage"]);
    let row = &told["machines"]["local"];
    let checks = &row["look"]["kinds"]["checks"];
    assert_eq!(checks["items"], 1, "{told}");
    assert!(checks["removable"].as_u64().unwrap() > 3_000_000);
    assert_eq!(
        (&checks["freed"], &row["leftovers"]),
        (&json!(0), &json!(false))
    );
    assert!(row["disk"]["available_bytes"].as_u64() >= row["disk"]["free_bytes"].as_u64());
    let text = told["summary"].as_str().unwrap();
    for part in [
        "This computer\n",
        "Builds kept by spool check",
        "3.1 MB",
        "Not searched: /gone is not there",
        "Free it now: spool storage --free",
    ] {
        assert!(text.contains(part), "{part} is not in:\n{text}");
    }

    let freed = place.json("pool", &["storage", "--free"]);
    let look = &freed["machines"]["local"]["look"];
    assert_eq!(look["kinds"]["checks"]["freed"], checks["removable"]);
    assert!(place.path(precious).exists());
    // The lock stays, because another run may be about to take it.
    let group = cache.join("built").join(&names(&cache.join("built"))[0]);
    let left = names(&group);
    assert!(
        left.contains(&"0.lock".into()) && !left.contains(&"0".into()),
        "{left:?}"
    );

    assert_eq!(place.json("app", &["check", "--all"])["ran"], 1);
    let again = place.json("pool", &["storage"]);
    let row = &again["machines"]["local"];
    assert!(
        row["grew"]["checks"].as_i64().unwrap().abs() < 100_000,
        "{again}"
    );
    assert!(row["since"].as_u64().unwrap() > 0);
    // What lies in a folder that was not searched before did not grow.
    place.pool(json!({"storage":{"local":{"caches":["~/work"]}}}));
    let told = place.json("pool", &["storage"]);
    assert!(told["machines"]["local"]["since"].is_null(), "{told}");
}

#[test]
fn what_others_left_is_always_told_and_goes_only_when_the_pool_says_so() {
    let place = Place::new();
    place.stand_ins();
    for host in ["local", "studio"] {
        place.disk(host, 500, 0);
    }
    let storage = |args: &[&str]| {
        let told = place.json("pool", &[&["storage"], args].concat());
        told["summary"].as_str().unwrap().to_owned()
    };
    let yes = |host: &str| format!("\"storage\": {{\"{host}\": {{\"leftovers\": true}}}}");
    let told = storage(&[]);
    assert!(
        told.contains("225.5 GB") && told.contains(&yes("local")),
        "{told}"
    );
    let told = storage(&["--host", "studio"]);
    assert!(
        told.starts_with("studio\n") && told.contains(&yes("studio")),
        "{told}"
    );
    storage(&["--free"]);
    place.pool(json!({"storage":{"local":{"leftovers":true}}}));
    assert!(!storage(&["--free"]).contains(&yes("local")));
    let sweeps = [
        "local --seconds 300 before any call",
        "studio --seconds 300 before any call",
        "local --seconds 900 --free all before any call",
        "local --seconds 900 --free all --leftovers before any call",
    ];
    assert_eq!(place.sweeps(), sweeps);
}

/// The agent is right, and something else fills the disk while it works.
#[test]
fn a_check_that_has_no_room_says_nothing_about_the_answer() {
    let place = Place::new();
    place.stand_ins();
    place.disk("local", 500, 0);
    let fills = WORKER.replace(
        r#"Path(sys.argv[1], "called").touch()"#,
        r#"root = Path(sys.argv[1])
with open(root / "calls", "a") as log:
    print("call", file=log)
if not (root / "roomy").exists():
    (root / "left").write_text("400000")"#,
    );
    place.write("worker.py", fills);
    let calls = || {
        let text = fs::read_to_string(place.path("calls")).unwrap_or_default();
        text.lines().count()
    };
    // It needs room, and cannot tell why it failed.
    let left = place.path("left").display().to_string();
    let check = format!("! grep -q 400000 '{left}' && grep -qx fixed code");
    place.write("pool/code", "broken\n");
    place.write("left", "9999999999");
    let mission = json!({"version":1,"family":"repair","goal":"fix","root":".","files":["code"],
        "writable":["code"],"verify":["sh","-c",check],"budget":4,"attempts":3,
        "timeout_ms":30000,"allow_resources":["here"]});
    place.write("pool/m.json", mission.to_string());
    let work = || {
        let mut shift = place.shift(&[]);
        let out = shift.env("SPOOL_TEST_DISK_LEFT", &left).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{err}");
    };
    let waits = (json!("paused"), json!("disk_full"));

    place.json("pool", &["queue", "add", "m.json", "--id", "one"]);
    work();
    assert_eq!((place.job("one"), calls()), (waits.clone(), 1));
    let told = place.command("pool", &["queue", "status", "one"]).output();
    let told = String::from_utf8(told.unwrap().stdout).unwrap();
    assert!(told.contains("disk_full"), "{told}");
    // The disk is still full, so nothing is tried and nothing more is said.
    let record = place.path("pool/.spool/runs/q-one/record.json");
    let before = fs::read(&record).unwrap();
    work();
    assert_eq!((place.job("one"), calls()), (waits.clone(), 1));
    assert!(fs::read(&record).unwrap() == before);
    // The answer was kept, and now it passes.
    place.write("left", "9999999999");
    work();
    assert_eq!((place.job("one").0, calls()), (json!("verified"), 1));

    // A check that fills the disk by itself is not tried for ever.
    fs::remove_file(place.path("calls")).unwrap();
    place.write("roomy", "");
    let fills = format!("echo 400000 > '{left}'; exit 1");
    let mut mission = mission.clone();
    mission["verify"] = json!(["sh", "-c", fills]);
    mission["attempts"] = json!(1);
    place.write("pool/m.json", mission.to_string());
    place.json("pool", &["queue", "add", "m.json", "--id", "two"]);
    for _ in 0..3 {
        place.write("left", "9999999999");
        work();
        assert_eq!((place.job("two"), calls()), (waits.clone(), 1));
    }
    place.write("left", "9999999999");
    work();
    assert_eq!((place.job("two").0, calls()), (json!("failed"), 1));
}

#[test]
fn what_others_left_names_the_command_that_frees_it_once_the_pool_allows_it() {
    let place = Place::new();
    place.stand_ins();
    for allowed in [false, true] {
        place.pool(json!({"storage":{"local":{"leftovers":allowed}}}));
        let disk = json!({"left":500 * GIB,"frees":0,"old":200 * GIB});
        place.write("disk-local.json", disk.to_string());
        let told = place.json("pool", &["storage"]);
        let text = told["summary"].as_str().unwrap();
        let named = text.contains("Free it now: spool storage --free");
        assert_eq!(named, allowed, "{text}");
    }
}

/// Spool never removes a job or a run. After months they are the most that it has on a disk,
/// and hundreds of thousands of files, so no look may open each of them again.
#[test]
fn what_a_factory_keeps_of_its_work_is_told_stays_and_is_measured_once() {
    let place = Place::new();
    place.stand_ins();
    for host in ["local", "studio"] {
        place.disk(host, 500, 0);
    }
    let state = place.path("pool/.spool");
    let hour_ago = SystemTime::now() - Duration::from_secs(3600);
    let folders = [
        "queue/jobs/one",
        "queue/jobs/two",
        "runs/q-one",
        "runs/turn",
    ];
    for name in folders {
        let dir = state.join(name);
        fs::create_dir_all(dir.join("steps")).unwrap();
        for file in 0..20 {
            fs::write(dir.join("steps").join(file.to_string()), [b'x'; 20_000]).unwrap();
        }
        File::open(dir).unwrap().set_modified(hour_ago).unwrap();
    }
    let look = |args: &[&str]| {
        let counts = place.path("counts.json");
        let mut command = place.command("pool", &[&["storage"], args].concat());
        let out = command.env("SPOOL_IO_COUNTS_FILE", &counts).output();
        let told: Value = serde_json::from_slice(&out.unwrap().stdout).unwrap();
        let counts: Value = serde_json::from_slice(&fs::read(counts).unwrap()).unwrap();
        (told, counts["dir_entries_read"].as_u64().unwrap())
    };
    let kept = |told: &Value| told["machines"]["local"]["look"]["kinds"]["kept"].clone();

    let (first, read) = look(&[]);
    let row = kept(&first);
    let bytes = row["bytes"].as_u64().unwrap();
    assert!((1_600_000..2_000_000).contains(&bytes), "{row}");
    assert_eq!(
        (&row["items"], &row["removable"], &row["freed"]),
        (&json!(4), &json!(0), &json!(0))
    );
    let text = first["summary"].as_str().unwrap();
    for part in [
        "Jobs and runs of this factory",
        "Spool keeps the 4 jobs and runs of this factory in .spool on purpose, and nothing removes them",
    ] {
        assert!(text.contains(part), "{part} is not in:\n{text}");
    }
    // Each folder, what is in it, and what is in that.
    assert_eq!(read, 4 + 4 + 80);

    // From then on only the folders, however much is in them.
    let (again, read) = look(&[]);
    assert_eq!((kept(&again), read), (row.clone(), 4));
    assert_eq!(again["machines"]["local"]["grew"]["kept"], 0);

    // One that went on is measured again, and no other.
    fs::write(state.join("runs/turn/record.json"), [b'x'; 40_000]).unwrap();
    let (more, read) = look(&[]);
    let grown = kept(&more)["bytes"].as_u64().unwrap();
    assert!((40_000..50_000).contains(&(grown - bytes)), "{grown}");
    assert_eq!(read, 4 + 22);

    let (freed, _) = look(&["--free"]);
    assert_eq!(kept(&freed)["freed"], 0);
    assert_eq!(kept(&freed)["bytes"], grown);
    assert!(
        folders
            .iter()
            .all(|name| state.join(name).join("steps/19").exists())
    );
    // The factory is on this computer alone.
    let (peer, read) = look(&["--host", "studio"]);
    let kinds = &peer["machines"]["studio"]["look"]["kinds"];
    assert!(
        kinds["checks"].is_object() && kinds["kept"].is_null(),
        "{peer}"
    );
    assert_eq!(read, 0);
}

#[test]
fn a_cache_that_stays_says_what_it_waits_for() {
    let place = Place::new();
    place.stand_ins();
    place.pool(json!({}));
    for idle in [0, GIB] {
        let disk = json!({"left":500 * GIB,"frees":0,"caches":3 * GIB,"idle":idle});
        place.write("disk-local.json", disk.to_string());
        let told = place.json("pool", &["storage"]);
        let text = told["summary"].as_str().unwrap();
        let waits =
            text.contains("A tagged cache can go 3 hours after the last use that was noted");
        assert_eq!(waits, idle == 0, "{text}");
    }
}

#[test]
fn a_peer_sends_no_control_codes_to_the_terminal() {
    let place = Place::new();
    place.stand_ins();
    for (root, why, fine) in [
        ("/srv", "is not there", true),
        ("/srv", "is not there\u{1b}]0;owned\u{7}", false),
        ("/srv\nowned", "is not there", false),
    ] {
        let disk = json!({"left":500 * GIB,"frees":0,"refused":{root:why}});
        place.write("disk-studio.json", disk.to_string());
        let told = place.json("pool", &["storage", "--host", "studio"]);
        let text = told["summary"].as_str().unwrap();
        assert_eq!(
            text.contains("Not searched: /srv is not there"),
            fine,
            "{text:?}"
        );
        assert_eq!(
            text.contains("What takes the space could not be read"),
            !fine,
            "{text:?}"
        );
        assert!(
            !text.contains('\u{1b}') && !text.contains("owned"),
            "{text:?}"
        );
    }
}

#[test]
fn a_peer_that_reports_an_impossible_size_is_told_as_not_read() {
    let place = Place::new();
    place.stand_ins();
    place.pool(json!({"storage":{"studio":{"leftovers":true}}}));
    // Together with what the checks can free this is more than 64 bits hold.
    let disk = json!({"left":500 * GIB,"frees":1,"old":u64::MAX});
    place.write("disk-studio.json", disk.to_string());
    let told = place.json("pool", &["storage", "--host", "studio"]);
    let text = told["summary"].as_str().unwrap();
    assert!(
        text.contains("What takes the space could not be read"),
        "{text}"
    );
}

#[test]
fn a_peer_cannot_make_up_an_earlier_look() {
    let place = Place::new();
    place.stand_ins();
    let disk = json!({"left":500 * GIB,"frees":0,"before":[1, {"checks":1}]});
    place.write("disk-studio.json", disk.to_string());
    let told = place.json("pool", &["storage", "--host", "studio"]);
    let row = &told["machines"]["studio"];
    assert!(row["look"].is_object(), "{told}");
    assert!(row["since"].is_null(), "{told}");
    assert_eq!(row["grew"], json!({}), "{told}");
}

#[test]
fn whoever_stops_a_cleaning_stops_what_removes_too() {
    let place = Place::new();
    place.stand_ins();
    // It says who it is and then takes its time, as with many large folders.
    let slow = "#!/bin/sh\necho $$ > ROOT/remover\nexec sleep 60\n";
    place.program("bin/python3", slow);
    let args = ["storage", "--free"];
    let mut child = place.command("pool", &args).spawn().unwrap();
    let id = || fs::read_to_string(place.path("remover")).unwrap_or_default();
    until("remover", || id().ends_with('\n'));
    let id: i32 = id().trim().parse().unwrap();
    // SAFETY: these only send a signal to a process that this test began.
    let send = |to: i32, signal: i32| unsafe { libc::kill(to, signal) };
    assert_eq!(send(child.id() as i32, libc::SIGINT), 0);
    child.wait().unwrap();
    until("end of the remover", || send(id, 0) != 0);
}

#[test]
fn a_shift_takes_away_what_a_killed_add_had_begun_to_copy() {
    let place = Place::new();
    place.stand_ins();
    place.disk("local", 500, 0);
    place.add("a", "here");
    let queue = place.path("pool/.spool/queue");
    let [old, new] = [".tmpAbC123", ".tmpXyZ789"].map(|name| queue.join(name));
    for folder in [&old, &new] {
        fs::create_dir(folder).unwrap();
        fs::write(folder.join("code"), "broken\n").unwrap();
    }
    let hours = SystemTime::now() - Duration::from_secs(2 * 3600);
    fs::File::open(&old).unwrap().set_modified(hours).unwrap();
    assert!(place.work(&[]).wait().unwrap().success());
    assert_eq!(place.job("a").0, "verified");
    // Another command may be making its own just now.
    assert!(!old.exists() && new.exists());
}

#[test]
fn local_models_are_told_with_what_they_take_and_whether_the_pool_uses_them() {
    let place = Place::new();
    place.stand_ins();
    let model = |name: &str, keeper: &str, bytes: u64, ids: Value| {
        json!({"name":name,"keeper":keeper,"bytes":bytes * 1_000_000_000,"memory_bytes":null,
            "ids":ids,"used_at":null,"folder":null,"prompts":false})
    };
    let mut big = model(
        "big:7b",
        "Ollama",
        37,
        json!([["Ollama", "big:7b"], ["Ollama", "same:latest"]]),
    );
    big["folder"] = json!("~/kept");
    let chat = json!([["LM Studio", "Chat-30B-4bit"], ["oMLX", "fast"]]);
    let chat = model("Chat-30B-4bit", "LM Studio", 17, chat);
    let mut prompts = model("Earlier prompts", "oMLX", 9, json!([]));
    prompts["prompts"] = json!(true);
    let other = model(
        "org/other",
        "Hugging Face",
        16,
        json!([[null, "org/other"]]),
    );
    let look = |big: &Value| {
        let models = json!([other, chat, prompts, big]);
        let disk = json!({"left":500 * GIB,"frees":0,"models":models});
        place.write("disk-local.json", disk.to_string());
        let told = place.json("pool", &["storage"]);
        (
            told["machines"]["local"]["models"].clone(),
            told["summary"].as_str().unwrap().to_owned(),
        )
    };
    let pool = |workers: &[&str]| {
        let worker = |words: &str| {
            let words = words.split(' ');
            let command: Vec<_> = ["python3", "/x/worker.py"]
                .into_iter()
                .chain(words)
                .collect();
            json!({"group":"cpu","units":1,"context_bytes":8192,"command":command})
        };
        let all = workers.iter().enumerate();
        let mut all: Vec<_> = all
            .map(|(n, words)| (format!("w{n}"), worker(words)))
            .collect();
        all.push(("here".into(), worker("codex")));
        all.push(("there".into(), worker("codex")));
        place.pool(json!({"resources":all.into_iter().collect::<serde_json::Map<_, _>>()}));
    };
    let used = |rows: &Value| -> Vec<(String, usize)> {
        let of = |row: &Value| {
            let name = row["name"].as_str().unwrap().to_owned();
            (name, row["used_by"].as_array().unwrap().len())
        };
        rows.as_array().unwrap().iter().map(of).collect()
    };
    let users = |rows: &[(&str, usize)]| -> Vec<(String, usize)> {
        rows.iter()
            .map(|(name, n)| (name.to_string(), *n))
            .collect()
    };

    pool(&["ollama --model big:7b --port 11435 --models ~/kept"]);
    let mut running = big.clone();
    running["memory_bytes"] = json!(22_000_000_000_u64);
    running["used_at"] = json!(1);
    look(&running);
    let given = fs::read_to_string(place.path("places")).unwrap();
    assert_eq!(given, r#"OLLAMA = [[11435,"~/kept"]]"#);
    // It rests again. What it held in memory is still known.
    let (rows, text) = look(&big);
    let first = [
        ("big:7b", 1),
        ("Chat-30B-4bit", 0),
        ("org/other", 0),
        ("Earlier prompts", 0),
    ];
    assert_eq!(used(&rows), users(&first));
    let line = text.lines().find(|line| line.contains("big:7b")).unwrap();
    for part in ["37.0 GB", "22.0 GB", "Ollama"] {
        assert!(line.contains(part), "{text}");
    }
    let end = "The pool uses one of them. The others take 42.0 GB. Spool removes no model. \
               To remove one yourself:
    Chat-30B-4bit: in LM Studio, under My Models
    org/other: hf cache rm model/org/other
    Earlier prompts: delete the SSD cache in the dashboard of oMLX";
    assert!(text.ends_with(end), "{text}");

    // Each server has its own names for a model.
    pool(&["ollama --model same --port 11434"]);
    let (rows, text) = look(&big);
    assert_eq!(used(&rows), users(&first));
    // Another pool changes nothing about what the model took.
    assert!(text.contains("22.0 GB"), "{text}");
    for (worker, name) in [
        ("local --model fast --port 8123", "Chat-30B-4bit"),
        ("local --model maker/chat-30b --port 1234", "Chat-30B-4bit"),
        ("local --model org/other --port 8000", "org/other"),
    ] {
        pool(&[worker]);
        let (rows, text) = look(&big);
        let named = used(&rows).into_iter().filter(|(_, n)| *n == 1);
        let named: Vec<_> = named
            .map(|(name, _)| name)
            .filter(|n| n != "Earlier prompts")
            .collect();
        assert_eq!(named, [name], "{text}");
        // They belong to the model that oMLX serves.
        let prompts = text.contains("Earlier prompts: ");
        assert_eq!(prompts, name != "Chat-30B-4bit", "{text}");
        let how = "big:7b: ollama rm big:7b same:latest, on a server whose OLLAMA_MODELS is ~/kept";
        assert!(text.contains(how), "{text}");
    }

    // A name that nothing on the disk has. No model is called unused without saying so.
    pool(&["local --model mine --port 8000"]);
    let (_, text) = look(&big);
    let said = "The pool uses none of them. It also asks for mine of w0, which may be one of the \
                others under another name.";
    assert!(text.contains(said), "{text}");
}

#[test]
fn more_local_models_than_it_lists_are_counted_and_hide_nothing_else() {
    let place = Place::new();
    place.stand_ins();
    let model = |n: u64| {
        json!({"name":format!("org/n{n}"),"keeper":"Hugging Face","bytes":n * 1_000_000_000,
            "memory_bytes":null,"ids":[],"used_at":null,"folder":null,"prompts":false})
    };
    let mut models: Vec<_> = (1..=514).map(model).collect();
    // A name that could steer a terminal is not shown, and not a reason to show none.
    models[513]["name"] = json!("org/\u{1b}[2J");
    let disk = json!({"left":500 * GIB,"frees":0,"models":models});
    place.write("disk-local.json", disk.to_string());
    let told = place.json("pool", &["storage"]);
    let row = &told["machines"]["local"];
    assert!(row["look"].is_object(), "{}", told["summary"]);
    let rows = row["models"].as_array().unwrap();
    assert_eq!((rows.len(), &row["more_models"]), (512, &json!(2)));
    assert!(rows.iter().all(|row| row["name"] != "org/n1"));
    let text = told["summary"].as_str().unwrap();
    assert!(text.contains("\n  and 2 more\n"), "{text}");
}

#[test]
fn a_model_that_worked_while_the_clock_was_ahead_did_not_work_just_now() {
    let place = Place::new();
    place.stand_ins();
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let now = now.unwrap().as_secs();
    let worked = |model: Value| {
        let disk = json!({"left":500 * GIB,"frees":0,"models":[model]});
        place.write("disk-local.json", disk.to_string());
        let told = place.json("pool", &["storage"]);
        told["machines"]["local"]["models"][0]["used_at"].clone()
    };
    let model = json!({"name":"big:7b","keeper":"Ollama","bytes":5_000_000_000_u64,
        "memory_bytes":null,"ids":[],"used_at":null,"folder":null,"prompts":false});
    let mut ran = model.clone();
    ran["used_at"] = json!(now - 60);
    assert_eq!(worked(ran), now - 60);
    assert_eq!(worked(model.clone()), now - 60);
    // What a look kept of that moment does not stay either.
    let shelf = fs::read_dir(place.path("pool/.spool/inventory")).unwrap();
    let mut shelf = shelf.map(|file| file.unwrap().path());
    let shelf = shelf.find(|path| {
        let name = path.file_name().unwrap().to_string_lossy();
        name.starts_with("models-") && name.ends_with(".json")
    });
    let shelf = shelf.unwrap();
    let mut kept: Value = serde_json::from_slice(&fs::read(&shelf).unwrap()).unwrap();
    kept["models"][0]["used_at"] = json!(now + 30 * 86_400);
    fs::write(&shelf, kept.to_string()).unwrap();
    assert_eq!(worked(model), Value::Null);
}

#[test]
fn a_peer_with_an_impossible_or_later_time_does_not_break_growth() {
    let place = Place::new();
    place.stand_ins();
    let disk = json!({"left":500 * GIB,"frees":0,"observed_at":u64::MAX});
    place.write("disk-studio.json", disk.to_string());
    let told = place.json("pool", &["storage", "--host", "studio"]);
    let text = told["summary"].as_str().unwrap();
    assert!(
        text.contains("What takes the space could not be read"),
        "{text}"
    );
    let now = told["as_of"].as_u64().unwrap();
    let first = json!({"left":500 * GIB,"frees":0,"checks":10 * GIB,"observed_at":now - 60});
    place.write("disk-studio.json", first.to_string());
    let told = place.json("pool", &["storage", "--host", "studio"]);
    assert!(told["machines"]["studio"]["look"].is_object(), "{told}");
    let earlier = json!({"left":500 * GIB,"frees":0,"checks":20 * GIB,"observed_at":now - 120});
    place.write("disk-studio.json", earlier.to_string());
    let told = place.json("pool", &["storage", "--host", "studio"]);
    let row = &told["machines"]["studio"];
    assert!(row["look"].is_object(), "{told}");
    assert!(row["since"].is_null(), "{told}");
    assert_eq!(row["grew"], json!({}), "{told}");
}

#[test]
fn a_check_leaves_nothing_in_the_temp_folder_and_a_killed_run_can_be_told() {
    let place = Place::new();
    let told = place.path("told").display().to_string();
    let make = format!("d=$(mktemp -d); echo x > $d/toolchain; echo $d $TMPDIR > {told}");
    project(&place, &make);
    assert_eq!(place.json("app", &["check"])["ran"], 1);
    let paths = fs::read_to_string(&told).unwrap();
    assert_eq!(paths.split_whitespace().count(), 2);
    for path in paths.split_whitespace() {
        assert!(!Path::new(path).exists(), "{path} is left");
    }
    assert_eq!(names(&place.path("tmp")), [""; 0]);

    fs::remove_file(&told).unwrap();
    project(&place, &format!("{make}; sleep 3"));
    let mut run = place.command("app", &["check"]).spawn().unwrap();
    until("call", || {
        fs::read_to_string(&told).is_ok_and(|text| text.ends_with('\n'))
    });
    let folders = || names(&place.path("tmp"));
    let lock = |name: &str| place.path("tmp").join(name).join("lock");
    let free = |name: &String| fs::File::open(lock(name)).unwrap().try_lock().is_ok();
    assert!(!folders().is_empty() && !folders().iter().any(free));
    run.kill().unwrap();
    run.wait().unwrap();
    assert!(!folders().is_empty() && folders().iter().all(free));
    for name in folders() {
        let note = fs::read_to_string(lock(&name)).unwrap();
        assert!(note.starts_with("Spool made this folder for one program"));
        let marker = place.path("tmp").join(&name).join(".metadata_never_index");
        assert_eq!(
            fs::read(&marker).ok().as_deref(),
            cfg!(target_os = "macos").then_some(b"".as_slice())
        );
    }
}

/// Adds a line with the goal to the list, and begins every other file anew.
const ADDING_WORKER: &str = r#"
import json, sys
if "--probe" in sys.argv:
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
    sys.exit(0)
request = json.load(sys.stdin)
goal = request["goal"].split("\n")[0] + "\n"
text = lambda name: request["files"][name] + goal if name == "list" else "fixed\n"
print(json.dumps(dict(brief="Done.", edits={name: text(name) for name in request["writable"]})))
"#;

/// The names of all folders that are in the temp folder while this command works.
fn folders_of(place: &Place, dir: &str, args: &[&str]) -> BTreeSet<String> {
    let mut command = place.command(dir, args);
    let mut child = command.stdout(Stdio::null()).spawn().unwrap();
    let mut seen = BTreeSet::new();
    while child.try_wait().unwrap().is_none() {
        let items = fs::read_dir(place.path("tmp")).unwrap().flatten();
        let folders = items.filter(|item| item.file_type().is_ok_and(|kind| kind.is_dir()));
        seen.extend(folders.map(|item| item.file_name().into_string().unwrap()));
    }
    assert!(child.wait().unwrap().success(), "{args:?}");
    seen
}

/// Only such a folder has a note, so only that is removed when Spool was killed in between.
#[test]
fn copies_of_the_files_of_a_job_lie_only_where_a_sweep_finds_them() {
    let place = Place::new();
    place.stand_ins();
    for host in ["local", "studio"] {
        place.disk(host, 500, 0);
    }
    place.write("worker.py", ADDING_WORKER);
    let mut pool: Value =
        serde_json::from_slice(&fs::read(place.path("pool/pool.json")).unwrap()).unwrap();
    pool["resources"]["here"]["context_bytes"] = json!(300_000);
    place.write("pool/pool.json", pool.to_string());
    for name in ["a", "b"] {
        place.write(&format!("pool/app/{name}"), "x = 1\n".repeat(40_000));
    }
    place.write("pool/app/list", "zero\n");
    commit(&place.path("pool/app"));
    for (id, files, check) in [
        (
            "wide",
            &["a", "b"][..],
            "grep -qx fixed a && grep -qx fixed b",
        ),
        ("one", &["list"], "grep -qx one list"),
        ("two", &["list"], "grep -qx two list"),
    ] {
        let mission = json!({"version":1,"family":"repair","goal":id,"root":"app","files":files,
            "writable":files,"verify":["sh","-c",check],"budget":2,"timeout_ms":30000,
            "allow_resources":["here"]});
        place.write("pool/m.json", mission.to_string());
        place.json("pool", &["queue", "add", "m.json", "--id", id]);
    }
    // Git writes this list in another form than it keeps, so a check needs a copy of it.
    for (name, text) in [
        ("app/.gitattributes", "list ident\n"),
        ("app/list", "zero\n"),
        ("was/list", "zero\n"),
        ("is/list", "zero\none\n"),
        ("app/try", "grep -q zero list\n"),
        ("was/try", "grep -q zero list\n"),
        ("is/try", "grep -q zero list && grep -q one list\n"),
    ] {
        place.write(name, text);
    }
    project(&place, "sh try");
    let prove = "prove --original ../was --test-file try --project ../app --at main \
                 --memory ../memory -- sh try";
    let prove: Vec<_> = prove.split(' ').collect();
    for (dir, args) in [
        ("pool", &["queue", "work", "--live", "--allow-sleep"][..]),
        ("pool", &["queue", "patch", "wide"]),
        ("pool", &["queue", "land", "one,two"]),
        ("app", &["check"]),
        ("is", &prove),
    ] {
        let mut seen = folders_of(&place, dir, args);
        seen.retain(|name| !name.starts_with("spool-"));
        assert!(seen.is_empty(), "{args:?} {seen:?}");
    }
    assert_eq!(place.job("wide").0, "verified");
    assert_eq!(names(&place.path("tmp")), [""; 0]);
}

#[test]
fn mktemp_prefix_cannot_escape_the_temp_folder() {
    let place = Place::new();
    project(&place, "! mktemp -t ../../escape");
    assert_eq!(place.json("app", &["check"])["ran"], 1);
    assert_eq!(names(&place.path("tmp")), [""; 0]);
}

#[test]
fn local_disk_readiness_does_not_wait_for_the_compute_sample() {
    let place = Place::new();
    place.stand_ins();
    place.disk("local", 500, 0);
    place.disk("studio", 500, 0);
    place.write("gate-sample", "");
    place.add("mine", "here");
    let mut shift = place.work(&["--for-seconds", "60"]);
    until("compute sample", || place.path("sample-ready").exists());
    place.json("pool", &["queue", "stop"]);
    let done = shift.wait().unwrap();
    assert!(done.success(), "{done:?}");
    assert!(place.path("disk-ready").exists());
    assert_eq!(place.job("mine").0, "verified");
}

#[test]
fn a_failed_compute_reading_does_not_leave_a_drain_waiting_for_cleaning() {
    let place = Place::new();
    place.stand_ins();
    place.disk("local", 1, 0);
    place.disk("studio", 500, 0);
    place.write("fail-sample", "");
    place.add("mine", "here");
    let mut shift = place.work(&[]);
    until("local sweep", || {
        place.sweeps().iter().any(|line| line.starts_with("local "))
    });
    let sweep = place
        .sweeps()
        .into_iter()
        .find(|line| line.starts_with("local "))
        .unwrap();
    let needed = format!("--free {} ", 39 * GIB);
    if !sweep.contains(&needed) {
        place.json("pool", &["queue", "stop"]);
    }
    assert!(shift.wait().unwrap().success());
    assert!(sweep.contains(&needed), "{sweep}");
    let storage = fs::read(place.path("pool/.spool/queue/storage.json")).unwrap();
    let storage: Value = serde_json::from_slice(&storage).unwrap();
    assert_eq!(storage["local"]["status"], "full", "{storage}");
    assert_eq!(place.job("mine"), (json!("blocked"), json!("disk_full")));
}

#[test]
fn room_that_is_only_available_does_not_start_jobs_until_it_is_free() {
    let place = Place::new();
    place.stand_ins();
    let disk = json!({"left":500 * GIB,"free":GIB,"frees":0});
    place.write("disk-local.json", disk.to_string());
    place.disk("studio", 500, 0);
    place.add("mine", "here");
    let done = place.work(&[]).wait_with_output().unwrap();
    assert!(done.status.success(), "{done:?}");
    assert_eq!(place.job("mine"), (json!("blocked"), json!("disk_full")));
    let told = fs::read_to_string(place.path("pool/.spool/queue/storage.json")).unwrap();
    let told: Value = serde_json::from_str(&told).unwrap();
    assert_eq!(told["local"]["status"], "full");
    assert!(
        told["local"]["words"]
            .as_str()
            .unwrap()
            .contains("until it has 2.1 GB."),
        "{told}"
    );
}

#[test]
fn low_free_space_holds_jobs_even_when_available_space_is_below_ten_gib() {
    let place = Place::new();
    place.stand_ins();
    let disk = json!({"left":8 * GIB,"free":GIB,"frees":0});
    place.write("disk-local.json", disk.to_string());
    place.disk("studio", 500, 0);
    place.add("mine", "here");
    let done = place.work(&[]).wait_with_output().unwrap();
    assert!(done.status.success(), "{done:?}");
    assert_eq!(place.job("mine"), (json!("blocked"), json!("disk_full")));
    let told = fs::read_to_string(place.path("pool/.spool/queue/storage.json")).unwrap();
    let told: Value = serde_json::from_str(&told).unwrap();
    assert_eq!(told["local"]["status"], "full");

    // The next shift goes on with the time when it began, so that nobody hears of it twice.
    let mut old = told.clone();
    let since = told["local"]["since"].as_u64().unwrap() - 1000;
    old["local"]["since"] = json!(since);
    place.write("pool/.spool/queue/storage.json", old.to_string());
    let done = place.work(&[]).wait_with_output().unwrap();
    assert!(done.status.success(), "{done:?}");
    let told = fs::read_to_string(place.path("pool/.spool/queue/storage.json")).unwrap();
    let told: Value = serde_json::from_str(&told).unwrap();
    assert_eq!(told["local"]["since"], since, "{told}");
}

#[test]
fn a_full_disk_waits_until_space_is_free_and_not_only_available() {
    let place = Place::new();
    place.stand_ins();
    let disk = json!({"left":GIB,"free":GIB,"frees":20 * GIB,"free_frees":0});
    place.write("disk-local.json", disk.to_string());
    place.disk("studio", 500, 0);
    place.add("mine", "here");
    let mut shift = place.work(&["--for-seconds", "60"]);
    let file = place.path("pool/.spool/queue/storage.json");
    let status = || {
        let text = fs::read_to_string(&file).unwrap_or_default();
        let told: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        told["local"]["status"].clone()
    };
    until("cleaning", || status() == "cleaning");
    until("sweep", || status() != "cleaning");
    let text = fs::read_to_string(&file).unwrap();
    let told: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(told["local"]["status"], "full");
    assert!(
        told["local"]["words"]
            .as_str()
            .unwrap()
            .contains("until it has 2.1 GB."),
        "{told}"
    );
    until("block", || place.job("mine").1 == "disk_full");
    assert_eq!(place.job("mine").0, "blocked");
    place.json("pool", &["queue", "stop"]);
    assert!(shift.wait().unwrap().success());
}

#[test]
fn a_full_disk_holds_jobs_on_its_computer_only_and_says_why() {
    let place = Place::new();
    place.stand_ins();
    place.disk("local", 1, 0);
    place.disk("studio", 500, 0);
    place.add("mine", "here");
    place.add("theirs", "there");
    let done = place.work(&[]).wait_with_output().unwrap();
    assert!(done.status.success(), "{done:?}");
    assert_eq!(place.job("mine"), (json!("blocked"), json!("disk_full")));
    assert_eq!(place.job("theirs").0, "verified");
    // Short of room it asked for 40 GB in all. With plenty it only takes what is useless.
    let sweeps = place.sweeps();
    let need = 39 * GIB;
    assert!(
        sweeps.contains(&format!(
            "local --seconds 120 --free {need} before any call"
        )) || sweeps.contains(&format!("local --seconds 120 --free {need} after a call")),
        "{sweeps:?}"
    );
    assert!(
        sweeps
            .iter()
            .any(|s| s.starts_with("studio --seconds 120 --free 0 ")),
        "{sweeps:?}"
    );
    let told = fs::read_to_string(place.path("pool/.spool/queue/storage.json")).unwrap();
    let told: Value = serde_json::from_str(&told).unwrap();
    assert_eq!(told["local"]["status"], "full");
    assert_eq!(
        told["local"]["words"],
        "The disk of this computer has 1.1 GB left, and cleaning did not help enough. New jobs \
         wait there until it has 10.7 GB. What takes the space: what others left in the temp \
         folder 225.5 GB, builds kept by spool check 66.6 GB. Run spool storage to see what can go."
    );
    assert!(told["studio"].is_null());

    // With room again the same job goes on by itself, also after the setting that
    // `spool storage` names for what others left.
    place.pool(json!({"storage":{"local":{"leftovers":true}}}));
    place.disk("local", 500, 0);
    assert!(place.work(&[]).wait().unwrap().success());
    assert_eq!(place.job("mine").0, "verified");
}

#[test]
fn a_full_disk_of_a_peer_names_the_command_that_shows_what_can_go() {
    let place = Place::new();
    place.stand_ins();
    place.disk("local", 500, 0);
    place.disk("studio", 1, 0);
    place.add("mine", "here");
    place.add("theirs", "there");
    let mut shift = place.work(&["--for-seconds", "60"]);
    let file = place.path("pool/.spool/queue/storage.json");
    until("command", || {
        fs::read_to_string(&file)
            .unwrap_or_default()
            .contains("Run spool storage --host studio to see what can go.")
    });
    until("peer job held", || place.job("theirs").1 == "disk_full");
    assert_eq!(place.job("theirs").0, "blocked");
    place.json("pool", &["queue", "stop"]);
    assert!(shift.wait().unwrap().success());
}

#[test]
fn a_full_disk_with_nothing_to_remove_asks_a_person_to_make_room() {
    let place = Place::new();
    place.stand_ins();
    let disk = json!({"left":GIB,"frees":0,"checks":0,"leftovers":0});
    place.write("disk-local.json", disk.to_string());
    place.disk("studio", 500, 0);
    place.add("mine", "here");
    let done = place.work(&[]).wait_with_output().unwrap();
    assert!(done.status.success(), "{done:?}");
    assert_eq!(place.job("mine"), (json!("blocked"), json!("disk_full")));
    let told = fs::read_to_string(place.path("pool/.spool/queue/storage.json")).unwrap();
    let told: Value = serde_json::from_str(&told).unwrap();
    assert_eq!(
        told["local"]["words"],
        "The disk of this computer has 1.1 GB left, and cleaning did not help enough. New jobs \
         wait there until it has 10.7 GB. Spool found nothing large to remove. Move or delete \
         files there yourself."
    );
}

#[test]
fn a_home_that_takes_no_file_is_named() {
    let dir = tempfile::tempdir().unwrap();
    let (project, home) = (dir.path().join("project"), dir.path().join("file/home"));
    fs::create_dir(&project).unwrap();
    // Nobody can make a folder in there, not even root.
    fs::write(dir.path().join("file"), "").unwrap();
    let checks = json!({"version":1,"groups":[{"id":"all","run":["true"],"needs":["*.py"]}]});
    fs::write(project.join("checks.json"), checks.to_string()).unwrap();
    let git = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&project)
        .status();
    assert!(git.unwrap().success());
    let mut spool = Command::new(env!("CARGO_BIN_EXE_spool"));
    spool.arg("check").current_dir(&project).env("HOME", &home);
    spool
        .env_remove("XDG_CACHE_HOME")
        .env_remove("XDG_CONFIG_HOME");
    let out = spool.output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    let says = format!("cannot write to {}", home.display());
    assert!(!out.status.success() && said.contains(&says), "{said}");
}

#[test]
fn a_busy_cleaning_says_to_wait_and_hides_a_free_that_would_do_nothing() {
    let place = Place::new();
    place.stand_ins();
    let disk = json!({"left": 500 * GIB, "frees": 5 * GIB, "busy": true});
    let look = |args: &[&str]| {
        place.write("disk-local.json", disk.to_string());
        place.write("disk-studio.json", disk.to_string());
        let told = place.json("pool", args);
        told["summary"].as_str().unwrap().to_owned()
    };
    let text = look(&["storage"]);
    assert!(
        text.contains(
            "Another cleaning is at work, so this one removed nothing. \
             Wait, then run spool storage again"
        ),
        "{text}"
    );
    assert!(!text.contains("Free it now"), "{text}");
    let text = look(&["storage", "--host", "studio"]);
    assert!(
        text.contains("Wait, then run spool storage --host studio again"),
        "{text}"
    );
    assert!(!text.contains("Free it now"), "{text}");
    let text = look(&["storage", "--free"]);
    assert!(
        text.contains("Wait, then run spool storage --free again"),
        "{text}"
    );
}

#[test]
fn a_full_disk_stays_cleaning_when_another_sweep_is_already_at_work() {
    let place = Place::new();
    place.stand_ins();
    let disk = json!({"left":GIB,"frees":0,"busy":true,"checks":0,"leftovers":0});
    place.write("disk-local.json", disk.to_string());
    place.disk("studio", 500, 0);
    place.add("mine", "here");
    let mut shift = place.work(&["--for-seconds", "60"]);
    let reads = || {
        let text = fs::read_to_string(place.path("reads")).unwrap_or_default();
        text.lines().filter(|line| *line == "local").count()
    };
    until("second reading", || reads() >= 2);
    until("block", || place.job("mine").1 == "disk_full");
    let told = fs::read_to_string(place.path("pool/.spool/queue/storage.json")).unwrap();
    let told: Value = serde_json::from_str(&told).unwrap();
    assert_eq!(told["local"]["status"], "cleaning", "{told}");
    place.json("pool", &["queue", "stop"]);
    assert!(shift.wait().unwrap().success());
}

#[test]
fn held_disk_is_read_sooner_until_it_has_room() {
    let place = Place::new();
    place.stand_ins();
    place.disk("local", 1, 0);
    place.disk("studio", 500, 0);
    place.add("mine", "here");
    let mut shift = place
        .shift(&["--for-seconds", "60"])
        .env("SPOOL_TEST_DISK_LOOK", "6000")
        .spawn()
        .unwrap();
    let file = place.path("pool/.spool/queue/storage.json");
    let holds = || {
        let text = fs::read_to_string(&file).unwrap_or_default();
        serde_json::from_str::<Value>(&text).unwrap_or(Value::Null)
    };
    until("full disk", || holds()["local"]["status"] == "full");
    place.disk("local", 500, 0);
    let start = Instant::now();
    until("room for jobs", || holds() == json!({}));
    let elapsed = start.elapsed();
    place.json("pool", &["queue", "stop"]);
    assert!(shift.wait().unwrap().success());
    assert!(elapsed < Duration::from_secs(4), "held for {elapsed:?}");
    let sweeps = place.sweeps();
    let local = sweeps.iter().filter(|line| line.starts_with("local "));
    assert_eq!(local.count(), 1, "{sweeps:?}");
}

#[test]
fn a_full_disk_keeps_to_the_next_sweep_while_another_is_at_work() {
    let place = Place::new();
    place.stand_ins();
    let disk = json!({"left":GIB,"frees":0,"busy":true,"checks":0,"leftovers":0});
    place.write("disk-local.json", disk.to_string());
    place.disk("studio", 500, 0);
    place.add("mine", "here");
    let mut shift = place.shift(&["--for-seconds", "120"]);
    let mut shift = shift.env("SPOOL_TEST_DISK_LOOK", "50").spawn().unwrap();
    let count = |file: &str| {
        let text = fs::read_to_string(place.path(file)).unwrap_or_default();
        text.lines().filter(|l| l.starts_with("local")).count()
    };
    until("sweep", || count("sweeps") == 1);
    // The disk is read more often while held, but the next sweep is due in five minutes.
    let reads = count("reads");
    until("more looks", || count("reads") > reads + 4);
    assert_eq!(count("sweeps"), 1, "{:?}", place.sweeps());
    let text = fs::read_to_string(place.path("pool/.spool/queue/storage.json")).unwrap();
    let told: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(told["local"]["status"], "cleaning", "{told}");
    place.json("pool", &["queue", "stop"]);
    assert!(shift.wait().unwrap().success());
}

#[test]
fn a_full_disk_that_could_not_be_cleaned_says_that_cleaning_failed() {
    let place = Place::new();
    place.stand_ins();
    // The disk can be read, but the sweep stops with an error.
    place.write("disk-local.json", json!({"left":GIB}).to_string());
    place.disk("studio", 500, 0);
    place.add("mine", "here");
    let done = place.work(&[]).wait_with_output().unwrap();
    assert!(done.status.success(), "{done:?}");
    assert_eq!(place.job("mine"), (json!("blocked"), json!("disk_full")));
    let told = fs::read_to_string(place.path("pool/.spool/queue/storage.json")).unwrap();
    let told: Value = serde_json::from_str(&told).unwrap();
    assert_eq!(told["local"]["status"], "full");
    assert_eq!(
        told["local"]["words"],
        "The disk of this computer has 1.1 GB left, and cleaning failed. New jobs wait there \
         until it has 10.7 GB. Check the connection and Python there."
    );
}

#[test]
fn jobs_wait_while_room_is_made_and_start_when_it_is_there() {
    let place = Place::new();
    place.stand_ins();
    place.disk("local", 1, 100);
    place.write("wait", "");
    place.add("mine", "here");
    let mut shift = place.work(&["--for-seconds", "60"]);
    let status = || place.json("pool", &["queue", "status"]);
    until("sweep", || !place.sweeps().is_empty());
    until("block", || place.job("mine").1 == "disk_full");
    let held = status();
    assert_eq!(held["storage"]["local"]["status"], "cleaning", "{held}");
    assert_eq!(
        held["storage"]["local"]["words"],
        "The disk of this computer has 1.1 GB left. Spool is making room, and new jobs wait for that."
    );
    assert_eq!(
        place.json("pool", &["status"])["queue"]["storage"],
        held["storage"]
    );
    assert!(!place.path("called").exists());
    // A running shift does not mind that setting either.
    place.pool(json!({"storage":{"local":{"leftovers":true}}}));
    fs::remove_file(place.path("wait")).unwrap();
    until("job", || place.job("mine").0 == "verified");
    assert_eq!(status()["storage"], json!({}));
    place.json("pool", &["queue", "stop"]);
    assert!(shift.wait().unwrap().success());
    assert_eq!(status()["storage"], Value::Null);
}

#[test]
fn a_disk_that_fills_up_during_a_sweep_holds_jobs_at_once() {
    let place = Place::new();
    place.stand_ins();
    place.disk("local", 500, 0);
    place.disk("studio", 500, 0);
    place.write("wait", "");
    let mut shift = place.shift(&["--for-seconds", "120"]);
    let mut shift = shift.env("SPOOL_TEST_DISK_LOOK", "200").spawn().unwrap();
    let sweeps = || {
        let all = place.sweeps();
        all.iter().filter(|line| line.starts_with("local ")).count()
    };
    until("sweep", || sweeps() == 1);
    place.disk("local", 1, 0);
    let file = place.path("pool/.spool/queue/storage.json");
    until("hold", || {
        fs::read_to_string(&file).is_ok_and(|text| text.contains("The disk of this computer"))
    });
    place.add("mine", "here");
    until("block", || place.job("mine").1 == "disk_full");
    assert!(!place.path("called").exists());
    // One sweep at a time. The next one knows how much is missing.
    assert_eq!(sweeps(), 1);
    fs::remove_file(place.path("wait")).unwrap();
    until("job", || place.job("mine").0 == "verified");

    // No sweep keeps a shift from its end.
    place.write("wait", "");
    let count = sweeps();
    place.disk("local", 1, 0);
    until("another sweep", || sweeps() > count);
    place.json("pool", &["queue", "stop"]);
    assert!(shift.wait().unwrap().success());
    fs::remove_file(place.path("wait")).unwrap();
}

#[test]
fn only_a_disk_that_was_short_of_room_is_read_again_after_a_sweep() {
    let place = Place::new();
    place.stand_ins();
    place.disk("local", 1, 0);
    place.disk("studio", 500, 0);
    place.write("wait", "");
    place.add("mine", "here");
    let mut shift = place.work(&["--for-seconds", "60"]);
    let reads = |host: &str| {
        let text = fs::read_to_string(place.path("reads")).unwrap_or_default();
        text.lines().filter(|line| *line == host).count()
    };
    for host in ["local ", "studio "] {
        until("sweep", || {
            place.sweeps().iter().any(|line| line.starts_with(host))
        });
    }
    let (full, roomy) = (reads("local"), reads("studio"));
    assert!(full > 0 && roomy > 0);
    fs::remove_file(place.path("wait")).unwrap();
    until("second reading", || reads("local") > full);
    // Both sweeps ended together. Leave room for a reading that should not come.
    thread::sleep(Duration::from_secs(2));
    assert_eq!(reads("studio"), roomy);
    place.json("pool", &["queue", "stop"]);
    assert!(shift.wait().unwrap().success());
}

#[test]
fn a_disk_with_room_for_jobs_is_not_read_again_after_a_sweep() {
    let place = Place::new();
    place.stand_ins();
    // 10 GiB free: a sweep asks for more room, and jobs still start.
    place.disk("local", 1, 0);
    place.disk("studio", 10, 0);
    place.write("wait", "");
    place.add("mine", "here");
    let mut shift = place.work(&["--for-seconds", "120"]);
    let reads = |host: &str| {
        let text = fs::read_to_string(place.path("reads")).unwrap_or_default();
        text.lines().filter(|line| *line == host).count()
    };
    for host in ["local ", "studio "] {
        until("sweep", || {
            place.sweeps().iter().any(|line| line.starts_with(host))
        });
    }
    let sweep = place
        .sweeps()
        .into_iter()
        .find(|line| line.starts_with("studio "))
        .unwrap();
    assert!(
        sweep.contains("--free ") && !sweep.contains("--free 0 "),
        "{sweep}"
    );
    let (once, full) = (reads("studio"), reads("local"));
    assert!(once > 0 && full > 0, "{once} {full}");
    fs::remove_file(place.path("wait")).unwrap();
    until("second reading", || reads("local") > full);
    // Leave room for a reading of the open disk.
    thread::sleep(Duration::from_secs(2));
    assert_eq!(reads("studio"), once, "{:?}", place.sweeps());
    place.json("pool", &["queue", "stop"]);
    assert!(shift.wait().unwrap().success());
}

#[test]
fn a_drain_waits_for_the_room_that_is_being_made() {
    let place = Place::new();
    place.stand_ins();
    place.disk("local", 1, 100);
    place.add("mine", "here");
    assert!(place.work(&[]).wait().unwrap().success());
    assert_eq!(place.job("mine").0, "verified");
    assert!(place.sweeps()[0].ends_with(" before any call"));
}

#[test]
fn a_factory_in_a_temp_folder_cleans_nothing_by_itself() {
    for told in [true, false] {
        // A Mac has this one beside the user's own, which counts without TMPDIR.
        let place = Place::below("/tmp");
        place.stand_ins();
        place.disk("local", 1, 0);
        place.add("mine", "here");
        fs::rename(place.path("pool"), place.path("tmp/pool")).unwrap();
        let args = ["queue", "work", "--live", "--allow-sleep"];
        let mut shift = place.command("tmp/pool", &args);
        if !told {
            shift.env_remove("TMPDIR");
        }
        assert!(shift.output().unwrap().status.success());
        assert_eq!(place.sweeps(), [""; 0]);
    }
}

#[test]
fn a_pool_names_only_its_computers_and_folders_that_can_be_searched() {
    let place = Place::new();
    let check = |storage: Value| {
        place.pool(json!({"storage":storage}));
        let out = place.command("pool", &["pool"]).output().unwrap();
        (out.status.success(), String::from_utf8(out.stderr).unwrap())
    };
    let fine =
        json!({"local":{"caches":["~/work","/srv/ci","C:\\ci"],"leftovers":true},"studio":{}});
    assert_eq!(check(fine), (true, String::new()));
    assert!(check(json!({"attic":{}})).1.contains("no worker is there"));
    for root in [
        "",
        "/",
        "~",
        "~/",
        "~/.",
        "work",
        "1:/work",
        "../work",
        "/srv/../home",
        "~/work\n",
        "C:\\",
    ] {
        let (ok, error) = check(json!({"local":{"caches":[root]}}));
        assert!(
            !ok && error.contains("has to start with"),
            "{root:?} {error}"
        );
    }
    assert!(!check(json!({"local":{"everything":true}})).0);
}
