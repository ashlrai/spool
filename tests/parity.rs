//! Pair each published constraint with accepted and rejected inputs to the CLI.
//! Only the discovery preview runs a verifier. No worker or collector is started.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn cli(root: &Path, args: &[&str], error: Option<&str>) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    let code = if error.is_some() { 2 } else { 0 };
    assert_eq!(out.status.code(), Some(code), "{args:?} {out:?}");
    if let Some(message) = error {
        let reply: Value = serde_json::from_slice(&out.stderr).unwrap();
        assert!(
            reply["error"].as_str().unwrap().contains(message),
            "{reply}"
        );
        reply
    } else {
        serde_json::from_slice(&out.stdout).unwrap()
    }
}

fn schema(root: &Path, kind: &str, path: &str, expected: Value) {
    let document = cli(root, &["schema", kind], None);
    assert_eq!(document.pointer(path), Some(&expected), "{kind} {path}");
}

fn pool() -> Value {
    let worker = json!({"group":"g","command":["unused"],"units":1,"context_bytes":8192});
    let window = json!({"kind":"observed","limit":10,"max_age_seconds":60});
    json!({
        "version":1, "default":"team",
        "windows":{"short":window,"week":window},
        "collectors":{"meter":{"command":["unused"],"windows":["short","week"]}},
        "groups":{"g":{"slots":3,"limit":10,"billing":"local"}},
        "resources":{"a":worker,"b":worker,"w":worker},
        "actions":{"team":{"readers":["a","b"],"writer":"w"}}
    })
}

fn mission(file: &str) -> Value {
    json!({
        "version":1,"root":".","family":"example","goal":"repair","budget":3,
        "timeout_ms":5000,"files":[file],"writable":[file],"verify":["true"],
        "verify_hints":{"hint":"Check the output."}
    })
}

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("pool.json"), pool().to_string()).unwrap();
    for file in ["a", "b"] {
        fs::write(dir.path().join(file), file).unwrap();
        fs::write(
            dir.path().join(format!("{file}.json")),
            mission(file).to_string(),
        )
        .unwrap();
    }
    dir
}

#[test]
fn verify_hints_allow_at_most_32_members() {
    let dir = project();
    let root = dir.path();
    let args = ["queue", "inspect", "a.json"];
    let mut job = mission("a");
    for i in 1..32 {
        job["verify_hints"][format!("hint_{i}")] = json!("Check the output.");
    }
    assert_eq!(job["verify_hints"].as_object().unwrap().len(), 32);
    fs::write(root.join("a.json"), job.to_string()).unwrap();
    cli(root, &args, None);
    job["verify_hints"]["extra"] = json!("One too many.");
    fs::write(root.join("a.json"), job.to_string()).unwrap();
    cli(root, &args, Some("too many verifier hints"));
    schema(
        root,
        "mission",
        "/properties/verify_hints/maxProperties",
        json!(32),
    );
}

#[test]
fn action_readers_are_distinct() {
    let dir = project();
    let root = dir.path();
    cli(root, &["pool"], None);
    let mut config = pool();
    config["actions"]["team"]["readers"] = json!(["a", "a"]);
    fs::write(root.join("pool.json"), config.to_string()).unwrap();
    cli(root, &["pool"], Some("invalid readers"));
    schema(
        root,
        "pool",
        "/$defs/Action/properties/readers/uniqueItems",
        json!(true),
    );
}

#[test]
fn apps_are_at_most_32_app_paths_for_a_worker_on_this_computer() {
    let dir = project();
    let root = dir.path();
    let check = |apps: Value, host: Option<&str>, error: Option<&str>| {
        let mut config = pool();
        config["resources"]["w"]["apps"] = apps;
        config["resources"]["w"]["host"] = json!(host);
        fs::write(root.join("pool.json"), config.to_string()).unwrap();
        cli(root, &["pool"], error);
    };
    let refused = Some("invalid apps for w");
    let many = |n| {
        (0..n)
            .map(|i| json!(format!("build/{i}.app")))
            .collect::<Value>()
    };
    check(many(32), None, None);
    check(many(33), None, refused);
    check(json!(["build/Demo"]), None, refused);
    check(json!(["build/Demo.app"]), Some("other-machine"), refused);
    for (path, value) in [
        ("maxItems", json!(32)),
        ("items/pattern", json!(r"[^/]\.app$")),
    ] {
        let path = format!("/$defs/Resource/properties/apps/{path}");
        schema(root, "pool", &path, value);
    }
}

#[test]
fn collector_windows_are_distinct() {
    let dir = project();
    let root = dir.path();
    cli(root, &["pool"], None);
    let mut config = pool();
    config["collectors"]["meter"]["windows"] = json!(["short", "short"]);
    fs::write(root.join("pool.json"), config.to_string()).unwrap();
    cli(root, &["pool"], Some("requires unique observed windows"));
    schema(
        root,
        "pool",
        "/$defs/Collector/properties/windows/uniqueItems",
        json!(true),
    );
}

#[test]
fn mission_files_are_distinct_even_across_case_variants() {
    let dir = project();
    let root = dir.path();
    let mut job = mission("a");
    // JSON Schema catches exact duplicates. Snapshot validation also folds case.
    for second in ["b", "a", "A"] {
        job["files"] = json!(["a", second]);
        fs::write(root.join("a.json"), job.to_string()).unwrap();
        let error = (second != "b").then_some("invalid or duplicate input path");
        cli(root, &["queue", "inspect", "a.json"], error);
    }
    schema(
        root,
        "mission",
        "/properties/files/uniqueItems",
        json!(true),
    );
}

#[test]
fn discovery_missions_are_distinct_even_across_path_aliases() {
    let dir = project();
    let root = dir.path();
    let args = [
        "queue",
        "discover",
        "profile.json",
        "--id",
        "checks",
        "--plan",
    ];
    for second in ["b.json", "a.json", "./a.json"] {
        let profile = json!({"version":1,"missions":["a.json",second],
                             "budget":6,"max_jobs":2,"backlog":2});
        fs::write(root.join("profile.json"), profile.to_string()).unwrap();
        let error = (second != "b.json").then_some("duplicate discovery mission");
        let result = cli(root, &args, error);
        if error.is_none() {
            assert_eq!(result["counts"]["clean"], 2);
        }
    }
    schema(
        root,
        "discovery",
        "/properties/missions/uniqueItems",
        json!(true),
    );
}
