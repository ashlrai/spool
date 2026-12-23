//! Grow a regression suite, carry passing cases forward and stop when covered.
//! Only the candidate data leaves the worker process.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

#[path = "../src/odd.rs"]
mod odd;

const BIN: &str = env!("CARGO_BIN_EXE_spool");

fn read(mut cmd: Command, root: &Path, code: i32) -> Value {
    let output = cmd.current_dir(root).output().unwrap();
    assert_eq!(output.status.code(), Some(code), "{cmd:?} {output:?}");
    if code == 2 {
        assert!(output.stdout.is_empty());
        return Value::Null;
    }
    serde_json::from_slice(&output.stdout).unwrap()
}

fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("contract.py"),
        r#"
FAMILY = "parity"
TARGETS = {"even": "One even integer", "odd": "One odd integer"}
def evaluate(case):
    return {"even" if case[0] % 2 == 0 else "odd"}
"#,
    )
    .unwrap();
    fs::write(
        root.join("propose.py"),
        r#"
import json, sys
from pathlib import Path
key, = json.load(sys.stdin)["writable"]
with Path(__file__).with_name("calls").open("a") as out:
    print(sys.argv[1], key, file=out)
print(json.dumps({"brief":"proposal", "edits": {key: sys.argv[1]}}))
"#,
    )
    .unwrap();
    let worker = |answer| {
        json!({"group":"cpu","units":1,"context_bytes":8192,
              "command":["python3","-I","-S",root.join("propose.py"),answer]})
    };
    let pool = json!({"version":1,"default":"first",
        "groups":{"cpu":{"slots":2,"limit":5,"billing":"local"}},
        "resources":{"first":worker("[2]"),"next":worker("[3]")},
        "actions":{"first":{"writer":"first"},"next":{"writer":"next"}}});
    fs::write(root.join("pool.json"), pool.to_string()).unwrap();
    dir
}

fn corpus(root: &Path, verb: &str, args: &[&str], code: i32) -> Value {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/discover/corpus.py");
    let mut cmd = Command::new("python3");
    cmd.args(["-I", "-S"])
        .arg(&script)
        .args([verb, "contract.py"])
        .args(args);
    if matches!(verb, "collect" | "recover" | "drive") {
        cmd.args(["--pool", "pool.json", "--spool", BIN]);
    }
    read(cmd, root, code)
}

#[test]
fn odd_text_has_up_to_three_changes() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    // Each example repeats its own letter, so a change brings in at most one other.
    let valid = ('A'..='H').map(|c| format!("{c}{c} ").repeat(8)).collect();
    let most = Arc::new(AtomicUsize::new(0));
    let seen = most.clone();
    odd::each(valid, move |text| {
        let letters = (b'A'..=b'H')
            .filter(|c| text.windows(2).any(|pair| pair == [*c, *c]))
            .count();
        seen.fetch_max(letters.saturating_sub(1), Ordering::Relaxed);
        true
    });
    assert_eq!(most.load(Ordering::Relaxed), 3);
}

#[test]
fn a_huge_odd_text_does_not_flood_the_log() {
    let named = |example: String| {
        let failed = std::panic::catch_unwind(|| odd::each(vec![example], |_| false));
        failed
            .unwrap_err()
            .downcast_ref::<String>()
            .unwrap()
            .clone()
    };
    let short = named("[1]".to_string());
    assert!(short.contains("no answer to [1]"), "{short}");
    let long = named("\0".repeat(100_000));
    assert!(long.len() < 20_000, "{} bytes in the log", long.len());
    assert!(long.contains("of 100000 bytes"));
}

#[test]
fn a_reader_that_takes_only_the_examples_is_refused() {
    let failed = std::panic::catch_unwind(|| {
        odd::each(vec!["[1]".to_string()], |text| text == b"[1]");
    });
    let error = failed.expect_err("unchanged examples were counted");
    let error = error.downcast_ref::<String>().unwrap();
    assert!(error.contains("took only 0"), "{error}");
}

