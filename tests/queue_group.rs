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

fn pool(root: &Path) {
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
}

#[test]
fn queue_add_plans_a_change_over_several_repositories_and_merges_nothing() {
    let room = tempfile::tempdir().unwrap();
    let root = room.path();
    pool(root);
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

#[test]
fn results_count_only_for_missions_that_are_there_and_for_the_recorded_commit() {
    let room = tempfile::tempdir().unwrap();
    let root = &room.path().canonicalize().unwrap();
    pool(root);
    let base = repository(root, "lib");
    let short = &base[..8];
    let mission = json!({
        "goal": "add one",
        "files": ["code.py"],
        "writable": ["code.py"],
        "verify": ["python3", "code.py"],
        "verify_files": [root.join("lib/code.py")]
    });
    let change = |field: &str, mission: &Value| {
        let mut repo = json!({"name":"lib","path":"lib","base":short,"after":[]});
        repo[field] = json!([mission]);
        let change = json!({"version":1,"repositories":[repo]});
        fs::write(root.join("change.json"), change.to_string()).unwrap();
    };
    let results = |text: &str| fs::write(root.join("results.json"), text).unwrap();
    let judged = ["add", "--group", "change.json", "--results", "results.json"];
    let refused = |says: &str| {
        let said = invoke(root, &judged, 2);
        let said = said["error"].as_str().unwrap();
        assert!(said.contains(says), "{said}");
    };

    change("missions", &mission);
    refused("the results cannot be read");
    results("{\"lib/1\": ");
    refused("the results cannot be read");
    results("{}");
    refused("lib/1 has no result");
    results(&json!({"lib/1": {"state": "verified", "base": short}}).to_string());
    assert_eq!(invoke(root, &judged, 0)["state"], "verified");
    results(&json!({"lib/1": {"state": "verified", "base": "0".repeat(8)}}).to_string());
    refused("lib/1 was verified on another base");

    // A misspelled word leaves nothing to verify, which is not the same as verified.
    change("mission", &mission);
    results("{}");
    refused("lib has the unknown field mission");

    // Every field that a mission can have is known here too.
    let mut full = mission.clone();
    let schema = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["schema", "mission"])
        .output()
        .unwrap();
    let schema: Value = serde_json::from_slice(&schema.stdout).unwrap();
    for field in schema["properties"].as_object().unwrap().keys() {
        let full = full.as_object_mut().unwrap();
        full.entry(field).or_insert(Value::Null);
    }
    assert!(full.as_object().unwrap().contains_key("verify_hints"));
    change("missions", &full);
    let planned = invoke(root, &["add", "--group", "change.json"], 0);
    assert_eq!(planned["state"], "planned");
}
