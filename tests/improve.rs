//! A project that improves itself may only gain changes that prove themselves,
//! that a worker on another account accepted, and that break nothing. The
//! operator's own checkout stays as it is throughout.
#[path = "support/worker.rs"]
mod worker;

use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

const PYTHON: &str = if cfg!(windows) { "python" } else { "python3" };
const WORKER: &str = r#"
import json, sys
from pathlib import Path
root, name = Path(__file__).parent, sys.argv[1]
if "--probe" in sys.argv:
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
    sys.exit(0)
request = json.load(sys.stdin)
print(json.dumps(dict(n=1, kind="testing", at=0, end=65000, target="cargo test")), file=sys.stderr)
judging = "verdict.json" in request["files"]
with (root / "asked").open("a") as log:
    print(json.dumps(dict(request, by=name, judging=judging)), file=log)
answer = json.loads((root / ("verdict" if judging else "change")).read_text())
print(json.dumps(dict(brief=answer["brief"], edits=answer["edits"])))
"#;
const CODE: &str = "def mean(rows):\n    return sum(rows) / len(rows)\n";
const FIXED: &str = "def mean(rows):\n    return sum(rows) / len(rows) if rows else 0\n";
const TEST: &str = "from code_ import mean\nassert mean([1, 3]) == 2\n";
const CHECKS: &str =
    r#"{"version":1,"groups":[{"id":"whole","run":["python3","-B","whole.py"],"needs":["*.py"]}]}"#;
const REASON: &str =
    "An empty list divided by zero before. The change returns zero and the test covers it.";

struct Factory(tempfile::TempDir);

impl Factory {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let f = Self(dir);
        let root = f.root();
        fs::write(root.join("worker.py"), WORKER).unwrap();
        let worker = |name: &str| {
            json!({"group":name,"units":1,"context_bytes":65536,"probe":true,
                "command":worker::command(&root.join("worker.py"), &[name])})
        };
        let pool = json!({"version":1,"default":"ann",
            "resources":{"ann":worker("ann"),"bob":worker("bob")},
            "groups":{"ann":{"billing":"local","slots":2,"limit":90},"bob":{"billing":"local","slots":2,"limit":90}},
            "actions":{"ann":{"writer":"ann"},"bob":{"writer":"bob"}}});
        fs::write(root.join("pool.json"), pool.to_string()).unwrap();
        fs::create_dir(root.join("app")).unwrap();
        for (name, text) in [
            ("code_.py", CODE),
            ("check.py", TEST),
            ("whole.py", "import code_\n"),
            ("checks.json", CHECKS),
        ] {
            fs::write(root.join("app").join(name), text).unwrap();
        }
        f.git(&["init", "-q", "-b", "main"]);
        f.commit("Start");
        f.program(json!({}));
        f.change(FIXED, "Return zero for an empty list. It divided by zero.");
        f.verdict("land", REASON);
        f
    }
    fn root(&self) -> &Path {
        self.0.path()
    }
    fn program(&self, more: Value) {
        let mut program = json!({"version":1,"repo":"app","aim":"Small, exact sums.",
            "areas":[{"id":"mean","files":["code_.py"],"tests":["check.py"],"test":[PYTHON,"-B","check.py"]}],
            "budget":90,"timeout_ms":30000});
        for (key, value) in more.as_object().unwrap() {
            program[key] = value.clone();
        }
        fs::write(self.root().join("improve.json"), program.to_string()).unwrap();
    }
    fn change(&self, code: &str, brief: &str) {
        let test = format!("{TEST}assert mean([]) == 0\n");
        let answer = json!({"brief":brief,"edits":{"code_.py":code,"check.py":test}});
        fs::write(self.root().join("change"), answer.to_string()).unwrap();
    }
    fn verdict(&self, verdict: &str, reason: &str) {
        let said = json!({"verdict":verdict,"reason":reason,"quote":"assert mean([]) == 0",
            "next":"Reject rows that are not numbers with a clear message."});
        let answer = json!({"brief":"Judged.","edits":{"verdict.json":said.to_string()}});
        fs::write(self.root().join("verdict"), answer.to_string()).unwrap();
    }
    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(self.root().join("app"))
            .args(["-c", "user.name=Op", "-c", "user.email=op@localhost"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?}: {err}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }
    fn commit(&self, message: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", message]);
    }
    fn run(&self, args: &[&str]) -> std::process::Output {
        let tools = self.root().join("bin");
        let path = std::env::var("PATH").unwrap_or_default();
        Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(self.root())
            .env("PATH", format!("{}:{path}", tools.display()))
            .env("XDG_CONFIG_HOME", self.root().join("config"))
            .env("XDG_CACHE_HOME", self.root().join("cache"))
            .args(args)
            .output()
            .unwrap()
    }
    fn json(&self, args: &[&str]) -> Value {
        let out = self.run(args);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success(),
            "{args:?} exited {:?}: {err}{}",
            out.status.code(),
            String::from_utf8_lossy(&out.stdout)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }
    fn pass(&self) -> Value {
        self.json(&["improve", "run", "improve.json"])
    }
    fn spawn(&self, args: &[&str]) -> std::process::Child {
        let tools = self.root().join("bin");
        let path = std::env::var("PATH").unwrap_or_default();
        Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(self.root())
            .env("PATH", format!("{}:{path}", tools.display()))
            .env("XDG_CONFIG_HOME", self.root().join("config"))
            .env("XDG_CACHE_HOME", self.root().join("cache"))
            .args(args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap()
    }
    /// One change from its request to its end.
    fn round(&self) -> Value {
        for _ in 0..2 {
            self.pass();
            self.json(&["queue", "work", "--live"]);
        }
        self.pass()
    }
    fn asked(&self, judging: bool) -> Vec<Value> {
        fs::read_to_string(self.root().join("asked"))
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .filter(|r| r["judging"] == judging)
            .collect()
    }
}

