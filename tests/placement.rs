//! Competing initial queue claims. Every worker is an offline test double.
#[path = "support/worker.rs"]
mod worker;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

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

    /// What a shift did, and all jobs in the order they came.
    fn work(&self, args: &[&str]) -> Value {
        let mut report = self.cli(&[&["queue", "work"], args].concat());
        report["jobs"] = self.cli(&["queue", "status", "--all"])["jobs"].take();
        report
    }

    fn drain(&self) -> Value {
        self.work(&["--jobs", "2", "--all-in", "--live", "--learn"])
    }

    /// The same, but one job after the other. Two that want one agent can begin at once, and
    /// the one that has to wait then says nothing about how long such a job takes.
    fn drain_in_turn(&self) -> Value {
        self.work(&["--jobs", "1", "--all-in", "--live", "--learn"])
    }
}

#[test]
fn a_turned_off_peer_does_not_keep_an_empty_account_waiting() {
    let mut f = Fleet::new();
    f.pool["groups"]["a"]["expires_at"] = json!(4_102_444_800_u64);
    f.pool["groups"]["b"]["expires_at"] = json!(4_102_445_100_u64);
    f.pool["resources"]["a2"] = f.pool["resources"]["a"].clone();
    f.pool["actions"]["a2"] = json!({"writer":"a2"});
    f.add("flex", &[]);
    f.submit("narrow", json!({"allow_resources":["a2"]}));
    f.cli(&["pool", "--off", "a2"]);
    let report = f.drain();
    assert_eq!(report["jobs"][0]["id"], "flex");
    assert_eq!(
        report["jobs"][0]["writer"], "a",
        "flex should take the empty account; the peer that needs it is off"
    );
    assert_eq!(f.cli(&["queue", "status", "narrow"])["status"], "blocked");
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
        assert_eq!(
            report["jobs"][0]["why"],
            "b leaves a free for a later job that needs it."
        );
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
fn nobody_counts_on_an_agent_that_cannot_take_the_next_job() {
    for why in ["off", "rests", "shared", "share"] {
        let mut f = Fleet::new();
        for part in ["groups", "resources", "actions"] {
            f.pool[part]["c"] = f.pool[part]["b"].clone();
        }
        f.pool["resources"]["c"]["group"] = json!("c");
        f.pool["actions"]["c"]["writer"] = json!("c");
        f.pool["groups"]["c"]["shared"] = json!(why == "shared");
        f.add("flex", &["a", "b"]);
        f.add("narrow", &["a", "c"]);
        match why {
            "off" => drop(f.cli(&["pool", "--off", "c"])),
            // Nobody reads its plan, so nobody can keep a part of it.
            "share" => drop(f.cli(&["pool", "--use", "c=80%"])),
            "rests" => {
                let at = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
                let rest = json!({"calls":3,"since":at - 60,"family":"fix","others":true,
                    "by":["a"],"until":at + 900,"seconds":600,"lately":[3,100]});
                let ledger = json!({"spent":{},"pending":{},"rests":{"c":rest}});
                fs::write(
                    f.dir.path().join(".spool/capacity.json"),
                    ledger.to_string(),
                )
                .unwrap();
            }
            _ => {}
        }
        let jobs = f.drain()["jobs"].take();
        let writers = [&jobs[0]["writer"], &jobs[1]["writer"]];
        assert_eq!(writers, ["b", "a"], "{why}: {jobs}");
    }
}

#[test]
fn a_peer_with_many_aliases_of_one_account_still_counts() {
    let mut f = Fleet::new();
    for i in 0..8 {
        let alias = format!("z{i}");
        f.pool["resources"][&alias] = f.pool["resources"]["a"].clone();
        f.pool["actions"][&alias] = json!({"writer":alias});
    }
    f.add("flex", &[]);
    f.submit("narrow", json!({"requires":["special"]}));
    let report = f.drain();
    assert_eq!(report["jobs"][0]["writer"], "b");
    assert_eq!(report["counts"], json!({"verified":2}));
    assert_eq!(f.cli(&["usage"])["spent"], json!({"a":1,"b":1}));
}

#[test]
fn many_aliases_of_one_account_do_not_hide_another_account_of_a_peer() {
    let mut f = wave();
    let mut routes = vec!["a", "b"];
    for alias in ["a0", "a1", "a2", "a3", "a4", "a5", "a6"] {
        f.pool["resources"][alias] = f.pool["resources"]["a"].clone();
        f.pool["actions"][alias] = json!({"writer":alias});
        routes.push(alias);
    }
    f.add("flex", &[]);
    f.add("either", &routes);
    f.add("narrow", &["a"]);
    let report = f.cli(&["queue", "work", "--jobs", "3", "--live", "--all-in"]);
    assert_eq!(report["jobs"][0]["writer"], "c");
    assert_eq!(report["counts"], json!({"verified":3}));
    assert_eq!(f.cli(&["usage"])["spent"], json!({"a":1,"b":1,"c":1}));
}

#[test]
fn many_aliases_of_one_account_do_not_hide_another_first_writer() {
    let mut f = Fleet::new();
    for i in 0..8 {
        let alias = format!("a{i}");
        f.pool["resources"][&alias] = f.pool["resources"]["a"].clone();
        f.pool["actions"][&alias] = json!({"writer":alias});
    }
    f.add("flex", &[]);
    f.submit("narrow", json!({"requires":["special"]}));
    let report = f.drain();
    assert_eq!(report["jobs"][0]["writer"], "b");
    assert_eq!(report["counts"], json!({"verified":2}));
    assert_eq!(f.cli(&["usage"])["spent"], json!({"a":1,"b":1}));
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
            f.work(&["--all-in", "--jobs", "1"])
        } else if case == "ordinary" {
            f.work(&["--jobs", "2", "--allow", "subscription"])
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
    let train = [("a", 1), ("b", 5)];
    for (name, jobs) in train {
        f.pool["groups"][name]["limit"] = json!(jobs + 1);
    }
    for (name, jobs) in train {
        for n in 0..jobs {
            f.add(&format!("train{n}{name}"), &[name]);
        }
    }
    assert_eq!(f.drain()["finished"], 6);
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
    let completed = f.drain_in_turn();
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

#[test]
fn forecast_reports_a_verified_record_with_contradictory_times() {
    let mut f = Fleet::new();
    f.pool["groups"]["a"]["limit"] = json!(20);
    for job in ["one", "two", "three"] {
        f.add(job, &["a"]);
    }
    assert_eq!(f.drain_in_turn()["counts"], json!({"verified":3}));
    let args = ["plan", "m.json", "--forecast", "--all-in", "--live"];
    assert_eq!(f.cli(&args)["forecast"]["unreadable"], 0);
    assert!(f.cli(&args)["forecast"].get("next").is_none());
    // Other permissions make a run incomparable, not damaged.
    assert_eq!(f.cli(&args[..4])["forecast"]["unreadable"], 0);
    let record = f.dir.path().join(".spool/runs/q-two/record.json");
    let mut data: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    data["events"][1]["at"] = json!(0);
    fs::write(&record, data.to_string()).unwrap();
    let plan = f.cli(&args);
    assert_eq!(plan["forecast"]["actions"]["a"]["verified"], 2);
    // The count alone does not say which job to look at.
    let next = plan["forecast"]["next"].as_str().unwrap();
    assert!(next.contains("saved jobs: two. Inspect"), "{next}");
    assert!(next.contains("spool queue status ID"), "{next}");
    assert_eq!(plan["forecast"]["unreadable"], 1);
    assert_eq!(f.cli(&args[..4])["forecast"]["unreadable"], 0);
    // Losing the plan event must not pass for other permissions.
    data["events"].as_array_mut().unwrap().remove(0);
    fs::write(&record, data.to_string()).unwrap();
    assert_eq!(f.cli(&args)["forecast"]["unreadable"], 1);
    assert_eq!(f.cli(&args[..4])["forecast"]["unreadable"], 0);
}

#[test]
fn forecast_rejects_a_run_that_starts_before_its_job_was_submitted() {
    let mut f = Fleet::new();
    f.pool["groups"]["a"]["limit"] = json!(20);
    for job in ["one", "two", "three"] {
        f.add(job, &["a"]);
    }
    assert_eq!(f.drain_in_turn()["counts"], json!({"verified":3}));
    let args = ["plan", "m.json", "--forecast", "--all-in", "--live"];
    let plan = f.cli(&args);
    assert_eq!(plan["forecast"]["actions"]["a"]["verified"], 3);
    assert_eq!(plan["forecast"]["unreadable"], 0);
    // The events stay in order, so only the submission time exposes this.
    let record = f.dir.path().join(".spool/runs/q-two/record.json");
    let mut data: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    data["events"][0]["at"] = json!(0);
    fs::write(&record, data.to_string()).unwrap();
    let plan = f.cli(&args);
    assert_eq!(plan["forecast"]["actions"]["a"]["verified"], 2);
    assert_eq!(plan["forecast"]["unreadable"], 1);
    let next = plan["forecast"]["next"].as_str().unwrap();
    assert!(next.contains("saved jobs: two. Inspect"), "{next}");
}

#[test]
fn forecast_does_not_read_a_run_through_a_symlink() {
    let mut f = Fleet::new();
    f.pool["groups"]["a"]["limit"] = json!(20);
    for job in ["one", "two", "three"] {
        f.add(job, &["a"]);
    }
    assert_eq!(f.drain_in_turn()["counts"], json!({"verified":3}));
    let args = ["plan", "m.json", "--forecast", "--all-in", "--live"];
    let before = f.cli(&args);
    assert_eq!(before["forecast"]["actions"]["a"]["verified"], 3);
    assert_eq!(before["forecast"]["unreadable"], 0);
    let root = f.dir.path();
    let run = root.join(".spool/runs/q-two");
    let outside = root.join("outside-two");
    fs::rename(&run, &outside).unwrap();
    std::os::unix::fs::symlink(&outside, &run).unwrap();
    let plan = f.cli(&args);
    assert_eq!(plan["forecast"]["actions"]["a"]["verified"], 2);
    assert_eq!(plan["forecast"]["unreadable"], 1);
    let next = plan["forecast"]["next"].as_str().unwrap();
    assert!(next.contains("saved jobs: two. Inspect"), "{next}");
}

#[test]
fn forecast_does_not_read_a_hard_linked_file() {
    let mut f = Fleet::new();
    f.pool["groups"]["a"]["limit"] = json!(20);
    for job in ["one", "two", "three"] {
        f.add(job, &["a"]);
    }
    assert_eq!(f.drain_in_turn()["counts"], json!({"verified":3}));
    let args = ["plan", "m.json", "--forecast", "--all-in", "--live"];
    let before = f.cli(&args);
    assert_eq!(before["forecast"]["actions"]["a"]["verified"], 3);
    assert_eq!(before["forecast"]["unreadable"], 0);
    let root = f.dir.path();
    let record = root.join(".spool/runs/q-two/record.json");
    let outside = root.join("outside-record.json");
    fs::hard_link(&record, &outside).unwrap();
    let plan = f.cli(&args);
    assert_eq!(plan["forecast"]["actions"]["a"]["verified"], 2);
    assert_eq!(plan["forecast"]["unreadable"], 1);
    let next = plan["forecast"]["next"].as_str().unwrap();
    assert!(next.contains("saved jobs: two. Inspect"), "{next}");
    fs::remove_file(&outside).unwrap();
    let mission = root.join(".spool/queue/jobs/two/mission.json");
    let outside_mission = root.join("outside-mission.json");
    fs::hard_link(&mission, &outside_mission).unwrap();
    let plan = f.cli(&args);
    assert_eq!(plan["forecast"]["actions"]["a"]["verified"], 2);
    assert_eq!(plan["forecast"]["unreadable"], 1);
    let next = plan["forecast"]["next"].as_str().unwrap();
    assert!(next.contains("saved jobs: two. Inspect"), "{next}");
}

#[test]
fn a_later_failure_does_not_hide_a_verified_duration() {
    let mut f = Fleet::new();
    f.pool["groups"]["a"]["limit"] = json!(20);
    for job in ["one", "two", "three"] {
        f.add(job, &["a"]);
    }
    assert_eq!(f.drain_in_turn()["counts"], json!({"verified":3}));
    fs::write(f.dir.path().join("bad"), "").unwrap();
    f.submit("again", json!({"goal":"one","allow_resources":["a"]}));
    f.drain_in_turn();
    assert_eq!(f.cli(&["queue", "status", "again"])["status"], "failed");
    let plan = f.cli(&["plan", "m.json", "--forecast", "--all-in", "--live"]);
    let action = &plan["forecast"]["actions"]["a"];
    assert_eq!(action["tasks"], 3);
    assert_eq!(action["verified"], 3);
    assert!(action["verified_p90_seconds"].as_u64().unwrap() >= 1);
}

#[test]
fn forecast_does_not_read_older_repeats_of_a_timed_repair() {
    let mut f = Fleet::new();
    f.pool["groups"]["a"]["limit"] = json!(20);
    let jobs = ["first", "second", "third", "newest"];
    for job in jobs {
        f.submit(job, json!({"goal":"one","allow_resources":["a"]}));
        f.drain_in_turn();
        assert_eq!(f.cli(&["queue", "status", job])["status"], "verified");
    }
    // Every contradictory record that is read adds one to the unreadable count.
    let damage = |job: &str| {
        let record = f
            .dir
            .path()
            .join(format!(".spool/runs/q-{job}/record.json"));
        let mut data: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
        data["events"][1]["at"] = json!(0);
        fs::write(&record, data.to_string()).unwrap();
    };
    for job in &jobs[..3] {
        damage(job);
    }
    let args = ["plan", "m.json", "--forecast", "--all-in", "--live"];
    let plan = f.cli(&args);
    assert_eq!(plan["forecast"]["actions"]["a"]["tasks"], 1);
    assert_eq!(plan["forecast"]["actions"]["a"]["verified"], 1);
    assert_eq!(plan["forecast"]["unreadable"], 0);
    // Without a usable newest run, the older ones are still needed.
    damage(jobs[3]);
    assert_eq!(f.cli(&args)["forecast"]["unreadable"], 4);
}

#[test]
fn forecast_reads_a_repeated_input_of_another_family_once() {
    let mut f = Fleet::new();
    f.pool["groups"]["a"]["limit"] = json!(20);
    f.submit("mine", json!({"goal":"one","allow_resources":["a"]}));
    f.drain_in_turn();
    let jobs = ["first", "second", "newest"];
    for job in jobs {
        f.submit(
            job,
            json!({"goal":"one","family":"other","allow_resources":["a"]}),
        );
        f.drain_in_turn();
        assert_eq!(f.cli(&["queue", "status", job])["status"], "verified");
    }
    // Plan for the first family again. This job stays queued.
    f.submit("later", json!({"goal":"one","allow_resources":["a"]}));
    // Every missing mission that is read adds one to the unreadable count.
    let damage = |job: &str| {
        let path = format!(".spool/queue/jobs/{job}/mission.json");
        fs::remove_file(f.dir.path().join(path)).unwrap();
    };
    for job in &jobs[..2] {
        damage(job);
    }
    let args = ["plan", "m.json", "--forecast", "--all-in", "--live"];
    let plan = f.cli(&args);
    assert_eq!(plan["forecast"]["unreadable"], 0);
    // The same goal in this family is another input and still counts.
    assert_eq!(plan["forecast"]["actions"]["a"]["tasks"], 1);
    assert_eq!(plan["forecast"]["actions"]["a"]["verified"], 1);
    // Without a readable newest mission, the older ones are still needed.
    damage(jobs[2]);
    assert_eq!(f.cli(&args)["forecast"]["unreadable"], 3);
}

#[test]
fn forecast_reads_a_repeated_input_of_this_family_once_across_actions() {
    let mut f = Fleet::new();
    let mut actions = Vec::new();
    for i in 0..10 {
        let name = format!("a{i}");
        f.pool["groups"][&name] = f.pool["groups"]["a"].clone();
        f.pool["resources"][&name] = f.pool["resources"]["a"].clone();
        f.pool["resources"][&name]["group"] = json!(&name);
        f.pool["actions"][&name] = json!({"writer":&name});
        actions.push(name);
    }
    let mut jobs = Vec::new();
    for i in 0..10 {
        let job = format!("job{i}");
        f.submit(&job, json!({"goal":"one","allow_resources":actions}));
        f.drain_in_turn();
        assert_eq!(f.cli(&["queue", "status", &job])["status"], "verified");
        jobs.push(job);
    }
    fs::remove_file(f.dir.path().join(".spool/capacity.json")).unwrap();
    // Every missing mission that is read adds one to the unreadable count.
    let damage = |job: &str| {
        let path = format!(".spool/queue/jobs/{job}/mission.json");
        fs::remove_file(f.dir.path().join(path)).unwrap();
    };
    for job in &jobs[..9] {
        damage(job);
    }
    let args = ["plan", "m.json", "--forecast", "--all-in", "--live"];
    let plan = f.cli(&args);
    assert_eq!(plan["forecast"]["unreadable"], 0);
    for action in &actions {
        assert_eq!(plan["forecast"]["actions"][action]["tasks"], 1);
        assert_eq!(plan["forecast"]["actions"][action]["verified"], 1);
    }
    // Without a readable newest mission, the older ones are still needed.
    damage(&jobs[9]);
    assert_eq!(f.cli(&args)["forecast"]["unreadable"], 10);
}

#[test]
fn forecast_reports_a_failed_check_with_contradictory_times() {
    let mut f = Fleet::new();
    f.pool["groups"]["a"]["limit"] = json!(20);
    f.add("one", &["a"]);
    assert_eq!(f.drain_in_turn()["counts"], json!({"verified":1}));
    fs::write(f.dir.path().join("bad"), "").unwrap();
    f.add("two", &["a"]);
    f.drain_in_turn();
    assert_eq!(f.cli(&["queue", "status", "two"])["status"], "failed");
    let args = ["plan", "m.json", "--forecast", "--all-in", "--live"];
    let plan = f.cli(&args);
    assert_eq!(plan["forecast"]["actions"]["a"]["tasks"], 2);
    assert_eq!(plan["forecast"]["unreadable"], 0);
    let record = f.dir.path().join(".spool/runs/q-two/record.json");
    let mut data: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    data["events"][1]["at"] = json!(0);
    fs::write(&record, data.to_string()).unwrap();
    let plan = f.cli(&args);
    assert_eq!(plan["forecast"]["actions"]["a"]["tasks"], 1);
    assert_eq!(plan["forecast"]["actions"]["a"]["verified"], 1);
    assert_eq!(plan["forecast"]["unreadable"], 1);
    // Other permissions still make the run incomparable, not damaged.
    assert_eq!(f.cli(&args[..4])["forecast"]["unreadable"], 0);
}

#[test]
fn forecast_counts_a_failed_input_that_ended_before_its_check() {
    let mut f = Fleet::new();
    f.pool["groups"]["a"]["limit"] = json!(20);
    f.add("one", &["a"]);
    assert_eq!(f.drain_in_turn()["counts"], json!({"verified":1}));
    fs::write(f.dir.path().join("bad"), "").unwrap();
    f.add("two", &["a"]);
    f.drain_in_turn();
    assert_eq!(f.cli(&["queue", "status", "two"])["status"], "failed");
    let args = ["plan", "m.json", "--forecast", "--all-in", "--live"];
    assert_eq!(f.cli(&args)["forecast"]["actions"]["a"]["tasks"], 2);
    let record = f.dir.path().join(".spool/runs/q-two/record.json");
    let mut data: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    let check = data["events"]
        .as_array()
        .unwrap()
        .iter()
        .position(|event| event["event"] == "check")
        .unwrap();
    data["events"].as_array_mut().unwrap().truncate(check);
    fs::write(&record, data.to_string()).unwrap();
    let plan = f.cli(&args);
    assert_eq!(plan["forecast"]["actions"]["a"]["tasks"], 2);
    assert_eq!(plan["forecast"]["actions"]["a"]["verified"], 1);
    assert_eq!(plan["forecast"]["unreadable"], 0);
}

#[test]
fn forecast_reports_a_damaged_failed_run_that_ended_before_its_check() {
    let mut f = Fleet::new();
    f.pool["groups"]["a"]["limit"] = json!(20);
    fs::write(f.dir.path().join("bad"), "").unwrap();
    f.add("two", &["a"]);
    f.drain_in_turn();
    assert_eq!(f.cli(&["queue", "status", "two"])["status"], "failed");
    let args = ["plan", "m.json", "--forecast", "--all-in", "--live"];
    assert_eq!(f.cli(&args)["forecast"]["unreadable"], 0);
    let record = f.dir.path().join(".spool/runs/q-two/record.json");
    let mut data: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    let check = data["events"]
        .as_array()
        .unwrap()
        .iter()
        .position(|event| event["event"] == "check")
        .unwrap();
    let events = data["events"].as_array_mut().unwrap();
    events.truncate(check);
    events[0]["at"] = json!(0);
    fs::write(&record, data.to_string()).unwrap();
    let plan = f.cli(&args);
    assert_eq!(plan["forecast"]["actions"]["a"]["tasks"], 0);
    assert_eq!(plan["forecast"]["unreadable"], 1);
    let next = plan["forecast"]["next"].as_str().unwrap();
    assert!(next.contains("saved jobs: two. Inspect"), "{next}");
    // Other permissions still make the run incomparable, not damaged.
    assert_eq!(f.cli(&args[..4])["forecast"]["unreadable"], 0);
}

#[test]
fn forecast_reports_a_failed_job_whose_saved_check_passed() {
    let mut f = Fleet::new();
    f.pool["groups"]["a"]["limit"] = json!(20);
    fs::write(f.dir.path().join("bad"), "").unwrap();
    f.add("two", &["a"]);
    f.drain_in_turn();
    assert_eq!(f.cli(&["queue", "status", "two"])["status"], "failed");
    let args = ["plan", "m.json", "--forecast", "--all-in", "--live"];
    assert_eq!(f.cli(&args)["forecast"]["unreadable"], 0);
    // The queue and the record now disagree about the same check.
    let record = f.dir.path().join(".spool/runs/q-two/record.json");
    let mut data: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    let last = data["events"].as_array_mut().unwrap().last_mut().unwrap();
    assert_eq!(last["event"], "check");
    last["detail"]["passed"] = json!(true);
    fs::write(&record, data.to_string()).unwrap();
    let plan = f.cli(&args);
    assert_eq!(plan["forecast"]["actions"]["a"]["tasks"], 0);
    assert_eq!(plan["forecast"]["unreadable"], 1);
    let next = plan["forecast"]["next"].as_str().unwrap();
    assert!(next.contains("saved jobs: two. Inspect"), "{next}");
    // Other permissions still make the run incomparable, not damaged.
    assert_eq!(f.cli(&args[..4])["forecast"]["unreadable"], 0);
}

#[test]
fn forecast_reports_a_failed_check_with_a_trailing_event() {
    let mut f = Fleet::new();
    f.pool["groups"]["a"]["limit"] = json!(20);
    fs::write(f.dir.path().join("bad"), "").unwrap();
    f.add("two", &["a"]);
    f.drain_in_turn();
    assert_eq!(f.cli(&["queue", "status", "two"])["status"], "failed");
    let args = ["plan", "m.json", "--forecast", "--all-in", "--live"];
    assert_eq!(f.cli(&args)["forecast"]["unreadable"], 0);
    let record = f.dir.path().join(".spool/runs/q-two/record.json");
    let mut data: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    let events = data["events"].as_array_mut().unwrap();
    let mut extra = events[0].clone();
    extra["seq"] = json!(events.len());
    events.push(extra);
    fs::write(&record, data.to_string()).unwrap();
    let plan = f.cli(&args);
    assert_eq!(plan["forecast"]["actions"]["a"]["tasks"], 0);
    assert_eq!(plan["forecast"]["unreadable"], 1);
    let next = plan["forecast"]["next"].as_str().unwrap();
    assert!(next.contains("saved jobs: two. Inspect"), "{next}");
    // Other permissions still make the run incomparable, not damaged.
    assert_eq!(f.cli(&args[..4])["forecast"]["unreadable"], 0);
}

#[test]
fn forecast_reports_an_unanswered_job_with_a_failed_check() {
    let mut f = Fleet::new();
    f.pool["groups"]["a"]["limit"] = json!(20);
    fs::write(f.dir.path().join("bad"), "").unwrap();
    f.add("two", &["a"]);
    f.drain_in_turn();
    assert_eq!(f.cli(&["queue", "status", "two"])["status"], "failed");
    let args = ["plan", "m.json", "--forecast", "--all-in", "--live"];
    assert_eq!(f.cli(&args)["forecast"]["actions"]["a"]["tasks"], 1);
    assert_eq!(f.cli(&args)["forecast"]["unreadable"], 0);
    // The queue says the run went unanswered, while its record has a failed check.
    let job_dir = f.dir.path().join(".spool/queue/jobs/two");
    let mut updated = false;
    for entry in fs::read_dir(&job_dir).unwrap() {
        let path = entry.unwrap().path();
        if path.file_name().is_some_and(|name| name != "mission.json")
            && path.is_file()
            && let Ok(mut data) = serde_json::from_slice::<Value>(&fs::read(&path).unwrap())
            && data.get("status") == Some(&json!("failed"))
        {
            data["status"] = json!("unanswered");
            fs::write(&path, data.to_string()).unwrap();
            updated = true;
        }
    }
    assert!(updated);
    assert_eq!(f.cli(&["queue", "status", "two"])["status"], "unanswered");
    let plan = f.cli(&args);
    assert_eq!(plan["forecast"]["actions"]["a"]["tasks"], 0);
    assert_eq!(plan["forecast"]["unreadable"], 1);
    let next = plan["forecast"]["next"].as_str().unwrap();
    assert!(next.contains("saved jobs: two. Inspect"), "{next}");
    // Other permissions still make the run incomparable, not damaged.
    assert_eq!(f.cli(&args[..4])["forecast"]["unreadable"], 0);
}

#[test]
fn forecast_names_only_a_few_of_many_damaged_jobs() {
    let mut f = Fleet::new();
    f.pool["groups"]["a"]["limit"] = json!(40);
    let jobs: Vec<_> = (0..30).map(|i| format!("job{i}")).collect();
    for job in &jobs {
        f.add(job, &["a"]);
    }
    assert_eq!(f.drain_in_turn()["counts"], json!({"verified":30}));
    for job in &jobs {
        let path = format!(".spool/queue/jobs/{job}/mission.json");
        fs::remove_file(f.dir.path().join(path)).unwrap();
    }
    let plan = f.cli(&["plan", "m.json", "--forecast", "--all-in", "--live"]);
    assert_eq!(plan["forecast"]["unreadable"], 30);
    let next = plan["forecast"]["next"].as_str().unwrap();
    let (_, rest) = next.split_once("saved jobs: ").unwrap();
    let (named, _) = rest.split_once(". Inspect").unwrap();
    assert_eq!(named.split(", ").count(), 3, "{next}");
    assert!(named.ends_with(" and 27 more"), "{next}");
}

#[test]
fn forecast_explains_unreadable_queue_entries() {
    let f = Fleet::new();
    f.add("broken", &["a"]);
    let job_dir = f.dir.path().join(".spool/queue/jobs/broken");
    for entry in fs::read_dir(&job_dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            fs::write(path, "{").unwrap();
        }
    }
    let args = ["plan", "m.json", "--forecast", "--all-in", "--live"];
    let plan = f.cli(&args);
    assert_eq!(plan["forecast"]["unreadable"], 1);
    let next = plan["forecast"]["next"].as_str().unwrap();
    assert!(next.contains("spool queue status --all"), "{next}");
}

#[test]
fn forecast_explains_when_no_standby_group_can_take_over() {
    let mut f = Fleet::new();
    f.pool["resources"]["b"]["group"] = json!("a");
    f.add("one", &[]);
    let plan = f.cli(&["plan", "m.json", "--forecast", "--all-in", "--live"]);
    let handoff = &plan["forecast"]["handoff"];
    assert_eq!(handoff["eligible_groups"], json!([]));
    let next = handoff["next"].as_str().unwrap();
    assert!(next.contains("No independent group"), "{next}");
    assert!(next.contains("spool plan"), "{next}");
}

#[test]
fn forecast_explains_when_no_standby_actions_are_available() {
    let f = Fleet::new();
    f.add("one", &["a"]);
    let plan = f.cli(&["plan", "m.json", "--forecast", "--all-in", "--live"]);
    let handoff = &plan["forecast"]["handoff"];
    assert_eq!(handoff["eligible_groups"], json!([]));
    assert_eq!(handoff["alternatives"], json!({}));
    let next = handoff["next"].as_str().unwrap();
    assert!(next.contains("No independent group"), "{next}");
    assert!(!next.contains("alternatives"), "{next}");
    assert!(next.contains("excluded"), "{next}");
    assert!(next.contains("spool plan"), "{next}");
}

#[test]
fn a_peer_with_a_pricier_alias_and_a_spent_route_still_covers_a_deadline() {
    let mut f = wave();
    f.pool["groups"]["a"]["expires_at"] = json!(4_102_444_800_u64);
    f.pool["groups"]["b"]["expires_at"] = json!(4_102_445_100_u64);
    f.pool["groups"]["a"]["limit"] = json!(2);
    f.pool["resources"]["dear"] = f.pool["resources"]["a"].clone();
    f.pool["resources"]["dear"]["units"] = json!(2);
    f.pool["resources"]["dear"]["command"][4] = json!("dear");
    f.pool["actions"]["dear"] = json!({"writer":"dear"});
    let args = ["--jobs", "2", "--all-in", "--live"];
    f.add("use", &["c"]);
    f.work(&args);
    assert_eq!(f.cli(&["queue", "status", "use"])["status"], "verified");
    f.submit("flex", json!({"budget":2}));
    f.submit("narrow", json!({"allow_resources":["dear","c"],"budget":2}));
    f.work(&args);
    for (id, writer) in [("flex", "b"), ("narrow", "dear")] {
        let job = f.cli(&["queue", "status", id]);
        assert_eq!(job["status"], "verified", "{id}");
        assert_eq!(job["writer"], writer, "{id}");
    }
    assert_eq!(f.cli(&["usage"])["spent"], json!({"a":2,"b":1,"c":1}));
}

fn wave() -> Fleet {
    let mut f = Fleet::new();
    for key in ["c", "d"] {
        f.pool["groups"][key] = f.pool["groups"]["a"].clone();
        f.pool["resources"][key] = f.pool["resources"]["a"].clone();
        f.pool["resources"][key]["group"] = json!(key);
        f.pool["resources"][key]["command"][4] = json!(key);
        f.pool["actions"][key] = json!({"writer":key});
    }
    f
}

#[test]
fn independently_checked_counterexamples_fit_as_a_wave() {
    let examples: Value =
        serde_json::from_str(include_str!("../examples/discover/placements.json")).unwrap();
    for (case, masks) in examples.as_object().unwrap() {
        let mut f = wave();
        let jobs = masks.as_array().unwrap();
        if case == "alias" {
            f.pool["resources"]["d"]["group"] = json!("a");
        }
        let end = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 3600;
        for group in f.pool["groups"].as_object_mut().unwrap().values_mut() {
            group["expires_at"] = json!(end);
        }
        if case == "shared" {
            f.pool["windows"] = json!({"cap":{"kind":"rolling","seconds":7200,"limit":1}});
            for name in ["a", "c"] {
                f.pool["groups"][name]["windows"] = json!(["cap"]);
            }
        }
        for (i, mask) in jobs.iter().enumerate() {
            let allow: Vec<_> = ["a", "b", "c", "d"]
                .into_iter()
                .enumerate()
                .filter_map(|(n, k)| (mask.as_u64().unwrap() & (1 << n) != 0).then_some(k))
                .collect();
            f.add(&format!("repair-{i}"), &allow);
        }
        let args = [
            "queue", "work", "--jobs", "4", "--live", "--all-in", "--learn",
        ];
        let report = f.cli(&args);
        assert_eq!(report["counts"], json!({"verified":jobs.len()}), "{case}");
        assert_eq!(report["units"], jobs.len());
        let plan = fs::read(f.dir.path().join(".spool/runs/q-repair-0/record.json")).unwrap();
        let record: Value = serde_json::from_slice(&plan).unwrap();
        let why = &record["events"][0]["detail"]["placement"];
        assert_eq!(why["initial_action"], "a", "{case}");
        assert_eq!(why["projected_jobs"], jobs.len(), "{case}");
        assert_eq!(why["state_limit_reached"], false);
        assert!(!why.to_string().contains("repair-"));
        let snapshot = f.cli(&["usage"]);
        assert_eq!(snapshot["pending"], json!({}));
        assert!(
            snapshot["spent"]
                .as_object()
                .unwrap()
                .values()
                .all(|v| *v == 1)
        );
        if case == "shared" {
            assert_eq!(snapshot["windows"]["cap"]["remaining"], 0);
        }
        assert_eq!(f.cli(&args)["finished"], 0);
        assert_eq!(snapshot["spent"], f.cli(&["usage"])["spent"]);
        assert_eq!(
            fs::read_to_string(f.dir.path().join("calls"))
                .unwrap()
                .lines()
                .count(),
            jobs.len()
        );
    }
}

#[test]
fn earlier_peers_take_precedence_when_the_whole_wave_cannot_fit() {
    let f = wave();
    f.add("first", &["a", "b", "c"]);
    f.add("narrow", &["a"]);
    f.add("next", &["b"]);
    f.add("last", &["c"]);
    let report = f.work(&["--jobs", "4", "--live", "--all-in"]);
    assert_eq!(report["jobs"][0]["writer"], "c");
    assert_eq!(report["jobs"][1]["writer"], "a");
    assert_eq!(report["jobs"][2]["writer"], "b");
    assert_eq!(report["jobs"][3]["status"], "blocked");
    assert_eq!(report["units"], 3);
}

#[test]
fn a_leftover_plan_cannot_widen_who_may_take_a_job() {
    for (writer, allow, conflict) in [
        ("a", vec!["a"], false),
        ("b", vec!["a"], true),
        ("b", vec![], true),
    ] {
        let mut f = Fleet::new();
        if allow.is_empty() {
            // The mission allows this writer, but its budget does not.
            f.pool["resources"]["b"]["units"] = json!(2);
            f.pool["groups"]["b"]["limit"] = json!(2);
        }
        let root = f.dir.path();
        // The check passes at once, so the first drain leaves an unspent plan.
        f.submit(
            "private",
            json!({"allow_resources":allow,"verify":["sh","-c","grep -qx broken code"]}),
        );
        let copied = Command::new("cp")
            .current_dir(root)
            .args(["-Rp", ".spool", "unclaimed"])
            .status()
            .unwrap();
        assert!(copied.success());
        assert_eq!(f.drain()["counts"], json!({"already_passing":1}));
        // Go back to the moment between saving the plan and claiming the job.
        fs::rename(root.join(".spool"), root.join("used")).unwrap();
        fs::rename(root.join("unclaimed"), root.join(".spool")).unwrap();
        fs::create_dir_all(root.join(".spool/runs")).unwrap();
        let run = root.join(".spool/runs/q-private");
        fs::rename(root.join("used/runs/q-private"), &run).unwrap();
        let record = run.join("record.json");
        let mut data: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
        data["status"] = json!("running");
        data["events"].as_array_mut().unwrap().truncate(1);
        data["action"] = json!(writer);
        data["events"][0]["detail"]["action"] = json!(writer);
        fs::write(&record, data.to_string()).unwrap();
        f.drain();
        let job = f.cli(&["queue", "status", "private"]);
        assert_eq!(
            job.to_string().contains("run_conflict"),
            conflict,
            "{writer} {job}"
        );
        assert!(!root.join("calls").exists());
    }
}

/// A shift that goes on until it is stopped.
struct Shift<'a> {
    root: &'a Path,
    child: Child,
}

