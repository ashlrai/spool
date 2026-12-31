//! Multiple trusted campaigns in one real CLI, with isolated local text checks.
use serde_json::{Value, json};
use std::{
    fs,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

struct Fixture(tempfile::TempDir);

impl Fixture {
    fn new() -> Self {
        let d = Self(tempfile::tempdir().unwrap());
        let root = d.0.path();
        d.write(
            "worker.py",
            r#"import json, sys
from pathlib import Path
name, = json.load(sys.stdin)["writable"]
with Path(__file__).with_name("calls").open("a") as out:
    print(name, file=out)
print(json.dumps({"brief":"fix", "edits":{name:"good"}}))
"#,
        );
        d.write(
            "check",
            r#"root=$(dirname "$0")
echo "$1" >> "$root/checks"
if [ "$1" = slow ]; then
    touch "$root/ready"
    while [ ! -f "$root/release" ]; do sleep 0.05; done
fi
case "$1" in noisy*) echo PRIVATE_DIAGNOSTIC; exit 1;; esac
if [ "$(cat "$1")" = good ]; then exit 0; fi
echo '{"version":1,"failed":["text"]}'
exit 1
"#,
        );
        d.write(
            "pool.json",
            &json!({"version":1,"default":"solo",
          "groups":{"cpu":{"slots":1,"limit":12,"billing":"local"}},
          "resources":{"stub":{"group":"cpu","units":1,"context_bytes":8192,
              "command":["python3","-I","-S",root.join("worker.py")]}},
          "actions":{"solo":{"writer":"stub"}}})
            .to_string(),
        );
        d
    }
    fn profile(&self, name: &str, files: &[&str], backlog: usize) {
        for file in files {
            self.write(file, "PRIVATE_INPUT");
        }
        let mission = format!("{name}.mission");
        self.write(
            &mission,
            &json!({"version":1,"family":"text","goal":"Replace the entire file with good.",
                "root":".","files":files,"writable":files,"verify_files":["check"],
                "verify":["sh",self.0.path().join("check"),"{file}"],
                "verify_hints":{"text":"PRIVATE_HINT"},"budget":1,"attempts":1,"timeout_ms":10000
            })
            .to_string(),
        );
        self.write(
            name,
            &json!({"version":1,"mission":mission,"backlog":backlog,
            "max_jobs":files.len(),"budget":files.len()})
            .to_string(),
        );
    }
    fn write(&self, path: &str, body: &str) {
        // Rename so a running shift never reads a half-written pool or input.
        let dest = self.0.path().join(path);
        let tmp = dest.with_file_name(format!(
            ".{}.tmp",
            dest.file_name().unwrap().to_string_lossy()
        ));
        fs::write(&tmp, body).unwrap();
        fs::rename(&tmp, &dest).unwrap();
    }
    fn exists(&self, path: &str) -> bool {
        self.0.path().join(path).exists()
    }
    fn invoke(&self, args: &[&str], expected: i32) -> Value {
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(self.0.path())
            .arg("queue")
            .args(args)
            .output()
            .unwrap();
        let stderr = String::from_utf8(out.stderr).unwrap();
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert!(!stderr.contains("PRIVATE_") && !stdout.contains("PRIVATE_"));
        assert_eq!(
            out.status.code(),
            Some(expected),
            "{args:?} {stdout} {stderr}"
        );
        if expected == 0 {
            serde_json::from_str(&stdout).unwrap()
        } else {
            Value::Null
        }
    }
    fn checks(&self, file: &str) -> usize {
        fs::read_to_string(self.0.path().join("checks"))
            .unwrap()
            .lines()
            .filter(|line| *line == file)
            .count()
    }
    fn queue(&self, args: &[&str]) -> Value {
        self.invoke(args, 0)
    }
    fn wait(&self, ready: impl Fn(&Value) -> bool) -> Value {
        // Each poll starts `spool queue status`. On a full computer that can take
        // seconds, so the wait is for the queue rather than a short wall clock.
        let until = Instant::now() + Duration::from_secs(60);
        loop {
            let status = self.queue(&["status"]);
            if ready(&status) {
                return status;
            }
            assert!(Instant::now() < until, "{status}");
            thread::sleep(Duration::from_millis(50));
        }
    }
}

#[test]
fn standby_review_discovery_uses_the_pool_at_takeover() {
    let d = Fixture::new();
    d.profile("one", &["a"], 1);
    let command = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_spool"));
        cmd.current_dir(d.0.path()).args(["queue", "work"]);
        cmd
    };
    let mut primary = command()
        .args(["--coordinator", "primary", "--for-seconds", "30"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    d.wait(|status| status["consumer_active"] == true);
    let log = d.0.path().join("waiting");
    let standby = command()
        .args(["--coordinator", "standby", "--feed", "fresh=one"])
        .stdout(Stdio::piped())
        .stderr(fs::File::create(&log).unwrap())
        .spawn()
        .unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    while !fs::read_to_string(&log)
        .unwrap()
        .contains("Waiting for the queue coordinator.")
    {
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(20));
    }
    let mut pool: Value =
        serde_json::from_slice(&fs::read(d.0.path().join("pool.json")).unwrap()).unwrap();
    pool["groups"]["cpu"]["limit"] = json!(13);
    d.write("pool.json", &pool.to_string());
    primary.kill().unwrap();
    primary.wait().unwrap();
    let out = standby.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", fs::read_to_string(log).unwrap());
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["feeds"]["fresh"]["counts"], json!({"queued":1}));
    assert_eq!(result["finished"], 1);
}

