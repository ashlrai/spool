use serde_json::{Value, json};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

const PYTHON: &str = if cfg!(windows) { "python" } else { "python3" };
const WORKER: &str = r#"
import json, sys, time
from pathlib import Path
root, name = Path(__file__).parent, sys.argv[1]
if "--probe" in sys.argv:
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
    sys.exit(0)
request = json.load(sys.stdin)
print(json.dumps(dict(n=1, kind="testing", at=0, end=65000, target="cargo test")), file=sys.stderr)
kind = next((k for k in ("verdict", "area", "faults", "answer") if k + ".json" in request["files"]), "change")
if "repair.diff" in request["files"]:
    kind = "delivery-repair"
# In one piece, because another agent can write its own line at this moment.
with (root / "asked").open("ab", buffering=0) as log:
    log.write((json.dumps(dict(request, by=name, kind=kind)) + "\n").encode())
if kind == "verdict" and (root / "reject-verdict").exists():
    (root / "reject-verdict").unlink()
    print(json.dumps(dict(version=1, status="proposal_rejected")))
    sys.exit(66)
# A part of an issue can have an answer of its own.
part = kind == "change" and "split into" in request["goal"] and (root / "part").exists()
answer = json.loads((root / ("part" if part else kind)).read_text())
if kind == "change" and (root / "then").exists():
    (root / "then").rename(root / "change")
away = root / "away"
if kind in ("faults", "verdict", "area") and away.exists():
    gone = set(away.read_text().split())
    if name in gone or len(gone) < 3:
        away.write_text(" ".join(gone | {name}))
        print(json.dumps(dict(version=1, status="worker_stopped", stage="transport")))
        sys.exit(68)
time.sleep(answer.get("seconds", 0))
if kind == "faults":
    diffs = {n: text for n, text in request["files"].items() if n.endswith(".diff")}
    found = lambda text: [n for n in diffs if text and text in diffs[n]]
    read = {n: max(diffs[n].splitlines(), key=len) for n in diffs if n not in found(answer["skips"])}
    faults = [dict(change=n, input=input, wrong=wrong) for text, input, wrong in answer["faults"] for n in found(text)]
    said = json.dumps(dict(read=read, faults=faults))
    answer = dict(brief="Read.", edits={"faults.json": said})
if kind == "answer":
    body = dict(answer=answer.get("answer", "Heard."), action="none")
    if (root / "steps").exists():
        body["do"] = json.loads((root / "steps").read_text())
    answer = dict(brief="Heard.", edits={"answer.json": json.dumps(body)})
