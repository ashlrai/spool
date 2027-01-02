//! Real CLI, with a disposable local interpreter in place of SSH. No agent,
//! external account, remote host or model is contacted by these tests.
#[cfg(unix)]
#[path = "support/fenced.rs"]
mod fenced;

use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

const ALIAS: &str = "reader.invalid";
const PRIVATE: &str = "private-fixture-model";

fn invoke(root: &Path, args: &[&str], success: bool) -> Value {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_spool"));
    cmd.current_dir(root)
        .args(args)
        // A Mac keeps temporary folders behind a link, and an install refuses those.
        .env("HOME", root.canonicalize().unwrap().join("remote"))
        .env("SPOOL_SLACK_TOKEN", PRIVATE)
        .env("ANTHROPIC_API_KEY", PRIVATE);
    #[cfg(unix)]
    {
        let path = std::env::var_os("PATH").unwrap();
        cmd.env(
            "PATH",
            std::env::join_paths(
                std::iter::once(root.to_owned()).chain(std::env::split_paths(&path)),
            )
            .unwrap(),
        );
    }
    let out = cmd.output().unwrap();
    assert_eq!(
        out.status.success(),
        success,
        "{args:?} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    if !success {
        return Value::Null;
    }
    let data: Value = serde_json::from_slice(&out.stdout).unwrap();
    if args.contains(&"peer") {
        assert!(!data.to_string().contains(PRIVATE));
    }
    data
}

fn fixture() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir(root.join("remote")).unwrap();
    invoke(
        root,
        &[
            "init",
            "kit",
            "--model",
            "org/writer:7b",
            "--peer",
            &format!("{ALIAS}={PRIVATE}"),
            "--peer",
            "second.invalid=org/reader:7b",
        ],
        true,
    );
    tmp
}

fn peer(root: &Path, extra: &[&str]) -> Value {
    let mut args = vec!["--pool", "kit/pool.json", "peer", "--host", ALIAS];
    args.extend_from_slice(extra);
    invoke(root, &args, true)
}

#[test]
fn planning_is_offline_and_never_selects_local_disabled_or_custom_commands() {
    let tmp = fixture();
    let root = tmp.path();
    let planned = peer(root, &[]);
    assert_eq!(planned["status"], "planned");
    assert_eq!(planned["workers"], json!(["peer-1"]));
    assert!(planned["review_sha256"].is_null());
    for h in ["local", "LOCAL", "unknown.invalid", "--host"] {
        invoke(
            root,
            &["--pool", "kit/pool.json", "peer", "--host", h],
            false,
        );
    }
    for opts in [
        &["--install"][..],
        &["--expect", "no"],
        &["--expect-pool", "bad"],
    ] {
        invoke(
            root,
            &[
                &["--pool", "kit/pool.json", "peer", "--host", ALIAS][..],
                opts,
            ]
            .concat(),
            false,
        );
    }
    let path = root.join("kit/pool.json");
    let mut data: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    data["resources"]["peer-1"]["command"][2] = json!("spool-home/custom/worker.py");
    fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
    assert_eq!(peer(root, &[])["status"], "custom");
    data["resources"]["peer-1"]["disabled"] = json!(true);
    fs::write(path, serde_json::to_vec(&data).unwrap()).unwrap();
    invoke(
        root,
        &["--pool", "kit/pool.json", "peer", "--host", ALIAS],
        false,
    );
    assert!(!root.join("remote/spool-home").exists());
}

