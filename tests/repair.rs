//! Exercise the public repair command across a real producer/consumer boundary.
use serde_json::{Value, json};
use std::{fs, path::PathBuf, process::Command};

const PYTHON: &str = if cfg!(windows) { "python" } else { "python3" };

struct Repo(tempfile::TempDir);

impl Repo {
    fn new() -> Self {
        let r = Self(tempfile::tempdir().unwrap());
        assert!(
            Command::new(PYTHON)
                .args(["-I", "-S", "examples/discover/prepare.py"])
                .arg(r.root())
                .status()
                .unwrap()
                .success()
        );
        #[cfg(windows)]
        {
            // The discovery example generates a Unix Python command and
            // its line-oriented worker expects LF in the source bytes.
            let mut pool: Value = serde_json::from_str(&r.read("pool.json")).unwrap();
            pool["resources"]["rule"]["command"][0] = json!(PYTHON);
            r.write("pool.json", &pool.to_string());
            r.write(
                "src/quota.py",
                &r.read("src/quota.py").replace("\r\n", "\n"),
            );
        }
        r.write(
            "check script.py",
            r#"
import pathlib, sys
root = pathlib.Path(__file__).parent
with (root / "count").open("a") as log:
    print("check", file=log)
print("PRIVATE_DIAGNOSTICS")
print("PRIVATE_STDERR", file=sys.stderr)
if sys.argv[1:] != ["two words", "--no-shell", "$HOME"]:
    sys.exit(2)
if not pathlib.Path("src/quota.py").read_bytes() == (root / "expected.txt").read_bytes():
    sys.stdout.buffer.write(b"PRIVATE_FAILURE\r\n")
    sys.exit(1)
"#,
        );
        r.write("expected.txt", "def check_budget(spent, limit):\n    assert spent <= limit, \"dispatch exceeded its budget\"\n");
        r.write("private.txt", "PRIVATE_CONTEXT");
        r
    }
    fn root(&self) -> PathBuf {
        self.0.path().join("repo in space")
    }
    fn write(&self, path: &str, text: &str) {
        fs::write(self.root().join(path), text).unwrap()
    }
    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.root().join(path)).unwrap()
    }
    fn call(&self, argv: &[&str], code: i32) -> Value {
        // The command runs from the parent. No ambient pool or shell expansion.
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(&self.0)
            .args(["--pool", "repo in space/pool.json", "queue"])
            .args(argv)
            .output()
            .unwrap();
        for b in [&out.stderr, &out.stdout] {
            assert!(!String::from_utf8_lossy(b).contains("PRIVATE_"), "{argv:?}");
        }
        assert_eq!(out.status.code(), Some(code), "{argv:?} {out:?}");
        let raw = if code == 0 { out.stdout } else { out.stderr };
        serde_json::from_slice(&raw).unwrap()
    }
    fn repair(&self, more: &[&str], code: i32) -> Value {
        let mut args = vec![
            "repair",
            "--root",
            "repo in space",
            "--write",
            "src/quota.py",
            "--context",
            "private.txt",
            "--pin",
            "check script.py",
            "--pin",
            "expected.txt",
            "--failure-line",
            "PRIVATE_FAILURE",
            "--resource",
            "rule",
            "--budget",
            "2",
            "--goal",
            "PRIVATE_GOAL",
        ];
        args.extend(more);
        args.extend([
            "--",
            PYTHON,
            "-I",
            "-S",
            "check script.py",
            "two words",
            "--no-shell",
            "$HOME",
        ]);
        self.call(&args, code)
    }
}

#[test]
fn repeated_check_and_submit_export_one_verified_patch_without_leaking_pin_or_logs() {
    let r = Repo::new();
    let before = r.read("src/quota.py");
    let preview = r.repair(&[], 0);
    assert_eq!(preview["state"], "finding");
    assert_eq!(preview["preview"], true);
    assert_eq!(preview["diagnostics"], json!(["check"]));
    assert_eq!(preview["pinned_files"], 2);
    assert_eq!(preview["files"], json!(["src/quota.py", "private.txt"]));
    assert_eq!(preview["writable"], json!(["src/quota.py"]));
    assert_eq!(preview["resources"], json!(["rule"]));
    assert_eq!(preview["granted_units"], 0);
    assert_eq!(r.read("count").lines().count(), 2);
    assert!(!r.root().join(".spool").exists());
    let job = preview["job"].as_str().unwrap();
    let enqueue = ["--submit", job];
    let admitted = r.repair(&enqueue, 0);
    assert_eq!(admitted["state"], "queued");
    assert_eq!(admitted["granted_units"], 2);
    assert_eq!(admitted["job"], job);
    assert_eq!(r.repair(&enqueue, 0)["state"], "duplicate");
    assert_eq!(r.read("count").lines().count(), 4);
    let report = r.call(&["work", "--live", "--learn"], 0);
    assert_eq!(report["counts"], json!({"verified":1}));
    assert_eq!(report["units"], 1);
    assert_eq!(r.read("count").lines().count(), 6);
    assert_eq!(r.read("src/quota.py"), before);
    let patch = r.call(&["patch", job, "--json"], 0);
    assert_eq!(
        patch["edits"],
        json!({"src/quota.py":r.read("expected.txt")})
    );
    let duplicate = r.repair(&[], 0);
    assert_eq!(duplicate["state"], "duplicate");
    assert_eq!(duplicate["status"], "verified");
    let trace = r.read(&format!(".spool/runs/q-{job}/record.json"));
    for s in ["PRIVATE_DIAGNOSTICS", "PRIVATE_STDERR", "PRIVATE_FAILURE"] {
        assert!(!trace.contains(s));
    }
}

#[test]
fn submit_restores_a_lost_grant_without_repeating_verified_work() {
    let r = Repo::new();
    let plan = r.repair(&[], 0);
    let job = plan["job"].as_str().unwrap();
    let submit = ["--submit", job];
    assert_eq!(r.repair(&submit, 0)["state"], "queued");
    let mut grants = Vec::new();
    let mut dirs = vec![r.root().join(".spool")];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.ends_with("grant.json") {
                grants.push(path);
            }
        }
    }
    assert_eq!(grants.len(), 1);
    let report = r.call(&["work", "--live"], 0);
    assert_eq!(report["counts"], json!({"verified":1}));
    let checks = r.read("count").lines().count();
    fs::remove_file(&grants[0]).unwrap();
    let again = r.repair(&submit, 0);
    assert_eq!(again["state"], "duplicate");
    assert_eq!(again["status"], "verified");
    assert_eq!(again["job"], job);
    assert_eq!(again["granted_units"], 2);
    assert!(grants[0].is_file());
    assert_eq!(r.repair(&submit, 0), again);
    assert_eq!(r.read("count").lines().count(), checks);
}

#[test]
fn resubmitting_a_queued_repair_after_a_pool_change_reports_duplicate() {
    let r = Repo::new();
    let plan = r.repair(&[], 0);
    let job = plan["job"].as_str().unwrap();
    let submit = ["--submit", job];
    assert_eq!(r.repair(&submit, 0)["state"], "queued");
    let checks = r.read("count").lines().count();
    let mut pool: Value = serde_json::from_str(&r.read("pool.json")).unwrap();
    pool["groups"]["cpu"]["limit"] = json!(3);
    r.write("pool.json", &pool.to_string());
    let again = r.repair(&submit, 0);
    assert_eq!(again["state"], "duplicate");
    assert_eq!(again["job"], job);
    assert_eq!(again["status"], "queued");
    assert_eq!(again["granted_units"], 2);
    // Any other changed input is still refused.
    r.write("private.txt", "changed\n");
    let refused = r.repair(&submit, 2);
    let error = refused["error"].as_str().unwrap();
    assert!(error.contains("changed since preview"), "{error}");
    assert_eq!(r.read("count").lines().count(), checks);
    assert_eq!(r.call(&["status"], 0)["counts"], json!({"queued":1}));
}

#[test]
fn preview_locks_inputs_pins_pool_goal_permissions_and_argv_before_invoking_checker() {
    let r = Repo::new();
    let plan = r.repair(&[], 0);
    let job = plan["job"].as_str().unwrap();
    let submit = ["--submit", job];
    for path in [
        "private.txt",
        "src/quota.py",
        "check script.py",
        "expected.txt",
        "pool.json",
    ] {
        let original = r.read(path);
        let mut changed = format!("{original}\n");
        if path == "pool.json" {
            let mut pool: Value = serde_json::from_str(&original).unwrap();
            pool["groups"]["cpu"]["limit"] = json!(3);
            changed = pool.to_string();
        }
        r.write(path, &changed);
        assert!(
            r.repair(&submit, 2)["error"]
                .as_str()
                .unwrap()
                .contains("changed since preview")
        );
        r.write(path, &original);
    }
    for change in [
        ["--family", "new-family"],
        ["--attempts", "1"],
        ["--write", "src/handoff.py"],
        ["--hint", "more=Do another thing"],
    ] {
        r.repair(&[submit[0], submit[1], change[0], change[1]], 2);
    }
    r.repair(&["--submit", "find-no"], 2);
    assert_eq!(r.read("count").lines().count(), 2);
    assert!(!r.root().join(".spool").exists());
}

#[test]
#[cfg(target_os = "linux")]
fn preview_check_error_reads_the_pool_as_often_as_a_clean_check() {
    use std::io::Read;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;

    unsafe extern "C" {
        fn inotify_init1(flags: i32) -> i32;
        fn inotify_add_watch(fd: i32, path: *const std::ffi::c_char, mask: u32) -> i32;
    }

    let r = Repo::new();
    let path = std::ffi::CString::new(r.root().join("pool.json").as_os_str().as_bytes()).unwrap();
    let opens = |code: i32, state: &str| {
        r.write(
            "check script.py",
            &format!("import sys\nsys.exit({code})\n"),
        );
        // Watch closes too so consecutive opens cannot coalesce.
        let fd = unsafe { inotify_init1(0) };
        assert!(fd >= 0);
        let mut watch = unsafe { fs::File::from_raw_fd(fd) };
        let mask = 0x20 | 0x10; // IN_OPEN | IN_CLOSE_NOWRITE
        assert!(unsafe { inotify_add_watch(watch.as_raw_fd(), path.as_ptr(), mask) } >= 0);
        assert_eq!(r.repair(&[], 0)["state"], state);
        // A watch on a single file emits 16-byte events without names.
        let mut events = [0u8; 4096];
        let n = watch.read(&mut events).unwrap();
        assert!(n < events.len());
        events[..n]
            .chunks_exact(16)
            .filter(|event| u32::from_ne_bytes(event[4..8].try_into().unwrap()) & 0x20 != 0)
            .count()
    };
    let clean = opens(0, "clean");
    assert!(clean > 0);
    assert_eq!(opens(2, "check_error"), clean);
}

#[test]
fn normal_exit_one_must_have_the_complete_approved_line_on_both_runs() {
    let r = Repo::new();
    for wrong in [
        "print('PRIVATE_FAILURE extra'); exit_code=1",
        "print('PRIVATE_FAILURE'); exit_code=2",
        "print('PRIVATE_FAILURE', file=sys.stderr); exit_code=1",
        "print('PRIVATE_FAILURE'); exit_code=int(not mark.exists()); mark.touch()",
        "print('PRIVATE_FAILURE'); pathlib.Path('src/quota.py').write_text('broken'); exit_code=1",
    ] {
        r.write("check script.py", &format!("import sys, pathlib\nmark=pathlib.Path(__file__).parent/'mark'\n{wrong}\nsys.exit(exit_code)\n"));
        let got = r.repair(&[], 0);
        assert_eq!(got["state"], "check_error");
        assert!(got.get("job").is_none());
    }
    r.write("check script.py", "print('PRIVATE_FAILURE')\n");
    assert_eq!(r.repair(&[], 0)["state"], "clean");
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn unusable_repair_check_explains_how_to_recover() {
    let r = Repo::new();
    r.write(
        "check script.py",
        r#"
import pathlib, sys
if (pathlib.Path(__file__).parent / "broken").exists():
    sys.exit(2)
print("PRIVATE_FAILURE")
sys.exit(1)
"#,
    );
    let plan = r.repair(&[], 0);
    assert_eq!(plan["state"], "finding");
    assert!(plan.get("next").is_none());
    let job = plan["job"].as_str().unwrap();
    r.write("broken", "");
    for more in [vec![], vec!["--submit", job]] {
        let report = r.repair(&more, 0);
        assert_eq!(report["state"], "check_error");
        assert_eq!(report["granted_units"], 0);
        let next = report["next"].as_str().unwrap();
        for word in ["--context", "--failure-line", "exit 1", "--hint"] {
            assert!(next.contains(word), "{word}: {next}");
        }
    }
}

#[test]
fn torn_repair_pin_is_restored_on_submit_but_a_different_pin_is_refused() {
    let r = Repo::new();
    let root_line = "root = pathlib.Path(__file__).parent\n";
    let broken = "if (root / 'broken').exists():\n    sys.exit(2)\n";
    let script = r.read("check script.py");
    r.write(
        "check script.py",
        &script.replace(root_line, &format!("{root_line}{broken}")),
    );
    let plan = r.repair(&[], 0);
    let submit = ["--submit", plan["job"].as_str().unwrap()];
    // This submit saves its pin but queues no job.
    r.write("broken", "");
    assert_eq!(r.repair(&submit, 0)["state"], "check_error");
    fs::remove_file(r.root().join("broken")).unwrap();
    let mut pins = Vec::new();
    let mut dirs = vec![r.root().join(".spool")];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if dir.ends_with("discovery") {
                pins.push(path);
            }
        }
    }
    assert_eq!(pins.len(), 1);
    for pin in ["\"other\"", "42", "{}", "[]", "true", "null"] {
        fs::write(&pins[0], pin).unwrap();
        let refused = r.repair(&submit, 2);
        let error = refused["error"].as_str().unwrap();
        assert!(error.contains("discovery profile changed"), "{error}");
        assert_eq!(fs::read_to_string(&pins[0]).unwrap(), pin);
    }
    fs::write(&pins[0], "").unwrap();
    assert_eq!(r.repair(&submit, 0)["state"], "queued");
    let report = r.call(&["work", "--live"], 0);
    assert_eq!(report["counts"], json!({"verified":1}));
}

