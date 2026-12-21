//! Offline scheduler checks. Each fixture uses one account ledger and a
//! separate working directory for every mission.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

const WORKER: &str = r#"
from pathlib import Path
import json, sys, time
root = Path(__file__).parent
name, group = sys.argv[1:3]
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
if req["goal"] == "uncertain":
    sys.exit(4)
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
            "groups":{"shared":{"billing":"local","slots":1,"limit":2},
                      "other":{"billing":"local","slots":1,"limit":1},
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
    batch.jobs[0].as_object_mut().unwrap().remove("action");
    let result = batch.run(&flags, 0);
    assert_eq!(result["jobs"][0]["action"], "b");
    assert_eq!(batch.calls(), "b writer\n");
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
fn unresolved_worker_remains_charged_and_is_never_replayed() {
    let batch = Batch::new(&[("uncertain", "a")]);
    for result in [batch.run(&[], 1), batch.run(&["--resume"], 1)] {
        assert_eq!(result["status"], "uncertain");
        assert_eq!(result["jobs"][0]["status"], "uncertain");
        assert_eq!(result["units"], 1);
    }
    assert_eq!(batch.calls(), "a writer\n");
    let ledger = batch.ledger();
    assert_eq!(ledger["spent"]["shared"], 1);
    assert_eq!(ledger["pending"]["tasks-uncertain"]["total_units"], 1);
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