#[test]
fn a_reader_that_takes_only_empty_odd_text_is_refused() {
    let failed = std::panic::catch_unwind(|| {
        odd::each(vec!["[1]".to_string()], |text| {
            text == b"[1]" || text.is_empty()
        });
    });
    let error = failed.expect_err("repeated empty text was counted");
    let error = error.downcast_ref::<String>().unwrap();
    assert!(error.contains("took only 1"), "{error}");
}

#[test]
fn odd_text_that_comes_up_again_is_not_read_again() {
    use std::{
        collections::HashSet,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
    };
    let repeats = Arc::new(AtomicUsize::new(0));
    let again = repeats.clone();
    let mut seen = HashSet::new();
    odd::each(vec!["[1]".to_string()], move |text| {
        if !seen.insert(text.to_vec()) {
            again.fetch_add(1, Ordering::Relaxed);
        }
        true
    });
    assert_eq!(repeats.load(Ordering::Relaxed), 0);
}

#[test]
fn second_team_gets_only_missing_cases_and_cannot_replace_the_corpus() {
    let dir = fixture();
    let root = dir.path();
    let run = |verb: &str, args: &[&str], code| corpus(root, verb, args, code);
    let work = |feed: &str| {
        let mut cmd = Command::new(BIN);
        cmd.args(["queue", "work", "--all-in", "--feed", feed]);
        read(cmd, root, 0)
    };
    run(
        "prepare",
        &["start", "--resource", "first", "--units", "1"],
        0,
    );
    let next = ["start", "--id", "pass1", "--resource", "next"];
    run("recover", &next, 2);
    assert!(!root.join("start/recovery").exists());
    let original = work("pass1=start/profile.json");
    assert_eq!(original["counts"], json!({"verified":1,"failed":1}));
    let partial = ["start", "--id", "pass1", "--out", "seed.json"];
    assert_eq!(run("collect", &partial, 1)["written"], false);
    assert!(!root.join("seed.json").exists());
    run(
        "recover",
        &["start", "--id", "different", "--resource", "next"],
        2,
    );
    assert!(!root.join("start/recovery").exists());
    let retry = run("recover", &next, 0);
    run("recover", &next, 2);
    assert_eq!(retry["missing"], json!(["odd"]));
    assert_eq!(retry["prior"], json!({"even":"verified","odd":"failed"}));
    let second = work("pass2=start/recovery/profile.json");
    assert_eq!(second["finished"], 1);
    assert_eq!(second["feeds"]["pass2"]["granted_units"], 1);
    let collect = ["start/recovery", "--id", "pass2", "--out", "seed.json"];
    assert_eq!(run("collect", &collect, 0)["added"], 1);
    run("collect", &collect, 2);
    assert_eq!(
        run("audit", &["--seed", "seed.json"], 0)["covered"],
        json!(["even", "odd"])
    );
    run(
        "prepare",
        &["done", "--resource", "next", "--seed", "seed.json"],
        0,
    );
    let complete = work("pass3=done/profile.json");
    assert_eq!(complete["feeds"]["pass3"]["counts"], json!({"clean":2}));
    assert_eq!(complete["finished"], 0);
    assert_eq!(complete["units"], 3);
    let calls = fs::read_to_string(root.join("calls")).unwrap();
    assert_eq!(calls.lines().count(), 3);
    assert_eq!(calls.lines().last(), Some("[3] case-odd.json"));
}

