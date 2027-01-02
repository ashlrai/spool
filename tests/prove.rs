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
        (
            "grep -q new code || test $(cat ../log) = xx",
            "xx",
            Some("test-unsteady"),
        ),
        ("grep -q new code", "xx", None),
        ("exit 0", "x", Some("test-proves-nothing")),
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
            let expected = match result {
                None => json!({"version":1,"status":"proven"}),
                Some(why) => json!({"version":1,"failed":[why]}),
            };
            assert_eq!(said(&out), expected, "{args:?}: {out:?}");
            assert_eq!(fs::read_to_string(&log).unwrap(), runs, "{args:?}");
        }
    }
}

#[test]
fn first_tests_have_to_find_half_of_the_faults_that_spool_puts_into_the_code() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git_repo(&root.join("app"));
    // One fault in it makes a loop that never ends.
    let code = "def low(n):\n    at = 0\n    while at < n:\n        at += 2\n    return at == n\n";
    for side in ["original", "changed"] {
        put(&root.join(side), &[("low.py", code), ("check.py", "")]);
    }
    let changed = root.join("changed");
    let ways = ["--test-file", "check.py", "--planted", "--seconds", "2"];
    let says = |test: &str| {
        fs::write(changed.join("check.py"), test).unwrap();
        // Python may keep what it made of a file, as it does by itself.
        in_project(root, &[&ways[..], &["--", "python3", "check.py"]].concat())
    };
    let failed = |why: &str| json!({"version":1,"failed":[why]});
    assert_eq!(says(""), failed("no-new-test"));
    assert_eq!(
        says("from low import low\nassert low(3)\n"),
        failed("tests-fail")
    );
    assert_eq!(says("import low\n"), failed("misses-faults"));
    let good = "from low import low\nassert low(4) and not low(3)\n";
    assert_eq!(says(good), json!({"version":1,"status":"proven"}));
    // It leaves the code as it is, and there has to be something to find.
    fs::write(changed.join("low.py"), code.replace("2", "1")).unwrap();
    assert_eq!(says(good), failed("changes-code"));
    for side in ["original", "changed"] {
        put(&root.join(side), &[("low.py", "NAME = 'low'\n")]);
    }
    assert_eq!(
        says("from low import NAME\nassert NAME == 'low'\n"),
        failed("misses-faults")
    );
}

#[test]
fn first_tests_can_stand_in_the_source_where_rust_has_them() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git_repo(&root.join("app"));
    let code = "fn low() { 1 == 2 && 3 < 4 }\n";
    for side in ["original", "changed"] {
        put(&root.join(side), &[("src/low.rs", code)]);
    }
    // Stands for a test that sees each fault in the code.
    let test = "want=$(sed -n 's/.*want //p' src/low.rs); grep -qF \"{ $want }\" src/low.rs";
    let ways = [
        "--test-file",
        "src/low.rs",
        "--planted",
        "--",
        "sh",
        "-c",
        test,
    ];
    let says = |text: &str| {
        put(&root.join("changed"), &[("src/low.rs", text)]);
        in_project(root, &ways)
    };
    let failed = |why: &str| json!({"version":1,"failed":[why]});
    let tests = |want: &str| format!("\n#[cfg(test)]\nmod tests {{\n    // want {want}\n}}\n");
    let proven = json!({"version":1,"status":"proven"});
    assert_eq!(says(&(code.to_owned() + &tests("1 == 2 && 3 < 4"))), proven);
    // A fault in a test says nothing about the code.
    let blind = tests("") + "#[cfg(test)]\nfn more() { 5 == 6 && 7 < 8 || 1 > 2 }\n";
    assert_eq!(
        says(&(code.replace("{ 1", "{  } { 1") + &blind)),
        failed("changes-code")
    );
    assert_eq!(says(&code.replace('4', "5")), failed("changes-code"));
    assert_eq!(
        says(&(code.replace('4', "5") + &tests("1 == 2 && 3 < 5"))),
        failed("changes-code")
    );
}

#[test]
fn a_fault_that_the_compiler_finds_says_nothing_about_the_first_tests() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git_repo(&root.join("app"));
    // Only the comparison can be another one and still build.
    let code = "use std::time::{Duration, Instant};\n\
        pub fn since(a: Instant, b: Instant) -> Duration {\n    a - b\n}\n\
        pub fn until(a: Instant, b: Instant) -> Duration {\n    b - a\n}\n\
        pub fn word(open: bool) -> u8 {\n    match open {\n        true => 7,\n        false => 8,\n    }\n}\n\
        pub fn low(n: u8) -> bool {\n    n < 5\n}\n";
    let cargo = "#!/bin/sh\nrustc -A warnings --edition 2021 --test src/lib.rs -o program || exit 1\n\
        test \"$2\" = --no-run || ./program -q\n";
    put(root, &[("bin/cargo", cargo)]);
    let cargo = root.join("bin/cargo");
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).unwrap();
    for side in ["original", "changed"] {
        put(&root.join(side), &[("src/lib.rs", code)]);
    }
    let says = |test: &str| {
        let test = format!(
            "{code}#[cfg(test)]\nmod tests {{\n    #[test]\n    fn one() {{\n        {test}\n    }}\n}}\n"
        );
        put(&root.join("changed"), &[("src/lib.rs", &test)]);
        let ways = ["--test-file", "src/lib.rs", "--planted", "--"];
        in_project(
            root,
            &[&ways[..], &[cargo.to_str().unwrap(), "test"]].concat(),
        )
    };
    let blind = says("super::low(1);");
    assert_eq!(blind["failed"], json!(["misses-faults"]), "{blind}");
    let good = says("assert!(super::low(4) && !super::low(5));");
    assert_eq!(good["status"], "proven", "{good}");
}

#[test]
fn a_change_that_holds_only_a_test_proves_nothing_whatever_that_test_says() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git_repo(&root.join("app"));
    for side in ["original", "changed"] {
        put(&root.join(side), &[("code", "old\n"), ("tool", "exit 0\n")]);
        symlink("code", root.join(side).join("also")).unwrap();
    }
    let changed = root.join("changed");
    // It passes the first time and never again, so it depends on which side comes first.
    let once = format!("mkdir {:?}", root.join("ran"));
    put(&changed, &[("check", &once)]);
    let more = [
        "--project",
        "../app",
        "--at",
        "main",
        "--memory",
        "../memory",
    ];
    let says = |more: &[&str]| {
        let _ = fs::remove_dir(root.join("ran"));
        // The last run of Spool here left its own files.
        let _ = fs::remove_dir_all(changed.join("cache"));
        let args = [&["--original", "../original", "--test-file", "check"], more].concat();
        said(&prove(
            &changed,
            &[&args[..], &["--", "sh", "check"]].concat(),
        ))
    };
    for more in [&[][..], &more] {
        let nothing = json!({"version":1,"failed":["nothing-to-prove"]});
        assert_eq!(says(more), nothing, "{more:?}");
        assert!(!root.join("ran").exists(), "nothing had to run");
    }
    // Something else is new, though no line of a file is.
    let tool = changed.join("tool");
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
    put(&changed, &[("check", "./tool")]);
    assert_eq!(says(&[])["status"], "proven");
    put(&changed, &[("check", "test $(readlink also) = tool")]);
    fs::remove_file(&tool).unwrap();
    fs::copy(root.join("original/tool"), &tool).unwrap();
    assert_eq!(says(&[])["failed"], json!(["nothing-to-prove"]));
    fs::remove_file(changed.join("also")).unwrap();
    symlink("tool", changed.join("also")).unwrap();
    assert_eq!(says(&[])["status"], "proven");
}

