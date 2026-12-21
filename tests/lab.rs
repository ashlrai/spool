use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn run(root: &Path, disabled: bool, limit: u64, duplicate: bool) -> Output {
    let save = |path: &str, body: Value| fs::write(root.join(path), body.to_string()).unwrap();
    let writer = |answer: &str, disabled| {
        let reply = json!({"brief":"proposal","edits":{"answer":answer}});
        json!({"group":"cpu","units":1,"context_bytes":8192,"disabled":disabled,
            "command":["printf","%s",reply.to_string()]})
    };
    save(
        "pool.json",
        json!({
            "version":1,"default":"a",
            "groups":{"cpu":{"slots":1,"billing":"local","limit":limit}},
            "resources":{"first":writer("wrong",false),"second":writer("pass",disabled)},
            "actions":{"a":{"writer":"first"},"b":{"writer":"second"}}
        }),
    );
    for (split, body) in [
        ("train", "broken"),
        ("test", if duplicate { "broken" } else { "different" }),
    ] {
        let name = if duplicate && split == "test" {
            "renamed"
        } else {
            "answer"
        };
        fs::create_dir(root.join(split)).unwrap();
        fs::write(root.join(split).join(name), body).unwrap();
        save(
            &format!("{split}.json"),
            json!({
                "version":1,"goal":"Repair the word","family":"words","root":split,
                "files":[name],"writable":[name],"verify":["grep","-qx","pass",name],
                "budget":1,"timeout_ms":3000
            }),
        );
    }
    save(
        "spec.json",
        json!({"train":["train.json"],"test":["test.json"],"minimum_per_family":1}),
    );
    Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args(["experiment", "spec.json", "--out", "result"])
        .output()
        .unwrap()
}

#[test]
fn incomplete_panels_are_rejected_before_any_dispatch() {
    for (disabled, limit, renamed, reason) in [
        (true, 4, false, "resource disabled"),
        (false, 3, false, "insufficient panel quota"),
        (false, 4, true, "repeated source snapshot"),
    ] {
        let root = tempfile::tempdir().unwrap();
        let out = run(root.path(), disabled, limit, renamed);
        assert!(!out.status.success());
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(reason), "{err}");
        assert!(!root.path().join(".spool/capacity.json").exists());
    }
}

#[test]
fn paired_report_accounts_for_training_and_confirmation() {
    let root = tempfile::tempdir().unwrap();
    let out = run(root.path(), false, 4, false);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["training_units"], 2);
    assert_eq!(report["coverage"]["training_runs"], 2);
    assert_eq!(report["coverage"]["completed_pairs"], 1);
    assert_eq!(report["peak_requested_parallelism"], 1);
    assert!(report["elapsed_ms"].is_u64());
    assert_eq!(report["wins"], 1);
    assert_eq!(report["losses"], 0);
    assert_eq!(report["by_family"]["words"]["challenger"]["verified"], 1);
    assert_eq!(report["promoted"], true);
}

#[test]
fn a_winning_policy_becomes_the_next_control_and_ties_do_not_replace_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(run(root, false, 20, false).status.success());
    let save = |name: &str, v: Value| fs::write(root.join(name), v.to_string()).unwrap();
    for name in ["second-train", "second-test", "work"] {
        fs::create_dir(root.join(name)).unwrap();
        fs::write(root.join(name).join("answer"), name).unwrap();
        let mut mission: Value =
            serde_json::from_slice(&fs::read(root.join("train.json")).unwrap()).unwrap();
        mission["root"] = json!(name);
        save(&format!("{name}.json"), mission);
    }
    save(
        "second.json",
        json!({"train":["second-train.json"],"test":["second-test.json"],"minimum_per_family":1}),
    );
    save(
        "cycle.json",
        json!({"version":1,"rounds":["spec.json","second.json"],"work":["work.json"]}),
    );
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args(["cycle", "cycle.json", "--out", "rounds"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["history"][0]["promoted"], true);
    assert_eq!(report["history"][1]["promoted"], false);
    assert_eq!(
        report["history"][0]["active_sha256"],
        report["work"][0]["policy_sha256"]
    );
    assert_eq!(report["work"][0]["action"], "b");
    assert_eq!(report["work"][0]["status"], "verified");
}

#[test]
fn a_cycle_does_not_claim_credit_for_work_that_already_passed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(run(root, false, 12, false).status.success());
    fs::write(root.join("answer"), "pass").unwrap();
    let mut work: Value =
        serde_json::from_slice(&fs::read(root.join("train.json")).unwrap()).unwrap();
    work["root"] = json!(".");
    fs::write(root.join("work.json"), work.to_string()).unwrap();
    let cycle = json!({"version":1,"rounds":["spec.json"],"work":["work.json"]});
    fs::write(root.join("cycle.json"), cycle.to_string()).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args(["cycle", "cycle.json", "--out", "trial"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["status"], "already_passing");
    assert_eq!(report["work"][0]["units"], 0);
}
