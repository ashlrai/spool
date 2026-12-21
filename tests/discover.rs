//! Real queue CLI, isolated local worker and syntax-only verifier.
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    thread,
    time::{Duration, Instant},
};

const FIRST: &str = "src/quota.py";
const SECOND: &str = "src/handoff.py";
const SCAN: &[&str] = &["discover", "profile.json", "--id", "scan"];

struct Example(tempfile::TempDir);

impl Example {
    fn new() -> Self {
        let d = Self(tempfile::tempdir().unwrap());
        assert!(
            Command::new("python3")
                .args(["-I", "-S", "examples/discover/prepare.py"])
                .arg(d.root())
                .status()
                .unwrap()
                .success()
        );
        d
    }
    fn root(&self) -> PathBuf {
        self.0.path().join("discovery example")
    }
    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.root().join(path)).unwrap()
    }
    fn write(&self, path: &str, data: &str) {
        fs::write(self.root().join(path), data).unwrap();
    }
    fn prepend(&self, script: &str, setup: &str) {
        let env = "import sys, time\nfrom pathlib import Path\nroot = Path(__file__).parent";
        self.write(script, &format!("{env}\n{setup}\n{}", self.read(script)));
    }
    fn edit(&self, path: &str, change: impl FnOnce(&mut Value)) {
        let mut value = serde_json::from_str(&self.read(path)).unwrap();
        change(&mut value);
        self.write(path, &value.to_string());
    }
    fn single(&self, file: &str) {
        self.edit("mission.json", |m| {
            m["files"] = json!([file]);
            m["writable"] = json!([file]);
        });
    }
    fn invoke(&self, args: &[&str], code: i32) -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(self.root())
            .arg("queue")
            .args(args)
            .output()
            .unwrap();
        let stdout = String::from_utf8(out.stdout).unwrap();
        let stderr = String::from_utf8(out.stderr).unwrap();
        for marker in [
            "PRIVATE_",
            "A nonempty tuple",
            "dispatch exceeded its budget",
        ] {
            assert!(!stderr.contains(marker));
            assert!(args[0] == "patch" || !stdout.contains(marker));
        }
        assert_eq!(out.status.code(), Some(code), "{args:?} {stdout} {stderr}");
        stdout
    }
    fn run(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.invoke(args, 0)).unwrap()
    }
}

#[test]
fn preview_finds_two_independent_fixes_and_exports_only_verified_files() {
    let d = Example::new();
    d.edit("profile.json", |p| p["budget"] = json!(8));
    d.write("shared.txt", "PRIVATE_CONTEXT");
    d.edit("mission.json", |m| {
        m["files"].as_array_mut().unwrap().push(json!("shared.txt"))
    });
    let plan = d.run(&["discover", "profile.json", "--id", "scan", "--plan"]);
    assert_eq!(plan["counts"], json!({"clean":1, "finding":2}));
    assert_eq!(plan["granted_units"], 0);
    assert!(!d.root().join(".spool").exists());
    let reserved = plan["items"][0]["job"].as_str().unwrap();
    d.invoke(&["add", "mission.json", "--id", reserved], 2);
    let report = d.run(SCAN);
    assert_eq!(report["counts"], json!({"clean":1, "queued":2}));
    assert_eq!(report["granted_units"], 2);
    assert_eq!(
        d.run(&["work", "--jobs", "2", "--live", "--learn"])["counts"],
        json!({"verified":2})
    );
    for (i, name) in [FIRST, SECOND].iter().enumerate() {
        let id = report["added"][i].as_str().unwrap();
        assert_eq!(plan["items"][i]["job"], id);
        assert_eq!(report["items"][i]["diagnostics"], json!(["tuple-assert"]));
        let m: Value =
            serde_json::from_str(&d.read(&format!(".spool/queue/jobs/{id}/mission.json"))).unwrap();
        assert_eq!(m["files"], json!([name, "shared.txt"]));
        assert_eq!(m["writable"], json!([name]));
        let patch = d.invoke(&["patch", id], 0);
        assert!(patch.contains(&format!("+++ b/{name}")));
        assert_eq!(patch.matches("diff --git").count(), 1);
        let original = d.read(name);
        let line = original.lines().nth(1).unwrap();
        assert!(line.contains("assert ("));
        assert!(patch.contains(&format!(
            "+{}",
            line.replace("assert (", "assert ").trim_end_matches(')')
        )));
        assert!(!patch.contains("PRIVATE_CONTEXT"));
    }
    assert_eq!(d.run(SCAN)["counts"], json!({"duplicate":2,"clean":1}));
    // max_jobs remains binding even when six budget units remain.
    d.write("src/clean.py", &d.read(FIRST));
    assert_eq!(d.run(SCAN)["counts"], json!({"duplicate":2,"limit":1}));
    assert_eq!(d.run(&["work"])["finished"], 0);
}

