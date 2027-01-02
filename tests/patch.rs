use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    process::{Command, Output},
};

const NAME: &str = "src/nested path/file with spaces.txt";
const OLD: &str = "before\nend";
const NEW: &str = "after\nend";
const RUN: &str = ".spool/runs/repair";
const RECORD: &str = ".spool/runs/repair/record.json";

fn git(root: &Path, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(root)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn spool(root: &Path, verb: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        // Neither global nor environment-provided Git config may affect export.
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "color.ui")
        .env("GIT_CONFIG_VALUE_0", "always")
        .env("GIT_EXTERNAL_DIFF", "/no/such/program")
        .args([verb, "mission.json", "--id", "repair"])
        .output()
        .unwrap()
}

fn project() -> tempfile::TempDir {
    let edits = json!({(NAME):NEW,"empty":"line\n"});
    project_with(&edits, json!(["cmp", NAME, "expected"]))
}

/// The same, with this answer and this check.
fn project_with(edits: &Value, mut verify: Value) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("src/nested path")).unwrap();
    fs::write(root.join(NAME), OLD).unwrap();
    fs::write(root.join("pinned.txt"), "unchanged").unwrap();
    fs::write(root.join("empty"), "").unwrap();
    fs::write(root.join("expected"), NEW).unwrap();
    let expected = verify.as_array_mut().unwrap().last_mut().unwrap();
    *expected = json!(root.join(expected.as_str().unwrap()));
    let reply = json!({"brief":"fix","edits":edits});
    let pool = json!({
        "version":1,"default":"one",
        "groups":{"shared":{"slots":1,"limit":2,"billing":"local"}},
        "resources":{"cpu":{"group":"shared","units":1,"context_bytes":4096,
             "command":["printf","%s",reply.to_string()]}},
        "actions":{"one":{"writer":"cpu"}}
    });
    let mission = json!({
        "version":1,"family":"test","goal":"fix the text","root":".",
        "files":[NAME,"pinned.txt","empty"],"writable":[NAME,"empty"],
        "verify":verify,"verify_files":["expected"],
        "budget":1,"timeout_ms":3000
    });
    fs::write(root.join("mission.json"), mission.to_string()).unwrap();
    fs::write(root.join("pool.json"), pool.to_string()).unwrap();
    let out = spool(root, "run");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["status"],
        "verified"
    );
    tmp
}

fn refused(root: &Path) {
    let out = spool(root, "patch");
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty(), "partial patch emitted");
    assert!(serde_json::from_slice::<Value>(&out.stderr).unwrap()["error"].is_string());
}

#[test]
fn git_applies_exact_verified_contents_from_a_clean_diff() {
    let tmp = project();
    let root = tmp.path();
    git(root, &["init", "-q"]);
    git(root, &["config", "color.ui", "always"]);
    git(root, &["config", "diff.external", "/no/such/program"]);
    let out = spool(root, "patch");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, spool(root, "patch").stdout);
    let patch = String::from_utf8(out.stdout).unwrap();
    assert!(patch.starts_with("diff --git a/empty b/empty\n"));
    assert!(patch.contains(&format!("--- a/{NAME}")));
    assert!(patch.contains(&format!("+++ b/{NAME}")));
    assert!(patch.contains("\\ No newline at end of file"));
    assert!(!patch.contains("pinned.txt"));
    assert!(!patch.contains(root.to_str().unwrap()));
    assert_eq!(fs::read_to_string(root.join(NAME)).unwrap(), OLD);
    assert_eq!(fs::read_to_string(root.join("empty")).unwrap(), "");
    fs::write(root.join("review.diff"), patch).unwrap();
    git(root, &["apply", "--check", "review.diff"]);
    git(root, &["apply", "review.diff"]);
    assert_eq!(fs::read_to_string(root.join(NAME)).unwrap(), NEW);
    assert_eq!(fs::read_to_string(root.join("empty")).unwrap(), "line\n");
    refused(root);
}

/// The check sees the folder without the file, and Git takes it out of the project.
#[test]
fn a_file_that_an_answer_takes_away_is_gone_for_the_check_and_in_the_patch() {
    let check = format!("test ! -e empty && cmp '{NAME}' \"$0\"");
    let tmp = project_with(
        &json!({(NAME):NEW,"empty":null}),
        json!(["sh", "-c", check, "expected"]),
    );
    let root = tmp.path();
    let out = spool(root, "patch");
    assert!(out.status.success(), "{out:?}");
    let patch = String::from_utf8(out.stdout).unwrap();
    let gone = "diff --git a/empty a/empty\ndeleted file mode 100644\n";
    assert!(patch.starts_with(gone), "{patch}");
    assert!(!patch.contains("pinned.txt"));
    git(root, &["init", "-q"]);
    fs::write(root.join("review.diff"), patch).unwrap();
    git(root, &["apply", "review.diff"]);
    assert_eq!(fs::read_to_string(root.join(NAME)).unwrap(), NEW);
    assert!(!root.join("empty").exists());
    assert!(root.join("pinned.txt").exists());
}