impl<'a> Shift<'a> {
    fn new(root: &'a Path, more: &[&str]) -> Self {
        let child = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(root)
            .args(["queue", "work", "--all-in", "--live"])
            .args(["--for-seconds", "600"])
            .args(more)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        Self { root, child }
    }

    fn until(&mut self, what: &str, done: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(120);
        while !done() {
            assert!(self.child.try_wait().unwrap().is_none(), "ended: {what}");
            assert!(Instant::now() < end, "{what}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn verified(&mut self, id: &str) {
        let record = self.root.join(format!(".spool/runs/q-{id}/record.json"));
        self.until(id, || {
            let raw = fs::read(&record).unwrap_or_default();
            serde_json::from_slice::<Value>(&raw).is_ok_and(|data| data["status"] == "verified")
        });
    }

    /// Whether it takes nothing for a while.
    fn rests(&mut self) {
        let calls = || fs::read_to_string(self.root.join("calls")).unwrap_or_default();
        let before = calls();
        thread::sleep(Duration::from_millis(1500));
        assert_eq!(calls(), before);
        assert!(self.child.try_wait().unwrap().is_none(), "ended");
    }

    fn stop(self) -> Value {
        let mut stop = Command::new(env!("CARGO_BIN_EXE_spool"));
        stop.current_dir(self.root).args(["queue", "stop"]);
        assert!(stop.output().unwrap().status.success());
        let out = self.child.wait_with_output().unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    }
}

#[test]
fn a_shift_takes_up_each_edit_of_its_pool_while_a_job_runs() {
    let mut f = Fleet::new();
    let root = f.dir.path().to_path_buf();
    let calls = || fs::read_to_string(root.join("calls")).unwrap_or_default();
    let script = WORKER.replace(
        "bad = ",
        "import time\nwhile job == 'slow' and not (root/'go').exists(): time.sleep(.02)\nbad = ",
    );
    for file in ["worker.py", "kit.py"] {
        fs::write(root.join(file), &script).unwrap();
    }
    for account in ["a", "b"] {
        f.pool["groups"][account]["limit"] = json!(9);
    }
    f.submit(
        "slow",
        json!({"allow_resources":["a"],"timeout_ms":120_000}),
    );
    let mut shift = Shift::new(&root, &[]);
    shift.until("slow", || calls().contains("slow=a"));

    // More places: the only one of this account is taken.
    f.pool["groups"]["a"]["slots"] = json!(2);
    f.add("beside", &["a"]);
    shift.verified("beside");

    // The worker moved.
    f.pool["resources"]["b"]["command"] = worker::command(&root.join("kit.py"), &["moved"]);
    f.add("kit", &["b"]);
    shift.verified("kit");
    assert!(calls().contains("=moved"), "{}", calls());

    // One more account.
    for part in ["resources", "groups", "actions"] {
        f.pool[part]["new"] = f.pool[part]["b"].clone();
    }
    f.pool["resources"]["new"]["group"] = json!("new");
    f.pool["actions"]["new"]["writer"] = json!("new");
    f.add("more", &["new"]);
    shift.verified("more");

    // The account of the job that runs is gone. It goes on as it began.
    f.pool["default"] = json!("b");
    for part in ["resources", "groups", "actions"] {
        f.pool[part].as_object_mut().unwrap().remove("a");
    }
    f.add("late", &[]);
    shift.verified("late");
    assert_eq!(calls().matches("=a\n").count(), 2, "{}", calls());
    fs::write(root.join("go"), "").unwrap();
    shift.verified("slow");

    let report = shift.stop();
    assert_eq!(report["finished"], 5, "{report}");
    assert_eq!(report["skipped"], json!({}), "{report}");
    assert_eq!(calls().matches("slow=").count(), 1, "{}", calls());
}

#[test]
fn a_shift_waits_for_a_pool_that_nobody_can_read() {
    let mut f = Fleet::new();
    let root = f.dir.path().to_path_buf();
    f.cli(&["queue", "pause"]);
    f.add("late", &[]);
    let mut shift = Shift::new(&root, &[]);
    let own = root.join(".spool/queue/worker.lock");
    shift.until("start", || own.exists());
    fs::write(root.join("pool.json"), "{").unwrap();
    let mut resume = Command::new(env!("CARGO_BIN_EXE_spool"));
    resume.current_dir(&root).args(["queue", "resume"]);
    assert!(resume.output().unwrap().status.success());
    shift.rests();
    f.pool["groups"]["a"]["limit"] = json!(3);
    fs::write(root.join("pool.json"), f.pool.to_string()).unwrap();
    shift.verified("late");
    assert_eq!(shift.stop()["finished"], 1);
}

#[test]
fn a_shift_of_the_app_uses_only_a_pool_that_was_allowed_there() {
    let mut f = Fleet::new();
    let root = f.dir.path().to_path_buf();
    let allow = |trusted: bool| {
        let file = root.join("pool.json").canonicalize().unwrap();
        let raw = fs::read(&file).unwrap();
        let version = [file.as_os_str().as_encoded_bytes(), &[0], &raw].concat();
        let token = format!("{:x}", Sha256::digest(version));
        let answer = json!({"workspace":{"token":token,"access":{"trusted":trusted}}});
        fs::write(root.join("allowed.json"), answer.to_string()).unwrap();
    };
    let more = ["--allowed-pool", "allowed.json"];
    f.add("first", &[]);
    allow(false);
    let out = Shift::new(&root, &more).child.wait_with_output().unwrap();
    assert!(!out.status.success(), "{out:?}");
    assert!(format!("{out:?}").contains("Allow the new version in the app"));
    assert!(!root.join("calls").exists());

    allow(true);
    let mut shift = Shift::new(&root, &more);
    shift.verified("first");
    f.pool["groups"]["a"]["limit"] = json!(3);
    f.add("late", &[]);
    shift.rests();
    allow(true);
    shift.verified("late");
    assert_eq!(shift.stop()["finished"], 2);
}

#[test]
fn a_half_saved_pool_does_not_end_the_queue() {
    let f = Fleet::new();
    let root = f.dir.path();
    // The first job leaves the pool as an editor does in the middle of a save.
    let script = WORKER.replace(
        "bad = ",
        "if job == 'first':\n    (root/'pool.json').rename(root/'saved')\n    (root/'pool.json').write_text('{')\nbad = ",
    );
    fs::write(root.join("worker.py"), script).unwrap();
    f.add("first", &["a"]);
    f.add("second", &["b"]);
    let mut work = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args(["queue", "work", "--jobs", "1", "--all-in", "--live"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let record = root.join(".spool/runs/q-first/record.json");
    let verified = || {
        let raw = fs::read(&record).unwrap_or_default();
        serde_json::from_slice::<Value>(&raw).is_ok_and(|data| data["status"] == "verified")
    };
    while !verified() {
        assert!(work.try_wait().unwrap().is_none(), "queue ended early");
        thread::sleep(Duration::from_millis(20));
    }
    // The queue now looks for the second job and finds the damaged file.
    thread::sleep(Duration::from_millis(500));
    fs::rename(root.join("saved"), root.join("pool.json")).unwrap();
    let out = work.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["counts"], json!({"verified":2}));
    assert_eq!(f.cli(&["usage"])["spent"], json!({"a":1,"b":1}));
}

#[test]
fn a_damaged_job_does_not_hide_the_peer_behind_it() {
    let mut f = Fleet::new();
    f.pool["groups"]["a"]["expires_at"] = json!(4_102_444_800_u64);
    f.pool["groups"]["b"]["expires_at"] = json!(4_102_445_100_u64);
    f.add("flex", &[]);
    f.add("broken", &["a"]);
    f.add("narrow", &["a"]);
    let frozen = f.dir.path().join(".spool/queue/jobs/broken/mission.json");
    fs::remove_file(frozen).unwrap();
    let report = f.drain();
    assert_eq!(report["units"], 2);
    assert_eq!(f.cli(&["queue", "status", "broken"])["status"], "held");
    for (id, writer) in [("flex", "b"), ("narrow", "a")] {
        let job = f.cli(&["queue", "status", id]);
        assert_eq!(job["status"], "verified", "{id}");
        assert_eq!(job["writer"], writer, "{id}");
    }
}

#[test]
fn jobs_for_a_used_up_plan_do_not_hide_the_peer_behind_them() {
    check_peer_after_used_up_plan(8);
}

#[test]
fn many_jobs_for_a_used_up_plan_do_not_hide_a_later_peer() {
    check_peer_after_used_up_plan(70);
}

fn check_peer_after_used_up_plan(spent_jobs: usize) {
    let f = wave();
    let args = ["--jobs", "2", "--all-in", "--live"];
    f.add("use", &["c"]);
    assert_eq!(f.work(&args)["counts"], json!({"verified":1}));
    f.add("flex", &["a", "b"]);
    for i in 0..spent_jobs {
        f.add(&format!("spent{i}"), &["c"]);
    }
    f.add("narrow", &["a"]);
    f.work(&args);
    for (id, writer) in [("flex", "b"), ("narrow", "a")] {
        let job = f.cli(&["queue", "status", id]);
        assert_eq!(job["status"], "verified", "{id}");
        assert_eq!(job["writer"], writer, "{id}");
    }
    assert_eq!(f.cli(&["queue", "status", "spent0"])["status"], "blocked");
    assert_eq!(f.cli(&["usage"])["spent"], json!({"a":1,"b":1,"c":1}));
}

#[test]
fn a_job_for_a_used_up_plan_does_not_hide_who_covers_an_earlier_deadline() {
    let mut f = wave();
    f.pool["groups"]["a"]["expires_at"] = json!(4_102_444_800_u64);
    f.pool["groups"]["b"]["expires_at"] = json!(4_102_445_100_u64);
    let args = ["--jobs", "2", "--all-in", "--live"];
    f.add("use", &["c"]);
    assert_eq!(f.work(&args)["counts"], json!({"verified":1}));
    f.add("flex", &["a", "b"]);
    f.add("spent", &["c"]);
    f.add("narrow", &["a"]);
    f.work(&args);
    for (id, writer) in [("flex", "b"), ("narrow", "a")] {
        let job = f.cli(&["queue", "status", id]);
        assert_eq!(job["status"], "verified", "{id}");
        assert_eq!(job["writer"], writer, "{id}");
    }
    assert_eq!(f.cli(&["queue", "status", "spent"])["status"], "blocked");
    assert_eq!(f.cli(&["usage"])["spent"], json!({"a":1,"b":1,"c":1}));
}

#[test]
fn a_damaged_job_after_a_used_up_plan_does_not_hide_the_peer_behind_it() {
    let mut f = wave();
    f.pool["groups"]["a"]["expires_at"] = json!(4_102_444_800_u64);
    f.pool["groups"]["b"]["expires_at"] = json!(4_102_445_100_u64);
    let args = ["--jobs", "2", "--all-in", "--live"];
    f.add("use", &["c"]);
    assert_eq!(f.work(&args)["counts"], json!({"verified":1}));
    f.add("flex", &["a", "b"]);
    f.add("spent", &["c"]);
    f.add("broken", &["a"]);
    f.add("narrow", &["a"]);
    let frozen = f.dir.path().join(".spool/queue/jobs/broken/mission.json");
    fs::remove_file(frozen).unwrap();
    f.work(&args);
    for (id, writer) in [("flex", "b"), ("narrow", "a")] {
        let job = f.cli(&["queue", "status", id]);
        assert_eq!(job["status"], "verified", "{id}");
        assert_eq!(job["writer"], writer, "{id}");
    }
    assert_eq!(f.cli(&["queue", "status", "spent"])["status"], "blocked");
    assert_eq!(f.cli(&["queue", "status", "broken"])["status"], "held");
    assert_eq!(f.cli(&["usage"])["spent"], json!({"a":1,"b":1,"c":1}));
}

#[test]
fn a_job_without_an_allowed_agent_does_not_hide_the_peer_behind_it() {
    let mut f = Fleet::new();
    f.pool["groups"]["a"]["expires_at"] = json!(4_102_444_800_u64);
    f.pool["groups"]["b"]["expires_at"] = json!(4_102_445_100_u64);
    f.add("flex", &[]);
    f.submit("unallowed", json!({"requires":["missing"]}));
    f.add("narrow", &["a"]);
    let report = f.drain();
    assert_eq!(report["units"], 2);
    assert_eq!(
        f.cli(&["queue", "status", "unallowed"])["status"],
        "blocked"
    );
    for (id, writer) in [("flex", "b"), ("narrow", "a")] {
        let job = f.cli(&["queue", "status", id]);
        assert_eq!(job["status"], "verified", "{id}");
        assert_eq!(job["writer"], writer, "{id}");
    }
}

#[test]
fn an_unprobed_peer_does_not_hide_who_covers_an_earlier_deadline() {
    let mut f = wave();
    f.pool["groups"]["a"]["expires_at"] = json!(4_102_444_800_u64);
    f.pool["groups"]["b"]["expires_at"] = json!(4_102_445_100_u64);
    let args = ["--jobs", "3", "--all-in", "--live"];
    f.add("flex", &["a", "b"]);
    f.add("unprobed", &["c"]);
    f.add("narrow", &["a"]);
    let report = f.work(&args);
    assert_eq!(report["counts"], json!({"verified":3}));
    for (id, writer) in [("flex", "b"), ("unprobed", "c"), ("narrow", "a")] {
        let job = f.cli(&["queue", "status", id]);
        assert_eq!(job["status"], "verified", "{id}");
        assert_eq!(job["writer"], writer, "{id}");
    }
    assert_eq!(f.cli(&["usage"])["spent"], json!({"a":1,"b":1,"c":1}));
}

#[test]
fn an_immediate_peer_can_cover_an_earlier_deadline() {
    for case in [
        "equal",
        "cheaper",
        "costlier",
        "other-billing",
        "unrelated",
        "different-scope",
        "shared-cap",
    ] {
        let mut f = Fleet::new();
        f.pool["groups"]["a"]["expires_at"] = json!(4_102_444_800_u64);
        f.pool["groups"]["b"]["expires_at"] = json!(4_102_445_100_u64);
        match case {
            "cheaper" => {
                f.pool["resources"]["a"]["units"] = json!(2);
                f.pool["groups"]["a"]["limit"] = json!(2);
            }
            "costlier" => {
                f.pool["resources"]["b"]["units"] = json!(2);
                f.pool["groups"]["b"]["limit"] = json!(2);
            }
            "other-billing" => f.pool["groups"]["b"]["billing"] = json!("credit"),
            "different-scope" => {
                f.pool["windows"] =
                    json!({"model":{"kind":"expires","limit":1,"expires_at":4_102_444_800_u64}});
                f.pool["resources"]["alias"] = f.pool["resources"]["a"].clone();
                f.pool["resources"]["a"]["windows"] = json!(["model"]);
                f.pool["actions"]["alias"] = json!({"writer":"alias"});
            }
            "shared-cap" => {
                f.pool["windows"] =
                    json!({"shared":{"kind":"expires","limit":1,"expires_at":4_102_445_400_u64}});
                for group in ["a", "b"] {
                    f.pool["groups"][group]["windows"] = json!(["shared"]);
                }
            }
            _ => {}
        }
        f.submit("flex", json!({"budget":2}));
        let peer = match case {
            "unrelated" => "b",
            "different-scope" => "alias",
            _ => "a",
        };
        f.submit("second", json!({"allow_resources":[peer],"budget":2}));
        let report = f.drain();
        let swap = matches!(case, "equal" | "cheaper");
        assert_eq!(
            report["jobs"][0]["writer"],
            if swap { "b" } else { "a" },
            "{case}"
        );
        if swap {
            assert_eq!(report["counts"], json!({"verified":2}));
            assert_eq!(report["jobs"][1]["writer"], "a");
            let raw = fs::read(f.dir.path().join(".spool/runs/q-flex/record.json")).unwrap();
            let record: Value = serde_json::from_slice(&raw).unwrap();
            let plan = &record["events"][0]["detail"];
            assert_eq!(plan["placement"]["deadline_covered_by_peer"], true);
            assert_eq!(plan["pace"]["spend_by"], 4_102_445_100_u64);
        }
    }
}
