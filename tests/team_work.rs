//! Isolated CLI and fake workers. The only child commands are a synthetic
//! Python adapter and checkers, the engine's private validator and the test binary.
#[path = "team_work/promote.rs"]
mod promote;

use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Child, Command, Output, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const ADAPTER: &str = r#"
from pathlib import Path
import json,os,sys,time
base = Path(__file__).parent
name = sys.argv[1]
def record(kind):
    # One marker per process avoids racing appends from parallel Windows workers.
    (base/f"{kind}.{name}.{os.getpid()}.{time.monotonic_ns()}").touch(exist_ok=False)
if name=="meter":
    record("polls")
    print(json.dumps(dict(version=1,observed_at=int(time.time()),windows={
        "week":dict(remaining_bps=8000,reset_at=int(Path(__file__).stat().st_mtime)+3600)})))
    sys.exit()
if "--probe" in sys.argv:
    record("probes")
    end=time.monotonic()+20
    while (base/(name+".ponders")).exists() and time.monotonic() < end: time.sleep(.01)
    if (base/(name+".offline")).exists():
        print('{"version":1,"state":"unavailable","evidence":"worker_unavailable"}')
    else:
        print('{"version":1,"state":"available","evidence":"worker_ready"}')
    sys.exit()
request = json.load(sys.stdin)
repair=request["goal"]=="PRIVATE_TRUSTED_GOAL"
assert request["role"]=="writer"
if repair:
    assert request["files"]=={"code":"PRIVATE_BROKEN\n"}
    assert "PRIVATE_REQUEST_" not in str(request) and "PRIVATE_CHECK" not in str(request)
    (base/(name+".input")).write_text(json.dumps(request,sort_keys=True))
else:
    message = json.loads(request["files"]["request.json"])["message"]
    assert message.startswith("PRIVATE_REQUEST_")
record("calls")
(base/(name+".started")).touch()
if (base/"barrier").exists() or (base/(name+".wait")).exists():
    end=time.monotonic()+20
    while not (base/"release").exists():
        if time.monotonic() > end: sys.exit(77)
        time.sleep(.01)
if (base/(name+".lost")).exists():
    print('{"version":1,"status":"uncertain","stage":"transport"}')
    sys.exit(70)
if (base/(name+".paused")).exists():
    print('{"version":1,"status":"quota_paused"}')
    sys.exit(75)
if repair:
    answer = "wrong\n" if (base/(name+".bad")).exists() else "fixed\n"
    print(json.dumps(dict(brief="PRIVATE_TRACE",edits={"code":answer})))
    sys.exit()
body=dict(answer="PRIVATE_ANSWER_"+name,action="pause")
if (base/(name+".bad")).exists(): body["shell"]="PRIVATE_COMMAND"
print(json.dumps(dict(brief="PRIVATE_TRACE",edits={"answer.json":json.dumps(body)})))
"#;

struct Fixture {
    dir: tempfile::TempDir,
    pool: Value,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("PRIVATE_SOURCE.py");
        fs::write(&path, ADAPTER).unwrap();
        let py = if cfg!(windows) { "python" } else { "python3" };
        let command = |name: &str| json!([py, "-B", "-I", "-S", path, name]);
        let worker = |name: &str, group: &str| json!({"group":group,"units":1,"context_bytes":65536,"probe":true,"command":command(name)});
        let pool = json!({"version":1,"default":"a",
            "groups":{"l":{"billing":"local","spare":false,"limit":20,"slots":1},
                      "r":{"billing":"local","spare":false,"limit":20,"slots":1},
                      "plan":{"billing":"subscription","limit":10,"slots":1,"windows":["week"]},
                      "cash":{"billing":"api","limit":10,"slots":1}},
            "windows":{"week":{"kind":"observed","limit":10,"max_age_seconds":120}},
            "collectors":{"counter":{"command":command("meter"),"windows":["week"]}},
            "resources":{"a":worker("a","l"),"b":worker("b","r"),"c":worker("c","l"),
                         "plan":worker("plan","plan"),"cash":worker("cash","cash"),
                         "off":worker("off","l"),"reader":worker("reader","r")},
            "actions":{"a":{"writer":"a"},"b":{"writer":"b"},"c":{"writer":"c"},
                       "plan":{"writer":"plan"},"cash":{"writer":"cash"},"off":{"writer":"off"},
                       "combined":{"writer":"reader","readers":["b"]}}
        });
        Self { dir, pool }
    }
    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
    fn write(&self, name: &str, data: &str) {
        fs::write(self.path(name), data).unwrap()
    }
    fn init(&self) {
        self.write("pool.json", &self.pool.to_string());
        self.ok(&["init", "--share-all"]);
    }
    fn events(&self, kind: &str) -> Vec<String> {
        let prefix = format!("{kind}.");
        let mut workers = fs::read_dir(self.dir.path())
            .unwrap()
            .filter_map(|entry| {
                let name = entry.unwrap().file_name();
                Some(
                    name.to_str()?
                        .strip_prefix(&prefix)?
                        .split_once('.')?
                        .0
                        .to_owned(),
                )
            })
            .collect::<Vec<_>>();
        workers.sort();
        workers
    }
    /// Take the rules of this folder, and give the names of all notes of the team.
    fn bring(&self, folder: &str) -> Vec<String> {
        let preview = self.ok(&["project", folder]);
        let expect = preview["preview_sha256"].as_str().unwrap();
        self.ok(&["project", folder, "--expect", expect]);
        let status = self.ok(&["status"]);
        let notes = status["memories"].as_array().unwrap().iter();
        notes.map(|n| n["id"].as_str().unwrap().into()).collect()
    }
    fn child(&self, args: &[&str], input: Option<Value>) -> Child {
        let mut child = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(self.dir.path())
            .arg("team")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if let Some(data) = input {
            child
                .stdin
                .take()
                .unwrap()
                .write_all(data.to_string().as_bytes())
                .unwrap();
        }
        child
    }
    fn result(out: Output, success: bool) -> Value {
        for bytes in [&out.stdout, &out.stderr] {
            assert!(
                !String::from_utf8_lossy(bytes).contains("PRIVATE"),
                "private data leaked"
            );
        }
        assert_eq!(out.status.success(), success, "{out:?}");
        if success {
            serde_json::from_slice(&out.stdout).unwrap()
        } else {
            Value::Null
        }
    }
    fn ok(&self, args: &[&str]) -> Value {
        Self::result(self.child(args, None).wait_with_output().unwrap(), true)
    }
    fn error(&self, args: &[&str]) {
        Self::result(self.child(args, None).wait_with_output().unwrap(), false);
    }
    fn send(&self, id: &str, from: &str, to: &str, parent: Option<&str>) {
        let mut args = vec!["send", "--id", id, "--from", from, "--to", to];
        if let Some(reply) = parent {
            args.extend(["--reply-to", reply]);
        }
        let body = json!({"text":format!("PRIVATE_REQUEST_{id}")});
        Self::result(
            self.child(&args, Some(body)).wait_with_output().unwrap(),
            true,
        );
    }
    fn wait_for(&self, file: &str) {
        let start = Instant::now();
        while !self.path(file).exists() {
            assert!(
                start.elapsed() < Duration::from_secs(15),
                "timeout waiting for {file}"
            );
            thread::sleep(Duration::from_millis(15));
        }
    }
    fn state(&self) -> PathBuf {
        let status = self.ok(&["status"]);
        self.path(".spool/team")
            .join(status["pool_sha256"].as_str().unwrap())
            .join("state.json")
    }
}

const WORK: &[&str] = &[
    "work", "--agent", "a,b", "--live", "--jobs", "2", "--limit", "2",
];

#[test]
fn parallel_claims_exclude_other_passes_and_single_responses_without_duplicate_dispatch() {
    let f = Fixture::new();
    f.init();
    f.send("one", "operator", "a", None);
    f.send("two", "operator", "b", None);
    f.write("barrier", "");
    let pass = f.child(WORK, None);
    f.wait_for("a.started");
    f.wait_for("b.started");
    assert_eq!(f.events("calls"), ["a", "b"]);
    f.error(&["respond", "--id", "one", "--live"]);
    let peer = f.ok(WORK);
    assert_eq!(peer["verified"], 0);
    assert_eq!(peer["held"], 2);
    f.write("release", "");
    let result = Fixture::result(pass.wait_with_output().unwrap(), true);
    assert_eq!(result["attempted"], 2);
    assert_eq!(result["verified"], 2);
    assert_eq!(result["units"], 2);
    assert_eq!(result["held"], 0);
    assert_eq!(f.ok(WORK)["eligible"], 0);
    assert_eq!(
        f.ok(&["respond", "--id", "one", "--live"])["status"],
        "verified"
    );
    assert_eq!(f.events("calls"), ["a", "b"]);
    let status = f.ok(&["status"]);
    assert_eq!(status["messages"].as_array().unwrap().len(), 4);
    for id in ["one", "two"] {
        let messages = status["messages"].as_array().unwrap();
        assert!(
            messages
                .iter()
                .any(|m| m["id"] == id && m["acknowledged_at"].is_u64())
        );
        assert!(
            messages
                .iter()
                .any(|m| m["reply_to"] == id && m["receipt"]["units"] == 1)
        );
    }
}

#[test]
fn worker_authored_replies_imported_agents_and_acknowledged_requests_never_start_work() {
    let mut f = Fixture::new();
    f.pool["resources"]["off"]["disabled"] = json!(true);
    f.init();
    f.write("import.json",&json!({"version":1,"agents":[{"id":"outside","role":"agent","provider":"custom","channel":"external"}]}).to_string());
    let preview = f.ok(&["import", "import.json"]);
    f.ok(&[
        "import",
        "import.json",
        "--expect",
        preview["preview_sha256"].as_str().unwrap(),
    ]);
    f.send("outside", "operator", "outside", None);
    f.send("leader", "operator", "leader", None);
    f.send("thirdparty", "outside", "a", None);
    f.send("worker", "b", "a", None);
    f.send("inbound", "a", "operator", None);
    f.send("thread", "operator", "a", Some("inbound"));
    f.send("done", "operator", "b", None);
    f.ok(&["ack", "--agent", "b", "--id", "done"]);
    assert_eq!(f.ok(WORK)["eligible"], 0);
    f.send("approved", "operator", "a", None);
    for name in [
        "a,off",
        "a,leader",
        "a,outside",
        "a,operator",
        "a,absent",
        "a,a",
    ] {
        f.error(&["work", "--agent", name, "--live"]);
    }
    for args in [
        vec!["work", "--agent", "a"],
        vec!["work", "--live"],
        vec!["work", "--live", "--agent", "a", "--jobs", "0"],
        vec!["work", "--live", "--agent", "a", "--jobs", "9"],
        vec!["work", "--live", "--agent", "a", "--limit", "0"],
        vec!["work", "--live", "--agent", "a", "--limit", "33"],
        vec!["--expect-pool", "stale", "work", "--live", "--agent", "a"],
    ] {
        f.error(&args);
    }
    let revision = f.ok(&["status"])["revision"].to_string();
    f.ok(&["sharing", "local", "--revision", &revision]);
    f.error(WORK);
    assert!(
        f.events("calls").is_empty()
            && f.events("probes").is_empty()
            && f.events("polls").is_empty()
    );
}

