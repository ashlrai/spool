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
    // The example leaves one grant for a later regression. Once consumed,
    // max_jobs remains binding even when five budget units remain.
    d.write("src/clean.py", &d.read(FIRST));
    assert_eq!(d.run(SCAN)["counts"], json!({"duplicate":2,"queued":1}));
    d.write("src/clean.py", &d.read(SECOND));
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
fn source_changed_before_later_check_is_unstable_not_a_check_error() {
    let d = Example::new();
    d.edit("mission.json", |m| {
        m["files"] = json!([FIRST, SECOND]);
        m["writable"] = json!([FIRST, SECOND]);
    });
    d.prepend(
        "check.py",
        "if Path(sys.argv[1]).stem == 'quota':\n    (root / 'checking').touch()\n    while not (root / 'release').exists(): time.sleep(.02)",
    );
    let report = thread::scope(|scope| {
        let scan = scope.spawn(|| d.run(SCAN));
        wait_until(|| d.root().join("checking").exists());
        d.write(SECOND, &format!("{}# PRIVATE_NEWER\n", d.read(SECOND)));
        d.write("release", "");
        scan.join().unwrap()
    });
    assert_eq!(report["status"], "idle");
    assert_eq!(report["counts"], json!({"queued":1, "unstable":1}));
    assert_eq!(d.run(SCAN)["counts"], json!({"duplicate":1, "queued":1}));
}

