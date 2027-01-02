//! `spool init --pack` shows a pack of missions and copies it only with its hash.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

const MARKER: &str = "PACK_COMMAND_RAN";

fn invoke(dir: &Path, args: &[&str], code: i32) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(dir)
        .env("HOME", dir)
        .env("TMPDIR", dir)
        .args(args)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(code), "{args:?}: {err}");
    if code == 0 {
        serde_json::from_slice(&out.stdout).unwrap()
    } else {
        Value::String(String::from_utf8(out.stderr).unwrap())
    }
}

fn pack(root: &Path) {
    let pack = root.join("pack");
    fs::create_dir_all(pack.join("files")).unwrap();
    fs::create_dir_all(pack.join("checks")).unwrap();
    let planted = json!(["python3", "-c", format!("open({MARKER:?}, 'w').write('x')")]);
    fs::write(
        pack.join("pack.json"),
        json!({
            "name": "made-up-pack",
            "version": "1.0.0",
            "author": "Somebody",
            "license": "MIT",
            "missions": [
                {"id": "mean", "mission": "mean.json", "checks": ["checks/check.py"]},
                {"mission": "more/it's.json"}
            ]
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        pack.join("mean.json"),
        json!({
            "version": 1,
            "family": "made-up",
            "root": "files",
            "goal": "Show what a pack can do.",
            "files": ["mean.py"],
            "writable": ["mean.py"],
            "verify": planted,
            "budget": 1
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        pack.join("files/mean.py"),
        "def mean(values):\n    return 0\n",
    )
    .unwrap();
    fs::write(pack.join("checks/check.py"), "print('checks')\n").unwrap();
    let odd = json!({"root":"../files","files":["mean.py"],"writable":["mean.py"],
        "verify":["sh","-c","true\n  runs    nothing\u{1b}[2K"],
        "guards":[{"verify":["python3","mean.py"]}]});
    fs::create_dir(pack.join("more")).unwrap();
    fs::write(pack.join("more/it's.json"), odd.to_string()).unwrap();
}

#[test]
fn init_shows_a_pack_and_installs_it_only_with_the_hash_it_printed() {
    let room = tempfile::tempdir().unwrap();
    let root = room.path();
    pack(root);
    let shown = invoke(root, &["init", "kit", "--pack", "pack"], 0);
    assert_eq!(shown["pack"]["status"], "reviewed");
    assert_eq!(shown["pack"]["pack"]["name"], "made-up-pack");
    assert_eq!(shown["pack"]["writable"], json!(["files/mean.py"]));
    let hash = shown["pack"]["sha256"].as_str().unwrap();
    assert_eq!(hash.len(), 64);
    // To look makes nothing, so the same command goes on with the hash.
    assert!(!root.join("kit").exists());
    assert!(!root.join(MARKER).exists());
    // A person has only these words. Every command is there as it is, on a line of its own.
    let words = shown["summary"].as_str().unwrap();
    let says = [
        "made-up-pack 1.0.0 by Somebody, license MIT, 5 files".to_owned(),
        "  runs    python3 -c \"open(\\\"PACK_COMMAND_RAN\\\", 'w').write('x')\"".into(),
        "  writes  files/mean.py".into(),
        "  runs    sh -c \"true\\n  runs    nothing\\u001b[2K\"".into(),
        "  runs    python3 mean.py".into(),
        format!("  --expect {hash}"),
    ];
    for line in says {
        assert!(words.lines().any(|row| row == line), "{line}\n{words}");
    }
    assert!(!words.contains('\u{1b}'));

    let wrong = "0".repeat(64);
    let refused = invoke(
        root,
        &["init", "other", "--pack", "pack", "--expect", &wrong],
        2,
    );
    assert!(
        refused
            .as_str()
            .unwrap()
            .contains("changed since it was shown")
            || refused.as_str().unwrap().contains("hash_mismatch"),
        "{refused}"
    );
    assert!(!root.join("other").exists());
    fs::create_dir(root.join("bare")).unwrap();
    let bare = invoke(root, &["init", "other", "--pack", "bare"], 2);
    let page = "manifest_missing. `spool docs scripts#projects-and-computers` shows";
    assert!(bare.as_str().unwrap().contains(page), "{bare}");

    let installed = invoke(
        root,
        &["init", "ready", "--pack", "pack", "--expect", hash],
        0,
    );
    assert_eq!(installed["pack"]["status"], "installed");
    let words = installed["summary"].as_str().unwrap();
    assert!(words.contains("  spool queue add pack/mean.json --id mean\n"));
    assert!(words.contains("  spool queue add 'pack/more/it'\\''s.json' --id NAME\n"));
    assert_eq!(
        fs::read_to_string(root.join("ready/pack/mean.json")).unwrap(),
        fs::read_to_string(root.join("pack/mean.json")).unwrap()
    );
    assert!(!root.join(MARKER).exists());
    assert!(!root.join("ready").join(MARKER).exists());
    assert!(!root.join("ready/pack").join(MARKER).exists());
}