#[cfg(unix)]
fn fake_ssh(root: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let ssh = root.join("ssh");
    fs::write(&ssh,r#"#!/usr/bin/env python3
from pathlib import Path
import os,subprocess,sys
data=sys.stdin.buffer.read()
assert b'private-fixture-model' not in data
assert 'private-fixture-model' not in str(os.environ)
assert '-oBatchMode=yes' in sys.argv and '-oForwardAgent=no' in sys.argv
assert '-oStrictHostKeyChecking=yes' in sys.argv
assert sys.argv[-3:-1]==['--','reader.invalid']
assert 'python3 -I -S -' in sys.argv[-1]
home=Path.home()
write=not data.rstrip().endswith(b'None, None)')
with (home/'events').open('a') as f:
    f.write('write\n' if write else 'inspect\n')
result=subprocess.run([sys.executable,'-I','-S','-'],cwd=home,input=data,capture_output=True,timeout=10)
if not (write and (home/'interrupt').exists()):
    sys.stdout.buffer.write(result.stdout)
sys.exit(result.returncode)
"#).unwrap();
    fs::set_permissions(ssh, fs::Permissions::from_mode(0o700)).unwrap();
}

#[cfg(unix)]
#[test]
fn only_the_reviewed_public_worker_is_sent_and_a_lost_receipt_cannot_repeat_a_write() {
    if fenced::fenced() {
        return fenced::skipped("an install asks ps who works there");
    }
    for interrupt in [false, true] {
        let tmp = fixture();
        let root = tmp.path();
        fake_ssh(root);
        let home = root.join("remote");
        let events = || fs::read_to_string(home.join("events")).unwrap();
        let check = peer(root, &["--check"]);
        assert_eq!(check["status"], "missing");
        assert!(!home.join("spool-home").exists());
        let digest = check["review_sha256"].as_str().unwrap();
        let install = |hash: &str| peer(root, &["--install", "--expect", hash]);
        assert_eq!(install(&"b".repeat(64))["status"], "changed");
        assert!(!events().contains("write"));
        if interrupt {
            fs::write(home.join("interrupt"), "").unwrap();
        }
        let installed = install(digest);
        assert_eq!(
            installed["status"],
            if interrupt {
                "unconfirmed"
            } else {
                "installed"
            }
        );
        assert!(installed["review_sha256"].is_null());
        assert_eq!(install(digest)["status"], "changed");
        assert_eq!(events().lines().filter(|s| s == &"write").count(), 1);
        let after = peer(root, &["--check"]);
        assert_eq!(after["status"], "current");
        assert_eq!(after["installed_sha256"], check["worker_sha256"]);
        assert!(after["review_sha256"].is_null());
        assert_eq!(
            fs::read(home.join("spool-home/worker.py")).unwrap(),
            include_bytes!("../adapters/worker.py")
        );
        // The worker needs it for agents that have no sandbox of their own.
        assert_eq!(
            fs::read(home.join("spool-home/fence.py")).unwrap(),
            include_bytes!("../adapters/fence.py")
        );
        assert_eq!(fs::read_dir(home.join("spool-home")).unwrap().count(), 2);
    }
}

#[cfg(unix)]
#[test]
fn a_check_with_an_install_review_is_refused_before_connecting() {
    let tmp = fixture();
    let root = tmp.path();
    fake_ssh(root);
    let check = peer(root, &["--check"]);
    assert_eq!(check["status"], "missing");
    let digest = check["review_sha256"].as_str().unwrap();
    // Clap waives a missing --install here because it conflicts with --check.
    invoke(
        root,
        &[
            "--pool",
            "kit/pool.json",
            "peer",
            "--host",
            ALIAS,
            "--check",
            "--expect",
            digest,
        ],
        false,
    );
    assert_eq!(
        fs::read_to_string(root.join("remote/events")).unwrap(),
        "inspect\n"
    );
    assert_eq!(peer(root, &["--check"]), check);
}

#[cfg(unix)]
#[test]
fn an_outdated_review_is_refused_without_connecting() {
    if fenced::fenced() {
        return fenced::skipped("an install asks ps who works there");
    }
    let tmp = fixture();
    let root = tmp.path();
    fake_ssh(root);
    let events = || fs::read_to_string(root.join("remote/events")).unwrap();
    let check = peer(root, &["--check"]);
    assert_eq!(check["status"], "missing");
    let digest = check["review_sha256"].as_str().unwrap();
    // Any pool edit after the review makes that review impossible to match.
    let path = root.join("kit/pool.json");
    let old = fs::read_to_string(&path).unwrap();
    let new = old.replace("org/reader:7b", "org/reader:8b");
    assert_ne!(old, new);
    fs::write(&path, new).unwrap();
    for _ in 0..3 {
        let refused = peer(root, &["--install", "--expect", digest]);
        assert_eq!(refused["status"], "changed");
        assert!(refused["review_sha256"].is_null());
        assert!(refused["installed_sha256"].is_null());
    }
    assert_eq!(events(), "inspect\n");
    // A fresh review still installs.
    let check = peer(root, &["--check"]);
    let digest = check["review_sha256"].as_str().unwrap();
    let installed = peer(root, &["--install", "--expect", digest]);
    assert_eq!(installed["status"], "installed");
    assert_eq!(events(), "inspect\ninspect\ninspect\nwrite\ninspect\n");
}

#[cfg(unix)]
#[test]
fn an_install_refused_for_an_unsafe_path_says_so() {
    let tmp = fixture();
    let root = tmp.path();
    fake_ssh(root);
    let check = peer(root, &["--check"]);
    assert_eq!(check["status"], "missing");
    let digest = check["review_sha256"].as_str().unwrap();
    // The path becomes unsafe after the review. Keep the executable mode.
    fs::write(
        root.join("ssh"),
        r#"#!/bin/sh
/bin/cat >/dev/null
echo call >>"$HOME/calls"
echo '{"version":1,"status":"unsafe","installed_sha256":null,"backup_sha256":null}'
"#,
    )
    .unwrap();
    assert_eq!(peer(root, &["--check"])["status"], "unsafe");
    let refused = peer(root, &["--install", "--expect", digest]);
    assert_eq!(refused["status"], "unsafe");
    assert!(refused["review_sha256"].is_null());
    // One inspection each, and no write.
    assert_eq!(
        fs::read_to_string(root.join("remote/calls")).unwrap(),
        "call\ncall\n"
    );
}

#[cfg(unix)]
#[test]
fn a_different_script_cannot_be_automatically_replaced() {
    let tmp = fixture();
    let root = tmp.path();
    fake_ssh(root);
    let check = peer(root, &["--check"]);
    let digest = check["review_sha256"].as_str().unwrap();
    let dir = root.join("remote/spool-home");
    fs::create_dir(&dir).unwrap();
    let worker = dir.join("worker.py");
    fs::write(&worker, PRIVATE).unwrap();
    let changed = peer(root, &["--install", "--expect", digest]);
    assert_eq!(changed["status"], "changed");
    let custom = peer(root, &["--check"]);
    assert_eq!(custom["status"], "unmanaged");
    assert!(custom["review_sha256"].is_null());
    assert_eq!(fs::read_to_string(worker).unwrap(), PRIVATE);
    assert!(
        !fs::read_to_string(root.join("remote/events"))
            .unwrap()
            .contains("write")
    );
}

#[cfg(unix)]
#[test]
fn a_refused_install_receipt_with_extra_digests_is_unconfirmed() {
    let tmp = fixture();
    let root = tmp.path();
    fake_ssh(root);
    let check = peer(root, &["--check"]);
    assert_eq!(check["status"], "missing");
    let digest = check["review_sha256"].as_str().unwrap();
    let sha = check["worker_sha256"].as_str().unwrap();
    fs::write(
        root.join("ssh"),
        format!(
            "#!/bin/sh\n\
             data=$(/bin/cat)\n\
             case \"$data\" in\n\
               *\"None, None)\") echo '{{\"version\":1,\"status\":\"missing\",\"installed_sha256\":null,\"backup_sha256\":null}}' ;;\n\
               *) echo '{{\"version\":1,\"status\":\"changed\",\"installed_sha256\":\"{sha}\",\"backup_sha256\":null}}' ;;\n\
             esac\n"
        ),
    )
    .unwrap();
    let outcome = peer(root, &["--install", "--expect", digest]);
    assert_eq!(outcome["status"], "unconfirmed");
    assert!(outcome["installed_sha256"].is_null());
    assert!(outcome["backup_sha256"].is_null());
    assert!(outcome["review_sha256"].is_null());
}

#[cfg(unix)]
#[test]
fn a_pool_broken_during_the_inspection_is_reported_as_changed() {
    let tmp = fixture();
    let root = tmp.path();
    fake_ssh(root);
    let check = peer(root, &["--check"]);
    assert_eq!(check["status"], "missing");
    let digest = check["review_sha256"].as_str().unwrap();
    // The pool is caught half-saved after the review was matched.
    fs::write(
        root.join("ssh"),
        r#"#!/bin/sh
/bin/cat >/dev/null
echo call >>"$HOME/calls"
printf '{' >"$HOME/../kit/pool.json"
echo '{"version":1,"status":"missing","installed_sha256":null,"backup_sha256":null}'
"#,
    )
    .unwrap();
    let refused = peer(root, &["--install", "--expect", digest]);
    assert_eq!(refused["status"], "changed");
    assert!(refused["review_sha256"].is_null());
    assert!(refused["installed_sha256"].is_null());
    // One inspection, and no write.
    assert_eq!(
        fs::read_to_string(root.join("remote/calls")).unwrap(),
        "call\n"
    );
}

/// What it says helps is run there as it stands, and does.
#[cfg(unix)]
#[test]
fn an_unsafe_folder_comes_with_the_command_that_helps() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = fixture();
    let root = tmp.path();
    fake_ssh(root);
    let folder = root.join("remote/spool-home");
    fs::create_dir(&folder).unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o775)).unwrap();
    let check = peer(root, &["--check"]);
    assert_eq!(
        (&check["status"], &check["why"]),
        (&json!("unsafe"), &json!("others_can_write"))
    );
    assert!(check["review_sha256"].is_null());
    let help = check["help"].as_str().unwrap();
    let (_, command) = help.split_once("Run there: ").unwrap();
    let ran = Command::new("/bin/sh")
        .args(["-c", command])
        .env("HOME", root.join("remote"))
        .status();
    assert!(ran.unwrap().success(), "{help}");
    let check = peer(root, &["--check"]);
    assert_eq!(check["status"], "missing");
    assert!(check.get("why").is_none() && check.get("help").is_none());
}

