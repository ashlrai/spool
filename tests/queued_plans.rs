//! Durable producers on a shared offline queue. The example compares exact
//! approved file variants and never executes a worker's proposed edits.
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::Command,
    thread,
    time::{Duration, Instant},
};

struct Shift(tempfile::TempDir);

impl Shift {
    fn new(plans: &[&str]) -> Self {
        let d = Self(tempfile::tempdir().unwrap());
        for id in plans {
            assert!(
                Command::new("python3")
                    .args(["-I", "-S", "examples/advance/prepare.py"])
                    .arg(d.root().join(id))
                    .status()
                    .unwrap()
                    .success()
            );
        }
        // All source roots are distinct. Every dispatch goes through one
        // instrumented worker, so replay is observable outside Spool's ledger.
        let first = d.root().join(plans[0]);
        fs::copy(first.join("pool.json"), d.root().join("pool.json")).unwrap();
        let worker = first.join("worker.py");
        let source = fs::read_to_string(&worker).unwrap();
        let log = r#"import sys
from pathlib import Path
if '--probe' not in sys.argv:
    with (Path(__file__).parent.parent / 'calls').open('a') as f:
        print('call', file=f)
"#;
        fs::write(worker, format!("{log}{source}")).unwrap();
        d
    }

    fn root(&self) -> &Path {
        self.0.path()
    }

    fn edit(&self, file: &str, update: impl FnOnce(&mut Value)) {
        let path = self.root().join(file);
        let mut data = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        update(&mut data);
        fs::write(path, data.to_string()).unwrap();
    }

    fn invoke(&self, args: &[&str], code: i32) -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(self.root())
            .arg("queue")
            .args(args)
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        let error = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(code), "{args:?} {text} {error}");
        if !args.contains(&"--patch") {
            for marker in ["PRIVATE_", "sum(costs)"] {
                assert!(!text.contains(marker) && !error.contains(marker));
            }
        }
        text
    }

    /// What it says to whoever asks for something that does not work.
    fn refused(&self, args: &[&str]) -> String {
        let mut spool = Command::new(env!("CARGO_BIN_EXE_spool"));
        let out = spool.current_dir(self.root()).arg("queue").args(args);
        let out = out.output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?} {out:?}");
        String::from_utf8(out.stderr).unwrap()
    }

    fn run(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.invoke(args, 0)).unwrap()
    }

    fn enqueue(&self, id: &str, duplicate: bool) {
        let report = self.run(&[
            "advance",
            &format!("{id}/plan.json"),
            "--id",
            id,
            "--enqueue",
        ]);
        assert_eq!(report["id"], id);
        assert_eq!(report["duplicate"], duplicate);
        if !duplicate {
            assert_eq!(report["status"], "queued");
        }
    }

    fn calls(&self) -> usize {
        fs::read_to_string(self.root().join("calls"))
            .unwrap_or_default()
            .lines()
            .count()
    }

    fn require_grant(&self, mission: &str) {
        // The second local test double needs explicit subscription permission.
        self.edit("pool.json", |p| {
            p["groups"]["locked"] = json!({"billing":"subscription","slots":1,"limit":3});
            p["resources"]["locked"] = p["resources"]["quick"].clone();
            p["resources"]["locked"]["group"] = json!("locked");
            p["actions"]["locked"] = json!({"writer":"locked"});
        });
        self.edit(mission, |m| m["allow_resources"] = json!(["locked"]));
    }

    fn blocked() -> Self {
        let d = Self::new(&["fix"]);
        d.require_grant("fix/boundary.json");
        d.enqueue("fix", false);
        let report = d.run(&["work"]);
        assert_eq!(report["counts"], json!({"blocked":1}));
        assert_eq!(report["jobs"][0]["id"], "seq-fix-1");
        assert_eq!(report["units"], 0);
        assert_eq!(d.calls(), 0);
        d
    }

    /// A plan whose worker cannot tell what became of its agent, until it is found.
    fn losing() -> Self {
        let d = Self::new(&["fix"]);
        // One unit more than the two repairs need.
        d.edit("fix/plan.json", |p| p["budget"] = json!(3));
        let worker = d.root().join("fix/worker.py");
        let source = fs::read_to_string(&worker).unwrap();
        let lost = r#"if not (Path(__file__).parent / "found").exists():
        print('{"version":1,"status":"uncertain","stage":"transport"}')
        sys.exit(70)
    req = json.load(sys.stdin)"#;
        let edited = source.replace("req = json.load(sys.stdin)", lost);
        fs::write(worker, edited).unwrap();
        d.enqueue("fix", false);
        d
    }

    /// A plan whose check needs something that is away after each answer.
    fn holding() -> Self {
        let d = Self::new(&["fix"]);
        let worker = d.root().join("fix/worker.py");
        let source = fs::read_to_string(&worker).unwrap();
        let log = "if '--probe' not in sys.argv:\n";
        let away = format!("{log}    (Path(__file__).parent.parent / 'away').touch()\n");
        fs::write(&worker, source.replacen(log, &away, 1)).unwrap();
        for mission in ["fix/boundary.json", "fix/balance.json"] {
            d.edit(mission, |m| {
                let original = m["verify"][4].as_str().unwrap();
                let setup = "import sys\nfrom pathlib import Path\n\
                    if Path(sys.argv[1], 'away').exists(): sys.exit(2)\n";
                m["verify"][4] = json!(format!("{setup}{original}"));
                m["verify"].as_array_mut().unwrap().push(json!(d.root()));
            });
        }
        d
    }

    /// A plan whose second step gets no answer that helps before somebody says more.
    fn failing() -> Self {
        let d = Self::new(&["fix"]);
        let worker = d.root().join("fix/worker.py");
        let source = fs::read_to_string(&worker).unwrap();
        let read = "req = json.load(sys.stdin)";
        assert!(source.contains(read));
        let helpless = format!(
            "{read}\n    if 'remaining capacity' in req['goal'] and 'Subtract' not in req['goal']:\n        \
             print(json.dumps(dict(brief='Nothing to do.', edits={{}})))\n        sys.exit(0)"
        );
        fs::write(worker, source.replacen(read, &helpless, 1)).unwrap();
        d
    }

    /// What waits for a person, by its name.
    fn inbox(&self) -> Vec<Value> {
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(self.root())
            .arg("inbox")
            .output()
            .unwrap();
        let said: Value = serde_json::from_slice(&out.stdout).unwrap();
        said["entries"].as_array().unwrap().clone()
    }

    fn time_is_up(&self) {
        let ledger = |l: &mut Value| l["pending"]["q-seq-fix-1"]["until"] = json!(1);
        self.edit(".spool/capacity.json", ledger);
    }

    fn remains_cancelled(&self, plan_status: &str) {
        for _ in 0..2 {
            let report = self.run(&["work", "--allow", "subscription"]);
            assert_eq!(report["counts"], json!({"cancelled":1}));
            assert_eq!(report["plans"]["fix"]["status"], plan_status);
            assert_eq!(report["units"], 0);
            assert_eq!(self.run(&["status", "seq-fix-1"])["pending"], false);
            assert_eq!(self.calls(), 0);
        }
    }

    fn gate(&self) {
        self.edit("fix/boundary.json", |mission| {
            let original = mission["verify"][4].as_str().unwrap();
            let setup = r#"import sys, time
from pathlib import Path
root = Path(sys.argv[1])
(root / 'checking').touch()
while not (root / 'release').exists():
    time.sleep(.02)
"#;
            mission["verify"] = json!([
                "python3",
                "-I",
                "-S",
                "-c",
                format!("{setup}{original}"),
                self.root()
            ]);
            mission["timeout_ms"] = json!(15000);
        });
    }
}

fn wait_until(ready: impl Fn() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "queue did not advance"
        );
        thread::sleep(Duration::from_millis(50));
    }
}

