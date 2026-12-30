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

#[test]
fn an_unsteady_test_proves_nothing_by_failing_once_without_the_change() {
    for (test, runs, result) in [
        ("grep -q new code || test $(cat ../log) = xx", "xx", false),
        ("grep -q new code", "xx", true),
        ("exit 0", "x", false),
    ] {
        // From its files alone, inside a project, and there with both runs side by side.
        for way in 0..3 {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            git_repo(&root.join("app"));
            for (side, code) in [("original", "old\n"), ("changed", "new\n")] {
                fs::create_dir(root.join(side)).unwrap();
                fs::write(root.join(side).join("code"), code).unwrap();
            }
            let log = root.join("log").to_str().unwrap().to_owned();
            let test = test.replace("../log", &log);
            let test = format!("grep -q new code || printf x >> {log}; {test}");
            fs::write(root.join("changed/check"), test).unwrap();
            let mut args = vec!["--original", "../original", "--test-file", "check"];
            if way > 0 {
                args.extend([
                    "--project",
                    "../app",
                    "--at",
                    "main",
                    "--memory",
                    "../memory",
                ]);
            }
            if way > 1 {
                args.extend(["--parallel", "--seconds", "60"]);
            }
            args.extend(["--", "sh", "check"]);
            let out = spool()
                .current_dir(root.join("changed"))
                .env("XDG_CACHE_HOME", root.join("cache"))
                .env("SPOOL_CORES", "2")
                .arg("prove")
                .args(&args)
                .output()
                .unwrap();
            let expected = if result {
                json!({"version":1,"status":"proven"})
            } else {
                json!({"version":1,"failed":["test-proves-nothing"]})
            };
            assert_eq!(said(&out), expected, "{args:?}: {out:?}");
            assert_eq!(fs::read_to_string(&log).unwrap(), runs, "{args:?}");
        }
    }
}

#[test]
fn what_looks_like_a_comment_elsewhere_is_code_in_c() {
    let dir = tempfile::tempdir().unwrap();
    let [original, changed] = ["original", "changed"].map(|name| dir.path().join(name));
    let one = "int one(void) { return 1; }\n";
    let few = "void f(int *p) {\n  p[0] = 1;\n  g(p);\n  h(p);\n}\n";
    for (before, after, shorter) in [
        // What nobody uses any more is gone.
        (format!("#include <a.h>\n#define OLD 1\n{one}"), one, true),
        (format!("// It is one.\n{one}"), one, false),
        (
            few.to_owned(),
            "void f(int *p) {\n  *p = 0;\n  *p += 1;\n  *p += 1;\n  *p -= 1;\n  g(p); h(p);\n}\n",
            false,
        ),
    ] {
        for (folder, text) in [(&original, &before[..]), (&changed, after)] {
            fs::create_dir_all(folder).unwrap();
            fs::write(folder.join("a.c"), text).unwrap();
        }
        let original = original.to_str().unwrap();
        let out = prove(
            &changed,
            &["--original", original, "--shorter", "--", "true"],
        );
        let result = said(&out);
        assert_eq!(out.status.success(), shorter, "{before}{after}{result}");
        if !shorter {
            assert_eq!(result["failed"], json!(["not-shorter"]), "{result}");
        }
    }
}

fn spool() -> Command {
    Command::new(env!("CARGO_BIN_EXE_spool"))
}

fn prove(dir: &std::path::Path, args: &[&str]) -> std::process::Output {
    spool()
        .current_dir(dir)
        .env("XDG_CACHE_HOME", dir.join("cache"))
        .arg("prove")
        .args(args)
        .output()
        .unwrap()
}

fn said(out: &std::process::Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap()
}

fn git_repo(dir: &std::path::Path) {
    fs::create_dir(dir).unwrap();
    fs::write(dir.join("code"), "old\n").unwrap();
    let git = "git init -qb main && git add -A && git -c user.name=test \
        -c user.email=test@localhost -c commit.gpgsign=false commit -qm Start";
    assert!(
        Command::new("sh")
            .args(["-c", git])
            .current_dir(dir)
            .status()
            .unwrap()
            .success()
    );
}

