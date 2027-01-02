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
fn a_task_that_already_passes_is_rejected_before_training_is_charged() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(run(root, false, 20, false).status.success());
    let ledger = root.join(".spool/capacity.json");
    let before = fs::read(&ledger).unwrap();
    fs::write(root.join("test/answer"), "pass").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args(["experiment", "spec.json", "--out", "again"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("already passes"), "{err}");
    assert_eq!(fs::read(&ledger).unwrap(), before);
    assert!(!root.join("again").exists());
}

#[test]
fn a_used_output_directory_is_refused_before_any_check_runs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(run(root, false, 20, false).status.success());
    let ledger = root.join(".spool/capacity.json");
    let before = fs::read(&ledger).unwrap();
    let log = root.join("checks");
    let script = format!("echo x >> '{}'; grep -qx pass answer", log.display());
    for name in ["train.json", "test.json"] {
        let mut mission: Value =
            serde_json::from_slice(&fs::read(root.join(name)).unwrap()).unwrap();
        mission["verify"] = json!(["sh", "-c", script]);
        fs::write(root.join(name), mission.to_string()).unwrap();
    }
    let cycle = json!({"version":1,"rounds":["spec.json"],"work":["train.json"]});
    fs::write(root.join("cycle.json"), cycle.to_string()).unwrap();
    for (command, spec) in [("experiment", "spec.json"), ("cycle", "cycle.json")] {
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(root)
            .args([command, spec, "--out", "result"])
            .output()
            .unwrap();
        assert!(!out.status.success());
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("result is already there"), "{err}");
        assert!(!log.exists(), "{command} ran a check first");
        assert_eq!(fs::read(&ledger).unwrap(), before);
    }
}