fn verified(report: &Value, id: &str) {
    let plan = &report["plans"][id];
    assert_eq!(plan["status"], "verified", "{report}");
    assert_eq!(plan["units"], 2);
    assert_eq!(
        plan["promotions"],
        json!([format!("seq-{id}-1"), format!("seq-{id}-2")])
    );
}

#[test]
fn one_drain_advances_two_durable_plans_and_repeated_registration_spends_nothing() {
    let d = Shift::new(&["fix", "other"]);
    d.gate();
    d.enqueue("fix", false);
    d.enqueue("fix", true);
    d.enqueue("other", false);
    let before = d.run(&["status"]);
    assert_eq!(before["plans"]["fix"]["status"], "queued");
    assert_eq!(before["jobs"], json!([]));
    assert!(!d.root().join("checking").exists());
    assert_eq!(d.calls(), 0);
    fs::write(d.root().join("release"), "").unwrap();

    let original = fs::read(d.root().join("fix/solution.py")).unwrap();
    let work = ["work", "--jobs", "2", "--all-in", "--live", "--learn"];
    let report = d.run(&work);
    assert_eq!(report["finished"], 4);
    assert_eq!(report["counts"], json!({"verified":4}));
    let status = d.run(&["status"]);
    for id in ["fix", "other"] {
        verified(&report, id);
        verified(&status, id);
        let patch = d.invoke(
            &["advance", &format!("{id}/plan.json"), "--id", id, "--patch"],
            0,
        );
        assert!(patch.contains("+    return sum(costs) <= limit"));
        assert!(patch.contains("+    return max(0, limit - used)"));
        assert_eq!(
            fs::read(d.root().join(id).join("solution.py")).unwrap(),
            original
        );
        d.enqueue(id, true);
    }
    assert_eq!(d.run(&work)["finished"], 0);
    assert_eq!(d.calls(), 4);
}

#[test]
fn timed_consumer_picks_up_a_plan_registered_after_startup() {
    let d = Shift::new(&["late"]);
    thread::scope(|scope| {
        let worker = scope.spawn(|| d.run(&["work", "--for-seconds", "40"]));
        wait_until(|| d.run(&["status"])["consumer_active"] == true);
        d.enqueue("late", false);
        wait_until(|| d.run(&["status"])["plans"]["late"]["status"] == "verified");
        assert_eq!(d.run(&["stop"])["stop_requested"], true);
        let report = worker.join().unwrap();
        assert_eq!(report["status"], "stopped");
        verified(&report, "late");
    });
    assert_eq!(d.calls(), 2);
}

#[test]
fn pause_and_stop_during_a_check_prevent_publication_until_restart() {
    for control in ["pause", "stop"] {
        let d = Shift::new(&["fix"]);
        d.gate();
        d.enqueue("fix", false);
        thread::scope(|scope| {
            let worker = scope.spawn(|| d.run(&["work"]));
            wait_until(|| d.root().join("checking").exists());
            let ack = d.run(&[control]);
            assert_eq!(
                ack[if control == "pause" {
                    "paused"
                } else {
                    "stop_requested"
                }],
                true
            );
            fs::write(d.root().join("release"), "").unwrap();
            let report = worker.join().unwrap();
            assert_eq!(report["jobs"], json!([]));
            assert_eq!(report["units"], 0);
        });
        assert_eq!(d.calls(), 0);
        if control == "pause" {
            assert_eq!(d.run(&["work"])["jobs"], json!([]));
            d.run(&["resume"]);
        }
        verified(&d.run(&["work"]), "fix");
        assert_eq!(d.calls(), 2);
    }
}

#[test]
fn cancellation_and_input_drift_cannot_create_work() {
    let d = Shift::new(&["cancel", "drift"]);
    d.enqueue("cancel", false);
    d.enqueue("drift", false);
    d.run(&["cancel-plan", "cancel"]);
    let none = d.refused(&["cancel-plan", "other"]);
    assert!(none.contains("there is no plan called other. `spool queue status` lists them"));
    let drift = ["advance", "drift/plan.json", "--id", "drift", "--patch"];
    let early = d.refused(&drift);
    assert!(early.contains("drift has no result yet"), "{early}");
    let step = d.refused(&drift[..4]);
    assert!(step.contains("drift was given to the queue"), "{step}");
    fs::write(d.root().join("drift/solution.py"), "PRIVATE_CHANGED\n").unwrap();
    d.invoke(
        &["advance", "drift/plan.json", "--id", "drift", "--enqueue"],
        2,
    );
    for _ in 0..2 {
        assert_eq!(d.run(&["work"])["jobs"], json!([]));
        let plans = &d.run(&["status"])["plans"];
        assert_eq!(plans["cancel"]["status"], "cancelled");
        assert_eq!(plans["drift"]["status"], "invalid");
    }
    assert_eq!(d.calls(), 0);
}

#[test]
fn a_plan_goes_on_once_its_failed_step_was_sent_back_and_passed() {
    // Its plan can know already that it failed, or only the job does.
    for way in ["stopped", "waiting", "by hand"] {
        let by_hand = way == "by hand";
        let d = Shift::failing();
        let step = ["advance", "fix/plan.json", "--id", "fix"];
        // An all-in shift lets single failed jobs go. This one holds up a plan.
        let work = ["work", "--all-in", "--live"];
        if by_hand {
            for _ in 0..2 {
                d.run(&step);
                d.run(&work);
            }
            assert_eq!(d.run(&step)["status"], "stopped");
        } else {
            d.enqueue("fix", false);
            let plan = d.run(&work)["plans"]["fix"].take();
            assert_eq!(
                (&plan["status"], &plan["job"]),
                (&json!("stopped"), &json!("seq-fix-2"))
            );
            let waits = d.inbox();
            assert_eq!(waits.len(), 1, "{waits:?}");
            assert_eq!(waits[0]["id"], "plan-fix-seq-fix-2");
            assert_eq!(
                waits[0]["ask"],
                "A step of the plan fix failed. Try it again?"
            );
            let why = waits[0]["why"].as_str().unwrap();
            assert!(why.starts_with("2 of its 3 checks pass."), "{why}");
            let ticket = ".spool/queue/registered/fix.json";
            d.edit(ticket, |t| t["progress"]["status"] = json!(way));
        }
        d.run(&[
            "revise",
            "seq-fix-2",
            "--id",
            "fix-again",
            "Subtract what is used.",
        ]);
        let told = d.inbox();
        let plan = |entry: &Value| entry["id"].as_str().unwrap().starts_with("plan-");
        assert!(!told.iter().any(plan), "{told:?}");
        let report = d.run(&work);
        let plan = match by_hand {
            true => d.run(&step),
            false => report["plans"]["fix"].clone(),
        };
        assert_eq!(plan["status"], "verified", "{plan}");
        assert_eq!(plan["promotions"], json!(["seq-fix-1", "fix-again"]));
        // The try that failed was paid for too.
        assert_eq!((&plan["units"], d.calls()), (&json!(3), 3));
        let patch = d.invoke(&[&step[..], &["--patch"]].concat(), 0);
        assert!(
            patch.contains("+    return max(0, limit - used)"),
            "{patch}"
        );
        assert!(patch.contains("+    return sum(costs) <= limit"), "{patch}");
        assert_eq!(d.run(&work)["finished"], 0);
    }
}