#[test]
fn drive_restarts_between_passes_and_pays_only_for_missing_cases() {
    let dir = fixture();
    let root = dir.path();
    let run = |verb: &str, args: &[&str], code| corpus(root, verb, args, code);
    let cli = |commands: &[&str]| {
        let mut cmd = Command::new(BIN);
        cmd.arg("queue").args(commands);
        read(cmd, root, 0)
    };
    run(
        "prepare",
        &["jobs", "--resource", "first", "--units", "1"],
        0,
    );
    let drive = |id: &str, backup: &str, options: &[&str], code| {
        let mut args = vec!["jobs", "--id", id, "--backup", backup];
        args.extend_from_slice(options);
        run("drive", &args, code)
    };
    let submit = ["--submit", "--budget", "4"];
    let tick = |code| drive("one", "next", &submit, code);
    let preview = drive("one", "next", &[], 0);
    assert_eq!(preview["max_units"], 4);
    assert_eq!(preview["status"], "preview");
    assert!(!root.join("jobs/drive.json").exists());
    drive("one", "next", &["--budget", "3", "--submit"], 2);
    drive("one", "first", &submit, 2);
    assert!(!root.join("jobs/drive.json").exists());
    cli(&["pause"]);
    assert_eq!(tick(1)["status"], "paused");
    assert_eq!(cli(&["status"])["counts"], json!({}));
    cli(&["resume"]);
    assert_eq!(tick(1)["status"], "waiting");
    assert_eq!(tick(1)["receipts"], json!({"odd":"queued","even":"queued"}));
    assert!(!root.join("jobs/recovery").exists());
    let work = ["work", "--all-in", "--learn"];
    assert_eq!(cli(&work)["counts"], json!({"verified":1,"failed":1}));
    drive("one", "other", &submit, 2);
    let next = tick(1);
    assert_eq!(next["campaign"], "one-recovery");
    assert_eq!(next["prior"], json!({"even":"verified","odd":"failed"}));
    assert_eq!(next["receipts"], json!({"odd":"queued"}));
    assert_eq!(tick(1)["receipts"], next["receipts"]);
    assert_eq!(cli(&work)["finished"], 1);
    assert_eq!(tick(0)["status"], "complete");
    assert_eq!(tick(0)["missing"], json!([]));
    let seeds = root.join("jobs/verified.json");
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&seeds).unwrap()).unwrap(),
        json!([[2], [3]])
    );
    fs::write(&seeds, "[]").unwrap();
    tick(2);
    assert_eq!(fs::read(&seeds).unwrap(), b"[]");
    assert_eq!(cli(&work)["finished"], 0);
    assert_eq!(
        fs::read_to_string(root.join("calls"))
            .unwrap()
            .lines()
            .count(),
        3
    );
}

#[test]
fn an_impossible_time_in_a_saved_run_does_not_stop_the_queue() {
    let dir = fixture();
    let root = dir.path();
    let prepare = ["jobs", "--resource", "first", "--units", "1"];
    corpus(root, "prepare", &prepare, 0);
    let drive = [
        "jobs", "--id", "one", "--backup", "next", "--submit", "--budget", "4",
    ];
    let work = || {
        let mut cmd = Command::new(BIN);
        cmd.args(["queue", "work", "--all-in", "--learn"]);
        read(cmd, root, 0)
    };
    corpus(root, "drive", &drive, 1);
    assert_eq!(work()["counts"], json!({"verified":1,"failed":1}));
    let next = corpus(root, "drive", &drive, 1);
    assert_eq!(next["receipts"], json!({"odd":"queued"}));
    // Put a damaged copy beside the real runs.
    let mut dirs = vec![root.to_path_buf()];
    let run = loop {
        let dir = dirs.pop().expect("no saved run");
        if dir.join("record.json").is_file() {
            break dir;
        }
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            }
        }
    };
    let copy = run.with_file_name("q-one");
    fs::create_dir(&copy).unwrap();
    let path = copy.join("record.json");
    fs::copy(run.join("record.json"), &path).unwrap();
    let mut record: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    record["id"] = json!("q-one");
    for event in record["events"].as_array_mut().unwrap() {
        if matches!(event["event"].as_str(), Some("joined" | "check")) {
            event["detail"]["elapsed_ms"] = json!(u64::MAX);
        }
    }
    fs::write(&path, record.to_string()).unwrap();
    assert_eq!(work()["finished"], 1);
}

