//! Competing initial queue claims. Every worker is an offline test double.
use serde_json::{Value, json};
use std::{fs, process::Command};

const WORKER: &str = r#"
import json, sys
from pathlib import Path
root, name = Path(__file__).parent, sys.argv[1]
if '--probe' in sys.argv:
    ready = not (root/(name+'.offline')).exists()
    print(json.dumps(dict(version=1, state='available' if ready else 'unavailable',
                          evidence='worker_ready' if ready else 'worker_unavailable')))
    sys.exit()
job = json.load(sys.stdin)['goal']
with (root/'calls').open('a') as log:
    log.write(job + '=' + name + '\n')
bad = name == 'b' and job.startswith('train')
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
            json!({"command":["python3","-I","-S",script,name],"group":name,
            "probe":true,"units":1,"context_bytes":8192})
        };
        let group = json!({"billing":"subscription","limit":1,"slots":1});
        let mut pool = json!({"version":1,"default":"a","groups":{"a":group,"b":group},
            "resources":{"a":resource("a"),"b":resource("b")},
            "actions":{"a":{"writer":"a"},"b":{"writer":"b"}}});
        pool["resources"]["a"]["capabilities"] = json!(["special"]);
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
        self.submit(id, json!({"allow_resources":allow}));
    }

    fn submit(&self, id: &str, fields: Value) {
        let mut mission = json!({"version":1,"family":"fix","goal":id,"root":".",
            "files":["code"],"writable":["code"],"timeout_ms":5000,"budget":1,
            "verify":["sh","-c","grep -qx fixed code"]});
        mission
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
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
fn a_tied_writer_keeps_a_constrained_sibling_runnable_without_reordering() {
    for fields in [
        json!({"allow_resources":["a"]}),
        json!({"requires":["special"]}),
    ] {
        let f = Fleet::new();
        f.add("flex", &[]);
        f.submit("narrow", fields);
        let report = f.drain();
        assert_eq!(report["counts"], json!({"verified":2}));
        assert_eq!(report["jobs"][0]["id"], "flex");
        assert_eq!(report["jobs"][0]["writer"], "b");
        assert_eq!(report["jobs"][0]["learned"], false);
        assert_eq!(report["jobs"][1]["writer"], "a");
        assert_eq!(f.cli(&["usage"])["spent"], json!({"a":1,"b":1}));
        assert_eq!(f.drain()["finished"], 0);
        let calls = fs::read_to_string(f.dir.path().join("calls")).unwrap();
        assert_eq!(calls.lines().count(), 2);
        assert!(calls.contains("flex=b"));
        assert!(calls.contains("narrow=a"));
    }
}

#[test]
fn a_peer_using_an_account_alias_has_precedence_over_later_demand() {
    let mut f = Fleet::new();
    f.pool["resources"]["alias"] = f.pool["resources"]["a"].clone();
    f.pool["actions"]["alias"] = json!({"writer":"alias"});
    f.add("flex", &[]);
    f.add("first", &["alias"]);
    f.add("later", &["b"]);
    let report = f.drain();
    assert_eq!(report["jobs"][0]["writer"], "b");
    assert_eq!(report["jobs"][1]["writer"], "alias");
    assert_eq!(report["jobs"][2]["status"], "blocked");
    assert_eq!(report["units"], 2);
}

#[test]
fn a_sibling_cannot_override_a_deadline_billing_class_or_admission_check() {
    for case in [
        "earlier", "class", "grant", "cost", "budget", "retries", "offline", "shared", "single",
        "ordinary",
    ] {
        let mut f = Fleet::new();
        match case {
            "earlier" => f.pool["groups"]["a"]["expires_at"] = json!(4102444800u64),
            "class" => f.pool["groups"]["b"]["billing"] = json!("local"),
            "cost" | "budget" => {
                f.pool["resources"]["b"]["units"] = json!(2);
                f.pool["groups"]["b"]["limit"] = json!(2);
            }
            "retries" => f.pool["actions"]["b"]["max_attempts"] = json!(1),
            "offline" => fs::write(f.dir.path().join("b.offline"), "").unwrap(),
            "shared" => {
                f.pool["windows"] = json!({"cap":{"kind":"rolling","seconds":3600,"limit":1}});
                for group in ["a", "b"] {
                    f.pool["groups"][group]["windows"] = json!(["cap"]);
                }
            }
            _ => {}
        }
        match case {
            "cost" => f.submit("flex", json!({"budget":2})),
            "retries" => f.submit("flex", json!({"attempts":2,"budget":2})),
            "grant" => f.add("flex", &["a"]),
            _ => f.add("flex", &[]),
        }
        f.add("only", &["a"]);
        let report = if case == "single" {
            f.cli(&["queue", "work", "--all-in", "--jobs", "1"])
        } else if case == "ordinary" {
            f.cli(&["queue", "work", "--jobs", "2", "--allow", "subscription"])
        } else {
            f.drain()
        };
        assert_eq!(report["jobs"][0]["writer"], "a", "{case}");
        assert_eq!(report["jobs"][1]["status"], "blocked", "{case}");
        assert_eq!(report["units"], 1);
    }
}

#[test]
fn a_supported_learned_preference_still_wins() {
    let mut f = Fleet::new();
    for name in ["a", "b"] {
        f.pool["groups"][name]["limit"] = json!(3);
    }
    for id in ["train1", "train2"] {
        for name in ["a", "b"] {
            f.add(&format!("{id}{name}"), &[name]);
        }
    }
    assert_eq!(f.drain()["finished"], 4);
    f.add("flex", &[]);
    f.add("only", &["a"]);
    f.drain();
    let first = f.cli(&["queue", "status", "flex"]);
    assert_eq!(first["writer"], "a");
    assert_eq!(first["learned"], true);
    assert_eq!(f.cli(&["queue", "status", "only"])["status"], "blocked");
}

#[test]
fn forecast_uses_only_comparable_checked_runs_and_is_read_only() {
    let mut f = Fleet::new();
    f.pool["groups"]["a"]["limit"] = json!(20);
    f.pool["groups"]["a"]["expires_at"] = json!(4102444800_u64);
    for job in ["one", "two", "three"] {
        f.add(job, &["a"]);
    }
    f.submit("repeat", json!({"goal":"one","allow_resources":["a"]}));
    f.submit(
        "another",
        json!({"family":"PRIVATE_OTHER","allow_resources":["a"]}),
    );
    let completed = f.drain();
    assert_eq!(completed["counts"], json!({"verified":5}));
    let root = f.dir.path();
    let path = root.join("m.json");
    let mut mission: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    mission["family"] = json!("fix");
    fs::write(path, mission.to_string()).unwrap();
    let before = fs::read(root.join(".spool/capacity.json")).unwrap();
    let calls = fs::read(root.join("calls")).unwrap();
    let args = ["plan", "m.json", "--forecast", "--all-in", "--live"];
    let forecast = f.cli(&args);
    let original = f.cli(&["plan", "m.json", "--all-in", "--live"]);
    assert_eq!(forecast["action"], original["action"]);
    assert_eq!(forecast["policy_sha256"], original["policy_sha256"]);
    assert!(original.get("forecast").is_none());
    assert_eq!(forecast["dispatched"], false);
    assert!(!forecast.to_string().contains("PRIVATE"));
    let actions = &forecast["forecast"]["actions"];
    assert!(actions.get("b").is_none());
    assert_eq!(actions["a"]["tasks"], 3);
    assert_eq!(actions["a"]["verified"], 3);
    assert_eq!(actions["a"]["fits_before_reset"], true);
    assert!(actions["a"]["verified_p90_seconds"].as_u64().unwrap() >= 1);
    assert_eq!(f.cli(&args[..4])["forecast"]["actions"]["a"]["tasks"], 0);
    let record = root.join(".spool/runs/q-three/record.json");
    let mut data: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    data["events"][1]["at"] = json!(0);
    fs::write(record, data.to_string()).unwrap();
    let cold = f.cli(&args);
    assert_eq!(cold["forecast"]["actions"]["a"]["verified"], 2);
    assert!(cold["forecast"]["actions"]["a"]["fits_before_reset"].is_null());
    assert_eq!(fs::read(root.join(".spool/capacity.json")).unwrap(), before);
    assert_eq!(fs::read(root.join("calls")).unwrap(), calls);
    f.pool["groups"]["a"]["limit"] = json!(21);
    assert_eq!(f.cli(&args)["forecast"]["actions"]["a"]["tasks"], 0);
}