#[test]
fn standby_retries_a_torn_pool_after_takeover() {
    let d = Fixture::new();
    d.profile("one", &["a"], 1);
    let work = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_spool"));
        cmd.current_dir(d.0.path()).args(["queue", "work"]);
        cmd
    };
    let mut primary = work()
        .args(["--coordinator", "primary", "--for-seconds", "30"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    d.wait(|v| v["consumer_active"] == true);
    let log = d.0.path().join("standby.log");
    let mut standby = work()
        .args(["--coordinator", "standby", "--feed", "one=one"])
        .stdout(Stdio::piped())
        .stderr(fs::File::create(&log).unwrap())
        .spawn()
        .unwrap();
    let mut wait_for = |message: &str| {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let output = fs::read_to_string(&log).unwrap();
            assert!(standby.try_wait().unwrap().is_none(), "{output}");
            if output.contains(message) {
                break;
            }
            assert!(Instant::now() < end, "{output}");
            thread::sleep(Duration::from_millis(20));
        }
    };
    wait_for("Waiting for the queue coordinator.");
    let pool_path = d.0.path().join("pool.json");
    let pool = fs::read_to_string(&pool_path).unwrap();
    d.write("pool.json", "{");
    primary.kill().unwrap();
    primary.wait().unwrap();
    wait_for("Waiting for a readable queue pool.");
    d.write("pool.json", &pool);
    let out = standby.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", fs::read_to_string(log).unwrap());
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["counts"], json!({"verified":1}));
    assert_eq!(result["feeds"]["one"]["jobs"], 1);
}