#[test]
fn a_plan_waits_until_a_file_is_as_it_was_and_goes_on() {
    // Found before its first step, and when that is taken.
    for blocked in [false, true] {
        let d = match blocked {
            true => Shift::blocked(),
            false => {
                let d = Shift::new(&["fix"]);
                d.enqueue("fix", false);
                d
            }
        };
        let work = ["work", "--allow", "subscription"];
        let path = d.root().join("fix/solution.py");
        let original = fs::read_to_string(&path).unwrap();
        let change = || fs::write(&path, format!("{original}# mine\n")).unwrap();
        change();
        for _ in 0..2 {
            let plan = d.run(&work)["plans"]["fix"].take();
            assert_eq!(plan["status"], "invalid");
            assert_eq!(plan["changed"], json!(["solution.py"]), "{plan}");
            let why = plan["why"].as_str().unwrap();
            assert!(
                why.starts_with("solution.py changed since the plan began."),
                "{why}"
            );
        }
        let waits = d.inbox();
        assert_eq!(waits.len(), 1, "{waits:?}");
        let ask = "Put solution.py back as it was for the plan fix.";
        assert_eq!(waits[0]["ask"], ask);
        assert_eq!(d.calls(), 0);
        fs::write(&path, &original).unwrap();
        verified(&d.run(&work), "fix");
        assert_eq!(d.calls(), 2);
        assert_eq!(d.inbox().len(), 0);
    }
    // Whoever dropped it meanwhile does not get it back.
    let d = Shift::blocked();
    let path = d.root().join("fix/solution.py");
    let original = fs::read_to_string(&path).unwrap();
    fs::write(&path, format!("{original}# mine\n")).unwrap();
    let plan = d.run(&["work", "--allow", "subscription"])["plans"]["fix"].take();
    assert!(plan["changed"].is_array(), "{plan}");
    d.run(&["cancel-plan", "fix"]);
    fs::write(&path, &original).unwrap();
    d.remains_cancelled("cancelled");
    assert_eq!(d.inbox().len(), 0);
}

/// A plan stays with the pool that it was given, and here somebody gives an account more.
#[test]
fn a_plan_says_that_the_pool_changed_and_goes_on_once_that_is_back() {
    // Seen before a step begins, and while its last check runs.
    for late in [false, true] {
        let d = Shift::new(&["fix"]);
        if late {
            d.gate();
        }
        d.enqueue("fix", false);
        let pool = fs::read(d.root().join("pool.json")).unwrap();
        let more = || {
            d.edit("pool.json", |p| {
                let groups = p["groups"].as_object_mut().unwrap();
                let group = groups.values_mut().next().unwrap();
                group["limit"] = json!(group["limit"].as_u64().unwrap() + 1);
            });
        };
        let report = thread::scope(|scope| {
            if !late {
                more();
                return d.run(&["work"]);
            }
            let worker = scope.spawn(|| d.run(&["work"]));
            wait_until(|| d.root().join("checking").exists());
            more();
            fs::write(d.root().join("release"), "").unwrap();
            worker.join().unwrap()
        });
        let status = d.run(&["status"]);
        for report in [&report, &status] {
            let plan = &report["plans"]["fix"];
            assert_eq!(plan["changed"], json!(["the pool"]), "{late} {report}");
            let why = plan["why"].as_str().unwrap();
            assert!(
                why.starts_with("The pool changed since the plan began."),
                "{why}"
            );
        }
        let step = ["advance", "fix/plan.json", "--id", "fix", "--patch"];
        let refused = d.refused(&step);
        assert!(refused.contains("fix waits. The pool changed"), "{refused}");
        let waits = d.inbox();
        assert_eq!(waits.len(), 1, "{waits:?}");
        let ask = "Put the pool back as it was for the plan fix.";
        assert_eq!(waits[0]["ask"], ask);
        assert_eq!(d.calls(), 0);

        fs::write(d.root().join("pool.json"), &pool).unwrap();
        assert_eq!(
            d.inbox().iter().filter(|e| e["ask"] == ask).count(),
            usize::from(late)
        );
        verified(&d.run(&["work"]), "fix");
        assert_eq!(d.calls(), 2);
        assert_eq!(d.inbox().len(), 0);
        // What is over needs no pool.
        more();
        assert_eq!(d.inbox().len(), 0);
        assert!(d.run(&["status"])["plans"]["fix"]["why"].is_null());
    }
    // A step that is in line already would only be in the way of a second question.
    let d = Shift::blocked();
    d.edit("pool.json", |p| p["groups"]["locked"]["limit"] = json!(4));
    let waits = d.inbox();
    let asks: Vec<_> = waits.iter().map(|entry| &entry["ask"]).collect();
    assert_eq!(asks, ["Put the pool back as it was for the plan fix."]);
}

/// Such a repair is a job of its own, and that one outlives an edit of the pool.
#[test]
fn a_step_that_was_repaired_under_another_pool_still_counts_once_the_first_one_is_back() {
    let d = Shift::failing();
    d.enqueue("fix", false);
    let work = ["work", "--all-in", "--live"];
    assert_eq!(d.run(&work)["plans"]["fix"]["status"], "stopped");
    let pool = fs::read(d.root().join("pool.json")).unwrap();
    d.edit("pool.json", |p| {
        let mut groups = p["groups"].as_object_mut().unwrap().values_mut();
        groups.next().unwrap()["limit"] = json!(99);
    });
    d.run(&[
        "revise",
        "seq-fix-2",
        "--id",
        "again",
        "Subtract what is used.",
    ]);
    let plan = d.run(&work)["plans"]["fix"].take();
    assert_eq!(d.run(&["status", "again"])["status"], "verified");
    assert_eq!(plan["changed"], json!(["the pool"]), "{plan}");
    fs::write(d.root().join("pool.json"), pool).unwrap();
    let plan = d.run(&work)["plans"]["fix"].take();
    assert_eq!(plan["status"], "verified", "{plan}");
    assert_eq!(plan["promotions"], json!(["seq-fix-1", "again"]));
}

#[test]
fn a_dropped_plan_takes_back_what_was_to_repair_its_failed_step() {
    let d = Shift::failing();
    d.enqueue("fix", false);
    let work = ["work", "--all-in", "--live"];
    assert_eq!(d.run(&work)["plans"]["fix"]["status"], "stopped");
    let before = d.calls();
    // Somebody can say it twice, and only the last one counts for the plan.
    for id in ["fix-again", "fix-more"] {
        d.run(&["revise", "seq-fix-2", "--id", id, "Subtract what is used."]);
    }
    // This one is about what passed, and that can still land.
    d.run(&["revise", "seq-fix-1", "--id", "better", "Say it shorter."]);
    assert_eq!(d.run(&["cancel-plan", "fix"])["status"], "cancelled");
    for id in ["fix-again", "fix-more"] {
        assert_eq!(d.run(&["status", id])["status"], "cancelled", "{id}");
    }
    assert_eq!(d.run(&["status", "better"])["status"], "queued");
    d.run(&["cancel", "better"]);
    d.run(&work);
    assert_eq!(d.calls(), before, "nobody works for a plan that is gone");
}

/// Its agent may still work when the plan is dropped, so it cannot be cancelled at once.
#[test]
fn nobody_goes_on_with_a_repair_whose_call_broke_off_before_its_plan_was_dropped() {
    let d = Shift::failing();
    let worker = d.root().join("fix/worker.py");
    let source = fs::read_to_string(&worker).unwrap();
    let read = "req = json.load(sys.stdin)";
    let lost = format!(
        "{read}\n    if 'Subtract' in req['goal'] and not \
         (Path(__file__).parent / 'found').exists():\n        \
         print('{{\"version\":1,\"status\":\"uncertain\",\"stage\":\"transport\"}}')\n        \
         sys.exit(70)"
    );
    fs::write(worker, source.replacen(read, &lost, 1)).unwrap();
    d.enqueue("fix", false);
    let work = ["work", "--all-in", "--live"];
    d.run(&work);
    d.run(&[
        "revise",
        "seq-fix-2",
        "--id",
        "again",
        "Subtract what is used.",
    ]);
    d.run(&work);
    assert_eq!(d.run(&["status", "again"])["status"], "uncertain");
    let calls = d.calls();
    d.run(&["cancel-plan", "fix"]);
    fs::write(d.root().join("fix/found"), "").unwrap();
    let over = |l: &mut Value| l["pending"]["q-again"]["until"] = json!(1);
    d.edit(".spool/capacity.json", over);
    d.run(&work);
    let job = d.run(&["status", "again"]);
    let ended = (&job["status"], &job["reason"]);
    assert_eq!(ended, (&json!("cancelled"), &json!("plan_closed")));
    assert_eq!(d.calls(), calls);

    // What somebody asks for after that is no work for the plan.
    d.run(&[
        "revise",
        "seq-fix-2",
        "--id",
        "mine",
        "Subtract it in any case.",
    ]);
    d.run(&work);
    assert_eq!(d.run(&["status", "mine"])["status"], "verified");
}