edits = {name: text for name, text in answer["edits"].items() if name in request["files"]}
print(json.dumps(dict(brief=answer["brief"], edits=edits)))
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
        f.reads("", json!([]));
        f.hears("Heard.");
        f
    }
    fn root(&self) -> &Path {
        self.0.path()
    }
    /// With `more` in place of what most tests need. They have each change judged
    /// before it lands.
    fn program(&self, more: Value) {
        let mut program = json!({"version":1,"repo":"app","aim":"Small, exact sums.",
            "areas":[{"id":"mean","files":["code_.py"],"tests":["check.py"],"test":[PYTHON,"-B","check.py"]}],
            "budget":90,"timeout_ms":30000,"judge":"before"});
        for (key, value) in more.as_object().unwrap() {
            program[key] = value.clone();
        }
        fs::write(self.root().join("improve.json"), program.to_string()).unwrap();
    }
    /// The same program without a word on when to judge.
    fn lands_first(&self) {
        let file = self.root().join("improve.json");
        let mut program: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        program.as_object_mut().unwrap().remove("judge");
        fs::write(file, program.to_string()).unwrap();
    }
    fn change(&self, code: &str, brief: &str) {
        self.changes(code, "assert mean([]) == 0\n", brief);
    }
    /// A change that does not prove itself, with this brief.
    fn fails(&self, brief: &str) {
        let edits = json!({"code_.py": CODE, "check.py": TEST});
        let answer = json!({"brief": brief, "edits": edits});
        fs::write(self.root().join("change"), answer.to_string()).unwrap();
    }
    fn hears(&self, answer: &str) {
        let said = json!({"answer": answer, "brief": "Heard."});
        fs::write(self.root().join("answer"), said.to_string()).unwrap();
    }
    fn changes(&self, code: &str, test: &str, brief: &str) {
        let edits = json!({"code_.py":code,"check.py":format!("{TEST}{test}")});
        let answer = json!({"brief":brief,"edits":edits});
        fs::write(self.root().join("change"), answer.to_string()).unwrap();
    }
    /// A judge of what landed says nothing about a change with the text `skips`.
    /// Each fault is a text of the change it is in, the input and what is wrong.
    fn reads(&self, skips: &str, faults: Value) {
        let answer = json!({"skips":skips,"faults":faults});
        fs::write(self.root().join("faults"), answer.to_string()).unwrap();
    }
    /// As if the record of the loop said this.
    fn remember(&self, edit: impl FnOnce(&mut Value)) {
        let file = self.root().join(".spool/improve/main/progress.json");
        let mut old: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        edit(&mut old);
        fs::write(&file, old.to_string()).unwrap();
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
    fn spool(&self, args: &[&str]) -> Command {
        let tools = self.root().join("bin");
        let path = std::env::var("PATH").unwrap_or_default();
        let mut command = Command::new(env!("CARGO_BIN_EXE_spool"));
        command
            .current_dir(self.root())
            .env("PATH", format!("{}:{path}", tools.display()))
            .env("XDG_CONFIG_HOME", self.root().join("config"))
            .env("XDG_CACHE_HOME", self.root().join("cache"))
            .args(args);
        command
    }
    fn run(&self, args: &[&str]) -> std::process::Output {
        self.spool(args).output().unwrap()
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
    /// One pass. Its report is short, so what it leaves out comes from `--all`.
    fn pass(&self) -> Value {
        let mut done = self.json(&["improve", "run", "improve.json"]);
        let mut all = self.json(&["improve", "status", "--all"]);
        for key in [
            "open", "recent", "landings", "refusals", "areas", "delivery",
        ] {
            done[key] = all[key].take();
        }
        done
    }
    fn spawn(&self, args: &[&str]) -> std::process::Child {
        self.spool(args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap()
    }
    fn turns(&self, n: usize) {
        for _ in 0..n {
            self.pass();
            self.json(&["queue", "work", "--live"]);
        }
    }
    /// One change from its request to its end.
    fn round(&self) -> Value {
        self.turns(2);
        self.pass()
    }
    /// How often a check wrote to this file since the last look.
    fn counted(&self, name: &str) -> usize {
        let path = self.root().join(name);
        let seen = fs::read_to_string(&path).unwrap_or_default().len();
        fs::write(path, "").unwrap();
        seen
    }
    fn asked(&self, judging: bool) -> Vec<Value> {
        self.requests(if judging { "verdict" } else { "change" })
    }
    fn requests(&self, kind: &str) -> Vec<Value> {
        fs::read_to_string(self.root().join("asked"))
            .unwrap_or_default()
            .split_inclusive('\n')
            // An agent can be at the last one just now.
            .filter(|line| line.ends_with('\n'))
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .filter(|r| r["kind"] == kind)
            .collect()
    }
}

const LISTED: &str =
    "def mean(rows):\n    rows = list(rows)\n    return sum(rows) / len(rows) if rows else 0\n";

/// A project of four parts. Its check counts how often it passed, in a file
/// outside, and another one how often it ran. `ROOT` stands for the folder of
/// those files.
fn four_parts(whole: &str) -> Factory {
    let f = Factory::new();
    let (mut areas, mut edits) = (vec![], json!({}));
    for name in ["a", "b", "c", "d"] {
        let (code, check) = (format!("{name}.py"), format!("check_{name}.py"));
        let test = format!("from {name} import value\nassert value() in (0, 1)\n");
        let app = f.root().join("app");
        fs::write(app.join(&code), "def value():\n    return 0\n").unwrap();
        fs::write(app.join(&check), &test).unwrap();
        areas.push(json!({"id":name,"files":[code],"tests":[check],"test":[PYTHON,"-B",check]}));
        edits[&code] = json!("def value():\n    return 1\n");
        edits[&check] = json!(format!("{test}assert value() == 1, 'case_of_{name}'\n"));
    }
    let count = |name| format!("\nopen({:?}, 'a').write('x')\n", f.root().join(name));
    let app = f.root().join("app");
    let whole = whole.replace("ROOT", f.root().to_str().unwrap());
    fs::write(app.join("whole.py"), whole + &count("passed")).unwrap();
    fs::write(app.join("other.py"), count("others")).unwrap();
    let mut plan: Value = serde_json::from_str(CHECKS).unwrap();
    let fix = format!("touch litter; printf x >> {:?}", f.root().join("tidied"));
    plan["groups"][0]["fix"] = json!(["sh", "-c", fix]);
    let other = json!({"id":"other","run":["python3","-B","other.py"],"needs":["*.py"]});
    plan["groups"].as_array_mut().unwrap().push(other);
    fs::write(app.join("checks.json"), plan.to_string()).unwrap();
    f.commit("Four parts");
    f.program(json!({"areas":areas,"backlog":4}));
    let answer = json!({"brief":"Return one. Zero was wrong.","edits":edits});
    fs::write(f.root().join("change"), answer.to_string()).unwrap();
    let said = json!({"verdict":"land","reason":REASON,"quote":"assert value() == 1","next":""});
    let answer = json!({"brief":"Judged.","edits":{"verdict.json":said.to_string()}});
    fs::write(f.root().join("verdict"), answer.to_string()).unwrap();
    f
}

/// Four accepted changes to them wait to land.
fn four_wait(whole: &str) -> Factory {
    let f = four_parts(whole);
    f.turns(2);
    f.counted("passed");
    f.counted("others");
    f
}

fn edit(path: &Path, change: impl Fn(&mut Value)) {
    let mut data: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    change(&mut data);
    fs::write(path, data.to_string()).unwrap();
}

/// Stands in for GitHub: one bare repository, one pull request for each branch, the checks
/// named in `ci` and the open issues in `issues`. With `strict` it merges only what has the
/// newest commit of `main`, and says that otherwise. It lists the issues with the label,
/// one on a page, merges for real and closes what the merged text says it does.
/// A check can fail while a file has a text (`with`), and can say something
/// else once it was started again (`then`). What failed on `main` is in `red`, or in
/// `statuses` if it says so as a status, and `heads` has the commits it checked.
const GH: &str = r#"#!/usr/bin/env python3
import json, os, re, subprocess, sys
from pathlib import Path
root = Path(sys.argv[0]).parent.parent
argv, hub, file, issues = sys.argv[1:], root / "hub.git", root / "request", root / "issues"
def git(*args):
    return subprocess.run(["git", "-C", str(hub), "-c", "user.name=Hub", "-c", "user.email=hub@localhost", *args],
                          check=True, capture_output=True, text=True).stdout.strip()
with (root / "calls").open("a") as log:
    print(json.dumps(argv), file=log)
if len(argv) > 2 and (root / f"request-{argv[2]}").exists():
    file = root / f"request-{argv[2]}"
login = os.environ.get("LOGIN")
now = json.loads(file.read_text()) if file.exists() else None
verb = argv[1]
def lines(name):
    return (root / name).read_text().splitlines() if (root / name).exists() else []
def behind():
    # Each request needs the newest commit of `main` there.
    if not (root / "strict").exists():
        return False
    args = ["merge-base", "--is-ancestor", "main", now.get("headRefName", "spool/improve")]
    return subprocess.run(["git", "-C", str(hub), *args]).returncode != 0
def result(check, head):
    if "with" in check:
        name, text = check["with"]
        check["conclusion"] = "FAILURE" if text in git("show", f"{head}:{name}") else "SUCCESS"
    if "then" in check and head in lines("again"):
        check["conclusion"] = check["then"]
    return check
if argv[:2] == ["api", "user"]:
    print(login or sys.exit("HTTP 403: Resource not accessible by integration"))
elif argv[0] == "repo" and "visibility" in argv:
    print((root / "visibility").read_text())
elif argv[0] == "api" and "/check-runs" in verb and "details_url" in argv[-1]:
    link = "https://github.com/acme/app/actions/runs/1/job/22"
    said = root / ("runs-" + verb.split("/commits/")[1].split("/")[0])
    runs = [[name, "failure"] for name in lines("red")] or [["Linux", "success"]]
    for name, end in json.loads(said.read_text()) if said.exists() else runs:
        print(json.dumps(dict(name=name, conclusion=end, detailsUrl=link)))
elif argv[0] == "api" and "/check-runs" in verb:
    print("\n".join(lines("red")))
elif argv[0] == "api" and "/commits/" in verb and "/status" in verb:
    print("\n".join(lines("statuses")))
elif argv[0] == "api" and verb.startswith("repos/"):
    runs = root / "runs"
    started = json.loads((root / "ci").read_text()) != []
    print(runs.read_text() if runs.exists() else json.dumps([["1", "completed"]] if started else []))
elif argv[0] == "api" and "isInMergeQueue" in argv[-3]:
    print(json.dumps(dict(isInMergeQueue=now["queued"], autoMergeRequest=None)))
elif argv[0] == "api" and any("isDraft" in a for a in argv):
    print(json.dumps(dict(data=dict(repository=json.loads((root / "pulls").read_text())))))
elif argv[0] == "api":
    said = issues.read_text()
    if not said.startswith("["):
        sys.exit(print(said))
    label = next(a[6:] for a in argv if a.startswith("label="))
    pages = [[i] for i in json.loads(said) if dict(name=label) in i["labels"]["nodes"]] or [[]]
    for page in pages if "--paginate" in argv else pages[:1]:
        print(json.dumps(dict(data=dict(viewer=dict(login=login or "op"), repository=dict(issues=dict(nodes=page))))))
elif argv[0] == "run" and verb == "rerun":
    with (root / "again").open("a") as log:
        print(git("rev-parse", "spool/improve"), file=log)
elif argv[0] == "run":
    job = root / ("said" + argv[argv.index("--job") + 1])
    said = job if job.exists() else root / "said"
    print("test\tRun\t" + (said.read_text() if said.exists() else "KeyError: 'windows'"))
elif verb == "list":
    each = [json.loads(one.read_text()) for name in ("request", "request-*") for one in root.glob(name)]
    named = lambda one: "--head" not in argv or one.get("headRefName", "spool/improve") in argv
    print(json.dumps([one for one in each if one["state"] == "OPEN" and named(one)]))
elif verb == "create":
    number, head = 7, argv[argv.index("--head") + 1]
    other = lambda one: one["state"] == "OPEN" and one.get("headRefName", "spool/improve") != head
    while file.exists() and other(json.loads(file.read_text())):
        number += 1
        file = root / f"request-{number}"
    now = dict(number=number, url=f"https://github.com/acme/app/pull/{number}", state="OPEN",
               body=sys.stdin.read(), headRefName=head, author=dict(login=login or "app/bot"),
               title=argv[argv.index("--title") + 1], mergeCommit=None, isCrossRepository=False)
    print(now["url"])
elif verb == "view":
    branch = now.get("headRefName", "spool/improve")
    head = now["headRefOid"] = git("rev-parse", branch)
    if head not in lines("heads"):
        with (root / "heads").open("a") as log:
            print(head, file=log)
    now["statusCheckRollup"] = [result(check, head) for check in json.loads((root / "ci").read_text())]
    fits = subprocess.run(["git", "-C", str(hub), "merge-tree", "--write-tree", "main", branch], capture_output=True)
    now["mergeable"] = "CONFLICTING" if fits.returncode else "MERGEABLE"
    if (root / "unknown").exists():
        now["mergeable"] = "UNKNOWN"
    print(json.dumps(dict(now, mergeStateStatus="BEHIND" if behind() else "CLEAN")))
elif verb == "edit":
    now.update(title=argv[argv.index("--title") + 1], body=sys.stdin.read())
elif verb == "close":
    now.update(state="CLOSED", said=argv[argv.index("--comment") + 1])
elif verb == "merge" and (root / "queue").exists():
    now.update(queued=True)
elif verb == "merge" and behind():
    sys.exit((root / "strict").read_text())
elif verb == "merge":
    head = argv[argv.index("--match-head-commit") + 1]
    branch = now.get("headRefName", "spool/improve")
    assert head == git("rev-parse", branch)
    if issues.exists():
        words = r"(?i)\b(?:close[sd]?|fix(?:e[sd])?|resolve[sd]?):?\s+(?:[\w./-]*#|gh-|https://\S+/(?:issues|pull)/)(\d+)"
        closed = re.findall(words, now["body"] + git("log", "--format=%B", f"main..{branch}"))
        issues.write_text(json.dumps([i for i in json.loads(issues.read_text()) if str(i["number"]) not in closed]))
    both = git("merge-tree", "--write-tree", "main", head)
    made = git("commit-tree", both, "-p", "main", "-p", head, "-m", "Merge")
    git("update-ref", "refs/heads/main", made)
    now.update(state="MERGED", mergeCommit=dict(oid=made))
if now:
    file.write_text(json.dumps(now))
"#;

#[cfg(unix)]
fn on_github() -> Factory {
    let f = Factory::new();
    f.connect();
    f
}

// Each file that includes this uses its part of it.
#[allow(dead_code)]
#[cfg(unix)]
impl Factory {
    /// As if the request had been sent so many seconds earlier.
    fn age(&self, seconds: u64) {
        let progress = self.root().join(".spool/improve/main/progress.json");
        let mut old: Value = serde_json::from_slice(&fs::read(&progress).unwrap()).unwrap();
        let sent = old["delivery"]["at"].as_u64().unwrap();
        old["delivery"]["at"] = json!(sent - seconds);
        fs::write(&progress, old.to_string()).unwrap();
    }

    fn connect(&self) {
        use std::os::unix::fs::PermissionsExt;
        let root = self.root();
        fs::create_dir(root.join("bin")).unwrap();
        fs::write(root.join("bin/gh"), GH).unwrap();
        fs::set_permissions(root.join("bin/gh"), fs::Permissions::from_mode(0o755)).unwrap();
        let hub = root.join("hub.git");
        self.git(&["clone", "-q", "--bare", ".", hub.to_str().unwrap()]);
        self.git(&["remote", "add", "origin", hub.to_str().unwrap()]);
    }
    /// What waits goes to GitHub, where all is well. Nothing new is asked for.
    fn ships(&self) {
        self.connect();
        self.json(&["improve", "pause"]);
        let program = fs::read(self.root().join("improve.json")).unwrap();
        let areas = serde_json::from_slice::<Value>(&program).unwrap()["areas"].take();
        self.program(json!({"areas":areas,"backlog":4,"ship":{"every_minutes":0}}));
        self.checks(json!([{"name":"Linux","conclusion":"SUCCESS"}]));
    }
    fn checks(&self, checks: Value) {
        fs::write(self.root().join("ci"), checks.to_string()).unwrap();
    }
    fn called(&self, verb: &str) -> usize {
        let all = fs::read_to_string(self.root().join("calls")).unwrap_or_default();
        all.lines().filter(|l| l.contains(verb)).count()
    }
    /// As if the record of the delivery said this.
    fn recall(&self, key: &str, value: Value) {
        self.remember(|old| old["delivery"][key] = value);
    }
    /// One more check, which waits for a build and counts how often it runs.
    fn slow(&self, text: &str) {
        let app = self.root().join("app");
        let mut plan: Value =
            serde_json::from_slice(&fs::read(app.join("checks.json")).unwrap()).unwrap();
        let slow =
            json!({"id":"slow","first":["true"],"run":["python3","-B","slow.py"],"needs":["*.py"]});
        plan["groups"].as_array_mut().unwrap().push(slow);
        fs::write(app.join("checks.json"), plan.to_string()).unwrap();
        let count = format!("open({:?}, 'a').write('x')\n", self.root().join("slow"));
        fs::write(app.join("slow.py"), count + text).unwrap();
        self.commit("A slow check");
        self.git(&["push", "-q", "origin", "main"]);
    }
    /// Somebody else adds this to what is to go in.
    fn by_somebody_else(&self, on: &str, file: &str, text: &str) {
        let other = self.root().join("other");
        let there = other.to_str().unwrap();
        self.git(&["fetch", "-q", "origin", on]);
        self.git(&["worktree", "add", "-q", "--detach", there, "FETCH_HEAD"]);
        fs::write(other.join(file), text).unwrap();
        self.git(&["-C", there, "commit", "-qam", "By somebody else"]);
        self.git(&[
            "-C",
            there,
            "push",
            "-q",
            "origin",
            "HEAD:refs/heads/spool/improve",
        ]);
    }
    /// The next change adds a name, and is accepted.
    fn another(&self) {
        let test = "assert mean([]) == 0\nfrom code_ import ANY\n";
        let brief = "Name what is there. Nobody could.";
        self.changes(&format!("ANY = 1\n{FIXED}"), test, brief);
        let said = json!({"verdict":"land","reason":REASON,"quote":"from code_ import ANY"});
        let said = json!({"brief":"Judged.","edits":{"verdict.json":said.to_string()}});
        fs::write(self.root().join("verdict"), said.to_string()).unwrap();
    }
    /// How many commits its checks ran for.
    fn tried(&self) -> usize {
        let heads = fs::read_to_string(self.root().join("heads")).unwrap_or_default();
        heads.lines().count()
    }
    /// Go on until its record says so.
    fn until(&self, key: &str, value: Value) -> Value {
        for _ in 0..12 {
            let done = self.pass();
            if done["delivery"][key] == value {
                return done;
            }
        }
        panic!("{key} never was {value}: {}", self.pass()["delivery"]);
    }
}

#[cfg(unix)]
impl Factory {
    fn hosted_pass(&self) {
        let out = self
            .spool(&["improve", "run", "improve.json"])
            .env("HOME", self.root())
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    fn issues(&self, issues: &[Value]) {
        fs::write(self.root().join("issues"), json!(issues).to_string()).unwrap();
    }
    fn still_open(&self) -> Vec<u64> {
        let left = fs::read(self.root().join("issues")).unwrap();
        let left: Vec<Value> = serde_json::from_slice(&left).unwrap();
        left.iter().map(|i| i["number"].as_u64().unwrap()).collect()
    }
    fn ci(&self, state: &str) {
        let check = json!([{"name":"Linux","conclusion":state}]);
        fs::write(self.root().join("ci"), check.to_string()).unwrap();
    }
    fn request(&self) -> Value {
        serde_json::from_slice(&fs::read(self.root().join("request")).unwrap()).unwrap()
    }
    /// What the worker answers who is asked for the area of an issue.
    fn sorts(&self, area: &str) {
        let said = json!({"area":area}).to_string();
        let answer = json!({"brief":"Sorted.","edits":{"area.json":said}});
        fs::write(self.root().join("area"), answer.to_string()).unwrap();
    }
    fn waits(&self, number: u64) -> String {
        let status = self.json(&["improve", "status"]);
        let rows = status["issues"]["open"].as_array().unwrap();
        let row = rows.iter().find(|r| r["id"] == number).unwrap();
        row["status"].as_str().unwrap().to_owned()
    }
    /// The changes asked for with these words.
    fn asked_for(&self, words: &str) -> usize {
        let asked = self.asked(false);
        let goals = asked.iter().filter_map(|r| r["goal"].as_str());
        goals.filter(|goal| goal.contains(words)).count()
    }
}

fn open(f: &Factory) -> String {
    let done = f.pass();
    let rows = done["open"].as_array().unwrap().iter();
    let mut areas: Vec<_> = rows.map(|r| r["area"].as_str().unwrap()).collect();
    areas.sort_unstable();
    areas.concat()
}

fn idea(f: &Factory, area: &str) {
    f.json(&["improve", "idea", area, "Reject what is no number."]);
}

/// An agent that reads the files and leaves them as they are.
const NOTHING: &str = "An empty list gives zero already, in the first line of mean.";

impl Factory {
    /// Somebody breaks the test that the project has.
    fn breaks(&self) -> String {
        let broken = CODE.replace("len(rows)", "(len(rows) + 1)");
        fs::write(self.root().join("app/code_.py"), &broken).unwrap();
        self.commit("Count the rows in a simpler way");
        broken
    }
    /// The next agent does not find it.
    fn miscounts(&self, broken: &str) {
        let edits = json!({"code_.py": broken.replace("+ 1", "+ 2")});
        let answer = json!({"brief": "Count two more.", "edits": edits});
        fs::write(self.root().join("change"), answer.to_string()).unwrap();
    }
    /// One more change of Spool's own is on its branch.
    fn lands(&self, name: &str) {
        let work = "../.spool/improve/main/tree";
        let tree = self.root().join(".spool/improve/main/tree");
        fs::write(tree.join(name), "# More.\n").unwrap();
        let said = format!("Add {name}\n\nSpool-Job: {name}");
        self.git(&["-C", work, "add", "-A"]);
        self.git(&["-C", work, "commit", "-qm", &said]);
    }
    /// The next agents say nothing that could be used.
    fn mumbles(&self) {
        fs::write(self.root().join("change"), r#"{"brief":"","edits":{}}"#).unwrap();
    }
    /// The next agent takes that back, and the test is as it was.
    fn mends(&self) {
        let edits = json!({"code_.py": CODE, "check.py": TEST});
        let brief = "Divide by the number of rows again. One more was counted.";
        let answer = json!({"brief": brief, "edits": edits});
        fs::write(self.root().join("change"), answer.to_string()).unwrap();
        let said = json!({"verdict":"land","reason":REASON,"quote":"return sum(rows) / len(rows)","next":""});
        let answer = json!({"brief":"Judged.","edits":{"verdict.json":said.to_string()}});
        fs::write(self.root().join("verdict"), answer.to_string()).unwrap();
    }
}

impl Factory {
    /// So the queue leaves a job that an agent had begun and that nobody goes on with.
    fn ends(&self, job: &str, status: &str, reason: &str) {
        let jobs = self.root().join(".spool/queue/jobs");
        edit(&jobs.join(job).join("receipt.json"), |job| {
            job["status"] = json!(status);
            job["reason"] = json!(reason);
            job["units"] = json!(1);
        });
    }

    /// A person takes back the job that waits.
    fn take_back(&self) {
        let queue = self.json(&["queue", "status"]);
        let jobs = queue["jobs"].as_array().unwrap().iter();
        let mut waits = jobs.filter(|job| job["status"] == "queued");
        let id = waits.next().unwrap()["id"].as_str().unwrap();
        self.json(&["queue", "cancel", id]);
    }
}

/// A loop that takes these issues, asks once for each change and ships. The
/// check on GitHub passes.
#[cfg(unix)]
fn with_issues(issues: &[Value]) -> Factory {
    let f = on_github();
    f.program(json!({"issues":"agent ready","attempts":1,"ship":{"every_minutes":0}}));
    f.ci("SUCCESS");
    f.issues(issues);
    f
}

/// Give the project more history, without any of its files on the disk.
fn history(f: &Factory, commits: &str) {
    let mut git = Command::new("git")
        .current_dir(f.root().join("app"))
        .args(["fast-import", "--quiet", "--force"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut said = git.stdin.take().unwrap();
    said.write_all(commits.as_bytes()).unwrap();
    drop(said);
    assert!(git.wait().unwrap().success());
    f.git(&["reset", "-q", "--hard"]);
}

/// One commit for it. The first of a branch begins at `main`.
fn commit(branch: &str, first: &str, files: &str) -> String {
    let by = "committer Op <op@localhost> 1700000000 +0000";
    format!("commit refs/heads/{branch}\n{by}\ndata 4\nMore\n{first}{files}\n")
}

#[cfg(unix)]
fn conflict_in_the_delivered_pair(f: &Factory) {
    // Its test still passes, or the loop would repair that first.
    fs::write(f.root().join("app/a.py"), "def value():\n    return int(False)\n").unwrap();
    f.commit("Change the same line on main");
    f.git(&["push", "-q", "origin", "main"]);
    // From now on nobody finds anything to do in a part.
    let nothing = json!({"brief":"All of it is right.","edits":{}});
    fs::write(f.root().join("change"), nothing.to_string()).unwrap();
}

/// How many landed, wait to land and broke something.
#[cfg(unix)]
fn count(done: &Value) -> [usize; 3] {
    let states = done["open"].as_array().unwrap().iter().map(|c| &c["state"]);
    let number = |key: &str| done[key].as_u64().unwrap() as usize;
    let waits = states.filter(|s| *s == "landing").count();
    [number("landed"), waits, number("broke")]
}