fn held(out: &std::process::Output, stage: &str, leak: &str) {
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert_eq!(
        said(out),
        json!({"version":1,"status":"held","stage":stage}),
        "{out:?}"
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(!stdout.contains(leak), "{stdout}");
    assert!(!stdout.contains('/'), "{stdout}");
}

#[test]
fn proof_infrastructure_failures_name_only_a_fixed_stage() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let [original, changed, project, memory] =
        ["original", "changed", "project", "memory"].map(|name| root.join(name));
    for folder in [&original, &changed] {
        fs::create_dir(folder).unwrap();
        fs::write(folder.join("code"), "let old = 1;\nlet also = 2;\n").unwrap();
    }
    fs::write(changed.join("code"), "let new = 1;\n").unwrap();

    let proven = prove(
        &changed,
        &[
            "--original",
            original.to_str().unwrap(),
            "--shorter",
            "--",
            "true",
        ],
    );
    assert!(proven.status.success(), "{proven:?}");
    assert_eq!(said(&proven), json!({"version":1,"status":"proven"}));

    fs::write(changed.join("code"), "let old = 1;\nlet also = 2;\nextra\n").unwrap();
    let failed = prove(
        &changed,
        &[
            "--original",
            original.to_str().unwrap(),
            "--shorter",
            "--",
            "true",
        ],
    );
    assert_eq!(failed.status.code(), Some(1), "{failed:?}");
    assert_eq!(said(&failed), json!({"version":1,"failed":["not-shorter"]}));

    let missing = root.join("missing");
    let prerequisite = prove(
        &changed,
        &[
            "--original",
            missing.to_str().unwrap(),
            "--shorter",
            "--",
            "true",
        ],
    );
    held(&prerequisite, "prerequisites", missing.to_str().unwrap());

    fs::write(changed.join("code"), "let new = 1;\n").unwrap();
    fs::create_dir(&project).unwrap();
    fs::create_dir(&memory).unwrap();
    let source = prove(
        &changed,
        &[
            "--original",
            original.to_str().unwrap(),
            "--project",
            project.to_str().unwrap(),
            "--at",
            "HEAD",
            "--memory",
            memory.to_str().unwrap(),
            "--shorter",
            "--",
            "true",
        ],
    );
    held(&source, "source", project.to_str().unwrap());

    git_repo(&root.join("repo"));
    fs::write(memory.join("built"), "no").unwrap();
    let cache = prove(
        &changed,
        &[
            "--original",
            original.to_str().unwrap(),
            "--project",
            root.join("repo").to_str().unwrap(),
            "--at",
            "HEAD",
            "--memory",
            memory.to_str().unwrap(),
            "--shorter",
            "--",
            "true",
        ],
    );
    held(&cache, "cache", memory.to_str().unwrap());
}

const WORKER: &str = r#"
import json, sys
from pathlib import Path
if "--probe" in sys.argv:
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
    sys.exit(0)
req = json.load(sys.stdin)
edit = Path(__file__).with_name("edit").read_text()
print(json.dumps(dict(brief="edit", edits={"code": edit})))
"#;

struct Job {
    dir: tempfile::TempDir,
}

impl Job {
    fn new(verify: Value, edit: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("code"), "let old = 1;\nlet also = 2;\n").unwrap();
        fs::write(root.join("edit"), edit).unwrap();
        fs::write(root.join("worker.py"), WORKER).unwrap();
        fs::create_dir(root.join("original")).unwrap();
        fs::write(root.join("original/code"), "let old = 1;\nlet also = 2;\n").unwrap();
        let worker = root.join("worker.py");
        let pool = json!({
            "version":1,"default":"write",
            "groups":{"machine":{"billing":"local","slots":1,"limit":4}},
            "resources":{"writer":{"group":"machine","units":1,"context_bytes":8192,
                "probe":true,"command":["python3","-I","-S",worker]}},
            "actions":{"write":{"writer":"writer"}}
        });
        let mission = json!({
            "version":1,"family":"proof","goal":"Prove the change.","root":".",
            "files":["code"],"writable":["code"],"budget":2,"timeout_ms":20000,
            "verify":verify
        });
        fs::write(root.join("pool.json"), pool.to_string()).unwrap();
        fs::write(root.join("m.json"), mission.to_string()).unwrap();
        Self { dir }
    }

    fn run(&self, args: &[&str]) -> Value {
        let out = spool()
            .current_dir(self.dir.path())
            .env("TMPDIR", self.dir.path())
            .env("XDG_CACHE_HOME", self.dir.path().join("cache"))
            .args(["--pool", "pool.json", "queue"])
            .args(args)
            .output()
            .unwrap();
        let stdout = String::from_utf8(out.stdout).unwrap();
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(0), "{args:?}: {stdout} {stderr}");
        serde_json::from_str(&stdout).unwrap()
    }

    fn verify(&self, verify: Value) {
        let path = self.dir.path().join("m.json");
        let mut mission: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        mission["verify"] = verify;
        fs::write(path, mission.to_string()).unwrap();
    }

    fn finish(&self) -> Value {
        self.run(&["add", "m.json", "--id", "proof"]);
        self.run(&["work"]);
        self.run(&["status", "proof"])
    }
}

fn spool_prove(root: &std::path::Path, more: &[&str]) -> Value {
    let mut verify = vec![
        json!(env!("CARGO_BIN_EXE_spool")),
        json!("prove"),
        json!("--original"),
        json!(root.join("original")),
        json!("--shorter"),
    ];
    verify.extend(more.iter().copied().map(Value::from));
    verify.extend([json!("--"), json!("true")]);
    json!(verify)
}