#[test]
fn source_changed_during_a_failed_check_is_unstable_not_a_check_error() {
    let d = Example::new();
    d.single(FIRST);
    d.prepend(
        "check.py",
        r#"
(root / 'checking').touch()
while not (root / 'release').exists(): time.sleep(.02)
if Path(sys.argv[1]).read_bytes() != Path(sys.argv[2]).read_bytes(): sys.exit(2)
"#,
    );
    let report = thread::scope(|scope| {
        let scan = scope.spawn(|| d.run(SCAN));
        wait_until(|| d.root().join("checking").exists());
        d.write(FIRST, &format!("{}# PRIVATE_NEWER\n", d.read(FIRST)));
        d.write("release", "");
        scan.join().unwrap()
    });
    assert_eq!(report["counts"], json!({"unstable":1}));
    assert_eq!(report["status"], "idle");
    assert_eq!(report["granted_units"], 0);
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
            "profile.json" => d.edit(path, |p| p["budget"] = json!(4)),
            "pool.json" => d.edit(path, |p| {
                let limit = &mut p["groups"]["cpu"]["limit"];
                *limit = json!(limit.as_u64().unwrap() + 1);
            }),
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
if (root / "fault").read_text() == "uncertain":
    print('{"version":1,"status":"uncertain","stage":"transport"}')
    sys.exit(70)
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

#[test]
fn a_changed_grant_cannot_spend_and_one_from_an_older_spool_still_can() {
    let d = Example::new();
    let added = d.run(SCAN)["added"].take();
    let file =
        |n: usize, name: &str| format!(".spool/queue/jobs/{}/{name}", added[n].as_str().unwrap());
    d.edit(&file(0, "grant.json"), |g| {
        g["target"] = json!("0".repeat(64))
    });
    // Its receipt does not know the digest of its grant yet.
    d.edit(&file(1, "receipt.json"), |r| {
        r.as_object_mut().unwrap().remove("grant_sha256").unwrap();
    });
    let report = d.run(&["work"]);
    assert_eq!(report["counts"], json!({"held":1,"verified":1}));
    assert_eq!(report["units"], 1);
    d.invoke(SCAN, 2);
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

#[test]
fn what_a_campaign_found_lands_by_its_name() {
    let d = Example::new();
    d.edit("profile.json", |p| p["budget"] = json!(8));
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["add", "-A"],
        &["commit", "-qm", "Start"],
    ] {
        let git = Command::new("git")
            .current_dir(d.root())
            .args(["-c", "user.name=Op", "-c", "user.email=op@localhost"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .status();
        assert!(git.unwrap().success());
    }
    let found = d.run(SCAN)["counts"]["queued"].as_u64().unwrap();
    assert_eq!(found, 2);
    d.run(&["work"]);
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(d.root())
        .env("XDG_CACHE_HOME", d.0.path().join("cache"))
        .args(["queue", "land", "scan"])
        .output()
        .unwrap();
    let said: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(said["landed"].as_array().unwrap().len(), 2, "{said}");
}

const SUITE: &[&str] = &["discover", "suite.json", "--id", "suite"];

// All proposed edits are plain text. The verifier counts its invocations
// independently of the worker and accepts only a complete repair.
fn suite(jobs: &[(&[&str], u32)], budget: u32, backlog: u32) -> Example {
    let d = Example::new();
    d.write("private.txt", "PRIVATE_CONTEXT");
    d.write(
        "whole.py",
        r#"
from pathlib import Path
import json, sys
assert sys.argv[1:3] == ["{file}", "{original}"]
with Path(__file__).with_name("checks").open("a") as log:
    print(sys.argv[3], file=log)
if any(Path(name).read_bytes() != b"fixed\n" for name in sys.argv[3:]):
    print(json.dumps({"version":1,"failed":["broken"]}))
    sys.exit(1)
"#,
    );
    d.write(
        "worker.py",
        r#"
import json, sys
req = json.load(sys.stdin)
assert set(req["files"]) == set(req["writable"]) | {"private.txt"}
assert req["files"]["private.txt"] == "PRIVATE_CONTEXT"
print(json.dumps({"brief":"PRIVATE_RESULT","edits":{k:"fixed\n" for k in req["writable"]}}))
"#,
    );
    let mut paths = Vec::new();
    for (i, (names, units)) in jobs.iter().enumerate() {
        for name in *names {
            if !d.root().join(name).exists() {
                d.write(name, "broken\n");
            }
        }
        let mut files = names.to_vec();
        files.push("private.txt");
        let mut verify = json!([
            "python3",
            "-I",
            "-S",
            d.root().join("whole.py"),
            "{file}",
            "{original}"
        ]);
        verify
            .as_array_mut()
            .unwrap()
            .extend(names.iter().map(|v| json!(v)));
        let path = format!("job-{i}.json");
        let mission = json!({
            "version":1, "family":"suite","root":".","goal":"Replace each broken line with fixed.",
            "files":files, "writable":names, "allow_resources":["rule"], "verify":verify,
            "verify_files":["whole.py"],"verify_hints":{"broken":"Replace the full selection."},
            "guards":[{"timeout_ms":5000,"verify":["python3","-I","-S","-c",
                "import sys; sys.exit(sys.argv[1:] != ['{original}', '{file}'])", "{original}","{file}"]}],
            "budget":units, "timeout_ms":5000
        });
        d.write(&path, &mission.to_string());
        paths.push(path);
    }
    d.write(
        "suite.json",
        &json!({"version":1, "missions":paths,
        "max_jobs":8,"budget":budget,"backlog":backlog})
        .to_string(),
    );
    d
}

#[test]
fn complete_missions_keep_exact_argv_and_export_a_single_multi_file_patch() {
    let d = suite(&[(&["a", "b"], 2), (&["c"], 1)], 3, 3);
    let out = d.run(SUITE);
    assert_eq!(out["counts"], json!({"queued":2}));
    assert_eq!(out["granted_units"], 3);
    assert_eq!(
        d.run(&["work", "--jobs", "2"])["counts"],
        json!({"verified":2})
    );
    let patch = d.invoke(&["patch", out["added"][0].as_str().unwrap()], 0);
    assert_eq!(patch.matches("diff --git").count(), 2);
    assert!(patch.contains("+++ b/a\n") && patch.contains("+++ b/b\n"));
    assert_eq!(patch.matches("+fixed\n").count(), 2);
    assert!(!patch.contains("PRIVATE_"));
    assert_eq!(d.read("a"), "broken\n");
    // Reordering changes campaign authority but must never mint another
    // grant for an otherwise identical mission in a fresh campaign.
    d.edit("suite.json", |p| {
        p["missions"].as_array_mut().unwrap().reverse()
    });
    d.invoke(SUITE, 2);
    let other = d.run(&["discover", "suite.json", "--id", "other"]);
    assert_eq!(other["counts"], json!({"duplicate":2}));
    assert_eq!(other["granted_units"], 0);
    assert_eq!(other["items"][1]["job"], out["added"][0]);
}

#[test]
fn taking_one_result_leaves_the_next_one_that_reads_the_same_file() {
    let d = suite(&[(&["a"], 1), (&["b"], 1)], 2, 2);
    let git = |args: &[&str]| {
        let mut git = Command::new("git");
        git.args(["-c", "user.name=me", "-c", "user.email=me@localhost"]);
        let done = git.current_dir(d.root()).args(args).output().unwrap();
        assert!(done.status.success(), "{done:?}");
        String::from_utf8(done.stdout).unwrap()
    };
    git(&["init", "-q"]);
    git(&["add", "."]);
    git(&["commit", "-qm", "begin"]);
    let found = d.run(SUITE);
    let job = |i: usize| found["added"][i].as_str().unwrap();
    assert_eq!(d.run(&["work"])["counts"], json!({"verified":2}));
    let patches = [0, 1].map(|i| d.invoke(&["patch", job(i)], 0));
    // Both read this file. Its change says nothing about what was checked.
    d.write("private.txt", "PRIVATE_LATER");
    for name in ["a", "b"] {
        d.write(name, "fixed\n");
    }
    assert_eq!([0, 1].map(|i| d.invoke(&["patch", job(i)], 0)), patches);
    let mut land = Command::new(env!("CARGO_BIN_EXE_spool"));
    // It keeps a worktree there.
    let home = tempfile::tempdir().unwrap();
    land.env("HOME", home.path()).env_remove("XDG_CACHE_HOME");
    land.current_dir(d.root()).args(["queue", "land"]);
    let landed = land.args([job(0), job(1)]).output().unwrap();
    assert!(landed.status.success(), "{landed:?}");
    let ready = git(&["show", "spool/ready:a", "spool/ready:b"]);
    assert_eq!(ready, "fixed\nfixed\n", "{landed:?}");
    fs::remove_file(d.root().join("a")).unwrap();
    assert_eq!(d.invoke(&["patch", job(0)], 0), patches[0]);
    // What the check itself is made of still has to be the same.
    d.prepend("whole.py", "pass");
    d.invoke(&["patch", job(1)], 2);
}

#[test]
fn preview_checks_every_mission_but_submission_skips_blocked_checks_and_funds_cheaper_work() {
    let d = suite(&[(&["a"], 2), (&["b"], 2), (&["c"], 1)], 3, 1);
    let first = d.run(SUITE);
    assert_eq!(first["counts"], json!({"queued":1,"backlog":1,"limit":1}));
    assert_eq!(first["status"], "idle");
    assert_eq!(d.read("checks"), "a\na\n");
    let preview = d.run(&["discover", "suite.json", "--id", "suite", "--plan"]);
    assert_eq!(preview["counts"], json!({"duplicate":1,"finding":2}));
    assert_eq!(d.read("checks"), "a\na\nb\nb\nc\nc\n");
    assert_eq!(d.run(&["work"])["units"], 1);
    d.write("checks", "");
    let second = d.run(SUITE);
    assert_eq!(
        second["counts"],
        json!({"duplicate":1,"queued":1,"limit":1})
    );
    assert_eq!(second["status"], "limit");
    assert_eq!(second["granted_units"], 3);
    assert_eq!(d.read("checks"), "c\nc\n");
    assert_eq!(d.run(SUITE)["counts"], json!({"duplicate":2,"limit":1}));
    assert_eq!(d.read("checks"), "c\nc\n");
    assert_eq!(d.run(&["work"])["units"], 2);
}

#[test]
fn overlap_on_any_write_path_blocks_both_directions_across_profile_types() {
    for (first, second) in [(SCAN, SUITE), (SUITE, SCAN)] {
        let d = suite(&[(&[SECOND, FIRST], 1)], 3, 3);
        d.single(FIRST);
        let out = d.run(first);
        let id = out["added"][0].as_str().unwrap();
        assert_eq!(d.run(second)["counts"], json!({"active":1}));
        d.run(&["cancel", id]);
        assert_eq!(d.run(second)["counts"], json!({"queued":1}));
        assert_eq!(d.run(first)["granted_units"], 1);
    }
}

#[test]
fn discovery_profile_selectors_are_exclusive_and_checked_before_any_verifier_runs() {
    let d = suite(&[(&["a"], 1)], 2, 1);
    let original: Value = serde_json::from_str(&d.read("suite.json")).unwrap();
    for choices in [
        json!({}),
        json!({"mission":null,"missions":["job-0.json"]}),
        json!({"mission":"mission.json","missions":["job-0.json"]}),
        json!({"missions":[]}),
        json!({"missions":["job-0.json","./job-0.json"]}),
        json!({"missions":vec!["job-0.json";33]}),
    ] {
        let mut invalid = original.clone();
        let object = invalid.as_object_mut().unwrap();
        object.remove("missions");
        object.extend(choices.as_object().unwrap().clone());
        d.write("suite.json", &invalid.to_string());
        d.invoke(SUITE, 2);
    }
    assert!(!d.root().join("checks").exists());
    assert!(!d.root().join(".spool").exists());
}

const COMBINED: &[&str] = &[
    "work",
    "--discover",
    "suite.json",
    "--campaign",
    "suite",
    "--jobs",
    "2",
    "--all-in",
];

#[test]
fn combined_drain_runs_all_files_once_and_resumes_the_same_grants() {
    let d = suite(&[(&["a", "b"], 2), (&["c"], 1)], 3, 2);
    let report = d.run(COMBINED);
    assert_eq!(report["discovery"]["jobs"], 2);
    assert_eq!(report["discovery"]["granted_units"], 3);
    assert_eq!(report["counts"], json!({"verified":2}));
    assert_eq!(report["units"], 2);
    assert_eq!(report["finished"], 2);
    assert_eq!(report["consumer_active"], false);
    let again = d.run(COMBINED);
    assert_eq!(again["finished"], 0);
    assert_eq!(again["discovery"]["counts"], json!({"duplicate":2}));
    assert_eq!(again["units"], 2);
    assert!(d.run(&["status"]).get("discovery").is_none());
    assert!(d.run(&["work"]).get("discovery").is_none());
}

#[test]
fn combined_shift_validates_authority_before_draining_other_jobs() {
    let d = suite(&[(&["a"], 1)], 3, 2);
    d.run(SUITE);
    d.edit("job-0.json", |m| m["budget"] = json!(2));
    d.invoke(COMBINED, 2);
    let idle = d.run(&["status"]);
    assert_eq!(idle["consumer_active"], false);
    assert_eq!(idle["counts"], json!({"queued":1}));
    assert_eq!(idle["units"], 0);
}

#[test]
fn only_a_find_that_cannot_be_read_stops_a_campaign_and_it_is_named() {
    let d = suite(&[(&["a"], 1), (&["b"], 1)], 3, 2);
    let jobs = d.root().join(".spool/queue/jobs");
    fs::create_dir_all(jobs.join("old")).unwrap();
    fs::write(jobs.join("notes"), "mine").unwrap();
    let report = d.run(COMBINED);
    assert_eq!(report["counts"], json!({"verified":2}), "{report}");
    assert_eq!(report["discovery"]["granted_units"], 2);

    // What this one was granted is part of the budget.
    let find = report["jobs"][0]["id"].as_str().unwrap();
    fs::write(jobs.join(find).join("receipt.json"), "{").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(d.root())
        .arg("queue")
        .args(COMBINED)
        .output()
        .unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    let named = PathBuf::from("queue/jobs").join(find);
    assert!(stderr.contains(named.to_str().unwrap()), "{stderr}");
}

#[test]
fn timed_shift_dispatches_while_the_next_checker_is_running_and_stops_both() {
    let d = suite(&[(&["a"], 1), (&["b"], 1)], 3, 2);
    d.prepend(
        "whole.py",
        r#"
if sys.argv[3] == "b":
    (root / 'started').touch()
    while not (root / 'release').exists(): time.sleep(.02)
"#,
    );
    thread::scope(|scope| {
        let work = scope.spawn(|| {
            let mut args = COMBINED.to_vec();
            args.extend(["--for-seconds", "30"]);
            d.run(&args)
        });
        wait_until(|| d.root().join("started").exists());
        wait_until(|| d.run(&["status"])["counts"]["verified"] == 1);
        assert_eq!(d.run(&["stop"])["stop_requested"], true);
        d.write("release", "");
        let report = work.join().unwrap();
        assert_eq!(report["status"], "stopped");
        assert_eq!(report["discovery"]["status"], "stopped");
        assert_eq!(report["finished"], 1);
        assert_eq!(report["jobs"].as_array().unwrap().len(), 1);
    });
}

#[test]
fn live_progress_tracks_refills_and_clears_after_authority_failure() {
    let d = suite(&[(&["a"], 1), (&["b"], 1)], 3, 1);
    thread::scope(|scope| {
        let work = scope.spawn(|| {
            let mut args = COMBINED.to_vec();
            args.extend(["--for-seconds", "30", "--interval-seconds", "1"]);
            d.invoke(&args, 2)
        });
        wait_until(|| d.run(&["status"])["discovery"]["jobs"] == 2);
        wait_until(|| d.run(&["status"])["counts"]["verified"] == 2);
        let progress = &d.run(&["status"])["discovery"];
        assert_eq!(progress["id"], "suite");
        assert!(progress["passes"].as_u64().unwrap() >= 2);
        assert_eq!(progress["granted_units"], 2);
        assert!(progress.get("items").is_none());
        d.edit("job-0.json", |m| m["goal"] = json!("changed"));
        wait_until(|| d.run(&["status"])["consumer_active"] == false);
        work.join().unwrap();
    });
    let idle = d.run(&["status"]);
    assert_eq!(idle["units"], 2);
    assert!(idle.get("discovery").is_none());
}

#[test]
fn reviewed_repository_suite_finds_missing_bounds_and_fits_default_worker_input() {
    let d = Example::new();
    let sources = [
        "src/teammates.rs",
        "src/storage.rs",
        "src/batch.rs",
        "src/browser.rs",
        "src/queue/advance.rs",
        "src/queue/discover.rs",
    ];
    fs::create_dir(d.root().join("src/queue")).unwrap();
    for name in sources {
        fs::copy(name, d.root().join(name)).unwrap();
    }
    let output = Command::new("python3")
        .args(["-I", "-S", "examples/discover/schema.py"])
        .arg(d.root().join("monitor"))
        .arg("--root")
        .arg(d.root())
        .args(["--resource", "rule"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let args = ["discover", "monitor/profile.json", "--id", "repo", "--plan"];
    assert_eq!(d.run(&args)["counts"], json!({"clean":sources.len()}));
    for name in sources {
        let text = d.read(name);
        let line = text
            .lines()
            .find(|s| s.trim_start().starts_with("#[schemars("))
            .unwrap();
        d.write(name, &text.replacen(&format!("{line}\n"), "", 1));
    }
    assert_eq!(d.run(&args)["counts"], json!({"finding":sources.len()}));
    let profile: Value = serde_json::from_str(&d.read("monitor/profile.json")).unwrap();
    for job in profile["missions"].as_array().unwrap() {
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(d.root())
            .arg("plan")
            .arg(PathBuf::from("monitor").join(job.as_str().unwrap()))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{job} {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&out.stdout).unwrap()["dispatched"],
            false
        );
    }
    d.write(
        "src/teammates.rs",
        &format!("{}// unrelated edit\n", d.read("src/teammates.rs")),
    );
    assert_eq!(
        d.run(&args)["counts"],
        json!({"finding":sources.len()-1,"check_error":1})
    );
    assert!(!d.root().join(".spool").exists());
}

#[test]
fn duplicate_and_unfixed_executable_refusals_name_the_mission() {
    for (file, expected) in [
        ("job-1.json", "fixed verifier executable"),
        ("suite.json", "duplicate discovery mission"),
    ] {
        let d = suite(&[(&["a"], 1), (&["b"], 1)], 2, 2);
        d.edit(file, |v| {
            if file == "suite.json" {
                v["missions"] = json!(["job-0.json", "job-1.json", "./job-1.json"]);
            } else {
                v["verify"][0] = json!("{file}");
            }
        });
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(d.root())
            .arg("queue")
            .args(SUITE)
            .output()
            .unwrap();
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(2), "{stderr}");
        assert!(stderr.contains("job-1.json"), "{stderr}");
        assert!(stderr.contains(expected), "{stderr}");
    }
}

#[test]
fn a_missing_mission_file_is_named_and_restoring_it_recovers() {
    let d = suite(&[(&["a"], 1), (&["b"], 1)], 2, 2);
    let original = d.read("job-1.json");
    fs::remove_file(d.root().join("job-1.json")).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(d.root())
        .arg("queue")
        .args(SUITE)
        .output()
        .unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    for expected in ["cannot find discovery mission", "job-1.json"] {
        assert!(stderr.contains(expected), "{stderr}");
    }
    assert!(!d.root().join("checks").exists());
    d.write("job-1.json", &original);
    assert_eq!(d.run(SUITE)["counts"], json!({"queued":2}));
}

#[test]
fn a_missing_mission_root_is_named_and_restoring_it_recovers() {
    let d = suite(&[(&["a"], 1), (&["b"], 1)], 2, 2);
    d.edit("job-1.json", |m| m["root"] = json!("missing-root"));
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(d.root())
        .arg("queue")
        .args(SUITE)
        .output()
        .unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    for expected in ["cannot find root", "job-1.json", "missing-root"] {
        assert!(stderr.contains(expected), "{stderr}");
    }
    assert!(!d.root().join("checks").exists());
    d.edit("job-1.json", |m| m["root"] = json!("."));
    assert_eq!(d.run(SUITE)["counts"], json!({"queued":2}));
}

#[test]
fn a_file_name_with_a_leading_dash_cannot_become_a_verifier_option() {
    let d = Example::new();
    d.write("-quota.py", &d.read(FIRST));
    d.single("-quota.py");
    d.prepend("check.py", "if sys.argv[1].startswith('-'): sys.exit(0)");
    assert_eq!(d.run(SCAN)["counts"], json!({"queued":1}));
}

#[test]
fn a_mission_changed_during_a_check_is_named_and_restoring_it_recovers() {
    let d = Example::new();
    d.single(FIRST);
    d.prepend(
        "check.py",
        "(root / 'checking').touch()\nwhile not (root / 'release').exists(): time.sleep(.02)",
    );
    let original = d.read("mission.json");
    let out = thread::scope(|scope| {
        let scan = scope.spawn(|| {
            Command::new(env!("CARGO_BIN_EXE_spool"))
                .current_dir(d.root())
                .arg("queue")
                .args(SCAN)
                .output()
                .unwrap()
        });
        wait_until(|| d.root().join("checking").exists());
        d.edit("mission.json", |m| m["goal"] = json!("changed"));
        d.write("release", "");
        scan.join().unwrap()
    });
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains("discovery profile, mission, pool or verifier changed"),
        "{stderr}"
    );
    assert_eq!(d.run(&["status"])["jobs"], json!([]));
    d.write("mission.json", &original);
    assert_eq!(d.run(SCAN)["counts"], json!({"queued":1}));
}

#[test]
fn too_small_a_profile_budget_names_the_amount_that_works() {
    let d = suite(&[(&["a"], 3), (&["b"], 2)], 1, 2);
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(d.root())
        .arg("queue")
        .args(SUITE)
        .output()
        .unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    for expected in ["suite.json", "has budget 1", "budget to at least 2"] {
        assert!(stderr.contains(expected), "{stderr}");
    }
    d.edit("suite.json", |p| p["budget"] = json!(2));
    assert_eq!(d.run(SUITE)["counts"], json!({"limit":1,"queued":1}));
}

#[test]
fn out_of_range_profile_values_are_named_and_correcting_them_recovers() {
    let d = suite(&[(&["a"], 1), (&["b"], 1)], 2, 2);
    let original = d.read("suite.json");
    for (key, bad, fix) in [
        ("version", 2, "set version to 1"),
        ("max_jobs", 5000, "max_jobs to 1–4096"),
        ("backlog", 0, "backlog to 1–64"),
    ] {
        d.edit("suite.json", |p| p[key] = json!(bad));
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(d.root())
            .arg("queue")
            .args(SUITE)
            .output()
            .unwrap();
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(2), "{stderr}");
        for expected in ["suite.json", &format!("{key} {bad}"), fix] {
            assert!(stderr.contains(expected), "{stderr}");
        }
        d.write("suite.json", &original);
    }
    assert!(!d.root().join("checks").exists());
    assert_eq!(d.run(SUITE)["counts"], json!({"queued":2}));
}

#[test]
fn an_invalid_mission_selection_names_the_profile_and_correcting_it_recovers() {
    let d = suite(&[(&["a"], 1)], 2, 2);
    let original = d.read("suite.json");
    for (key, value) in [
        ("mission", json!("job-0.json")),
        ("missions", json!([])),
        ("missions", json!(vec!["job-0.json"; 33])),
    ] {
        d.edit("suite.json", |p| p[key] = value);
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(d.root())
            .arg("queue")
            .args(SUITE)
            .output()
            .unwrap();
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(2), "{stderr}");
        for expected in ["suite.json", "must choose one mission or 1–32"] {
            assert!(stderr.contains(expected), "{stderr}");
        }
        d.write("suite.json", &original);
    }
    assert!(!d.root().join("checks").exists());
    assert_eq!(d.run(SUITE)["counts"], json!({"queued":1}));
}