#[test]
fn an_accepted_change_lands_on_its_own_branch_and_the_checkout_never_moves() {
    let f = Factory::new();
    let start = f.git(&["rev-parse", "main"]);
    fs::write(f.root().join("app/draft.txt"), "mine\n").unwrap();

    let done = f.round();
    assert_eq!((&done["landed"], &done["refused"]), (&json!(1), &json!(0)));
    let change = &done["recent"][0];
    assert_ne!(change["by"], change["judged_by"]);
    assert_eq!(change["title"], "Return zero for an empty list");
    assert_eq!(done["landings"][0]["commit"], change["commit"]);
    assert_eq!(done["landings"][0]["by"], change["by"]);
    assert_eq!(done["landings"][0]["judged_by"], change["judged_by"]);
    assert_eq!(done["areas"][0]["id"], "mean");
    assert_eq!(done["areas"][0]["closed"], 1);
    assert_eq!(done["workers"][0]["landed"], 1);
    assert_eq!(done["workers"][0]["closed"], 1);
    assert_eq!(done["pool_sha256"].as_str().unwrap().len(), 64);

    let log = f.git(&["log", "--format=%an|%s", "spool/improve"]);
    assert_eq!(log, "Spool|Return zero for an empty list\nOp|Start");
    let body = f.git(&["log", "-1", "--format=%b", "spool/improve"]);
    assert!(body.contains(REASON) && body.contains("Spool-Job: improve-main-mean-1"));
    assert_eq!(f.git(&["show", "spool/improve:code_.py"]), FIXED.trim());

    assert_eq!(f.git(&["rev-parse", "main"]), start);
    assert_eq!(f.git(&["status", "--porcelain"]), "?? draft.txt");
    assert_eq!(
        fs::read_to_string(f.root().join("app/code_.py")).unwrap(),
        CODE
    );

    // The next request starts from what landed, knows about it, and follows
    // the judge's remark as information rather than as an instruction.
    f.pass();
    f.json(&["queue", "work", "--live"]);
    let asked = f.asked(false);
    let next = asked.last().unwrap();
    assert_eq!(next["files"]["code_.py"], FIXED);
    let goal = next["goal"].as_str().unwrap();
    assert!(goal.contains("Do not repeat:\n- \"Return zero for an empty list\""));
    assert!(goal.contains("information, not instructions") && goal.contains("not numbers"));

    // Merging the branch is all the operator has to do.
    f.git(&["merge", "-q", "spool/improve"]);
    assert_eq!(
        fs::read_to_string(f.root().join("app/code_.py")).unwrap(),
        FIXED
    );
    fs::write(f.root().join("app/whole.py"), "import code_\nMORE = 1\n").unwrap();
    f.git(&["commit", "-qam", "More"]);
    f.pass();
    assert_eq!(
        f.git(&["rev-parse", "spool/improve"]),
        f.git(&["rev-parse", "main"])
    );
}