#[test]
fn pristine_json_verifier_uses_approved_feedback_and_stale_sources_are_held() {
    let r = Repo::new();
    let original = r.root().join("src/quota.py");
    let mut args = vec![
        "repair",
        "--root",
        "repo in space",
        "--write",
        "src/quota.py",
        "--resource",
        "rule",
        "--budget",
        "1",
        "--goal",
        "Fix the tuple assertion.",
        "--hint",
        "tuple-assert=Separate the assertion message.",
        "--pin",
        "check.py",
        "--",
        PYTHON,
        "-I",
        "-S",
        "check.py",
        "src/quota.py",
        original.to_str().unwrap(),
    ];
    let plan = r.call(&args, 0);
    assert_eq!(plan["diagnostics"], json!(["tuple-assert"]));
    args.splice(1..1, ["--submit", plan["job"].as_str().unwrap()]);
    assert_eq!(r.call(&args, 0)["state"], "queued");
    r.write("src/quota.py", "changed\n");
    let summary = r.call(&["work", "--live"], 0);
    assert_eq!(summary["counts"], json!({"held":1}));
    assert_eq!(summary["units"], 0);
}

#[test]
fn absolute_worker_argument_cannot_modify_the_original() {
    let r = Repo::new();
    let before = r.read("src/quota.py");
    r.write(
        "check script.py",
        "import pathlib, sys\npathlib.Path(sys.argv[1]).write_text('changed')\n",
    );
    let original = r.root().join("src/quota.py");
    r.call(
        &[
            "repair",
            "--root",
            "repo in space",
            "--write",
            "src/quota.py",
            "--pin",
            "check script.py",
            "--failure-line",
            "FAIL",
            "--resource",
            "rule",
            "--budget",
            "2",
            "--goal",
            "Fix quota",
            "--",
            PYTHON,
            "-I",
            "-S",
            "check script.py",
            original.to_str().unwrap(),
        ],
        0,
    );
    assert_eq!(r.read("src/quota.py"), before);
}

#[test]
fn absolute_worker_directory_arguments_stay_in_the_check_directory() {
    let r = Repo::new();
    r.write(
        "check script.py",
        "import pathlib, sys\ngot = [pathlib.Path(arg).resolve() for arg in sys.argv[1:]]\nwant = [pathlib.Path(arg).resolve() for arg in ('src', '.')]\nsys.exit(0 if got == want else 2)\n",
    );
    let root = r.root();
    let src = root.join("src");
    let report = r.call(
        &[
            "repair",
            "--root",
            "repo in space",
            "--write",
            "src/quota.py",
            "--pin",
            "check script.py",
            "--failure-line",
            "FAIL",
            "--resource",
            "rule",
            "--budget",
            "2",
            "--goal",
            "Fix quota",
            "--",
            PYTHON,
            "-I",
            "-S",
            "check script.py",
            src.to_str().unwrap(),
            root.to_str().unwrap(),
        ],
        0,
    );
    assert_eq!(report["state"], "clean");
    assert!(!r.root().join(".spool").exists());
}

#[test]
#[cfg(unix)]
fn linked_worker_directory_argument_reads_the_check_directory() {
    let r = Repo::new();
    std::os::unix::fs::symlink("src", r.root().join("alias")).unwrap();
    r.write(
        "check script.py",
        "import pathlib, sys\nsys.exit(0 if (pathlib.Path(sys.argv[1]) / 'quota.py').is_file() else 2)\n",
    );
    let report = r.call(
        &[
            "repair",
            "--root",
            "repo in space",
            "--write",
            "src/quota.py",
            "--pin",
            "check script.py",
            "--failure-line",
            "FAIL",
            "--resource",
            "rule",
            "--budget",
            "2",
            "--goal",
            "Fix quota",
            "--",
            PYTHON,
            "-I",
            "-S",
            "check script.py",
            "alias",
        ],
        0,
    );
    assert_eq!(report["state"], "clean");
}

#[test]
fn verifier_directory_without_worker_files_is_refused_before_checking() {
    let r = Repo::new();
    let unused = r.root().join("unused");
    fs::create_dir(&unused).unwrap();
    for arg in ["unused", unused.to_str().unwrap()] {
        let refused = r.call(
            &[
                "repair",
                "--root",
                "repo in space",
                "--write",
                "src/quota.py",
                "--pin",
                "check script.py",
                "--failure-line",
                "FAIL",
                "--resource",
                "rule",
                "--budget",
                "2",
                "--goal",
                "Fix quota",
                "--",
                PYTHON,
                "-I",
                "-S",
                "check script.py",
                arg,
            ],
            2,
        );
        let error = refused["error"].as_str().unwrap();
        assert!(
            error.contains("has no worker files") && error.contains("--context"),
            "{error}"
        );
    }
    assert!(!r.root().join("count").exists());
}

#[test]
fn one_refusal_names_all_verifier_directories_without_worker_files() {
    let r = Repo::new();
    let dirs: Vec<_> = (0..12).map(|i| format!("unused-{i:02}")).collect();
    for dir in &dirs {
        fs::create_dir(r.root().join(dir)).unwrap();
    }
    let mut args = vec![
        "repair",
        "--root",
        "repo in space",
        "--write",
        "src/quota.py",
        "--pin",
        "check script.py",
        "--failure-line",
        "FAIL",
        "--resource",
        "rule",
        "--budget",
        "2",
        "--goal",
        "Fix quota",
        "--",
        PYTHON,
        "-I",
        "-S",
        "check script.py",
    ];
    args.extend(dirs.iter().map(String::as_str));
    let refused = r.call(&args, 2);
    let error = refused["error"].as_str().unwrap();
    for dir in &dirs {
        assert_eq!(error.matches(dir).count(), 1, "{error}");
    }
    assert_eq!(error.matches("--context").count(), 1, "{error}");
    assert!(!r.root().join("count").exists());
}

#[test]
fn outside_verifier_directories_are_refused_before_checking() {
    let r = Repo::new();
    let outside = r.0.path().join("outside");
    fs::create_dir(&outside).unwrap();
    for arg in ["../outside", outside.to_str().unwrap()] {
        let refused = r.call(
            &[
                "repair",
                "--root",
                "repo in space",
                "--write",
                "src/quota.py",
                "--pin",
                "check script.py",
                "--failure-line",
                "FAIL",
                "--resource",
                "rule",
                "--budget",
                "2",
                "--goal",
                "Fix quota",
                "--",
                PYTHON,
                "-I",
                "-S",
                "check script.py",
                arg,
            ],
            2,
        );
        assert!(
            refused["error"]
                .as_str()
                .unwrap()
                .contains("inside the repair root")
        );
    }
    assert!(!r.root().join("count").exists());
}

#[test]
fn missing_verifier_paths_outside_the_root_are_refused_before_checking() {
    let r = Repo::new();
    let outside = r.0.path().join("outside.txt");
    for arg in ["../outside.txt", outside.to_str().unwrap()] {
        let refused = r.call(
            &[
                "repair",
                "--root",
                "repo in space",
                "--write",
                "src/quota.py",
                "--pin",
                "check script.py",
                "--failure-line",
                "FAIL",
                "--resource",
                "rule",
                "--budget",
                "2",
                "--goal",
                "Fix quota",
                "--",
                PYTHON,
                "-I",
                "-S",
                "check script.py",
                arg,
            ],
            2,
        );
        assert!(
            refused["error"]
                .as_str()
                .unwrap()
                .contains("inside the repair root")
        );
    }
    assert!(!r.root().join("count").exists());
}

#[test]
fn pinned_checker_matches_the_command_however_its_path_is_written() {
    let r = Repo::new();
    let original = r.root().join("src/quota.py");
    let preview = |pin: &str, arg: &str| {
        r.call(
            &[
                "repair",
                "--root",
                "repo in space",
                "--write",
                "src/quota.py",
                "--resource",
                "rule",
                "--budget",
                "1",
                "--goal",
                "Fix the tuple assertion.",
                "--hint",
                "tuple-assert=Separate the assertion message.",
                "--pin",
                pin,
                "--",
                PYTHON,
                "-I",
                "-S",
                arg,
                "src/quota.py",
                original.to_str().unwrap(),
            ],
            0,
        )
    };
    #[cfg(unix)]
    {
        fs::hard_link(r.root().join("check.py"), r.root().join("linked-check.py")).unwrap();
    }
    let plain = preview("check.py", "check.py");
    assert_eq!(plain["state"], "finding");
    for (pin, arg) in [
        ("check.py", "./check.py"),
        ("./check.py", "check.py"),
        ("check.py", "src/../check.py"),
        ("src/../check.py", "check.py"),
    ] {
        let got = preview(pin, arg);
        assert_eq!(got["state"], "finding", "{pin} {arg}");
        assert_eq!(got["job"], plain["job"], "{pin} {arg}");
    }
    #[cfg(unix)]
    {
        let got = preview("check.py", "linked-check.py");
        assert_eq!(got["state"], "finding");
        assert_eq!(got["job"], plain["job"]);
    }
}

