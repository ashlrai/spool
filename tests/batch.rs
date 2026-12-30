//! Offline scheduler checks. Each fixture uses one account ledger and a
//! separate working directory for every mission.
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::Command,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const WORKER: &str = r#"
from pathlib import Path
import json, sys, time
root = Path(__file__).parent
name, group = sys.argv[1:3]
if "--probe" in sys.argv:
    (root / "probed").touch()
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
    sys.exit(0)
req = json.load(sys.stdin)
with (root / "calls").open("a") as out:
    print(name, req["role"], file=out)
# Aliases of the same account must never run together.
active = root / (group + ".active")
active.mkdir()
if (root / "barrier").exists():
    (root / (group + ".ready")).touch()
    deadline = time.monotonic() + 6
    while not all((root / (g + ".ready")).exists() for g in ("shared", "other")):
        if time.monotonic() >= deadline:
            sys.exit(3)
        time.sleep(0.01)
if req["goal"] in ("independent", "lost") and (root / "hold").exists():
    (root / "holding").touch()
    deadline = time.monotonic() + 6
    while (root / "hold").exists():
        if time.monotonic() >= deadline:
            sys.exit(3)
        time.sleep(0.01)
retry_reader = req["goal"] == "reader-pause" and req["role"] == "reader"
if (name == "a" and req["goal"].startswith("pause")) or (retry_reader and not (root / "tried").exists()):
    (root / "tried").touch()
    active.rmdir()
    print('{"version":1,"status":"quota_paused"}')
    sys.exit(75)
if req["goal"] in ("uncertain", "pause-lost") and req["role"] == "writer" and not (root / "found").exists():
    active.rmdir()
    print('{"version":1,"status":"uncertain","stage":"transport"}')
    sys.exit(70)
if req["goal"] == "lost" and not (root / "found").exists():
    active.rmdir()
    print('{"version":1,"status":"worker_stopped","stage":"deadline"}')
    sys.exit(68)
if req["goal"].startswith("pause") and req["role"] == "writer":
    assert req["briefs"] == ["reviewed"]
edits = {}
if req["role"] == "writer":
    edits["code"] = "wrong" if req["goal"] == "failed" else "fixed"
active.rmdir()
print(json.dumps(dict(brief="reviewed", edits=edits)))
"#;

struct Batch {
    dir: tempfile::TempDir,
    jobs: Vec<Value>,
}

