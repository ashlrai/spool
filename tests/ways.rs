//! bench/ways.py gives changes that landed to several ways of working. Stand-ins for
//! the agents, the real engine and a real history.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

/// `right` repairs the file, `wrong` changes something else, and `planner` says what
/// to do, without which `told` does not know it.
const AGENT: &str = r#"import json, subprocess, sys, time
from pathlib import Path
here, role = Path(__file__).parent, sys.argv[1]
if role == "meter":
    left = json.loads((here / "left").read_text())
    now = int(time.time())
    week = {"remaining_bps": left, "reset_at": now + 9999}
    print(json.dumps({"version": 1, "observed_at": now, "windows": {"week": week}}))
    sys.exit()
if (here / "tired").exists():
    print(json.dumps({"version": 1, "status": "worker_stopped"}))
    sys.exit(68)
asked = json.load(sys.stdin)
name = asked["writable"][0] if asked["writable"] else None
seen = subprocess.run(["git", "-C", sys.argv[3], "log", "--all", "--format=%s"], stdout=subprocess.PIPE).stdout.decode() if sys.argv[2:] else None
with open(here / "asked", "a") as log:
    log.write(json.dumps([role, name, sorted(asked["files"]), asked["goal"], seen]) + "\n")
if role == "planner":
    print(json.dumps({"brief": "return two", "edits": {}}))
else:
    knows = role == "right" or "return two" in json.dumps(asked)
    print(json.dumps({"brief": "done", "edits": {name: "def value():\n    return %d\n" % (2 if knows else 3)}}))
"#;

fn git(dir: &Path, args: &[&str]) -> String {
    let who = ["-c", "user.name=Op", "-c", "user.email=op@localhost"];
    let mut git = Command::new("git");
    git.args(who)
        .args(["-c", "commit.gpgsign=false"])
        .args(args);
    let out = git.current_dir(dir).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap().trim().into()
}

#[test]
fn each_way_gets_the_same_changes_until_the_limit_and_the_next_run_goes_on() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let [app, factory] = ["app", "factory"].map(|name| root.join(name));
    for dir in [&app, &factory] {
        fs::create_dir(dir).unwrap();
    }
    git(&app, &["init", "-qb", "main"]);
    let mut tasks = vec![];
    for name in ["one", "two"] {
        fs::write(
            app.join(format!("{name}.py")),
            "def value():\n    return 1\n",
        )
        .unwrap();
        git(&app, &["add", "-A"]);
        git(&app, &["commit", "-qm", "Start"]);
        let test = format!("import {name}\nassert {name}.value() == 2\n");
        fs::write(app.join(format!("test_{name}.py")), test).unwrap();
        fs::write(
            app.join(format!("{name}.py")),
            "def value():\n    return  2\n",
        )
        .unwrap();
        git(&app, &["add", "-A"]);
        git(&app, &["commit", "-qm", &format!("Repair {name}")]);
        tasks.push(json!({"commit":git(&app, &["rev-parse", "HEAD"]), "goal":format!("Repair {name}"), "files":[format!("{name}.py")],
            "tests":[format!("test_{name}.py")], "run":["python3", "-B", format!("test_{name}.py")]}));
    }
    fs::write(root.join("tasks.json"), json!(tasks).to_string()).unwrap();
    fs::write(factory.join("agent.py"), AGENT).unwrap();
    let agent = |role: &str| json!(["python3", "-I", "-S", factory.join("agent.py"), role]);
    let worker = |role: &str| json!({"command":agent(role), "group":"plan", "units":1, "context_bytes":65536});
    let mut away = worker("right");
    away["disabled"] = json!(true);
    let pool = json!({"version":1, "default":"right",
        "windows":{"week":{"kind":"observed", "limit":10_000, "max_age_seconds":300}},
        "collectors":{"meter":{"command":agent("meter"), "windows":["week"]}},
        "groups":{"plan":{"billing":"subscription", "slots":1, "limit":9, "windows":["week"]}},
        "resources":{"right":worker("right"), "told":worker("told"), "planner":worker("planner"), "away":away},
        "actions":{"right":{"writer":"right"}}});
    fs::write(factory.join("pool.json"), pool.to_string()).unwrap();
    let run = |left: u32, names: &str| {
        fs::write(factory.join("left"), left.to_string()).unwrap();
        // The next reading is due at once.
        _ = fs::remove_dir_all(factory.join(".spool"));
        let mut ways = Command::new("python3");
        ways.args(["-B", "bench/ways.py", env!("CARGO_BIN_EXE_spool")])
            .args([&factory, &app, &root.join("tasks.json"), &root.join("out")])
            .args(["--ways", names, "--until", "week=60", "--at-once", "1"]);
        let out = ways.output().unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let asked = || -> Vec<Value> {
        let log = fs::read_to_string(factory.join("asked")).unwrap_or_default();
        log.lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    };
    let all = "right,told,planner:told,right+tools";
    let told = run(4000, all);
    assert!(
        told.starts_with("0 of 2 changes were answered by all 4 ways."),
        "{told}"
    );
    assert!(told.contains("Stopped: week is used up to 60%."), "{told}");
    assert!(asked().is_empty());

    let told = run(4001, "away");
    assert!(told.contains("Stopped: away cannot begin. "), "{told}");
    // Who ends without an answer is asked again by the next run.
    fs::write(factory.join("tired"), "").unwrap();
    let told = run(4001, all);
    assert!(told.starts_with("0 of 2 "), "{told}");
    fs::remove_file(factory.join("tired")).unwrap();
    let told = run(4001, all);
    for part in [
        "2 of 2 changes were answered by all 4 ways.\nright: 2 of 2 = 100% [34% to 100%], ",
        "\ntold: 0 of 2 = 0% [0% to 66%], ",
        "\n  2 jobs ended without an answer\n  0 that right missed, and 2 the other way round (p = 0.50)\nplanner:told: 2 of 2 ",
        "\nright+tools: 2 of 2 ",
    ] {
        assert!(told.contains(part), "{told}");
    }
    let calls = asked();
    assert_eq!(calls.len(), 10);
    let [role, file, files, goal, seen] = [0, 1, 2, 3, 4].map(|n| &calls[9][n]);
    assert_eq!([role, file], ["right", "two.py"]);
    assert_eq!(files, &json!(["test_two.py", "two.py"]));
    assert!(goal.as_str().unwrap().ends_with("\n\nRepair two"), "{goal}");
    // It works in the project as it was before, and finds no later commit there.
    assert_eq!(seen, "Start\nRepair one\nStart\n");

    assert_eq!(run(4001, all), told);
    assert_eq!(asked().len(), 10);
}