#[test]
fn a_long_shift_goes_on_with_a_plan_whose_file_is_back() {
    let d = Shift::new(&["fix"]);
    let path = d.root().join("fix/solution.py");
    let original = fs::read_to_string(&path).unwrap();
    d.enqueue("fix", false);
    fs::write(&path, format!("{original}# mine\n")).unwrap();
    thread::scope(|scope| {
        let worker = scope.spawn(|| d.run(&["work", "--for-seconds", "60"]));
        let status = || d.run(&["status"])["plans"]["fix"]["status"].take();
        wait_until(|| status() == "invalid");
        fs::write(&path, &original).unwrap();
        wait_until(|| status() == "verified");
        d.run(&["stop"]);
        verified(&worker.join().unwrap(), "fix");
    });
    assert_eq!(d.calls(), 2);
}

#[test]
fn what_a_step_has_just_passed_does_not_run_again() {
    let d = Shift::new(&["fix"]);
    let names = ["boundary", "balance", "shape"];
    for name in names {
        d.edit(&format!("fix/{name}.json"), |m| {
            let check = m["verify"][4].as_str().unwrap();
            let log = format!("open({:?}, 'a').write('{name}\\n'); ", d.root().join("ran"));
            m["verify"][4] =
                json!(check.replacen("import sys; ", &format!("import sys; {log}"), 1));
        });
    }
    d.enqueue("fix", false);
    verified(&d.run(&["work"]), "fix");
    let ran = fs::read_to_string(d.root().join("ran")).unwrap();
    // All three before the first step. Then each step has its own before and after its answer,
    // and once more those that have to stay as they are. Of the rest, one is left after the
    // first step and none after the second.
    let ran: Vec<_> = names.map(|name| ran.matches(name).count()).into();
    assert_eq!(ran, [4, 4, 3]);
}

#[test]
fn a_plan_whose_patch_was_applied_says_that_it_passed() {
    let d = Shift::new(&["fix"]);
    d.enqueue("fix", false);
    verified(&d.run(&["work"]), "fix");
    let path = d.root().join("fix/solution.py");
    let before = fs::read_to_string(&path).unwrap();
    fs::write(&path, format!("{before}# as in the patch\n")).unwrap();
    let patch = ["advance", "fix/plan.json", "--id", "fix", "--patch"];
    let said = d.refused(&patch);
    assert!(said.contains("fix passed, and its plan"), "{said}");
    assert!(
        said.contains("If you applied its patch, nothing is left to do"),
        "{said}"
    );
}

#[test]
fn changed_inputs_explain_how_to_recover_from_a_duplicate_plan_id() {
    let d = Shift::new(&["fix"]);
    d.enqueue("fix", false);
    let path = d.root().join("fix/solution.py");
    let original = fs::read_to_string(&path).unwrap();
    fs::write(path, format!("{original}# changed\n")).unwrap();
    let error = d.refused(&["advance", "fix/plan.json", "--id", "fix", "--enqueue"]);
    assert!(
        error.contains("plan ID belongs to different inputs"),
        "{error}"
    );
    assert!(
        error.contains("restore them or choose a different --id"),
        "{error}"
    );
}

#[test]
fn cancelling_a_plan_retracts_its_published_unclaimed_child() {
    let d = Shift::blocked();
    d.run(&["cancel-plan", "fix"]);
    assert_eq!(d.run(&["status", "seq-fix-1"])["status"], "cancelled");
    d.remains_cancelled("cancelled");
}

#[test]
fn a_partly_published_child_keeps_its_plan_open_until_it_can_be_read() {
    let d = Shift::blocked();
    d.edit(".spool/queue/registered/fix.json", |t| {
        t["checks"] = json!(32)
    });
    let partial = d.root().join(".spool/queue/jobs/seq-fix-2");
    fs::create_dir(&partial).unwrap();
    assert_eq!(d.run(&["cancel-plan", "fix"])["status"], "cancelled");
    assert_eq!(d.run(&["status", "seq-fix-1"])["status"], "cancelled");
    let open_count = || {
        fs::read_dir(d.root().join(".spool/queue/registered/open-v2"))
            .unwrap()
            .count()
    };
    assert_eq!(open_count(), 1);
    fs::remove_dir(&partial).unwrap();
    d.run(&["cancel-plan", "fix"]);
    assert_eq!(open_count(), 0);
    d.remains_cancelled("cancelled");
}

#[test]
fn cancelling_a_plan_with_a_damaged_registration_retracts_its_child() {
    let d = Shift::blocked();
    let file = d.root().join(".spool/queue/registered/fix.json");
    fs::write(&file, "{\"id\":").unwrap();
    assert_eq!(d.run(&["cancel-plan", "fix"])["status"], "invalid");
    assert_eq!(d.run(&["status", "seq-fix-1"])["status"], "cancelled");
    // The damaged file is kept as it was found.
    assert_eq!(fs::read_to_string(file).unwrap(), "{\"id\":");
    d.remains_cancelled("invalid");
}

#[test]
fn cancelling_an_invalid_plan_retracts_its_leftover_child() {
    let d = Shift::blocked();
    // Reproduce a crash after the plan became invalid, before its child was cancelled.
    let file = ".spool/queue/registered/fix.json";
    d.edit(file, |t| t["progress"]["status"] = json!("invalid"));
    let before = fs::read(d.root().join(file)).unwrap();
    for _ in 0..2 {
        assert_eq!(d.run(&["cancel-plan", "fix"])["status"], "invalid");
        assert_eq!(d.run(&["status", "seq-fix-1"])["status"], "cancelled");
    }
    assert_eq!(fs::read(d.root().join(file)).unwrap(), before);
    d.remains_cancelled("invalid");
}

#[test]
fn repeated_cancellation_finishes_retraction_without_rewriting_the_plan() {
    use std::os::unix::fs::MetadataExt;
    let d = Shift::blocked();
    // Reproduce a crash after the plan was cancelled, before its child was.
    let file = ".spool/queue/registered/fix.json";
    d.edit(file, |t| t["progress"]["status"] = json!("cancelled"));
    // Each save replaces the file, so a new inode counts one write.
    let inode = || fs::metadata(d.root().join(file)).unwrap().ino();
    let mut writes = 0;
    for _ in 0..3 {
        let before = inode();
        assert_eq!(d.run(&["cancel-plan", "fix"])["status"], "cancelled");
        writes += usize::from(inode() != before);
        assert_eq!(d.run(&["status", "seq-fix-1"])["status"], "cancelled");
    }
    assert_eq!(writes, 0);
    d.remains_cancelled("cancelled");
}

#[test]
fn granting_permission_after_source_drift_cannot_start_the_frozen_child() {
    let d = Shift::blocked();
    let path = d.root().join("fix/solution.py");
    let original = fs::read_to_string(&path).unwrap();
    fs::write(path, format!("{original}# PRIVATE_CHANGED\n")).unwrap();
    d.remains_cancelled("invalid");
}

#[test]
fn source_drift_after_a_publication_crash_retracts_the_blocked_child() {
    let d = Shift::blocked();
    // Reproduce a crash after publication, before the first progress update.
    d.edit(".spool/queue/registered/fix.json", |t| {
        t["progress"] = json!({"status":"queued","passed":null,"promotions":[],
            "job":null,"promoted_units":null,"units":0});
    });
    let path = d.root().join("fix/solution.py");
    let original = fs::read_to_string(&path).unwrap();
    fs::write(path, format!("{original}# PRIVATE_CHANGED\n")).unwrap();
    // The child still lacks permission, so it never reaches a claim.
    let report = d.run(&["work"]);
    assert_eq!(report["plans"]["fix"]["status"], "invalid");
    assert_eq!(report["counts"], json!({"cancelled":1}));
    d.remains_cancelled("invalid");
}

