//! A burst of finished jobs of one family must not hide the newest finished
//! jobs of the family a forecast is asked about. Every worker is an offline
//! test double.
#[path = "support/worker.rs"]
mod worker;

use serde_json::{Value, json};
use std::{fs, process::Command};

const WORKER: &str = r#"
import json, sys
from pathlib import Path
root, name = Path(__file__).parent, sys.argv[1]
job = json.load(sys.stdin)['goal']
with (root/'calls').open('a') as log:
    log.write(job + '=' + name + '\n')
bad = name == 'b' and job.startswith('train') or (root/'bad').exists()
print(json.dumps(dict(brief='edit', edits={'code':'wrong' if bad else 'fixed'})))
"#;

struct Fleet {
    dir: tempfile::TempDir,
    pool: Value,
}

impl Fleet {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("worker.py");
        fs::write(&script, WORKER).unwrap();
        fs::write(dir.path().join("code"), "broken").unwrap();
        let resource = |name| {
            json!({"command":worker::command(&script, &[name]),"group":name,
            "probe":true,"units":1,"context_bytes":8192})
        };
        let group = json!({"billing":"subscription","limit":1,"slots":1});
        let pool = json!({"version":1,"default":"a","groups":{"a":group,"b":group},
            "resources":{"a":resource("a"),"b":resource("b")},
            "actions":{"a":{"writer":"a"},"b":{"writer":"b"}}});
        Self { dir, pool }
    }

    fn cli(&self, args: &[&str]) -> Value {
        let root = self.dir.path();
        fs::write(root.join("pool.json"), self.pool.to_string()).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(root)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?} {out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn add(&self, id: &str, allow: &[&str]) {
        let mission = json!({"version":1,"family":"fix","goal":id,"root":".",
            "files":["code"],"writable":["code"],"timeout_ms":5000,"budget":1,
            "verify":["sh","-c","grep -qx fixed code"],"allow_resources":allow});
        fs::write(self.dir.path().join("m.json"), mission.to_string()).unwrap();
        self.cli(&["queue", "add", "m.json", "--id", id]);
    }

    fn drain(&self) -> Value {
        self.cli(&[
            "queue", "work", "--jobs", "2", "--all-in", "--live", "--learn",
        ])
    }
}

#[test]
fn forecast_keeps_times_of_its_family_past_a_burst_of_another() {
    let mut f = Fleet::new();
    f.pool["groups"]["a"]["limit"] = json!(20);
    for job in ["one", "two", "three"] {
        f.add(job, &["a"]);
    }
    assert_eq!(f.drain()["counts"], json!({"verified":3}));
    let root = f.dir.path();
    let jobs = root.join(".spool/queue/jobs");
    let runs = root.join(".spool/runs");
    let read = |path: &std::path::Path| -> Value {
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    };
    let newest = ["one", "two", "three"]
        .iter()
        .map(|job| {
            read(&jobs.join(job).join("receipt.json"))["updated_at"]
                .as_u64()
                .unwrap()
        })
        .max()
        .unwrap();
    // 128 newer finished jobs of another family would fill a window that only
    // looked at the newest 128 of any family and hide the three of `fix`.
    for i in 0..128_u64 {
        let source = ["one", "two", "three"][i as usize % 3];
        let id = format!("other-{i}");
        let run = format!("q-{id}");
        let dir = jobs.join(&id);
        fs::create_dir(&dir).unwrap();
        let mut mission = read(&jobs.join(source).join("mission.json"));
        mission["family"] = json!("other");
        mission["goal"] = json!(id);
        fs::write(dir.join("mission.json"), mission.to_string()).unwrap();
        let mut receipt = read(&jobs.join(source).join("receipt.json"));
        let input = format!("{i:064x}");
        receipt["id"] = json!(id);
        receipt["run"] = json!(run);
        receipt["input_sha256"] = json!(input);
        receipt["updated_at"] = json!(newest + 1 + i);
        fs::write(dir.join("receipt.json"), receipt.to_string()).unwrap();
        let dir = runs.join(&run);
        fs::create_dir(&dir).unwrap();
        let mut record = read(&runs.join(format!("q-{source}")).join("record.json"));
        record["id"] = json!(run);
        record["input_sha256"] = json!(input);
        for event in record["events"].as_array_mut().unwrap() {
            event["run"] = json!(run);
        }
        fs::write(dir.join("record.json"), record.to_string()).unwrap();
    }
    let path = root.join("m.json");
    let mut mission = read(&path);
    mission["family"] = json!("fix");
    fs::write(&path, mission.to_string()).unwrap();
    let args = ["plan", "m.json", "--forecast", "--all-in", "--live"];
    let plan = f.cli(&args);
    let action = &plan["forecast"]["actions"]["a"];
    assert_eq!(action["tasks"], 3);
    assert_eq!(action["verified"], 3);
    assert!(action["verified_p90_seconds"].as_u64().unwrap() >= 1);
    mission["family"] = json!("other");
    fs::write(&path, mission.to_string()).unwrap();
    let plan = f.cli(&args);
    let action = &plan["forecast"]["actions"]["a"];
    assert_eq!(action["tasks"], 128);
    assert_eq!(action["verified"], 128);
}