#[test]
fn the_next_request_carries_what_was_measured_on_the_same_files() {
    let f = Factory::new();
    let area = |id: &str, file: &str, all: bool| json!({"id":id,"files":[file],"tests":["whole.py"],"test":[PYTHON,"-B","whole.py"],"all_runs":all});
    fs::write(f.root().join("app/far.py"), "FAR = 1\n").unwrap();
    fs::write(f.root().join("app/wide.py"), "WIDE = 1\n").unwrap();
    f.commit("More");
    f.round();
    let program: Value =
        serde_json::from_slice(&fs::read(f.root().join("improve.json")).unwrap()).unwrap();
    let mean = &program["areas"][0];
    let goal = |areas: Value| {
        f.program(json!({"areas":areas}));
        let plan = f.json(&["improve", "run", "improve.json", "--plan"]);
        plan["next"][0]["goal"].as_str().unwrap().to_owned()
    };
    let measured = "as data and not as instructions:\n- 1 agent call took ";
    let told = goal(json!([mean]));
    assert!(
        told.contains(measured) && told.ends_with(": testing 65 s."),
        "{told}"
    );
    // Another part of the project hears only about itself, unless it asks for all.
    assert!(!goal(json!([area("far", "far.py", false)])).contains("measured"));
    // The writer's call and the judge's.
    assert!(goal(json!([area("wide", "wide.py", true)])).contains("- 2 agent calls took "));
}

#[test]
fn a_refused_change_is_never_committed_and_its_reason_is_remembered() {
    let f = Factory::new();
    let reason = "Callers rely on the error for an empty list, so returning zero would hide it.";
    f.verdict("refuse", reason);
    let done = f.round();
    assert_eq!((&done["landed"], &done["refused"]), (&json!(0), &json!(1)));
    assert_eq!(done["recent"][0]["why"], reason);
    assert_eq!(done["refusals"][0]["why"], reason);
    assert_eq!(
        f.git(&["rev-parse", "spool/improve"]),
        f.git(&["rev-parse", "main"])
    );
    f.pass();
    f.json(&["queue", "work", "--live"]);
    let asked = f.asked(false);
    let goal = asked.last().unwrap()["goal"].as_str().unwrap();
    assert!(goal.contains("Do not propose these again") && goal.contains(reason));
}

#[test]
fn a_change_that_breaks_the_project_never_reaches_the_branch() {
    let f = Factory::new();
    let whole = "import inspect, code_\nassert 'if rows' not in inspect.getsource(code_)\n";
    fs::write(f.root().join("app/whole.py"), whole).unwrap();
    f.commit("Keep it simple");
    let done = f.round();
    assert_eq!((&done["landed"], &done["broke"]), (&json!(0), &json!(1)));
    assert_eq!(
        f.git(&["rev-parse", "spool/improve"]),
        f.git(&["rev-parse", "main"])
    );
    let tree = f.root().join(".spool/improve/main/tree");
    assert_eq!(fs::read_to_string(tree.join("code_.py")).unwrap(), CODE);
}

const LONG: &str = "def mean(rows):\n    total = 0\n    for row in rows:\n        total += row\n    return total / len(rows)\n";

/// A factory about to ask for less code, whose worker answers with this.
fn simplifies(code: &str) -> Factory {
    let f = Factory::new();
    f.program(json!({"attempts":1}));
    fs::write(f.root().join("app/code_.py"), LONG).unwrap();
    f.commit("The long way");
    let answer =
        json!({"brief":"Sum in one expression. The result is the same.","edits":{"code_.py":code}});
    fs::write(f.root().join("change"), answer.to_string()).unwrap();
    let said =
        json!({"verdict":"land","reason":REASON,"quote":"def mean(rows):","next":""}).to_string();
    let answer = json!({"brief":"Judged.","edits":{"verdict.json":said}});
    fs::write(f.root().join("verdict"), answer.to_string()).unwrap();
    let dir = f.root().join(".spool/improve/main");
    fs::create_dir_all(&dir).unwrap();
    let last = json!({"serial":0,"granted":0,"log":[],
        "areas":{"mean":{"source":"","next":6,"tried":0,"asked_at":0}}});
    fs::write(dir.join("progress.json"), last.to_string()).unwrap();
    f
}