#[test]
fn restart_retracts_the_blocked_child_of_a_plan_closed_before_a_crash() {
    for closed in ["cancelled", "invalid"] {
        let d = Shift::blocked();
        // Reproduce a crash after the plan was closed, before its child was.
        d.edit(".spool/queue/registered/fix.json", |t| {
            t["progress"]["status"] = json!(closed);
        });
        // The child still lacks permission, so it never reaches a claim.
        let report = d.run(&["work"]);
        assert_eq!(report["plans"]["fix"]["status"], closed);
        assert_eq!(report["counts"], json!({"cancelled":1}));
        d.remains_cancelled(closed);
    }
}

#[test]
fn a_registration_cannot_name_the_job_of_another_plan() {
    let d = Shift::new(&["fix", "other"]);
    d.require_grant("fix/boundary.json");
    d.enqueue("fix", false);
    d.enqueue("other", false);
    let report = d.run(&["work"]);
    assert_eq!(report["counts"], json!({"blocked":1,"verified":2}));
    assert_eq!(report["plans"]["fix"]["job_status"], "blocked");
    d.edit(".spool/queue/registered/fix.json", |t| {
        t["progress"]["job"] = json!("seq-other-1");
    });
    // Neither the status nor the units of that job may show up here.
    let status = d.run(&["status"]);
    assert_eq!(status["plans"]["fix"], json!({"status":"invalid"}));
    verified(&status, "other");
    assert_eq!(d.calls(), 2);
}

#[test]
fn blocked_and_failed_plans_do_not_starve_an_independent_plan() {
    let d = Shift::new(&["blocked", "failed", "healthy"]);
    d.require_grant("blocked/boundary.json");
    d.edit("failed/boundary.json", |m| {
        m["verify"] = json!(["sh", "-c", "echo PRIVATE_REJECTION; exit 1"])
    });
    for id in ["blocked", "failed", "healthy"] {
        d.enqueue(id, false);
    }
    let report = d.run(&["work", "--jobs", "2"]);
    assert_eq!(
        report["counts"],
        json!({"blocked":1,"failed":1,"verified":2})
    );
    assert_eq!(report["plans"]["failed"]["status"], "stopped");
    assert_eq!(report["plans"]["failed"]["units"], 1);
    assert_eq!(report["plans"]["blocked"]["units"], 0);
    verified(&report, "healthy");
    assert_eq!(d.run(&["work"])["finished"], 0);
    assert_eq!(d.calls(), 3);
    let resumed = d.run(&["work", "--allow", "subscription"]);
    verified(&resumed, "blocked");
    assert_eq!(resumed["plans"]["failed"]["status"], "stopped");
    assert_eq!(d.calls(), 5);
}

#[test]
fn restart_on_either_side_of_publication_keeps_the_confirmed_generation() {
    for published in [false, true] {
        let d = Shift::new(&["fix"]);
        d.require_grant("fix/balance.json");
        d.enqueue("fix", false);
        let first = d.run(&["work"]);
        assert_eq!(first["counts"], json!({"verified":1,"blocked":1}));
        assert_eq!(d.calls(), 1);

        // Reproduce a crash after the first promotion, before the producer
        // acknowledged child two. The receipt may already have been renamed.
        // No confirmed worker receipt, verified candidate or charge is changed.
        d.edit(".spool/queue/plans/fix.json", |h| {
            assert_eq!(h["pending"], "seq-fix-2");
            h["pending"] = Value::Null;
        });
        d.edit(".spool/queue/registered/fix.json", |t| {
            t["progress"] = json!({"status":"waiting","passed":1,"promotions":[],
                "job":"seq-fix-1","promoted_units":0,"units":0});
        });
        if !published {
            fs::rename(
                d.root().join(".spool/queue/jobs/seq-fix-2"),
                d.root().join("unpublished"),
            )
            .unwrap();
        }
        let work = ["work", "--allow", "subscription"];
        let done = d.run(&work);
        verified(&done, "fix");
        assert_eq!(done["finished"], 1);
        assert_eq!(done["counts"], json!({"verified":2}));
        assert_eq!(d.run(&work)["finished"], 0);
        assert_eq!(d.calls(), 2);
    }
}

#[test]
fn a_plan_cannot_replenish_its_spent_budget_by_reregistering() {
    let d = Shift::new(&["fix"]);
    d.edit("fix/plan.json", |p| p["budget"] = json!(1));
    d.enqueue("fix", false);
    for _ in 0..2 {
        let report = d.run(&["work"]);
        let plan = &report["plans"]["fix"];
        assert_eq!(plan["status"], "budget_exhausted");
        assert_eq!(plan["promotions"], json!(["seq-fix-1"]));
        assert_eq!(plan["units"], 1);
        assert_eq!(report["counts"], json!({"verified":1}));
        d.enqueue("fix", true);
    }
    assert!(
        d.invoke(&["advance", "fix/plan.json", "--id", "fix", "--patch"], 2)
            .is_empty()
    );
    assert_eq!(d.calls(), 1);
}

#[test]
fn a_plan_waits_for_an_uncertain_child_and_then_goes_on() {
    let d = Shift::losing();
    for _ in 0..2 {
        let report = d.run(&["work", "--all-in"]);
        let plan = &report["plans"]["fix"];
        assert_eq!(plan["status"], "waiting");
        assert_eq!(plan["promotions"], json!([]));
        assert_eq!(plan["job_status"], "uncertain");
        assert_eq!(plan["units"], 1);
        assert_eq!(report["counts"], json!({"uncertain":1}));
        assert_eq!(d.run(&["status", "seq-fix-1"])["pending"], true);
        assert_eq!(d.calls(), 1);
    }
    // The agent must have ended by now, so the plan goes on by itself.
    d.time_is_up();
    fs::write(d.root().join("fix/found"), "").unwrap();
    let plan = &d.run(&["work", "--all-in"])["plans"]["fix"];
    assert_eq!(
        (&plan["status"], &plan["units"]),
        (&json!("verified"), &json!(3))
    );
    assert_eq!(d.calls(), 3);
}

#[test]
fn a_plan_goes_on_once_its_held_job_was_tried_again() {
    let d = Shift::holding();
    d.enqueue("fix", false);
    for calls in [1, 2] {
        let job = format!("seq-fix-{calls}");
        for _ in 0..2 {
            let report = d.run(&["work"]);
            let plan = &report["plans"]["fix"];
            assert_eq!(plan["status"], "stopped", "{report}");
            assert_eq!(plan["job"], json!(job));
            assert_eq!(plan["job_status"], "held");
            assert_eq!(d.calls(), calls);
        }
        fs::remove_file(d.root().join("away")).unwrap();
        d.run(&["retry", &job]);
    }
    let report = d.run(&["work"]);
    verified(&report, "fix");
    // What was paid for is checked again. No agent answers twice.
    assert_eq!(d.calls(), 2);
    let marker = d.root().join(".spool/queue/registered/open-v2/fix");
    assert!(!marker.exists());
}

#[test]
fn a_plan_that_waits_for_its_held_job_can_be_dropped() {
    let d = Shift::holding();
    d.enqueue("fix", false);
    d.run(&["work"]);
    assert_eq!(d.run(&["cancel-plan", "fix"])["status"], "cancelled");
    assert_eq!(d.run(&["status", "seq-fix-1"])["status"], "cancelled");
    let marker = d.root().join(".spool/queue/registered/open-v2/fix");
    assert!(!marker.exists());
}

