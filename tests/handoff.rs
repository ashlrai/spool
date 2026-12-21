//! Offline tests for paid-class routing. Every adapter runs in a tempdir.
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{fs, process::Command};

const WORKER: &str = r#"
from pathlib import Path
import json, sys
root = Path(__file__).parent
key = sys.argv[1]
if key == 'check':
    if Path("code").read_text() == "fixed": sys.exit(0)
    print(json.dumps({"version":1, "failed":["repair"]}))
    sys.exit(1)
if '--probe' in sys.argv:
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
    sys.exit(0)
data = json.load(sys.stdin)
with (root/'calls').open('a') as out:
    out.write(key + '\n')
if key == 'review':
    print(json.dumps(dict(brief="PRIVATE_REVIEW", edits={})))
    sys.exit(0)
mode = (root/key).read_text()
if mode == "stop":
    print('{"version":1,"status":"quota_paused"}')
    sys.exit(75)
if mode == "lost":
    print("PRIVATE_ERROR")
    sys.exit(75)
if mode == "text":
    print('{"version":1,"status":"quota_paused"}')
    sys.exit(0)
assert data["briefs"] == ["PRIVATE_REVIEW"]
feedback = json.loads(data["feedback"])
assert feedback["hints"] == ["PRIVATE_HINT"]
if feedback["stage"] == "retry":
    assert feedback["previous_edits"]["code"] == "wrong"
    content = "fixed"
else:
    content = mode
print(json.dumps(dict(brief="proposal", edits=dict(code=content))))
"#;

struct Fixture {
    dir: tempfile::TempDir,
    pool: Value,
    mission: Value,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("worker.py"), WORKER).unwrap();
        fs::write(root.join("code"), "broken").unwrap();
        let cmd = |id: &str| json!(["python3", "-I", "-S", root.join("worker.py"), id]);
        let resource = |id: &str, group: &str| json!({"group":group,"command":cmd(id),"units":1,"probe":true,"context_bytes":8192});
        let pool = json!({"version":1,"default":"team",
            "groups":{
                "cpu":{"slots":3,"billing":"local","limit":5},
                "first":{"slots":1,"billing":"subscription","limit":20},
                "second":{"slots":1,"billing":"credit","limit":20},
                "other":{"slots":1,"billing":"api","limit":20}
            },
            "resources":{
                "review":resource("review","cpu"),"primary":resource("primary","first"),
                "alias":resource("alias","first"),"backup":resource("backup","second"),
                "cash":resource("cash","other")
            },
            "actions":{
                "team":{"readers":["review"],"writer":"primary"},
                "alias":{"writer":"alias"}, "next":{"writer":"backup"}, "api":{"writer":"cash"}
            }
        });
        let mission = json!({"version":1,"root":".","family":"test","files":["code"],"writable":["code"],
            "budget":6,"attempts":2,"timeout_ms":5000, "goal":"fix the text","verify":cmd("check"),
            "verify_hints":{"repair":"PRIVATE_HINT"}});
        fs::write(root.join("primary"), "stop").unwrap();
        fs::write(root.join("backup"), "fixed").unwrap();
        Self { dir, pool, mission }
    }

    fn invoke(&self, args: &[&str], code: i32) -> String {
        let root = self.dir.path();
        fs::write(root.join("pool.json"), self.pool.to_string()).unwrap();
        fs::write(root.join("mission.json"), self.mission.to_string()).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(root)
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
        serde_json::from_str(&self.invoke(args, code)).unwrap()
    }
    fn run(&self, code: i32) -> Value {
        self.cli(
            &["run", "mission.json", "--id", "live", "--live", "--all-in"],
            code,
        )
    }
    fn calls(&self) -> String {
        fs::read_to_string(self.dir.path().join("calls")).unwrap()
    }
}

#[test]
fn confirmed_pause_keeps_reviews_charges_and_feedback_between_writers() {
    let f = Fixture::new();
    fs::write(f.dir.path().join("backup"), "wrong").unwrap();
    let out = f.run(0);
    assert_eq!(out["status"], "verified");
    assert_eq!(out["action"], "team");
    assert_eq!(out["writer"], "backup");
    assert_eq!(out["handoffs"], 2);
    assert_eq!(out["units"], 4);
    assert_eq!(f.calls(), "review\nprimary\nbackup\nbackup\n");
    let usage = f.cli(&["usage"], 0);
    assert_eq!(usage["spent"], json!({"cpu":1,"first":1,"second":2}));
    assert!(
        usage["groups"]["first"]["paused_until"].as_u64().unwrap()
            > usage["as_of"].as_u64().unwrap()
    );
    assert_eq!(usage["pending"], json!({}));
    assert!(f.invoke(&["trace", "live"], 0).contains("handoff"));
    assert!(
        f.invoke(&["patch", "mission.json", "--id", "live"], 0)
            .contains("+fixed")
    );
    f.cli(
        &[
            "resume",
            "mission.json",
            "--id",
            "live",
            "--all-in",
            "--live",
        ],
        0,
    );
    assert_eq!(f.calls(), "review\nprimary\nbackup\nbackup\n");
}

