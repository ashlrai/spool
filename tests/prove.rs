#![cfg(unix)]

use serde_json::{Value, json};
use std::{fs, process::Command};

#[test]
fn a_nonzero_test_gets_one_more_try_in_the_same_folder() {
    for (check, runs, result) in [
        ("exit 0", "x", "proven"),
        ("test \"$(cat attempts)\" = xx", "xx", "proven"),
        ("exit 1", "xx", "tests-fail"),
        ("exec sleep 60", "x", "tests-hang"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let [original, changed] = ["original", "changed"].map(|name| dir.path().join(name));
        for folder in [&original, &changed] {
            fs::create_dir(folder).unwrap();
        }
        fs::write(original.join("code"), "let old = 1;\nlet also = 2;\n").unwrap();
        fs::write(changed.join("code"), "let new = 1;\n").unwrap();
        let command = format!("printf x >> attempts; {check}");
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(&changed)
            .env("XDG_CACHE_HOME", dir.path().join("cache"))
            .arg("prove")
            .arg("--original")
            .arg(original)
            .args(["--shorter", "--seconds", "1", "--", "sh", "-c", &command])
            .output()
            .unwrap();
        let said: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(out.status.success(), result == "proven", "{check}: {said}");
        let expected = if result == "proven" {
            json!({"version":1,"status":"proven"})
        } else {
            json!({"version":1,"failed":[result]})
        };
        assert_eq!(said, expected, "{check}");
        assert_eq!(
            fs::read_to_string(changed.join("attempts")).unwrap(),
            runs,
            "{check}"
        );
    }
}
