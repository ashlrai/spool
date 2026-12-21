//! Retry evidence must come from completed checks on two distinct jobs.
//! All commands, including readiness probes, are local test doubles.
use serde_json::{Value, json};
use std::{fs, process::Command};

const LEARN: &[&str] = &["--all-in", "--learn", "--live"];
const SCRIPT: &str = r#"
import json, sys
from pathlib import Path
root, role = Path(__file__).parent, sys.argv[1]
if role == 'check':
    body = Path('code').read_text()
    if body == 'fixed':
        sys.exit(0)
    hint = Path('case').read_text() if body == 'PRIVATE_wrong' else 'repair'
    print(json.dumps(dict(version=1,failed=[hint])))
    sys.exit(1)
if '--probe' in sys.argv:
    ok = not (root/(role+'.offline')).exists()
    print(json.dumps(dict(version=1,state='available' if ok else 'unavailable',
                          evidence='worker_ready' if ok else 'worker_unavailable')))
    sys.exit(0)
request = json.load(sys.stdin)
assert request['role'] == 'writer'
with (root/'calls').open('a') as log:
    log.write(role)
if role == 'a':
    edit = 'PRIVATE_wrong'
    if 'self-correct' in request['goal'] and json.loads(request['feedback'])['stage'] == 'retry':
        edit = 'fixed'
else:
    feedback = json.loads(request['feedback'])
    assert feedback['stage'] == 'retry'
    assert feedback['previous_edits']['code'] == 'PRIVATE_wrong'
    assert feedback['hints'] == ['PRIVATE_hint']
    edit = 'PRIVATE_worse' if 'counter' in request['goal'] else 'fixed'
print(json.dumps(dict(brief='PRIVATE_brief',edits={'code':edit})))
"#;

struct Fixture {
    root: tempfile::TempDir,
    pool: Value,
    mission: Value,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let script = root.path().join("worker.py");
        fs::write(&script, SCRIPT).unwrap();
        fs::write(root.path().join("code"), "PRIVATE_original").unwrap();
        fs::write(root.path().join("case"), "repair").unwrap();
        let command = |name| json!(["python3", "-I", "-S", script, name]);
        let worker = |name| {
            json!({"command":command(name),"group":name,
            "units":1,"context_bytes":8192,"probe":true})
        };
        let group = json!({"billing":"local","slots":1,"limit":100});
        let pool = json!({"version":1,"default":"a","groups":{"a":group,"b":group},
            "resources":{"a":worker("a"),"b":worker("b")},
            "actions":{"a":{"writer":"a"},"b":{"writer":"b"}}});
        let mission = json!({"version":1,"root":".","family":"repair","timeout_ms":5000,
            "files":["code","case"],"writable":["code"],"verify":command("check"),"verify_files":[script],
            "verify_hints":{"repair":"PRIVATE_hint","other":"PRIVATE_other"}});
        Self {
            root,
            pool,
            mission,
        }
    }

    fn output(&self, args: &[&str], code: i32) -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(self.root.path())
            .args(args)
            .output()
            .unwrap();
        let stdout = String::from_utf8(out.stdout).unwrap();
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert!(!stdout.contains("PRIVATE_") && !stderr.contains("PRIVATE_"));
        assert_eq!(out.status.code(), Some(code), "{args:?} {stdout} {stderr}");
        stdout
    }

    fn cli(&self, args: &[&str], code: i32) -> Value {
        serde_json::from_str(&self.output(args, code)).unwrap()
    }

    fn first_check(&self, id: &str) -> Value {
        self.output(&["trace", &format!("q-{id}")], 0)
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .find(|e| e["event"] == "check" && e["detail"]["step"] == 1)
            .unwrap()["detail"]
            .clone()
    }

    fn prepare(&self, goal: &str, attempts: u8) {
        let root = self.root.path();
        let mut mission = self.mission.clone();
        mission["goal"] = json!(format!("PRIVATE_{goal}"));
        mission["attempts"] = json!(attempts);
        mission["budget"] = json!(attempts);
        fs::write(root.join("mission.json"), mission.to_string()).unwrap();
        fs::write(root.join("pool.json"), self.pool.to_string()).unwrap();
        fs::write(root.join("calls"), "").unwrap();
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.root.path().join("calls")).unwrap()
    }

    fn job(&self, id: &str, goal: &str, attempts: u8, flags: &[&str], expected: &str) {
        self.prepare(goal, attempts);
        self.cli(&["queue", "add", "mission.json", "--id", id], 0);
        let mut args = vec!["queue", "work", "--jobs", "1"];
        args.extend_from_slice(flags);
        let result = self.cli(&args, 0);
        assert_eq!(result["finished"], 1, "{id}: {result}");
        let row = self.cli(&["queue", "status", id], 0);
        assert_eq!(self.calls(), expected, "{id}: {row}");
        assert_eq!(row["action"], "a");
        assert_eq!(row["pending"], false);
        assert_eq!(row["units"], expected.len());
        let mixed = expected.contains('b');
        if mixed {
            assert_eq!(
                row["writer"],
                if expected.ends_with('b') { "b" } else { "a" }
            );
            assert_eq!(row["handoffs"], 1);
            assert_eq!(row["evidence_recorded"], false);
            let recorded = flags.contains(&"--learn") && (expected == "aab" || goal == "counter");
            assert_eq!(row["recovery_recorded"] == true, recorded, "{id}: {row}");
        }
        assert_eq!(
            row["status"],
            if (mixed && goal != "counter") || goal == "self-correct" {
                "verified"
            } else {
                "failed"
            }
        );
    }

    fn train(&self) {
        self.job("one", "one", 3, LEARN, "aab");
        self.job("two", "two", 3, LEARN, "aab");
    }
}

