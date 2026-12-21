//! Grow a regression suite, carry passing cases forward and stop when covered.
//! Only the candidate data leaves the worker process.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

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

#[test]
fn second_team_gets_only_missing_cases_and_cannot_replace_the_corpus() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/discover/corpus.py");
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
    let run = |verb: &str, args: &[&str], code| {
        let mut cmd = Command::new("python3");
        cmd.args(["-I", "-S"])
            .arg(&script)
            .args([verb, "contract.py"])
            .args(args);
        if matches!(verb, "collect" | "recover") {
            cmd.args(["--pool", "pool.json", "--spool", BIN]);
        }
        read(cmd, root, code)
    };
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