#[test]
fn an_unknown_action_in_a_saved_run_does_not_reach_other_jobs() {
    // Let the queue choose the agent.
    fn unpin(value: &mut Value) {
        match value {
            Value::Object(map) => {
                map.retain(|_, v| *v != "first");
                map.values_mut().for_each(unpin);
            }
            Value::Array(all) => all.iter_mut().for_each(unpin),
            _ => {}
        }
    }
    let dir = fixture();
    let root = dir.path();
    let work = |feed: &str| {
        let mut cmd = Command::new(BIN);
        cmd.args(["queue", "work", "--all-in", "--learn", "--feed", feed]);
        read(cmd, root, 0)
    };
    for jobs in ["start", "again"] {
        let prepare = [jobs, "--resource", "first", "--units", "1"];
        corpus(root, "prepare", &prepare, 0);
    }
    let first = work("pass1=start/profile.json");
    assert_eq!(first["counts"], json!({"verified":1,"failed":1}));

    // Put a damaged copy beside the real runs.
    let runs = root.join(".spool/runs");
    let saved = || {
        fs::read_dir(&runs)
            .unwrap()
            .map(|entry| entry.unwrap().path().join("record.json"))
            .filter(|path| path.is_file())
            .collect::<Vec<_>>()
    };
    let mut record: Value = serde_json::from_slice(&fs::read(&saved()[0]).unwrap()).unwrap();
    record["id"] = json!("q-one");
    record["action"] = json!("FOREIGN_TEXT");
    let copy = runs.join("q-one");
    fs::create_dir(&copy).unwrap();
    let copy = copy.join("record.json");
    fs::write(&copy, record.to_string()).unwrap();

    let profile = root.join("again/profile.json");
    let mut free: Value = serde_json::from_slice(&fs::read(&profile).unwrap()).unwrap();
    unpin(&mut free);
    fs::write(&profile, free.to_string()).unwrap();
    let second = work("pass2=again/profile.json");
    assert_eq!(second["finished"], 2);
    assert!(!second.to_string().contains("FOREIGN_TEXT"), "{second}");
    for path in saved().into_iter().filter(|path| *path != copy) {
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("FOREIGN_TEXT"), "{path:?}");
    }
}

#[test]
fn a_lost_call_is_waited_for_before_a_backup_gets_what_failed() {
    let dir = fixture();
    let root = dir.path();
    let path = root.join("propose.py");
    let lost = r#"if key == "case-even.json" and not Path(__file__).with_name("found").exists():
    print('{"version":1,"status":"uncertain","stage":"transport"}')
    sys.exit(70)
print(json.dumps("#;
    let script = fs::read_to_string(&path).unwrap();
    fs::write(path, script.replace("print(json.dumps(", lost)).unwrap();
    let prepare = ["jobs", "--resource", "first", "--units", "2"];
    corpus(root, "prepare", &prepare, 0);
    let args = [
        "jobs", "--id", "one", "--backup", "next", "--submit", "--budget", "6",
    ];
    let tick = |code| corpus(root, "drive", &args, code);
    let work = || {
        let mut cmd = Command::new(BIN);
        cmd.args(["queue", "work", "--all-in", "--jobs", "1"]);
        read(cmd, root, 0)
    };
    assert_eq!(tick(1)["status"], "waiting");
    assert_eq!(work()["counts"], json!({"uncertain":1,"failed":1}));
    for _ in 0..2 {
        let next = tick(1);
        assert_eq!(next["status"], "waiting");
        assert_eq!(next["isolated"], json!({}));
        assert_eq!(next["receipts"], json!({"even":"uncertain","odd":"failed"}));
        assert_eq!(work()["finished"], 0);
    }
    assert!(!root.join("jobs/recovery").exists());

    // Its agent has surely ended by now.
    let path = root.join(".spool/capacity.json");
    let mut ledger: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for call in ledger["pending"].as_object_mut().unwrap().values_mut() {
        call["until"] = json!(1);
    }
    fs::write(path, ledger.to_string()).unwrap();
    fs::write(root.join("found"), "").unwrap();
    assert_eq!(work()["counts"], json!({"verified":1,"failed":1}));
    assert_eq!(tick(1)["receipts"], json!({"odd":"queued"}));
    assert_eq!(work()["finished"], 1);
    assert_eq!(tick(0)["status"], "complete");
    let calls = fs::read_to_string(root.join("calls")).unwrap();
    assert_eq!(calls.matches("case-even.json").count(), 2);
    assert_eq!(calls.matches("case-odd.json").count(), 3);
}