#[test]
fn direct_responses_require_top_level_operator_requests_before_any_provider_checks() {
    let f = Fixture::new();
    f.init();
    f.send("inquiry", "plan", "operator", None);
    f.send("followup", "operator", "plan", Some("inquiry"));
    let before = f.ok(&["status"]);
    let args = ["respond", "--id", "followup", "--live", "--all-in"];
    f.error(&args);
    f.error(&[&args[..], &["--fallback", "b"]].concat());
    f.error(&[&args[..], &["--resume"]].concat());
    assert_eq!(f.ok(&["status"]), before);
    assert!(f.events("calls").is_empty());
    assert!(f.events("probes").is_empty());
    assert!(f.events("polls").is_empty());
    assert!(!f.path(".spool/runs").exists());
    assert!(!f.path(".spool/capacity.json").exists());
}

#[test]
fn a_settled_legacy_thread_receipt_stays_readable_without_a_new_dispatch() {
    let f = Fixture::new();
    f.init();
    f.send("inquiry", "a", "operator", None);
    f.send("followup", "operator", "a", None);
    let args = ["respond", "--id", "followup", "--live"];
    let receipt = f.ok(&args);
    assert_eq!(receipt["status"], "verified");
    // Older releases could deliver this same receipt on an operator follow-up.
    // Model that mailbox shape without asking the current CLI to run a thread.
    let path = f.state();
    let mut saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    saved["messages"]["followup"]["reply_to"] = json!("inquiry");
    fs::write(&path, saved.to_string()).unwrap();
    let before = f.ok(&["status"]);
    let probes = f.events("probes");
    assert_eq!(f.ok(&args), receipt);
    assert_eq!(f.ok(&[&args[..], &["--resume"]].concat()), receipt);
    assert_eq!(f.ok(&["status"]), before);
    assert_eq!(f.events("calls"), ["a"]);
    assert_eq!(f.events("probes"), probes);
}

#[test]
fn access_and_meter_gates_apply_before_any_private_request_can_leave() {
    let f = Fixture::new();
    f.init();
    for name in ["cash", "plan", "reader"] {
        f.send(name, "operator", name, None);
    }
    let restricted = f.ok(&["work", "--agent", "cash,plan,reader", "--live"]);
    assert_eq!(restricted["held"], 3);
    assert_eq!(restricted["units"], 0);
    assert!(
        f.events("calls").is_empty()
            && f.events("probes").is_empty()
            && f.events("polls").is_empty()
    );
    let paid = f.ok(&["work", "--agent", "cash,plan", "--live", "--all-in"]);
    assert_eq!(paid["held"], 1);
    assert_eq!(paid["verified"], 1);
    assert_eq!(f.events("calls"), ["plan"]);
    assert_eq!(f.events("polls"), ["meter"]);
    assert!(f.events("probes").iter().all(|id| id == "plan"));
    let explicit = f.ok(&["work", "--agent", "cash", "--live", "--allow", "api"]);
    assert_eq!(explicit["verified"], 1);
    assert_eq!(f.events("calls"), ["cash", "plan"]);
}

#[test]
fn a_slow_worker_does_not_block_a_free_independent_slot() {
    let f = Fixture::new();
    f.init();
    f.send("first", "operator", "a", None);
    f.send("second", "operator", "b", None);
    f.send("third", "operator", "b", None);
    f.write("a.wait", "");
    let pass = f.child(&["work", "--agent", "a,b", "--jobs", "2", "--live"], None);
    f.wait_for("a.started");
    let start = Instant::now();
    while f.events("calls").len() < 3 && start.elapsed() < Duration::from_secs(8) {
        thread::sleep(Duration::from_millis(20));
    }
    let overlap = f.events("calls");
    f.write("release", "");
    let out = Fixture::result(pass.wait_with_output().unwrap(), true);
    assert_eq!(overlap, ["a", "b", "b"], "{out}");
    assert_eq!(out["verified"], 3);
    assert_eq!(out["units"], 3);
}

#[test]
fn bounded_passes_use_an_open_group_while_respecting_a_shared_account_slot() {
    let f = Fixture::new();
    f.init();
    f.send("aa", "operator", "a", None);
    f.send("ab", "operator", "c", None);
    f.send("zz", "operator", "b", None);
    f.write("barrier", "");
    let args = [
        "work", "--agent", "a,b,c", "--live", "--jobs", "8", "--limit", "2",
    ];
    let pass = f.child(&args, None);
    f.wait_for("a.started");
    f.wait_for("b.started");
    assert!(!f.path("c.started").exists());
    f.write("release", "");
    let out = Fixture::result(pass.wait_with_output().unwrap(), true);
    assert_eq!(out["deferred"], 1);
    assert_eq!(out["verified"], 2);
    assert_eq!(f.ok(&args)["verified"], 1);
    assert_eq!(f.events("calls"), ["a", "b", "c"]);
}

#[test]
fn spare_models_of_one_computer_answer_one_after_the_other() {
    let mut f = Fixture::new();
    for group in ["l", "r"] {
        f.pool["groups"][group]
            .as_object_mut()
            .unwrap()
            .remove("spare");
    }
    f.init();
    f.send("one", "operator", "a", None);
    f.send("two", "operator", "b", None);
    f.write("barrier", "");
    let pass = f.child(WORK, None);
    f.wait_for("a.started");
    f.write("release", "");
    let out = Fixture::result(pass.wait_with_output().unwrap(), true);
    assert_eq!((&out["verified"], &out["held"]), (&json!(2), &json!(0)));
}

#[test]
fn missing_local_deliveries_are_restored_only_from_intact_completed_turns() {
    let f = Fixture::new();
    f.init();
    f.send("one", "operator", "a", None);
    f.send("two", "operator", "b", None);
    let state = f.state();
    let before = fs::read(&state).unwrap();
    let pass = f.ok(WORK);
    assert_eq!(pass["verified"], 2, "{pass}");
    let rows = pass["results"].as_array().unwrap();
    for key in ["one", "two"] {
        assert!(
            rows.iter()
                .any(|row| row["message_id"] == key && row["status"] == "verified"),
            "{pass}"
        );
    }
    let first = rows.iter().find(|row| row["message_id"] == "one").unwrap();
    let dir = f.path(".spool/runs").join(first["id"].as_str().unwrap());
    fs::write(dir.join("candidate/answer.json"), "PRIVATE_TAMPER").unwrap();
    fs::write(state, before).unwrap();
    let probes = f.events("probes");
    let pending = f.ok(&["status"]);
    f.error(&[
        "work",
        "--live",
        "--agent",
        "b",
        "--message",
        "two",
        "--revision",
        "1",
    ]);
    f.error(&["work", "--live", "--agent", "b", "--message", "two,missing"]);
    assert_eq!(pending, f.ok(&["status"]));
    let restored = f.ok(WORK);
    assert_eq!(restored["restored"], 1);
    assert_eq!(restored["held"], 1);
    assert_eq!(restored["units"], 0);
    assert_eq!(restored["attempted"], 0);
    assert_eq!(f.ok(WORK)["attempted"], 0);
    assert_eq!(f.ok(&["recover"])["restored"], 0);
    assert_eq!(f.events("calls"), ["a", "b"]);
    assert_eq!(f.events("probes"), probes);
}

#[test]
fn a_damaged_receipt_does_not_starve_a_later_intact_delivery() {
    let f = Fixture::new();
    f.init();
    f.send("one", "operator", "a", None);
    f.send("two", "operator", "b", None);
    let state = f.state();
    let before = fs::read(&state).unwrap();
    let pass = f.ok(WORK);
    assert_eq!(pass["verified"], 2, "{pass}");
    let rows = pass["results"].as_array().unwrap();
    let first = rows.iter().find(|row| row["message_id"] == "one").unwrap();
    let dir = f.path(".spool/runs").join(first["id"].as_str().unwrap());
    fs::write(dir.join("candidate/answer.json"), "PRIVATE_TAMPER").unwrap();
    fs::write(state, before).unwrap();
    let out = f.ok(&["work", "--live", "--agent", "a,b", "--limit", "1"]);
    assert_eq!(out["restored"], 1, "{out}");
    assert_eq!(out["held"], 1);
    assert_eq!(out["attempted"], 0);
    assert_eq!(out["units"], 0);
    assert_eq!(out["results"][0]["reason"], "unverified_receipt");
    assert_eq!(f.events("calls"), ["a", "b"]);
}

#[test]
fn completed_turn_restores_never_count_against_the_new_request_allowance() {
    let f = Fixture::new();
    f.init();
    f.send("one", "operator", "a", None);
    f.send("two", "operator", "b", None);
    let state = f.state();
    let before = fs::read(&state).unwrap();
    let pass = f.ok(WORK);
    assert_eq!(pass["verified"], 2, "{pass}");
    fs::write(state, before).unwrap();
    let probes = f.events("probes");
    let restored = f.ok(&["work", "--agent", "a,b", "--live", "--limit", "1"]);
    assert_eq!(restored["attempted"], 0, "{restored}");
    assert_eq!(restored["restored"], 2, "{restored}");
    assert_eq!(restored["held"], 0, "{restored}");
    assert_eq!(restored["units"], 0, "{restored}");
    assert_eq!(f.events("calls"), ["a", "b"]);
    assert_eq!(f.events("probes"), probes);
}

#[test]
fn a_reply_whose_call_broke_off_has_a_second_one_once_its_agent_has_ended() {
    let f = Fixture::new();
    f.init();
    f.send("one", "operator", "a", None);
    f.write("a.lost", "");
    assert_eq!(f.ok(WORK)["results"][0]["status"], "uncertain");
    let args = ["respond", "--id", "one", "--live", "--resume"];
    f.error(&args);
    let path = f.path(".spool/capacity.json");
    let mut ledger: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for call in ledger["pending"].as_object_mut().unwrap().values_mut() {
        call["until"] = json!(1);
    }
    fs::write(path, ledger.to_string()).unwrap();
    fs::remove_file(f.path("a.lost")).unwrap();
    let reply = f.ok(&args);
    assert_eq!(
        (&reply["status"], &reply["units"]),
        (&json!("verified"), &json!(2))
    );
    assert_eq!(f.events("calls"), ["a", "a"]);
}