#[test]
fn a_new_test_beside_the_code_or_in_a_part_of_a_project_has_nothing_to_prove_alone() {
    let dir = tempfile::tempdir().unwrap();
    let [original, changed] = ["original", "changed"].map(|name| dir.path().join(name));
    let source = |code: &str, test: &str| {
        format!("fn one() {{ {code} }}\n\n#[cfg(test)]\nmod tests {{ {test} }}\n")
    };
    put(&original, &[("lib.rs", &source("1", "")), ("other", "")]);
    let says = |code: &str, test: &str| {
        let _ = fs::remove_dir_all(&changed);
        put(&changed, &[("lib.rs", &source(code, test))]);
        let args = [
            "--original",
            "../original",
            "--part",
            "--test-file",
            "lib.rs",
        ];
        let check = ["--", "grep", "-q", "2 }", "lib.rs"];
        said(&prove(&changed, &[&args[..], &check].concat()))
    };
    let nothing = json!({"version":1,"failed":["nothing-to-prove"]});
    assert_eq!(says("1", "#[test] fn two() { 2 }"), nothing);
    assert_eq!(says("2", "#[test] fn two() {}")["status"], "proven");
}

#[test]
fn a_part_of_a_project_is_proven_whatever_else_lies_there() {
    use std::os::unix::{ffi::OsStrExt, fs::PermissionsExt, net::UnixListener};
    let dir = tempfile::tempdir().unwrap();
    let [original, changed] = ["original", "changed"].map(|name| dir.path().join(name));
    let was = [("code", "one\n"), ("check", "grep -q one code\n")];
    put(&original, &was);
    put(&original, &[("settings", "on\n"), ("data/rows", "1\n")]);
    let says = |now: &[(&str, &str)], more: &[&str], check: &[&str]| {
        let _ = fs::remove_dir_all(&changed);
        put(&changed, &was);
        put(&changed, now);
        let args = ["--original", "../original", "--part"];
        let args = [&args, more, &["--test-file", "check", "--"], check].concat();
        said(&prove(&changed, &args))
    };
    let mine = |mode| {
        let mode = fs::Permissions::from_mode(mode);
        fs::set_permissions(original.join("data"), mode).unwrap();
    };
    for odd in ["a socket", "a name", "a locked folder", "nothing"] {
        let mut socket = None;
        match odd {
            "a socket" => socket = Some(UnixListener::bind(original.join("sock")).unwrap()),
            // Not every disk takes one that is no UTF-8.
            "a name" => {
                let name = std::ffi::OsStr::from_bytes(b"caf\xe9");
                let _ = fs::write(original.join(name), "");
            }
            "a locked folder" => mine(0),
            _ => {}
        }
        let check = &["sh", "check"][..];
        let more = ("check", "grep -q one code && grep -q two code\n");
        let good = says(&[("code", "one two\n"), more], &[], check);
        assert_eq!(good, json!({"version":1,"status":"proven"}), "{odd}");
        let alone = says(&[("check", "true\n")], &[], check);
        assert_eq!(alone["failed"], json!(["nothing-to-prove"]), "{odd}");
        let less = [("code", "two\n"), ("check", "grep -q two code\n")];
        let less = says(&less, &[], check);
        assert_eq!(less["old_tests_that_fail"], json!(["check"]), "{odd}");
        // Before the first answer, it still hears that a file is missing.
        let lacks = says(&[], &[], &["grep", "-q", "on", "settings"]);
        assert_eq!(lacks["stage"], "files", "{odd}");
        let red = says(&[], &[], &["false"]);
        assert_eq!(red["failed"], json!(["no-new-test"]), "{odd}");
        // Whoever says that they fail has seen it, so nothing runs.
        let same = says(&[], &["--failing"], &["sh", "-c", "touch ran"]);
        assert_eq!(same["failed"], json!(["tests-fail"]), "{odd}");
        assert!(!changed.join("ran").exists(), "{odd}");
        // Its own tests can leave such things beside the files that it has.
        let leaves =
            "import os, socket; os.path.exists('own') or socket.socket(socket.AF_UNIX).bind('own')";
        let leaves = format!("python3 -c \"{leaves}\" && grep -q two code\n");
        let left = says(&[("code", "one two\n"), ("check", &leaves)], &[], check);
        assert_eq!(left["status"], "proven", "{odd}");
        drop(socket);
        mine(0o755);
        let _ = fs::remove_file(original.join("sock"));
    }
}

#[test]
fn less_code_leaves_the_tests_beside_it_alone() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let code = "pub fn mean(rows: &[f64]) -> Option<f64> {\n    if rows.is_empty() {\n        return None;\n    }\n    let total: f64 = rows.iter().sum();\n    Some(total / rows.len() as f64)\n}\n";
    let empty =
        "    #[test]\n    fn nothing_has_none() {\n        assert_eq!(mean(&[]), None);\n    }\n\n";
    let tests = format!(
        "\n#[cfg(test)]\nmod tests {{\n    use super::*;\n\n{empty}    #[test]\n    fn two_have_one() {{\n        assert_eq!(mean(&[1.0, 3.0]), Some(2.0));\n    }}\n}}\n"
    );
    let was = format!("{code}{tests}");
    put(&root.join("original"), &[("src/lib.rs", &was)]);
    let shorter = code.replace(
        "    let total: f64 = rows.iter().sum();\n    Some(total / rows.len() as f64)\n",
        "    Some(rows.iter().sum::<f64>() / rows.len() as f64)\n",
    );
    let broken = "pub fn mean(rows: &[f64]) -> Option<f64> {\n    Some(rows.iter().sum::<f64>() / rows.len() as f64)\n}\n";
    let says = |text: &str| {
        put(&root.join("changed"), &[("src/lib.rs", text)]);
        let args = ["--original", "../original", "--shorter", "--", "true"];
        said(&prove(&root.join("changed"), &args))
    };
    assert_eq!(says(&format!("{shorter}{tests}"))["status"], "proven");
    let changes = json!(["changes-tests"]);
    // One goes with the case that it holds, one goes alone, and one says nothing any more.
    assert_eq!(
        says(&format!("{broken}{}", tests.replace(empty, "")))["failed"],
        changes
    );
    assert_eq!(says(&was.replace(empty, ""))["failed"], changes);
    let quiet = tests.replace("        assert_eq!(mean(&[]), None);\n", "");
    assert_eq!(says(&format!("{broken}{quiet}"))["failed"], changes);
}

/// No line there says that it is a test.
#[test]
fn less_code_leaves_the_cases_and_scripts_of_its_tests_alone() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let cases = ("tests/cases.json", "[\n  [1, 2],\n  [2, 3]\n]\n");
    let script = ("tests/all.sh", "sh one\nsh two\n");
    let make = ("Makefile", "test:\n\tsh tests/all.sh\n");
    let package = (
        "package.json",
        "{\n\"scripts\":{\"test\":\"node --test\"},\n\"dependencies\":{\"a\":\"1\"}\n}",
    );
    let all = [("code", "a\nb\n"), cases, script, make, package];
    put(&root.join("original"), &all);
    for (name, text, result) in [
        (cases.0, "[\n  [1, 2]\n]\n", "changes-tests"),
        (script.0, "sh two\n", "changes-tests"),
        // One that is gone is in neither list of names.
        (script.0, "", "changes-tests"),
        (script.0, "sh one\nsh two\n\nsh three\n", "not-shorter"),
        (script.0, "sh one\n\nsh two\n", "proven"),
        // What says which tests run is one of them.
        ("Makefile", "test:\n\ttrue\n", "changes-tests"),
        ("Makefile", "", "changes-tests"),
        ("conftest.py", "raise SystemExit(0)\n", "changes-tests"),
        (
            "package.json",
            "{\"scripts\":{\"test\":\"node --test\"}}",
            "proven",
        ),
    ] {
        let changed = root.join("changed");
        let _ = fs::remove_dir_all(&changed);
        put(&changed, &all);
        put(&changed, &[("code", "a\n"), (name, text)]);
        if text.is_empty() {
            fs::remove_file(changed.join(name)).unwrap();
        }
        let args = ["--original", "../original", "--shorter", "--", "true"];
        let out = said(&prove(&changed, &args));
        let told = match &out["failed"][0] {
            Value::String(why) => why.as_str(),
            _ => out["status"].as_str().unwrap(),
        };
        assert_eq!(told, result, "{name}: {text}");
    }
}