#[test]
fn discovery_refusals_name_the_mission_and_missing_requirement() {
    for (bad, expected, other) in [
        (
            "verify_hints",
            "needs verify_hints",
            "distinct writable files",
        ),
        ("writable", "distinct writable files", "needs verify_hints"),
    ] {
        let d = suite(&[(&["a"], 1), (&["b"], 1)], 2, 2);
        d.edit("job-1.json", |m| {
            m[bad] = if bad == "verify_hints" {
                json!({})
            } else {
                json!(["b", "b"])
            };
        });
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(d.root())
            .arg("queue")
            .args(SUITE)
            .output()
            .unwrap();
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(2), "{stderr}");
        assert!(stderr.contains("job-1.json"), "{stderr}");
        assert!(stderr.contains(expected), "{stderr}");
        assert!(!stderr.contains(other), "{stderr}");
    }
}

#[test]
fn stopping_during_a_check_skips_remaining_targets() {
    let d = suite(&[(&["a"], 1), (&["b"], 1), (&["c"], 1)], 3, 3);
    d.prepend(
        "whole.py",
        r#"
if sys.argv[3] == "a":
    (root / 'started').touch()
    while not (root / 'release').exists(): time.sleep(.02)
"#,
    );
    let report = thread::scope(|scope| {
        let scan = scope.spawn(|| d.run(SUITE));
        wait_until(|| d.root().join("started").exists());
        assert_eq!(d.run(&["stop"])["stop_requested"], false);
        d.write("release", "");
        scan.join().unwrap()
    });
    assert_eq!(report["status"], "stopped");
    assert_eq!(d.read("checks"), "a\n");
    assert_eq!(d.run(SUITE)["counts"], json!({"queued":3}));
}