#[test]
fn a_plan_goes_on_once_its_cancelled_job_is_back() {
    let d = Shift::blocked();
    d.run(&["cancel", "seq-fix-1"]);
    let work = ["work", "--allow", "subscription"];
    let report = d.run(&work);
    assert_eq!(report["plans"]["fix"]["status"], "stopped");
    assert_eq!(d.calls(), 0);
    d.run(&["retry", "seq-fix-1"]);
    verified(&d.run(&work), "fix");
    assert_eq!(d.calls(), 2);
}

#[test]
fn nobody_is_asked_again_for_the_uncertain_child_of_a_closed_plan() {
    for closed in ["cancelled", "invalid"] {
        let d = Shift::losing();
        d.run(&["work", "--all-in"]);
        if closed == "cancelled" {
            d.run(&["cancel-plan", "fix"]);
        } else {
            let ticket = |t: &mut Value| t["progress"]["status"] = json!("invalid");
            d.edit(".spool/queue/registered/fix.json", ticket);
        }
        // Its agent may still work, and the account stays taken.
        let report = d.run(&["work", "--all-in"]);
        assert_eq!(report["plans"]["fix"]["status"], closed);
        assert_eq!(report["counts"], json!({"uncertain":1}));
        d.time_is_up();
        let report = d.run(&["work", "--all-in"]);
        assert_eq!(report["counts"], json!({"cancelled":1}));
        let job = &report["jobs"][0];
        assert_eq!(
            (&job["reason"], &job["units"]),
            (&json!("plan_closed"), &json!(1))
        );
        assert_eq!(d.calls(), 1);
    }
}

#[test]
fn a_damaged_registration_cannot_resume_a_begun_child() {
    let d = Shift::losing();
    d.run(&["work", "--all-in"]);
    fs::write(
        d.root().join(".spool/queue/registered/fix.json"),
        "{\"id\":",
    )
    .unwrap();
    d.time_is_up();
    fs::write(d.root().join("fix/found"), "").unwrap();
    let report = d.run(&["work", "--all-in"]);
    assert_eq!(report["plans"]["fix"]["status"], "invalid");
    assert_eq!(report["counts"], json!({"cancelled":1}));
    let job = &report["jobs"][0];
    assert_eq!(
        (&job["reason"], &job["units"]),
        (&json!("plan_closed"), &json!(1))
    );
    assert_eq!(d.calls(), 1);
}

#[test]
fn the_paused_child_of_a_cancelled_plan_does_not_go_on_with_new_capacity() {
    let d = Shift::losing();
    let worker = d.root().join("fix/worker.py");
    let source = fs::read_to_string(&worker).unwrap();
    let paused = source
        .replace(r#""uncertain","stage":"transport""#, r#""quota_paused""#)
        .replace("sys.exit(70)", "sys.exit(75)");
    fs::write(worker, paused).unwrap();
    let report = d.run(&["work", "--all-in"]);
    assert_eq!(report["counts"], json!({"paused":1}));
    d.run(&["cancel-plan", "fix"]);
    let job = d.run(&["status", "seq-fix-1"]);
    assert_eq!(
        (&job["status"], &job["reason"]),
        (&json!("cancelled"), &json!("plan_closed"))
    );
    assert_eq!(d.calls(), 1);
}

#[test]
fn cancellation_during_classification_cannot_be_overwritten_by_the_producer() {
    let d = Shift::new(&["fix"]);
    d.gate();
    d.enqueue("fix", false);
    thread::scope(|scope| {
        let worker = scope.spawn(|| d.run(&["work"]));
        wait_until(|| d.root().join("checking").exists());
        assert_eq!(d.run(&["cancel-plan", "fix"])["status"], "cancelled");
        fs::write(d.root().join("release"), "").unwrap();
        assert_eq!(worker.join().unwrap()["jobs"], json!([]));
    });
    let again = d.run(&["work"]);
    assert_eq!(again["jobs"], json!([]));
    assert_eq!(again["plans"]["fix"]["status"], "cancelled");
    assert_eq!(d.calls(), 0);
}

#[test]
fn quota_checkpoint_resumes_on_another_account_then_promotes_the_next_generation() {
    let d = Shift::new(&["fix"]);
    let primary = d.root().join("primary.py");
    fs::write(
        &primary,
        r#"from pathlib import Path
import json, sys, time
root = Path(__file__).parent
json.load(sys.stdin)
with (root / 'calls').open('a') as f:
    print('primary', file=f)
(root / 'reserved').touch()
while not (root / 'release').exists():
    time.sleep(.02)
print('{"version":1,"status":"quota_paused"}')
sys.exit(75)
"#,
    )
    .unwrap();
    d.edit("pool.json", |p| {
        p["default"] = json!("primary");
        p["groups"]["first"] = json!({"billing":"subscription","slots":1,"limit":3});
        p["groups"]["cpu"]["billing"] = json!("credit");
        p["resources"]["primary"] = json!({"group":"first","command":["python3","-I","-S",primary],"units":1,"context_bytes":32768});
        p["actions"]["primary"] = json!({"writer":"primary"});
    });
    // The refused call takes nothing of either, but the plan tells it with the others.
    d.edit("fix/plan.json", |p| p["budget"] = json!(2));
    d.edit("fix/boundary.json", |m| m["budget"] = json!(1));
    d.enqueue("fix", false);
    let work = ["work", "--all-in", "--learn"];
    thread::scope(|scope| {
        let worker = scope.spawn(|| d.run(&work));
        wait_until(|| d.root().join("reserved").exists());
        assert_eq!(d.run(&["stop", "--checkpoint"])["checkpoint"], true);
        fs::write(d.root().join("release"), "").unwrap();
        let paused = worker.join().unwrap();
        assert_eq!(paused["counts"], json!({"paused":1}));
        assert_eq!(paused["plans"]["fix"]["units"], 1);
        assert_eq!(paused["plans"]["fix"]["job_status"], "paused");
        assert_eq!(d.calls(), 1);
    });
    let next = d.run(&work);
    assert_eq!(next["plans"]["fix"]["status"], "verified", "{next}");
    assert_eq!(next["plans"]["fix"]["passed"], 3);
    assert_eq!(next["plans"]["fix"]["units"], 3);
    assert_eq!(next["counts"], json!({"verified":2}));
    let first = d.run(&["status", "seq-fix-1"]);
    assert_eq!(first["handoffs"], 1);
    assert_eq!(first["writer"], "quick");
    assert_eq!(d.run(&work)["finished"], 0);
    assert_eq!(
        fs::read_to_string(d.root().join("calls")).unwrap(),
        "primary\ncall\ncall\n"
    );
}

#[test]
fn completed_plans_leave_the_open_index_so_work_scans_only_active_plans() {
    let plans: Vec<String> = (0..11).map(|i| format!("p{i}")).collect();
    let refs: Vec<&str> = plans.iter().map(String::as_str).collect();
    let d = Shift::new(&refs);
    for id in &refs {
        d.enqueue(id, false);
    }
    for id in &refs[..10] {
        assert_eq!(d.run(&["cancel-plan", id])["status"], "cancelled");
    }
    let open_count = || {
        fs::read_dir(d.root().join(".spool/queue/registered/open-v2"))
            .unwrap()
            .count()
    };
    assert_eq!(open_count(), 1);
    let report = d.run(&["work"]);
    verified(&report, "p10");
    assert_eq!(open_count(), 0);
    assert_eq!(d.calls(), 2);
}

#[test]
fn the_first_indexed_registration_keeps_earlier_plans_open() {
    let d = Shift::new(&["old", "new"]);
    d.enqueue("old", false);
    // A queue from before the index has registrations but no open directory.
    fs::remove_dir_all(d.root().join(".spool/queue/registered/open-v2")).unwrap();
    d.enqueue("new", false);
    let report = d.run(&["work", "--all-in"]);
    verified(&report, "old");
    verified(&report, "new");
    assert_eq!(d.calls(), 4);
}

#[test]
fn a_partial_index_from_an_earlier_build_cannot_hide_a_plan() {
    let d = Shift::new(&["old", "new"]);
    d.enqueue("old", false);
    d.enqueue("new", false);
    // The faulty build listed only the plan that made it create the index.
    let registered = d.root().join(".spool/queue/registered");
    for index in ["open", "open-v2"] {
        let _ = fs::remove_dir_all(registered.join(index));
    }
    fs::create_dir(registered.join("open")).unwrap();
    fs::write(registered.join("open/new"), "").unwrap();
    let report = d.run(&["work", "--all-in"]);
    verified(&report, "old");
    verified(&report, "new");
    assert_eq!(d.calls(), 4);
}

#[test]
fn work_retracts_the_blocked_child_of_a_damaged_registration() {
    let d = Shift::blocked();
    let file = d.root().join(".spool/queue/registered/fix.json");
    fs::write(&file, "{\"id\":").unwrap();
    // The child still lacks permission, so it never reaches a claim.
    let report = d.run(&["work"]);
    assert_eq!(report["plans"]["fix"]["status"], "invalid");
    assert_eq!(report["counts"], json!({"cancelled":1}));
    // The damaged file is kept as it was found.
    assert_eq!(fs::read_to_string(file).unwrap(), "{\"id\":");
    assert!(
        !d.root()
            .join(".spool/queue/registered/open-v2/fix")
            .exists()
    );
    d.remains_cancelled("invalid");
}

#[test]
fn cancelling_a_plan_with_a_dangling_symlink_registration_retracts_its_child() {
    let d = Shift::blocked();
    let file = d.root().join(".spool/queue/registered/fix.json");
    fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink("missing", &file).unwrap();
    assert_eq!(d.run(&["cancel-plan", "fix"])["status"], "invalid");
    assert_eq!(d.run(&["status", "seq-fix-1"])["status"], "cancelled");
    // The damaged entry is kept as it was found.
    assert!(file.symlink_metadata().unwrap().file_type().is_symlink());
    assert!(
        !d.root()
            .join(".spool/queue/registered/open-v2/fix")
            .exists()
    );
    d.remains_cancelled("invalid");
}

#[test]
fn registration_explains_how_to_recover_from_an_unrecorded_job() {
    let d = Shift::new(&["fix"]);
    fs::create_dir_all(d.root().join(".spool/queue/jobs/seq-fix-1")).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(d.root())
        .args([
            "queue",
            "advance",
            "fix/plan.json",
            "--id",
            "fix",
            "--enqueue",
        ])
        .output()
        .unwrap();
    let error = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(2), "{error}");
    assert!(
        error.contains("unrecorded job seq-fix-1 blocks registration"),
        "{error}"
    );
    assert!(
        error.contains("register again with a different --id"),
        "{error}"
    );
}