#[cfg(unix)]
#[test]
fn a_full_disk_there_is_called_so() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = fixture();
    let root = tmp.path();
    let said = r#"{"version":1,"status":"unsafe","installed_sha256":null,"backup_sha256":null,"why":"full","at":"~/spool-home"}"#;
    let ssh = root.join("ssh");
    fs::write(
        &ssh,
        format!("#!/bin/sh\n/bin/cat > /dev/null\necho '{said}'\n"),
    )
    .unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o700)).unwrap();
    let check = peer(root, &["--check"]);
    assert_eq!(check["why"], "full");
    let help = check["help"].as_str().unwrap();
    assert!(
        help.contains("is full") && help.ends_with("run there: df -h ~"),
        "{help}"
    );
}

#[cfg(unix)]
#[test]
fn a_path_that_turns_unsafe_after_an_install_says_so() {
    let tmp = fixture();
    let root = tmp.path();
    fake_ssh(root);
    let check = peer(root, &["--check"]);
    assert_eq!(check["status"], "missing");
    let digest = check["review_sha256"].as_str().unwrap();
    let sha = check["worker_sha256"].as_str().unwrap();
    // The write is confirmed, then the path is unsafe when inspected again.
    fs::write(
        root.join("ssh"),
        format!(
            r#"#!/bin/sh
data=$(/bin/cat)
status=missing
sha=null
case "$data" in
*"None, None)")
    echo inspect >>"$HOME/calls"
    if [ -e "$HOME/wrote" ]; then status=unsafe; fi ;;
*)
    echo write >>"$HOME/calls"
    : >"$HOME/wrote"
    status=installed
    sha='"{sha}"' ;;
esac
echo '{{"version":1,"status":"'"$status"'","installed_sha256":'"$sha"',"backup_sha256":null}}'
"#
        ),
    )
    .unwrap();
    let outcome = peer(root, &["--install", "--expect", digest]);
    assert_eq!(outcome["status"], "unsafe");
    assert!(outcome["review_sha256"].is_null());
    assert!(outcome["installed_sha256"].is_null());
    assert!(outcome["backup_sha256"].is_null());
    assert_eq!(
        fs::read_to_string(root.join("remote/calls")).unwrap(),
        "inspect\nwrite\ninspect\n"
    );
}