#[test]
fn export_uses_the_supplied_pool_and_source_from_an_unrelated_directory() {
    let tmp = project();
    let root = tmp.path();
    let elsewhere = tempfile::tempdir().unwrap();
    fs::write(elsewhere.path().join("pool.json"), "invalid").unwrap();
    fs::write(elsewhere.path().join("mission.json"), "invalid").unwrap();
    let export = || {
        Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(elsewhere.path())
            .arg("patch")
            .arg(root.join("mission.json"))
            .args(["--id", "repair", "--pool"])
            .arg(root.join("pool.json"))
            .output()
            .unwrap()
    };
    let lock = fs::File::open(root.join(RUN).join("lock")).unwrap();
    lock.try_lock().unwrap();
    let busy = export();
    assert_eq!(busy.status.code(), Some(2));
    assert!(busy.stdout.is_empty());
    let error = String::from_utf8(busy.stderr).unwrap();
    assert!(
        error.contains("wait for it to finish, then try again"),
        "{error}"
    );
    drop(lock);
    let result = export();
    assert!(result.status.success());
    assert_eq!(result.stdout, spool(root, "patch").stdout);
    assert_eq!(fs::read_to_string(root.join(NAME)).unwrap(), OLD);
    assert!(!elsewhere.path().join(".spool").exists());
}

#[test]
fn rejects_changed_inputs_verifier_and_candidate_tree() {
    let tmp = project();
    let root = tmp.path();
    let candidate = root.join(RUN).join("candidate");
    for path in [
        root.join("pinned.txt"),
        root.join("expected"),
        candidate.join(NAME),
    ] {
        let original = fs::read(&path).unwrap();
        fs::write(&path, "changed").unwrap();
        refused(root);
        fs::write(&path, original).unwrap();
    }
    // Even identical bytes through a symlink must not qualify.
    fs::remove_file(candidate.join(NAME)).unwrap();
    symlink(root.join("expected"), candidate.join(NAME)).unwrap();
    refused(root);
}

#[test]
fn a_change_can_be_taken_after_its_check_ran_in_its_folder() {
    let tmp = project();
    let root = tmp.path();
    let patch = spool(root, "patch").stdout;
    // As Python leaves it. It is no text.
    let made = root.join(RUN).join("candidate/__pycache__");
    fs::create_dir(&made).unwrap();
    fs::write(made.join("code.pyc"), [0xff, 0]).unwrap();
    let again = spool(root, "patch");
    let error = String::from_utf8_lossy(&again.stderr);
    assert!(again.status.success(), "{error}");
    assert_eq!(again.stdout, patch);
    let status = |code| {
        let mut status = Command::new(env!("CARGO_BIN_EXE_spool"));
        let out = status.current_dir(root).args(["status", "repair"]);
        let out = out.output().unwrap();
        let text = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
        assert_eq!(out.status.code(), Some(code), "{text}");
        text
    };
    assert!(status(0).contains("\"verified\""));
    fs::write(root.join(RUN).join("candidate").join(NAME), "changed").unwrap();
    refused(root);
    let why = status(2);
    assert!(why.contains("verified candidate has changed"), "{why}");
    assert!(
        why.contains(&format!("{NAME} is not what was checked")),
        "{why}"
    );
}

#[test]
fn git_sees_only_the_changed_files() {
    let tmp = project();
    let root = tmp.path();
    let bin = tempfile::tempdir().unwrap();
    let log = bin.path().join("log");
    let fake = bin.path().join("git");
    let path = std::env::var("PATH").unwrap();
    // List the files that each Git call is given, then run the real Git. Two calls only ask
    // where the project lies in its repository.
    let script = format!(
        "#!/bin/sh\nPATH='{path}'\nexport PATH\ncase \" $* \" in *' rev-parse '*|*' config '*) ;;\n\
         *) find . -type f >> '{}' ;; esac\nexec git \"$@\"\n",
        log.display()
    );
    fs::write(&fake, script).unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .env("PATH", format!("{}:{path}", bin.path().display()))
        .args(["patch", "mission.json", "--id", "repair"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, spool(root, "patch").stdout);
    let seen = fs::read_to_string(log).unwrap();
    let count = |name: &str| seen.lines().filter(|line| line.ends_with(name)).count();
    assert_eq!(count(NAME), 3, "{seen}");
    assert_eq!(count("pinned.txt"), 0, "{seen}");
}

#[test]
fn a_repository_around_the_temporary_files_cannot_run_filters() {
    let tmp = project();
    let root = tmp.path();
    let expected = spool(root, "patch");
    assert!(expected.status.success());
    let reached = root.join("reached");
    let filter = format!(": > '{}'; cat", reached.display());
    git(root, &["init", "-q"]);
    git(root, &["config", "filter.outside.clean", &filter]);
    git(root, &["config", "filter.outside.smudge", &filter]);
    fs::write(root.join(".gitattributes"), "* filter=outside\n").unwrap();
    let inside = root.join("tmp");
    fs::create_dir(&inside).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .env("TMPDIR", &inside)
        .args(["patch", "mission.json", "--id", "repair"])
        .output()
        .unwrap();
    assert!(!reached.exists(), "a repository filter ran");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, expected.stdout);
}

