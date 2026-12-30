//! The writer lease moves only after the holder is offline, and a stale epoch
//! cannot start a job. The clock is made up.
use serde_json::Value;
use std::{fs, process::Command};

const SPOOL: &str = env!("CARGO_BIN_EXE_spool");

struct Factory(tempfile::TempDir);

impl Factory {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let group = serde_json::json!({"billing":"local","slots":1,"limit":100});
        let worker =
            serde_json::json!({"group":"a","units":1,"context_bytes":8192,"command":["true"]});
        let pool = serde_json::json!({"version":1,"default":"a","groups":{"a":group},
            "resources":{"a":worker},"actions":{"a":{"writer":"a"}}});
        fs::write(dir.path().join("pool.json"), pool.to_string()).unwrap();
        Self(dir)
    }
    fn lease(&self, at: u64, args: &[&str]) -> Value {
        let out = Command::new(SPOOL)
            .arg("--pool")
            .arg(self.0.path().join("pool.json"))
            .args(["--json", "lease", "--at", &at.to_string()])
            .args(args)
            .current_dir(self.0.path())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }
    fn lease_fails(&self, at: u64, args: &[&str]) -> String {
        let out = Command::new(SPOOL)
            .arg("--pool")
            .arg(self.0.path().join("pool.json"))
            .args(["--json", "lease", "--at", &at.to_string()])
            .args(args)
            .current_dir(self.0.path())
            .output()
            .unwrap();
        assert!(!out.status.success());
        String::from_utf8_lossy(&out.stderr).into_owned()
    }
}

#[test]
fn a_blip_keeps_the_lease_and_a_quiet_holder_loses_it() {
    let factory = Factory::new();
    let held = factory.lease(1_000, &["beat", "--host", "laptop"]);
    assert_eq!(held["holder"], "laptop");
    assert_eq!(held["epoch"], 1);
    let blip = factory.lease_fails(1_014, &["claim", "--host", "standby"]);
    assert!(blip.contains("not offline"), "{blip}");
    let still = factory.lease(1_014, &["status"]);
    assert_eq!(still["holder"], "laptop");
    assert_eq!(still["epoch"], 1);
    let taken = factory.lease(1_025, &["claim", "--host", "standby"]);
    assert_eq!(taken["holder"], "standby");
    assert_eq!(taken["epoch"], 2);
}

#[test]
fn a_stale_epoch_cannot_dispatch_and_a_job_starts_once() {
    let factory = Factory::new();
    factory.lease(1_000, &["beat", "--host", "laptop"]);
    factory.lease(
        1_000,
        &[
            "dispatch", "--host", "laptop", "--epoch", "1", "--job", "one",
        ],
    );
    let again = factory.lease_fails(
        1_000,
        &[
            "dispatch", "--host", "laptop", "--epoch", "1", "--job", "one",
        ],
    );
    assert!(again.contains("not started twice"), "{again}");
    factory.lease(1_025, &["claim", "--host", "standby"]);
    let stale = factory.lease_fails(
        1_025,
        &[
            "dispatch", "--host", "standby", "--epoch", "1", "--job", "two",
        ],
    );
    assert!(stale.contains("stale epoch"), "{stale}");
    let started = factory.lease(
        1_025,
        &[
            "dispatch", "--host", "standby", "--epoch", "2", "--job", "two",
        ],
    );
    assert_eq!(started["started"], serde_json::json!(["two"]));
}

#[test]
fn handback_waits_for_a_checkpoint_then_the_laptop_claims_the_next_epoch() {
    let factory = Factory::new();
    factory.lease(1_000, &["beat", "--host", "laptop"]);
    factory.lease(1_025, &["claim", "--host", "standby"]);
    let early = factory.lease_fails(1_030, &["handback", "--host", "laptop"]);
    assert!(early.contains("checkpoint"), "{early}");
    factory.lease(1_030, &["checkpoint"]);
    let back = factory.lease(1_031, &["handback", "--host", "laptop"]);
    assert_eq!(back["holder"], "laptop");
    assert_eq!(back["epoch"], 3);
}
