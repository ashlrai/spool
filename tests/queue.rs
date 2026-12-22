//! Offline CLI checks against private pools. Only the synthetic workers below run.
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const WORKER: &str = r#"
import json, sys, time
from pathlib import Path
root = Path(__file__).parent
name = sys.argv[1]
def wait_for_release():
    deadline = time.monotonic() + 15
    while not (root / "release").exists():
        if time.monotonic() > deadline:
            sys.exit(3)
        time.sleep(0.02)
if "--probe" in sys.argv:
    assert not sys.stdin.read()
    if (root / "gate-probe").exists() and (root / (name + ".probed")).exists():
        (root / "preflight.blocked").touch()
        wait_for_release()
    (root / (name + ".probed")).touch()
    if (root / (name + ".offline")).exists():
        with (root / "offline-probes").open("a") as log:
            print(name, file=log)
        print(json.dumps(dict(version=1, state="unavailable", evidence="worker_unavailable")))
        sys.exit(0)
    if name == "b" and (root / "count-probes").exists():
        with (root / "probes").open("a") as log:
            print(name, file=log)
        time.sleep(0.15)
    print(json.dumps(dict(version=1,state="available",evidence="worker_ready")))
    sys.exit(0)
req = json.load(sys.stdin)
job = req["goal"].splitlines()[0].split(":")[1]
with (root / "goals").open("a") as log:
    print(json.dumps([name, req["role"], req["goal"]]), file=log)
with (root / "calls").open("a") as log:
    print(job, name, file=log)
assert req["files"]["code"] == "PRIVATE_SOURCE_" + job + "\n"
(root / (job + ".started")).touch()
lost_backup = job == "study-loss" and name == "b"
if lost_backup:
    (root / "backup.started").touch()
if job in ("hold", "interrupted") or lost_backup or (root / "gate-worker").exists():
    wait_for_release()
if lost_backup:
    print('{"version":1,"status":"uncertain","stage":"terminal"}')
    sys.exit(70)
if name in ("s", "t") and job.startswith("quota") and not (root / (job + ".paused")).exists():
    (root / (job + ".paused")).touch()
    print('{"version":1,"status":"quota_paused"}')
    sys.exit(75)
if job == "lost":
    sys.exit(4)
if req["role"] == "reader":
    print(json.dumps(dict(brief="PRIVATE_REPLY",edits={})))
    sys.exit(0)
if job == "checkpoint-team":
    assert req["briefs"] == ["PRIVATE_REPLY"]
if job == "checkpoint-retry":
    if not req["feedback"]:
        print(json.dumps(dict(brief="edit",edits={"code":"wrong\n"})))
        sys.exit(0)
    assert json.loads(req["feedback"]) == dict(
        version=1,stage="retry",hints=["PRIVATE_HINT"],previous_edits={"code":"wrong\n"})
(root / (job + ".finished")).touch()
print(json.dumps(dict(brief="PRIVATE_REPLY",edits={"code":"wrong\n" if job == "bad" or (job.startswith("study") and name == "a") else "fixed\n"})))
"#;

struct Queue(tempfile::TempDir);

impl Queue {
    fn new() -> Self {
        let q = Self(tempfile::tempdir().unwrap());
        let worker = q.root().join("worker.py");
        fs::write(&worker, WORKER).unwrap();
        let resource = |id| {
            json!({"group":id,"units":1,"context_bytes":8192,"probe":true,
            "command":["python3","-I","-S",worker,id]})
        };
        let group = |class| json!({"billing":class,"slots":1,"limit":30});
        let pool = json!({"version":1,"default":"a",
            "resources":{"a":resource("a"),"b":resource("b"),"s":resource("s"),"t":resource("t")},
            "groups":{"a":group("local"),"b":group("local"),"s":group("subscription"),"t":group("subscription")},
            "actions":{"a":{"writer":"a"},"b":{"writer":"b"},"s":{"writer":"s"},"t":{"writer":"t"}}});
        fs::write(q.root().join("fleet.json"), pool.to_string()).unwrap();
        q
    }

    fn root(&self) -> &Path {
        self.0.path()
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_spool"));
        cmd.current_dir(self.root())
            .env("TMPDIR", self.root())
            .args(["--pool", "fleet.json", "queue"])
            .args(args);
        cmd
    }