#[test]
fn personal_git_attributes_cannot_change_the_patch() {
    let tmp = project();
    let root = tmp.path();
    let expected = spool(root, "patch");
    assert!(expected.status.success());
    let bin = tempfile::tempdir().unwrap();
    fs::create_dir(bin.path().join("git")).unwrap();
    fs::write(bin.path().join("git/attributes"), "* -diff\n").unwrap();
    let wrapper = tempfile::tempdir().unwrap();
    let fake = wrapper.path().join("git");
    let path = std::env::var("PATH").unwrap();
    // Give Git a personal attributes file, then run the real Git.
    let script = format!(
        "#!/bin/sh\nPATH='{path}'\nXDG_CONFIG_HOME='{}'\nexport PATH XDG_CONFIG_HOME\nexec git \"$@\"\n",
        bin.path().display()
    );
    fs::write(&fake, script).unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .env("PATH", format!("{}:{path}", wrapper.path().display()))
        .args(["patch", "mission.json", "--id", "repair"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, expected.stdout);
}

#[test]
fn changed_inputs_say_how_to_continue() {
    let tmp = project();
    let root = tmp.path();
    let path = root.join("pinned.txt");
    let original = fs::read(&path).unwrap();
    fs::write(&path, "changed").unwrap();
    let out = spool(root, "patch");
    assert_eq!(out.status.code(), Some(2));
    let error = String::from_utf8(out.stderr).unwrap();
    assert!(
        error.contains("restore them or run again with a new --id"),
        "{error}"
    );
    fs::write(&path, original).unwrap();
    assert!(spool(root, "patch").status.success());
}

#[test]
fn changed_candidates_say_how_to_continue() {
    let tmp = project();
    let root = tmp.path();
    let candidate = root.join(RUN).join("candidate");
    let explained = || {
        let out = spool(root, "patch");
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty(), "partial patch emitted");
        let error = String::from_utf8(out.stderr).unwrap();
        assert!(
            error.contains("restore the run's candidate/ or run again with a new --id"),
            "{error}"
        );
    };
    fs::write(candidate.join(NAME), "changed").unwrap();
    explained();
    fs::write(candidate.join(NAME), NEW).unwrap();
    let moved = root.join("moved");
    fs::rename(&candidate, &moved).unwrap();
    explained();
    fs::rename(&moved, &candidate).unwrap();
    assert!(spool(root, "patch").status.success());
}

#[test]
fn missing_inputs_say_how_to_continue() {
    let tmp = project();
    let root = tmp.path();
    for file in ["expected", "pinned.txt"] {
        let path = root.join(file);
        let original = fs::read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        let out = spool(root, "patch");
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty(), "partial patch emitted");
        let error = String::from_utf8(out.stderr).unwrap();
        assert!(
            error.contains("restore them or run again with a new --id"),
            "{file}: {error}"
        );
        fs::write(&path, original).unwrap();
        assert!(spool(root, "patch").status.success());
    }
}