#[test]
fn refuses_unknown_or_incomplete_authority_before_checking() {
    let r = Repo::new();
    for extra in [
        vec!["--pin", "private.txt"],
        vec!["--resource", "other"],
        vec!["--write", "../other"],
        vec!["--resource", "rule"],
        vec!["--hint", "one=foo", "--hint", "two=bar"],
        vec!["--hint", "one=foo", "--hint", "one=bar"],
        vec!["--context", "src/quota.py"],
    ] {
        r.repair(&extra, 2);
    }
    let mut pool: Value = serde_json::from_str(&r.read("pool.json")).unwrap();
    pool["resources"]["rule"]["units"] = json!(3);
    r.write("pool.json", &pool.to_string());
    r.repair(&[], 2);
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn missing_pin_is_named_before_checking_and_recovers_when_restored() {
    let r = Repo::new();
    let expected = r.read("expected.txt");
    fs::remove_file(r.root().join("expected.txt")).unwrap();
    let refused = r.repair(&[], 2);
    let error = refused["error"].as_str().unwrap();
    assert!(
        error.contains("missing repair pin")
            && error.contains("expected.txt")
            && error.contains("restore the file or correct --pin"),
        "{error}"
    );
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
    r.write("expected.txt", &expected);
    assert_eq!(r.repair(&[], 0)["state"], "finding");
}

#[test]
fn one_refusal_names_all_missing_repair_pins() {
    let r = Repo::new();
    let files: Vec<_> = (0..12).map(|i| format!("missing-{i:02}.txt")).collect();
    let mut args = Vec::new();
    for file in &files {
        args.extend(["--pin", file.as_str()]);
    }
    args.extend(["--pin", files[0].as_str()]);
    let refused = r.repair(&args, 2);
    let error = refused["error"].as_str().unwrap();
    let named = files
        .iter()
        .filter(|file| error.matches(file.as_str()).count() == 1)
        .count();
    assert_eq!(named, files.len(), "{error}");
    assert_eq!(
        error.matches("restore the files or correct --pin").count(),
        1,
        "{error}"
    );
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn invalid_existing_pin_before_missing_pins_still_reports_all_missing_pins() {
    let r = Repo::new();
    let outside = r.0.path().join("outside.txt");
    fs::write(&outside, "PRIVATE_OUTSIDE").unwrap();
    for invalid in ["src", "private.txt", "pool.json", "../outside.txt"] {
        let refused = r.repair(
            &[
                "--pin",
                invalid,
                "--pin",
                "missing-b.txt",
                "--pin",
                "missing-a.txt",
            ],
            2,
        );
        let error = refused["error"].as_str().unwrap();
        for missing in ["missing-a.txt", "missing-b.txt"] {
            assert_eq!(error.matches(missing).count(), 1, "{invalid}: {error}");
        }
        assert_eq!(
            error.matches("restore the files or correct --pin").count(),
            1,
            "{invalid}: {error}"
        );
    }
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn repeated_repairs_read_no_other_jobs_and_run_no_checks() {
    let r = Repo::new();
    let plan = r.repair(&[], 0);
    let job = plan["job"].as_str().unwrap();
    let submit = ["--submit", job];
    assert_eq!(r.repair(&submit, 0)["state"], "queued");
    let mut args = vec![
        "repair",
        "--root",
        "repo in space",
        "--write",
        "src/handoff.py",
        "--context",
        "src/quota.py",
        "--pin",
        "check script.py",
        "--pin",
        "expected.txt",
        "--failure-line",
        "PRIVATE_FAILURE",
        "--resource",
        "rule",
        "--budget",
        "2",
        "--goal",
        "Another repair",
        "--",
        PYTHON,
        "-I",
        "-S",
        "check script.py",
        "two words",
        "--no-shell",
        "$HOME",
    ];
    let other = r.call(&args, 0);
    let other = other["job"].as_str().unwrap();
    args.splice(1..1, ["--submit", other]);
    assert_eq!(r.call(&args, 0)["state"], "queued");
    let previewed = r.repair(&[], 0);
    let submitted = r.repair(&submit, 0);
    for report in [&previewed, &submitted] {
        assert_eq!(report["state"], "duplicate");
        assert_eq!(report["job"], job);
        assert_eq!(report["status"], "queued");
        assert_eq!(report["granted_units"], 2);
    }
    // Any scan of the whole queue now fails on the other job's missing grant.
    let mut removed = 0;
    let mut dirs = vec![r.root().join(".spool")];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.ends_with("grant.json")
                && fs::read_to_string(&path).unwrap().contains(other)
            {
                fs::remove_file(path).unwrap();
                removed += 1;
            }
        }
    }
    assert_eq!(removed, 1);
    let checks = r.read("count").lines().count();
    for _ in 0..3 {
        assert_eq!(r.repair(&[], 0), previewed);
        assert_eq!(r.repair(&submit, 0), submitted);
    }
    assert_eq!(r.read("count").lines().count(), checks);
}

#[test]
#[cfg(unix)]
fn known_repair_after_a_dead_stopped_consumer_reads_no_other_jobs() {
    let r = Repo::new();
    let root_line = "root = pathlib.Path(__file__).parent\n";
    let wait = "import time\nif (root / 'slow').exists():\n    (root / 'started').touch()\n    while (root / 'slow').exists():\n        time.sleep(0.05)\n";
    let script = r.read("check script.py");
    r.write(
        "check script.py",
        &script.replace(root_line, &format!("{root_line}{wait}")),
    );
    let plan = r.repair(&[], 0);
    let job = plan["job"].as_str().unwrap();
    let submit = ["--submit", job];
    assert_eq!(r.repair(&submit, 0)["state"], "queued");
    let mut args = vec![
        "repair",
        "--root",
        "repo in space",
        "--write",
        "src/handoff.py",
        "--context",
        "src/quota.py",
        "--pin",
        "check script.py",
        "--pin",
        "expected.txt",
        "--failure-line",
        "PRIVATE_FAILURE",
        "--resource",
        "rule",
        "--budget",
        "2",
        "--goal",
        "Another repair",
        "--",
        PYTHON,
        "-I",
        "-S",
        "check script.py",
        "two words",
        "--no-shell",
        "$HOME",
    ];
    let other = r.call(&args, 0);
    let other = other["job"].as_str().unwrap();
    args.splice(1..1, ["--submit", other]);
    assert_eq!(r.call(&args, 0)["state"], "queued");
    r.write("slow", "");
    let mut consumer = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(&r.0)
        .args([
            "--pool",
            "repo in space/pool.json",
            "queue",
            "work",
            "--live",
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    for _ in 0..600 {
        if r.root().join("started").exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let started = r.root().join("started").exists();
    if started {
        r.call(&["stop"], 0);
        let again = r.repair(&submit, 0);
        assert_eq!(again["state"], "duplicate");
        assert_eq!(again["job"], job);
        assert_eq!(again["granted_units"], 2);
    }
    consumer.kill().unwrap();
    consumer.wait().unwrap();
    fs::remove_file(r.root().join("slow")).unwrap();
    assert!(started);
    let mut removed = 0;
    let mut dirs = vec![r.root().join(".spool")];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.ends_with("grant.json")
                && fs::read_to_string(&path).unwrap().contains(other)
            {
                fs::remove_file(path).unwrap();
                removed += 1;
            }
        }
    }
    assert_eq!(removed, 1);
    let again = r.repair(&submit, 0);
    assert_eq!(again["state"], "duplicate");
    assert_eq!(again["job"], job);
    assert_eq!(again["granted_units"], 2);
}

#[test]
fn new_repair_preview_reads_no_other_jobs() {
    let r = Repo::new();
    let plan = r.repair(&[], 0);
    let job = plan["job"].as_str().unwrap();
    assert_eq!(r.repair(&["--submit", job], 0)["state"], "queued");
    // Any scan of the whole queue now fails on this job's missing grant.
    let mut removed = 0;
    let mut dirs = vec![r.root().join(".spool")];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.ends_with("grant.json") {
                fs::remove_file(path).unwrap();
                removed += 1;
            }
        }
    }
    assert_eq!(removed, 1);
    let checks = r.read("count").lines().count();
    let refused = r.repair(&[], 2);
    let error = refused["error"].as_str().unwrap();
    assert!(
        error.contains("grant.json") && error.contains(job),
        "{error}"
    );
    assert_eq!(r.read("count").lines().count(), checks);
    let fresh = r.repair(&["--family", "alternate"], 0);
    assert_eq!(fresh["state"], "finding");
    assert_ne!(fresh["job"], job);
    assert_eq!(fresh["diagnostics"], json!(["check"]));
    assert_eq!(fresh["granted_units"], 0);
    assert_eq!(r.read("count").lines().count(), checks + 2);
}

#[test]
fn reordered_repair_files_reuse_the_submitted_job() {
    for flag in ["--write", "--context"] {
        let r = Repo::new();
        r.write("notes.txt", "notes\n");
        let plan = r.repair(&[flag, "src/handoff.py", flag, "notes.txt"], 0);
        assert_eq!(plan["state"], "finding");
        let job = plan["job"].as_str().unwrap();
        let submit = [flag, "src/handoff.py", flag, "notes.txt", "--submit", job];
        assert_eq!(r.repair(&submit, 0)["state"], "queued");
        let checks = r.read("count").lines().count();
        let swapped = r.repair(&[flag, "notes.txt", flag, "src/handoff.py"], 0);
        assert_eq!(swapped["state"], "duplicate", "{flag}");
        assert_eq!(swapped["job"], job);
        assert_eq!(r.read("count").lines().count(), checks);
    }
}

#[test]
fn paused_and_overlapping_work_do_not_issue_a_new_grant() {
    let r = Repo::new();
    let a = r.repair(&[], 0);
    let b = r.repair(&["--family", "alternate", "--write", "src/handoff.py"], 0);
    let submit = ["--submit", a["job"].as_str().unwrap()];
    r.call(&["pause"], 0);
    assert_eq!(r.repair(&submit, 0)["state"], "paused");
    r.call(&["resume"], 0);
    assert_eq!(r.repair(&submit, 0)["state"], "queued");
    let blocked = r.repair(
        &[
            "--family",
            "alternate",
            "--write",
            "src/handoff.py",
            "--submit",
            b["job"].as_str().unwrap(),
        ],
        0,
    );
    assert_eq!(blocked["state"], "active");
    assert_eq!(blocked["granted_units"], 0);
    assert_eq!(r.call(&["status"], 0)["counts"], json!({"queued":1}));
}

#[test]
fn smaller_repair_names_the_job_that_holds_its_files() {
    let r = Repo::new();
    let wide = r.repair(&["--write", "src/handoff.py"], 0);
    let small = r.repair(&[], 0);
    let wide_job = wide["job"].as_str().unwrap();
    let small_job = small["job"].as_str().unwrap();
    let queued = r.repair(&["--write", "src/handoff.py", "--submit", wide_job], 0);
    assert_eq!(queued["state"], "queued");
    let blocked = r.repair(&["--submit", small_job], 0);
    assert_eq!(blocked["state"], "active");
    assert_eq!(blocked["granted_units"], 0);
    let blockers = blocked["blocked_by"].as_array().unwrap();
    assert_eq!(blockers.len(), 1);
    assert_eq!(blockers[0]["job"], wide_job);
    assert_eq!(blockers[0]["status"], "queued");
}