#[test]
fn an_experiment_refused_for_quota_runs_no_checks() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // Too little quota, so this only writes the files.
    assert!(!run(root, false, 3, false).status.success());
    let log = root.join("checks");
    let script = format!("echo x >> '{}'; grep -qx pass answer", log.display());
    for name in ["train.json", "test.json"] {
        let mut mission: Value =
            serde_json::from_slice(&fs::read(root.join(name)).unwrap()).unwrap();
        mission["verify"] = json!(["sh", "-c", script]);
        fs::write(root.join(name), mission.to_string()).unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args(["experiment", "spec.json", "--out", "result"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("insufficient panel quota"), "{err}");
    let checks = fs::read_to_string(&log).unwrap_or_default();
    assert_eq!(checks.lines().count(), 0);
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
fn an_unchanged_route_is_confirmed_with_one_run_instead_of_two() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // Too little quota, so this only writes the files.
    assert!(!run(root, false, 3, false).status.success());
    let mut pool: Value =
        serde_json::from_slice(&fs::read(root.join("pool.json")).unwrap()).unwrap();
    pool["default"] = json!("b");
    pool["groups"]["cpu"]["limit"] = json!(4);
    fs::write(root.join("pool.json"), pool.to_string()).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args(["experiment", "spec.json", "--out", "result"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let pair = &report["pairs"][0];
    assert_eq!(pair["control"], pair["challenger"]);
    assert_eq!(pair["control"]["status"], "verified");
    assert_eq!(report["ties"], 1);
    assert_eq!(report["promoted"], false);
    let ledger: Value =
        serde_json::from_slice(&fs::read(root.join(".spool/capacity.json")).unwrap()).unwrap();
    assert_eq!(ledger["spent"], json!({"cpu":3}));
}

#[test]
fn challenger_quota_skips_the_control_action_that_confirmation_reuses() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // Too little quota, so this only writes the files.
    assert!(!run(root, false, 3, false).status.success());
    let mut pool: Value =
        serde_json::from_slice(&fs::read(root.join("pool.json")).unwrap()).unwrap();
    pool["resources"]["first"]["units"] = json!(3);
    pool["groups"]["cpu"]["limit"] = json!(8);
    fs::write(root.join("pool.json"), pool.to_string()).unwrap();
    for name in ["train.json", "test.json"] {
        let mut mission: Value =
            serde_json::from_slice(&fs::read(root.join(name)).unwrap()).unwrap();
        mission["budget"] = json!(3);
        mission["attempts"] = json!(1);
        fs::write(root.join(name), mission.to_string()).unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args(["experiment", "spec.json", "--out", "result"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let ledger: Value =
        serde_json::from_slice(&fs::read(root.join(".spool/capacity.json")).unwrap()).unwrap();
    assert_eq!(ledger["spent"], json!({"cpu":8}));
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
fn a_cycle_checks_each_source_no_more_often_than_its_experiment_does() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(run(root, false, 20, false).status.success());
    let save = |name: &str, v: Value| fs::write(root.join(name), v.to_string()).unwrap();
    let load = |name: &str| -> Value {
        serde_json::from_slice(&fs::read(root.join(name)).unwrap()).unwrap()
    };
    // Only the round's tasks log their checks, so follow-up work is not counted.
    fs::create_dir(root.join("work")).unwrap();
    fs::write(root.join("work/answer"), "work").unwrap();
    let mut work = load("train.json");
    work["root"] = json!("work");
    save("work.json", work);
    let log = root.join("checks");
    let script = format!("echo x >> '{}'; grep -qx pass answer", log.display());
    for name in ["train.json", "test.json"] {
        let mut mission = load(name);
        mission["verify"] = json!(["sh", "-c", script]);
        save(name, mission);
    }
    save(
        "cycle.json",
        json!({"version":1,"rounds":["spec.json"],"work":["work.json"]}),
    );
    let checks = |args: &[&str]| {
        fs::write(&log, "").unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        fs::read_to_string(&log).unwrap().lines().count()
    };
    let alone = checks(&["experiment", "spec.json", "--out", "alone"]);
    assert!(alone > 0);
    assert_eq!(checks(&["cycle", "cycle.json", "--out", "rounds"]), alone);
}

#[test]
fn a_cycle_with_too_few_samples_in_a_later_round_is_rejected_before_spending() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(run(root, false, 20, false).status.success());
    let ledger = root.join(".spool/capacity.json");
    let before = fs::read(&ledger).unwrap();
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
        json!({"train":["second-train.json"],"test":["second-test.json"],"minimum_per_family":2}),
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
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("insufficient samples for words"), "{err}");
    assert_eq!(fs::read(&ledger).unwrap(), before);
    assert!(!root.join("rounds").exists());
}

#[test]
fn a_cycle_with_a_passing_task_in_a_later_round_is_rejected_before_spending() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(run(root, false, 20, false).status.success());
    let ledger = root.join(".spool/capacity.json");
    let before = fs::read(&ledger).unwrap();
    let save = |name: &str, v: Value| fs::write(root.join(name), v.to_string()).unwrap();
    for (name, body) in [
        ("second-train", "second"),
        ("second-test", "pass"),
        ("work", "work"),
    ] {
        fs::create_dir(root.join(name)).unwrap();
        fs::write(root.join(name).join("answer"), body).unwrap();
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
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("already passes"), "{err}");
    assert_eq!(fs::read(&ledger).unwrap(), before);
    assert!(!root.join("rounds").exists());
}

#[test]
fn a_cycle_with_an_incomplete_panel_in_a_later_round_is_rejected_before_spending() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(run(root, false, 20, false).status.success());
    let ledger = root.join(".spool/capacity.json");
    let before = fs::read(&ledger).unwrap();
    let save = |name: &str, v: Value| fs::write(root.join(name), v.to_string()).unwrap();
    // Only the first worker can hold the large source in the second round.
    let mut pool: Value =
        serde_json::from_slice(&fs::read(root.join("pool.json")).unwrap()).unwrap();
    pool["resources"]["first"]["context_bytes"] = json!(32768);
    save("pool.json", pool);
    for (name, body) in [
        ("second-train", "x".repeat(9000)),
        ("second-test", "second".to_string()),
        ("work", "work".to_string()),
    ] {
        fs::create_dir(root.join(name)).unwrap();
        fs::write(root.join(name).join("answer"), body).unwrap();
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
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("incomplete panel"), "{err}");
    assert_eq!(fs::read(&ledger).unwrap(), before);
    assert!(!root.join("rounds").exists());
}

#[test]
fn a_cycle_with_work_no_action_can_take_is_rejected_before_spending() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(run(root, false, 20, false).status.success());
    let ledger = root.join(".spool/capacity.json");
    let before = fs::read(&ledger).unwrap();
    // Neither worker can hold this source.
    fs::create_dir(root.join("work")).unwrap();
    fs::write(root.join("work/answer"), "x".repeat(9000)).unwrap();
    let mut work: Value =
        serde_json::from_slice(&fs::read(root.join("train.json")).unwrap()).unwrap();
    work["root"] = json!("work");
    fs::write(root.join("work.json"), work.to_string()).unwrap();
    let cycle = json!({"version":1,"rounds":["spec.json"],"work":["work.json"]});
    fs::write(root.join("cycle.json"), cycle.to_string()).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args(["cycle", "cycle.json", "--out", "rounds"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("no action can take work"), "{err}");
    assert_eq!(fs::read(&ledger).unwrap(), before);
    assert!(!root.join("rounds").exists());
}

#[test]
fn a_cycle_refused_for_quota_does_not_leave_its_output_directory_behind() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(run(root, false, 7, false).status.success());
    let ledger = root.join(".spool/capacity.json");
    let before = fs::read(&ledger).unwrap();
    fs::create_dir(root.join("work")).unwrap();
    fs::write(root.join("work/answer"), "work").unwrap();
    let mut work: Value =
        serde_json::from_slice(&fs::read(root.join("train.json")).unwrap()).unwrap();
    work["root"] = json!("work");
    fs::write(root.join("work.json"), work.to_string()).unwrap();
    let cycle = json!({"version":1,"rounds":["spec.json"],"work":["work.json"]});
    fs::write(root.join("cycle.json"), cycle.to_string()).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args(["cycle", "cycle.json", "--out", "rounds"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("insufficient panel quota"), "{err}");
    assert_eq!(fs::read(&ledger).unwrap(), before);
    assert!(!root.join("rounds").exists());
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

/// Three jobs for practice, two for the comparison and two for the winner. The agents
/// find each word but for a call whose number is in `stop`: there the plan is used up.
struct Panel(tempfile::TempDir);

impl Panel {
    fn new(limit: u64) -> Self {
        let panel = Self(tempfile::tempdir().unwrap());
        let worker = r#"
import json, sys, time
from pathlib import Path
root = Path(__file__).parent
goal = json.load(sys.stdin)["goal"]
with (root / "calls").open("a") as log:
    print(sys.argv[1], goal, file=log)
calls = len((root / "calls").read_text().splitlines())
if (root / "stop").exists() and calls == int((root / "stop").read_text()):
    print(json.dumps(dict(version=1, status="quota_paused", resets_at=int(time.time()) + 2), separators=(",", ":")))
    sys.exit(75)
print(json.dumps(dict(brief="done", edits=dict(answer="pass"))))
"#;
        fs::write(panel.path("worker.py"), worker).unwrap();
        let resource = |name: &str| {
            json!({"group":"cpu","units":1,"context_bytes":8192,
                "command":["python3","-I","-S",panel.path("worker.py"),name]})
        };
        panel.save(
            "pool.json",
            json!({"version":1,"default":"a",
                "groups":{"cpu":{"slots":1,"billing":"local","limit":limit}},
                "resources":{"first":resource("first"),"second":resource("second")},
                "actions":{"a":{"writer":"first"},"b":{"writer":"second"}}}),
        );
        for name in [
            "train0", "train1", "train2", "test0", "test1", "work0", "work1",
        ] {
            fs::create_dir(panel.path(name)).unwrap();
            fs::write(panel.path(name).join("answer"), name).unwrap();
            panel.save(
                &format!("{name}.json"),
                json!({"version":1,"goal":name,"family":"words","root":name,"files":["answer"],
                    "writable":["answer"],"verify":["grep","-qx","pass","answer"],
                    "budget":1,"attempts":1,"timeout_ms":20000}),
            );
        }
        panel.save(
            "spec.json",
            json!({"train":["train0.json","train1.json","train2.json"],
                "test":["test0.json","test1.json"],"minimum_per_family":1}),
        );
        let cycle = |work: &[&str]| json!({"version":1,"rounds":["spec.json"],"work":work});
        panel.save("one.json", cycle(&["work0.json"]));
        panel.save("two.json", cycle(&["work0.json", "work1.json"]));
        panel
    }

    fn path(&self, name: &str) -> std::path::PathBuf {
        self.0.path().join(name)
    }

    fn save(&self, name: &str, body: Value) {
        fs::write(self.path(name), body.to_string()).unwrap();
    }

    fn spool(&self, args: &[&str]) -> (Option<i32>, Value) {
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(self.0.path())
            .args(args)
            .output()
            .unwrap();
        let said = match out.stdout.is_empty() {
            true => &out.stderr,
            false => &out.stdout,
        };
        (out.status.code(), serde_json::from_slice(said).unwrap())
    }

    /// Who was asked, and for what.
    fn calls(&self) -> Vec<String> {
        let calls = fs::read_to_string(self.path("calls")).unwrap();
        calls.lines().map(str::to_owned).collect()
    }

    /// The plan is used up at this call, and has room again after it.
    fn stop_at(&self, call: usize) {
        fs::write(self.path("stop"), call.to_string()).unwrap();
    }

    fn has_room_again(&self) {
        fs::remove_file(self.path("stop")).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(3));
    }
}

/// The plan has room for the whole experiment once, and its last call breaks off.
#[test]
fn an_experiment_that_broke_off_goes_on_and_pays_for_nothing_twice() {
    let panel = Panel::new(10);
    panel.stop_at(8);
    let args = ["experiment", "spec.json", "--out", "trial"];
    let (code, said) = panel.spool(&args);
    assert_eq!(code, Some(2), "{said}");
    let why = said["error"].as_str().unwrap();
    assert!(
        why.contains(" is paused") && why.contains("The same command goes on"),
        "{why}"
    );
    assert!(!panel.path("trial/report.json").exists());

    // Another question is not the same experiment.
    let mut spec: Value =
        serde_json::from_slice(&fs::read(panel.path("spec.json")).unwrap()).unwrap();
    let asked = spec.clone();
    spec["test"].as_array_mut().unwrap().reverse();
    panel.save("spec.json", spec);
    let (code, said) = panel.spool(&args);
    assert_eq!(code, Some(2), "{said}");
    assert!(
        said["error"]
            .as_str()
            .unwrap()
            .contains("began with other jobs"),
        "{said}"
    );
    panel.save("spec.json", asked);

    panel.has_room_again();
    let (code, report) = panel.spool(&args);
    assert_eq!(code, Some(0), "{report}");
    assert_eq!(report["coverage"]["training_runs"], 6);
    assert_eq!(report["coverage"]["completed_pairs"], 2);
    assert_eq!(report["elapsed_ms"], json!(null));
    let calls = panel.calls();
    assert_eq!(calls.len(), 9, "{calls:?}");
    assert_eq!(calls[7], calls[8]);
    let lines = fs::read_to_string(panel.path("trial/train.jsonl")).unwrap();
    assert_eq!(lines.lines().count(), 6);

    // It has ended now.
    let (code, said) = panel.spool(&args);
    assert_eq!(code, Some(2));
    assert!(
        said["error"]
            .as_str()
            .unwrap()
            .contains("trial is already there"),
        "{said}"
    );
}

/// Somebody threw the results away, and wants to know how the agents are now.
#[test]
fn a_new_experiment_in_a_folder_of_the_same_name_asks_again() {
    let panel = Panel::new(100);
    let args = ["experiment", "spec.json", "--out", "trial"];
    for calls in [8, 16] {
        let (code, report) = panel.spool(&args);
        assert_eq!(code, Some(0), "{report}");
        assert_eq!(panel.calls().len(), calls);
        fs::remove_dir_all(panel.path("trial")).unwrap();
    }
}

#[test]
fn each_kind_of_job_goes_to_whoever_wins_there() {
    let panel = Panel::new(100);
    let worker = r#"
import json, sys
goal = json.load(sys.stdin)["goal"]
solves = (goal == "test1") == (sys.argv[1] == "first")
print(json.dumps(dict(brief="done", edits=dict(answer="pass" if solves else "wrong"))))
"#;
    fs::write(panel.path("worker.py"), worker).unwrap();
    for name in ["train1", "test1"] {
        let at = panel.path(&format!("{name}.json"));
        let mut mission: Value = serde_json::from_slice(&fs::read(at).unwrap()).unwrap();
        mission["family"] = json!("docs");
        panel.save(&format!("{name}.json"), mission);
    }
    let (code, report) = panel.spool(&["experiment", "spec.json", "--out", "trial"]);
    assert_eq!(code, Some(0), "{report}");
    // `second` won both in the training. In the test it gained with one and lost with the other.
    assert_eq!((&report["wins"], &report["losses"]), (&json!(1), &json!(1)));
    assert_eq!(report["promoted"], true);
    assert_eq!(report["by_family"]["words"]["promoted"], true);
    assert_eq!(report["by_family"]["docs"]["promoted"], Value::Null);
    let active = fs::read(panel.path("trial/active.json")).unwrap();
    let active: Value = serde_json::from_slice(&active).unwrap();
    assert_eq!(active["routes"], json!({"words":"b"}));
}

#[test]
fn a_cycle_says_that_its_work_waits_and_goes_on_with_it() {
    for (spec, stop, done) in [("one.json", 9, 1), ("two.json", 10, 2)] {
        let panel = Panel::new(30);
        panel.stop_at(stop);
        let args = ["cycle", spec, "--out", "rounds"];
        let (code, said) = panel.spool(&args);
        assert_eq!(
            (code, &said["status"]),
            (Some(1), &json!("paused")),
            "{said}"
        );
        assert_eq!(said["work"].as_array().unwrap().len(), done, "{said}");
        assert!(
            said["next"]
                .as_str()
                .unwrap()
                .contains("The same command goes on")
        );

        panel.has_room_again();
        let (code, said) = panel.spool(&args);
        assert_eq!(
            (code, &said["status"]),
            (Some(0), &json!("verified")),
            "{said}"
        );
        assert_eq!(said["history"].as_array().unwrap().len(), 1);
        assert_eq!(panel.calls().len(), stop + 1, "{:?}", panel.calls());
        let (_, said) = panel.spool(&args);
        assert!(
            said["error"]
                .as_str()
                .unwrap()
                .contains("rounds is already there"),
            "{said}"
        );
    }
}

#[test]
fn a_learned_retry_limit_is_charged_and_used_on_new_work() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let save = |name: &str, v: Value| fs::write(root.join(name), v.to_string()).unwrap();
    let worker = r#"
import json, sys
r = json.load(sys.stdin)
feedback = json.loads(r["feedback"] or "{}")
answer = "pass" if feedback.get("hints") == ["Handle the empty case."] else "rejected"
print(json.dumps({"brief":"try", "edits":{"answer":answer}}))
"#;
    let verifier = r#"
grep -qx pass answer && exit 0
grep -qx rejected answer && echo '{"version":1,"failed":["empty"]}'
exit 1
"#;
    for split in ["train", "test", "work"] {
        fs::create_dir(root.join(split)).unwrap();
        fs::write(root.join(split).join("answer"), split).unwrap();
        save(
            &format!("{split}.json"),
            json!({
                "version":1,"goal":"Repair","family":"words","root":split,
                "files":["answer"],"writable":["answer"],"verify":["sh","-c",verifier],
                "budget":2,"attempts":2,"timeout_ms":5000,
                "verify_hints":{"empty":"Handle the empty case."}
            }),
        );
    }
    save(
        "spec.json",
        json!({"minimum_per_family":1,"train":["train.json"],"test":["test.json"]}),
    );
    save(
        "cycle.json",
        json!({"version":1,"rounds":["spec.json"],"work":["work.json"]}),
    );
    let setup = |limit| {
        save(
            "pool.json",
            json!({
                "version":1,"default":"single",
                "groups":{"cpu":{"slots":1,"limit":limit,"billing":"local"}},
                "resources":{"worker":{"group":"cpu","units":1,"context_bytes":4096,
                    "command":["python3","-I","-S","-c",worker]}},
                "actions":{"single":{"writer":"worker","max_attempts":1},
                    "retry":{"writer":"worker","max_attempts":2}}
            }),
        )
    };
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(root)
            .args(args)
            .output()
            .unwrap()
    };

    // The two arms require at most 3 units in training and 3 in confirmation.
    // An incomplete trial must not start even though the first attempt fits.
    setup(5);
    let refused = run(&["experiment", "spec.json", "--out", "insufficient"]);
    assert_eq!(refused.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("insufficient panel quota"));
    assert!(!root.join(".spool/capacity.json").exists());
    setup(8);
    let out = run(&["cycle", "cycle.json", "--out", "rounds"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["history"][0]["promoted"], true);
    assert_eq!(
        report["history"][0]["active_sha256"],
        report["work"][0]["policy_sha256"]
    );
    assert_eq!(report["work"][0]["action"], "retry");
    assert_eq!(report["work"][0]["units"], 2);
    assert_eq!(report["work"][0]["status"], "verified");
    let ledger: Value =
        serde_json::from_slice(&fs::read(root.join(".spool/capacity.json")).unwrap()).unwrap();
    assert_eq!(
        (&ledger["spent"], &ledger["pending"]),
        (&json!({"cpu":8}), &json!({}))
    );
    let rows = fs::read_to_string(root.join("rounds/round-1/train.jsonl")).unwrap();
    assert!(!rows.contains("Handle the empty case."));
}

