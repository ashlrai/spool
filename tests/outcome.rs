//! Verified outcomes from a made-up queue ledger. Nothing is charged.
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn spool(root: &Path) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["outcome"])
        .current_dir(root)
        .env("HOME", root)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

fn ledger(root: &Path, lines: &[Value]) {
    let dir = root.join(".spool/queue");
    fs::create_dir_all(&dir).unwrap();
    let mut file = fs::File::create(dir.join("outcomes.jsonl")).unwrap();
    for line in lines {
        writeln!(file, "{line}").unwrap();
    }
}

#[test]
fn a_merge_whose_checks_passed_counts_once() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    ledger(
        root,
        &[
            json!({"pr":7,"merged":true,"checks":"passed","at":1_000}),
            json!({"pr":7,"merged":true,"checks":"passed","at":1_100}),
        ],
    );
    let said = spool(root);
    assert_eq!(said["verified_outcome"], 1);
    assert_eq!(said["billing"]["outcome"], false);
}

#[test]
fn a_revert_inside_the_window_uncounts_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    ledger(
        root,
        &[
            json!({"pr":7,"merged":true,"checks":"passed","at":1_000}),
            json!({"pr":7,"reverted":true,"at":1_000 + 60}),
        ],
    );
    assert_eq!(spool(root)["verified_outcome"], 0);
}

#[test]
fn an_agents_word_is_not_enough() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    ledger(
        root,
        &[json!({"pr":7,"said":"merged and checked","at":1_000})],
    );
    assert_eq!(spool(root)["verified_outcome"], 0);
}
