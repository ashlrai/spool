//! Offline checkpoint export. Synthetic state only: no pool work, no network.
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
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