#[test]
fn panel_reserves_shared_and_observed_windows_for_every_funded_challenger_attempt() {
    // Worst case for the shared window is 4 training + 2 controls + 6 and 3
    // challenger units. The writer alone needs 2 + 4 + 2 provider units.
    // Repeating a window on a worker and its group must cost just one debit.
    for (shared, bps, short) in [
        (11, 5000, "cpu"),      // even a first-try winner would run out mid-panel
        (14, 5000, "cpu"),      // first tries fit, one funded retry does not
        (15, 4500, "provider"), // seven usable units after rounding down
        (15, 5000, ""),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let save = |name: &str, v: Value| fs::write(root.join(name), v.to_string()).unwrap();
        let worker = r#"
import json, sys
from pathlib import Path
Path(sys.argv[1]).touch()
if sys.argv[-1] == "--probe":
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
else:
    role = json.load(sys.stdin)["role"]
    edits = {} if role == "reader" else {"answer": sys.argv[2]}
    print(json.dumps(dict(brief="reviewed", edits=edits)))
"#;
        let resource = |group: &str, units: u32, answer: &str| {
            json!({
                "group":group,"units":units,"context_bytes":8192,"probe":true,"windows":["cpu"],
                "command":["python3","-I","-S","-c",worker,root.join("contacted"),answer]
            })
        };
        save(
            "pool.json",
            json!({
                "version":1,"default":"solo",
                "windows":{"cpu":{"kind":"rolling","limit":shared,"seconds":18000},
                           "provider":{"kind":"observed","limit":16,"max_age_seconds":300}},
                "groups":{"cpu":{"billing":"local","limit":7,"slots":1,"windows":["cpu"]},
                          "gpu":{"billing":"local","limit":8,"slots":1,"windows":["provider"]}},
                "resources":{"quick":resource("cpu",1,"wrong"),"review":resource("cpu",1,""),
                             "edit":resource("gpu",2,"pass")},
                "actions":{"solo":{"writer":"quick","max_attempts":1},
                           "team":{"readers":["review"],"writer":"edit"}}
            }),
        );
        for (name, budget) in [("train", 3), ("first", 6), ("second", 3)] {
            fs::create_dir(root.join(name)).unwrap();
            fs::write(root.join(name).join("answer"), name).unwrap();
            save(
                &format!("{name}.json"),
                json!({
                    "version":1,"goal":"Repair","family":"words","root":name,
                    "files":["answer"],"writable":["answer"],"verify":["grep","-qx","pass","answer"],
                    "budget":budget,"attempts":2,"timeout_ms":5000
                }),
            );
        }
        save(
            "spec.json",
            json!({"minimum_per_family":1,"train":["train.json"],
                                "test":["first.json","second.json"]}),
        );
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        save(
            "sample.json",
            json!({"version":1,"observed_at":at,
             "windows":{"provider":{"remaining_bps":bps,"reset_at":at+3600}}}),
        );
        let cli = || {
            let mut command = Command::new(env!("CARGO_BIN_EXE_spool"));
            command.current_dir(root);
            command
        };
        let observed = cli()
            .arg("observe")
            .stdin(fs::File::open(root.join("sample.json")).unwrap())
            .output()
            .unwrap();
        assert!(observed.status.success());
        let ledger = root.join(".spool/capacity.json");
        let before = fs::read(&ledger).unwrap();
        let result = cli()
            .args(["experiment", "spec.json", "--out", "result", "--live"])
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&result.stderr);
        if !short.is_empty() {
            assert_eq!(result.status.code(), Some(2), "{error}");
            assert!(
                error.contains(&format!("insufficient panel quota in window {short}")),
                "{error}"
            );
            assert!(!root.join("contacted").exists());
            assert!(!root.join("result").exists());
            assert_eq!(fs::read(&ledger).unwrap(), before);
        } else {
            assert!(result.status.success(), "{error}");
            let report: Value = serde_json::from_slice(&result.stdout).unwrap();
            assert_eq!(report["wins"], 2);
            let usage = cli().arg("usage").output().unwrap();
            let balances: Value = serde_json::from_slice(&usage.stdout).unwrap();
            assert_eq!(balances["spent"], json!({"cpu":6,"gpu":6}));
            assert_eq!(balances["windows"]["cpu"]["remaining"], 3);
            assert_eq!(balances["windows"]["provider"]["remaining"], 2);
        }
    }
}

