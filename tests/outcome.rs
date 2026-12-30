//! Verified outcomes, from what the loop writes about each change that arrived. Nothing is
//! charged.
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
};

const DAY: u64 = 86_400;

fn outcomes(root: &Path, args: &[&str]) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(args)
        .arg("outcome")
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
    let said: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(said["billing"]["outcome"], false);
    said["verified_outcome"].clone()
}

fn arrived(root: &Path, lines: &[Value]) {
    let dir = root.join(".spool/queue");
    fs::create_dir_all(&dir).unwrap();
    let lines: String = lines.iter().map(|line| format!("{line}\n")).collect();
    fs::write(dir.join("arrived.jsonl"), lines).unwrap();
}

/// A change that came with a pull request whose checks had passed.
fn change(job: &str, number: u64, at: u64) -> Value {
    let request = format!("https://github.com/acme/app/pull/{number}");
    json!({"job":job,"area":"code","to":"main","at":at,"took":{},"request":request,"passed":true})
}

/// A change that takes these back.
fn undo(jobs: &[&str], number: u64, at: u64) -> Value {
    let mut row = change(&format!("undo-main-{number}"), number, at);
    row["undoes"] = json!(jobs);
    row
}

fn count(lines: &[Value]) -> Value {
    let dir = tempfile::tempdir().unwrap();
    arrived(dir.path(), lines);
    outcomes(dir.path(), &[])
}

#[test]
fn a_pull_request_whose_checks_passed_counts_once() {
    // However many changes it had, and also when a crash had one written down twice.
    let (a, b) = (change("a", 7, 1_000), change("b", 7, 1_000));
    assert_eq!(count(&[a.clone(), b, a]), 1);
    assert_eq!(count(&[change("a", 7, 1_000), change("b", 8, 2_000)]), 2);
    // Two projects can have the same number.
    let mut other = change("b", 7, 1_000);
    other["request"] = json!("https://github.com/acme/site/pull/7");
    assert_eq!(count(&[change("a", 7, 1_000), other]), 2);
    assert_eq!(count(&[]), 0);
}

#[test]
fn one_that_was_taken_back_within_the_window_does_not_count() {
    let made = [change("a", 7, 1_000), change("b", 7, 1_000)];
    let and = |more: &[Value]| count(&[&made[..], more].concat());
    // What takes something back is no result of its own.
    assert_eq!(and(&[undo(&["a", "b"], 8, 1_060)]), 0);
    assert_eq!(and(&[undo(&["a"], 8, 1_060), undo(&["b"], 9, 1_070)]), 0);
    // The rest of it stayed.
    assert_eq!(and(&[undo(&["a"], 8, 1_060)]), 1);
    // The window is over.
    assert_eq!(and(&[undo(&["a", "b"], 8, 1_001 + 7 * DAY)]), 1);
    // A change that writes on the same lines takes nothing back.
    let mut later = change("c", 8, 1_060);
    later["undoes"] = json!(["a", "b"]);
    assert_eq!(and(&[later]), 2);
}

#[test]
fn a_word_or_a_failed_check_is_not_enough() {
    let mut failed = change("a", 7, 1_000);
    failed["passed"] = json!(false);
    let mut unsaid = change("b", 8, 1_000);
    unsaid.as_object_mut().unwrap().remove("passed");
    // It landed here only, so no pull request brought it anywhere.
    let mut here = change("c", 9, 1_000);
    here.as_object_mut().unwrap().remove("request");
    let said = json!({"job":"d","said":"merged and checked","at":1_000});
    assert_eq!(count(&[failed, unsaid, here, said]), 0);
}

#[test]
fn the_factory_that_was_chosen_is_counted_and_not_the_folder_it_is_asked_from() {
    let dir = tempfile::tempdir().unwrap();
    let factory = dir.path().join("factory");
    arrived(&factory, &[change("a", 7, 1_000)]);
    let pool = factory.join("spool.json");
    let pool = pool.to_str().unwrap();
    assert_eq!(outcomes(dir.path(), &["--pool", pool]), 1);
    assert_eq!(outcomes(dir.path(), &[]), 0);
}