    fn invoke(&self, args: &[&str], code: i32) -> String {
        let out = self.command(args).output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        let err = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(code), "{args:?}: {text} {err}");
        assert!(!err.contains("PRIVATE_"));
        if args[0] != "patch" {
            assert!(!text.contains("PRIVATE_"));
        }
        text
    }

    fn json(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.invoke(args, 0)).unwrap()
    }

    fn define(&self, id: &str, workers: &[&str]) {
        let dir = self.root().join(id);
        fs::create_dir(&dir).unwrap();
        let code = if id == "clean" {
            "fixed\n".to_string()
        } else {
            format!("PRIVATE_SOURCE_{id}\n")
        };
        fs::write(dir.join("code"), code).unwrap();
        let mission = json!({"version":1,"family":"repair","goal":format!("PRIVATE_GOAL:{id}"),
            "root":".","files":["code"],"writable":["code"],"allow_resources":workers,
            "budget":2,"timeout_ms":20000,
            "verify":["sh","-c",r#"grep -qx fixed code || exit 1; if test -e "$1"; then exit 2; fi"#,
                "check",self.root().join("offline")]});
        fs::write(dir.join("m.json"), mission.to_string()).unwrap();
    }

    fn add(&self, id: &str, workers: &[&str], priority: u8) {
        self.define(id, workers);
        self.invoke(
            &[
                "add",
                &format!("{id}/m.json"),
                "--id",
                id,
                "--priority",
                &priority.to_string(),
            ],
            0,
        );
    }

    fn status(&self, id: &str, status: &str, units: u64) {
        let item = self.json(&["status", id]);
        assert_eq!(item["id"], id);
        assert_eq!(item["run"], format!("q-{id}"));
        assert_eq!(item["status"], status, "{item}");
        assert_eq!(item["units"], units, "{item}");
    }

    /// Send the text on stdin, as the desktop app does.
    fn note(&self, id: &str, text: &str, code: i32) -> Value {
        let mut child = self
            .command(&["note", id])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let input = json!({"text":text}).to_string();
        // A refused note can close stdin early.
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        let out = child.wait_with_output().unwrap();
        let err = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(code), "{err}");
        assert!(!err.contains("PRIVATE_"), "{err}");
        serde_json::from_slice(if code == 0 {
            &out.stdout
        } else {
            err.as_bytes()
        })
        .unwrap()
    }

    fn notes(&self, id: &str) -> Value {
        let out = self.command(&["notes", id]).output().unwrap();
        assert!(out.status.success());
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn goals(&self) -> Vec<(String, String, String)> {
        fs::read_to_string(self.root().join("goals"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn events(&self, id: &str) -> Vec<Value> {
        let path = self.root().join(format!(".spool/runs/q-{id}/record.json"));
        let record: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        record["events"].as_array().unwrap().clone()
    }

    /// A first proposal that fails its check, so the job makes a second call.
    fn add_retry(&self) {
        self.define("checkpoint-retry", &["a"]);
        let path = self.root().join("checkpoint-retry/m.json");
        let mut m: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        m["attempts"] = json!(2);
        m["verify_hints"] = json!({"wrong":"PRIVATE_HINT"});
        m["verify"] = json!([
            "sh",
            "-c",
            r#"grep -qx fixed code && exit 0
               grep -qx wrong code && echo '{"version":1,"failed":["wrong"]}'
               exit 1"#
        ]);
        fs::write(path, m.to_string()).unwrap();
        let args = ["add", "checkpoint-retry/m.json", "--id", "checkpoint-retry"];
        self.invoke(&args, 0);
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.root().join("calls")).unwrap_or_default()
    }

    fn wait(&self, signal: &str) {
        let start = Instant::now();
        while !self.root().join(signal).exists() {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "missing {signal}"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// Work until something has happened, not for a guessed time.
    fn shift(&self, flags: &[&str], happened: impl FnOnce()) {
        thread::scope(|scope| {
            let args = [&["work", "--for-seconds", "30"], flags].concat();
            let running = scope.spawn(move || self.json(&args));
            happened();
            self.json(&["stop"]);
            running.join().unwrap();
        });
    }

    fn stop_at(&self, work: &[&str], signal: &str, checkpoint: bool) -> Value {
        let gate = if signal == "preflight.blocked" {
            "gate-probe"
        } else {
            "gate-worker"
        };
        fs::write(self.root().join(gate), "").unwrap();
        thread::scope(|scope| {
            let running = scope.spawn(|| self.json(work));
            self.wait(signal);
            if checkpoint {
                let ack = self.json(&["stop", "--checkpoint"]);
                assert_eq!(ack["stop_requested"], true);
                assert_eq!(ack["checkpoint"], true);
                // Another operator's ordinary drain must not undo the checkpoint.
                assert_eq!(self.json(&["stop"])["checkpoint"], true);
            } else {
                assert_eq!(self.json(&["stop"])["stop_requested"], true);
            }
            fs::write(self.root().join("release"), "").unwrap();
            let report = running.join().unwrap();
            assert_eq!(report["status"], "stopped");
            assert_eq!(report["consumer_active"], false);
            assert_eq!(report["paused"], false);
            report["jobs"][0].clone()
        })
    }
}

#[test]
fn idempotent_add_and_patch_use_the_frozen_inputs() {
    let q = Queue::new();
    q.define("repair", &["a"]);
    let same = ["add", "repair/m.json", "--id", "repair", "--priority", "3"];
    thread::scope(|scope| {
        let first = scope.spawn(|| q.json(&same));
        let other = q.json(&same);
        let first = first.join().unwrap();
        assert_ne!(first["duplicate"], other["duplicate"]);
        assert_eq!(first["input_sha256"], other["input_sha256"]);
    });
    q.invoke(
        &["add", "repair/m.json", "--id", "repair", "--priority", "4"],
        2,
    );
    assert_eq!(q.json(&["status"])["jobs"].as_array().unwrap().len(), 1);
    q.status("repair", "queued", 0);
    assert!(q.invoke(&["patch", "repair", "--json"], 2).is_empty());
    let path = q.root().join("repair/code");
    fs::write(&path, "subsequent edit\n").unwrap();
    q.invoke(&same, 2);
    q.json(&["work", "--live"]);
    q.status("repair", "verified", 1);
    assert!(q.root().join("a.probed").exists());
    let patch = q.invoke(&["patch", "repair"], 0);
    assert!(patch.contains("-PRIVATE_SOURCE_repair\n+fixed\n"));
    let entry = q.json(&["status", "repair"]);
    let export = q.json(&["patch", "repair", "--json"]);
    assert_eq!(
        export,
        json!({"version":1,"id":"repair","input_sha256":entry["input_sha256"],
            "candidate_sha256":entry["candidate_sha256"],"edits":{"code":"fixed\n"}})
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "subsequent edit\n");
    fs::write(&path, "PRIVATE_SOURCE_repair\n").unwrap();
    q.invoke(&same, 0);
    q.json(&["work", "--live"]);
    assert_eq!(q.calls(), "repair a\n");
    fs::write(
        q.root().join(".spool/runs/q-repair/candidate/code"),
        "tampered",
    )
    .unwrap();
    assert!(q.invoke(&["patch", "repair"], 2).is_empty());
    assert!(q.invoke(&["patch", "repair", "--json"], 2).is_empty());
}

#[test]
fn inspection_pins_detect_drift_before_publication() {
    let q = Queue::new();
    q.define("scan", &["a"]);
    let path = "scan/m.json";
    let pins = q.json(&["inspect", path]);
    let input = pins["input_sha256"].as_str().unwrap();
    let definition = pins["definition_sha256"].as_str().unwrap();
    let pool = pins["pool_sha256"].as_str().unwrap();
    let args = [
        "add",
        path,
        "--id",
        "scan",
        "--expect-input",
        input,
        "--expect-definition",
        definition,
        "--expect-pool",
        pool,
    ];
    fs::write(q.root().join("scan/code"), "different").unwrap();
    q.invoke(&args, 2);
    fs::write(q.root().join("scan/code"), "PRIVATE_SOURCE_scan\n").unwrap();
    for (flag, bad) in [
        ("--expect-definition", input),
        ("--expect-pool", definition),
        ("--priority", "256"),
    ] {
        q.invoke(&["add", path, "--id", "scan", flag, bad], 2);
    }
    q.invoke(&["add", path, "--id", "Uppercase"], 2);
    assert!(q.json(&["status"])["jobs"].as_array().unwrap().is_empty());
    q.invoke(&args, 0);
    q.status("scan", "queued", 0);
    assert!(q.calls().is_empty());
}

#[test]
fn priority_skips_blocked_work_and_pause_and_cancellation_survive_restart() {
    let q = Queue::new();
    q.add("low", &["a"], 0);
    q.add("paid", &["s"], 255);
    q.add("high", &["a"], 200);
    q.add("removed", &["a"], 100);
    q.invoke(&["cancel", "removed"], 0);
    q.invoke(&["pause"], 0);
    assert_eq!(q.json(&["status"])["paused"], true);
    q.json(&["work"]);
    assert!(q.calls().is_empty());
    q.invoke(&["resume"], 0);
    assert_eq!(q.json(&["status"])["paused"], false);
    q.json(&["work", "--jobs", "1"]);
    assert_eq!(q.calls(), "high a\nlow a\n");
    q.status("paid", "blocked", 0);
    q.status("removed", "cancelled", 0);
    q.invoke(&["retry", "paid"], 2);
    q.invoke(&["cancel", "high"], 2);
    q.json(&["work", "--allow", "subscription"]);
    q.status("paid", "verified", 1);
    assert_eq!(q.calls(), "high a\nlow a\npaid s\n");
}

#[test]
fn unrelated_completions_do_not_repeat_offline_probes() {
    let q = Queue::new();
    fs::write(q.root().join("b.offline"), "").unwrap();
    q.add("waiting", &["b"], 1);
    for i in 0..6 {
        q.add(&format!("available-{i}"), &["a"], 0);
    }
    let report = q.json(&["work", "--live", "--jobs", "1"]);
    assert_eq!(report["counts"]["verified"], 6);
    assert_eq!(report["counts"]["blocked"], 1);
    assert_eq!(report["units"], 6);
    assert_eq!(
        fs::read_to_string(q.root().join("offline-probes")).unwrap(),
        "b\n"
    );
    // A new drain starts fresh, including after a provider has recovered.
    fs::remove_file(q.root().join("b.offline")).unwrap();
    q.json(&["work", "--live", "--jobs", "1"]);
    q.status("waiting", "verified", 1);
    assert_eq!(q.calls().lines().count(), 7);
}

#[test]
fn an_already_passing_peer_releases_projected_capacity_without_spending() {
    for worker in ["a", "b"] {
        let q = Queue::new();
        if worker == "b" {
            // Different accounts can compete solely for a model window.
            let path = q.root().join("fleet.json");
            let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            pool["windows"] = json!({"shared":{"kind":"rolling","seconds":600,"limit":1}});
            pool["groups"]["a"]["windows"] = json!(["shared"]);
            pool["resources"]["b"]["windows"] = json!(["shared"]);
            fs::write(path, pool.to_string()).unwrap();
        }
        q.add("clean", &["a"], 1);
        q.add("repair", &[worker], 0);
        // Both jobs are scanned together. The higher-priority job occupies
        // the only slot or window until its baseline passes with no debit.
        let report = q.json(&["work", "--jobs", "2"]);
        assert_eq!(report["counts"]["already_passing"], 1);
        assert_eq!(report["counts"]["verified"], 1);
        assert_eq!(report["units"], 1);
        assert_eq!(q.calls(), format!("repair {worker}\n"));
    }
}

#[test]
fn a_live_consumer_accepts_late_work_while_an_independent_worker_is_busy() {
    let q = Queue::new();
    q.add("hold", &["a"], 0);
    thread::scope(|scope| {
        let running = scope.spawn(|| q.json(&["work", "--jobs", "2", "--for-seconds", "30"]));
        q.wait("hold.started");
        let live = q.json(&["status", "hold"]);
        assert_eq!(live["pending"], true);
        assert_eq!(live["units"], 1);
        q.invoke(&["work"], 2);
        q.invoke(&["cancel", "hold"], 2);
        q.add("late", &["b"], 1);
        q.wait("late.finished");
        assert!(!q.root().join("hold.finished").exists());
        q.invoke(&["pause"], 0);
        q.add("later", &["a"], 2);
        fs::write(q.root().join("release"), "").unwrap();
        q.wait("hold.finished");
        // Its slot is free. A queue that ignored the pause would use it now.
        thread::sleep(Duration::from_secs(1));
        q.json(&["stop"]);
        running.join().unwrap();
    });
    q.status("hold", "verified", 1);
    q.status("late", "verified", 1);
    q.status("later", "queued", 0);
    assert_eq!(q.calls(), "hold a\nlate b\n");
    q.invoke(&["resume"], 0);
    q.json(&["work"]);
    q.status("later", "verified", 1);
    assert_eq!(q.calls(), "hold a\nlate b\nlater a\n");
}

#[test]
fn a_worker_that_is_off_gets_no_call_until_it_is_on_again() {
    let q = Queue::new();
    let switch = |turn: &str| -> Value {
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(q.root())
            .args(["--pool", "fleet.json", "pool", turn, "a"])
            .output()
            .unwrap();
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let revision = switch("--on")["pool_sha256"].clone();
    let off = switch("--off");
    assert_eq!(off["ledger"]["off"], json!(["a"]));
    // Work that was queued before stays bound to the same pool.
    assert_eq!(off["pool_sha256"], revision);
    q.add("kept", &["a"], 1);
    q.add("other", &["b"], 0);
    thread::scope(|scope| {
        let running = scope.spawn(|| q.json(&["work", "--for-seconds", "9"]));
        q.wait("other.finished");
        assert!(!q.root().join("kept.started").exists());
        switch("--on");
        q.wait("kept.finished");
        q.json(&["stop"]);
        running.join().unwrap();
    });
    q.status("kept", "verified", 1);
    assert_eq!(q.calls(), "other b\nkept a\n");
}

#[test]
fn active_readers_keep_their_writer_slot_and_shared_window() {
    let q = Queue::new();
    let path = q.root().join("fleet.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["actions"]["team"] = json!({"readers":["a"],"writer":"b"});
    pool["default"] = json!("team");
    // The alias needs only the slot. The other account needs only the window.
    pool["resources"]["alias"] = pool["resources"]["b"].clone();
    pool["actions"]["alias"] = json!({"writer":"alias"});
    pool["windows"] = json!({"shared":{"kind":"rolling","seconds":600,"limit":1}});
    pool["resources"]["b"]["windows"] = json!(["shared"]);
    pool["groups"]["t"]["windows"] = json!(["shared"]);
    fs::write(path, pool.to_string()).unwrap();
    q.add("hold", &["a", "b"], 3);
    thread::scope(|scope| {
        let consumer = scope.spawn(|| q.json(&["work", "--jobs", "2", "--allow", "subscription"]));
        q.wait("hold.started");
        // The reader already holds a real reservation. Neither another
        // writer nor a different group using its window should get in.
        q.add("late", &["alias"], 2);
        q.add("shared", &["t"], 1);
        q.add("free", &["s"], 0);
        q.wait("free.finished");
        let during = q.calls();
        fs::write(q.root().join("release"), "").unwrap();
        consumer.join().unwrap();
        assert_eq!(during, "hold a\nfree s\n");
    });
    q.status("hold", "verified", 2);
    q.status("late", "verified", 1);
    q.status("shared", "blocked", 0);
    q.status("free", "verified", 1);
    assert_eq!(q.calls(), "hold a\nfree s\nhold b\nlate b\n");
}

#[test]
fn concurrent_claims_project_group_spend_before_the_first_dispatch() {
    let q = Queue::new();
    let path = q.root().join("fleet.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["groups"]["a"]["slots"] = json!(2);
    pool["groups"]["a"]["limit"] = json!(1);
    fs::write(path, pool.to_string()).unwrap();
    q.add("high", &["a"], 2);
    q.add("low", &["a"], 1);
    q.json(&["work", "--jobs", "2"]);
    q.status("high", "verified", 1);
    q.status("low", "blocked", 0);
    assert_eq!(q.calls(), "high a\n");
}

#[test]
fn incompatible_jobs_alone_never_refresh_collectors() {
    let q = Queue::new();
    let path = q.root().join("fleet.json");
    let marker = q.root().join("collected");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["windows"] = json!({"week":{"kind":"observed","max_age_seconds":60,"limit":100}});
    pool["groups"]["s"]["windows"] = json!(["week"]);
    pool["groups"]["t"]["windows"] = json!(["week"]);
    pool["collectors"] = json!({"test":{"windows":["week"],
        "command":["python3","-I","-S","-c",r#"import json, sys, time
from pathlib import Path
Path(sys.argv[1]).touch()
now = int(time.time())
# Both readings refer to one period, including after the first local debit.
print(json.dumps(dict(version=1,observed_at=now,windows=dict(week=dict(remaining_bps=10000,reset_at=4102444800)))))
"#,marker]}});
    fs::write(&path, pool.to_string()).unwrap();
    q.add("quota", &["s"], 1);
    q.json(&["work", "--all-in"]);
    q.status("quota", "paused", 1);
    fs::remove_file(&marker).unwrap();
    let changed_mode = q.json(&["work", "--refresh"]);
    assert_eq!(changed_mode["skipped"]["quota"], "requires_original_mode");
    assert!(!marker.exists());
    pool["groups"]["a"]["limit"] = json!(31);
    fs::write(path, pool.to_string()).unwrap();
    let changed_pool = q.json(&["work", "--all-in"]);
    assert_eq!(changed_pool["skipped"]["quota"], "pool_changed");
    assert!(!marker.exists());
    q.add("fresh", &["t"], 0);
    q.json(&["work", "--all-in"]);
    assert!(marker.exists());
    q.status("fresh", "verified", 1);
    assert_eq!(q.calls(), "quota s\nfresh t\n");
}

// The first reading exhausts an account until the next second. Every
// subsequent attempt is logged, including malformed responses and failures.
fn metered(mode: &str) -> Queue {
    let q = Queue::new();
    let path = q.root().join("fleet.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["windows"] = json!({"short":{"kind":"observed","max_age_seconds":30,"limit":10}});
    pool["resources"]["t"]["windows"] = json!(["short"]);
    pool["collectors"] = json!({"test":{"windows":["short"],
        "command":["python3","-I","-S","-c",r#"import json, sys, time
from pathlib import Path
log, mode = Path(sys.argv[1]), sys.argv[2]
first = not log.exists() and mode != "funded"
# Avoid racing the next whole-second boundary while committing the reading.
fraction = time.time() % 1
if first and fraction > .75:
    time.sleep(1 - fraction)
at = int(time.time())
with log.open("a") as stream:
    print(at, file=stream)
if not first:
    log.with_name("polled").touch()
if not first and mode == "fail":
    sys.exit(2)
reset = at + 1 if first and mode != "distant" else at if mode == "stale" else at + 600
print(json.dumps(dict(version=1, observed_at=at, windows=dict(
    short=dict(remaining_bps=0 if first else 10000, reset_at=reset)))))
"#,q.root().join("polls"),mode]}});
    fs::write(path, pool.to_string()).unwrap();
    q
}

fn assert_one_refresh_at_reset(q: &Queue) {
    let times: Vec<u64> = fs::read_to_string(q.root().join("polls"))
        .unwrap()
        .lines()
        .map(|s| s.parse().unwrap())
        .collect();
    assert_eq!(times.len(), 2, "{times:?}");
    assert!(times[1] > times[0], "{times:?}");
}

#[test]
fn a_fresh_reading_wakes_blocked_work_even_when_the_balance_is_unchanged() {
    let q = metered("funded");
    q.add("waiting", &["t"], 1);
    q.add("hold", &["a"], 0);
    fs::write(q.root().join("t.offline"), "").unwrap();
    thread::scope(|scope| {
        let consumer = scope.spawn(|| q.json(&["work", "--live", "--all-in", "--jobs", "1"]));
        q.wait("hold.started");
        q.status("waiting", "blocked", 0);
        fs::remove_file(q.root().join("t.offline")).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(q.root())
            .args(["--pool", "fleet.json", "usage", "--refresh"])
            .output()
            .unwrap();
        assert!(result.status.success());
        fs::write(q.root().join("release"), "").unwrap();
        assert_eq!(consumer.join().unwrap()["counts"]["verified"], 2);
    });
    assert_eq!(q.calls(), "hold a\nwaiting t\n");
}

#[test]
fn blocked_job_requires_a_fresh_observation_at_the_measured_reset() {
    let q = metered("ok");
    // The short window may already have rolled over when a slower source
    // returns. Only the short source needs a second call.
    let path = q.root().join("fleet.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let slow = q.root().join("weekly");
    pool["windows"]["week"] = json!({"kind":"observed","max_age_seconds":60,"limit":100});
    pool["groups"]["t"]["windows"] = json!(["week"]);
    pool["collectors"]["weekly"] = json!({"windows":["week"],
        "command":["python3","-I","-S","-c",r#"import json, sys, time
with open(sys.argv[1], "a") as stream:
    print("poll", file=stream)
time.sleep(1.4)
now = int(time.time())
print(json.dumps(dict(version=1,observed_at=now,windows=dict(
    week=dict(remaining_bps=10000,reset_at=now+600)))))
"#,slow]});
    fs::write(path, pool.to_string()).unwrap();
    q.add("ready", &["t"], 0);
    q.shift(&["--allow", "subscription", "--refresh"], || {
        q.wait("ready.finished");
    });
    assert_one_refresh_at_reset(&q);
    assert_eq!(fs::read_to_string(slow).unwrap(), "poll\n");
    q.status("ready", "verified", 1);
    assert_eq!(q.calls(), "ready t\n");
}

#[test]
fn paused_job_can_refresh_an_authorized_successor_while_the_original_group_cools() {
    let q = metered("ok");
    q.add("quota-switch", &["s", "t"], 0);
    q.shift(&["--all-in"], || q.wait("quota-switch.finished"));
    assert_one_refresh_at_reset(&q);
    q.status("quota-switch", "verified", 2);
    assert_eq!(q.calls(), "quota-switch s\nquota-switch t\n");
}

#[test]
fn failed_and_stale_reset_polls_block_without_repeated_calls() {
    thread::scope(|scope| {
        for mode in ["stale", "fail"] {
            scope.spawn(move || {
                let q = metered(mode);
                q.add("blocked", &["t"], 1);
                q.shift(&["--all-in"], || {
                    q.wait("polled");
                    // In a later second, a job with a lower priority shows
                    // that the queue has looked at the blocked one again.
                    thread::sleep(Duration::from_secs(1));
                    q.add("after", &["a"], 0);
                    q.wait("after.finished");
                });
                assert_one_refresh_at_reset(&q);
                q.status("blocked", "blocked", 0);
                assert_eq!(q.calls(), "after a\n");
            });
        }
    });
}

#[test]
fn a_later_collector_waits_until_a_slot_can_admit_its_job() {
    let q = metered("distant");
    q.add("hold", &["a"], 10);
    q.add("blocked", &["t"], 0);
    thread::scope(|scope| {
        let consumer = scope.spawn(|| q.json(&["work", "--jobs", "1", "--all-in"]));
        q.wait("hold.started");
        let early = q.root().join("polls").exists();
        fs::write(q.root().join("release"), "").unwrap();
        consumer.join().unwrap();
        assert!(
            !early,
            "polled a lower-priority job before the only slot opened"
        );
    });
    assert!(q.root().join("polls").exists());
    q.status("hold", "verified", 1);
    q.status("blocked", "blocked", 0);
}

#[test]
fn blocked_front_job_still_yields_to_the_next_metered_job() {
    let q = metered("funded");
    let path = q.root().join("fleet.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["resources"]["a"]["disabled"] = json!(true);
    fs::write(path, pool.to_string()).unwrap();
    q.add("disabled", &["a"], 10);
    q.add("ready", &["t"], 0);
    q.json(&["work", "--jobs", "1", "--all-in"]);
    q.status("disabled", "blocked", 0);
    q.status("ready", "verified", 1);
    assert_eq!(q.calls(), "ready t\n");
}

#[test]
fn local_only_jobs_skip_collectors_even_when_refreshing() {
    let q = metered("ok");
    q.add("local", &["a"], 0);
    q.json(&["work", "--all-in"]);
    q.add("ungranted", &["a", "t"], 0);
    q.json(&["work", "--refresh"]);
    let path = q.root().join(".spool/capacity.json");
    let mut ledger: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    ledger["cooldowns"] = json!({"t":4102444800_u64});
    fs::write(path, ledger.to_string()).unwrap();
    q.add("cooling", &["a", "t"], 0);
    q.json(&["work", "--all-in"]);
    assert_eq!(q.calls(), "local a\nungranted a\ncooling a\n");
    assert!(!q.root().join("polls").exists());
}

#[test]
fn held_verifier_failure_requires_explicit_retry_and_reuses_the_confirmed_reply() {
    let q = Queue::new();
    q.add("repair", &["a"], 0);
    let offline = q.root().join("offline");
    fs::write(&offline, "").unwrap();
    q.json(&["work"]);
    q.status("repair", "held", 1);
    fs::remove_file(offline).unwrap();
    q.json(&["work"]);
    q.status("repair", "held", 1);
    q.invoke(&["retry", "repair"], 0);
    q.json(&["work"]);
    q.status("repair", "verified", 1);
    q.invoke(&["retry", "repair"], 2);
    assert_eq!(q.calls(), "repair a\n");
}

#[test]
fn known_quota_stops_can_handoff_or_pause_without_duplicate_spend() {
    let q = Queue::new();
    q.add("quota-route", &["s", "b"], 0);
    q.json(&["work", "--all-in"]);
    q.status("quota-route", "verified", 2);
    assert_eq!(q.calls(), "quota-route s\nquota-route b\n");
    let q = Queue::new();
    q.add("quota", &["s"], 1);
    q.add("independent", &["a"], 0);
    for _ in 0..2 {
        q.json(&["work", "--all-in", "--jobs", "1"]);
        q.status("quota", "paused", 1);
        q.status("independent", "verified", 1);
    }
    assert_eq!(
        q.json(&["work"])["skipped"]["quota"],
        "requires_original_mode"
    );
    assert_eq!(q.calls(), "quota s\nindependent a\n");
}

#[test]
fn timed_consumer_retries_at_the_rolling_reset_without_a_new_submission() {
    let q = Queue::new();
    let path = q.root().join("fleet.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["windows"] = json!({"short":{"kind":"rolling","seconds":2,"limit":1}});
    pool["groups"]["s"]["windows"] = json!(["short"]);
    fs::write(path, pool.to_string()).unwrap();
    q.add("quota-reset", &["s"], 1);
    q.shift(&["--all-in"], || q.wait("quota-reset.finished"));
    q.status("quota-reset", "verified", 2);
    assert_eq!(q.calls(), "quota-reset s\nquota-reset s\n");
}

#[test]
fn drain_rechecks_a_paused_handoff_after_a_concurrent_writer_frees_its_slot() {
    let q = Queue::new();
    q.add("hold", &["t"], 1);
    let result = thread::scope(|scope| {
        let drain = scope.spawn(|| q.json(&["work", "--all-in", "--jobs", "2"]));
        q.wait("hold.started");
        q.add("quota-switch", &["s", "t"], 0);
        q.wait("quota-switch.paused");
        // The worker marker alone does not show that the controller has
        // already tried to find a successor while the slot was occupied.
        let start = Instant::now();
        while q.json(&["status", "quota-switch"])["status"] != "paused" {
            assert!(start.elapsed() < Duration::from_secs(8));
            thread::sleep(Duration::from_millis(25));
        }
        fs::write(q.root().join("release"), "").unwrap();
        drain.join().unwrap()
    });
    q.status("hold", "verified", 1);
    q.status("quota-switch", "verified", 2);
    assert_eq!(result["finished"], 2);
    assert_eq!(result["units"], 3);
    assert_eq!(q.calls(), "hold t\nquota-switch s\nquota-switch t\n");
    assert_eq!(q.json(&["status", "quota-switch"])["handoffs"], 1);
    assert_eq!(q.json(&["work", "--all-in"])["finished"], 0);
    assert_eq!(q.calls(), "hold t\nquota-switch s\nquota-switch t\n");
}

#[test]
fn simultaneous_resumes_share_the_last_writers_probe_and_dispatch_slots() {
    let q = Queue::new();
    q.add("quota-first", &["s", "b"], 1);
    q.add("quota-second", &["t", "b"], 0);
    fs::write(q.root().join("b.offline"), "").unwrap();
    let shift = ["work", "--all-in", "--live", "--jobs", "2"];
    let paused = q.json(&shift);
    assert_eq!(paused["counts"]["paused"], 2);
    for job in paused["jobs"].as_array().unwrap() {
        assert_eq!(job["handoffs"], 0);
    }
    fs::remove_file(q.root().join("b.offline")).unwrap();
    fs::write(q.root().join("count-probes"), "").unwrap();
    let done = q.json(&shift);
    assert_eq!(done["counts"]["verified"], 2);
    assert_eq!(done["units"], 4);
    for job in done["jobs"].as_array().unwrap() {
        assert_eq!(job["handoffs"], 1);
        assert_eq!(job["writer"], "b");
    }
    assert_eq!(
        fs::read_to_string(q.root().join("probes")).unwrap(),
        "b\nb\n"
    );
    assert_eq!(q.calls().lines().count(), 4);
}

#[test]
fn two_paused_jobs_cannot_keep_a_single_drain_alive_by_waking_each_other() {
    for slots in ["1", "2"] {
        let q = Queue::new();
        q.add("quota-first", &["s"], 1);
        q.add("quota-second", &["t"], 0);
        let mut child = q
            .command(&["work", "--all-in", "--jobs", slots])
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let start = Instant::now();
        loop {
            if let Some(exit) = child.try_wait().unwrap() {
                assert!(exit.success());
                break;
            }
            if start.elapsed() > Duration::from_secs(10) {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("single drain remained active with only paused jobs");
            }
            thread::sleep(Duration::from_millis(25));
        }
        q.status("quota-first", "paused", 1);
        q.status("quota-second", "paused", 1);
        let calls = q.calls();
        let mut lines: Vec<_> = calls.lines().collect();
        lines.sort();
        assert_eq!(lines, ["quota-first s", "quota-second t"]);
    }
}

#[test]
fn terminal_and_uncertain_outcomes_are_never_dispatched_again() {
    let q = Queue::new();
    q.add("lost", &["b"], 3);
    q.add("bad", &["a"], 2);
    q.add("clean", &["a"], 1);
    for _ in 0..2 {
        q.json(&["work", "--jobs", "1"]);
        q.status("lost", "uncertain", 1);
        q.status("bad", "failed", 1);
        q.status("clean", "already_passing", 0);
    }
    q.invoke(&["retry", "lost"], 2);
    q.invoke(&["cancel", "lost"], 2);
    // This fixture's lost worker exited before its first work pass returned.
    let settled = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(q.root())
        .args([
            "--pool",
            "fleet.json",
            "settle",
            "q-lost",
            "--workers-stopped",
        ])
        .output()
        .unwrap();
    assert!(settled.status.success());
    q.status("lost", "abandoned", 1);
    q.json(&["work"]);
    assert_eq!(q.calls(), "lost b\nbad a\n");
}

#[test]
fn uncertain_handoff_preserves_the_last_reply_and_charge_through_settlement() {
    let q = Queue::new();
    q.define("study-loss", &["a", "b"]);
    let path = q.root().join("study-loss/m.json");
    let mut mission: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    mission["budget"] = json!(3);
    mission["attempts"] = json!(3);
    fs::write(path, mission.to_string()).unwrap();
    q.json(&["add", "study-loss/m.json", "--id", "study-loss"]);
    let work = ["work", "--all-in", "--learn"];
    let (running, report) = thread::scope(|scope| {
        let drain = scope.spawn(|| q.json(&work));
        q.wait("backup.started");
        let running = q.json(&["status", "study-loss"]);
        fs::write(q.root().join("release"), "").unwrap();
        (running, drain.join().unwrap())
    });
    let raw = |args: &[&str], code| {
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(q.root())
            .args(["--pool", "fleet.json"])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        assert!(!String::from_utf8_lossy(&out.stdout).contains("PRIVATE_"));
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let held = q.json(&["status", "study-loss"]);
    let run = raw(&["status", "q-study-loss"], 1);
    let receipt = q.root().join(".spool/queue/jobs/study-loss/receipt.json");
    let stored: Value = serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
    assert_eq!(stored["status"], "uncertain");
    assert_eq!(held["reason"], "unconfirmed_dispatch");
    assert_eq!(held["stage"], "terminal");
    assert_eq!(held["status"], "uncertain");
    assert_eq!(held["pending"], true);
    q.invoke(&["retry", "study-loss"], 2);
    assert_eq!(q.json(&work)["finished"], 0);
    // The synthetic backup has exited. Settlement retains all three debits.
    raw(&["settle", "q-study-loss", "--workers-stopped"], 0);
    let settled = q.json(&["status", "study-loss"]);
    let final_run = raw(&["status", "q-study-loss"], 1);
    // Older consumers left these fields empty on uncertain receipts. Even
    // after settlement, the bound run still has the confirmed reply.
    let mut legacy: Value = serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
    legacy["writer"] = Value::Null;
    legacy["handoffs"] = json!(0);
    fs::write(&receipt, legacy.to_string()).unwrap();
    let recovered = q.json(&["status", "study-loss"]);
    for row in [&settled, &recovered, &final_run] {
        assert_eq!(row["status"], "abandoned");
        assert_eq!(row["pending"], false);
    }
    assert_eq!(q.json(&work)["finished"], 0);
    assert_eq!(q.calls(), "study-loss a\nstudy-loss a\nstudy-loss b\n");
    assert_eq!(raw(&["usage"], 0)["spent"], json!({"a":2,"b":1}));
    assert_eq!(running["status"], "running");
    assert_eq!(running["pending"], true);
    for row in [
        &run,
        &held,
        &stored,
        &report["jobs"][0],
        &final_run,
        &settled,
        &recovered,
        &running,
    ] {
        assert_eq!(row["units"], 3, "{row}");
        assert_eq!(row["handoffs"], 1, "{row}");
        assert_eq!(row["writer"], "a", "{row}");
    }
}

#[test]
fn consumer_crash_after_dispatch_keeps_the_reservation_and_never_replays() {
    let q = Queue::new();
    q.add("interrupted", &["a"], 1);
    let mut process = q.command(&["work"]).stdout(Stdio::null()).spawn().unwrap();
    q.wait("interrupted.started");
    let during = q.json(&["status"]);
    process.kill().unwrap();
    process.wait().unwrap();
    fs::write(q.root().join("release"), "").unwrap();
    q.wait("interrupted.finished");
    assert_eq!(during["consumer_active"], true);
    assert_eq!(q.json(&["status"])["consumer_active"], false);
    // Repeating the submission must not report the lost call as running.
    let again = q.json(&[
        "add",
        "interrupted/m.json",
        "--id",
        "interrupted",
        "--priority",
        "1",
    ]);
    assert_eq!(again["duplicate"], true);
    assert_eq!(again["status"], "uncertain", "{again}");
    assert_eq!(again["pending"], true);
    assert_eq!(again["units"], 1);
    q.add("recovery", &["b"], 0);
    q.json(&["work"]);
    q.status("interrupted", "uncertain", 1);
    q.status("recovery", "verified", 1);
    assert_eq!(q.calls(), "interrupted a\nrecovery b\n");
    let ledger: Value =
        serde_json::from_slice(&fs::read(q.root().join(".spool/capacity.json")).unwrap()).unwrap();
    assert_eq!(ledger["pending"]["q-interrupted"]["total_units"], 1);
    // Settlement is separate from the queue and must also recover a receipt
    // written before a crash, when the run was still marked as running.
    let receipt = q.root().join(".spool/queue/jobs/interrupted/receipt.json");
    let mut old: Value = serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
    old["status"] = json!("running");
    old["units"] = json!(0);
    fs::write(&receipt, old.to_string()).unwrap();
    let settled = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(q.root())
        .args([
            "--pool",
            "fleet.json",
            "settle",
            "q-interrupted",
            "--workers-stopped",
        ])
        .output()
        .unwrap();
    assert!(settled.status.success(), "{settled:?}");
    q.status("interrupted", "abandoned", 1);
    assert_eq!(q.json(&["work"])["finished"], 0);
    assert_eq!(q.calls(), "interrupted a\nrecovery b\n");
    assert_eq!(fs::read_to_string(&receipt).unwrap(), old.to_string());
}

#[test]
fn local_outcomes_break_ties_only_when_supported_by_real_terminal_checks() {
    let q = Queue::new();
    for (name, action) in [
        ("study-a1", "a"),
        ("study-a2", "a"),
        ("study-b1", "b"),
        ("study-b2", "b"),
    ] {
        q.add(name, &[action], 1);
    }
    q.add("study-transfer", &["a", "b"], 0);
    let report = q.json(&["work", "--learn", "--jobs", "1", "--live"]);
    assert_eq!(report["counts"], json!({"failed":2,"verified":3}));
    assert_eq!(report["units"], 5);
    assert!(
        report["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|j| j["evidence_recorded"] == true)
    );
    let win = q.json(&["status", "study-transfer"]);
    assert_eq!(win["learned"], true);
    assert_eq!(win["writer"], "b");
    let run = fs::read(q.root().join(".spool/runs/q-study-transfer/record.json")).unwrap();
    let rec: Value = serde_json::from_slice(&run).unwrap();
    let learning = &rec["events"][0]["detail"]["learning"];
    assert_eq!(learning["default_action"], "a");
    assert_eq!(learning["preferred"], "b");
    assert_eq!(learning["evidence"]["actions"]["a"]["verified"], 0);
    assert_eq!(learning["evidence"]["actions"]["b"]["verified"], 2);
    let history = fs::read_to_string(q.root().join(".spool/outcomes.json")).unwrap();
    assert!(!history.contains("PRIVATE_") && !history.contains("study"));
    q.add("study-only-a", &["a"], 1);
    q.json(&["work", "--learn", "--live"]);
    q.status("study-only-a", "failed", 1);
    q.add("study-fresh", &["a", "b"], 1);
    q.json(&["work", "--learn"]);
    q.status("study-fresh", "failed", 1);
    let off = q.json(&["status", "study-fresh"]);
    assert_eq!(off["learned"], false);
}

#[test]
fn malformed_receipts_are_isolated_and_never_replaced_by_fresh_work() {
    let q = Queue::new();
    q.add("broken", &["a"], 1);
    q.add("ready", &["a"], 0);
    fs::write(
        q.root().join(".spool/queue/jobs/broken/receipt.json"),
        b"PRIVATE_NOT_JSON",
    )
    .unwrap();
    let out = q.json(&["work"]);
    assert_eq!(out["unreadable"], json!(["broken"]));
    q.status("ready", "verified", 1);
    assert_eq!(q.calls(), "ready a\n");
}

#[test]
fn latest_possible_expiry_is_reported_and_still_outranks_unmetered_local_work() {
    let q = Queue::new();
    let path = q.root().join("fleet.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["groups"]["s"]["expires_at"] = json!(u64::MAX);
    fs::write(path, pool.to_string()).unwrap();
    q.add("far", &["a", "s"], 0);
    q.json(&["work", "--allow", "subscription"]);
    let record: Value =
        serde_json::from_slice(&fs::read(q.root().join(".spool/runs/q-far/record.json")).unwrap())
            .unwrap();
    assert_eq!(record["events"][0]["detail"]["next_reset"], json!(u64::MAX));
    assert_eq!(q.calls(), "far s\n");
}

#[test]
fn stop_drains_claims_and_leaves_late_jobs_for_the_next_consumer() {
    let q = Queue::new();
    assert_eq!(q.json(&["stop"])["stop_requested"], false);
    q.add("hold", &["a"], 0);
    thread::scope(|scope| {
        let running = scope.spawn(|| q.json(&["work", "--jobs", "2", "--for-seconds", "30"]));
        q.wait("hold.started");
        assert_eq!(q.json(&["stop"])["stop_requested"], true);
        assert_eq!(q.json(&["status"])["stopping"], true);
        q.add("late", &["b"], 1);
        assert_eq!(q.json(&["status", "hold"])["stopping"], true);
        fs::write(q.root().join("release"), b"").unwrap();
        let result = running.join().unwrap();
        assert_eq!(result["status"], "stopped");
        assert_eq!(result["consumer_active"], false);
    });
    q.status("hold", "verified", 1);
    q.status("late", "queued", 0);
    q.json(&["work"]);
    assert_eq!(q.calls(), "hold a\nlate b\n");
}

#[test]
fn a_drain_with_a_limit_starts_nothing_after_it() {
    let q = Queue::new();
    q.add("hold", &["a"], 1);
    q.add("late", &["a"], 0);
    thread::scope(|scope| {
        let running = scope.spawn(|| q.json(&["work", "--jobs", "1", "--at-most", "1"]));
        q.wait("hold.started");
        thread::sleep(Duration::from_secs(1));
        fs::write(q.root().join("release"), "").unwrap();
        assert_eq!(running.join().unwrap()["status"], "stopped");
    });
    q.status("hold", "verified", 1);
    q.status("late", "queued", 0);
}

#[test]
fn checkpoint_stop_defers_a_quota_handoff_until_the_same_mode_resumes() {
    let q = Queue::new();
    assert_eq!(q.json(&["stop", "--checkpoint"])["checkpoint"], false);
    q.add("quota-switch", &["s", "b"], 0);
    let work = ["work", "--all-in", "--live", "--learn"];
    let paused = q.stop_at(&work, "quota-switch.started", true);
    assert_eq!(paused["status"], "paused");
    assert_eq!(paused["reason"], "checkpoint_requested");
    assert_eq!(paused["units"], 1);
    assert_eq!(paused["pending"], false);
    assert_eq!(paused["handoffs"], 0);
    assert_eq!(q.calls(), "quota-switch s\n");
    let wrong = q.json(&["work", "--all-in", "--live"]);
    assert_eq!(wrong["skipped"]["quota-switch"], "requires_original_mode");
    let job = &q.json(&work)["jobs"][0];
    assert_eq!(job["status"], "verified");
    assert_eq!(job["action"], "s");
    assert_eq!(job["writer"], "b");
    assert_eq!(job["handoffs"], 1);
    assert_eq!(job["units"], 2);
    assert_eq!(q.json(&work)["finished"], 0);
    assert_eq!(q.calls(), "quota-switch s\nquota-switch b\n");
}

#[test]
fn checkpoint_stop_persists_verifier_feedback_while_plain_stop_finishes_the_retry() {
    for checkpoint in [true, false] {
        let q = Queue::new();
        q.add_retry();
        let work = ["work", "--all-in", "--live", "--learn"];
        let job = q.stop_at(&work, "checkpoint-retry.started", checkpoint);
        if checkpoint {
            assert_eq!(job["status"], "paused");
            assert_eq!(job["units"], 1);
            assert_eq!(q.calls(), "checkpoint-retry a\n");
            let path = q.root().join(".spool/runs/q-checkpoint-retry/record.json");
            let record: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            let events = record["events"].as_array().unwrap();
            assert!(!record["events"].to_string().contains("PRIVATE_"));
            let pause = events.last().unwrap();
            assert_eq!(pause["event"], "paused");
            assert_eq!(
                pause["detail"],
                json!({"step":2,"role":"writer","reason":"checkpoint_requested"})
            );
            let check = &events[events.len() - 2];
            assert_eq!(check["event"], "check");
            assert_eq!(check["detail"]["hint_count"], 1);
            assert_eq!(q.json(&work)["finished"], 1);
        } else {
            assert_eq!(job["status"], "verified");
        }
        q.status("checkpoint-retry", "verified", 2);
        assert_eq!(q.json(&work)["finished"], 0);
        assert_eq!(q.calls(), "checkpoint-retry a\ncheckpoint-retry a\n");
    }
}

#[test]
fn checkpoint_after_review_keeps_the_joined_brief_for_the_writer() {
    let q = Queue::new();
    let path = q.root().join("fleet.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["actions"] = json!({"team":{"readers":["a"],"writer":"b"}});
    pool["default"] = json!("team");
    fs::write(path, pool.to_string()).unwrap();
    q.add("checkpoint-team", &["a", "b"], 0);
    let paused = q.stop_at(&["work"], "checkpoint-team.started", true);
    assert_eq!(paused["status"], "paused");
    assert_eq!(paused["writer"], Value::Null);
    assert_eq!(q.calls(), "checkpoint-team a\n");
    q.json(&["work"]);
    q.status("checkpoint-team", "verified", 2);
    assert_eq!(q.calls(), "checkpoint-team a\ncheckpoint-team b\n");
}

#[test]
fn checkpoint_during_preflight_prevents_the_first_reservation() {
    let q = Queue::new();
    q.add("preflight", &["a"], 0);
    let work = ["work", "--live"];
    let job = q.stop_at(&work, "preflight.blocked", true);
    assert_eq!(job["status"], "paused");
    assert_eq!(job["units"], 0);
    assert_eq!(job["pending"], false);
    assert!(q.calls().is_empty());
    q.json(&work);
    q.status("preflight", "verified", 1);
    assert_eq!(q.calls(), "preflight a\n");
}

#[test]
fn checkpoint_stop_keeps_verified_and_uncertain_calls_in_their_final_states() {
    for (id, status) in [("hold", "verified"), ("lost", "uncertain")] {
        let q = Queue::new();
        q.add(id, &["a"], 0);
        let work = ["work", "--all-in"];
        let job = q.stop_at(&work, &format!("{id}.started"), true);
        assert_eq!(job["status"], status);
        assert_eq!(job["pending"], status == "uncertain");
        assert_eq!(q.json(&work)["finished"], 0);
        q.status(id, status, 1);
        assert_eq!(q.calls(), format!("{id} a\n"));
    }
}

#[test]
fn history_damage_holds_only_decisions_that_need_the_tie_breaker() {
    let q = Queue::new();
    q.add("tied", &["a", "b"], 1);
    q.add("single", &["a"], 0);
    let history = q.root().join(".spool/outcomes.json");
    fs::write(&history, b"PRIVATE_BAD_HISTORY").unwrap();
    q.json(&["work", "--learn"]);
    q.status("tied", "held", 0);
    assert_eq!(q.json(&["status", "tied"])["reason"], "history_unavailable");
    q.status("single", "verified", 1);
    assert_eq!(
        q.json(&["status", "single"])["reason"],
        "history_write_failed"
    );
    fs::remove_file(history).unwrap();
    q.json(&["retry", "tied"]);
    q.json(&["work", "--learn"]);
    q.status("tied", "verified", 1);
    assert_eq!(q.calls(), "single a\ntied a\n");
}

#[test]
fn only_an_untouched_bound_plan_can_bridge_an_interrupted_claim() {
    // Kill the consumer during its baseline check. A plan is durable and no
    // dispatch is possible yet. Restore only the pre-claim receipt to model
    // a loss of power between the checkpoint rename and receipt replacement.
    let q = Queue::new();
    q.define("before", &["a"]);
    let path = q.root().join("before/m.json");
    let mut m: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    m["verify"] = json!([
        "sh",
        "-c",
        r#"if ! test -e "$1"; then touch "$1"; sleep 0.8; fi; grep -qx fixed code"#,
        "check",
        q.root().join("baseline")
    ]);
    fs::write(&path, m.to_string()).unwrap();
    q.invoke(&["add", "before/m.json", "--id", "before"], 0);
    let receipt = q.root().join(".spool/queue/jobs/before/receipt.json");
    let unclaimed = fs::read(&receipt).unwrap();
    let mut child = q.command(&["work"]).stdout(Stdio::null()).spawn().unwrap();
    q.wait("baseline");
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(q.calls().is_empty());
    fs::write(&receipt, &unclaimed).unwrap();
    q.json(&["work"]);
    q.status("before", "verified", 1);
    assert_eq!(q.calls(), "before a\n");
    // A completed checkpoint is never treated as a fresh plan.
    fs::write(receipt, &unclaimed).unwrap();
    q.json(&["work"]);
    q.status("before", "held", 0);
    assert_eq!(q.calls(), "before a\n");
}

#[test]
fn an_oversized_wire_request_is_excluded_before_reservation() {
    let q = Queue::new();
    let pool = q.root().join("fleet.json");
    let mut p: Value = serde_json::from_slice(&fs::read(&pool).unwrap()).unwrap();
    p["resources"]["a"]["context_bytes"] = json!(4194304);
    fs::write(pool, p.to_string()).unwrap();
    q.define("escaped", &["a"]);
    fs::write(q.root().join("escaped/code"), "\"".repeat(1_100_000)).unwrap();
    q.invoke(&["add", "escaped/m.json", "--id", "escaped"], 0);
    let report = q.json(&["work", "--all-in", "--live"]);
    assert_eq!(report["counts"], json!({"blocked":1}));
    assert!(q.calls().is_empty());
    assert_eq!(report["units"], 0);
    assert_eq!(report["jobs"][0]["pending"], false);
}

#[test]
fn drain_reconsiders_a_reset_crossed_during_a_later_poll_without_waiting_for_a_future_one() {
    let q = metered("ok");
    let path = q.root().join("fleet.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["windows"]["slow"] = json!({"kind":"observed","max_age_seconds":60,"limit":100});
    pool["groups"]["s"]["windows"] = json!(["slow"]);
    pool["collectors"]["later"] = json!({"windows":["slow"],
        "command":["python3","-I","-S","-c",r#"import json, sys, time
with open(sys.argv[1], "a") as stream:
    print("poll", file=stream)
time.sleep(1.1)
now = int(time.time())
print(json.dumps(dict(version=1,observed_at=now,windows=dict(
    slow=dict(remaining_bps=0,reset_at=now+600)))))
"#,q.root().join("later")]});
    fs::write(path, pool.to_string()).unwrap();
    q.add("first", &["t"], 10);
    q.add("later-job", &["s"], 0);
    q.json(&["work", "--all-in", "--jobs", "1"]);
    q.status("first", "verified", 1);
    q.status("later-job", "blocked", 0);
    assert_one_refresh_at_reset(&q);
    assert_eq!(
        fs::read_to_string(q.root().join("later")).unwrap(),
        "poll\n"
    );
    assert_eq!(q.calls(), "first t\n");
}

#[test]
fn a_note_sent_during_a_call_reaches_the_next_agent_and_never_becomes_evidence() {
    // The same job without a note is the control: it does count as evidence.
    let plain = Queue::new();
    plain.add_retry();
    plain.json(&["work", "--learn"]);
    let row = plain.json(&["status", "checkpoint-retry"]);
    assert_eq!(row["evidence_recorded"], true);
    assert_eq!(row["notes"], Value::Null);

    let q = Queue::new();
    q.add_retry();
    fs::write(q.root().join("gate-worker"), "").unwrap();
    thread::scope(|scope| {
        let work = scope.spawn(|| q.json(&["work", "--learn"]));
        q.wait("checkpoint-retry.started");
        // The queue names the agent on the open call, not just the last writer.
        let row = q.json(&["status", "checkpoint-retry"]);
        assert_eq!(row["writer"], Value::Null);
        assert_eq!(row["calling"]["workers"], json!(["a"]));
        assert_eq!(row["calling"]["role"], "writer");
        assert_eq!(row["calling"]["step"], 1);
        let sent = q.note("checkpoint-retry", "PRIVATE_NOTE keep\nthe cache", 0);
        assert_eq!(sent["duplicate"], false);
        assert_eq!(sent["notes"][0]["state"], "waiting");
        // A double click must not send the same text twice.
        let again = q.note("checkpoint-retry", " PRIVATE_NOTE keep\nthe cache\n", 0);
        assert_eq!(again["duplicate"], true);
        assert_eq!(again["notes"].as_array().unwrap().len(), 1);
        fs::write(q.root().join("release"), "").unwrap();
        work.join().unwrap();
    });
    q.status("checkpoint-retry", "verified", 2);
    let row = q.json(&["status", "checkpoint-retry"]);
    assert_eq!(row["evidence_recorded"], false);
    assert_eq!(row["notes"], 1);
    assert_eq!(row["calling"], Value::Null);

    let goals = q.goals();
    assert_eq!(goals.len(), 2);
    assert_eq!(goals[0].2, "PRIVATE_GOAL:checkpoint-retry");
    assert!(goals[1].2.starts_with("PRIVATE_GOAL:checkpoint-retry\n\n"));
    assert!(goals[1].2.ends_with("\n- PRIVATE_NOTE keep\n  the cache"));

    let events = q.events("checkpoint-retry");
    assert!(!json!(events).to_string().contains("PRIVATE_"));
    let sent: Vec<_> = events
        .iter()
        .filter(|e| e["event"] == "dispatch")
        .map(|e| e["detail"]["notes"].clone())
        .collect();
    assert_eq!(sent, [Value::Null, json!([1])]);
    let report = q.notes("checkpoint-retry");
    assert_eq!(report["open"], false);
    assert_eq!(report["notes"][0]["state"], "sent");
    let to = &report["notes"][0]["recipients"];
    assert_eq!(to.as_array().unwrap().len(), 1);
    assert_eq!(to[0]["worker"], "a");
    assert_eq!(to[0]["step"], 2);
    assert_eq!(to[0]["replied"], true);
    let refused = q.note("checkpoint-retry", "PRIVATE_NOTE late", 2);
    assert!(
        refused["error"]
            .as_str()
            .unwrap()
            .contains("no agent would read")
    );
}

#[test]
fn a_note_that_misses_the_last_call_is_reported_unread() {
    let q = Queue::new();
    q.add("solo", &["a"], 0);
    fs::write(q.root().join("gate-worker"), "").unwrap();
    thread::scope(|scope| {
        let work = scope.spawn(|| q.json(&["work", "--learn"]));
        q.wait("solo.started");
        q.note("solo", "PRIVATE_NOTE", 0);
        fs::write(q.root().join("release"), "").unwrap();
        work.join().unwrap();
    });
    q.status("solo", "verified", 1);
    assert_eq!(q.notes("solo")["notes"][0]["state"], "unread");
    // No agent saw it, so the result still describes the route alone.
    assert_eq!(q.json(&["status", "solo"])["evidence_recorded"], true);
    q.invoke(&["patch", "solo"], 0);
}

#[test]
fn a_waiting_job_carries_its_notes_to_every_agent_across_a_pause() {
    let q = Queue::new();
    let path = q.root().join("fleet.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["actions"] = json!({"team":{"readers":["a"],"writer":"b"}});
    pool["default"] = json!("team");
    fs::write(path, pool.to_string()).unwrap();
    q.add("checkpoint-team", &["a", "b"], 0);
    q.note("checkpoint-team", "PRIVATE_NOTE first", 0);
    let paused = q.stop_at(&["work"], "checkpoint-team.started", true);
    assert_eq!(paused["reason"], "checkpoint_requested");
    q.note("checkpoint-team", "PRIVATE_NOTE second", 0);
    q.json(&["work"]);
    q.status("checkpoint-team", "verified", 2);
    let goals = q.goals();
    assert_eq!((goals[0].0.as_str(), goals[0].1.as_str()), ("a", "reader"));
    assert!(goals[0].2.ends_with("\n- PRIVATE_NOTE first"));
    assert_eq!((goals[1].0.as_str(), goals[1].1.as_str()), ("b", "writer"));
    assert!(
        goals[1]
            .2
            .ends_with("\n- PRIVATE_NOTE first\n- PRIVATE_NOTE second")
    );
    let notes = q.notes("checkpoint-team");
    let names = |n: usize| -> Vec<_> {
        let to = notes["notes"][n]["recipients"].as_array().unwrap();
        to.iter().map(|r| r["worker"].clone()).collect()
    };
    assert_eq!(names(0), ["a", "b"]);
    assert_eq!(names(1), ["b"]);
}

#[test]
fn an_agent_that_stopped_for_quota_is_not_listed_as_a_recipient() {
    let q = Queue::new();
    q.add("quota-switch", &["s", "b"], 0);
    q.note("quota-switch", "PRIVATE_NOTE", 0);
    q.json(&["work", "--all-in", "--live"]);
    q.status("quota-switch", "verified", 2);
    assert_eq!(q.calls(), "quota-switch s\nquota-switch b\n");
    assert!(q.goals().iter().all(|g| g.2.contains("PRIVATE_NOTE")));
    let to = q.notes("quota-switch")["notes"][0]["recipients"].clone();
    assert_eq!(to.as_array().unwrap().len(), 1);
    assert_eq!(to[0]["worker"], "b");
}

#[test]
fn notes_that_do_not_fit_are_left_out_without_costing_the_job_its_agent() {
    let q = Queue::new();
    q.add("full", &["a"], 0);
    for n in 1..=8 {
        q.note("full", &format!("PRIVATE_NOTE {n} {}", "x".repeat(1900)), 0);
    }
    let refused = q.note("full", "PRIVATE_NOTE nine", 2);
    assert!(refused["error"].as_str().unwrap().contains("already has 8"));
    q.json(&["work"]);
    q.status("full", "verified", 1);
    let report = q.notes("full");
    let states: Vec<_> = report["notes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["state"].as_str().unwrap())
        .collect();
    // The newest notes win when the agent's context cannot hold them all.
    assert_eq!(states[..4], ["too_large"; 4]);
    assert_eq!(states[4..], ["sent"; 4]);
    let goal = &q.goals()[0].2;
    assert!(!goal.contains("PRIVATE_NOTE 4") && goal.contains("PRIVATE_NOTE 5"));
}

#[test]
fn notes_are_refused_when_no_agent_could_use_them() {
    let q = Queue::new();
    q.add("lost", &["a"], 0);
    for (text, reason) in [
        ("  \n", "needs some text"),
        ("PRIVATE_\u{1b}[2J", "control characters"),
    ] {
        let refused = q.note("lost", text, 2);
        assert!(refused["error"].as_str().unwrap().contains(reason));
    }
    q.note("lost", &format!("PRIVATE_{}", "x".repeat(2000)), 2);
    q.note("missing", "PRIVATE_NOTE", 2);
    q.json(&["work"]);
    q.status("lost", "uncertain", 1);
    q.note("lost", "PRIVATE_NOTE", 2);
    assert_eq!(q.notes("lost")["notes"], json!([]));

    q.add("cancelled", &["a"], 0);
    q.json(&["cancel", "cancelled"]);
    q.note("cancelled", "PRIVATE_NOTE", 2);

    // The hosted runner accepts one exact request and stops on any other.
    q.define("community", &["a"]);
    let path = q.root().join("community/m.json");
    let mut m: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    m["family"] = json!("community-pace");
    fs::write(path, m.to_string()).unwrap();
    q.invoke(&["add", "community/m.json", "--id", "community"], 0);
    let refused = q.note("community", "PRIVATE_NOTE", 2);
    assert!(
        refused["error"]
            .as_str()
            .unwrap()
            .contains("fixed public request")
    );
}