#[test]
fn two_checked_recoveries_save_one_dispatch_on_a_new_job() {
    let f = Fixture::new();
    f.train();
    let history = f.root.path().join(".spool/recovery/outcomes.json");
    let before = fs::read_to_string(&history).unwrap();
    assert!(!before.contains("PRIVATE_"));
    f.job("three", "three", 2, LEARN, "ab");
    let check = f.first_check("three");
    assert_eq!(check["passed"], false);
    let retry = &check["retry"];
    assert_eq!(retry["action"], "b");
    assert_eq!(retry["recoveries"], 2);
    let sha = retry["history_sha256"].as_str().unwrap();
    assert_eq!(sha.len(), 64);
    assert!(sha.bytes().all(|b| b.is_ascii_hexdigit()));
    // An accelerated success is not independent evidence for its own rule.
    assert_eq!(fs::read_to_string(history).unwrap(), before);
    let usage = f.cli(&["usage"], 0);
    assert_eq!(usage["spent"], json!({"a":5,"b":3}));
    assert_eq!(usage["pending"], json!({}));
    let report = f.cli(&["queue", "work", "--all-in", "--learn", "--live"], 0);
    assert_eq!(report["finished"], 0);
    assert_eq!(f.calls(), "ab");
}

#[test]
fn resubmitting_identical_work_does_not_manufacture_a_second_win() {
    let f = Fixture::new();
    f.job("one", "same", 3, LEARN, "aab");
    f.job("renamed", "same", 3, LEARN, "aab");
    f.job("cold", "cold", 2, LEARN, "aa");
}

#[test]
fn a_checked_loss_by_the_successor_prevents_a_preference() {
    let f = Fixture::new();
    f.job("counter", "counter", 3, LEARN, "aab");
    f.train();
    f.job("contested", "contested", 2, LEARN, "aa");
}

#[test]
fn losing_an_accelerated_retry_withdraws_the_preference() {
    let f = Fixture::new();
    f.train();
    f.job("loss", "counter", 2, LEARN, "ab");
    assert_eq!(f.first_check("loss")["retry"]["action"], "b");
    f.job("later", "later", 2, LEARN, "aa");
    assert!(f.first_check("later").get("retry").is_none());
}