#[test]
fn uncertain_or_failed_attempts_are_never_replayed_or_promoted_to_verified() {
    let f = Fixture::new();
    f.init();
    f.send("one", "operator", "a", None);
    f.send("two", "operator", "b", None);
    f.write("a.lost", "");
    f.write("b.bad", "");
    let pass = f.ok(WORK);
    assert_eq!(pass["verified"], 0);
    assert_eq!(pass["units"], 2);
    assert_eq!(pass["held"], 2);
    assert!(
        pass["results"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["status"] == "uncertain")
    );
    let probes = f.events("probes");
    let retry = f.ok(WORK);
    assert_eq!(retry["attempted"], 0);
    assert_eq!(retry["held"], 2);
    assert_eq!(retry["units"], 0);
    assert_eq!(f.events("probes"), probes);
    let ledger: Value =
        serde_json::from_slice(&fs::read(f.path(".spool/capacity.json")).unwrap()).unwrap();
    assert_eq!(ledger["pending"].as_object().unwrap().len(), 1);
    assert_eq!(f.events("calls"), ["a", "b"]);
    assert_eq!(f.ok(&["status"])["messages"].as_array().unwrap().len(), 2);
}

#[test]
fn sharing_revocation_stops_later_admissions_and_new_messages_wait_for_another_pass() {
    let f = Fixture::new();
    f.init();
    f.send("a", "operator", "a", None);
    f.send("b", "operator", "b", None);
    f.write("barrier", "");
    let pass = f.child(&["work", "--jobs", "1", "--agent", "a,b", "--live"], None);
    f.wait_for("a.started");
    f.send("later", "operator", "b", None);
    let revision = f.ok(&["status"])["revision"].to_string();
    f.ok(&["sharing", "local", "--revision", &revision]);
    f.write("release", "");
    let result = Fixture::result(pass.wait_with_output().unwrap(), true);
    assert_eq!(result["eligible"], 2);
    assert_eq!(result["deferred"], 1);
    assert_eq!(result["verified"], 1);
    assert_eq!(f.events("calls"), ["a"]);
    assert!(f.events("probes").iter().all(|name| name == "a"));
    f.error(WORK);
}

#[test]
fn a_request_acknowledged_while_queued_does_not_use_the_allowance() {
    let f = Fixture::new();
    f.init();
    f.send("a", "operator", "a", None);
    f.send("b", "operator", "b", None);
    f.send("c", "operator", "c", None);
    f.write("barrier", "");
    let args = [
        "work", "--agent", "a,b,c", "--live", "--jobs", "1", "--limit", "2",
    ];
    let pass = f.child(&args, None);
    f.wait_for("a.started");
    f.ok(&["ack", "--agent", "b", "--id", "b"]);
    f.write("release", "");
    let out = Fixture::result(pass.wait_with_output().unwrap(), true);
    assert_eq!(out["attempted"], 2, "{out}");
    assert_eq!(out["verified"], 2, "{out}");
    assert_eq!(out["held"], 1, "{out}");
    assert_eq!(out["deferred"], 0, "{out}");
    let rows = out["results"].as_array().unwrap();
    assert!(
        rows.iter()
            .any(|row| row["message_id"] == "b" && row["reason"] == "no_longer_pending"),
        "{out}"
    );
    assert_eq!(f.events("calls"), ["a", "c"]);
    assert!(f.events("probes").iter().all(|name| name != "b"));
}

#[test]
fn a_request_tried_by_another_pass_while_queued_does_not_use_the_allowance() {
    let f = Fixture::new();
    f.init();
    f.send("a", "operator", "a", None);
    f.send("b", "operator", "b", None);
    f.send("c", "operator", "c", None);
    f.write("a.wait", "");
    f.write("b.bad", "");
    let args = [
        "work",
        "--agent",
        "a,b,c",
        "--live",
        "--jobs",
        "1",
        "--limit",
        "2",
        "--message",
        "a,b",
    ];
    let pass = f.child(&args[..8], None);
    f.wait_for("a.started");
    let peer = f.ok(&["work", "--agent", "b", "--live"]);
    assert_eq!(peer["attempted"], 1, "{peer}");
    assert_eq!(peer["held"], 1, "{peer}");
    f.write("release", "");
    let out = Fixture::result(pass.wait_with_output().unwrap(), true);
    assert_eq!(out["attempted"], 2, "{out}");
    assert_eq!(out["verified"], 2, "{out}");
    assert_eq!(out["held"], 1, "{out}");
    assert_eq!(out["deferred"], 0, "{out}");
    let rows = out["results"].as_array().unwrap();
    assert!(
        rows.iter()
            .any(|row| row["message_id"] == "b" && row["reason"] == "failed_turn"),
        "{out}"
    );
    assert_eq!(f.events("calls"), ["a", "b", "c"]);
}

#[test]
fn a_request_whose_answer_failed_says_how_to_ask_again() {
    let f = Fixture::new();
    f.init();
    f.send("first", "operator", "a", None);
    f.write("a.bad", "");
    let failed = f.child(&["respond", "--id", "first", "--live"], None);
    let failed = failed.wait_with_output().unwrap();
    let failed: Value = serde_json::from_slice(&failed.stdout).unwrap();
    assert_eq!(failed["status"], "failed");
    assert!(failed["why"].as_str().unwrap().contains("under a new --id"));
    fs::remove_file(f.path("a.bad")).unwrap();
    // Before, each of the two sent to the other one.
    for more in [&[][..], &["--resume"]] {
        let args = [&["respond", "--id", "first", "--live"], more].concat();
        let out = f.child(&args, None).wait_with_output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(
            !out.status.success() && said.contains("under a new --id"),
            "{said}"
        );
        assert!(said.contains("spool trace answer-"), "{said}");
    }
    assert_eq!(f.events("calls"), ["a"]);
    f.send("again", "operator", "a", None);
    let answered = f.ok(&["respond", "--id", "again", "--live"]);
    assert_eq!(answered["status"], "verified");
}

#[test]
fn an_interrupted_mailbox_commit_is_charged_once_and_recoverable_offline() {
    let f = Fixture::new();
    f.init();
    f.send("first", "operator", "a", None);
    f.write("barrier", "");
    let path = f.state();
    let pass = f.child(WORK, None);
    f.wait_for("a.started");
    let guard = fs::File::options()
        .read(true)
        .write(true)
        .open(path.with_file_name("team.lock"))
        .unwrap();
    guard.try_lock().unwrap();
    f.write("release", "");
    let result = Fixture::result(pass.wait_with_output().unwrap(), true);
    drop(guard);
    assert_eq!(result["verified"], 0);
    assert_eq!(result["held"], 1);
    assert_eq!(result["units"], 1);
    assert_eq!(result["results"][0]["reason"], "delivery_pending");
    assert_eq!(f.ok(&["recover"])["restored"], 1);
    assert_eq!(f.ok(WORK)["eligible"], 0);
    assert_eq!(f.events("calls"), ["a"]);
}

#[test]
fn a_response_that_was_cut_off_before_anybody_was_asked_begins_anew() {
    let f = Fixture::new();
    f.init();
    let cut = |id: &str| {
        f.send(id, "operator", "a", None);
        let before = f.events("probes").len();
        f.write("a.ponders", "");
        let mut one = f.child(&["respond", "--id", id, "--live"], None);
        let end = Instant::now() + Duration::from_secs(15);
        while f.events("probes").len() == before {
            assert!(Instant::now() < end, "nobody looked who can answer");
            thread::sleep(Duration::from_millis(15));
        }
        one.kill().unwrap();
        one.wait().unwrap();
        fs::remove_file(f.path("a.ponders")).unwrap();
        let claims = fs::read_dir(f.state().parent().unwrap()).unwrap();
        let claims = claims.map(|file| file.unwrap().path());
        let run = |path: PathBuf| {
            let name = path.file_name()?.to_str()?;
            Some(name.strip_suffix(".claim.json")?.to_owned())
        };
        let mut runs = claims.filter_map(run);
        let open = |run: &String| !f.path(".spool/runs").join(run).exists();
        runs.find(open).unwrap()
    };
    cut("first");
    f.error(&["respond", "--id", "first", "--live", "--resume"]);
    let said = f.ok(&["respond", "--id", "first", "--live"]);
    assert_eq!(said["status"], "verified");
    // It had a folder already, and no plan in it.
    let run = cut("second");
    let turn = f.path(".spool/runs").join(run);
    fs::create_dir_all(&turn).unwrap();
    fs::write(turn.join("team-turn.json"), "{}").unwrap();
    let said = f.ok(&["respond", "--id", "second", "--live"]);
    assert_eq!(said["status"], "verified");
    // So does a pass over all requests.
    cut("third");
    assert_eq!(f.ok(WORK)["verified"], 1);
    assert_eq!(f.events("calls"), ["a", "a", "a"]);
}

#[test]
fn losing_a_run_directory_never_clears_the_durable_claim() {
    let f = Fixture::new();
    f.init();
    f.send("first", "operator", "a", None);
    f.write("a.bad", "");
    let first = f.ok(WORK);
    assert_eq!(first["held"], 1);
    let run = first["results"][0]["id"].as_str().unwrap();
    let marker = f.state().with_file_name(format!("{run}.claim.json"));
    let receipt = fs::read_to_string(&marker).unwrap();
    assert!(!receipt.contains("PRIVATE"));
    fs::rename(f.path(".spool/runs").join(run), f.path("detached")).unwrap();
    let probes = f.events("probes");
    let retry = f.ok(WORK);
    assert_eq!(retry["held"], 1);
    assert_eq!(retry["results"][0]["reason"], "claimed");
    f.error(&["respond", "--id", "first", "--live"]);
    f.error(&["respond", "--id", "first", "--live", "--resume"]);
    assert_eq!(f.events("calls"), ["a"]);
    assert_eq!(f.events("probes"), probes);
}

#[test]
fn independent_workers_cannot_overdraw_a_single_shared_window() {
    let mut f = Fixture::new();
    f.pool["windows"]["shared"] = json!({"kind":"expires","limit":1,"expires_at":u64::MAX});
    f.pool["groups"]["l"]["windows"] = json!(["shared"]);
    f.pool["resources"]["b"]["windows"] = json!(["shared"]);
    f.init();
    f.send("one", "operator", "a", None);
    f.send("two", "operator", "b", None);
    let result = f.ok(&[
        "work", "--jobs", "2", "--live", "--all-in", "--agent", "a,b",
    ]);
    assert_eq!(result["units"], 1);
    assert_eq!(result["verified"], 1);
    assert_eq!(result["held"], 1);
    assert_eq!(f.ok(WORK)["units"], 0);
    assert_eq!(f.events("calls").len(), 1);
    let ledger: Value =
        serde_json::from_slice(&fs::read(f.path(".spool/capacity.json")).unwrap()).unwrap();
    assert_eq!(ledger["usage"]["shared"]["used"], 1);
    assert_eq!(ledger["pending"], json!({}));
}

