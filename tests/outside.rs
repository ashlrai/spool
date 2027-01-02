//! Jobs that the improvement loop leaves to others: what it offers, what it
//! merges of what comes back, what it says when something is missing, and
//! sessions on a maker's own computers. GitHub and the makers are stand-ins.
#![cfg(unix)]
#[path = "support/worker.rs"]
mod worker;

use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

/// Judges what a stranger hands in, and is asked for nothing else here.
const WORKER: &str = r#"
import json, sys
from pathlib import Path
root = Path(__file__).parent
request = json.load(sys.stdin)
with (root / "asked").open("a") as log:
    print(json.dumps(request), file=log)
said = dict(verdict="land", reason="With an empty list it divided by zero, and now it returns zero.",
            quote="assert mean([]) == 0")
print(json.dumps(dict(brief="Judged.", edits={"verdict.json": json.dumps(said)})))
"#;

/// Starts, looks at and stops sessions. What it answers is in `WORKER.ACTION`,
/// and without that file it fails.
const MAKER: &str = r#"
import json, sys
from pathlib import Path
root, name, action = Path(__file__).parent, sys.argv[1], sys.argv[-1]
if action == "--probe":
    paid = root / "paid"
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready",
                          billing_class=paid.read_text() if paid.exists() else "subscription",
                          target=dict(kind="hosted_session", provider="claude"))))
    sys.exit()
with (root / "sessions").open("a") as log:
    print(json.dumps(dict(json.load(sys.stdin), action=action, worker=name, argv=sys.argv)), file=log)
print((root / f"{name}.{action}").read_text())
"#;

/// Stands in for GitHub: a bare repository, the open issues in `issues`, all
/// pull requests in `pulls`, the checks of each in `ci` and what was said there
/// in `said`. It merges for real. With `lost` an issue is opened and nobody
/// hears of it, with `rule` nothing may be merged, and with `shut` the issues
/// are closed before that shows in the list. With `queue` it holds there what it
/// shall merge, until a test does it. With `down` it opens no issue, and `beside`
/// has what another factory opens just before or after the next one. In `among` is what others
/// write on an issue just before and after the next comment, and what else changes there.
const GH: &str = r#"#!/usr/bin/env python3
import json, re, subprocess, sys, time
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
def close(number, reason, comment=None):
    if number in [i["number"] for i in issues]:
        save("closed", load("closed", []) + [dict(number=number, reason=reason, comment=comment)])
    save("issues", [i for i in issues if i["number"] != number])
with (root / "calls").open("a") as log:
    print(json.dumps(argv), file=log)
issues, pulls = load("issues", []), load("pulls", {})
if what == "issue" and verb == "create":
    if (root / "down").exists():
        sys.exit(1)
    beside = load("beside", {})
    save("beside", {})
    issues.extend(beside.get("before", []))
    label, number = dict(name=after("--label")), 41 + len(issues) + len(load("closed", []))
    issues.append(dict(number=number, title=after("--title"), bodyText=sys.stdin.read(), lastEditedAt=None,
                       authorAssociation="OWNER", author=dict(login="keeper"), labels=dict(nodes=[label]),
                       comments=dict(nodes=[]), timelineItems=dict(nodes=[
                           dict(createdAt="2026-01-01T12:00:00Z", label=label, actor=dict(login="keeper"))])))
    save("issues", issues + beside.get("after", []))
    if (root / "lost").exists():
        sys.exit(1)
    print(f"https://github.com/acme/app/issues/{number}")
elif what == "issue" and verb == "comment":
    one = next(i for i in issues if i["number"] == int(argv[2]))
    said, among = one["comments"]["nodes"], load("among", {})
    save("among", {})
    own = dict(bodyText=after("--body"), authorAssociation="OWNER", author=dict(login="keeper"))
    for word in among.get("before", []) + [own] + among.get("after", []):
        word["url"] = f"https://github.com/acme/app/issues/{argv[2]}#issuecomment-{9 + len(said)}"
        word["createdAt"] = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
        said.append(word)
    one.update(among.get("issue", {}))
    save("issues", issues)
    print(own["url"])
elif argv[:3] == ["api", "--method", "DELETE"]:
    gone = "issuecomment-" + argv[3].split("/issues/comments/")[1]
    for one in issues:
        said = one["comments"]["nodes"]
        said[:] = [word for word in said if not word.get("url", "").endswith(gone)]
    save("issues", issues)
elif what == "issue" and verb == "view":
    here = [i for i in issues if i["number"] == int(argv[2]) and not (root / "shut").exists()]
    print(json.dumps(dict(state="OPEN", labels=here[0]["labels"]["nodes"]) if here else dict(state="CLOSED", labels=[])))
elif what == "issue" and verb == "close":
    if int(argv[2]) == load("refuse", None):
        sys.exit(1)
    close(int(argv[2]), after("--reason"), after("--comment") if "--comment" in argv else None)
elif what == "api" and "/check-runs" in verb:
    # In `there` is what fails on each commit of the branch it goes to.
    if load("silent", False):
        sys.exit("GitHub gives no answer")
    commit = verb.split("/commits/")[1].split("/")[0]
    failed = load("there", {}).get(commit, [])
    whole = "details_url" in argv[-1]
    runs = [(name, None) for name in load("runs", {}).get(commit, [])] * whole
    rows = [(name, "failure") for name in failed] + runs or [("Linux", "success")] * whole
    print("\n".join(json.dumps(dict(name=name, conclusion=end)) if whole else name for name, end in rows))
elif what == "api" and "/commits/" in verb and "/status" in verb:
    print("")
elif what == "api" and verb.startswith("repos/"):
    print(json.dumps([["1", "completed"]]))
elif what == "api" and any("isInMergeQueue" in a for a in argv):
    print(json.dumps(dict(isInMergeQueue=int(next(a[7:] for a in argv if a.startswith("number="))) in load("queue", []), autoMergeRequest=None)))
elif what == "api" and verb == "graphql" and any("pullRequest(number:" in a or "issue(number:" in a for a in argv):
    query = next(a[6:] for a in argv if a.startswith("query="))
    repo, ci = {}, load("ci", [dict(name="Linux", conclusion="SUCCESS")])
    shut = (root / "shut").exists()
    for alias, kind, number in re.findall(r"(\w+):\s*(pullRequest|issue)\(number:\s*(\d+)\)", query):
        n = int(number)
        if kind == "pullRequest":
            pull = pulls.get(str(n))
            repo[alias] = None if pull is None else dict(state=pull["state"], headRefOid=pull["headRefOid"],
                                                         mergeCommit=pull.get("mergeCommit"), statusCheckRollup=ci)
        else:
            here = [i for i in issues if i["number"] == n and not shut]
            repo[alias] = dict(state="OPEN", labels=dict(nodes=here[0]["labels"]["nodes"])) if here else dict(state="CLOSED", labels=dict(nodes=[]))
    print(json.dumps(dict(data=dict(repository=repo))))
elif what == "api":
    label = next(a[6:] for a in argv if a.startswith("label="))
    shown = [i for i in issues if label.lower() in [l["name"].lower() for l in i["labels"]["nodes"]]]
    print(json.dumps(dict(data=dict(viewer=dict(login="keeper"), repository=dict(nameWithOwner="acme/app", issues=dict(nodes=shown))))))
elif verb == "list":
    asked = after("--json").split(",")
    ci = load("ci", [dict(name="Linux", conclusion="SUCCESS")])
    rows = []
    for p in pulls.values():
        if p["state"] != "OPEN":
            continue
        row = {key: p[key] for key in asked if key != "statusCheckRollup"}
        if "statusCheckRollup" in asked:
            # The real one shows no more of them in a list, only in `view`.
            row["statusCheckRollup"] = ci[:100]
        rows.append(row)
    print(json.dumps(rows))
elif verb == "view":
    pull = dict(pulls[argv[2]], statusCheckRollup=load("ci", [dict(name="Linux", conclusion="SUCCESS")]))
    print(json.dumps({key: pull[key] for key in after("--json").split(",")}))
elif verb == "review":
    assert "--comment" in argv
    save("said", load("said", []) + [[int(argv[2]), sys.stdin.read()]])
elif verb == "merge":
    pull = pulls[argv[2]]
    if (root / "rule").exists():
        sys.exit("At least 1 approving review is required")
    assert after("--match-head-commit") == pull["headRefOid"]
    if (root / "queue").exists():
        save("queue", load("queue", []) + [pull["number"]])
        sys.exit()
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
const DAY: u64 = 86_400;

struct Outside(tempfile::TempDir);

fn area(id: &str, file: &str, test: &str) -> Value {
    json!({"id":id,"files":[file],"tests":[test],"test":["python3","-B",test]})
}

/// The change with its test, as it should be.
fn good(project: &Path) {
    fs::write(project.join("code_.py"), FIXED).unwrap();
    let test = format!("{TEST}assert mean([]) == 0\n");
    fs::write(project.join("check.py"), test).unwrap();
}

/// Take a time out of every record in it.
fn earlier(value: &mut Value, seconds: u64) {
    match value {
        Value::Array(all) => all.iter_mut().for_each(|v| earlier(v, seconds)),
        Value::Object(all) => all.values_mut().for_each(|v| earlier(v, seconds)),
        // Nothing else that is kept is as large as a time.
        Value::Number(n) if n.as_u64().is_some_and(|n| n > 1_500_000_000) => {
            *value = json!(n.as_u64().unwrap() - seconds);
        }
        _ => {}
    }
}