#[test]
fn task_errors_name_the_mission_file() {
    let disabled = tempfile::tempdir().unwrap();
    let out = run(disabled.path(), true, 4, false);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("incomplete panel for train.json"), "{err}");

    let duplicate = tempfile::tempdir().unwrap();
    let out = run(duplicate.path(), false, 4, true);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("repeated source snapshot across experiment: test.json"),
        "{err}"
    );
}

#[test]
fn mission_paths_cannot_escape_their_specification_directory() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(!run(root, false, 3, false).status.success());
    let mut pool: Value =
        serde_json::from_slice(&fs::read(root.join("pool.json")).unwrap()).unwrap();
    pool["groups"]["cpu"]["limit"] = json!(20);
    fs::write(root.join("pool.json"), pool.to_string()).unwrap();
    fs::create_dir(root.join("nested")).unwrap();
    let spec = json!({
        "train": ["../train.json"],
        "test": ["../test.json"],
        "minimum_per_family": 1
    });
    fs::write(root.join("nested/spec.json"), spec.to_string()).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args(["experiment", "nested/spec.json", "--out", "escape"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("escapes its specification directory"), "{err}");
    assert!(!root.join("escape").exists());
    assert!(!root.join(".spool/capacity.json").exists());
}

#[test]
fn a_cycle_with_invalid_work_runs_no_checks() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // Too little quota, so this only writes the files.
    assert!(!run(root, false, 3, false).status.success());
    let log = root.join("checks");
    let script = format!("echo x >> '{}'; grep -qx pass answer", log.display());
    for name in ["train.json", "test.json"] {
        let mut mission: Value =
            serde_json::from_slice(&fs::read(root.join(name)).unwrap()).unwrap();
        mission["verify"] = json!(["sh", "-c", script]);
        fs::write(root.join(name), mission.to_string()).unwrap();
    }
    fs::create_dir(root.join("work")).unwrap();
    fs::write(root.join("work/answer"), "x".repeat(9000)).unwrap();
    let mut work: Value =
        serde_json::from_slice(&fs::read(root.join("train.json")).unwrap()).unwrap();
    work["root"] = json!("work");
    fs::write(root.join("work.json"), work.to_string()).unwrap();
    let cycle = json!({"version":1,"rounds":["spec.json"],"work":["work.json"]});
    fs::write(root.join("cycle.json"), cycle.to_string()).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args(["cycle", "cycle.json", "--out", "rounds"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("no action can take work work.json"), "{err}");
    assert!(!log.exists());
    assert!(!root.join("rounds").exists());
}