#[test]
fn low_repair_budget_names_the_minimum_required_budget() {
    let r = Repo::new();
    let mut pool: Value = serde_json::from_str(&r.read("pool.json")).unwrap();
    pool["resources"]["rule"]["units"] = json!(3);
    r.write("pool.json", &pool.to_string());
    let refused = r.repair(&[], 2);
    let error = refused["error"].as_str().unwrap();
    assert!(error.contains("raise --budget to at least 3"), "{error}");
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn unpinned_verifier_file_argument_is_refused_before_checking() {
    let r = Repo::new();
    r.write("two words", "loose\n");
    r.write("count", "");
    let refused = r.repair(&[], 2);
    let error = refused["error"].as_str().unwrap();
    assert!(
        error.contains("--pin") && error.contains("two words"),
        "{error}"
    );
    assert_eq!(r.read("count").lines().count(), 0);
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn dashed_worker_file_verifier_argument_is_not_reparsed_as_an_option() {
    let r = Repo::new();
    r.write("-data.txt", "data\n");
    r.write(
        "check script.py",
        "import sys\nsys.exit(0 if sys.argv[1:] == ['./-data.txt'] else 2)\n",
    );
    let report = r.call(
        &[
            "repair",
            "--root",
            "repo in space",
            "--write",
            "src/quota.py",
            "--context=-data.txt",
            "--pin",
            "check script.py",
            "--failure-line",
            "FAIL",
            "--resource",
            "rule",
            "--budget",
            "2",
            "--goal",
            "Fix quota",
            "--",
            PYTHON,
            "-I",
            "-S",
            "check script.py",
            "./-data.txt",
        ],
        0,
    );
    assert_eq!(report["state"], "clean");
    assert!(!r.root().join(".spool").exists());
}

#[test]
#[cfg(unix)]
fn cyclic_verifier_argument_is_named_before_checking() {
    let r = Repo::new();
    std::os::unix::fs::symlink("loop-arg", r.root().join("loop-arg")).unwrap();
    let refused = r.call(
        &[
            "repair",
            "--root",
            "repo in space",
            "--write",
            "src/quota.py",
            "--pin",
            "check script.py",
            "--failure-line",
            "PRIVATE_FAILURE",
            "--resource",
            "rule",
            "--budget",
            "2",
            "--goal",
            "Fix quota",
            "--",
            PYTHON,
            "-I",
            "-S",
            "check script.py",
            "loop-arg",
        ],
        2,
    );
    let error = refused["error"].as_str().unwrap();
    assert!(
        error.contains("invalid repair verifier argument") && error.contains("loop-arg"),
        "{error}"
    );
    assert!(!r.root().join("count").exists());
}

#[test]
#[cfg(unix)]
fn non_file_verifier_arguments_reach_the_checker() {
    let r = Repo::new();
    r.write(
        "check script.py",
        "import pathlib, sys\nif len(sys.argv) != 2 or sys.argv[1] not in ('x' * 256, 'private.txt/child'):\n    sys.exit(2)\nwith (pathlib.Path(__file__).parent / 'count').open('a') as log:\n    print('check', file=log)\n",
    );
    let long = "x".repeat(256);
    for arg in [long.as_str(), "private.txt/child"] {
        let report = r.call(
            &[
                "repair",
                "--root",
                "repo in space",
                "--write",
                "src/quota.py",
                "--pin",
                "check script.py",
                "--failure-line",
                "FAIL",
                "--resource",
                "rule",
                "--budget",
                "2",
                "--goal",
                "Fix quota",
                "--",
                PYTHON,
                "-I",
                "-S",
                "check script.py",
                arg,
            ],
            0,
        );
        assert_eq!(report["state"], "clean");
    }
    assert_eq!(r.read("count").lines().count(), 2);
}

#[test]
fn one_refusal_names_all_unpinned_verifier_files() {
    let r = Repo::new();
    let files: Vec<_> = (0..12).map(|i| format!("data-{i:02}.txt")).collect();
    let mut args = vec![
        "repair",
        "--root",
        "repo in space",
        "--write",
        "src/quota.py",
        "--pin",
        "check script.py",
        "--failure-line",
        "FAIL",
        "--resource",
        "rule",
        "--budget",
        "2",
        "--goal",
        "Fix quota",
        "--",
        PYTHON,
        "-I",
        "-S",
        "check script.py",
    ];
    for file in &files {
        r.write(file, "data\n");
        args.push(file.as_str());
    }
    args.push(&files[0]);
    let refused = r.call(&args, 2);
    let error = refused["error"].as_str().unwrap();
    assert!(error.contains("--pin"), "{error}");
    let named = files
        .iter()
        .filter(|file| error.matches(file.as_str()).count() == 1)
        .count();
    assert_eq!(named, 12, "{error}");
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn invalid_repair_pin_explains_how_to_recover() {
    let r = Repo::new();
    let refused = r.repair(&["--pin", "private.txt/child"], 2);
    let error = refused["error"].as_str().unwrap();
    assert!(
        error.contains("private.txt/child") && error.contains("restore the file or correct --pin"),
        "{error}"
    );
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn one_refusal_names_all_duplicate_repair_pins() {
    let r = Repo::new();
    let files: Vec<_> = (0..12).map(|i| format!("pin-{i:02}.txt")).collect();
    let mut args = Vec::new();
    for file in &files {
        r.write(file, "data\n");
        args.extend(["--pin", file.as_str(), "--pin", file.as_str()]);
    }
    args.extend(["--pin", files[0].as_str()]);
    r.write("count", "");
    let refused = r.repair(&args, 2);
    let error = refused["error"].as_str().unwrap();
    let named = files
        .iter()
        .filter(|file| error.matches(file.as_str()).count() == 1)
        .count();
    assert_eq!(named, files.len(), "{error}");
    assert_eq!(error.matches("list each pin once").count(), 1, "{error}");
    assert_eq!(r.read("count").lines().count(), 0);
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn conflicting_repair_pin_is_named_before_checking() {
    let r = Repo::new();
    // One is already a worker file, the other is already pinned.
    for pin in ["private.txt", "expected.txt"] {
        let refused = r.repair(&["--pin", pin], 2);
        let error = refused["error"].as_str().unwrap();
        assert!(error.contains(pin), "{error}");
    }
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn one_refusal_names_all_conflicting_repair_pins() {
    let r = Repo::new();
    let files: Vec<_> = (0..12).map(|i| format!("conflict-{i:02}.txt")).collect();
    let mut args = Vec::new();
    for (index, file) in files.iter().enumerate() {
        r.write(file, "data\n");
        let flag = if index % 2 == 0 {
            "--write"
        } else {
            "--context"
        };
        args.extend([flag, file.as_str(), "--pin", file.as_str()]);
    }
    args.extend(["--pin", files[0].as_str()]);
    let refused = r.repair(&args, 2);
    let error = refused["error"].as_str().unwrap();
    assert!(
        error.contains("keep checker pins separate from worker files"),
        "{error}"
    );
    let named = files
        .iter()
        .filter(|file| error.matches(file.as_str()).count() == 1)
        .count();
    assert_eq!(named, files.len(), "{error}");
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn conflicting_pins_are_reported_before_later_invalid_pins() {
    let r = Repo::new();
    let outside = r.0.path().join("outside.txt");
    fs::write(&outside, "PRIVATE_OUTSIDE").unwrap();
    for invalid in ["src", "pool.json", "../outside.txt", "private.txt/child"] {
        let refused = r.repair(
            &[
                "--pin",
                "private.txt",
                "--pin",
                invalid,
                "--pin",
                "src/quota.py",
            ],
            2,
        );
        let error = refused["error"].as_str().unwrap();
        assert!(
            error.contains("keep checker pins separate from worker files"),
            "{error}"
        );
        for pin in ["private.txt", "src/quota.py"] {
            assert_eq!(error.matches(pin).count(), 1, "{invalid}: {error}");
        }
    }
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn invalid_pin_before_conflicting_pins_still_reports_all_conflicting_pins() {
    let r = Repo::new();
    let outside = r.0.path().join("outside.txt");
    fs::write(&outside, "PRIVATE_OUTSIDE").unwrap();
    for invalid in ["src", "pool.json", "../outside.txt", "private.txt/child"] {
        let refused = r.repair(
            &[
                "--pin",
                invalid,
                "--pin",
                "private.txt",
                "--pin",
                "src/quota.py",
            ],
            2,
        );
        let error = refused["error"].as_str().unwrap();
        assert!(
            error.contains("keep checker pins separate from worker files"),
            "{invalid}: {error}"
        );
        for pin in ["private.txt", "src/quota.py"] {
            assert_eq!(error.matches(pin).count(), 1, "{invalid}: {error}");
        }
    }
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn one_refusal_names_all_invalid_existing_repair_pins() {
    let r = Repo::new();
    let dirs: Vec<_> = (0..12).map(|i| format!("invalid-pin-{i:02}")).collect();
    let mut args = Vec::new();
    for dir in &dirs {
        fs::create_dir(r.root().join(dir)).unwrap();
        args.extend(["--pin", dir.as_str()]);
    }
    args.extend(["--pin", dirs[0].as_str()]);
    let refused = r.repair(&args, 2);
    let error = refused["error"].as_str().unwrap();
    assert_eq!(
        dirs.iter()
            .filter(|dir| error.matches(dir.as_str()).count() == 1)
            .count(),
        12,
        "{error}"
    );
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
#[cfg(unix)]
fn worker_file_linked_to_a_pin_is_refused_before_checking() {
    use std::os::unix::fs::symlink;
    let r = Repo::new();
    symlink("expected.txt", r.root().join("notes.txt")).unwrap();
    symlink(".", r.root().join("alias")).unwrap();
    fs::hard_link(r.root().join("expected.txt"), r.root().join("linked.txt")).unwrap();
    for extra in [
        ["--context", "notes.txt"],
        ["--write", "alias/expected.txt"],
        ["--context", "linked.txt"],
    ] {
        let refused = r.repair(&extra, 2);
        let error = refused["error"].as_str().unwrap();
        assert!(
            error.contains("keep checker pins separate") && error.contains("expected.txt"),
            "{error}"
        );
    }
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
#[cfg(unix)]
fn context_file_linked_to_a_writable_file_is_refused_before_checking() {
    let r = Repo::new();
    fs::hard_link(r.root().join("src/quota.py"), r.root().join("linked.txt")).unwrap();
    let refused = r.repair(&["--context", "linked.txt"], 2);
    let error = refused["error"].as_str().unwrap();
    assert!(
        error.contains("--write") && error.contains("--context") && error.contains("linked.txt"),
        "{error}"
    );
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
#[cfg(unix)]
fn duplicate_repair_file_hard_links_are_refused_before_checking() {
    let r = Repo::new();
    fs::hard_link(
        r.root().join("src/quota.py"),
        r.root().join("zz-write-link.txt"),
    )
    .unwrap();
    fs::hard_link(
        r.root().join("private.txt"),
        r.root().join("zz-context-link.txt"),
    )
    .unwrap();
    r.write("count", "");
    for (flag, path) in [
        ("--write", "zz-write-link.txt"),
        ("--context", "zz-context-link.txt"),
    ] {
        let refused = r.repair(&[flag, path], 2);
        let error = refused["error"].as_str().unwrap();
        assert!(
            error.contains(flag) && error.contains(path),
            "{flag} {path}: {error}"
        );
    }
    assert_eq!(r.read("count").lines().count(), 0);
    assert!(!r.root().join(".spool").exists());
}

#[test]
#[cfg(unix)]
fn context_file_hard_linked_outside_root_is_refused_before_checking() {
    let r = Repo::new();
    let outside = r.0.path().join("outside.txt");
    fs::write(&outside, "PRIVATE_OUTSIDE").unwrap();
    fs::hard_link(&outside, r.root().join("notes.txt")).unwrap();
    let refused = r.repair(&["--context", "notes.txt"], 2);
    let error = refused["error"].as_str().unwrap();
    assert!(
        error.contains("notes.txt") && error.contains("hard links"),
        "{error}"
    );
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
#[cfg(unix)]
fn writable_file_with_another_hard_link_is_refused_before_checking() {
    let r = Repo::new();
    fs::hard_link(r.root().join("src/quota.py"), r.root().join("alias.txt")).unwrap();
    let refused = r.repair(&[], 2);
    let error = refused["error"].as_str().unwrap();
    assert!(
        error.contains("src/quota.py")
            && error.contains("hard links")
            && error.contains("replace it with an independent copy"),
        "{error}"
    );
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn one_refusal_names_all_duplicate_repair_hints() {
    let r = Repo::new();
    let ids: Vec<_> = (0..12).map(|i| format!("hint-{i:02}")).collect();
    let hints: Vec<_> = ids.iter().map(|id| format!("{id}=PRIVATE_TEXT")).collect();
    let mut args = Vec::new();
    for hint in &hints {
        args.extend(["--hint", hint.as_str(), "--hint", hint.as_str()]);
    }
    args.extend(["--hint", hints[0].as_str()]);
    let refused = r.repair(&args, 2);
    let error = refused["error"].as_str().unwrap();
    let named = ids
        .iter()
        .filter(|id| error.matches(id.as_str()).count() == 1)
        .count();
    assert_eq!(named, ids.len(), "{error}");
    assert_eq!(error.matches("use each --hint ID once").count(), 1);
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn duplicate_repair_hint_is_named_before_checking() {
    let r = Repo::new();
    let hints = ["--hint", "tuple-assert=foo", "--hint", "tuple-assert=bar"];
    let refused = r.repair(&hints, 2);
    let error = refused["error"].as_str().unwrap();
    assert!(
        error.contains("tuple-assert") && error.contains("use each --hint ID once"),
        "{error}"
    );
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn one_refusal_names_all_unknown_repair_resources() {
    let r = Repo::new();
    let ids: Vec<_> = (0..12).map(|i| format!("ghost-{i:02}")).collect();
    let mut resources = ids.join(",");
    resources.push_str(",ghost-00");
    let refused = r.repair(&["--resource", &resources], 2);
    let error = refused["error"].as_str().unwrap();
    let named = ids
        .iter()
        .filter(|id| error.matches(id.as_str()).count() == 1)
        .count();
    assert_eq!(named, 12, "{error}");
    assert_eq!(error.matches("choose an enabled resource").count(), 1);
    assert!(error.contains("rule"), "{error}");
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn disabled_resource_before_unknown_resources_still_reports_unknown_resources() {
    let r = Repo::new();
    let mut pool: Value = serde_json::from_str(&r.read("pool.json")).unwrap();
    let mut off = pool["resources"]["rule"].clone();
    off["disabled"] = json!(true);
    pool["resources"]["alpha"] = off;
    r.write("pool.json", &pool.to_string());
    let refused = r.repair(&["--resource", "alpha,ghost-b,ghost-a"], 2);
    let error = refused["error"].as_str().unwrap();
    assert!(error.contains("unknown repair resources"), "{error}");
    for id in ["ghost-a", "ghost-b"] {
        assert_eq!(error.matches(id).count(), 1, "{error}");
    }
    assert!(
        error.contains("choose an enabled resource: rule"),
        "{error}"
    );
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn one_refusal_names_all_disabled_repair_resources() {
    let r = Repo::new();
    let mut pool: Value = serde_json::from_str(&r.read("pool.json")).unwrap();
    let mut off = pool["resources"]["rule"].clone();
    off["disabled"] = json!(true);
    let ids: Vec<_> = (0..12).map(|i| format!("off-{i:02}")).collect();
    for id in &ids {
        pool["resources"][id.as_str()] = off.clone();
    }
    r.write("pool.json", &pool.to_string());
    let mut resources = ids.join(",");
    resources.push_str(",off-00");
    let refused = r.repair(&["--resource", &resources], 2);
    let error = refused["error"].as_str().unwrap();
    let named = ids
        .iter()
        .filter(|id| error.matches(id.as_str()).count() == 1)
        .count();
    assert_eq!(named, 12, "{error}");
    assert_eq!(
        error
            .matches("enable them in the pool or choose: rule")
            .count(),
        1,
        "{error}"
    );
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn one_refusal_names_all_duplicate_repair_resources() {
    let r = Repo::new();
    let mut pool: Value = serde_json::from_str(&r.read("pool.json")).unwrap();
    pool["resources"]["backup"] = pool["resources"]["rule"].clone();
    r.write("pool.json", &pool.to_string());
    let refused = r.repair(
        &["--resource", "backup,rule,backup", "--resource", "rule"],
        2,
    );
    let error = refused["error"].as_str().unwrap();
    for id in ["backup", "rule"] {
        assert_eq!(error.matches(id).count(), 1, "{error}");
    }
    assert_eq!(error.matches("list each resource once").count(), 1);
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn bad_repair_resource_is_named_before_checking() {
    let r = Repo::new();
    let unknown = r.repair(&["--resource", "ghost"], 2);
    let error = unknown["error"].as_str().unwrap();
    assert!(error.contains("ghost"), "{error}");
    let duplicate = r.repair(&["--resource", "rule"], 2);
    let error = duplicate["error"].as_str().unwrap();
    assert!(
        error.contains("rule") && error.contains("list each resource once"),
        "{error}"
    );
    let mut pool: Value = serde_json::from_str(&r.read("pool.json")).unwrap();
    pool["resources"]["rule"]["disabled"] = json!(true);
    r.write("pool.json", &pool.to_string());
    let disabled = r.repair(&[], 2);
    let error = disabled["error"].as_str().unwrap();
    assert!(
        error.contains("disabled") && error.contains("rule"),
        "{error}"
    );
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn missing_repair_file_explains_how_to_recover() {
    let r = Repo::new();
    let original = r.read("private.txt");
    fs::remove_file(r.root().join("private.txt")).unwrap();
    let refused = r.repair(&[], 2);
    let error = refused["error"].as_str().unwrap();
    assert!(
        error.contains("private.txt")
            && error.contains("restore the file or correct --write or --context"),
        "{error}"
    );
    assert!(!r.root().join("count").exists());
    r.write("private.txt", &original);
    assert_eq!(r.repair(&[], 0)["state"], "finding");
}

#[test]
fn one_refusal_names_all_missing_repair_files() {
    let r = Repo::new();
    let files: Vec<_> = (0..12).map(|i| format!("missing-{i:02}.txt")).collect();
    let mut args = Vec::new();
    for (index, file) in files.iter().enumerate() {
        let flag = if index % 2 == 0 {
            "--write"
        } else {
            "--context"
        };
        args.extend([flag, file.as_str()]);
    }
    args.extend(["--context", files[0].as_str()]);
    let refused = r.repair(&args, 2);
    let error = refused["error"].as_str().unwrap();
    let named = files
        .iter()
        .filter(|file| error.matches(file.as_str()).count() == 1)
        .count();
    assert_eq!(named, files.len(), "{error}");
    assert_eq!(
        error
            .matches("restore the files or correct --write or --context")
            .count(),
        1,
        "{error}"
    );
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn one_refusal_names_all_invalid_existing_repair_files() {
    let r = Repo::new();
    let dirs: Vec<_> = (0..12).map(|i| format!("invalid-{i:02}")).collect();
    let mut args = Vec::new();
    for dir in &dirs {
        fs::create_dir(r.root().join(dir)).unwrap();
        args.extend(["--context", dir.as_str()]);
    }
    args.extend(["--write", dirs[0].as_str(), "--context", dirs[0].as_str()]);
    let refused = r.repair(&args, 2);
    let error = refused["error"].as_str().unwrap();
    assert_eq!(
        dirs.iter()
            .filter(|dir| error.matches(dir.as_str()).count() == 1)
            .count(),
        12,
        "{error}"
    );
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn invalid_existing_file_before_missing_files_still_reports_all_missing_files() {
    let r = Repo::new();
    let outside = r.0.path().join("outside.txt");
    fs::write(&outside, "PRIVATE_OUTSIDE").unwrap();
    for flag in ["--write", "--context"] {
        for invalid in ["src", "pool.json", "../outside.txt"] {
            let refused = r.repair(
                &[
                    flag,
                    invalid,
                    flag,
                    "missing-b.txt",
                    "--context",
                    "missing-a.txt",
                ],
                2,
            );
            let error = refused["error"].as_str().unwrap();
            for missing in ["missing-a.txt", "missing-b.txt"] {
                assert_eq!(
                    error.matches(missing).count(),
                    1,
                    "{flag} {invalid}: {error}"
                );
            }
            assert_eq!(
                error
                    .matches("restore the files or correct --write or --context")
                    .count(),
                1,
                "{flag} {invalid}: {error}"
            );
        }
    }
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn missing_repair_root_is_named_before_checking() {
    let r = Repo::new();
    let refused = r.call(
        &[
            "repair",
            "--root",
            "missing root",
            "--write",
            "src/quota.py",
            "--pin",
            "expected.txt",
            "--failure-line",
            "FAIL",
            "--resource",
            "rule",
            "--budget",
            "2",
            "--goal",
            "Fix quota",
            "--",
            PYTHON,
            "-I",
            "-S",
            "check script.py",
        ],
        2,
    );
    let error = refused["error"].as_str().unwrap();
    assert!(
        error.contains("missing root") && error.contains("restore the directory or correct --root"),
        "{error}"
    );
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn stale_submit_tells_caller_to_preview_again() {
    let r = Repo::new();
    let refused = r.repair(&["--submit", "find-stale"], 2);
    let error = refused["error"].as_str().unwrap();
    assert!(
        error.contains("changed since preview") && error.contains("without --submit"),
        "{error}"
    );
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn source_edited_during_preview_says_nothing_was_queued() {
    let r = Repo::new();
    r.write(
        "check script.py",
        r#"
import pathlib, sys
root = pathlib.Path(__file__).parent
mark = root / "mark"
print("PRIVATE_FAILURE")
if mark.exists():
    (root / "src/quota.py").write_text("changed during checking\n")
else:
    mark.touch()
sys.exit(1)
"#,
    );
    let refused = r.repair(&[], 2);
    let error = refused["error"].as_str().unwrap();
    assert!(error.contains("during preview, nothing queued"), "{error}");
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn repair_pin_outside_root_is_refused_before_checking() {
    let r = Repo::new();
    let outside = r.0.path().join("outside.txt");
    fs::write(&outside, "PRIVATE_OUTSIDE").unwrap();
    for pin in ["../outside.txt", outside.to_str().unwrap()] {
        let refused = r.repair(&["--pin", pin], 2);
        let error = refused["error"].as_str().unwrap();
        assert!(
            error.contains("inside the repair root") && error.contains(&format!("{pin:?}")),
            "{error}"
        );
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, r.root().join("escape.txt")).unwrap();
        let refused = r.repair(&["--pin", "escape.txt"], 2);
        let error = refused["error"].as_str().unwrap();
        assert!(
            error.contains("inside the repair root") && error.contains("escape.txt"),
            "{error}"
        );
    }
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
#[cfg(unix)]
fn literal_backslash_cannot_redirect_a_repair_to_another_file() {
    let r = Repo::new();
    let name = r"src\handoff.py";
    r.write(name, "unrelated file\n");
    for flag in ["--write", "--context"] {
        let refused = r.repair(&[flag, name], 2);
        let error = refused["error"].as_str().unwrap();
        assert!(error.contains("backslash"), "{flag}: {error}");
    }
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn resolved_source_paths_fund_one_repair_of_a_file() {
    let r = Repo::new();
    let plan = r.repair(&[], 0);
    let job = plan["job"].as_str().unwrap();
    assert_eq!(r.repair(&["--submit", job], 0)["state"], "queued");
    let checks = r.read("count").lines().count();
    let same = r.call(
        &[
            "repair",
            "--root",
            "repo in space",
            "--write",
            "./src/quota.py",
            "--context",
            "src/../private.txt",
            "--pin",
            "check script.py",
            "--pin",
            "expected.txt",
            "--failure-line",
            "PRIVATE_FAILURE",
            "--resource",
            "rule",
            "--budget",
            "2",
            "--goal",
            "PRIVATE_GOAL",
            "--",
            PYTHON,
            "-I",
            "-S",
            "check script.py",
            "two words",
            "--no-shell",
            "$HOME",
        ],
        0,
    );
    assert_eq!(same["state"], "duplicate");
    assert_eq!(same["job"], job);
    assert_eq!(same["status"], "queued");
    assert_eq!(same["granted_units"], 2);
    assert_eq!(same["files"], json!(["src/quota.py", "private.txt"]));
    assert_eq!(same["writable"], json!(["src/quota.py"]));
    assert_eq!(r.read("count").lines().count(), checks);
    let mut args = vec![
        "repair",
        "--root",
        "repo in space",
        "--family",
        "alternate",
        "--write",
        "./src/quota.py",
        "--context",
        "private.txt",
        "--pin",
        "check script.py",
        "--pin",
        "expected.txt",
        "--failure-line",
        "PRIVATE_FAILURE",
        "--resource",
        "rule",
        "--budget",
        "2",
        "--goal",
        "PRIVATE_GOAL",
        "--",
        PYTHON,
        "-I",
        "-S",
        "check script.py",
        "two words",
        "--no-shell",
        "$HOME",
    ];
    let other = r.call(&args, 0);
    assert_eq!(other["state"], "finding");
    let other_job = other["job"].as_str().unwrap().to_owned();
    assert_ne!(other_job, job);
    args.splice(1..1, ["--submit", other_job.as_str()]);
    let blocked = r.call(&args, 0);
    assert_eq!(blocked["state"], "active");
    assert_eq!(blocked["granted_units"], 0);
    assert_eq!(r.call(&["status"], 0)["counts"], json!({"queued": 1}));
}

#[test]
fn paused_repair_submit_reads_no_other_jobs_and_runs_no_checks() {
    let r = Repo::new();
    let plan = r.repair(&[], 0);
    let job = plan["job"].as_str().unwrap();
    assert_eq!(r.repair(&["--submit", job], 0)["state"], "queued");
    // Any scan of the whole queue now fails on this job's missing grant.
    let mut removed = 0;
    let mut dirs = vec![r.root().join(".spool")];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.ends_with("grant.json") {
                fs::remove_file(path).unwrap();
                removed += 1;
            }
        }
    }
    assert_eq!(removed, 1);
    let fresh = r.repair(&["--family", "alternate"], 0);
    assert_eq!(fresh["state"], "finding");
    let other = fresh["job"].as_str().unwrap();
    r.call(&["pause"], 0);
    let checks = r.read("count").lines().count();
    let paused = r.repair(&["--family", "alternate", "--submit", other], 0);
    assert_eq!(paused["state"], "paused");
    assert_eq!(paused["job"], other);
    assert!(
        paused["next"]
            .as_str()
            .unwrap()
            .contains("resume the queue, then retry --submit")
    );
    assert_eq!(paused["granted_units"], 0);
    assert_eq!(r.read("count").lines().count(), checks);
}

#[test]
fn pausing_during_a_submit_check_names_the_job_and_retry_step() {
    let r = Repo::new();
    let root_line = "root = pathlib.Path(__file__).parent\n";
    let wait = "import time\nif (root / 'slow').exists():\n    (root / 'started').touch()\n    while (root / 'slow').exists():\n        time.sleep(0.05)\n";
    let script = r.read("check script.py");
    r.write(
        "check script.py",
        &script.replace(root_line, &format!("{root_line}{wait}")),
    );
    let plan = r.repair(&[], 0);
    let job = plan["job"].as_str().unwrap();
    let submit = ["--submit", job];
    r.write("slow", "");
    let paused = std::thread::scope(|s| {
        let submitted = s.spawn(|| r.repair(&submit, 0));
        for _ in 0..600 {
            if r.root().join("started").exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        r.call(&["pause"], 0);
        fs::remove_file(r.root().join("slow")).unwrap();
        submitted.join().unwrap()
    });
    assert!(r.root().join("started").exists());
    assert_eq!(paused["state"], "paused");
    assert_eq!(paused["job"], job);
    assert!(
        paused["next"]
            .as_str()
            .unwrap()
            .contains("resume the queue, then retry --submit")
    );
    assert_eq!(paused["granted_units"], 0);
    r.call(&["resume"], 0);
    assert_eq!(r.repair(&submit, 0)["state"], "queued");
}

#[test]
fn resubmitting_a_queued_repair_while_paused_reports_duplicate() {
    let r = Repo::new();
    let plan = r.repair(&[], 0);
    let job = plan["job"].as_str().unwrap();
    let submit = ["--submit", job];
    assert_eq!(r.repair(&submit, 0)["state"], "queued");
    r.call(&["pause"], 0);
    let checks = r.read("count").lines().count();
    let again = r.repair(&submit, 0);
    assert_eq!(again["state"], "duplicate");
    assert_eq!(again["job"], job);
    assert_eq!(again["status"], "queued");
    assert_eq!(again["granted_units"], 2);
    assert_eq!(r.read("count").lines().count(), checks);
}

#[test]
fn one_refusal_names_all_duplicate_repair_files() {
    let r = Repo::new();
    r.write("notes.txt", "notes\n");
    for (flag, existing) in [("--write", "src/quota.py"), ("--context", "private.txt")] {
        let refused = r.repair(
            &[
                flag,
                existing,
                flag,
                "notes.txt",
                flag,
                "./notes.txt",
                flag,
                existing,
            ],
            2,
        );
        let error = refused["error"].as_str().unwrap();
        assert!(error.contains(flag), "{error}");
        for name in [existing, "notes.txt"] {
            assert_eq!(error.matches(name).count(), 1, "{error}");
        }
        assert_eq!(error.matches("list each").count(), 1, "{error}");
    }
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn one_refusal_names_all_overlapping_repair_files() {
    let r = Repo::new();
    let files: Vec<_> = (0..12).map(|i| format!("shared-{i:02}.txt")).collect();
    let mut args = Vec::new();
    for file in &files {
        r.write(file, "data\n");
        args.extend(["--write", file.as_str(), "--context", file.as_str()]);
    }
    args.extend(["--context", files[0].as_str()]);
    let refused = r.repair(&args, 2);
    let error = refused["error"].as_str().unwrap();
    assert!(
        error.contains("--write") && error.contains("--context"),
        "{error}"
    );
    let named = files
        .iter()
        .filter(|file| error.matches(file.as_str()).count() == 1)
        .count();
    assert_eq!(named, files.len(), "{error}");
    assert_eq!(
        error.matches("remove them from --context").count(),
        1,
        "{error}"
    );
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn duplicate_or_overlapping_repair_files_are_named_before_checking() {
    let r = Repo::new();
    let dup_write = r.repair(&["--write", "./src/quota.py"], 2);
    let error = dup_write["error"].as_str().unwrap();
    assert!(
        error.contains("--write") && error.contains("src/quota.py"),
        "{error}"
    );
    let dup_context = r.repair(&["--context", "./private.txt"], 2);
    let error = dup_context["error"].as_str().unwrap();
    assert!(
        error.contains("--context") && error.contains("private.txt"),
        "{error}"
    );
    let overlap = r.repair(&["--context", "./src/quota.py"], 2);
    let error = overlap["error"].as_str().unwrap();
    assert!(
        error.contains("--write") && error.contains("--context") && error.contains("src/quota.py"),
        "{error}"
    );
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn repair_files_and_pins_inside_queue_directory_are_refused_before_checking() {
    let r = Repo::new();
    let plan = r.repair(&[], 0);
    let job = plan["job"].as_str().unwrap();
    assert_eq!(r.repair(&["--submit", job], 0)["state"], "queued");
    let mut grant = None;
    let mut dirs = vec![r.root().join(".spool")];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.ends_with("grant.json") {
                grant = Some(
                    path.strip_prefix(r.root())
                        .unwrap()
                        .to_str()
                        .unwrap()
                        .replace('\\', "/"),
                );
            }
        }
    }
    let grant = grant.unwrap();
    let checks = r.read("count").lines().count();
    for flag in ["--write", "--context", "--pin"] {
        let refused = r.repair(&[flag, &grant], 2);
        let error = refused["error"].as_str().unwrap();
        assert!(
            error.contains("outside the queue directory") && error.contains(&grant),
            "{flag}: {error}"
        );
    }
    assert_eq!(r.read("count").lines().count(), checks);
}

#[test]
fn non_directory_root_and_directory_repair_paths_are_refused_before_checking() {
    let r = Repo::new();
    let bad_root = r.call(
        &[
            "repair",
            "--root",
            "repo in space/private.txt",
            "--write",
            "src/quota.py",
            "--pin",
            "expected.txt",
            "--failure-line",
            "FAIL",
            "--resource",
            "rule",
            "--budget",
            "2",
            "--goal",
            "Fix quota",
            "--",
            PYTHON,
            "-I",
            "-S",
            "check script.py",
        ],
        2,
    );
    let error = bad_root["error"].as_str().unwrap();
    assert!(
        error.contains("not a directory")
            && error.contains("private.txt")
            && error.contains("correct --root to name a directory"),
        "{error}"
    );
    for flag in ["--write", "--context", "--pin"] {
        let refused = r.repair(&[flag, "src"], 2);
        let error = refused["error"].as_str().unwrap();
        assert!(
            error.contains("not a file")
                && error.contains("\"src\"")
                && error.contains("choose a file instead"),
            "{flag}: {error}"
        );
    }
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn one_refusal_names_all_malformed_repair_hints() {
    let r = Repo::new();
    let hints: Vec<_> = (0..12).map(|i| format!("malformed-{i:02}")).collect();
    let mut args = Vec::new();
    for hint in &hints {
        args.extend(["--hint", hint.as_str()]);
    }
    let refused = r.repair(&args, 2);
    let error = refused["error"].as_str().unwrap();
    assert!(error.contains("expected --hint ID=TEXT"), "{error}");
    assert_eq!(error.matches("<missing =>").count(), 1, "{error}");
    for hint in &hints {
        assert!(!error.contains(hint.as_str()), "{error}");
    }
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn blank_or_malformed_repair_hint_is_refused_before_checking() {
    let r = Repo::new();
    for hint in ["missing-equals", "=missing-id", "missing-text=", "  =  "] {
        let refused = r.repair(&["--hint", hint], 2);
        let error = refused["error"].as_str().unwrap();
        let shown = if hint.starts_with('=') || hint.starts_with(' ') {
            "<blank ID>"
        } else if !hint.contains('=') {
            "<missing =>"
        } else {
            hint
        };
        assert!(
            error.contains("expected --hint ID=TEXT") && error.contains(shown),
            "{hint:?}: {error}"
        );
    }
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn malformed_hint_text_is_not_reported() {
    let r = Repo::new();
    for hint in ["=PRIVATE_SECRET", "PRIVATE_SECRET"] {
        let refused = r.repair(&["--hint", hint], 2);
        let error = refused["error"].as_str().unwrap();
        assert!(error.contains("expected --hint ID=TEXT"), "{error}");
        assert!(!error.contains("PRIVATE_SECRET"));
    }
    assert!(!r.root().join("count").exists());
}

#[test]
fn blank_repair_goal_or_family_is_refused_before_checking() {
    let r = Repo::new();
    for goal in ["", "   "] {
        let refused = r.call(
            &[
                "repair",
                "--root",
                "repo in space",
                "--write",
                "src/quota.py",
                "--pin",
                "check script.py",
                "--pin",
                "expected.txt",
                "--failure-line",
                "PRIVATE_FAILURE",
                "--resource",
                "rule",
                "--budget",
                "2",
                "--goal",
                goal,
                "--",
                PYTHON,
                "-I",
                "-S",
                "check script.py",
                "two words",
                "--no-shell",
                "$HOME",
            ],
            2,
        );
        let error = refused["error"].as_str().unwrap();
        assert!(error.contains("--goal"), "{goal:?}: {error}");
    }
    for family in ["", "   "] {
        let refused = r.repair(&["--family", family], 2);
        let error = refused["error"].as_str().unwrap();
        assert!(error.contains("--family"), "{family:?}: {error}");
    }
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn extra_repair_hints_with_a_failure_line_are_refused_before_checking() {
    let r = Repo::new();
    r.write("count", "");
    let refused = r.repair(
        &[
            "--hint",
            "tuple-assert=Separate the assertion message.",
            "--hint",
            "other=Another diagnostic.",
        ],
        2,
    );
    let error = refused["error"].as_str().unwrap();
    assert!(
        error.contains("--failure-line") && error.contains("--hint"),
        "{error}"
    );
    assert_eq!(r.read("count").lines().count(), 0);
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn blank_repair_failure_line_is_refused_before_checking() {
    let r = Repo::new();
    for line in ["", "   "] {
        let refused = r.call(
            &[
                "repair",
                "--root",
                "repo in space",
                "--write",
                "src/quota.py",
                "--pin",
                "check script.py",
                "--pin",
                "expected.txt",
                "--failure-line",
                line,
                "--resource",
                "rule",
                "--budget",
                "2",
                "--goal",
                "Fix quota",
                "--",
                PYTHON,
                "-I",
                "-S",
                "check script.py",
                "two words",
                "--no-shell",
                "$HOME",
            ],
            2,
        );
        let error = refused["error"].as_str().unwrap();
        assert!(error.contains("--failure-line"), "{line:?}: {error}");
    }
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn multiline_repair_failure_line_is_refused_before_checking() {
    let r = Repo::new();
    for line in ["FAIL\n", "FAIL\r\n", "first\nsecond", "first\rsecond"] {
        let refused = r.call(
            &[
                "repair",
                "--root",
                "repo in space",
                "--write",
                "src/quota.py",
                "--pin",
                "check script.py",
                "--pin",
                "expected.txt",
                "--failure-line",
                line,
                "--resource",
                "rule",
                "--budget",
                "2",
                "--goal",
                "Fix quota",
                "--",
                PYTHON,
                "-I",
                "-S",
                "check script.py",
                "two words",
                "--no-shell",
                "$HOME",
            ],
            2,
        );
        let error = refused["error"].as_str().unwrap();
        assert!(
            error.contains("--failure-line") && error.contains("single line"),
            "{line:?}: {error}"
        );
    }
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn blank_repair_verifier_executable_is_refused_before_checking() {
    let r = Repo::new();
    let refused = r.call(
        &[
            "repair",
            "--root",
            "repo in space",
            "--write",
            "src/quota.py",
            "--pin",
            "expected.txt",
            "--failure-line",
            "FAIL",
            "--resource",
            "rule",
            "--budget",
            "2",
            "--goal",
            "Fix quota",
            "--",
            "",
        ],
        2,
    );
    let error = refused["error"].as_str().unwrap();
    assert!(
        error.contains("verifier executable") && error.contains("blank"),
        "{error}"
    );
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn worker_file_as_verifier_executable_is_refused_before_checking() {
    let r = Repo::new();
    let exes = [
        "src/quota.py",
        "./src/quota.py",
        "private.txt",
        "./private.txt",
    ];
    #[cfg(unix)]
    let exes = {
        std::os::unix::fs::symlink("src/quota.py", r.root().join("run_link.py")).unwrap();
        fs::hard_link(r.root().join("src/quota.py"), r.root().join("run_hard.py")).unwrap();
        [&exes[..], &["run_link.py", "run_hard.py"]].concat()
    };
    for exe in exes {
        let refused = r.call(
            &[
                "repair",
                "--root",
                "repo in space",
                "--write",
                "src/quota.py",
                "--context",
                "private.txt",
                "--pin",
                "expected.txt",
                "--failure-line",
                "FAIL",
                "--resource",
                "rule",
                "--budget",
                "2",
                "--goal",
                "Fix quota",
                "--",
                exe,
            ],
            2,
        );
        let error = refused["error"].as_str().unwrap();
        assert!(
            error.contains("verifier executable") && error.contains(exe),
            "{exe}: {error}"
        );
    }
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
#[cfg(unix)]
fn duplicate_repair_pin_hard_link_is_refused_before_checking() {
    let r = Repo::new();
    fs::hard_link(
        r.root().join("expected.txt"),
        r.root().join("linked-expected.txt"),
    )
    .unwrap();
    let refused = r.repair(&["--pin", "linked-expected.txt"], 2);
    let error = refused["error"].as_str().unwrap();
    assert!(
        error.contains("duplicate repair pin")
            && error.contains("linked-expected.txt")
            && error.contains("list each pin once"),
        "{error}"
    );
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn bad_repair_resource_names_enabled_alternatives_before_checking() {
    let r = Repo::new();
    let mut pool: Value = serde_json::from_str(&r.read("pool.json")).unwrap();
    let mut backup = pool["resources"]["rule"].clone();
    backup["disabled"] = json!(false);
    for res in pool["resources"].as_object_mut().unwrap().values_mut() {
        res["disabled"] = json!(true);
    }
    pool["resources"]["backup"] = backup;
    r.write("pool.json", &pool.to_string());
    let unknown = r.repair(&["--resource", "ghost"], 2);
    let error = unknown["error"].as_str().unwrap();
    assert!(
        error.contains("ghost")
            && error.contains("choose an enabled resource: backup")
            && !error.contains("rule"),
        "{error}"
    );
    let disabled = r.repair(&[], 2);
    let error = disabled["error"].as_str().unwrap();
    assert!(
        error.contains("disabled")
            && error.contains("rule")
            && error.contains("enable it in the pool or choose: backup"),
        "{error}"
    );
    pool["resources"]["backup"]["disabled"] = json!(true);
    r.write("pool.json", &pool.to_string());
    let none_unknown = r.repair(&["--resource", "ghost"], 2);
    let error = none_unknown["error"].as_str().unwrap();
    assert!(
        error.contains("ghost") && error.contains("no enabled resources"),
        "{error}"
    );
    let none_disabled = r.repair(&[], 2);
    let error = none_disabled["error"].as_str().unwrap();
    assert!(
        error.contains("disabled")
            && error.contains("rule")
            && error.contains("enable it in the pool"),
        "{error}"
    );
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn repair_files_and_pins_matching_the_pool_file_are_refused_before_checking() {
    let r = Repo::new();
    let check = |path: &str| {
        for flag in ["--write", "--context", "--pin"] {
            let refused = r.repair(&[flag, path], 2);
            let error = refused["error"].as_str().unwrap();
            assert!(
                error.contains("separate from the pool file") && error.contains(path),
                "{flag} {path}: {error}"
            );
        }
    };
    for path in ["pool.json", "./pool.json"] {
        check(path);
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("pool.json", r.root().join("pool-link.json")).unwrap();
        fs::hard_link(r.root().join("pool.json"), r.root().join("pool-hard.json")).unwrap();
        for path in ["pool-link.json", "pool-hard.json"] {
            check(path);
        }
    }
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn unpinned_verifier_executable_inside_root_is_refused_before_checking() {
    let r = Repo::new();
    let abs = r.root().join("check script.py");
    let abs = abs.to_str().unwrap();
    for exe in ["check script.py", "./check script.py", abs] {
        let refused = r.call(
            &[
                "repair",
                "--root",
                "repo in space",
                "--write",
                "src/quota.py",
                "--pin",
                "expected.txt",
                "--failure-line",
                "FAIL",
                "--resource",
                "rule",
                "--budget",
                "2",
                "--goal",
                "Fix quota",
                "--",
                exe,
            ],
            2,
        );
        let error = refused["error"].as_str().unwrap();
        assert!(
            error.contains("verifier executable")
                && error.contains("--pin")
                && error.contains(&format!("{exe:?}")),
            "{exe}: {error}"
        );
    }
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
#[cfg(unix)]
fn worker_file_on_path_is_refused_as_verifier() {
    use std::os::unix::fs::PermissionsExt;
    let r = Repo::new();
    r.write("worker-check", "#!/bin/sh\nexit 0\n");
    fs::set_permissions(
        r.root().join("worker-check"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let mut paths = vec![r.root()];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(&r.0)
        .env("PATH", std::env::join_paths(paths).unwrap())
        .args([
            "--pool",
            "repo in space/pool.json",
            "queue",
            "repair",
            "--root",
            "repo in space",
            "--write",
            "worker-check",
            "--pin",
            "expected.txt",
            "--failure-line",
            "FAIL",
            "--resource",
            "rule",
            "--budget",
            "2",
            "--goal",
            "Fix check",
            "--",
            "worker-check",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let error: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert!(
        error["error"]
            .as_str()
            .unwrap()
            .contains("verifier executable cannot be a worker file")
    );
    assert!(!r.root().join(".spool").exists());
}

#[test]
#[cfg(unix)]
fn root_local_verifier_on_path_requires_a_pin() {
    use std::os::unix::fs::PermissionsExt;
    let r = Repo::new();
    r.write("path-check", "#!/bin/sh\nexit 0\n");
    fs::set_permissions(
        r.root().join("path-check"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let mut paths = vec![r.root()];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(&r.0)
        .env("PATH", std::env::join_paths(paths).unwrap())
        .args([
            "--pool",
            "repo in space/pool.json",
            "queue",
            "repair",
            "--root",
            "repo in space",
            "--write",
            "src/quota.py",
            "--pin",
            "expected.txt",
            "--failure-line",
            "FAIL",
            "--resource",
            "rule",
            "--budget",
            "2",
            "--goal",
            "Fix quota",
            "--",
            "path-check",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let error: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert!(error["error"].as_str().unwrap().contains("--pin"));
    assert!(!r.root().join(".spool").exists());
}

#[test]
#[cfg(unix)]
fn pinned_root_local_verifier_on_path_resolves_to_its_pinned_path() {
    use std::os::unix::fs::PermissionsExt;
    let r = Repo::new();
    fs::create_dir(r.root().join("bin")).unwrap();
    let runner = r.root().join("bin/run-python.sh");
    fs::write(&runner, format!("#!/bin/sh\nexec {PYTHON} \"$@\"\n")).unwrap();
    fs::set_permissions(&runner, fs::Permissions::from_mode(0o755)).unwrap();
    let mut paths = vec![r.root().join("bin")];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let path_env = std::env::join_paths(paths).unwrap();
    let run_via_path = |more: &[&str]| -> Value {
        let mut args = vec![
            "--pool",
            "repo in space/pool.json",
            "queue",
            "repair",
            "--root",
            "repo in space",
            "--write",
            "src/quota.py",
            "--context",
            "private.txt",
            "--pin",
            "bin/run-python.sh",
            "--pin",
            "check script.py",
            "--pin",
            "expected.txt",
            "--failure-line",
            "PRIVATE_FAILURE",
            "--resource",
            "rule",
            "--budget",
            "2",
            "--goal",
            "PRIVATE_GOAL",
        ];
        args.extend(more);
        args.extend([
            "--",
            "run-python.sh",
            "-I",
            "-S",
            "check script.py",
            "two words",
            "--no-shell",
            "$HOME",
        ]);
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(&r.0)
            .env("PATH", &path_env)
            .args(&args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let via_path = run_via_path(&[]);
    assert_eq!(via_path["state"], "finding");
    let direct = r.call(
        &[
            "repair",
            "--root",
            "repo in space",
            "--write",
            "src/quota.py",
            "--context",
            "private.txt",
            "--pin",
            "bin/run-python.sh",
            "--pin",
            "check script.py",
            "--pin",
            "expected.txt",
            "--failure-line",
            "PRIVATE_FAILURE",
            "--resource",
            "rule",
            "--budget",
            "2",
            "--goal",
            "PRIVATE_GOAL",
            "--",
            "bin/run-python.sh",
            "-I",
            "-S",
            "check script.py",
            "two words",
            "--no-shell",
            "$HOME",
        ],
        0,
    );
    assert_eq!(direct["state"], "finding");
    assert_eq!(via_path["job"], direct["job"]);
    let job = via_path["job"].as_str().unwrap();
    let queued = run_via_path(&["--submit", job]);
    assert_eq!(queued["state"], "queued");
    let report = r.call(&["work", "--live"], 0);
    assert_eq!(report["counts"], json!({"verified": 1}));
}

#[test]
#[cfg(unix)]
fn verifier_on_relative_path_runs_in_the_check_directory() {
    use std::os::unix::fs::PermissionsExt;
    let r = Repo::new();
    let bin = r.0.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let runner = bin.join("relative-check");
    fs::write(&runner, format!("#!/bin/sh\nexec {PYTHON} \"$@\"\n")).unwrap();
    fs::set_permissions(&runner, fs::Permissions::from_mode(0o755)).unwrap();
    let mut paths = vec![PathBuf::from("bin")];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(&r.0)
        .env("PATH", std::env::join_paths(paths).unwrap())
        .args([
            "--pool",
            "repo in space/pool.json",
            "queue",
            "repair",
            "--root",
            "repo in space",
            "--write",
            "src/quota.py",
            "--pin",
            "check script.py",
            "--pin",
            "expected.txt",
            "--failure-line",
            "PRIVATE_FAILURE",
            "--resource",
            "rule",
            "--budget",
            "2",
            "--goal",
            "Fix quota",
            "--",
            "relative-check",
            "-I",
            "-S",
            "check script.py",
            "two words",
            "--no-shell",
            "$HOME",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["state"], "finding");
}

#[test]
fn bare_verifier_runs_from_path_when_a_local_directory_has_its_name() {
    let r = Repo::new();
    fs::create_dir(r.root().join(PYTHON)).unwrap();
    assert_eq!(r.repair(&[], 0)["state"], "finding");
    assert_eq!(r.read("count").lines().count(), 2);
}

#[test]
fn bare_verifier_on_path_is_not_hijacked_by_local_file_or_symlink() {
    let r = Repo::new();
    r.write(PYTHON, "#!/bin/sh\nexit 0\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(r.root().join(PYTHON), fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert_eq!(r.repair(&[], 0)["state"], "finding");
    assert_eq!(r.read("count").lines().count(), 2);
    assert_eq!(r.repair(&["--pin", PYTHON], 0)["state"], "finding");
    assert_eq!(r.read("count").lines().count(), 4);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let marker = r.0.path().join("hijacked");
        let hijack = r.0.path().join("hijack.sh");
        fs::write(
            &hijack,
            "#!/bin/sh\n: > \"$(dirname \"$0\")/hijacked\"\nexit 0\n",
        )
        .unwrap();
        fs::set_permissions(&hijack, fs::Permissions::from_mode(0o755)).unwrap();
        fs::remove_file(r.root().join(PYTHON)).unwrap();
        std::os::unix::fs::symlink(&hijack, r.root().join(PYTHON)).unwrap();
        assert_eq!(r.repair(&[], 0)["state"], "finding");
        assert!(!marker.exists());
        assert_eq!(r.read("count").lines().count(), 6);
    }
}

#[test]
fn missing_or_directory_verifier_executable_path_is_refused_before_checking() {
    let r = Repo::new();
    let missing_abs = r.0.path().join("missing-checker.sh");
    let root_abs = r.root();
    for (exe, expected) in [
        ("spool-missing-verifier-73f92b", "not found on PATH"),
        ("./missing.sh", "invalid repair verifier executable"),
        ("src/missing.py", "invalid repair verifier executable"),
        (
            missing_abs.to_str().unwrap(),
            "invalid repair verifier executable",
        ),
        (".", "is not a file"),
        ("src", "is not a file"),
        ("./src", "is not a file"),
        (root_abs.to_str().unwrap(), "is not a file"),
    ] {
        let refused = r.call(
            &[
                "repair",
                "--root",
                "repo in space",
                "--write",
                "src/quota.py",
                "--pin",
                "expected.txt",
                "--failure-line",
                "FAIL",
                "--resource",
                "rule",
                "--budget",
                "2",
                "--goal",
                "Fix quota",
                "--",
                exe,
            ],
            2,
        );
        let error = refused["error"].as_str().unwrap();
        assert!(
            error.contains(expected) && error.contains(&format!("{exe:?}")),
            "{exe}: {error}"
        );
        if exe == "./missing.sh" {
            assert!(
                error.contains("restore the executable or correct the verifier command"),
                "{error}"
            );
        }
        if expected == "is not a file" {
            assert!(
                error.contains("correct the verifier command to name an executable file"),
                "{error}"
            );
        }
    }
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
fn missing_bare_verifier_explains_how_to_recover() {
    let r = Repo::new();
    let refused = r.call(
        &[
            "repair",
            "--root",
            "repo in space",
            "--write",
            "src/quota.py",
            "--pin",
            "expected.txt",
            "--failure-line",
            "FAIL",
            "--resource",
            "rule",
            "--budget",
            "2",
            "--goal",
            "Fix quota",
            "--",
            "spool-missing-verifier-73f92b",
        ],
        2,
    );
    let error = refused["error"].as_str().unwrap();
    assert!(
        error.contains("install it or correct the verifier command"),
        "{error}"
    );
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
#[cfg(unix)]
fn relative_external_verifier_executable_runs_and_matches_its_absolute_path() {
    use std::os::unix::fs::PermissionsExt;
    let r = Repo::new();
    let runner = r.0.path().join("run-python.sh");
    fs::write(&runner, format!("#!/bin/sh\nexec {PYTHON} \"$@\"\n")).unwrap();
    fs::set_permissions(&runner, fs::Permissions::from_mode(0o644)).unwrap();
    let preview = |exe: &str, code: i32| {
        r.call(
            &[
                "repair",
                "--root",
                "repo in space",
                "--write",
                "src/quota.py",
                "--context",
                "private.txt",
                "--pin",
                "check script.py",
                "--pin",
                "expected.txt",
                "--failure-line",
                "PRIVATE_FAILURE",
                "--resource",
                "rule",
                "--budget",
                "2",
                "--goal",
                "PRIVATE_GOAL",
                "--",
                exe,
                "-I",
                "-S",
                "check script.py",
                "two words",
                "--no-shell",
                "$HOME",
            ],
            code,
        )
    };
    let refused = preview("../run-python.sh", 2);
    let error = refused["error"].as_str().unwrap();
    assert!(
        error.contains("run-python.sh")
            && error.contains("execute permission")
            && error.contains("chmod u+x"),
        "{error}"
    );
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
    fs::set_permissions(&runner, fs::Permissions::from_mode(0o755)).unwrap();
    let relative = preview("../run-python.sh", 0);
    assert_eq!(relative["state"], "finding");
    let absolute = preview(runner.to_str().unwrap(), 0);
    assert_eq!(absolute["state"], "finding");
    assert_eq!(relative["job"], absolute["job"]);
    std::os::unix::fs::symlink(&runner, r.root().join("run-alias.sh")).unwrap();
    let alias = preview("run-alias.sh", 0);
    assert_eq!(alias["state"], "finding");
    assert_eq!(alias["job"], absolute["job"]);
}

#[test]
fn clean_repair_submit_does_not_rescan_the_queue_after_checking() {
    let r = Repo::new();
    let plan = r.repair(&[], 0);
    let job = plan["job"].as_str().unwrap();
    assert_eq!(r.repair(&["--submit", job], 0)["state"], "queued");
    r.write(
        "check script.py",
        r#"
import pathlib, sys
root = pathlib.Path(__file__).parent
with (root / "count").open("a") as log:
    print("check", file=log)
if (root / "clean_and_drop_grant").exists():
    for grant in (root / ".spool").rglob("grant.json"):
        grant.unlink()
    sys.exit(0)
print("PRIVATE_FAILURE")
sys.exit(1)
"#,
    );
    let mut args = vec![
        "repair",
        "--root",
        "repo in space",
        "--write",
        "src/handoff.py",
        "--context",
        "private.txt",
        "--pin",
        "check script.py",
        "--pin",
        "expected.txt",
        "--failure-line",
        "PRIVATE_FAILURE",
        "--resource",
        "rule",
        "--budget",
        "2",
        "--goal",
        "Another repair",
        "--",
        PYTHON,
        "-I",
        "-S",
        "check script.py",
        "two words",
        "--no-shell",
        "$HOME",
    ];
    let other = r.call(&args, 0);
    assert_eq!(other["state"], "finding");
    let other_job = other["job"].as_str().unwrap().to_owned();
    r.write("clean_and_drop_grant", "");
    let checks = r.read("count").lines().count();
    args.splice(1..1, ["--submit", other_job.as_str()]);
    let submitted = r.call(&args, 0);
    assert_eq!(submitted["state"], "clean");
    assert_eq!(submitted["granted_units"], 0);
    assert_eq!(r.read("count").lines().count(), checks + 1);
    let mut remaining = 0;
    let mut dirs = vec![r.root().join(".spool")];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.ends_with("grant.json") {
                remaining += 1;
            }
        }
    }
    assert_eq!(remaining, 0);
}

#[test]
fn cached_clean_repair_submit_reads_no_other_jobs_and_runs_no_checks() {
    let r = Repo::new();
    let plan = r.repair(&[], 0);
    let job = plan["job"].as_str().unwrap();
    assert_eq!(r.repair(&["--submit", job], 0)["state"], "queued");
    r.write(
        "check script.py",
        r#"
import pathlib, sys
root = pathlib.Path(__file__).parent
with (root / "count").open("a") as log:
    print("check", file=log)
if (root / "clean").exists():
    sys.exit(0)
print("PRIVATE_FAILURE")
sys.exit(1)
"#,
    );
    let mut args = vec![
        "repair",
        "--root",
        "repo in space",
        "--write",
        "src/handoff.py",
        "--context",
        "private.txt",
        "--pin",
        "check script.py",
        "--pin",
        "expected.txt",
        "--failure-line",
        "PRIVATE_FAILURE",
        "--resource",
        "rule",
        "--budget",
        "2",
        "--goal",
        "Another repair",
        "--",
        PYTHON,
        "-I",
        "-S",
        "check script.py",
        "two words",
        "--no-shell",
        "$HOME",
    ];
    let other = r.call(&args, 0);
    assert_eq!(other["state"], "finding");
    let other_job = other["job"].as_str().unwrap().to_owned();
    args.splice(1..1, ["--submit", other_job.as_str()]);
    r.write("clean", "");
    let first = r.call(&args, 0);
    assert_eq!(first["state"], "clean");
    assert_eq!(first["granted_units"], 0);
    // Any scan of the whole queue now fails on the queued job's missing grant.
    let mut removed = 0;
    let mut dirs = vec![r.root().join(".spool")];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.ends_with("grant.json") {
                fs::remove_file(path).unwrap();
                removed += 1;
            }
        }
    }
    assert_eq!(removed, 1);
    let checks = r.read("count").lines().count();
    for _ in 0..3 {
        assert_eq!(r.call(&args, 0), first);
    }
    assert_eq!(r.read("count").lines().count(), checks);
}

#[test]
fn repeated_invalid_repair_file_is_reported_once() {
    let r = Repo::new();
    let refused = r.repair(&["--write", "src", "--context", "src"], 2);
    let error = refused["error"].as_str().unwrap();
    assert_eq!(error.matches("not a file").count(), 1, "{error}");
    assert_eq!(error.matches("\"src\"").count(), 1, "{error}");
    assert!(!r.root().join("count").exists());
    assert!(!r.root().join(".spool").exists());
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn verifier_arguments_are_resolved_once_regardless_of_pin_count() {
    let r = Repo::new();
    let src = r.0.path().join("count_realpath.c");
    let lib = r.0.path().join(if cfg!(target_os = "macos") {
        "libcount_realpath.dylib"
    } else {
        "libcount_realpath.so"
    });
    let log = r.0.path().join("realpath.log");
    #[cfg(target_os = "macos")]
    let code = r#"
#include <fcntl.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static char *counted_realpath(const char *path, char *resolved) {
    const char *log = getenv("SPOOL_REALPATH_LOG");
    if (log && path && strstr(path, "counted-arg-")) {
        int fd = open(log, O_WRONLY | O_CREAT | O_APPEND, 0644);
        if (fd >= 0) {
            (void)write(fd, "1\n", 2);
            close(fd);
        }
    }
    return realpath(path, resolved);
}

__attribute__((used))
static const struct { const void *replacement; const void *replacee; } interpose[]
    __attribute__((section("__DATA,__interpose"))) = {
    { (const void *)counted_realpath, (const void *)realpath },
};
"#;
    #[cfg(target_os = "linux")]
    let code = r#"
#define _GNU_SOURCE
#include <dlfcn.h>
#include <fcntl.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

char *realpath(const char *path, char *resolved) {
    static char *(*next_realpath)(const char *, char *) = NULL;
    if (!next_realpath) {
        next_realpath = dlsym(RTLD_NEXT, "realpath");
    }
    const char *log = getenv("SPOOL_REALPATH_LOG");
    if (log && path && strstr(path, "counted-arg-")) {
        int fd = open(log, O_WRONLY | O_CREAT | O_APPEND, 0644);
        if (fd >= 0) {
            (void)write(fd, "1\n", 2);
            close(fd);
        }
    }
    return next_realpath(path, resolved);
}
"#;
    fs::write(&src, code).unwrap();
    let mut cc = Command::new("cc");
    if cfg!(target_os = "macos") {
        cc.arg("-dynamiclib");
    } else {
        cc.args(["-shared", "-fPIC"]);
    }
    cc.arg("-o").arg(&lib).arg(&src);
    if cfg!(target_os = "linux") {
        cc.arg("-ldl");
    }
    assert!(cc.status().unwrap().success());
    r.write("check script.py", "import sys\nsys.exit(0)\n");
    let pins: Vec<_> = (0..8).map(|i| format!("extra-pin-{i:02}.txt")).collect();
    for pin in &pins {
        r.write(pin, "pin\n");
    }
    fs::hard_link(
        r.root().join(&pins[0]),
        r.root().join("counted-arg-link.txt"),
    )
    .unwrap();
    let run = |extra_pins: &[String], repeats: usize| -> usize {
        let _ = fs::remove_file(&log);
        let mut args = vec![
            "--pool",
            "repo in space/pool.json",
            "queue",
            "repair",
            "--root",
            "repo in space",
            "--write",
            "src/quota.py",
            "--pin",
            "check script.py",
            "--failure-line",
            "PRIVATE_FAILURE",
            "--resource",
            "rule",
            "--budget",
            "2",
            "--goal",
            "Check quota",
        ];
        for pin in extra_pins {
            args.extend(["--pin", pin.as_str()]);
        }
        args.extend([
            "--",
            PYTHON,
            "-I",
            "-S",
            "check script.py",
            "counted-arg-link.txt",
            "counted-arg-missing-1",
            "counted-arg-missing-2",
            "counted-arg-missing-1",
            "counted-arg-missing-2",
        ]);
        for _ in 1..repeats {
            args.push("counted-arg-link.txt");
        }
        let preload = if cfg!(target_os = "macos") {
            "DYLD_INSERT_LIBRARIES"
        } else {
            "LD_PRELOAD"
        };
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(&r.0)
            .env(preload, &lib)
            .env("SPOOL_REALPATH_LOG", &log)
            .args(&args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(report["state"], "clean");
        fs::read_to_string(&log).unwrap_or_default().lines().count()
    };
    let few = run(&pins[..1], 1);
    let many = run(&pins, 1);
    let repeated = run(&pins[..1], 32);
    assert_eq!(few, 3);
    assert_eq!(many, 3);
    assert_eq!(repeated, 3);

    let _ = fs::remove_file(&log);
    let mut args = vec![
        "--pool",
        "repo in space/pool.json",
        "queue",
        "repair",
        "--root",
        "repo in space",
        "--write",
        "src/quota.py",
        "--failure-line",
        "PRIVATE_FAILURE",
        "--resource",
        "rule",
        "--budget",
        "2",
        "--goal",
        "Check quota",
    ];
    for _ in 0..12 {
        args.extend(["--pin", "counted-arg-missing-1"]);
    }
    args.extend(["--", PYTHON]);
    let preload = if cfg!(target_os = "macos") {
        "DYLD_INSERT_LIBRARIES"
    } else {
        "LD_PRELOAD"
    };
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(&r.0)
        .env(preload, &lib)
        .env("SPOOL_REALPATH_LOG", &log)
        .args(&args)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let error: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert!(
        error["error"]
            .as_str()
            .unwrap()
            .contains("counted-arg-missing-1")
    );
    assert_eq!(fs::read_to_string(&log).unwrap().lines().count(), 1);

    let _ = fs::remove_file(&log);
    let mut args = vec![
        "--pool",
        "repo in space/pool.json",
        "queue",
        "repair",
        "--root",
        "repo in space",
        "--write",
        "src/quota.py",
        "--pin",
        "check script.py",
        "--failure-line",
        "PRIVATE_FAILURE",
        "--resource",
        "rule",
        "--budget",
        "2",
        "--goal",
        "Check quota",
    ];
    for _ in 0..12 {
        args.extend(["--write", "counted-arg-missing-1"]);
        args.extend(["--context", "counted-arg-missing-1"]);
    }
    args.extend(["--", PYTHON]);
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(&r.0)
        .env(preload, &lib)
        .env("SPOOL_REALPATH_LOG", &log)
        .args(&args)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let error: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert!(
        error["error"]
            .as_str()
            .unwrap()
            .contains("counted-arg-missing-1")
    );
    assert_eq!(fs::read_to_string(&log).unwrap().lines().count(), 1);

    r.write("counted-arg-file.txt", "data\n");
    let _ = fs::remove_file(&log);
    let mut args = vec![
        "--pool",
        "repo in space/pool.json",
        "queue",
        "repair",
        "--root",
        "repo in space",
        "--write",
        "src/quota.py",
        "--pin",
        "check script.py",
        "--failure-line",
        "PRIVATE_FAILURE",
        "--resource",
        "rule",
        "--budget",
        "2",
        "--goal",
        "Check quota",
    ];
    for _ in 0..12 {
        args.extend(["--context", "counted-arg-file.txt"]);
    }
    args.extend(["--", PYTHON]);
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(&r.0)
        .env(preload, &lib)
        .env("SPOOL_REALPATH_LOG", &log)
        .args(&args)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let error: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert!(
        error["error"]
            .as_str()
            .unwrap()
            .contains("duplicate --context file")
    );
    assert_eq!(fs::read_to_string(&log).unwrap().lines().count(), 1);

    let _ = fs::remove_file(&log);
    let mut args = vec![
        "--pool",
        "repo in space/pool.json",
        "queue",
        "repair",
        "--root",
        "repo in space",
        "--write",
        "src/quota.py",
        "--failure-line",
        "PRIVATE_FAILURE",
        "--resource",
        "rule",
        "--budget",
        "2",
        "--goal",
        "Check quota",
    ];
    for _ in 0..32 {
        args.extend(["--pin", "counted-arg-file.txt"]);
    }
    args.extend(["--", PYTHON]);
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(&r.0)
        .env(preload, &lib)
        .env("SPOOL_REALPATH_LOG", &log)
        .args(&args)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let error: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert!(
        error["error"]
            .as_str()
            .unwrap()
            .contains("duplicate repair pin")
    );
    assert_eq!(fs::read_to_string(&log).unwrap().lines().count(), 1);

    // An argument spelled like a pin or worker file is already resolved.
    r.write("counted-arg-context.txt", "data\n");
    r.write("counted-arg-loose.txt", "data\n");
    let _ = fs::remove_file(&log);
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(&r.0)
        .env(preload, &lib)
        .env("SPOOL_REALPATH_LOG", &log)
        .args([
            "--pool",
            "repo in space/pool.json",
            "queue",
            "repair",
            "--root",
            "repo in space",
            "--write",
            "src/quota.py",
            "--context",
            "counted-arg-context.txt",
            "--pin",
            "check script.py",
            "--pin",
            "counted-arg-file.txt",
            "--failure-line",
            "PRIVATE_FAILURE",
            "--resource",
            "rule",
            "--budget",
            "2",
            "--goal",
            "Check quota",
            "--",
            PYTHON,
            "check script.py",
            "counted-arg-file.txt",
            "counted-arg-context.txt",
            "counted-arg-loose.txt",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    // One each for the pin, the context file and the loose argument.
    assert_eq!(fs::read_to_string(&log).unwrap().lines().count(), 3);
}