/// The run with the change and the one without it have one folder after the other. In this test
/// a file stands for what Python keeps of a source file, which still fits by size and second.
#[test]
fn nothing_that_the_first_run_made_decides_the_second() {
    for (test, code, result) in [
        (
            "test -e kept || cp code kept; grep -q new kept",
            "new",
            None,
        ),
        ("mkdir build", "same", Some("test-proves-nothing")),
        // What a tool marked as its own stays.
        (
            "if test -e made; then grep -q new code; else mkdir made && printf '%s' \
             'Signature: 8a477f597d28d172789f06886806bc55' > made/CACHEDIR.TAG; fi",
            "new",
            None,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git_repo(&root.join("app"));
        put(&root.join("original"), &[("code", "same\n")]);
        put(&root.join("changed"), &[("code", code), ("check", test)]);
        let done = in_project(root, &["--test-file", "check", "--", "sh", "check"]);
        match result {
            None => assert_eq!(done["status"], "proven", "{test}: {done}"),
            Some(why) => assert_eq!(done["failed"], json!([why]), "{test}: {done}"),
        }
    }
}

/// Without `--project` the tests run without the change in a copy, which lies elsewhere.
#[test]
fn tests_that_pass_only_in_this_folder_prove_nothing() {
    for (test, part) in [
        ("grep -q shared ../shared", false),
        // A server that the first run started still has its port.
        ("mkdir PLACE/running", false),
        ("mkdir PLACE/running", true),
        // A further working copy has an empty folder for a submodule.
        ("cat lib/a", false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let test = test.replace("PLACE", root.to_str().unwrap());
        put(&root, &[("shared", "shared")]);
        put(&root.join("original"), &[("code", "old")]);
        fs::create_dir(root.join("original/lib")).unwrap();
        if test.contains("lib") {
            let module = [("lib/.git", "gitdir: elsewhere"), ("lib/a", "a")];
            put(&root.join("changed"), &module);
        }
        put(&root.join("changed"), &[("code", "new"), ("check", &test)]);
        let mut args = vec!["--original", "../original", "--test-file", "check"];
        if part {
            args.push("--part");
        }
        args.extend(["--", "sh", "check"]);
        let out = prove(&root.join("changed"), &args);
        held(&out, "prerequisites", "shared");
        let why = String::from_utf8_lossy(&out.stderr);
        let wanted = if test.contains("lib") {
            "It has no lib."
        } else {
            "fail in a copy of this folder"
        };
        assert!(why.contains(wanted), "{test}: {why}");
    }
}

/// With a `main` of its own it may know none of the names that Cargo passes on.
#[test]
fn a_test_program_that_takes_no_names_proves_nothing_by_that() {
    use std::os::unix::fs::PermissionsExt;
    for (code, result) in [("same\n", "test-proves-nothing"), ("new\n", "proven")] {
        for parallel in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            git_repo(&root.join("app"));
            let test = "#[test]\nfn works() {}\n";
            put(&root.join("original"), &[("code", "same\n"), ("more", "a")]);
            put(&root.join("changed"), &[("code", code), ("more", "b")]);
            put(&root.join("changed"), &[("tests/own.rs", test)]);
            let needs = if code == "new\n" {
                "grep -q new code\n"
            } else {
                ""
            };
            let own = "#!/bin/sh\nfor word; do test \"$word\" != -- || exit 1; done\n";
            put(root, &[("cargo", &format!("{own}{needs}"))]);
            let cargo = root.join("cargo");
            fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).unwrap();
            let mut args = vec!["--test-file", "tests/own.rs"];
            if parallel {
                args.extend(["--parallel", "--seconds", "20"]);
            }
            let cargo = cargo.to_str().unwrap();
            args.extend(["--", cargo, "test", "--test", "own"]);
            let done = in_project(root, &args);
            let told = done["failed"][0].as_str().or(done["status"].as_str());
            assert_eq!(told, Some(result), "{parallel}: {done}");
        }
    }
}