#[test]
fn a_symlink_cannot_send_an_outside_file_to_a_job() {
    let d = Example::new();
    let original = d.read(FIRST);
    let outside = d.root().parent().unwrap().join("outside.py");
    fs::write(&outside, format!("{original}# PRIVATE_OUTSIDE\n")).unwrap();
    let live = d.root().join(FIRST);
    fs::remove_file(&live).unwrap();
    std::os::unix::fs::symlink(&outside, &live).unwrap();
    d.single(FIRST);
    d.prepend("check.py", "(root / 'checked').touch()");
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(d.root())
        .arg("queue")
        .args(SCAN)
        .output()
        .unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(2), "{stdout} {stderr}");
    for expected in ["mission.json", FIRST, "inside its root"] {
        assert!(stderr.contains(expected), "{stderr}");
    }
    assert!(!stdout.contains("PRIVATE_OUTSIDE"), "{stdout}");
    assert!(!stderr.contains("PRIVATE_OUTSIDE"), "{stderr}");
    assert!(!d.root().join("checked").exists());
    assert!(!d.root().join(".spool").exists());
    fs::remove_file(&live).unwrap();
    d.write(FIRST, &original);
    assert_eq!(d.run(SCAN)["counts"], json!({"queued":1}));
}

#[test]
fn repeated_discovery_reuses_persisted_clean_results_until_input_changes() {
    let d = Example::new();
    d.single("src/clean.py");
    d.prepend(
        "check.py",
        "with (root / 'checks').open('a') as log: print(sys.argv[1], file=log)",
    );
    for _ in 0..10 {
        assert_eq!(d.run(SCAN)["counts"], json!({"clean":1}));
    }
    assert_eq!(d.read("checks").lines().count(), 1);
    d.write("src/clean.py", &d.read(FIRST));
    assert_eq!(d.run(SCAN)["counts"], json!({"queued":1}));
    assert_eq!(d.read("checks").lines().count(), 3);
}