#[test]
fn a_cycle_refused_for_quota_runs_no_checks() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // Too little quota, so this only writes the files.
    assert!(!run(root, false, 3, false).status.success());
    let log = root.join("checks");
    let script = format!("echo x >> '{}'; grep -qx pass answer", log.display());
    let save = |name: &str, v: Value| fs::write(root.join(name), v.to_string()).unwrap();
    let template: Value =
        serde_json::from_slice(&fs::read(root.join("train.json")).unwrap()).unwrap();
    for name in ["train.json", "test.json"] {
        let mut mission: Value =
            serde_json::from_slice(&fs::read(root.join(name)).unwrap()).unwrap();
        mission["verify"] = json!(["sh", "-c", script]);
        save(name, mission);
    }
    let mut rounds = vec!["spec.json".to_string()];
    for i in 1..5 {
        for split in ["train", "test"] {
            let dir_name = format!("r{i}-{split}");
            fs::create_dir(root.join(&dir_name)).unwrap();
            fs::write(root.join(&dir_name).join("answer"), &dir_name).unwrap();
            let mut mission = template.clone();
            mission["root"] = json!(dir_name);
            mission["verify"] = json!(["sh", "-c", script]);
            save(&format!("{dir_name}.json"), mission);
        }
        let spec_name = format!("round-{i}.json");
        save(
            &spec_name,
            json!({
                "train":[format!("r{i}-train.json")],
                "test":[format!("r{i}-test.json")],
                "minimum_per_family":1
            }),
        );
        rounds.push(spec_name);
    }
    fs::create_dir(root.join("work")).unwrap();
    fs::write(root.join("work/answer"), "work").unwrap();
    let mut work = template;
    work["root"] = json!("work");
    save("work.json", work);
    save(
        "cycle.json",
        json!({"version":1,"rounds":rounds,"work":["work.json"]}),
    );
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args(["cycle", "cycle.json", "--out", "rounds"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("insufficient panel quota"), "{err}");
    let checks = fs::read_to_string(&log).unwrap_or_default();
    assert_eq!(checks.lines().count(), 0);
    assert!(!root.join("rounds").exists());
}

