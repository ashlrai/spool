//! One improve round reads open pulls once, and gone pulls and jobs together.
#![cfg(unix)]
#[path = "support/worker.rs"]
mod worker;

use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

const WORKER: &str = r#"
import json, sys
from pathlib import Path
request = json.load(sys.stdin)
root = Path(__file__).parent
with (root / "asked").open("a") as log:
    print(json.dumps(request), file=log)
if "faults.json" in request["files"]:
    diffs = {n: t for n, t in request["files"].items() if n.endswith(".diff")}
    wrong = (root / "wrong").read_text() if (root / "wrong").exists() else ""
    faults = [dict(change=n, input="A list of zeros.", wrong=wrong) for n in diffs if wrong]
    read = {n: max(t.splitlines(), key=len) for n, t in diffs.items()}
    sys.exit(print(json.dumps(dict(brief="Read.", edits={"faults.json": json.dumps(dict(read=read, faults=faults))}))))
if "verdict.json" not in request["files"]:
    sys.exit(print(json.dumps(dict(brief="It does nothing.", edits={}))))
said = dict(verdict="land", reason="With an empty list it divided by zero, and now it returns zero.",
            quote="assert mean([]) == 0")
print(json.dumps(dict(brief="Judged.", edits={"verdict.json": json.dumps(said)})))
"#;

/// Stands in for GitHub. It records every call, lists open pulls, answers the
/// old per-number views, and answers one GraphQL batch of pulls and jobs.
const GH: &str = r#"#!/usr/bin/env python3
import json, re, subprocess, sys
from pathlib import Path
root = Path(sys.argv[0]).parent.parent
argv = sys.argv[1:]
what, verb = argv[:2]
def git(*args):
    return subprocess.run(["git", "-C", str(root / "hub.git"), "-c", "user.name=Hub", "-c", "user.email=hub@localhost", *args],
                          check=True, capture_output=True, text=True).stdout.strip()
def load(name, other):
    return json.loads((root / name).read_text()) if (root / name).exists() else other
def save(name, value):
    (root / name).write_text(json.dumps(value))
def after(flag):
    return argv[argv.index(flag) + 1]
def close(number, reason):
    save("issues", [i for i in issues if i["number"] != number])
    save("closed", load("closed", []) + [dict(number=number, reason=reason)])
with (root / "calls").open("a") as log:
    print(json.dumps(argv), file=log)
issues, pulls = load("issues", []), load("pulls", {})
ci = load("ci", [dict(name="Linux", conclusion="SUCCESS")])
if what == "issue" and verb == "create":
    label, number = dict(name=after("--label")), 41 + len(issues) + len(load("closed", []))
    issues.append(dict(number=number, title=after("--title"), bodyText=sys.stdin.read(), lastEditedAt=None,
                       authorAssociation="OWNER", author=dict(login="keeper"), labels=dict(nodes=[label]),
                       comments=dict(nodes=[]), timelineItems=dict(nodes=[
                           dict(createdAt="2026-01-01T12:00:00Z", label=label, actor=dict(login="keeper"))])))
    save("issues", issues)
    print(f"https://github.com/acme/app/issues/{number}")
elif what == "issue" and verb == "view":
    here = [i for i in issues if i["number"] == int(argv[2]) and not (root / "shut").exists()]
    print(json.dumps(dict(state="OPEN", labels=here[0]["labels"]["nodes"]) if here else dict(state="CLOSED", labels=[])))
elif what == "issue" and verb == "close":
    close(int(argv[2]), after("--reason"))
elif what == "api" and "/check-runs" in verb:
    print("Linux\tsuccess")
elif what == "api" and verb.startswith("repos/"):
    print(json.dumps([["1", "completed"]]))
elif what == "api" and any("isInMergeQueue" in a for a in argv):
    print(json.dumps(dict(isInMergeQueue=False, autoMergeRequest=None)))
