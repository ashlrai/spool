//! Two changes that each pass alone, and fail together, stay out of a landing.
//! An unrelated change in the same request still lands.
#![cfg(unix)]
#[path = "support/worker.rs"]
mod worker;

use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

const PYTHON: &str = "python3";
const LEFT: &str = "VALUE = 1\n";
const RIGHT: &str = "VALUE = 1\n";
const OTHER: &str = "def value():\n    return 0\n";
const OTHER_NEW: &str = "def value():\n    return 1\n";
const TEST_CANCEL: &str = "from left import VALUE\nassert VALUE in (1, 2)\n";
const TEST_FINISH: &str = "from right import VALUE\nassert VALUE in (1, 2)\n";
const TEST_OTHER: &str = "from other import value\nassert value() in (0, 1)\n";
const WHOLE: &str = "import left, right, test_cancel, test_finish, test_other\nassert not (left.VALUE == 2 and right.VALUE == 2)\n";
const REASON: &str =
    "The new end is covered by the added line, and an empty wait was the old result.";

/// Writes the cancel end, the finish end, or the unrelated change, from the
/// files the job may edit. A judge quotes a line of the change.
const WRITER: &str = r#"
import json, sys
from pathlib import Path
root = Path(__file__).parent
if "--probe" in sys.argv:
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
    sys.exit(0)
request = json.load(sys.stdin)
kind = next((k for k in ("verdict", "faults", "answer") if k + ".json" in request["files"]), "change")
if kind != "change":
    answer = json.loads((root / kind).read_text())
    edits = {name: text for name, text in answer["edits"].items() if name in request["files"]}
    if kind == "verdict" and "change.diff" in request["files"]:
        line = next(l[1:] for l in request["files"]["change.diff"].splitlines()
                    if l.startswith("+") and not l.startswith("+++") and len(l) > 9)
        said = json.loads(edits["verdict.json"])
        said["quote"] = line
        edits["verdict.json"] = json.dumps(said)
    print(json.dumps(dict(brief=answer["brief"], edits=edits)))
    sys.exit(0)
files = request["files"]
if "end.py" in files:
    end = "cancel" if "test_cancel.py" in files else "finish"
    test = f"test_{end}.py"
    edits = {"end.py": f'END = "{end}"\n', test: files[test] + f'assert END == "{end}"\n'}
    brief = f"End with {end}. The end was left open."
elif "test_cancel.py" in files:
    edits = {"left.py": "VALUE = 2\n",
             "test_cancel.py": files["test_cancel.py"]
                 + "assert VALUE == 2\nfrom right import VALUE as OTHER\nassert OTHER != 2, \"both_values_are_two\"\n"}
    brief = "Set the left value to two. One was wrong."
elif "test_finish.py" in files:
    edits = {"right.py": "VALUE = 2\n",
             "test_finish.py": files["test_finish.py"] + "assert VALUE == 2\n"}
    brief = "Set the right value to two. One was wrong."
else:
    edits = {"other.py": "def value():\n    return 1\n",
             "test_other.py": files["test_other.py"] + "assert value() == 1\n"}
    brief = "Return one. Zero was wrong."
print(json.dumps(dict(brief=brief, edits=edits)))
"#;

const GH: &str = r#"#!/usr/bin/env python3
import json, subprocess, sys
from pathlib import Path
root = Path(sys.argv[0]).parent.parent
argv, hub, file = sys.argv[1:], root / "hub.git", root / "request"
def git(*args):
    return subprocess.run(["git", "-C", str(hub), "-c", "user.name=Hub", "-c", "user.email=hub@localhost", *args],
                          check=True, capture_output=True, text=True).stdout.strip()
now = json.loads(file.read_text()) if file.exists() else None
verb = argv[1]
if argv[0] == "repo" and "visibility" in argv:
    print("PUBLIC")
elif argv[0] == "api" and "/check-runs" in verb:
    print("")
elif argv[0] == "api" and verb.startswith("repos/"):
    print(json.dumps([["1", "completed"]]))
elif argv[0] == "api" and "isInMergeQueue" in argv[-3]:
    print(json.dumps(dict(isInMergeQueue=False, autoMergeRequest=None)))
elif argv[0] == "run":
    print("ok")
elif verb == "list":
    print(json.dumps([now] if now and now["state"] == "OPEN" else []))
