//! Offline checkpoint export, from made-up state and from jobs that made-up workers did. No network.
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const JOB: &str = "empty-mean";
const RUN: &str = "q-empty-mean";
const SOURCE: &str = "mean of none is zero";
const RECEIPT: &str = "queued-receipt-canary";
const RECORD: &str = "attempt-record-canary";
const LEASE: &str = "pending-lease-canary";
const REMOTE: &str = "pairing-book-canary-7f3a";
const DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const VAULT: &str = "vault-key-canary-91bc";
const AUTH: &str = "auth-token-canary-22dd";
const ENV: &str = "env-secret-canary-44ee";
const CONFIG: &str = "config-canary-55ff";
const PUSH: &str = "push-state-canary-66aa";
const CHAT: &str = "chat-state-canary-77bb";
const EXTRA: &str = "whatever-dir-canary-88cc";
const OUTSIDE: &str = "symlink-outside-canary-99dd";
const STEP: &str = "step-canary-aa11";
const PYTHON: &str = if cfg!(windows) { "python" } else { "python3" };
/// Says what it does on the way, as a real worker does, and can be held in the middle of a call.
const WORKER: &str = r#"
import json, sys, time
from pathlib import Path
root = Path(sys.argv[1])
request = json.load(sys.stdin)
print(json.dumps(dict(n=1, kind="command", at=0, end=1, target="step-canary-aa11")), file=sys.stderr, flush=True)
with open(root / "calls", "a") as calls:
    calls.write("one\n")
(root / "started").touch()
while (root / "hold").exists():
    time.sleep(.02)
print(json.dumps(dict(brief="done", edits={name: "ok\n" for name in request["writable"]})))
"#;

fn pool() -> Value {
    json!({
        "version": 1,
        "default": "one",
        "groups": {"local": {"slots": 1, "limit": 2, "billing": "local"}},
        "resources": {"cpu": {
            "group": "local",
            "units": 1,
            "context_bytes": 4096,
            "command": ["true"]
        }},
        "actions": {"one": {"writer": "cpu"}}
    })
}

fn factory() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(root.join("pool.json"), pool().to_string()).unwrap();
    fs::create_dir(root.join(".spool")).unwrap();
    tmp
}

fn state(root: &Path) -> PathBuf {
    root.join(".spool")
}

fn write(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, text).unwrap();
}

fn seed_workload(root: &Path) {
    let state = state(root);
    write(
        &state.join("capacity.json"),
        &json!({
            "spent": {},
            "pending": { RUN: { "until": 1, "note": LEASE } }
        })
        .to_string(),
    );
    write(&state.join("queue/paused"), "");
    write(&state.join("queue/active").join(JOB), "");
    write(
        &state.join("queue/jobs").join(JOB).join("mission.json"),
        &json!({"version": 1, "goal": SOURCE, "files": ["mean.py"]}).to_string(),
    );
    write(
        &state.join("queue/jobs").join(JOB).join("receipt.json"),
        &json!({
            "id": JOB,
            "run": RUN,
            "status": "queued",
            "units": 0,
            "note": RECEIPT
        })
        .to_string(),
    );
    write(
        &state.join("queue/jobs").join(JOB).join("root.json"),
        "\"/made-up/project\"",
    );
    write(
        &state.join("queue/jobs").join(JOB).join("source/mean.py"),
        SOURCE,
    );
    write(
        &state.join("queue/jobs").join(JOB).join("notes.json"),
        &json!({"version": 1, "notes": []}).to_string(),
    );
    write(
        &state.join("runs").join(RUN).join("record.json"),
        &json!({
            "id": RUN,
            "status": "running",
            "units": 0,
            "note": RECORD
        })
        .to_string(),
    );
    write(
        &state.join("runs").join(RUN).join("candidate/mean.py"),
        "candidate-mean",
    );
    write(
        &state.join("queue/plans").join("series.json"),
        &json!({"version": 1, "pending": null}).to_string(),
    );
}

fn seed_decoys(root: &Path) {
    let state = state(root);
    write(
        &state.join("remote.json"),
        &json!({
            "version": 1,
            "devices": [{
                "id": "phone",
                "digest": DIGEST,
                "canary": REMOTE
            }]
        })
        .to_string(),
    );
    write(&state.join("vault.json"), VAULT);
    write(&state.join("vault/openai"), VAULT);
    write(&state.join("auth.json"), AUTH);
    write(&state.join("environment"), ENV);
    write(&state.join("config.json"), CONFIG);
    write(&state.join("push/state.json"), PUSH);
    write(&state.join("chat/state.json"), CHAT);
    write(&state.join("talks.json"), CHAT);
    write(&state.join("whatever/canary.txt"), EXTRA);
}