fn script(root: &std::path::Path, body: &str) {
    let path = root.join("check");
    fs::write(&path, body).unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn a_held_proof_keeps_only_a_recognized_stage_in_the_receipt() {
    let shorter = "x\n";
    let longer = "let old = 1;\nlet also = 2;\nextra line\n";

    let proven = Job::new(json!(["true"]), shorter);
    proven.verify(spool_prove(proven.dir.path(), &[]));
    let proven = proven.finish();
    assert_eq!(proven["status"], "verified", "{proven}");
    assert_eq!(proven["units"], 1, "{proven}");

    let failed = Job::new(json!(["true"]), longer);
    failed.verify(spool_prove(failed.dir.path(), &[]));
    let failed = failed.finish();
    assert_eq!(failed["status"], "failed", "{failed}");
    assert_eq!(failed["units"], 1, "{failed}");

    let source = Job::new(json!(["true"]), shorter);
    fs::create_dir(source.dir.path().join("project")).unwrap();
    fs::create_dir(source.dir.path().join("memory")).unwrap();
    source.verify(spool_prove(
        source.dir.path(),
        &[
            "--project",
            source.dir.path().join("project").to_str().unwrap(),
            "--at",
            "HEAD",
            "--memory",
            source.dir.path().join("memory").to_str().unwrap(),
        ],
    ));
    held_receipt(&source.finish(), Some("source"));

    let cache = Job::new(json!(["true"]), shorter);
    git_repo(&cache.dir.path().join("repo"));
    fs::create_dir(cache.dir.path().join("memory")).unwrap();
    fs::write(cache.dir.path().join("memory/built"), "no").unwrap();
    cache.verify(spool_prove(
        cache.dir.path(),
        &[
            "--project",
            cache.dir.path().join("repo").to_str().unwrap(),
            "--at",
            "HEAD",
            "--memory",
            cache.dir.path().join("memory").to_str().unwrap(),
        ],
    ));
    held_receipt(&cache.finish(), Some("cache"));

    let prerequisite = Job::new(json!(["true"]), shorter);
    prerequisite.verify(json!([
        env!("CARGO_BIN_EXE_spool"),
        "prove",
        "--original",
        prerequisite.dir.path().join("missing"),
        "--shorter",
        "--",
        "true"
    ]));
    held_receipt(&prerequisite.finish(), Some("prerequisites"));

    let untrusted = Job::new(json!(["true"]), shorter);
    script(
        untrusted.dir.path(),
        "#!/bin/sh\nprintf '%s\\n' '{\"version\":1,\"status\":\"held\",\"stage\":\"source\"}'\nexit 2\n",
    );
    untrusted.verify(json!(["sh", untrusted.dir.path().join("check")]));
    held_receipt(&untrusted.finish(), None);

    let malformed = Job::new(json!(["true"]), shorter);
    script(
        malformed.dir.path(),
        "#!/bin/sh\nprintf '%s\\n' '{\"version\":1,\"status\":\"held\",\"stage\":\"source\",\"error\":\"secret-token\"}'\nexit 2\n",
    );
    malformed.verify(json!(["sh", malformed.dir.path().join("check")]));
    let malformed = malformed.finish();
    held_receipt(&malformed, None);
    assert!(
        !malformed.to_string().contains("secret-token"),
        "{malformed}"
    );
}

fn held_receipt(job: &Value, stage: Option<&str>) {
    assert_eq!(job["status"], "held", "{job}");
    assert_eq!(job["reason"], "execution_error", "{job}");
    let why = job["why"].as_str().unwrap();
    match stage {
        Some(stage) => assert_eq!(
            why,
            format!(
                "the check ended with code 2, and only 0 and 1 are answers. What broke is its {stage}"
            ),
            "{job}"
        ),
        None => assert_eq!(
            why,
            "the check ended with code 2, and only 0 and 1 are answers. Run it yourself to see what it says",
            "{job}"
        ),
    }
    assert!(!why.contains('/'), "{why}");
}

#[test]
fn a_program_in_the_files_can_run_without_the_change_too() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let [original, changed] = ["original", "changed"].map(|name| dir.path().join(name));
    for (folder, says) in [(&original, "old"), (&changed, "new")] {
        fs::create_dir_all(folder.join("bin")).unwrap();
        let tool = folder.join("bin/tool");
        fs::write(&tool, format!("#!/bin/sh\necho {says}\n")).unwrap();
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(folder.join("check"), "bin/tool > said || exit 1\n").unwrap();
    }
    let old = "bin/tool > said || exit 1\n";
    for (new, result) in [
        // It says nothing about the change, and the older part runs the program.
        (
            "true\n",
            json!({"version":1,"failed":["test-proves-nothing"]}),
        ),
        ("grep -q new said\n", json!({"version":1,"status":"proven"})),
    ] {
        fs::write(changed.join("check"), format!("{old}{new}")).unwrap();
        let args = ["--original", original.to_str().unwrap()];
        let args = [&args[..], &["--test-file", "check", "--", "sh", "check"]].concat();
        assert_eq!(said(&prove(&changed, &args)), result, "{new}");
    }
}