elif verb == "create":
    now = dict(number=7, url="https://github.com/acme/app/pull/7", state="OPEN", body=sys.stdin.read(),
               title=argv[argv.index("--title") + 1], mergeCommit=None, isCrossRepository=False)
    print(now["url"])
elif verb == "view":
    head = now["headRefOid"] = git("rev-parse", "spool/improve")
    now["statusCheckRollup"] = json.loads((root / "ci").read_text())
    fits = subprocess.run(["git", "-C", str(hub), "merge-tree", "--write-tree", "main", "spool/improve"], capture_output=True)
    now["mergeable"] = "CONFLICTING" if fits.returncode else "MERGEABLE"
    print(json.dumps(now))
elif verb == "edit":
    now.update(title=argv[argv.index("--title") + 1], body=sys.stdin.read())
elif verb == "close":
    now.update(state="CLOSED")
elif verb == "merge":
    head = argv[argv.index("--match-head-commit") + 1]
    both = git("merge-tree", "--write-tree", "main", head)
    made = git("commit-tree", both, "-p", "main", "-p", head, "-m", "Merge")
    git("update-ref", "refs/heads/main", made)
    now.update(state="MERGED", mergeCommit=dict(oid=made))
if now:
    file.write_text(json.dumps(now))
"#;

struct Factory(tempfile::TempDir);

impl Factory {
    fn new() -> Self {
        let files = [
            ("left.py", LEFT),
            ("right.py", RIGHT),
            ("other.py", OTHER),
            ("test_cancel.py", TEST_CANCEL),
            ("test_finish.py", TEST_FINISH),
            ("test_other.py", TEST_OTHER),
            ("whole.py", WHOLE),
        ];
        let check = |id: &str, file: &str| {
            let run = format!("echo {id} >> \"$RAN\"; {PYTHON} -B {file}");
            json!({"id":id,"run":["sh","-c",run],"needs":["*.py"],"env":["RAN"]})
        };
        let checks = json!([
            check("cancel", "test_cancel.py"),
            check("finish", "test_finish.py"),
            check("other", "test_other.py"),
            check("whole", "whole.py")
        ]);
        let areas = [
            ("cancel", "left.py"),
            ("finish", "right.py"),
            ("other", "other.py"),
        ];
        Self::with(&files, checks, &areas)
    }

    /// A project of these files, with its checks. Each area has its file and a test with its name.
    fn with(files: &[(&str, &str)], checks: Value, areas: &[(&str, &str)]) -> Self {
        let f = Self(tempfile::tempdir().unwrap());
        let root = f.root();
        fs::write(root.join("worker.py"), WRITER).unwrap();
        let worker = |name: &str| {
            json!({"group":name,"units":1,"context_bytes":65536,"probe":true,
                "command":worker::command(&root.join("worker.py"), &[name])})
        };
        let pool = json!({"version":1,"default":"ann",
            "resources":{"ann":worker("ann"),"bob":worker("bob")},
            "groups":{"ann":{"billing":"local","slots":3,"limit":90},"bob":{"billing":"local","slots":3,"limit":90}},
            "actions":{"ann":{"writer":"ann"},"bob":{"writer":"bob"}}});
        fs::write(root.join("pool.json"), pool.to_string()).unwrap();
        let app = root.join("app");
        fs::create_dir(&app).unwrap();
        for (name, text) in files {
            fs::write(app.join(name), text).unwrap();
        }
        let checks = json!({"version":1,"groups":checks});
        fs::write(app.join("checks.json"), checks.to_string()).unwrap();
        f.git(&["init", "-q", "-b", "main"]);
        f.commit("Three parts");
        let areas = areas.iter().map(|(id, file)| {
            let test = format!("test_{id}.py");
            json!({"id":id,"files":[file],"tests":[test],"test":[PYTHON,"-B",test]})
        });
        let program = json!({"version":1,"repo":"app","aim":"End one way.","budget":90,
            "areas":Vec::from_iter(areas),"timeout_ms":30000,"judge":"before","backlog":3});
        fs::write(root.join("improve.json"), program.to_string()).unwrap();
        let said = json!({"verdict":"land","reason":REASON,"quote":"VALUE = 2","next":""});
        let answer = json!({"brief":"Judged.","edits":{"verdict.json":said.to_string()}});
        fs::write(root.join("verdict"), answer.to_string()).unwrap();
        fs::write(
            root.join("faults"),
            json!({"skips":"","faults":[]}).to_string(),
        )
        .unwrap();
        fs::write(
            root.join("answer"),
            json!({"answer":"Heard.","brief":"Heard."}).to_string(),
        )
        .unwrap();
        f
    }