#[test]
fn a_dangling_symlink_output_path_is_refused_before_any_check_runs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(run(root, false, 20, false).status.success());
    let log = root.join("checks");
    let script = format!("echo x >> '{}'; grep -qx pass answer", log.display());
    for name in ["train.json", "test.json"] {
        let mut mission: Value =
            serde_json::from_slice(&fs::read(root.join(name)).unwrap()).unwrap();
        mission["verify"] = json!(["sh", "-c", script]);
        fs::write(root.join(name), mission.to_string()).unwrap();
    }
    std::os::unix::fs::symlink(root.join("missing"), root.join("dangling")).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args(["experiment", "spec.json", "--out", "dangling"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("dangling is already there"), "{err}");
    assert!(!log.exists(), "experiment ran a check first");
}

#[test]
fn insufficient_samples_names_the_split_and_counts() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // Too little quota, so this only writes the files.
    assert!(!run(root, false, 3, false).status.success());
    fs::create_dir(root.join("train2")).unwrap();
    fs::write(root.join("train2/answer"), "another").unwrap();
    let mut train2: Value =
        serde_json::from_slice(&fs::read(root.join("train.json")).unwrap()).unwrap();
    train2["root"] = json!("train2");
    fs::write(root.join("train2.json"), train2.to_string()).unwrap();
    fs::write(
        root.join("spec.json"),
        json!({
            "train":["train.json","train2.json"],
            "test":["test.json"],
            "minimum_per_family":2
        })
        .to_string(),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args(["experiment", "spec.json", "--out", "result"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains(
            "insufficient samples for words in test: found 1, need 2. Add tasks or lower minimum_per_family."
        ),
        "{err}"
    );
}

#[test]
fn an_unhealthy_panel_runs_no_checks() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // Too little quota, so this only writes the files.
    assert!(!run(root, false, 3, false).status.success());
    let save = |name: &str, v: Value| fs::write(root.join(name), v.to_string()).unwrap();
    let mut pool: Value =
        serde_json::from_slice(&fs::read(root.join("pool.json")).unwrap()).unwrap();
    pool["groups"]["cpu"]["limit"] = json!(100);
    pool["resources"]["second"]["probe"] = json!(true);
    pool["resources"]["second"]["command"] = json!(["sh", "-c", "exit 1"]);
    save("pool.json", pool);
    let log = root.join("checks");
    let script = format!("echo x >> '{}'; grep -qx pass answer", log.display());
    let template: Value =
        serde_json::from_slice(&fs::read(root.join("train.json")).unwrap()).unwrap();
    let mut train = Vec::new();
    let mut test = Vec::new();
    for i in 0..5 {
        for (split, list) in [("train", &mut train), ("test", &mut test)] {
            let dir_name = format!("t{i}-{split}");
            fs::create_dir(root.join(&dir_name)).unwrap();
            fs::write(root.join(&dir_name).join("answer"), &dir_name).unwrap();
            let mut mission = template.clone();
            mission["root"] = json!(dir_name);
            mission["verify"] = json!(["sh", "-c", script]);
            let file = format!("{dir_name}.json");
            save(&file, mission);
            list.push(file);
        }
    }
    save(
        "spec.json",
        json!({"train":train,"test":test,"minimum_per_family":1}),
    );
    fs::create_dir(root.join("work")).unwrap();
    fs::write(root.join("work/answer"), "work").unwrap();
    let mut work = template;
    work["root"] = json!("work");
    save("work.json", work);
    save(
        "cycle.json",
        json!({"version":1,"rounds":["spec.json"],"work":["work.json"]}),
    );
    for (command, spec, out_dir) in [
        ("experiment", "spec.json", "result"),
        ("cycle", "cycle.json", "rounds"),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(root)
            .args([command, spec, "--out", out_dir, "--live"])
            .output()
            .unwrap();
        assert!(!out.status.success());
        let checks = fs::read_to_string(&log).unwrap_or_default();
        assert_eq!(checks.lines().count(), 0, "{command} ran checks first");
        assert!(!root.join(out_dir).exists());
    }
}