#[test]
fn missing_mission_root_says_how_to_continue() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let work = root.join("work");
    fs::create_dir(&work).unwrap();
    fs::write(work.join("a"), OLD).unwrap();
    fs::write(root.join("expected"), NEW).unwrap();
    let reply = json!({"brief":"fix","edits":{"a":NEW}});
    let pool = json!({
        "version":1,"default":"one",
        "groups":{"shared":{"slots":1,"limit":2,"billing":"local"}},
        "resources":{"cpu":{"group":"shared","units":1,"context_bytes":4096,
             "command":["printf","%s",reply.to_string()]}},
        "actions":{"one":{"writer":"cpu"}}
    });
    let mission = json!({
        "version":1,"family":"test","goal":"fix the text","root":"work",
        "files":["a"],"writable":["a"],
        "verify":["cmp","a",root.join("expected")],"verify_files":["expected"],
        "budget":1,"timeout_ms":3000
    });
    fs::write(root.join("mission.json"), mission.to_string()).unwrap();
    fs::write(root.join("pool.json"), pool.to_string()).unwrap();
    let out = spool(root, "run");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let moved = root.join("moved");
    fs::rename(&work, &moved).unwrap();
    let explained = || {
        let out = spool(root, "patch");
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty(), "partial patch emitted");
        let error = String::from_utf8(out.stderr).unwrap();
        assert!(
            error.contains("restore them or run again with a new --id"),
            "{error}"
        );
    };
    explained();
    symlink(&moved, &work).unwrap();
    explained();
    fs::remove_file(&work).unwrap();
    fs::rename(&moved, &work).unwrap();
    assert!(spool(root, "patch").status.success());
}

#[test]
fn unverified_runs_and_mismatched_ids_are_told_apart() {
    let tmp = project();
    let root = tmp.path();
    let path = root.join(RECORD);
    let original = fs::read(&path).unwrap();
    for (key, value, expected) in [
        ("status", "uncertain", "its status is uncertain"),
        ("id", "another", "expected a run record with matching ID"),
    ] {
        let mut modified: Value = serde_json::from_slice(&original).unwrap();
        modified[key] = json!(value);
        fs::write(&path, modified.to_string()).unwrap();
        let out = spool(root, "patch");
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty(), "partial patch emitted");
        let error = String::from_utf8(out.stderr).unwrap();
        assert!(error.contains(expected), "{key}: {error}");
    }
    fs::write(&path, original).unwrap();
    assert!(spool(root, "patch").status.success());
}

#[test]
fn unverified_runs_say_how_to_continue() {
    let tmp = project();
    let root = tmp.path();
    let path = root.join(RECORD);
    let original = fs::read(&path).unwrap();
    let mut modified: Value = serde_json::from_slice(&original).unwrap();
    modified["status"] = json!("uncertain");
    fs::write(&path, modified.to_string()).unwrap();
    let out = spool(root, "patch");
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty(), "partial patch emitted");
    let error = String::from_utf8(out.stderr).unwrap();
    assert!(
        error.contains("its status is uncertain; run again with a new --id"),
        "{error}"
    );
    fs::write(&path, original).unwrap();
    assert!(spool(root, "patch").status.success());
}

#[test]
fn later_non_check_events_do_not_hide_the_passing_check() {
    let tmp = project();
    let root = tmp.path();
    let expected = spool(root, "patch");
    assert!(expected.status.success());
    let path = root.join(RECORD);
    let original = fs::read(&path).unwrap();
    let mut modified: Value = serde_json::from_slice(&original).unwrap();
    modified["events"]
        .as_array_mut()
        .unwrap()
        .push(json!({"run":"repair","event":"export","detail":{}}));
    fs::write(&path, modified.to_string()).unwrap();
    let out = spool(root, "patch");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, expected.stdout);
}

#[test]
fn refuses_unverified_runs_and_mismatched_receipts() {
    let tmp = project();
    let root = tmp.path();
    for (file, pointer, value) in [
        (RECORD, "/id", json!("another")),
        (RECORD, "/status", json!("uncertain")),
        (RECORD, "/candidate_sha256", json!("different")),
        (RECORD, "/events", json!([])),
        (
            RECORD,
            "/replies/1-writer-cpu/edits",
            json!({"pinned.txt":"not allowed"}),
        ),
        ("mission.json", "/goal", json!("different")),
    ] {
        let path = root.join(file);
        let original = fs::read(&path).unwrap();
        let mut modified: Value = serde_json::from_slice(&original).unwrap();
        *modified.pointer_mut(pointer).unwrap() = value;
        fs::write(&path, modified.to_string()).unwrap();
        refused(root);
        fs::write(path, original).unwrap();
    }
}

#[test]
fn missing_or_truncated_records_say_how_to_continue() {
    let tmp = project();
    let root = tmp.path();
    let path = root.join(RECORD);
    let original = fs::read(&path).unwrap();
    let explained = || {
        let out = spool(root, "patch");
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty(), "partial patch emitted");
        let error = String::from_utf8(out.stderr).unwrap();
        assert!(
            error.contains("run record is missing or unreadable"),
            "{error}"
        );
        assert!(
            error.contains("restore record.json or run again with a new --id"),
            "{error}"
        );
    };
    fs::remove_file(&path).unwrap();
    explained();
    fs::write(&path, &original[..original.len() / 2]).unwrap();
    explained();
    fs::write(&path, original).unwrap();
    assert!(spool(root, "patch").status.success());
}