elif what == "api" and verb == "graphql" and any("pullRequest(number:" in a or "issue(number:" in a for a in argv):
    query = next(a[6:] for a in argv if a.startswith("query="))
    repo, shut = {}, (root / "shut").exists()
    moved = (root / "moved").read_text().strip() if (root / "moved").exists() else None
    for alias, kind, number in re.findall(r"(\w+):\s*(pullRequest|issue)\(number:\s*(\d+)\)", query):
        n = int(number)
        if kind == "pullRequest":
            pull = pulls.get(str(n))
            if pull is None:
                repo[alias] = None
            else:
                head = moved if moved and str(n) in load("answering", []) else pull["headRefOid"]
                repo[alias] = dict(state=pull["state"], headRefOid=head, mergeCommit=pull.get("mergeCommit"))
        else:
            here = [i for i in issues if i["number"] == n and not shut]
            labels = here[0]["labels"]["nodes"] if here else []
            repo[alias] = dict(state="OPEN" if here else "CLOSED", labels=dict(nodes=labels))
    print(json.dumps(dict(data=dict(repository=repo))))
elif what == "api":
    label = next(a[6:] for a in argv if a.startswith("label="))
    shown = [i for i in issues if dict(name=label) in i["labels"]["nodes"]]
    print(json.dumps(dict(data=dict(repository=dict(nameWithOwner="acme/app", issues=dict(nodes=shown))))))
elif verb == "list":
    asked = after("--json").split(",")
    rows = []
    for p in pulls.values():
        if p["state"] != "OPEN":
            continue
        row = {key: p[key] for key in asked if key != "statusCheckRollup"}
        if "statusCheckRollup" in asked:
            row["statusCheckRollup"] = ci
        rows.append(row)
    print(json.dumps(rows))
elif verb == "view":
    pull = dict(pulls[argv[2]], statusCheckRollup=ci)
    print(json.dumps({key: pull[key] for key in after("--json").split(",")}))
elif verb == "review":
    save("said", load("said", []) + [[int(argv[2]), sys.stdin.read()]])
elif verb == "merge":
    if (root / "rule").exists():
        sys.exit("At least 1 approving review is required")
    pull = pulls[argv[2]]
    files = git("merge-tree", "--write-tree", "main", pull["headRefOid"])
    made = git("commit-tree", files, "-p", "main", "-p", pull["headRefOid"], "-m", "Merge")
    git("update-ref", "refs/heads/main", made)
    pull.update(state="MERGED", mergeCommit=dict(oid=made))
    save("pulls", pulls)
    for issue in pull["closingIssuesReferences"]:
        close(issue["number"], "completed")
"#;

const CODE: &str = "def mean(rows):\n    return sum(rows) / len(rows)\n";
const FIXED: &str = "def mean(rows):\n    return sum(rows) / len(rows) if rows else 0\n";
const TEST: &str = "from code_ import mean\nassert mean([1, 3]) == 2\n";
const CHECKS: &str =
    r#"{"version":1,"groups":[{"id":"whole","run":["python3","-B","whole.py"],"needs":["*.py"]}]}"#;

struct Factory(tempfile::TempDir);

fn area(id: &str, file: &str, test: &str) -> Value {
    json!({"id":id,"files":[file],"tests":[test],"test":["python3","-B",test]})
}

fn earlier(value: &mut Value, seconds: u64) {
    match value {
        Value::Array(all) => all.iter_mut().for_each(|v| earlier(v, seconds)),
        Value::Object(all) => all.values_mut().for_each(|v| earlier(v, seconds)),
        Value::Number(n) if n.as_u64().is_some_and(|n| n > 1_500_000_000) => {
            *value = json!(n.as_u64().unwrap() - seconds);
        }
        _ => {}
    }
}