#[test]
fn registration_refuses_a_dangling_symlink_in_a_job_path() {
    let d = Shift::new(&["fix"]);
    let job = d.root().join(".spool/queue/jobs/seq-fix-1");
    fs::create_dir_all(job.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink("missing", &job).unwrap();
    let error = d.refused(&["advance", "fix/plan.json", "--id", "fix", "--enqueue"]);
    assert!(
        error.contains("unrecorded job seq-fix-1 blocks registration"),
        "{error}"
    );
    assert!(
        error.contains("register again with a different --id"),
        "{error}"
    );
}

#[test]
fn drifted_plan_leaves_the_open_index_when_claim_invalidates_it() {
    let d = Shift::blocked();
    let path = d.root().join("fix/solution.py");
    let original = fs::read_to_string(&path).unwrap();
    fs::write(path, format!("{original}# PRIVATE_CHANGED\n")).unwrap();
    let open_count = || {
        fs::read_dir(d.root().join(".spool/queue/registered/open-v2"))
            .unwrap()
            .count()
    };
    assert_eq!(open_count(), 1);
    let report = d.run(&["work", "--allow", "subscription"]);
    assert_eq!(report["counts"], json!({"cancelled":1}));
    assert_eq!(report["plans"]["fix"]["status"], "invalid");
    assert_eq!(open_count(), 0);
    assert_eq!(d.calls(), 0);
}

#[test]
fn a_check_that_broke_does_not_end_the_plan() {
    let d = Shift::new(&["fix"]);
    d.edit("fix/shape.json", |m| {
        let original = m["verify"][4].as_str().unwrap();
        let setup = "import sys\nfrom pathlib import Path\n\
            if Path(sys.argv[1], 'away').exists(): sys.exit(2)\n";
        m["verify"][4] = json!(format!("{setup}{original}"));
        m["verify"].as_array_mut().unwrap().push(json!(d.root()));
    });
    let away = d.root().join("away");
    fs::write(&away, "").unwrap();
    d.enqueue("fix", false);
    let ticket = ".spool/queue/registered/fix.json";
    for failed in [1, 1, 2] {
        if failed == 2 {
            d.edit(ticket, |t| t["progress"]["failed"][1] = json!(1));
        }
        let plan = d.run(&["work"])["plans"]["fix"].take();
        assert_eq!(
            (&plan["status"], &plan["failed"]),
            (&json!("queued"), &json!(failed))
        );
        assert!(plan["again_at"].as_u64().unwrap() > 1);
    }
    assert_eq!(d.calls(), 0);
    fs::remove_file(away).unwrap();
    d.edit(ticket, |t| t["progress"]["failed"][1] = json!(1));
    let report = d.run(&["work"]);
    verified(&report, "fix");
    assert!(report["plans"]["fix"]["again_at"].is_null(), "{report}");
}

#[test]
fn half_of_a_file_does_not_end_the_plan_that_it_belongs_to() {
    let d = Shift::blocked();
    let path = d.root().join("fix/balance.json");
    let whole = fs::read_to_string(&path).unwrap();
    fs::write(&path, &whole[..whole.len() / 2]).unwrap();
    let work = ["work", "--allow", "subscription"];
    let report = d.run(&work);
    assert_eq!(report["plans"]["fix"]["status"], "waiting", "{report}");
    assert_eq!(
        d.calls(),
        0,
        "nobody knows yet whether the plan is still the same"
    );
    fs::write(path, whole).unwrap();
    verified(&d.run(&work), "fix");
}

#[test]
fn a_plan_says_which_file_is_gone_and_goes_on_once_it_is_back() {
    let d = Shift::blocked();
    let path = d.root().join("fix/balance.json");
    let whole = fs::read_to_string(&path).unwrap();
    fs::remove_file(&path).unwrap();
    let work = ["work", "--allow", "subscription"];
    let ticket = ".spool/queue/registered/fix.json";
    for failed in [1, 1, 2] {
        if failed == 2 {
            d.edit(ticket, |t| t["progress"]["failed"][1] = json!(1));
        }
        let report = d.run(&work);
        let plan = &report["plans"]["fix"];
        assert_eq!(
            (&plan["status"], &plan["failed"]),
            (&json!("waiting"), &json!(failed)),
            "{report}"
        );
        assert!(plan["again_at"].as_u64().unwrap() > 1);
        let job = d.run(&["status", "seq-fix-1"]);
        assert_eq!(
            (&job["status"], &job["reason"]),
            (&json!("blocked"), &json!("plan_unreadable")),
            "{job}"
        );
        let why = job["why"].as_str().unwrap();
        assert!(why.contains("missing mission file balance.json"), "{why}");
    }
    assert_eq!(d.calls(), 0);
    // Who looks at the inbox now reads why nobody begins, and not only that nobody does.
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(d.root())
        .args(["--json", "inbox"])
        .output()
        .unwrap();
    let inbox: Value = serde_json::from_slice(&out.stdout).unwrap();
    let ask = &inbox["entries"][0]["ask"];
    assert_eq!(ask, "Start the agents to look at blocked jobs again?");

    // Nobody waits for the next try, because every shift looks.
    fs::write(path, whole).unwrap();
    let report = d.run(&work);
    verified(&report, "fix");
    assert!(report["plans"]["fix"]["failed"].is_null(), "{report}");
}

#[test]
fn a_symlinked_open_index_cannot_change_another_file() {
    let d = Shift::new(&["fix", "other"]);
    d.enqueue("fix", false);
    d.enqueue("other", false);
    let open = d.root().join(".spool/queue/registered/open-v2");
    let outside = d.root().join("outside");
    fs::create_dir(&outside).unwrap();
    // One plan name is present, so following the link would hide the other plan
    // and then unlink this file when that plan finished.
    fs::write(outside.join("fix"), "PRIVATE_OUTSIDE").unwrap();
    fs::remove_dir_all(&open).unwrap();
    std::os::unix::fs::symlink(&outside, &open).unwrap();
    let report = d.run(&["work", "--all-in"]);
    verified(&report, "fix");
    verified(&report, "other");
    assert_eq!(
        fs::read_to_string(outside.join("fix")).unwrap(),
        "PRIVATE_OUTSIDE"
    );
    assert_eq!(d.calls(), 4);

    let again = Shift::new(&["old", "new"]);
    again.enqueue("old", false);
    let open = again.root().join(".spool/queue/registered/open-v2");
    let outside = again.root().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("kept"), "PRIVATE_OUTSIDE").unwrap();
    fs::remove_dir_all(&open).unwrap();
    std::os::unix::fs::symlink(&outside, &open).unwrap();
    again.enqueue("new", false);
    assert!(open.symlink_metadata().unwrap().is_dir());
    assert!(!outside.join("new").exists());
    assert_eq!(
        fs::read_to_string(outside.join("kept")).unwrap(),
        "PRIVATE_OUTSIDE"
    );
}