#[test]
fn a_changed_pool_without_the_reviewed_host_is_reported_as_changed() {
    let tmp = fixture();
    let root = tmp.path();
    let planned = peer(root, &[]);
    let digest = planned["pool_sha256"].as_str().unwrap();
    // The host is renamed in the pool after its digest was recorded.
    let path = root.join("kit/pool.json");
    let old = fs::read_to_string(&path).unwrap();
    let new = old.replace(ALIAS, "moved.invalid");
    assert_ne!(old, new);
    fs::write(&path, new).unwrap();
    let args = ["--pool", "kit/pool.json", "peer", "--host", ALIAS];
    let changed = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args(args)
        .args(["--expect-pool", digest])
        .output()
        .unwrap();
    assert!(!changed.status.success());
    assert!(String::from_utf8_lossy(&changed.stderr).contains("pool changed"));
    // Without a recorded digest the unknown host is still refused.
    invoke(root, &args, false);
}

#[test]
fn malformed_expect_pool_is_reported_as_invalid_digest() {
    let tmp = fixture();
    let root = tmp.path();
    let bad = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args([
            "--pool",
            "kit/pool.json",
            "peer",
            "--host",
            ALIAS,
            "--expect-pool",
            "bad",
        ])
        .output()
        .unwrap();
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("invalid pool digest"));
    let wrong = "a".repeat(64);
    let changed = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args([
            "--pool",
            "kit/pool.json",
            "peer",
            "--host",
            ALIAS,
            "--expect-pool",
            &wrong,
        ])
        .output()
        .unwrap();
    assert!(!changed.status.success());
    assert!(String::from_utf8_lossy(&changed.stderr).contains("pool changed"));
}

