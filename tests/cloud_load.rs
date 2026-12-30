use serde_json::{Value, json};
use std::{path::Path, process::Command};

fn run(args: &[&str], expected_exit: i32) -> Value {
    let scratch = tempfile::tempdir().unwrap();
    let python = if cfg!(windows) { "python" } else { "python3" };
    let out = Command::new(python)
        .current_dir(scratch.path())
        .args(["-I", "-S", "-B"])
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("bench/cloud_load.py"))
        .args(args)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(expected_exit), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn heartbeats_continue_while_standbys_start_work() {
    let report = run(&[], 0);
    assert_eq!(report["tenants"], 1_000);
    assert!(report["heartbeats"].as_u64().unwrap() > 1_000);
    assert_eq!(report["failovers"], 100);
    assert_eq!(report["session_starts"], 2_000);
    assert_eq!(report["duplicate_job_ids"], json!([]));
    assert_eq!(report["missing_job_ids"], json!([]));
    assert!((1..200).contains(&report["heartbeat_p99_ms"].as_u64().unwrap()));
    assert!((20_000..30_000).contains(&report["max_failover_ms"].as_u64().unwrap()));
}

#[test]
fn repeating_a_primary_job_on_takeover_fails_even_with_2000_starts() {
    let report = run(&["--duplicate"], 1);
    assert_eq!(report["session_starts"], 2_000);
    assert_eq!(report["duplicate_job_ids"], json!(["tenant-0-job-1"]));
    assert_eq!(report["missing_job_ids"], json!(["tenant-0-job-2"]));
}