#[test]
fn concurrent_campaigns_share_backlog_and_keep_their_lifetime_grants() {
    let d = Example::new();
    d.edit("profile.json", |p| {
        p["backlog"] = json!(1);
        p["max_jobs"] = json!(8);
        p["budget"] = json!(3);
    });
    d.edit("mission.json", |m| m["budget"] = json!(2));
    d.single(SECOND);
    d.write("other.json", &d.read("mission.json"));
    d.write("other-profile.json", &d.read("profile.json"));
    d.edit("other-profile.json", |p| p["mission"] = json!("other.json"));
    d.single(FIRST);
    // Force both initial capacity snapshots to precede either publication.
    d.prepend(
        "check.py",
        r#"
(root / (Path(sys.argv[1]).stem + ".ready")).touch()
while len(list(root.glob("*.ready"))) < 2:
    time.sleep(.02)
"#,
    );
    let other: &[&str] = &["discover", "other-profile.json", "--id", "other"];
    let (a, b) = thread::scope(|scope| {
        let first = scope.spawn(|| d.run(SCAN));
        let second = d.run(other);
        (first.join().unwrap(), second)
    });
    let (winner, loser, next, changed) = if a["jobs"] == 1 {
        (a, b, other, FIRST)
    } else {
        (b, a, SCAN, SECOND)
    };
    assert_eq!(winner["granted_units"], 2);
    assert_eq!(winner["status"], "limit");
    assert_eq!(loser["counts"], json!({"backlog":1}));
    assert_eq!(loser["granted_units"], 0);
    assert_eq!(d.run(&["work"])["units"], 1);
    d.write(changed, &format!("{}# next snapshot\n", d.read(changed)));
    let again = d.run(if changed == FIRST { SCAN } else { other });
    assert_eq!(again["counts"], json!({"limit":1}));
    assert_eq!(again["granted_units"], 2);
    assert_eq!(d.run(next)["counts"], json!({"queued":1}));
    assert_eq!(d.run(&["work"])["counts"], json!({"verified":2}));
}

#[test]
fn a_superseded_source_cannot_spend_and_a_revert_reuses_the_old_job() {
    let d = Example::new();
    d.single(FIRST);
    let before = d.read(FIRST);
    let first = d.run(SCAN);
    let id = first["added"][0].as_str().unwrap();
    d.write(FIRST, &format!("{before}# PRIVATE_REVISION\n"));
    assert_eq!(
        d.run(&["discover", "profile.json", "--id", "other"])["counts"],
        json!({"active":1})
    );
    assert_eq!(d.run(&["work"])["units"], 0);
    assert_eq!(d.run(&["status", id])["reason"], "input_changed");
    let next = d.run(SCAN);
    assert_ne!(next["added"][0], id);
    assert_eq!(next["jobs"], 2);
    assert_eq!(d.run(&["work"])["units"], 1);
    d.write(FIRST, &before);
    let revert = d.run(SCAN);
    assert_eq!(revert["items"][0]["job"], id);
    assert_eq!(revert["counts"], json!({"duplicate":1}));
    assert_eq!(d.run(&["work"])["finished"], 0);
}

#[test]
fn changing_source_during_a_check_cannot_publish_a_stale_finding() {
    let d = Example::new();
    d.single(FIRST);
    d.prepend(
        "check.py",
        "(root / 'checking').touch()\nwhile not (root / 'release').exists(): time.sleep(.02)",
    );
    let report = thread::scope(|scope| {
        let scan = scope.spawn(|| d.run(SCAN));
        wait_until(|| d.root().join("checking").exists());
        d.write(FIRST, &format!("{}# PRIVATE_NEWER\n", d.read(FIRST)));
        d.write("release", "");
        scan.join().unwrap()
    });
    assert_eq!(report["granted_units"], 0);
    assert_eq!(d.run(&["status"])["jobs"], json!([]));
    assert_eq!(d.run(SCAN)["counts"], json!({"queued":1}));
}

#[test]
fn clean_campaigns_pin_authority_even_before_the_first_grant() {
    let d = Example::new();
    d.single("src/clean.py");
    assert_eq!(d.run(SCAN)["counts"], json!({"clean":1}));
    for path in ["profile.json", "pool.json", "mission.json", "check.py"] {
        let original = d.read(path);
        match path {
            "profile.json" => d.edit(path, |p| p["budget"] = json!(3)),
            "pool.json" => d.edit(path, |p| p["groups"]["cpu"]["slots"] = json!(1)),
            "mission.json" => d.edit(path, |m| m["goal"] = json!("PRIVATE_OTHER")),
            _ => d.write(path, &format!("{original}# changed\n")),
        }
        assert!(d.invoke(SCAN, 2).is_empty());
        d.write(path, &original);
    }
    assert_eq!(d.run(&["status"])["jobs"], json!([]));
}

