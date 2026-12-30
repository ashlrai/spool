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
    let dir = root.join(id);
    fs::create_dir(&dir).unwrap();
    for name in ["a", "b"] {
        fs::write(dir.join(name), name.repeat(bytes) + "\n").unwrap();
    }
    let check = "raise SystemExit(any(open(name).read() != 'ok\\n' for name in 'ab'))";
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

fn restore(root: &Path, checkpoint: &Value) -> std::process::Output {
    let path = root.join("from-elsewhere.json");
    fs::write(&path, checkpoint.to_string()).unwrap();
    let file = path.to_str().unwrap();
    invoke(
        root,
        &[
            "--pool",
            "pool.json",
            "peer",
            "--checkpoint",
            "--restore",
            file,
        ],
    )
}

fn work(root: &Path) -> Value {
    let out = queue(root, &["--json", "work"]).output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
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
        json!({"version":1,"status":"restored","jobs":3,"runs":2,"paused":false})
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
    let before = export(own_job);
    refused(&restore(own_job, &checkpoint), "has jobs of its own");
    assert_eq!(export(own_job), before);
    assert!(!state(own_job).join("runs").exists());

    let other = working();
    let own_calls = other.path();
    write(
        &state(own_calls).join("capacity.json"),
        r#"{"spent":{"local":3},"pending":{}}"#,
    );
    refused(&restore(own_calls, &checkpoint), "already counted calls");
    assert!(!state(own_calls).join("queue/jobs").exists());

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

/// All that is exported but the list of open jobs, which the next shift makes from the jobs.
fn kept(root: &Path) -> Value {
    let mut checkpoint = export(root);
    checkpoint.as_object_mut().unwrap().remove("active");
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
        ("twice", |c| {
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
    refused(&restore(&laptop, &other), "scan.json");
}

/// A laptop with one finished job and one that waits, and a standby that has done that one too.
fn both() -> (tempfile::TempDir, tempfile::TempDir) {
    let (laptop, standby) = (working(), working());
    add(laptop.path(), "done", 10);
    work(laptop.path());
    add(laptop.path(), "next", 10);
    let away = restore(standby.path(), &export(laptop.path()));
    assert!(away.status.success());
    work(standby.path());
    (laptop, standby)
}

#[test]
fn a_laptop_takes_back_what_the_standby_did() {
    let (laptop, standby) = both();
    let (laptop, standby) = (laptop.path(), standby.path());
    add(standby, "came-there", 10);
    add(laptop, "came-here", 10);
    work(standby);
    let out = restore(laptop, &export(standby));
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    let patch = queue(laptop, &["patch", "next"]).output().unwrap();
    assert!(String::from_utf8_lossy(&patch.stdout).contains("+ok"));

    let report = work(laptop);
    assert_eq!(report["counts"], json!({"verified":4}), "{report}");
    assert_eq!(calls(standby), 2);
    assert_eq!(
        calls(laptop),
        2,
        "for its first job and the one that came here"
    );
    let spent = &export(laptop)["capacity"]["spent"]["local"];
    assert_eq!(spent, 4, "every call counts once, wherever it was made");
}

#[test]
fn a_laptop_that_went_on_itself_takes_nothing_back() {
    let (laptop, standby) = both();
    let (laptop, standby) = (laptop.path(), standby.path());
    let back = export(standby);
    // Both did the job that waited. Neither result may cover the other one.
    work(laptop);
    let before = export(laptop);
    refused(&restore(laptop, &back), "next has changed here since");
    assert_eq!(export(laptop), before);

    // Somebody dropped it here.
    let (laptop, standby) = both();
    let (laptop, standby) = (laptop.path(), standby.path());
    let back = export(standby);
    assert!(
        queue(laptop, &["cancel", "next"])
            .output()
            .unwrap()
            .status
            .success()
    );
    let before = export(laptop);
    refused(&restore(laptop, &back), "next has changed here since");
    assert_eq!(export(laptop), before);

    // A call was made here that the checkpoint does not count.
    let (laptop, standby) = both();
    let (laptop, standby) = (laptop.path(), standby.path());
    let path = state(laptop).join("capacity.json");
    let mut capacity: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    capacity["spent"]["local"] = json!(9);
    fs::write(&path, capacity.to_string()).unwrap();
    let before = export(laptop);
    refused(
        &restore(laptop, &export(standby)),
        "already counted calls of its own",
    );
    assert_eq!(export(laptop), before);
}

#[test]
fn a_job_is_taken_back_only_if_it_is_the_same_and_has_come_further() {
    let (laptop, standby) = both();
    let (laptop, standby) = (laptop.path(), standby.path());
    let back = export(standby);
    let receipt = |id: &str| state(laptop).join(format!("queue/jobs/{id}/receipt.json"));
    let original = fs::read_to_string(receipt("next")).unwrap();
    // One more call was made for it here, or another job got its name.
    for (field, value) in [("units", 5), ("submitted_ns", 1)] {
        let mut own: Value = serde_json::from_str(&original).unwrap();
        own[field] = json!(value);
        fs::write(receipt("next"), own.to_string()).unwrap();
        refused(&restore(laptop, &back), "next has changed here since");
    }
    fs::write(receipt("next"), original).unwrap();
    // A call for it broke off here, so its run is older than the one that comes back.
    let record = state(laptop).join("runs/q-next/record.json");
    write(&record, "{}");
    assert!(restore(laptop, &back).status.success());
    let runs = back["runs"].as_array().unwrap();
    let next = runs.iter().find(|run| run["id"] == "q-next").unwrap();
    assert_eq!(
        fs::read_to_string(record).unwrap(),
        next["files"]["record.json"].as_str().unwrap()
    );
}

#[test]
fn a_call_for_something_else_keeps_its_place_when_jobs_come_back() {
    let (laptop, standby) = both();
    let (laptop, standby) = (laptop.path(), standby.path());
    let path = state(laptop).join("capacity.json");
    let mut capacity: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    capacity["pending"]["by-hand"] = json!({"groups":["local"],"role":"writer","step":1,
        "total_units":1,"until":4_102_444_800_u64});
    fs::write(&path, capacity.to_string()).unwrap();
    assert!(restore(laptop, &export(standby)).status.success());
    assert!(export(laptop)["capacity"]["pending"]["by-hand"].is_object());
}

#[test]
fn nothing_is_taken_back_while_a_shift_runs() {
    let (laptop, standby) = both();
    let (laptop, standby) = (laptop.path(), standby.path());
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

fn refused(out: &std::process::Output, says: &str) {
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(said.contains(says), "{said}");
}

fn until(there: impl Fn() -> bool) {
    let start = Instant::now();
    while !there() {
        assert!(start.elapsed() < Duration::from_secs(20), "it never came");
        thread::sleep(Duration::from_millis(20));
    }
}