#[test]
fn rebuilding_the_open_index_skips_completed_plans() {
    let plans: Vec<String> = (0..11).map(|i| format!("p{i}")).collect();
    let refs: Vec<&str> = plans.iter().map(String::as_str).collect();
    let d = Shift::new(&refs);
    for id in &refs[..10] {
        d.enqueue(id, false);
        d.edit(&format!(".spool/queue/registered/{id}.json"), |t| {
            t["progress"]["status"] = json!("verified");
        });
    }
    // Simulate a queue from before the open index existed.
    fs::remove_dir_all(d.root().join(".spool/queue/registered/open-v2")).unwrap();
    d.enqueue("p10", false);
    let open: Vec<String> = fs::read_dir(d.root().join(".spool/queue/registered/open-v2"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(open, vec!["p10"]);
    let next = d.run(&["work"]);
    verified(&next, "p10");
}

#[test]
fn work_indexes_a_legacy_queue_so_completed_receipts_are_not_scanned_again() {
    let plans: Vec<String> = (0..11).map(|i| format!("p{i}")).collect();
    let refs: Vec<&str> = plans.iter().map(String::as_str).collect();
    let d = Shift::new(&refs);
    d.require_grant("p10/boundary.json");
    for id in &refs {
        d.enqueue(id, false);
    }
    for id in &refs[..10] {
        d.edit(&format!(".spool/queue/registered/{id}.json"), |t| {
            t["progress"]["status"] = json!("verified");
        });
    }
    fs::remove_dir_all(d.root().join(".spool/queue/registered/open-v2")).unwrap();
    let report = d.run(&["work"]);
    assert_eq!(report["counts"], json!({"blocked":1}));
    let open: Vec<String> = fs::read_dir(d.root().join(".spool/queue/registered/open-v2"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(open.len(), 1);
    assert_eq!(open, vec!["p10"]);
    assert_eq!(d.calls(), 0);
}

#[test]
fn rebuilding_the_open_index_clears_a_leftover_staging_directory() {
    let d = Shift::new(&["old", "new"]);
    d.enqueue("old", false);
    d.edit(".spool/queue/registered/old.json", |t| {
        t["progress"]["status"] = json!("verified");
    });
    let registered = d.root().join(".spool/queue/registered");
    fs::remove_dir_all(registered.join("open-v2")).unwrap();
    // Reproduce a crash after staging an entry, before renaming open-v2.next into place.
    let staging = registered.join("open-v2.next");
    fs::create_dir(&staging).unwrap();
    fs::write(staging.join("old"), b"").unwrap();
    d.enqueue("new", false);
    let open: Vec<String> = fs::read_dir(registered.join("open-v2"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(open, vec!["new"]);
    verified(&d.run(&["work"]), "new");
}

#[test]
fn an_unreadable_registration_does_not_authorize_a_manual_producer() {
    use std::os::unix::fs::PermissionsExt;
    let d = Shift::new(&["fix"]);
    d.enqueue("fix", false);
    verified(&d.run(&["work"]), "fix");
    // The registration is there, but its directory can no longer be searched.
    let registered = d.root().join(".spool/queue/registered");
    let mode = fs::metadata(&registered).unwrap().permissions();
    fs::set_permissions(&registered, fs::Permissions::from_mode(0o600)).unwrap();
    // Root is not held back by a missing permission.
    if registered.join("fix.json").symlink_metadata().is_ok() {
        fs::set_permissions(&registered, mode).unwrap();
        return;
    }
    // The producer stops with the error instead of acting on an unread plan.
    d.invoke(&["advance", "fix/plan.json", "--id", "fix", "--patch"], 2);
    fs::set_permissions(&registered, mode).unwrap();
    assert_eq!(d.calls(), 2);
    // Once readable, the same producer is allowed as before.
    let patch = d.invoke(&["advance", "fix/plan.json", "--id", "fix", "--patch"], 0);
    assert!(patch.contains("+    return sum(costs) <= limit"));
}

#[test]
fn work_removes_an_orphan_marker_left_by_an_interrupted_registration() {
    let d = Shift::new(&["fix"]);
    d.enqueue("fix", false);
    // Reproduce a crash after writing the open marker, before saving the ticket.
    let marker = d.root().join(".spool/queue/registered/open-v2/orphan");
    fs::write(&marker, b"").unwrap();
    let report = d.run(&["work"]);
    verified(&report, "fix");
    assert!(!marker.exists());
    assert_eq!(d.calls(), 2);
}

#[test]
fn a_symlinked_registered_directory_cannot_reach_another_directory() {
    let d = Shift::new(&["fix"]);
    let outside = d.root().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("kept"), "PRIVATE_OUTSIDE").unwrap();
    let registered = d.root().join(".spool/queue/registered");
    fs::create_dir_all(registered.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&outside, &registered).unwrap();
    let error = d.refused(&["advance", "fix/plan.json", "--id", "fix", "--enqueue"]);
    assert!(
        error.contains("invalid plan registration directory"),
        "{error}"
    );
    assert!(!outside.join("fix.json").exists());
    assert!(!outside.join("open-v2").exists());
    assert_eq!(
        fs::read_to_string(outside.join("kept")).unwrap(),
        "PRIVATE_OUTSIDE"
    );
    let status = d.refused(&["status"]);
    assert!(
        status.contains("invalid plan registration directory"),
        "{status}"
    );
    let work = d.refused(&["work"]);
    assert!(
        work.contains("invalid plan registration directory"),
        "{work}"
    );
    assert_eq!(d.calls(), 0);
}

#[test]
fn a_failed_check_takes_the_stopped_plan_off_the_open_index() {
    let d = Shift::new(&["fix"]);
    d.edit("fix/boundary.json", |m| {
        m["verify"] = json!(["sh", "-c", "exit 1"])
    });
    d.enqueue("fix", false);
    let report = d.run(&["work"]);
    assert_eq!(report["plans"]["fix"]["status"], "stopped");
    assert_eq!(report["counts"], json!({"failed":1}));
    assert_eq!(
        fs::read_dir(d.root().join(".spool/queue/registered/open-v2"))
            .unwrap()
            .count(),
        0
    );
    assert_eq!(d.run(&["work"])["finished"], 0);
    assert_eq!(d.calls(), 1);
}
