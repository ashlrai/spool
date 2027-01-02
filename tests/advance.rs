//! Real CLI, disposable pool, and a syntax-only worker. No live providers.
use serde_json::{Value, json};
use std::{
    fs,
    process::{Command, Stdio},
};

struct Example(tempfile::TempDir);

impl Example {
    fn new() -> Self {
        let d = Self(tempfile::tempdir().unwrap());
        assert!(
            Command::new("python3")
                .args(["-I", "-S", "examples/advance/prepare.py"])
                .arg(d.root())
                .status()
                .unwrap()
                .success()
        );
        d
    }
    fn root(&self) -> std::path::PathBuf {
        self.0.path().join("demo")
    }
    fn get(&self, path: &str) -> Value {
        serde_json::from_slice(&fs::read(self.root().join(path)).unwrap()).unwrap()
    }
    fn set(&self, path: &str, v: Value) {
        fs::write(self.root().join(path), v.to_string()).unwrap();
    }
    fn cmd(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_spool"));
        cmd.current_dir(self.root()).arg("queue").args(args);
        cmd
    }
    fn run(&self, args: &[&str]) -> Value {
        let out = self.cmd(args).output().unwrap();
        assert!(
            out.status.success(),
            "{args:?} {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(!text.contains("sum(costs)"));
        serde_json::from_str(&text).unwrap()
    }
    fn advance(&self) -> Value {
        self.run(&["advance", "plan.json", "--id", "fix"])
    }
    fn error(&self, patch: bool) {
        let mut cmd = self.cmd(&["advance", "plan.json", "--id", "fix"]);
        if patch {
            cmd.arg("--patch");
        }
        let out = cmd.output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        assert!(out.stdout.is_empty());
    }
    fn drain(&self) -> Value {
        self.run(&["work", "--live", "--learn"])
    }
    fn patch(&self) -> String {
        let out = self
            .cmd(&["advance", "plan.json", "--id", "fix", "--patch"])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }
}

#[test]
fn autonomous_follow_compounds_repairs_and_rechecks_before_export() {
    let d = Example::new();
    let file = d.root().join("solution.py");
    let initial = fs::read_to_string(&file).unwrap();
    let mut worker = d
        .cmd(&["work", "--live", "--learn", "--for-seconds", "30"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let result = d.run(&[
        "advance",
        "plan.json",
        "--id",
        "fix",
        "--wait-seconds",
        "20",
    ]);
    d.run(&["stop"]);
    assert!(worker.wait().unwrap().success());
    assert_eq!(result["status"], "verified", "{result}");
    assert_eq!(result["passed"], 3);
    assert_eq!(result["units"], 2);
    assert_eq!(result["promotions"], json!(["seq-fix-1", "seq-fix-2"]));
    assert_eq!(d.advance(), result);
    assert_eq!(d.drain()["finished"], 0);
    let second = d.get(".spool/queue/jobs/seq-fix-2/mission.json");
    assert_eq!(second["budget"], 1);
    assert_eq!(second["guards"].as_array().unwrap().len(), 2);
    let parent = fs::read_to_string(
        d.root()
            .join(".spool/queue/jobs/seq-fix-2/source/solution.py"),
    )
    .unwrap();
    assert_eq!(parent, initial.replace(" < ", " <= "));
    assert_eq!(fs::read_to_string(&file).unwrap(), initial);
    let patch = d.patch();
    assert!(patch.contains("+    return sum(costs) <= limit"));
    assert!(patch.contains("+    return max(0, limit - used)"));
    assert_eq!(patch, d.patch());
    fs::write(&file, "changed").unwrap();
    d.error(true);
    fs::write(&file, initial).unwrap();
    fs::write(
        d.root()
            .join(".spool/runs/q-seq-fix-1/candidate/solution.py"),
        "drift",
    )
    .unwrap();
    d.error(true);
}

#[test]
fn a_step_can_take_a_file_away_from_those_after_it() {
    let d = Example::new();
    fs::write(d.root().join("old.txt"), "old\n").unwrap();
    for name in ["boundary.json", "balance.json", "shape.json"] {
        let mut mission = d.get(name);
        mission["files"] = json!(["solution.py", "old.txt"]);
        mission["writable"] = mission["files"].clone();
        d.set(name, mission);
    }
    // The same worker, which also takes that file away.
    let worker = d.root().join("taking.py");
    let text = "import json, subprocess, sys\nfrom pathlib import Path\n\
                text = sys.stdin.read()\nown = Path(__file__).with_name('worker.py')\n\
                out = subprocess.run([sys.executable, '-I', '-S', own, *sys.argv[1:]],\n    \
                input=text, capture_output=True, text=True, check=True).stdout\n\
                said = json.loads(out)\n\
                if '--probe' not in sys.argv and 'old.txt' in json.loads(text)['files']:\n    \
                said['edits']['old.txt'] = None\nprint(json.dumps(said))\n";
    fs::write(&worker, text).unwrap();
    let mut pool = d.get("pool.json");
    pool["resources"]["quick"]["command"][3] = json!(worker);
    d.set("pool.json", pool);
    for _ in 0..2 {
        d.advance();
        d.drain();
    }
    let result = d.advance();
    assert_eq!(result["status"], "verified", "{result}");
    let second = d.get(".spool/queue/jobs/seq-fix-2/mission.json");
    assert_eq!(second["files"], json!(["solution.py"]));
    let patch = d.patch();
    assert!(patch.contains("deleted file mode 100644"), "{patch}");
    assert!(patch.contains("+    return max(0, limit - used)"));
}

#[test]
fn no_spend_on_passing_input_or_beyond_the_shared_budget() {
    let d = Example::new();
    let file = d.root().join("solution.py");
    let fixed = fs::read_to_string(&file)
        .unwrap()
        .replace(" < ", " <= ")
        .replace(" + ", " - ");
    fs::write(file, fixed).unwrap();
    assert_eq!(d.advance()["status"], "already_passing");
    d.error(true);
    assert_eq!(d.drain()["units"], 0);
    let d = Example::new();
    let mut p = d.get("plan.json");
    p["budget"] = json!(1);
    d.set("plan.json", p);
    assert_eq!(d.advance()["target"], 1);
    assert_eq!(d.drain()["units"], 1);
    assert_eq!(d.advance()["status"], "budget_exhausted");
    assert_eq!(d.advance()["passed"], 2);
    assert_eq!(d.drain()["finished"], 0);
    d.error(true);
}

#[test]
fn a_regression_cannot_earn_a_verified_receipt() {
    let d = Example::new();
    let first = d.advance();
    assert_eq!(first["passed"], 1);
    assert_eq!(d.advance(), first);
    d.drain();
    assert_eq!(d.advance()["target"], 2);
    // The second goal passes but this writer undoes the first fix.
    let worker = d.root().join("worker.py");
    let src = fs::read_to_string(&worker).unwrap();
    fs::write(
        worker,
        src.replace("{path: result}", r#"{path: result.replace(" <= ", " < ")}"#),
    )
    .unwrap();
    let report = d.drain();
    assert_eq!(report["counts"], json!({"verified":1,"failed":1}));
    assert_eq!(d.advance()["status"], "stopped");
    assert_eq!(d.advance()["units"], 2);
    assert_eq!(d.drain()["finished"], 0);
    d.error(true);
}

#[test]
fn a_plan_runs_only_the_checks_that_its_job_did_not_run() {
    // Four checks that log their names; each passes while its flag exists.
    let checks = |d: &Example| {
        let log = d.root().join("checks");
        let mut plan = d.get("plan.json");
        let missions = plan["missions"].as_array_mut().unwrap();
        missions.clear();
        for (name, cond) in [
            ("first", "True"),
            ("second", "b' <= ' in open('solution.py', 'rb').read()"),
            ("third", "True"),
            ("fourth", "True"),
        ] {
            let flag = d.root().join(name);
            let script = format!(
                "import pathlib, sys; open({log:?}, 'a').write('{name}\\n'); \
                 sys.exit(0 if {cond} and pathlib.Path({flag:?}).exists() else 1)"
            );
            d.set(
                &format!("{name}.json"),
                json!({"version":1,"family":name,
                    "goal":"Accept costs totaling at most the limit.",
                    "root":".","files":["solution.py"],"writable":["solution.py"],
                    "verify":["python3","-I","-S","-c",script],
                    "budget":2,"timeout_ms":5000}),
            );
            missions.push(json!(format!("{name}.json")));
        }
        d.set("plan.json", plan);
    };
    let flag = |d: &Example, name: &str| fs::write(d.root().join(name), "1").unwrap();
    let ran = |d: &Example| fs::read_to_string(d.root().join("checks")).unwrap();

    // Its job has just run its own check and, as a guard, the one that passed before.
    let d = Example::new();
    checks(&d);
    flag(&d, "first");
    d.advance();
    for name in ["second", "third", "fourth"] {
        flag(&d, name);
    }
    d.drain();
    fs::write(d.root().join("checks"), "").unwrap();
    let result = d.advance();
    assert_eq!(result["status"], "verified", "{result}");
    assert_eq!(result["passed"], 4);
    assert_eq!(ran(&d), "third\nfourth\n");
    let history = d.get(".spool/queue/plans/fix.json");
    assert_eq!(history["promotions"][0]["passing"], json!([0, 1, 2, 3]));

    // What no longer passes since, for a reason outside of the files, gives no patch. All of
    // them run again for that.
    for name in ["second", "first", "fourth"] {
        fs::remove_file(d.root().join(name)).unwrap();
        d.error(true);
        flag(&d, name);
    }
    assert!(d.patch().contains("+    return sum(costs) <= limit"));
}

#[test]
fn publication_recovery_declarations_and_infrastructure_fail_closed() {
    let d = Example::new();
    let mut mission = d.get("balance.json");
    mission["verify_files"] = json!(["fixture"]);
    fs::write(d.root().join("fixture"), "v1").unwrap();
    d.set("balance.json", mission.clone());
    let first = d.advance();
    // Crash after rename and before the producer saved its acknowledgment.
    let path = ".spool/queue/plans/fix.json";
    let mut history = d.get(path);
    history["pending"] = Value::Null;
    d.set(path, history);
    assert_eq!(d.advance(), first);
    fs::write(d.root().join("fixture"), "v2").unwrap();
    d.error(false);
    assert_eq!(d.drain()["counts"], json!({"held":1}));
    assert_eq!(d.run(&["status"])["units"], 0);
    fs::write(d.root().join("fixture"), "v1").unwrap();
    mission["goal"] = json!("new instructions");
    d.set("balance.json", mission);
    d.error(false);

    let d = Example::new();
    let mut m = d.get("shape.json");
    m["verify"] = json!(["sh", "-c", "exit 2"]);
    d.set("shape.json", m);
    d.error(false);
    assert_eq!(d.drain()["finished"], 0);
}

#[test]
fn a_crash_after_publication_does_not_repeat_the_checks() {
    let d = Example::new();
    let mut mission = d.get("boundary.json");
    let check = mission["verify"][4].as_str().unwrap();
    let log = d.root().join("checks");
    mission["verify"][4] = json!(format!("open({log:?}, 'a').write('.'); {check}"));
    d.set("boundary.json", mission);
    let checks = || fs::read_to_string(&log).unwrap().len();
    let first = d.advance();
    assert_eq!(first["job"], "seq-fix-1");
    // Crash after rename and before the producer saved its acknowledgment.
    let path = ".spool/queue/plans/fix.json";
    let mut history = d.get(path);
    history["pending"] = Value::Null;
    d.set(path, history);
    let before = checks();
    assert_eq!(d.advance(), first);
    assert_eq!(checks(), before);
    assert_eq!(d.get(path)["pending"], "seq-fix-1");
}

#[test]
fn a_plan_waits_for_an_uncertain_call_across_restarts() {
    let d = Example::new();
    d.advance();
    let path = d.root().join("worker.py");
    let src = fs::read_to_string(&path).unwrap();
    fs::write(
        path,
        src.replace(
            "req = json.load(sys.stdin)",
            r#"print('{"version":1,"status":"uncertain","stage":"transport"}'); sys.exit(70)"#,
        ),
    )
    .unwrap();
    assert_eq!(d.drain()["counts"], json!({"uncertain":1}));
    for _ in 0..2 {
        let result = d.advance();
        assert_eq!(result["status"], "waiting");
        assert_eq!(result["job_status"], "uncertain");
        assert_eq!(result["units"], 1);
        assert_eq!(d.drain()["finished"], 0);
    }
    d.error(true);
}

#[test]
fn waiting_for_a_job_that_a_dead_shift_left_does_not_repeat_the_checks() {
    let d = Example::new();
    let mut mission = d.get("boundary.json");
    let check = mission["verify"][4].as_str().unwrap();
    let log = d.root().join("checks");
    mission["verify"][4] = json!(format!("open({log:?}, 'a').write('.'); {check}"));
    d.set("boundary.json", mission);
    let checks = || fs::read_to_string(&log).unwrap().len();
    let worker = d.root().join("worker.py");
    let source = fs::read_to_string(&worker).unwrap();
    // Its agent works until this folder is gone.
    let works = r#"import pathlib, time
    work = pathlib.Path(__file__).with_name("works")
    work.touch()
    while work.exists():
        time.sleep(.05)
    req = json.load(sys.stdin)"#;
    let edited = source.replace("req = json.load(sys.stdin)", works);
    fs::write(worker, edited).unwrap();
    d.advance();
    let mut shift = d.cmd(&["work"]).stdout(Stdio::null()).spawn().unwrap();
    while !d.root().join("works").exists() {
        assert!(shift.try_wait().unwrap().is_none());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    shift.kill().unwrap();
    shift.wait().unwrap();
    let before = checks();
    let wait = ["advance", "plan.json", "--id", "fix", "--wait-seconds", "2"];
    let result = d.run(&wait);
    assert_eq!(
        (&result["status"], &result["job_status"]),
        (&json!("waiting"), &json!("uncertain"))
    );
    // Once at the start and once at the end.
    assert!(checks() - before <= 2, "{} checks", checks() - before);
}

#[test]
fn a_stopping_queue_does_not_repeat_the_checks() {
    let d = Example::new();
    let mut mission = d.get("boundary.json");
    let check = mission["verify"][4].as_str().unwrap();
    let log = d.root().join("checks");
    mission["verify"][4] = json!(format!("open({log:?}, 'a').write('.'); {check}"));
    d.set("boundary.json", mission);
    let checks = || fs::read_to_string(&log).unwrap().len();
    let worker = d.root().join("worker.py");
    let source = fs::read_to_string(&worker).unwrap();
    // Its agent works until this file is gone, so the shift stays active.
    let works = r#"import pathlib, time
    work = pathlib.Path(__file__).with_name("works")
    work.touch()
    while work.exists():
        time.sleep(.05)
    req = json.load(sys.stdin)"#;
    let edited = source.replace("req = json.load(sys.stdin)", works);
    fs::write(worker, edited).unwrap();
    d.advance();
    let mut shift = d.cmd(&["work"]).stdout(Stdio::null()).spawn().unwrap();
    while !d.root().join("works").exists() {
        assert!(shift.try_wait().unwrap().is_none());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    d.run(&["stop"]);
    // The first call records the baseline but cannot publish a repair.
    let other = ["advance", "plan.json", "--id", "other"];
    let first = d.run(&other);
    assert_eq!(first["status"], "ready", "{first}");
    let before = checks();
    assert_eq!(d.run(&other), first);
    assert_eq!(checks(), before);
    fs::remove_file(d.root().join("works")).unwrap();
    shift.wait().unwrap();
}

#[test]
fn infeasible_routes_do_not_leave_permanent_waiters() {
    let d = Example::new();
    let mut pool = d.get("pool.json");
    pool["resources"]["quick"]["units"] = json!(3);
    d.set("pool.json", pool);
    let result = d.advance();
    assert_eq!(result["status"], "budget_exhausted");
    assert_eq!(result["required"], 3);
    assert_eq!(d.run(&["status"])["jobs"], json!([]));

    let d = Example::new();
    let mut first = d.get("boundary.json");
    first["allow_resources"] = json!(["other"]);
    d.set("boundary.json", first);
    assert_eq!(d.advance()["status"], "no_matching_action");
    assert_eq!(d.run(&["status"])["jobs"], json!([]));
}

#[test]
fn only_one_root_and_file_selection_can_cross_stages() {
    let d = Example::new();
    let mut mission = d.get("balance.json");
    let sub = d.root().join("other");
    fs::create_dir(&sub).unwrap();
    fs::copy(d.root().join("solution.py"), sub.join("solution.py")).unwrap();
    mission["root"] = json!("other");
    d.set("balance.json", mission);
    d.error(false);
    assert_eq!(d.run(&["status"])["jobs"], json!([]));
}

#[test]
fn a_spent_budget_does_not_repeat_the_checks() {
    let d = Example::new();
    let mut p = d.get("plan.json");
    p["budget"] = json!(1);
    let again = p["missions"][1].clone();
    p["missions"].as_array_mut().unwrap().push(again);
    d.set("plan.json", p);
    d.advance();
    assert_eq!(d.drain()["units"], 1);
    assert_eq!(d.advance()["status"], "budget_exhausted");
    // The fourth check really fails, so any recheck contradicts this record.
    let path = ".spool/queue/plans/fix.json";
    let mut history = d.get(path);
    assert_eq!(history["promotions"][0]["passing"], json!([0, 2]));
    history["promotions"][0]["passing"] = json!([0, 2, 3]);
    d.set(path, history);
    let rechecks = (0..3)
        .filter(|_| {
            let out = d
                .cmd(&["advance", "plan.json", "--id", "fix"])
                .output()
                .unwrap();
            !out.status.success()
        })
        .count();
    assert_eq!(rechecks, 0);
    assert_eq!(d.advance()["status"], "budget_exhausted");
}

#[test]
fn an_infeasible_route_does_not_repeat_the_checks() {
    for status in ["budget_exhausted", "no_matching_action"] {
        let d = Example::new();
        if status == "budget_exhausted" {
            let mut pool = d.get("pool.json");
            pool["resources"]["quick"]["units"] = json!(3);
            d.set("pool.json", pool);
        } else {
            let mut first = d.get("boundary.json");
            first["allow_resources"] = json!(["other"]);
            d.set("boundary.json", first);
        }
        assert_eq!(d.advance()["status"], status);
        // The second check really fails, so any recheck contradicts this record.
        let path = ".spool/queue/plans/fix.json";
        let mut history = d.get(path);
        assert_eq!(history["baseline"], json!([2]));
        history["baseline"] = json!([1, 2]);
        d.set(path, history);
        assert_eq!(d.advance()["status"], status);
        assert_eq!(d.run(&["status"])["jobs"], json!([]));
    }
}

#[test]
fn a_patch_without_completed_changes_does_not_run_the_checks() {
    let d = Example::new();
    d.advance();
    let path = ".spool/queue/plans/fix.json";
    let mut history = d.get(path);
    assert_eq!(history["baseline"], json!([2]));
    history["pending"] = Value::Null;
    // Checks 1 and 2 really fail, so any recheck contradicts these records.
    for baseline in [json!([1, 2]), json!([0, 1, 2])] {
        history["baseline"] = baseline;
        d.set(path, history.clone());
        let out = d
            .cmd(&["advance", "plan.json", "--id", "fix", "--patch"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        assert!(out.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("no completed changes"), "{stderr}");
    }
}

#[test]
fn missing_mission_root_names_the_missing_path() {
    let d = Example::new();
    let mut mission = d.get("balance.json");
    mission["root"] = json!("missing-root");
    d.set("balance.json", mission);
    let out = d
        .cmd(&["advance", "plan.json", "--id", "fix"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("missing mission root"), "{stderr}");
    assert!(stderr.contains("missing-root"), "{stderr}");
}

#[test]
fn missing_mission_file_names_the_missing_path() {
    let d = Example::new();
    let mut plan = d.get("plan.json");
    plan["missions"][1] = json!("absent-mission.json");
    d.set("plan.json", plan);
    let out = d
        .cmd(&["advance", "plan.json", "--id", "fix"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("missing mission file"), "{stderr}");
    assert!(stderr.contains("absent-mission.json"), "{stderr}");
    assert_eq!(d.run(&["status"])["jobs"], json!([]));
}

#[test]
fn a_changed_input_says_how_to_continue() {
    let d = Example::new();
    let first = d.advance();
    let file = d.root().join("solution.py");
    let initial = fs::read_to_string(&file).unwrap();
    fs::write(&file, format!("{initial}\n# edited\n")).unwrap();
    let out = d
        .cmd(&["advance", "plan.json", "--id", "fix"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("restore it or start over with a new --id"),
        "{stderr}"
    );
    // Both suggested steps work.
    let other = d.run(&["advance", "plan.json", "--id", "other"]);
    assert_eq!(other["job"], "seq-other-1", "{other}");
    fs::write(&file, initial).unwrap();
    assert_eq!(d.advance()["job"], first["job"]);
}

#[test]
fn an_interrupted_checkpoint_names_the_torn_write() {
    let d = Example::new();
    let first = d.advance();
    assert_eq!(first["job"], "seq-fix-1");
    let before = d.run(&["status"]);
    let path = d.root().join(".spool/queue/plans/fix.json");
    let saved = fs::read(&path).unwrap();
    fs::write(&path, "{").unwrap();
    let out = d
        .cmd(&["advance", "plan.json", "--id", "fix"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("interrupted plan checkpoint"), "{stderr}");
    assert!(stderr.contains("fix.json"), "{stderr}");
    let after = d.run(&["status"]);
    assert_eq!(after["jobs"], before["jobs"]);
    fs::write(&path, saved).unwrap();
    assert_eq!(d.advance()["job"], first["job"]);
}

#[test]
fn missing_pending_job_names_the_job_id() {
    let d = Example::new();
    let first = d.advance();
    assert_eq!(first["job"], "seq-fix-1");
    fs::remove_dir_all(d.root().join(".spool/queue/jobs/seq-fix-1")).unwrap();
    let out = d
        .cmd(&["advance", "plan.json", "--id", "fix"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("missing pending job"), "{stderr}");
    assert!(stderr.contains("seq-fix-1"), "{stderr}");
    assert_eq!(d.run(&["status"])["jobs"], json!([]));
}

#[test]
fn missing_promoted_job_names_the_job_id() {
    let d = Example::new();
    d.advance();
    d.drain();
    let second = d.advance();
    assert_eq!(second["job"], "seq-fix-2");
    fs::remove_dir_all(d.root().join(".spool/queue/jobs/seq-fix-1")).unwrap();
    let out = d
        .cmd(&["advance", "plan.json", "--id", "fix"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("missing promoted job"), "{stderr}");
    assert!(stderr.contains("seq-fix-1"), "{stderr}");
}

#[test]
fn a_verifier_file_cannot_escape_the_mission_directory() {
    let d = Example::new();
    fs::write(d.root().join("../secret"), "s3cret").unwrap();
    let mut mission = d.get("balance.json");
    mission["verify_files"] = json!(["../secret"]);
    d.set("balance.json", mission);
    let out = d
        .cmd(&["advance", "plan.json", "--id", "fix"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("escapes the mission"), "{stderr}");
    assert!(stderr.contains("secret"), "{stderr}");
    assert!(!stderr.contains("s3cret"), "{stderr}");
    assert_eq!(d.run(&["status"])["jobs"], json!([]));
    fs::write(d.root().join("fixture"), "v1").unwrap();
    let mut mission = d.get("balance.json");
    mission["verify_files"] = json!(["fixture"]);
    d.set("balance.json", mission);
    assert_eq!(d.advance()["job"], "seq-fix-1");
}