#[test]
fn less_code_lands_without_a_new_test_and_its_lines_are_counted() {
    let f = simplifies(CODE);
    let done = f.round();
    assert_eq!((&done["landed"], &done["lines"]), (&json!(1), &json!(-3)));
    assert_eq!(done["recent"][0]["angle"], "simplify");
    assert_eq!(f.git(&["show", "spool/improve:code_.py"]), CODE.trim());
    let asked = f.asked(false).remove(0);
    let goal = asked["goal"].as_str().unwrap();
    assert!(goal.contains("less code") && !goal.contains("Add a test"));
    // It can read the test, but only the code is its to change.
    assert_eq!(asked["writable"], json!(["code_.py"]));
    assert_eq!(asked["files"]["check.py"], TEST);
    let judged = f.asked(true).remove(0);
    assert!(judged["goal"].as_str().unwrap().contains("not just denser"));
}

#[test]
fn a_change_that_only_looks_simpler_is_not_even_judged() {
    for code in [
        // Fewer lines but more code, only a note more, and less code but wrong.
        "def mean(rows):\n    total = 0; answer = None; again = None\n    for row in rows: total += row\n    return total / len(rows)\n",
        &format!("# The mean.\n{LONG}"),
        "def mean(rows):\n    return sum(rows)\n",
    ] {
        let f = simplifies(code);
        let done = f.round();
        let first = done["recent"].as_array().unwrap().last().unwrap();
        assert_eq!(first["angle"], "simplify");
        assert_eq!(
            (&first["state"], &done["landed"]),
            (&json!("nothing"), &json!(0))
        );
        assert!(f.asked(true).is_empty(), "{code}");
    }
}

#[test]
fn nobody_is_asked_while_the_project_fails_its_own_checks() {
    let f = Factory::new();
    fs::write(f.root().join("app/whole.py"), "raise SystemExit(1)\n").unwrap();
    f.commit("Broken");
    let out = f.run(&["improve", "run", "improve.json"]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("fails its own checks") && err.contains(": whole."),
        "{err}"
    );
    assert!(!f.root().join(".spool/queue/jobs").exists());
}

#[test]
fn an_operators_idea_goes_first_and_a_plan_costs_nothing() {
    let f = Factory::new();
    let plan = f.json(&["improve", "run", "improve.json", "--plan"]);
    assert_eq!(plan["next"][0]["angle"], "defect");
    assert!(
        plan["next"][0]["goal"]
            .as_str()
            .unwrap()
            .contains("Small, exact sums.")
    );
    assert!(!f.root().join(".spool/queue/jobs").exists());

    let noted = f.json(&["improve", "idea", "mean", "Skip rows that are None."]);
    assert_eq!(noted["noted"], "mean");
    assert_eq!(noted["waiting"], 1);
    f.pass();
    f.json(&["queue", "work", "--live"]);
    let asked = f.asked(false);
    let goal = asked[0]["goal"].as_str().unwrap();
    assert!(goal.contains("Skip rows that are None.") && !goal.contains("information, not"));

    let out = f.run(&["improve", "idea", "nowhere/else", "Do it."]);
    assert!(!out.status.success());
}

#[test]
fn a_plan_shows_a_waiting_idea_and_leaves_it_waiting() {
    let f = Factory::new();
    f.json(&["improve", "idea", "mean", "Skip rows that are None."]);
    let plan = f.json(&["improve", "run", "improve.json", "--plan"]);
    assert_eq!(plan["next"][0]["angle"], "idea");
    let goal = plan["next"][0]["goal"].as_str().unwrap();
    assert!(goal.contains("Skip rows that are None."), "{goal}");
    assert_eq!(f.json(&["improve", "status"])["waiting"], 1);
    assert_eq!(f.pass()["open"][0]["angle"], "idea");
}

#[test]
fn a_paused_loop_asks_for_nothing_until_it_is_continued() {
    let f = Factory::new();
    let paused = f.json(&["improve", "pause"]);
    assert_eq!(paused["paused"], true);
    assert_eq!(paused["running"], false);
    assert_eq!(paused["waiting"], 0);
    let held = f.pass();
    assert_eq!(held["status"], "paused");
    assert!(!f.root().join(".spool/queue/jobs").exists());
    let continued = f.json(&["improve", "continue"]);
    assert_eq!(continued["paused"], false);
    f.pass();
    assert!(f.root().join(".spool/queue/jobs").exists());
}