impl Factory {
    fn new() -> Self {
        let f = Self(tempfile::tempdir().unwrap());
        let root = f.root();
        fs::write(root.join("worker.py"), WORKER).unwrap();
        let worker = |name: &str| {
            json!({"group":name,"units":1,"context_bytes":65536,"probe":true,
                "command":worker::command(&root.join("worker.py"), &[name])})
        };
        f.write(
            "pool.json",
            &json!({"version":1,"default":"ann",
                "resources":{"ann":worker("ann"),"bob":worker("bob")},
                "groups":{"ann":{"billing":"local","slots":2,"limit":90},"bob":{"billing":"local","slots":2,"limit":90}},
                "actions":{"ann":{"writer":"ann"},"bob":{"writer":"bob"}}}),
        );
        fs::create_dir(root.join("app")).unwrap();
        for (name, text) in [
            ("code_.py", CODE),
            ("check.py", TEST),
            ("top.py", "def top(rows):\n    return max(rows)\n"),
            (
                "check_top.py",
                "from top import top\nassert top([1, 3]) == 3\n",
            ),
            ("low.py", "def low(rows):\n    return min(rows)\n"),
            (
                "check_low.py",
                "from low import low\nassert low([1, 3]) == 1\n",
            ),
            ("one.py", "def one():\n    return 0\n"),
            ("check_one.py", "from one import one\nassert one() == 0\n"),
            ("two.py", "def two():\n    return 0\n"),
            ("check_two.py", "from two import two\nassert two() == 0\n"),
            ("three.py", "def three():\n    return 0\n"),
            (
                "check_three.py",
                "from three import three\nassert three() == 0\n",
            ),
            ("whole.py", "import code_, low, top, one, two, three\n"),
            ("checks.json", CHECKS),
        ] {
            fs::write(root.join("app").join(name), text).unwrap();
        }
        f.git("app", &["init", "-q", "-b", "main"]);
        f.git("app", &["add", "-A"]);
        f.git("app", &["commit", "-qm", "Start"]);
        fs::create_dir(root.join("bin")).unwrap();
        fs::write(root.join("bin/gh"), GH).unwrap();
        fs::set_permissions(root.join("bin/gh"), fs::Permissions::from_mode(0o755)).unwrap();
        let hub = root.join("hub.git");
        f.git(
            "app",
            &["clone", "-q", "--bare", ".", hub.to_str().unwrap()],
        );
        f.git("app", &["remote", "add", "origin", hub.to_str().unwrap()]);
        f.write(
            "improve.json",
            &json!({"version":1,"repo":"app","areas":[
                area("mean", "code_.py", "check.py"),
                area("top", "top.py", "check_top.py"),
                area("low", "low.py", "check_low.py"),
                area("one", "one.py", "check_one.py"),
                area("two", "two.py", "check_two.py"),
                area("three", "three.py", "check_three.py")],
                "budget":90,"timeout_ms":30000,"issues":"agent ready","offer":3,
                "ship":{"every_minutes":10080}}),
        );
        f
    }
    fn root(&self) -> &Path {
        self.0.path()
    }
    fn write(&self, name: &str, value: &Value) {
        fs::write(self.root().join(name), value.to_string()).unwrap();
    }
    fn read(&self, name: &str) -> Value {
        let text = fs::read(self.root().join(name)).unwrap_or(b"[]".into());
        serde_json::from_slice(&text).unwrap()
    }
    fn git(&self, folder: &str, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(self.root().join(folder))
            .args(["-c", "user.name=Op", "-c", "user.email=op@localhost"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }
    fn json(&self, args: &[&str]) -> Value {
        let path = std::env::var("PATH").unwrap_or_default();
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(self.root())
            .env(
                "PATH",
                format!("{}:{path}", self.root().join("bin").display()),
            )
            .env("XDG_CONFIG_HOME", self.root().join("config"))
            .env("XDG_CACHE_HOME", self.root().join("cache"))
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }
    fn pass(&self) -> Value {
        self.json(&["improve", "run", "improve.json"]);
        self.json(&["improve", "status", "--all"])
    }
    fn later(&self, seconds: u64) {
        let name = ".spool/improve/main/progress.json";
        let mut all = self.read(name);
        earlier(&mut all, seconds);
        self.write(name, &all);
    }
    fn calls(&self) -> Vec<Value> {
        fs::read_to_string(self.root().join("calls"))
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }
    fn reads(&self) -> usize {
        self.calls().iter().filter(|c| read(c)).count()
    }
    fn hand_in(&self, number: u64, issue: u64, change: impl Fn(&Path)) {
        let (room, hub) = (self.root().join("room"), self.root().join("hub.git"));
        if room.exists() {
            fs::remove_dir_all(&room).unwrap();
        }
        self.git(".", &["clone", "-q", hub.to_str().unwrap(), "room"]);
        change(&room);
        self.git("room", &["add", "-A"]);
        self.git("room", &["commit", "-qm", &format!("Answer {number}")]);
        let there = format!("+HEAD:refs/pull/{number}/head");
        self.git("room", &["push", "-q", "origin", &there]);
        let pull = json!({"number":number,"title":"Return zero for an empty list",
            "url":format!("https://github.com/acme/app/pull/{number}"),"author":{"login":"helper"},
            "headRefName":"answer","headRefOid":self.git("room", &["rev-parse", "HEAD"]),
            "isCrossRepository":false,"isDraft":false,"state":"OPEN","mergeCommit":null,
            "closingIssuesReferences":[{"number":issue,"url":format!("https://github.com/acme/app/issues/{issue}")}]});
        let mut all = self.read("pulls");
        if all.is_array() {
            all = json!({});
        }
        all[number.to_string()] = pull;
        self.write("pulls", &all);
    }
    fn ready(&self) {
        // One job is opened per pass, and GitHub can need a moment to list it.
        for _ in 0..8 {
            if self.read("issues").as_array().is_some_and(|i| i.len() >= 3) {
                break;
            }
            self.pass();
            self.later(120);
        }
        let issues = self.read("issues");
        let issues = issues.as_array().unwrap();
        assert_eq!(issues.len(), 3, "{issues:?}");
        let jobs: Vec<(u64, String)> = issues
            .iter()
            .map(|i| {
                (
                    i["number"].as_u64().unwrap(),
                    i["title"]
                        .as_str()
                        .unwrap()
                        .split(':')
                        .next()
                        .unwrap()
                        .into(),
                )
            })
            .collect();
        for (n, (issue, area)) in jobs.iter().enumerate() {
            self.answer(50 + n as u64, *issue, area);
        }
        self.answer(53, jobs[0].0, &jobs[0].1);
        self.answer(54, jobs[1].0, &jobs[1].1);
        self.write("rule", &json!(true));
        // One new test is tried at a time, so each answering pull needs its own look.
        for _ in 0..6 {
            self.pass();
            self.later(400);
        }
        let mut pulls = self.read("pulls");
        pulls["53"]["state"] = json!("CLOSED");
        pulls["54"]["state"] = json!("CLOSED");
        self.write("pulls", &pulls);
        self.write("answering", &json!(["50", "51", "52"]));
    }
    fn answer(&self, pull: u64, issue: u64, area: &str) {
        self.hand_in(pull, issue, |project| match area {
            "mean" => {
                fs::write(project.join("code_.py"), FIXED).unwrap();
                fs::write(
                    project.join("check.py"),
                    format!("{TEST}assert mean([]) == 0\n"),
                )
                .unwrap();
            }
            "top" => {
                fs::write(
                    project.join("top.py"),
                    "def top(rows):\n    return max(rows, default=0)\n",
                )
                .unwrap();
                fs::write(
                    project.join("check_top.py"),
                    "from top import top\nassert top([1, 3]) == 3\nassert top([]) == 0\n",
                )
                .unwrap();
            }
            "low" => {
                fs::write(
                    project.join("low.py"),
                    "def low(rows):\n    return min(rows, default=0)\n",
                )
                .unwrap();
                fs::write(
                    project.join("check_low.py"),
                    "from low import low\nassert low([1, 3]) == 1\nassert low([]) == 0\n",
                )
                .unwrap();
            }
            "one" => {
                fs::write(project.join("one.py"), "def one():\n    return 1\n").unwrap();
                fs::write(
                    project.join("check_one.py"),
                    "from one import one\nassert one() == 1\n",
                )
                .unwrap();
            }
            "two" => {
                fs::write(project.join("two.py"), "def two():\n    return 2\n").unwrap();
                fs::write(
                    project.join("check_two.py"),
                    "from two import two\nassert two() == 2\n",
                )
                .unwrap();
            }
            "three" => {
                fs::write(project.join("three.py"), "def three():\n    return 3\n").unwrap();
                fs::write(
                    project.join("check_three.py"),
                    "from three import three\nassert three() == 3\n",
                )
                .unwrap();
            }
            other => panic!("unknown area {other}"),
        });
    }
}

/// Reads of pull and job state: the list, each view, and the one batch.
fn read(call: &Value) -> bool {
    let argv: Vec<&str> = call
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    match argv.as_slice() {
        ["pr", "list", ..] | ["pr", "view", ..] | ["issue", "view", ..] => true,
        ["api", "graphql", rest @ ..] => rest.iter().any(|a| {
            (a.contains("pullRequest(number:") || a.contains("issue(number:"))
                && !a.contains("isInMergeQueue")
        }),
        _ => false,
    }
}

#[test]
fn one_round_reads_pulls_and_jobs_in_at_most_two_github_calls() {
    let f = Factory::new();
    f.ready();
    f.later(400);
    fs::write(f.root().join("calls"), "").unwrap();
    f.pass();
    let reads = f.reads();
    assert!(
        reads <= 2,
        "one round made {reads} GitHub reads of pulls and jobs, not at most 2: {:?}",
        f.calls()
    );
}

#[test]
fn a_pull_with_which_old_tests_fail_says_so_there_and_here() {
    let f = Factory::new();
    f.ready();
    let issue = f.read("pulls")["50"]["closingIssuesReferences"][0]["number"].clone();
    let issues = f.read("issues");
    let mut jobs = issues.as_array().unwrap().iter();
    let job = jobs.find(|job| job["number"] == issue).unwrap();
    let area = job["title"].as_str().unwrap().split(':').next().unwrap();
    let files = [("mean", "code_"), ("top", "top"), ("low", "low")];
    let own = files.iter().find(|(id, _)| *id == area);
    let code = own.map_or(area, |(_, code)| *code).to_owned();
    let test = if area == "mean" {
        "check.py".into()
    } else {
        format!("check_{area}.py")
    };
    // It gives something else for everything, and the test holds that now.
    let text = format!("def {area}(rows=None):\n    return 7\n");
    let says = format!("from {code} import {area}\nassert {area}([1, 3]) == 7\n");
    f.hand_in(50, issue.as_u64().unwrap(), |project| {
        fs::write(project.join(format!("{code}.py")), &text).unwrap();
        fs::write(project.join(&test), &says).unwrap();
    });
    fs::remove_file(f.root().join("rule")).unwrap();
    let mut done = json!({});
    for _ in 0..8 {
        done = f.pass();
        f.later(400);
        let rows = done["landings"].as_array().unwrap();
        if rows.iter().any(|row| row["pull"] == 50) {
            break;
        }
    }
    let rows = done["landings"].as_array().unwrap();
    let row = rows.iter().find(|row| row["pull"] == 50).unwrap();
    assert_eq!(row["old_tests_that_fail"], json!([test]), "{row}");
    let told = |call: &Value| call[0] == "pr" && call[1] == "comment" && call[2] == "50";
    assert_eq!(f.calls().iter().filter(|call| told(call)).count(), 1);
}

#[test]
fn a_merged_pull_lands_with_its_merge_commit_and_a_missing_one_goes_after_two_hours() {
    let f = Factory::new();
    f.ready();
    let mut pulls = f.read("pulls");
    let head = pulls["50"]["headRefOid"].as_str().unwrap().to_owned();
    let files = f.git("hub.git", &["merge-tree", "--write-tree", "main", &head]);
    let made = f.git(
        "hub.git",
        &[
            "-c",
            "user.name=Hub",
            "-c",
            "user.email=hub@localhost",
            "commit-tree",
            &files,
            "-p",
            "main",
            "-p",
            &head,
            "-m",
            "Merge",
        ],
    );
    f.git("hub.git", &["update-ref", "refs/heads/main", &made]);
    pulls["50"]["state"] = json!("MERGED");
    pulls["50"]["mergeCommit"] = json!({"oid": made});
    pulls.as_object_mut().unwrap().remove("51");
    f.write("pulls", &pulls);
    f.later(400);
    let done = f.pass();
    assert_eq!(done["landings"][0]["commit"], made);
    f.later(400);
    f.pass();
    f.later(2 * 3600);
    f.pass();
    let left = f.json(&["improve", "status", "--all"]);
    let jobs = left["issues"]["open"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        jobs.iter()
            .all(|row| row["pull"] != json!("https://github.com/acme/app/pull/51")),
        "{jobs:?}"
    );
}

#[test]
fn a_job_without_its_label_stands_down_and_a_moved_head_waits() {
    let f = Factory::new();
    f.ready();
    fs::write(f.root().join("shut"), "").unwrap();
    f.later(400);
    f.pass();
    let said = f.read("said");
    let text = said
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| row[1].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("Somebody closed #") || text.contains("took its label away"),
        "{text}"
    );
    fs::remove_file(f.root().join("shut")).unwrap();
    let f = Factory::new();
    f.ready();
    fs::write(
        f.root().join("moved"),
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    )
    .unwrap();
    f.later(400);
    f.pass();
    let status = f.json(&["improve", "status"]);
    let rows = status["issues"]["open"].as_array().unwrap();
    assert!(
        rows.iter()
            .any(|row| row["status"] == "Somebody added to it just now."),
        "{rows:?}"
    );
}

/// One job for the mean, answered from elsewhere and merged. What follows a merge writes down
/// which commit it had.
fn handed_in() -> Factory {
    let f = Factory::new();
    let then = "echo $SPOOL_COMMIT >> ../../../../released";
    f.write(
        "improve.json",
        &json!({"version":1,"repo":"app","areas":[area("mean", "code_.py", "check.py")],
            "budget":90,"timeout_ms":30000,"issues":"agent ready","offer":1,"backlog":1,
            "ship":{"every_minutes":0,"then":["sh","-c",then]}}),
    );
    for _ in 0..8 {
        if f.read("issues").as_array().is_some_and(|i| !i.is_empty()) {
            break;
        }
        f.pass();
        f.later(400);
    }
    let issue = f.read("issues")[0]["number"].as_u64().unwrap();
    f.json(&["improve", "pause"]);
    f.answer(50, issue, "mean");
    for _ in 0..8 {
        f.pass();
        f.later(400);
        if f.read("pulls")["50"]["state"] == "MERGED" {
            break;
        }
    }
    assert_eq!(f.read("pulls")["50"]["state"], "MERGED");
    f
}

#[test]
fn what_an_agent_elsewhere_hands_in_is_read_before_a_release() {
    let f = handed_in();
    let released = || fs::read_to_string(f.root().join("released")).unwrap_or_default();
    let mut done = f.pass();
    for _ in 0..3 {
        done = f.pass();
    }
    assert_eq!(done["landed"], 1, "{done}");
    assert_eq!(done["unread"]["changes"], 1, "{done}");
    assert_eq!(released(), "");
    assert_eq!(f.json(&["improve", "status"])["recent"][0]["pull"], 50);

    // Whoever judges it has its lines and what it was made for.
    fs::write(f.root().join("asked"), "").unwrap();
    f.json(&["queue", "work", "--live"]);
    let asked = fs::read_to_string(f.root().join("asked")).unwrap();
    let asked: Value = serde_json::from_str(asked.trim()).unwrap();
    let files = asked["files"].as_object().unwrap();
    let text = |end: &str| {
        let file = files.iter().find(|(name, _)| name.ends_with(end));
        file.map_or("", |(_, text)| text.as_str().unwrap())
    };
    let diff = text(".diff");
    assert!(
        diff.contains("+    return sum(rows) / len(rows) if rows else 0"),
        "{diff}"
    );
    assert!(diff.contains("+assert mean([]) == 0"), "{diff}");
    let request = text(".request.txt");
    assert!(request.starts_with("**What to do**"), "{request}");

    for _ in 0..3 {
        done = f.pass();
    }
    assert_eq!(done["unread"]["changes"], 0, "{done}");
    assert_eq!(released().trim(), f.git("hub.git", &["rev-parse", "main"]));
}

#[test]
fn what_an_agent_elsewhere_hands_in_is_taken_back_if_nobody_can_repair_it() {
    let f = handed_in();
    let wrong = "It gives one there, and it has to give zero.";
    fs::write(f.root().join("wrong"), wrong).unwrap();
    let mut done = f.pass();
    f.json(&["queue", "work", "--live"]);
    fs::remove_file(f.root().join("wrong")).unwrap();
    f.json(&["improve", "continue"]);
    for _ in 0..8 {
        done = f.pass();
        if done["taken_back"] == 1 {
            break;
        }
        f.json(&["queue", "work", "--live"]);
        f.later(400);
    }
    assert_eq!(done["faults"]["found"], 1, "{done}");
    assert_eq!(done["taken_back"], 1, "{done}");
    for (file, text) in [("code_.py", CODE), ("check.py", TEST)] {
        assert_eq!(
            f.git("app", &["show", &format!("spool/improve:{file}")]),
            text.trim()
        );
    }
}

/// One that GitHub merged, and then the same project without that commit. GitHub has it, or nobody
/// any more. Says how many nobody has read yet, and how many nobody will.
fn cloned_anew(there: bool) -> [Value; 2] {
    let f = handed_in();
    let mut done = f.pass();
    for _ in 0..3 {
        done = f.pass();
    }
    assert_eq!(done["unread"]["changes"], 1, "{done}");
    let clone = ["clone", "-q", "--no-local", "--single-branch", "."];
    f.git("app", &[&clone[..], &["../new"]].concat());
    let hub = f.root().join("hub.git");
    let origin = ["remote", "set-url", "origin", hub.to_str().unwrap()];
    f.git("new", &origin);
    if !there {
        let start = f.git("new", &["rev-parse", "main"]);
        f.git("hub.git", &["update-ref", "refs/heads/main", &start]);
    }
    fs::rename(f.root().join("app"), f.root().join("old")).unwrap();
    fs::rename(f.root().join("new"), f.root().join("app")).unwrap();
    f.pass();
    f.json(&["queue", "work", "--live"]);
    done = f.pass();
    ["changes", "given_up"].map(|key| done["unread"][key].clone())
}

/// GitHub can merge one after the last look there, and the loop can end before the next one.
#[test]
fn what_github_merged_waits_for_a_look_there_when_the_loop_starts_again() {
    assert_eq!(cloned_anew(true), [0, 0]);
}

#[test]
fn what_github_merged_is_given_up_once_it_is_not_there_either() {
    assert_eq!(cloned_anew(false), [0, 1]);
}