#[test]
fn a_changed_claim_blocks_both_recovery_paths_even_with_a_valid_candidate() {
    let f = Fixture::new();
    f.init();
    f.send("one", "operator", "a", None);
    let state = f.state();
    let before = fs::read(&state).unwrap();
    let first = f.ok(WORK);
    let run = first["results"][0]["id"].as_str().unwrap();
    fs::write(
        state.with_file_name(format!("{run}.claim.json")),
        r#"{"version":1,"binding":"PRIVATE_CHANGED"}"#,
    )
    .unwrap();
    fs::write(state, before).unwrap();
    let retry = f.ok(WORK);
    assert_eq!(retry["held"], 1);
    assert_eq!(retry["attempted"], 0);
    assert_eq!(retry["restored"], 0);
    assert_eq!(retry["results"][0]["reason"], "unverified_receipt");
    assert_eq!(f.ok(&["recover"])["held"], 1);
    assert_eq!(f.events("calls"), ["a"]);
}

#[test]
fn a_quota_stop_never_substitutes_another_selected_worker() {
    let f = Fixture::new();
    f.init();
    f.send("first", "operator", "a", None);
    f.write("a.paused", "");
    let result = f.ok(&["work", "--agent", "a,b", "--live", "--all-in"]);
    assert_eq!(result["held"], 1);
    assert_eq!(result["units"], 1);
    assert_eq!(result["verified"], 0);
    assert_eq!(f.ok(WORK)["attempted"], 0);
    assert_eq!(f.events("calls"), ["a"]);
    assert!(f.events("probes").iter().all(|name| name == "a"));
}

#[test]
fn hold_details_are_bounded_and_do_not_consume_the_new_request_allowance() {
    let mut f = Fixture::new();
    f.pool["resources"]["cash"]["probe"] = json!(false);
    f.init();
    f.send("last", "operator", "a", None);
    let path = f.state();
    let mut state: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for n in 0..40 {
        state["messages"][format!("held{n}")] = json!({"from":"operator","to":"cash","at":1,
            "acknowledged_at":null,"reply_to":null,"text":"PRIVATE_REQUEST_held"});
    }
    fs::write(path, state.to_string()).unwrap();
    let report = f.ok(&[
        "work", "--agent", "a,cash", "--live", "--allow", "api", "--limit", "1",
    ]);
    assert_eq!(report["eligible"], 41);
    assert_eq!(report["verified"], 1);
    assert_eq!(report["held"], 40);
    assert_eq!(report["omitted"], 8);
    assert_eq!(report["results"].as_array().unwrap().len(), 33);
    assert_eq!(report["results"][0]["reason"], "probe_required");
    assert_eq!(f.events("calls"), ["a"]);
}

#[test]
fn a_pass_that_nobody_could_take_says_how_to_learn_why() {
    let mut f = Fixture::new();
    // Nobody ever read how much of this plan is used.
    f.pool.as_object_mut().unwrap().remove("collectors");
    f.init();
    f.send("first", "operator", "plan", None);
    f.send("second", "operator", "plan", None);
    let report = f.ok(&["work", "--agent", "plan", "--all-in", "--live"]);
    let reason = |at: usize| report["results"][at]["reason"].as_str().unwrap();
    assert_eq!(
        [reason(0), reason(1)],
        ["admission_or_claim", "worker_unavailable"]
    );
    let next = report["next"].as_str().unwrap();
    assert!(
        next.contains("`spool team respond --id first --all-in --live`"),
        "{next}"
    );
    // The command allows what this one allowed.
    let allowed = [
        "work",
        "--agent",
        "plan",
        "--allow",
        "subscription",
        "--live",
    ];
    let next = f.ok(&allowed)["next"].clone();
    let next = next.as_str().unwrap();
    assert!(
        next.contains("first --allow subscription --live`"),
        "{next}"
    );
    let alone = ["respond", "--id", "first", "--all-in", "--live"];
    let why = f.child(&alone, None).wait_with_output().unwrap();
    assert!(!why.status.success());
    let why = String::from_utf8(why.stderr).unwrap();
    assert!(why.contains("Nobody can take this job now"), "{why}");
}

#[test]
fn new_held_attempts_do_not_reduce_the_historical_hold_detail_limit() {
    let f = Fixture::new();
    f.init();
    f.send("first", "operator", "a", None);
    let path = f.state();
    let mut state: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for n in 0..32 {
        state["messages"][format!("queued{n:02}")] = json!({"from":"operator","to":"a","at":2,
            "acknowledged_at":null,"reply_to":null,"text":"PRIVATE_REQUEST_queued"});
    }
    fs::write(path, state.to_string()).unwrap();
    f.write("a.offline", "");
    let report = f.ok(&[
        "work", "--agent", "a", "--live", "--jobs", "1", "--limit", "1",
    ]);
    assert_eq!(report["attempted"], 1, "{report}");
    assert_eq!(report["held"], 33, "{report}");
    assert_eq!(report["omitted"], 0, "{report}");
    assert_eq!(report["results"].as_array().unwrap().len(), 33, "{report}");
}

#[test]
fn a_reviewed_revision_and_exact_message_subset_exclude_other_pending_operator_messages() {
    let f = Fixture::new();
    f.init();
    f.send("one", "operator", "a", None);
    f.send("two", "operator", "a", None);
    let stale = f.ok(&["status"])["revision"].to_string();
    f.send("three", "operator", "b", None);
    let status = f.ok(&["status"]);
    let revision = status["revision"].to_string();
    let pool = status["pool_sha256"].as_str().unwrap();
    f.error(&[
        "--expect-pool",
        pool,
        "work",
        "--agent",
        "a,b",
        "--revision",
        &stale,
        "--message",
        "one",
        "--live",
    ]);
    assert!(f.events("probes").is_empty() && f.events("calls").is_empty());
    let args = [
        "--expect-pool",
        pool,
        "work",
        "--agent",
        "a,b",
        "--revision",
        &revision,
        "--message",
        "two",
        "--live",
    ];
    let selected = f.ok(&args);
    assert_eq!(selected["eligible"], 1);
    assert_eq!(selected["verified"], 1);
    assert_eq!(selected["revision"], status["revision"]);
    assert_eq!(selected["results"][0]["message_id"], "two");
    f.error(&args);
    assert_eq!(f.events("calls"), ["a"]);
    let latest = f.ok(&["status"])["revision"].to_string();
    let rest = f.ok(&[
        "work",
        "--agent",
        "a,b",
        "--revision",
        &latest,
        "--message",
        "one,three",
        "--limit",
        "2",
        "--live",
    ]);
    assert_eq!(rest["eligible"], 2);
    assert_eq!(rest["verified"], 2, "{rest}");
    assert_eq!(f.events("calls"), ["a", "a", "b"]);
}

#[test]
fn invalid_review_selections_cannot_release_an_eligible_sibling_or_touch_a_collector() {
    let f = Fixture::new();
    f.init();
    f.send("good", "operator", "plan", None);
    f.send("more", "operator", "plan", None);
    f.send("other", "operator", "b", None);
    f.send("acked", "operator", "plan", None);
    f.ok(&["ack", "--agent", "plan", "--id", "acked"]);
    f.send("worker", "b", "plan", None);
    f.send("prior", "plan", "operator", None);
    f.send("thread", "operator", "plan", Some("prior"));
    let status = f.ok(&["status"]);
    let revision = status["revision"].to_string();
    let dir = f.state().parent().unwrap().to_owned();
    let count = || fs::read_dir(&dir).unwrap().count();
    let before = count();
    for id in [
        "good,absent",
        "good,good",
        "good,worker",
        "good,thread",
        "good,other",
        "good,acked",
        "good,",
        "",
    ] {
        f.error(&[
            "work",
            "--agent",
            "plan",
            "--revision",
            &revision,
            "--message",
            id,
            "--live",
            "--all-in",
        ]);
    }
    f.error(&[
        "work",
        "--agent",
        "plan",
        "--message",
        "good",
        "--message",
        "more",
        "--limit",
        "1",
        "--live",
        "--all-in",
    ]);
    f.error(&[
        "work",
        "--agent",
        "plan",
        "--message",
        "good",
        "--revision",
        "0",
        "--live",
        "--all-in",
    ]);
    f.error(&[
        "work",
        "--agent",
        "plan",
        "--message",
        "good",
        "--revision",
        "1",
        "--live",
        "--all-in",
    ]);
    assert_eq!(count(), before);
    assert_eq!(f.ok(&["status"]), status);
    assert!(!f.path(".spool/runs").exists());
    assert!(
        f.events("probes").is_empty()
            && f.events("polls").is_empty()
            && f.events("calls").is_empty()
    );
}

#[test]
fn a_refused_selection_names_only_the_messages_that_need_correction() {
    let f = Fixture::new();
    f.init();
    f.send("good", "operator", "a", None);
    f.send("other", "operator", "b", None);
    f.send("acked", "operator", "a", None);
    f.ok(&["ack", "--agent", "a", "--id", "acked"]);
    let args = [
        "work",
        "--agent",
        "a",
        "--live",
        "--message",
        "good,other,acked",
    ];
    let out = f.child(&args, None).wait_with_output().unwrap();
    let message = String::from_utf8_lossy(&out.stderr).into_owned();
    Fixture::result(out, false);
    assert!(message.contains("acked, other"), "{message}");
    assert!(message.contains("--message or --agent"), "{message}");
    assert!(!message.contains("good"), "{message}");
    assert!(f.events("probes").is_empty() && f.events("calls").is_empty());
    let pass = f.ok(&["work", "--agent", "a", "--live", "--message", "good"]);
    assert_eq!(pass["verified"], 1, "{pass}");
    assert_eq!(f.events("calls"), ["a"]);
}

#[test]
fn a_damaged_prior_turn_does_not_disable_an_independent_unstarted_request() {
    let f = Fixture::new();
    f.init();
    f.send("first", "operator", "a", None);
    f.write("a.bad", "");
    let first = f.ok(WORK);
    let run = first["results"][0]["id"].as_str().unwrap();
    let turn = f.path(".spool/runs").join(run);
    fs::rename(&turn, f.path("detached")).unwrap();
    fs::write(&turn, "PRIVATE_INVALID_TURN").unwrap();
    f.send("second", "operator", "b", None);
    let pass = f.ok(WORK);
    assert_eq!(pass["verified"], 1);
    assert_eq!(pass["held"], 1);
    assert_eq!(pass["results"][0]["reason"], "invalid_state");
    assert_eq!(f.ok(&["recover"])["held"], 1);
    assert_eq!(f.events("calls"), ["a", "b"]);
}