impl Batch {
    fn new(spec: &[(&str, &str)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("worker.py"), WORKER).unwrap();
        let worker = |name: &str, group: &str| {
            json!({"command":["python3","-I","-S",root.join("worker.py"),name,group],
                   "group":group, "units":1, "context_bytes":8192})
        };
        let pool = json!({"version":1,"default":"a",
            "groups":{"shared":{"billing":"local","spare":false,"slots":1,"limit":2},
                      "other":{"billing":"local","spare":false,"slots":1,"limit":1},
                      "paid":{"billing":"credit","slots":1,"limit":1}},
            "resources":{"a":worker("a","shared"),"alias":worker("alias","shared"),
                         "b":worker("b","other"),"credit":worker("credit","paid")},
            "actions":{"a":{"writer":"a"},"alias":{"writer":"alias"},"b":{"writer":"b"},
                       "credit":{"writer":"credit"},"team":{"readers":["alias"],"writer":"a"}}});
        fs::write(root.join("pool.json"), pool.to_string()).unwrap();
        let mut jobs = vec![];
        for &(id, action) in spec {
            let base = root.join("queue").join(id);
            fs::create_dir_all(&base).unwrap();
            fs::write(base.join("code"), format!("broken-{id}")).unwrap();
            let mission = json!({"version":1,"root":".","files":["code"],"writable":["code"],
                "family":"repair","goal":id,"timeout_ms":10000,"budget":2,
                "verify":["grep","-qx","fixed","code"]});
            fs::write(base.join("m.json"), mission.to_string()).unwrap();
            let mut job = json!({"id":id,"mission":format!("{id}/m.json")});
            if !action.is_empty() {
                job["action"] = json!(action);
            }
            jobs.push(job);
        }
        Self { dir, jobs }
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn run(&self, flags: &[&str], expected: i32) -> Value {
        fs::write(
            self.root().join("queue/jobs.json"),
            json!({"version":1,"jobs":self.jobs}).to_string(),
        )
        .unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(self.root())
            .args(["batch", "queue/jobs.json", "--id", "tasks"])
            .args(flags)
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(expected),
            "stdout={} stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        if expected == 2 {
            return Value::Null;
        }
        let summary: Value = serde_json::from_slice(&out.stdout).unwrap();
        let results = summary["jobs"].as_array().unwrap();
        assert_eq!(results.len(), self.jobs.len());
        for (result, job) in results.iter().zip(&self.jobs) {
            assert_eq!(result["id"], job["id"]);
            assert_eq!(
                result["run"],
                format!("tasks-{}", job["id"].as_str().unwrap())
            );
        }
        let units: u64 = results.iter().map(|r| r["units"].as_u64().unwrap()).sum();
        assert_eq!(summary["units"], units);
        summary
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.root().join("calls")).unwrap()
    }

    fn inspect(&self, command: &str) -> Value {
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(self.root())
            .arg(command)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn ledger(&self) -> Value {
        serde_json::from_slice(&fs::read(self.root().join(".spool/capacity.json")).unwrap())
            .unwrap()
    }

    fn with_passive_window(spec: &[(&str, &str)]) -> Self {
        let batch = Self::new(spec);
        let path = batch.root().join("pool.json");
        let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let observed = json!({"kind":"observed","limit":1,"max_age_seconds":5});
        pool["windows"] = json!({"dashboard":observed,"other":observed});
        pool["groups"]["paid"]["windows"] = json!(["dashboard"]);
        // Only the unrelated window is polled. The dashboard is passive.
        let collector = r#"
from pathlib import Path
import json, sys, time
with Path(sys.argv[1]).open("a") as log:
    print("polled", file=log)
now = int(time.time())
print(json.dumps(dict(version=1, observed_at=now,
    windows=dict(other=dict(remaining_bps=10000, reset_at=now + 3600)))))
"#;
        pool["collectors"] = json!({"source":{"windows":["other"],
            "command":["python3","-I","-S","-c",collector,batch.root().join("polls")]}});
        fs::write(path, pool.to_string()).unwrap();
        batch
    }

    fn waiting_report(&self) -> Value {
        let path = self.root().join(".spool/batches/tasks/report.json");
        let start = Instant::now();
        while !path.exists() {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "no waiting report"
            );
            thread::sleep(Duration::from_millis(10));
        }
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    fn handoff(ids: &[&str]) -> Self {
        let spec: Vec<_> = ids.iter().map(|&id| (id, "")).collect();
        let batch = Self::with_passive_window(&spec);
        let path = batch.root().join("pool.json");
        let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        // The first writer consumes the last shared unit, then explicitly
        // reports a quota stop. Only the unfinished writer can move.
        pool["groups"]["shared"]["billing"] = json!("subscription");
        pool["groups"]["shared"]["spare"] = Value::Null;
        pool["default"] = json!("team");
        fs::write(path, pool.to_string()).unwrap();
        for id in ids {
            let path = batch.root().join("queue").join(id).join("m.json");
            let mut m: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            m["budget"] = json!(3);
            m["allow_resources"] = match *id {
                "independent" => json!(["b"]),
                "pause" => json!(["alias", "a", "credit"]),
                _ => json!(["alias", "a", "b"]),
            };
            fs::write(path, m.to_string()).unwrap();
        }
        batch
    }

    fn observe(&self, window: &str, reset: u64) {
        let path = self.root().join("sample.json");
        let sample = json!({"version":1,"observed_at":now(),
            "windows":{(window):{"remaining_bps":10000,"reset_at":reset}}});
        fs::write(&path, sample.to_string()).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(self.root())
            .arg("observe")
            .stdin(fs::File::open(path).unwrap())
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

#[test]
fn distinct_groups_overlap_and_aliases_serialize_without_head_of_line_blocking() {
    let batch = Batch::new(&[("first", "a"), ("second", "alias"), ("third", "b")]);
    fs::write(batch.root().join("barrier"), "").unwrap();
    let result = batch.run(&["--jobs", "2"], 0);
    assert_eq!(result["status"], "verified");
    assert_eq!(result["units"], 3);
    let mut calls: Vec<_> = batch.calls().lines().map(String::from).collect();
    calls.sort();
    assert_eq!(calls, ["a writer", "alias writer", "b writer"]);
    assert_eq!(batch.ledger()["spent"], json!({"shared":2,"other":1}));
    assert_eq!(batch.ledger()["pending"], json!({}));
}

#[test]
fn plan_projects_parallel_waves_without_writing_state_or_starting_workers() {
    let batch = Batch::new(&[("first", "a"), ("second", "alias"), ("third", "b")]);
    let result = batch.run(&["--plan", "--jobs", "2"], 0);
    assert_eq!(result["status"], "planned");
    assert_eq!(result["dispatched"], false);
    assert_eq!(result["units"], 0);
    assert_eq!(result["projected_units"], 3);
    for (i, wave) in [1, 2, 1].into_iter().enumerate() {
        assert_eq!(result["jobs"][i]["wave"], wave);
    }
    assert!(!batch.root().join(".spool").exists());
    assert!(!batch.root().join("calls").exists());
}

#[test]
fn preflight_says_how_to_fix_a_batch_file_with_the_wrong_shape() {
    let batch = Batch::new(&[("one", "a")]);
    let jobs: Vec<Value> = (0..129)
        .map(|i| json!({"id":format!("job-{}", i),"mission":"one/m.json"}))
        .collect();
    for (document, expected) in [
        (
            json!({"version":2,"jobs":[{"id":"one","mission":"one/m.json"}]}),
            "batch file queue/jobs.json is version 2, use version 1",
        ),
        (
            json!({"version":1,"jobs":[]}),
            "batch file queue/jobs.json has no jobs, add at least one job",
        ),
        (
            json!({"version":1,"jobs":jobs}),
            "batch file queue/jobs.json has 129 jobs, split it into batches of at most 128",
        ),
    ] {
        fs::write(batch.root().join("queue/jobs.json"), document.to_string()).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(batch.root())
            .args(["batch", "queue/jobs.json", "--id", "tasks"])
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{stderr}");
        assert!(stderr.contains(expected), "{stderr}");
        assert!(!batch.root().join(".spool").exists());
        assert!(!batch.root().join("calls").exists());
    }
}

#[test]
fn planning_a_batch_does_not_probe_a_worker_whose_rest_expired() {
    let batch = Batch::new(&[("first", "a")]);
    let path = batch.root().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["resources"]["a"]["probe"] = json!(true);
    fs::write(path, pool.to_string()).unwrap();
    let state = batch.root().join(".spool");
    fs::create_dir(&state).unwrap();
    let capacity = state.join("capacity.json");
    let ledger = json!({"spent":{},"pending":{},"rests":{
        "a":{"calls":3,"since":1,"family":"repair","others":false,"until":1,"seconds":600}
    }});
    fs::write(&capacity, ledger.to_string()).unwrap();

    let preview = batch.run(&["--plan"], 1);
    assert_eq!(preview["status"], "blocked");
    assert!(!batch.root().join("probed").exists());
    assert_eq!(fs::read_to_string(&capacity).unwrap(), ledger.to_string());
}

#[test]
fn sequential_reader_and_writer_need_one_slot_and_two_units() {
    let batch = Batch::new(&[("one", "team")]);
    let result = batch.run(&[], 0);
    assert_eq!(result["jobs"][0]["action"], "team");
    assert_eq!(result["jobs"][0]["status"], "verified");
    assert_eq!(result["units"], 2);
    assert_eq!(batch.calls(), "alias reader\na writer\n");
    assert_eq!(batch.ledger()["spent"]["shared"], 2);
}

#[test]
fn grant_denial_does_not_spend_or_starve_later_work() {
    let batch = Batch::new(&[("costly", "credit"), ("local", "")]);
    let result = batch.run(&["--jobs", "1"], 1);
    assert_eq!(result["status"], "blocked");
    assert_eq!(result["jobs"][0]["status"], "blocked");
    assert_eq!(result["jobs"][0]["units"], 0);
    assert_eq!(result["jobs"][1]["status"], "verified");
    assert_eq!(result["jobs"][1]["action"], "a");
    assert_eq!(batch.calls(), "a writer\n");
    assert_eq!(batch.ledger()["spent"], json!({"shared":1}));

    // Only the previously blocked job should run when a grant is supplied.
    let resumed = batch.run(&["--resume", "--jobs", "1", "--allow", "credit"], 0);
    assert_eq!(resumed["status"], "verified");
    assert_eq!(resumed["units"], 2);
    assert_eq!(batch.calls(), "a writer\ncredit writer\n");
    assert_eq!(batch.ledger()["spent"], json!({"shared":1,"paid":1}));
}

#[test]
fn automatic_placement_respects_grants_and_overlapping_account_windows() {
    let batch = Batch::new(&[
        ("auto", ""),
        ("capped", "credit"),
        ("other", "extra"),
        ("exhausted", "extra"),
        ("fallback", ""),
    ]);
    let path = batch.root().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["windows"] = json!({
        "month":{"kind":"monthly","limit":2},
        "week":{"kind":"periodic","limit":5,"seconds":604800,"anchor":0},
        "specific":{"kind":"rolling","limit":1,"seconds":18000}
    });
    pool["groups"]["paid"]["limit"] = json!(10);
    pool["groups"]["paid"]["windows"] = json!(["month", "week"]);
    pool["resources"]["extra"] = pool["resources"]["credit"].clone();
    pool["resources"]["extra"]["command"][4] = json!("extra");
    pool["actions"]["extra"] = json!({"writer":"extra"});
    // A repeated window on a group and resource must cost just one debit.
    pool["resources"]["credit"]["windows"] = json!(["specific", "month"]);
    fs::write(path, pool.to_string()).unwrap();

    let denied = batch.run(&["--plan", "--jobs", "1"], 1);
    assert_eq!(denied["jobs"][0]["action"], "a");
    assert!(!batch.root().join(".spool").exists());
    let result = batch.run(&["--allow", "credit", "--jobs", "1"], 1);
    let rows = &result["jobs"];
    assert_eq!(rows[0]["action"], "credit"); // sooner reset than unlimited local
    assert_eq!(rows[1]["status"], "blocked"); // rolling window exhausted
    assert_eq!(rows[2]["status"], "verified"); // shares only the group windows
    assert_eq!(rows[3]["status"], "blocked"); // monthly limit reached
    assert_eq!(rows[4]["action"], "a");
    assert_eq!(batch.calls(), "credit writer\nextra writer\na writer\n");
    let usage = batch.inspect("usage");
    assert_eq!(usage["spent"], json!({"paid":2,"shared":1}));
    for (name, used, remaining) in [("month", 2, 0), ("week", 2, 3), ("specific", 1, 0)] {
        let window = &usage["windows"][name];
        assert_eq!(window["used"], used);
        assert_eq!(window["remaining"], remaining);
        assert!(window["reset_at"].as_u64().unwrap() > usage["as_of"].as_u64().unwrap());
    }
}

#[test]
fn aliases_cannot_multiply_a_shared_quota() {
    let batch = Batch::new(&[("one", "a"), ("two", "alias"), ("three", "a")]);
    let result = batch.run(&[], 1);
    assert_eq!(result["status"], "blocked");
    assert_eq!(result["units"], 2);
    assert_eq!(batch.calls().lines().count(), 2);
    assert_eq!(batch.ledger()["spent"], json!({"shared":2}));
}

#[test]
fn policy_and_job_pins_are_exclusive() {
    let mut batch = Batch::new(&[("one", "a")]);
    let pool = batch.inspect("pool");
    let policy = json!({"version":1,"pool_sha256":pool["pool_sha256"],"routes":{"repair":"b"}});
    fs::write(batch.root().join("policy.json"), policy.to_string()).unwrap();
    let flags = ["--policy", "policy.json"];
    batch.run(&flags, 2);
    batch.run(&["--all-in"], 2);
    batch.jobs[0].as_object_mut().unwrap().remove("action");
    batch.run(&["--all-in", "--policy", "policy.json"], 2);
    assert!(!batch.root().join(".spool").exists());
    let result = batch.run(&flags, 0);
    assert_eq!(result["jobs"][0]["action"], "b");
    assert_eq!(batch.calls(), "b writer\n");
}

#[test]
fn all_in_plan_is_offline_and_immediate_handoff_keeps_the_initial_route() {
    let batch = Batch::handoff(&["pause-local"]);
    let plan = batch.run(&["--all-in", "--plan"], 0);
    assert_eq!(plan["jobs"][0]["action"], "team");
    assert_eq!(plan["projected_units"], 2);
    assert!(!batch.root().join(".spool").exists());
    assert!(!batch.root().join("polls").exists());
    assert!(!batch.root().join("calls").exists());
    let done = batch.run(&["--all-in"], 0);
    assert_eq!(done["batch_sha256"], plan["batch_sha256"]);
    assert_eq!(done["status"], "verified");
    assert_eq!(done["units"], 3);
    assert_eq!(done["jobs"][0]["action"], "team");
    assert_eq!(done["jobs"][0]["all_in"], true);
    batch.run(&["--resume"], 2);
    batch.run(&["--resume", "--all-in"], 0);
    assert_eq!(batch.calls(), "alias reader\na writer\nb writer\n");
    assert_eq!(batch.ledger()["spent"], json!({"shared":2,"other":1}));
    assert!(!batch.root().join("polls").exists());
}

#[test]
fn all_in_resume_only_funds_the_unfinished_writer_when_capacity_returns() {
    let batch = Batch::handoff(&["pause"]);
    let first = batch.run(&["--all-in"], 1);
    assert_eq!(first["status"], "paused");
    assert_eq!(first["jobs"][0]["status"], "paused");
    assert_eq!(first["units"], 2);
    assert_eq!(batch.ledger()["pending"], json!({}));
    batch.run(&["--resume", "--allow", "subscription,credit"], 2);
    let again = batch.run(&["--all-in", "--resume"], 1);
    assert_eq!(again["status"], "paused");
    assert_eq!(again["units"], 2);
    assert_eq!(batch.calls(), "alias reader\na writer\n");
    batch.observe("dashboard", now() + 3600);
    let done = batch.run(&["--all-in", "--resume"], 0);
    assert_eq!(done["status"], "verified");
    assert_eq!(done["batch_sha256"], first["batch_sha256"]);
    assert_eq!(done["jobs"][0]["action"], "team");
    assert_eq!(done["units"], 3);
    assert_eq!(batch.calls(), "alias reader\na writer\ncredit writer\n");
    assert_eq!(batch.ledger()["spent"], json!({"shared":2,"paid":1}));
}

#[test]
fn paused_child_does_not_block_other_work_and_wakes_on_a_passive_reading() {
    let batch = Batch::handoff(&["pause", "independent"]);
    thread::scope(|scope| {
        let running =
            scope.spawn(|| batch.run(&["--all-in", "--jobs", "1", "--wait-seconds", "12"], 0));
        let progress = batch.waiting_report();
        assert_eq!(progress["status"], "paused");
        assert_eq!(progress["jobs"][0]["status"], "paused");
        assert_eq!(progress["jobs"][1]["status"], "verified");
        assert_eq!(batch.calls(), "alias reader\na writer\nb writer\n");
        batch.observe("dashboard", now() + 3600);
        let done = running.join().unwrap();
        assert_eq!(done["status"], "verified");
        assert_eq!(done["units"], 4);
    });
    assert_eq!(
        batch.calls(),
        "alias reader\na writer\nb writer\ncredit writer\n"
    );
    assert_eq!(
        fs::read_to_string(batch.root().join("polls")).unwrap(),
        "polled\n"
    );
    assert_eq!(batch.ledger()["pending"], json!({}));
}

#[test]
fn reading_received_during_another_job_is_rechecked_before_it_expires() {
    let batch = Batch::handoff(&["pause", "independent"]);
    let hold = batch.root().join("hold");
    fs::write(&hold, "").unwrap();
    thread::scope(|scope| {
        let running =
            scope.spawn(|| batch.run(&["--all-in", "--jobs", "1", "--wait-seconds", "8"], 0));
        let start = Instant::now();
        while !batch.root().join("holding").exists() {
            assert!(start.elapsed() < Duration::from_secs(6));
            thread::sleep(Duration::from_millis(10));
        }
        // Fresh for five seconds, already available by the first idle wave.
        batch.observe("dashboard", now() + 3600);
        fs::remove_file(&hold).unwrap();
        assert_eq!(running.join().unwrap()["units"], 4);
    });
    assert_eq!(
        batch.calls(),
        "alias reader\na writer\nb writer\ncredit writer\n"
    );
}

#[test]
fn resumed_reading_received_during_a_sibling_is_rechecked_before_it_expires() {
    let mut batch = Batch::handoff(&["pause", "lost", "recovery"]);
    batch.jobs.pop();
    let path = batch.root().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["groups"]["other"]["limit"] = json!(3);
    fs::write(path, pool.to_string()).unwrap();
    let lost = batch.root().join("queue/lost/m.json");
    let mut m: Value = serde_json::from_slice(&fs::read(&lost).unwrap()).unwrap();
    m["allow_resources"] = json!(["b"]);
    fs::write(lost, m.to_string()).unwrap();

    let first = batch.run(&["--all-in", "--jobs", "1"], 1);
    assert_eq!(first["jobs"][0]["status"], "paused");
    assert_eq!(first["jobs"][1]["status"], "held");
    // Poll once so the next resume relies on rechecking after the sibling
    // rather than an immediate collector refresh.
    batch.run(&["--all-in", "--resume"], 1);

    fs::write(batch.root().join("found"), "").unwrap();
    let recovery = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(batch.root())
        .args([
            "run",
            "queue/recovery/m.json",
            "--id",
            "recovery",
            "--action",
            "b",
        ])
        .output()
        .unwrap();
    assert!(recovery.status.success(), "{recovery:?}");

    let hold = batch.root().join("hold");
    fs::write(&hold, "").unwrap();
    thread::scope(|scope| {
        let running =
            scope.spawn(|| batch.run(&["--all-in", "--resume", "--wait-seconds", "8"], 0));
        let start = Instant::now();
        while !batch.root().join("holding").exists() {
            assert!(start.elapsed() < Duration::from_secs(6));
            thread::sleep(Duration::from_millis(10));
        }
        // Fresh for five seconds, already available by the first idle wave.
        batch.observe("dashboard", now() + 3600);
        fs::remove_file(&hold).unwrap();
        let done = running.join().unwrap();
        assert_eq!(done["status"], "verified");
        assert_eq!(done["units"], 5);
    });
    assert_eq!(
        batch.calls(),
        "alias reader\na writer\nb writer\nb writer\nb writer\ncredit writer\n"
    );
}

#[test]
fn unfinished_reader_wakes_at_its_own_rollover_while_writer_is_still_fresh() {
    let batch = Batch::with_passive_window(&[("reader-pause", "")]);
    let path = batch.root().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["windows"]["short"] = json!({"kind":"rolling","seconds":2,"limit":1});
    pool["groups"]["shared"]["windows"] = json!(["short"]);
    pool["groups"]["other"]["windows"] = json!(["dashboard"]);
    // Keep the writer fresh throughout even a cold parallel interpreter
    // startup. Assert the reader's early wake directly against the wait
    // limit instead of relying on a five-second writer observation expiring.
    pool["windows"]["dashboard"]["max_age_seconds"] = json!(30);
    pool["default"] = json!("team");
    pool["actions"] = json!({"team":{"readers":["alias"],"writer":"b"}});
    fs::write(path, pool.to_string()).unwrap();
    let mission = batch.root().join("queue/reader-pause/m.json");
    let mut m: Value = serde_json::from_slice(&fs::read(&mission).unwrap()).unwrap();
    m["budget"] = json!(3);
    fs::write(mission, m.to_string()).unwrap();
    batch.observe("dashboard", now() + 3600);
    let start = Instant::now();
    let done = batch.run(&["--all-in", "--wait-seconds", "15"], 0);
    assert!(
        start.elapsed() < Duration::from_secs(15),
        "missed reader rollover"
    );
    assert_eq!(done["units"], 3);
    assert_eq!(batch.calls(), "alias reader\nalias reader\nb writer\n");
}

#[test]
fn uncertain_successor_is_never_replayed_on_wait_or_resume() {
    let batch = Batch::handoff(&["pause-lost"]);
    for flags in [
        vec!["--all-in", "--wait-seconds", "1"],
        vec!["--all-in", "--resume"],
    ] {
        let result = batch.run(&flags, 1);
        assert_eq!(result["status"], "uncertain");
        assert_eq!(result["units"], 3);
    }
    assert_eq!(batch.calls(), "alias reader\na writer\nb writer\n");
    assert_eq!(
        batch.ledger()["pending"]["tasks-pause-lost"]["total_units"],
        3
    );
}

#[test]
fn a_held_batch_job_resumes_after_a_worker_answers() {
    let mut batch = Batch::new(&[("lost", "a"), ("recovery", "b")]);
    batch.jobs.pop();
    let first = batch.run(&[], 1);
    assert_eq!(first["jobs"][0]["status"], "held");
    fs::write(batch.root().join("found"), "").unwrap();
    assert_eq!(batch.run(&["--resume"], 1), first);
    assert_eq!(batch.calls(), "a writer\n");

    let recovery = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(batch.root())
        .args([
            "run",
            "queue/recovery/m.json",
            "--id",
            "recovery",
            "--action",
            "b",
        ])
        .output()
        .unwrap();
    assert!(recovery.status.success(), "{recovery:?}");
    let done = batch.run(&["--resume"], 0);
    assert_eq!(done["jobs"][0]["status"], "verified");
    assert_eq!(done["units"], 2);
    assert_eq!(batch.calls(), "a writer\nb writer\na writer\n");
}

#[test]
fn a_held_job_is_not_a_successful_batch() {
    let batch = Batch::new(&[("lost", "a")]);
    let result = batch.run(&[], 1);
    assert_eq!(result["status"], "held");
    assert_eq!(result["jobs"][0]["status"], "held");
}

#[test]
fn resume_checks_inputs_and_verified_bytes_without_duplicate_dispatch() {
    let mut batch = Batch::new(&[("one", "a"), ("two", "b")]);
    let first = batch.run(&[], 0);
    batch.run(&[], 2);
    let resume = ["--resume"];
    let again = batch.run(&resume, 0);
    assert_eq!(again["units"], first["units"]);
    assert_eq!(again["status"], "verified");
    batch.jobs[1]["action"] = json!("alias");
    batch.run(&resume, 2);
    batch.jobs[1]["action"] = json!("b");
    let input = batch.root().join("queue/two/code");
    fs::write(&input, "changed").unwrap();
    batch.run(&resume, 2);
    fs::write(input, "broken-two").unwrap();
    fs::write(
        batch.root().join(".spool/runs/tasks-two/candidate/code"),
        "changed",
    )
    .unwrap();
    batch.run(&resume, 2);
    assert_eq!(batch.calls().lines().count(), 2);
    assert_eq!(batch.ledger()["spent"], json!({"shared":1,"other":1}));
}

#[test]
fn resume_recovers_a_batch_interrupted_before_its_first_manifest() {
    let batch = Batch::new(&[("one", "a")]);
    batch.run(&["--resume"], 2);
    // The coordinator died after creating the directory, before the save.
    let dir = batch.root().join(".spool/batches/tasks");
    fs::create_dir_all(&dir).unwrap();
    batch.run(&[], 2);
    let done = batch.run(&["--resume"], 0);
    assert_eq!(done["status"], "verified");
    assert_eq!(done["units"], 1);
    batch.run(&["--resume"], 0);
    // A manifest lost after dispatch must never permit a replay.
    fs::remove_file(dir.join("manifest.json")).unwrap();
    batch.run(&["--resume"], 2);
    assert_eq!(batch.calls(), "a writer\n");
    assert_eq!(batch.ledger()["spent"], json!({"shared":1}));
}

#[test]
fn resume_with_other_settings_says_what_must_match() {
    let batch = Batch::new(&[("one", "")]);
    batch.run(&[], 0);
    // Every file is unchanged. Only the added flag differs.
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(batch.root())
        .args(["batch", "queue/jobs.json", "--id", "tasks"])
        .args(["--resume", "--all-in"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    for part in ["batch inputs changed", "--all-in", "another --id"] {
        assert!(stderr.contains(part), "{stderr}");
    }
    assert_eq!(batch.calls(), "a writer\n");
}

#[test]
fn resume_never_rewrites_an_unchanged_manifest() {
    let batch = Batch::new(&[("one", "a")]);
    batch.run(&[], 0);
    // Trailing whitespace is valid JSON, but any rewrite would drop it.
    let path = batch.root().join(".spool/batches/tasks/manifest.json");
    let marked = fs::read_to_string(&path).unwrap() + "\n\n";
    let mut rewrites = 0;
    for _ in 0..3 {
        fs::write(&path, &marked).unwrap();
        let done = batch.run(&["--resume"], 0);
        assert_eq!(done["status"], "verified");
        rewrites += usize::from(fs::read_to_string(&path).unwrap() != marked);
    }
    assert_eq!(rewrites, 0);
    assert_eq!(batch.calls(), "a writer\n");
}

#[test]
fn resume_never_rewrites_an_unchanged_report() {
    let batch = Batch::new(&[("one", "a")]);
    batch.run(&[], 0);
    // Trailing whitespace is valid JSON, but any rewrite would drop it.
    let path = batch.root().join(".spool/batches/tasks/report.json");
    let marked = fs::read_to_string(&path).unwrap() + "\n\n";
    let mut rewrites = 0;
    for _ in 0..3 {
        fs::write(&path, &marked).unwrap();
        let done = batch.run(&["--resume"], 0);
        assert_eq!(done["status"], "verified");
        rewrites += usize::from(fs::read_to_string(&path).unwrap() != marked);
    }
    assert_eq!(rewrites, 0);
    assert_eq!(batch.calls(), "a writer\n");
}

#[test]
fn resume_never_rewrites_an_unchanged_blocked_report() {
    let batch = Batch::new(&[("denied", "credit")]);
    let first = batch.run(&[], 1);
    assert_eq!(first["status"], "blocked");
    let path = batch.root().join(".spool/batches/tasks/report.json");
    let marked = fs::read_to_string(&path).unwrap() + "\n\n";
    let mut rewrites = 0;
    for _ in 0..10 {
        fs::write(&path, &marked).unwrap();
        let again = batch.run(&["--resume"], 1);
        assert_eq!(again["status"], "blocked");
        rewrites += usize::from(fs::read_to_string(&path).unwrap() != marked);
    }
    assert_eq!(rewrites, 0);
    assert!(!batch.root().join("calls").exists());
}

#[test]
#[cfg(unix)]
fn failure_before_the_first_checkpoint_names_the_run_and_cause() {
    let batch = Batch::new(&[("one", "a")]);
    // Planning writes the job file but no state.
    batch.run(&["--plan"], 0);
    // A dangling link looks absent, yet no run directory can be created.
    let state = batch.root().join(".spool");
    fs::create_dir(&state).unwrap();
    std::os::unix::fs::symlink(batch.root().join("gone"), state.join("runs")).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(batch.root())
        .args(["batch", "queue/jobs.json", "--id", "tasks"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("run tasks-one failed: "), "{stderr}");
    assert!(!batch.root().join("calls").exists());
}

#[test]
fn unresolved_worker_remains_charged_and_is_never_replayed() {
    let batch = Batch::new(&[("uncertain", "a")]);
    for result in [batch.run(&[], 1), batch.run(&["--resume"], 1)] {
        assert_eq!(result["status"], "uncertain");
        assert_eq!(result["jobs"][0]["status"], "uncertain");
        assert_eq!(result["units"], 1);
    }
    assert_eq!(batch.calls(), "a writer\n");
    let mut ledger = batch.ledger();
    assert_eq!(ledger["spent"]["shared"], 1);
    let call = &mut ledger["pending"]["tasks-uncertain"];
    assert_eq!(call["total_units"], 1);
    // The agent must have ended by now, so the job goes on.
    call["until"] = json!(1);
    fs::write(
        batch.root().join(".spool/capacity.json"),
        ledger.to_string(),
    )
    .unwrap();
    fs::write(batch.root().join("found"), "").unwrap();
    let result = batch.run(&["--resume"], 0);
    assert_eq!(
        (&result["status"], &result["units"]),
        (&json!("verified"), &json!(2))
    );
    assert_eq!(batch.calls(), "a writer\na writer\n");
}

#[test]
fn preflight_rejects_duplicate_ids_bad_limits_and_existing_run_names() {
    let mut batch = Batch::new(&[("one", "a"), ("two", "b")]);
    for limit in ["0", "17"] {
        batch.run(&["--jobs", limit], 2);
    }
    batch.jobs[1]["id"] = json!("one");
    batch.run(&[], 2);
    batch.jobs[1]["id"] = json!("two");
    fs::create_dir_all(batch.root().join(".spool/runs/tasks-two")).unwrap();
    batch.run(&[], 2);
    assert!(!batch.root().join(".spool/runs/tasks-one").exists());
    assert!(!batch.root().join("calls").exists());
}

#[test]
fn an_existing_run_id_says_what_to_do_next() {
    let batch = Batch::new(&[("one", "a")]);
    fs::create_dir_all(batch.root().join(".spool/runs/tasks-one")).unwrap();
    fs::write(
        batch.root().join("queue/jobs.json"),
        json!({"version":1,"jobs":batch.jobs}).to_string(),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(batch.root())
        .args(["batch", "queue/jobs.json", "--id", "tasks"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains("run id tasks-one already exists, inspect it or use another --id"),
        "{stderr}"
    );
    assert!(!batch.root().join(".spool/batches").exists());
    assert!(!batch.root().join("calls").exists());
}

#[test]
#[cfg(unix)]
fn missions_outside_the_batch_folder_are_refused() {
    let mut batch = Batch::new(&[("one", "a")]);
    let inside = batch.root().join("queue/one");
    let outside = batch.root().join("outside");
    fs::rename(&inside, &outside).unwrap();
    std::os::unix::fs::symlink(&outside, &inside).unwrap();
    // A parent path, an absolute path and a linked folder all escape.
    for mission in [
        json!("../outside/m.json"),
        json!(outside.join("m.json")),
        json!("one/m.json"),
    ] {
        batch.jobs[0]["mission"] = mission;
        batch.run(&[], 2);
        assert!(!batch.root().join(".spool").exists());
        assert!(!batch.root().join("calls").exists());
    }
    fs::remove_file(&inside).unwrap();
    fs::rename(&outside, &inside).unwrap();
    assert_eq!(batch.run(&[], 0)["status"], "verified");
    assert_eq!(batch.calls(), "a writer\n");
}

#[test]
#[cfg(unix)]
fn mission_roots_outside_the_batch_folder_are_refused() {
    let batch = Batch::new(&[("one", "a")]);
    let outside = batch.root().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("code"), "broken-outside").unwrap();
    let link = batch.root().join("queue/one/link");
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    let path = batch.root().join("queue/one/m.json");
    let mut mission: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    // A parent path, an absolute path and a linked root all escape.
    for root in [json!("../../outside"), json!(&outside), json!("link")] {
        mission["root"] = root;
        fs::write(&path, mission.to_string()).unwrap();
        batch.run(&[], 2);
        assert!(!batch.root().join(".spool").exists());
        assert!(!batch.root().join("calls").exists());
    }
    mission["root"] = json!(".");
    fs::write(&path, mission.to_string()).unwrap();
    assert_eq!(batch.run(&[], 0)["status"], "verified");
    assert_eq!(batch.calls(), "a writer\n");
}

#[test]
fn already_passing_and_failed_verification_are_distinct() {
    let passing = Batch::new(&[("unchanged", "a")]);
    fs::write(passing.root().join("queue/unchanged/code"), "fixed").unwrap();
    let summary = passing.run(&[], 0);
    assert_eq!(summary["status"], "already_passing");
    assert_eq!(summary["units"], 0);
    assert!(!passing.root().join("calls").exists());

    let failed = Batch::new(&[("failed", "a")]);
    let summary = failed.run(&[], 1);
    assert_eq!(summary["status"], "failed");
    assert_eq!(summary["jobs"][0]["status"], "failed");
    assert_eq!(summary["units"], 1);
}

#[test]
fn wait_for_a_rolling_release_never_replays_finished_jobs() {
    let batch = Batch::new(&[("first", "a"), ("second", "alias")]);
    let path = batch.root().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["windows"] = json!({"short":{"kind":"rolling","seconds":1,"limit":1}});
    pool["groups"]["shared"]["windows"] = json!(["short"]);
    fs::write(path, pool.to_string()).unwrap();
    let result = batch.run(&["--wait-seconds", "1"], 0);
    assert_eq!(result["units"], 2);
    assert_eq!(batch.calls(), "a writer\nalias writer\n");
    batch.run(&["--resume", "--wait-seconds", "1"], 0);
    assert_eq!(batch.calls().lines().count(), 2);
}

#[test]
fn routable_work_does_not_pay_for_unneeded_collector_polls() {
    let mut polls = 0;
    for _ in 0..10 {
        let batch = Batch::with_passive_window(&[("local", "a")]);
        let path = batch.root().join("pool.json");
        let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        pool["windows"]["dashboard"]["max_age_seconds"] = json!(3600);
        pool["groups"]["shared"]["windows"] = json!(["dashboard"]);
        fs::write(&path, pool.to_string()).unwrap();
        batch.observe("dashboard", now() + 3600);
        let result = batch.run(&["--refresh"], 0);
        assert_eq!(result["status"], "verified");
        assert_eq!(batch.calls(), "a writer\n");
        let log = batch.root().join("polls");
        if log.exists() {
            polls += fs::read_to_string(log).unwrap().lines().count();
        }
    }
    assert_eq!(polls, 0);
}

#[test]
fn serialized_routable_jobs_do_not_pay_for_unneeded_collector_polls() {
    let mut polls = 0;
    for _ in 0..3 {
        let batch = Batch::with_passive_window(&[("first", "a"), ("second", "alias")]);
        let result = batch.run(&["--jobs", "2", "--refresh"], 0);
        assert_eq!(result["status"], "verified");
        assert_eq!(batch.calls(), "a writer\nalias writer\n");
        let log = batch.root().join("polls");
        if log.exists() {
            polls += fs::read_to_string(log).unwrap().lines().count();
        }
    }
    assert_eq!(polls, 0);
}

#[test]
fn fresh_passive_reading_wakes_before_expiry_without_repolling_or_replay() {
    let batch = Batch::with_passive_window(&[("done", "a"), ("waiting", "credit")]);
    thread::scope(|scope| {
        let running = scope.spawn(|| {
            batch.run(
                &["--allow", "credit", "--refresh", "--wait-seconds", "12"],
                0,
            )
        });
        let report = batch.waiting_report();
        assert_eq!(report["jobs"][0]["status"], "verified");
        assert_eq!(report["jobs"][1]["status"], "blocked");
        assert_eq!(batch.calls(), "a writer\n");
        // A normal sleep until the end of the wait would miss this entirely.
        batch.observe("dashboard", now() + 3600);
        let finished = running.join().unwrap();
        assert_eq!(finished["status"], "verified");
        assert_eq!(finished["units"], 2);
    });
    batch.run(&["--resume", "--refresh", "--allow", "credit"], 0);
    assert_eq!(batch.calls(), "a writer\ncredit writer\n");
    assert_eq!(batch.ledger()["spent"], json!({"shared":1,"paid":1}));
    assert_eq!(
        fs::read_to_string(batch.root().join("polls")).unwrap(),
        "polled\n"
    );
}

#[test]
fn passive_reading_cannot_supply_a_missing_grant() {
    let batch = Batch::with_passive_window(&[("denied", "credit")]);
    thread::scope(|scope| {
        let running = scope.spawn(|| batch.run(&["--wait-seconds", "2"], 1));
        batch.waiting_report();
        batch.observe("dashboard", now() + 3600);
        let finished = running.join().unwrap();
        assert_eq!(finished["status"], "blocked");
        assert_eq!(finished["units"], 0);
        assert!(
            finished["jobs"][0]["reason"]
                .as_str()
                .unwrap()
                .contains("--allow credit")
        );
    });
    assert!(!batch.root().join("calls").exists());
    assert_eq!(batch.ledger()["spent"], json!({}));
}

#[test]
fn wait_ends_at_once_while_every_job_lacks_a_grant() {
    let batch = Batch::new(&[("denied", "credit")]);
    let start = Instant::now();
    let result = batch.run(&["--wait-seconds", "20"], 1);
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "waited for a grant that cannot arrive"
    );
    assert_eq!(result["status"], "blocked");
    assert!(
        result["jobs"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("--allow credit")
    );
    assert!(!batch.root().join("calls").exists());
    batch.run(&["--resume", "--allow", "credit"], 0);
    assert_eq!(batch.calls(), "credit writer\n");
}

#[test]
fn collectors_are_not_polled_while_every_job_lacks_a_grant() {
    let batch = Batch::with_passive_window(&[("denied", "credit")]);
    let polls = batch.root().join("polls");
    batch.run(&["--refresh"], 1);
    batch.run(&["--resume", "--refresh"], 1);
    assert!(!polls.exists());
    // With the grant a reading could matter, so it is polled once.
    batch.run(&["--resume", "--refresh", "--allow", "credit"], 1);
    assert_eq!(fs::read_to_string(polls).unwrap(), "polled\n");
    assert!(!batch.root().join("calls").exists());
}

#[test]
fn paused_job_without_a_grant_never_polls_or_waits() {
    let batch = Batch::with_passive_window(&[("pause", "a")]);
    let path = batch.root().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["groups"]["shared"]["billing"] = json!("subscription");
    pool["groups"]["shared"]["spare"] = Value::Null;
    fs::write(path, pool.to_string()).unwrap();
    let first = batch.run(&["--allow", "subscription"], 1);
    assert_eq!(first["status"], "paused");
    let polls = batch.root().join("polls");
    let start = Instant::now();
    let result = batch.run(&["--resume", "--refresh", "--wait-seconds", "20"], 1);
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "waited for a grant that cannot arrive"
    );
    assert_eq!(result["status"], "paused");
    assert!(!polls.exists());
    assert_eq!(batch.calls(), "a writer\n");
}

#[test]
fn paused_job_with_an_unblocked_reader_and_ungranted_writer_never_polls_or_waits() {
    let batch = Batch::with_passive_window(&[("pause", "team")]);
    let path = batch.root().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["groups"]["shared"]["billing"] = json!("subscription");
    pool["groups"]["shared"]["spare"] = Value::Null;
    pool["groups"]["other"]["limit"] = json!(2);
    pool["actions"]["team"]["readers"] = json!(["b"]);
    fs::write(path, pool.to_string()).unwrap();
    let mission = batch.root().join("queue/pause/m.json");
    let mut m: Value = serde_json::from_slice(&fs::read(&mission).unwrap()).unwrap();
    m["budget"] = json!(3);
    fs::write(mission, m.to_string()).unwrap();
    let first = batch.run(&["--allow", "subscription"], 1);
    assert_eq!(first["status"], "paused");
    let polls = batch.root().join("polls");
    let start = Instant::now();
    let result = batch.run(&["--resume", "--refresh", "--wait-seconds", "20"], 1);
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "waited for a grant that cannot arrive"
    );
    assert_eq!(result["status"], "paused");
    assert!(!polls.exists());
    assert_eq!(batch.calls(), "b reader\na writer\n");
}

#[test]
fn resources_outside_a_mission_never_cause_polls_or_waits() {
    let batch = Batch::with_passive_window(&[("limited", "")]);
    let path = batch.root().join("queue/limited/m.json");
    let mut m: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    m["allow_resources"] = json!(["credit"]);
    fs::write(path, m.to_string()).unwrap();
    let polls = batch.root().join("polls");
    // The local actions are granted, but this mission may not use them.
    let start = Instant::now();
    let result = batch.run(&["--refresh", "--wait-seconds", "20"], 1);
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "waited for a resource the mission forbids"
    );
    assert_eq!(result["status"], "blocked");
    assert!(!polls.exists());
    // With the grant a reading could matter, so it is polled once.
    batch.run(&["--resume", "--refresh", "--allow", "credit"], 1);
    assert_eq!(fs::read_to_string(polls).unwrap(), "polled\n");
    assert!(!batch.root().join("calls").exists());
}

#[test]
fn actions_over_a_mission_budget_never_cause_polls_or_waits() {
    let batch = Batch::with_passive_window(&[("overbudget", "team")]);
    let path = batch.root().join("queue/overbudget/m.json");
    let mut m: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    m["budget"] = json!(1);
    fs::write(path, m.to_string()).unwrap();
    let polls = batch.root().join("polls");
    // The team action costs two units, so waiting cannot fund it.
    let start = Instant::now();
    let result = batch.run(&["--refresh", "--wait-seconds", "20"], 1);
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "waited for an action over the mission budget"
    );
    assert_eq!(result["status"], "blocked");
    assert!(!polls.exists());
    assert!(!batch.root().join("calls").exists());
}

#[test]
fn an_oversized_mission_never_polls_for_writer_capacity_it_cannot_use() {
    let batch = Batch::with_passive_window(&[("oversized", "credit")]);
    fs::write(batch.root().join("queue/oversized/code"), "x".repeat(9000)).unwrap();
    let result = batch.run(&["--refresh", "--allow", "credit"], 1);
    assert_eq!(result["status"], "blocked");
    let log = batch.root().join("polls");
    let polls = if log.exists() {
        fs::read_to_string(log).unwrap().lines().count()
    } else {
        0
    };
    assert_eq!(polls, 0);
    assert!(!batch.root().join("calls").exists());
}

#[test]
fn an_oversized_mission_never_polls_for_reader_capacity_it_cannot_use() {
    let batch = Batch::with_passive_window(&[("oversized", "team")]);
    let path = batch.root().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["resources"]["credit"]["context_bytes"] = json!(1024);
    pool["actions"]["team"]["readers"] = json!(["credit"]);
    fs::write(path, pool.to_string()).unwrap();
    fs::write(batch.root().join("queue/oversized/code"), "x".repeat(2048)).unwrap();
    let result = batch.run(&["--refresh", "--allow", "credit"], 1);
    assert_eq!(result["status"], "blocked");
    let log = batch.root().join("polls");
    let polls = if log.exists() {
        fs::read_to_string(log).unwrap().lines().count()
    } else {
        0
    };
    assert_eq!(polls, 0);
    assert!(!batch.root().join("calls").exists());
}

#[test]
fn oversized_missions_never_cause_polls_or_waits() {
    let batch = Batch::with_passive_window(&[("oversized", "a")]);
    fs::write(batch.root().join("queue/oversized/code"), "x".repeat(9000)).unwrap();
    let polls = batch.root().join("polls");
    let start = Instant::now();
    let result = batch.run(&["--refresh", "--wait-seconds", "20"], 1);
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "waited for an action that already had capacity"
    );
    assert_eq!(result["status"], "blocked");
    assert!(!polls.exists());
    assert!(!batch.root().join("calls").exists());
}

#[test]
fn early_wake_and_unrelated_updates_share_one_wait_budget() {
    // One grant can fund only the first job. Waking partway through the wait
    // must leave just its unused portion for the second job.
    let batch = Batch::with_passive_window(&[("first", "credit"), ("second", "credit")]);
    let reset = now() + 3600;
    batch.observe("dashboard", reset);
    // Age the accepted reading past the five seconds one stays valid. The
    // next valid reading belongs to the same provider period.
    let mut ledger = batch.ledger();
    let reading = &mut ledger["usage"]["dashboard"]["observation"]["observed_at"];
    *reading = json!(reading.as_u64().unwrap() - 10);
    fs::write(
        batch.root().join(".spool/capacity.json"),
        ledger.to_string(),
    )
    .unwrap();
    let wait = Duration::from_secs(3);
    let began = Instant::now();
    thread::scope(|scope| {
        let running = scope.spawn(|| batch.run(&["--allow", "credit", "--wait-seconds", "3"], 1));
        let first = batch.waiting_report();
        assert!(
            first["jobs"][0]["reason"]
                .as_str()
                .unwrap()
                .contains("stale observation")
        );
        let start = Instant::now();
        for _ in 0..4 {
            batch.observe("other", reset);
            thread::sleep(Duration::from_millis(250));
        }
        assert!(!batch.root().join("calls").exists());
        let woken = start.elapsed();
        batch.observe("dashboard", reset);
        let finished = running.join().unwrap();
        let elapsed = start.elapsed();
        assert_eq!(finished["jobs"][0]["status"], "verified");
        assert_eq!(finished["jobs"][1]["status"], "blocked");
        assert_eq!(batch.calls(), "credit writer\n");
        assert!(began.elapsed() >= wait, "wait cut short: {elapsed:?}");
        // A second full wait would begin at the first wake.
        assert!(elapsed < woken + wait, "wait restarted: {elapsed:?}");
    });
}

#[test]
fn resume_names_the_run_with_a_missing_or_mismatched_checkpoint() {
    let batch = Batch::new(&[("one", "a"), ("two", "b")]);
    batch.run(&[], 0);
    let record = batch.root().join(".spool/runs/tasks-two/record.json");
    let mut bad: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    bad["action"] = json!("alias");
    fs::write(&record, bad.to_string()).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(batch.root())
        .args(["batch", "queue/jobs.json", "--id", "tasks", "--resume"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains("batch checkpoint mismatch for tasks-two"),
        "{stderr}"
    );
    fs::remove_file(&record).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(batch.root())
        .args(["batch", "queue/jobs.json", "--id", "tasks", "--resume"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains("missing child checkpoint for tasks-two"),
        "{stderr}"
    );
    assert_eq!(batch.calls().lines().count(), 2);
}

#[test]
fn a_batch_that_ended_before_a_job_was_planned_goes_on() {
    let batch = Batch::new(&[("one", "a"), ("two", "b")]);
    batch.run(&[], 0);
    let state = batch.root().join(".spool");
    let manifest = fs::read(state.join("batches/tasks/manifest.json")).unwrap();
    let mut calls = 2;
    for left in [&[][..], &["lock"], &["lock", ".tmpAb12Cd"]] {
        // The manifest names both. One got as far as its folder, and two not even there.
        fs::remove_dir_all(&state).unwrap();
        let run = state.join("runs/tasks-one");
        for dir in [&run, &state.join("batches/tasks")] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::write(state.join("batches/tasks/manifest.json"), &manifest).unwrap();
        for name in left {
            fs::write(run.join(name), "").unwrap();
        }
        for _ in 0..2 {
            let done = batch.run(&["--resume"], 0);
            assert_eq!(
                (&done["status"], &done["units"]),
                (&json!("verified"), &json!(2))
            );
        }
        calls += 2;
        assert_eq!(batch.calls().lines().count(), calls);
    }
    // Somebody was asked in this one, whatever is left of it.
    let run = state.join("runs/tasks-two");
    fs::remove_file(run.join("record.json")).unwrap();
    fs::remove_dir_all(run.join("candidate")).unwrap();
    batch.run(&["--resume"], 2);
    fs::remove_dir_all(&run).unwrap();
    batch.run(&["--resume"], 2);
    assert_eq!(batch.calls().lines().count(), calls);
}

#[test]
fn preflight_names_the_duplicate_job_id() {
    let mut batch = Batch::new(&[("one", "a"), ("two", "b")]);
    batch.jobs[1]["id"] = json!("ONE");
    fs::write(
        batch.root().join("queue/jobs.json"),
        json!({"version":1,"jobs":batch.jobs}).to_string(),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(batch.root())
        .args(["batch", "queue/jobs.json", "--id", "tasks"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("duplicate job id ONE"), "{stderr}");
    assert!(!batch.root().join(".spool").exists());
    assert!(!batch.root().join("calls").exists());
}

#[test]
fn preflight_names_the_job_and_action_for_bad_or_policy_pinned_actions() {
    let mut batch = Batch::new(&[("one", "a"), ("two", "missing")]);
    fs::write(
        batch.root().join("queue/jobs.json"),
        json!({"version":1,"jobs":batch.jobs}).to_string(),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(batch.root())
        .args(["batch", "queue/jobs.json", "--id", "tasks"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains("unknown action missing for job two"),
        "{stderr}"
    );
    assert!(!batch.root().join(".spool").exists());
    assert!(!batch.root().join("calls").exists());

    batch.jobs[1]["action"] = json!("b");
    fs::write(
        batch.root().join("queue/jobs.json"),
        json!({"version":1,"jobs":batch.jobs}).to_string(),
    )
    .unwrap();
    let pool = batch.inspect("pool");
    let policy = json!({"version":1,"pool_sha256":pool["pool_sha256"],"routes":{"repair":"b"}});
    fs::write(batch.root().join("policy.json"), policy.to_string()).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(batch.root())
        .args([
            "batch",
            "queue/jobs.json",
            "--id",
            "tasks",
            "--policy",
            "policy.json",
        ])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains("job one cannot pin action a with --policy"),
        "{stderr}"
    );
    assert!(!batch.root().join(".spool").exists());
    assert!(!batch.root().join("calls").exists());
}

#[test]
fn preflight_explains_invalid_batch_policy() {
    let batch = Batch::new(&[("one", "")]);
    fs::write(
        batch.root().join("queue/jobs.json"),
        json!({"version":1,"jobs":batch.jobs}).to_string(),
    )
    .unwrap();
    let pool = batch.inspect("pool");
    for (policy, expected) in [
        (
            json!({"version":2,"pool_sha256":pool["pool_sha256"],"routes":{"repair":"b"}}),
            "unsupported batch policy version 2",
        ),
        (
            json!({"version":1,"pool_sha256":"wrong","routes":{"repair":"b"}}),
            "batch policy does not match the current pool",
        ),
        (
            json!({"version":1,"pool_sha256":pool["pool_sha256"],"routes":{"repair":"missing"}}),
            "batch policy routes family repair to unknown action missing",
        ),
    ] {
        fs::write(batch.root().join("policy.json"), policy.to_string()).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(batch.root())
            .args([
                "batch",
                "queue/jobs.json",
                "--id",
                "tasks",
                "--policy",
                "policy.json",
            ])
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{stderr}");
        assert!(stderr.contains(expected), "{stderr}");
        assert!(!batch.root().join(".spool").exists());
        assert!(!batch.root().join("calls").exists());
    }
}

#[test]
fn preflight_names_the_batch_id_when_missing_or_existing() {
    let batch = Batch::new(&[("one", "a")]);
    fs::write(
        batch.root().join("queue/jobs.json"),
        json!({"version":1,"jobs":batch.jobs}).to_string(),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(batch.root())
        .args(["batch", "queue/jobs.json", "--id", "tasks", "--resume"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("batch tasks does not exist"), "{stderr}");
    assert!(!batch.root().join(".spool").exists());

    batch.run(&[], 0);
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(batch.root())
        .args(["batch", "queue/jobs.json", "--id", "tasks"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains("batch tasks exists, inspect runs or use --resume"),
        "{stderr}"
    );
    assert_eq!(batch.calls(), "a writer\n");
}

#[test]
fn preflight_names_the_job_when_a_mission_file_is_malformed() {
    let batch = Batch::new(&[("one", "a"), ("two", "b")]);
    fs::write(batch.root().join("queue/two/m.json"), "{not json").unwrap();
    fs::write(
        batch.root().join("queue/jobs.json"),
        json!({"version":1,"jobs":batch.jobs}).to_string(),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(batch.root())
        .args(["batch", "queue/jobs.json", "--id", "tasks"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains("cannot read the mission of job two"),
        "{stderr}"
    );
    assert!(!batch.root().join(".spool").exists());
    assert!(!batch.root().join("calls").exists());
}

#[test]
fn preflight_names_the_job_when_a_mission_input_cannot_be_read() {
    let batch = Batch::new(&[("one", "a"), ("two", "b")]);
    fs::write(batch.root().join("queue/two/code"), b"\xff").unwrap();
    fs::write(
        batch.root().join("queue/jobs.json"),
        json!({"version":1,"jobs":batch.jobs}).to_string(),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(batch.root())
        .args(["batch", "queue/jobs.json", "--id", "tasks"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains("cannot read the mission files of job two"),
        "{stderr}"
    );
    assert!(!batch.root().join(".spool").exists());
    assert!(!batch.root().join("calls").exists());
}

#[test]
fn preflight_names_the_batch_file_when_it_cannot_be_read() {
    let batch = Batch::new(&[("one", "a")]);
    fs::write(batch.root().join("queue/jobs.json"), "{not json").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(batch.root())
        .args(["batch", "queue/jobs.json", "--id", "tasks"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains("cannot read the batch file queue/jobs.json"),
        "{stderr}"
    );
    assert!(!batch.root().join(".spool").exists());
    assert!(!batch.root().join("calls").exists());
}

#[test]
fn preflight_names_the_batch_policy_when_it_cannot_be_read() {
    let batch = Batch::new(&[("one", "")]);
    fs::write(
        batch.root().join("queue/jobs.json"),
        json!({"version":1,"jobs":batch.jobs}).to_string(),
    )
    .unwrap();
    fs::write(batch.root().join("policy.json"), "{not json").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(batch.root())
        .args([
            "batch",
            "queue/jobs.json",
            "--id",
            "tasks",
            "--policy",
            "policy.json",
        ])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains("cannot read the batch policy policy.json"),
        "{stderr}"
    );
    assert!(!batch.root().join(".spool").exists());
    assert!(!batch.root().join("calls").exists());
}

#[test]
fn batch_invocations_share_one_collector_refresh_cooldown() {
    let batch = Batch::with_passive_window(&[("denied", "credit")]);
    batch.run(&["--refresh", "--allow", "credit"], 1);
    batch.observe("other", now() + 3600);
    for _ in 0..9 {
        let mut ledger = batch.ledger();
        let reading = &mut ledger["usage"]["other"]["observation"]["observed_at"];
        *reading = json!(reading.as_u64().unwrap() - 10);
        fs::write(
            batch.root().join(".spool/capacity.json"),
            ledger.to_string(),
        )
        .unwrap();
        batch.run(&["--resume", "--refresh", "--allow", "credit"], 1);
    }
    assert_eq!(
        fs::read_to_string(batch.root().join("polls")).unwrap(),
        "polled\n"
    );
}

#[test]
fn an_interrupted_manifest_write_names_the_file_on_resume() {
    let batch = Batch::new(&[("one", "a")]);
    batch.run(&[], 0);
    let path = batch.root().join(".spool/batches/tasks/manifest.json");
    let mut bytes = fs::read(&path).unwrap();
    bytes.truncate(bytes.len() / 2);
    fs::write(&path, bytes).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(batch.root())
        .args(["batch", "queue/jobs.json", "--id", "tasks", "--resume"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains("cannot read the batch manifest"),
        "{stderr}"
    );
    assert!(stderr.contains("manifest.json"), "{stderr}");
    assert_eq!(batch.calls(), "a writer\n");
}

#[test]
fn resume_runs_ready_jobs_in_parallel_across_groups() {
    let mut ids: Vec<String> = (0..10).map(|i| format!("job-{i}")).collect();
    let mut actions: Vec<String> = (0..10).map(|i| format!("w{i}")).collect();
    ids.push("recovery".into());
    actions.push("rec".into());
    let spec: Vec<(&str, &str)> = ids
        .iter()
        .zip(&actions)
        .map(|(id, a)| (id.as_str(), a.as_str()))
        .collect();
    let mut batch = Batch::new(&spec);
    batch.jobs.pop();
    let root = batch.root();
    let worker = r#"
from pathlib import Path
import json, sys, time
root = Path(__file__).parent
name, group = sys.argv[1:3]
req = json.load(sys.stdin)
with (root / "calls").open("a") as out:
    print(name, req["role"], file=out)
if not (root / "found").exists():
    print('{"version":1,"status":"worker_stopped","stage":"deadline"}')
    sys.exit(68)
if (root / "barrier").exists():
    (root / f"{group}.ready").touch()
    deadline = time.monotonic() + 5
    while len(list(root.glob("g*.ready"))) < 10:
        if (root / "timed_out").exists() or time.monotonic() >= deadline:
            (root / "timed_out").touch()
            break
        time.sleep(0.01)
    (root / f"{group}.overlap").write_text(str(len(list(root.glob("g*.ready")))))
print(json.dumps(dict(brief="reviewed", edits=dict(code="fixed"))))
"#;
    fs::write(root.join("worker.py"), worker).unwrap();
    let mut groups = serde_json::Map::new();
    let mut resources = serde_json::Map::new();
    let mut pool_actions = serde_json::Map::new();
    for i in 0..10 {
        let g = format!("g{i}");
        let w = format!("w{i}");
        groups.insert(
            g.clone(),
            json!({"billing":"local","spare":false,"slots":1,"limit":2}),
        );
        resources.insert(
            w.clone(),
            json!({"command":["python3","-I","-S",root.join("worker.py"),&w,&g],
                   "group":g,"units":1,"context_bytes":8192}),
        );
        pool_actions.insert(w.clone(), json!({"writer":w}));
    }
    groups.insert(
        "rec".into(),
        json!({"billing":"local","spare":false,"slots":1,"limit":1}),
    );
    resources.insert(
        "rec".into(),
        json!({"command":["python3","-I","-S",root.join("worker.py"),"rec","rec"],
               "group":"rec","units":1,"context_bytes":8192}),
    );
    pool_actions.insert("rec".into(), json!({"writer":"rec"}));
    let pool = json!({
        "version": 1,
        "default": "w0",
        "groups": groups,
        "resources": resources,
        "actions": pool_actions
    });
    fs::write(root.join("pool.json"), pool.to_string()).unwrap();

    let first = batch.run(&["--jobs", "10"], 1);
    assert_eq!(first["status"], "held");
    assert_eq!(first["units"], 10);

    fs::write(root.join("found"), "").unwrap();
    let recovery = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args([
            "run",
            "queue/recovery/m.json",
            "--id",
            "recovery",
            "--action",
            "rec",
        ])
        .output()
        .unwrap();
    assert!(recovery.status.success(), "{recovery:?}");

    fs::write(root.join("barrier"), "").unwrap();
    let done = batch.run(&["--resume", "--jobs", "10"], 0);
    assert_eq!(done["status"], "verified");
    assert_eq!(done["units"], 20);
    assert_eq!(batch.calls().lines().count(), 21);
    let overlap: Vec<usize> = (0..10)
        .map(|i| {
            fs::read_to_string(root.join(format!("g{i}.overlap")))
                .unwrap()
                .trim()
                .parse()
                .unwrap()
        })
        .collect();
    assert_eq!(overlap, vec![10; 10]);
}

#[test]
fn retry_now_wave_subtracts_its_elapsed_time_from_the_wait_budget() {
    let mut batch = Batch::new(&[("pause", "a"), ("lost", "b"), ("recovery", "b")]);
    batch.jobs.pop();
    let path = batch.root().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["windows"] = json!({"short":{"kind":"rolling","seconds":1,"limit":1}});
    pool["groups"]["shared"]["windows"] = json!(["short"]);
    pool["groups"]["shared"]["limit"] = json!(5);
    pool["groups"]["other"]["limit"] = json!(3);
    fs::write(path, pool.to_string()).unwrap();
    let pause = batch.root().join("queue/pause/m.json");
    let mut m: Value = serde_json::from_slice(&fs::read(&pause).unwrap()).unwrap();
    m["budget"] = json!(5);
    fs::write(pause, m.to_string()).unwrap();

    let first = batch.run(&["--jobs", "2"], 1);
    assert_eq!(first["jobs"][0]["status"], "paused");
    assert_eq!(first["jobs"][1]["status"], "held");

    fs::write(batch.root().join("found"), "").unwrap();
    let recovery = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(batch.root())
        .args([
            "run",
            "queue/recovery/m.json",
            "--id",
            "recovery",
            "--action",
            "b",
        ])
        .output()
        .unwrap();
    assert!(recovery.status.success(), "{recovery:?}");
    // Let the one-second rolling window clear so both jobs resume together.
    thread::sleep(Duration::from_millis(2100));

    let hold = batch.root().join("hold");
    fs::write(&hold, "").unwrap();
    thread::scope(|scope| {
        let running =
            scope.spawn(|| batch.run(&["--resume", "--jobs", "2", "--wait-seconds", "1"], 1));
        let start = Instant::now();
        while !batch.root().join("holding").exists() {
            assert!(start.elapsed() < Duration::from_secs(6));
            thread::sleep(Duration::from_millis(10));
        }
        // Hold the sibling past the one-second wait budget while the paused
        // job also pauses again in the same wave.
        thread::sleep(Duration::from_millis(1500));
        fs::remove_file(&hold).unwrap();
        let done = running.join().unwrap();
        assert_eq!(done["status"], "paused");
        assert_eq!(done["jobs"][0]["status"], "paused");
        assert_eq!(done["jobs"][1]["status"], "verified");
    });
    let a_calls = batch
        .calls()
        .lines()
        .filter(|&line| line == "a writer")
        .count();
    assert_eq!(a_calls, 2);
}

#[test]
fn resumed_wave_saves_successful_siblings_before_returning_a_join_error() {
    let mut batch = Batch::new(&[("first", "a"), ("second", "b"), ("recovery", "b")]);
    batch.jobs.pop();
    let root = batch.root();
    let worker = r#"
from pathlib import Path
import json, sys, time
root = Path(__file__).parent
name, group = sys.argv[1:3]
req = json.load(sys.stdin)
with (root / "calls").open("a") as out:
    print(name, req["role"], file=out)
if not (root / "found").exists():
    print('{"version":1,"status":"worker_stopped","stage":"deadline"}')
    sys.exit(68)
if (root / "barrier").exists():
    (root / f"{group}.ready").touch()
    deadline = time.monotonic() + 6
    while not all((root / f"{g}.ready").exists() for g in ("shared", "other")):
        if time.monotonic() >= deadline:
            sys.exit(3)
        time.sleep(0.01)
    if name == "a":
        record = root / ".spool/runs/tasks-first/record.json"
        record.unlink()
        record.mkdir()
print(json.dumps(dict(brief="reviewed", edits=dict(code="fixed"))))
"#;
    fs::write(root.join("worker.py"), worker).unwrap();
    let path = root.join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["groups"]["other"]["limit"] = json!(3);
    fs::write(path, pool.to_string()).unwrap();

    let first = batch.run(&["--jobs", "2"], 1);
    assert_eq!(first["status"], "held");
    assert_eq!(first["units"], 2);

    fs::write(root.join("found"), "").unwrap();
    let recovery = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args([
            "run",
            "queue/recovery/m.json",
            "--id",
            "recovery",
            "--action",
            "b",
        ])
        .output()
        .unwrap();
    assert!(recovery.status.success(), "{recovery:?}");

    fs::write(root.join("barrier"), "").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args([
            "batch",
            "queue/jobs.json",
            "--id",
            "tasks",
            "--resume",
            "--jobs",
            "2",
        ])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("tasks-first"), "{stderr}");

    let report: Value =
        serde_json::from_slice(&fs::read(root.join(".spool/batches/tasks/report.json")).unwrap())
            .unwrap();
    assert_eq!(report["jobs"][0]["status"], "held");
    assert_eq!(report["jobs"][1]["status"], "verified");
    assert_eq!(report["jobs"][1]["units"], 2);
    assert_eq!(report["units"], 3);
}
