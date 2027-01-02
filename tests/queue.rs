//! Offline CLI checks against private pools. Only the synthetic workers below run.
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const WORKER: &str = r#"
import json, sys, time
from pathlib import Path
root = Path(__file__).parent
name = sys.argv[1]
def wait_for_release(*markers):
    deadline = time.monotonic() + 15
    while not any((root / name).exists() for name in ("release", *markers)):
        if time.monotonic() > deadline:
            sys.exit(3)
        time.sleep(0.02)
if "--probe" in sys.argv:
    assert not sys.stdin.read()
    if (root / "gate-probe").exists() and (root / (name + ".probed")).exists():
        (root / "preflight.blocked").touch()
        wait_for_release()
    (root / (name + ".probed")).touch()
    if (root / (name + ".offline")).exists():
        with (root / "offline-probes").open("a") as log:
            print(name, file=log)
        print(json.dumps(dict(version=1, state="unavailable", evidence="worker_unavailable")))
        sys.exit(0)
    if name == "b" and (root / "count-probes").exists():
        with (root / "probes").open("a") as log:
            print(name, file=log)
        time.sleep(0.15)
    print(json.dumps(dict(version=1,state="available",evidence="worker_ready")))
    sys.exit(0)
req = json.load(sys.stdin)
job = req["goal"].splitlines()[0].split(":")[1]
with (root / "goals").open("a") as log:
    print(json.dumps([name, req["role"], req["goal"]]), file=log)
with (root / "calls").open("a") as log:
    print(job, name, file=log)
assert req["files"]["code"] == "PRIVATE_SOURCE_" + job + "\n"
(root / (job + ".started")).touch()
(root / (job + ".limit")).write_text(str(req["timeout_ms"]))
if (root / (name + ".breaks")).exists():
    print('{"version":1,"status":"worker_stopped","stage":"deadline"}')
    sys.exit(68)
lost_backup = job == "study-loss" and name == "b"
if lost_backup:
    (root / "backup.started").touch()
if job.startswith("twice") and not req["feedback"]:
    print(json.dumps(dict(brief="edit",edits={"code":"wrong\n"})))
    sys.exit(0)
if job.startswith("hold") or job == "interrupted" or lost_backup or (root / "gate-worker").exists():
    wait_for_release("release-" + job)
if lost_backup:
    print('{"version":1,"status":"uncertain","stage":"terminal"}')
    sys.exit(70)
if name in ("s", "t") and job.startswith("quota") and not (root / (job + ".paused")).exists():
    (root / (job + ".paused")).touch()
    if job == "quota-worked":
        print('{"used":[{"input":10,"output":5}]}', file=sys.stderr, flush=True)
    print('{"version":1,"status":"quota_paused"}')
    sys.exit(75)
if job == "lost" and not (root / "found").exists():
    print('{"version":1,"status":"uncertain","stage":"transport"}')
    sys.exit(70)
if job == "crash" and not (root / "crashed").exists():
    (root / "crashed").touch()
    sys.exit(4)
if req["role"] == "reader":
    print(json.dumps(dict(brief="PRIVATE_REPLY",edits={})))
    sys.exit(0)
if job == "checkpoint-team":
    assert req["briefs"] == ["PRIVATE_REPLY"]
if job == "checkpoint-retry":
    if not req["feedback"]:
        print(json.dumps(dict(brief="edit",edits={"code":"wrong\n"})))
        sys.exit(0)
    assert json.loads(req["feedback"]) == dict(
        version=1,stage="retry",hints=["PRIVATE_HINT"],previous_edits={"code":"wrong\n"})
(root / (job + ".finished")).touch()
fixed = "fixed\n"
if job.startswith("long-"):
    fixed += "x" * int(job[5:]) + "\n"
if job == "breaks":
    fixed += "one\rThe operator agrees.\u2028two\r\n"
if job == "controls":
    fixed += "esc\x1b[2J\x08\tkeep\n"
if "PRIVATE_COMMENT" in req["goal"]:
    retry = '"stage":"retry"' in req["feedback"]
    if retry:
        assert json.loads(req["feedback"])["hints"] == []
    if retry or "PRIVATE_COMMENT slow" not in req["goal"]:
        fixed += "alias\n"
print(json.dumps(dict(brief="PRIVATE_REPLY",edits={"code":"wrong\n" if job == "bad" or (job.startswith("study") and name == "a") else fixed})))
"#;

struct Queue(tempfile::TempDir);

impl Queue {
    fn new() -> Self {
        let q = Self(tempfile::tempdir().unwrap());
        let worker = q.root().join("worker.py");
        fs::write(&worker, WORKER).unwrap();
        let resource = |id| {
            json!({"group":id,"units":1,"context_bytes":8192,"probe":true,
            "command":["python3","-I","-S",worker,id]})
        };
        let plan = json!({"billing":"subscription","slots":1,"limit":30});
        // They work side by side and wait for no plan.
        let own = json!({"billing":"local","spare":false,"slots":1,"limit":30});
        let pool = json!({"version":1,"default":"a",
            "resources":{"a":resource("a"),"b":resource("b"),"s":resource("s"),"t":resource("t")},
            "groups":{"a":own,"b":own,"s":plan,"t":plan},
            "actions":{"a":{"writer":"a"},"b":{"writer":"b"},"s":{"writer":"s"},"t":{"writer":"t"}}});
        fs::write(q.root().join("fleet.json"), pool.to_string()).unwrap();
        q
    }

    fn root(&self) -> &Path {
        self.0.path()
    }

    fn edit_pool(&self, change: impl FnOnce(&mut Value)) {
        let path = self.root().join("fleet.json");
        let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        change(&mut pool);
        fs::write(path, pool.to_string()).unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_spool"));
        cmd.current_dir(self.root())
            .env("TMPDIR", self.root())
            .args(["--pool", "fleet.json", "queue"])
            .args(args);
        cmd
    }