    fn root(&self) -> &Path {
        self.0.path()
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

    fn spool(&self, args: &[&str]) -> Command {
        let tools = self.root().join("bin");
        let path = std::env::var("PATH").unwrap_or_default();
        let mut command = Command::new(env!("CARGO_BIN_EXE_spool"));
        command
            .current_dir(self.root())
            .env("PATH", format!("{}:{path}", tools.display()))
            .env("HOME", self.root())
            .env("TMPDIR", self.root())
            .env("XDG_CONFIG_HOME", self.root().join("config"))
            .env("XDG_CACHE_HOME", self.root().join("cache"))
            .env("RAN", self.root().join("ran"))
            .args(args);
        command
    }

    fn json(&self, args: &[&str]) -> Value {
        let out = self.spool(args).output().unwrap();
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
        let mut done = self.json(&["improve", "run", "improve.json"]);
        let mut all = self.json(&["improve", "status", "--all"]);
        for key in ["recent", "delivery"] {
            done[key] = all[key].take();
        }
        done
    }

    /// What the checks wrote since the last time. Each run of one leaves its name.
    fn ran(&self) -> String {
        let at = self.root().join("ran");
        let ran = fs::read_to_string(&at).unwrap_or_default();
        let _ = fs::remove_file(at);
        ran
    }

    fn turns(&self, n: usize) {
        for _ in 0..n {
            self.pass();
            self.json(&["queue", "work", "--live"]);
        }
    }

    /// How many changes are with a judge, or have been and wait for the loop.
    fn judged(&self) -> usize {
        self.json(&["improve", "status", "--all"])["open"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["judge"].is_string())
            .count()
    }

    fn ships(&self) {
        use std::os::unix::fs::PermissionsExt;
        let root = self.root();
        fs::create_dir(root.join("bin")).unwrap();
        fs::write(root.join("bin/gh"), GH).unwrap();
        fs::set_permissions(root.join("bin/gh"), fs::Permissions::from_mode(0o755)).unwrap();
        let hub = root.join("hub.git");
        self.git(&["clone", "-q", "--bare", ".", hub.to_str().unwrap()]);
        self.git(&["remote", "add", "origin", hub.to_str().unwrap()]);
        self.json(&["improve", "pause"]);
        let program = fs::read(root.join("improve.json")).unwrap();
        let mut program: Value = serde_json::from_slice(&program).unwrap();
        program["ship"] = json!({"every_minutes":0});
        fs::write(root.join("improve.json"), program.to_string()).unwrap();
        fs::write(
            root.join("ci"),
            json!([{"name":"Linux","conclusion":"SUCCESS"}]).to_string(),
        )
        .unwrap();
    }
}

fn report(done: &Value) -> String {
    done.to_string()
}

/// Two changes want opposite ends, each with its own test. A third is unrelated.
/// The combined request is red if both ends land. Both stay out, the pair is
/// named, and the unrelated change lands.
#[test]
fn two_changes_that_contradict_each_other_stay_out_and_the_rest_lands() {
    let f = Factory::new();
    for _ in 0..8 {
        if f.judged() == 3 {
            break;
        }
        f.turns(1);
    }
    assert_eq!(f.judged(), 3, "{}", f.json(&["improve", "status", "--all"]));
    f.ships();
    f.json(&["improve", "continue"]);
    f.ran();
    let mut done = f.pass();
    for _ in 0..10 {
        let other = f.git(&["show", "spool/improve:other.py"]);
        if other == OTHER_NEW.trim() && done["broke"].as_u64() == Some(2) {
            break;
        }
        done = f.pass();
    }
    let left = f.git(&["show", "spool/improve:left.py"]);
    let right = f.git(&["show", "spool/improve:right.py"]);
    let other = f.git(&["show", "spool/improve:other.py"]);
    assert_eq!(other, OTHER_NEW.trim(), "{done}");
    assert_eq!(
        left,
        LEFT.trim(),
        "a contradictory change landed: {left}\n{done}"
    );
    assert_eq!(
        right,
        RIGHT.trim(),
        "a contradictory change landed: {right}\n{done}"
    );
    assert_eq!(done["landed"], 1, "{done}");
    // Only the check that failed says who contradicts whom. All others run for the
    // landing itself: a look at each stack of changes, and one at their base.
    let ran = f.ran();
    let runs = ran.lines().filter(|id| *id == "other").count();
    assert!(
        runs < 4,
        "a check that never failed ran {runs} times: {ran}"
    );
    let said = report(&done);
    assert!(
        said.contains("contradict"),
        "the pair was not reported: {said}"
    );
    let recent = done["recent"].as_array().unwrap();
    let pair: Vec<_> = recent
        .iter()
        .filter(|c| c["area"] == "cancel" || c["area"] == "finish")
        .collect();
    assert_eq!(pair.len(), 2, "{done}");
    for change in pair {
        let why = change["why"].as_str().unwrap_or("");
        assert!(why.contains("contradict"), "{change}");
        assert_ne!(change["state"], "landed", "{change}");
    }
}

/// Two parts have the same file, each with a test of its own. All tests wait for a build, so
/// the look before a landing leaves them out.
fn one_end(build: &str) -> Factory {
    let files = [
        ("end.py", "END = \"open\"\n"),
        ("other.py", OTHER),
        ("test_cancel.py", "from end import END\n"),
        ("test_finish.py", "from end import END\n"),
        ("test_other.py", TEST_OTHER),
    ];
    let first = format!("echo build >> \"$RAN\"; mkdir -p made; echo > made/it; {build}");
    let run = format!("echo {{name}} >> \"$RAN\"; {PYTHON} -B test_{{name}}.py");
    let checks = json!([{"id":"tests","each":"test_{name}.py","first":["sh","-c",first],
        "keep":["made"],"run":["sh","-c",run],"needs":["*.py"],"env":["RAN"]}]);
    let areas = [
        ("cancel", "end.py"),
        ("finish", "end.py"),
        ("other", "other.py"),
    ];
    let f = Factory::with(&files, checks, &areas);
    f.ships();
    f.json(&["improve", "continue"]);
    f
}

/// Go on until so many changes have landed and so many broke something.
fn until(f: &Factory, landed: u64, broke: u64) -> Value {
    let mut done = json!(null);
    for _ in 0..12 {
        done = f.pass();
        if done["landed"] == landed && done["broke"] == broke {
            return done;
        }
        assert!(done["landed"].as_u64() <= Some(landed), "{done}");
        f.json(&["queue", "work", "--live"]);
    }
    panic!("{done}");
}

/// Replay of #408: two changes of one file, one after the other, whose tests want opposite
/// things. The second one passes its own test and breaks the one of the other part.
#[test]
fn a_change_that_breaks_the_test_of_another_part_with_its_file_does_not_land() {
    let f = one_end("true");
    until(&f, 2, 0);
    assert_eq!(f.git(&["show", "spool/improve:end.py"]), "END = \"cancel\"");
    let ran = f.ran();

    let done = until(&f, 2, 1);
    let recent = done["recent"].as_array().unwrap();
    let out = recent.iter().find(|c| c["state"] == "broke").unwrap();
    assert_eq!(out["area"], "finish");
    let why = out["why"].as_str().unwrap();
    assert!(
        why.starts_with("tests/cancel passes without this change and fails with it"),
        "{why}"
    );
    assert!(why.contains("AssertionError"), "{why}");
    assert_eq!(f.git(&["show", "spool/improve:end.py"]), "END = \"cancel\"");
    // No request had it either.
    let request = fs::read_to_string(f.root().join("request")).unwrap();
    assert!(!request.contains("End with finish"), "{request}");
    // For the first two, the tests of both parts ran once and with one build. The file of the
    // other change is in one part alone, so that one waited for nothing.
    let mut ran: Vec<_> = ran.lines().collect();
    ran.sort_unstable();
    assert_eq!(ran, ["build", "cancel", "finish"]);
}

/// Not every computer can build the project. GitHub can, so nothing waits for it here and
/// nobody is blamed.
#[test]
fn tests_that_cannot_be_built_here_are_left_to_github() {
    let f = one_end("exit 1");
    until(&f, 2, 0);
    assert_eq!(f.git(&["show", "spool/improve:end.py"]), "END = \"cancel\"");
    let ran = f.ran();
    assert!(ran.contains("build") && !ran.contains("cancel"), "{ran}");
}
