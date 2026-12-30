//! `spool queue add --group` plans a change that spans several repositories
//! and says whether the recorded results can land. Nothing is merged.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn git(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args([
            "-c",
            "user.name=a",
            "-c",
            "user.email=a@b",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn invoke(dir: &Path, args: &[&str], code: i32) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(dir)
        .env("HOME", dir)
        .env("TMPDIR", dir)
        .args(["--pool", "pool.json", "queue"])
        .args(args)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(code), "{args:?}: {err}");
    serde_json::from_slice(if code == 0 { &out.stdout } else { &out.stderr }).unwrap()
}

fn repository(root: &Path, name: &str) -> String {
    let folder = root.join(name);
    fs::create_dir(&folder).unwrap();
    git(&folder, &["init", "-q"]);
    fs::write(folder.join("code.py"), "x = 1\n").unwrap();
    git(&folder, &["add", "-A"]);
    git(&folder, &["commit", "-qm", "one"]);
    git(&folder, &["rev-parse", "HEAD"])
}

#[test]
fn queue_add_plans_a_change_over_several_repositories_and_merges_nothing() {
    let room = tempfile::tempdir().unwrap();
    let root = room.path();
    fs::write(
        root.join("pool.json"),
        json!({"version":1,"default":"solo",
            "resources":{"solo":{"group":"here","units":1,"context_bytes":8192,
                "command":["python3","-c","raise SystemExit(0)"]}},
            "groups":{"here":{"billing":"local","slots":1,"limit":30}},
            "actions":{"solo":{"writer":"solo"}}})
        .to_string(),
    )
    .unwrap();
    let lib = repository(root, "lib");
    let app = repository(root, "app");
    let mission = json!({
        "goal": "add one",
        "files": ["code.py"],
        "writable": ["code.py"],
        "verify": ["python3", "-c", "import code; assert code.x == 1"]
    });
    fs::write(
        root.join("change.json"),
        json!({"version":1,"repositories":[
            {"name":"app","path":"app","base":app,"after":["lib"],"missions":[mission.clone()]},
            {"name":"lib","path":"lib","base":lib,"after":[],"missions":[mission]}
        ]})
        .to_string(),
    )
    .unwrap();

    let planned = invoke(root, &["add", "--group", "change.json"], 0);
    assert_eq!(planned["state"], "planned");
    assert_eq!(planned["land"], json!(["lib", "app"]));
    assert_eq!(planned["problems"], json!([]));
    assert!(!root.join(".spool/jobs").exists());
    assert_eq!(git(&root.join("lib"), &["status", "--porcelain"]), "");
    assert_eq!(git(&root.join("app"), &["status", "--porcelain"]), "");

    fs::write(
        root.join("results.json"),
        json!({
            "lib/1": {"state": "verified", "base": lib},
            "app/1": {"state": "verified", "base": app}
        })
        .to_string(),
    )
    .unwrap();
    let verified = invoke(
        root,
        &["add", "--group", "change.json", "--results", "results.json"],
        0,
    );
    assert_eq!(verified["state"], "verified");
    assert_eq!(verified["land"], json!(["lib", "app"]));

    fs::write(
        root.join("change.json"),
        json!({"version":1,"repositories":[
            {"name":"lib","path":"lib","base":"0".repeat(40),"after":[],"missions":[{
                "goal": "add one",
                "files": ["code.py"],
                "writable": ["code.py"],
                "verify": ["python3", "-c", "import code; assert code.x == 1"]
            }]}
        ]})
        .to_string(),
    )
    .unwrap();
    let refused = invoke(root, &["add", "--group", "change.json"], 2);
    let text = refused["error"].as_str().unwrap_or("");
    assert!(text.contains("has no commit"), "{refused}");
    assert_eq!(git(&root.join("lib"), &["rev-parse", "HEAD"]), lib);
}