#[test]
fn standby_resumes_feed_after_the_returning_primary_dies() {
    let d = Fixture::new();
    d.profile("one", &["a", "b"], 1);
    d.write(
        "worker.py",
        r#"import json, sys, time
from pathlib import Path
name, = json.load(sys.stdin)["writable"]
root = Path(__file__).parent
with (root / "calls").open("a") as out:
    print(name, file=out)
if name == "a":
    (root / "working").touch()
    while not (root / "finish").exists():
        time.sleep(0.05)
print(json.dumps({"brief":"fix", "edits":{name:"good"}}))
"#,
    );
    let work = |role: &str| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_spool"));
        cmd.current_dir(d.0.path()).args([
            "queue",
            "work",
            "--coordinator",
            role,
            "--for-seconds",
            "30",
        ]);
        cmd
    };
    let mut standby = work("standby")
        .args(["--feed", "one=one", "--interval-seconds", "3600"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    d.wait(|v| d.exists("working") && v["feeds"]["one"]["jobs"] == 1);
    let mut primary = work("primary").stdout(Stdio::null()).spawn().unwrap();
    d.wait(|v| {
        v["stopping"] == true
            && matches!(
                v["feeds"]["one"]["status"].as_str(),
                Some("paused" | "stopped")
            )
    });
    primary.kill().unwrap();
    primary.wait().unwrap();
    d.wait(|v| v["stopping"] == false);
    d.write("finish", "");
    let live = d.wait(|v| v["feeds"]["one"]["jobs"] == 2);
    assert_eq!(live["consumer_active"], true);
    d.wait(|v| v["counts"]["verified"] == 2);
    d.queue(&["stop"]);
    assert!(standby.wait().unwrap().success());
    assert_eq!(
        fs::read_to_string(d.0.path().join("calls")).unwrap(),
        "a\nb\n"
    );
}

#[test]
fn all_authority_is_checked_before_any_checker_or_existing_work() {
    let d = Fixture::new();
    d.profile("one", &["a"], 2);
    d.profile("two", &["b"], 2);
    d.queue(&["discover", "two", "--id", "prior"]);
    fs::remove_file(d.0.path().join("checks")).unwrap();
    for args in [
        &["work", "--feed", "a=one", "--feed", "a=two"][..],
        &[
            "work",
            "--discover",
            "one",
            "--campaign",
            "a",
            "--feed",
            "a=two",
        ],
        &["work", "--feed", "a=one", "--feed", "b=missing"],
        &["work", "--feed", "a=one", "--feed", "prior=one"],
        &["work", "--feed", "a="],
        &["work", "--feed", "no-separator"],
        &["work", "--interval-seconds", "1"],
    ] {
        d.invoke(args, 2);
    }
    let mut feeds = vec!["work", "--discover", "one", "--campaign", "a"];
    for pair in [
        "b=one", "c=one", "d=one", "e=one", "f=one", "g=one", "h=one", "i=one",
    ] {
        feeds.extend(["--feed", pair]);
    }
    d.invoke(&feeds, 2);
    assert!(!d.exists(".spool/queue/discovery/a.json"));
    assert!(!d.exists("checks") && !d.exists("calls"));
    assert_eq!(d.queue(&["status"])["counts"], json!({"queued":1}));
    feeds.truncate(feeds.len() - 2);
    let eight = d.queue(&feeds);
    assert_eq!(eight["feeds"].as_object().unwrap().len(), 7);
    assert_eq!(eight["counts"], json!({"verified":2}));
}

impl Fixture {
    /// Save the pool with another value in it.
    fn edit(&self, at: &str, value: Value) {
        let path = self.0.path().join("pool.json");
        let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let (folder, name) = at.rsplit_once('/').unwrap();
        pool.pointer_mut(folder).unwrap()[name] = value;
        self.write("pool.json", &pool.to_string());
    }
    fn calls(&self) -> usize {
        let calls = fs::read_to_string(self.0.path().join("calls"));
        calls.map_or(0, |calls| calls.lines().count())
    }
}

#[test]
fn a_campaign_goes_on_after_an_edit_that_gives_it_no_more() {
    let d = Fixture::new();
    d.profile("one", &["a", "b", "c"], 3);
    d.write("b", "good");
    d.write("c", "good");
    let shift = ["queue", "work", "--feed", "a=one", "--for-seconds", "600"];
    let shift = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(d.0.path())
        .args(shift)
        .args(["--interval-seconds", "1"])
        .stderr(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    d.wait(|status| status["counts"] == json!({"verified":1}));
    // More places, a limit that is lower and a plan that is new.
    d.edit("/groups/cpu/slots", json!(2));
    d.edit("/groups/cpu/limit", json!(11));
    d.edit(
        "/groups/plan",
        json!({"slots":1,"limit":5,"billing":"subscription"}),
    );
    thread::sleep(Duration::from_secs(1));
    d.write("b", "PRIVATE_INPUT");
    let status = d.wait(|status| status["counts"] == json!({"verified":2}));
    assert_eq!(status["feeds"]["a"]["granted_units"], 2, "{status}");
    d.queue(&["stop"]);
    let out = shift.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(d.calls(), 2);

    // The next shift goes on with the same budget, and with what waits.
    d.write("c", "PRIVATE_INPUT");
    let found = d.queue(&["discover", "one", "--id", "a"]);
    assert_eq!(found["counts"]["queued"], 1, "{found}");
    d.edit("/groups/cpu/slots", json!(3));
    let done = d.queue(&["work", "--feed", "a=one"]);
    assert_eq!(done["counts"], json!({"verified":3}), "{done}");
    assert_eq!(done["skipped"], json!({}));
    assert_eq!(done["feeds"]["a"]["granted_units"], 3);
    // What it found is known by the name it got before the edits.
    assert_eq!(done["feeds"]["a"]["counts"], json!({"duplicate":3}));
    assert_eq!(d.calls(), 3);

    // It never gets more than it began with, in one step or in two.
    d.edit("/groups/cpu/limit", json!(12));
    d.queue(&["work", "--feed", "a=one"]);
    d.edit("/groups/cpu/limit", json!(13));
    d.invoke(&["work", "--feed", "a=one"], 2);
    d.edit("/groups/cpu/limit", json!(12));
    d.edit("/resources/stub/command", json!(["true"]));
    d.invoke(&["work", "--feed", "a=one"], 2);
}

#[test]
fn a_find_that_waits_stays_where_its_campaign_got_more() {
    let d = Fixture::new();
    d.profile("one", &["a"], 1);
    d.queue(&["discover", "one", "--id", "a"]);
    d.edit("/groups/cpu/limit", json!(13));
    let left = d.queue(&["work"]);
    let skipped = left["skipped"].as_object().unwrap();
    assert!(skipped.values().all(|why| why == "pool_changed") && skipped.len() == 1);
    assert_eq!(d.calls(), 0);
    d.edit("/groups/cpu/limit", json!(12));
    assert_eq!(d.queue(&["work"])["counts"], json!({"verified":1}));
}

/// A campaign has its budget for the limits it began with.
#[test]
fn a_shift_that_looks_for_work_ends_when_its_pool_allows_more() {
    let d = Fixture::new();
    d.profile("one", &["a"], 2);
    d.write("a", "good");
    let shift = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(d.0.path())
        .args(["queue", "work", "--feed", "a=one", "--for-seconds", "600"])
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    d.wait(|_| d.exists("checks"));
    let pool = fs::read_to_string(d.0.path().join("pool.json")).unwrap();
    d.write("pool.json", &pool.replace("\"limit\":12", "\"limit\":13"));
    let out = shift.wait_with_output().unwrap();
    assert!(!out.status.success(), "{out:?}");
    let said = String::from_utf8(out.stderr).unwrap();
    // Either the search or the shift sees it first, and both say what to do.
    assert!(said.contains("pool") && said.contains("changed"), "{said}");
    assert!(said.contains("new ID"), "{said}");
}

/// No job of a campaign can go to such a session, so it allows no more than before.
#[test]
fn a_shift_that_looks_for_work_goes_on_while_a_session_in_the_cloud_is_connected() {
    let d = Fixture::new();
    d.profile("one", &["a", "b"], 2);
    d.write("a", "good");
    d.write("b", "good");
    let shift = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(d.0.path())
        .args(["queue", "work", "--feed", "a=one", "--for-seconds", "120"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    d.wait(|_| d.exists("checks"));
    let connected = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(d.0.path())
        .args(["pool", "--connect", "grok-cloud", "--limit", "3"])
        .output()
        .unwrap();
    assert!(connected.status.success(), "{connected:?}");
    // What it finds from now on is for the new pool.
    d.write("b", "PRIVATE_INPUT");
    let done = d.wait(|status| {
        status["counts"]["verified"] == 1 || !status["consumer_active"].as_bool().unwrap()
    });
    let stop = d.queue(&["stop"]);
    let out = shift.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said} {stop}");
    assert_eq!(done["counts"]["verified"], 1, "{done} {said}");
    assert_eq!(d.calls(), 1);
}

#[test]
fn a_changed_profile_names_its_campaign_and_the_way_forward() {
    let d = Fixture::new();
    d.profile("one", &["a"], 2);
    d.profile("two", &["b"], 2);
    d.write("a", "good");
    d.queue(&["work", "--feed", "unspent=one"]);
    d.queue(&["work", "--feed", "spent=two"]);
    // The advice must not depend on whether the campaign has any grants.
    for (id, profile) in [("unspent", "two"), ("spent", "one")] {
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(d.0.path())
            .args(["queue", "work", "--feed", &format!("{id}={profile}")])
            .output()
            .unwrap();
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(2), "{stderr}");
        assert!(
            stderr.contains(&format!(
                "changed for campaign {id}; restore them to resume it, or use a new ID"
            )),
            "{stderr}"
        );
    }
    let resumed = d.queue(&["work", "--feed", "spent=two", "--feed", "fresh=one"]);
    assert_eq!(resumed["feeds"]["spent"]["jobs"], 1);
    assert_eq!(resumed["feeds"]["fresh"]["counts"], json!({"clean":1}));
}

#[test]
fn mixed_one_shot_rotates_shares_backlog_and_deduplicates_across_ids() {
    let d = Fixture::new();
    d.profile("one", &["a", "later"], 2);
    d.profile("path=two", &["b"], 2);
    let args = [
        "work",
        "--discover",
        "one",
        "--campaign",
        "original",
        "--feed",
        "b=path=two",
        "--feed",
        "copy=path=two",
    ];
    let first = d.queue(&args);
    assert_eq!(
        first["discovery"]["counts"],
        json!({"queued":1,"backlog":1})
    );
    assert_eq!(first["feeds"]["b"]["granted_units"], 1);
    assert_eq!(first["feeds"]["copy"]["counts"], json!({"duplicate":1}));
    assert_eq!(first["feeds"]["copy"]["granted_units"], 0);
    assert_eq!(first["feeds"].as_object().unwrap().len(), 2);
    assert_eq!(first["counts"], json!({"verified":2}));
    let again = d.queue(&args);
    assert_eq!(again["finished"], 1);
    assert_eq!(again["discovery"]["jobs"], 2);
    assert_eq!(again["units"], 3);
    d.write("a", "new revision");
    let spent = d.queue(&["work", "--feed", "original=one"]);
    assert_eq!(spent["feeds"]["original"]["status"], "limit");
    assert_eq!(spent["finished"], 0);
    assert!(spent.get("discovery").is_none());
    assert!(d.queue(&["status"]).get("feeds").is_none());
}

#[test]
fn identical_clean_inputs_are_checked_once_across_feeds() {
    let d = Fixture::new();
    d.profile("one", &["a"], 2);
    d.profile("two", &["b", "a"], 2);
    d.profile("other", &["a"], 2);
    let mut mission: Value =
        serde_json::from_slice(&fs::read(d.0.path().join("other.mission")).unwrap()).unwrap();
    mission["goal"] = json!("A different goal.");
    d.write("other.mission", &mission.to_string());
    d.write("a", "good");
    d.write("b", "good");
    let result = d.queue(&[
        "work",
        "--feed",
        "one=one",
        "--feed",
        "two=two",
        "--feed",
        "other=other",
    ]);
    assert_eq!(result["feeds"]["one"]["counts"], json!({"clean":1}));
    assert_eq!(result["feeds"]["two"]["counts"], json!({"clean":2}));
    assert_eq!(result["feeds"]["other"]["counts"], json!({"clean":1}));
    // One shared check, plus one for the mission that differs.
    assert_eq!(d.checks("a"), 2);
    assert_eq!(d.checks("b"), 1);
    assert!(!d.exists("calls"));
}

#[test]
fn identical_broken_inputs_are_checked_once_across_feeds() {
    let d = Fixture::new();
    d.profile("one", &["noisy"], 2);
    d.profile("two", &["b", "noisy"], 2);
    d.profile("other", &["noisy"], 2);
    let mut mission: Value =
        serde_json::from_slice(&fs::read(d.0.path().join("other.mission")).unwrap()).unwrap();
    mission["goal"] = json!("A different goal.");
    d.write("other.mission", &mission.to_string());
    let result = d.queue(&[
        "work",
        "--feed",
        "one=one",
        "--feed",
        "two=two",
        "--feed",
        "other=other",
    ]);
    assert_eq!(result["feeds"]["one"]["counts"], json!({"check_error":1}));
    assert_eq!(
        result["feeds"]["two"]["counts"],
        json!({"queued":1,"check_error":1})
    );
    assert_eq!(result["feeds"]["other"]["counts"], json!({"check_error":1}));
    // One shared failure, plus one for the mission that differs.
    assert_eq!(d.checks("noisy"), 2);
    assert_eq!(result["counts"], json!({"verified":1}));
}

#[test]
fn timed_feeds_rotate_on_release_without_waiting_an_hour_and_respect_pause() {
    let d = Fixture::new();
    d.profile("broken", &["noisy"], 1);
    d.profile("first", &["noisy-mixed", "a", "last"], 1);
    d.profile("second", &["b"], 1);
    d.profile("third", &["c"], 1);
    d.queue(&["pause"]);
    thread::scope(|scope| {
        let handle = scope.spawn(|| {
            d.queue(&[
                "work",
                "--jobs",
                "1",
                "--for-seconds",
                "30",
                "--interval-seconds",
                "3600",
                "--feed",
                "broken=broken",
                "--feed",
                "first=first",
                "--feed",
                "second=second",
                "--feed",
                "third=third",
            ])
        });
        d.wait(|v| v["feeds"]["third"]["status"] == "paused");
        assert!(!d.exists("checks"));
        d.queue(&["resume"]);
        let live = d.wait(|v| v["counts"]["verified"] == 4);
        assert!(live.get("discovery").is_none());
        assert_eq!(live["feeds"]["second"]["jobs"], 1);
        assert_eq!(live["feeds"]["broken"]["passes"], 2);
        assert_eq!(live["feeds"]["broken"]["status"], "check_error");
        assert_eq!(d.checks("noisy-mixed"), 1);
        assert!(live["feeds"]["first"].get("items").is_none());
        assert_eq!(d.queue(&["stop"])["stop_requested"], true);
        let result = handle.join().unwrap();
        assert_eq!(result["finished"], 4);
        assert_eq!(result["feeds"]["first"]["granted_units"], 2);
        assert_eq!(result["feeds"]["third"]["status"], "limit");
    });
    assert_eq!(
        fs::read_to_string(d.0.path().join("calls")).unwrap(),
        "a\nb\nc\nlast\n"
    );
}

#[test]
fn bad_diagnostics_are_isolated_and_stop_during_a_check_closes_all_feeds() {
    let d = Fixture::new();
    d.profile("one", &["noisy"], 3);
    d.profile("two", &["b"], 3);
    d.profile("three", &["slow"], 3);
    let result = d.queue(&["work", "--feed", "broken=one", "--feed", "good=two"]);
    assert_eq!(result["feeds"]["broken"]["status"], "check_error");
    assert_eq!(result["counts"], json!({"verified":1}));
    thread::scope(|scope| {
        let handle = scope.spawn(|| {
            d.queue(&[
                "work",
                "--for-seconds",
                "30",
                "--discover",
                "three",
                "--campaign",
                "slow",
                "--feed",
                "good=two",
            ])
        });
        // The marker can appear while the status subprocess is returning a
        // pre-scan snapshot. Read again once we know the checker is waiting.
        d.wait(|_| d.exists("ready"));
        let live = d.queue(&["status"]);
        assert_eq!(live["discovery"]["status"], "scanning");
        assert_eq!(live["feeds"]["good"]["jobs"], 1);
        assert_eq!(d.queue(&["stop"])["stop_requested"], true);
        d.write("release", "");
        let result = handle.join().unwrap();
        assert_eq!(result["status"], "stopped");
        assert_eq!(result["discovery"]["status"], "stopped");
        assert_eq!(result["discovery"]["jobs"], 0);
        assert_eq!(d.checks("slow"), 1);
        assert_eq!(result["units"], 1);
    });
}

fn with_missing_source(restore: impl FnOnce(&Fixture) -> Value) {
    let d = Fixture::new();
    d.profile("one", &["a"], 2);
    d.profile("two", &["b"], 2);
    d.write("a", "good");
    d.write("b", "good");
    thread::scope(|scope| {
        let handle = scope.spawn(|| {
            d.queue(&[
                "work",
                "--for-seconds",
                "30",
                "--interval-seconds",
                "3600",
                "--feed",
                "gone=one",
                "--feed",
                "good=two",
            ])
        });
        let both = |v: &Value, status: &str| {
            v["feeds"]["gone"]["status"] == status && v["feeds"]["good"]["status"] == status
        };
        // Progress is saved after each pass, so edits here land in the wait.
        // Pausing wakes that wait without needing a short interval.
        d.wait(|v| both(v, "idle"));
        fs::remove_file(d.0.path().join("a")).unwrap();
        d.queue(&["pause"]);
        d.wait(|v| both(v, "paused"));
        d.write("b", "PRIVATE_INPUT");
        d.queue(&["resume"]);
        d.wait(|v| v["counts"]["verified"] == 1 && v["feeds"]["gone"]["status"] == "check_error");

        let live = restore(&d);
        d.queue(&["stop"]);
        let result = handle.join().unwrap();
        assert_eq!(live["counts"]["verified"], 2, "{live}");
        assert_eq!(result["finished"], 2);
        assert_eq!(result["feeds"]["gone"]["jobs"], 1);
        assert_eq!(result["feeds"]["good"]["jobs"], 1);
    });
}

#[test]
fn a_missing_source_defers_only_its_own_feed_until_it_returns() {
    with_missing_source(|d| {
        d.write("a", "PRIVATE_INPUT");
        d.queue(&["pause"]);
        d.wait(|v| v["feeds"]["gone"]["status"] == "paused");
        d.queue(&["resume"]);
        d.wait(|v| v["counts"]["verified"] == 2)
    });
}

#[test]
fn a_restored_source_resumes_its_discovery_feed_at_once() {
    with_missing_source(|d| {
        d.write("a", "PRIVATE_INPUT");
        let until = Instant::now() + Duration::from_secs(10);
        d.wait(|v| v["counts"]["verified"] == 2 || Instant::now() >= until)
    });
}

#[test]
fn an_unreadable_source_defers_only_its_own_feed_until_it_is_text_again() {
    let d = Fixture::new();
    d.profile("one", &["a"], 2);
    d.profile("two", &["b"], 2);
    d.write("a", "good");
    d.write("b", "good");
    thread::scope(|scope| {
        let handle = scope.spawn(|| {
            d.queue(&[
                "work",
                "--for-seconds",
                "30",
                "--interval-seconds",
                "3600",
                "--feed",
                "torn=one",
                "--feed",
                "good=two",
            ])
        });
        let both = |v: &Value, status: &str| {
            v["feeds"]["torn"]["status"] == status && v["feeds"]["good"]["status"] == status
        };
        d.wait(|v| both(v, "idle"));
        // The first byte of a two-byte character, as a cut-off write leaves.
        fs::write(d.0.path().join("a"), b"caf\xc3").unwrap();
        d.queue(&["pause"]);
        d.wait(|v| both(v, "paused"));
        d.write("b", "PRIVATE_INPUT");
        d.queue(&["resume"]);
        d.wait(|v| v["counts"]["verified"] == 1 && v["feeds"]["torn"]["status"] == "check_error");

        d.write("a", "PRIVATE_INPUT");
        d.queue(&["pause"]);
        d.wait(|v| v["feeds"]["torn"]["status"] == "paused");
        d.queue(&["resume"]);
        d.wait(|v| v["counts"]["verified"] == 2);
        d.queue(&["stop"]);
        let result = handle.join().unwrap();
        assert_eq!(result["finished"], 2);
        assert_eq!(result["feeds"]["torn"]["jobs"], 1);
        assert_eq!(result["feeds"]["good"]["jobs"], 1);
    });
}

#[test]
fn a_file_that_is_being_saved_ends_no_shift() {
    let d = Fixture::new();
    d.profile("one", &["a"], 2);
    d.write("a", "good");
    thread::scope(|scope| {
        let handle = scope.spawn(|| {
            d.queue(&[
                "work",
                "--for-seconds",
                "60",
                "--interval-seconds",
                "1",
                "--feed",
                "one=one",
            ])
        });
        let passes = |v: &Value| v["feeds"]["one"]["passes"].as_u64().unwrap_or(0);
        for (file, cut) in [
            ("pool.json", true),
            ("one", true),
            ("one.mission", true),
            ("check", false),
        ] {
            let before = passes(&d.wait(|v| passes(v) > 0));
            let path = d.0.path().join(file);
            let whole = fs::read_to_string(&path).unwrap();
            if cut {
                fs::write(&path, &whole[..whole.len() / 2]).unwrap();
            } else {
                fs::remove_file(&path).unwrap();
            }
            // Longer than the pause between two looks.
            thread::sleep(Duration::from_millis(1500));
            d.write(file, &whole);
            d.wait(|v| passes(v) > before + 1);
        }
        // It still finds what is wrong.
        d.write("a", "PRIVATE_INPUT");
        d.wait(|v| v["counts"]["verified"] == 1);
        d.queue(&["stop"]);
        let result = handle.join().unwrap();
        assert_eq!(result["status"], "stopped");
        assert_eq!(result["feeds"]["one"]["jobs"], 1);
    });
}

#[test]
fn a_backlog_holds_while_no_agent_can_take_the_jobs() {
    let d = Fixture::new();
    d.profile("one", &["a", "b", "c"], 1);
    let mut mission: Value =
        serde_json::from_slice(&fs::read(d.0.path().join("one.mission")).unwrap()).unwrap();
    mission["requires"] = json!(["missing"]);
    d.write("one.mission", &mission.to_string());
    for _ in 0..2 {
        let out = d.queue(&["work", "--feed", "night=one"]);
        assert_eq!(out["counts"], json!({"blocked":1}));
        assert_eq!(out["feeds"]["night"]["granted_units"], 1);
    }
    // What waits for a person elsewhere takes no room from another campaign.
    d.profile("two", &["x"], 1);
    let out = d.queue(&["work", "--feed", "day=two"]);
    assert_eq!(out["counts"], json!({"blocked":1,"verified":1}));
}

#[test]
fn a_stale_blocked_job_releases_its_path_before_the_next_interval() {
    let d = Fixture::new();
    d.profile("old", &["a"], 1);
    let mut mission: Value =
        serde_json::from_slice(&fs::read(d.0.path().join("old.mission")).unwrap()).unwrap();
    mission["requires"] = json!(["missing"]);
    d.write("old.mission", &mission.to_string());
    let before = d.queue(&["work", "--feed", "stale=old"]);
    assert_eq!(before["counts"], json!({"blocked":1}));
    assert!(!d.exists("calls"));

    d.profile("current", &["a"], 1);
    d.write("a", "revised");
    thread::scope(|scope| {
        let handle = scope.spawn(|| {
            d.queue(&[
                "work",
                "--feed",
                "fresh=current",
                "--for-seconds",
                "20",
                "--interval-seconds",
                "3600",
            ])
        });
        let live = d.wait(|v| v["counts"]["verified"] == 1);
        assert_eq!(live["counts"], json!({"held":1,"verified":1}));
        assert_eq!(d.queue(&["stop"])["stop_requested"], true);
        let result = handle.join().unwrap();
        assert_eq!(result["units"], 1);
        assert_eq!(result["feeds"]["fresh"]["jobs"], 1);
    });
}

#[test]
fn symlinked_discovery_pin_is_rejected() {
    let d = Fixture::new();
    d.profile("one", &["a"], 2);
    d.queue(&["work", "--feed", "real=one"]);
    let dir = d.0.path().join(".spool/queue/discovery");
    std::os::unix::fs::symlink(dir.join("real.json"), dir.join("linked.json")).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(d.0.path())
        .args(["queue", "work", "--feed", "linked=one"])
        .output()
        .unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    // Name the bad file and both ways forward.
    assert!(
        stderr.contains(
            "discovery/linked.json for campaign linked is not a regular file; restore the original file to resume it, or use a new ID"
        ),
        "{stderr}"
    );
}

#[test]
fn idle_feeds_reuse_clean_verdicts_checked_during_a_refill() {
    let d = Fixture::new();
    d.write(
        "worker.py",
        r#"import json, sys, time
from pathlib import Path
name, = json.load(sys.stdin)["writable"]
root = Path(__file__).parent
if name == "b":
    (root / "working").write_text("")
    while not (root / "finish").exists():
        time.sleep(0.05)
with (root / "calls").open("a") as out:
    print(name, file=out)
print(json.dumps({"brief":"fix", "edits":{name:"good"}}))
"#,
    );
    d.profile("one", &["a", "b", "c"], 1);
    d.profile("two", &["a"], 1);
    d.write("a", "good");
    thread::scope(|scope| {
        let handle = scope.spawn(|| {
            d.queue(&[
                "work",
                "--jobs",
                "1",
                "--for-seconds",
                "30",
                "--interval-seconds",
                "3600",
                "--feed",
                "one=one",
                "--feed",
                "two=two",
            ])
        });
        d.wait(|v| d.exists("working") && v["feeds"]["two"]["status"] == "idle");
        assert_eq!(d.checks("a"), 1);
        d.write("a", "good\n");
        d.write("finish", "");
        d.wait(|v| v["counts"]["verified"] == 2);
        assert_eq!(d.checks("a"), 2);
        d.queue(&["pause"]);
        d.wait(|v| v["feeds"]["two"]["status"] == "paused");
        d.queue(&["resume"]);
        d.wait(|v| v["feeds"]["two"]["status"] == "idle");
        d.queue(&["stop"]);
        let result = handle.join().unwrap();
        assert_eq!(result["finished"], 2);
        assert_eq!(d.checks("a"), 2);
    });
}

#[test]
fn symlinked_discovery_dir_is_rejected() {
    let d = Fixture::new();
    d.profile("one", &["a"], 2);
    let outside = d.0.path().join("outside");
    fs::create_dir(&outside).unwrap();
    let queue = d.0.path().join(".spool/queue");
    fs::create_dir_all(&queue).unwrap();
    std::os::unix::fs::symlink(&outside, queue.join("discovery")).unwrap();
    d.invoke(&["work", "--feed", "a=one"], 2);
    assert!(!outside.join("a.json").exists());
}

#[test]
fn a_source_removed_during_a_check_defers_only_its_own_feed() {
    let d = Fixture::new();
    d.profile("one", &["slow"], 2);
    d.profile("two", &["b"], 2);
    thread::scope(|scope| {
        let handle = scope.spawn(|| d.queue(&["work", "--feed", "gone=one", "--feed", "good=two"]));
        d.wait(|_| d.exists("ready"));
        fs::remove_file(d.0.path().join("slow")).unwrap();
        d.write("release", "");
        let result = handle.join().unwrap();
        assert_eq!(result["feeds"]["gone"]["status"], "check_error");
        assert_eq!(result["feeds"]["gone"]["jobs"], 0);
        assert_eq!(result["feeds"]["good"]["jobs"], 1);
        assert_eq!(result["counts"], json!({"verified": 1}));
    });
}

#[test]
fn shared_clean_verdicts_persist_and_keep_prior_clean_cache() {
    let d = Fixture::new();
    d.profile("one", &["a"], 2);
    d.profile("two", &["b", "a"], 2);
    d.profile("three", &["a"], 2);
    d.write("a", "good");
    d.write("b", "good");
    d.queue(&["work", "--feed", "two=two"]);
    assert_eq!(d.checks("a"), 1);
    assert_eq!(d.checks("b"), 1);
    d.queue(&["work", "--feed", "one=one", "--feed", "two=two"]);
    assert_eq!(d.checks("a"), 2);
    assert_eq!(d.checks("b"), 1);
    d.queue(&["work", "--feed", "one=one", "--feed", "three=three"]);
    assert_eq!(d.checks("a"), 2);
    d.queue(&["work", "--feed", "three=three"]);
    assert_eq!(d.checks("a"), 2);
}

#[test]
fn persisted_clean_verdicts_after_the_first_target_are_shared_across_feeds() {
    let d = Fixture::new();
    d.profile("one", &["a", "b", "c"], 2);
    d.profile("two", &["a", "b", "c"], 2);
    for file in ["a", "b", "c"] {
        d.write(file, "good");
    }
    d.queue(&["work", "--feed", "one=one"]);
    assert_eq!(d.checks("a"), 1);
    assert_eq!(d.checks("b"), 1);
    assert_eq!(d.checks("c"), 1);
    let result = d.queue(&["work", "--feed", "one=one", "--feed", "two=two"]);
    assert_eq!(result["feeds"]["one"]["counts"], json!({"clean": 3}));
    assert_eq!(result["feeds"]["two"]["counts"], json!({"clean": 3}));
    assert_eq!(d.checks("a"), 1);
    assert_eq!(d.checks("b"), 1);
    assert_eq!(d.checks("c"), 1);
    d.queue(&["work", "--feed", "two=two"]);
    assert_eq!(d.checks("a"), 1);
    assert_eq!(d.checks("b"), 1);
    assert_eq!(d.checks("c"), 1);
}

#[test]
fn symlinked_discovery_clean_dir_is_rejected() {
    let d = Fixture::new();
    d.profile("one", &["a"], 2);
    d.write("a", "good");
    let outside = d.0.path().join("outside");
    fs::create_dir(&outside).unwrap();
    let queue = d.0.path().join(".spool/queue");
    fs::create_dir_all(&queue).unwrap();
    std::os::unix::fs::symlink(&outside, queue.join("discovery-clean")).unwrap();
    d.invoke(&["work", "--feed", "a=one"], 2);
    assert!(!outside.join("a.json").exists());
}

#[test]
fn symlinked_discovery_dir_names_the_path_and_the_way_forward() {
    let d = Fixture::new();
    d.profile("one", &["a"], 2);
    let outside = d.0.path().join("outside");
    fs::create_dir(&outside).unwrap();
    let queue = d.0.path().join(".spool/queue");
    fs::create_dir_all(&queue).unwrap();
    std::os::unix::fs::symlink(&outside, queue.join("discovery")).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(d.0.path())
        .args(["queue", "work", "--feed", "a=one"])
        .output()
        .unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains(
            "discovery is not a directory; remove it or replace it with a real directory"
        ),
        "{stderr}"
    );
}

#[test]
fn non_file_discovery_clean_cache_is_rejected_before_checking() {
    let d = Fixture::new();
    d.profile("one", &["a"], 2);
    d.write("a", "good");
    let clean = d.0.path().join(".spool/queue/discovery-clean");
    fs::create_dir_all(clean.join("a.json")).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(d.0.path())
        .args(["queue", "work", "--feed", "a=one"])
        .output()
        .unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains(
            "discovery-clean/a.json for campaign a is not a regular file; remove it or replace it with a regular file"
        ),
        "{stderr}"
    );
    assert!(!d.exists(".spool/queue/discovery/a.json"));
    assert!(!d.exists("checks"));
}