fn invoke(root: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args(args)
        .env_remove("SPOOL_WORKER")
        .env("HOME", root.join("home"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .output()
        .unwrap()
}

fn export(root: &Path) -> Value {
    let out = invoke(root, &["--pool", "pool.json", "peer", "--checkpoint"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

fn bytes_of(value: &Value) -> String {
    value.to_string()
}

#[test]
fn export_keeps_workload_and_drops_decoys() {
    let tmp = factory();
    let root = tmp.path();
    fs::create_dir(root.join("home")).unwrap();
    seed_workload(root);
    seed_decoys(root);

    let checkpoint = export(root);
    let raw = bytes_of(&checkpoint);
    for decoy in [
        "remote.json",
        "vault.json",
        "vault/",
        "auth.json",
        "environment",
        "config.json",
        "push",
        "chat",
        "talks.json",
        "whatever",
        REMOTE,
        DIGEST,
        VAULT,
        AUTH,
        ENV,
        CONFIG,
        PUSH,
        CHAT,
        EXTRA,
    ] {
        assert!(!raw.contains(decoy), "checkpoint leaked {decoy}");
    }

    assert_eq!(checkpoint["version"], 1);
    assert_eq!(checkpoint["paused"], true);
    assert_eq!(checkpoint["active"], json!([JOB]));
    assert_eq!(checkpoint["jobs"][0]["id"], JOB);
    assert!(
        checkpoint["jobs"][0]["files"]["mission.json"]
            .as_str()
            .unwrap()
            .contains(SOURCE)
    );
    assert!(
        checkpoint["jobs"][0]["files"]["receipt.json"]
            .as_str()
            .unwrap()
            .contains(RECEIPT)
    );
    assert_eq!(checkpoint["jobs"][0]["files"]["source/mean.py"], SOURCE);
    assert_eq!(checkpoint["runs"][0]["id"], RUN);
    assert!(
        checkpoint["runs"][0]["files"]["record.json"]
            .as_str()
            .unwrap()
            .contains(RECORD)
    );
    assert_eq!(
        checkpoint["runs"][0]["files"]["candidate/mean.py"],
        "candidate-mean"
    );
    assert!(
        checkpoint["capacity"].to_string().contains(LEASE),
        "pending lease missing from checkpoint"
    );
    assert_eq!(checkpoint["plans"][0]["id"], "series");

    let path = root.join("checkpoint.json");
    fs::write(&path, serde_json::to_vec(&checkpoint).unwrap()).unwrap();
    let parsed = invoke(
        root,
        &[
            "--pool",
            "pool.json",
            "peer",
            "--checkpoint",
            "--read-checkpoint",
            path.to_str().unwrap(),
        ],
    );
    assert!(
        parsed.status.success(),
        "{}",
        String::from_utf8_lossy(&parsed.stderr)
    );
    let again: Value = serde_json::from_slice(&parsed.stdout).unwrap();
    assert_eq!(again, checkpoint);
}

#[test]
fn unknown_version_and_fields_are_rejected() {
    let tmp = factory();
    let root = tmp.path();
    fs::create_dir(root.join("home")).unwrap();
    seed_workload(root);
    let mut checkpoint = export(root);

    checkpoint["version"] = json!(2);
    let path = root.join("bad-version.json");
    fs::write(&path, checkpoint.to_string()).unwrap();
    let out = invoke(
        root,
        &[
            "--pool",
            "pool.json",
            "peer",
            "--checkpoint",
            "--read-checkpoint",
            path.to_str().unwrap(),
        ],
    );
    assert!(!out.status.success());

    let mut checkpoint = export(root);
    checkpoint["extra"] = json!("no");
    let path = root.join("bad-top.json");
    fs::write(&path, checkpoint.to_string()).unwrap();
    let out = invoke(
        root,
        &[
            "--pool",
            "pool.json",
            "peer",
            "--checkpoint",
            "--read-checkpoint",
            path.to_str().unwrap(),
        ],
    );
    assert!(!out.status.success());

    let mut checkpoint = export(root);
    checkpoint["jobs"][0]["secret"] = json!("no");
    let path = root.join("bad-nested.json");
    fs::write(&path, checkpoint.to_string()).unwrap();
    let out = invoke(
        root,
        &[
            "--pool",
            "pool.json",
            "peer",
            "--checkpoint",
            "--read-checkpoint",
            path.to_str().unwrap(),
        ],
    );
    assert!(!out.status.success());
}

#[test]
fn symlink_out_of_state_is_not_followed() {
    let tmp = factory();
    let root = tmp.path();
    fs::create_dir(root.join("home")).unwrap();
    seed_workload(root);
    let outside = root.join("outside-secret");
    fs::write(&outside, OUTSIDE).unwrap();
    let link = state(root)
        .join("queue/jobs")
        .join(JOB)
        .join("source/leak.py");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(&outside, &link).unwrap();
    // A file that the mission does not name is no part of the job.
    assert!(!export(root).to_string().contains(OUTSIDE));

    let mission = json!({"version": 1, "goal": SOURCE, "files": ["mean.py", "leak.py"]});
    let job = state(root).join("queue/jobs").join(JOB);
    write(&job.join("mission.json"), &mission.to_string());
    let out = invoke(root, &["--pool", "pool.json", "peer", "--checkpoint"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !stdout.contains(OUTSIDE),
        "followed symlink into checkpoint"
    );
    assert!(!stderr.contains(OUTSIDE), "printed symlink target");
    assert!(!out.status.success(), "symlink export should refuse");
}

#[test]
fn path_traversal_is_rejected() {
    let tmp = factory();
    let root = tmp.path();
    fs::create_dir(root.join("home")).unwrap();
    seed_workload(root);
    let mut checkpoint = export(root);
    checkpoint["jobs"][0]["files"]["../remote.json"] = json!(REMOTE);
    let path = root.join("traverse.json");
    fs::write(&path, checkpoint.to_string()).unwrap();
    let out = invoke(
        root,
        &[
            "--pool",
            "pool.json",
            "peer",
            "--checkpoint",
            "--read-checkpoint",
            path.to_str().unwrap(),
        ],
    );
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains(REMOTE));

    checkpoint["jobs"][0]["files"]
        .as_object_mut()
        .unwrap()
        .remove("../remote.json");
    checkpoint["jobs"][0]["files"]["/etc/passwd"] = json!("no");
    fs::write(&path, checkpoint.to_string()).unwrap();
    let out = invoke(
        root,
        &[
            "--pool",
            "pool.json",
            "peer",
            "--checkpoint",
            "--read-checkpoint",
            path.to_str().unwrap(),
        ],
    );
    assert!(!out.status.success());
}

/// A factory whose worker takes only small jobs.
fn working() -> tempfile::TempDir {
    let tmp = factory();
    let root = tmp.path();
    fs::create_dir(root.join("home")).unwrap();
    fs::write(root.join("worker.py"), WORKER).unwrap();
    let mut pool = pool();
    pool["groups"]["local"]["limit"] = json!(20);
    pool["resources"]["cpu"]["context_bytes"] = json!(393_216);
    pool["resources"]["cpu"]["command"] = json!([PYTHON, "-I", "-S", root.join("worker.py"), root]);
    fs::write(root.join("pool.json"), pool.to_string()).unwrap();
    tmp
}

fn queue(root: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_spool"));
    command
        .current_dir(root)
        .args(["--pool", "pool.json", "queue"])
        .args(args)
        .env("HOME", root.join("home"))
        .env("XDG_CONFIG_HOME", root.join("config"));
    command
}

fn add(root: &Path, id: &str, bytes: usize) {
    let check = "raise SystemExit(any(open(name).read() != 'ok\\n' for name in 'ab'))";
    add_checked(root, id, bytes, check);
}

fn add_checked(root: &Path, id: &str, bytes: usize, check: &str) {
    let dir = root.join(id);
    fs::create_dir(&dir).unwrap();
    for name in ["a", "b"] {
        fs::write(dir.join(name), name.repeat(bytes) + "\n").unwrap();
    }
    let mission = json!({"version":1,"family":"repair","goal":"Make both files ok.","root":".",
        "files":["a","b"],"writable":["a","b"],"budget":2,"timeout_ms":20000,"verify":[PYTHON,"-c",check]});
    fs::write(dir.join("mission.json"), mission.to_string()).unwrap();
    let out = queue(root, &["add", &format!("{id}/mission.json"), "--id", id])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn job<'a>(checkpoint: &'a Value, id: &str) -> &'a Value {
    let jobs = checkpoint["jobs"].as_array().unwrap();
    let job = jobs.iter().find(|job| job["id"] == id);
    &job.unwrap_or_else(|| panic!("no {id}"))["files"]
}

#[test]
fn a_factory_that_did_jobs_can_be_exported_and_read_again() {
    let tmp = working();
    let root = tmp.path();
    add(root, "small", 10);
    // Too large for this worker, so the factory splits it.
    add(root, "wide", 220_000);
    let out = queue(root, &["work"]).output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = state(root).join("runs/q-small");
    assert!(run.join("steps").is_dir(), "the worker told its steps");
    // What an agent did with apps stays with the run, and a crash can leave a file half written.
    write(&run.join("hands.jsonl"), STEP);
    write(&run.join("hands.png"), STEP);
    write(&run.join(".tmpAb12Cd/a"), STEP);
    write(&state(root).join("queue/jobs/small/.tmpEf34Gh"), STEP);
    write(&state(root).join("queue/plans/.tmpIj56Kl"), STEP);

    let checkpoint = export(root);
    let receipt = |id: &str| -> Value {
        serde_json::from_str(job(&checkpoint, id)["receipt.json"].as_str().unwrap()).unwrap()
    };
    for id in ["small", "wide", "wide-s1", "wide-s2"] {
        assert_eq!(receipt(id)["status"], "verified", "{id}");
    }
    let split: Value =
        serde_json::from_str(job(&checkpoint, "wide")["split.json"].as_str().unwrap()).unwrap();
    assert_eq!(split["children"], json!(["wide-s1", "wide-s2"]));
    let runs = checkpoint["runs"].as_array().unwrap();
    let small = runs.iter().find(|run| run["id"] == "q-small").unwrap();
    assert_eq!(small["files"]["candidate/a"], "ok\n");
    assert!(
        !bytes_of(&checkpoint).contains(STEP),
        "what agents did stays here"
    );

    let path = root.join("checkpoint.json");
    fs::write(&path, checkpoint.to_string()).unwrap();
    let read = [
        "peer",
        "--checkpoint",
        "--read-checkpoint",
        path.to_str().unwrap(),
    ];
    let again = invoke(root, &[&["--pool", "pool.json"], &read[..]].concat());
    assert!(
        again.status.success(),
        "{}",
        String::from_utf8_lossy(&again.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&again.stdout).unwrap(),
        checkpoint
    );
}

#[test]
fn a_factory_can_be_exported_in_the_middle_of_a_call() {
    let tmp = working();
    let root = tmp.path();
    add(root, "small", 10);
    fs::write(root.join("hold"), "").unwrap();
    let mut shift = queue(root, &["work"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    until(|| root.join("started").exists());
    let cancel = queue(root, &["cancel", "small"]).output().unwrap();
    let out = invoke(root, &["--pool", "pool.json", "peer", "--checkpoint"]);
    fs::remove_file(root.join("hold")).unwrap();
    assert!(cancel.status.success());
    assert!(shift.wait().unwrap().success());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let checkpoint: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(checkpoint["active"], json!(["small"]));
    assert_eq!(checkpoint["runs"][0]["id"], "q-small");
    assert!(
        checkpoint["capacity"]["pending"]["q-small"].is_object(),
        "the open call travels too"
    );
    assert_eq!(
        job(&checkpoint, "small")["cancel"],
        "",
        "and so does the wish to drop its job"
    );
}

#[test]
fn a_file_that_nobody_knows_still_refuses_the_export() {
    let tmp = factory();
    let root = tmp.path();
    fs::create_dir(root.join("home")).unwrap();
    seed_workload(root);
    for (place, says) in [
        (
            format!("runs/{RUN}/strange.json"),
            "unrecognized run file strange.json",
        ),
        (
            format!("queue/jobs/{JOB}/strange.json"),
            "unrecognized job file strange.json",
        ),
    ] {
        let path = state(root).join(place);
        write(&path, EXTRA);
        let out = invoke(root, &["--pool", "pool.json", "peer", "--checkpoint"]);
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains(says));
        fs::remove_file(path).unwrap();
    }
    export(root);
}

/// Otherwise the standby gets nothing any more, and pays for finished jobs a second time.
#[test]
fn what_the_finder_or_a_crash_leaves_in_the_queue_stops_no_checkpoint() {
    let tmp = factory();
    let root = tmp.path();
    fs::create_dir(root.join("home")).unwrap();
    seed_workload(root);
    let own = state(root).join("queue/jobs").join(JOB);
    write(&own.join("source/.hidden"), "of the project");
    write(&own.join("source/lib/part.py"), "in a folder");
    let mission =
        json!({"version": 1, "goal": SOURCE, "files": ["mean.py", ".hidden", "lib/part.py"]});
    write(&own.join("mission.json"), &mission.to_string());
    let mut before = export(root);
    for place in [
        "queue/jobs/.DS_Store",
        "queue/active/.DS_Store",
        "queue/plans/.DS_Store",
        "queue/discovery/nightly.json.4711.tmp",
        &format!("queue/jobs/{JOB}/.DS_Store"),
        &format!("runs/{RUN}/.DS_Store"),
        // Where people look at what a job has and at what came of it.
        &format!("queue/jobs/{JOB}/source/.DS_Store"),
        &format!("queue/jobs/{JOB}/source/lib/.DS_Store"),
        &format!("runs/{RUN}/candidate/.DS_Store"),
    ] {
        let path = state(root).join(place);
        write(&path, "");
        fs::write(path, b"\0\0\0\x01Bud1\xff\xfe").unwrap();
    }
    let mut after = export(root);
    (before["made_at"], after["made_at"]) = (Value::Null, Value::Null);
    assert_eq!(after, before);
    // A file of the project with such a name belongs to its job.
    assert_eq!(
        after["jobs"][0]["files"]["source/.hidden"],
        "of the project"
    );
    assert_eq!(
        after["jobs"][0]["files"]["source/lib/part.py"],
        "in a folder"
    );
}

fn restore(root: &Path, checkpoint: &Value) -> std::process::Output {
    restore_as(root, checkpoint, &[])
}

fn restore_as(root: &Path, checkpoint: &Value, more: &[&str]) -> std::process::Output {
    let path = root.join("from-elsewhere.json");
    fs::write(&path, checkpoint.to_string()).unwrap();
    let file = path.to_str().unwrap();
    let args = [
        "--pool",
        "pool.json",
        "peer",
        "--checkpoint",
        "--restore",
        file,
    ];
    invoke(root, &[&args[..], more].concat())
}

fn work(root: &Path) -> Value {
    let out = queue(root, &["--json", "work"]).output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    serde_json::from_slice(&out.stdout).unwrap()
}

fn queued(root: &Path) -> Value {
    let out = queue(root, &["--json", "status", "--all"])
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout).unwrap()
}

fn status_of<'a>(report: &'a Value, id: &str) -> &'a Value {
    let jobs = report["jobs"].as_array().unwrap();
    &jobs.iter().find(|job| job["id"] == id).unwrap()["status"]
}

fn calls(root: &Path) -> usize {
    fs::read_to_string(root.join("calls")).map_or(0, |all| all.lines().count())
}

#[test]
fn a_standby_goes_on_where_a_lost_computer_stopped() {
    let tmp = working();
    let laptop = tmp.path();
    add(laptop, "done", 10);
    work(laptop);
    for id in ["asked", "next"] {
        add(laptop, id, 10);
    }
    fs::remove_file(laptop.join("started")).unwrap();
    fs::write(laptop.join("hold"), "").unwrap();
    let mut shift = queue(laptop, &["work"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    until(|| laptop.join("started").exists());
    let checkpoint = export(laptop);
    // The laptop is gone in the middle of a call.
    shift.kill().unwrap();
    shift.wait().unwrap();
    fs::remove_file(laptop.join("hold")).unwrap();

    let other = working();
    let standby = other.path();
    let mut pool: Value =
        serde_json::from_slice(&fs::read(standby.join("pool.json")).unwrap()).unwrap();
    pool["groups"]["local"]["slots"] = json!(2);
    fs::write(standby.join("pool.json"), pool.to_string()).unwrap();
    // It was ready before, with nothing to do.
    work(standby);
    let out = restore(standby, &checkpoint);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    let told: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        told,
        json!({"version":1,"status":"restored","jobs":3,"runs":2,"changed_on_both":[],"paused":false})
    );
    assert_eq!(kept(standby), kept(laptop), "nothing got lost on the way");

    let patch = queue(standby, &["patch", "done"]).output().unwrap();
    let said = String::from_utf8_lossy(&patch.stderr);
    assert!(patch.status.success(), "{said}");
    assert!(String::from_utf8_lossy(&patch.stdout).contains("+ok"));

    let report = work(standby);
    assert_eq!(status_of(&report, "done"), "verified");
    assert_eq!(status_of(&report, "next"), "verified");
    // Nobody can know whether that call still counts, so it keeps its place until it has to be over.
    assert_eq!(status_of(&report, "asked"), "uncertain");
    assert_eq!(report["counts"], json!({"verified":2,"uncertain":1}));
    assert_eq!(calls(standby), 1, "only the job that waited was asked for");
}

#[test]
fn a_checkpoint_never_covers_what_a_factory_has() {
    let tmp = working();
    let laptop = tmp.path();
    add(laptop, "theirs", 10);
    work(laptop);
    let checkpoint = export(laptop);

    let other = working();
    let own_job = other.path();
    add(own_job, "mine", 10);
    let before = kept(own_job);
    refused(&restore(own_job, &checkpoint), "has jobs of its own");
    assert_eq!(kept(own_job), before);
    assert!(!state(own_job).join("runs").exists());

    let other = working();
    let own_run = other.path();
    let record = state(own_run).join("runs/q-theirs/record.json");
    write(&record, "{}");
    refused(&restore(own_run, &checkpoint), "q-theirs/record.json");
    assert_eq!(fs::read_to_string(record).unwrap(), "{}");
    assert!(!state(own_run).join("queue/jobs").exists());

    // What somebody chose here stays. The laptop knows nothing of it.
    let other = working();
    let own_choice = other.path();
    write(
        &state(own_choice).join("capacity.json"),
        r#"{"spent":{},"pending":{},"off":["cpu"],"uses":{"local":{"how":"leftover"}}}"#,
    );
    assert!(restore(own_choice, &checkpoint).status.success());
    let capacity = &export(own_choice)["capacity"];
    assert_eq!(capacity["off"], json!(["cpu"]));
    assert_eq!(capacity["uses"]["local"]["how"], "leftover");
    assert_eq!(capacity["spent"], checkpoint["capacity"]["spent"]);
}

/// All that is exported but its time, what is common with another factory, and the list of
/// open jobs, which the next shift makes from the jobs.
fn kept(root: &Path) -> Value {
    let mut checkpoint = export(root);
    for own in ["active", "common", "made_at"] {
        checkpoint.as_object_mut().unwrap().remove(own);
    }
    checkpoint
}

type Spoil = fn(&mut Value);

#[test]
fn a_damaged_checkpoint_leaves_the_standby_empty() {
    let tmp = working();
    let laptop = tmp.path();
    add(laptop, "theirs", 10);
    work(laptop);
    // A pause travels too.
    assert!(queue(laptop, &["pause"]).status().unwrap().success());
    let good = export(laptop);
    let other = working();
    let standby = other.path();
    let damage: [(&str, Spoil); 5] = [
        ("changed_on_both", |c| {
            let job = c["jobs"][0].clone();
            c["jobs"].as_array_mut().unwrap().push(job);
        }),
        ("missing", |c| {
            let files = c["jobs"][0]["files"].as_object_mut().unwrap();
            files.remove("receipt.json");
        }),
        ("no numbers", |c| c["capacity"]["spent"] = json!("much")),
        ("outside", |c| {
            c["runs"][0]["files"]["../../../canary"] = json!(EXTRA);
        }),
        ("a file and a folder", |c| {
            c["jobs"][0]["files"]["source/a/b"] = json!(EXTRA);
        }),
    ];
    for (what, spoil) in damage {
        let mut bad = good.clone();
        spoil(&mut bad);
        assert!(!restore(standby, &bad).status.success(), "{what}");
        assert!(!state(standby).join("queue/jobs").exists(), "{what}");
        assert!(!state(standby).join("runs").exists(), "{what}");
        assert!(!standby.join("canary").exists(), "{what}");
    }
    // A restore that was cut off left a part behind. The same one goes on from there.
    let record = &good["runs"][0]["files"]["record.json"];
    write(
        &state(standby).join("runs/q-theirs/record.json"),
        record.as_str().unwrap(),
    );
    assert!(restore(standby, &good).status.success());
    assert_eq!(kept(standby), kept(laptop));
}

#[test]
fn a_plan_goes_on_at_the_standby_too() {
    let tmp = working();
    let laptop = tmp.path();
    add(laptop, "code", 10);
    let steps = ["a", "b"].map(|name| {
        let check = format!("raise SystemExit(open({name:?}).read() != 'ok\\n')");
        let mission = json!({"version":1,"family":"repair","goal":"Make this file ok.","root":".",
            "files":["a","b"],"writable":[name],"budget":2,"timeout_ms":20000,"verify":[PYTHON,"-c",check]});
        fs::write(laptop.join(format!("code/{name}.json")), mission.to_string()).unwrap();
        format!("{name}.json")
    });
    let plan = json!({"version":1,"missions":steps,"budget":4});
    fs::write(laptop.join("code/plan.json"), plan.to_string()).unwrap();
    let out = queue(
        laptop,
        &["advance", "code/plan.json", "--id", "both", "--enqueue"],
    );
    let mut out = out;
    assert!(out.output().unwrap().status.success());
    let checkpoint = export(laptop);
    assert_eq!(checkpoint["registered"][0]["id"], "both");

    // A plan was allowed for one pool, so only a standby with the same one goes on with it.
    let other = working();
    let standby = other.path();
    fs::copy(laptop.join("pool.json"), standby.join("pool.json")).unwrap();
    let out = restore(standby, &checkpoint);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    let report = work(standby);
    assert_eq!(report["plans"]["both"]["status"], "verified", "{report}");
}

#[test]
fn what_a_check_found_is_repaired_at_the_standby() {
    let tmp = tempfile::tempdir().unwrap();
    let laptop = tmp.path().join("laptop");
    let made = Command::new(PYTHON)
        .args(["-I", "-S", "examples/discover/prepare.py"])
        .arg(&laptop)
        .output()
        .unwrap();
    assert!(made.status.success());
    let args = ["discover", "profile.json", "--id", "scan"];
    assert!(queue(&laptop, &args).output().unwrap().status.success());
    let checkpoint = export(&laptop);

    // Like a plan, it was allowed for one pool, whose worker lies beside it.
    let standby = tmp.path().join("standby");
    fs::create_dir(&standby).unwrap();
    for item in fs::read_dir(&laptop).unwrap().map(Result::unwrap) {
        if item.file_type().unwrap().is_file() {
            fs::copy(item.path(), standby.join(item.file_name())).unwrap();
        }
    }
    let out = restore(&standby, &checkpoint);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    let report = work(&standby);
    assert_eq!(report["counts"], json!({"verified":2}), "{report}");

    // Only a fingerprint can stand there, and a campaign here is never replaced by another one.
    let mut other = export(&standby);
    other["campaigns"][0]["body"] = json!(EXTRA);
    refused(&restore(&laptop, &other), "invalid campaign");
    other["campaigns"][0]["body"] = json!(DIGEST);
    refused(&restore(&laptop, &other), "scan is another campaign here");
}

#[test]
fn a_campaign_goes_on_at_the_standby_after_an_edit_of_the_pool() {
    let tmp = tempfile::tempdir().unwrap();
    let laptop = tmp.path().join("laptop");
    let made = Command::new(PYTHON)
        .args(["-I", "-S", "examples/discover/prepare.py"])
        .arg(&laptop)
        .output()
        .unwrap();
    assert!(made.status.success());
    // Nobody knows what stands in a command, so that does not leave the computer.
    pooled(&laptop, |pool| {
        let group = pool["groups"].as_object().unwrap().keys().next().unwrap();
        pool["resources"]["other"] = json!({"group":group,"units":1,"context_bytes":8192,
            "disabled":true,"command":["true", "--", "--key", VAULT]});
    });
    let args = ["discover", "profile.json", "--id", "scan"];
    assert!(control(&laptop, &args));
    // An edit that docs/discovery.md allows.
    pooled(&laptop, |pool| {
        for group in pool["groups"].as_object_mut().unwrap().values_mut() {
            group["slots"] = json!(group["slots"].as_u64().unwrap() + 1);
        }
    });
    let checkpoint = export(&laptop);
    assert_eq!(checkpoint["pools"][0]["id"], "scan");
    assert!(!checkpoint.to_string().contains(VAULT));

    let standby = tmp.path().join("standby");
    fs::create_dir(&standby).unwrap();
    for item in fs::read_dir(&laptop).unwrap().map(Result::unwrap) {
        if item.file_type().unwrap().is_file() {
            fs::copy(item.path(), standby.join(item.file_name())).unwrap();
        }
    }
    let out = restore(&standby, &checkpoint);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    let first = |root: &Path| -> Value {
        let path = state(root).join("queue/discovery-pools/scan.json");
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    };
    assert_eq!(first(&standby), first(&laptop));
    let report = work(&standby);
    assert_eq!(report["counts"], json!({"verified":2}), "{report}");
    assert_eq!(hand_over(&standby, &laptop)["jobs"], 2);

    // A computer whose pool has another command there goes on without the campaign.
    let other = tmp.path().join("other");
    fs::create_dir(&other).unwrap();
    fs::copy(standby.join("pool.json"), other.join("pool.json")).unwrap();
    pooled(&other, |pool| {
        pool["resources"]["other"]["command"] = json!(["true"])
    });
    assert!(restore(&other, &checkpoint).status.success());
    assert!(
        !state(&other)
            .join("queue/discovery-pools/scan.json")
            .exists()
    );
}

/// A laptop with one finished job and one that waits, and a standby that took over from it.
fn both() -> (tempfile::TempDir, tempfile::TempDir) {
    let (laptop, standby) = (working(), working());
    add(laptop.path(), "done", 10);
    work(laptop.path());
    add(laptop.path(), "next", 10);
    hand_over(laptop.path(), standby.path());
    (laptop, standby)
}

fn hand_over(from: &Path, to: &Path) -> Value {
    let out = restore(to, &export(from));
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    serde_json::from_slice(&out.stdout).unwrap()
}

fn spent(root: &Path) -> Value {
    export(root)["capacity"]["spent"]["local"].clone()
}

#[test]
fn a_laptop_takes_back_what_the_standby_did() {
    let (laptop, standby) = both();
    let (laptop, standby) = (laptop.path(), standby.path());
    add(standby, "came-there", 10);
    work(standby);
    add(laptop, "came-here", 10);
    let told = hand_over(standby, laptop);
    assert_eq!(
        (&told["jobs"], &told["changed_on_both"]),
        (&json!(2), &json!([]))
    );
    let patch = queue(laptop, &["patch", "next"]).output().unwrap();
    assert!(String::from_utf8_lossy(&patch.stdout).contains("+ok"));

    let report = work(laptop);
    assert_eq!(report["counts"], json!({"verified":4}), "{report}");
    assert_eq!(
        (calls(laptop), calls(standby)),
        (2, 2),
        "nothing was asked twice"
    );
    assert_eq!(spent(laptop), 4, "every call counts, wherever it was made");

    // And away again. The standby takes only what is new, however often it is told.
    add(laptop, "later", 10);
    assert_eq!(hand_over(laptop, standby)["jobs"], 2);
    assert_eq!(hand_over(laptop, standby)["jobs"], 0);
    assert_eq!(work(standby)["counts"], json!({"verified":5}));
    assert_eq!((calls(standby), spent(standby)), (3, json!(5)));
}

fn copy(from: &Path, to: &Path) {
    if from.is_dir() {
        fs::create_dir_all(to).unwrap();
        for item in fs::read_dir(from).unwrap().map(Result::unwrap) {
            copy(&item.path(), &to.join(item.file_name()));
        }
    } else {
        fs::copy(from, to).unwrap();
    }
}

/// As after a move to a new computer. Nothing says that the two ever had something in common.
#[test]
fn a_queue_that_was_copied_by_hand_takes_what_the_other_one_did_since() {
    let (old, new) = (working(), working());
    let (old, new) = (old.path(), new.path());
    add(old, "before", 10);
    work(old);
    add(old, "next", 10);
    copy(&state(old), &state(new));
    work(old);
    assert_eq!(hand_over(old, new)["jobs"], 1);
    assert_eq!(work(new)["counts"], json!({"verified":2}));
    assert_eq!(
        (calls(new), spent(new)),
        (0, json!(2)),
        "each call counts once"
    );
}

#[test]
fn what_happened_on_both_sides_stays_with_the_better_end() {
    let (laptop, standby) = both();
    let (laptop, standby) = (laptop.path(), standby.path());
    for id in ["dropped-there", "dropped-here", "again-here"] {
        add(laptop, id, 10);
    }
    assert!(control(laptop, &["cancel", "again-here"]));
    hand_over(laptop, standby);
    // That one changes on the laptop alone, so nothing comes back for it.
    assert!(control(laptop, &["retry", "again-here"]));
    // Both do what waited, except for what somebody dropped on one of them.
    assert!(control(standby, &["cancel", "dropped-there"]));
    assert!(control(laptop, &["cancel", "dropped-here"]));
    work(standby);
    let old = export(standby);
    work(laptop);
    let own = fs::read(state(laptop).join("queue/jobs/next/receipt.json")).unwrap();
    let told = hand_over(standby, laptop);
    let twice = json!(["dropped-here", "dropped-there", "next"]);
    assert_eq!(told["changed_on_both"], twice);
    assert_eq!(
        told["jobs"], 1,
        "only the one that was dropped here is better there"
    );
    let same = fs::read(state(laptop).join("queue/jobs/next/receipt.json")).unwrap();
    assert_eq!(same, own, "of two that are as good, the one here stays");
    let report = work(laptop);
    assert_eq!(report["counts"], json!({"verified":5}), "{report}");
    // One before, two there and three here.
    assert_eq!(spent(laptop), 6);
    // The same checkpoint again changes nothing, and nothing is counted twice.
    let before = kept(laptop);
    assert_eq!(hand_over(standby, laptop)["jobs"], 0);
    assert_eq!(kept(laptop), before);

    let mut older = old;
    older["made_at"] = json!(1);
    refused(&restore(laptop, &older), "older than the one");
    assert_eq!(kept(laptop), before);
}

#[test]
fn a_file_that_is_newer_than_its_clock_says_can_be_restored_by_its_hash() {
    let (laptop, standby) = both();
    let (laptop, standby) = (laptop.path(), standby.path());
    // The clock of the standby was ahead, and somebody set it right.
    let mut ahead = export(standby);
    ahead["made_at"] = json!(4_102_444_800_u64);
    assert!(restore(laptop, &ahead).status.success());
    work(standby);
    let back = export(standby);
    let out = restore(laptop, &back);
    refused(&out, "a clock was set since");
    let said = String::from_utf8(out.stderr).unwrap();
    let hash = &said.split_once("--expect ").unwrap().1[..64];
    let other = "0".repeat(64);
    refused(&restore_as(laptop, &back, &["--expect", &other]), "sha256");
    assert_eq!(status_of(&queued(laptop), "next"), "queued");
    let out = restore_as(laptop, &back, &["--expect", hash]);
    assert!(out.status.success());
    assert_eq!(status_of(&queued(laptop), "next"), "verified");
}

/// Whether the queue is paused, and which agents are off.
fn switches(root: &Path) -> (bool, Value) {
    let checkpoint = export(root);
    let paused = checkpoint["paused"].as_bool().unwrap();
    (paused, checkpoint["capacity"]["off"].clone())
}

#[test]
fn what_a_person_switched_on_one_side_counts_on_the_other() {
    let (laptop, standby) = both();
    let (laptop, standby) = (laptop.path(), standby.path());
    let agent = |root: &Path, how: &str| {
        let out = invoke(root, &["--pool", "pool.json", "pool", how, "cpu"]);
        assert!(out.status.success());
    };
    assert!(control(laptop, &["pause"]));
    agent(laptop, "--off");
    hand_over(laptop, standby);
    assert_eq!(switches(standby), (true, json!(["cpu"])));

    // Here it goes on, and what comes back is what the other one had from here.
    assert!(control(laptop, &["resume"]));
    agent(laptop, "--on");
    hand_over(standby, laptop);
    assert_eq!(switches(laptop), (false, Value::Null));
    hand_over(laptop, standby);
    assert_eq!(switches(standby), (false, Value::Null));

    // The other way round it is the same.
    assert!(control(standby, &["pause"]));
    agent(standby, "--off");
    hand_over(laptop, standby);
    assert_eq!(switches(standby), (true, json!(["cpu"])));
    hand_over(standby, laptop);
    assert_eq!(switches(laptop), (true, json!(["cpu"])));
    assert!(control(standby, &["resume"]));
    agent(standby, "--on");
    hand_over(standby, laptop);
    assert_eq!(switches(laptop), (false, Value::Null));
}

#[test]
fn a_switch_that_an_older_program_said_nothing_about_stays_as_it_was_before() {
    let (laptop, standby) = both();
    let (laptop, standby) = (laptop.path(), standby.path());
    let own = json!({"spent":{},"pending":{},"off":["cpu"]});
    write(&state(standby).join("capacity.json"), &own.to_string());
    let file = state(standby).join("queue/common.json");
    let mut common: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let marks = common["marks"].as_object_mut().unwrap();
    marks.retain(|key, _| key.starts_with("jobs/"));
    fs::write(&file, common.to_string()).unwrap();
    assert!(control(laptop, &["pause"]));
    hand_over(laptop, standby);
    assert_eq!(switches(standby), (true, json!(["cpu"])));
}

/// Two jobs of a laptop whose checks need a file and a program that only it has.
fn needy(laptop: &Path, [file_id, program_id]: [&str; 2]) -> PathBuf {
    let tools = laptop.join("tools");
    let script =
        "import sys\nraise SystemExit(any(open(name).read() != 'ok\\n' for name in 'ab'))\n";
    write(&tools.join("check.py"), script);
    let program = tools.join("mycheck");
    write(&program, &format!("#!/usr/bin/env {PYTHON}\n{script}"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let file = tools.join("check.py");
    for (id, verify, needs) in [
        (file_id, json!([PYTHON, file]), json!([file])),
        (program_id, json!([program]), json!([])),
    ] {
        let dir = laptop.join(id);
        fs::create_dir(&dir).unwrap();
        for name in ["a", "b"] {
            fs::write(dir.join(name), "not yet\n").unwrap();
        }
        let mission = json!({"version":1,"family":"repair","goal":"Make both files ok.","root":".",
            "files":["a","b"],"writable":["a","b"],"budget":2,"timeout_ms":20000,
            "verify":verify,"verify_files":needs});
        fs::write(dir.join("mission.json"), mission.to_string()).unwrap();
        let add = ["add", &*format!("{id}/mission.json"), "--id", id];
        assert!(control(laptop, &add));
    }
    tools
}

#[cfg(unix)]
#[test]
fn a_job_that_only_the_other_computer_can_check_waits_for_it() {
    let (laptop, standby) = (working(), working());
    let (laptop, standby) = (laptop.path(), standby.path());
    let tools = needy(laptop, ["file", "program"]);
    add(laptop, "plain", 10);
    hand_over(laptop, standby);
    let before = kept(laptop);
    // Both computers are one here, so what only the laptop has is moved aside.
    let away = laptop.join("away");
    fs::rename(&tools, &away).unwrap();
    let report = work(standby);
    assert_eq!(report["counts"], json!({"verified":1,"blocked":2}));
    assert_eq!(
        report["skipped"],
        json!({"file":"other_computer","program":"other_computer"})
    );
    for (id, what) in [("file", "check.py"), ("program", "mycheck")] {
        let out = queue(standby, &["--json", "status", id]).output().unwrap();
        let row: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(row["reason"], "other_computer", "{row}");
        assert!(row["why"].as_str().unwrap().contains(what), "{row}");
        assert!(!state(standby).join("runs").join(format!("q-{id}")).exists());
    }
    assert_eq!(
        (calls(standby), &work(standby)["counts"]["blocked"]),
        (1, &json!(2))
    );

    // At the laptop they wait as they did, and it can do them.
    assert_eq!(hand_over(standby, laptop)["jobs"], 1);
    let after = kept(laptop);
    for id in ["file", "program"] {
        assert_eq!(job(&after, id), job(&before, id));
    }
    fs::rename(&away, &tools).unwrap();
    assert_eq!(work(laptop)["counts"], json!({"verified":3}));
    assert_eq!(calls(laptop), 2);
    hand_over(laptop, standby);
    assert_eq!(work(standby)["counts"], json!({"verified":3}));

    // One of its own that breaks is still held for a person.
    let more = needy(standby, ["own-file", "own-program"]);
    fs::remove_dir_all(more).unwrap();
    assert_eq!(work(standby)["counts"], json!({"verified":3,"held":2}));
}

/// After a move to a new computer nobody goes on with it anywhere else.
#[cfg(unix)]
#[test]
fn a_job_that_came_along_to_a_new_computer_is_held_like_any_other() {
    let (old, new) = (working(), working());
    let (old, new) = (old.path(), new.path());
    let tools = needy(old, ["file", "program"]);
    hand_over(old, new);
    let job = |id: &str| {
        let out = queue(new, &["--json", "status", id]).output().unwrap();
        let row: Value = serde_json::from_slice(&out.stdout).unwrap();
        (row["status"].clone(), row["reason"].clone())
    };
    let held = |why: &str| (json!("held"), json!(why));
    // The file is here, and somebody edited it since.
    let check = tools.join("check.py");
    let script = fs::read_to_string(&check).unwrap();
    fs::write(&check, format!("{script}# A comment.\n")).unwrap();
    let away = old.join("away");
    fs::rename(tools.join("mycheck"), &away).unwrap();
    work(new);
    assert_eq!(job("file"), held("input_changed"));
    let waits = (json!("blocked"), json!("other_computer"));
    assert_eq!(job("program"), waits);
    // Whoever goes back to the old one after all finds both there as they were.
    assert_eq!(hand_over(new, old)["jobs"], 0);
    fs::write(&check, script).unwrap();
    assert!(control(new, &["retry", "file"]));

    // What is missing here stays missing, and only a person knows that the old one is gone.
    fs::rename(&check, old.join("check")).unwrap();
    work(new);
    assert_eq!((job("file"), job("program")), (waits.clone(), waits));
    let out = invoke(new, &["--pool", "pool.json", "cloud", "standby", "--off"]);
    assert!(out.status.success());
    work(new);
    assert_eq!(job("file"), held("input_changed"));
    assert_eq!(job("program"), held("execution_error"));
    fs::rename(old.join("check"), check).unwrap();
    fs::rename(away, tools.join("mycheck")).unwrap();
    for id in ["file", "program"] {
        assert!(control(new, &["retry", id]));
    }
    assert_eq!(work(new)["counts"], json!({"verified":2}));
}

/// An older program holds such a job, and nobody at the laptop has to try it again for that.
#[test]
fn a_job_that_was_only_held_there_goes_on_here() {
    let (laptop, standby) = both();
    let (laptop, standby) = (laptop.path(), standby.path());
    let mut back = export(standby);
    let jobs = back["jobs"].as_array_mut().unwrap();
    let next = jobs.iter_mut().find(|job| job["id"] == "next").unwrap();
    let mut receipt: Value =
        serde_json::from_str(next["files"]["receipt.json"].as_str().unwrap()).unwrap();
    (receipt["status"], receipt["reason"]) = (json!("held"), json!("execution_error"));
    next["files"]["receipt.json"] = json!(receipt.to_string());
    assert!(restore(laptop, &back).status.success());
    assert_eq!(work(laptop)["counts"], json!({"verified":2}));
}

#[test]
fn two_jobs_with_one_name_are_never_mixed_up() {
    let (laptop, standby) = both();
    let (laptop, standby) = (laptop.path(), standby.path());
    for (root, bytes) in [(laptop, 10), (standby, 20)] {
        add(root, "namesake", bytes);
    }
    let before = kept(laptop);
    let out = restore(laptop, &export(standby));
    refused(&out, "both have a job called namesake");
    assert_eq!(kept(laptop), before);
}

#[test]
fn a_way_back_that_was_cut_off_goes_on_and_counts_nothing_twice() {
    let (laptop, standby) = both();
    let (laptop, standby) = (laptop.path(), standby.path());
    work(standby);
    let back = export(standby);
    // A file where a folder belongs ends it after the calls were counted.
    let plans = state(laptop).join("queue/plans");
    write(&plans, "in the way");
    assert!(!restore(laptop, &back).status.success());
    assert_eq!(spent(laptop), 2);
    fs::remove_file(plans).unwrap();
    let out = restore(laptop, &back);
    assert!(out.status.success());
    assert_eq!(work(laptop)["counts"], json!({"verified":2}));
    assert_eq!((calls(laptop), spent(laptop)), (1, json!(2)));
}

/// All jobs are there then, and only the last note of them is missing.
#[test]
fn a_first_takeover_that_was_cut_off_at_its_end_is_known_the_next_time() {
    let (laptop, standby) = limited(20);
    let (laptop, standby) = (laptop.path(), standby.path());
    add(laptop, "done", 10);
    work(laptop);
    add(laptop, "next", 10);
    let first = export(laptop);
    // This ends the first try right before the jobs come.
    let rest = state(standby).join("queue/jobs/.rest");
    write(&rest, "");
    assert!(!restore(standby, &first).status.success());
    let common = state(standby).join("queue/common.json");
    let cut = fs::read_to_string(&common).unwrap();
    fs::remove_file(rest).unwrap();
    assert!(restore(standby, &first).status.success());
    work(laptop);
    let back = export(laptop);
    // An older program noted no job before they all were there.
    let mut older: Value = serde_json::from_str(&cut).unwrap();
    let marks = older["marks"].as_object_mut().unwrap();
    marks.retain(|key, _| !key.starts_with("jobs/"));
    let (stood, other) = (state(standby), standby.join("other"));
    copy(&stood, &other);
    for cut in [cut, older.to_string()] {
        fs::remove_dir_all(&stood).unwrap();
        copy(&other, &stood);
        fs::write(&common, cut).unwrap();
        let out = restore(standby, &back);
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{said}");
        assert_eq!((spent(standby), used(standby)), (json!(2), json!(2)));
        assert_eq!(work(standby)["counts"], json!({"verified":2}));
        assert_eq!(calls(standby), 0);
    }
}

/// As when the disk is full or the power goes in the middle of it.
#[test]
fn a_run_comes_as_a_whole_and_a_part_of_one_stops_nothing() {
    let (laptop, standby) = both();
    let (laptop, standby) = (laptop.path(), standby.path());
    work(standby);
    let back = export(standby);
    // One file cannot be in another one, and that comes before the record.
    let mut broken = back.clone();
    let runs = broken["runs"].as_array_mut().unwrap();
    let run = runs.iter_mut().find(|run| run["id"] == "q-next").unwrap();
    run["files"]["candidate/a/b"] = json!("no room");
    assert!(!restore(laptop, &broken).status.success());
    let run = state(laptop).join("runs/q-next");
    assert!(!run.exists());

    // An older program left it like this, and then refused every checkpoint for that.
    write(&run.join("candidate/a"), "ok\n");
    assert_eq!(export(laptop)["runs"].as_array().unwrap().len(), 1);
    let out = restore(laptop, &back);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    let patch = queue(laptop, &["patch", "next"]).output().unwrap();
    assert!(String::from_utf8_lossy(&patch.stdout).contains("+ok"));
    assert_eq!(work(laptop)["counts"], json!({"verified":2}));
    assert_eq!((calls(laptop), spent(laptop)), (1, json!(2)));
}

#[test]
fn an_open_call_stays_with_whoever_has_its_job() {
    let (laptop, standby) = both();
    let (laptop, standby) = (laptop.path(), standby.path());
    work(standby);
    let path = state(laptop).join("capacity.json");
    let mut capacity: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let call = json!({"groups":["local"],"role":"writer","step":1,"total_units":1,
        "until":4_102_444_800_u64});
    capacity["pending"]["by-hand"] = call.clone();
    fs::write(&path, capacity.to_string()).unwrap();
    // This job is the same on both, so nothing of it is taken.
    let mut back = export(standby);
    back["capacity"]["pending"]["q-done"] = call;
    assert!(restore(laptop, &back).status.success());
    let open = &export(laptop)["capacity"]["pending"];
    assert_eq!(
        open.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["by-hand"]
    );
}

#[test]
fn what_is_out_of_order_there_says_nothing_about_this_computer() {
    let (laptop, standby) = both();
    let (laptop, standby) = (laptop.path(), standby.path());
    work(standby);
    let path = state(laptop).join("capacity.json");
    let mut capacity: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    capacity["asked"] = json!({"a tool here":[1, null]});
    capacity["cooldowns"] = json!({"local":5});
    fs::write(&path, capacity.to_string()).unwrap();
    let mut back = export(standby);
    back["capacity"]["asked"] = json!({"a tool there":[2, "it is missing"]});
    back["capacity"]["unavailable"] = json!(["there"]);
    // A provider that asks for a break asks the account, wherever that works.
    back["capacity"]["cooldowns"] = json!({"local":7});
    assert!(restore(laptop, &back).status.success());
    let capacity = &export(laptop)["capacity"];
    assert_eq!(capacity["asked"], json!({"a tool here":[1, null]}));
    assert_eq!(capacity["unavailable"], Value::Null);
    assert_eq!(capacity["cooldowns"], json!({"local":7}));
}

#[test]
fn nothing_is_taken_back_while_a_shift_runs() {
    let (laptop, standby) = both();
    let (laptop, standby) = (laptop.path(), standby.path());
    work(standby);
    let back = export(standby);
    fs::remove_file(laptop.join("started")).unwrap();
    fs::write(laptop.join("hold"), "").unwrap();
    let mut shift = queue(laptop, &["work"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    until(|| laptop.join("started").exists());
    let out = restore(laptop, &back);
    fs::remove_file(laptop.join("hold")).unwrap();
    assert!(shift.wait().unwrap().success());
    refused(&out, "a shift works here");
}

fn control(root: &Path, args: &[&str]) -> bool {
    queue(root, args).output().unwrap().status.success()
}

fn refused(out: &std::process::Output, says: &str) {
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(said.contains(says), "{said}");
}

fn until(mut there: impl FnMut() -> bool) {
    let start = Instant::now();
    while !there() {
        assert!(start.elapsed() < Duration::from_secs(20), "it never came");
        thread::sleep(Duration::from_millis(20));
    }
}

/// Changes the pool of a factory.
fn pooled(root: &Path, change: impl FnOnce(&mut Value)) {
    let path = root.join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    change(&mut pool);
    fs::write(path, pool.to_string()).unwrap();
}

/// How much of a limit of 20 is used.
fn used(root: &Path) -> Value {
    export(root)["capacity"]["usage"]["plan"]["used"].clone()
}

/// Two factories whose worker has a plan with so many calls.
fn limited(most: u64) -> (tempfile::TempDir, tempfile::TempDir) {
    let both = (working(), working());
    for root in [both.0.path(), both.1.path()] {
        pooled(root, |pool| {
            // It starts over in some years, and not while this test runs.
            pool["windows"] =
                json!({"plan":{"kind":"periodic","limit":most,"seconds":1_u64 << 31}});
            pool["resources"]["cpu"]["windows"] = json!(["plan"]);
        });
    }
    both
}

#[test]
fn what_both_used_of_a_limit_counts_together() {
    let (laptop, standby) = limited(4);
    let (laptop, standby) = (laptop.path(), standby.path());
    add(laptop, "done", 10);
    work(laptop);
    hand_over(laptop, standby);
    for (root, id) in [(laptop, "here"), (standby, "there")] {
        add(root, id, 10);
        work(root);
    }
    hand_over(standby, laptop);
    // One before and one on each side. So a single one is left of four.
    for id in ["fourth", "fifth"] {
        add(laptop, id, 10);
    }
    let report = work(laptop);
    assert_eq!(report["counts"], json!({"verified":4,"blocked":1}));
    assert_eq!(calls(laptop) + calls(standby), 4);
    // The way there adds up as well.
    hand_over(laptop, standby);
    assert_eq!(work(standby)["counts"], json!({"verified":4,"blocked":1}));
}

/// As somebody does who wants to see first whether its agents work.
#[test]
fn a_standby_that_was_tried_by_hand_takes_over_and_all_calls_add_up() {
    let (laptop, standby) = limited(20);
    let (laptop, standby) = (laptop.path(), standby.path());
    add(standby, "try", 10);
    fs::remove_dir_all(state(standby)).unwrap();
    let args = [
        "--pool",
        "pool.json",
        "run",
        "try/mission.json",
        "--id",
        "by-hand",
    ];
    assert!(invoke(standby, &args).status.success());
    let ledger = state(standby).join("capacity.json");
    let mut capacity: Value = serde_json::from_slice(&fs::read(&ledger).unwrap()).unwrap();
    let call = json!({"groups":["local"],"role":"writer","step":1,"total_units":1,
        "until":4_102_444_800_u64});
    capacity["pending"]["open-here"] = call;
    capacity["uses"] = json!({"local":{"how":"leftover"}});
    fs::write(&ledger, capacity.to_string()).unwrap();

    for id in ["one", "two"] {
        add(laptop, id, 10);
    }
    work(laptop);
    add(laptop, "three", 10);
    let checkpoint = export(laptop);
    // The first try ends right after the calls were counted, and the next one a little later.
    let paused = state(standby).join("queue/paused");
    fs::create_dir_all(&paused).unwrap();
    assert!(!restore(standby, &checkpoint).status.success());
    assert_eq!(spent(standby), 3);
    fs::remove_dir(paused).unwrap();
    let plans = state(standby).join("queue/plans");
    write(&plans, "in the way");
    assert!(!restore(standby, &checkpoint).status.success());
    fs::remove_file(plans).unwrap();
    for _ in 0..2 {
        let out = restore(standby, &checkpoint);
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{said}");
        assert_eq!((spent(standby), used(standby)), (json!(3), json!(3)));
    }
    let capacity = &export(standby)["capacity"];
    assert!(capacity["pending"]["open-here"].is_object());
    assert_eq!(capacity["uses"]["local"]["how"], "leftover");
}

#[test]
fn a_limit_counts_each_call_once_however_often_the_two_meet() {
    let (laptop, standby) = limited(20);
    let (laptop, standby) = (laptop.path(), standby.path());
    let mut made = 0;
    for round in 0..3 {
        add(laptop, &format!("here-{round}"), 10);
        work(laptop);
        hand_over(laptop, standby);
        // Both go on from here, and each job is done once.
        add(standby, &format!("there-{round}"), 10);
        work(standby);
        add(laptop, &format!("meanwhile-{round}"), 10);
        work(laptop);
        let back = export(standby);
        // The first try ends after the calls were counted.
        let plans = state(laptop).join("queue/plans");
        fs::remove_dir_all(&plans).ok();
        write(&plans, "in the way");
        assert!(!restore(laptop, &back).status.success());
        fs::remove_file(plans).unwrap();
        assert!(restore(laptop, &back).status.success());
        made += 3;
        assert_eq!(used(laptop), made);
        assert_eq!(calls(laptop) + calls(standby), made);
    }
}

/// The ledger has the calls of the other computer then, and nothing else says so yet.
#[test]
fn a_takeover_that_was_cut_off_after_it_counted_does_not_count_again() {
    let (laptop, standby) = limited(20);
    let (laptop, standby) = (laptop.path(), standby.path());
    let job = |root: &Path, id: &str| {
        add(root, id, 10);
        work(root);
    };
    job(laptop, "first");
    // An older program did not say so. Into an empty factory it is the same ledger then.
    let ledger = |root: &Path| state(root).join("capacity.json");
    fs::copy(ledger(laptop), ledger(standby)).unwrap();
    hand_over(laptop, standby);
    assert_eq!((spent(standby), used(standby)), (json!(1), json!(1)));
    job(standby, "second");
    job(standby, "third");
    // A folder where a file belongs ends it there.
    let paused = state(laptop).join("queue/paused");
    fs::create_dir(&paused).unwrap();
    for _ in 0..2 {
        assert!(!restore(laptop, &export(standby)).status.success());
        assert_eq!((spent(laptop), used(laptop)), (json!(3), json!(3)));
    }
    // What the other one takes from here meanwhile is nothing new to it.
    hand_over(laptop, standby);
    assert_eq!((spent(standby), used(standby)), (json!(3), json!(3)));
    fs::remove_dir(&paused).unwrap();
    job(standby, "fourth");
    for _ in 0..2 {
        hand_over(standby, laptop);
        assert_eq!((spent(laptop), used(laptop)), (json!(4), json!(4)));
    }
    assert_eq!(work(laptop)["counts"], json!({"verified":4}));
    assert_eq!(calls(laptop) + calls(standby), 4);
}

#[test]
fn a_plan_that_began_at_the_standby_goes_on_at_the_laptop() {
    let (laptop, standby) = (working(), working());
    let (laptop, standby) = (laptop.path(), standby.path());
    // A plan was allowed for one pool.
    fs::copy(laptop.join("pool.json"), standby.join("pool.json")).unwrap();
    let plan = |root: &Path, id: &str| {
        add(root, id, 10);
        let steps = json!({"version":1,"missions":["mission.json"],"budget":2});
        fs::write(root.join(id).join("plan.json"), steps.to_string()).unwrap();
        let file = format!("{id}/plan.json");
        let args = ["advance", &file, "--id", &format!("plan-{id}"), "--enqueue"];
        assert!(control(root, &args));
    };
    plan(laptop, "first");
    assert_eq!(work(laptop)["plans"]["plan-first"]["status"], "verified");
    hand_over(laptop, standby);
    plan(standby, "second");
    hand_over(standby, laptop);
    let report = work(laptop);
    assert_eq!(
        report["plans"]["plan-second"]["status"], "verified",
        "{report}"
    );
}

/// From now on no two answers of this one's worker are the same.
fn numbered(root: &Path) {
    let numbered = WORKER.replace(
        r#"name: "ok\n" for"#,
        r#"name: "ok\n%d\n" % len(open(root / "calls").readlines()) for"#,
    );
    assert_ne!(numbered, WORKER);
    fs::write(root.join("worker.py"), numbered).unwrap();
}

/// Ends one more call, and begins nothing after that.
fn one_call(root: &Path) {
    let _ = fs::remove_file(root.join("started"));
    fs::write(root.join("hold"), "").unwrap();
    let mut shift = queue(root, &["work"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    until(|| root.join("started").exists());
    assert!(control(root, &["stop"]));
    fs::remove_file(root.join("hold")).unwrap();
    assert!(shift.wait().unwrap().success());
}

/// Both did its first step, each in its own words, and the next one builds on that.
fn a_plan_that_both_began(goes_on_here: bool) {
    let (laptop, standby) = (working(), working());
    let (laptop, standby) = (laptop.path(), standby.path());
    numbered(laptop);
    fs::copy(laptop.join("pool.json"), standby.join("pool.json")).unwrap();
    let folder = laptop.join("code");
    fs::create_dir(&folder).unwrap();
    for name in ["a", "b"] {
        fs::write(folder.join(name), "not yet\n").unwrap();
        let check = format!("raise SystemExit(not open({name:?}).read().startswith('ok'))");
        let mission = json!({"version":1,"family":"repair","goal":"Make this file ok.","root":".",
            "files":["a","b"],"writable":[name],"budget":2,"timeout_ms":20000,"verify":[PYTHON,"-c",check]});
        fs::write(folder.join(format!("{name}.json")), mission.to_string()).unwrap();
    }
    let plan = json!({"version":1,"missions":["a.json","b.json"],"budget":4});
    fs::write(folder.join("plan.json"), plan.to_string()).unwrap();
    let advance = ["advance", "code/plan.json", "--id", "both"];
    assert!(control(laptop, &[&advance[..], &["--enqueue"]].concat()));

    // The first step waits on both.
    let agent = |how: &str| {
        let out = invoke(laptop, &["--pool", "pool.json", "pool", how, "cpu"]);
        assert!(out.status.success());
    };
    agent("--off");
    work(laptop);
    agent("--on");
    hand_over(laptop, standby);
    assert_eq!(work(standby)["plans"]["both"]["status"], "verified");
    // The laptop still ends that one, and begins nothing more.
    one_call(laptop);
    if goes_on_here {
        agent("--off");
        work(laptop);
        agent("--on");
    }
    assert_eq!(calls(laptop), 3);

    hand_over(standby, laptop);
    let report = work(laptop);
    assert_eq!(report["plans"]["both"]["status"], "verified", "{report}");
    assert_eq!(calls(laptop), 3 + usize::from(goes_on_here));
    let patch = queue(laptop, &[&advance[..], &["--patch"]].concat())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&patch.stderr);
    assert!(patch.status.success(), "{said}");
}

#[test]
fn a_plan_comes_back_with_the_steps_that_it_is_made_of() {
    a_plan_that_both_began(false);
}

#[test]
fn a_plan_that_went_on_here_takes_no_step_from_there() {
    a_plan_that_both_began(true);
}

/// A job that is too large for one call, of which both did the second piece, each in its own
/// words. The last piece has the words of all, so that is never the same on both.
fn split_on_both() -> (tempfile::TempDir, tempfile::TempDir) {
    let (laptop, standby) = (working(), working());
    for root in [laptop.path(), standby.path()] {
        numbered(root);
    }
    let check = "raise SystemExit(any(open(name).read()[:3] != 'ok\\n' for name in 'ab'))";
    add_checked(laptop.path(), "wide", 220_000, check);
    one_call(laptop.path());
    hand_over(laptop.path(), standby.path());
    assert_eq!(work(standby.path())["counts"], json!({"verified":1}));
    (laptop, standby)
}

/// The job and its pieces, with all that they are made of.
fn wide(root: &Path) -> Value {
    let all = export(root);
    let of = |folder: &str, start: &str| {
        let all = all[folder].as_array().unwrap().iter();
        let all = all.filter(|one| one["id"].as_str().unwrap().starts_with(start));
        all.cloned().collect::<Vec<_>>()
    };
    json!([of("jobs", "wide"), of("runs", "q-wide")])
}

#[test]
fn a_split_job_that_both_ended_stays_with_all_of_its_pieces() {
    let (laptop, standby) = split_on_both();
    let (laptop, standby) = (laptop.path(), standby.path());
    assert_eq!(work(laptop)["counts"], json!({"verified":1}));
    let own = wide(laptop);
    assert_ne!(own, wide(standby));
    let told = hand_over(standby, laptop);
    let twice = json!(["wide", "wide-join", "wide-s2"]);
    assert_eq!(
        (&told["jobs"], &told["changed_on_both"]),
        (&json!(0), &twice)
    );
    assert_eq!(wide(laptop), own);
    assert_eq!(spent(laptop), 3, "every call counts");
    hand_over(laptop, standby);
    assert_eq!(wide(standby), own, "both have the same again");
    assert_eq!(spent(standby), 3);
}

#[test]
fn a_split_job_comes_back_with_the_pieces_that_it_is_made_of() {
    let (laptop, standby) = split_on_both();
    let (laptop, standby) = (laptop.path(), standby.path());
    one_call(laptop);
    // The laptop began one more piece, which the end from there does not need.
    let jobs = state(laptop).join("queue/jobs");
    copy(&jobs.join("wide-s1"), &jobs.join("wide-s3"));
    let path = jobs.join("wide-s3/receipt.json");
    let mut receipt: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for (key, new) in [
        ("id", "wide-s3"),
        ("run", "q-wide-s3"),
        ("status", "queued"),
    ] {
        receipt[key] = json!(new);
    }
    receipt["binding"] = Value::Null;
    fs::write(&path, receipt.to_string()).unwrap();
    write(&state(laptop).join("queue/active/wide-s3"), "");

    hand_over(standby, laptop);
    let report = work(laptop);
    assert_eq!(status_of(&report, "wide-s3"), "cancelled", "{report}");
    assert_eq!((calls(laptop), spent(laptop)), (2, json!(3)));
    // That one is known on both in the end, and all else is what the standby made.
    hand_over(laptop, standby);
    assert_eq!(wide(laptop), wide(standby));
    assert_eq!((calls(laptop), calls(standby)), (2, 1));
}

/// The standby ended all pieces, and not yet the whole.
#[test]
fn of_a_split_job_that_nobody_ended_all_pieces_come_from_where_more_is_done() {
    let (laptop, standby) = split_on_both();
    let (laptop, standby) = (laptop.path(), standby.path());
    one_call(laptop);
    let mut back = export(standby);
    let whole = job(&export(laptop), "wide").clone();
    let jobs = back["jobs"].as_array_mut().unwrap();
    jobs.iter_mut().find(|job| job["id"] == "wide").unwrap()["files"] = whole;
    assert!(restore(laptop, &back).status.success());
    assert_eq!(work(laptop)["counts"], json!({"verified":1}));
    assert_eq!((calls(laptop), spent(laptop)), (2, json!(3)));
    let (own, theirs) = (export(laptop), export(standby));
    for piece in ["wide-s2", "wide-join"] {
        assert_eq!(job(&own, piece), job(&theirs, piece));
    }
}

#[test]
fn nothing_is_taken_back_while_a_shift_finishes_its_jobs() {
    let (laptop, standby) = both();
    let (laptop, standby) = (laptop.path(), standby.path());
    work(standby);
    let back = export(standby);
    fs::remove_file(laptop.join("started")).unwrap();
    fs::write(laptop.join("hold"), "").unwrap();
    let mut shift = queue(laptop, &["work"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    until(|| laptop.join("started").exists());
    // Another shift may begin from here on, and this one still has its job.
    assert!(control(laptop, &["stop", "--hand-over"]));
    let out = restore(laptop, &back);
    fs::remove_file(laptop.join("hold")).unwrap();
    assert!(shift.wait().unwrap().success());
    refused(&out, "a shift works here");
    assert!(restore(laptop, &back).status.success());
}

#[test]
fn a_shift_that_waits_at_the_standby_begins_what_comes() {
    let laptop = working();
    let laptop = laptop.path();
    for id in ["one", "two"] {
        add(laptop, id, 10);
    }
    let standby = working();
    let standby = standby.path();
    let mut shift = queue(standby, &["--json", "work", "--for-seconds", "60"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    until(|| state(standby).join("queue/active").exists());
    hand_over(laptop, standby);
    until(|| calls(standby) == 2 || shift.try_wait().unwrap().is_some());
    assert!(shift.try_wait().unwrap().is_none(), "the shift ended");
    assert!(control(standby, &["stop"]));
    assert!(shift.wait().unwrap().success());
    assert_eq!(work(standby)["counts"], json!({"verified":2}));
}