#[test]
fn a_declined_probe_is_retryable_and_an_older_hold_does_not_starve_other_requests() {
    let f = Fixture::new();
    f.init();
    f.send("first", "operator", "a", None);
    f.write("a.offline", "");
    let out = f.ok(WORK);
    assert_eq!(out["held"], 1);
    assert!(f.events("calls").is_empty());
    fs::remove_file(f.path("a.offline")).unwrap();
    f.write("a.lost", "");
    assert_eq!(f.ok(WORK)["held"], 1);
    f.send("second", "operator", "b", None);
    let pass = f.ok(&["work", "--live", "--agent", "a,b", "--limit", "1"]);
    assert_eq!(pass["verified"], 1);
    assert_eq!(pass["held"], 1);
    assert_eq!(f.events("calls"), ["a", "b"]);
}

#[test]
fn a_byte_order_mark_before_piped_json_does_not_lose_the_handoff() {
    let f = Fixture::new();
    f.init();
    let args = ["send", "--id", "note", "--from", "operator", "--to", "a"];
    let mut child = f.child(&args, None);
    child
        .stdin
        .take()
        .unwrap()
        .write_all("\u{feff}{\"text\":\"hello\"}".as_bytes())
        .unwrap();
    Fixture::result(child.wait_with_output().unwrap(), true);
    let saved = f.ok(&["read", "--kind", "message", "--id", "note"]);
    assert_eq!(saved["text"], "hello");
}

#[test]
fn a_reused_message_id_names_the_read_command_and_next_step() {
    let f = Fixture::new();
    f.init();
    f.send("note", "operator", "a", None);
    let before = f.ok(&["status"]);
    let args = ["send", "--id", "note", "--from", "operator", "--to", "a"];
    let out = f
        .child(&args, Some(json!({"text":"PRIVATE_REQUEST_changed"})))
        .wait_with_output()
        .unwrap();
    let message = String::from_utf8_lossy(&out.stderr).into_owned();
    Fixture::result(out, false);
    assert!(
        message.contains("message ID already used with different fields"),
        "{message}"
    );
    assert!(
        message.contains("spool team read --kind message --id note"),
        "{message}"
    );
    assert!(message.contains("choose a different ID"), "{message}");
    assert_eq!(f.ok(&["status"]), before);
}

#[test]
fn a_message_cannot_hide_its_reading_order_from_the_operator() {
    let f = Fixture::new();
    f.init();
    let before = f.ok(&["status"]);
    let args = ["send", "--id", "note", "--from", "a", "--to", "leader"];
    for mark in ['\u{202a}', '\u{202e}', '\u{2066}', '\u{2069}'] {
        let body = json!({"text":format!("PRIVATE_REQUEST {mark}txet")});
        let out = f.child(&args, Some(body)).wait_with_output().unwrap();
        let message = String::from_utf8_lossy(&out.stderr).into_owned();
        Fixture::result(out, false);
        assert!(message.contains("direction overrides"), "{message}");
    }
    assert_eq!(f.ok(&["status"]), before);
    let text = "\u{5e9}\u{5dc}\u{5d5}\u{5dd}\u{200f} ok";
    let out = f.child(&args, Some(json!({"text":text})));
    Fixture::result(out.wait_with_output().unwrap(), true);
    let saved = f.ok(&["read", "--kind", "message", "--id", "note"]);
    assert_eq!(saved["text"], text);
}

#[test]
fn a_request_sent_before_the_clock_moved_back_can_still_be_acknowledged() {
    let f = Fixture::new();
    f.init();
    f.send("one", "operator", "a", None);
    let path = f.state();
    let mut saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let at = saved["messages"]["one"]["at"].as_u64().unwrap() + 3600;
    saved["messages"]["one"]["at"] = json!(at);
    fs::write(&path, saved.to_string()).unwrap();
    f.error(&["ack", "--agent", "b", "--id", "one"]);
    f.ok(&["ack", "--agent", "a", "--id", "one"]);
    let status = f.ok(&["status"]);
    assert_eq!(status["messages"][0]["acknowledged_at"], at, "{status}");
    assert_eq!(f.ok(WORK)["eligible"], 0);
    assert!(f.events("calls").is_empty());
}

#[test]
fn messages_are_read_in_the_order_in_which_they_were_written() {
    let f = Fixture::new();
    f.init();
    let ids = |status: &Value| -> Vec<String> {
        let rows = status["messages"].as_array().unwrap().iter();
        rows.map(|m| m["id"].as_str().unwrap().into()).collect()
    };
    let write = |id: &str| {
        let args = ["send", "--from", "operator", "--to", "a", "--id", id];
        let child = f.child(&args, Some(json!({"text":id})));
        Fixture::result(child.wait_with_output().unwrap(), true);
    };
    // Within one second, and then the clock went back an hour. One is older than all events.
    ["z-not-yet", "m-green", "a-go"]
        .iter()
        .for_each(|id| write(id));
    let path = f.state();
    let mut saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let at = saved["messages"]["a-go"]["at"].as_u64().unwrap();
    let messages = saved["messages"].as_object_mut().unwrap();
    for m in messages.values_mut() {
        m["at"] = json!(at + 3600);
    }
    let mut old = messages["a-go"].clone();
    old["at"] = json!(at - 60);
    messages.insert("n-old".into(), old);
    fs::write(&path, saved.to_string()).unwrap();
    write("b-later");
    let written = ["n-old", "z-not-yet", "m-green", "a-go", "b-later"];
    assert_eq!(ids(&f.ok(&["inbox", "--agent", "a"])), written);
    let mut newest = ids(&f.ok(&["status"]));
    newest.reverse();
    assert_eq!(newest, written);
    let report = f.ok(&[
        "work", "--agent", "a", "--live", "--jobs", "1", "--limit", "2",
    ]);
    let rows = report["results"].as_array().unwrap().iter();
    let asked: Vec<_> = rows
        .map(|row| row["message_id"].as_str().unwrap())
        .collect();
    assert_eq!(asked, written[..2], "{report}");
}