#[test]
fn malformed_discovery_pin_names_the_campaign_and_the_way_forward() {
    let d = Fixture::new();
    d.profile("one", &["a"], 2);
    d.write("a", "good");
    let dir = d.0.path().join(".spool/queue/discovery");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("broken.json"), "{").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(d.0.path())
        .args(["queue", "work", "--feed", "broken=one"])
        .output()
        .unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains(
            "discovery/broken.json for campaign broken is unreadable; restore the original file to resume it, or use a new ID"
        ),
        "{stderr}"
    );
    assert!(!d.exists("checks"));
}

#[test]
fn changed_authority_ends_a_shift_even_when_the_old_source_is_missing() {
    let d = Fixture::new();
    d.profile("one", &["a"], 2);
    d.write("a", "good");
    d.write("b", "good");
    let mut shift = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(d.0.path())
        .args([
            "queue",
            "work",
            "--for-seconds",
            "30",
            "--interval-seconds",
            "3600",
            "--feed",
            "gone=one",
        ])
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    d.wait(|v| v["feeds"]["gone"]["status"] == "idle");
    fs::remove_file(d.0.path().join("a")).unwrap();
    let mut mission: Value =
        serde_json::from_slice(&fs::read(d.0.path().join("one.mission")).unwrap()).unwrap();
    mission["files"] = json!(["b"]);
    mission["writable"] = json!(["b"]);
    d.write("one.mission", &mission.to_string());
    d.queue(&["pause"]);
    let until = Instant::now() + Duration::from_secs(2);
    while shift.try_wait().unwrap().is_none() && Instant::now() < until {
        thread::sleep(Duration::from_millis(50));
    }
    if shift.try_wait().unwrap().is_none() {
        d.queue(&["resume"]);
        let until = Instant::now() + Duration::from_secs(2);
        while shift.try_wait().unwrap().is_none() && Instant::now() < until {
            thread::sleep(Duration::from_millis(50));
        }
    }
    if shift.try_wait().unwrap().is_none() {
        d.queue(&["stop"]);
    }
    let out = shift.wait_with_output().unwrap();
    assert!(!out.status.success(), "{out:?}");
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(
        stderr.contains("discovery profile, mission, pool or verifier changed"),
        "{stderr}"
    );
}

