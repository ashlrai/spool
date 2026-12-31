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
    // Four full bursts and four while 100 primaries are silent.
    assert_eq!(report["heartbeats"], 4 * 1_000 + 4 * 900);
    assert_eq!(report["failovers"], 100);
    assert_eq!(report["session_starts"], 2_000);
    assert_eq!(report["duplicate_job_ids"], json!([]));
    assert_eq!(report["missing_job_ids"], json!([]));
    assert!((1..200).contains(&report["heartbeat_p99_ms"].as_u64().unwrap()));
    // Only 32 of the 7,600 replies take the maximum of 160 ms.
    assert_eq!(report["heartbeat_p99_ms"], 155);
    assert!((20_000..30_000).contains(&report["max_failover_ms"].as_u64().unwrap()));
}

#[test]
fn repeating_a_primary_job_on_takeover_fails_even_with_2000_starts() {
    let report = run(&["--duplicate"], 1);
    assert_eq!(report["session_starts"], 2_000);
    assert_eq!(report["duplicate_job_ids"], json!(["tenant-0-job-1"]));
    assert_eq!(report["missing_job_ids"], json!(["tenant-0-job-2"]));
}

#[test]
fn a_heartbeat_p99_of_exactly_200_ms_fails() {
    let report = run(&["--heartbeat-slots", "25"], 1);
    assert_eq!(report["heartbeat_p99_ms"], 200);
    assert_eq!(report["failovers"], 100);
}

#[test]
fn failover_includes_waiting_for_a_session_slot() {
    let report = run(&["--session-slots", "5"], 1);
    assert_eq!(report["session_starts"], 2_000);
    assert_eq!(report["max_failover_ms"], 35_000);
}