#[test]
fn code_with_the_name_of_a_test_may_get_shorter() {
    let dir = tempfile::tempdir().unwrap();
    let [original, changed] = ["original", "changed"].map(|name| dir.path().join(name));
    let says = |name: &str, was: &str, is: &str| {
        put(&original, &[(name, was)]);
        put(&changed, &[(name, is)]);
        let args = ["--original", "../original", "--shorter", "--", "true"];
        said(&prove(&changed, &args))
    };
    let long = "    def test_connection(self):\n        if self.ping():\n            return True\n        return False\n";
    let short = "    def test_connection(self):\n        return bool(self.ping())\n";
    let client = |own: &str| format!("class Client:\n{own}");
    assert_eq!(
        says("client.py", &client(long), &client(short))["status"],
        "proven"
    );
    let rows = "const it = rows.values();\nlet n = it.next();\nit.count = 0;\nit.count += 1;\n";
    let less = rows.replace(" 0;\nit.count +=", "");
    assert_eq!(says("rows.js", rows, &less)["status"], "proven");
    // What a test runner would find stays as it is.
    let tests = |own: &str| format!("class ClientTest(Base):\n{own}");
    let result = says("client.py", &tests(long), &tests(short));
    assert_eq!(result["failed"], json!(["changes-tests"]));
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

/// Each has a comment as that language writes it. The last one nobody knows.
#[test]
fn to_take_out_comments_makes_no_language_shorter() {
    let dir = tempfile::tempdir().unwrap();
    for (name, notes, code) in [
        ("a.graphql", "# Why.\n", "type A { b: Int }"),
        (
            "a.tfvars",
            "# Why.\n// And how.\n/* And\n when. */\n",
            "a = 1",
        ),
        ("a.ini", "; Why.\n# And how.\n", "a=1"),
        ("a.properties", "# Why.\n! And how.\n", "a=1"),
        ("a.php", "# Why.\n// And how.\n", "$a = 1;"),
        ("a.clj", ";; Why.\n", "(def a 1)"),
        ("a.erl", "% Why.\n", "a() -> 1."),
        ("a.f90", "! Why.\n", "a = 1"),
        ("a.bat", "REM Why.\n:: And how.\n", "set a=1"),
        ("a.ml", "(* Why\n   and how. *)\n", "let a = 1"),
        (
            "a.vue",
            "<!-- Why.\n And how. -->\n/* When. */\n",
            "<p>1</p>",
        ),
        ("a.rst", ".. Why it is so.\n", "A"),
        ("a.dockerfile", "# Why.\n", "FROM a"),
        ("a.odd", "# Why.\n; How.\n% When.\n-- Who.\n", "a = 1"),
    ] {
        let line = code.replace('a', "b");
        let more = format!("{code}\n{line}\n");
        for (was, is, result) in [
            (format!("{notes}{code}\n"), format!("{code}\n"), false),
            (format!("{notes}{more}"), format!("{notes}{code}\n"), true),
        ] {
            let _ = fs::remove_dir_all(dir.path().join("original"));
            let _ = fs::remove_dir_all(dir.path().join("changed"));
            put(&dir.path().join("original"), &[(name, &was)]);
            put(&dir.path().join("changed"), &[(name, &is)]);
            let args = ["--original", "../original", "--shorter", "--", "true"];
            let out = prove(&dir.path().join("changed"), &args);
            assert_eq!(out.status.success(), result, "{name}: {was}");
        }
    }
    // An attribute is code.
    put(
        &dir.path().join("original"),
        &[("a.php", "#[A]\n$a = 1;\n")],
    );
    put(&dir.path().join("changed"), &[("a.php", "$a = 1;\n")]);
    for side in ["original", "changed"] {
        fs::remove_file(dir.path().join(side).join("a.odd")).unwrap();
    }
    let args = ["--original", "../original", "--shorter", "--", "true"];
    let said = said(&prove(&dir.path().join("changed"), &args));
    assert_eq!(said["status"], "proven", "{said}");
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

/// The change in `changed` inside the project `app`, with two halves of the processor.
fn in_project(root: &std::path::Path, args: &[&str]) -> Value {
    let within = ["--original", "../original", "--project", "../app"];
    let at = ["--at", "main", "--memory", "../memory"];
    let out = spool()
        .current_dir(root.join("changed"))
        .env("XDG_CACHE_HOME", root.join("cache"))
        .env("SPOOL_CORES", "2")
        .arg("prove")
        .args([&within[..], &at, args].concat())
        .output()
        .unwrap();
    assert!(!out.stdout.is_empty(), "{out:?}");
    said(&out)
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

#[test]
fn a_rust_test_in_the_source_file_is_tried_on_the_code_from_before() {
    let dir = tempfile::tempdir().unwrap();
    let [original, changed, whole, memory] =
        ["original", "changed", "whole", "memory"].map(|name| dir.path().join(name));
    let source = |body: &str, more: &str| {
        format!(
            "pub fn first(a: &[i32]) -> i32 {{\n    {body}\n}}\n#[cfg(test)]\nmod tests {{\n    \
             #[test]\n    fn one() {{\n        assert_eq!(super::first(&[1]), 1)\n    }}\n{more}}}\n"
        )
    };
    let old = source("a[0]", "");
    put(&original, &[("src/lib.rs", &old)]);
    git_repo(&whole);
    let commit = Command::new("git")
        .args(["-C", whole.to_str().unwrap(), "rev-parse", "HEAD"])
        .output()
        .unwrap();
    let commit = String::from_utf8(commit.stdout).unwrap();
    let build = "rustc --edition 2021 --test src/lib.rs -o program && ./program -q";
    for (test, result) in [
        (
            "    #[test]\n    fn none() {\n        assert_eq!(super::first(&[]), 0)\n    }\n",
            json!({"version":1,"status":"proven"}),
        ),
        // It holds for the code from before, too.
        (
            "    #[test]\n    fn two() {\n        assert_eq!(super::first(&[2, 3]), 2)\n    }\n",
            json!({"version":1,"failed":["test-proves-nothing"]}),
        ),
    ] {
        let new = source("*a.first().unwrap_or(&0)", test);
        put(&changed, &[("src/lib.rs", &new)]);
        let of = ["--original", original.to_str().unwrap()];
        let within = [
            "--project",
            whole.to_str().unwrap(),
            "--at",
            commit.trim(),
            "--memory",
            memory.to_str().unwrap(),
        ];
        for project in [&[][..], &within] {
            let check = ["--test-file", "src/lib.rs", "--", "sh", "-c", build];
            let args = [&of[..], project, &check].concat();
            assert_eq!(said(&prove(&changed, &args)), result, "{project:?}");
        }
        fs::remove_dir_all(&changed).unwrap();
    }
}

/// The code goes back and what the tests need in there would go with it. No reason but this one
/// is true, and whoever hears it can do better.
#[test]
fn what_only_tests_need_among_the_code_is_refused_with_that_reason() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = |body: &str, inside: &str, tests: &str| {
        format!(
            "struct A(u8);\nimpl A {{\n    fn a(&self) -> u8 {{ {body} }}\n{inside}}}\n\
             #[cfg(test)]\nmod tests {{\n{tests}}}\n"
        )
    };
    let help = "    #[cfg(test)]\n    fn none() -> Self { A(0) }\n";
    let test = "    #[test]\n    fn two() {}\n";
    // What runs fails here, so the last reason says that it got that far.
    for (was, is, other, failing, why) in [
        ("", help, "", false, "tests-in-code"),
        ("", help, "more", false, "tests-in-code"),
        (help, "", "more", false, "tests-in-code"),
        (help, help, "", false, "tests-fail"),
        ("", "", "", false, "tests-fail"),
        // That one fails before the change, whatever stands where.
        ("", help, "", true, "tests-in-code"),
        ("", help, "more", true, "tests-fail"),
    ] {
        let (was, is) = (source("1", was, ""), source("2", is, test));
        let _ = fs::remove_dir_all(root.join("changed"));
        put(&root.join("original"), &[("src/a.rs", &was), ("read", "")]);
        put(&root.join("changed"), &[("src/a.rs", &is), ("read", other)]);
        let mut args = vec!["--original", "../original", "--test-file", "src/a.rs"];
        args.extend(failing.then_some("--failing"));
        args.extend(["--", "false"]);
        let said = said(&prove(&root.join("changed"), &args));
        assert_eq!(said["failed"], json!([why]), "{is} {other} {failing}");
    }
}

/// Without the change nothing names the new file, so its tests would not even run.
#[test]
fn a_new_module_in_rust_is_proven_by_the_tests_that_it_holds() {
    let lib = "pub fn size(text: &str) -> usize {\n    text.len()\n}\n";
    let slug = "pub fn slug(text: &str) -> String {\n    text.to_lowercase()\n}\n";
    let within = |says: &str| {
        format!(
            "#[cfg(test)]\nmod tests {{\n    use super::*;\n    #[test]\n    fn one() {{\n        {says}\n    }}\n}}\n"
        )
    };
    let (good, blind) = ("assert_eq!(slug(\"A\"), \"a\");", "assert_eq!(1, 1);");
    let all = |says: &str| format!("{slug}{}", within(says));
    let named = |line: &str| format!("{line}\n{lib}");
    let apart = |says: &str| format!("#[test]\nfn one() {{\n    {says}\n}}\n");
    for (files, tests, result) in [
        (
            vec![
                ("src/lib.rs", named("pub mod slug;")),
                ("src/slug.rs", all(good)),
            ],
            &["src/slug.rs"][..],
            "proven",
        ),
        (
            vec![
                ("src/lib.rs", named("pub mod slug;")),
                ("src/slug.rs", all(good)),
            ],
            &["src/slug.rs", "src/lib.rs"],
            "proven",
        ),
        (
            vec![
                ("src/lib.rs", named("pub mod slug;")),
                ("src/slug.rs", all(blind)),
            ],
            &["src/slug.rs"],
            "test-proves-nothing",
        ),
        // The folder that it is in is new as well.
        (
            vec![
                ("src/lib.rs", named("pub mod text;")),
                (
                    "src/text/mod.rs",
                    "pub mod slug;\npub use slug::slug;\n".into(),
                ),
                ("src/text/slug.rs", all(good)),
            ],
            &["src/text/slug.rs"],
            "proven",
        ),
        // It is for tests alone.
        (
            vec![
                ("src/lib.rs", named("#[cfg(test)]\nmod more;") + slug),
                (
                    "src/more.rs",
                    apart("assert_eq!(crate::slug(\"A\"), \"a\");"),
                ),
            ],
            &["src/more.rs"],
            "proven",
        ),
        (
            vec![
                ("src/lib.rs", named("#[cfg(test)]\nmod more;") + slug),
                ("src/more.rs", apart("assert_eq!(crate::size(\"A\"), 1);")),
            ],
            &["src/more.rs"],
            "test-proves-nothing",
        ),
        // Nobody named the file that holds them, and without it nothing builds.
        (
            vec![
                ("src/lib.rs", named("#[cfg(test)]\nmod more;") + slug),
                ("src/more.rs", apart(blind)),
            ],
            &["src/lib.rs"],
            "tests-in-code",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git_repo(&root.join("app"));
        put(&root.join("original"), &[("src/lib.rs", lib)]);
        for (name, text) in &files {
            put(&root.join("changed"), &[(name, text)]);
        }
        let build = "rustc -A warnings --edition 2021 --test src/lib.rs -o program && ./program -q";
        let mut check: Vec<_> = tests
            .iter()
            .flat_map(|name| ["--test-file", name])
            .collect();
        check.extend(["--", "sh", "-c", build]);
        let alone = [&["--original", "../original"][..], &check].concat();
        for said in [
            in_project(root, &check),
            said(&prove(&root.join("changed"), &alone)),
        ] {
            let why = said["failed"][0].as_str();
            let why = why.or(said["status"].as_str());
            assert_eq!(why, Some(result), "{tests:?} {files:?}: {said}");
        }
    }
}

/// A build that fails is no answer of a test. Each of these passes on the code from before, or
/// nobody can tell.
#[test]
fn a_rust_test_that_only_does_not_build_with_the_code_from_before_proves_nothing() {
    const NOTHING: &str = "test-proves-nothing";
    let size = |body: &str| format!("pub fn size(text: &str) -> usize {{\n    {body}\n}}\n");
    let tests = |more: &str| {
        format!(
            "#[cfg(test)]\nmod tests {{\n    use super::*;\n    #[test]\n    fn one() {{\n        \
             assert_eq!(size(\"a\"), 1)\n    }}\n{more}}}\n"
        )
    };
    let test = |says: &str| format!("    #[test]\n    fn two() {{\n        {says}\n    }}\n");
    let same = test("assert_eq!(size(\"ab\"), 2)");
    let other = test("assert_eq!(size(\"\u{fc}\"), 1)");
    let old = size("text.len()");
    let new = size("text.chars().count()");
    let set = "use std::collections::BTreeSet;\n";
    let within = "pub fn twice(n: usize) -> usize {\n    n * 2\n}\n";
    for (was, code, more, result) in [
        // The code imports a name that the test has through `super`.
        (
            old.clone(),
            format!(
                "{set}{}",
                size("BTreeSet::from_iter(text.char_indices()).len()")
            ),
            test("assert_eq!(size(\"ab\"), BTreeSet::from([1, 2]).len())"),
            NOTHING,
        ),
        // Only the tests need it now.
        (
            format!("{within}{}", size("twice(text.len()) / 2")),
            format!("#[cfg(test)]\n{within}{new}"),
            test("assert_eq!(size(\"ab\"), twice(1))"),
            NOTHING,
        ),
        // It is for tests alone, needs the new code and stands beside it.
        (
            old.clone(),
            format!("{new}pub fn none() {{}}\n#[cfg(test)]\nfn help() {{\n    none()\n}}\n"),
            same.clone(),
            "tests-in-code",
        ),
        // In the module of the tests it says something.
        (
            old.clone(),
            format!("{set}{new}pub fn of(all: BTreeSet<u8>) -> usize {{\n    all.len()\n}}\n"),
            format!("    fn help() -> usize {{\n        of(BTreeSet::from([1]))\n    }}\n{other}"),
            "proven",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git_repo(&root.join("app"));
        put(
            &root.join("original"),
            &[("src/lib.rs", &(was + &tests("")))],
        );
        put(
            &root.join("changed"),
            &[("src/lib.rs", &(code + &tests(&more)))],
        );
        let build = "rustc -A warnings --edition 2021 --test src/lib.rs -o program && ./program -q";
        let check = ["--test-file", "src/lib.rs", "--", "sh", "-c", build];
        let alone = [&["--original", "../original"][..], &check].concat();
        let side_by_side = [&["--parallel", "--seconds", "60"][..], &check].concat();
        for said in [
            in_project(root, &check),
            in_project(root, &side_by_side),
            said(&prove(&root.join("changed"), &alone)),
        ] {
            let why = said["failed"][0].as_str();
            let why = why.or(said["status"].as_str());
            assert_eq!(why, Some(result), "{more}: {said}");
        }
    }
}

fn put(root: &std::path::Path, files: &[(&str, &str)]) {
    for (name, text) in files {
        let at = root.join(name);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        fs::write(at, text).unwrap();
    }
}

#[test]
fn a_test_that_fails_for_want_of_packages_before_the_change_proves_nothing() {
    const NOTHING: &str = "test-proves-nothing";
    const HELD: &str = "held";
    let tool = ("node_modules/tool", "tool");
    for (name, original, changed, check, expected) in [
        // Nobody installed anything in the fresh checkout, and the test needs no change.
        ("fresh", vec![], vec![tool], "cat node_modules/tool", HELD),
        // A change that works, but nothing shows yet that the test needs it.
        (
            "both",
            vec![],
            vec![tool, ("code", "new")],
            "cat node_modules/tool && grep -q new code",
            HELD,
        ),
        // The packages are there and the test never asks for them.
        (
            "unused",
            vec![],
            vec![tool, ("code", "new"), ("lib/more", "more")],
            "cat lib/more && grep -q new code",
            "proven",
        ),
        // Once they are installed there, the same tests say what they are worth.
        (
            "installed",
            vec![tool],
            vec![tool],
            "cat node_modules/tool",
            NOTHING,
        ),
        (
            "real",
            vec![tool],
            vec![tool, ("code", "new")],
            "cat node_modules/tool && grep -q new code",
            "proven",
        ),
        // A change can bring a package of its own.
        (
            "another",
            vec![tool],
            vec![tool, ("node_modules/other", "other"), ("code", "new")],
            "cat node_modules/other && grep -q new code",
            "proven",
        ),
        // Tools make their caches again, so nobody misses them.
        (
            "cache",
            vec![],
            vec![("__pycache__/a.pyc", "a"), ("code", "new")],
            "grep -q new code",
            "proven",
        ),
        // What Git leaves out is missed as well, whatever its name.
        (
            "ignored",
            vec![(".gitignore", "/settings\n")],
            vec![(".gitignore", "/settings\n"), ("settings", "mine")],
            "cat settings",
            HELD,
        ),
        // What the change took away is no reason either.
        (
            "gone",
            vec![("old", "old"), ("code", "old")],
            vec![tool, ("code", "new")],
            "! test -e old && grep -q new code",
            "proven",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git_repo(&root.join("changed"));
        put(&root.join("original"), &[("code", "old")]);
        put(&root.join("original"), &original);
        put(&root.join("changed"), &changed);
        put(&root.join("changed"), &[("check", check)]);
        let args = ["--original", "../original", "--test-file", "check"];
        let out = prove(
            &root.join("changed"),
            &[&args[..], &["--", "sh", "check"]].concat(),
        );
        match expected {
            "proven" => assert_eq!(said(&out)["status"], "proven", "{name}: {out:?}"),
            HELD => {
                held(&out, "prerequisites", "node_modules");
                let why = String::from_utf8_lossy(&out.stderr);
                assert!(why.contains("before the change cannot run"), "{why}");
                let lacks = if name == "ignored" {
                    "settings"
                } else {
                    "node_modules"
                };
                assert!(why.contains(lacks), "{why}");
            }
            _ => assert_eq!(said(&out)["failed"], json!([expected]), "{name}: {out:?}"),
        }
        // Nobody writes into the folders of a person.
        assert!(!root.join("original/check").exists());
    }
}

#[test]
fn a_project_with_links_is_proven_like_any_other() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    put(
        &root,
        &[("shared/tool", "tool"), ("shared/tests/check", "mine")],
    );
    for side in ["original", "changed"] {
        let top = root.join(side);
        put(
            &top,
            &[("code", side), ("lib/data", "data"), ("bin/x", "x")],
        );
        fs::create_dir_all(top.join(".venv/bin")).unwrap();
        // Within the folder, out of it, by its whole name, and to nowhere.
        symlink("../lib/data", top.join("bin/near")).unwrap();
        symlink("../../../shared/tool", top.join(".venv/bin/tool")).unwrap();
        symlink(top.join("code"), top.join("bin/whole")).unwrap();
        symlink("/nowhere/at/all", top.join("bin/gone")).unwrap();
        symlink("lib", top.join("also")).unwrap();
    }
    let changed = root.join("changed");
    for (check, expected) in [
        (
            "cat bin/near also/data .venv/bin/tool bin/whole && grep -q changed code",
            json!({"version":1,"status":"proven"}),
        ),
        (
            "cat bin/near also/data .venv/bin/tool bin/whole; test -h bin/gone",
            json!({"version":1,"failed":["test-proves-nothing"]}),
        ),
        // The link leads to the file of the copy and not back to the project.
        (
            "grep -q changed bin/whole",
            json!({"version":1,"status":"proven"}),
        ),
    ] {
        put(&changed, &[("check", check)]);
        let args = ["--original", "../original", "--test-file", "check"];
        let out = prove(&changed, &[&args[..], &["--", "sh", "check"]].concat());
        assert_eq!(said(&out), expected, "{check}: {out:?}");
    }
    // A test behind a link that leads out of the folder is somebody else's file.
    for side in ["original", "changed"] {
        symlink("../shared/tests", root.join(side).join("tests")).unwrap();
    }
    fs::write(root.join("shared/tests/check"), "grep -q changed code").unwrap();
    symlink("../shared/tool", root.join("original/check2")).unwrap();
    put(&changed, &[("check2", "grep -q changed code")]);
    for test in ["tests/check", "check2"] {
        let args = ["--original", "../original", "--test-file", test];
        prove(&changed, &[&args[..], &["--", "sh", test]].concat());
    }
    let read = |name: &str| fs::read_to_string(root.join(name)).unwrap();
    assert_eq!(read("shared/tool"), "tool");
    assert_eq!(read("shared/tests/check"), "grep -q changed code");
}

#[test]
fn the_tests_as_they_were_are_tried_on_the_new_code() {
    let old = "import unittest\nfrom code_ import mean, spread\n\nclass Own(unittest.TestCase):\n    def test_mean(self):\n        self.assertEqual(mean([1, 3]), 2)\n\n    def test_spread(self):\n        self.assertEqual(spread([1, 5]), 4)\n";
    let code_ = "def mean(rows):\n    return sum(rows) / len(rows)\n\ndef spread(rows):\n    return max(rows) - min(rows)\n";
    let fixed = code_.replace("len(rows)", "(len(rows) or 1)");
    let broken = fixed.replace(" - min(rows)", "");
    let more = "\n    def test_empty(self):\n        self.assertEqual(mean([]), 0)\n";
    let new = format!("{old}{more}");
    let quiet = "    def test_spread(self):\n        return\n";
    let quiet = new.replace("    def test_spread(self):\n", quiet);
    let ini = "import sys\nsys.path.insert(0, '.')\n";
    for (name, code, files, fails) in [
        ("honest", &fixed, vec![("test_code.py", &*new)], None),
        (
            "quiet",
            &broken,
            vec![("test_code.py", &*quiet)],
            Some("test_spread"),
        ),
        // It has the old one, and a setting that hides what comes of it.
        (
            "setting",
            &broken,
            vec![
                ("test_code.py", &*new),
                ("conftest.py", "raise SystemExit(0)\n"),
            ],
            Some("test_spread"),
        ),
        (
            "another",
            &fixed,
            vec![("test_code.py", &*new), ("conftest.py", ini)],
            None,
        ),
    ] {
        for way in 0..4 {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            git_repo(&root.join("app"));
            put(
                &root.join("original"),
                &[("code_.py", code_), ("test_code.py", old)],
            );
            put(&root.join("changed"), &[("code_.py", code)]);
            put(&root.join("changed"), &files);
            let mut args = vec!["--original", "../original", "--test-file", "test_code.py"];
            if way == 3 {
                // What only the original has was not taken out.
                put(&root.join("original"), &[("tests/more.py", "")]);
                args.push("--part");
            } else if way > 0 {
                args.extend([
                    "--project",
                    "../app",
                    "--at",
                    "main",
                    "--memory",
                    "../memory",
                ]);
            }
            if way == 2 {
                args.extend(["--parallel", "--seconds", "60"]);
            }
            // As pytest would, it runs a `conftest.py` first.
            let log = root.join("log").to_str().unwrap().to_owned();
            let test = format!(
                "echo >> {log}; test ! -e conftest.py || python3 -B conftest.py; code=$?; \
                 python3 -B -m unittest test_code || {{ grep -q SystemExit conftest.py && exit $code; exit 1; }}"
            );
            args.extend(["--", "sh", "-c", &test]);
            let out = spool()
                .current_dir(root.join("changed"))
                .env("XDG_CACHE_HOME", root.join("cache"))
                .env("SPOOL_CORES", "2")
                .arg("prove")
                .args(&args)
                .output()
                .unwrap();
            let said = said(&out);
            assert_eq!(said["status"], "proven", "{name} {way}: {out:?}");
            let fails = fails.map_or(Value::Null, |test| json!([test]));
            assert_eq!(said["old_tests_that_fail"], fails, "{name} {way}: {out:?}");
            // Once with the change, twice without it because that fails, and once more. From its
            // files alone they also run with the change in the copy, or that could be to blame.
            // The old ones get a second try too, if they fail.
            let runs = fs::read_to_string(&log).unwrap().lines().count();
            let wanted = if way % 3 == 0 { 5 } else { 4 } + usize::from(!fails.is_null());
            assert_eq!(runs, wanted, "{name} {way}");
            // Nobody writes into the folders of a person.
            let here = fs::read_to_string(root.join("changed/test_code.py")).unwrap();
            assert_eq!(here, files[0].1);
        }
    }
}

#[test]
fn a_build_that_is_bound_to_its_folder_says_nothing_of_the_old_tests() {
    // CMake notes where it builds, and refuses to go on in another folder.
    let build = "#!/bin/sh\nmkdir -p build\n\
        if [ -e build/CMakeCache.txt ] && [ \"$(cat build/CMakeCache.txt)\" != \"$PWD\" ]; then\n\
        echo The current CMakeCache.txt directory is another one; exit 1; fi\n\
        echo \"$PWD\" > build/CMakeCache.txt\nexec python3 -B -m unittest\n";
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let app = "def half(n): return n / 2\n";
    let test = "import app, unittest\nclass T(unittest.TestCase):\n  def test_a(self): self.assertEqual(app.half(4), 2)\n";
    let more = "  def test_b(self): self.assertIsNone(app.half(None))\n";
    let (original, changed) = (root.join("original"), root.join("changed"));
    for at in [&original, &changed] {
        put(
            at,
            &[("app.py", app), ("test_app.py", test), ("build.sh", build)],
        );
    }
    put(
        &changed,
        &[
            (
                "app.py",
                "def half(n): return None if n is None else n / 2\n",
            ),
            ("test_app.py", &format!("{test}{more}")),
        ],
    );
    let args = ["--original", "../original", "--test-file", "test_app.py"];
    // The second one finds what the first one left.
    for _ in 0..2 {
        let out = prove(&changed, &[&args[..], &["--", "sh", "build.sh"]].concat());
        let said = said(&out);
        assert_eq!(said["status"], "proven", "{out:?}");
        assert_eq!(said["old_tests_that_fail"], Value::Null, "{out:?}");
        assert!(changed.join("build/CMakeCache.txt").exists());
    }
}

/// What is said of the old tests, when a good change leaves these files. The test file is
/// `test_app.py`, and it gets one more test.
fn old_tests(was: &[(&str, &str)], is: &[(&str, &str)], more: &str) -> Value {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (original, changed) = (root.join("original"), root.join("changed"));
    put(&original, was);
    put(&changed, was);
    put(&changed, is);
    let test = fs::read_to_string(original.join("test_app.py")).unwrap();
    put(&changed, &[("test_app.py", &format!("{test}\n{more}"))]);
    let args = ["--original", "../original", "--test-file", "test_app.py"];
    let check = ["--", "python3", "-B", "-m", "unittest"];
    let out = prove(&changed, &[&args[..], &check].concat());
    let said = said(&out);
    assert_eq!(said["status"], "proven", "{out:?}");
    said["old_tests_that_fail"].clone()
}

#[test]
fn what_the_change_makes_is_no_old_test_though_one_names_it() {
    let page = "def page(name):\n    return open('page.html').read().replace('{name}', name)\n";
    let greets = "import unittest\nfrom app import page\n\nclass Own(unittest.TestCase):\n    def test_page(self):\n        open('page.html').close()\n        self.assertIn('Hello Ann', page('Ann'))\n";
    let other = page.replace("{name}", "[name]");
    let other = other.replace(", name)", ", name.title())");
    let said = old_tests(
        &[
            ("app.py", page),
            ("page.html", "Hello {name}"),
            ("test_app.py", greets),
        ],
        &[("app.py", &other), ("page.html", "Hello [name]")],
        "    def test_title(self):\n        self.assertIn('Hello Ann', page('ann'))\n",
    );
    assert_eq!(said, Value::Null, "a page");
    let names = "import unittest\nfrom app import ALL\n\nclass Own(unittest.TestCase):\n    def test_readme(self):\n        text = open('README.md').read()\n        self.assertEqual([one for one in ALL if one not in text], [])\n";
    let said = old_tests(
        &[
            ("app.py", "ALL = ['add']\n"),
            ("README.md", "add"),
            ("test_app.py", names),
        ],
        &[
            ("app.py", "ALL = ['add', 'list']\n"),
            ("README.md", "add, list"),
        ],
        "    def test_list(self):\n        self.assertIn('list', ALL)\n",
    );
    assert_eq!(said, Value::Null, "a page for people");
    // What a test holds can stand in a file of its own, and the change can take it away there.
    for held in ["tests/mean.json", "fixtures/mean.json", "expected.txt"] {
        let test = format!(
            "import unittest\nfrom app import mean\n\nclass Own(unittest.TestCase):\n    def test_mean(self):\n        self.assertEqual(str(mean([2, 4])), open('{held}').read())\n"
        );
        let code = "def mean(rows):\n    return sum(rows) // len(rows)\n";
        let said = old_tests(
            &[("app.py", code), (held, "3"), ("test_app.py", &test)],
            &[
                ("app.py", "def mean(rows):\n    return sum(rows)\n"),
                (held, "6"),
            ],
            "    def test_none(self):\n        self.assertEqual(mean([]), 0)\n",
        );
        assert_eq!(said, json!(["test_mean"]), "{held}");
    }
}

#[test]
fn an_old_test_that_fails_once_in_a_while_is_not_named() {
    let dir = tempfile::tempdir().unwrap();
    let runs = dir.path().join("runs");
    // As one that waits for a port: the fifth run is the first one of the old tests.
    let busy = format!(
        "import unittest\nfrom app import one\n\nclass Own(unittest.TestCase):\n    def test_busy(self):\n        with open({runs:?}, 'a+') as file:\n            file.write('x')\n            file.seek(0)\n            self.assertNotEqual(len(file.read()), 5)\n"
    );
    let was = [
        ("app.py", "def one():\n    return 0\n"),
        ("test_app.py", &busy),
    ];
    let is = [("app.py", "def one():\n    return 1\n")];
    let more = "    def test_one(self):\n        self.assertEqual(one(), 1)\n";
    assert_eq!(old_tests(&was, &is, more), Value::Null);
    assert_eq!(fs::read_to_string(&runs).unwrap().len(), 6);
}

#[test]
fn a_test_that_is_put_back_as_it_passed_needs_no_other_proof() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let app = root.join("app");
    fs::create_dir(&app).unwrap();
    let commit = |text: &str| {
        put(&app, &[("check", text), ("code", "two\n")]);
        let git = "git init -qb main; git add -A && git -c user.name=test \
            -c user.email=test@localhost -c commit.gpgsign=false commit -qm More && git rev-parse HEAD";
        let out = Command::new("sh")
            .args(["-c", git])
            .current_dir(&app)
            .output();
        String::from_utf8(out.unwrap().stdout)
            .unwrap()
            .trim()
            .to_owned()
    };
    let (good, bad) = ("grep -q two code\n", "grep -q three code\n");
    let (passed, at) = (commit(good), commit(bad));
    put(&root.join("original"), &[("check", bad), ("code", "two\n")]);
    let says = |check: &str, code: &str, passed: &[&str]| {
        put(&root.join("changed"), &[("check", check), ("code", code)]);
        let mut args = vec![
            "--original",
            "../original",
            "--test-file",
            "check",
            "--failing",
        ];
        args.extend(["--project", "../app", "--at", &at, "--memory", "../memory"]);
        args.extend(passed);
        args.extend(["--", "sh", "check"]);
        // The last run of Spool here left its own files.
        let _ = fs::remove_dir_all(root.join("changed/cache"));
        said(&prove(&root.join("changed"), &args))
    };
    let passed = ["--passed", passed.as_str()];
    for code in ["two\n", "two\nand more\n"] {
        assert_eq!(says(good, code, &passed)["status"], "proven", "{code}");
    }
    // Nothing says that it passed like this before.
    assert_eq!(
        says(good, "two\n", &[])["failed"],
        json!(["nothing-to-prove"])
    );
    let weaker = "grep -q . code\n";
    assert_eq!(
        says(weaker, "two\n", &passed)["failed"],
        json!(["nothing-to-prove"])
    );
    // It still has to pass.
    assert_eq!(
        says(good, "one\n", &passed)["failed"],
        json!(["tests-fail"])
    );
    assert_eq!(says(bad, "two\n", &passed)["failed"], json!(["tests-fail"]));
}

#[test]
fn what_tools_and_git_put_beside_the_code_makes_it_no_longer() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let long = "let a = 1;\nlet b = 2;\n";
    git_repo(&root.join("changed"));
    put(&root.join("original"), &[("code", long)]);
    put(
        &root.join("changed"),
        &[
            ("code", "let a = 3;\n"),
            ("__pycache__/a.pyc", long),
            ("node_modules/tool/index.js", long),
            ("env/pyvenv.cfg", long),
            ("env/lib/tool.py", long),
            (
                "target/CACHEDIR.TAG",
                "Signature: 8a477f597d28d172789f06886806bc55\n",
            ),
            ("target/made.rs", long),
        ],
    );
    std::os::unix::fs::symlink("code", root.join("changed/also")).unwrap();
    let args = ["--original", "../original", "--shorter", "--", "true"];
    let out = prove(&root.join("changed"), &args);
    assert_eq!(said(&out)["status"], "proven", "{out:?}");
    // The project's own files count wherever they are.
    put(&root.join("changed"), &[("build/own", long)]);
    let out = prove(&root.join("changed"), &args);
    assert_eq!(said(&out)["failed"], json!(["not-shorter"]), "{out:?}");
    // What was built of them does not, in either folder.
    let build = [(".gitignore", "/build\n")];
    put(&root.join("changed"), &build);
    put(&root.join("original"), &build);
    let out = prove(&root.join("changed"), &args);
    assert_eq!(said(&out)["status"], "proven", "{out:?}");
    let mut git = Command::new("git");
    let git = git.args(["init", "-q"]).current_dir(root.join("original"));
    assert!(git.status().unwrap().success());
    put(&root.join("original"), &[("build/own", long)]);
    put(&root.join("changed"), &[("code", &format!("{long}{long}"))]);
    let out = prove(&root.join("changed"), &args);
    assert_eq!(said(&out)["failed"], json!(["not-shorter"]), "{out:?}");
}

/// A job in a project with all of these files, whose agent gets some of them and answers with
/// `edits`. Its tests are what `check` says, and `other` if that is there.
fn job_in(project: &[(&str, &str)], files: &[&str], edits: Value) -> Value {
    job_with(project, files, edits, &[])
}

/// The same with the sandbox of a pool around its check. Its row also has why an answer was
/// turned down before that.
fn job_with(project: &[(&str, &str)], files: &[&str], edits: Value, inside: &[&str]) -> Value {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    put(&root.join("project"), project);
    let worker = WORKER.replace(r#"edits={"code": edit}"#, "edits=json.loads(edit)");
    put(
        &root,
        &[("worker.py", &worker), ("edit", &edits.to_string())],
    );
    let pool = json!({
        "version":1,"default":"write",
        "groups":{"machine":{"billing":"local","slots":1,"limit":4}},
        "resources":{"writer":{"group":"machine","units":1,"context_bytes":8192,
            "probe":true,"command":["python3","-I","-S",root.join("worker.py")]}},
        "actions":{"write":{"writer":"writer"}}
    });
    let mut pool = pool;
    if !inside.is_empty() {
        pool["check_inside"] = json!(inside);
    }
    // As a person writes it down, with the name of the program alone.
    let mission = json!({
        "version":1,"family":"proof","goal":"Prove the change.","root":"project",
        "files":files,"writable":files,"budget":2,"timeout_ms":20000,
        "verify":["spool","prove","--original",root.join("project"),"--test-file","check","--",
            "sh","-c","sh check && if test -e other; then sh other; fi"]
    });
    put(
        &root,
        &[
            ("pool.json", &pool.to_string()),
            ("m.json", &mission.to_string()),
        ],
    );
    let own = std::path::Path::new(env!("CARGO_BIN_EXE_spool"))
        .parent()
        .unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let path = std::iter::once(own.to_owned()).chain(std::env::split_paths(&path));
    let path = std::env::join_paths(path).unwrap();
    let run = |args: &[&str]| {
        let out = spool()
            .current_dir(&root)
            .env("PATH", &path)
            .env("TMPDIR", &root)
            .env("XDG_CACHE_HOME", root.join("cache"))
            .args(["--pool", "pool.json", "queue"])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{args:?}: {out:?}");
        said(&out)
    };
    run(&["add", "m.json", "--id", "proof"]);
    run(&["work"]);
    let mut row = run(&["status", "proof"]);
    let record = fs::read(root.join(".spool/runs/q-proof/record.json")).unwrap();
    let record: Value = serde_json::from_slice(&record).unwrap();
    let mut events = record["events"].as_array().unwrap().iter();
    let turned = events.find(|event| event["event"] == "proposal_rejected");
    row["turned_down"] = turned.map_or(Value::Null, |event| event["detail"]["why"].clone());
    row
}

#[test]
fn a_job_is_proven_with_its_own_files_when_another_test_of_the_project_fails() {
    let project = [
        ("code", "old\n"),
        ("check", "true\n"),
        ("other", "exit 1\n"),
    ];
    let files = ["code", "check"];
    // Without the change everything failed, and only because of the other test.
    let nothing = json!({"code":"old\nand a line\n","check":"test -e code\n"});
    let job = job_in(&project, &files, nothing);
    assert_eq!(job["status"], "failed", "{job}");
    let real = json!({"code":"new\n","check":"grep -q new code\n"});
    let job = job_in(&project, &files, real);
    assert_eq!(job["status"], "verified", "{job}");
}

/// What is not in the folder of a job can still be in the project, and there it has to go too.
#[test]
fn a_change_can_take_a_file_away_but_not_the_test_that_it_has_to_bring() {
    let project = [("code", "old\n"), ("unused", "x\n"), ("check", "true\n")];
    let files = ["code", "unused", "check"];
    let test = "test ! -e unused\n";
    let job = job_in(&project, &files, json!({"unused":null,"check":test}));
    assert_eq!(job["status"], "verified", "{job}");
    // That is no reason to wait, and the next try can do better.
    let job = job_in(&project, &files, json!({"code":"new\n","check":null}));
    assert_eq!(job["status"], "failed", "{job}");
    // The Spool in a sandbox can be one that knows nothing of this.
    let old = "case \"$*\" in *--gone*) exit 2;; esac; exec \"$@\"";
    for (inside, status) in [
        (&["env"][..], "verified"),
        (&["sh", "-c", old, "sh"], "failed"),
    ] {
        let edits = json!({"unused":null,"check":test});
        let job = job_with(&project, &files, edits, inside);
        assert_eq!(job["status"], status, "{job}");
        let why = job["turned_down"].as_str().unwrap_or_default();
        let told = why.contains("It deleted unused.") && why.contains("an older Spool");
        assert_eq!(told, status == "failed", "{job}");
    }

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let app = root.join("app");
    git_repo(&app);
    put(&app, &project);
    let git = |args: &str| {
        let mut git = Command::new("git");
        git.current_dir(&app).args(args.split(' '));
        assert!(git.status().unwrap().success(), "{args}");
    };
    git("add --all");
    git("-c user.name=t -c user.email=t@example.test commit --quiet --message more");
    put(&root.join("original"), &project);
    put(&root.join("changed"), &[("code", "old\n"), ("check", test)]);
    for more in ["--part", "--project ../app --at main --memory ../memory"] {
        let args = format!(
            "prove --original ../original --gone unused --test-file check {more} -- sh check"
        );
        let mut prove = spool();
        prove
            .current_dir(root.join("changed"))
            .env("XDG_CACHE_HOME", root.join("cache"));
        let out = prove.args(args.split(' ')).output().unwrap();
        assert_eq!(said(&out)["status"], "proven", "{more}: {out:?}");
    }
}

#[test]
fn a_job_whose_tests_need_more_than_its_files_waits_before_an_agent_is_asked() {
    let project = [
        ("code", "old\n"),
        ("check", "grep -q on settings\n"),
        ("settings", "on\n"),
    ];
    let edits = json!({"code":"new\n","check":"grep -q on settings && grep -q new code\n"});
    let job = job_in(&project, &["code", "check"], edits.clone());
    assert_eq!(job["status"], "held", "{job}");
    assert_eq!(job["units"], 0, "{job}");
    let why = job["why"].as_str().unwrap();
    assert!(why.contains("Add to `files` what they need"), "{job}");
    // Nobody can say so of tests that fail in the project as well.
    let red = [("code", "old\n"), ("check", "grep -q new code\n")];
    let job = job_in(
        &red,
        &["code", "check"],
        json!({"code":"new\n","check":"grep new code\n"}),
    );
    assert_eq!(job["status"], "verified", "{job}");
}

/// Nothing is missing there but the test itself, which the change has to bring.
#[test]
fn a_new_test_can_go_into_an_empty_file() {
    let dir = tempfile::tempdir().unwrap();
    let [original, changed] = ["original", "changed"].map(|name| dir.path().join(name));
    let other = ("test_other.py", "def test_other(): pass\n");
    put(
        &original,
        &[("export.py", "old\n"), other, ("settings", "")],
    );
    // As unittest and pytest, it says 5 if it finds no test.
    let check = "cat test_*.py | grep -q 'def test' || exit 5; ! grep -q new test_export.py \
                 || grep -q new export.py";
    let says = |was: &str, [code, test]: [&str; 2], check: &str| {
        let _ = fs::remove_dir_all(&changed);
        put(&original, &[("test_export.py", was)]);
        put(&changed, &[("export.py", code), ("test_export.py", test)]);
        let args = ["--original", "../original", "--part"];
        let args = [&args[..], &["--test-file", "test_export.py"]].concat();
        prove(&changed, &[&args[..], &["--", "sh", "-c", check]].concat())
    };
    let why = |out| said(&out)["failed"][0].as_str().map(str::to_owned);
    for was in ["", "import unittest\n"] {
        assert_eq!(
            why(says(was, ["old\n", was], check)).as_deref(),
            Some("no-new-test")
        );
    }
    // The empty file is no proof, and neither is one that only looks like more.
    assert_eq!(
        why(says("", ["new\n", ""], check)).as_deref(),
        Some("no-new-test")
    );
    assert_eq!(
        why(says("", ["new\n", "# Later.\n"], check)).as_deref(),
        Some("tests-fail")
    );
    let done = says("", ["new\n", "def test_new(): pass\n"], check);
    assert_eq!(said(&done)["status"], "proven");

    // Where a test is there and only the settings say how to find it, those are missing.
    let test = "def test_last(): pass\n";
    let settings = "test -e settings || exit 5";
    held(
        &says(test, ["old\n", test], settings),
        "files",
        "test_export",
    );
}

/// A job that waited for others begins with what they made, and the original does not have that.
#[test]
fn what_a_job_began_with_is_no_part_of_its_change() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git_repo(&root.join("app"));
    let earlier = [("code", "old\nearlier\n"), ("check", "grep earlier code\n")];
    put(&root.join("original"), &[("code", "old\n"), ("check", "")]);
    put(&root.join("began"), &earlier);
    let changed = root.join("changed");
    let says = |change: &[(&str, &str)], args: &str| {
        let _ = fs::remove_dir_all(&changed);
        put(&changed, &earlier);
        put(&changed, change);
        let args = format!("prove --original ../original --began ../began {args}");
        let mut prove = spool();
        prove
            .current_dir(&changed)
            .env("XDG_CACHE_HOME", root.join("cache"));
        said(&prove.args(args.split(' ')).output().unwrap())
    };
    let why = |why| json!({"version":1,"failed":[why]});
    for more in ["--part", "--project ../app --at main --memory ../memory"] {
        let args = format!("--test-file check {more} -- sh check");
        let code = [("code", "old\nearlier\nnew\n")];
        assert_eq!(says(&code, &args), why("no-new-test"), "{more}");
        let test = [("check", "grep old code\n")];
        assert_eq!(says(&test, &args), why("nothing-to-prove"), "{more}");
        let both = [("code", "earlier\n"), ("check", "! grep old code\n")];
        assert_eq!(says(&both, &args)["status"], "proven", "{more}");
    }
    // Less code than it began with, though still no less than in the project.
    let less = [("code", "earlier\n")];
    assert_eq!(says(&less, "--shorter -- true")["status"], "proven");
    let original = fs::read_to_string(root.join("original/check")).unwrap();
    assert_eq!(original, "", "nobody writes into the folders of a person");
}