#[test]
fn a_mid_shift_authority_change_names_its_campaign_and_the_way_forward() {
    let d = Fixture::new();
    d.profile("one", &["a"], 2);
    d.profile("two", &["b"], 2);
    d.write("a", "good");
    d.write("b", "good");
    let mut shift = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(d.0.path())
        .args([
            "queue",
            "work",
            "--for-seconds",
            "30",
            "--interval-seconds",
            "3600",
            "--feed",
            "one=one",
            "--feed",
            "two=two",
        ])
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    d.wait(|v| v["feeds"]["one"]["status"] == "idle" && v["feeds"]["two"]["status"] == "idle");
    let mut mission: Value =
        serde_json::from_slice(&fs::read(d.0.path().join("two.mission")).unwrap()).unwrap();
    mission["goal"] = json!("A different goal.");
    d.write("two.mission", &mission.to_string());
    d.queue(&["pause"]);
    let until = Instant::now() + Duration::from_secs(2);
    while shift.try_wait().unwrap().is_none() && Instant::now() < until {
        thread::sleep(Duration::from_millis(50));
    }
    if shift.try_wait().unwrap().is_none() {
        d.queue(&["resume"]);
        let until = Instant::now() + Duration::from_secs(2);
        while shift.try_wait().unwrap().is_none() && Instant::now() < until {
            thread::sleep(Duration::from_millis(50));
        }
    }
    if shift.try_wait().unwrap().is_none() {
        d.queue(&["stop"]);
    }
    let out = shift.wait_with_output().unwrap();
    assert!(!out.status.success(), "{out:?}");
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(
        stderr.contains(
            "discovery profile, mission, pool or verifier changed for campaign two; restore them to resume it, or use a new ID to start a new budget"
        ),
        "{stderr}"
    );
}
