//! Only a trusted, stopped, opt-in writer can attest that no prompt was sent.
#[path = "support/worker.rs"]
mod worker;

use serde_json::{Value, json};
use std::{fs, process::Command};

const DECLINED: &str = r#"{"version":1,"status":"dispatch_declined"}"#;
const ADAPTER: &str = r#"
import json, sys
from pathlib import Path
home = Path(__file__).parent
name = sys.argv[1]
if name == 'verify':
    sys.exit(0 if Path('code').read_text() == 'fixed' else 1)
if '--probe' in sys.argv:
    print(json.dumps(dict(version=1,state='available',evidence='worker_ready')))
    sys.exit(0)
request = json.load(sys.stdin)
with (home/'attempts').open('a') as log:
    print(name, file=log)
if name == 'review':
    print(json.dumps(dict(brief='PRIVATE_REVIEW',edits={})))
elif name == 'backup':
    assert request['briefs'] == ['PRIVATE_REVIEW']
    print(json.dumps(dict(brief='updated',edits={'code':'fixed'})))
else:
    status, body = json.loads((home/'receipt').read_text())
    print(body)
    sys.exit(status)
"#;

struct Fixture {
    dir: tempfile::TempDir,
    pool: Value,
}

impl Fixture {
    fn new(status: i32, body: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let cmd = |id: &str| worker::command(&home.join("double.py"), &[id]);
        fs::write(home.join("double.py"), ADAPTER).unwrap();
        fs::write(home.join("receipt"), json!([status, body]).to_string()).unwrap();
        fs::write(home.join("code"), "broken").unwrap();
        fs::write(
            home.join("mission.json"),
            json!({
                "version":1,"root":".","family":"test","goal":"Repair code",
                "files":["code"],"writable":["code"],"budget":3,"attempts":1,
                "timeout_ms":10000,"verify":cmd("verify")
            })
            .to_string(),
        )
        .unwrap();
        let mut devin = cmd("devin");
        devin.as_array_mut().unwrap().extend(
            [
                "--allow-remote",
                "--devin-included",
                "--decline-events",
                "--model",
                "swe-2-1-high",
            ]
            .map(Value::from),
        );
        let pool = json!({
            "version":1,"default":"primary",
            "groups":{"first":{"slots":1,"billing":"subscription","limit":4},"local":{"slots":2,"billing":"local","limit":5}},
            "resources":{
                "review":{"group":"local","units":1,"probe":true,"context_bytes":8192,"command":cmd("review")},
                "devin":{"group":"first","units":1,"probe":true,"context_bytes":8192,"command":devin},
                "backup":{"group":"local","units":1,"probe":true,"context_bytes":8192,"command":cmd("backup")}
            },
            "actions":{
                "primary":{"readers":["review"],"writer":"devin"},
                "successor":{"readers":["review"],"writer":"backup"}
            }
        });
        Self { dir, pool }
    }

    fn invoke(&self, args: &[&str], exit: i32) -> Value {
        let home = self.dir.path();
        fs::write(home.join("pool.json"), self.pool.to_string()).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .args(args)
            .current_dir(home)
            .output()
            .unwrap();
        let stdout = String::from_utf8(out.stdout).unwrap();
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert!(!stdout.contains("PRIVATE") && !stderr.contains("PRIVATE"));
        assert_eq!(out.status.code(), Some(exit), "{args:?} {stdout} {stderr}");
        if exit == 2 {
            assert!(stdout.is_empty());
            return Value::Null;
        }
        serde_json::from_str(&stdout).unwrap()
    }

    fn run(&self, command: &str, exit: i32) -> Value {
        self.invoke(
            &[
                command,
                "mission.json",
                "--all-in",
                "--live",
                "--id",
                "repair",
            ],
            exit,
        )
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.dir.path().join("attempts"))
            .unwrap()
            .replace("\r\n", "\n")
    }

    /// The call ended without a usable answer. It does not count as declined.
    fn stopped(&self, exit: i32, expected: &str) {
        self.run("run", exit);
        assert_eq!(self.calls(), expected);
        let record = fs::read_to_string(self.dir.path().join(".spool/runs/repair/record.json"));
        let record: Value = serde_json::from_str(&record.unwrap()).unwrap();
        let events = record["events"].as_array().unwrap();
        let has = |kind: &str| events.iter().any(|e| e["event"] == kind);
        assert!(has("worker_stopped") || has("proposal_rejected"));
        assert!(!has("dispatch_declined"));
    }
}