#[test]
fn returning_to_the_first_writer_does_not_hide_a_failed_accelerated_retry() {
    let f = Fixture::new();
    f.train();
    f.job("three", "counter", 3, LEARN, "aba");
    assert_eq!(f.first_check("three")["retry"]["action"], "b");
    f.job("later", "later", 2, LEARN, "aa");
    assert!(f.first_check("later").get("retry").is_none());
}

#[test]
fn a_self_correction_is_evidence_for_letting_the_original_writer_retry() {
    let mut f = Fixture::new();
    f.train();
    f.mission["allow_resources"] = json!(["a"]);
    f.job("corrected", "self-correct", 2, LEARN, "aa");
    let row = f.cli(&["queue", "status", "corrected"], 0);
    assert_eq!(row["evidence_recorded"], true);
    assert_eq!(row["recovery_recorded"], true);
    f.mission["allow_resources"] = json!([]);
    f.job("later", "later", 2, LEARN, "aa");
    assert!(f.first_check("later").get("retry").is_none());
}

#[test]
fn corrupt_recovery_history_cannot_authorize_an_accelerated_retry() {
    let f = Fixture::new();
    f.train();
    let path = f.root.path().join(".spool/recovery/outcomes.json");
    let mut snapshot: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    // Keep valid rows and a well-formed but incorrect snapshot digest.
    snapshot["digest"] = json!("0".repeat(64));
    let damaged = snapshot.to_string();
    fs::write(&path, &damaged).unwrap();
    f.job("later", "later", 2, LEARN, "aa");
    assert!(f.first_check("later").get("retry").is_none());
    assert_eq!(fs::read_to_string(path).unwrap(), damaged);
}

#[test]
fn recovery_requires_opt_in_during_training_and_retry() {
    let f = Fixture::new();
    f.job("unlearned", "unlearned", 3, &["--all-in", "--live"], "aab");
    f.job("one", "one", 3, LEARN, "aab");
    f.job("cold", "cold", 2, LEARN, "aa");
    f.job("two", "two", 3, LEARN, "aab");
    f.job("off", "off", 2, &["--all-in", "--live"], "aa");
    f.job("ordinary", "ordinary", 2, &["--learn", "--live"], "aa");
    f.job(
        "other-mode",
        "other-mode",
        2,
        &["--learn", "--all-in"],
        "aa",
    );
    f.prepare("direct", 2);
    let run = f.cli(
        &[
            "run",
            "mission.json",
            "--id",
            "direct",
            "--all-in",
            "--live",
        ],
        1,
    );
    assert_eq!(run["status"], "failed");
    assert_eq!(f.calls(), "aa");
}

#[test]
fn a_recovery_cannot_expand_authority_or_skip_a_failed_probe() {
    let mut f = Fixture::new();
    f.train();
    f.mission["allow_resources"] = json!(["a"]);
    f.job("restricted", "restricted", 2, LEARN, "aa");
    f.mission["allow_resources"] = json!([]);
    fs::write(f.root.path().join("b.offline"), "").unwrap();
    f.job("offline", "offline", 2, LEARN, "aa");
}

#[test]
fn another_family_hint_or_verifier_cannot_borrow_a_recovery() {
    let mut f = Fixture::new();
    f.train();
    f.mission["family"] = json!("other");
    f.job("family", "family", 2, LEARN, "aa");
    f.mission["family"] = json!("repair");
    // Keep the baseline and A's edit identical. Only the verifier's selected
    // failure ID changes when it checks that edit.
    fs::write(f.root.path().join("case"), "other").unwrap();
    f.job("branch", "branch", 2, LEARN, "aa");
    fs::write(f.root.path().join("case"), "repair").unwrap();
    f.pool["groups"]["a"]["limit"] = json!(101);
    f.job("pool", "pool", 2, LEARN, "aa");
    f.pool["groups"]["a"]["limit"] = json!(100);
    fs::write(
        f.root.path().join("worker.py"),
        format!("{SCRIPT}\n# another trusted revision\n"),
    )
    .unwrap();
    f.job("verifier", "verifier", 2, LEARN, "aa");
}
