//! `spool plan` names the agent the next shift takes. Offline stand-ins only.
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn spool(root: &Path, args: &[&str], stdin: Option<&str>) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(text) = stdin {
        write!(child.stdin.take().unwrap(), "{text}").unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{args:?} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

fn mission(root: &Path) {
    fs::write(root.join("code"), "broken").unwrap();
    let mission = json!({
        "version":1,"family":"fix","goal":"repair","root":".",
        "files":["code"],"writable":["code"],"timeout_ms":8000,"budget":1,
        "verify":["sh","-c","grep -qx fixed code"]
    });
    fs::write(root.join("job.json"), mission.to_string()).unwrap();
}

#[test]
fn plan_names_the_agent_a_recovery_probe_lets_the_shift_take() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    let worker = root.join("worker.py");
    fs::write(
        &worker,
        r#"import json, sys
from pathlib import Path
log = Path(__file__).with_name("calls")
if "--probe" in sys.argv:
    log.open("a").write(sys.argv[1] + "-probe\n")
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
    raise SystemExit
log.open("a").write(sys.argv[1] + "\n")
sys.stdin.read()
print(json.dumps(dict(brief="fix", edits=dict(code="fixed"))))
"#,
    )
    .unwrap();
    let command = |name: &str| json!(["python3", "-I", "-S", worker, name]);
    let pool = json!({
        "version":1,"default":"a",
        "groups":{
            "a":{"billing":"local","slots":1,"limit":100},
            "b":{"billing":"local","slots":1,"limit":100}
        },
        "resources":{
            "a":{"command":command("a"),"group":"a","probe":true,"units":1,"context_bytes":8192},
            "b":{"command":command("b"),"group":"b","probe":true,"units":1,"context_bytes":8192}
        },
        "actions":{"a":{"writer":"a"},"b":{"writer":"b"}}
    });
    fs::write(root.join("pool.json"), pool.to_string()).unwrap();
    mission(root);
    let state = root.join(".spool");
    fs::create_dir(&state).unwrap();
    let at = now();
    let ledger = json!({
        "spent":{},"pending":{},
        "rests":{"a":{"calls":3,"since":at-100,"family":"fix","others":true,"until":1,"seconds":60}}
    });
    fs::write(state.join("capacity.json"), ledger.to_string()).unwrap();

    let plan = spool(root, &["plan", "job.json"], None);
    spool(root, &["queue", "add", "job.json", "--id", "repair"], None);
    let work = spool(root, &["queue", "work", "--jobs", "1"], None);
    assert_eq!(work["jobs"][0]["writer"], "a");
    assert_eq!(plan["action"], work["jobs"][0]["writer"]);
}

#[test]
fn all_in_plan_reads_the_same_limits_as_the_shift() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    let worker = root.join("worker.py");
    fs::write(
        &worker,
        r#"import json, sys, time
from pathlib import Path
if sys.argv[1] == "meter":
    now = int(time.time())
    print(json.dumps(dict(version=1, observed_at=now, windows=dict(
        short=dict(remaining_bps=1000, reset_at=now+200),
        hour=dict(remaining_bps=9000, reset_at=now+4000)))))
    raise SystemExit
log = Path(__file__).with_name("calls")
log.open("a").write(sys.argv[1] + "\n")
sys.stdin.read()
print(json.dumps(dict(brief="fix", edits=dict(code="fixed"))))
"#,
    )
    .unwrap();
    let command = |name: &str| json!(["python3", "-I", "-S", worker, name]);
    let observed = json!({"kind":"observed","limit":100,"max_age_seconds":30});
    let pool = json!({
        "version":1,"default":"a",
        "windows":{"short":observed,"hour":observed},
        "collectors":{"test":{"windows":["short","hour"],"command":command("meter")}},
        "groups":{
            "a":{"billing":"subscription","slots":1,"limit":100,"windows":["short"]},
            "b":{"billing":"subscription","slots":1,"limit":100,"windows":["hour"]}
        },
        "resources":{
            "a":{"command":command("a"),"group":"a","units":1,"context_bytes":8192},
            "b":{"command":command("b"),"group":"b","units":1,"context_bytes":8192}
        },
        "actions":{"a":{"writer":"a"},"b":{"writer":"b"}}
    });
    fs::write(root.join("pool.json"), pool.to_string()).unwrap();
    mission(root);
    let at = now();
    let sample = json!({"version":1,"observed_at":at,"windows":{
        "short":{"remaining_bps":1000,"reset_at":at+200},
        "hour":{"remaining_bps":9000,"reset_at":at+4000}
    }});
    spool(root, &["observe"], Some(&sample.to_string()));
    let path = root.join(".spool/capacity.json");
    let mut ledger: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    ledger["usage"]["short"]["observation"]["observed_at"] = json!(at - 120);
    ledger["usage"]["short"]["last_at"] = json!(at - 120);
    fs::write(&path, ledger.to_string()).unwrap();

    let plan = spool(root, &["plan", "job.json", "--all-in"], None);
    spool(root, &["queue", "add", "job.json", "--id", "repair"], None);
    let work = spool(root, &["queue", "work", "--all-in", "--jobs", "1"], None);
    assert_eq!(work["jobs"][0]["writer"], "a");
    assert_eq!(plan["action"], work["jobs"][0]["writer"]);
}

#[test]
fn a_live_probe_that_outlasts_a_reading_still_returns_the_forecast() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    let worker = root.join("worker.py");
    fs::write(
        &worker,
        r#"import json, sys, time
if "--probe" in sys.argv:
    time.sleep(3)
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
    raise SystemExit
sys.stdin.read()
print(json.dumps(dict(brief="fix", edits=dict(code="fixed"))))
"#,
    )
    .unwrap();
    let pool = json!({
        "version":1,"default":"a",
        "windows":{"week":{"kind":"observed","limit":100,"max_age_seconds":2}},
        "groups":{"a":{"billing":"subscription","slots":1,"limit":100,"windows":["week"]}},
        "resources":{"a":{"command":["python3","-I","-S",worker,"a"],"group":"a","probe":true,"units":1,"context_bytes":8192}},
        "actions":{"a":{"writer":"a"}}
    });
    fs::write(root.join("pool.json"), pool.to_string()).unwrap();
    mission(root);
    let at = now();
    let sample = json!({"version":1,"observed_at":at,"windows":{
        "week":{"remaining_bps":5000,"reset_at":at+3600}
    }});
    spool(root, &["observe"], Some(&sample.to_string()));
    let plan = spool(
        root,
        &["plan", "job.json", "--all-in", "--forecast", "--live"],
        None,
    );
    assert_eq!(plan["action"], "a");
    assert!(plan["forecast"].is_object());
}
