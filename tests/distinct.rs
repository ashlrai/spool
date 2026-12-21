//! Exercise duplicate JSON members through the CLI. Construct the ambiguous
//! text last, so the test's own JSON parser cannot discard the first value.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn cli(root: &Path, args: &[&str], code: i32) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(code), "{args:?} {out:?}");
    assert!(!String::from_utf8_lossy(&out.stderr).contains("PRIVATE_"));
    assert!(!String::from_utf8_lossy(&out.stdout).contains("PRIVATE_"));
    serde_json::from_slice(if code == 2 { &out.stderr } else { &out.stdout }).unwrap()
}

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let pool = json!({
        "version":1,"default":"x",
        "windows":{"x":{"kind":"observed","limit":10,"max_age_seconds":60}},
        "collectors":{"x":{"windows":["x"],"command":["unused"]}},
        "groups":{"x":{"slots":1,"limit":10,"billing":"local"}},
        "resources":{"x":{"command":["cat",root.join("reply.json")],
                          "group":"x","units":1,"context_bytes":8192}},
        "actions":{"x":{"writer":"x"},"other":{"writer":"x"}}
    });
    let mission = json!({
        "version":1,"root":".","family":"x","goal":"repair","budget":1,"timeout_ms":5000,
        "files":["x"],"writable":["x"],"verify":["grep","-qx","fixed","x"],
        "verify_hints":{"x":"PRIVATE_HINT"}
    });
    fs::write(root.join("x"), "broken").unwrap();
    fs::write(root.join("pool.json"), pool.to_string()).unwrap();
    fs::write(root.join("job.json"), mission.to_string()).unwrap();
    let policy = json!({"version":1,"pool_sha256":cli(root,&["usage"],0)["pool_sha256"],
        "routes":{"x":"other"}});
    fs::write(root.join("policy.json"), policy.to_string()).unwrap();
    dir
}

fn rewrite(text: &str, field: &str, escaped: bool, first: Option<&Value>) -> String {
    let prefix = format!(r#""{field}":{{"#);
    let key = if escaped { r"\u0078" } else { "x" };
    let earlier = first.map_or(String::new(), |v| format!(r#""x":{v},"#));
    let start = text.find(&prefix).unwrap() + prefix.len();
    let (head, body) = text.split_at(start);
    // The map may contain unrelated keys before x.
    let tail = body.replacen(r#""x":"#, &format!(r#"{earlier}"{key}":"#), 1);
    format!("{head}{tail}")
}

fn reject(file: &str, field: &str, first: Value) {
    let dir = project();
    let root = dir.path();
    let path = root.join(file);
    let original = fs::read_to_string(&path).unwrap();
    let args = ["plan", "job.json", "--policy", "policy.json"];
    let clean = cli(root, &args, 0);
    assert_eq!(clean["action"], "other");
    let inspect = ["queue", "inspect", "job.json"];
    let identity = cli(root, &inspect, 0);
    for escaped in [false, true] {
        fs::write(&path, rewrite(&original, field, escaped, None)).unwrap();
        assert_eq!(cli(root, &args, 0), clean);
        assert_eq!(cli(root, &inspect, 0), identity);
        fs::write(&path, rewrite(&original, field, escaped, Some(&first))).unwrap();
        let error = cli(root, &args, 2);
        assert!(
            error["error"].as_str().unwrap().contains("duplicate key"),
            "{error}"
        );
    }
    assert!(!root.join(".spool/capacity.json").exists());
}

#[test]
fn distinct_windows() {
    reject(
        "pool.json",
        "windows",
        json!({"kind":"observed","limit":1,"max_age_seconds":60}),
    );
}

#[test]
fn distinct_collectors() {
    reject(
        "pool.json",
        "collectors",
        json!({"windows":["x"],"command":["PRIVATE_OTHER"]}),
    );
}

#[test]
fn distinct_groups() {
    reject(
        "pool.json",
        "groups",
        json!({"slots":1,"limit":1,"billing":"subscription"}),
    );
}

#[test]
fn distinct_resources() {
    reject(
        "pool.json",
        "resources",
        json!({"group":"x","units":1,"context_bytes":8192,
        "command":["PRIVATE_OTHER"],"disabled":true}),
    );
}

#[test]
fn distinct_actions_even_when_both_values_are_identical() {
    reject("pool.json", "actions", json!({"writer":"x"}));
}

#[test]
fn distinct_policy_routes() {
    reject("policy.json", "routes", json!("x"));
}

#[test]
fn distinct_mission_hints() {
    reject("job.json", "verify_hints", json!("PRIVATE_OLD"));
}

#[test]
fn ambiguous_edits_hold_the_dispatch_even_if_the_last_edit_would_verify() {
    let reply = r#"{"brief":"PRIVATE_REPLY","edits":{"x":"fixed"}}"#;
    for escaped in [false, true] {
        let dir = project();
        let root = dir.path();
        let reply_path = root.join("reply.json");
        fs::write(&reply_path, rewrite(reply, "edits", escaped, None)).unwrap();
        let good = cli(root, &["run", "job.json", "--id", "good"], 0);
        assert_eq!(good["status"], "verified");
        fs::write(
            &reply_path,
            rewrite(reply, "edits", escaped, Some(&json!("PRIVATE_WRONG"))),
        )
        .unwrap();
        cli(root, &["run", "job.json", "--id", "bad"], 2);
        let held = cli(root, &["status", "bad"], 1);
        assert_eq!(held["status"], "uncertain");
        assert_eq!(held["pending"], true);
        cli(root, &["resume", "job.json", "--id", "bad"], 2);
        let usage = cli(root, &["usage"], 0);
        assert_eq!(usage["spent"], json!({"x":2}));
        assert_eq!(usage["pending"]["bad"]["total_units"], 1);
        assert!(!root.join(".spool/runs/bad/candidate").exists());
        assert_eq!(fs::read_to_string(root.join("x")).unwrap(), "broken");
    }
}