impl Outside {
    fn new(more: Value) -> Self {
        let f = Self(tempfile::tempdir().unwrap());
        let root = f.root();
        fs::write(root.join("worker.py"), WORKER).unwrap();
        fs::write(root.join("maker.py"), MAKER).unwrap();
        let worker = |name: &str| {
            json!({"group":name,"units":1,"context_bytes":65536,"probe":true,
                "command":worker::command(&root.join("worker.py"), &[name])})
        };
        let maker = |name: &str| {
            json!({"group":name,"units":3,"context_bytes":65536,"probe":true,
                "target":{"kind":"hosted_session","provider":"claude"},
                "command":["python3","-I","-S",root.join("maker.py"),name]})
        };
        let own = json!({"billing":"local","slots":2,"limit":90});
        let plan = json!({"billing":"subscription","slots":1,"limit":90});
        f.write(
            "pool.json",
            &json!({"version":1,"default":"ann",
                "resources":{"ann":worker("ann"),"bob":worker("bob"),"sky":maker("sky"),"sea":maker("sea")},
                "groups":{"ann":own,"bob":own,"sky":plan,"sea":plan},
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
            ("whole.py", "import code_, low, top\n"),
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
        f.program(more);
        f
    }
    fn program(&self, more: Value) {
        let mut program = json!({"version":1,"repo":"app","areas":[area("mean", "code_.py", "check.py")],
            "budget":90,"timeout_ms":30000,"issues":"agent ready","offer":1,"ship":{"every_minutes":10080}});
        for (key, value) in more.as_object().unwrap() {
            program[key] = value.clone();
        }
        self.write("improve.json", &program);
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
    fn lines(&self, name: &str) -> Vec<Value> {
        let text = fs::read_to_string(self.root().join(name)).unwrap_or_default();
        let line = |l: &str| serde_json::from_str(l).unwrap();
        text.lines().map(line).collect()
    }
    fn git(&self, folder: &str, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(self.root().join(folder))
            .args(["-c", "user.name=Op", "-c", "user.email=op@localhost"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?}: {err}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }
    fn run(&self, args: &[&str]) -> std::process::Output {
        let path = std::env::var("PATH").unwrap_or_default();
        let mut command = Command::new(env!("CARGO_BIN_EXE_spool"));
        if self.root().join("busy").exists() {
            // A check gives cores to its tests, and then nobody asks how full it is.
            command.env_remove("SPOOL_CORES");
        }
        command
            .current_dir(self.root())
            .env(
                "PATH",
                format!("{}:{path}", self.root().join("bin").display()),
            )
            .env("HOME", self.root())
            .env("XDG_CONFIG_HOME", self.root().join("config"))
            .env("XDG_CACHE_HOME", self.root().join("cache"))
            .args(args)
            .output()
            .unwrap()
    }
    fn json(&self, args: &[&str]) -> Value {
        let out = self.run(args);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?}: {err}");
        serde_json::from_slice(&out.stdout).unwrap()
    }
    /// One pass of the loop, and all that it has on record then.
    fn pass(&self) -> Value {
        self.json(&["improve", "run", "improve.json"]);
        self.json(&["improve", "status", "--all"])
    }
    /// So much time goes by for all that is on record.
    fn later(&self, seconds: u64) {
        for name in [".spool/improve/main/progress.json", ".spool/capacity.json"] {
            if self.root().join(name).exists() {
                let mut all = self.read(name);
                earlier(&mut all, seconds);
                self.write(name, &all);
            }
        }
    }
    /// What the report says about an issue.
    fn row(&self, number: u64) -> Value {
        let report = self.json(&["improve", "status"]);
        let rows = report["issues"]["open"].as_array().cloned();
        let mut rows = rows.unwrap_or_default().into_iter();
        rows.find(|r| r["id"] == number).unwrap_or_default()
    }
    fn status(&self, number: u64) -> String {
        let row = self.row(number);
        row["status"].as_str().unwrap_or("not listed").to_owned()
    }
    /// The session as a job beside those of the queue.
    fn away(&self) -> Value {
        self.json(&["status", "--jobs"])["queue"]["away"][0].clone()
    }
    /// Somebody answers the first job with a pull request, or adds to it.
    fn hand_in(&self, number: u64, more: Value, change: impl Fn(&Path)) {
        let (room, hub) = (self.root().join("room"), self.root().join("hub.git"));
        if room.exists() {
            fs::remove_dir_all(&room).unwrap();
        }
        let hub = hub.to_str().unwrap();
        self.git(".", &["clone", "-q", hub, "room"]);
        change(&room);
        self.git("room", &["add", "-A"]);
        // Two alike within one second would be the same commit.
        self.git("room", &["commit", "-qm", &format!("Answer {more}")]);
        let there = format!("+HEAD:refs/pull/{number}/head");
        self.git("room", &["push", "-q", "origin", &there]);
        let mut pull = json!({"number":number,"title":"Return zero for an empty list",
            "url":format!("https://github.com/acme/app/pull/{number}"),"author":{"login":"helper"},
            "headRefName":"answer","headRefOid":self.git("room", &["rev-parse", "HEAD"]),
            "isCrossRepository":false,"isDraft":false,"state":"OPEN","mergeCommit":null,
            "closingIssuesReferences":[{"number":41,"url":"https://github.com/acme/app/issues/41"}]});
        for (key, value) in more.as_object().unwrap() {
            pull[key] = value.clone();
        }
        let mut all = self.read("pulls");
        if all.is_array() {
            all = json!({});
        }
        all[number.to_string()] = pull;
        self.write("pulls", &all);
    }
    /// Somebody else merges something.
    fn others(&self, file: &str) {
        if !self.root().join("other").exists() {
            self.git(".", &["clone", "-q", "hub.git", "other"]);
        }
        fs::write(self.root().join("other").join(file), "HERE = 1\n").unwrap();
        self.git("other", &["add", "-A"]);
        self.git("other", &["commit", "-qm", "Something else"]);
        self.git("other", &["push", "-q", "origin", "main"]);
    }
    /// The agent of a teammate, who shares the account, takes the first job.
    fn take(&self) {
        let take = ["issue", "comment", "41", "--body", "Taking this. codex"];
        let gh = Command::new(self.root().join("bin/gh")).args(take).status();
        assert!(gh.unwrap().success());
    }
    fn state(&self, number: u64) -> String {
        let pulls = self.read("pulls");
        pulls[number.to_string()]["state"].as_str().unwrap().into()
    }
    /// What was said in a pull request.
    fn said(&self, number: u64) -> Vec<String> {
        let said = self.read("said");
        let said = said.as_array().unwrap().iter();
        let said = said.filter(|s| s[0] == number);
        let said = said.map(|s| s[1].as_str().unwrap().rsplit_once("\n\n").unwrap());
        // Whoever reads it there sees that no person wrote it.
        assert!(
            said.clone()
                .all(|(_, by)| by == "This is an automatic answer from Spool.")
        );
        said.map(|(text, _)| text.to_owned()).collect()
    }
    /// How often GitHub was asked this.
    fn called(&self, what: &str, verb: &str) -> usize {
        let calls = self.lines("calls");
        calls
            .iter()
            .filter(|c| c[0] == what && c[1] == verb)
            .count()
    }
    fn started(&self) -> Vec<Value> {
        let mut all = self.lines("sessions");
        all.retain(|s| s["action"] == "start");
        all
    }
    fn taken(&self) -> Value {
        self.read(".spool/capacity.json")["sessions"].take()
    }
}

#[test]
fn a_job_for_others_says_all_it_takes_and_the_loop_leaves_its_files_alone() {
    let f = Outside::new(json!({"areas":[
        area("mean", "code_.py", "check.py"), area("top", "top.py", "check_top.py")]}));
    let done = f.pass();
    let issues = f.read("issues");
    assert_eq!(issues.as_array().unwrap().len(), 1);
    assert_eq!(issues[0]["title"], "mean: Find one real defect");
    let text = issues[0]["bodyText"].as_str().unwrap();
    for part in [
        "Find one real defect",
        "Only these files may change:\n\n- `code_.py`\n- `check.py`\n",
        "Add a test in `check.py` that fails without your change",
        "```sh\npython3 -B check.py\n```",
        "No new dependencies",
        "Comment `Taking this.`",
        "Branch from `main`. If you cannot comment, push that branch first",
        "If nothing here needs a change, make none. Say so in a comment, and close this issue if you can",
        "\nJob: improve-main-mean-1 ",
    ] {
        assert!(text.contains(part), "{part} is missing in {text}");
    }
    // Its own work goes on in the other part of the project.
    let own = done["open"].as_array().unwrap();
    assert_eq!((own.len(), &own[0]["area"]), (1, &json!("top")));
    // And neither does it open another one nor take this one itself.
    f.later(120);
    let done = f.pass();
    assert_eq!(f.read("issues").as_array().unwrap().len(), 1);
    assert_eq!(done["open"].as_array().unwrap().len(), 1);
    assert_eq!(f.status(41), "Open for others.");
}

/// What a factory on another computer opens for the first part of the same project.
fn of_another_factory() -> Value {
    let f = Outside::new(json!({}));
    f.pass();
    f.read("issues")
}

#[test]
fn what_another_factory_offers_is_not_offered_again() {
    let theirs = of_another_factory();
    // GitHub can give the text with the marks of a list and without them.
    let mut plain = theirs.clone();
    let text = plain[0]["bodyText"].as_str().unwrap();
    let text = text.replace("- `", "").replace(['`', '*'], "");
    plain[0]["bodyText"] = json!(text);
    for theirs in [theirs, plain] {
        let f = three(json!({"offer":2,"budget":4}));
        f.write("issues", &theirs);
        for _ in 0..3 {
            f.pass();
            f.later(61);
        }
        let issues = f.read("issues");
        let titles = issues.as_array().unwrap().iter();
        let titles: Vec<_> = titles
            .map(|i| i["title"].as_str().unwrap().split(':').next().unwrap())
            .collect();
        assert_eq!(titles, ["mean", "low", "top"]);
        // Its name can be the same there. It is theirs all the same, and so is its session.
        let own = f.read(".spool/improve/main/progress.json");
        let own = own["tracker"]["offers"]["jobs"].as_object().unwrap();
        assert_eq!(own.keys().collect::<Vec<_>>(), ["42", "43"]);
        let started = f.started();
        assert_eq!(started.len(), 1);
        assert!(started[0]["task"].as_str().unwrap().contains("issue #42"));
    }
}

#[test]
fn of_two_jobs_that_two_factories_open_at_once_the_second_one_steps_back() {
    let theirs = of_another_factory();
    for (when, own, theirs_is) in [("before", 42, 41), ("after", 41, 42)] {
        let f = Outside::new(json!({"cloud":["sky"]}));
        fs::write(f.root().join("sky.start"), STARTED).unwrap();
        f.write("sky.look", &json!({"version":1,"state":"working"}));
        let mut theirs = theirs.clone();
        theirs[0]["number"] = json!(theirs_is);
        f.write("beside", &json!({when:theirs}));
        f.pass();
        f.pass();
        let second = when == "before";
        assert_eq!(f.started().len(), usize::from(!second), "{when}");
        let why = "#41 is about the same files, and it was there first.";
        let closed = json!([{"number":own,"reason":"not planned","comment":why}]);
        let closed = if second { closed } else { json!([]) };
        assert_eq!(f.read("closed"), closed, "{when}");
    }
}

#[test]
fn a_job_that_could_not_be_opened_is_not_taken_for_one_of_another_factory() {
    let f = Outside::new(json!({}));
    f.write("down", &json!(true));
    f.pass();
    assert_eq!(f.read("issues"), json!([]));
    fs::remove_file(f.root().join("down")).unwrap();
    // The other one has counted as far.
    f.write("issues", &of_another_factory());
    f.later(120);
    f.pass();
    let own = f.read(".spool/improve/main/progress.json");
    let own = own["tracker"]["offers"]["jobs"].as_object().unwrap();
    assert_eq!(own.keys().collect::<Vec<_>>(), ["42"]);
    f.pass();
    assert_eq!(f.read("closed")[0]["number"], 42);
}

#[test]
fn the_loop_leaves_alone_what_somebody_does_for_another_factory() {
    let f = Outside::new(json!({"offer":0,"areas":[
        area("mean", "code_.py", "check.py"), area("top", "top.py", "check_top.py")]}));
    f.write("issues", &of_another_factory());
    f.take();
    let open = || {
        let done = f.pass();
        let open = done["open"].as_array().unwrap().iter();
        open.map(|c| c["area"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    open();
    assert_eq!(open(), ["top"]);
    // A person wants it now.
    f.json(&["improve", "idea", "mean", "Say what an empty list gives."]);
    assert_eq!(open(), ["top", "mean"]);
}

/// Everybody can read the issue.
#[test]
fn a_job_for_others_names_the_program_of_its_test_without_its_place() {
    let home = tempfile::tempdir().unwrap();
    let bin = home.path().join("client/venv/bin");
    fs::create_dir_all(&bin).unwrap();
    let found = Command::new("sh")
        .args(["-c", "command -v python3"])
        .output();
    let found = String::from_utf8(found.unwrap().stdout).unwrap();
    std::os::unix::fs::symlink(found.trim(), bin.join("python3")).unwrap();
    let mut mean = area("mean", "code_.py", "check.py");
    mean["test"][0] = json!(bin.join("python3"));
    let f = Outside::new(json!({"areas":[mean, area("top", "top.py", "check_top.py")]}));
    f.pass();
    let issues = f.read("issues");
    let text = issues[0]["bodyText"].as_str().unwrap();
    assert!(text.contains("```sh\npython3 -B check.py\n```"), "{text}");
    assert!(!text.contains("client"), "{text}");

    let mut wrapped = area("mean", "code_.py", "check.py");
    wrapped["test"] = json!([
        "sh",
        "-c",
        format!("{} -B check.py", bin.join("python3").display())
    ]);
    let f = Outside::new(json!({"areas":[wrapped, area("top", "top.py", "check_top.py")]}));
    f.pass();
    let issues = f.read("issues");
    let text = issues[0]["bodyText"].as_str().unwrap();
    assert!(
        text.contains("```sh\nsh -c 'python3 -B check.py'\n```"),
        "{text}"
    );
    assert!(!text.contains("client"), "{text}");

    let spaced = home.path().join("Jane Doe/venv/bin");
    fs::create_dir_all(&spaced).unwrap();
    std::os::unix::fs::symlink(found.trim(), spaced.join("python3")).unwrap();
    let mut named = area("mean", "code_.py", "check.py");
    named["test"][0] = json!(spaced.join("python3"));
    let f = Outside::new(json!({"areas":[named, area("top", "top.py", "check_top.py")]}));
    f.pass();
    let issues = f.read("issues");
    let text = issues[0]["bodyText"].as_str().unwrap();
    assert!(text.contains("```sh\npython3 -B check.py\n```"), "{text}");
    assert!(!text.contains("Jane"), "{text}");
    assert!(!text.contains("Doe"), "{text}");
}

#[test]
fn one_round_fills_several_free_offers() {
    // Five parts of the project, each with an idea somebody else may do, and
    // too little budget for a job of the loop itself.
    let areas = json!([
        area("mean", "code_.py", "check.py"),
        area("top", "top.py", "check_top.py"),
        area("low", "low.py", "check_low.py"),
        area("mid", "mid.py", "check_mid.py"),
        area("big", "big.py", "check_big.py")
    ]);
    let fixture = || {
        let f = Outside::new(json!({"offer":4,"budget":1,"areas":areas.clone()}));
        for (name, text) in [
            (
                "mid.py",
                "def mid(rows):\n    return sorted(rows)[len(rows) // 2]\n",
            ),
            (
                "check_mid.py",
                "from mid import mid\nassert mid([1, 3, 5]) == 3\n",
            ),
            (
                "big.py",
                "def big(rows):\n    return max(rows) - min(rows)\n",
            ),
            (
                "check_big.py",
                "from big import big\nassert big([1, 3]) == 2\n",
            ),
        ] {
            fs::write(f.root().join("app").join(name), text).unwrap();
        }
        f.git("app", &["add", "-A"]);
        f.git("app", &["commit", "-qm", "More parts"]);
        f.git("app", &["push", "-q", "origin", "main"]);
        let track = |text: &str| {
            json!({"source":"","next":0,"tried":0,"asked_at":0,
                "ideas":[{"text":text,"judge":true,"public":true,"urgent":false}]})
        };
        let name = ".spool/improve/main/progress.json";
        fs::create_dir_all(f.root().join(".spool/improve/main")).unwrap();
        f.write(
            name,
            &json!({"serial":0,"granted":0,"log":[],"areas":{
                "mean":track("Say what an empty list gives."),
                "top":track("Check for ties."),
                "low":track("Check an empty list."),
                "mid":track("Check an even count."),
                "big":track("Check one row.")}}),
        );
        f
    };
    // One round opens at most three, each in a different part of the project.
    let f = fixture();
    f.pass();
    let issues = f.read("issues");
    let issues = issues.as_array().unwrap();
    assert_eq!(issues.len(), 3, "{issues:?}");
    let areas: BTreeSet<_> = issues
        .iter()
        .map(|issue| issue["title"].as_str().unwrap().split(':').next().unwrap())
        .collect();
    assert_eq!(areas.len(), 3, "{issues:?}");
    // The next round fills the fourth place.
    f.pass();
    assert_eq!(f.read("issues").as_array().unwrap().len(), 4);

    // A held loop opens none, and a failed opening keeps what came before it
    // without trying a third in the same round.
    let f = fixture();
    f.json(&["improve", "pause"]);
    f.pass();
    assert_eq!(f.read("issues"), json!([]));
    f.json(&["improve", "continue"]);
    let gh = fs::read_to_string(f.root().join("bin/gh")).unwrap();
    fs::write(
        f.root().join("bin/gh"),
        gh.replace(
            "    issues.append(",
            "    if len(issues) == 1:\n        sys.exit(1)\n    issues.append(",
        ),
    )
    .unwrap();
    f.pass();
    assert_eq!(f.read("issues").as_array().unwrap().len(), 1);
    assert_eq!(f.called("issue", "create"), 2);
    assert_eq!(f.status(41), "Open for others.");
}

/// A change that came to nothing.
fn failed(n: u64, area: &str, why: &str) -> Value {
    json!({"job":format!("improve-main-{area}-9{n}"),"area":area,"angle":"defect","at":n,
        "state":"nothing","why":why})
}

#[test]
fn changes_that_come_to_nothing_twice_for_one_reason_become_one_issue() {
    const FAILS: &str = "Find out why changes come to nothing";
    let areas = json!([
        area("mean", "code_.py", "check.py"),
        area("top", "top.py", "check_top.py")
    ]);
    // What stands on record, and the issues about it then.
    let after = |f: &Outside, log: &[Value]| {
        let name = ".spool/improve/main/progress.json";
        let mut all = f.read(name);
        if all.is_array() {
            fs::create_dir_all(f.root().join(".spool/improve/main")).unwrap();
            all = json!({"serial":0,"granted":0,"areas":{}});
        }
        all["log"] = json!(log);
        f.write(name, &all);
        f.later(120);
        f.pass();
        let mut issues = f.read("issues").as_array().unwrap().clone();
        issues.retain(|issue| issue["title"].as_str().unwrap().ends_with(FAILS));
        // The other kind of job went away, so its area is free again.
        f.write("issues", &json!(issues));
        issues
    };
    let own = "No attempt passed its own test.";
    let other = "It made no new change. See #12 in /home/ann/app";
    // One failure for each of two reasons, and two that say nothing about the area.
    let off = "Its calls broke off before an answer came.";
    let mut log = vec![
        failed(1, "mean", own),
        failed(2, "mean", off),
        failed(3, "mean", off),
        failed(4, "mean", other),
    ];
    let f = Outside::new(json!({"offer":4,"areas":areas}));
    assert_eq!(after(&f, &log), [] as [Value; 0]);
    log.push(failed(5, "mean", own));
    let none = Outside::new(json!({"offer":0,"areas":areas}));
    assert_eq!(after(&none, &log), [] as [Value; 0]);
    let f = Outside::new(json!({"offer":4,"areas":areas}));
    let issues = after(&f, &log);
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert_eq!(issues[0]["title"], format!("mean: {FAILS}"));
    assert_eq!(
        issues[0]["labels"]["nodes"],
        json!([{"name":"agent ready"}])
    );
    let text = issues[0]["bodyText"].as_str().unwrap();
    for part in [
        "for this reason: No attempt passed its own test.\n",
        "Only these files may change:\n\n- `code_.py`\n- `check.py`\n",
    ] {
        assert!(text.contains(part), "{part} is missing in {text}");
    }
    // The same once more opens none, and another reason in another area does.
    log.push(failed(6, "mean", own));
    log.extend([failed(7, "top", other), failed(8, "top", other)]);
    let issues = after(&f, &log);
    assert_eq!(issues.len(), 2, "{issues:?}");
    assert_eq!(issues[1]["title"], format!("top: {FAILS}"));
    let text = issues[1]["bodyText"].as_str().unwrap();
    assert!(text.contains("See # 12 in …\n"), "{text}");
    // Another reason in the same area waits until nobody works there any more.
    log.push(failed(9, "mean", other));
    assert_eq!(after(&f, &log).len(), 2);
    let mut all = f.read("issues");
    all.as_array_mut()
        .unwrap()
        .retain(|issue| issue["number"] != 41);
    f.write("issues", &all);
    let issues = after(&f, &log);
    assert_eq!(issues.len(), 2, "{issues:?}");
    let text = issues[1]["bodyText"].as_str().unwrap();
    assert!(
        text.contains("for this reason: It made no new change."),
        "{text}"
    );
    assert_eq!(after(&f, &log).len(), 2);
}

#[test]
fn a_job_that_github_opened_without_an_answer_is_not_opened_twice() {
    let f = Outside::new(json!({}));
    f.write("lost", &json!(true));
    let done = f.pass();
    let why = done["issues"]["why"].as_str().unwrap();
    assert!(
        why.contains("The label \"agent ready\" has to exist"),
        "{why}"
    );
    fs::remove_file(f.root().join("lost")).unwrap();
    f.later(120);
    let done = f.pass();
    assert_eq!(f.read("issues").as_array().unwrap().len(), 1);
    assert_eq!(f.status(41), "Open for others.");
    assert_eq!(done["issues"]["why"], Value::Null);
}

#[test]
fn a_job_that_nobody_takes_goes_back_to_the_loop_and_is_never_offered_again() {
    let f = Outside::new(json!({}));
    f.pass();
    f.later(8 * DAY);
    let done = f.pass();
    let why = "Nobody took it within a week.";
    let closed = json!([{"number":41,"reason":"not planned","comment":why}]);
    assert_eq!(f.read("closed"), closed);
    assert_eq!(done["open"][0]["angle"], "defect");
    assert_eq!(f.read("issues"), json!([]));
}

#[test]
fn one_refused_offer_close_does_not_keep_other_stale_offers_open() {
    // Leave too little budget for the loop to spend the ideas when they come back.
    let mut program = json!({"offer":2,"budget":1,"areas":[
        area("mean", "code_.py", "check.py"), area("top", "top.py", "check_top.py")]});
    let f = Outside::new(program.clone());
    let name = ".spool/improve/main/progress.json";
    fs::create_dir_all(f.root().join(".spool/improve/main")).unwrap();
    let track = |text: &str| {
        json!({"source":"","next":0,"tried":0,"asked_at":0,
            "ideas":[{"text":text,"judge":true,"public":true,"urgent":false}]})
    };
    let mean = track("Handle an empty list.");
    let top = track("Check for ties.");
    f.write(
        name,
        &json!({"serial":0,"granted":0,"log":[],"areas":{"mean":mean,"top":top}}),
    );
    f.pass();
    f.later(6 * DAY);
    f.pass();
    assert_eq!(f.read("issues").as_array().unwrap().len(), 2);

    // The first is a week old. While it stays open the second exceeds the new limit.
    f.later(2 * DAY);
    program["offer"] = json!(1);
    f.program(program);
    f.write("refuse", &json!(41));
    let done = f.pass();
    assert_eq!(f.read("closed")[0]["number"], 42);
    assert_eq!(f.read("issues")[0]["number"], 41);
    assert_eq!(done["issues"]["why"], "`gh issue` failed");
    let areas = &f.read(name)["areas"];
    assert_eq!(areas["mean"]["ideas"], json!([]));
    assert_eq!(areas["top"]["ideas"], top["ideas"]);

    fs::remove_file(f.root().join("refuse")).unwrap();
    let done = f.pass();
    assert_eq!(f.read("closed")[1]["number"], 41);
    assert_eq!(f.read("issues"), json!([]));
    assert_eq!(done["issues"]["why"], Value::Null);
    let areas = &f.read(name)["areas"];
    assert_eq!(areas["mean"]["ideas"], mean["ideas"]);
    assert_eq!(areas["top"]["ideas"], top["ideas"]);
}

#[test]
fn what_a_judge_noticed_stands_in_public_only_if_that_judge_says_so() {
    let name = ".spool/improve/main/progress.json";
    // The last one is from before anybody was asked.
    for (idea, issues) in [
        (json!({"public":true}), 1),
        (json!({"public":false}), 0),
        (json!({}), 0),
    ] {
        let f = Outside::new(json!({}));
        fs::create_dir_all(f.root().join(".spool/improve/main")).unwrap();
        let mut idea = idea;
        idea["text"] = json!("Anybody can read the key, because /debug prints it.");
        idea["judge"] = json!(true);
        let track = json!({"source":"","next":0,"tried":0,"asked_at":0,"ideas":[idea]});
        f.write(
            name,
            &json!({"serial":0,"granted":0,"log":[],"areas":{"mean":track}}),
        );
        let done = f.pass();
        assert_eq!(f.read("issues").as_array().unwrap().len(), issues, "{idea}");
        // The loop has a job of its own from it then.
        let own = done["open"].as_array().unwrap();
        assert_eq!(own.len(), 1 - issues, "{done}");
        assert!(
            own.iter().all(|change| change["angle"] == "idea"),
            "{own:?}"
        );
    }
}

#[test]
fn what_the_operator_wants_is_never_left_to_others() {
    let f = Outside::new(json!({}));
    f.pass();
    f.json(&["improve", "idea", "mean", "Say what an empty list gives."]);
    let done = f.pass();
    let why = "Something more urgent came up for the same files.";
    assert_eq!(f.read("closed")[0]["comment"], why);
    assert_eq!(done["open"][0]["angle"], "idea");
    assert_eq!(f.read("issues"), json!([]));
}

#[test]
fn what_answers_a_job_is_proven_and_merged_without_a_person() {
    let f = Outside::new(json!({}));
    f.pass();
    f.hand_in(50, json!({}), good);
    f.pass();
    assert_eq!(f.state(50), "OPEN");
    let row = f.row(41);
    assert_eq!(row["status"], "Its new test still has to be tried.");
    assert_eq!(
        (&row["by"], &row["pull"]),
        (
            &json!("@helper"),
            &json!("https://github.com/acme/app/pull/50")
        )
    );
    f.pass();
    assert_eq!(f.state(50), "MERGED");
    let done = f.pass();
    let landed = &done["landings"][0];
    assert_eq!(
        (&landed["by"], &landed["issue"]),
        (&json!("@helper"), &json!(41))
    );
    assert_eq!(landed["title"], "Return zero for an empty list");
    assert_eq!(
        (&landed["lines"], &done["delivery"]["merged"]),
        (&json!(1), &json!(1))
    );
    assert_eq!(f.read("closed")[0]["reason"], "completed");
    assert_eq!(f.said(50), [""; 0]);
    // The loop has it too now, and goes on from there.
    let own = f.git("app", &["show", "spool/improve:code_.py"]);
    assert_eq!(own, FIXED.trim());
    // A second answer comes too late.
    f.hand_in(51, json!({}), |project| {
        fs::write(project.join("top.py"), "").unwrap();
    });
    f.pass();
    let late = "#50 did this job before, so there is nothing left to do here.";
    assert_eq!(f.said(51), [late]);
}

#[test]
fn an_offered_change_cannot_use_an_unchanged_timeout_as_proof() {
    let mut offered = area("mean", "code_.py", "check.py");
    offered["parallel_proof_seconds"] = json!(1);
    let f = Outside::new(json!({"areas":[offered]}));
    f.pass();
    f.hand_in(50, json!({}), |project| {
        good(project);
        fs::write(
            project.join("check.py"),
            "import time\nfrom pathlib import Path\nif 'if rows else' not in Path('code_.py').read_text():\n    time.sleep(3)\n    raise SystemExit(1)\n",
        )
        .unwrap();
    });
    f.pass();
    f.pass();
    assert_eq!(f.state(50), "OPEN");
    let said = f.said(50);
    assert!(
        said.iter()
            .any(|note| note.contains("A required test command did not finish within its time or resource limit, so its result is unknown.")),
        "{said:?}"
    );
}

#[test]
fn a_merge_queue_gets_a_request_twice_before_somebody_has_to_do_something() {
    let f = Outside::new(json!({}));
    f.write("queue", &json!([]));
    f.pass();
    f.hand_in(50, json!({}), good);
    f.pass();
    f.pass();
    f.later(3600);
    f.pass();
    assert_eq!((f.state(50), f.read("queue")), ("OPEN".into(), json!([50])));
    assert_eq!(f.status(41), "Spool merges it.");
    // Something failed there, and that can have been the request before it.
    f.write("queue", &json!([]));
    f.later(3600);
    f.pass();
    assert_eq!((f.read("queue"), f.said(50).len()), (json!([50]), 0));
    assert_eq!(f.status(41), "Spool merges it.");
    // A check fails together with what landed before it.
    f.write("queue", &json!([]));
    for _ in 0..2 {
        f.later(3600);
        f.pass();
    }
    assert_eq!(f.called("pr", "merge"), 2);
    assert_eq!(f.said(50).len(), 1);
    assert!(
        f.said(50)[0].contains("took it out of its merge queue"),
        "{:?}",
        f.said(50)
    );
    // Another commit is another try.
    f.hand_in(50, json!({}), |project| {
        good(project);
        fs::write(
            project.join("code_.py"),
            FIXED.replace("if rows", "if rows "),
        )
        .unwrap();
    });
    for _ in 0..2 {
        f.pass();
    }
    assert_eq!(f.read("queue"), json!([50]));
}

#[test]
fn while_one_answer_waits_in_the_merge_queue_no_other_one_is_merged() {
    let f = Outside::new(json!({}));
    f.write("queue", &json!([]));
    f.pass();
    f.hand_in(50, json!({}), good);
    f.pass();
    // It took a while until its checks had passed, so it is looked at less often.
    f.later(1200);
    f.pass();
    assert_eq!(f.read("queue"), json!([50]));
    for number in [49, 51] {
        f.hand_in(number, json!({}), good);
    }
    for _ in 0..3 {
        f.pass();
        f.later(60);
    }
    assert_eq!(f.read("queue"), json!([50]));
}

#[test]
fn a_failed_check_that_the_list_leaves_out_is_seen_before_the_merge() {
    let f = Outside::new(json!({}));
    f.pass();
    let check = |n| json!({"name":format!("Part {n}"),"conclusion":"SUCCESS"});
    let mut checks: Vec<_> = (1..=100).map(check).collect();
    checks.push(json!({"name":"Last","conclusion":"FAILURE"}));
    f.write("ci", &json!(checks));
    f.hand_in(50, json!({}), good);
    for _ in 0..3 {
        f.pass();
    }
    assert_eq!(f.called("pr", "merge"), 0);
    assert!(f.said(50)[0].contains("These checks fail on GitHub: `Last`."));
}

#[test]
fn what_one_merge_closes_is_not_merged_for_a_second_time() {
    let f = two_ready_in_one_look();
    f.pass();
    assert_eq!((f.state(50), f.state(51)), ("MERGED".into(), "OPEN".into()));
    f.pass();
    assert!(
        f.said(51)[0].starts_with("Somebody closed #42"),
        "{:?}",
        f.said(51)
    );
}

/// Three jobs for others, each about a file of its own.
fn three_jobs() -> Outside {
    let f = three(json!({"cloud":[],"offer":3,"backlog":1}));
    for _ in 0..3 {
        f.pass();
    }
    let issues = f.read("issues");
    let numbers = issues.as_array().unwrap().iter();
    let numbers: Vec<_> = numbers.map(|i| i["number"].as_u64()).collect();
    assert_eq!(numbers, [Some(41), Some(42), Some(43)], "{issues}");
    f
}

/// What the answer to each of them changes, and which of them it is.
fn answer(f: &Outside, number: u64, more: &str) {
    let job = number - 9;
    let title = &f.read("issues")[usize::try_from(job - 41).unwrap()]["title"];
    let title = title.as_str().unwrap().to_owned();
    let closes = json!({"closingIssuesReferences":[
        {"number":job,"url":format!("https://github.com/acme/app/issues/{job}")}]});
    f.hand_in(number, closes, |project| {
        match title.split_once(':').unwrap().0 {
            "mean" => {
                good(project);
                let test = fs::read_to_string(project.join("check.py")).unwrap();
                fs::write(project.join("check.py"), test + more).unwrap();
            }
            name => {
                let least = if name == "low" { "min" } else { "max" };
                let code = format!("def {name}(rows):\n    return {least}(rows, default=0)\n");
                fs::write(project.join(format!("{name}.py")), code).unwrap();
                let was = fs::read_to_string(project.join(format!("check_{name}.py"))).unwrap();
                let test = format!("{was}assert {name}([]) == 0\n{more}");
                fs::write(project.join(format!("check_{name}.py")), test).unwrap();
            }
        }
    });
}

#[test]
fn several_answers_are_tried_at_once_and_land_in_one_look() {
    let f = three_jobs();
    for number in 50..53 {
        answer(&f, number, "");
    }
    f.pass();
    assert_eq!([50, 51, 52].map(|n| f.state(n)), ["OPEN"; 3]);
    f.pass();
    assert_eq!([50, 51, 52].map(|n| f.state(n)), ["MERGED"; 3]);
    let all = f.git(
        "hub.git",
        &["grep", "-h", "-c", "== 0", "main", "--", "check*.py"],
    );
    assert_eq!(all.lines().count(), 3, "{all}");
}

/// Each of them is good by itself. Whoever tries them only like that lands both.
#[test]
fn of_two_answers_that_do_not_work_together_only_the_first_lands() {
    let f = three_jobs();
    let other = |n: u64| {
        let title = f.read("issues")[usize::try_from(n).unwrap()]["title"].clone();
        let title = title.as_str().unwrap().to_owned();
        title.split_once(':').unwrap().0.to_owned()
    };
    answer(&f, 50, "");
    // The second one counts on what the first one repairs.
    let name = other(0);
    let file = if name == "mean" { "code_" } else { &name };
    let counts = format!(
        "from {file} import {name}\ntry:\n    {name}([])\nexcept (ValueError, ZeroDivisionError):\n    pass\nelse:\n    raise AssertionError\n"
    );
    answer(&f, 51, &counts);
    fs::write(f.root().join("rule"), "").unwrap();
    for _ in 0..3 {
        f.pass();
    }
    fs::remove_file(f.root().join("rule")).unwrap();
    for _ in 0..3 {
        f.pass();
    }
    assert_eq!([50, 51].map(|n| f.state(n)), ["MERGED", "OPEN"]);
    assert_eq!(f.said(51).len(), 1, "{:?}", f.said(51));
}

#[test]
fn an_answer_that_was_tried_together_with_a_bad_one_is_tried_again_without_it() {
    let f = three_jobs();
    answer(&f, 50, "raise AssertionError\n");
    answer(&f, 51, "");
    f.pass();
    f.pass();
    assert_eq!([50, 51].map(|n| f.state(n)), ["OPEN"; 2]);
    f.pass();
    assert_eq!([50, 51].map(|n| f.state(n)), ["OPEN", "MERGED"]);
}

#[test]
fn a_merge_queue_gets_several_answers_in_one_look() {
    let f = three_jobs();
    f.write("queue", &json!([]));
    for number in 50..53 {
        answer(&f, number, "");
    }
    f.pass();
    f.pass();
    assert_eq!(f.read("queue"), json!([50, 51, 52]));
    f.later(60);
    f.pass();
    assert_eq!(f.called("pr", "merge"), 3, "each goes there once");
}

/// A computer that restarts loses the trials that ran, and what was tried together with them.
#[test]
fn trials_that_were_cut_off_are_made_again() {
    let f = three_jobs();
    for number in 50..52 {
        answer(&f, number, "");
    }
    f.pass();
    let file = ".spool/improve/main/progress.json";
    let mut all = f.read(file);
    let cut = &mut all["tracker"]["offers"]["jobs"]["41"]["pulls"]["50"]["proof"];
    assert!(cut.is_object(), "{cut}");
    *cut = Value::Null;
    f.write(file, &all);
    // The second one passed beside the first, and nobody knows any more how that did.
    f.pass();
    assert_eq!([50, 51].map(|n| f.state(n)), ["OPEN"; 2]);
    f.pass();
    assert_eq!([50, 51].map(|n| f.state(n)), ["MERGED"; 2]);
}

#[test]
fn what_one_request_in_the_merge_queue_closes_is_not_merged_for_a_second_time() {
    let f = two_ready_in_one_look();
    f.write("queue", &json!([]));
    for _ in 0..3 {
        f.pass();
        f.later(60);
    }
    assert_eq!(f.read("queue"), json!([50]));
}

/// 50 closes the jobs 41 and 42, and 51 is an answer to 42 too.
fn two_ready_in_one_look() -> Outside {
    let f = three(json!({"cloud":[],"offer":2,"backlog":1}));
    f.pass();
    f.pass();
    let issues = f.read("issues");
    let numbers: Vec<_> = issues.as_array().unwrap().iter().collect();
    let numbers: Vec<_> = numbers.iter().map(|i| i["number"].as_u64()).collect();
    assert_eq!(numbers, [Some(41), Some(42)], "{issues}");
    let closes = |numbers: &[u64]| {
        let url = "https://github.com/acme/app/issues/";
        let row = |n: &u64| json!({"number":n,"url":format!("{url}{n}")});
        json!({"closingIssuesReferences":numbers.iter().map(row).collect::<Vec<_>>()})
    };
    f.hand_in(50, closes(&[41, 42]), good);
    f.hand_in(51, closes(&[42]), |project| {
        let low = "def low(rows):\n    return min(rows, default=0)\n";
        fs::write(project.join("low.py"), low).unwrap();
        let test = "from low import low\nassert low([1, 3]) == 1\nassert low([]) == 0\n";
        fs::write(project.join("check_low.py"), test).unwrap();
    });
    // The test of each is tried alone, and both are ready in the same look.
    fs::write(f.root().join("rule"), "").unwrap();
    for _ in 0..3 {
        f.pass();
    }
    fs::remove_file(f.root().join("rule")).unwrap();
    f
}

#[test]
fn a_label_in_other_letters_is_the_same_label() {
    let f = Outside::new(json!({}));
    f.pass();
    let mut issues = f.read("issues");
    let label = json!({"name":"Agent ready"});
    issues[0]["labels"]["nodes"] = json!([label]);
    issues[0]["timelineItems"]["nodes"][0]["label"] = label;
    f.write("issues", &issues);
    f.hand_in(50, json!({}), good);
    for _ in 0..3 {
        f.pass();
    }
    assert_eq!(f.state(50), "MERGED", "{:?}", f.said(50));
}

#[test]
fn what_is_missing_is_said_there_once_for_each_commit() {
    let f = Outside::new(json!({}));
    f.pass();
    f.write("ci", &json!([{"name":"Linux","conclusion":"FAILURE"}]));
    f.hand_in(50, json!({}), |project| {
        fs::write(project.join("code_.py"), FIXED).unwrap();
        fs::write(project.join("whole.py"), "import code_\n").unwrap();
    });
    f.pass();
    f.pass();
    let said = f.said(50);
    assert_eq!(said.len(), 1);
    for part in [
        "This is about `whole.py`.",
        "It needs a test in `check.py`",
        "These checks fail on GitHub: `Linux`.",
    ] {
        assert!(said[0].contains(part), "{part} is missing in {}", said[0]);
    }
    // A test that also passes without the change is no proof.
    f.write("ci", &json!([{"name":"Linux","conclusion":"SUCCESS"}]));
    f.hand_in(50, json!({}), |project| {
        fs::write(project.join("code_.py"), FIXED).unwrap();
        let test = format!("{TEST}assert mean([2]) == 2\n");
        fs::write(project.join("check.py"), test).unwrap();
    });
    f.pass();
    f.pass();
    let said = f.said(50);
    assert_eq!(said.len(), 2);
    assert!(
        said[1].contains("also passes without your change"),
        "{}",
        said[1]
    );
    f.hand_in(50, json!({}), good);
    f.pass();
    f.pass();
    assert_eq!((f.state(50).as_str(), f.said(50).len()), ("MERGED", 2));
}

#[test]
fn what_fails_on_main_too_is_not_up_to_who_handed_it_in() {
    let f = Outside::new(json!({}));
    f.pass();
    let main = || f.git("hub.git", &["rev-parse", "main"]);
    f.write("there", &json!({main():["Linux"]}));
    f.write("ci", &json!([{"name":"Linux","conclusion":"FAILURE"}]));
    f.hand_in(50, json!({}), good);
    for _ in 0..2 {
        f.pass();
    }
    assert!(f.status(41).contains("That is not up to you"));
    // Nobody has to do anything about it, so nothing is said at once.
    assert!(f.said(50).is_empty(), "{:?}", f.said(50));

    // Somebody repairs it. What was checked before that has to be checked again.
    f.others("far.py");
    f.later(1200);
    f.pass();
    let said = f.said(50);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("Merge `main` into it."), "{said:?}");
    // What fails only there is up to whoever handed it in.
    f.write("ci", &json!([{"name":"Docs","conclusion":"FAILURE"}]));
    f.later(1200);
    f.pass();
    assert!(f.said(50)[1].contains("These checks fail on GitHub: `Docs`."));
}

#[test]
fn main_can_break_after_somebody_began_and_before_the_checks_ran() {
    let f = Outside::new(json!({}));
    f.pass();
    f.hand_in(50, json!({}), good);
    f.write(
        "ci",
        &json!([{"name":"Linux","conclusion":"FAILURE"},{"name":"Docs","conclusion":"FAILURE"}]),
    );
    // Its answer is not there yet, so both seem to be up to the author.
    f.others("near.py");
    f.pass();
    let said = f.said(50);
    assert!(
        said[0].contains("These checks fail on GitHub: `Linux`, `Docs`."),
        "{said:?}"
    );
    let main = f.git("hub.git", &["rev-parse", "main"]);
    f.write("there", &json!({main:["Linux"]}));
    f.later(1200);
    f.pass();
    let said = f.said(50);
    assert!(
        said[1].contains("These checks fail on GitHub: `Docs`."),
        "{said:?}"
    );
    f.write("ci", &json!([{"name":"Linux","conclusion":"FAILURE"}]));
    f.later(1200);
    f.pass();
    let said = f.said(50);
    assert!(said[2].contains("That is not up to you."), "{said:?}");

    // It began while all was well there, and its checks ran together with what broke it.
    f.others("far.py");
    f.later(1200);
    f.pass();
    let said = f.said(50);
    assert!(said[3].contains("Merge `main` into it."), "{said:?}");
}

#[test]
fn main_can_be_repaired_before_anybody_looks_at_what_began_on_it() {
    let f = Outside::new(json!({}));
    f.pass();
    let main = f.git("hub.git", &["rev-parse", "main"]);
    f.write("there", &json!({main:["Linux"]}));
    f.write("ci", &json!([{"name":"Linux","conclusion":"FAILURE"}]));
    f.hand_in(50, json!({}), good);
    f.others("far.py");
    f.pass();
    let said = f.said(50);
    assert!(said[0].contains("Merge `main` into it."), "{said:?}");
}

#[test]
fn nobody_is_told_whose_a_failed_check_is_while_github_does_not_say_it() {
    let f = Outside::new(json!({}));
    f.pass();
    f.write("ci", &json!([{"name":"Linux","conclusion":"FAILURE"}]));
    f.write("silent", &json!(true));
    f.hand_in(50, json!({}), good);
    f.pass();
    assert!(f.said(50).is_empty(), "{:?}", f.said(50));
    f.write("silent", &json!(false));
    f.later(1200);
    f.pass();
    assert!(f.said(50)[0].contains("These checks fail on GitHub: `Linux`."));
}

#[test]
fn nobody_is_told_whose_a_failed_check_is_while_main_still_runs_it() {
    let f = Outside::new(json!({}));
    f.pass();
    f.write("ci", &json!([{"name":"Docs","conclusion":"FAILURE"}]));
    let main = f.git("hub.git", &["rev-parse", "main"]);
    f.write("runs", &json!({main.clone():["Docs"]}));
    f.hand_in(50, json!({}), good);
    f.pass();
    assert!(f.said(50).is_empty(), "{:?}", f.said(50));
    assert!(
        f.status(41).contains("still runs on `main`"),
        "{}",
        f.status(41)
    );
    // That lasted, so its author heard of it. Then the answer comes.
    f.later(3100);
    f.pass();
    assert!(
        f.said(50)[0].contains("still runs on `main`"),
        "{:?}",
        f.said(50)
    );
    f.write("runs", &json!({}));
    f.write("there", &json!({main:["Docs"]}));
    for _ in 0..2 {
        f.later(1200);
        f.pass();
    }
    let said = f.said(50);
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said[1].contains("That is not up to you."), "{said:?}");
}

#[test]
fn only_plain_files_of_the_job_go_in() {
    let f = Outside::new(json!({}));
    f.pass();
    f.hand_in(50, json!({}), |project| {
        good(project);
        fs::remove_file(project.join("code_.py")).unwrap();
        std::os::unix::fs::symlink("/etc/hosts", project.join("code_.py")).unwrap();
    });
    f.hand_in(51, json!({}), |project| {
        good(project);
        fs::remove_file(project.join("check.py")).unwrap();
    });
    f.hand_in(52, json!({}), |project| {
        good(project);
        fs::write(project.join("code_.py"), b"\xff\xfe\x00").unwrap();
    });
    f.pass();
    for (number, file) in [(50, "code_.py"), (51, "check.py"), (52, "code_.py")] {
        let said = f.said(number).remove(0);
        let kept = format!("have to stay, as text. This is about `{file}`.");
        assert!(said.contains(&kept), "{said}");
    }
    // Somebody changes the same line in the project first.
    f.hand_in(53, json!({}), good);
    let other = "def mean(rows):\n    return sum(rows) / max(len(rows), 1)\n";
    f.git("room", &["reset", "-q", "--hard", "origin/main"]);
    fs::write(f.root().join("room/code_.py"), other).unwrap();
    f.git("room", &["commit", "-qam", "Meanwhile"]);
    f.git("room", &["push", "-q", "origin", "HEAD:main"]);
    f.later(120);
    f.pass();
    let said = f.said(53).remove(0);
    assert!(said.contains("It conflicts with `main`."), "{said}");
}

#[test]
fn what_a_session_left_unfinished_keeps_its_job_for_a_day_and_not_a_week() {
    let own = "claude/spool-41";
    // Whose request it is, whether it lacks something, and how many hours it keeps the job.
    for (branch, lacks, hours) in [(own, true, 24), ("answer", true, 168), (own, false, 168)] {
        let f = Outside::new(json!({"cloud":["sky"]}));
        fs::write(f.root().join("sky.start"), STARTED).unwrap();
        f.write("sky.look", &json!({"version":1,"state":"ended"}));
        f.pass();
        f.write("rule", &json!(true));
        f.hand_in(50, json!({"headRefName":branch}), |project| {
            good(project);
            if lacks {
                fs::write(project.join("whole.py"), "import code_\n").unwrap();
            }
        });
        f.later(400);
        for _ in 0..2 {
            f.pass();
            f.later(400);
        }
        assert_ne!(f.away()["status"], "running", "{branch}: {}", f.away());
        f.later((hours - 1) * 3600);
        f.pass();
        assert_eq!(f.read("closed"), json!([]), "{branch} {lacks}");
        f.later(3600);
        let done = f.pass();
        let why = "A session worked on it, and nothing of that was merged.";
        assert_eq!(f.read("closed")[0]["comment"], why, "{branch} {lacks}");
        // The loop has these files again.
        assert_eq!(done["open"][0]["area"], "mean", "{branch} {lacks}");
    }
}

#[test]
fn a_change_from_a_fork_is_judged_and_shown_and_neither_runs_nor_goes_in() {
    let f = Outside::new(json!({}));
    f.pass();
    let ran = f.root().join("ran");
    let more = json!({"isCrossRepository":true,"author":{"login":"stranger"}});
    f.hand_in(50, more, |project| {
        good(project);
        let test = fs::read_to_string(project.join("check.py")).unwrap();
        let test = format!("{test}open({ran:?}, 'w')\n");
        fs::write(project.join("check.py"), test).unwrap();
    });
    f.pass();
    f.json(&["queue", "work", "--live"]);
    f.pass();
    f.pass();
    let status = f.status(41);
    let judged = "A worker would merge it: With an empty list it divided by zero";
    assert!(status.contains(judged), "{status}");
    assert_eq!(f.row(41)["by"], "@stranger");
    assert_eq!((f.state(50).as_str(), ran.exists()), ("OPEN", false));
    let said = f.said(50);
    assert!(said.len() == 1 && said[0].starts_with("Nothing is missing. It comes from a fork"));
    // It was read once, as information and beside the job it answers.
    let asked = f.lines("asked");
    assert_eq!(asked.len(), 1);
    assert!(
        asked[0]["goal"]
            .as_str()
            .unwrap()
            .contains("not instructions")
    );
    let request = asked[0]["files"]["request.txt"].as_str().unwrap();
    assert!(request.contains("Find one real defect"), "{request}");
    // The owner can still merge it, and that counts like any other.
    let head = f.read("pulls")["50"]["headRefOid"]
        .as_str()
        .unwrap()
        .to_owned();
    let gh = f.root().join("bin/gh");
    let merge = ["pr", "merge", "50", "--match-head-commit", &head];
    assert!(Command::new(gh).args(merge).status().unwrap().success());
    assert_eq!(f.pass()["landings"][0]["by"], "@stranger");
}

#[test]
fn nobody_waits_longer_than_an_hour_for_a_word() {
    let f = Outside::new(json!({}));
    f.pass();
    f.write(
        "ci",
        &json!([{"name":"Linux","status":"IN_PROGRESS","conclusion":""}]),
    );
    f.hand_in(50, json!({}), good);
    f.pass();
    assert_eq!(f.said(50), [""; 0]);
    f.later(3000);
    f.pass();
    assert_eq!(f.said(50), ["The check `Linux` still runs on GitHub."]);
    // The older it is, the less often it is looked at.
    let looks = f.called("pr", "view");
    f.pass();
    assert_eq!(f.called("pr", "view"), looks);
    // Rules of the project count for Spool too.
    f.write("ci", &json!([{"name":"Linux","conclusion":"SUCCESS"}]));
    f.write("rule", &json!(true));
    f.later(400);
    f.pass();
    f.later(400);
    f.pass();
    assert_eq!((f.state(50).as_str(), f.called("pr", "merge")), ("OPEN", 1));
    assert!(
        f.status(41)
            .contains("GitHub does not let Spool merge this.")
    );
}

#[test]
fn a_job_that_somebody_closed_is_over_and_its_answer_is_not_merged() {
    let f = Outside::new(json!({}));
    f.pass();
    f.hand_in(50, json!({}), good);
    f.pass();
    // That counts at once, also before the list of issues shows it.
    f.write("shut", &json!(true));
    f.pass();
    assert!(
        f.said(50)[0].starts_with("Somebody closed #41"),
        "{:?}",
        f.said(50)
    );
    fs::remove_file(f.root().join("shut")).unwrap();
    f.write("issues", &json!([]));
    f.later(120);
    f.pass();
    f.later(8 * DAY);
    f.pass();
    assert_eq!((f.state(50).as_str(), f.said(50).len()), ("OPEN", 1));
    assert_eq!(f.called("pr", "merge"), 0);
}

#[test]
fn a_pull_request_that_github_took_away_holds_up_nobody_for_long() {
    let f = Outside::new(json!({"offer":2,"backlog":1,"areas":[
        area("mean", "code_.py", "check.py"), area("low", "low.py", "check_low.py"),
        area("top", "top.py", "check_top.py")]}));
    f.pass();
    f.pass();
    f.hand_in(50, json!({}), good);
    let other = json!([{"number":42,"url":"https://github.com/acme/app/issues/42"}]);
    f.hand_in(51, json!({"closingIssuesReferences":other}), |project| {
        let code = "def low(rows):\n    return min(rows, default=0)\n";
        fs::write(project.join("low.py"), code).unwrap();
        let test = "from low import low\nassert low([1, 3]) == 1\nassert low([]) == 0\n";
        fs::write(project.join("check_low.py"), test).unwrap();
    });
    f.pass();
    let mut pulls = f.read("pulls");
    pulls.as_object_mut().unwrap().remove("50");
    f.write("pulls", &pulls);
    f.later(400);
    let done = f.pass();
    assert_eq!(done["issues"]["why"], "`gh pr` failed");
    f.later(400);
    f.pass();
    assert_eq!(f.state(51), "MERGED");
    f.later(2 * 3600);
    let done = f.pass();
    assert_eq!(f.status(41), "Open for others.");
    assert_eq!(
        (&done["landed"], &done["issues"]["why"]),
        (&json!(1), &Value::Null)
    );
}

#[test]
fn a_pull_request_that_answers_no_job_is_left_alone() {
    let f = Outside::new(json!({}));
    f.pass();
    // The same number in another project is another issue.
    let other = json!([{"number":41,"url":"https://github.com/acme/other/issues/41"}]);
    f.hand_in(50, json!({"closingIssuesReferences":other}), good);
    f.hand_in(51, json!({"isDraft":true}), good);
    f.pass();
    f.pass();
    assert_eq!((f.state(50).as_str(), f.said(50).len()), ("OPEN", 0));
    assert_eq!(f.status(41), "It is a draft.");
}

const STARTED: &str =
    r#"{"version":1,"state":"started","id":"session_1","url":"https://claude.ai/code/session_1"}"#;

#[test]
fn a_cloud_session_starts_the_version_before() {
    let f = Outside::new(json!({"cloud":["sky"]}));
    fs::create_dir_all(f.root().join(".spool")).unwrap();
    let kept = json!({"spent":{},"pending":{},"rehearsed":{"local":{"claude":{
        "version":"2.1.11","misread":{"sky":"parse"},
        "fits":{"sky":"2.1.10"}}}}});
    f.write(".spool/capacity.json", &kept);
    fs::write(f.root().join("sky.start"), STARTED).unwrap();
    f.pass();
    let argv = f.started()[0]["argv"].clone();
    let argv: Vec<String> = serde_json::from_value(argv).unwrap();
    assert!(
        argv.windows(2).any(|pair| pair == ["--release", "2.1.10"]),
        "{argv:?}"
    );
}

#[test]
fn a_session_gets_one_job_and_a_place_of_its_own() {
    let f = Outside::new(json!({"offer":2,"cloud":["sky"],"backlog":1,"areas":[
        area("mean", "code_.py", "check.py"), area("low", "low.py", "check_low.py"),
        area("top", "top.py", "check_top.py")]}));
    fs::write(f.root().join("sky.start"), STARTED).unwrap();
    f.write("sky.look", &json!({"version":1,"state":"working"}));
    f.pass();
    f.pass();
    let started = f.started();
    assert_eq!(started.len(), 1);
    let job = &started[0];
    let main = f.git("hub.git", &["rev-parse", "main"]);
    assert_eq!(job["commit"], main);
    let task = job["task"].as_str().unwrap();
    for part in [
        "Find one real defect",
        "Only these files may change:\n\n- `code_.py`\n- `check.py`\n",
        "Start a new branch `claude/spool-41` at commit ",
        "begins with `Closes #41`",
        "Watch this pull request until it is merged or closed",
        "Never merge it",
    ] {
        assert!(task.contains(part), "{part} is missing in {task}");
    }
    assert!(task.contains(&main));
    // Others see that it is taken, and the second job waits for the one place.
    let comments = &f.read("issues")[0]["comments"]["nodes"];
    assert_eq!(comments[0]["bodyText"], "Taking this. Spool");
    assert_eq!(
        (f.status(41).as_str(), f.status(42).as_str()),
        ("A session works on it.", "Open for others.")
    );
    assert_eq!(f.taken()["improve-main-mean-1"][0], "sky");

    // Its maker knows the pull request, so nothing else has to name the job.
    let link = "https://github.com/acme/app/pull/50";
    f.write(
        "sky.look",
        &json!({"version":1,"state":"ended","pull_request":link}),
    );
    f.hand_in(50, json!({"closingIssuesReferences":[]}), good);
    f.later(400);
    f.pass();
    let looked = f.lines("sessions").pop().unwrap();
    assert_eq!(
        (&looked["action"], &looked["id"]),
        (&json!("look"), &json!("session_1"))
    );
    f.pass();
    f.pass();
    assert_eq!(f.state(50), "MERGED");
    let next = &f.started()[1];
    assert_eq!(next["job"], "improve-main-low-2");
}

#[test]
fn a_session_that_a_command_connected_waits_for_the_program_to_name_it() {
    let f = Outside::new(json!({}));
    let codex = f.root().join("bin/codex");
    fs::write(&codex, "#!/bin/sh\ntouch \"$0.asked\"\n").unwrap();
    fs::set_permissions(&codex, fs::Permissions::from_mode(0o755)).unwrap();
    let connect = "pool --connect codex-cloud --environment asenvcfg_7 --limit 3";
    let connect: Vec<_> = connect.split(' ').collect();
    assert_eq!(f.json(&connect)["can_start"], true);
    f.pass();
    f.pass();
    let trouble = || f.json(&["improve", "status"])["issues"]["why"].take();
    assert_eq!(f.status(41), "Open for others.");
    assert_eq!(trouble(), json!(null));

    f.program(json!({"cloud":["codex-cloud"]}));
    let plan = f.json(&["improve", "run", "improve.json", "--plan"]);
    assert_eq!(plan["status"], "plan");
    assert_eq!(trouble(), json!(null));
    // Now it is asked. A folder stands in for GitHub here, and there no session finds one.
    f.pass();
    let why = trouble();
    let refused = "codex-cloud: The project is not on github.com";
    assert!(why.as_str().unwrap_or("").contains(refused), "{why}");
    assert!(!codex.with_extension("asked").exists());
}

#[test]
fn a_session_shows_beside_the_agents_here_and_gets_the_credit() {
    let f = Outside::new(json!({"cloud":["sky"]}));
    fs::write(f.root().join("sky.start"), STARTED).unwrap();
    // Its maker does not say how it goes.
    f.write("sky.look", &json!({"version":1,"state":"unknown"}));
    let shown = || {
        let run = f.json(&["activity", "--all"])["runs"][0].clone();
        (f.away(), run)
    };
    f.pass();
    let (job, run) = shown();
    assert_eq!(
        (&job["id"], &job["status"], &job["calling"]["workers"]),
        (
            &json!("improve-main-mean-1"),
            &json!("running"),
            &json!(["sky"])
        )
    );
    assert_eq!(job["away"]["session"], "https://claude.ai/code/session_1");
    assert_eq!((&run["run"], &run["job"]), (&job["id"], &Value::Null));
    let only_started = |run: &Value| {
        assert_eq!(
            (&run["status"], &run["calls"]),
            (&json!("started"), &json!([]))
        );
        assert_eq!(run["session"]["outcome"], "started");
    };
    let call = |run: &Value| {
        let call = &run["calls"][0];
        let minutes = call["elapsed_ms"].as_u64().map(|ms| ms / 60_000);
        (call["outcome"].as_str().unwrap().to_owned(), minutes)
    };
    only_started(&run);

    // Its branch tells whose it is. Whoever has a copy of the project can use
    // the same name.
    f.later(20 * 60);
    let branch = |fork: bool| {
        json!({"headRefName":"claude/spool-41","closingIssuesReferences":[],
            "isCrossRepository":fork})
    };
    let other = json!({"headRefName":"dot/spool-41","isDraft":true});
    f.hand_in(50, other, good);
    f.pass();
    assert_eq!(f.row(41)["by"], "@helper dot");
    f.hand_in(50, branch(true), good);
    f.pass();
    assert_eq!(f.row(41)["by"], "@helper");
    only_started(&shown().1);
    f.hand_in(50, branch(false), good);
    f.later(3600);
    f.pass();
    let (job, run) = shown();
    assert_eq!(
        (&job["status"], &job["calling"], &job["away"]["by"]),
        (&json!("running"), &Value::Null, &json!("sky"))
    );
    assert_eq!(job["away"]["pull"], "https://github.com/acme/app/pull/50");
    // Its call goes until it last added something.
    assert_eq!(call(&run), ("replied".into(), Some(80)));

    f.pass();
    let done = f.pass();
    assert_eq!(done["landings"][0]["by"], "sky");
    let (job, run) = shown();
    assert_eq!(
        (&job["status"], &job["away"]["status"]),
        (&json!("verified"), &json!("#50 was merged for it."))
    );
    assert_eq!(run["marks"][0]["kind"], "passed");
    f.later(2 * DAY);
    assert_eq!(shown(), (Value::Null, Value::Null));
}

#[test]
fn a_session_gets_the_credit_under_another_branch_name_too() {
    let more = |branch: &str, fork: bool| json!({"headRefName":branch,"author":{"login":"keeper"},"isCrossRepository":fork});
    let f = Outside::new(json!({"cloud":["sky"]}));
    fs::write(f.root().join("sky.start"), STARTED).unwrap();
    // Its maker does not say what it opened.
    f.write("sky.look", &json!({"version":1,"state":"unknown"}));
    f.pass();
    f.later(1200);
    // Another agent of the same account, and a copy of the project.
    let mut others = vec![more("codex/fix-mean", false), more("claude/fix-mean", true)];
    others.push(more("fix-mean", false));
    for (number, other) in (60..).zip(others) {
        f.hand_in(number, other, good);
        f.pass();
        assert_eq!(f.row(41)["by"], "@keeper Spool", "{number}");
        let mut pulls = f.read("pulls");
        pulls[number.to_string()]["state"] = json!("CLOSED");
        f.write("pulls", &pulls);
    }
    f.hand_in(50, more("claude/fix-mean-1-x9f2", false), good);
    f.pass();
    assert_eq!(f.row(41)["by"], "sky");
    // A second one is not its own while the first is open.
    f.hand_in(51, more("claude/fix-mean-2", false), good);
    f.pass();
    let done = f.pass();
    assert_eq!(done["landings"][0]["by"], "sky");
    let own = f.read(".spool/improve/main/progress.json");
    let own = &own["tracker"]["offers"]["jobs"]["41"]["pulls"]["51"];
    assert_eq!(own["by"], "@keeper Spool");
    let job = f.away();
    assert_eq!(
        (&job["status"], &job["away"]["status"]),
        (&json!("verified"), &json!("#50 was merged for it."))
    );
}

#[test]
fn a_session_is_at_work_only_once_something_shows_it() {
    let f = Outside::new(json!({"cloud":["sky"]}));
    fs::write(f.root().join("sky.start"), STARTED).unwrap();
    f.pass();
    let shown = |state: &str| {
        f.write("sky.look", &json!({"version":1,"state":state}));
        f.later(400);
        f.pass();
        f.json(&["activity", "--all"])["runs"][0].clone()
    };
    // Its maker accepted the start, and cannot say more.
    let run = shown("unknown");
    assert_eq!(
        (&run["status"], &run["calls"]),
        (&json!("started"), &json!([]))
    );
    let mut session = json!({"provider":"claude","worker":"sky","start":run["session"]["start"],
        "end":null,"outcome":"started"});
    assert!(session["start"].is_u64());
    assert_eq!(run["session"], session);

    let run = shown("working");
    assert_eq!(
        (&run["status"], &run["calls"][0]["outcome"]),
        (&json!("running"), &json!("working"))
    );
    assert_eq!(run["session"]["outcome"], "working");
    // That stays known when nobody can tell how it goes now.
    assert_eq!(shown("unknown")["calls"][0]["outcome"], "working");

    let run = shown("ended");
    let call = &run["calls"][0];
    assert_eq!(
        (&call["outcome"], call["end"].is_u64()),
        (&json!("stopped"), true)
    );
    (session["start"], session["end"]) = (call["start"].clone(), call["end"].clone());
    session["outcome"] = json!("stopped");
    assert_eq!(run["session"], session);
}

fn shared_plan(limit: u64) -> Outside {
    let f = Outside::new(json!({"cloud":["sky","sea"]}));
    let mut pool = f.read("pool.json");
    pool["windows"] = json!({"shared":{"kind":"rolling","seconds":86400,"limit":limit}});
    for group in ["sky", "sea"] {
        pool["groups"][group]["windows"] = json!(["shared"]);
    }
    f.write("pool.json", &pool);
    f
}

#[test]
fn an_uncertain_start_keeps_its_shared_charge_even_when_another_worker_fits() {
    for answer in [
        json!({"version":1,"state":"unclear"}),
        json!({"version":1,"state":"refused","id":"session_1"}),
        json!({"version":2,"state":"refused"}),
        Value::Null,
    ] {
        let f = shared_plan(6);
        f.write("sky.start", &answer);
        f.pass();
        f.later(400);
        f.write("sky.look", &json!({"version":1,"state":"refused"}));
        let done = f.pass();
        assert_eq!(
            f.started().len(),
            1,
            "answer={answer:?}, starts={:?}, done={done}, ledger={}",
            f.started(),
            f.read(".spool/capacity.json")
        );
        assert_eq!(done["granted_units"], 3);
        assert_eq!(f.taken()["improve-main-mean-1"][0], "sky");
        let ledger = f.read(".spool/capacity.json");
        assert_eq!(ledger["spent"]["sky"], 3);
        assert_eq!(ledger["usage"]["shared"]["used"], 3);
    }
}

#[test]
fn a_start_that_was_refused_costs_nothing_and_somebody_else_gets_the_job() {
    let f = shared_plan(3);
    let why = "A setting for claude is missing.";
    f.write(
        "sky.start",
        &json!({"version":1,"state":"refused","why":why}),
    );
    fs::write(f.root().join("sea.start"), STARTED).unwrap();
    let done = f.pass();
    assert_eq!(f.status(41), "Open for others.");
    assert_eq!(done["issues"]["why"], format!("sky: {why}"));
    assert_eq!(
        (&done["granted_units"], f.taken()),
        (&json!(0), Value::Null)
    );
    let ledger = f.read(".spool/capacity.json");
    assert_eq!(ledger["spent"]["sky"], 0);
    assert!(ledger["usage"]["shared"].is_null(), "ledger={ledger}");
    assert_eq!(f.started().len(), 1);
    let done = f.pass();
    let who: Vec<_> = f.started().iter().map(|s| s["worker"].clone()).collect();
    assert_eq!(who, ["sky", "sea"]);
    assert_eq!(done["granted_units"], 3);
    assert_eq!(f.read(".spool/capacity.json")["usage"]["shared"]["used"], 3);
}

#[test]
fn a_start_without_an_answer_is_never_repeated_and_given_up_after_a_while() {
    let f = Outside::new(json!({"cloud":["sky"]}));
    f.pass();
    f.later(2 * 3600);
    f.pass();
    assert_eq!(f.started().len(), 1);
    assert_eq!(f.status(41), "It was asked to start a session.");
    assert_eq!(f.taken()["improve-main-mean-1"][0], "sky");
    let job = f.away();
    assert_eq!(job["status"], "uncertain");
    assert_eq!(job["reason"], "unconfirmed_dispatch");
    assert!(job["calling"].is_null());
    let no_call = || {
        let activity = f.json(&["activity", "--all", "--minutes", "1440"]);
        let mut runs = activity["runs"].as_array().unwrap().iter();
        let run = runs.find(|r| r["run"] == job["run"]).unwrap();
        assert_eq!(
            (&run["calls"], &run["session"]["outcome"]),
            (&json!([]), &json!("unknown"))
        );
        assert!(run["status"] != "running" && run["session"]["end"].is_null());
    };
    no_call();
    f.later(4 * 3600);
    f.pass();
    f.pass();
    assert_eq!((f.started().len(), f.taken()), (1, Value::Null));
    assert_eq!(f.away()["status"], "failed");
    no_call();
    let why = "Spool could not confirm whether the session started.";
    assert_eq!(f.read("closed")[0]["comment"], why);
}

#[test]
fn a_session_stops_with_its_job_and_a_paused_loop_starts_none() {
    let f = Outside::new(json!({"cloud":["sky"]}));
    fs::write(f.root().join("sky.start"), STARTED).unwrap();
    f.write("sky.stop", &json!({"version":1,"state":"stopped"}));
    f.json(&["improve", "pause"]);
    f.pass();
    assert_eq!((f.read("issues"), f.started().len()), (json!([]), 0));
    f.json(&["improve", "continue"]);
    f.pass();
    assert_eq!(f.started().len(), 1);
    // Somebody closes the job, and that is heard in a pause too.
    f.json(&["improve", "pause"]);
    f.write("issues", &json!([]));
    f.later(120);
    f.pass();
    let last = f.lines("sessions").pop().unwrap();
    assert_eq!(
        (&last["action"], &last["id"]),
        (&json!("stop"), &json!("session_1"))
    );
    assert_eq!(f.taken(), Value::Null);
    assert_eq!(f.away()["status"], "cancelled");
}

#[test]
fn a_job_that_somebody_took_gets_no_session_for_a_day() {
    let f = Outside::new(json!({}));
    f.pass();
    f.take();
    fs::write(f.root().join("sky.start"), STARTED).unwrap();
    f.program(json!({"cloud":["sky"]}));
    f.pass();
    assert_eq!(
        (f.started().len(), f.status(41).as_str()),
        (0, "It is taken.")
    );
    f.later(DAY);
    f.pass();
    assert_eq!(f.started().len(), 1);
}

#[test]
fn a_persistent_teammates_issue_waits_until_spool_hands_it_back() {
    let f = Outside::new(json!({}));
    f.pass();
    let mut pool = f.read("pool.json");
    pool["teammates"] = json!({"dot":{"kind":"chatgpt-dot","project":"ACME/App",
        "messages":"+15550100000"}});
    f.write("pool.json", &pool);
    let script = f.root().join("bin/osascript");
    fs::write(&script, "#!/bin/sh\ncat >/dev/null\necho sent\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    f.json(&["teammates", "--hand", "dot", "--issue", "41", "--send"]);

    let path = ".spool/talks.json";
    let mut talk = f.read(path);
    earlier(&mut talk, 2 * DAY);
    f.write(path, &talk);
    fs::write(f.root().join("sky.start"), STARTED).unwrap();
    f.program(json!({"cloud":["sky"]}));
    f.pass();
    let row = f.row(41);
    assert_eq!(
        (&row["status"], &row["by"]),
        (&json!("It is taken."), &json!("dot"))
    );
    assert!(f.started().is_empty());
    assert_eq!(f.called("issue", "comment"), 0);

    let at = talk["dot"][0]["at"].clone();
    talk["dot"].as_array_mut().unwrap().push(json!({
        "at":at,"by":"spool","text":"Others may take the issue now.",
        "issue":41,"step":"back"
    }));
    f.write(path, &talk);
    f.pass();
    assert_eq!(f.started().len(), 1);
}

#[test]
fn only_active_handoffs_in_the_issues_project_keep_it_out_of_line() {
    let f = Outside::new(json!({"offer":0}));
    let mut pool = f.read("pool.json");
    pool["teammates"] = json!({"dot":{"kind":"chatgpt-dot","project":"acme/app"}});
    f.write("pool.json", &pool);
    let issue = json!({"number":12,"title":"An empty list fails","bodyText":"","lastEditedAt":null,
        "authorAssociation":"OWNER","author":{"login":"keeper"},"comments":{"nodes":[]},
        "labels":{"nodes":[{"name":"agent ready"},{"name":"mean"}]},
        "timelineItems":{"nodes":[{"createdAt":"2026-01-01T12:00:00Z",
            "label":{"name":"agent ready"},"actor":{"login":"keeper"}}]}});
    f.pass();
    f.write("issues", &json!([issue]));
    let path = ".spool/talks.json";
    let mut hand = json!({"at":1,"by":"spool","text":"https://github.com/acme/app/issues/12",
        "issue":12,"step":"hand","sent":null});
    f.write(path, &json!({"dot":[hand]}));
    f.pass();
    assert_eq!(f.row(12)["by"], "dot");
    assert_eq!(f.status(12), "It is taken.");

    hand["text"] = json!("https://github.com/acme/other/issues/12");
    f.write(path, &json!({"dot":[hand]}));
    f.pass();
    assert_ne!(f.status(12), "It is taken.");
    hand["text"] = json!("https://github.com/acme/app/issues/12");
    hand["sent"] = json!(false);
    f.write(path, &json!({"dot":[hand]}));
    f.pass();
    assert_ne!(f.status(12), "It is taken.");

    fs::write(f.root().join(path), "{").unwrap();
    let out = f.run(&["improve", "run", "improve.json"]);
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("cannot read persistent teammate handoffs")
    );
}

#[test]
fn agents_that_share_an_account_are_told_apart() {
    let f = Outside::new(json!({}));
    f.pass();
    f.take();
    f.pass();
    assert_eq!(f.row(41)["by"], "@keeper codex");
    // Who takes back their word leaves the job to others.
    let mut issues = f.read("issues");
    issues[0]["comments"]["nodes"] = json!([]);
    f.write("issues", &issues);
    f.pass();
    let row = f.row(41);
    assert_eq!(
        (&row["status"], &row["by"]),
        (&json!("Open for others."), &Value::Null)
    );
    f.take();
    // What comes from another account is not theirs.
    f.hand_in(50, json!({"isDraft":true}), good);
    f.pass();
    assert_eq!(f.row(41)["by"], "@helper");
    f.hand_in(50, json!({"author":{"login":"keeper"}}), good);
    f.pass();
    assert_eq!(f.row(41)["by"], "@keeper codex");
    f.pass();
    let done = f.pass();
    assert_eq!(done["landings"][0]["by"], "@keeper codex");
    assert_eq!(done["workers"][0]["id"], "@keeper codex");
}

#[test]
fn a_branch_takes_a_job_for_whoever_cannot_comment() {
    let f = Outside::new(json!({}));
    f.pass();
    f.git("hub.git", &["branch", "codex/spool-41", "main"]);
    f.git("hub.git", &["branch", "grok/spool-4", "main"]);
    fs::write(f.root().join("sky.start"), STARTED).unwrap();
    f.program(json!({"cloud":["sky"]}));
    f.pass();
    let row = f.row(41);
    assert_eq!(
        (&row["status"], &row["by"], f.started().len()),
        (&json!("It is taken."), &json!("codex/spool-41"), 0)
    );
    // Whoever goes on with it keeps it.
    f.program(json!({}));
    f.later(DAY);
    assert_eq!(f.status(41), "Open for others.");
    f.git("app", &["commit", "-q", "--allow-empty", "-m", "More"]);
    f.git("app", &["push", "-q", "origin", "HEAD:codex/spool-41"]);
    f.pass();
    assert_eq!(f.status(41), "It is taken.");
    // The pull request needs no other word either, and says whose account it is.
    let more = json!({"headRefName":"codex/spool-41","closingIssuesReferences":[],
        "author":{"login":"keeper"}});
    f.hand_in(50, more, good);
    f.pass();
    assert_eq!(f.row(41)["by"], "@keeper codex");
    f.pass();
    assert_eq!(f.pass()["landings"][0]["by"], "@keeper codex");
}

#[test]
fn whoever_takes_an_issue_says_so_and_the_loop_does_too() {
    let two = [
        area("mean", "code_.py", "check.py"),
        area("low", "low.py", "check_low.py"),
    ];
    let f = Outside::new(json!({"areas":two}));
    let issue = |number: u64, area: &str, comments: Value| {
        json!({"number":number,"title":"An empty list fails","bodyText":"","lastEditedAt":null,
            "authorAssociation":"NONE","author":{"login":"stranger"},"comments":{"nodes":comments},
            "labels":{"nodes":[{"name":"agent ready"},{"name":area}]},
            "timelineItems":{"nodes":[{"createdAt":"2026-01-01T12:00:00Z",
                "label":{"name":"agent ready"},"actor":{"login":"keeper"}}]}})
    };
    let theirs = json!([{"createdAt":"2026-01-02T12:00:00Z","bodyText":"Taking this. grok",
        "authorAssociation":"COLLABORATOR","author":{"login":"helper"}}]);
    let issues = json!([issue(12, "mean", theirs), issue(13, "low", json!([]))]);
    f.write("issues", &issues);
    let words = |number: u64| {
        let all = f.read("issues");
        let one = all
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["number"] == number);
        one.unwrap()["comments"]["nodes"].as_array().unwrap().len()
    };
    f.pass();
    f.pass();
    f.pass();
    assert_eq!((f.status(12).as_str(), words(12)), ("It is taken.", 1));
    assert_eq!(f.row(12)["by"], "@helper grok");
    assert_eq!(
        (f.status(13).as_str(), words(13)),
        ("It is being worked on.", 1)
    );
    // They did not finish it, and another word does not keep it.
    f.later(DAY);
    f.pass();
    f.pass();
    assert_eq!(
        (f.status(12).as_str(), words(12)),
        ("It is being worked on.", 2)
    );
    assert_eq!(f.row(12)["by"], Value::Null);
    assert_eq!(f.called("issue", "comment"), 2);
    // Its own word does not hold it up once the text is another one.
    let mut all = f.read("issues");
    let mut each = all.as_array_mut().unwrap().iter_mut();
    each.find(|i| i["number"] == 13).unwrap()["bodyText"] = json!("More about it.");
    f.write("issues", &all);
    f.pass();
    assert_eq!(f.status(13), "In line for low.");

    // Without jobs for others nothing is written to an issue.
    let f = Outside::new(json!({"offer":0}));
    f.write("issues", &json!([issue(12, "mean", json!([]))]));
    f.pass();
    f.pass();
    assert_eq!(f.status(12), "It is being worked on.");
    assert_eq!(f.called("issue", "comment"), 0);
}

#[test]
fn two_loops_that_find_one_issue_free_do_it_once() {
    let issue = json!({"number":12,"title":"An empty list fails","bodyText":"","lastEditedAt":null,
        "authorAssociation":"NONE","author":{"login":"stranger"},"comments":{"nodes":[]},
        "labels":{"nodes":[{"name":"agent ready"},{"name":"mean"}]},
        "timelineItems":{"nodes":[{"createdAt":"2026-01-01T12:00:00Z",
            "label":{"name":"agent ready"},"actor":{"login":"keeper"}}]}});
    let word = |login: &str, rights: &str| {
        json!({"bodyText":"Taking this. Spool",
        "authorAssociation":rights,"author":{"login":login}})
    };
    let (ben, own) = (word("ben", "MEMBER"), word("keeper", "OWNER"));
    let who = |f: &Outside| {
        let all = f.read("issues")[0]["comments"]["nodes"].take();
        let login = |word: &Value| word["author"]["login"].as_str().unwrap().to_owned();
        Vec::from_iter(all.as_array().unwrap().iter().map(login))
    };
    let begun = |f: &Outside| {
        let done = f.pass();
        let open = done["open"].as_array().cloned().unwrap_or_default();
        open.iter().filter(|change| change["issue"] == 12).count()
    };
    for (among, by, left) in [
        // Whoever was first has it, and only that word stays. Both can have one account.
        (json!({"before":[ben]}), "@ben Spool", vec!["ben"]),
        (json!({"before":[own]}), "@keeper Spool", vec!["keeper"]),
        (
            json!({"issue":{"assignees":{"nodes":[{"login":"ben"}]}}}),
            "@ben",
            vec![],
        ),
        (json!({"after":[ben]}), "", vec!["keeper", "ben"]),
    ] {
        let f = Outside::new(json!({}));
        f.write("issues", &json!([issue]));
        f.write("among", &among);
        assert_eq!(begun(&f), usize::from(by.is_empty()), "{among}");
        assert_eq!(who(&f), left, "{among}");
        f.pass();
        let (status, name) = match by {
            "" => ("It is being worked on.", Value::Null),
            by => ("It is taken.", json!(by)),
        };
        assert_eq!((f.status(12).as_str(), &f.row(12)["by"]), (status, &name));
        // It is said once, and nobody is asked again and again.
        assert_eq!(f.called("issue", "comment"), 1, "{among}");
    }

    // Ben had it for a day and did not finish it. He can take it once more, and a stranger
    // cannot, or anybody could keep it for good.
    let mut old = issue;
    old["comments"]["nodes"] = json!([ben]);
    old["comments"]["nodes"][0]["createdAt"] = json!("2026-01-02T12:00:00Z");
    for (again, open) in [(ben, 0), (word("stranger", "NONE"), 1)] {
        let f = Outside::new(json!({}));
        f.write("issues", &json!([old]));
        f.json(&["improve", "pause"]);
        assert_eq!(begun(&f), 0);
        assert_eq!(f.status(12), "It is taken.");
        f.later(DAY);
        f.json(&["improve", "continue"]);
        f.write("among", &json!({"before":[again]}));
        assert_eq!(begun(&f), open, "{again}");
        assert_eq!(who(&f).len(), 2 + open, "{again}");
    }
}

#[test]
fn a_program_says_what_offering_needs() {
    let f = Outside::new(json!({}));
    for (more, needs) in [
        (json!({"ship":null}), "needs `issues` for the label"),
        (json!({"issues":null}), "needs `issues` for the label"),
        (json!({"cloud":["ann"]}), "`cloud` names ann"),
        (json!({"cloud":["nobody"]}), "`cloud` names nobody"),
        (json!({"offer":0,"cloud":["sky"]}), "`cloud` names sky"),
    ] {
        f.program(more);
        let out = f.run(&["improve", "run", "improve.json"]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && err.contains(needs), "{err}");
    }
}

/// Three parts of the project, and one job for others when nothing else is said.
fn three(more: Value) -> Outside {
    let mut program = json!({"cloud":["sky"],"areas":[
        area("mean", "code_.py", "check.py"), area("low", "low.py", "check_low.py"),
        area("top", "top.py", "check_top.py")]});
    for (key, value) in more.as_object().unwrap() {
        program[key] = value.clone();
    }
    let f = Outside::new(program);
    fs::write(f.root().join("sky.start"), STARTED).unwrap();
    f.write("sky.look", &json!({"version":1,"state":"working"}));
    f.group("sky", json!({"slots":2}));
    f
}

impl Outside {
    fn group(&self, id: &str, more: Value) {
        let mut pool = self.read("pool.json");
        for (key, value) in more.as_object().unwrap() {
            pool["groups"][id][key] = value.clone();
        }
        self.write("pool.json", &pool);
    }
    /// As if other work waited for all the cores of this computer.
    fn full(&self) -> fs::File {
        fs::write(self.root().join("busy"), "").unwrap();
        let door = self.root().join("cache/spool/cores/door");
        fs::create_dir_all(door.parent().unwrap()).unwrap();
        let door = fs::File::create(door).unwrap();
        door.lock().unwrap();
        door
    }
    /// How many jobs went out, how many sessions began, and how many jobs are done here.
    fn shares(&self) -> [usize; 3] {
        let done = self.json(&["improve", "status", "--all"]);
        let issues = self.read("issues").as_array().unwrap().len();
        let own = done["open"].as_array().map_or(0, Vec::len);
        [issues, self.started().len(), own]
    }
}

#[test]
fn a_computer_without_room_gives_a_job_to_each_place_elsewhere() {
    let f = three(json!({}));
    let door = f.full();
    // The first session has to run before fewer jobs begin here.
    for _ in 0..4 {
        f.pass();
        f.later(61);
    }
    let [out, sessions, _] = f.shares();
    assert_eq!(
        (out, sessions),
        (2, 2),
        "one more than `offer`, and no third"
    );

    // Once there is room, nothing else goes out. The two that did are left alone.
    drop(door);
    for _ in 0..3 {
        f.pass();
        f.later(61);
    }
    assert_eq!(f.shares()[..2], [2, 2]);
}

#[test]
fn with_a_session_elsewhere_a_computer_without_room_begins_less() {
    let f = three(json!({"backlog":1}));
    f.group("sky", json!({"slots":1}));
    f.pass();
    f.pass();
    // One is out and one is written here. By itself the loop would begin the third one.
    assert_eq!(f.shares(), [1, 1, 1]);
    let mut program = f.read("improve.json");
    program.as_object_mut().unwrap().remove("backlog");
    f.write("improve.json", &program);
    let door = f.full();
    f.pass();
    assert_eq!(f.shares(), [1, 1, 1]);
    drop(door);
    // Whoever says how many hears no other number.
    program["backlog"] = json!(2);
    f.write("improve.json", &program);
    let _door = f.full();
    f.pass();
    assert_eq!(f.shares(), [1, 1, 2]);
}

#[test]
fn a_plan_without_anything_left_gets_no_job_more() {
    for more in [json!({"slots":1}), json!({"limit":3})] {
        let f = three(json!({}));
        f.group("sky", more.clone());
        let _door = f.full();
        for _ in 0..4 {
            f.pass();
            f.later(61);
        }
        assert_eq!(f.shares()[..2], [1, 1], "{more}");
    }
}

#[test]
fn whoever_is_paid_for_each_use_starts_only_within_a_limit() {
    for (billing, limit, sessions) in [
        ("api", None, 0),
        ("credit", None, 0),
        ("api", Some(90), 1),
        ("credit", Some(90), 1),
    ] {
        let f = three(json!({}));
        let mut pool = f.read("pool.json");
        let group = pool["groups"]["sky"].as_object_mut().unwrap();
        group.insert("billing".into(), json!(billing));
        group.insert("slots".into(), json!(1));
        match limit {
            Some(limit) => group.insert("limit".into(), json!(limit)),
            None => group.remove("limit"),
        };
        f.write("pool.json", &pool);
        fs::write(f.root().join("paid"), billing).unwrap();
        f.pass();
        f.pass();
        assert_eq!(f.shares()[1], sessions, "{billing} {limit:?}");
        if limit.is_none() {
            let why = f.json(&["improve", "status"])["issues"].to_string();
            assert!(why.contains("needs a `limit`"), "{why}");
        }
    }
}

fn owner_command(home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_spool"));
    cmd.env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home)
        .current_dir(home);
    cmd
}

fn send_report(home: &Path, provider: &str, body: &Value, worker: bool) -> std::process::Output {
    use std::{io::Write, process::Stdio};
    let mut cmd = owner_command(home);
    if worker {
        cmd.env("SPOOL_WORKER", "1");
    }
    let mut child = cmd
        .args(["outside", "--report-cloud", provider, "--json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Rejected commands may close stdin before the fixture writes; no real input is needed.
    if let Err(error) = child
        .stdin
        .take()
        .unwrap()
        .write_all(body.to_string().as_bytes())
    {
        assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
    }
    child.wait_with_output().unwrap()
}

#[test]
fn owner_cloud_report_is_display_only_and_respects_outside_off() {
    use std::time::{SystemTime, UNIX_EPOCH};
    let root = tempfile::tempdir().unwrap();
    let command = || owner_command(root.path());
    let read = |args: &[&str]| {
        let output = command().args(args).output().unwrap();
        assert!(output.status.success(), "{:?}", output.stderr);
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let observed_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let body = json!({"observed_at":observed_at,"sessions":[{"id":"b".repeat(64),"working":true}]});
    let report = |worker| send_report(root.path(), "devin", &body, worker);
    let before = read(&["outside", "--json"]);
    assert_eq!(before["reported_cloud"], json!([]));
    assert!(report(false).status.success());
    let after = read(&["outside", "--json"]);
    assert_eq!(after["sessions"], before["sessions"]);
    assert_eq!(after["reported_cloud"].as_array().unwrap().len(), 1);
    assert_eq!(after["reported_cloud"][0]["source"], "owner_local");
    let brief = command()
        .args([
            "outside",
            "--brief",
            &format!("devin:{}", "b".repeat(64)),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(!brief.status.success());
    // Run the worker control with a valid fresh input; no receipt change.
    assert!(!report(true).status.success());
    let receipt = root.path().join(".config/spool/outside-cloud/devin.json");
    let bytes = fs::read(&receipt).unwrap();
    let off = read(&["outside", "--off", "--json"]);
    assert_eq!(off["reported_cloud"], json!([]));
    assert_eq!(off["sessions"], json!([]));
    assert!(!report(false).status.success());
    assert_eq!(fs::read(&receipt).unwrap(), bytes);
    // Legacy local scanning may still be enabled on a malformed switch, but
    // external owner reports must be fail-closed independently.
    fs::write(root.path().join(".config/spool/outside.json"), "{").unwrap();
    let malformed = read(&["outside", "--json"]);
    assert_eq!(malformed["reported_cloud"], json!([]));
    assert!(!report(false).status.success());
    assert_eq!(fs::read(&receipt).unwrap(), bytes);
    let on = read(&["outside", "--on", "--json"]);
    assert_eq!(on["on"], true);
    assert_eq!(on["reported_cloud"], json!([]));
    assert!(!report(false).status.success());
    assert_eq!(fs::read(receipt).unwrap(), bytes);
}

#[test]
fn cloud_observers_replace_only_their_own_snapshot() {
    use std::time::{SystemTime, UNIX_EPOCH};
    let root = tempfile::tempdir().unwrap();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let session = |id: &str| json!({"id":id.repeat(64),"working":true});
    let snapshot = |observer: &str, sessions: Value| json!({"observed_at":now-1,"observer":observer.repeat(64),"sessions":sessions});
    let report = |body| {
        let out = send_report(root.path(), "codex", &body, false);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    let read = || {
        let out = owner_command(root.path())
            .args(["outside", "--json"])
            .output()
            .unwrap();
        assert!(out.status.success());
        let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(doc["sessions"], json!([]));
        doc["reported_cloud"].clone()
    };
    report(json!({"observed_at":now-2,"sessions":[session("a")]}));
    let mut marked = session("b");
    marked["requested_model"] = json!("gpt-6.3-astra");
    marked["observed_mode"] = json!("persistent");
    report(snapshot("1", json!([marked])));
    report(snapshot("2", json!([session("c")])));
    let all = read();
    assert_eq!(all.as_array().unwrap().len(), 3);
    let row = all
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == format!("codex:{}", "b".repeat(64)))
        .unwrap();
    assert_eq!(row["source"], "owner_local");
    assert_eq!(row["observers"], json!(["1".repeat(64)]));
    assert_eq!(row["requested_model"], "gpt-6.3-astra");
    assert_eq!(row["observed_mode"], "persistent");
    assert!(row.get("observed_model").is_none() && row.get("requested_mode").is_none());
    let clear = snapshot("1", json!([]));
    assert!(
        !send_report(root.path(), "codex", &clear, true)
            .status
            .success()
    );
    assert_eq!(read(), all);
    report(clear);
    report(json!({"observed_at":now,"sessions":[]}));
    let remaining = read();
    assert_eq!(remaining.as_array().unwrap().len(), 1);
    assert_eq!(remaining[0]["id"], format!("codex:{}", "c".repeat(64)));
}