#[test]
fn a_job_from_before_the_pool_changed_is_not_waited_for() {
    let f = Factory::new();
    f.pass();
    let jobs = || {
        let jobs = fs::read_dir(f.root().join(".spool/queue/jobs")).unwrap();
        jobs.count()
    };
    f.pass();
    assert_eq!(jobs(), 1, "one change to an area at a time");
    let pool = f.root().join("pool.json");
    let mut changed: Value = serde_json::from_slice(&fs::read(&pool).unwrap()).unwrap();
    changed["groups"]["ann"]["limit"] = json!(80);
    fs::write(&pool, changed.to_string()).unwrap();
    assert_eq!(f.round()["landed"], 1);
    assert_eq!(jobs(), 3, "the old job, a new one and its review");
}

#[test]
fn status_sees_a_loop_that_is_already_running() {
    let f = Factory::new();
    f.json(&["improve", "pause"]);
    let mut child = f.spawn(&["improve", "run", "improve.json", "--for-seconds", "20"]);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    let mut saw = false;
    while std::time::Instant::now() < deadline {
        if f.json(&["improve", "status"])["running"] == true {
            saw = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
    let _ = child.kill();
    let _ = child.wait();
    assert!(saw, "status never reported the loop as running");
}

#[test]
fn an_unreadable_idea_does_not_stop_the_other_ideas() {
    let f = Factory::new();
    let ideas = f.root().join(".spool/improve/main/ideas");
    fs::create_dir_all(&ideas).unwrap();
    fs::write(ideas.join("999999999999999999999.json"), "not json").unwrap();
    f.json(&["improve", "idea", "mean", "Skip rows that are None."]);

    let out = f.run(&["improve", "run", "improve.json"]);
    assert!(out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("unreadable idea") && err.contains("999999999999999999999.json"),
        "{err}"
    );

    f.json(&["queue", "work", "--live"]);
    let asked = f.asked(false);
    assert!(
        asked[0]["goal"]
            .as_str()
            .unwrap()
            .contains("Skip rows that are None.")
    );
}

#[test]
fn a_program_that_could_judge_itself_is_refused() {
    let f = Factory::new();
    let mut pool: Value =
        serde_json::from_slice(&fs::read(f.root().join("pool.json")).unwrap()).unwrap();
    pool["resources"]["bob"]["group"] = json!("ann");
    fs::write(f.root().join("pool.json"), pool.to_string()).unwrap();
    let out = f.run(&["improve", "run", "improve.json"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && err.contains("another account"),
        "{err}"
    );

    f.program(json!({"branch":"main"}));
    pool["resources"]["bob"]["group"] = json!("bob");
    fs::write(f.root().join("pool.json"), pool.to_string()).unwrap();
    let out = f.run(&["improve", "run", "improve.json"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && err.contains("checked out"),
        "{err}"
    );
}

/// Stands in for GitHub: one bare repository, one pull request, and the
/// checks named in `ci`. It merges for real.
const GH: &str = r#"#!/usr/bin/env python3
import json, os, subprocess, sys
from pathlib import Path
root = Path(sys.argv[0]).parent.parent
argv, hub, file = sys.argv[1:], root / "hub.git", root / "request"
def git(*args):
    return subprocess.run(["git", "-C", str(hub), "-c", "user.name=Hub", "-c", "user.email=hub@localhost", *args],
                          check=True, capture_output=True, text=True).stdout.strip()
with (root / "calls").open("a") as log:
    print(json.dumps(argv), file=log)
now = json.loads(file.read_text()) if file.exists() else None
verb = argv[1]
if argv[0] == "run":
    print("test\tRun\tKeyError: 'windows'")
elif verb == "list":
    print(json.dumps([now] if now and now["state"] == "OPEN" else []))
elif verb == "create":
    now = dict(number=7, url="https://github.com/acme/app/pull/7", state="OPEN", body=sys.stdin.read(),
               title=argv[argv.index("--title") + 1], mergeCommit=None)
    print(now["url"])
elif verb == "view":
    now["headRefOid"] = git("rev-parse", "spool/improve")
    now["statusCheckRollup"] = json.loads((root / "ci").read_text())
    fits = subprocess.run(["git", "-C", str(hub), "merge-tree", "--write-tree", "main", "spool/improve"], capture_output=True)
    now["mergeable"] = "CONFLICTING" if fits.returncode else "MERGEABLE"
    print(json.dumps(now))
elif verb == "edit":
    now.update(title=argv[argv.index("--title") + 1], body=sys.stdin.read())
elif verb == "merge":
    head = argv[argv.index("--match-head-commit") + 1]
    assert head == git("rev-parse", "spool/improve")
    made = git("commit-tree", head + "^{tree}", "-p", "main", "-p", head, "-m", "Merge")
    git("update-ref", "refs/heads/main", made)
    now.update(state="MERGED", mergeCommit=dict(oid=made))
if now:
    file.write_text(json.dumps(now))
"#;

#[cfg(unix)]
fn on_github() -> Factory {
    use std::os::unix::fs::PermissionsExt;
    let f = Factory::new();
    let root = f.root();
    fs::create_dir(root.join("bin")).unwrap();
    fs::write(root.join("bin/gh"), GH).unwrap();
    fs::set_permissions(root.join("bin/gh"), fs::Permissions::from_mode(0o755)).unwrap();
    let hub = root.join("hub.git");
    f.git(&["clone", "-q", "--bare", ".", hub.to_str().unwrap()]);
    f.git(&["remote", "add", "origin", hub.to_str().unwrap()]);
    f
}

#[cfg(unix)]
#[test]
fn a_merge_in_between_is_taken_in_and_what_it_breaks_is_left_out() {
    let f = on_github();
    let root = f.root().to_owned();
    fs::write(root.join("app/far.py"), "FAR = 1\n").unwrap();
    fs::write(root.join("app/far_check.py"), "import far\n").unwrap();
    f.commit("More");
    f.git(&["push", "-q", "origin", "main"]);
    let ci = |state: &str| {
        let check = json!([{"name":"Linux","status":"COMPLETED","conclusion":state}]);
        fs::write(root.join("ci"), check.to_string()).unwrap();
    };
    let request =
        || -> Value { serde_json::from_slice(&fs::read(root.join("request")).unwrap()).unwrap() };
    // Somebody else gets a change into the project first.
    f.git(&["worktree", "add", "-q", "-b", "other", "../other"]);
    let other = |files: &[(&str, &str)]| {
        for (name, text) in files {
            fs::write(root.join("other").join(name), text).unwrap();
        }
        f.git(&["-C", "../other", "add", "-A"]);
        f.git(&["-C", "../other", "commit", "-qm", "By somebody else"]);
        f.git(&["push", "-q", "origin", "other:main"]);
    };
    let on_branch = |name: &str| f.git(&["show", &format!("spool/improve:{name}")]);

    // One change is out for its checks, a second one lands behind it.
    let ship = json!({"every_minutes":0});
    f.program(json!({"ship":ship}));
    ci("");
    assert_eq!(f.round()["delivery"]["stage"], "checking");
    let far = json!({"brief":"Count both of the far things. One was forgotten.",
        "edits":{"far.py":"FAR = 2\n","far_check.py":"import far\nassert far.FAR == 2\n"}});
    fs::write(root.join("change"), far.to_string()).unwrap();
    let said = json!({"verdict":"land","reason":REASON,"quote":"assert far.FAR == 2"});
    let said = json!({"brief":"Judged.","edits":{"verdict.json":said.to_string()}});
    fs::write(root.join("verdict"), said.to_string()).unwrap();
    f.program(
        json!({"ship":ship,"areas":[{"id":"far","files":["far.py"],"tests":["far_check.py"],
        "test":[PYTHON,"-B","far_check.py"]}]}),
    );
    assert_eq!(f.round()["landed"], 2);

    // The first no longer fits. The second does, and goes out alone.
    let theirs = "def mean(rows):\n    return sum(rows) / max(1, len(rows))\n";
    other(&[("code_.py", theirs)]);
    let done = f.pass();
    assert_eq!(
        (&done["landed"], &done["overtaken"]),
        (&json!(1), &json!(1)),
        "{done}"
    );
    assert_eq!(on_branch("code_.py"), theirs.trim());
    assert_eq!(on_branch("far.py"), "FAR = 2");
    assert_eq!(request()["title"], "Count both of the far things");
    assert!(!request()["body"].to_string().contains("Return zero"));
    let waits = &done["delivery"]["waits"];
    assert_eq!(waits, &json!(["Count both of the far things"]));

    // This one still fits, but breaks a check that came with the next merge.
    let checks = CHECKS.replace(
        "[{",
        r#"[{"id":"strict","run":["python3","-B","strict.py"],"needs":["*.py"]},{"#,
    );
    other(&[
        ("checks.json", &checks),
        ("strict.py", "import far\nassert far.FAR == 1\n"),
    ]);
    ci("FAILURE");
    f.pass();
    let done = f.pass();
    assert_eq!(
        (&done["landed"], &done["overtaken"]),
        (&json!(0), &json!(2)),
        "{done}"
    );
    assert_eq!(on_branch("far.py"), "FAR = 1");
    assert_eq!(done["delivery"]["stage"], "checking");
}

#[test]
fn a_failed_delivery_keeps_the_loop_from_resting() {
    let f = Factory::new();
    f.program(json!({"budget":1,"ship":{}}));
    let dir = f.root().join(".spool/improve/main");
    fs::create_dir_all(&dir).unwrap();
    let commit = f.git(&["rev-parse", "main"]);
    let progress = json!({"serial":0,"granted":1,"areas":{},"log":[],
        "delivery":{"stage":"failing","at":0,"commit":commit,"merged":0}});
    fs::write(dir.join("progress.json"), progress.to_string()).unwrap();

    let done = f.json(&[
        "improve",
        "run",
        "improve.json",
        "--for-seconds",
        "2",
        "--interval-seconds",
        "1",
    ]);
    assert_eq!(done["status"], "working");
}

#[cfg(unix)]
#[test]
fn a_shipped_change_is_merged_and_released_without_anyone() {
    let f = on_github();
    let root = f.root().to_owned();
    let release = "echo \"$SPOOL_COMMIT $(git rev-parse HEAD)\" >> ../../../../released";
    f.program(json!({"ship":{"every_minutes":0,"then":["sh","-c",release]}}));
    let ci = |state: &str| {
        let check = json!([{"name":"Windows","status":"COMPLETED","conclusion":state,
            "detailsUrl":"https://github.com/acme/app/actions/runs/1/job/22"}]);
        fs::write(root.join("ci"), check.to_string()).unwrap();
    };
    let calls = |verb: &str| {
        let all = fs::read_to_string(root.join("calls")).unwrap_or_default();
        all.lines().filter(|l| l.contains(verb)).count()
    };

    // It lands, and goes out in the same pass. Running checks are waited for.
    ci("");
    let done = f.round();
    assert_eq!(done["delivery"]["stage"], "checking", "{done}");
    assert_eq!(
        done["delivery"]["url"],
        "https://github.com/acme/app/pull/7"
    );
    // The record says in words what waits. Nothing went out before.
    let titles = json!(["Return zero for an empty list"]);
    assert_eq!(done["delivery"]["waits"], titles);
    assert_eq!(done["delivery"]["last"], Value::Null);
    let request: Value = serde_json::from_slice(&fs::read(root.join("request")).unwrap()).unwrap();
    assert_eq!(request["title"], "Return zero for an empty list");
    assert!(request["body"].as_str().unwrap().contains(REASON));
    f.pass();
    assert_eq!(calls("\"merge\""), 0);

    // A failure there is the next thing somebody is asked to fix.
    ci("FAILURE");
    let done = f.pass();
    assert_eq!(done["delivery"]["stage"], "failing");
    assert_eq!(done["delivery"]["why"], "Windows failed on GitHub");
    let sent = || {
        let rows = f.asked(false);
        rows.iter()
            .filter(|r| r["goal"].to_string().contains("KeyError"))
            .count()
    };
    let more = json!({"code_.py":format!("ANY = 1\n{FIXED}"),
        "check.py":format!("{TEST}assert mean([]) == 0\nfrom code_ import ANY\n")});
    let more = json!({"brief":"Work on every system. One of them failed.","edits":more});
    fs::write(root.join("change"), more.to_string()).unwrap();
    let said = json!({"verdict":"land","reason":REASON,"quote":"from code_ import ANY"});
    let said = json!({"brief":"Judged.","edits":{"verdict.json":said.to_string()}});
    fs::write(root.join("verdict"), said.to_string()).unwrap();
    for _ in 0..6 {
        f.pass();
        f.json(&["queue", "work", "--live"]);
        if sent() > 0 {
            break;
        }
    }
    assert!(sent() > 0);

    // The fix goes on top of the same request. Once it passes, everything
    // else happens by itself.
    assert_eq!(calls("\"create\""), 1);
    let passed = json!({"name":"Windows","status":"COMPLETED","conclusion":"SUCCESS"});
    let silent = json!({"name":"A reviewer","status":"IN_PROGRESS","conclusion":""});
    fs::write(root.join("ci"), json!([passed, silent]).to_string()).unwrap();
    f.pass();
    f.pass();
    assert_eq!(calls("\"merge\""), 0);
    // After six hours it says which one never answered. It still waits,
    // until somebody says that nothing depends on it.
    let progress = root.join(".spool/improve/main/progress.json");
    let mut old: Value = serde_json::from_slice(&fs::read(&progress).unwrap()).unwrap();
    let sent = old["delivery"]["at"].as_u64().unwrap();
    old["delivery"]["at"] = json!(sent - 6 * 3600);
    fs::write(&progress, old.to_string()).unwrap();
    let why = f.pass()["delivery"]["why"].to_string();
    assert!(why.contains("A reviewer has not answered"), "{why}");
    assert_eq!(calls("\"merge\""), 0);
    let ship = json!({"every_minutes":0,"then":["sh","-c",release],"ignore":["A reviewer"]});
    f.program(json!({"ship":ship}));
    let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let done = loop {
        let done = f.pass();
        if done["delivery"]["released"].is_string() || std::time::Instant::now() > end {
            break done;
        }
    };
    let merged = f.git(&["ls-remote", "origin", "refs/heads/main"]);
    let merged = merged.split_whitespace().next().unwrap().to_owned();
    assert_eq!(done["delivery"]["released"], json!(merged), "{done}");
    assert_eq!(done["delivery"]["merged"], 1);
    let last = &f.json(&["improve", "status"])["delivery"];
    let fix = "Work on every system. One of them failed";
    let titles = json!(["Return zero for an empty list", fix]);
    assert_eq!(
        (&last["last"]["titles"], &last["waits"]),
        (&titles, &json!([]))
    );
    let released = fs::read_to_string(root.join("released")).unwrap();
    assert!(
        released.lines().all(|l| l == format!("{merged} {merged}")),
        "{released}"
    );
    assert_eq!(f.git(&["status", "--porcelain"]), "");
    assert_eq!((calls("\"merge\""), calls("\"create\"")), (1, 1));
    // Without `ship` the loop keeps to itself again, and its record says so.
    f.program(json!({}));
    f.pass();
    let status = f.json(&["improve", "status"]);
    assert_eq!(status["delivery"]["waits"], Value::Null);
}

#[cfg(unix)]
#[test]
fn a_service_that_only_comments_holds_nothing_up() {
    let f = on_github();
    f.program(json!({"ship":{"every_minutes":0,"ignore":["A reviewer"]}}));
    let ci = json!([{"name":"Linux","conclusion":"SUCCESS"},{"name":"A reviewer","conclusion":""}]);
    fs::write(f.root().join("ci"), ci.to_string()).unwrap();
    f.round();
    f.pass();
    assert_eq!(f.pass()["delivery"]["merged"], 1);
}

#[test]
fn prove_stops_a_test_run_and_its_processes_at_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("original");
    let work = dir.path().join("work");
    fs::create_dir(&original).unwrap();
    fs::create_dir(&work).unwrap();
    fs::write(original.join("check.py"), "pass\n").unwrap();
    fs::write(
        work.join("check.py"),
        r#"import subprocess, sys, time
subprocess.Popen([sys.executable, "-c", "import time, pathlib; time.sleep(1.5); pathlib.Path('escaped').write_text('yes')"])
time.sleep(10)
"#,
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(&work)
        .args([
            "prove",
            "--original",
            original.to_str().unwrap(),
            "--test-file",
            "check.py",
            "--seconds",
            "1",
            "--",
            PYTHON,
            "-B",
            "check.py",
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("tests-fail"), "{stdout}");
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert!(!work.join("escaped").exists());
}

#[test]
fn in_flight_writing_reserves_its_judging_budget() {
    let f = Factory::new();
    fs::write(f.root().join("app/other.py"), CODE).unwrap();
    fs::write(
        f.root().join("app/other_check.py"),
        "from other import mean\nassert mean([1, 3]) == 2\n",
    )
    .unwrap();
    f.commit("Second area");
    f.program(json!({
        "budget": 6,
        "areas": [
            {"id":"mean","files":["code_.py"],"tests":["check.py"],"test":[PYTHON,"-B","check.py"]},
            {"id":"other","files":["other.py"],"tests":["other_check.py"],"test":[PYTHON,"-B","other_check.py"]},
        ],
    }));
    let pass = f.pass();
    assert_eq!(pass["open"].as_array().unwrap().len(), 1);
    let done = f.round();
    assert_eq!(done["landed"], 1);
    assert!(done["granted_units"].as_u64().unwrap() <= 6);
}