#[test]
fn malformed_flapping_and_infrastructure_errors_do_not_become_findings() {
    let d = Example::new();
    d.write(
        "check.py",
        r#"
import json, sys
from pathlib import Path
print("PRIVATE_DIAGNOSTIC", file=sys.stderr)
name = Path(sys.argv[1]).stem
marker = Path(__file__).with_name("seen")
ids = ["tuple-assert"]
if name == "quota":
    ids.append("PRIVATE_UNAPPROVED")
elif name == "handoff":
    if marker.exists(): ids = ["scope"]
    marker.touch()
print(json.dumps({"version":1,"failed":ids}))
sys.exit(2 if name == "clean" else 1)
"#,
    );
    let out = d.run(SCAN);
    assert_eq!(out["status"], "check_error");
    assert_eq!(out["counts"], json!({"check_error":3}));
    assert_eq!(out["granted_units"], 0);
    assert_eq!(d.run(&["status"])["jobs"], json!([]));
}

#[test]
fn held_and_uncertain_jobs_exclude_new_versions_and_are_never_replayed() {
    for status in ["held", "uncertain"] {
        let d = Example::new();
        d.single(FIRST);
        d.write("fault", status);
        d.prepend(
            "worker.py",
            r#"
with (root / "calls").open("a") as log: print("called", file=log)
if (root / "fault").read_text() == "uncertain": sys.exit(3)
"#,
        );
        d.prepend(
            "check.py",
            "if Path(sys.argv[1]).read_bytes() != Path(sys.argv[2]).read_bytes(): sys.exit(2)",
        );
        let receipt = d.run(SCAN);
        let id = receipt["added"][0].as_str().unwrap();
        d.run(&["work"]);
        let job = d.run(&["status", id]);
        assert_eq!(job["status"], status);
        assert_eq!(job["pending"], status == "uncertain");
        assert_eq!(d.run(SCAN)["counts"], json!({"duplicate":1}));
        d.write(FIRST, &format!("{}# another revision\n", d.read(FIRST)));
        assert_eq!(d.run(SCAN)["counts"], json!({"active":1}));
        assert_eq!(d.run(&["work"])["finished"], 0);
        assert_eq!(d.read("calls"), "called\n");
    }
}

#[track_caller]
fn wait_until(ready: impl Fn() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(
            start.elapsed() < Duration::from_secs(12),
            "timed out waiting for queue"
        );
        thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn timed_discovery_respects_pause_finds_new_work_and_observes_consumer_stop() {
    let d = Example::new();
    d.single("src/clean.py");
    d.prepend("check.py", "(root / 'seen').touch()");
    d.run(&["pause"]);
    assert_eq!(d.run(SCAN)["status"], "paused");
    assert!(!d.root().join("seen").exists());
    thread::scope(|scope| {
        let work = scope.spawn(|| d.run(&["work", "--for-seconds", "30"]));
        wait_until(|| d.run(&["status"])["consumer_active"] == true);
        let scan = scope.spawn(|| {
            d.run(&[
                "discover",
                "profile.json",
                "--id",
                "scan",
                "--for-seconds",
                "30",
                "--interval-seconds",
                "1",
            ])
        });
        d.run(&["resume"]);
        wait_until(|| d.root().join("seen").exists());
        d.write("replacement.py", &d.read(FIRST));
        fs::rename(
            d.root().join("replacement.py"),
            d.root().join("src/clean.py"),
        )
        .unwrap();
        wait_until(|| d.run(&["status"])["counts"]["verified"] == 1);
        assert_eq!(d.run(&["stop"])["stop_requested"], true);
        assert_eq!(work.join().unwrap()["status"], "stopped");
        let result = scan.join().unwrap();
        assert_eq!(result["status"], "stopped");
        assert_eq!(result["jobs"], 1);
    });
}

#[test]
fn slow_producer_with_no_worker_observes_a_stop_before_publication() {
    let d = Example::new();
    d.single(FIRST);
    d.prepend(
        "check.py",
        "(root / 'started').touch()\nwhile not (root / 'release').exists(): time.sleep(.02)",
    );
    thread::scope(|scope| {
        let scan = scope.spawn(|| d.run(SCAN));
        wait_until(|| d.root().join("started").exists());
        assert_eq!(d.run(&["stop"])["stop_requested"], false);
        d.write("release", "");
        assert_eq!(scan.join().unwrap()["status"], "stopped");
    });
    assert!(d.run(&["status"])["jobs"].as_array().unwrap().is_empty());
    assert_eq!(d.run(SCAN)["counts"], json!({"queued":1}));
}