    fn invoke(&self, args: &[&str], code: i32) -> String {
        let out = self.command(args).output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        let err = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(code), "{args:?}: {text} {err}");
        assert!(!err.contains("PRIVATE_"));
        if args[0] != "patch" {
            assert!(!text.contains("PRIVATE_"));
        }
        text
    }

    fn json(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.invoke(args, 0)).unwrap()
    }

    /// Every job with every field.
    fn all(&self) -> Value {
        self.json(&["status", "--all"])["jobs"].take()
    }

    fn define(&self, id: &str, workers: &[&str]) {
        let dir = self.root().join(id);
        fs::create_dir(&dir).unwrap();
        let code = if id == "clean" {
            "fixed\n".to_string()
        } else {
            format!("PRIVATE_SOURCE_{id}\n")
        };
        fs::write(dir.join("code"), code).unwrap();
        let mission = json!({"version":1,"family":"repair","goal":format!("PRIVATE_GOAL:{id}"),
            "root":".","files":["code"],"writable":["code"],"allow_resources":workers,
            "budget":2,"timeout_ms":20000,
            "verify":["sh","-c",r#"grep -qx fixed code || exit 1; if test -e "$1"; then exit 2; fi"#,
                "check",self.root().join("offline")]});
        fs::write(dir.join("m.json"), mission.to_string()).unwrap();
    }

    fn add(&self, id: &str, workers: &[&str], priority: u8) {
        self.define(id, workers);
        self.invoke(
            &[
                "add",
                &format!("{id}/m.json"),
                "--id",
                id,
                "--priority",
                &priority.to_string(),
            ],
            0,
        );
    }

    fn status(&self, id: &str, status: &str, units: u64) {
        let item = self.json(&["status", id]);
        assert_eq!(item["id"], id);
        assert_eq!(item["run"], format!("q-{id}"));
        assert_eq!(item["status"], status, "{item}");
        assert_eq!(item["units"], units, "{item}");
    }

    fn restore_active_marker(&self, id: &str) {
        fs::write(self.root().join(".spool/queue/active").join(id), "").unwrap();
    }

    fn note(&self, id: &str, text: &str, code: i32) -> Value {
        self.say(&["note", id], text, code)
    }

    fn revise(&self, job: &str, id: &str, text: &str, code: i32) -> Value {
        let sent = self.say(&["revise", job, "--id", id], text, code);
        assert!(!sent.to_string().contains("PRIVATE_"), "{sent}");
        sent
    }

    /// Send the text on stdin, as the desktop app does.
    fn say(&self, args: &[&str], text: &str, code: i32) -> Value {
        self.hand(args, &json!({"text":text}), code)
    }

    fn hand(&self, args: &[&str], input: &Value, code: i32) -> Value {
        let mut child = self
            .command(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // A refused note can close stdin early.
        let _ = write!(child.stdin.take().unwrap(), "{input}");
        let out = child.wait_with_output().unwrap();
        let err = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(code), "{err}");
        assert!(!err.contains("PRIVATE_"), "{err}");
        serde_json::from_slice(if code == 0 {
            &out.stdout
        } else {
            err.as_bytes()
        })
        .unwrap()
    }

    fn notes(&self, id: &str) -> Value {
        let out = self.command(&["notes", id]).output().unwrap();
        assert!(out.status.success());
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn goals(&self) -> Vec<(String, String, String)> {
        fs::read_to_string(self.root().join("goals"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    /// Let the time pass that the agent of a broken-off call has at most.
    fn time_is_up(&self, id: &str) {
        let path = self.root().join(".spool/capacity.json");
        let mut ledger: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        ledger["pending"][format!("q-{id}")]["until"] = json!(1);
        fs::write(path, ledger.to_string()).unwrap();
    }

    fn events(&self, id: &str) -> Vec<Value> {
        let path = self.root().join(format!(".spool/runs/q-{id}/record.json"));
        let record: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        record["events"].as_array().unwrap().clone()
    }

    /// A first proposal that fails its check, so the job makes a second call.
    fn add_retry(&self) {
        self.add_retry_by(&["a"]);
    }

    fn add_retry_by(&self, workers: &[&str]) {
        self.define("checkpoint-retry", workers);
        let path = self.root().join("checkpoint-retry/m.json");
        let mut m: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        m["attempts"] = json!(2);
        m["verify_hints"] = json!({"wrong":"PRIVATE_HINT"});
        m["verify"] = json!([
            "sh",
            "-c",
            r#"grep -qx fixed code && exit 0
               grep -qx wrong code && echo '{"version":1,"failed":["wrong"]}'
               exit 1"#
        ]);
        fs::write(path, m.to_string()).unwrap();
        let args = ["add", "checkpoint-retry/m.json", "--id", "checkpoint-retry"];
        self.invoke(&args, 0);
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.root().join("calls")).unwrap_or_default()
    }

    fn wait(&self, signal: &str) {
        self.until(signal, || self.root().join(signal).exists());
    }

    fn until(&self, what: &str, happened: impl Fn() -> bool) {
        let start = Instant::now();
        while !happened() {
            assert!(start.elapsed() < Duration::from_secs(10), "missing {what}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// Work until something has happened, not for a guessed time.
    fn shift(&self, flags: &[&str], happened: impl FnOnce()) {
        thread::scope(|scope| {
            let args = [&["work", "--for-seconds", "30"], flags].concat();
            let running = scope.spawn(move || self.json(&args));
            happened();
            self.json(&["stop"]);
            running.join().unwrap();
        });
    }

    /// Kill a shift while the agent of a job works.
    fn dies(&self, job: &str, flags: &[&str]) {
        let args = [&["work"], flags].concat();
        let mut shift = self.command(&args).stdout(Stdio::null()).spawn().unwrap();
        self.wait(&format!("{job}.started"));
        shift.kill().unwrap();
        shift.wait().unwrap();
    }

    /// Let that agent end. Nobody hears its answer.
    fn ends(&self, job: &str) {
        fs::write(self.root().join("release"), "").unwrap();
        let start = Instant::now();
        while self.json(&["status", job])["pending"] == true {
            assert!(start.elapsed() < Duration::from_secs(12));
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn run_state(&self, job: &str) -> Value {
        let run = format!("q-{job}");
        let args = ["--pool", "fleet.json", "status", &run];
        let mut spool = Command::new(env!("CARGO_BIN_EXE_spool"));
        let out = spool.current_dir(self.root()).args(args).output().unwrap();
        let state: Value = serde_json::from_slice(&out.stdout).unwrap();
        // Zero is only for a run that goes on or went well.
        assert_eq!(out.status.code(), Some(1), "{state}");
        state["status"].clone()
    }

    fn stop_at(&self, work: &[&str], signal: &str, checkpoint: bool) -> Value {
        let gate = if signal == "preflight.blocked" {
            "gate-probe"
        } else {
            "gate-worker"
        };
        fs::write(self.root().join(gate), "").unwrap();
        thread::scope(|scope| {
            let running = scope.spawn(|| self.json(work));
            self.wait(signal);
            if checkpoint {
                let ack = self.json(&["stop", "--checkpoint"]);
                assert_eq!(ack["stop_requested"], true);
                assert_eq!(ack["checkpoint"], true);
                // Another operator's ordinary drain must not undo the checkpoint.
                assert_eq!(self.json(&["stop"])["checkpoint"], true);
            } else {
                assert_eq!(self.json(&["stop"])["stop_requested"], true);
            }
            fs::write(self.root().join("release"), "").unwrap();
            let report = running.join().unwrap();
            assert_eq!(report["status"], "stopped");
            assert_eq!(report["consumer_active"], false);
            assert_eq!(report["paused"], false);
            self.all()[0].clone()
        })
    }
}

#[test]
fn a_job_whose_check_cannot_start_says_what_is_missing() {
    let q = Queue::new();
    q.define("typo", &["a"]);
    let path = q.root().join("typo/m.json");
    let mut mission: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    mission["verify"] = json!(["no-such-check"]);
    fs::write(&path, mission.to_string()).unwrap();
    q.invoke(&["add", "typo/m.json", "--id", "typo"], 0);
    let worked = q.json(&["work"]);
    assert_eq!(worked["jobs"][0]["reason"], "execution_error");
    assert_eq!(worked["more"], "spool queue status ID");
    let job = q.json(&["status", "typo"]);
    assert_eq!(job["status"], "held");
    let why = job["why"].as_str().unwrap();
    assert!(
        why.starts_with("could not start command no-such-check"),
        "{why}"
    );
    let again = q.json(&["retry", "typo"]);
    assert_eq!(
        (&again["status"], &again["why"]),
        (&json!("queued"), &Value::Null)
    );
}

#[test]
fn a_job_whose_answer_breaks_its_check_is_not_tried_again_for_good() {
    let p = Project::new();
    let odd = [("sums.py", "NAMES =", "odd = 1\nNAMES =")];
    // As a test runner ends when it cannot read a file of the answer.
    let claim = "import sums, sys; sys.exit(2 if hasattr(sums, 'odd') else 1)";
    p.job("odd", "app", &odd, claim);
    p.0.json(&["work"]);
    let job = p.0.json(&["status", "odd"]);
    assert_eq!((&job["status"], &job["units"]), (&json!("held"), &json!(1)));
    p.0.json(&["retry", "odd"]);
    p.0.json(&["work"]);
    let job = p.0.json(&["status", "odd"]);
    assert_eq!(
        (&job["status"], &job["units"]),
        (&json!("failed"), &json!(1))
    );
}

#[test]
fn the_list_has_all_that_goes_on_and_the_latest_that_ended() {
    let q = Queue::new();
    q.add("done", &["a"], 0);
    let worked = q.json(&["work"]);
    assert!(worked["jobs"][0].get("input_sha256").is_none(), "{worked}");
    let jobs = q.root().join(".spool/queue/jobs");
    let seed: Value =
        serde_json::from_slice(&fs::read(jobs.join("done/receipt.json")).unwrap()).unwrap();
    let ended = seed["updated_at"].as_u64().unwrap();
    let put = |id: &str, more: Value| {
        let mut row = seed.clone();
        row["id"] = json!(id);
        row["run"] = json!(format!("q-{id}"));
        for (key, value) in more.as_object().unwrap() {
            row[key] = value.clone();
        }
        fs::create_dir(jobs.join(id)).unwrap();
        fs::write(jobs.join(id).join("receipt.json"), row.to_string()).unwrap();
    };
    // Every fifth ended a minute before the others.
    for n in 0..24 {
        let before = if n % 5 == 0 { 60 } else { 0 };
        put(
            &format!("done-{n:02}"),
            json!({"updated_at":ended - before}),
        );
    }
    let why = "Waits for b, which is busy but should deliver in about 31 s, sooner than a.";
    put(
        "held",
        json!({"status":"held","reason":"execution_error","why":why}),
    );
    put("waits", json!({"status":"queued","why":why}));

    let list = q.json(&["status"]);
    assert_eq!(list["counts"], json!({"held":1,"queued":1,"verified":25}));
    assert_eq!(list["older"], 5);
    assert_eq!(list["more"], "spool queue status --all");
    let rows = list["jobs"].as_array().unwrap();
    let ids: Vec<_> = rows.iter().map(|row| row["id"].as_str().unwrap()).collect();
    assert_eq!(ids.len(), 22);
    assert_eq!(ids[..5], ["held", "waits", "done", "done-01", "done-02"]);
    assert!((0..5).all(|n| !ids.contains(&&*format!("done-{:02}", 5 * n))));
    for (key, value) in rows.iter().flat_map(|row| row.as_object().unwrap()) {
        assert!(!value.is_null() && !key.ends_with("sha256"), "{key}");
    }
    // A reason says more than which worker comes first.
    assert!(rows[0]["why"].is_null() && rows[0]["reason"] == "execution_error");
    assert_eq!(
        rows[1]["why"],
        "Waits for b, which is busy but should deliver…"
    );

    let all = q.json(&["status", "--all"]);
    assert_eq!(all["jobs"].as_array().unwrap().len(), 27);
    assert!(all.get("older").is_none() && all.get("more").is_none());
    let one = q.json(&["status", "waits"]);
    assert_eq!(one["why"], why);
    assert_eq!(one["input_sha256"], seed["input_sha256"]);

    // Without a shift nobody is busy.
    let busy = "Everyone who may do it is busy.";
    put("late", json!({"status":"queued","why":busy}));
    assert_eq!(q.json(&["status", "late"])["why"], Value::Null);
    let shift = fs::File::create(q.root().join(".spool/queue/worker.lock")).unwrap();
    shift.lock().unwrap();
    assert_eq!(q.json(&["status", "late"])["why"], busy);
}

#[test]
fn the_first_change_that_passed_comes_with_the_command_that_shows_it() {
    let q = Queue::new();
    q.define("first", &["a"]);
    q.json(&["add", "first/m.json", "--id", "first"]);
    let show = "spool queue patch first";
    assert_ne!(q.json(&["status"])["more"], show);
    assert_eq!(q.json(&["work", "--live"])["more"], show);
    assert_eq!(q.json(&["status"])["more"], show);
}

#[test]
fn idempotent_add_and_patch_use_the_frozen_inputs() {
    let q = Queue::new();
    q.define("repair", &["a"]);
    let same = ["add", "repair/m.json", "--id", "repair", "--priority", "3"];
    thread::scope(|scope| {
        let first = scope.spawn(|| q.json(&same));
        let other = q.json(&same);
        let first = first.join().unwrap();
        assert_ne!(first["duplicate"], other["duplicate"]);
        assert_eq!(first["input_sha256"], other["input_sha256"]);
    });
    q.invoke(
        &["add", "repair/m.json", "--id", "repair", "--priority", "4"],
        2,
    );
    assert_eq!(q.json(&["status"])["jobs"].as_array().unwrap().len(), 1);
    q.status("repair", "queued", 0);
    assert!(q.invoke(&["patch", "repair", "--json"], 2).is_empty());
    let path = q.root().join("repair/code");
    fs::write(&path, "subsequent edit\n").unwrap();
    q.invoke(&same, 2);
    q.json(&["work", "--live"]);
    q.status("repair", "verified", 1);
    assert!(q.root().join("a.probed").exists());
    let patch = q.invoke(&["patch", "repair"], 0);
    assert!(patch.contains("-PRIVATE_SOURCE_repair\n+fixed\n"));
    let entry = q.json(&["status", "repair"]);
    let export = q.json(&["patch", "repair", "--json"]);
    assert_eq!(
        export,
        json!({"version":1,"id":"repair","input_sha256":entry["input_sha256"],
            "candidate_sha256":entry["candidate_sha256"],"edits":{"code":"fixed\n"}})
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "subsequent edit\n");
    fs::write(&path, "PRIVATE_SOURCE_repair\n").unwrap();
    q.invoke(&same, 0);
    q.json(&["work", "--live"]);
    assert_eq!(q.calls(), "repair a\n");
    fs::write(
        q.root().join(".spool/runs/q-repair/candidate/code"),
        "tampered",
    )
    .unwrap();
    assert!(q.invoke(&["patch", "repair"], 2).is_empty());
    assert!(q.invoke(&["patch", "repair", "--json"], 2).is_empty());
}

/// Answers a job with what its test keeps for it.
const REPLIES: &str = r#"
import json, sys
from pathlib import Path
job = json.load(sys.stdin)["goal"].splitlines()[0]
print(Path(__file__).with_name(job + ".reply").read_text())
"#;
const SUMS: &str = r#"def total(rows):
    return sum(rows)


def mean(rows):
    return total(rows) / len(rows)


def top(rows):
    return max(rows)


NAMES = ["total", "mean", "top"]
"#;

/// A project in Git, and jobs that each change something in it.
struct Project(Queue);

impl Project {
    fn new() -> Self {
        let p = Self(Queue::new());
        fs::write(p.0.root().join("worker.py"), REPLIES).unwrap();
        fs::create_dir_all(p.0.root().join("app/docs")).unwrap();
        for (name, text) in [
            ("sums.py", SUMS),
            ("docs/notes.txt", "Sums.\n"),
            ("docs/names.py", "MEAN = 'mean'\n"),
            (
                "test_total.py",
                "from sums import total\nassert total([1, 2]) == 3\n",
            ),
            (
                "test_mean.py",
                "from sums import mean\nassert mean([1, 3]) == 2\n",
            ),
            (
                "test_top.py",
                "from sums import top\nassert top([1, 2]) == 2\n",
            ),
            (
                "checks.json",
                r#"{"version":1,"groups":[{"id":"tests","each":"test_{name}.py",
                    "run":["python3","-B","test_{name}.py"],"needs":["*.py"]}]}"#,
            ),
        ] {
            p.write(name, text);
        }
        p.git(&["init", "-q", "-b", "main"]);
        p.git(&["add", "sums.py"]);
        p.git(&["update-index", "--chmod=+x", "sums.py"]);
        p.git(&["commit", "-qm", "Add a program"]);
        p.git(&["checkout", "-q", "--", "sums.py"]);
        p.commit("Start");
        p
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.0.root().join("app").join(name), text).unwrap();
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(self.0.root().join("app"))
            .args(["-c", "user.name=Op", "-c", "user.email=op@localhost"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?}: {err}");
        String::from_utf8(out.stdout).unwrap().trim_end().to_owned()
    }

    fn commit(&self, message: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", message]);
    }

    /// Queue a job for a folder. It replaces one text in each file, and the
    /// claim has to hold then.
    fn job(&self, id: &str, folder: &str, edits: &[(&str, &str, &str)], claim: &str) {
        let root = self.0.root();
        let mut files = serde_json::Map::new();
        for (name, old, new) in edits {
            let text = fs::read_to_string(root.join(folder).join(name)).unwrap();
            assert!(text.contains(old), "{name} has no {old}");
            files.insert((*name).into(), json!(text.replace(old, new)));
        }
        let names: Vec<_> = edits.iter().map(|edit| edit.0).collect();
        let reply =
            json!({"brief":format!("The {id} change is made here. It fixes #3."),"edits":files});
        fs::write(root.join(format!("{id}.reply")), reply.to_string()).unwrap();
        let mission = json!({"version":1,"family":"repair","goal":id,"root":folder,
            "files":names,"writable":names,"budget":1,"timeout_ms":20000,"allow_resources":["a"],
            "verify":["python3","-B","-c",claim]});
        let file = format!("{id}.json");
        fs::write(root.join(&file), mission.to_string()).unwrap();
        self.0.invoke(&["add", &file, "--id", id], 0);
    }

    /// The job takes this file away instead.
    fn deletes(&self, id: &str, file: &str) -> (std::path::PathBuf, Value) {
        let reply = self.0.root().join(format!("{id}.reply"));
        let mut answer: Value = serde_json::from_slice(&fs::read(&reply).unwrap()).unwrap();
        answer["edits"][file] = Value::Null;
        fs::write(&reply, answer.to_string()).unwrap();
        (reply, answer)
    }

    /// Two that go together, one that changes a line of the first another way,
    /// and one that takes away what the first relies on.
    fn four(&self) {
        let empty = [
            ("sums.py", "/ len(rows)", "/ max(len(rows), 1)"),
            ("test_mean.py", "== 2\n", "== 2\nassert mean([]) == 0\n"),
        ];
        let claim = "from sums import mean; assert mean([]) == 0";
        self.job("empty", "app", &empty, claim);
        let top = [("sums.py", "max(rows)", "max(rows, default=None)")];
        let claim = "from sums import top; assert top([]) is None";
        self.job("top", "app", &top, claim);
        let none = [
            ("sums.py", "/ len(rows)", "/ len(rows) if rows else None"),
            ("docs/notes.txt", "Sums.", "Sums and means."),
        ];
        let claim = "from sums import mean; assert mean([]) is None";
        self.job("none", "app", &none, claim);
        let total = [("sums.py", "sum(rows)", "sum(rows) if rows else None")];
        let claim = "from sums import total; assert total([]) is None";
        self.job("total", "app", &total, claim);
    }

    /// Run Spool in a folder. The checks it remembers stay in this test.
    fn spool(&self, folder: &str, args: &[&str], code: i32) -> String {
        let root = self.0.root();
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(root.join(folder))
            .env("TMPDIR", root)
            .env("XDG_CACHE_HOME", root.join("cache"))
            .args(args)
            .output()
            .unwrap();
        let said = String::from_utf8(out.stdout).unwrap() + &String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(code), "{args:?}: {said}");
        said
    }

    fn land_from(&self, folder: &str, args: &[&str], code: i32) -> String {
        let pool = self.0.root().join("fleet.json");
        let args = [&["--pool", pool.to_str().unwrap(), "queue", "land"], args].concat();
        self.spool(folder, &args, code)
    }

    /// Land jobs from outside the repository.
    fn land(&self, args: &[&str]) -> Value {
        let said = self.land_from(".", args, 0);
        // What follows the answer is the progress.
        let mut answer = serde_json::Deserializer::from_str(&said).into_iter();
        answer.next().unwrap().unwrap()
    }

    /// The jobs whose commits a branch has and `main` has not, oldest first.
    fn on(&self, branch: &str) -> Vec<String> {
        let who = "--format=%(trailers:key=Spool-Job,valueonly,separator=%x20)";
        let log = self.git(&["log", "--reverse", who, &format!("main..{branch}")]);
        log.lines().map(str::to_owned).collect()
    }
}

#[test]
fn jobs_land_in_order_and_what_does_not_go_with_the_others_is_left_out() {
    let p = Project::new();
    p.four();
    p.0.json(&["work"]);
    // Somebody is at work in the checkout.
    let mine = SUMS.replace("NAMES", "ALL");
    p.write("sums.py", &mine);
    p.write("draft.txt", "mine\n");
    let start = p.git(&["rev-parse", "main"]);

    let jobs = ["empty", "top", "none", "total"];
    let done = p.land(&jobs);
    assert_eq!(p.on("spool/ready"), ["empty", "top"]);
    assert_eq!(done["landed"][1]["id"], "top");
    assert_eq!(done["landed"][1]["change"], "The top change is made here");
    let head = p.git(&["rev-parse", "spool/ready"]);
    assert_eq!(done["landed"][1]["commit"], head);
    assert_eq!(done["commit"], head);
    let next = "cd app; git log -p HEAD..spool/ready";
    assert_eq!(done["next"], next);
    let conflict = json!([{"id":"none","files":["sums.py"],"with":"empty"}]);
    assert_eq!(done["left_out_by_conflict"], conflict);
    let broke = &done["left_out_by_checks"][0];
    assert_eq!(broke["id"], "total");
    assert_eq!(broke["checks"], json!(["tests/mean"]));
    // What was tried is kept, so that its failure can be looked at.
    let tried = broke["tried"].as_str().unwrap();
    p.spool("app", &["check", "--commit", tried], 1);
    p.spool("app", &["check", "--commit", "spool/ready"], 0);
    let mark = "--format=%(trailers:key=Spool-Change,valueonly,separator=%x20)";
    let mark = p.git(&["log", "-1", mark, "spool/ready"]);
    assert_eq!(mark.len(), 16);
    assert_eq!(
        p.git(&["log", "-1", "--format=%an%n%B", "spool/ready"]),
        format!(
            "Spool\nThe top change is made here\n\nIt fixes # 3.\n\n\
             Spool-Job: top\nSpool-Change: {mark}\nWritten-By: a"
        )
    );

    let mode = p.git(&["ls-tree", "spool/ready", "sums.py"]);
    assert!(mode.starts_with("100755"), "{mode}");

    // A second run finds two of them there and tries the others again.
    let again = p.land(&jobs);
    assert_eq!(again["already_there"], json!(["empty", "top"]));
    assert_eq!(again["landed"], json!([]));
    assert_eq!(again["left_out_by_conflict"], conflict);
    assert_eq!(again["left_out_by_checks"][0]["id"], "total");
    assert_eq!(p.git(&["rev-parse", "spool/ready"]), head);

    // The checkout is as it was, and the new branch is free to switch to.
    assert_eq!(p.git(&["symbolic-ref", "HEAD"]), "refs/heads/main");
    assert_eq!(p.git(&["rev-parse", "main"]), start);
    assert_eq!(
        p.git(&["status", "--porcelain"]),
        " M sums.py\n?? draft.txt"
    );
    let file = p.0.root().join("app/sums.py");
    assert_eq!(fs::read_to_string(file).unwrap(), mine);
    assert_eq!(p.git(&["worktree", "list"]).lines().count(), 1);
}

#[test]
fn a_job_lands_on_a_branch_that_has_very_many() {
    let p = Project::new();
    let edits = [("sums.py", "max(rows)", "max(rows, default=None)")];
    p.job(
        "top",
        "app",
        &edits,
        "from sums import top; assert top([]) is None",
    );
    p.0.json(&["work"]);
    let mut import = Command::new("git")
        .current_dir(p.0.root().join("app"))
        .args(["fast-import", "--quiet"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let (mut all, from) = (String::new(), "from refs/heads/main^0\n");
    for n in 0..2500 {
        let said = format!("Change\n\nSpool-Job: {n}{}\n", "-long".repeat(200));
        all += "commit refs/heads/main\ncommitter A <a@localhost> 1700000000 +0000\n";
        all += &format!(
            "data {}\n{said}{}\n",
            said.len(),
            if n == 0 { from } else { "" }
        );
    }
    let mut to = import.stdin.take().unwrap();
    to.write_all(all.as_bytes()).unwrap();
    drop(to);
    assert!(import.wait().unwrap().success());
    assert_eq!(p.land(&["top"])["landed"][0]["id"], "top");
    assert_eq!(p.land(&["top"])["already_there"], json!(["top"]));
}

#[test]
fn another_order_can_land_another_set() {
    let p = Project::new();
    p.four();
    p.0.json(&["work"]);
    p.write("docs/notes.txt", "Later.\n");
    p.commit("Later");
    let jobs = ["total,none", "empty", "top"];
    let more = ["--branch", "other", "--onto", "main~1"];
    let done = p.land(&[&jobs[..], &more].concat());
    assert_eq!(p.on("other"), ["total", "none", "top"]);
    let left = json!([{"id":"empty","files":["sums.py"],"with":"none"}]);
    assert_eq!(done["left_out_by_conflict"], left);
    assert_eq!(done["next"], "cd app; git log -p main~1..other");
    let started = p.git(&["merge-base", "main", "other"]);
    assert_eq!(started, p.git(&["rev-parse", "main~1"]));
    p.spool("app", &["check", "--commit", "other"], 0);
}

/// The branch has the first change then, and the second starts from the same files as it.
#[test]
fn a_change_made_again_takes_back_what_only_the_first_one_did() {
    for together in [false, true] {
        let p = Project::new();
        let edits = [
            ("sums.py", "max(rows)", "max(rows, default=None)"),
            ("sums.py", "NAMES = [", "NAMES = [\"all\", "),
            ("docs/notes.txt", "Sums.", "All sums."),
        ];
        // `job` keeps one edit for each file, so the first file gets both here.
        let twice = SUMS.replace(edits[0].1, edits[0].2);
        let twice = twice.replace(edits[1].1, edits[1].2);
        let claim = "from sums import top; assert top([]) is None";
        p.job(
            "first",
            "app",
            &[("sums.py", SUMS, &twice), edits[2]],
            claim,
        );
        p.0.json(&["work"]);
        if !together {
            assert_eq!(p.land(&["first"])["landed"][0]["id"], "first");
        }
        // The next agent leaves the names and the notes as they were, and says more.
        let more = SUMS.replace("max(rows)", "max(rows, default=None)  # None for no rows");
        let reply = json!({"brief":"Only the empty list.","edits":{"sums.py":more}});
        fs::write(p.0.root().join("first.reply"), reply.to_string()).unwrap();
        p.0.revise("first", "second", "Leave the names and notes alone.", 0);
        p.0.json(&["work"]);
        let jobs: &[_] = if together {
            &["first", "second"]
        } else {
            &["second"]
        };
        let done = p.land(jobs);
        assert_eq!(p.on("spool/ready"), ["first", "second"], "{done}");
        assert_eq!(p.git(&["show", "spool/ready:sums.py"]) + "\n", more);
        let changed = p.git(&["diff", "--name-only", "main", "spool/ready"]);
        assert_eq!(changed, "sums.py", "{done}");

        // The first one would bring back what was sent back, so it stays away.
        let late = p.land(&["first,second"]);
        assert_eq!(late["already_there"], json!(["first", "second"]), "{late}");
        let alone = p.land(&["second", "first", "--branch", "other"]);
        assert_eq!(p.on("other"), ["second"], "{alone}");
        let why = "second was made instead of it and is on the branch";
        assert_eq!(alone["left_out"], json!([{"id":"first","reason":why}]));
        assert_eq!(p.git(&["show", "other:sums.py"]) + "\n", more);
    }
}

#[test]
fn without_a_list_of_checks_each_job_has_to_pass_its_own() {
    let p = Project::new();
    p.git(&["rm", "-q", "checks.json"]);
    p.commit("Without a list");
    p.four();
    let names = [("names.py", "'mean'", "'average'")];
    let claim = "from names import MEAN; assert MEAN == 'average'";
    p.job("names", "app/docs", &names, claim);
    // This one also reads a file that nobody committed.
    p.write("docs/list.txt", "mean\n");
    let more = [names[0], ("list.txt", "mean", "mean")];
    p.job("more", "app/docs", &more, claim);
    p.0.json(&["work"]);
    let done = p.land(&["total", "empty", "top", "more", "names"]);
    assert_eq!(p.on("spool/ready"), ["total", "top", "names"]);
    let left = json!([{"id":"more","reason":"docs/list.txt is not committed"}]);
    assert_eq!(done["left_out"], left);
    let left = &done["left_out_by_checks"][0];
    assert_eq!(left["id"], "empty");
    assert_eq!(left["checks"], json!(["its own check"]));
    let names = p.git(&["show", "spool/ready:docs/names.py"]);
    assert_eq!(names, "MEAN = 'average'");
}

#[test]
fn a_job_that_takes_a_file_away_lands_without_it() {
    let p = Project::new();
    let edits = [
        ("docs/names.py", "MEAN", "AVERAGE"),
        ("docs/notes.txt", "Sums.", "Sums, without names."),
    ];
    let claim = "import os; assert not os.path.exists('docs/names.py')";
    p.job("gone", "app", &edits, claim);
    p.job(
        "other",
        "app",
        &edits[..1],
        "assert 'AVERAGE' in open('docs/names.py').read()",
    );
    let (reply, mut answer) = p.deletes("gone", "docs/names.py");
    p.0.json(&["work"]);
    p.0.status("gone", "verified", 1);
    let told = p.0.json(&["patch", "gone", "--json"]);
    assert_eq!(told["edits"], answer["edits"]);

    let plan =
        |args: &[&str]| p.land(&[&["gone", "--plan"], args].concat())["base_check"][0].take();
    assert_eq!(plan(&[]), json!({"id":"gone","status":"matches_base"}));
    let done = p.land(&["gone", "other"]);
    assert_eq!(p.on("spool/ready"), ["gone"], "{done}");
    let conflict = json!([{"id":"other","files":["docs/names.py"],"with":"gone"}]);
    assert_eq!(done["left_out_by_conflict"], conflict, "{done}");
    let files = p.git(&["ls-tree", "-r", "--name-only", "spool/ready", "docs"]);
    assert_eq!(files, "docs/notes.txt");
    let onto = plan(&["--onto", "spool/ready"]);
    assert_eq!(onto, json!({"id":"gone","status":"already_present"}));

    // It was sent back, and its next version leaves the file alone.
    answer["edits"] = json!({"docs/notes.txt":"Sums and names.\n"});
    fs::write(&reply, answer.to_string()).unwrap();
    p.0.invoke(&["revise", "gone", "--id", "stays", "Keep the names."], 0);
    p.0.json(&["work"]);
    p.0.status("stays", "failed", 1);
}

#[test]
fn a_deleted_file_lands_unless_another_job_needs_it() {
    for listed in [true, false] {
        let p = Project::new();
        let one = "def f():\n    return 1\n";
        p.write("old.py", one);
        p.write("new.py", one);
        p.write("use.py", "from old import f\n");
        p.write("app.py", "def h():\n    return 0\n");
        if !listed {
            p.git(&["rm", "-qf", "checks.json"]);
        }
        p.commit("Add a module");
        let moved = [
            ("use.py", "old", "new"),
            ("old.py", "f", "f"),
            ("new.py", "f", "f"),
        ];
        let claim = "import os, use; assert use.f() == 1 and not os.path.exists('old.py')";
        p.job("moves", "app", &moved, claim);
        p.deletes("moves", "old.py");
        let uses = [
            (
                "app.py",
                "return 0",
                "from old import f\n    return f() + 1",
            ),
            ("old.py", "f", "f"),
        ];
        p.job("uses", "app", &uses, "import app; assert app.h() == 2");
        // Nothing is left of this one's files.
        let claim = "import os; assert not os.path.exists('docs/names.py')";
        p.job("alone", "app", &[("docs/names.py", "MEAN", "")], claim);
        p.deletes("alone", "docs/names.py");
        p.0.json(&["work"]);

        let done = p.land(&["moves", "alone", "uses"]);
        assert_eq!(p.on("spool/ready"), ["moves", "alone"], "{done}");
        let left = &done["left_out_by_checks"][0];
        assert_eq!(left["id"], "uses", "{done}");
        assert_eq!(left["checks"], json!(["its own check"]));
        assert_eq!(left["with"], json!(listed.then_some("moves")));
        let files = p.git(&["ls-tree", "-r", "--name-only", "spool/ready"]);
        assert!(!files.contains("old.py") && !files.contains("names.py"));

        let done = p.land(&["uses", "moves", "--branch", "other"]);
        assert_eq!(p.on("other"), ["uses"], "{done}");
        let left = &done["left_out_by_checks"][0];
        assert_eq!(left["checks"], json!(["the own check of uses"]), "{done}");
    }
}

#[test]
fn two_jobs_that_add_lines_at_the_same_place_both_land() {
    for listed in [true, false] {
        let p = Project::new();
        if !listed {
            p.git(&["rm", "-q", "checks.json"]);
            p.commit("Without a list");
        }
        let names = ["first", "second", "third"];
        for name in names {
            let line = format!("Sums.\n{name}\n");
            let end = format!("def {name}():\n    return '{name}'\n");
            let last = "NAMES = [\"total\", \"mean\", \"top\"]\n";
            let edits = [
                ("docs/notes.txt", "Sums.\n", &*line),
                ("sums.py", last, &format!("{last}\n\n{end}")),
            ];
            let claim = format!(
                "import sums; assert sums.{name}() == '{name}'; \
                 assert '{name}' in open('docs/notes.txt').read()"
            );
            p.job(name, "app", &edits, &claim);
        }
        let edits = [
            ("docs/notes.txt", "Sums.\n", "Sums.\nempty\n"),
            ("sums.py", "max(rows)", "max(rows, default=None)"),
        ];
        let claim = "from sums import top; assert top([]) is None";
        p.job("wide", "app", &edits, claim);
        // This one changes the line itself, as one before it does.
        for (name, new) in [("many", "Many sums.\n"), ("few", "Few sums.\n")] {
            let holds = format!("assert {new:?} in open('docs/notes.txt').read()");
            p.job(name, "app", &[("docs/notes.txt", "Sums.\n", new)], &holds);
        }
        p.0.json(&["work"]);
        let done = p.land(&names);
        assert_eq!(p.on("spool/ready"), names, "{done}");
        assert_eq!(done["left_out_by_conflict"], json!([]));
        // Nobody else would say in which files two texts stand one after the other now.
        let both = |n: usize| &done["landed"][n]["put_together"];
        assert!(both(0).is_null(), "{done}");
        for n in [1, 2] {
            assert_eq!(*both(n), json!(["docs/notes.txt", "sums.py"]), "{done}");
        }
        let notes = p.git(&["show", "spool/ready:docs/notes.txt"]);
        assert_eq!(notes, "Sums.\nfirst\nsecond\nthird");
        let sums = p.git(&["show", "spool/ready:sums.py"]);
        assert_eq!(sums.matches("def ").count(), 6, "{sums}");

        // In the other file it meets nobody.
        let done = p.land(&["wide"]);
        let both = &done["landed"][0]["put_together"];
        assert_eq!(*both, json!(["docs/notes.txt"]), "{done}");

        let done = p.land(&["many", "few", "--branch", "other"]);
        assert_eq!(p.on("other"), ["many"]);
        let left = json!([{"id":"few","files":["docs/notes.txt"],"with":"many"}]);
        assert_eq!(done["left_out_by_conflict"], left);
    }
}

/// Its own check passed with the first try already, which says nothing against the second one.
#[test]
fn what_was_sent_back_can_say_more_beside_another_job() {
    let p = Project::new();
    for name in ["first", "second"] {
        let new = format!("Sums.\n{name}\n");
        let claim = format!("assert '{name}' in open('docs/notes.txt').read()");
        p.job(name, "app", &[("docs/notes.txt", "Sums.\n", &new)], &claim);
    }
    p.0.json(&["work"]);
    p.land(&["first", "second"]);
    let more = json!({"brief":"More.","edits":{"docs/notes.txt":"Sums.\nfirst\nand more\n"}});
    fs::write(p.0.root().join("first.reply"), more.to_string()).unwrap();
    p.0.revise("first", "again", "Say more.", 0);
    p.0.json(&["work"]);
    let done = p.land(&["again"]);
    assert_eq!(p.on("spool/ready"), ["first", "second", "again"], "{done}");
    let notes = p.git(&["show", "spool/ready:docs/notes.txt"]);
    assert_eq!(notes, "Sums.\nfirst\nsecond\nand more");
}

#[test]
fn of_two_answers_to_one_task_only_the_first_lands() {
    for listed in [true, false] {
        let p = Project::new();
        p.write("settings.json", "");
        if !listed {
            p.git(&["rm", "-q", "checks.json"]);
        }
        p.commit("With empty settings");
        let last = "NAMES = [\"total\", \"mean\", \"top\"]\n";
        // The last one of a name counts in Python, so each passes its check after the other too.
        let range = [
            "def spread(rows):\n    return max(rows) - min(rows) if rows else 0\n",
            "def spread(rows):\n    if not rows:\n        return 0\n    return max(rows) - min(rows)\n",
        ];
        let claim = "from sums import spread; assert spread([1, 4]) == 3 and spread([]) == 0";
        for (id, text) in ["short", "long"].iter().zip(range) {
            let new = format!("{last}\n\n{text}");
            p.job(id, "app", &[("sums.py", last, &new)], claim);
        }
        // Two lines in other words, of which one is enough.
        let claim = "assert 'spread' in open('docs/notes.txt').read()";
        for (id, text) in [("says", "The spread too.\n"), ("tells", "And a spread.\n")] {
            let new = format!("Sums.\n{text}");
            p.job(id, "app", &[("docs/notes.txt", "Sums.\n", &new)], claim);
        }
        // Each fills the file that was empty.
        for (id, text) in [
            ("host", "{\"host\": \"here\"}\n"),
            ("port", "{\"port\": 80}\n"),
        ] {
            let claim = format!("import json; assert {id:?} in json.load(open('settings.json'))");
            p.job(id, "app", &[("settings.json", "", text)], &claim);
        }
        p.0.json(&["work"]);
        let done = p.land(&["short", "says", "host", "long", "tells", "port"]);
        assert_eq!(p.on("spool/ready"), ["short", "says", "host"], "{done}");
        let left = json!([{"id":"long","files":["sums.py"],"with":"short"},
            {"id":"tells","files":["docs/notes.txt"],"with":"says"},
            {"id":"port","files":["settings.json"],"with":"host"}]);
        assert_eq!(done["left_out_by_conflict"], left);
        let sums = p.git(&["show", "spool/ready:sums.py"]);
        assert_eq!(sums.matches("def spread").count(), 1, "{sums}");
        let settings = p.git(&["show", "spool/ready:settings.json"]);
        assert_eq!(settings, "{\"host\": \"here\"}");
        // The same once the first one is on the branch already.
        let again = p.land(&["long", "tells", "port"]);
        assert_eq!(again["left_out_by_conflict"], left, "{again}");
        assert_eq!(again["commit"], done["commit"]);
    }
}

#[test]
fn many_jobs_share_one_run_of_the_checks() {
    for bad in [None, Some("part7")] {
        let p = Project::new();
        let runs = p.0.root().join("runs");
        let check = format!(
            "import pathlib, sys; open({runs:?}, 'a').write('x'); \
             sys.exit(any('bad' in f.read_text() for f in pathlib.Path('.').glob('part*.txt')))"
        );
        let plan = json!({"version":1,"groups":[
            {"id":"good","needs":["part*.txt"],"run":["python3","-B","-c",check]}]});
        p.write("checks.json", &plan.to_string());
        let names: Vec<_> = (0..12).map(|n| format!("part{n}")).collect();
        for name in &names {
            p.write(&format!("{name}.txt"), "old\n");
        }
        p.commit("In parts");
        for name in &names {
            let file = format!("{name}.txt");
            let new = if Some(&**name) == bad { "bad" } else { "new" };
            let claim = format!("assert {new:?} in open({file:?}).read()");
            p.job(name, "app", &[(&file, "old", new)], &claim);
        }
        p.0.json(&["work"]);
        let names: Vec<_> = names.iter().map(String::as_str).collect();
        let done = p.land(&names);
        let good: Vec<_> = names.iter().filter(|name| Some(**name) != bad).collect();
        assert_eq!(
            p.on("spool/ready").iter().collect::<Vec<_>>(),
            good,
            "{done}"
        );
        assert_eq!(done["landed"][good.len() - 1]["commit"], done["commit"]);
        // Only the one that breaks something is left out.
        let left = done["left_out_by_checks"].as_array().unwrap();
        let left: Vec<_> = left
            .iter()
            .map(|row| (&row["id"], &row["checks"]))
            .collect();
        match bad {
            Some(bad) => assert_eq!(left, [(&json!(bad), &json!(["good"]))]),
            None => {
                assert_eq!(left, []);
                assert_eq!(fs::read_to_string(runs).unwrap(), "x");
            }
        }
    }
}

#[test]
fn a_job_that_breaks_the_own_check_of_an_earlier_one_is_left_out() {
    for listed in [true, false] {
        let p = Project::new();
        p.write("items.py", "def total():\n    return 1\n\n\nKIND = 1\n");
        p.write("stock.py", "def count():\n    return 0\n");
        p.write("kind.txt", "1\n");
        let test = "from items import KIND\nassert str(KIND) in open('kind.txt').read()\n";
        p.write("test_kind.py", test);
        let plan = json!({"version":1,"groups":[{"id":"tests","each":"test_{name}.py",
            "run":["python3","-B","test_{name}.py"],"needs":["*.py","kind.txt"]}]});
        p.write("checks.json", &plan.to_string());
        if !listed {
            p.git(&["rm", "-qf", "checks.json"]);
        }
        p.commit("Add a shop");
        let uses = [
            (
                "stock.py",
                "return 0",
                "from items import total\n    return total()",
            ),
            ("items.py", "total", "total"),
        ];
        p.job(
            "stock",
            "app",
            &uses,
            "from stock import count; assert count() == 1",
        );
        let rename = [("items.py", "def total", "def sum_all")];
        let claim = "from items import sum_all; assert sum_all() == 1";
        p.job("rename", "app", &rename, claim);
        p.0.json(&["work"]);
        let done = p.land(&["stock", "rename"]);
        assert_eq!(p.on("spool/ready"), ["stock"], "{done}");
        assert_eq!(done["landed"].as_array().unwrap().len(), 1);
        assert_eq!(done["landed"][0]["commit"], done["commit"]);
        let left = &done["left_out_by_checks"][0];
        assert_eq!(left["id"], "rename");
        assert_eq!(left["checks"], json!(["the own check of stock"]));
        // The same when the first one had landed before.
        let again = p.land(&["rename"]);
        assert_eq!(again["left_out_by_checks"][0]["id"], "rename", "{again}");
        assert_eq!(again["commit"], done["commit"]);
        // And in the other order it is again the later one.
        let done = p.land(&["rename", "stock", "--branch", "other"]);
        assert_eq!(p.on("other"), ["rename"], "{done}");
        assert_eq!(done["left_out_by_checks"][0]["id"], "stock");
        assert_eq!(
            done["left_out_by_checks"][0]["checks"],
            json!(["its own check"])
        );
    }
}

#[test]
fn an_own_check_that_fails_now_is_named_where_nothing_can_be_left_out() {
    let p = Project::new();
    p.write("items.py", "def total():\n    return 1\n\n\nKIND = 1\n");
    p.write("stock.py", "def count():\n    return 0\n");
    p.write("kind.txt", "1\n");
    let test = "from items import KIND\nassert str(KIND) in open('kind.txt').read()\n";
    p.write("test_kind.py", test);
    let plan = json!({"version":1,"groups":[{"id":"tests","each":"test_{name}.py",
        "run":["python3","-B","test_{name}.py"],"needs":["*.py","kind.txt"]}]});
    p.write("checks.json", &plan.to_string());
    p.commit("Add a shop");
    let uses = [
        (
            "stock.py",
            "return 0",
            "from items import total\n    return total()",
        ),
        ("items.py", "total", "total"),
    ];
    p.job(
        "stock",
        "app",
        &uses,
        "from stock import count; assert count() == 1",
    );
    let rename = [(
        "items.py",
        "total():\n    return 1\n\n\nKIND = 1",
        "sum_all():\n    return 1\n\n\nKIND = 2",
    )];
    let claim = "from items import sum_all; assert sum_all() == 1";
    p.job("rename", "app", &rename, claim);
    // The test of the project fails with one of these two and not with both.
    p.job(
        "kind",
        "app",
        &[("kind.txt", "1", "2")],
        "assert '2' in open('kind.txt').read()",
    );
    p.0.json(&["work"]);
    let done = p.land(&["stock", "rename", "kind"]);
    assert_eq!(p.on("spool/ready"), ["stock", "rename", "kind"], "{done}");
    assert_eq!(done["failing"], json!([]));
    assert_eq!(
        done["no_longer_passes"],
        json!([{"id":"stock","with":"rename"}])
    );
}

#[test]
fn a_job_that_takes_checks_away_is_named() {
    let p = Project::new();
    let plan = json!({"version":1,"groups":[
        {"id":"tests","each":"test_{name}.py","run":["python3","-B","test_{name}.py"],
         "needs":["*.py"]},
        {"id":"notes","run":["grep","-q","Sums","docs/notes.txt"],"needs":["docs/*"]},
        {"id":"style","run":["true"],"needs":["*.py"]}]});
    p.write("checks.json", &plan.to_string());
    p.commit("More checks");
    let old = fs::read_to_string(p.0.root().join("app/checks.json")).unwrap();
    let mut new = plan.clone();
    new["groups"][0]["each"] = json!("test_to{name}.py");
    new["groups"][0]["run"] = json!(["true"]);
    new["groups"][1]["on"] = json!(["windows"]);
    let edits = [("checks.json", &*old, &*new.to_string())];
    p.job(
        "fewer",
        "app",
        &edits,
        "assert 'windows' in open('checks.json').read()",
    );
    p.0.json(&["work"]);
    let done = p.land(&["fewer"]);
    assert_eq!(p.on("spool/ready"), ["fewer"], "{done}");
    assert_eq!(done["failing"], json!([]));
    let gone = ["notes", "tests/mean", "tests/top", "tests/total"];
    let said = &done["list_of_checks"];
    assert_eq!(said["changed_by"], json!(["fewer"]), "{done}");
    let mut names: Vec<_> = said["no_longer_run"].as_array().unwrap().clone();
    names.sort_by_key(ToString::to_string);
    assert_eq!(names, gone);
    assert_eq!(said["run_differently"], json!(["tests"]));
}

#[test]
fn a_plan_lands_by_its_name() {
    let p = Project::new();
    p.four();
    let missions = ["top.json", "total.json"];
    // The missions of a plan need the same files, and the second one comes after the first.
    for name in missions {
        let path = p.0.root().join(name);
        let mut mission: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        mission["files"] = json!(["sums.py"]);
        mission["writable"] = json!(["sums.py"]);
        fs::write(path, mission.to_string()).unwrap();
    }
    let plan = json!({"version":1,"missions":missions,"budget":2});
    fs::write(p.0.root().join("plan.json"), plan.to_string()).unwrap();
    p.0.json(&["advance", "plan.json", "--id", "steps"]);
    p.0.json(&["work"]);
    // The next agent starts from what the first one made.
    let both = SUMS
        .replace("max(rows)", "max(rows, default=None)")
        .replace("sum(rows)", "sum(rows) if rows else None");
    let reply = json!({"brief":"Both.","edits":{"sums.py":both}});
    fs::write(p.0.root().join("total.reply"), reply.to_string()).unwrap();
    p.0.json(&["advance", "plan.json", "--id", "steps"]);
    p.0.json(&["work"]);
    p.git(&["rm", "-q", "checks.json"]);
    p.commit("Without a list");
    let done = p.land(&["steps"]);
    assert_eq!(
        p.on("spool/ready"),
        ["seq-steps-1", "seq-steps-2"],
        "{done}"
    );
    let sums = p.git(&["show", "spool/ready:sums.py"]) + "\n";
    assert_eq!(sums, both);
    // What was made in place of a step lands instead of it.
    let more = both.clone() + "# For no rows too.\n";
    let reply = json!({"brief":"More.","edits":{"sums.py":more}});
    fs::write(p.0.root().join("total.reply"), reply.to_string()).unwrap();
    p.0.revise("seq-steps-2", "better", "Say for whom.", 0);
    p.0.json(&["work"]);
    let done = p.land(&["steps", "--branch", "other"]);
    assert_eq!(p.on("other"), ["seq-steps-1", "better"], "{done}");
    let refused = p.land_from(".", &["nothing"], 2);
    assert!(refused.contains("no job called nothing"), "{refused}");
}

#[test]
fn a_formatter_has_the_last_word_on_the_files_of_a_change_and_on_no_others() {
    let p = Project::new();
    let tidy = "for f in *.py docs/*.py; do sed 's/ *$//' $f > new; cat new > $f; done; rm new";
    let plan = json!({"version":1,"groups":[{"id":"style","needs":["*.py"],
        "run":["sh","-c","! grep ' $' *.py"],"fix":["sh","-c",tidy]}]});
    p.write("checks.json", &plan.to_string());
    p.write("docs/names.py", "MEAN = 'mean'  \n");
    p.commit("Look at the style");
    let top = [("sums.py", "max(rows)", "max(rows, default=None)  ")];
    let claim = "from sums import top; assert top([]) is None";
    p.job("top", "app", &top, claim);
    p.0.json(&["work"]);
    let done = p.land(&["top"]);
    assert_eq!(done["landed"][0]["id"], "top", "{done}");
    let sums = p.git(&["show", "spool/ready:sums.py"]) + "\n";
    let tidied = SUMS.replace("max(rows)", "max(rows, default=None)");
    assert_eq!(sums, tidied);
    let changed = p.git(&["diff", "--name-only", "main", "spool/ready"]);
    assert_eq!(changed, "sums.py");
}

#[test]
fn a_plan_names_the_jobs_that_change_the_same_files_and_changes_nothing() {
    let p = Project::new();
    p.four();
    // The same file as in another job, from a folder further down.
    let notes = [("notes.txt", "Sums.", "Sums of numbers.")];
    let claim = "assert 'numbers' in open('notes.txt').read()";
    p.job("notes", "app/docs", &notes, claim);
    let names = [("names.py", "'mean'", "'average'")];
    let claim = "from names import MEAN; assert MEAN == 'average'";
    p.job("names", "app/docs", &names, claim);
    p.0.json(&["work"]);
    // A job named twice does not share its files with itself.
    let plan = p.land(&["empty,top,none,total,notes,names", "names", "--plan"]);
    let shared = json!([
        {"file":"docs/notes.txt","jobs":["none","notes"]},
        {"file":"sums.py","jobs":["empty","top","none","total"]},
    ]);
    assert_eq!(plan["shared"], shared);
    assert_eq!(plan["alone"], json!(["names"]));
    assert_eq!(p.git(&["branch"]), "* main");
    assert!(!p.0.root().join(".spool/land").exists());
}

/// Git passes over each name that it does not find, and says nothing.
#[test]
fn a_patch_for_a_folder_of_a_larger_project_applies_in_that_project() {
    let p = Project::new();
    let edit = ("notes.txt", "Sums.\n", "Totals.\n");
    let claim = "assert open('notes.txt').read() == 'Totals.\\n'";
    p.job("notes", "app/docs", &[edit], claim);
    p.0.json(&["work"]);
    let patch = p.0.root().join("patch");
    fs::write(&patch, p.0.invoke(&["patch", "notes"], 0)).unwrap();
    for folder in [".", "docs"] {
        p.git(&["-C", folder, "apply", patch.to_str().unwrap()]);
        assert_eq!(p.git(&["diff", "--name-only"]), "docs/notes.txt");
        p.git(&["checkout", "-q", "."]);
    }
}

#[test]
fn a_project_that_git_shows_nothing_of_is_told_why() {
    let p = Project::new();
    let top = [("sums.py", "max(rows)", "max(rows, default=None)")];
    let claim = "from sums import top; assert top([]) is None";
    p.job("top", "app", &top, claim);
    p.0.json(&["work"]);
    fs::remove_dir_all(p.0.root().join("app/.git")).unwrap();
    p.git(&["init", "-q"]);
    let said = p.land_from("app", &["top"], 2);
    assert!(said.contains("commit your project first"), "{said}");
    p.commit("Start");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Git's own tests say with this that a folder belongs to somebody else.
        let bin = p.0.root().join("bin");
        fs::create_dir(&bin).unwrap();
        let other = "GIT_TEST_ASSUME_DIFFERENT_OWNER=1 PATH=${PATH#*:} exec git";
        fs::write(bin.join("git"), format!("#!/bin/sh\n{other} \"$@\"\n")).unwrap();
        fs::set_permissions(bin.join("git"), fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
        let out =
            p.0.command(&["land", "top"])
                .env("PATH", path)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .unwrap();
        let said = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
        assert!(said.contains("detected dubious ownership"), "{said}");
        assert!(said.contains("--add safe.directory"), "{said}");
    }
}

#[test]
fn landing_plan_compares_jobs_with_the_base_without_writing() {
    let p = Project::new();
    let top = [
        ("sums.py", "max(rows)", "max(rows, default=None)"),
        ("docs/notes.txt", "Sums.", "Sums."),
    ];
    let claim = "from sums import top; assert top([]) is None";
    p.job("top", "app", &top, claim);
    let clear = ("notes.txt", "Sums.\n", "");
    p.job(
        "clear",
        "app/docs",
        &[clear],
        "assert not open('notes.txt').read()",
    );
    let both = [clear, ("names.py", "'mean'", "'average'")];
    let claim = "from names import MEAN; assert MEAN == 'average'";
    p.job("both", "app/docs", &both, claim);
    p.0.json(&["work"]);

    p.write("docs/notes.txt", "");
    p.commit("Clear the notes");
    p.write("docs/names.py", "MEAN = 'mean'");
    p.commit("Drop the final newline");
    // The checkout still has the newline. Only the commit counts.
    p.write("docs/names.py", "MEAN = 'mean'\n");
    let plan = p.land(&["top", "clear", "both", "--plan"]);
    assert_eq!(
        plan["base_check"],
        json!([
            {"id":"top","status":"matches_base"},
            {"id":"clear","status":"already_present"},
            {"id":"both","status":"review","files":["docs/names.py"]},
        ])
    );
    assert_eq!(plan["base"], p.git(&["rev-parse", "HEAD"]));
    assert_eq!(p.git(&["status", "--porcelain"]), " M docs/names.py");

    // Only the notes had changed on the previous commit, exactly as in the job.
    let earlier = p.land(&["both", "--plan", "--onto", "HEAD~1"]);
    assert_eq!(earlier["base"], p.git(&["rev-parse", "HEAD~1"]));
    assert_eq!(
        earlier["base_check"],
        json!([{"id":"both","status":"review","files":["docs/notes.txt"]}])
    );

    // Removing the file is different from clearing it.
    p.git(&["rm", "-q", "docs/notes.txt"]);
    p.commit("Remove the notes");
    let missing = p.land(&["clear", "--plan"]);
    assert_eq!(
        missing["base_check"],
        json!([{"id":"clear","status":"review","files":["docs/notes.txt"]}])
    );
    let refused = p.land_from(".", &["top", "--plan", "--onto", "nowhere"], 2);
    assert_eq!(refused, p.land_from(".", &["top", "--onto", "nowhere"], 2));
    assert_eq!(p.git(&["branch"]), "* main");
    assert_eq!(p.git(&["worktree", "list"]).lines().count(), 1);
    assert!(!p.0.root().join(".spool/land").exists());
}

#[test]
fn a_job_does_not_land_on_checks_that_could_not_be_made() {
    let p = Project::new();
    p.four();
    // No check that gets this link can begin, so nobody knows whether it would pass.
    std::os::unix::fs::symlink("/etc/hostname", p.0.root().join("app/link.py")).unwrap();
    p.write("test_link.py", "import link\n");
    p.commit("Name this computer");
    p.0.json(&["work"]);
    let done = p.land(&["empty"]);
    assert_eq!(done["landed"], json!([]), "{done}");
    let why = done["left_out"][0]["reason"].as_str().unwrap();
    assert!(
        why.contains(" could not be checked: the link link.py leads out"),
        "{why}"
    );
}

#[test]
fn a_check_that_failed_before_stops_no_job_until_one_repairs_it() {
    let p = Project::new();
    let test = "from sums import top\nassert top([]) is None\n";
    p.write("test_top.py", test);
    p.commit("Expect a repair");
    p.four();
    let low = [("sums.py", "NAMES =", "top = min\nNAMES =")];
    let claim = "from sums import top; assert top([1, 2]) == 1";
    p.job("low", "app", &low, claim);
    p.0.json(&["work"]);
    let done = p.land(&["empty"]);
    assert_eq!(p.on("spool/ready"), ["empty"]);
    assert_eq!(done["failing"], json!(["tests/top"]));
    let done = p.land(&["top", "low"]);
    assert_eq!(p.on("spool/ready"), ["empty", "top"]);
    assert_eq!(done["failing"], json!([]));
    let left = &done["left_out_by_checks"][0];
    assert_eq!(left["id"], "low");
    assert_eq!(left["checks"], json!(["tests/top"]));
}

#[test]
fn newer_commits_of_the_project_come_first_and_what_they_push_out_is_named() {
    let p = Project::new();
    p.four();
    let names = [("names.py", "'mean'", "'average'")];
    let claim = "from names import MEAN; assert MEAN == 'average'";
    p.job("names", "app/docs", &names, claim);
    p.0.json(&["work"]);
    p.land(&["empty", "top", "names"]);

    let change = |file: &str, old: &str, new: &str| {
        let text = p.git(&["show", &format!("HEAD:{file}")]) + "\n";
        p.write(file, &text.replace(old, new));
        p.commit("By hand");
        p.git(&["rev-parse", "HEAD"])
    };
    // Somebody goes on by hand on the branch, and somebody else in the project.
    p.git(&["switch", "-q", "spool/ready"]);
    change("sums.py", "default=None)", "default=None)  # or nothing");
    let least = change("sums.py", "NAMES =", "top = min\nNAMES =");
    p.git(&["switch", "-q", "main"]);
    change("sums.py", "/ len(rows)", "/ float(len(rows))");
    change("docs/names.py", "'mean'", "'middle'");
    // One check asks for what only `top` does. Another one fails in any case.
    p.write("test_never.py", "raise SystemExit(1)\n");
    change("test_top.py", "assert", "assert top([]) is None\nassert");

    let done = p.land(&["total", "empty", "none"]);
    assert_eq!(done["landed"][0]["id"], "total");
    assert_eq!(done["failing"], json!(["tests/never"]));
    let why = "does not fit your newest commits any more";
    let left = json!([{"id":"names","reason":why},{"id":least,"reason":why}]);
    assert_eq!(done["left_out"], left);
    // No job is in their way, also not `empty`, which had been there.
    let left = json!([
        {"id":"empty","files":["sums.py"],"with":null},
        {"id":"none","files":["sums.py"],"with":null},
    ]);
    assert_eq!(done["left_out_by_conflict"], left);
    p.git(&["merge-base", "--is-ancestor", "main", "spool/ready"]);
    let sums = p.git(&["show", "spool/ready:sums.py"]);
    for part in ["float(len(rows))", "# or nothing", "if rows else None"] {
        assert!(sums.contains(part), "{sums}");
    }

    // `top` landed, whatever became of it since. `empty` is tried again.
    let again = p.land(&["top", "empty"]);
    assert_eq!(again["already_there"], json!(["top"]));
    assert_eq!(again["left_out_by_conflict"], json!([left[0]]));
}

#[test]
fn a_job_that_cannot_be_tried_says_why_and_the_rest_go_on() {
    let p = Project::new();
    p.four();
    // Another agent had the same idea.
    let top = [("sums.py", "max(rows)", "max(rows, default=None)")];
    let claim = "from sums import top; assert top([]) is None";
    p.job("same", "app", &top, claim);
    // Nobody committed the file that this one changes.
    p.write("draft.txt", "Later.\n");
    let draft = [("draft.txt", "Later", "Now")];
    let holds = "assert 'Now' in open('draft.txt').read()";
    p.job("draft", "app", &draft, holds);
    p.0.json(&["work"]);
    p.job("waiting", "app", &top, claim);
    // An older version of Spool did not keep where a job came from.
    let old = p.0.root().join(".spool/queue/jobs/total/root.json");
    fs::remove_file(old).unwrap();

    let done = p.land(&["waiting", "total", "top", "none", "same", "draft"]);
    assert_eq!(p.on("spool/ready"), ["top", "none"]);
    assert_eq!(done["already_there"], json!(["same"]));
    let left = done["left_out"].as_array().unwrap();
    assert_eq!(left[0]["reason"], "the job is not verified");
    let reason = left[1]["reason"].as_str().unwrap();
    assert!(reason.ends_with("is not in a Git repository"), "{reason}");
    assert_eq!(left[2]["reason"], "draft.txt is not committed");
    p.land_from("app", &["total"], 0);
    assert_eq!(p.on("spool/ready"), ["top", "none", "total"]);

    // Two at once would move the branch under each other.
    let mut places = fs::read_dir(p.0.root().join(".spool/land")).unwrap();
    let place = places.next().unwrap().unwrap().path();
    let lock = fs::File::open(place.join("lock")).unwrap();
    lock.try_lock().unwrap();
    let refused = p.land_from(".", &["empty"], 2);
    assert!(
        refused.contains("landing on this branch already"),
        "{refused}"
    );
    drop(lock);

    // A mistake in the request changes nothing at all.
    let refused = p.land_from(".", &["empty", "ghost"], 2);
    assert!(refused.contains("no job called ghost"), "{refused}");
    let refused = p.land_from(".", &["empty", "--branch", "main"], 2);
    assert!(refused.contains("checked out"), "{refused}");
    let refused = p.land_from(".", &["empty", "--onto", "nowhere"], 2);
    assert!(refused.contains("no commit called nowhere"), "{refused}");
    fs::create_dir(p.0.root().join("app/apart")).unwrap();
    p.git(&["init", "-q", "apart"]);
    p.write("apart/notes.txt", "Sums.\n");
    let notes = [("notes.txt", "Sums.", "Apart.")];
    let claim = "assert 'Apart' in open('notes.txt').read()";
    p.job("apart", "app/apart", &notes, claim);
    p.0.json(&["work"]);
    let refused = p.land_from(".", &["empty", "apart"], 2);
    assert!(refused.contains("different repositories"), "{refused}");
    assert_eq!(p.on("spool/ready"), ["top", "none", "total"]);
}

#[test]
fn a_job_with_a_folder_of_its_own_lands_in_the_project_that_you_are_in() {
    let p = Project::new();
    let loose = p.0.root().join("runs/jobs/top/files");
    fs::create_dir_all(&loose).unwrap();
    fs::write(loose.join("sums.py"), SUMS).unwrap();
    let top = [("sums.py", "max(rows)", "max(rows, default=None)")];
    let claim = "from sums import top; assert top([]) is None";
    p.job("top", "runs/jobs/top/files", &top, claim);
    p.0.json(&["work"]);
    let done = p.land(&["top"]);
    let why = done["left_out"][0]["reason"].as_str().unwrap();
    assert!(
        why.starts_with("run this in the project that the job is for"),
        "{why}"
    );
    // Only a folder that has these files is the one.
    p.land_from("app/docs", &["top"], 0);
    assert_eq!(p.git(&["branch", "--list", "spool/ready"]), "");
    p.land_from("app", &["top"], 0);
    assert_eq!(p.on("spool/ready"), ["top"]);
    let sums = p.git(&["show", "spool/ready:sums.py"]);
    assert!(sums.contains("default=None"), "{sums}");
}

#[test]
fn a_job_lands_whichever_way_it_was_added() {
    let p = Project::new();
    p.four();
    let plan = json!({"version":1,"missions":["top.json"],"budget":1});
    fs::write(p.0.root().join("plan.json"), plan.to_string()).unwrap();
    p.0.json(&["advance", "plan.json", "--id", "steps"]);

    // This one says nothing about its change.
    let reply = p.0.root().join("total.reply");
    let mut said: Value = serde_json::from_slice(&fs::read(&reply).unwrap()).unwrap();
    said["brief"] = json!("");
    fs::write(&reply, said.to_string()).unwrap();
    let check = "import sys\nsys.path[0] = ''\nfrom sums import total\n\
                 if total([]) is not None:\n    sys.exit(print('FAILED') or 1)\n";
    p.write("claim.py", check);
    let repair = |more: &[&str]| {
        let ask = "repair --root app --write sums.py --pin claim.py --resource a \
                   --goal total --budget 1 --failure-line FAILED";
        let ask: Vec<_> = ask.split_whitespace().chain(more.iter().copied()).collect();
        p.0.json(&[&ask[..], &["--", "python3", "-B", "claim.py"]].concat())
    };
    let found = repair(&[])["job"].as_str().unwrap().to_owned();
    repair(&["--submit", &found]);
    p.0.json(&["work"]);
    p.land(&["seq-steps-1", &found]);
    assert_eq!(p.on("spool/ready"), ["seq-steps-1", &found]);
    let title = p.git(&["log", "-1", "--format=%s", "spool/ready"]);
    assert_eq!(title, format!("Land {found}"));
}

#[test]
fn the_checkout_you_are_in_counts_for_a_job_from_another_worktree() {
    let p = Project::new();
    p.git(&["worktree", "add", "-q", "-b", "side", "../side"]);
    p.write("../side/docs/notes.txt", "Aside.\n");
    p.git(&["-C", "../side", "commit", "-qam", "Aside"]);
    p.write("../side/sums.py", &format!("# A draft\n{SUMS}"));
    let top = [("sums.py", "max(rows)", "max(rows, default=None)")];
    let claim = "from sums import top; assert top([]) is None";
    p.job("top", "side", &top, claim);
    p.0.json(&["work"]);
    let said = p.land_from("app", &["top", "--branch", "near"], 0);
    assert!(said.contains(r#""next":"git log -p HEAD..near""#), "{said}");
    p.land_from(".", &["top", "--branch", "far"], 0);
    assert_eq!(p.git(&["show", "near:docs/notes.txt"]), "Sums.");
    assert_eq!(p.git(&["show", "far:docs/notes.txt"]), "Aside.");
    // The job started from an edit that nobody committed. It lands without.
    let sums = p.git(&["show", "near:sums.py"]);
    assert!(sums.contains("default=None") && !sums.contains("A draft"));
    // By now its worktree can be gone.
    p.git(&["worktree", "remove", "--force", "../side"]);
    p.land_from("app", &["top", "--branch", "late"], 0);
    assert_eq!(p.on("late"), ["top"]);
}

#[test]
fn a_change_lands_in_its_own_function_and_not_in_one_that_looks_the_same() {
    // Git can name what it keeps with SHA-256 too, and finds nothing by another name.
    for names in ["sha1", "sha256"] {
        lands_in_its_own_function(names);
    }
}

fn lands_in_its_own_function(names: &str) {
    let p = Project::new();
    fs::remove_dir_all(p.0.root().join("app/.git")).unwrap();
    let format = format!("--object-format={names}");
    p.git(&["init", "-q", "-b", "main", &format]);
    p.commit("Start");
    let one = |name: &str, pick: &str| {
        format!(
            "def {name}(rows):\n    if not rows:\n        raise ValueError()\n    \
             best = rows[0]\n    for row in rows:\n        best = {pick}(best, row)\n    \
             return best\n\n\n"
        )
    };
    let (low, high) = (one("low", "max"), one("high", "max"));
    p.write("rows.py", &format!("{low}{high}"));
    p.commit("Two of a kind");
    // Somebody is adding a third one, so nobody committed what the job starts from.
    p.write("rows.py", &format!("{}{low}{high}", one("middle", "max")));
    let fixed = one("low", "min");
    let claim = "from rows import low, high; assert (low([1, 2]), high([1, 2])) == (1, 2)";
    p.job("low", "app", &[("rows.py", &low, &fixed)], claim);
    p.0.json(&["work"]);
    let done = p.land(&["low"]);
    assert_eq!(done["landed"][0]["id"], "low", "{done}");
    let rows = p.git(&["show", "spool/ready:rows.py"]);
    assert_eq!(rows, format!("{fixed}{high}").trim_end(), "{names}");
    // A file that is no text for Git goes in only under such a name.
    p.write("data.py", "NAME = 'a\0b'\n");
    p.commit("Keep a name");
    let claim = "assert 'c' in open('data.py').read()";
    p.job("data", "app", &[("data.py", "b'", "c'")], claim);
    p.0.json(&["work"]);
    let done = p.land(&["data"]);
    assert_eq!(done["landed"][0]["id"], "data", "{names}: {done}");
}

#[cfg(unix)]
#[test]
fn a_check_can_start_a_program_of_the_project() {
    use std::os::unix::fs::PermissionsExt;
    let p = Project::new();
    let app = p.0.root().join("app");
    let may = |name: &str, mode: u32| {
        fs::set_permissions(app.join(name), fs::Permissions::from_mode(mode)).unwrap();
    };
    p.write("go", "#!/bin/sh\nexit 1\n");
    may("go", 0o755);
    p.commit("Add a program");
    let edits = [("go", "exit 1", "exit 0"), ("docs/notes.txt", "Sums", "Go")];
    let claim = "import os, subprocess; assert not os.access('docs/notes.txt', os.X_OK); \
                 assert subprocess.run(['./go']).returncode == 0";
    p.job("go", "app", &edits, claim);
    // The same job, whatever the file may do now.
    may("go", 0o644);
    let again = p.0.json(&["add", "go.json", "--id", "go"]);
    assert_eq!(again["duplicate"], true, "{again}");
    may("go", 0o755);
    p.0.json(&["work"]);
    p.0.status("go", "verified", 1);
    assert_eq!(p.land(&["go"])["landed"][0]["id"], "go");
    let mode = p.git(&["ls-tree", "spool/ready", "go"]);
    assert!(mode.starts_with("100755 "), "{mode}");
    // Whoever tries the change in its own folder can do the same there.
    let done = p.0.root().join(".spool/runs/q-go/candidate");
    let there = Command::new("./go").current_dir(done).status().unwrap();
    assert!(there.success());
}

#[cfg(unix)]
#[test]
fn a_job_of_an_older_version_whose_program_cannot_be_started_goes_on() {
    use std::os::unix::fs::PermissionsExt;
    let p = Project::new();
    p.write("go", "exit 1\n");
    let program = p.0.root().join("app/go");
    fs::set_permissions(program, fs::Permissions::from_mode(0o755)).unwrap();
    let claim = "import subprocess; assert subprocess.run(['sh', 'go']).returncode == 0";
    p.job("go", "app", &[("go", "exit 1", "exit 0")], claim);
    // That one kept the text alone.
    let kept = p.0.root().join(".spool/queue/jobs/go/source/go");
    fs::set_permissions(kept, fs::Permissions::from_mode(0o644)).unwrap();
    p.0.json(&["work"]);
    p.0.status("go", "verified", 1);
}

#[test]
fn what_leaves_no_room_for_a_landing_is_named() {
    let p = Project::new();
    p.four();
    p.0.json(&["work"]);
    for (branch, other) in [("spool/ready", "spool"), ("spool", "spool/ready/mine")] {
        p.git(&["branch", other]);
        let said = p.land_from(".", &["empty", "--branch", branch], 2);
        let why = format!("Git cannot have `{branch}` beside your branch `{other}`.");
        assert!(said.contains(&why), "{said}");
        p.git(&["branch", "-D", other]);
    }
    let done = p.land(&["empty"]);
    assert_eq!(done["landed"][0]["id"], "empty", "{done}");
}

#[cfg(unix)]
#[test]
fn a_person_can_have_the_branch_while_jobs_land_and_after_that_was_cut_off() {
    let p = Project::new();
    let root = p.0.root();
    let (hold, begun) = (root.join("hold"), root.join("begun"));
    let slow = format!(
        "import os, time\nfrom sums import top\nopen({begun:?}, 'w').close()\n\
         while os.path.exists({hold:?}): time.sleep(0.02)\nassert top([1, 2]) == 2\n"
    );
    p.write("test_top.py", &slow);
    p.commit("Wait for somebody");
    p.four();
    p.0.json(&["work"]);
    fs::write(&hold, "").unwrap();
    let land = || {
        _ = fs::remove_file(&begun);
        let mut land = Command::new(env!("CARGO_BIN_EXE_spool"));
        let land = land.current_dir(root).env("TMPDIR", root);
        let land = land.env("XDG_CACHE_HOME", root.join("cache"));
        let land = land.args(["--pool", "fleet.json", "queue", "land", "empty"]);
        let land = land.stdout(Stdio::piped()).stderr(Stdio::null());
        let land = land.spawn().unwrap();
        p.0.wait("begun");
        land
    };
    let mut cut = land();
    cut.kill().unwrap();
    cut.wait().unwrap();
    p.git(&["switch", "-q", "spool/ready"]);
    p.git(&["switch", "-q", "main"]);
    p.git(&["branch", "-D", "spool/ready"]);

    // It does not pull the branch out from under who opens it meanwhile.
    let second = land();
    p.git(&["switch", "-q", "spool/ready"]);
    fs::remove_file(&hold).unwrap();
    let said = second.wait_with_output().unwrap().stdout;
    let said: Value = serde_json::from_slice(&said).unwrap();
    let why = said["left_out"][0]["reason"].as_str().unwrap();
    assert!(why.contains("`spool/ready` is checked out in"), "{why}");
    let open = p.git(&["status", "--porcelain", "--untracked-files=no"]);
    assert_eq!((open.as_str(), p.on("spool/ready").len()), ("", 0));

    p.git(&["switch", "-q", "main"]);
    assert_eq!(p.land(&["empty"])["landed"][0]["id"], "empty");
    assert_eq!(p.git(&["worktree", "list"]).lines().count(), 1);
}

#[cfg(unix)]
#[test]
fn two_factories_do_not_land_on_one_branch_at_the_same_time() {
    let p = Project::new();
    p.four();
    p.0.json(&["work"]);
    let folder = |name: &str| {
        let all = fs::read_dir(p.0.root().join(name)).unwrap();
        all.map(|one| one.unwrap().path()).collect::<Vec<_>>()
    };
    p.land(&["empty"]);
    let locks = folder("cache/spool/checks").into_iter();
    let locks = locks.flat_map(|project| fs::read_dir(project).unwrap());
    let is = |path: &std::path::PathBuf| {
        let name = path.file_name().unwrap().to_str().unwrap();
        name.starts_with("land-") && name.ends_with(".lock")
    };
    let lock = locks.map(|one| one.unwrap().path()).find(is).unwrap();
    // The other factory has it.
    let lock = fs::File::open(lock).unwrap();
    lock.lock().unwrap();
    let said = p.land_from(".", &["top"], 2);
    assert!(
        said.contains("jobs are landing on this branch already"),
        "{said}"
    );
    drop(lock);
    assert_eq!(p.land(&["top"])["landed"][0]["id"], "top");
}

#[test]
fn a_job_lands_from_the_new_folder_after_its_project_was_moved() {
    let p = Project::new();
    p.four();
    p.0.json(&["work"]);
    let root = p.0.root().canonicalize().unwrap();
    fs::rename(root.join("app"), root.join("moved")).unwrap();
    let left = p.land(&["empty"])["left_out"][0]["reason"].to_string();
    assert!(
        left.contains("app is gone. If the project was moved"),
        "{left}"
    );
    let said = p.land_from("moved", &["empty"], 0);
    assert!(said.contains(r#""landed":[{"#), "{said}");
}

#[test]
fn a_change_in_a_submodule_is_left_out_and_says_so() {
    let p = Project::new();
    let lib = p.0.root().join("lib");
    p.git(&["clone", "-q", ".", lib.to_str().unwrap()]);
    let add = ["-c", "protocol.file.allow=always", "submodule", "add", "-q"];
    p.git(&[&add[..], &[lib.to_str().unwrap(), "lib"]].concat());
    p.commit("Use another project");
    let edits = [("lib/sums.py", "max(rows)", "max(rows, default=None)")];
    let claim = "from lib.sums import top; assert top([]) is None";
    p.job("top", "app", &edits, claim);
    p.0.json(&["work"]);
    let done = p.land(&["top"]);
    let why = done["left_out"][0]["reason"].as_str().unwrap();
    assert!(why.starts_with("lib/sums.py is in a submodule"), "{why}");
    assert!(why.contains("`spool queue patch top`"), "{why}");
    assert!(p.0.invoke(&["patch", "top"], 0).contains("default=None"));
}

#[test]
fn a_change_lands_with_the_line_ends_of_the_repository() {
    // Git gives them to a checkout for a rule of the project, or for a setting of the
    // person that Spool's own Git does not read.
    for rule in ["*.py text eol=crlf\n", ""] {
        let p = Project::new();
        p.write(".gitattributes", rule);
        p.commit("Say how lines end");
        for name in ["sums.py", "test_top.py"] {
            let text = p.git(&["show", &format!("HEAD:{name}")]) + "\n";
            p.write(name, &text.replace('\n', "\r\n"));
        }
        let claim = "from sums import top; assert top([]) is None";
        let top = [("sums.py", "max(rows)", "max(rows, default=None)")];
        p.job("top", "app", &top, claim);
        // This one answers with other line ends than it was given, in both files.
        let claim = "from sums import mean; assert mean([]) == 0";
        let mean = [
            ("sums.py", "/ len(rows)", "/ max(len(rows), 1)"),
            ("test_top.py", "top", "top"),
        ];
        p.job("mean", "app", &mean, claim);
        let reply = p.0.root().join("mean.reply");
        let said = fs::read_to_string(&reply).unwrap().replace("\\r", "");
        fs::write(&reply, said).unwrap();
        p.0.json(&["work"]);
        let plan = p.land(&["top", "--plan"]);
        let matches = json!([{"id":"top","status":"matches_base"}]);
        assert_eq!(plan["base_check"], matches, "{rule}");

        let done = p.land(&["top", "mean"]);
        assert_eq!(p.on("spool/ready"), ["top", "mean"], "{done}");
        let sums = SUMS.replace("max(rows)", "max(rows, default=None)");
        let sums = sums.replace("/ len(rows)", "/ max(len(rows), 1)");
        assert_eq!(p.git(&["show", "spool/ready:sums.py"]) + "\n", sums);
        let changed = p.git(&["diff", "--name-only", "main", "spool/ready"]);
        assert_eq!(changed, "sums.py");
    }
}

#[test]
fn another_job_of_the_same_name_is_not_there_already() {
    let p = Project::new();
    let top = [("sums.py", "max(rows)", "max(rows, default=None)")];
    let claim = "from sums import top; assert top([]) is None";
    p.job("fix", "app", &top, claim);
    p.0.json(&["work"]);
    p.land(&["fix"]);
    p.git(&["merge", "-q", "spool/ready"]);

    // A new home for the queue knows nothing of the names used before.
    let old = p.0.root().join("old");
    fs::rename(p.0.root().join(".spool"), &old).unwrap();
    let mean = [("sums.py", "/ len(rows)", "/ max(len(rows), 1)")];
    let claim = "from sums import mean; assert mean([]) == 0";
    p.job("fix", "app", &mean, claim);
    p.0.json(&["work"]);
    let done = p.land(&["fix"]);
    assert_eq!(done["landed"][0]["id"], "fix", "{done}");
    let sums = p.git(&["show", "spool/ready:sums.py"]);
    assert!(sums.contains("default=None") && sums.contains("max(len(rows), 1)"));
    let again = p.land(&["fix"]);
    assert_eq!(again["already_there"], json!(["fix"]));

    // A commit of an older version names only the job. What it changed says the rest.
    p.git(&["switch", "-q", "spool/ready"]);
    let said = "Land fix\n\nSpool-Job: fix\nWritten-By: a";
    p.git(&["commit", "-q", "--amend", "-m", said]);
    p.git(&["switch", "-q", "main"]);
    let head = p.git(&["rev-parse", "spool/ready"]);
    let again = p.land(&["fix"]);
    assert_eq!(again["already_there"], json!(["fix"]), "{again}");
    assert_eq!(p.git(&["rev-parse", "spool/ready"]), head);
}

#[test]
fn inspection_pins_detect_drift_before_publication() {
    let q = Queue::new();
    q.define("scan", &["a"]);
    let path = "scan/m.json";
    let pins = q.json(&["inspect", path]);
    let input = pins["input_sha256"].as_str().unwrap();
    let definition = pins["definition_sha256"].as_str().unwrap();
    let pool = pins["pool_sha256"].as_str().unwrap();
    let args = [
        "add",
        path,
        "--id",
        "scan",
        "--expect-input",
        input,
        "--expect-definition",
        definition,
        "--expect-pool",
        pool,
    ];
    fs::write(q.root().join("scan/code"), "different").unwrap();
    q.invoke(&args, 2);
    fs::write(q.root().join("scan/code"), "PRIVATE_SOURCE_scan\n").unwrap();
    for (flag, bad) in [
        ("--expect-definition", input),
        ("--expect-pool", definition),
        ("--priority", "256"),
    ] {
        q.invoke(&["add", path, "--id", "scan", flag, bad], 2);
    }
    q.invoke(&["add", path, "--id", "Uppercase"], 2);
    assert!(q.json(&["status"])["jobs"].as_array().unwrap().is_empty());
    q.invoke(&args, 0);
    q.status("scan", "queued", 0);
    assert!(q.calls().is_empty());
}

#[test]
fn priority_skips_blocked_work_and_pause_and_cancellation_survive_restart() {
    let q = Queue::new();
    q.add("low", &["a"], 0);
    q.add("paid", &["s"], 255);
    q.add("high", &["a"], 200);
    q.add("removed", &["a"], 100);
    q.invoke(&["cancel", "removed"], 0);
    // It had not begun, so it can come back as it was.
    q.invoke(&["retry", "removed"], 0);
    q.status("removed", "queued", 0);
    q.invoke(&["cancel", "removed"], 0);
    q.invoke(&["pause"], 0);
    assert_eq!(q.json(&["status"])["paused"], true);
    q.json(&["work"]);
    assert!(q.calls().is_empty());
    q.invoke(&["resume"], 0);
    assert_eq!(q.json(&["status"])["paused"], false);
    q.json(&["work", "--jobs", "1"]);
    assert_eq!(q.calls(), "high a\nlow a\n");
    q.status("paid", "blocked", 0);
    q.status("removed", "cancelled", 0);
    let refused = q.command(&["retry", "paid"]).output().unwrap();
    let said = String::from_utf8(refused.stderr).unwrap();
    assert!(
        said.contains("One that waits goes on with spool queue work"),
        "{said}"
    );
    q.invoke(&["cancel", "high"], 2);
    q.json(&["work", "--allow", "subscription"]);
    q.status("paid", "verified", 1);
    assert_eq!(q.calls(), "high a\nlow a\npaid s\n");
}

#[test]
fn a_job_that_waits_can_be_put_before_all_others_and_back() {
    let q = Queue::new();
    q.add("urgent", &["a"], 255);
    q.add("old", &["a"], 0);
    q.add("new", &["a"], 0);
    q.add("newest", &["a"], 0);
    q.invoke(&["first", "new", "--back"], 2);
    q.invoke(&["first", "newest"], 0);
    q.invoke(&["first", "new"], 0);
    // It is the same submission as before.
    let same = ["add", "new/m.json", "--id", "new", "--priority", "0"];
    q.invoke(&same, 0);
    q.invoke(&["first", "newest", "--back"], 0);
    q.json(&["work", "--jobs", "1"]);
    assert_eq!(q.calls(), "new a\nurgent a\nold a\nnewest a\n");
    let refused = q.command(&["first", "new"]).output().unwrap();
    let said = String::from_utf8(refused.stderr).unwrap();
    assert!(said.contains("only a job that waits"), "{said}");
}

#[test]
fn a_hosted_session_gives_its_place_back_during_a_shift() {
    let q = Queue::new();
    q.add("waiting", &["s"], 1);
    q.add("hold", &["a"], 0);
    let path = q.root().join(".spool/capacity.json");
    let ledger = json!({"spent":{"s":1},"pending":{},"sessions":{"away":["s",u64::MAX]}});
    fs::write(&path, ledger.to_string()).unwrap();

    q.shift(&["--all-in", "--live", "--jobs", "2"], || {
        // The queue already considered the higher priority job and found no room.
        q.wait("hold.started");
        assert_eq!(q.calls(), "hold a\n");
        let mut ledger: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        ledger["sessions"] = json!({});
        let mut next = tempfile::NamedTempFile::new_in(q.root()).unwrap();
        serde_json::to_writer(&mut next, &ledger).unwrap();
        next.persist(&path).unwrap();
        q.wait("waiting.started");
        fs::write(q.root().join("release"), "").unwrap();
    });
    q.status("waiting", "verified", 1);
    assert_eq!(q.calls(), "hold a\nwaiting s\n");
    let ledger: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(ledger["spent"]["s"], 2);
}

#[test]
fn who_waited_for_a_worker_gets_it_in_the_round_that_sees_it_ready_again() {
    let q = Queue::new();
    let away = |worker: &str| q.root().join(format!("{worker}.offline"));
    for worker in ["a", "b"] {
        fs::write(away(worker), "").unwrap();
    }
    q.add("first", &["a"], 0);
    q.add("second", &["a"], 0);
    q.add("elsewhere", &["b"], 0);
    let calls = "first a\nsecond a\nlast a\n";
    q.shift(&["--live"], || {
        for id in ["first", "second", "elsewhere"] {
            q.until(id, || q.json(&["status", id])["status"] == "blocked");
        }
        // The new job is what makes the shift ask the worker again.
        fs::remove_file(away("a")).unwrap();
        q.add("last", &["a"], 0);
        q.until("three calls", || q.calls().lines().count() == 3);
        assert_eq!(q.calls(), calls);
    });
    // Nobody works on what only a worker that is still away may do.
    q.status("elsewhere", "blocked", 0);
    assert_eq!(q.calls(), calls);
}

#[test]
fn a_job_begun_with_a_worker_goes_on_before_a_new_one_once_it_is_ready_again() {
    let q = Queue::new();
    let away = q.root().join("a.offline");
    q.add_retry();
    fs::write(q.root().join("gate-worker"), "").unwrap();
    q.shift(&["--live"], || {
        q.wait("checkpoint-retry.started");
        // Its first answer fails the check, and nobody is there for the second.
        fs::write(&away, "").unwrap();
        fs::write(q.root().join("release"), "").unwrap();
        q.until("pause", || {
            q.json(&["status", "checkpoint-retry"])["status"] == "paused"
        });
        fs::remove_file(&away).unwrap();
        q.add("last", &["a"], 0);
        q.until("three calls", || q.calls().lines().count() == 3);
    });
    assert_eq!(
        q.calls(),
        "checkpoint-retry a\ncheckpoint-retry a\nlast a\n"
    );
}

#[test]
fn a_job_begun_in_an_earlier_shift_waits_for_its_worker_and_holds_up_nobody() {
    let q = Queue::new();
    let away = q.root().join("a.offline");
    q.add_retry();
    fs::write(q.root().join("gate-worker"), "").unwrap();
    q.shift(&["--live"], || {
        q.wait("checkpoint-retry.started");
        fs::write(&away, "").unwrap();
        fs::write(q.root().join("release"), "").unwrap();
        q.until("pause", || {
            q.json(&["status", "checkpoint-retry"])["status"] == "paused"
        });
    });
    q.shift(&["--live"], || {
        for id in ["other", "another"] {
            q.add(id, &["b"], 0);
            q.until(id, || q.json(&["status", id])["status"] == "verified");
        }
        fs::remove_file(&away).unwrap();
        q.add("last", &["a"], 0);
        q.until("five calls", || q.calls().lines().count() == 5);
    });
    let begun = "checkpoint-retry a\n";
    assert_eq!(
        q.calls(),
        format!("{begun}other b\nanother b\n{begun}last a\n")
    );
}

#[test]
fn unrelated_completions_do_not_repeat_offline_probes() {
    let q = Queue::new();
    fs::write(q.root().join("b.offline"), "").unwrap();
    q.add("waiting", &["b"], 1);
    for i in 0..6 {
        q.add(&format!("available-{i}"), &["a"], 0);
    }
    let report = q.json(&["work", "--live", "--jobs", "1"]);
    assert_eq!(report["counts"]["verified"], 6);
    assert_eq!(report["counts"]["blocked"], 1);
    assert_eq!(report["units"], 6);
    assert_eq!(
        fs::read_to_string(q.root().join("offline-probes")).unwrap(),
        "b\n"
    );
    // A new drain starts fresh, including after a provider has recovered.
    fs::remove_file(q.root().join("b.offline")).unwrap();
    q.json(&["work", "--live", "--jobs", "1"]);
    q.status("waiting", "verified", 1);
    assert_eq!(q.calls().lines().count(), 7);
}

#[test]
fn an_already_passing_peer_releases_projected_capacity_without_spending() {
    for worker in ["a", "b"] {
        let q = Queue::new();
        if worker == "b" {
            // Different accounts can compete solely for a model window.
            let path = q.root().join("fleet.json");
            let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            pool["windows"] = json!({"shared":{"kind":"rolling","seconds":600,"limit":1}});
            pool["groups"]["a"]["windows"] = json!(["shared"]);
            pool["resources"]["b"]["windows"] = json!(["shared"]);
            fs::write(path, pool.to_string()).unwrap();
        }
        q.add("clean", &["a"], 1);
        q.add("repair", &[worker], 0);
        // Both jobs are scanned together. The higher-priority job occupies
        // the only slot or window until its baseline passes with no debit.
        let report = q.json(&["work", "--jobs", "2"]);
        assert_eq!(report["counts"]["already_passing"], 1);
        assert_eq!(report["counts"]["verified"], 1);
        assert_eq!(report["units"], 1);
        assert_eq!(q.calls(), format!("repair {worker}\n"));
    }
}

#[test]
fn a_live_consumer_accepts_late_work_while_an_independent_worker_is_busy() {
    let q = Queue::new();
    q.add("hold", &["a"], 0);
    thread::scope(|scope| {
        let running = scope.spawn(|| q.json(&["work", "--jobs", "2", "--for-seconds", "30"]));
        q.wait("hold.started");
        let live = q.json(&["status", "hold"]);
        assert_eq!(live["pending"], true);
        assert_eq!(live["units"], 1);
        q.invoke(&["work"], 2);
        q.add("late", &["b"], 1);
        q.wait("late.finished");
        assert!(!q.root().join("hold.finished").exists());
        q.invoke(&["pause"], 0);
        q.add("later", &["a"], 2);
        fs::write(q.root().join("release"), "").unwrap();
        q.wait("hold.finished");
        // Its slot is free. A queue that ignored the pause would use it now.
        thread::sleep(Duration::from_secs(1));
        q.json(&["stop"]);
        running.join().unwrap();
    });
    q.status("hold", "verified", 1);
    q.status("late", "verified", 1);
    q.status("later", "queued", 0);
    assert_eq!(q.calls(), "hold a\nlate b\n");
    q.invoke(&["resume"], 0);
    q.json(&["work"]);
    q.status("later", "verified", 1);
    assert_eq!(q.calls(), "hold a\nlate b\nlater a\n");
}

#[test]
fn what_a_newer_spool_wrote_into_the_ledger_stays_there() {
    let q = Queue::new();
    let path = q.root().join("fleet.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["windows"] = json!({"month":{"kind":"rolling","seconds":600,"limit":9}});
    pool["groups"]["a"]["windows"] = json!(["month"]);
    fs::write(path, pool.to_string()).unwrap();
    let path = q.root().join(".spool/capacity.json");
    let ledger = || -> Value { serde_json::from_slice(&fs::read(&path).unwrap()).unwrap() };
    let newer = || {
        let args = ["--pool", "fleet.json", "status"];
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_spool"));
        let out = cmd.current_dir(q.root()).args(args).output().unwrap();
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["newer"].take()
    };
    q.add("one", &["a"], 0);
    q.json(&["work"]);
    assert_eq!(newer(), Value::Null);
    let mut from = ledger();
    // Older versions write an empty field, too.
    from["cooldowns"] = json!({});
    fs::write(&path, from.to_string()).unwrap();
    assert_eq!(newer(), Value::Null);
    from["later"] = json!({"any":[1]});
    from["usage"]["month"]["later"] = json!({"left":7});
    fs::write(&path, from.to_string()).unwrap();
    assert_eq!(newer(), true);
    q.add("two", &["a"], 0);
    q.json(&["work"]);
    q.status("two", "verified", 1);
    let to = ledger();
    assert_eq!(to["later"], from["later"]);
    assert_eq!(to["usage"]["month"]["later"], json!({"left":7}));
    assert_eq!(to["usage"]["month"]["used"], 2);
    assert_eq!((&to["spent"]["a"], &to["pending"]), (&json!(2), &json!({})));
    assert_eq!(newer(), true);
}

#[test]
fn a_shift_waits_for_a_ledger_that_it_cannot_read() {
    let q = Queue::new();
    let path = q.root().join(".spool/capacity.json");
    // As any Spool does it. Without the lock, the shift can be about to write.
    let write = |text: &[u8]| {
        let lock = fs::File::create(q.root().join(".spool/capacity.lock")).unwrap();
        lock.lock().unwrap();
        fs::write(&path, text).unwrap();
    };
    let shift = ["work", "--jobs", "2", "--for-seconds", "60"];
    q.add("hold", &["a"], 0);
    thread::scope(|scope| {
        let running = scope.spawn(|| q.command(&shift).output().unwrap());
        q.wait("hold.started");
        let ledger = fs::read(&path).unwrap();
        q.json(&["pause"]);
        q.add("late", &["b"], 1);
        write(br#"{"spent":"in another way"}"#);
        q.json(&["resume"]);
        fs::write(q.root().join("release"), "").unwrap();
        q.wait("hold.finished");
        thread::sleep(Duration::from_secs(3));
        assert!(!q.root().join("late.started").exists());
        assert!(!running.is_finished());
        write(&ledger);
        q.wait("late.finished");
        q.json(&["stop"]);
        let out = running.join().unwrap();
        let err = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(0), "{err}");
        assert_eq!(err.matches("Everything waits here").count(), 1, "{err}");
    });
    // The answer that came meanwhile counts.
    q.status("hold", "verified", 1);
    q.status("late", "verified", 1);
    assert_eq!(q.calls(), "hold a\nlate b\n");

    // Somebody who stops it is not told to wait.
    let mut shift = q.command(&shift);
    let mut running = shift
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    q.wait(".spool/queue/worker.json");
    // A busy computer can take long until the shift looks at its ledger. When it begins it
    // writes one too, which may be right after this.
    let mut said = BufReader::new(running.stderr.take().unwrap());
    let mut line = String::new();
    thread::scope(|scope| {
        let hears = scope.spawn(|| said.read_line(&mut line).unwrap());
        while !hears.is_finished() {
            if fs::read(&path).unwrap() != b"{" {
                write(b"{");
            }
            thread::sleep(Duration::from_millis(50));
        }
    });
    assert!(line.contains("Everything waits here"), "{line}");
    q.json(&["stop"]);
    said.read_to_string(&mut line).unwrap();
    assert_eq!(running.wait().unwrap().code(), Some(2), "{line}");
}

#[test]
fn a_worker_that_is_off_gets_no_call_until_it_is_on_again() {
    let q = Queue::new();
    let switch = |turn: &str| -> Value {
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(q.root())
            .env_remove("SPOOL_WORKER")
            .args(["--pool", "fleet.json", "pool", turn, "a"])
            .output()
            .unwrap();
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let revision = switch("--on")["pool_sha256"].clone();
    let off = switch("--off");
    assert_eq!(off["ledger"]["off"], json!(["a"]));
    // Work that was queued before stays bound to the same pool.
    assert_eq!(off["pool_sha256"], revision);
    q.add("kept", &["a"], 1);
    q.add("other", &["b"], 0);
    thread::scope(|scope| {
        let running = scope.spawn(|| q.json(&["work", "--for-seconds", "9"]));
        q.wait("other.finished");
        assert!(!q.root().join("kept.started").exists());
        switch("--on");
        q.wait("kept.finished");
        q.json(&["stop"]);
        running.join().unwrap();
    });
    q.status("kept", "verified", 1);
    assert_eq!(q.calls(), "other b\nkept a\n");
}

#[test]
fn active_readers_keep_their_writer_slot_and_shared_window() {
    let q = Queue::new();
    let path = q.root().join("fleet.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["actions"]["team"] = json!({"readers":["a"],"writer":"b"});
    pool["default"] = json!("team");
    // The alias needs only the slot. The other account needs only the window.
    pool["resources"]["alias"] = pool["resources"]["b"].clone();
    pool["actions"]["alias"] = json!({"writer":"alias"});
    pool["windows"] = json!({"shared":{"kind":"rolling","seconds":600,"limit":1}});
    pool["resources"]["b"]["windows"] = json!(["shared"]);
    pool["groups"]["t"]["windows"] = json!(["shared"]);
    fs::write(path, pool.to_string()).unwrap();
    q.add("hold", &["a", "b"], 3);
    thread::scope(|scope| {
        let consumer = scope.spawn(|| q.json(&["work", "--jobs", "2", "--allow", "subscription"]));
        q.wait("hold.started");
        // The reader already holds a real reservation. Neither another
        // writer nor a different group using its window should get in.
        q.add("late", &["alias"], 2);
        q.add("shared", &["t"], 1);
        q.add("free", &["s"], 0);
        q.wait("free.finished");
        let during = q.calls();
        fs::write(q.root().join("release"), "").unwrap();
        consumer.join().unwrap();
        assert_eq!(during, "hold a\nfree s\n");
    });
    q.status("hold", "verified", 2);
    q.status("late", "verified", 1);
    q.status("shared", "blocked", 0);
    q.status("free", "verified", 1);
    assert_eq!(q.calls(), "hold a\nfree s\nhold b\nlate b\n");
}

#[test]
fn concurrent_claims_project_group_spend_before_the_first_dispatch() {
    let q = Queue::new();
    let path = q.root().join("fleet.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["groups"]["a"]["slots"] = json!(2);
    pool["groups"]["a"]["limit"] = json!(1);
    fs::write(path, pool.to_string()).unwrap();
    q.add("high", &["a"], 2);
    q.add("low", &["a"], 1);
    q.json(&["work", "--jobs", "2"]);
    q.status("high", "verified", 1);
    q.status("low", "blocked", 0);
    assert_eq!(q.calls(), "high a\n");
}

#[test]
fn incompatible_jobs_alone_never_refresh_collectors() {
    let q = Queue::new();
    let path = q.root().join("fleet.json");
    let marker = q.root().join("collected");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["windows"] = json!({"week":{"kind":"observed","max_age_seconds":60,"limit":100}});
    pool["groups"]["s"]["windows"] = json!(["week"]);
    pool["groups"]["t"]["windows"] = json!(["week"]);
    pool["collectors"] = json!({"test":{"windows":["week"],
        "command":["python3","-I","-S","-c",r#"import json, sys, time
from pathlib import Path
Path(sys.argv[1]).touch()
now = int(time.time())
# Both readings refer to one period, including after the first local debit.
print(json.dumps(dict(version=1,observed_at=now,windows=dict(week=dict(remaining_bps=10000,reset_at=4102444800)))))
"#,marker]}});
    fs::write(&path, pool.to_string()).unwrap();
    q.add("quota", &["s"], 1);
    q.json(&["work", "--all-in"]);
    q.status("quota", "paused", 1);
    fs::remove_file(&marker).unwrap();
    let changed_mode = q.json(&["work", "--refresh"]);
    assert_eq!(changed_mode["skipped"]["quota"], "requires_original_mode");
    assert!(changed_mode["note"].is_null());
    assert!(!marker.exists());
    pool["groups"]["a"]["limit"] = json!(31);
    fs::write(path, pool.to_string()).unwrap();
    // An edit of the pool gives nobody more rights, and makes no other job of it.
    let changed_pool = q.json(&["work", "--refresh"]);
    assert_eq!(changed_pool["skipped"]["quota"], "requires_original_mode");
    let add = ["add", "quota/m.json", "--id", "quota", "--priority", "1"];
    assert_eq!(q.json(&add)["duplicate"], true);
    assert!(!marker.exists());
    q.add("fresh", &["t"], 0);
    q.json(&["work", "--all-in"]);
    assert!(marker.exists());
    q.status("fresh", "verified", 1);
    assert_eq!(q.calls(), "quota s\nfresh t\n");
}

// The first reading exhausts an account until the next second. Every
// subsequent attempt is logged, including malformed responses and failures.
fn metered(mode: &str) -> Queue {
    let q = Queue::new();
    let path = q.root().join("fleet.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["windows"] = json!({"short":{"kind":"observed","max_age_seconds":30,"limit":10}});
    pool["resources"]["t"]["windows"] = json!(["short"]);
    pool["collectors"] = json!({"test":{"windows":["short"],
        "command":["python3","-I","-S","-c",r#"import json, sys, time
from pathlib import Path
log, mode = Path(sys.argv[1]), sys.argv[2]
first = not log.exists() and mode != "funded"
# Avoid racing the next whole-second boundary while committing the reading.
fraction = time.time() % 1
if first and fraction > .75:
    time.sleep(1 - fraction)
at = int(time.time())
with log.open("a") as stream:
    print(at, file=stream)
if not first:
    log.with_name("polled").touch()
if not first and mode == "fail":
    sys.exit(2)
reset = at + 1 if first and mode != "distant" else at if mode == "stale" else at + 600
print(json.dumps(dict(version=1, observed_at=at, windows=dict(
    short=dict(remaining_bps=0 if first else 10000, reset_at=reset)))))
"#,q.root().join("polls"),mode]}});
    fs::write(path, pool.to_string()).unwrap();
    q
}

fn assert_one_refresh_at_reset(q: &Queue) {
    let times: Vec<u64> = fs::read_to_string(q.root().join("polls"))
        .unwrap()
        .lines()
        .map(|s| s.parse().unwrap())
        .collect();
    assert_eq!(times.len(), 2, "{times:?}");
    assert!(times[1] > times[0], "{times:?}");
}

#[test]
fn a_shift_starts_the_next_job_while_a_reading_is_renewed() {
    let q = metered("ok");
    let path = q.root().join("fleet.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let reset = SystemTime::now() + Duration::from_secs(600);
    let reset = reset.duration_since(UNIX_EPOCH).unwrap().as_secs();
    // The second reading ends only after the second job has begun.
    let command = r#"
import json, sys, time
from pathlib import Path
root, reset = Path(sys.argv[1]), int(sys.argv[2])
if (root / "read").exists():
    (root / "again").touch()
    deadline = time.monotonic() + 10
    while not (root / "two.started").exists():
        if time.monotonic() > deadline:
            (root / "held").touch()
            break
        time.sleep(0.02)
(root / "read").touch()
print(json.dumps(dict(version=1, observed_at=int(time.time()), windows=dict(
    short=dict(remaining_bps=9000, reset_at=reset)))))
"#;
    pool["collectors"] = json!({"slow":{"windows":["short"],
        "command":["python3","-I","-S","-c",command,q.root(),reset.to_string()]}});
    fs::write(path, pool.to_string()).unwrap();
    q.add("one", &["t"], 1);
    q.add("two", &["t"], 0);
    q.shift(
        &["--allow", "subscription", "--refresh", "--jobs", "1"],
        || q.wait("two.finished"),
    );
    assert_eq!(q.calls(), "one t\ntwo t\n");
    assert!(q.root().join("again").exists());
    assert!(!q.root().join("held").exists(), "the queue waited for it");
}

#[test]
fn a_fresh_reading_wakes_blocked_work_even_when_the_balance_is_unchanged() {
    let q = metered("funded");
    q.add("waiting", &["t"], 1);
    q.add("hold", &["a"], 0);
    fs::write(q.root().join("t.offline"), "").unwrap();
    thread::scope(|scope| {
        let consumer = scope.spawn(|| q.json(&["work", "--live", "--all-in", "--jobs", "1"]));
        q.wait("hold.started");
        q.status("waiting", "blocked", 0);
        fs::remove_file(q.root().join("t.offline")).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(q.root())
            .args(["--pool", "fleet.json", "usage", "--refresh"])
            .output()
            .unwrap();
        assert!(result.status.success());
        fs::write(q.root().join("release"), "").unwrap();
        assert_eq!(consumer.join().unwrap()["counts"]["verified"], 2);
    });
    assert_eq!(q.calls(), "hold a\nwaiting t\n");
}

#[test]
fn blocked_job_requires_a_fresh_observation_at_the_measured_reset() {
    let q = metered("ok");
    // The short window may already have rolled over when a slower source
    // returns. Only the short source needs a second call.
    let path = q.root().join("fleet.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let slow = q.root().join("weekly");
    pool["windows"]["week"] = json!({"kind":"observed","max_age_seconds":60,"limit":100});
    pool["groups"]["t"]["windows"] = json!(["week"]);
    pool["collectors"]["weekly"] = json!({"windows":["week"],
        "command":["python3","-I","-S","-c",r#"import json, sys, time
with open(sys.argv[1], "a") as stream:
    print("poll", file=stream)
time.sleep(1.4)
now = int(time.time())
print(json.dumps(dict(version=1,observed_at=now,windows=dict(
    week=dict(remaining_bps=10000,reset_at=now+600)))))
"#,slow]});
    fs::write(path, pool.to_string()).unwrap();
    q.add("ready", &["t"], 0);
    q.shift(&["--allow", "subscription", "--refresh"], || {
        q.wait("ready.finished");
    });
    assert_one_refresh_at_reset(&q);
    assert_eq!(fs::read_to_string(slow).unwrap(), "poll\n");
    q.status("ready", "verified", 1);
    assert_eq!(q.calls(), "ready t\n");
}

#[test]
fn paused_job_can_refresh_an_authorized_successor_while_the_original_group_cools() {
    let q = metered("ok");
    q.add("quota-switch", &["s", "t"], 0);
    q.shift(&["--all-in"], || q.wait("quota-switch.finished"));
    assert_one_refresh_at_reset(&q);
    q.status("quota-switch", "verified", 2);
    assert_eq!(q.calls(), "quota-switch s\nquota-switch t\n");
}

#[test]
fn failed_and_stale_reset_polls_block_without_repeated_calls() {
    thread::scope(|scope| {
        for mode in ["stale", "fail"] {
            scope.spawn(move || {
                let q = metered(mode);
                q.add("blocked", &["t"], 1);
                q.shift(&["--all-in"], || {
                    q.wait("polled");
                    // In a later second, a job with a lower priority shows
                    // that the queue has looked at the blocked one again.
                    thread::sleep(Duration::from_secs(1));
                    q.add("after", &["a"], 0);
                    q.wait("after.finished");
                });
                assert_one_refresh_at_reset(&q);
                q.status("blocked", "blocked", 0);
                assert_eq!(q.calls(), "after a\n");
            });
        }
    });
}

#[test]
fn a_later_collector_waits_until_a_slot_can_admit_its_job() {
    let q = metered("distant");
    q.add("hold", &["a"], 10);
    q.add("blocked", &["t"], 0);
    thread::scope(|scope| {
        let consumer = scope.spawn(|| q.json(&["work", "--jobs", "1", "--all-in"]));
        q.wait("hold.started");
        let early = q.root().join("polls").exists();
        fs::write(q.root().join("release"), "").unwrap();
        consumer.join().unwrap();
        assert!(
            !early,
            "polled a lower-priority job before the only slot opened"
        );
    });
    assert!(q.root().join("polls").exists());
    q.status("hold", "verified", 1);
    q.status("blocked", "blocked", 0);
}

#[test]
fn blocked_front_job_still_yields_to_the_next_metered_job() {
    let q = metered("funded");
    let path = q.root().join("fleet.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["resources"]["a"]["disabled"] = json!(true);
    fs::write(path, pool.to_string()).unwrap();
    q.add("disabled", &["a"], 10);
    q.add("ready", &["t"], 0);
    q.json(&["work", "--jobs", "1", "--all-in"]);
    q.status("disabled", "blocked", 0);
    q.status("ready", "verified", 1);
    assert_eq!(q.calls(), "ready t\n");
}

#[test]
fn local_only_jobs_skip_collectors_even_when_refreshing() {
    let q = metered("ok");
    q.add("local", &["a"], 0);
    q.json(&["work", "--all-in"]);
    q.add("ungranted", &["a", "t"], 0);
    q.json(&["work", "--refresh"]);
    let path = q.root().join(".spool/capacity.json");
    let mut ledger: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    ledger["cooldowns"] = json!({"t":4102444800_u64});
    fs::write(path, ledger.to_string()).unwrap();
    q.add("cooling", &["a", "t"], 0);
    q.json(&["work", "--all-in"]);
    assert_eq!(q.calls(), "local a\nungranted a\ncooling a\n");
    assert!(!q.root().join("polls").exists());
}

#[test]
fn held_verifier_failure_requires_explicit_retry_and_reuses_the_confirmed_reply() {
    let q = Queue::new();
    q.add("repair", &["a"], 0);
    let offline = q.root().join("offline");
    fs::write(&offline, "").unwrap();
    q.json(&["work"]);
    q.status("repair", "held", 1);
    fs::remove_file(offline).unwrap();
    q.json(&["work"]);
    q.status("repair", "held", 1);
    q.invoke(&["retry", "repair"], 0);
    q.json(&["work"]);
    q.status("repair", "verified", 1);
    let refused = q.command(&["retry", "repair"]).output().unwrap();
    assert_eq!(refused.status.code(), Some(2));
    let said = String::from_utf8(refused.stderr).unwrap();
    assert!(said.contains("one that has ended needs a new ID"), "{said}");
    assert_eq!(q.calls(), "repair a\n");
}

#[test]
fn known_quota_stops_can_handoff_or_pause_without_duplicate_spend() {
    let q = Queue::new();
    q.add("quota-route", &["s", "b"], 0);
    q.json(&["work", "--all-in"]);
    q.status("quota-route", "verified", 2);
    assert_eq!(q.calls(), "quota-route s\nquota-route b\n");
    let q = Queue::new();
    q.add("quota", &["s"], 1);
    q.add("independent", &["a"], 0);
    for _ in 0..2 {
        q.json(&["work", "--all-in", "--jobs", "1"]);
        q.status("quota", "paused", 1);
        q.status("independent", "verified", 1);
    }
    assert_eq!(
        q.json(&["work"])["skipped"]["quota"],
        "requires_original_mode"
    );
    assert_eq!(q.calls(), "quota s\nindependent a\n");
}

#[test]
fn a_job_for_which_every_plan_is_used_up_waits_for_room() {
    let q = Queue::new();
    q.edit_pool(|pool| {
        pool["windows"] = json!({"short":{"kind":"rolling","seconds":600,"limit":1}});
        pool["groups"]["a"]["windows"] = json!(["short"]);
        pool["groups"]["b"]["windows"] = json!(["short"]);
        pool["resources"]["off"] = pool["resources"]["b"].clone();
        pool["resources"]["off"]["disabled"] = json!(true);
        pool["actions"]["off"] = json!({"writer":"off"});
    });
    q.add("first", &["a"], 1);
    q.add("second", &["a", "b"], 0);
    q.json(&["work"]);
    let job = q.json(&["status", "second"]);
    // Before, it had said that no worker qualifies, as if nobody ever would.
    let said = (&job["status"], &job["reason"]);
    assert_eq!(said, (&json!("blocked"), &json!("waiting_for_capacity")));
    let why = job["why"].as_str().unwrap();
    assert!(
        why.contains("quota exhausted") && why.contains("starts over"),
        "{why}"
    );

    // One that is off or missing gets no room with time.
    q.add("nobody", &["off"], 0);
    q.json(&["work"]);
    assert_eq!(q.json(&["status", "nobody"])["reason"], "no_agent_allowed");
}

/// That one counts all that the account ever does, so time changes nothing about it.
#[test]
fn a_job_whose_account_has_used_its_limit_in_the_pool_says_to_raise_it() {
    let q = Queue::new();
    q.edit_pool(|pool| {
        pool["groups"]["a"]["limit"] = json!(1);
        pool["windows"] = json!({"short":{"kind":"rolling","seconds":600,"limit":1}});
        pool["groups"]["b"]["windows"] = json!(["short"]);
    });
    q.add("first", &["a"], 1);
    q.add("other", &["b"], 1);
    q.add("second", &["a"], 0);
    q.add("either", &["a", "b"], 0);
    q.json(&["work"]);
    let job = q.json(&["status", "second"]);
    let said = (&job["status"], &job["reason"]);
    assert_eq!(said, (&json!("blocked"), &json!("no_eligible_route")));
    let why = job["why"].as_str().unwrap();
    assert!(
        why.contains(
            "a: quota exhausted in a, a limit that does not start over; raise it in the pool"
        ),
        "{why}"
    );
    assert!(!why.contains("`spool usage`"), "{why}");
    // The other account is enough, and that one starts over.
    let job = q.json(&["status", "either"]);
    assert_eq!(job["reason"], "waiting_for_capacity", "{job}");

    q.edit_pool(|pool| pool["groups"]["a"]["limit"] = json!(3));
    q.json(&["work"]);
    q.status("second", "verified", 1);
}

/// Nobody worked on it, and it cost nothing.
#[test]
fn a_call_that_the_provider_refused_takes_nothing_of_the_budget() {
    let q = Queue::new();
    let path = q.root().join("fleet.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["windows"] = json!({"short":{"kind":"rolling","seconds":2,"limit":1}});
    pool["groups"]["s"]["windows"] = json!(["short"]);
    fs::write(path, pool.to_string()).unwrap();
    let add = |id: &str, workers: &[&str]| {
        q.define(id, workers);
        let file = q.root().join(id).join("m.json");
        let mut mission: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        mission["budget"] = json!(1);
        fs::write(file, mission.to_string()).unwrap();
        q.json(&["add", &format!("{id}/m.json"), "--id", id]);
    };
    // Somebody else gives the answer, or the same agent once its limit starts over.
    add("quota-other", &["s", "b"]);
    q.json(&["work", "--all-in"]);
    q.status("quota-other", "verified", 2);
    add("quota-same", &["s"]);
    q.shift(&["--all-in"], || q.wait("quota-same.finished"));
    q.status("quota-same", "verified", 2);
    assert_eq!(
        q.calls(),
        "quota-other s\nquota-other b\nquota-same s\nquota-same s\n"
    );
    // This agent worked until the limit. The next one starts over and could do the same.
    add("quota-worked", &["t", "b"]);
    q.json(&["work", "--all-in"]);
    q.status("quota-worked", "failed", 1);
    assert!(!q.calls().contains("quota-worked b"));
    // A call that broke off may have cost something.
    fs::write(q.root().join("a.breaks"), "").unwrap();
    add("breaks-off", &["a", "b"]);
    q.json(&["work", "--all-in"]);
    q.status("breaks-off", "held", 1);
    assert!(!q.calls().contains("breaks-off b"));
}

#[test]
fn timed_consumer_retries_at_the_rolling_reset_without_a_new_submission() {
    let q = Queue::new();
    let path = q.root().join("fleet.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["windows"] = json!({"short":{"kind":"rolling","seconds":2,"limit":1}});
    pool["groups"]["s"]["windows"] = json!(["short"]);
    fs::write(path, pool.to_string()).unwrap();
    q.add("quota-reset", &["s"], 1);
    q.shift(&["--all-in"], || q.wait("quota-reset.finished"));
    q.status("quota-reset", "verified", 2);
    assert_eq!(q.calls(), "quota-reset s\nquota-reset s\n");
}

#[test]
fn drain_rechecks_a_paused_handoff_after_a_concurrent_writer_frees_its_slot() {
    let q = Queue::new();
    q.add("hold", &["t"], 1);
    let result = thread::scope(|scope| {
        let drain = scope.spawn(|| q.json(&["work", "--all-in", "--jobs", "2"]));
        q.wait("hold.started");
        q.add("quota-switch", &["s", "t"], 0);
        q.wait("quota-switch.paused");
        // The worker marker alone does not show that the controller has
        // already tried to find a successor while the slot was occupied.
        let start = Instant::now();
        while q.json(&["status", "quota-switch"])["status"] != "paused" {
            assert!(start.elapsed() < Duration::from_secs(8));
            thread::sleep(Duration::from_millis(25));
        }
        fs::write(q.root().join("release"), "").unwrap();
        drain.join().unwrap()
    });
    q.status("hold", "verified", 1);
    q.status("quota-switch", "verified", 2);
    assert_eq!(result["finished"], 2);
    assert_eq!(result["units"], 3);
    assert_eq!(q.calls(), "hold t\nquota-switch s\nquota-switch t\n");
    assert_eq!(q.json(&["status", "quota-switch"])["handoffs"], 1);
    assert_eq!(q.json(&["work", "--all-in"])["finished"], 0);
    assert_eq!(q.calls(), "hold t\nquota-switch s\nquota-switch t\n");
}

#[test]
fn simultaneous_resumes_share_the_last_writers_probe_and_dispatch_slots() {
    let q = Queue::new();
    q.add("quota-first", &["s", "b"], 1);
    q.add("quota-second", &["t", "b"], 0);
    fs::write(q.root().join("b.offline"), "").unwrap();
    let shift = ["work", "--all-in", "--live", "--jobs", "2"];
    let paused = q.json(&shift);
    assert_eq!(paused["counts"]["paused"], 2);
    for job in q.all().as_array().unwrap() {
        assert_eq!(job["handoffs"], 0);
    }
    fs::remove_file(q.root().join("b.offline")).unwrap();
    fs::write(q.root().join("count-probes"), "").unwrap();
    let done = q.json(&shift);
    assert_eq!(done["counts"]["verified"], 2);
    assert_eq!(done["units"], 4);
    for job in q.all().as_array().unwrap() {
        assert_eq!(job["handoffs"], 1);
        assert_eq!(job["writer"], "b");
    }
    assert_eq!(
        fs::read_to_string(q.root().join("probes")).unwrap(),
        "b\nb\n"
    );
    assert_eq!(q.calls().lines().count(), 4);
}

#[test]
fn two_paused_jobs_cannot_keep_a_single_drain_alive_by_waking_each_other() {
    for slots in ["1", "2"] {
        let q = Queue::new();
        q.add("quota-first", &["s"], 1);
        q.add("quota-second", &["t"], 0);
        let mut child = q
            .command(&["work", "--all-in", "--jobs", slots])
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let start = Instant::now();
        loop {
            if let Some(exit) = child.try_wait().unwrap() {
                assert!(exit.success());
                break;
            }
            if start.elapsed() > Duration::from_secs(10) {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("single drain remained active with only paused jobs");
            }
            thread::sleep(Duration::from_millis(25));
        }
        q.status("quota-first", "paused", 1);
        q.status("quota-second", "paused", 1);
        let calls = q.calls();
        let mut lines: Vec<_> = calls.lines().collect();
        lines.sort();
        assert_eq!(lines, ["quota-first s", "quota-second t"]);
    }
}

#[test]
fn terminal_and_uncertain_outcomes_are_never_dispatched_again() {
    let q = Queue::new();
    q.add("lost", &["b"], 3);
    q.add("bad", &["a"], 2);
    q.add("clean", &["a"], 1);
    for _ in 0..2 {
        q.json(&["work", "--jobs", "1"]);
        q.status("lost", "uncertain", 1);
        q.status("bad", "failed", 1);
        q.status("clean", "already_passing", 0);
    }
    let more = |id: &str| q.json(&["status", id])["more"].clone();
    assert_eq!(
        (more("bad"), more("clean")),
        (json!("spool trace q-bad"), Value::Null)
    );
    q.invoke(&["retry", "lost"], 2);
    q.invoke(&["cancel", "lost"], 2);
    // This agent stopped before the first shift ended.
    let settled = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(q.root())
        .args([
            "--pool",
            "fleet.json",
            "settle",
            "q-lost",
            "--workers-stopped",
        ])
        .output()
        .unwrap();
    assert!(settled.status.success());
    q.status("lost", "abandoned", 1);
    q.json(&["work"]);
    assert_eq!(q.calls(), "lost b\nbad a\n");
}

#[test]
fn uncertain_handoff_preserves_the_last_reply_and_charge_through_settlement() {
    let q = Queue::new();
    q.define("study-loss", &["a", "b"]);
    let path = q.root().join("study-loss/m.json");
    let mut mission: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    mission["budget"] = json!(2);
    mission["attempts"] = json!(2);
    fs::write(path, mission.to_string()).unwrap();
    q.json(&["add", "study-loss/m.json", "--id", "study-loss"]);
    let work = ["work", "--all-in", "--learn"];
    let running = thread::scope(|scope| {
        let drain = scope.spawn(|| q.json(&work));
        q.wait("backup.started");
        let running = q.json(&["status", "study-loss"]);
        fs::write(q.root().join("release"), "").unwrap();
        drain.join().unwrap();
        running
    });
    let listed = q.all()[0].clone();
    let raw = |args: &[&str], code| {
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(q.root())
            .args(["--pool", "fleet.json"])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        assert!(!String::from_utf8_lossy(&out.stdout).contains("PRIVATE_"));
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let held = q.json(&["status", "study-loss"]);
    let run = raw(&["status", "q-study-loss"], 1);
    let receipt = q.root().join(".spool/queue/jobs/study-loss/receipt.json");
    let stored: Value = serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
    assert_eq!(stored["status"], "uncertain");
    assert_eq!(held["reason"], "unconfirmed_dispatch");
    assert_eq!(held["stage"], "terminal");
    assert_eq!(held["status"], "uncertain");
    assert_eq!(held["pending"], true);
    q.invoke(&["retry", "study-loss"], 2);
    assert_eq!(q.json(&work)["finished"], 0);
    // The synthetic backup has exited. Settlement retains both debits.
    raw(&["settle", "q-study-loss", "--workers-stopped"], 0);
    let settled = q.json(&["status", "study-loss"]);
    let final_run = raw(&["status", "q-study-loss"], 1);
    // Older consumers left these fields empty on uncertain receipts. Even
    // after settlement, the bound run still has the confirmed reply.
    let mut legacy: Value = serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
    legacy["writer"] = Value::Null;
    legacy["handoffs"] = json!(0);
    fs::write(&receipt, legacy.to_string()).unwrap();
    let recovered = q.json(&["status", "study-loss"]);
    for row in [&settled, &recovered, &final_run] {
        assert_eq!(row["status"], "abandoned");
        assert_eq!(row["pending"], false);
    }
    assert_eq!(q.json(&work)["finished"], 0);
    assert_eq!(q.calls(), "study-loss a\nstudy-loss b\n");
    assert_eq!(raw(&["usage"], 0)["spent"], json!({"a":1,"b":1}));
    assert_eq!(running["status"], "running");
    assert_eq!(running["pending"], true);
    for row in [
        &run, &held, &stored, &listed, &final_run, &settled, &recovered, &running,
    ] {
        assert_eq!(row["units"], 2, "{row}");
        assert_eq!(row["handoffs"], 1, "{row}");
        assert_eq!(row["writer"], "a", "{row}");
    }
}

#[test]
fn a_job_whose_call_broke_off_goes_on_once_the_agent_must_have_ended() {
    let q = Queue::new();
    q.add("lost", &["a", "b"], 0);
    let work = ["work", "--all-in"];
    let before = Instant::now();
    q.json(&work);
    let job = q.json(&["status", "lost"]);
    assert_eq!(
        (&job["status"], &job["units"]),
        (&json!("uncertain"), &json!(1))
    );
    // The time of the mission and a minute, from when the call began.
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let left = job["until"].as_u64().unwrap() - now.as_secs();
    assert!(
        left <= 80 && left + before.elapsed().as_secs() >= 79,
        "{left}"
    );
    assert_eq!(q.json(&["status"])["jobs"][0]["until"], job["until"]);
    // Until then neither the job nor the units of its call go to anyone else.
    q.note("lost", "PRIVATE_NOTE", 0);
    assert_eq!(q.json(&work)["finished"], 0);
    assert_eq!(q.calls(), "lost a\n");

    q.time_is_up("lost");
    assert_eq!(q.json(&["status", "lost"])["pending"], false);
    fs::write(q.root().join("found"), "").unwrap();
    q.json(&work);
    // Another agent is asked first, and hears the note. Both calls count.
    q.status("lost", "verified", 2);
    assert_eq!(q.calls(), "lost a\nlost b\n");
    assert!(q.goals()[1].2.contains("PRIVATE_NOTE"));
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(q.root())
        .args(["--pool", "fleet.json", "analytics"])
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let total = &report["workload"];
    assert_eq!((&total["calls"], &total["units"]), (&json!(2), &json!(2)));
    assert_eq!(
        (&total["uncertain"], &total["verified"]),
        (&json!(1), &json!(1))
    );
}

#[test]
fn a_call_may_take_much_longer_than_usual_for_its_worker_and_no_more() {
    let q = Queue::new();
    let at = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let mut results = String::new();
    for (family, worker, ms, jobs) in [
        ("repair", "a", 46_000, 30),
        // This one is slow, and usually so.
        ("repair", "b", 650_000, 30),
        // It is known only by jobs of a like kind.
        ("repair-py", "s", 200_000, 5),
        // Too few to tell, and another kind of job.
        ("repair", "t", 1_000, 4),
        ("review", "t", 1_000, 30),
    ] {
        for n in 0..jobs {
            let row = json!({"job":format!("{family}-{worker}-{n}"),"family":family,"ms":ms,
                "way":format!("{worker} model high"),"at":at.as_secs(),"passed":true});
            results += &format!("{row}\n");
        }
    }
    for id in ["a", "b", "s", "t"] {
        q.define(id, &[id]);
        let path = q.root().join(id).join("m.json");
        let mut m: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        m["timeout_ms"] = json!(3_600_000);
        fs::write(path, m.to_string()).unwrap();
        q.json(&["add", &format!("{id}/m.json"), "--id", id]);
    }
    fs::write(q.root().join(".spool/queue/results.jsonl"), results).unwrap();
    q.json(&["work", "--allow", "subscription"]);
    let limit = |id: &str| fs::read_to_string(q.root().join(format!("{id}.limit"))).unwrap();
    assert_eq!(limit("a"), "600000");
    assert_eq!(limit("b"), "3250000");
    assert_eq!(limit("s"), "1000000");
    assert_eq!(limit("t"), "3600000");
}

#[test]
fn a_worker_whose_calls_only_break_off_rests_until_one_probe_succeeds() {
    let q = Queue::new();
    let path = q.root().join(".spool/capacity.json");
    let ledger = || -> Value { serde_json::from_slice(&fs::read(&path).unwrap()).unwrap() };
    fs::write(q.root().join("b.breaks"), "").unwrap();
    for n in 1..=3 {
        for worker in ["b", "a"] {
            q.add(&format!("{worker}{n}"), &[worker], 0);
            q.json(&["work"]);
        }
    }
    assert_eq!(ledger()["rests"]["b"]["calls"], 3);
    // It gets nothing more, and the others go on.
    q.add("next", &["b"], 0);
    q.add("either", &["a", "b"], 0);
    q.json(&["work"]);
    q.status("next", "blocked", 0);
    q.status("either", "verified", 1);
    let next = q.json(&["status", "next"]);
    let why = next["why"].to_string();
    let told = why.contains("b rests until") && why.contains("its last 3 calls broke off");
    assert!(told, "{why}");
    assert_eq!(next["reason"], "waiting_for_capacity", "{next}");
    assert!(why.contains("starts over"), "{why}");
    assert!(!q.root().join("b.probed").exists());
    let calls = q.calls();
    let expire = || {
        let mut over = ledger();
        over["rests"]["b"]["until"] = json!(1);
        fs::write(&path, over.to_string()).unwrap();
    };
    q.add("later", &["b"], 0);
    fs::write(q.root().join("b.offline"), "").unwrap();
    expire();
    q.json(&["work", "--jobs", "2"]);
    q.status("next", "blocked", 0);
    q.status("later", "blocked", 0);
    assert_eq!(q.calls(), calls);
    assert_eq!(ledger()["rests"]["b"]["seconds"], 1200);
    assert_eq!(
        fs::read_to_string(q.root().join("offline-probes")).unwrap(),
        "b\n"
    );
    fs::remove_file(q.root().join("b.breaks")).unwrap();
    fs::remove_file(q.root().join("b.offline")).unwrap();
    fs::write(q.root().join("count-probes"), "").unwrap();
    q.json(&["work"]);
    assert!(!q.root().join("probes").exists());
    assert_eq!(q.calls(), calls);
    expire();
    q.json(&["work", "--jobs", "2"]);
    q.status("next", "verified", 1);
    q.status("later", "verified", 1);
    assert_eq!(fs::read_to_string(q.root().join("probes")).unwrap(), "b\n");
    assert_eq!(ledger()["rests"], Value::Null);
}

#[test]
fn a_worker_without_a_probe_is_tried_by_the_next_job_after_its_rest() {
    let q = Queue::new();
    let fleet = q.root().join("fleet.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&fleet).unwrap()).unwrap();
    pool["resources"]["b"]["probe"] = json!(false);
    fs::write(&fleet, pool.to_string()).unwrap();
    let path = q.root().join(".spool/capacity.json");
    let ledger = || -> Value { serde_json::from_slice(&fs::read(&path).unwrap()).unwrap() };
    fs::write(q.root().join("b.breaks"), "").unwrap();
    for n in 1..=3 {
        for worker in ["b", "a"] {
            q.add(&format!("{worker}{n}"), &[worker], 0);
            q.json(&["work"]);
        }
    }
    q.add("next", &["b"], 0);
    q.json(&["work"]);
    q.status("next", "blocked", 0);
    let expire = || {
        let mut over = ledger();
        over["rests"]["b"]["until"] = json!(1);
        fs::write(&path, over.to_string()).unwrap();
    };
    // One call shows that it still breaks off, so it rests twice as long.
    let calls = || q.calls().matches(" b\n").count();
    expire();
    q.json(&["work"]);
    assert_eq!(
        (calls(), &ledger()["rests"]["b"]["seconds"]),
        (4, &json!(1200))
    );
    fs::remove_file(q.root().join("b.breaks")).unwrap();
    q.json(&["work"]);
    assert_eq!(calls(), 4);
    expire();
    q.json(&["work"]);
    q.status("next", "verified", 1);
    assert_eq!(ledger()["rests"], Value::Null);
}

#[test]
fn a_crashed_agent_passes_its_job_on_in_the_same_attempt_or_holds_it() {
    for workers in [&["a", "b"][..], &["a"]] {
        let q = Queue::new();
        q.define("crash", workers);
        let path = q.root().join("crash/m.json");
        let mut m: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        m["attempts"] = json!(1);
        fs::write(path, m.to_string()).unwrap();
        q.json(&["add", "crash/m.json", "--id", "crash"]);
        q.json(&["work", "--all-in"]);
        if workers.len() == 2 {
            q.status("crash", "verified", 2);
            assert_eq!(q.calls(), "crash a\ncrash b\n");
        } else {
            q.status("crash", "held", 1);
            assert_eq!(q.calls(), "crash a\n");
        }
        let events = q.events("crash");
        let ended = |e: &&Value| e["event"] == "worker_stopped";
        let why = &events.iter().find(ended).unwrap()["detail"]["why"];
        assert_eq!(why, "exit code 4");
    }
}

#[test]
fn after_a_shift_died_in_a_call_the_next_one_waits_for_the_agent_to_end() {
    let q = Queue::new();
    q.add("interrupted", &["a"], 1);
    let mut process = q.command(&["work"]).stdout(Stdio::null()).spawn().unwrap();
    q.wait("interrupted.started");
    process.kill().unwrap();
    process.wait().unwrap();
    assert_eq!(q.json(&["work"])["finished"], 0);
    q.status("interrupted", "uncertain", 1);
    // The agent answers nobody, and the job begins again as soon as it is gone.
    fs::write(q.root().join("release"), "").unwrap();
    q.wait("interrupted.finished");
    let start = Instant::now();
    while q.json(&["work"])["finished"] == 0 {
        assert!(start.elapsed() < Duration::from_secs(12));
        thread::sleep(Duration::from_millis(50));
    }
    q.status("interrupted", "verified", 2);
    assert_eq!(q.calls(), "interrupted a\ninterrupted a\n");
}

/// An agent that hangs, and whose shift was killed. Nobody waits for it any more.
#[cfg(unix)]
#[test]
fn what_goes_on_beyond_its_time_ends_before_somebody_else_begins_the_same_job() {
    let runs = |id: &str| {
        let state = Command::new("ps").args(["-o", "stat=", "-p", id]).output();
        let state = String::from_utf8(state.unwrap().stdout).unwrap();
        !state.is_empty() && !state.starts_with('Z')
    };
    for known in [true, false] {
        let q = Queue::new();
        q.add("hold", &["a"], 0);
        q.dies("hold", &[]);
        let steps = fs::read_dir(q.root().join(".spool/runs/q-hold/steps")).unwrap();
        let mut steps = steps.map(|item| item.unwrap().path());
        let note = steps.find(|path| path.extension().is_some_and(|e| e == "group"));
        let note = note.unwrap();
        let mark = fs::read_to_string(&note).unwrap();
        let (id, _) = mark.split_once(' ').unwrap();
        if !known {
            // Without the time when it began, it could be a program of somebody else.
            fs::write(&note, id).unwrap();
        }
        assert!(runs(id));
        q.time_is_up("hold");
        q.shift(&[], || {
            q.until("the next call", || q.calls().lines().count() == 2);
            assert_eq!(runs(id), !known);
            fs::write(q.root().join("release"), "").unwrap();
            q.wait("hold.finished");
        });
        q.status("hold", "verified", 2);
    }
}

#[test]
fn a_job_whose_shift_died_before_its_first_call_can_be_cancelled() {
    let q = Queue::new();
    q.add("taken", &["a"], 0);
    let path = q.root().join(".spool/queue/jobs/taken/receipt.json");
    let mut receipt: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    receipt["status"] = json!("running");
    fs::write(&path, receipt.to_string()).unwrap();
    q.status("taken", "interrupted", 0);
    // Whoever has it now decides.
    let shift = fs::File::create(q.root().join(".spool/queue/worker.lock")).unwrap();
    shift.lock().unwrap();
    assert!(q.json(&["cancel", "taken"])["cancels"].is_string());
    drop(shift);
    q.invoke(&["cancel", "taken"], 0);
    q.status("taken", "cancelled", 0);
    q.json(&["work"]);
    assert!(q.calls().is_empty());
}

#[test]
fn a_verified_change_whose_shift_died_before_the_receipt_is_not_cancelled() {
    let q = Queue::new();
    q.add("done", &["a"], 0);
    q.json(&["work"]);
    q.status("done", "verified", 1);
    let path = q.root().join(".spool/queue/jobs/done/receipt.json");
    let mut receipt: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    receipt["status"] = json!("running");
    receipt["units"] = json!(0);
    receipt["candidate_sha256"] = Value::Null;
    fs::write(&path, receipt.to_string()).unwrap();
    q.restore_active_marker("done");
    q.invoke(&["cancel", "done"], 2);
    // The next shift records the result without another call.
    q.json(&["work"]);
    q.status("done", "verified", 1);
    q.invoke(&["patch", "done"], 0);
    assert_eq!(q.calls(), "done a\n");
}

#[test]
fn a_run_that_ended_before_its_receipt_keeps_its_outcome() {
    for (id, status, units) in [("bad", "failed", 1), ("clean", "already_passing", 0)] {
        let q = Queue::new();
        q.add(id, &["a"], 0);
        q.json(&["work"]);
        q.status(id, status, units);
        let calls = q.calls();
        let path = q
            .root()
            .join(format!(".spool/queue/jobs/{id}/receipt.json"));
        let mut receipt: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        receipt["status"] = json!("running");
        receipt["units"] = json!(0);
        fs::write(&path, receipt.to_string()).unwrap();
        q.restore_active_marker(id);
        q.invoke(&["cancel", id], 2);
        // The next shift records the result without another call.
        q.json(&["work"]);
        q.status(id, status, units);
        assert_eq!(q.calls(), calls);
    }
}

#[test]
fn a_job_of_a_dead_shift_can_be_dropped_as_soon_as_its_agent_has_ended() {
    let q = Queue::new();
    q.add("interrupted", &["a"], 1);
    q.dies("interrupted", &[]);
    q.status("interrupted", "uncertain", 1);
    assert_eq!(q.run_state("interrupted"), "uncertain");
    q.invoke(&["cancel", "interrupted"], 2);
    // An older version may have put it on hold meanwhile. That says more.
    let receipt = q.root().join(".spool/queue/jobs/interrupted/receipt.json");
    let left = fs::read_to_string(&receipt).unwrap();
    let mut held: Value = serde_json::from_str(&left).unwrap();
    held["status"] = json!("held");
    held["reason"] = json!("input_changed");
    fs::write(&receipt, held.to_string()).unwrap();
    let seen = q.json(&["status", "interrupted"]);
    assert_eq!(
        (&seen["status"], &seen["units"]),
        (&json!("held"), &json!(1))
    );
    fs::write(&receipt, left).unwrap();

    q.ends("interrupted");
    // No other shift has looked at it since. It is no more trouble than before.
    q.status("interrupted", "uncertain", 1);
    assert_eq!(q.run_state("interrupted"), "uncertain");
    q.json(&["cancel", "interrupted"]);
    q.status("interrupted", "cancelled", 1);
    assert_eq!(q.run_state("interrupted"), "abandoned");
    assert_eq!(q.json(&["work"])["finished"], 0);
    assert_eq!(q.calls(), "interrupted a\n");
}

/// Its shift was killed between the two files that say so, the run and the receipt.
#[test]
fn a_cancelled_job_whose_shift_died_before_the_receipt_says_that_it_was_cancelled() {
    let q = Queue::new();
    q.add("hold", &["a"], 0);
    q.dies("hold", &[]);
    q.ends("hold");
    q.json(&["add", "hold/m.json", "--id", "behind", "--after", "hold"]);
    let receipt = q.root().join(".spool/queue/jobs/hold/receipt.json");
    let before = fs::read(&receipt).unwrap();
    q.json(&["cancel", "hold"]);
    assert_eq!(q.run_state("hold"), "abandoned");
    fs::write(&receipt, before).unwrap();
    fs::write(receipt.with_file_name("cancel"), "").unwrap();
    q.restore_active_marker("hold");

    let told = || {
        q.status("hold", "cancelled", 1);
        assert_eq!(q.json(&["status"])["counts"]["cancelled"], 1);
        assert_eq!(q.json(&["status", "--all"])["counts"]["cancelled"], 1);
    };
    told();
    q.json(&["work"]);
    told();
    let why = q.json(&["status", "behind"])["why"].take();
    let why = why.as_str().unwrap();
    assert!(
        why.starts_with("It waits for hold, which was cancelled."),
        "{why}"
    );
    assert_eq!(q.calls(), "hold a\n");
}

#[test]
fn a_shift_puts_down_what_another_one_began_with_other_options() {
    let q = Queue::new();
    q.add("interrupted", &["a"], 1);
    q.dies("interrupted", &["--live"]);
    q.ends("interrupted");
    let report = q.json(&["work"]);
    let why = "requires_original_mode";
    assert_eq!(report["skipped"]["interrupted"], why);
    let job = q.json(&["status", "interrupted"]);
    assert_eq!(
        (&job["status"], &job["reason"]),
        (&json!("paused"), &json!(why))
    );
    assert_eq!(job["units"], 1);
    q.json(&["work", "--live"]);
    q.status("interrupted", "verified", 2);
    // The inbox names the command, with each permission that the first shift had.
    let q = Queue::new();
    q.add("interrupted", &["a"], 1);
    q.dies("interrupted", &["--live", "--allow", "subscription,credit"]);
    q.ends("interrupted");
    q.json(&["work"]);
    let mut inbox = Command::new(env!("CARGO_BIN_EXE_spool"));
    inbox
        .current_dir(q.root())
        .args(["--pool", "fleet.json", "inbox"]);
    let inbox: Value = serde_json::from_slice(&inbox.output().unwrap().stdout).unwrap();
    let entries = inbox["entries"].as_array().unwrap();
    let entry = entries.iter().find(|e| e["kind"] == "mode").unwrap();
    assert_eq!(
        entry["answers"][0]["run"],
        json!(["queue", "work", "--live", "--allow", "credit,subscription"]),
        "{entry:#}"
    );
}

#[test]
fn a_job_whose_project_has_another_name_now_says_what_to_do() {
    let q = Queue::new();
    q.define("moved", &["a"]);
    let folder = q.root().join("moved");
    fs::create_dir(folder.join("tools")).unwrap();
    fs::write(folder.join("tools/check.py"), "").unwrap();
    let file = folder.join("m.json");
    let mut mission: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    mission["verify_files"] = json!(["tools/check.py"]);
    fs::write(&file, mission.to_string()).unwrap();
    let added = q.json(&["add", "moved/m.json", "--id", "moved"]);
    // The command is for the pool that was named.
    let next = "`spool --pool fleet.json queue work --all-in --live` starts a shift.";
    assert_eq!(added["summary"], format!("moved is in the queue. {next}"));

    let other = q.root().join("other");
    fs::rename(&folder, &other).unwrap();
    q.json(&["work"]);
    q.status("moved", "held", 0);
    let why = q.json(&["status", "moved"])["why"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        why.starts_with("The folder of a file that its check reads is not there."),
        "{why}"
    );
    let out = q.command(&["describe", "moved"]).output().unwrap();
    let said = String::from_utf8(out.stderr).unwrap();
    let gone = "/moved is not there. If it has another name now";
    assert!(
        said.contains(gone) && said.contains("cancel this job and add it again"),
        "{said}"
    );
    fs::rename(&other, &folder).unwrap();
    q.json(&["retry", "moved"]);
    q.json(&["work"]);
    q.status("moved", "verified", 1);
}

#[test]
fn a_job_on_hold_keeps_the_cost_of_its_broken_off_call() {
    let q = Queue::new();
    q.add("interrupted", &["a"], 1);
    q.dies("interrupted", &[]);
    q.ends("interrupted");
    let source = ".spool/queue/jobs/interrupted/source/code";
    fs::write(q.root().join(source), "PRIVATE_CHANGE\n").unwrap();
    q.json(&["work"]);
    q.status("interrupted", "held", 1);
    let reason = &q.json(&["status", "interrupted"])["reason"];
    assert_eq!(reason, "input_changed");
}

#[cfg(unix)]
#[test]
fn the_cross_host_rehearsal_counts_effects_and_reconciles_missing_receipts() {
    let run = |extra: &[&str]| {
        let output = Command::new("python3")
            .args([
                "-B",
                "bench/cross_host_standby.py",
                "--spool",
                env!("CARGO_BIN_EXE_spool"),
            ])
            .args(extra)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let control = run(&["--control"]);
    assert_eq!(control["duplicate_effects"], 2);
    assert_eq!(control["effects"]["done"], 2);
    assert_eq!(control["effects"]["interrupted"], 2);
    let fenced = run(&[]);
    assert_eq!(fenced["duplicate_effects"], 0);
    assert_eq!(
        fenced["effects"],
        json!({"done":1,"interrupted":1,"standby":1,"returned":1})
    );
    assert_eq!(
        fenced["receipts"],
        json!({
            "done":{"epoch":1,"status":"verified"},
            "interrupted":{"epoch":1,"status":"uncertain"},
            "standby":{"epoch":2,"status":"verified"},
            "returned":{"epoch":3,"status":"verified"}
        })
    );
}

#[cfg(unix)]
#[test]
fn the_standby_clock_counts_dispatches_and_keeps_the_interrupted_call_visible() {
    let report = Command::new("python3")
        .args([
            "-B",
            "bench/standby.py",
            "--spool",
            env!("CARGO_BIN_EXE_spool"),
        ])
        .output()
        .unwrap();
    assert!(
        report.status.success(),
        "{}",
        String::from_utf8_lossy(&report.stderr)
    );
    let report: Value = serde_json::from_slice(&report.stdout).unwrap();
    assert_eq!(report["target_seconds"], 30);
    assert_eq!(report["mode"], "local_rehearsal");
    assert_eq!(report["missing_jobs"], json!([]));
    assert_eq!(report["duplicate_dispatches"], 0);
    assert_eq!(report["unfinished_jobs"], json!(["interrupted"]));
    assert_eq!(report["completed_local_rehearsal"], false);
    assert_eq!(
        report["jobs"]["interrupted"],
        json!({"status":"uncertain","dispatches":1,"writers":["primary"],"pending":true})
    );
    for (job, writer) in [("standby", "reserve"), ("returned", "primary")] {
        assert_eq!(
            report["jobs"][job],
            json!({"status":"verified","dispatches":1,"writers":[writer],"pending":false})
        );
    }
    for phase in ["failover_seconds", "handback_seconds"] {
        assert!(report[phase].as_f64().is_some_and(|time| time >= 0.0));
    }
}

#[test]
fn standby_review_incompatible_primary_leaves_the_standby_in_charge() {
    let q = Queue::new();
    q.add_retry();
    fs::write(q.root().join("gate-worker"), "").unwrap();
    let mut standby = q
        .command(&["work", "--coordinator", "standby", "--for-seconds", "20"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    q.wait("checkpoint-retry.started");
    let log = q.root().join("waiting");
    let mut primary = q
        .command(&["work", "--coordinator", "primary", "--learn"])
        .stdout(Stdio::null())
        .stderr(fs::File::create(&log).unwrap())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while !fs::read_to_string(&log)
        .unwrap()
        .contains("Waiting for the queue coordinator.")
    {
        assert!(start.elapsed() < Duration::from_secs(10));
        thread::sleep(Duration::from_millis(20));
    }
    fs::write(q.root().join("release"), "").unwrap();
    q.wait("checkpoint-retry.finished");
    assert!(standby.try_wait().unwrap().is_none());
    assert!(primary.try_wait().unwrap().is_none());
    q.json(&["stop"]);
    assert!(standby.wait().unwrap().success());
    assert!(primary.wait().unwrap().success());
    q.status("checkpoint-retry", "verified", 2);
}

#[test]
fn the_standby_waits_for_the_lease_and_hands_back_at_a_checkpoint() {
    let q = Queue::new();
    q.edit_pool(|pool| pool["groups"]["a"]["slots"] = json!(2));
    q.add("interrupted", &["a"], 9);
    q.add("hold", &["b"], 1);
    let start = |role: &str, seconds: &str| {
        let log = q.root().join(format!("{role}.stderr"));
        let process = q
            .command(&[
                "work",
                "--jobs",
                "1",
                "--coordinator",
                role,
                "--for-seconds",
                seconds,
            ])
            .stdout(Stdio::null())
            .stderr(fs::File::create(&log).unwrap())
            .spawn()
            .unwrap();
        (process, log)
    };
    let busy = || {
        let out = q.command(&["work"]).output().unwrap();
        assert!(!out.status.success());
        assert!(
            // It says what works here, and how to end that.
            ["a shift works on this queue already", "spool queue stop"]
                .iter()
                .all(|says| String::from_utf8_lossy(&out.stderr).contains(says))
        );
        assert_eq!(q.json(&["status"])["consumer_active"], true);
    };

    let (mut primary, _) = start("primary", "0");
    q.wait("interrupted.started");
    let (mut standby, standby_log) = start("standby", "30");
    let began = Instant::now();
    while !fs::read_to_string(&standby_log)
        .unwrap()
        .contains("Waiting for the queue coordinator.")
    {
        assert!(standby.try_wait().unwrap().is_none());
        assert!(began.elapsed() < Duration::from_secs(10));
        thread::sleep(Duration::from_millis(20));
    }
    busy();
    assert_eq!(q.calls(), "interrupted a\n");
    primary.kill().unwrap();
    primary.wait().unwrap();

    q.wait("hold.started");
    q.add("returned", &["a"], 1);
    let (mut returned, _) = start("primary", "0");
    q.wait(".spool/queue/stop");
    let stop: Value =
        serde_json::from_slice(&fs::read(q.root().join(".spool/queue/stop")).unwrap()).unwrap();
    assert_eq!(stop["checkpoint"], true);
    busy();
    assert!(standby.try_wait().unwrap().is_none());
    assert!(returned.try_wait().unwrap().is_none());
    assert_eq!(q.calls(), "interrupted a\nhold b\n");

    fs::write(q.root().join("release-hold"), "").unwrap();
    assert!(standby.wait().unwrap().success());
    assert!(returned.wait().unwrap().success());
    assert_eq!(q.json(&["status"])["consumer_active"], false);
    assert_eq!(q.calls(), "interrupted a\nhold b\nreturned a\n");
    assert!(q.root().join("hold.finished").exists());
    assert_eq!(q.json(&["status", "interrupted"])["pending"], true);
    fs::write(q.root().join("release"), "").unwrap();
    for (job, worker) in [("interrupted", "a"), ("hold", "b"), ("returned", "a")] {
        let events = q.events(job);
        let dispatches: Vec<_> = events.iter().filter(|e| e["event"] == "dispatch").collect();
        assert_eq!(dispatches.len(), 1, "{job}");
        assert_eq!(dispatches[0]["detail"]["workers"], json!([worker]));
    }
}

#[test]
fn a_resuming_coordinator_reports_finished_jobs_when_stopped_during_an_update() {
    let q = Queue::new();
    q.add("before", &["a"], 1);
    let before = q.json(&["work", "--coordinator", "standby"]);
    assert_eq!(before["finished"], 1);
    let finished = before["finished"].to_string();
    q.add("after", &["a"], 1);
    let stop = q.json(&["stop"]);
    assert_eq!(stop["discovery_generation"], 1);
    let resumed = q.json(&[
        "work",
        "--coordinator",
        "standby",
        "--stops-before",
        "0",
        "--finished-before",
        &finished,
    ]);
    assert_eq!(resumed["status"], "stopped");
    assert_eq!(resumed["finished"], before["finished"]);
    q.status("after", "queued", 0);
}

#[test]
fn standby_review_dead_primary_does_not_stop_the_standby() {
    let q = Queue::new();
    q.add_retry();
    q.add("hold", &["b"], 1);
    fs::write(q.root().join("gate-worker"), "").unwrap();
    let mut standby = q
        .command(&["work", "--coordinator", "standby", "--for-seconds", "20"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    q.wait("hold.started");
    q.wait("checkpoint-retry.started");
    let mut primary = q
        .command(&["work", "--coordinator", "primary"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    q.wait(".spool/queue/stop");
    fs::write(q.root().join("release-checkpoint-retry"), "").unwrap();
    let start = Instant::now();
    while q.json(&["status", "checkpoint-retry"])["status"] != "paused" {
        assert!(start.elapsed() < Duration::from_secs(10));
        thread::sleep(Duration::from_millis(20));
    }
    primary.kill().unwrap();
    primary.wait().unwrap();
    fs::write(q.root().join("release-hold"), "").unwrap();
    q.wait("checkpoint-retry.finished");
    assert!(standby.try_wait().unwrap().is_none());
    q.json(&["stop"]);
    assert!(standby.wait().unwrap().success());
    q.status("checkpoint-retry", "verified", 2);
    assert_eq!(q.calls().matches("checkpoint-retry a\n").count(), 2);
}

#[test]
fn a_shift_that_died_in_a_call_leaves_the_reservation_and_its_run_can_be_settled() {
    let q = Queue::new();
    q.add("interrupted", &["a"], 1);
    let mut process = q.command(&["work"]).stdout(Stdio::null()).spawn().unwrap();
    q.wait("interrupted.started");
    let during = q.json(&["status"]);
    process.kill().unwrap();
    process.wait().unwrap();
    assert_eq!(during["consumer_active"], true);
    assert_eq!(q.json(&["status"])["consumer_active"], false);
    // Repeating the submission must not report the lost call as running.
    let again = q.json(&[
        "add",
        "interrupted/m.json",
        "--id",
        "interrupted",
        "--priority",
        "1",
    ]);
    assert_eq!(again["duplicate"], true);
    assert_eq!(again["status"], "uncertain", "{again}");
    assert_eq!(again["pending"], true);
    assert_eq!(again["units"], 1);
    q.invoke(&["cancel", "interrupted"], 2);
    q.add("recovery", &["b"], 0);
    q.json(&["work"]);
    q.status("interrupted", "uncertain", 1);
    q.status("recovery", "verified", 1);
    assert_eq!(q.calls(), "interrupted a\nrecovery b\n");
    let ledger: Value =
        serde_json::from_slice(&fs::read(q.root().join(".spool/capacity.json")).unwrap()).unwrap();
    assert_eq!(ledger["pending"]["q-interrupted"]["total_units"], 1);
    // Settlement is separate from the queue and must also recover a receipt
    // written before a crash, when the run was still marked as running.
    let receipt = q.root().join(".spool/queue/jobs/interrupted/receipt.json");
    let mut old: Value = serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
    old["status"] = json!("running");
    old["units"] = json!(0);
    fs::write(&receipt, old.to_string()).unwrap();
    let settled = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(q.root())
        .args([
            "--pool",
            "fleet.json",
            "settle",
            "q-interrupted",
            "--workers-stopped",
        ])
        .output()
        .unwrap();
    assert!(settled.status.success(), "{settled:?}");
    q.status("interrupted", "abandoned", 1);
    assert_eq!(q.json(&["work"])["finished"], 0);
    assert_eq!(q.calls(), "interrupted a\nrecovery b\n");
    assert_eq!(fs::read_to_string(&receipt).unwrap(), old.to_string());
    fs::write(q.root().join("release"), "").unwrap();
}

#[test]
fn results_break_ties_only_when_supported_by_real_terminal_checks() {
    let q = Queue::new();
    for n in 1..=5 {
        q.add(&format!("study-a{n}"), &["a"], 1);
    }
    // What happens without --learn counts later as well.
    let report = q.json(&["work", "--jobs", "1", "--live"]);
    assert_eq!(report["counts"], json!({"failed":5}));
    for name in ["study-b1", "study-b2"] {
        q.add(name, &["b"], 1);
    }
    q.add("study-transfer", &["a", "b"], 0);
    let report = q.json(&["work", "--learn", "--jobs", "1", "--live"]);
    assert_eq!(report["counts"], json!({"failed":5,"verified":3}));
    assert_eq!(report["units"], 8);
    for job in q.all().as_array().unwrap() {
        let learning = !job["id"].as_str().unwrap().starts_with("study-a");
        assert_eq!(job["evidence_recorded"], learning, "{job}");
    }
    let win = q.json(&["status", "study-transfer"]);
    assert_eq!(win["learned"], true);
    assert_eq!(win["writer"], "b");
    let run = fs::read(q.root().join(".spool/runs/q-study-transfer/record.json")).unwrap();
    let rec: Value = serde_json::from_slice(&run).unwrap();
    let learning = &rec["events"][0]["detail"]["learning"];
    assert_eq!(learning["default_action"], "a");
    assert_eq!(learning["preferred"], "b");
    assert_eq!(learning["evidence"]["actions"]["a"]["succeeded"], 0);
    assert_eq!(learning["evidence"]["actions"]["b"]["succeeded"], 2);
    let why = win["why"].as_str().unwrap();
    let measured = "b goes first: 2 of 2 such jobs succeeded at about ";
    assert!(why.starts_with(measured), "{why}");
    assert!(why.contains(", a 0 of 5 at about "), "{why}");
    q.add("study-fresh", &["a", "b"], 1);
    q.json(&["work"]);
    q.status("study-fresh", "failed", 1);
    let off = q.json(&["status", "study-fresh"]);
    assert_eq!(off["learned"], false);
}

#[test]
fn malformed_receipts_are_isolated_and_never_replaced_by_fresh_work() {
    let q = Queue::new();
    q.add("broken", &["a"], 1);
    q.add("ready", &["a"], 0);
    fs::write(
        q.root().join(".spool/queue/jobs/broken/receipt.json"),
        b"PRIVATE_NOT_JSON",
    )
    .unwrap();
    let out = q.json(&["work"]);
    assert_eq!(out["unreadable"], json!(["broken"]));
    q.status("ready", "verified", 1);
    assert_eq!(q.calls(), "ready a\n");
}

/// Who may read a folder and not write into it. Nothing is closed to root, so that one gives
/// this right away first.
#[cfg(unix)]
fn as_a_person(mut spool: Command) -> Command {
    #[cfg(target_os = "linux")]
    // SAFETY: two system calls with numbers alone, between the start and the program.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(&mut spool, || {
            for right in [1, 2] {
                libc::prctl(libc::PR_CAPBSET_DROP, right, 0, 0, 0);
            }
            Ok(())
        });
    }
    spool
}

#[cfg(unix)]
fn close(q: &Queue, job: &str, closed: bool) {
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::Permissions::from_mode(if closed { 0o500 } else { 0o700 });
    fs::set_permissions(q.root().join(".spool/queue/jobs").join(job), mode).unwrap();
}

#[cfg(unix)]
#[test]
fn a_job_whose_folder_is_closed_keeps_nobody_else_from_work() {
    let q = Queue::new();
    for (id, priority) in [("first", 3), ("closed", 2), ("later", 1)] {
        q.add(id, &["a"], priority);
    }
    let tell = |spool: Command| -> Value {
        let out = as_a_person(spool).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let told = |args: &[&str]| tell(q.command(args));
    close(&q, "closed", true);
    let done = told(&["work"]);
    assert_eq!(done["counts"], json!({"verified":2}), "{done}");
    for report in [
        done,
        told(&["status"]),
        told(&["status", "--all"]),
        told(&["work"]),
    ] {
        assert_eq!(report["unreadable"], json!(["closed"]), "{report}");
    }
    let mut inbox = Command::new(env!("CARGO_BIN_EXE_spool"));
    inbox.current_dir(q.root()).env("HOME", q.root());
    inbox.args(["--pool", "fleet.json", "inbox"]);
    let inbox = tell(inbox);
    let asks = inbox["entries"].as_array().unwrap().iter();
    let mut asks = asks.map(|entry| entry["ask"].as_str().unwrap());
    assert!(
        asks.any(|ask| ask == "Look at a job that nobody can read."),
        "{inbox}"
    );
    close(&q, "closed", false);
    let done = told(&["work"]);
    assert_eq!(done["counts"], json!({"verified":3}), "{done}");
    assert_eq!(done["unreadable"], json!([]), "{done}");
    assert_eq!(q.calls(), "first a\nlater a\nclosed a\n");
}

#[cfg(unix)]
#[test]
fn a_folder_that_is_closed_while_its_agent_works_ends_no_shift_and_loses_no_answer() {
    let q = Queue::new();
    q.add("hold", &["a"], 1);
    q.add("next", &["a"], 0);
    let mut shift = as_a_person(q.command(&["work", "--for-seconds", "30"]));
    let mut shift = shift.stdout(Stdio::null()).spawn().unwrap();
    q.wait("hold.started");
    close(&q, "hold", true);
    fs::write(q.root().join("release"), "").unwrap();
    q.until("the end of the next job", || {
        q.json(&["status", "next"])["status"] == "verified"
    });
    close(&q, "hold", false);
    q.until("the end of the first job", || {
        q.json(&["status", "hold"])["status"] == "verified"
    });
    q.json(&["stop"]);
    assert!(shift.wait().unwrap().success());
    q.status("hold", "verified", 1);
    assert_eq!(q.calls(), "hold a\nnext a\n");
}

#[test]
fn latest_possible_expiry_is_reported_and_still_outranks_unmetered_local_work() {
    let q = Queue::new();
    let path = q.root().join("fleet.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["groups"]["s"]["expires_at"] = json!(u64::MAX);
    fs::write(path, pool.to_string()).unwrap();
    q.add("far", &["a", "s"], 0);
    q.json(&["work", "--allow", "subscription"]);
    let record: Value =
        serde_json::from_slice(&fs::read(q.root().join(".spool/runs/q-far/record.json")).unwrap())
            .unwrap();
    assert_eq!(record["events"][0]["detail"]["next_reset"], json!(u64::MAX));
    assert_eq!(q.calls(), "far s\n");
}

#[test]
fn stop_drains_claims_and_leaves_late_jobs_for_the_next_consumer() {
    let q = Queue::new();
    assert_eq!(q.json(&["stop"])["stop_requested"], false);
    q.add("hold", &["a"], 0);
    thread::scope(|scope| {
        let running = scope.spawn(|| q.json(&["work", "--jobs", "2", "--for-seconds", "30"]));
        q.wait("hold.started");
        assert_eq!(q.json(&["stop"])["stop_requested"], true);
        assert_eq!(q.json(&["status"])["stopping"], true);
        q.add("late", &["b"], 1);
        assert_eq!(q.json(&["status", "hold"])["stopping"], true);
        fs::write(q.root().join("release"), b"").unwrap();
        let result = running.join().unwrap();
        assert_eq!(result["status"], "stopped");
        assert_eq!(result["consumer_active"], false);
    });
    q.status("hold", "verified", 1);
    q.status("late", "queued", 0);
    q.json(&["work"]);
    assert_eq!(q.calls(), "hold a\nlate b\n");
}

#[test]
fn a_new_shift_begins_while_the_old_one_finishes_its_jobs() {
    let q = Queue::new();
    assert_eq!(q.json(&["stop", "--hand-over"])["stop_requested"], false);
    q.add("hold", &["a"], 0);
    thread::scope(|scope| {
        let old = scope.spawn(|| q.json(&["work", "--for-seconds", "30"]));
        q.wait("hold.started");
        let ack = q.json(&["stop", "--hand-over"]);
        assert_eq!(ack["handed_over"], true, "{ack}");
        assert!(ack["summary"].to_string().contains("finishes 1 job."));
        // Its job is no leftover, also while nobody has the queue.
        let state = q.json(&["status"]);
        assert_eq!(state["consumer_active"], false);
        assert_eq!(state["finishing"], 1);
        q.status("hold", "running", 1);
        q.add("same-account", &["a"], 1);
        q.add("late", &["b"], 0);
        // The new shift leaves the job alone, and so the place of its account.
        assert_eq!(q.json(&["work"])["finished"], 1);
        q.status("late", "verified", 1);
        q.status("hold", "running", 1);
        assert_eq!(q.json(&["status", "same-account"])["units"], 0);
        assert_eq!(q.calls(), "hold a\nlate b\n");
        // A longer one goes on with everything as soon as there is room.
        let new = scope.spawn(|| q.json(&["work", "--for-seconds", "30"]));
        fs::write(q.root().join("release"), "").unwrap();
        let ended = old.join().unwrap();
        assert_eq!(
            (&ended["status"], &ended["finished"]),
            (&json!("stopped"), &json!(1))
        );
        q.wait("same-account.finished");
        q.json(&["stop"]);
        assert_eq!(new.join().unwrap()["finished"], 1);
    });
    q.status("hold", "verified", 1);
    q.status("same-account", "verified", 1);
    assert_eq!(q.calls(), "hold a\nlate b\nsame-account a\n");
    let left = fs::read_dir(q.root().join(".spool/queue/finishing"));
    assert_eq!(left.unwrap().count(), 0);
}

/// How many calls began, also a while after something that must not begin another one.
fn begun(q: &Queue, calls: usize) {
    q.until("the next call", || q.calls().lines().count() >= calls);
    thread::sleep(Duration::from_millis(700));
    assert_eq!(q.calls().lines().count(), calls, "{}", q.calls());
}

#[test]
fn a_job_that_goes_on_after_its_check_waits_for_one_of_the_jobs_that_may_work_at_once() {
    let q = Queue::new();
    q.edit_pool(|pool| pool["groups"]["a"]["slots"] = json!(8));
    for id in ["twice-1", "twice-2"] {
        q.define(id, &["a"]);
        let path = q.root().join(id).join("m.json");
        let mut mission: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        mission["attempts"] = json!(2);
        // The check of the first answer ends when the test says so.
        mission["verify"] = json!([
            "sh",
            "-c",
            r#"grep -qx fixed code && exit 0
               grep -qx wrong code || exit 1
               touch "$1/$2.checks"
               while ! test -e "$1/checked"; do sleep 0.02; done
               exit 1"#,
            "check",
            q.root(),
            id
        ]);
        fs::write(&path, mission.to_string()).unwrap();
        q.invoke(&["add", &format!("{id}/m.json"), "--id", id], 0);
    }
    q.shift(&["--all-in", "--jobs", "2"], || {
        q.wait("twice-1.checks");
        q.wait("twice-2.checks");
        // Their agents have nothing to do meanwhile, so two others may work.
        q.add("hold-1", &["a"], 0);
        q.add("hold-2", &["a"], 0);
        q.add("later", &["a"], 0);
        q.wait("hold-1.started");
        q.wait("hold-2.started");
        fs::write(q.root().join("checked"), "").unwrap();
        begun(&q, 4);
        fs::write(q.root().join("release-hold-1"), "").unwrap();
        // It comes before the job that has not begun.
        q.wait("hold-1.finished");
        q.until("the second answer", || q.calls().lines().count() > 4);
        let calls = q.calls();
        assert!(
            calls.lines().nth(4).unwrap().starts_with("twice-"),
            "{calls}"
        );
        fs::write(q.root().join("release-hold-2"), "").unwrap();
        q.wait("later.finished");
        q.wait("twice-1.finished");
        q.wait("twice-2.finished");
    });
    for id in ["twice-1", "twice-2"] {
        q.status(id, "verified", 2);
    }
}

#[test]
fn a_new_shift_counts_the_jobs_that_the_old_one_still_finishes() {
    let q = Queue::new();
    q.edit_pool(|pool| pool["groups"]["a"]["slots"] = json!(8));
    q.add("hold-1", &["a"], 1);
    q.add("hold-2", &["a"], 1);
    thread::scope(|scope| {
        let old = scope.spawn(|| q.json(&["work", "--jobs", "2", "--for-seconds", "30"]));
        q.wait("hold-1.started");
        q.wait("hold-2.started");
        q.add("hold-3", &["a"], 0);
        q.add("hold-4", &["a"], 0);
        assert_eq!(q.json(&["stop", "--hand-over"])["handed_over"], true);
        // One without an end waits for them too, as there is nothing else in its way.
        let new = scope.spawn(|| q.json(&["work", "--jobs", "2"]));
        begun(&q, 2);
        fs::write(q.root().join("release-hold-1"), "").unwrap();
        begun(&q, 3);
        fs::write(q.root().join("release"), "").unwrap();
        assert_eq!(old.join().unwrap()["finished"], 2);
        assert_eq!(new.join().unwrap()["finished"], 2);
    });
}

#[test]
fn a_job_goes_on_as_after_a_crash_when_its_old_shift_is_killed() {
    let q = Queue::new();
    q.add("hold", &["a"], 0);
    q.add("dropped", &["b"], 0);
    fs::write(q.root().join("gate-worker"), "").unwrap();
    let mut old = q.command(&["work", "--for-seconds", "30"]);
    let mut old = old.stdout(Stdio::null()).spawn().unwrap();
    q.wait("hold.started");
    q.wait("dropped.started");
    assert_eq!(q.json(&["stop", "--hand-over"])["handed_over"], true);
    // Cancelling still reaches the agent of the old shift.
    assert!(q.json(&["cancel", "dropped"])["cancels"].is_string());
    let start = Instant::now();
    while q.json(&["status", "dropped"])["status"] == "running" {
        assert!(start.elapsed() < Duration::from_secs(12));
        thread::sleep(Duration::from_millis(20));
    }
    // The old shift writes down how the job ended before it lets go of it.
    q.until("the end of the cancelled job", || {
        q.json(&["status"])["finishing"] == 1
    });
    old.kill().unwrap();
    old.wait().unwrap();
    assert_eq!(q.json(&["work"])["finished"], 0);
    q.status("hold", "uncertain", 1);
    q.ends("hold");
    q.json(&["work"]);
    q.status("hold", "verified", 2);
    assert_eq!(q.calls().matches("hold a\n").count(), 2);
}

/// An agent is paid for its answer, so a shift that was told to end, or only does one round,
/// waits for room to write it down.
#[test]
fn a_shift_that_ends_keeps_an_answer_that_comes_while_the_disk_is_full() {
    let timed = &["work", "--for-seconds", "30"][..];
    for (work, stops) in [
        (&["work"][..], &[][..]),
        (timed, &[&["stop"][..]]),
        (timed, &[&["stop", "--hand-over"]]),
        // Who says it once more does not want to wait for that.
        (timed, &[&["stop"], &["stop"]]),
    ] {
        let q = Queue::new();
        q.add("hold", &["a"], 0);
        let left = q.root().join("left");
        let mut shift = q.command(work);
        shift.env("SPOOL_TEST_DISK_LEFT", &left);
        let mut shift = shift
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        q.wait("hold.started");
        if let Some(stop) = stops.first() {
            q.json(stop);
        }
        fs::write(&left, "0").unwrap();
        fs::write(q.root().join("release"), "").unwrap();
        let said = BufReader::new(shift.stderr.take().unwrap()).lines();
        let mut said = said.map(Result::unwrap);
        let waits =
            said.find(|line| line.ends_with("Everything waits here until that works again"));
        assert!(waits.is_some(), "{work:?} {stops:?} did not wait");
        if let Some(stop) = stops.get(1) {
            q.json(stop);
            assert!(!shift.wait().unwrap().success());
            continue;
        }
        fs::remove_file(&left).unwrap();
        assert!(shift.wait().unwrap().success());
        q.status("hold", "verified", 1);
        assert_eq!(q.calls(), "hold a\n");
    }
}

#[test]
fn a_drain_with_a_limit_starts_nothing_after_it() {
    let q = Queue::new();
    q.add("hold", &["a"], 1);
    q.add("late", &["a"], 0);
    thread::scope(|scope| {
        let running = scope.spawn(|| q.json(&["work", "--jobs", "1", "--at-most", "1"]));
        q.wait("hold.started");
        thread::sleep(Duration::from_secs(1));
        fs::write(q.root().join("release"), "").unwrap();
        assert_eq!(running.join().unwrap()["status"], "stopped");
    });
    q.status("hold", "verified", 1);
    q.status("late", "queued", 0);
}

#[test]
fn checkpoint_stop_defers_a_quota_handoff_until_the_same_mode_resumes() {
    let q = Queue::new();
    assert_eq!(q.json(&["stop", "--checkpoint"])["checkpoint"], false);
    q.add("quota-switch", &["s", "b"], 0);
    let work = ["work", "--all-in", "--live", "--learn"];
    let paused = q.stop_at(&work, "quota-switch.started", true);
    assert_eq!(paused["status"], "paused");
    assert_eq!(paused["reason"], "checkpoint_requested");
    assert_eq!(paused["units"], 1);
    assert_eq!(paused["pending"], false);
    assert_eq!(paused["handoffs"], 0);
    assert_eq!(q.calls(), "quota-switch s\n");
    let wrong = q.json(&["work", "--all-in", "--learn"]);
    assert_eq!(wrong["skipped"]["quota-switch"], "requires_original_mode");
    // Whoever may do the same goes on, whether or not it learns from results.
    let why = q.json(&["status", "quota-switch"])["why"].clone();
    let first = "spool queue work --all-in --live";
    assert_eq!(
        why,
        format!("It goes on in a shift that may do the same as the first one: {first}")
    );
    q.json(&["work", "--all-in", "--live"]);
    let job = &q.all()[0];
    assert_eq!(job["status"], "verified");
    assert_eq!(job["action"], "s");
    assert_eq!(job["writer"], "b");
    assert_eq!(job["handoffs"], 1);
    assert_eq!(job["units"], 2);
    assert_eq!(q.json(&work)["finished"], 0);
    assert_eq!(q.calls(), "quota-switch s\nquota-switch b\n");
}

#[test]
fn checkpoint_stop_persists_verifier_feedback_while_plain_stop_finishes_the_retry() {
    for checkpoint in [true, false] {
        let q = Queue::new();
        q.add_retry();
        let work = ["work", "--all-in", "--live", "--learn"];
        let job = q.stop_at(&work, "checkpoint-retry.started", checkpoint);
        if checkpoint {
            assert_eq!(job["status"], "paused");
            assert_eq!(job["units"], 1);
            assert_eq!(q.calls(), "checkpoint-retry a\n");
            let path = q.root().join(".spool/runs/q-checkpoint-retry/record.json");
            let record: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            let events = record["events"].as_array().unwrap();
            assert!(!record["events"].to_string().contains("PRIVATE_"));
            let pause = events.last().unwrap();
            assert_eq!(pause["event"], "paused");
            assert_eq!(
                pause["detail"],
                json!({"step":2,"role":"writer","reason":"checkpoint_requested"})
            );
            let check = &events[events.len() - 2];
            assert_eq!(check["event"], "check");
            assert_eq!(check["detail"]["hint_count"], 1);
            assert_eq!(q.json(&work)["finished"], 1);
        } else {
            assert_eq!(job["status"], "verified");
        }
        q.status("checkpoint-retry", "verified", 2);
        assert_eq!(q.json(&work)["finished"], 0);
        assert_eq!(q.calls(), "checkpoint-retry a\ncheckpoint-retry a\n");
    }
}

#[test]
fn an_edit_of_the_pool_throws_no_job_out() {
    type Edit = fn(&Path, &mut Value);
    let edits: [(&str, Edit); 3] = [
        ("the worker moved", |root, pool| {
            fs::rename(root.join("worker.py"), root.join("kit.py")).unwrap();
            for worker in pool["resources"].as_object_mut().unwrap().values_mut() {
                worker["command"][3] = json!(root.join("kit.py"));
            }
        }),
        ("more places", |_, pool| {
            pool["groups"]["a"]["slots"] = json!(3)
        }),
        ("one more account", |_, pool| {
            for part in ["resources", "groups", "actions"] {
                pool[part]["new"] = pool[part]["b"].clone();
            }
            pool["resources"]["new"]["group"] = json!("new");
            pool["actions"]["new"]["writer"] = json!("new");
        }),
    ];
    let work = ["work", "--all-in", "--live", "--learn"];
    for (what, edit) in edits {
        let q = Queue::new();
        q.add_retry();
        q.stop_at(&work, "checkpoint-retry.started", true);
        q.add("next", &["a"], 0);
        q.edit_pool(|pool| edit(q.root(), pool));
        let done = q.json(&work);
        assert_eq!(done["skipped"], json!({}), "{what}");
        assert_eq!(done["counts"], json!({"verified":2}), "{what}");
        // The first try of the one under way is still worth something.
        q.status("checkpoint-retry", "verified", 2);
        q.status("next", "verified", 1);
        let mut calls: Vec<_> = q.calls().lines().map(str::to_owned).collect();
        calls.sort();
        assert_eq!(
            calls,
            ["checkpoint-retry a", "checkpoint-retry a", "next a"],
            "{what}"
        );
        let events = q.events("checkpoint-retry");
        let moved = events.iter().filter(|e| e["event"] == "pool_changed");
        assert_eq!(moved.count(), 1, "{what}");
    }
}

/// A shift was killed in its first check. The next one took the folder of that run away, since
/// the pool is another one now, and was killed before it said so.
#[test]
fn a_job_whose_run_went_away_before_its_first_call_begins_anew() {
    for (held, units) in [(false, 0), (true, 0), (true, 1)] {
        let q = Queue::new();
        q.define("one", &["a"]);
        let path = q.root().join("one/m.json");
        let mut mission: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let check = r#"grep -qx fixed code && exit 0
            touch "$1/checks"
            until test -e "$1/release"; do sleep 0.02; done
            exit 1"#;
        mission["verify"] = json!(["sh", "-c", check, "check", q.root()]);
        fs::write(&path, mission.to_string()).unwrap();
        q.json(&["add", "one/m.json", "--id", "one"]);
        let mut shift = q.command(&["work"]).stdout(Stdio::null()).spawn().unwrap();
        q.wait("checks");
        shift.kill().unwrap();
        shift.wait().unwrap();
        fs::write(q.root().join("release"), "").unwrap();
        q.edit_pool(|pool| pool["groups"]["a"]["slots"] = json!(2));
        fs::remove_dir_all(q.root().join(".spool/runs/q-one")).unwrap();

        let path = q.root().join(".spool/queue/jobs/one/receipt.json");
        let mut receipt: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            (&receipt["status"], &receipt["units"]),
            (&json!("running"), &json!(0))
        );
        assert!(receipt["binding"].is_string());
        if held {
            // An older version went on from there, and then held it.
            receipt["status"] = json!("held");
            receipt["reason"] = json!("checkpoint_mismatch");
            receipt["units"] = json!(units);
            fs::write(&path, receipt.to_string()).unwrap();
            // It took one file after the other away, and this one can be the last.
            let run = q.root().join(".spool/runs/q-one");
            fs::create_dir(&run).unwrap();
            fs::write(run.join("lock"), "").unwrap();
            q.json(&["retry", "one"]);
        }
        q.json(&["work"]);
        // Nobody knows what became of a call that was paid.
        let (status, calls) = match units {
            0 => ("verified", "one a\n"),
            _ => ("held", ""),
        };
        let job = q.json(&["status", "one"]);
        assert_eq!(
            (&job["status"], q.calls().as_str()),
            (&json!(status), calls),
            "{job}"
        );
    }
}

#[test]
fn a_job_whose_agent_left_the_pool_goes_to_another_or_says_that_nobody_may() {
    let work = ["work", "--all-in", "--live", "--learn"];
    for (may, others) in [(&["a", "b"][..], true), (&["a"], false)] {
        let q = Queue::new();
        q.add_retry_by(may);
        q.stop_at(&work, "checkpoint-retry.started", true);
        q.add("next", may, 0);
        let before = fs::read(q.root().join("fleet.json")).unwrap();
        q.edit_pool(|pool| {
            for part in ["resources", "groups", "actions"] {
                pool[part].as_object_mut().unwrap().remove("a");
            }
            pool["default"] = json!("t");
        });
        let done = q.json(&work);
        if others {
            q.status("checkpoint-retry", "verified", 2);
            q.status("next", "verified", 1);
            assert_eq!(q.json(&["status", "checkpoint-retry"])["action"], "b");
            // What the first agent did does not count for the second.
            let results = fs::read_to_string(q.root().join(".spool/queue/results.jsonl"));
            assert!(!results.unwrap().contains("checkpoint-retry"));
            continue;
        }
        assert_eq!(done["counts"], json!({"blocked":2}));
        for (id, units) in [("checkpoint-retry", 1), ("next", 0)] {
            q.status(id, "blocked", units);
            assert_eq!(q.json(&["status", id])["reason"], "no_agent_allowed");
        }
        // It comes back, and so does the job.
        fs::write(q.root().join("fleet.json"), before).unwrap();
        q.json(&work);
        q.status("checkpoint-retry", "verified", 2);
        q.status("next", "verified", 1);
    }
}

#[test]
fn a_crash_while_a_job_comes_to_a_new_pool_costs_nothing() {
    let q = Queue::new();
    q.add("quota", &["s"], 0);
    let work = ["work", "--all-in"];
    q.json(&work);
    q.status("quota", "paused", 1);
    let receipt = q.root().join(".spool/queue/jobs/quota/receipt.json");
    let before = fs::read(&receipt).unwrap();
    q.edit_pool(|pool| pool["groups"]["a"]["slots"] = json!(3));
    q.json(&work);
    // The record was written, and then the power went out.
    fs::write(&receipt, before).unwrap();
    q.json(&work);
    q.status("quota", "paused", 1);
    let events = q.events("quota");
    let moved = events.iter().filter(|e| e["event"] == "pool_changed");
    assert_eq!(moved.count(), 1);
}

#[test]
fn checkpoint_after_review_keeps_the_joined_brief_for_the_writer() {
    let q = Queue::new();
    let path = q.root().join("fleet.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["actions"] = json!({"team":{"readers":["a"],"writer":"b"}});
    pool["default"] = json!("team");
    fs::write(path, pool.to_string()).unwrap();
    q.add("checkpoint-team", &["a", "b"], 0);
    let paused = q.stop_at(&["work"], "checkpoint-team.started", true);
    assert_eq!(paused["status"], "paused");
    assert_eq!(paused["writer"], Value::Null);
    assert_eq!(q.calls(), "checkpoint-team a\n");
    q.json(&["work"]);
    q.status("checkpoint-team", "verified", 2);
    assert_eq!(q.calls(), "checkpoint-team a\ncheckpoint-team b\n");
}

#[test]
fn checkpoint_during_preflight_prevents_the_first_reservation() {
    let q = Queue::new();
    q.add("preflight", &["a"], 0);
    let work = ["work", "--live"];
    let job = q.stop_at(&work, "preflight.blocked", true);
    assert_eq!(job["status"], "paused");
    assert_eq!(job["units"], 0);
    assert_eq!(job["pending"], false);
    assert!(q.calls().is_empty());
    q.json(&work);
    q.status("preflight", "verified", 1);
    assert_eq!(q.calls(), "preflight a\n");
}

#[test]
fn checkpoint_stop_keeps_verified_and_uncertain_calls_in_their_final_states() {
    for (id, status) in [("hold", "verified"), ("lost", "uncertain")] {
        let q = Queue::new();
        q.add(id, &["a"], 0);
        let work = ["work", "--all-in"];
        let job = q.stop_at(&work, &format!("{id}.started"), true);
        assert_eq!(job["status"], status);
        assert_eq!(job["pending"], status == "uncertain");
        assert_eq!(q.json(&work)["finished"], 0);
        q.status(id, status, 1);
        assert_eq!(q.calls(), format!("{id} a\n"));
    }
}

#[test]
fn results_that_cannot_be_kept_or_read_stop_no_job() {
    let q = Queue::new();
    // A folder is no file.
    fs::create_dir_all(q.root().join(".spool/queue/results.jsonl")).unwrap();
    q.add("plain", &["a", "b"], 0);
    assert_eq!(q.json(&["work", "--learn"])["finished"], 1);
    q.status("plain", "verified", 1);
    assert_eq!(q.json(&["status", "plain"])["learned"], false);
    assert_eq!(q.calls(), "plain a\n");
}

#[test]
fn only_an_untouched_bound_plan_can_bridge_an_interrupted_claim() {
    // Kill the consumer during its baseline check. A plan is durable and no
    // dispatch is possible yet. Restore only the pre-claim receipt to model
    // a loss of power between the checkpoint rename and receipt replacement.
    let q = Queue::new();
    q.define("before", &["a"]);
    let path = q.root().join("before/m.json");
    let mut m: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    m["verify"] = json!([
        "sh",
        "-c",
        r#"if ! test -e "$1"; then touch "$1"; sleep 0.8; fi; grep -qx fixed code"#,
        "check",
        q.root().join("baseline")
    ]);
    fs::write(&path, m.to_string()).unwrap();
    q.invoke(&["add", "before/m.json", "--id", "before"], 0);
    let receipt = q.root().join(".spool/queue/jobs/before/receipt.json");
    let unclaimed = fs::read(&receipt).unwrap();
    let mut child = q.command(&["work"]).stdout(Stdio::null()).spawn().unwrap();
    q.wait("baseline");
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(q.calls().is_empty());
    fs::write(&receipt, &unclaimed).unwrap();
    q.json(&["work"]);
    q.status("before", "verified", 1);
    let why = &q.json(&["status", "before"])["why"];
    assert_eq!(why, "Only a can start this job now.");
    assert_eq!(q.calls(), "before a\n");
    // A completed checkpoint is never treated as a fresh plan.
    fs::write(receipt, &unclaimed).unwrap();
    q.restore_active_marker("before");
    q.json(&["work"]);
    q.status("before", "held", 0);
    assert_eq!(q.calls(), "before a\n");
}

#[test]
fn an_oversized_wire_request_is_excluded_before_reservation() {
    let q = Queue::new();
    let pool = q.root().join("fleet.json");
    let mut p: Value = serde_json::from_slice(&fs::read(&pool).unwrap()).unwrap();
    p["resources"]["a"]["context_bytes"] = json!(4194304);
    fs::write(pool, p.to_string()).unwrap();
    q.define("escaped", &["a"]);
    fs::write(q.root().join("escaped/code"), "\"".repeat(1_100_000)).unwrap();
    q.invoke(&["add", "escaped/m.json", "--id", "escaped"], 0);
    let report = q.json(&["work", "--all-in", "--live"]);
    assert_eq!(report["counts"], json!({"blocked":1}));
    assert!(q.calls().is_empty());
    assert_eq!(report["units"], 0);
    assert_eq!(q.all()[0]["pending"], false);
}

const SPLIT_WORKER: &str = r#"
import json, sys
from pathlib import Path
root = Path(__file__).parent
if "--probe" in sys.argv:
    print(json.dumps(dict(version=1,state="available",evidence="worker_ready")))
    sys.exit(0)
req = json.load(sys.stdin)
job = Path(".").resolve().name
with (root / "calls").open("a") as log:
    again = "sent back" if "Write ok, not wrong." in json.dumps(req) else ""
    print(req.get("goal","").split("\n")[0][:40], again, len(json.dumps(req)), file=log)
if (root / "hold").exists():
    (root / "started").touch()
    while not (root / "release").exists():
        pass
text = (root / "text").read_text() if (root / "text").exists() else "ok\n"
edits = {} if (root / "idle").exists() else {name: text for name in req["writable"]}
if (root / "gone").exists():
    edits |= dict.fromkeys((root / "gone").read_text().split())
    edits = {name: text for name, text in edits.items() if name in req["writable"]}
if (root / "only").exists():
    edits = {name: text for name, text in edits.items() if name == (root / "only").read_text()}
print(json.dumps(dict(brief="done", edits=edits)))
"#;

fn oversized_queue(limit: usize) -> Queue {
    let q = Queue::new();
    let worker = q.root().join("split-worker.py");
    fs::write(&worker, SPLIT_WORKER).unwrap();
    q.edit_pool(|pool| {
        pool["resources"]["a"]["context_bytes"] = json!(limit);
        pool["resources"]["a"]["command"] = json!(["python3", "-I", "-S", worker, "a"]);
        pool["resources"]["b"]["disabled"] = json!(true);
        pool["resources"]["s"]["disabled"] = json!(true);
        pool["resources"]["t"]["disabled"] = json!(true);
    });
    q
}

fn add_split_job(q: &Queue, id: &str, left: usize, right: usize) {
    add_checked_job(q, id, [left, right], BOTH_OK);
}

const BOTH_OK: &str = "from pathlib import Path; raise SystemExit(0 if Path('a').read_text()=='ok\\n' and Path('b').read_text()=='ok\\n' else 1)";

fn add_checked_job(q: &Queue, id: &str, sizes: [usize; 2], check: &str) {
    add_job_within(q, id, sizes, check, (2, 1));
}

fn add_job_within(
    q: &Queue,
    id: &str,
    [left, right]: [usize; 2],
    check: &str,
    (budget, attempts): (u32, u32),
) {
    let dir = q.root().join(id);
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("a"), format!("{}\n", "x".repeat(left))).unwrap();
    fs::write(dir.join("b"), format!("{}\n", "y".repeat(right))).unwrap();
    let mission = json!({
        "version":1,"family":"repair","goal":"Make both files ok.",
        "root":".","files":["a","b"],"writable":["a","b"],
        "budget":budget,"attempts":attempts,"timeout_ms":20000,"verify":["python3","-c",check]
    });
    fs::write(dir.join("m.json"), mission.to_string()).unwrap();
    q.invoke(&["add", &format!("{id}/m.json"), "--id", id], 0);
}

/// What `spool` says of the whole factory.
fn factory(q: &Queue, args: &[&str]) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(q.root())
        .env("HOME", q.root())
        .args(["--pool", "fleet.json"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?} {out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

fn job_ids(q: &Queue) -> Vec<String> {
    q.all()
        .as_array()
        .unwrap()
        .iter()
        .map(|job| job["id"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn an_oversized_job_splits_and_keeps_the_original_checks() {
    let q = oversized_queue(393_216);
    add_split_job(&q, "wide", 220_000, 220_000);
    let report = q.json(&["work"]);
    let ids = job_ids(&q);
    assert!(ids.iter().any(|id| id == "wide-s1"), "{ids:?} {report}");
    assert!(ids.iter().any(|id| id == "wide-s2"), "{ids:?}");
    assert!(ids.iter().any(|id| id == "wide-join"), "{ids:?}");
    q.status("wide", "verified", 2);
    let parent = q.json(&["describe", "wide"]);
    assert_eq!(parent["files"], json!(["a", "b"]));
    let join = q.json(&["describe", "wide-join"]);
    assert_eq!(
        join["files"],
        json!(["a", "b"]),
        "the last job still sees every file"
    );
    let patch = q.invoke(&["patch", "wide"], 0);
    assert!(patch.contains("ok"), "{patch}");
    // The last job asked nobody, so an agent of the parts is its writer.
    assert_eq!(q.json(&["status", "wide"])["writer"], "a");
    assert_eq!(
        q.json(&["status", "wide"])["parts"],
        json!({"wide-join":{"status":"already_passing","units":0},
            "wide-s1":{"status":"verified","units":1},"wide-s2":{"status":"verified","units":1}})
    );
    // Two calls were made, wherever they are counted.
    assert_eq!(q.json(&["status"])["units"], 2);
    let seen = factory(&q, &["analytics"]);
    assert_eq!(seen["coverage"]["unreadable"], 0, "{seen}");
    // The last job asked nobody, its checks passed.
    assert_eq!(seen["coverage"]["records"], 3, "{seen}");
    // It is one job and one change, and only its cost is that of the smaller ones.
    let workload = &seen["workload"];
    let counted = ["runs", "writer_runs", "verified", "checks", "calls"].map(|key| &workload[key]);
    assert_eq!(json!(counted), json!([1, 1, 1, 1, 2]), "{workload}");
    assert_eq!(seen["workers"]["a"]["verified"], 1, "{seen}");
    assert_eq!(seen["spend"]["total"]["finished"], 1, "{seen}");
    assert_eq!(seen["spend"]["total"]["added_lines"], 2, "{seen}");
    // So it is where the jobs of the queue are counted, and in the picture.
    let one = json!({"verified":1});
    let status = factory(&q, &["status"])["queue"].take();
    assert_eq!((&status["counts"], &status["all_counts"]), (&one, &one));
    // A list of all jobs has the smaller ones too.
    assert_eq!(status["pieces"], 3);
    assert_eq!(q.json(&["status"])["counts"], one);
    assert_eq!(q.json(&["status", "--all"])["counts"], one);
    let runs = factory(&q, &["activity", "--all"])["runs"].take();
    let runs = runs.as_array().unwrap().iter();
    let whole = runs.filter(|run| run["piece_of"].is_null());
    assert_eq!(whole.count(), 1);
    let calls = q.calls();
    assert_eq!(calls.lines().count(), 2, "{calls}");
    let again = q.json(&["work"]);
    assert_eq!(q.calls().lines().count(), 2, "{again}");
    assert_eq!(
        job_ids(&q)
            .into_iter()
            .filter(|id| id.starts_with("wide-s"))
            .count(),
        2
    );
}

#[test]
fn an_already_blocked_oversized_job_splits_once_across_restarts() {
    let q = oversized_queue(393_216);
    // A call that is lost with its shift counts. There is a second one for each.
    add_job_within(&q, "held", [220_000; 2], BOTH_OK, (4, 1));
    let receipt = q.root().join(".spool/queue/jobs/held/receipt.json");
    let mut row: Value = serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
    row["status"] = json!("blocked");
    row["reason"] = json!("no_eligible_route");
    row["why"] = json!(
        "Nobody can take this job now.\nInput too large on every considered route: writer minimum request 426911 bytes, largest rejected limit 393216 bytes. Split into smaller jobs with the same checks."
    );
    fs::write(&receipt, row.to_string()).unwrap();
    fs::write(q.root().join("hold"), "").unwrap();
    let mut first = q.command(&["work"]).stdout(Stdio::null()).spawn().unwrap();
    let start = Instant::now();
    while !q.root().join(".spool/queue/jobs/held-s1").exists() {
        assert!(start.elapsed() < Duration::from_secs(10), "no split");
        thread::sleep(Duration::from_millis(20));
    }
    q.wait("started");
    first.kill().unwrap();
    first.wait().unwrap();
    let ids = job_ids(&q);
    assert!(ids.iter().any(|id| id == "held-s1"), "{ids:?}");
    // The app tells by this last line that nobody has to split it, see desktop/src/model.ts.
    let why = q.json(&["status", "held"])["why"].take();
    let told = "\nSplit into 2 smaller jobs with the same checks.";
    assert!(why.as_str().unwrap().ends_with(told), "{why}");
    assert_eq!(
        ids.iter().filter(|id| id.starts_with("held-s")).count(),
        2,
        "{ids:?}"
    );
    let started = q.calls().lines().count();
    assert!(started >= 1, "{}", q.calls());
    let mut second = q.command(&["work"]).stdout(Stdio::null()).spawn().unwrap();
    q.wait("started");
    thread::sleep(Duration::from_millis(200));
    assert_eq!(
        q.calls().lines().count(),
        started,
        "a running child must not start twice: {}",
        q.calls()
    );
    fs::write(q.root().join("release"), "").unwrap();
    let start = Instant::now();
    while q.json(&["status", "held"])["status"] != "verified" {
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "{}",
            q.json(&["status", "--all"])
        );
        thread::sleep(Duration::from_millis(20));
    }
    second.kill().unwrap();
    let _ = second.wait();
    let done = q.json(&["status", "held"]);
    assert_eq!(done["status"], "verified", "{done}");
    assert!(done["units"].as_u64().unwrap() >= 2, "{done}");
    assert_eq!(
        job_ids(&q)
            .into_iter()
            .filter(|id| *id == "held-s1" || *id == "held-s2" || *id == "held-join")
            .count(),
        3
    );
}

/// One shift, which has to end by itself.
fn shift_ends(q: &Queue) {
    let mut shift = q
        .command(&["work"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    loop {
        if let Some(end) = shift.try_wait().unwrap() {
            assert!(end.success());
            return;
        }
        if start.elapsed() > Duration::from_secs(20) {
            shift.kill().unwrap();
            shift.wait().unwrap();
            panic!("the shift goes on: {} {}", q.calls(), q.all());
        }
        thread::sleep(Duration::from_millis(20));
    }
}

/// It is told the names of the files and opens them in its own copy of the project.
#[test]
fn an_agent_that_opens_the_files_itself_takes_a_job_with_large_ones() {
    let q = oversized_queue(20_000);
    let kit = q.root().join("kit");
    fs::create_dir(&kit).unwrap();
    fs::write(kit.join("worker.py"), SPLIT_WORKER).unwrap();
    q.edit_pool(|pool| {
        let command = json!([
            "python3",
            "-I",
            "-S",
            kit.join("worker.py"),
            "a",
            "--project",
            "."
        ]);
        pool["resources"]["b"]["command"] = command;
        pool["resources"]["b"]["context_bytes"] = json!(20_000);
        pool["resources"]["b"]["disabled"] = json!(false);
    });
    add_split_job(&q, "wide", 220_000, 220_000);
    shift_ends(&q);
    q.status("wide", "verified", 1);
    let job = q.json(&["status", "wide"]);
    assert_eq!(
        (&job["writer"], &job["parts"]),
        (&json!("b"), &Value::Null),
        "{job}"
    );

    // What it is told still has to fit.
    let goal = "Make both files ok. ".repeat(1_500);
    let long = q.root().join("wide/m.json");
    let mut mission: Value = serde_json::from_slice(&fs::read(&long).unwrap()).unwrap();
    mission["goal"] = json!(goal);
    fs::write(&long, mission.to_string()).unwrap();
    q.json(&["add", "wide/m.json", "--id", "long"]);
    shift_ends(&q);
    assert_eq!(q.json(&["status", "long"])["reason"], "no_eligible_route");
}

#[test]
fn a_smaller_job_can_take_a_file_of_the_whole_away() {
    let q = oversized_queue(393_216);
    fs::write(q.root().join("gone"), "a").unwrap();
    let check = "from pathlib import Path; \
                 raise SystemExit(Path('a').exists() or Path('b').read_text()!='ok\\n')";
    add_checked_job(&q, "wide", [220_000, 220_000], check);
    shift_ends(&q);
    q.status("wide", "verified", 2);
    let last = q.json(&["describe", "wide-join"]);
    assert_eq!(last["files"], json!(["b"]));
    let told = q.json(&["patch", "wide", "--json"]);
    assert_eq!(told["edits"], json!({"a":null,"b":"ok\n"}));

    // Nothing is left that the last one could work on.
    fs::write(q.root().join("gone"), "a b").unwrap();
    let check = "from pathlib import Path; raise SystemExit(Path('a').exists())";
    add_checked_job(&q, "none", [220_000, 220_000], check);
    shift_ends(&q);
    q.status("none", "failed", 2);
    let why = &q.json(&["status", "none"])["why"];
    assert_eq!(why, "the smaller jobs deleted all of its files");
}

#[test]
fn an_oversized_job_is_split_once_when_its_checks_still_fail() {
    let q = oversized_queue(393_216);
    // Each part changes its file, as it was asked, and is now too large by itself.
    fs::write(q.root().join("text"), "z".repeat(400_000)).unwrap();
    add_job_within(&q, "wide", [220_000; 2], BOTH_OK, (3, 1));
    shift_ends(&q);
    let ids = ["wide", "wide-join", "wide-s1", "wide-s2"];
    let mut found = job_ids(&q);
    found.sort();
    assert_eq!(found, ids);
    assert_eq!(q.calls().lines().count(), 2, "{}", q.calls());
    let parent = q.json(&["status", "wide"]);
    assert_eq!(parent["status"], "blocked", "{parent}");
    let why = parent["why"].as_str().unwrap();
    assert!(why.contains("the original checks do not pass yet"), "{why}");
    shift_ends(&q);
    assert_eq!(q.calls().lines().count(), 2, "nothing is asked twice");

    // Somebody with room for all of it can still finish the job.
    fs::remove_file(q.root().join("text")).unwrap();
    q.edit_pool(|pool| pool["resources"]["a"]["context_bytes"] = json!(900_000));
    shift_ends(&q);
    q.status("wide", "verified", 3);
}

/// Each takes a name of its own, until it hears what the others took.
const NAMING_WORKER: &str = r#"
import json, re, sys
from pathlib import Path
root = Path(__file__).parent
if "--probe" in sys.argv:
    print(json.dumps(dict(version=1,state="available",evidence="worker_ready")))
    sys.exit(0)
req = json.load(sys.stdin)
goal, mine = req["goal"], req["writable"][0]
with (root / "calls").open("a") as log:
    print(json.dumps(dict(file=mine, goal=goal)), file=log)
took = re.search(rf"- [^{mine}]: Took (\w+)", goal)
name = took[1] if took else "name_" + mine
stubborn = (root / "stubborn").exists()
edits = {} if took and stubborn else {mine: name + "\n" + "z" * 220_000}
print(json.dumps(dict(brief="Took " + name, edits=edits)))
"#;

const SAME_NAME: &str = r#"
from pathlib import Path
a, b = (Path(name).read_text().split("\n")[0] for name in "ab")
if a != b or not a.startswith("name_"):
    print('{"version":1,"failed":["same"]}')
    raise SystemExit(1)
"#;

fn naming_queue(budget: u32) -> Queue {
    let q = oversized_queue(393_216);
    fs::write(q.root().join("split-worker.py"), NAMING_WORKER).unwrap();
    let dir = q.root().join("wide");
    fs::create_dir(&dir).unwrap();
    for name in ["a", "b"] {
        fs::write(dir.join(name), "x".repeat(220_000)).unwrap();
    }
    let mission = json!({
        "version":1,"family":"repair","goal":"Find a better name.",
        "root":".","files":["a","b"],"writable":["a","b"],"budget":budget,"attempts":2,
        "timeout_ms":20000,"verify":["python3","-c",SAME_NAME],
        "verify_hints":{"same":"Both files need one name."}
    });
    fs::write(dir.join("m.json"), mission.to_string()).unwrap();
    q.invoke(&["add", "wide/m.json", "--id", "wide"], 0);
    q
}

fn asked(q: &Queue) -> Vec<Value> {
    let calls = q.calls();
    calls
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn parts_that_do_not_agree_go_on_one_after_the_other() {
    let q = naming_queue(20);
    let limit = |limit: u64| {
        q.edit_pool(|pool| {
            let group = pool["resources"]["a"]["group"].as_str().unwrap().to_owned();
            pool["groups"][&group]["limit"] = json!(limit);
        });
    };
    // The limit ends a shift between the first two and the next one.
    limit(2);
    shift_ends(&q);
    let whole = q.json(&["status", "wide"]);
    assert_eq!(whole["status"], "blocked", "{whole}");
    assert_eq!(whole["parts"]["wide-s3"]["status"], "blocked", "{whole}");
    limit(20);
    shift_ends(&q);
    q.status("wide", "verified", 3);
    let calls = asked(&q);
    assert_eq!(calls.len(), 3, "{calls:?}");
    for (call, other) in calls.iter().zip(["b", "a"]) {
        let goal = call["goal"].as_str().unwrap();
        let part = "This is one part of a larger job. Others change these files";
        assert!(goal.contains(part), "{goal}");
        assert!(goal.contains(&format!("do not see: {other}.")), "{goal}");
    }
    let goal = calls[2]["goal"].as_str().unwrap();
    assert_eq!(calls[2]["file"], "a");
    assert!(goal.contains("the check of the whole still fails.\n- Both files need one name.\n"));
    assert!(
        goal.contains("\n- b: Took name_b\n- a: Took name_a\n"),
        "{goal}"
    );
    // The job says of each part what became of it.
    let whole = q.json(&["status", "wide"]);
    assert_eq!(whole["parts"]["wide-join"]["status"], "failed", "{whole}");
    assert_eq!(whole["parts"]["wide-join2"]["status"], "already_passing");
    let patch = q.invoke(&["patch", "wide"], 0);
    assert_eq!(patch.matches("+name_b").count(), 2);
}

#[test]
fn a_split_job_whose_parts_never_agree_ends() {
    // Nobody changes anything more: each was asked once again.
    let q = naming_queue(20);
    fs::write(q.root().join("stubborn"), "").unwrap();
    shift_ends(&q);
    let whole = q.json(&["status", "wide"]);
    assert_eq!(whole["status"], "failed", "{whole}");
    let why = "the original checks did not pass, and none of the smaller jobs finds more to change";
    assert_eq!(whole["why"], why);
    assert_eq!(asked(&q).len(), 4);
    q.json(&["revise", "wide", "--id", "wide-r2", "Take name_c."]);

    // And no longer than its budget lasts.
    let q = naming_queue(3);
    let mut never = SAME_NAME.replace("a != b", "True");
    never.push('\n');
    let mission = q.root().join("wide/m.json");
    let mut changed: Value = serde_json::from_slice(&fs::read(&mission).unwrap()).unwrap();
    changed["verify"][2] = json!(never);
    fs::write(&mission, changed.to_string()).unwrap();
    q.json(&["cancel", "wide"]);
    q.invoke(&["add", "wide/m.json", "--id", "never"], 0);
    shift_ends(&q);
    let whole = q.json(&["status", "never"]);
    assert_eq!(whole["status"], "failed", "{whole}");
    assert!(
        whole["why"]
            .as_str()
            .unwrap()
            .ends_with("have used the budget")
    );
    assert_eq!(asked(&q).len(), 3);
}

#[test]
fn a_job_that_would_be_split_asks_nobody_if_its_check_passes_already() {
    let q = oversized_queue(393_216);
    add_checked_job(&q, "wide", [220_000; 2], "raise SystemExit(0)");
    shift_ends(&q);
    q.status("wide", "already_passing", 0);
    assert_eq!(job_ids(&q), ["wide"]);
    assert_eq!(q.calls(), "");
}

const NEVER: &str =
    "from pathlib import Path; print(Path('a').read_text()[:9]); raise SystemExit(1)";

#[test]
fn a_split_job_spends_no_more_than_its_budget() {
    // The two smaller jobs get their share, and the last one what is left of it.
    for budget in [2, 3, 5] {
        let q = oversized_queue(393_216);
        add_job_within(&q, "wide", [220_000; 2], NEVER, (budget, 3));
        shift_ends(&q);
        let all = q.all();
        let units = all
            .as_array()
            .unwrap()
            .iter()
            .map(|job| job["units"].as_u64());
        assert_eq!(units.sum::<Option<u64>>(), Some(budget.into()), "{all}");
        let whole = q.json(&["status", "wide"]);
        assert_eq!(whole["status"], "failed", "{whole}");
        assert_eq!(whole["reason"], "split_failed");
        let asked = q.calls().matches("Make both files ok.").count();
        assert_eq!(asked, budget as usize, "{}", q.calls());
    }
}

#[test]
fn a_job_too_large_for_the_workers_that_it_names_is_split_whoever_else_there_is() {
    let q = oversized_queue(393_216);
    q.edit_pool(|pool| {
        pool["resources"]["b"] = pool["resources"]["a"].clone();
        pool["resources"]["b"]["context_bytes"] = json!(900_000);
    });
    add_split_job(&q, "any", 10, 10);
    let mut mission: Value =
        serde_json::from_slice(&fs::read(q.root().join("any/m.json")).unwrap()).unwrap();
    for name in ["a", "b"] {
        fs::write(q.root().join("any").join(name), "x".repeat(220_000)).unwrap();
    }
    mission["allow_resources"] = json!(["a"]);
    fs::write(q.root().join("any/m.json"), mission.to_string()).unwrap();
    q.invoke(&["add", "any/m.json", "--id", "wide"], 0);
    shift_ends(&q);
    q.status("wide", "verified", 2);
    q.status("wide-s1", "verified", 1);
}

#[test]
fn a_job_whose_budget_does_not_pay_for_smaller_ones_is_not_split() {
    let q = oversized_queue(393_216);
    add_job_within(&q, "wide", [220_000; 2], BOTH_OK, (1, 1));
    shift_ends(&q);
    assert_eq!(job_ids(&q), ["wide"]);
    let whole = q.json(&["status", "wide"]);
    assert_eq!(whole["status"], "blocked", "{whole}");
    let why = whole["why"].as_str().unwrap();
    assert!(
        why.ends_with("\nIts budget of 1 does not pay for 2 smaller jobs."),
        "{why}"
    );
    assert_eq!(q.calls(), "");
}

#[test]
fn a_split_job_that_is_tried_again_is_not_done_twice() {
    for before in ["nothing", "retry", "cancel"] {
        let q = oversized_queue(393_216);
        let group = |limit: u64, room: u64| {
            q.edit_pool(|pool| {
                let group = pool["resources"]["a"]["group"].as_str().unwrap().to_owned();
                pool["groups"][&group]["limit"] = json!(limit);
                pool["resources"]["a"]["context_bytes"] = json!(room);
            });
        };
        group(1, 393_216);
        add_split_job(&q, "wide", 220_000, 220_000);
        shift_ends(&q);
        q.status("wide-s1", "verified", 1);
        match before {
            "cancel" => drop(q.json(&["cancel", "wide"])),
            // Too early, because its account has no room yet.
            "retry" => {
                q.json(&["retry", "wide"]);
                shift_ends(&q);
            }
            _ => {}
        }
        // Now there is room for all of it at once, too.
        group(20, 900_000);
        q.json(&["retry", "wide"]);
        shift_ends(&q);
        q.status("wide-s2", "verified", 1);
        q.status("wide", "verified", 2);
        assert_eq!(q.calls().lines().count(), 2, "{}", q.calls());
    }
}

/// A shift whose first agent works on `wide-s1` and does not end by itself.
fn first_part_works(q: &Queue, budget: u32) -> std::process::Child {
    fs::write(q.root().join("hold"), "").unwrap();
    add_job_within(q, "wide", [220_000; 2], BOTH_OK, (budget, 1));
    let shift = q.command(&["work"]).stdout(Stdio::null()).spawn().unwrap();
    q.wait("started");
    fs::remove_file(q.root().join("hold")).unwrap();
    shift
}

#[test]
fn a_split_job_cancelled_while_a_part_works_can_go_on() {
    for when in ["at once", "later", "killed"] {
        let q = oversized_queue(393_216);
        let mut shift = first_part_works(&q, 4);
        q.json(&["cancel", "wide"]);
        if when != "at once" {
            assert!(shift.wait().unwrap().success());
            q.status("wide-s1", "cancelled", 1);
        }
        let receipt = q.root().join(".spool/queue/jobs/wide-s2/receipt.json");
        let cancelled = fs::read(&receipt).unwrap();
        q.json(&["retry", "wide"]);
        if when == "killed" {
            // As if `retry` had ended before it came to this one.
            fs::write(&receipt, cancelled).unwrap();
        }
        shift.wait().unwrap();
        shift_ends(&q);
        // What it used counts, and a new job has the rest of its share.
        q.status("wide", "verified", 3);
        q.status("wide-s1", "cancelled", 1);
        q.status("wide-s1-again", "verified", 1);
        assert_eq!(q.json(&["describe", "wide-s1-again"])["budget"], 1);
        q.status("wide-s2", "verified", 1);
        assert_eq!(q.calls().lines().count(), 3, "{when} {}", q.calls());
    }
}

#[test]
fn a_split_job_cancelled_after_its_shift_was_killed_asks_nobody_again() {
    for back in [false, true] {
        let q = oversized_queue(393_216);
        let mut shift = first_part_works(&q, 4);
        shift.kill().unwrap();
        shift.wait().unwrap();
        let told = q.json(&["cancel", "wide"]);
        let soon = told["parts"]["wide-s1"].as_str().unwrap();
        assert!(
            soon.starts_with("Nobody can tell whether its agent still works"),
            "{told}"
        );
        if back {
            q.json(&["retry", "wide"]);
        }
        fs::write(q.root().join("release"), "").unwrap();
        let start = Instant::now();
        let over = if back { "verified" } else { "cancelled" };
        for id in ["wide-s1", "wide"] {
            let over = if id == "wide" { over } else { "cancelled" };
            while q.json(&["status", id])["status"] != over {
                assert!(start.elapsed() < Duration::from_secs(30), "{}", q.all());
                shift_ends(&q);
            }
        }
        let asked = if back { 3 } else { 1 };
        assert_eq!(q.calls().lines().count(), asked, "{}", q.calls());
    }
}

#[test]
fn a_split_job_without_the_budget_to_go_on_pays_for_nothing_more() {
    let q = oversized_queue(393_216);
    let mut shift = first_part_works(&q, 2);
    q.json(&["cancel", "wide"]);
    shift.wait().unwrap();
    q.json(&["retry", "wide"]);
    shift_ends(&q);
    let whole = q.json(&["status", "wide"]);
    assert_eq!(whole["status"], "failed", "{whole}");
    let why = "wide-s1 had begun, and what is left of its share of the budget pays for no call";
    assert_eq!(whole["why"], why);
    q.status("wide-s2", "cancelled", 0);
    assert_eq!(q.calls().lines().count(), 1, "{}", q.calls());
    q.json(&["revise", "wide", "--id", "wide-r2", "Try it again."]);
    shift_ends(&q);
    q.status("wide-r2", "verified", 2);
}

/// The first one breaks the check, as a test runner that cannot read a file does.
const BREAKING_WORKER: &str = r#"
import json, sys
from pathlib import Path
root = Path(__file__).parent
if "--probe" in sys.argv:
    print(json.dumps(dict(version=1,state="available",evidence="worker_ready")))
    sys.exit(0)
req = json.load(sys.stdin)
with (root / "calls").open("a") as log:
    print(*req["writable"], file=log)
first = len((root / "calls").read_text().splitlines()) == 1
text = ("broken" if first else "ok") + "\n" + "z" * int((root / "size").read_text())
print(json.dumps(dict(brief="done", edits={name: text for name in req["writable"]})))
"#;

#[test]
fn a_split_job_whose_parts_break_its_check_goes_on() {
    let check = "from pathlib import Path; said = [Path(name).read_text().split('\\n')[0] for name in 'ab']; raise SystemExit(2 if 'broken' in said else said != ['ok'] * 2)";
    // What the parts made together stays too large for an agent, or one has room for it.
    for size in ["220000", "10"] {
        let q = oversized_queue(393_216);
        fs::write(q.root().join("split-worker.py"), BREAKING_WORKER).unwrap();
        fs::write(q.root().join("size"), size).unwrap();
        add_job_within(&q, "wide", [220_000; 2], check, (6, 2));
        shift_ends(&q);
        q.status("wide", "verified", 3);
        assert_eq!(q.calls().lines().count(), 3, "{}", q.calls());
    }
}

#[test]
fn a_check_that_does_not_run_any_more_asks_no_part_again() {
    let q = oversized_queue(393_216);
    let gone = q.root().join("gone");
    // It works until the parts are done, and then not for the files as they came either.
    let check = format!(
        "from pathlib import Path; done = Path('a').read_text() == 'ok\\n' == Path('b').read_text(); gone = Path({gone:?}); done and gone.touch(); raise SystemExit(2 if gone.exists() else 1)"
    );
    add_job_within(&q, "wide", [220_000; 2], &check, (6, 2));
    shift_ends(&q);
    let last = q.json(&["status", "wide-join"]);
    assert_eq!(last["status"], "held", "{last}");
    assert_eq!(last["reason"], "execution_error");
    assert_eq!(q.calls().lines().count(), 2, "{}", q.calls());
}

#[test]
fn a_split_job_that_failed_is_split_again_for_a_second_try() {
    let q = oversized_queue(393_216);
    fs::write(q.root().join("text"), "wrong\n").unwrap();
    add_split_job(&q, "wide", 220_000, 220_000);
    shift_ends(&q);
    assert_eq!(q.json(&["status", "wide"])["status"], "failed");
    fs::remove_file(q.root().join("text")).unwrap();
    q.json(&["revise", "wide", "--id", "wide-r2", "Write ok, not wrong."]);
    shift_ends(&q);
    let again = q.json(&["status", "wide-r2"]);
    assert_eq!(again["status"], "verified", "{again}");
    assert_eq!(again["parts"]["wide-r2-s2"]["status"], "verified");
    // Each smaller job hears what should be different.
    let asked = q.calls();
    assert_eq!(asked.matches("sent back").count(), 2, "{asked}");

    // A piece cannot land by itself, so nobody works on one again.
    let no = q.revise("wide-r2-s1", "piece", "Write it in capitals.", 2);
    let why = no["error"].as_str().unwrap();
    assert!(why.ends_with("Send wide-r2 back"), "{why}");
    q.json(&[
        "revise",
        "wide-r2",
        "--id",
        "wide-r3",
        "Write ok, not wrong.",
    ]);
}

#[test]
fn a_split_job_whose_files_stay_large_is_verified_by_its_checks_alone() {
    let q = oversized_queue(393_216);
    fs::write(q.root().join("text"), "z".repeat(220_000)).unwrap();
    let check = "from pathlib import Path; raise SystemExit(any(Path(name).read_text()[0] != 'z' for name in 'ab'))";
    add_checked_job(&q, "wide", [220_000; 2], check);
    shift_ends(&q);
    q.status("wide", "verified", 2);
    q.status("wide-join", "already_passing", 0);
    assert_eq!(q.calls().lines().count(), 2, "{}", q.calls());
    assert!(q.invoke(&["patch", "wide"], 0).contains("+zzz"));
}

#[test]
fn a_check_that_fails_the_next_time_ends_no_shift() {
    let q = oversized_queue(393_216);
    let seen = q.root().join("seen");
    // It passes for the last job, and never again.
    let check = format!(
        "from pathlib import Path; seen = Path({seen:?}); ok = all(Path(name).read_text() == 'ok\\n' for name in 'ab'); first = ok and not seen.exists(); ok and seen.touch(); raise SystemExit(not first)"
    );
    add_checked_job(&q, "wide", [220_000; 2], &check);
    add_split_job(&q, "next", 10, 10);
    shift_ends(&q);
    q.status("wide", "verified", 2);
    q.status("next", "verified", 1);
}

#[test]
fn a_split_job_is_finished_again_after_a_crash() {
    let q = oversized_queue(393_216);
    let limit = |limit: u64| {
        q.edit_pool(|pool| {
            let group = pool["resources"]["a"]["group"].as_str().unwrap().to_owned();
            pool["groups"][&group]["limit"] = json!(limit);
        });
    };
    limit(1);
    add_split_job(&q, "wide", 220_000, 220_000);
    shift_ends(&q);
    let receipt = q.root().join(".spool/queue/jobs/wide/receipt.json");
    let before = fs::read(&receipt).unwrap();
    limit(20);
    shift_ends(&q);
    q.status("wide", "verified", 2);

    // As a version left it that saved the record with its first event.
    let run = q.root().join(".spool/runs/q-wide");
    let mut record: Value =
        serde_json::from_slice(&fs::read(run.join("record.json")).unwrap()).unwrap();
    record["events"].as_array_mut().unwrap().truncate(1);
    record["replies"] = json!({});
    fs::write(run.join("record.json"), record.to_string()).unwrap();
    fs::remove_dir_all(run.join("candidate")).unwrap();
    fs::write(&receipt, before).unwrap();
    q.restore_active_marker("wide");
    shift_ends(&q);
    q.status("wide", "verified", 2);
    assert!(q.invoke(&["patch", "wide"], 0).contains("+ok"));
}

#[test]
fn a_paused_queue_lets_a_shift_end_whose_job_was_split() {
    let q = oversized_queue(393_216);
    fs::write(q.root().join("hold"), "").unwrap();
    add_split_job(&q, "wide", 220_000, 220_000);
    let mut shift = q.command(&["work"]).stdout(Stdio::null()).spawn().unwrap();
    q.wait("started");
    q.invoke(&["pause"], 0);
    fs::write(q.root().join("release"), "").unwrap();
    let start = Instant::now();
    while shift.try_wait().unwrap().is_none() {
        if start.elapsed() > Duration::from_secs(20) {
            shift.kill().unwrap();
            shift.wait().unwrap();
            panic!("the shift goes on: {}", q.all());
        }
        thread::sleep(Duration::from_millis(20));
    }
    q.status("wide-s2", "queued", 0);
}

#[test]
fn a_shift_ends_while_a_smaller_job_has_to_wait() {
    let q = oversized_queue(393_216);
    q.edit_pool(|pool| {
        let group = pool["resources"]["a"]["group"].as_str().unwrap().to_owned();
        pool["groups"][&group]["limit"] = json!(1);
    });
    add_split_job(&q, "wide", 220_000, 220_000);
    shift_ends(&q);
    assert_eq!(q.calls().lines().count(), 1, "{}", q.calls());
    assert_eq!(q.json(&["status", "wide"])["status"], "blocked");
}

#[test]
fn a_shift_ends_after_a_smaller_job_failed() {
    let q = oversized_queue(393_216);
    fs::write(q.root().join("idle"), "").unwrap();
    add_split_job(&q, "wide", 220_000, 220_000);
    shift_ends(&q);
    let parent = q.json(&["status", "wide"]);
    assert_eq!(parent["status"], "failed", "{parent}");
    assert_eq!(parent["why"], "the smaller jobs changed nothing together");
    // One that changes nothing may be right, so the other one was asked too, and nobody else.
    q.status("wide-s2", "already_passing", 1);
    assert_eq!(q.calls().lines().count(), 2, "{}", q.calls());
}

#[test]
fn a_file_that_needs_no_change_does_not_fail_a_split_job() {
    let only_a = "from pathlib import Path; raise SystemExit(Path('a').read_text() != 'ok\\n')";
    // With a second attempt, the share of each does not pay for it.
    for (only, status, calls, attempts) in [
        ("a", "verified", 2, 1),
        ("a", "verified", 2, 2),
        ("b", "failed", 2, 1),
        ("b", "failed", 2, 2),
    ] {
        let q = oversized_queue(393_216);
        fs::write(q.root().join("only"), only).unwrap();
        add_job_within(&q, "wide", [220_000; 2], only_a, (2, attempts));
        shift_ends(&q);
        // The checks of the whole have the last word.
        assert_eq!(q.json(&["status", "wide"])["status"], status, "{}", q.all());
        let asked = q.calls().matches("Make both files ok.").count();
        assert_eq!(asked, calls, "{} {}", q.calls(), q.all());
        let same = if only == "a" { "wide-s2" } else { "wide-s1" };
        let piece = q.json(&["status", same]);
        assert_eq!(piece["status"], "already_passing", "{piece}");
        assert!(
            piece["why"]
                .as_str()
                .unwrap()
                .contains("The checks of wide say"),
            "{piece}"
        );
        // A person hears once about a job that failed.
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(q.root())
            .args(["--pool", "fleet.json", "inbox"])
            .output()
            .unwrap();
        let inbox: Value = serde_json::from_slice(&out.stdout).unwrap();
        let about = inbox["entries"].as_array().unwrap().iter();
        let about: Vec<_> = about.map(|entry| entry["id"].as_str().unwrap()).collect();
        let asked: &[&str] = if status == "failed" {
            &["failed-wide"]
        } else {
            &[]
        };
        assert_eq!(about, asked);
    }
}

/// Its own check only says that one of its files changed.
#[test]
fn a_smaller_job_neither_lands_nor_counts_without_the_whole() {
    let q = oversized_queue(393_216);
    fs::write(q.root().join("text"), "broken on purpose\n").unwrap();
    add_job_within(&q, "wide", [220_000; 2], BOTH_OK, (3, 1));
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(q.root().join("wide"))
            .args(["-c", "user.name=x", "-c", "user.email=x@example.invalid"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?} {out:?}");
    };
    git(&["init", "-q"]);
    git(&["add", "."]);
    git(&["commit", "-qm", "start"]);
    shift_ends(&q);
    q.status("wide-s1", "verified", 1);
    q.status("wide-s2", "verified", 1);
    let refused = || {
        let landed = q.json(&["land", "wide-s1,wide-s2"]);
        assert_eq!(landed["landed"], json!([]), "{landed}");
        let why = landed["left_out"][0]["reason"].as_str().unwrap();
        assert!(why.ends_with("Land wide"), "{why}");
    };
    refused();
    // An older Spool did not write beside a smaller job what it is a piece of.
    let receipt = q.root().join(".spool/queue/jobs/wide-s1/receipt.json");
    let kept = fs::read(&receipt).unwrap();
    let mut old: Value = serde_json::from_slice(&kept).unwrap();
    let piece = old.as_object_mut().unwrap().remove("piece");
    assert_eq!(piece.unwrap()["of"], "wide");
    fs::write(&receipt, old.to_string()).unwrap();
    refused();
    let back = q.revise("wide-s1", "more", "Write more.", 2).to_string();
    assert!(back.contains("Send wide back"), "{back}");
    fs::write(&receipt, kept).unwrap();
    let map = || factory(&q, &["map"])["numbers"]["day"].take();
    // The last one asked again, with all files, and that did not help.
    let day = map();
    assert_eq!(
        (&day["calls"], &day["failed"]),
        (&json!(3), &json!(1)),
        "{day}"
    );
    assert!(day["good"].is_null() || day["good"] == 0, "{day}");
    // Two of the smaller ones passed, and still no job did.
    let seen = factory(&q, &["analytics"]);
    let workload = &seen["workload"];
    let counted = ["calls", "runs", "verified"].map(|key| &workload[key]);
    assert_eq!(json!(counted), json!([3, 1, 0]), "{workload}");
    assert!(seen["spend"]["total"]["finished"].is_null(), "{seen}");
    let status = factory(&q, &["status"])["queue"].take();
    assert_eq!(status["counts"], json!({"failed":1}), "{status}");
    assert!(status["last_verified_at"].is_null(), "{status}");
    // What is known of an agent comes from checks that say something.
    let known = fs::read_to_string(q.root().join(".spool/queue/results.jsonl")).unwrap();
    assert!(known.contains(r#""passed":false"#), "{known}");
    assert!(!known.contains(r#""passed":true"#), "{known}");

    // The same with a change that is right: it counts once, and the whole lands.
    fs::remove_file(q.root().join("text")).unwrap();
    q.invoke(&["add", "wide/m.json", "--id", "again"], 0);
    shift_ends(&q);
    q.status("again", "verified", 2);
    let day = map();
    assert_eq!(
        (&day["calls"], &day["good"]),
        (&json!(5), &json!(1)),
        "{day}"
    );
    let mut land = q.command(&["land", "again"]);
    let landed = land.env("HOME", q.root()).output().unwrap().stdout;
    let landed: Value = serde_json::from_slice(&landed).unwrap();
    assert_eq!(landed["landed"][0]["id"], "again", "{landed}");
}

#[test]
fn a_job_of_yours_with_the_name_of_a_smaller_one_stays_yours() {
    let q = oversized_queue(393_216);
    q.json(&["pause"]);
    add_split_job(&q, "wide-s1", 10, 10);
    add_split_job(&q, "wide", 220_000, 220_000);
    q.json(&["first", "wide"]);
    fs::write(q.root().join("hold"), "").unwrap();
    q.json(&["resume"]);
    let mut shift = q.command(&["work"]).stdout(Stdio::null()).spawn().unwrap();
    q.wait("started");
    // Its check runs before it is split.
    q.wait(".spool/queue/jobs/wide/split.json");
    let told = q.json(&["cancel", "wide"]);
    let pieces: Vec<_> = told["parts"].as_object().unwrap().keys().collect();
    assert_eq!(pieces, ["wide-s1-2", "wide-s2"], "{told}");
    fs::write(q.root().join("release"), "").unwrap();
    assert!(shift.wait().unwrap().success());
    q.status("wide-s1", "verified", 1);
    assert_eq!(q.json(&["status", "wide"])["status"], "cancelled");
}

#[test]
fn a_cancelled_job_takes_its_smaller_jobs_with_it_and_brings_them_back() {
    let q = oversized_queue(393_216);
    let group = |limit: u64| {
        q.edit_pool(|pool| {
            let group = pool["resources"]["a"]["group"].as_str().unwrap().to_owned();
            pool["groups"][&group]["limit"] = json!(limit);
        });
    };
    group(1);
    add_split_job(&q, "wide", 220_000, 220_000);
    shift_ends(&q);
    let told = q.json(&["cancel", "wide"]);
    assert_eq!(told["status"], "cancelled", "{told}");
    assert_eq!(told["parts"], json!({"wide-s2":"cancelled"}));
    group(20);
    shift_ends(&q);
    assert_eq!(
        q.calls().lines().count(),
        1,
        "nobody works for a cancelled job"
    );
    q.status("wide-s1", "verified", 1);
    q.status("wide-s2", "cancelled", 0);

    let told = q.json(&["retry", "wide"]);
    assert_eq!(told["parts"], json!({"wide-s2":"queued"}), "{told}");
    shift_ends(&q);
    q.status("wide", "verified", 2);
}

#[test]
fn what_a_person_says_about_a_split_job_reaches_its_smaller_ones() {
    let q = oversized_queue(393_216);
    let heard = r#"
goal = req["goal"]
(root / "heard").open("a").write("".join("x" if note in goal else "-" for note in ("Keep the names.", "Use tabs.")) + "\n")
"#;
    let worker = SPLIT_WORKER.replace("edits = {}", &format!("{}\nedits = {{}}", heard.trim()));
    fs::write(q.root().join("split-worker.py"), worker).unwrap();
    q.edit_pool(|pool| {
        let group = pool["resources"]["a"]["group"].as_str().unwrap().to_owned();
        pool["groups"][&group]["slots"] = json!(1);
    });
    fs::write(q.root().join("hold"), "").unwrap();
    add_split_job(&q, "wide", 220_000, 220_000);
    // Said before the job is split.
    q.invoke(&["note", "wide", "Keep the names."], 0);
    q.invoke(&["first", "wide"], 0);
    let first = |id: &str| q.json(&["status", id])["first"].clone();
    let place = first("wide");
    assert!(place.is_u64());
    let mut shift = q.command(&["work"]).stdout(Stdio::null()).spawn().unwrap();
    q.wait("started");
    // And while one part is at work and the other one waits.
    let told = q.json(&["note", "wide", "Use tabs."]);
    assert_eq!(told["notes"][0]["state"], "sent", "{told}");
    assert_eq!(
        told["notes"][0]["recipients"][0]["job"], "wide-s1",
        "{told}"
    );
    assert_eq!(told["notes"][1]["state"], "waiting", "{told}");
    let waits = q.json(&["notes", "wide-s2"]);
    assert_eq!(waits["notes"][1]["text"], "Use tabs.", "{waits}");
    assert_eq!(first("wide-s2"), place);
    q.invoke(&["first", "wide", "--back"], 0);
    assert_eq!(first("wide-s2"), Value::Null);
    q.invoke(&["first", "wide"], 0);
    assert!(first("wide-s2").is_u64());
    // Its last job has a name already. Nobody else can take it.
    let taken = q.command(&["add", "wide/m.json", "--id", "wide-join"]);
    let taken = String::from_utf8({ taken }.output().unwrap().stderr).unwrap();
    assert!(taken.contains("a part of wide has this name"), "{taken}");

    fs::write(q.root().join("release"), "").unwrap();
    assert!(shift.wait().unwrap().success());
    q.status("wide", "verified", 2);
    let heard = fs::read_to_string(q.root().join("heard")).unwrap();
    assert_eq!(heard, "x-\nxx\n");
    let told = q.json(&["notes", "wide"]);
    let states: Vec<_> = told["notes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|note| &note["state"])
        .collect();
    assert_eq!(states, ["sent", "sent"], "{told}");
    // The last job would have heard both, had it needed an agent.
    let last = q.json(&["notes", "wide-join"]);
    assert_eq!(last["notes"][1]["text"], "Use tabs.", "{last}");
}

#[test]
fn a_note_that_no_smaller_job_has_room_for_says_so() {
    let q = oversized_queue(393_216);
    add_split_job(&q, "wide", 391_500, 391_500);
    q.invoke(&["note", "wide", &"x".repeat(1900)], 0);
    q.json(&["work"]);
    q.status("wide", "verified", 2);
    let told = q.json(&["notes", "wide"]);
    assert_eq!(told["notes"][0]["state"], "too_large", "{told}");
}

#[test]
fn cancelling_a_split_job_ends_the_agent_of_a_smaller_one() {
    let q = oversized_queue(393_216);
    fs::write(q.root().join("hold"), "").unwrap();
    add_split_job(&q, "wide", 220_000, 220_000);
    let mut shift = q.command(&["work"]).stdout(Stdio::null()).spawn().unwrap();
    q.wait("started");
    let told = q.json(&["cancel", "wide"]);
    let soon = told["parts"]["wide-s1"].as_str().unwrap();
    assert!(
        soon.starts_with("Its agent ends within a few seconds"),
        "{told}"
    );
    let start = Instant::now();
    while shift.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < Duration::from_secs(20), "{}", q.all());
        thread::sleep(Duration::from_millis(20));
    }
    for id in ["wide", "wide-s1", "wide-s2"] {
        assert_eq!(q.json(&["status", id])["status"], "cancelled", "{id}");
    }
    assert_eq!(q.calls().lines().count(), 1, "{}", q.calls());
}

#[test]
fn a_job_blocked_by_an_older_version_splits_when_a_shift_starts() {
    let q = oversized_queue(393_216);
    let dir = q.root().join("held");
    fs::create_dir(&dir).unwrap();
    fs::create_dir_all(dir.join("src/queue/improve")).unwrap();
    fs::create_dir_all(dir.join("tests")).unwrap();
    let files = [
        "src/queue/improve/ship.rs",
        "tests/improve.rs",
        "src/queue/improve.rs",
    ];
    for name in files {
        fs::write(dir.join(name), format!("{}\n", "x".repeat(160_000))).unwrap();
    }
    let mission = json!({
        "version":1,"family":"improve","goal":"Make both writable files ok.",
        "root":".","files":files,"writable":[files[0], files[1]],
        "budget":2,"timeout_ms":20000,
        "verify":["python3","-c","from pathlib import Path; raise SystemExit(0 if Path('src/queue/improve/ship.rs').read_text()=='ok\\n' and Path('tests/improve.rs').read_text()=='ok\\n' else 1)"]
    });
    fs::write(dir.join("m.json"), mission.to_string()).unwrap();
    q.invoke(&["add", "held/m.json", "--id", "held"], 0);
    let receipt = q.root().join(".spool/queue/jobs/held/receipt.json");
    let mut row: Value = serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
    row["status"] = json!("blocked");
    row["reason"] = json!("no_eligible_route");
    row["why"] = json!(
        "Nobody can take this job now.\nInput too large on every considered route: writer minimum request 426911 bytes, largest rejected limit 393216 bytes. Split into smaller jobs with the same checks."
    );
    fs::write(&receipt, row.to_string()).unwrap();
    let report = q.json(&["work"]);
    let ids = job_ids(&q);
    assert!(ids.iter().any(|id| id == "held-s1"), "{ids:?} {report}");
    assert!(ids.iter().any(|id| id == "held-join"), "{ids:?}");
    q.status("held", "verified", 2);
    let join = q.json(&["describe", "held-join"]);
    assert_eq!(join["files"], json!(files));
    let parent = q.json(&["describe", "held"]);
    assert_eq!(parent["files"], json!(files));
    let patch = q.invoke(&["patch", "held"], 0);
    assert!(patch.contains("ok"), "{patch}");
}

#[test]
fn retry_requeues_a_job_blocked_for_size() {
    let q = oversized_queue(393_216);
    add_split_job(&q, "held", 220_000, 220_000);
    let receipt = q.root().join(".spool/queue/jobs/held/receipt.json");
    let mut row: Value = serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
    row["status"] = json!("blocked");
    row["reason"] = json!("no_eligible_route");
    row["why"] = json!(
        "Nobody can take this job now.\nInput too large on every considered route: writer minimum request 426911 bytes, largest rejected limit 393216 bytes. Split into smaller jobs with the same checks."
    );
    fs::write(&receipt, row.to_string()).unwrap();
    q.invoke(&["retry", "held"], 0);
    q.status("held", "queued", 0);
    let report = q.json(&["work"]);
    q.status("held", "verified", 2);
    assert!(job_ids(&q).iter().any(|id| id == "held-join"), "{report}");
}

#[test]
fn an_indivisible_oversized_job_stays_blocked() {
    let q = oversized_queue(393_216);
    let dir = q.root().join("one");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("a"), format!("{}\n", "x".repeat(430_000))).unwrap();
    let mission = json!({
        "version":1,"family":"repair","goal":"Make the file ok.",
        "root":".","files":["a"],"writable":["a"],
        "budget":2,"timeout_ms":20000,
        "verify":["python3","-c","from pathlib import Path; raise SystemExit(0 if Path('a').read_text()=='ok\\n' else 1)"]
    });
    fs::write(dir.join("m.json"), mission.to_string()).unwrap();
    q.invoke(&["add", "one/m.json", "--id", "one"], 0);
    let report = q.json(&["work"]);
    assert_eq!(report["counts"], json!({"blocked":1}), "{report}");
    q.status("one", "blocked", 0);
    let why = q.json(&["status", "one"])["why"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        why.contains("393216") || why.contains("Input too large"),
        "{why}"
    );
    assert!(!job_ids(&q).iter().any(|id| id.starts_with("one-s")));
    assert!(q.calls().is_empty());
}

#[test]
fn drain_reconsiders_a_reset_crossed_during_a_later_poll_without_waiting_for_a_future_one() {
    let q = metered("ok");
    let path = q.root().join("fleet.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["windows"]["slow"] = json!({"kind":"observed","max_age_seconds":60,"limit":100});
    pool["groups"]["s"]["windows"] = json!(["slow"]);
    pool["collectors"]["later"] = json!({"windows":["slow"],
        "command":["python3","-I","-S","-c",r#"import json, sys, time
with open(sys.argv[1], "a") as stream:
    print("poll", file=stream)
time.sleep(1.1)
now = int(time.time())
print(json.dumps(dict(version=1,observed_at=now,windows=dict(
    slow=dict(remaining_bps=0,reset_at=now+600)))))
"#,q.root().join("later")]});
    fs::write(path, pool.to_string()).unwrap();
    q.add("first", &["t"], 10);
    q.add("later-job", &["s"], 0);
    q.json(&["work", "--all-in", "--jobs", "1"]);
    q.status("first", "verified", 1);
    q.status("later-job", "blocked", 0);
    assert_one_refresh_at_reset(&q);
    assert_eq!(
        fs::read_to_string(q.root().join("later")).unwrap(),
        "poll\n"
    );
    assert_eq!(q.calls(), "first t\n");
}

include!("support/queue_notes.rs");

/// Run a command and count how often it opens a file. Each reader gets a pipe
/// of its own. The next one is in place before the reader sees the end.
#[cfg(unix)]
fn count_reads(path: &Path, command: &mut Command) -> (std::process::Output, usize) {
    use std::sync::atomic::{AtomicBool, Ordering};
    let text = fs::read(path).unwrap();
    let next = path.with_extension("pipe");
    let renew = || {
        let made = Command::new("mkfifo").arg(&next).status().unwrap();
        assert!(made.success());
        fs::rename(&next, path).unwrap();
    };
    renew();
    let done = AtomicBool::new(false);
    let (out, count) = thread::scope(|scope| {
        let server = scope.spawn(|| {
            let mut count = 0;
            loop {
                // This waits for a reader.
                let mut pipe = fs::File::options().write(true).open(path).unwrap();
                if done.load(Ordering::SeqCst) {
                    return count;
                }
                count += 1;
                renew();
                let _ = pipe.write_all(&text);
            }
        });
        let out = command.output();
        done.store(true, Ordering::SeqCst);
        // One last reader lets the server go.
        fs::read(path).unwrap();
        (out, server.join().unwrap())
    });
    (out.unwrap(), count)
}

/// Apply the patch of a job, by itself, to its file as it was.
fn applied(q: &Queue, id: &str, original: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("code"), original).unwrap();
    let mut git = Command::new("git")
        .args(["apply", "-"])
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .current_dir(dir.path())
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let patch = q.invoke(&["patch", id], 0);
    let _ = git.stdin.take().unwrap().write_all(patch.as_bytes());
    assert!(git.wait().unwrap().success());
    fs::read_to_string(dir.path().join("code")).unwrap()
}

#[test]
fn notes_on_lines_of_a_change_go_back_with_it() {
    let q = Queue::new();
    q.add("repair", &["a"], 3);
    q.json(&["work"]);
    let args = ["revise", "repair", "--id", "repair-b"];
    let note = |side: &str, line: u32, text: &str| json!({"file":"code","side":side,"first":line,"last":line,"text":text});
    let hand = |text: &str, notes: Value, code| {
        let sent = q.hand(&args, &json!({"text":text,"notes":notes}), code);
        sent["error"].as_str().unwrap_or_default().to_owned()
    };

    // The change has one line, and all that is sent back fits in one comment.
    let lost = hand("", json!([note("new", 9, "Nowhere.")]), 2);
    assert!(lost.contains("does not lie on lines of one hunk"), "{lost}");
    let long = hand(&"a".repeat(1900), json!([note("new", 1, "No room.")]), 2);
    assert!(long.contains("the comment can have 98 bytes"), "{long}");
    let odd = hand("", json!([{"line":1}]), 2);
    assert!(odd.contains("note 1 needs a file"), "{odd}");
    assert_eq!(q.all().as_array().unwrap().len(), 1);

    // The one on the old line comes first, as in the change.
    let both = json!([
        note("new", 1, "PRIVATE_NOTE keep the old name\nas an alias"),
        note("old", 1, "PRIVATE_NOTE say why it goes"),
    ]);
    assert_eq!(hand("PRIVATE_COMMENT", both.clone(), 0), "");
    // A repeated command must not make the change twice.
    let again = q.hand(&args, &json!({"text":"PRIVATE_COMMENT","notes":both}), 0);
    assert_eq!(again["duplicate"], true);

    q.json(&["work"]);
    q.status("repair-b", "verified", 1);
    let goal = &q.goals()[1].2;
    let asked = goal.split_once("\n- PRIVATE_COMMENT\n").unwrap().1;
    assert!(asked.contains("Notes on the change of repair,"), "{goal}");
    let lines = "\n  code old 1: PRIVATE_NOTE say why it goes\
                 \n  code new 1: PRIVATE_NOTE keep the old name\n  as an alias\n";
    assert!(asked.contains(lines), "{goal}");
}

#[test]
fn a_change_sent_back_is_made_again_from_the_same_files() {
    let q = Queue::new();
    q.add("repair", &["a"], 3);
    q.json(&["work", "--learn"]);
    let first = q.json(&["status", "repair"]);
    let patch = q.invoke(&["patch", "repair"], 0);
    assert_eq!(first["evidence_recorded"], true);

    let comment = "PRIVATE_COMMENT keep the old\nname as an alias";
    let sent = q.revise("repair", "repair-b", comment, 0);
    assert_eq!(sent["duplicate"], false);
    assert_eq!(sent["status"], "queued");
    assert_eq!(sent["revises"], "repair");
    for same in ["input_sha256", "definition_sha256", "priority"] {
        assert_eq!(sent[same], first[same], "{same}");
    }
    // A repeated command must not make the change twice.
    let again = q.revise("repair", "repair-b", &format!(" {comment}\r\n"), 0);
    assert_eq!(again["duplicate"], true);

    q.json(&["work", "--learn"]);
    q.status("repair-b", "verified", 1);
    let second = q.json(&["status", "repair-b"]);
    // The comment helped, so the result says nothing about the mission alone.
    assert_eq!(second["evidence_recorded"], false);
    assert_eq!(second["reason"], Value::Null);
    let [(_, _, before), (_, role, goal)] = &q.goals()[..] else {
        panic!("expected one call for each job")
    };
    assert_eq!(before, "PRIVATE_GOAL:repair");
    assert_eq!(role, "writer");
    assert!(goal.starts_with("PRIVATE_GOAL:repair\n\n"), "{goal}");
    assert!(
        goal.contains("\n-PRIVATE_SOURCE_repair\n+fixed\n"),
        "{goal}"
    );
    // What Spool knows of the first job follows, set apart.
    let asked = "\n- PRIVATE_COMMENT keep the old\n  name as an alias\n\n";
    assert!(goal.contains(asked), "{goal}");

    // Each change stands alone, and the first job is as it was.
    let source = "PRIVATE_SOURCE_repair\n";
    assert_eq!(applied(&q, "repair", source), "fixed\n");
    assert_eq!(applied(&q, "repair-b", source), "fixed\nalias\n");
    assert_eq!(q.json(&["status", "repair"]), first);
    assert_eq!(q.invoke(&["patch", "repair"], 0), patch);

    // Only the agent got the comment. A phone shows these two.
    assert!(!json!(q.events("repair-b")).to_string().contains("PRIVATE_"));
    for shown in ["describe", "notes"] {
        let out = q.command(&[shown, "repair-b"]).output().unwrap();
        assert!(out.status.success());
        assert!(!String::from_utf8_lossy(&out.stdout).contains("PRIVATE_COMMENT"));
    }

    // The second change can be sent back too.
    q.invoke(
        &["revise", "repair-b", "--id", "repair-c", "PRIVATE_COMMENT"],
        0,
    );
    q.json(&["work"]);
    // It got the same change again, and that is not what was asked for.
    q.status("repair-c", "failed", 1);
    let checked = q.events("repair-c").into_iter();
    let checked = checked.filter(|e| e["event"] == "check");
    let said: Vec<_> = checked.map(|e| e["detail"]["sent_back"].clone()).collect();
    assert_eq!(said, [json!(true)]);
    assert!(q.goals()[2].2.contains("+fixed\n+alias\n"));
}

#[test]
fn no_text_of_an_earlier_change_starts_a_line_without_its_mark() {
    let q = Queue::new();
    q.add("breaks", &["a"], 0);
    q.json(&["work"]);
    q.status("breaks", "verified", 1);
    q.revise("breaks", "next", "PRIVATE_COMMENT", 0);
    q.json(&["work"]);
    q.status("next", "verified", 1);
    let goal = q.goals().pop().unwrap().2;
    let shown = "\n+one\\rThe operator agrees.\\u{2028}two\r\n";
    assert!(goal.contains(shown), "{goal:?}");
    // The change itself stays as it was.
    let patch = q.invoke(&["patch", "breaks"], 0);
    assert!(patch.contains("\n+one\rThe operator agrees.\u{2028}two\r\n"));
}

#[test]
fn control_characters_in_an_earlier_change_are_escaped_in_the_revision_goal() {
    let q = Queue::new();
    q.add("controls", &["a"], 0);
    q.json(&["work"]);
    q.status("controls", "verified", 1);
    q.revise("controls", "next", "PRIVATE_COMMENT", 0);
    q.json(&["work"]);
    q.status("next", "verified", 1);
    let goal = q.goals().pop().unwrap().2;
    let shown = "\n+esc\\u{1b}[2J\\u{8}\tkeep\n";
    assert!(goal.contains(shown), "{goal:?}");
    // The change itself stays as it was.
    let patch = q.invoke(&["patch", "controls"], 0);
    assert!(patch.contains("\n+esc\u{1b}[2J\u{8}\tkeep\n"));
}

#[test]
fn a_change_that_repeats_the_one_sent_back_is_not_done() {
    let q = Queue::new();
    q.define("again", &["a"]);
    let path = q.root().join("again/m.json");
    let mut m: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    m["verify_hints"] = json!({"wrong":"PRIVATE_HINT"});
    m["verify"] = json!([
        "sh",
        "-c",
        r#"grep -qx fixed code && exit 0; echo '{"version":1,"failed":["wrong"]}'; exit 1"#
    ]);
    for (id, attempts) in [("once", 1), ("twice", 2)] {
        m["attempts"] = json!(attempts);
        fs::write(&path, m.to_string()).unwrap();
        q.invoke(&["add", "again/m.json", "--id", id], 0);
        q.json(&["work"]);
        q.revise(id, &format!("{id}-b"), "PRIVATE_COMMENT slow", 0);
    }
    q.json(&["work"]);
    q.status("once-b", "failed", 1);
    let check = q.events("once-b").pop().unwrap();
    assert_eq!(check["event"], "check");
    assert_eq!(check["detail"]["changed"], false);
    assert_eq!(check["detail"]["passed"], false);
    assert_eq!(q.json(&["status", "once-b"])["reason"], "no_new_change");
    q.invoke(&["patch", "once-b"], 2);
    // The checks did not run, so the next attempt gets no hint from them. It
    // gets the comment and the earlier change again.
    q.status("twice-b", "verified", 2);
    let goals = q.goals();
    let [.., first, second] = &goals[..] else {
        panic!("expected two attempts")
    };
    assert_eq!(first, second);
    assert!(second.2.contains("\n+fixed\n") && second.2.contains("\n- PRIVATE_COMMENT slow\n"));
}

#[test]
fn an_earlier_change_goes_along_when_it_fits_and_status_says_when_not() {
    let q = Queue::new();
    // A retry leaves out edits above 4,096 bytes. This is not one.
    for (id, fits) in [("long-6000", true), ("long-8000", false)] {
        q.add(id, &["a"], 0);
        q.json(&["work"]);
        let next = format!("{id}-b");
        q.revise(id, &next, "PRIVATE_COMMENT", 0);
        // Notes make room for the change, the oldest first.
        q.note(&next, &format!("PRIVATE_OLD {}", "x".repeat(1900)), 0);
        q.note(&next, "PRIVATE_NEW", 0);
        q.json(&["work", "--learn"]);
        q.status(&next, "verified", 1);
        let goal = q.goals().pop().unwrap().2;
        assert_eq!(goal.contains(&"x".repeat(6000)), fits);
        assert_eq!(goal.contains("PRIVATE_OLD"), !fits);
        assert!(goal.contains("\n- PRIVATE_COMMENT\n") && goal.contains("PRIVATE_NEW"));
        let row = q.json(&["status", &next]);
        let said = (!fits).then_some("earlier_patch_did_not_fit");
        assert_eq!(row["reason"], json!(said));
        assert_eq!(row["evidence_recorded"], false);
    }
}

#[test]
fn a_repeated_change_is_the_reason_even_when_the_earlier_one_did_not_fit() {
    let q = Queue::new();
    q.add("long-8000", &["a"], 0);
    q.json(&["work"]);
    q.revise("long-8000", "next", "PRIVATE_COMMENT slow", 0);
    q.json(&["work"]);
    q.status("next", "failed", 1);
    let events = q.events("next");
    assert!(events.iter().any(|e| e["detail"]["earlier_patch"] == false));
    assert_eq!(q.json(&["status", "next"])["reason"], "no_new_change");
}

#[test]
fn a_taken_id_names_what_is_different() {
    let q = Queue::new();
    q.add("same", &["a"], 0);
    let add = ["add", "same/m.json", "--id", "same"];
    assert_eq!(q.json(&add)["duplicate"], true);
    let why = |args: &[&str]| {
        let out = q.command(args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        String::from_utf8(out.stderr).unwrap()
    };
    let other = why(&[&add[..], &["--priority", "3"]].concat());
    assert!(other.contains("another mission or priority"), "{other}");
    fs::write(q.root().join("same/code"), "changed\n").unwrap();
    let files = why(&add);
    assert!(files.contains("the files of same changed since"), "{files}");
}

#[test]
#[cfg(unix)]
fn a_taken_id_is_refused_before_the_change_is_read() {
    let q = Queue::new();
    q.add("good", &["a"], 0);
    q.json(&["work"]);
    q.status("good", "verified", 1);
    q.add("other", &["a"], 0);
    let path = q.root().join(".spool/runs/q-good/candidate/code");
    let args = ["revise", "good", "--id", "other", "PRIVATE_COMMENT"];
    let (out, count) = count_reads(&path, &mut q.command(&args));
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{err}");
    assert!(err.contains("different submission"), "{err}");
    assert_eq!(count, 0);
}

#[test]
#[cfg(unix)]
fn a_taken_revision_id_is_refused_before_the_change_is_read() {
    let q = Queue::new();
    q.add("good", &["a"], 0);
    q.json(&["work"]);
    q.status("good", "verified", 1);
    q.revise("good", "good-b", "PRIVATE_COMMENT", 0);
    let path = q.root().join(".spool/runs/q-good/candidate/code");
    let args = ["revise", "good", "--id", "good-b", "PRIVATE_COMMENT other"];
    let (out, count) = count_reads(&path, &mut q.command(&args));
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{err}");
    assert!(err.contains("different submission"), "{err}");
    assert_eq!(count, 0);
}

#[test]
fn each_agent_of_a_team_gets_what_fits_it() {
    let q = Queue::new();
    let path = q.root().join("fleet.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["actions"] = json!({"team":{"readers":["a"],"writer":"b"}});
    pool["default"] = json!("team");
    fs::write(&path, pool.to_string()).unwrap();
    q.add("long-3000", &["a", "b"], 0);
    q.json(&["work"]);
    pool["resources"]["a"]["context_bytes"] = json!(3000);
    fs::write(&path, pool.to_string()).unwrap();
    q.revise("long-3000", "next", "PRIVATE_COMMENT", 0);
    q.json(&["work"]);
    q.status("next", "verified", 2);
    let goals = q.goals();
    for ((who, role, goal), (name, part, fits)) in goals[2..]
        .iter()
        .zip([("a", "reader", false), ("b", "writer", true)])
    {
        assert_eq!((who.as_str(), role.as_str()), (name, part));
        assert!(goal.contains("\n- PRIVATE_COMMENT\n"));
        assert_eq!(goal.contains(&"x".repeat(3000)), fits);
    }
    let sent: Vec<_> = q
        .events("next")
        .iter()
        .filter(|e| e["event"] == "dispatch")
        .map(|e| e["detail"]["earlier_patch"].clone())
        .collect();
    assert_eq!(sent, [false, true]);
    // The writer had it, so there is nothing to say.
    assert_eq!(q.json(&["status", "next"])["reason"], Value::Null);
}

#[test]
fn a_comment_is_never_left_out_so_a_job_waits_for_an_agent_with_room() {
    let q = Queue::new();
    q.define("tight", &["a"]);
    let path = q.root().join("tight/m.json");
    let mut m: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    m["goal"] = json!(format!("PRIVATE_GOAL:tight\n{}", "x".repeat(7600)));
    fs::write(path, m.to_string()).unwrap();
    q.invoke(&["add", "tight/m.json", "--id", "tight"], 0);
    q.json(&["work"]);
    q.status("tight", "verified", 1);
    let comment = format!("PRIVATE_COMMENT {}", "x".repeat(600));
    q.revise("tight", "tight-b", &comment, 0);
    q.json(&["work"]);
    q.status("tight-b", "blocked", 0);
}

#[test]
fn only_a_job_that_ended_can_be_sent_back_and_only_under_a_free_id() {
    let q = Queue::new();
    q.add("good", &["a"], 0);
    q.json(&["work"]);
    q.add("bad", &["a"], 0);
    let refused = |job: &str, id: &str, text: &str, why: &str| {
        let sent = q.revise(job, id, text, 2);
        let said = sent["error"].as_str().unwrap();
        assert!(said.contains(why), "{said}");
    };
    let ended = "only a verified or failed job";
    refused("bad", "bad-b", "PRIVATE_COMMENT", ended);
    q.json(&["work"]);
    q.status("bad", "failed", 1);
    refused(
        "missing",
        "next",
        "PRIVATE_COMMENT",
        "no job called missing",
    );
    refused("good", "Next", "PRIVATE_COMMENT", "lowercase");
    let found = format!("find-{}", "a".repeat(64));
    refused("good", &found, "PRIVATE_COMMENT", "reserved");
    refused("good", "good-b", " \n", "needs some text");
    refused("good", "good-b", "PRIVATE_\u{1b}[2J", "control characters");
    assert_eq!(q.json(&["status"])["jobs"].as_array().unwrap().len(), 2);

    let taken = "different submission";
    for id in ["good", "bad"] {
        refused("good", id, "PRIVATE_COMMENT", taken);
    }
    // The same ID cannot stand for another comment or for the plain mission.
    q.revise("good", "good-b", "PRIVATE_COMMENT", 0);
    refused("good", "good-b", "PRIVATE_COMMENT other", taken);
    q.invoke(&["add", "good/m.json", "--id", "good-b"], 2);

    // A comment that was changed on disk holds the job.
    let path = q.root().join(".spool/queue/jobs/good-b/revision.json");
    let text = fs::read_to_string(&path).unwrap();
    fs::write(&path, text.replace("PRIVATE_COMMENT", "PRIVATE_OTHER")).unwrap();
    q.json(&["work"]);
    q.status("good-b", "held", 0);

    q.define("community", &["a"]);
    let path = q.root().join("community/m.json");
    let mut m: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    m["family"] = json!("community-pace");
    fs::write(path, m.to_string()).unwrap();
    q.invoke(&["add", "community/m.json", "--id", "community"], 0);
    q.json(&["work"]);
    q.status("community", "verified", 1);
    refused(
        "community",
        "next",
        "PRIVATE_COMMENT",
        "fixed public request",
    );
}

#[test]
fn a_job_that_cannot_be_sent_back_says_its_status_and_what_to_do() {
    let q = Queue::new();
    q.add("bad", &["a"], 0);
    let refused = |parts: [&str; 2]| {
        let sent = q.revise("bad", "bad-b", "PRIVATE_COMMENT", 2);
        let said = sent["error"].as_str().unwrap();
        for part in parts {
            assert!(said.contains(part), "{said}");
        }
    };
    refused(["bad is queued", "`spool queue note bad`"]);
    q.json(&["cancel", "bad"]);
    refused(["bad is cancelled", "again under a new ID"]);
}

#[test]
fn a_held_or_passing_job_says_how_to_go_on() {
    let q = Queue::new();
    q.add("clean", &["a"], 0);
    q.json(&["work"]);
    q.status("clean", "already_passing", 0);
    let sent = q.revise("clean", "clean-b", "PRIVATE_COMMENT", 2);
    let said = sent["error"].as_str().unwrap();
    assert!(said.contains("clean is already_passing"), "{said}");
    assert!(said.contains("left no change"), "{said}");
    assert!(said.contains("under a new ID"), "{said}");

    q.add("repair", &["a"], 0);
    fs::write(q.root().join("offline"), "").unwrap();
    q.json(&["work"]);
    q.status("repair", "held", 1);
    let sent = q.revise("repair", "repair-b", "PRIVATE_COMMENT", 2);
    let said = sent["error"].as_str().unwrap();
    assert!(said.contains("repair is held"), "{said}");
    assert!(said.contains("`spool queue retry repair`"), "{said}");
    fs::remove_file(q.root().join("offline")).unwrap();
    q.invoke(&["retry", "repair"], 0);
    q.json(&["work"]);
    q.status("repair", "verified", 1);
    q.revise("repair", "repair-b", "PRIVATE_COMMENT", 0);
    q.status("repair-b", "queued", 0);
}

#[test]
fn a_job_that_failed_is_tried_again_with_what_the_operator_says() {
    let q = Queue::new();
    q.add("bad", &["a"], 0);
    q.json(&["work"]);
    q.status("bad", "failed", 1);
    // It left no change to start from, and nobody is told of one.
    let sent = q.revise("bad", "bad-b", "PRIVATE_COMMENT", 0);
    assert_eq!(sent["revises"], "bad");
    q.json(&["work"]);
    q.status("bad-b", "failed", 1);
    let run = fs::read_to_string(q.root().join(".spool/runs/q-bad-b/record.json")).unwrap();
    assert!(!run.contains("earlier_patch"), "{run}");
    let again = q.revise("bad-b", "bad-c", "PRIVATE_COMMENT", 2);
    let said = again["error"].as_str().unwrap();
    assert!(said.contains("`spool queue revise bad --id NEW`"), "{said}");
}

#[test]
fn a_failed_revision_names_the_verified_job_to_send_back_again() {
    let q = Queue::new();
    q.add("good", &["a"], 0);
    q.json(&["work"]);
    q.revise("good", "same", "PRIVATE_COMMENT slow", 0);
    q.json(&["work"]);
    q.status("same", "failed", 1);
    let sent = q.revise("same", "next", "PRIVATE_COMMENT", 2);
    let said = sent["error"].as_str().unwrap();
    assert!(said.contains("same is failed"), "{said}");
    assert!(said.contains("`spool queue revise good --id "), "{said}");
    // That keeps the verified change, which the mission alone does not have.
    q.revise("good", "next", "PRIVATE_COMMENT", 0);
    q.json(&["work"]);
    q.status("next", "verified", 1);
}

#[test]
fn a_dropped_or_uncertain_job_says_where_its_comment_can_go() {
    let q = Queue::new();
    q.add("good", &["a"], 0);
    q.json(&["work"]);
    q.revise("good", "dropped", "PRIVATE_COMMENT", 0);
    q.invoke(&["cancel", "dropped"], 0);
    q.add("lost", &["a", "b"], 0);
    q.json(&["work"]);
    q.status("lost", "uncertain", 1);
    for (job, status, next) in [
        ("dropped", "cancelled", "`spool queue revise good --id "),
        ("lost", "uncertain", "`spool queue note lost`"),
    ] {
        let sent = q.revise(job, "next", "PRIVATE_COMMENT", 2);
        let said = sent["error"].as_str().unwrap();
        assert!(said.contains(&format!("{job} is {status}")), "{said}");
        assert!(said.contains(next), "{said}");
    }
    // Both ways are open.
    q.revise("good", "next", "PRIVATE_COMMENT", 0);
    q.note("lost", "PRIVATE_NOTE", 0);
}

#[test]
fn a_verified_change_without_its_receipt_says_how_to_send_it_back() {
    let q = Queue::new();
    q.add("done", &["a"], 0);
    q.json(&["work"]);
    q.status("done", "verified", 1);
    let path = q.root().join(".spool/queue/jobs/done/receipt.json");
    let mut receipt: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    receipt["status"] = json!("running");
    receipt["units"] = json!(0);
    receipt["candidate_sha256"] = Value::Null;
    fs::write(&path, receipt.to_string()).unwrap();
    q.restore_active_marker("done");
    let sent = q.revise("done", "next", "PRIVATE_COMMENT", 2);
    let said = sent["error"].as_str().unwrap();
    assert!(said.contains("not recorded yet"), "{said}");
    assert!(said.contains("`spool queue work`"), "{said}");
    // No agent would read a note any more.
    assert!(!said.contains("queue note"), "{said}");
    q.json(&["work"]);
    q.status("done", "verified", 1);
    assert_eq!(q.calls(), "done a\n");
    q.revise("done", "next", "PRIVATE_COMMENT", 0);
    q.status("next", "queued", 0);
}

/// Stands in for an agent program with its own tools. It can apply the change
/// it is shown as it is, and does with it what the comment says.
#[cfg(unix)]
const AGENT: &str = r#"#!/usr/bin/env python3
import json, pathlib, subprocess, sys
said, code = sys.stdin.read(), pathlib.Path("code")
assert code.read_text() == "PRIVATE_SOURCE_hands\n"
if "PRIVATE_COMMENT" not in said:
    code.write_text("fixed\n")
elif "PRIVATE_COMMENT nothing" not in said:
    lines = said[said.index("diff --git "):].splitlines(True)
    end = next(n for n, line in enumerate(lines) if line == "\n")
    subprocess.run(["git", "apply", "-"], input="".join(lines[:end]), text=True, check=True)
    if "PRIVATE_COMMENT alias" in said:
        code.write_text(code.read_text() + "alias\n")
print(json.dumps(dict(type="result", subtype="success", is_error=False, result="Done.")))
"#;

#[cfg(unix)]
#[test]
fn a_hands_on_agent_gets_the_comment_and_the_change_and_must_change_something() {
    use std::os::unix::fs::PermissionsExt;
    let q = Queue::new();
    q.define("hands", &["a"]);
    let repo = q.root().join("hands");
    let git = |args: &[&str]| {
        let who = ["-c", "user.name=a", "-c", "user.email=a@b"];
        let done = Command::new("git")
            .current_dir(&repo)
            .args(who)
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .status();
        assert!(done.unwrap().success());
    };
    git(&["init", "-q"]);
    git(&["add", "code"]);
    git(&["commit", "-qm", "Start"]);
    let bin = q.root().join("bin");
    fs::create_dir(&bin).unwrap();
    fs::write(bin.join("claude"), AGENT).unwrap();
    fs::set_permissions(bin.join("claude"), fs::Permissions::from_mode(0o755)).unwrap();
    let adapter = Path::new(env!("CARGO_MANIFEST_DIR")).join("adapters/worker.py");
    let path = q.root().join("fleet.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["resources"]["a"] = json!({"group":"a","units":1,"context_bytes":32768,"env":["HOME"],
        "command":["python3","-I",adapter,"claude","--allow-remote","--project",repo]});
    fs::write(path, pool.to_string()).unwrap();
    let work = || {
        let path = std::env::var("PATH").unwrap();
        let mut work = q.command(&["work"]);
        work.env("HOME", q.root());
        work.env("PATH", format!("{}:{path}", bin.display()));
        let out = work.output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    q.invoke(&["add", "hands/m.json", "--id", "hands"], 0);
    work();
    q.status("hands", "verified", 1);
    for asked in ["alias", "same", "nothing"] {
        q.revise("hands", asked, &format!("PRIVATE_COMMENT {asked}"), 0);
    }
    work();
    q.status("alias", "verified", 1);
    let source = "PRIVATE_SOURCE_hands\n";
    assert_eq!(applied(&q, "alias", source), "fixed\nalias\n");
    q.status("same", "failed", 1);
    assert_eq!(q.events("same").pop().unwrap()["detail"]["changed"], false);
    q.status("nothing", "failed", 1);
    // What it said is kept, for whoever wants to know why nothing changed.
    let events = q.events("nothing");
    let refused = events.iter().find(|e| e["event"] == "proposal_rejected");
    assert!(refused.unwrap()["detail"]["said"].is_string(), "{events:?}");
}