#[test]
fn declined_writer_reuses_review_with_no_pause_or_replay() {
    let f = Fixture::new(67, DECLINED);
    let report = f.run("run", 0);
    assert_eq!(report["status"], "verified");
    assert_eq!(report["handoffs"], 1);
    assert_eq!(report["writer"], "backup");
    assert_eq!(report["units"], 3);
    let usage = f.invoke(&["usage"], 0);
    assert_eq!(usage["pending"], json!({}));
    assert!(usage["groups"]["first"]["paused_until"].is_null());
    assert_eq!(usage["groups"]["first"]["used"], 1);
    let analytics = f.invoke(&["analytics"], 0);
    assert_eq!(analytics["workload"]["rejected"], 1);
    assert_eq!(analytics["workload"]["uncertain"], 0);
    assert_eq!(analytics["workload"]["quota_pauses"], 0);
    assert_eq!(f.run("resume", 0)["units"], 3);
    assert_eq!(f.calls(), "review\ndevin\nbackup\n");
}

#[test]
fn code_text_and_invalid_receipts_are_no_decline() {
    for (code, body) in [
        (0, DECLINED),
        (66, DECLINED),
        (75, DECLINED),
        (67, ""),
        (67, r#"{"version":2,"status":"dispatch_declined"}"#),
        (
            67,
            r#"{"version":1,"status":"dispatch_declined","private":"PRIVATE"}"#,
        ),
        (
            67,
            r#"{"version":1,"status":"dispatch_declined","status":"dispatch_declined"}"#,
        ),
        (67, r#"[1,"dispatch_declined"]"#),
        (67, r#"{"version":1,"status":"proposal_rejected"}"#),
        (67, &format!("{DECLINED}{}", " ".repeat(257))),
    ] {
        Fixture::new(code, body).stopped(0, "review\ndevin\nbackup\n");
    }
}

#[test]
fn a_reader_or_unenrolled_command_cannot_use_a_decline_receipt() {
    for omit in ["--decline-events", "--devin-included", "--allow-remote"] {
        let mut f = Fixture::new(67, DECLINED);
        f.pool["resources"]["devin"]["command"]
            .as_array_mut()
            .unwrap()
            .retain(|v| v != omit);
        f.stopped(0, "review\ndevin\nbackup\n");
    }
    let mut f = Fixture::new(67, DECLINED);
    f.pool["resources"]["devin"]["command"][4] = json!("unrelated");
    f.stopped(0, "review\nunrelated\nbackup\n");
    let mut f = Fixture::new(67, DECLINED);
    f.pool["groups"]["first"]["billing"] = json!("credit");
    f.stopped(0, "review\ndevin\nbackup\n");
    let mut f = Fixture::new(67, DECLINED);
    f.pool["actions"] = json!({"primary":{"readers":["devin"],"writer":"backup"}});
    f.stopped(1, "devin\n");
}

#[test]
fn a_decline_never_expands_the_operator_scope_or_budget() {
    let pinned = Fixture::new(67, DECLINED);
    let outcome = pinned.invoke(
        &[
            "run",
            "mission.json",
            "--action",
            "primary",
            "--allow",
            "subscription",
            "--live",
            "--id",
            "repair",
        ],
        1,
    );
    assert_eq!(outcome["status"], "failed");
    assert_eq!(pinned.calls(), "review\ndevin\n");
    let limited = Fixture::new(67, DECLINED);
    let path = limited.dir.path().join("mission.json");
    let mut mission: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    mission["budget"] = json!(2);
    fs::write(path, mission.to_string()).unwrap();
    assert_eq!(limited.run("run", 1)["status"], "failed");
    assert_eq!(limited.calls(), "review\ndevin\n");
}