#[test]
fn malformed_expect_tells_the_caller_how_to_get_a_review_digest() {
    let tmp = fixture();
    let root = tmp.path();
    let bad = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args([
            "--pool",
            "kit/pool.json",
            "peer",
            "--host",
            ALIAS,
            "--install",
            "--expect",
            "bad",
        ])
        .output()
        .unwrap();
    assert!(!bad.status.success());
    let stderr = String::from_utf8_lossy(&bad.stderr);
    assert!(stderr.contains("invalid peer review"));
    assert!(stderr.contains("review_sha256 from --check"));
}

#[cfg(unix)]
#[test]
fn an_install_after_switching_to_a_custom_worker_is_reported_as_changed() {
    let tmp = fixture();
    let root = tmp.path();
    fake_ssh(root);
    let check = peer(root, &["--check"]);
    assert_eq!(check["status"], "missing");
    let digest = check["review_sha256"].as_str().unwrap();
    let path = root.join("kit/pool.json");
    let mut data: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    data["resources"]["peer-1"]["command"][2] = json!("spool-home/custom/worker.py");
    fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
    let refused = peer(root, &["--install", "--expect", digest]);
    assert_eq!(refused["status"], "changed");
    assert!(refused["review_sha256"].is_null());
    assert!(refused["installed_sha256"].is_null());
    assert_eq!(
        fs::read_to_string(root.join("remote/events")).unwrap(),
        "inspect\n"
    );
}

#[cfg(unix)]
#[test]
fn a_fence_only_update_is_accepted_and_upgraded() {
    let tmp = fixture();
    let root = tmp.path();
    fake_ssh(root);
    let planned = peer(root, &[]);
    let sha = planned["worker_sha256"].as_str().unwrap();
    fs::write(
        root.join("ssh"),
        format!(
            r#"#!/bin/sh
data=$(/bin/cat)
case "$data" in
*"None, None)")
    echo inspect >>"$HOME/calls"
    if [ -e "$HOME/wrote" ]; then
        echo '{{"version":1,"status":"current","installed_sha256":"{sha}","backup_sha256":null}}'
    else
        echo '{{"version":1,"status":"fence","installed_sha256":"{sha}","backup_sha256":null}}'
    fi ;;
*)
    echo write >>"$HOME/calls"
    : >"$HOME/wrote"
    echo '{{"version":1,"status":"upgraded","installed_sha256":"{sha}","backup_sha256":"{sha}"}}' ;;
esac
"#
        ),
    )
    .unwrap();
    let check = peer(root, &["--check"]);
    assert_eq!(check["status"], "update");
    assert_eq!(check["installed_sha256"], sha);
    let digest = check["review_sha256"].as_str().unwrap();
    let upgraded = peer(root, &["--install", "--expect", digest]);
    assert_eq!(upgraded["status"], "upgraded");
    assert_eq!(upgraded["installed_sha256"], sha);
    assert_eq!(upgraded["backup_sha256"], sha);
    assert!(upgraded["review_sha256"].is_null());
    assert_eq!(
        fs::read_to_string(root.join("remote/calls")).unwrap(),
        "inspect\ninspect\nwrite\ninspect\n"
    );
}

#[cfg(unix)]
#[test]
fn a_closed_connection_says_why_the_peer_is_unavailable() {
    let tmp = fixture();
    let root = tmp.path();
    fake_ssh(root);
    // Keep the executable mode, and close without a receipt.
    fs::write(
        root.join("ssh"),
        "#!/bin/sh\n/bin/cat >/dev/null\nexit 255\n",
    )
    .unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args([
            "--pool",
            "kit/pool.json",
            "peer",
            "--host",
            ALIAS,
            "--check",
        ])
        // A Mac keeps temporary folders behind a link, and an install refuses those.
        .env("HOME", root.canonicalize().unwrap().join("remote"))
        .env(
            "PATH",
            std::env::join_paths(
                std::iter::once(root.to_owned()).chain(std::env::split_paths(&path)),
            )
            .unwrap(),
        )
        .output()
        .unwrap();
    assert!(out.status.success());
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["status"], "unavailable");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("no usable answer from reader.invalid: "),
        "{stderr}"
    );
}