#[test]
fn a_message_sent_before_the_clock_moved_back_can_still_be_answered() {
    let f = Fixture::new();
    f.init();
    f.send("one", "operator", "a", None);
    let path = f.state();
    let mut saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let at = saved["messages"]["one"]["at"].as_u64().unwrap() + 3600;
    saved["messages"]["one"]["at"] = json!(at);
    fs::write(&path, saved.to_string()).unwrap();
    let args = [
        "send",
        "--id",
        "other",
        "--from",
        "b",
        "--to",
        "operator",
        "--reply-to",
        "one",
    ];
    let out = f.child(&args, Some(json!({"text":"hello"})));
    let out = out.wait_with_output().unwrap();
    let message = String::from_utf8_lossy(&out.stderr).into_owned();
    Fixture::result(out, false);
    assert!(message.contains("wrong reply thread"), "{message}");
    f.send("answer", "a", "operator", Some("one"));
    let status = f.ok(&["status"]);
    let rows = status["messages"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{status}");
    let answer = rows.iter().find(|row| row["id"] == "answer").unwrap();
    assert_eq!(answer["reply_to"], "one", "{status}");
    assert_eq!(answer["at"], at, "{status}");
}

#[test]
fn a_mailbox_cannot_take_the_name_of_a_disabled_worker() {
    let mut f = Fixture::new();
    f.pool["resources"]["off"]["disabled"] = json!(true);
    f.init();
    let before = f.ok(&["status"]);
    let revision = before["revision"].to_string();
    f.error(&["add-client", "--id", "off", "--revision", &revision]);
    assert_eq!(f.ok(&["status"]), before);
    f.ok(&["add-client", "--id", "desk", "--revision", &revision]);
}

#[test]
fn project_import_skips_blank_chunks_between_sections() {
    let f = Fixture::new();
    f.init();
    let docs = f.path("docs");
    fs::create_dir(&docs).unwrap();
    let body = format!("{}\n{}\nend\n", "a".repeat(3000), " ".repeat(4500));
    fs::write(docs.join("AGENTS.md"), body).unwrap();
    let preview = f.ok(&["project", "docs"]);
    assert_eq!(preview["memories"].as_array().unwrap().len(), 2);
    f.ok(&[
        "project",
        "docs",
        "--expect",
        preview["preview_sha256"].as_str().unwrap(),
    ]);
}

#[test]
fn project_import_never_cuts_a_word_of_a_long_line_in_two() {
    let f = Fixture::new();
    f.init();
    fs::create_dir(f.path("docs")).unwrap();
    let body = "keep changes small ".repeat(400);
    f.write("docs/AGENTS.md", &body);
    let preview = f.ok(&["project", "docs"]);
    f.ok(&[
        "project",
        "docs",
        "--expect",
        preview["preview_sha256"].as_str().unwrap(),
    ]);
    let saved: Value = serde_json::from_slice(&fs::read(f.state()).unwrap()).unwrap();
    let mut joined = String::new();
    for id in ["project-agents-01", "project-agents-02"] {
        let text = saved["memories"][id]["text"].as_str().unwrap();
        for word in text.split_whitespace() {
            assert!(["keep", "changes", "small"].contains(&word), "{word}");
        }
        joined.push_str(text);
    }
    assert_eq!(joined, body.trim());
}

#[test]
fn project_import_ignores_a_byte_order_mark() {
    let f = Fixture::new();
    f.init();
    fs::create_dir(f.path("docs")).unwrap();
    f.write("docs/AGENTS.md", "Run the tests.\n");
    let plain = f.ok(&["project", "docs"]);
    f.write("docs/AGENTS.md", "\u{feff}Run the tests.\n");
    let marked = f.ok(&["project", "docs"]);
    assert_eq!(marked["preview_sha256"], plain["preview_sha256"]);
    f.write("docs/AGENTS.md", "\u{feff}\n");
    f.error(&["project", "docs"]);
}

#[test]
#[cfg(unix)]
fn project_import_refuses_a_linked_folder_however_its_path_ends() {
    let f = Fixture::new();
    f.init();
    fs::create_dir(f.path("outside")).unwrap();
    fs::create_dir(f.path("outside/sub")).unwrap();
    f.write("outside/AGENTS.md", "Run the tests.\n");
    std::os::unix::fs::symlink(f.path("outside"), f.path("linked")).unwrap();
    for path in [
        "linked",
        "linked/",
        "linked/.",
        "linked/..",
        "linked/sub/..",
    ] {
        let out = f
            .child(&["project", path], None)
            .wait_with_output()
            .unwrap();
        let message = String::from_utf8_lossy(&out.stderr).into_owned();
        Fixture::result(out, false);
        assert!(
            message.contains("expected a plain project directory"),
            "{message}"
        );
    }
    let digest = |path| f.ok(&["project", path])["preview_sha256"].clone();
    assert_eq!(digest("outside/"), digest("outside"));
}

#[test]
#[cfg(unix)]
fn project_import_refuses_linked_instruction_files() {
    let f = Fixture::new();
    f.init();
    fs::create_dir(f.path("docs")).unwrap();
    f.write("secret.md", "Do not share this.\n");
    std::os::unix::fs::symlink(f.path("secret.md"), f.path("docs/AGENTS.md")).unwrap();
    let before = f.ok(&["status"]);
    let out = f
        .child(&["project", "docs"], None)
        .wait_with_output()
        .unwrap();
    let message = String::from_utf8_lossy(&out.stderr).into_owned();
    Fixture::result(out, false);
    assert!(
        message.contains("plain project instruction files"),
        "{message}"
    );
    assert_eq!(f.ok(&["status"]), before);
}

#[test]
fn project_import_refuses_instruction_files_that_are_not_plain_files() {
    let f = Fixture::new();
    f.init();
    let docs = f.path("docs");
    fs::create_dir(&docs).unwrap();
    fs::create_dir(docs.join("AGENTS.md")).unwrap();
    let before = f.ok(&["status"]);
    let out = f
        .child(&["project", "docs"], None)
        .wait_with_output()
        .unwrap();
    let message = String::from_utf8_lossy(&out.stderr).into_owned();
    Fixture::result(out, false);
    assert!(
        message.contains("plain project instruction files"),
        "{message}"
    );
    assert_eq!(f.ok(&["status"]), before);
}

#[test]
fn project_import_accepts_relative_plain_directories() {
    let f = Fixture::new();
    f.init();
    f.write("AGENTS.md", "Run the tests.\n");
    fs::create_dir(f.path("docs")).unwrap();
    f.write("docs/AGENTS.md", "Keep changes small.\n");
    let root = f.dir.path().file_name().unwrap().to_str().unwrap();
    let via_parent = format!("../{root}/docs");
    let digest = |path| f.ok(&["project", path])["preview_sha256"].clone();
    assert_eq!(digest("./docs"), digest("docs"));
    assert_eq!(digest(&via_parent), digest("docs"));
    assert_eq!(
        f.ok(&["project", "."])["memories"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn project_import_names_the_file_it_cannot_read() {
    let f = Fixture::new();
    f.init();
    let docs = f.path("docs");
    fs::create_dir(&docs).unwrap();
    fs::write(docs.join("AGENTS.md"), "Run the tests.\n").unwrap();
    let utf16 = b"\xff\xfeh\0i\0".to_vec();
    for bytes in [utf16, vec![b'a'; 65537]] {
        fs::write(docs.join("CLAUDE.md"), bytes).unwrap();
        let out = f
            .child(&["project", "docs"], None)
            .wait_with_output()
            .unwrap();
        let message = String::from_utf8_lossy(&out.stderr).into_owned();
        Fixture::result(out, false);
        assert!(message.contains("CLAUDE.md"), "{message}");
    }
    fs::write(docs.join("CLAUDE.md"), "Keep changes small.\n").unwrap();
    let preview = f.ok(&["project", "docs"]);
    assert_eq!(preview["memories"].as_array().unwrap().len(), 2);
}

#[test]
fn a_refused_import_names_the_saved_note_it_collides_with() {
    let f = Fixture::new();
    f.init();
    fs::create_dir(f.path("one")).unwrap();
    f.write("one/AGENTS.md", "Run the tests.\n");
    f.bring("one");
    let before = f.ok(&["status"]);
    for (source, reason) in [
        ("agents", "different project root"),
        ("other", "memory origin changed"),
    ] {
        let note =
            json!({"id":"project-agents-01","author":"operator","source":source,"text":"Hi."});
        let packet = json!({"version":1,"memories":[note]});
        f.write("import.json", &packet.to_string());
        let import = ["import", "import.json"];
        let out = f.child(&import, None).wait_with_output().unwrap();
        let message = String::from_utf8_lossy(&out.stderr).into_owned();
        Fixture::result(out, false);
        assert!(message.contains(reason), "{message}");
        assert!(message.contains("project-agents-01"), "{message}");
    }
    assert_eq!(f.ok(&["status"]), before);
}

#[test]
fn a_note_revised_by_hand_cannot_block_a_project_refresh() {
    let f = Fixture::new();
    f.init();
    fs::create_dir(f.path("docs")).unwrap();
    f.write("docs/AGENTS.md", "Old check.");
    f.write("docs/CLAUDE.md", "Retired rule.");
    f.bring("docs");
    let read = |id: &str| f.ok(&["read", "--kind", "memory", "--id", id])["text"].clone();
    let id = "project-agents-01";
    let saved = f.ok(&["read", "--kind", "memory", "--id", id]);
    let digest = saved["sha256"].as_str().unwrap();
    let update = [
        "remember", "--agent", "operator", "--id", id, "--expect", digest,
    ];
    let out = f
        .child(&update, Some(json!({"text":"My own note."})))
        .wait_with_output()
        .unwrap();
    Fixture::result(out, true);
    f.write("docs/AGENTS.md", "Current check.");
    fs::remove_file(f.path("docs/CLAUDE.md")).unwrap();
    let preview = f.ok(&["project", "docs"]);
    assert_eq!(preview["removed"], json!(["project-claude-01"]));
    assert_eq!(read("project-claude-01"), "Retired rule.");
    let fresh = preview["memories"][0]["id"].as_str().unwrap();
    assert_ne!(fresh, id);
    let checked = preview["preview_sha256"].as_str().unwrap();
    f.ok(&["project", "docs", "--expect", checked]);
    assert_eq!(read(fresh), "Current check.");
    assert_eq!(read(id), "My own note.");
    assert_eq!(f.ok(&["project", "docs"])["changes"], false);
    let brief = f.ok(&["brief", "--agent", "operator"]);
    assert_eq!(brief["total"], 2);
    assert!(!brief.to_string().contains("Retired rule."));
    fs::remove_file(f.path("docs/AGENTS.md")).unwrap();
    assert_eq!(f.bring("docs"), [id]);
    assert_eq!(read(id), "My own note.");
}

#[test]
fn matching_author_and_source_do_not_make_an_import_a_project_note() {
    let f = Fixture::new();
    f.init();
    let id = "project-agents-01";
    let note = json!({"id":id,"author":"operator","source":"agents","text":"Kept separately."});
    let packet = json!({"version":1,"memories":[note]});
    f.write("notes.json", &packet.to_string());
    let preview = f.ok(&["import", "notes.json"]);
    f.ok(&[
        "import",
        "notes.json",
        "--expect",
        preview["preview_sha256"].as_str().unwrap(),
    ]);
    f.write("AGENTS.md", "New project rule.");
    assert_eq!(f.bring(".").len(), 2);
    fs::create_dir(f.path("other")).unwrap();
    f.write("other/AGENTS.md", "Another project rule.");
    assert_eq!(f.bring("other").len(), 3);
    fs::remove_file(f.path("AGENTS.md")).unwrap();
    assert_eq!(f.bring(".").len(), 2);
    let kept = f.ok(&["read", "--kind", "memory", "--id", id]);
    assert_eq!(kept["text"], "Kept separately.");
    // Opening either name must not rename another project's reviewed note.
    assert_eq!(f.ok(&["project", "other"])["changes"], false);
    f.ok(&[
        "forget",
        "--id",
        id,
        "--expect",
        kept["sha256"].as_str().unwrap(),
    ]);
    assert_eq!(f.ok(&["project", "other"])["changes"], false);
}

#[test]
fn each_of_several_projects_has_its_own_rules_in_the_team() {
    let f = Fixture::new();
    f.init();
    for name in ["one", "two"] {
        fs::create_dir(f.path(name)).unwrap();
        f.write(&format!("{name}/AGENTS.md"), &format!("Rules of {name}.\n"));
    }
    assert_eq!(f.bring("one"), ["project-agents-01"]);
    // Before, only one project of a team could have any.
    let both = f.bring("two");
    let second = both.iter().find(|id| *id != "project-agents-01").unwrap();
    assert!(
        both.len() == 2 && second.ends_with("-agents-01"),
        "{both:?}"
    );
    let text = |id: &str| f.ok(&["read", "--kind", "memory", "--id", id])["text"].clone();
    // Each changes and goes away on its own.
    f.write("two/AGENTS.md", "Other rules.\n");
    assert_eq!(f.bring("two"), both);
    assert_eq!(text(second), "Other rules.");
    assert_eq!(text("project-agents-01"), "Rules of one.");
    fs::remove_file(f.path("two/AGENTS.md")).unwrap();
    assert_eq!(f.bring("two"), ["project-agents-01"]);

    // A folder with another name is still the same project.
    fs::rename(f.path("one"), f.path("moved")).unwrap();
    assert_eq!(f.bring("moved"), ["project-agents-01"]);
    f.write("moved/AGENTS.md", "New rules.\n");
    assert_eq!(f.bring("moved"), ["project-agents-01"]);
}

#[cfg(unix)]
#[test]
fn a_link_to_the_instructions_beside_it_is_no_second_copy() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    f.init();
    fs::create_dir(f.path("docs")).unwrap();
    f.write("docs/AGENTS.md", "Run the tests.\n");
    f.write("secret.md", "PRIVATE\n");
    symlink("AGENTS.md", f.path("docs/CLAUDE.md")).unwrap();
    assert_eq!(f.bring("docs"), ["project-agents-01"]);
    // One that leads out of the project, or to a file with another name, is not followed.
    f.write("docs/other.md", "PRIVATE\n");
    for target in ["../secret.md", "other.md", "gone.md", "GEMINI.md"] {
        fs::remove_file(f.path("docs/CLAUDE.md")).unwrap();
        symlink(target, f.path("docs/CLAUDE.md")).unwrap();
        f.error(&["project", "docs"]);
    }
}

#[test]
fn project_import_takes_identical_files_once_however_many_copies_exist() {
    let f = Fixture::new();
    f.init();
    fs::create_dir(f.path("docs")).unwrap();
    let count = |preview: &Value| preview["memories"].as_array().unwrap().len();
    let body = "Run the tests.\n".repeat(600);
    f.write("docs/AGENTS.md", &body);
    let single = count(&f.ok(&["project", "docs"]));
    assert!(single > 1);
    f.write("docs/CLAUDE.md", "Keep changes small.\n");
    let distinct = f.ok(&["project", "docs"]);
    assert_eq!(count(&distinct), single + 1);
    f.ok(&[
        "project",
        "docs",
        "--expect",
        distinct["preview_sha256"].as_str().unwrap(),
    ]);
    f.write("docs/CLAUDE.md", &body);
    f.write("docs/GEMINI.md", &body);
    let copies = f.ok(&["project", "docs"]);
    assert_eq!(count(&copies), single);
    assert_eq!(copies["removed"], json!(["project-claude-01"]));
}

#[test]
fn project_import_takes_crlf_and_lf_copies_once() {
    let f = Fixture::new();
    f.init();
    fs::create_dir(f.path("docs")).unwrap();
    let count = |preview: &Value| preview["memories"].as_array().unwrap().len();
    let lf = "Run the tests.\n".repeat(600);
    let crlf = lf.replace('\n', "\r\n");
    f.write("docs/AGENTS.md", &lf);
    let single = count(&f.ok(&["project", "docs"]));
    assert!(single > 1);
    f.write("docs/CLAUDE.md", &crlf);
    f.write("docs/GEMINI.md", &crlf);
    let copies = f.ok(&["project", "docs"]);
    assert_eq!(count(&copies), single);
}

#[test]
fn an_offline_worker_is_checked_once_however_many_requests_are_queued() {
    let mut checks = Vec::new();
    for count in [1, 3] {
        let f = Fixture::new();
        f.init();
        for n in 0..count {
            f.send(&format!("a{n}"), "operator", "a", None);
        }
        f.send("b", "operator", "b", None);
        f.write("a.offline", "");
        let out = f.ok(&[
            "work", "--agent", "a,b", "--live", "--jobs", "1", "--limit", "8",
        ]);
        assert_eq!(out["attempted"], 2, "{out}");
        assert_eq!(out["verified"], 1, "{out}");
        assert_eq!(out["held"], count, "{out}");
        assert_eq!(out["deferred"], 0, "{out}");
        assert_eq!(f.events("calls"), ["b"]);
        let probes = f.events("probes");
        checks.push(probes.iter().filter(|name| *name == "a").count());
    }
    assert!(checks[0] > 0);
    assert_eq!(checks[0], checks[1]);
}

#[test]
fn an_offline_multi_slot_worker_is_checked_once_in_a_parallel_pass() {
    let mut checks = Vec::new();
    for count in [1, 4] {
        let mut f = Fixture::new();
        f.pool["groups"]["l"]["slots"] = json!(4);
        f.init();
        for n in 0..count {
            f.send(&format!("a{n}"), "operator", "a", None);
        }
        f.send("b", "operator", "b", None);
        f.write("a.offline", "");
        let out = f.ok(&[
            "work", "--agent", "a,b", "--live", "--jobs", "4", "--limit", "8",
        ]);
        assert_eq!(out["attempted"], 2, "{out}");
        assert_eq!(out["verified"], 1, "{out}");
        assert_eq!(out["held"], count, "{out}");
        assert_eq!(out["deferred"], 0, "{out}");
        assert_eq!(f.events("calls"), ["b"]);
        let probes = f.events("probes");
        checks.push(probes.iter().filter(|name| *name == "a").count());
    }
    assert!(checks[0] > 0);
    assert_eq!(checks[0], checks[1]);
}

#[test]
fn a_worker_that_runs_out_during_a_pass_does_not_use_the_remaining_allowance() {
    let mut f = Fixture::new();
    f.pool["windows"]["shared"] = json!({"kind":"expires","limit":1,"expires_at":u64::MAX});
    f.pool["groups"]["l"]["windows"] = json!(["shared"]);
    f.init();
    f.send("a1", "operator", "a", None);
    f.send("a2", "operator", "a", None);
    f.send("b", "operator", "b", None);
    f.write("a.paused", "");
    let out = f.ok(&[
        "work", "--agent", "a,b", "--live", "--all-in", "--jobs", "1", "--limit", "2",
    ]);
    assert_eq!(out["attempted"], 2, "{out}");
    assert_eq!(out["verified"], 1, "{out}");
    assert_eq!(out["held"], 2, "{out}");
    assert_eq!(out["deferred"], 0, "{out}");
    let rows = out["results"].as_array().unwrap();
    assert!(
        rows.iter()
            .any(|row| row["message_id"] == "a2" && row["reason"] == "capacity"),
        "{out}"
    );
    assert_eq!(f.events("calls"), ["a", "b"]);
}

#[test]
fn an_unreadable_ledger_keeps_inflight_results_and_names_the_rest() {
    let f = Fixture::new();
    f.init();
    f.send("a", "operator", "a", None);
    f.send("b", "operator", "b", None);
    f.send("c", "operator", "c", None);
    f.write("barrier", "");
    let pass = f.child(
        &[
            "work", "--agent", "a,b,c", "--jobs", "2", "--limit", "3", "--live",
        ],
        None,
    );
    f.wait_for("a.started");
    f.wait_for("b.started");
    let ledger = f.path(".spool/capacity.json");
    fs::remove_file(&ledger).unwrap();
    fs::create_dir(&ledger).unwrap();
    f.write("release", "");
    let out = Fixture::result(pass.wait_with_output().unwrap(), true);
    assert_eq!(out["attempted"], 2, "{out}");
    assert_eq!(out["deferred"], 0);
    let rows = out["results"].as_array().unwrap();
    assert_eq!(rows.len(), 3, "{out}");
    assert!(rows.iter().any(|row| row["message_id"] == "a"), "{out}");
    assert!(rows.iter().any(|row| row["message_id"] == "b"), "{out}");
    assert!(
        rows.iter()
            .any(|row| row["message_id"] == "c" && row["reason"] == "capacity_unreadable"),
        "{out}"
    );
    assert_eq!(f.events("calls"), ["a", "b"]);
}

#[test]
fn a_missing_mailbox_keeps_inflight_results_and_names_the_rest() {
    let f = Fixture::new();
    f.init();
    f.send("a", "operator", "a", None);
    f.send("b", "operator", "b", None);
    f.send("c", "operator", "c", None);
    let state = f.state();
    f.write("barrier", "");
    let pass = f.child(
        &[
            "work", "--agent", "a,b,c", "--jobs", "2", "--limit", "3", "--live",
        ],
        None,
    );
    f.wait_for("a.started");
    f.wait_for("b.started");
    assert!(!f.path("c.started").exists());
    fs::remove_file(&state).unwrap();
    fs::create_dir(&state).unwrap();
    f.write("release", "");
    let out = Fixture::result(pass.wait_with_output().unwrap(), true);
    assert_eq!(out["attempted"], 2, "{out}");
    assert_eq!(out["deferred"], 0);
    assert_eq!(out["eligible"], 3);
    let rows = out["results"].as_array().unwrap();
    assert_eq!(rows.len(), 3, "{out}");
    assert!(rows.iter().any(|row| row["message_id"] == "a"), "{out}");
    assert!(rows.iter().any(|row| row["message_id"] == "b"), "{out}");
    assert!(
        rows.iter()
            .any(|row| row["message_id"] == "c" && row["reason"] == "mailbox_unreadable"),
        "{out}"
    );
    assert!(!f.path("c.started").exists(), "{out}");
    assert_eq!(f.events("calls"), ["a", "b"]);
}

#[test]
fn a_full_mailbox_names_the_requests_it_cannot_answer() {
    let f = Fixture::new();
    f.init();
    f.send("last", "operator", "a", None);
    let path = f.state();
    let mut state: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for n in 0..2047 {
        state["messages"][format!("fill{n:04}")] = json!({"from":"operator","to":"b","at":1,
            "acknowledged_at":null,"reply_to":null,"text":"PRIVATE_REQUEST_fill"});
    }
    fs::write(path, state.to_string()).unwrap();
    let report = f.ok(&["work", "--agent", "a", "--live"]);
    assert_eq!(report["eligible"], 1);
    assert_eq!(report["attempted"], 0);
    assert_eq!(report["held"], 1);
    assert_eq!(report["deferred"], 0);
    assert_eq!(report["units"], 0);
    assert_eq!(report["results"][0]["reason"], "mailbox_full");
    assert!(f.events("calls").is_empty());
}

#[test]
fn done_messages_make_room_and_what_is_still_needed_stays() {
    let f = Fixture::new();
    f.init();
    f.send("open", "operator", "a", None);
    f.send("asked", "operator", "b", None);
    f.send("answered", "b", "operator", Some("asked"));
    let path = f.state();
    let mut state: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    state["messages"]["asked"]["at"] = json!(1);
    state["messages"]["asked"]["acknowledged_at"] = json!(1);
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.unwrap().as_secs();
    for n in 0..2045 {
        let day = match n {
            // The clock was ahead at that moment, so nobody knows when it was.
            0 => now + 30 * 86_400,
            1..2000 => 1,
            _ => now,
        };
        state["messages"][format!("fill{n:04}")] = json!({"from":"operator","to":"b","at":1,
            "acknowledged_at":day,"reply_to":null,"text":"PRIVATE_REQUEST_fill"});
    }
    fs::write(path, state.to_string()).unwrap();
    let send = |ok: bool| {
        let args = ["send", "--id", "new", "--from", "operator", "--to", "a"];
        let child = f.child(&args, Some(json!({"text":"PRIVATE_REQUEST_new"})));
        let out = child.wait_with_output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        Fixture::result(out, ok);
        said
    };
    let said = send(false);
    assert!(said.contains("spool team prune"), "{said}");
    let shown = f.ok(&["prune"]);
    // The answer is still open, so its question stays. The others were done just now.
    assert_eq!(
        (&shown["messages"], &shown["can_go"]),
        (&json!(2048), &json!(2000))
    );
    let revision = shown["revision"].as_u64().unwrap();
    f.error(&["prune", "--revision", &(revision + 1).to_string()]);
    assert_eq!(f.ok(&["prune"])["can_go"], 2000);
    let done = f.ok(&["prune", "--revision", &revision.to_string()]);
    assert_eq!(
        (&done["removed"], &done["messages"]),
        (&json!(2000), &json!(48))
    );
    send(true);
    f.ok(&["ack", "--agent", "operator", "--id", "answered"]);
    let revision = f.ok(&["prune"])["revision"].to_string();
    // Nothing old is left, and that is no new revision.
    let done = f.ok(&["prune", "--revision", &revision]);
    assert_eq!(
        (&done["removed"], &done["revision"].to_string()),
        (&json!(0), &revision)
    );
}

#[test]
fn a_request_that_is_too_long_for_its_worker_holds_back_no_other_one() {
    let mut f = Fixture::new();
    f.pool["resources"]["a"]["context_bytes"] = json!(12_000);
    f.init();
    let long = format!("PRIVATE_REQUEST_{}", "\"".repeat(4000));
    let args = ["send", "--id", "long", "--from", "operator", "--to", "a"];
    let child = f.child(&args, Some(json!({"text":long})));
    Fixture::result(child.wait_with_output().unwrap(), true);
    f.send("short", "operator", "a", None);
    for verified in [1, 0] {
        let report = f.ok(&["work", "--agent", "a", "--live"]);
        assert_eq!(report["verified"], verified, "{report}");
        let rows = report["results"].as_array().unwrap();
        let long = rows.iter().find(|row| row["message_id"] == "long").unwrap();
        assert_eq!(long["reason"], "too_long", "{report}");
    }
    assert_eq!(f.events("calls"), ["a"]);
}

#[test]
fn a_change_of_the_mailbox_waits_for_the_one_before() {
    let f = Fixture::new();
    f.init();
    let path = f.state().with_file_name("team.lock");
    let file = fs::File::options().write(true).open(path).unwrap();
    file.lock().unwrap();
    let other = thread::spawn(move || {
        thread::sleep(Duration::from_millis(500));
        drop(file);
    });
    f.send("one", "operator", "a", None);
    other.join().unwrap();
}

#[test]
fn a_paid_answer_is_delivered_although_the_clock_went_back() {
    let f = Fixture::new();
    f.init();
    f.send("one", "operator", "a", None);
    let path = f.state();
    let mut saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let at = saved["messages"]["one"]["at"].as_u64().unwrap() + 3600;
    saved["messages"]["one"]["at"] = json!(at);
    fs::write(&path, saved.to_string()).unwrap();
    let report = f.ok(WORK);
    assert_eq!(report["verified"], 1, "{report}");
    let status = f.ok(&["status"]);
    let rows = status["messages"].as_array().unwrap();
    let answer = rows.iter().find(|row| row["reply_to"] == "one").unwrap();
    assert_eq!(answer["at"], at, "{status}");
}

#[test]
fn a_search_looks_at_the_whole_note() {
    let f = Fixture::new();
    f.init();
    for (id, text) in [
        ("long", format!("{}zebra", "word ".repeat(400))),
        ("newer", "about something else".into()),
    ] {
        let args = ["remember", "--agent", "operator", "--id", id];
        let child = f.child(&args, Some(json!({"text":text})));
        Fixture::result(child.wait_with_output().unwrap(), true);
    }
    let brief = f.ok(&["brief", "--agent", "a", "--query", "zebra"]);
    assert_eq!(brief["memories"][0]["id"], "long");
}

#[test]
fn a_search_finds_a_note_in_a_language_without_spaces_between_words() {
    let f = Fixture::new();
    f.init();
    let notes = [
        ("ja", "ビルドの設定はここにある。", "設定を変える方法"),
        ("zh", "测试需要网络，所以先下载。", "如何运行测试？"),
        ("th", "การทดสอบต้องใช้เครือข่าย", "ทดสอบอย่างไร"),
        ("ko", "설정을 바꾸면 다시 시작한다", "설정 방법"),
        ("hi", "सीमा शुल्क सोमवार को है", "सीमा क्या?"),
        (
            "mix",
            "Spoolのキャッシュは3日で消える",
            "how long is the spool cache kept",
        ),
    ];
    let last = ("newer", "about something else", "");
    for (id, text, _) in notes.into_iter().chain([last]) {
        let args = ["remember", "--agent", "operator", "--id", id];
        let child = f.child(&args, Some(json!({"text":text})));
        Fixture::result(child.wait_with_output().unwrap(), true);
    }
    for (id, _, asked) in notes {
        let brief = f.ok(&["brief", "--agent", "a", "--query", asked]);
        assert_eq!(brief["memories"][0]["id"], id, "{asked}: {brief}");
    }
}

#[test]
fn stale_team_revision_reports_current_revision_and_status_command() {
    let f = Fixture::new();
    f.init();
    let stale = f.ok(&["status"])["revision"].to_string();
    f.send("note", "operator", "a", None);
    let current = f.ok(&["status"])["revision"].to_string();
    assert_ne!(stale, current);
    for args in [
        vec!["sharing", "local", "--revision", &stale],
        vec!["add-client", "--id", "desk", "--revision", &stale],
        vec!["work", "--agent", "a", "--live", "--revision", &stale],
    ] {
        let out = f.child(&args, None).wait_with_output().unwrap();
        let message = String::from_utf8_lossy(&out.stderr).into_owned();
        Fixture::result(out, false);
        assert!(
            message.contains(&format!("revision {current}")),
            "{message}"
        );
        assert!(message.contains("spool team status"), "{message}");
    }
}

#[test]
fn stale_inbox_revision_reports_current_revision() {
    let f = Fixture::new();
    f.init();
    let stale = f.ok(&["status"])["revision"].to_string();
    f.send("note", "operator", "a", None);
    let current = f.ok(&["status"])["revision"].to_string();
    assert_ne!(stale, current);
    let out = f
        .child(&["inbox", "--agent", "a", "--revision", &stale], None)
        .wait_with_output()
        .unwrap();
    let message = String::from_utf8_lossy(&out.stderr).into_owned();
    Fixture::result(out, false);
    assert!(
        message.contains(&format!("revision {current}")),
        "{message}"
    );
    assert!(message.contains("restart from the first page"), "{message}");
}

#[test]
fn stale_pool_expectation_reports_current_pool_and_status_command() {
    let f = Fixture::new();
    f.init();
    let current = f.ok(&["status"])["pool_sha256"]
        .as_str()
        .unwrap()
        .to_owned();
    let out = f
        .child(&["--expect-pool", "stale", "status"], None)
        .wait_with_output()
        .unwrap();
    let message = String::from_utf8_lossy(&out.stderr).into_owned();
    Fixture::result(out, false);
    assert!(message.contains(&current), "{message}");
    assert!(message.contains("spool team status"), "{message}");
}

#[test]
fn stale_import_expectation_tells_operator_to_rerun_without_expect() {
    let f = Fixture::new();
    f.init();
    fs::create_dir(f.path("docs")).unwrap();
    f.write("docs/AGENTS.md", "Run the tests.\n");
    let preview = f.ok(&["project", "docs"]);
    let stale = preview["preview_sha256"].as_str().unwrap();
    f.write("docs/AGENTS.md", "Keep changes small.\n");
    let out = f
        .child(&["project", "docs", "--expect", stale], None)
        .wait_with_output()
        .unwrap();
    let message = String::from_utf8_lossy(&out.stderr).into_owned();
    Fixture::result(out, false);
    assert!(message.contains("without --expect"), "{message}");
}

#[test]
fn stale_forget_expectation_reports_current_digest_and_read_command() {
    let f = Fixture::new();
    f.init();
    let saved = f
        .child(
            &["remember", "--agent", "operator", "--id", "note"],
            Some(json!({"text": "Run the tests."})),
        )
        .wait_with_output()
        .unwrap();
    Fixture::result(saved, true);
    let current = f.ok(&["read", "--kind", "memory", "--id", "note"])["sha256"]
        .as_str()
        .unwrap()
        .to_owned();
    let out = f
        .child(&["forget", "--id", "note", "--expect", "stale"], None)
        .wait_with_output()
        .unwrap();
    let message = String::from_utf8_lossy(&out.stderr).into_owned();
    Fixture::result(out, false);
    assert!(message.contains(&current), "{message}");
    assert!(
        message.contains("spool team read --kind memory --id note"),
        "{message}"
    );
    f.ok(&["forget", "--id", "note", "--expect", &current]);
}

#[test]
fn stale_remember_expectation_rejects_unchanged_text_and_reports_current_digest() {
    let f = Fixture::new();
    f.init();
    let save = |args: &[&str], text: &str| {
        f.child(args, Some(json!({"text": text})))
            .wait_with_output()
            .unwrap()
    };
    Fixture::result(
        save(
            &["remember", "--agent", "operator", "--id", "note"],
            "Run the tests.",
        ),
        true,
    );
    let current = f.ok(&["read", "--kind", "memory", "--id", "note"])["sha256"]
        .as_str()
        .unwrap()
        .to_owned();
    let before = f.ok(&["status"]);
    for text in ["Run the tests.", "Keep changes small."] {
        let out = save(
            &[
                "remember", "--agent", "operator", "--id", "note", "--expect", "stale",
            ],
            text,
        );
        let message = String::from_utf8_lossy(&out.stderr).into_owned();
        Fixture::result(out, false);
        assert!(message.contains(&current), "{message}");
        assert!(
            message.contains("spool team read --kind memory --id note"),
            "{message}"
        );
    }
    assert_eq!(f.ok(&["status"]), before);
    Fixture::result(
        save(
            &["remember", "--agent", "operator", "--id", "note"],
            "Run the tests.",
        ),
        true,
    );
    assert_eq!(f.ok(&["status"]), before);
    Fixture::result(
        save(
            &[
                "remember", "--agent", "operator", "--id", "note", "--expect", &current,
            ],
            "Keep changes small.",
        ),
        true,
    );
    assert_eq!(
        f.ok(&["read", "--kind", "memory", "--id", "note"])["text"],
        "Keep changes small."
    );
}

#[test]
fn a_command_before_team_setup_names_the_init_command() {
    let f = Fixture::new();
    f.write("pool.json", &f.pool.to_string());
    let out = f
        .child(&["inbox", "--agent", "a"], None)
        .wait_with_output()
        .unwrap();
    let message = String::from_utf8_lossy(&out.stderr).into_owned();
    Fixture::result(out, false);
    assert!(message.contains("initialize the team first"), "{message}");
    assert!(message.contains("spool team init"), "{message}");
}

#[test]
fn an_import_cannot_create_a_member_in_the_observed_grok_bot_namespace() {
    let f = Fixture::new();
    f.init();
    f.write(
        "import.json",
        &json!({"version":1,"agents":[{"id":"gb-0123456789abcdef0123456789abcdef","role":"agent","provider":"custom","channel":"external"}]}).to_string(),
    );
    let before = f.ok(&["status"]);
    let out = f
        .child(&["import", "import.json"], None)
        .wait_with_output()
        .unwrap();
    let message = String::from_utf8_lossy(&out.stderr).into_owned();
    Fixture::result(out, false);
    assert!(message.contains("Grok Bot"), "{message}");
    assert_eq!(f.ok(&["status"]), before);
}

#[test]
fn one_ack_command_can_settle_a_full_inbox_page() {
    let f = Fixture::new();
    f.init();
    let ids = (0..16).map(|n| format!("note{n:02}")).collect::<Vec<_>>();
    for id in &ids {
        f.send(id, "operator", "a", None);
    }
    let all = ids.join(",");
    f.ok(&["ack", "--agent", "a", "--id", all.as_str()]);
    let status = f.ok(&["status"]);
    let messages = status["messages"].as_array().unwrap();
    let settled = messages
        .iter()
        .filter(|row| row["acknowledged_at"].is_u64())
        .count();
    assert_eq!(settled, ids.len(), "{status}");
    assert_eq!(f.ok(WORK)["eligible"], 0);
}