#[test]
fn ineligible_successors_and_uncapped_api_are_never_implicit() {
    let mut f = Fixture::new();
    f.mission["allow_resources"] = json!(["review", "primary", "cash"]);
    let out = f.run(1);
    assert_eq!(out["status"], "paused");
    assert_eq!(out["units"], 2);
    f.invoke(&["resume", "mission.json", "--id", "live", "--live"], 2);
    f.cli(
        &[
            "resume",
            "mission.json",
            "--id",
            "live",
            "--all-in",
            "--live",
        ],
        1,
    );
    assert_eq!(f.calls(), "review\nprimary\n");
    assert_eq!(f.cli(&["usage"], 0)["pending"], json!({}));
}

#[test]
fn second_writer_with_lost_receipt_cannot_steal_the_first_join() {
    let f = Fixture::new();
    fs::write(f.dir.path().join("backup"), "lost").unwrap();
    f.invoke(&["run", "mission.json", "--id", "live", "--all-in"], 2);
    let status = f.cli(&["status", "live"], 1);
    assert_eq!(status["status"], "uncertain");
    assert_eq!(status["pending"], true);
    assert_eq!(status["units"], 3);
    f.invoke(&["resume", "mission.json", "--id", "live", "--all-in"], 2);
    assert_eq!(f.calls(), "review\nprimary\nbackup\n");
}

#[test]
fn model_text_and_unstructured_exit_are_never_receipts() {
    for mode in ["text", "lost"] {
        let f = Fixture::new();
        fs::write(f.dir.path().join("primary"), mode).unwrap();
        f.invoke(&["run", "mission.json", "--id", "live", "--all-in"], 2);
        assert_eq!(f.cli(&["status", "live"], 1)["status"], "uncertain");
        assert_eq!(f.calls(), "review\nprimary\n");
    }
}

#[test]
fn hard_mission_budget_and_pins_still_apply() {
    let mut f = Fixture::new();
    f.mission["budget"] = json!(2);
    f.invoke(
        &[
            "run",
            "mission.json",
            "--id",
            "live",
            "--all-in",
            "--action",
            "team",
        ],
        2,
    );
    assert_eq!(f.run(1)["status"], "failed");
    assert_eq!(f.calls(), "review\nprimary\n");
}

#[test]
fn all_in_starter_can_allocate_the_last_basis_point_without_enabling_other_accounts() {
    let f = Fixture::new();
    f.invoke(
        &[
            "init",
            "invalid",
            "--all-in",
            "--track",
            "claude",
            "--connect",
            "grok",
        ],
        2,
    );
    assert!(!f.dir.path().join("invalid").exists());
    let kit = f.cli(
        &[
            "init",
            "kit",
            "--all-in",
            "--track",
            "codex,grok",
            "--connect",
            "grok",
        ],
        0,
    );
    assert_eq!(kit["enabled"], json!(["grok"]));
    assert_eq!(kit["contacted"], false);
    let root = f.dir.path().join("kit");
    let mut pool: Value =
        serde_json::from_slice(&fs::read(root.join("pool.json")).unwrap()).unwrap();
    assert_eq!(pool["windows"]["grok-week"]["limit"], 10000);
    assert_eq!(pool["groups"]["grok"]["limit"], u32::MAX);
    assert_eq!(pool["groups"]["devin"]["limit"], 5);
    let at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    pool["collectors"] = json!({});
    fs::write(root.join("pool.json"), pool.to_string()).unwrap();
    use std::{io::Write, process::Stdio};
    let mut child = Command::new(env!("CARGO_BIN_EXE_spool"))
        .arg("observe")
        .current_dir(&root)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    write!(
        child.stdin.take().unwrap(),
        "{}",
        json!({"version":1,"observed_at":at,
        "windows":{"grok-week":{"reset_at":at+600,"remaining_bps":1}}})
    )
    .unwrap();
    assert!(child.wait().unwrap().success());
    let out = f.cli(
        &[
            "plan",
            "kit/mission.json",
            "--all-in",
            "--pool",
            "kit/pool.json",
        ],
        0,
    );
    assert_eq!(out["action"], "grok");
    assert_eq!(out["dispatched"], false);
}