#[test]
fn an_experiment_without_training_tasks_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // Too little quota, so this only writes the files.
    assert!(!run(root, false, 3, false).status.success());
    fs::write(
        root.join("spec.json"),
        json!({"train":[],"test":["test.json"],"minimum_per_family":1}).to_string(),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args(["experiment", "spec.json", "--out", "result"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("supply at least one training task"), "{err}");
}

/// A local model that knows the bundled bugs, or nothing.
#[cfg(unix)]
fn model(knows: bool) -> u16 {
    use std::io::{BufRead, BufReader, Read, Write};
    let tasks = Path::new(env!("CARGO_MANIFEST_DIR")).join("bench/tasks");
    let tasks: Vec<Value> = fs::read_dir(tasks)
        .unwrap()
        .map(|file| serde_json::from_slice(&fs::read(file.unwrap().path()).unwrap()).unwrap())
        .collect();
    let door = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = door.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in door.incoming().flatten() {
            let mut from = BufReader::new(stream);
            let (mut size, mut line) = (0, String::new());
            while from.read_line(&mut line).unwrap() > 2 {
                if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                    size = n.trim().parse().unwrap();
                }
                line.clear();
            }
            let mut asked = vec![0; size];
            from.read_exact(&mut asked).unwrap();
            let asked = String::from_utf8(asked).unwrap();
            let known = tasks
                .iter()
                .find(|t| knows && asked.contains(t["goal"].as_str().unwrap()))
                .map_or("pass\n", |t| t["reference"].as_str().unwrap());
            let answer = json!({"brief":"Done.","edits":{"solution.py":known}}).to_string();
            let said = json!({
                "data":[{"id":"tiny"}],
                "choices":[{"finish_reason":"stop","message":{"role":"assistant","content":answer}}]
            })
            .to_string();
            let _ = write!(
                from.get_mut(),
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{said}",
                said.len()
            );
        }
    });
    port
}

#[cfg(unix)]
#[test]
fn the_demo_tells_only_what_a_model_did_itself() {
    for (knows, told) in [
        (
            false,
            "Spool tried two ways to fix three small bugs for practice.\n\n\
             \x20 A small script              fixed 1 of 3 for 3 units\n\
             \x20 tiny                        fixed 0 of 3 for 9 units\n\n\
             The second was no better at any of them, so Spool did not use it again. \
             It used the first way on a new bug. ",
        ),
        (
            true,
            "Spool tried two ways to fix three small bugs.\n\n\
             \x20 A small script              fixed 1 of 3 for 3 units\n\
             \x20 tiny, for 2 of them         fixed 3 of 3 for 7 units\n\n\
             It kept the second way and used it on a new bug. ",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(dir.path())
            .env("HOME", dir.path())
            .args(["up", "demo", "--model", "tiny", "--port"])
            .arg(model(knows).to_string())
            .output()
            .unwrap();
        let said: Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&out.stderr)));
        let summary = said["summary"].as_str().unwrap();
        assert!(summary.starts_with(told), "{summary}");
    }
}
