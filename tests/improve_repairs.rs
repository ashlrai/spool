//! A project that improves itself repairs its vulnerable packages between its other work.
#![allow(dead_code, unused_imports)]

#[path = "support/worker.rs"]
mod worker;

include!("support/improve_common.rs");

#[cfg(unix)]
#[test]
fn recurring_repairs_open_one_tested_pr_per_new_advisory_within_the_hour() {
    use std::os::unix::fs::PermissionsExt;

    let f = Factory::new();
    let root = f.root().canonicalize().unwrap();
    let app = root.join("app");
    let cases = [
        ("npm", ["package-lock.json", "package.json"], "test.py"),
        ("go", ["go.mod", "go.sum"], "module_test.go"),
        ("cargo", ["Cargo.lock", "Cargo.toml"], "project.rs"),
        ("pypi", ["Pipfile", "Pipfile.lock"], "test_project.py"),
        ("rubygems", ["Gemfile", "Gemfile.lock"], "Rakefile"),
    ];
    let helper = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/repair_loop.py");
    let out = Command::new(PYTHON)
        .args(["-B", "-c", "import sys; print(sys.executable)"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let python = String::from_utf8(out.stdout).unwrap();
    let seeded = Command::new(python.trim())
        .arg("-B")
        .arg(&helper)
        .arg("seed")
        .arg(&app)
        .output()
        .unwrap();
    assert!(
        seeded.status.success(),
        "{}",
        String::from_utf8_lossy(&seeded.stderr)
    );
    f.commit("Five repair fixtures");
    let original = f.git(&["rev-parse", "main"]);
    let origin = root.join("remote.git");
    f.git(&["clone", "-q", "--bare", ".", origin.to_str().unwrap()]);
    f.git(&["remote", "add", "origin", origin.to_str().unwrap()]);
    f.git(&["clone", "-q", ".", "../upstream"]);
    fs::write(root.join("upstream/merged.txt"), "An upstream change\n").unwrap();
    f.git(&["-C", "../upstream", "add", "merged.txt"]);
    f.git(&["-C", "../upstream", "commit", "-qm", "An upstream change"]);
    let baseline = f.git(&["-C", "../upstream", "rev-parse", "HEAD"]);
    let mut program = json!({"budget":1,"areas":[]});
    for (ecosystem, files, test) in cases {
        program["areas"].as_array_mut().unwrap().push(json!({
            "id": ecosystem, "files": files, "tests": [test], "test": [PYTHON, "-V"]
        }));
        program[format!("{ecosystem}_repairs")] = json!(ecosystem);
        program[format!("{ecosystem}_repair_prs")] = json!("main");
    }
    f.program(program.clone());
    let help = f.run(&["improve", "run", "--help"]);
    assert!(help.status.success());
    let help = String::from_utf8(help.stdout).unwrap();
    let (_, interval) = help.split_once("--interval-seconds").unwrap();
    let (_, default) = interval.split_once("[default: ").unwrap();
    let default_interval: f64 = default.split_once(']').unwrap().0.parse().unwrap();
    fs::create_dir(root.join("bin")).unwrap();
    for (name, mode) in [("python3", "adapter"), ("gh", "forge")] {
        let wrapper = root.join("bin").join(name);
        fs::write(
            &wrapper,
            format!(
                "#!/bin/sh\nexec \"{}\" -B \"{}\" {mode} \"{}\" \"$@\"\n",
                python.trim(),
                helper.display(),
                root.display()
            ),
        )
        .unwrap();
        fs::set_permissions(wrapper, fs::Permissions::from_mode(0o755)).unwrap();
    }
    f.json(&["improve", "run", "improve.json", "--plan"]);
    assert!(!root.join("npm.queries").exists());
    // The advisory comes after the first look, so the loop finds it by itself. It rests longer after a
    // look that took longer, so whoever starts it again sees sooner that nothing goes out twice.
    let looks = |until: &str| {
        fs::write(root.join(until), env!("CARGO_BIN_EXE_spool")).unwrap();
        let report = f.json(&[
            "improve",
            "run",
            "improve.json",
            "--for-seconds",
            "180",
            "--interval-seconds",
            "1",
        ]);
        assert_ne!(report["repairs"]["status"], "error", "{report}");
        assert_eq!(report["status"], "stopped", "{report}");
        report
    };
    looks("stop-after-last");
    let report = looks("stop-after-repeat");
    let published: u64 = fs::read_to_string(root.join("published"))
        .expect("the loop never made its initial advisory scan")
        .parse()
        .unwrap();
    let remote = |args: &[&str]| {
        let git_dir = format!("--git-dir={}", origin.display());
        f.git(&[&[git_dir.as_str()][..], args].concat())
    };
    for (ecosystem, files, _) in cases {
        assert_eq!(
            report["repairs"]["ecosystems"][ecosystem]["proposals"][0]["delivery"]["status"],
            "already_opened",
            "{report}"
        );
        let queries = fs::read_to_string(root.join(format!("{ecosystem}.queries"))).unwrap();
        assert!(queries.starts_with("0\n"), "{ecosystem}: {queries:?}");
        assert!(
            queries.lines().filter(|query| *query == "1").count() >= 4,
            "{ecosystem} did not check and test on two passes after publication: {queries:?}"
        );
        let receipt: Value =
            serde_json::from_slice(&fs::read(root.join(format!("{ecosystem}.pull"))).unwrap())
                .unwrap();
        let head = receipt["head"].as_str().unwrap();
        assert_eq!(
            remote(&[
                "for-each-ref",
                "--format=%(refname:short)",
                &format!("refs/heads/spool/{ecosystem}-repair-prs/")
            ]),
            head
        );
        assert_eq!(remote(&["rev-parse", &format!("{head}^")]), baseline);
        assert_eq!(
            remote(&["diff", "--name-only", &baseline, head]),
            files.join("\n")
        );
        let opened = receipt["at"].as_u64().unwrap();
        let seconds = opened.checked_sub(published).unwrap() as f64 / 1e9;
        let bound = default_interval + seconds;
        println!("{ecosystem}: {seconds:.3} s advisory to PR; {bound:.3} s with default interval");
        assert!(bound < 3600.0, "{ecosystem}: {bound:.3} s");
    }
    assert_eq!(remote(&["rev-parse", "main"]), baseline);
    assert_eq!(f.git(&["rev-parse", "main"]), original);

    let go_queries = fs::read(root.join("go.queries")).unwrap();
    fs::write(root.join("stop-after-npm"), env!("CARGO_BIN_EXE_spool")).unwrap();
    let stopped = f.json(&["improve", "run", "improve.json"]);
    assert_eq!(stopped["status"], "stopped", "{stopped}");
    let delivered = root.join("delivery-after-stop").exists();
    let scanned = fs::read(root.join("go.queries")).unwrap() != go_queries;
    assert!(
        !delivered && !scanned,
        "after stop: delivery={delivered}, next scan={scanned}"
    );
    fs::remove_file(root.join("stop-after-npm")).unwrap();
    fs::remove_file(root.join("stop-sent")).unwrap();

    for (ecosystem, _, _) in cases.into_iter().skip(1) {
        let settings = program.as_object_mut().unwrap();
        settings.remove(&format!("{ecosystem}_repairs"));
        settings.remove(&format!("{ecosystem}_repair_prs"));
    }
    f.program(program);

    fs::write(root.join("stop-after-npm"), env!("CARGO_BIN_EXE_spool")).unwrap();
    let stopped = f.json(&["improve", "run", "improve.json"]);
    let report = &stopped["repairs"];
    assert_eq!(stopped["status"], "stopped", "{stopped}");
    assert_eq!(report["status"], "stopped", "{report}");
    assert_eq!(report["repairs"][0]["status"], "tested", "{report}");
    assert_eq!(report["proposals"], json!([]), "{report}");
    assert!(report.get("ecosystems").is_none(), "{report}");
    fs::remove_file(root.join("stop-after-npm")).unwrap();
    fs::remove_file(root.join("stop-sent")).unwrap();

    let warned = f.run(&[
        "improve",
        "run",
        "improve.json",
        "--interval-seconds",
        "3600",
    ]);
    assert!(warned.status.success(), "{:?}", warned);
    let report: Value = serde_json::from_slice(&warned.stdout).unwrap();
    assert_eq!(report["repairs"]["opened"], 0, "{report}");
    let stderr = String::from_utf8_lossy(&warned.stderr);
    assert!(
        stderr.contains("the one-hour target is not guaranteed"),
        "{stderr}"
    );

    f.json(&["queue", "pause"]);
    let queries = fs::read(root.join("npm.queries")).unwrap();
    let began = std::time::Instant::now();
    let paused = f.json(&[
        "improve",
        "run",
        "improve.json",
        "--for-seconds",
        "3",
        "--interval-seconds",
        "1",
    ]);
    assert!(paused.get("repairs").is_none(), "{paused}");
    assert_eq!(fs::read(root.join("npm.queries")).unwrap(), queries);
    assert!(
        began.elapsed() >= std::time::Duration::from_secs(3),
        "the paused loop exited early after {:?}: {paused}",
        began.elapsed()
    );
}

/// A Python project with these packages, whose tests take ten minutes. So a pass has time for three
/// repairs. `holes` has the packages that are vulnerable.
#[cfg(unix)]
fn with_packages(names: &[&str]) -> Factory {
    use std::os::unix::fs::PermissionsExt;
    let f = Factory::new();
    let root = f.root().canonicalize().unwrap();
    let packages: String = names.iter().map(|n| format!("{n}==1.0.0\n")).collect();
    fs::write(root.join("app/requirements.txt"), packages).unwrap();
    f.commit("Packages");
    let origin = root.join("remote.git");
    f.git(&["clone", "-q", "--bare", ".", origin.to_str().unwrap()]);
    f.git(&["remote", "add", "origin", origin.to_str().unwrap()]);
    f.program(json!({"budget":1,"areas":[
        {"id":"mean","files":["code_.py"],"tests":["check.py"],"test":[PYTHON,"-B","check.py"]}],
        "repair_prs":"main"}));
    let helper = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/repair_turns.py");
    let asks = ["-B", "-c", "import sys; print(sys.executable)"];
    let python = Command::new(PYTHON).args(asks).output().unwrap();
    let python = String::from_utf8(python.stdout).unwrap();
    fs::create_dir(root.join("bin")).unwrap();
    for (name, mode) in [("python3", "adapter"), ("gh", "forge")] {
        let wrapper = root.join("bin").join(name);
        let (python, helper, root) = (python.trim(), helper.display(), root.display());
        let run =
            format!("#!/bin/sh\nexec \"{python}\" -B \"{helper}\" {mode} \"{root}\" \"$@\"\n");
        fs::write(&wrapper, run).unwrap();
        fs::set_permissions(wrapper, fs::Permissions::from_mode(0o755)).unwrap();
    }
    f
}

#[cfg(unix)]
#[test]
fn a_repair_that_found_no_time_has_its_turn_before_the_others_have_another() {
    let f = with_packages(&["ann", "bert", "carl", "dora", "emil", "fritz", "gus"]);
    let holes = |names: &str| fs::write(f.root().join("holes"), names).unwrap();
    let rows = |report: &Value| -> Vec<(String, String)> {
        let text = |value: &Value| value.as_str().unwrap().to_owned();
        let rows = report["repairs"].as_array().unwrap().iter();
        rows.map(|row| (text(&row["package"]), text(&row["status"])))
            .collect()
    };
    let is = |rows: &[(String, String)], tested: &[&str], left: &[&str]| {
        let names = |status: &str| -> Vec<_> {
            let of = rows.iter().filter(|row| row.1 == status);
            of.map(|row| row.0.clone()).collect()
        };
        assert_eq!(
            (names("tested"), names("not_tried")),
            (
                tested.iter().map(|n| n.to_string()).collect(),
                left.iter().map(|n| n.to_string()).collect()
            )
        );
    };
    let waiting = || f.json(&["improve", "status"])["dependency_repairs"]["waiting"].clone();
    holes("ann bert carl dora emil");
    let first = &f.json(&["improve", "run", "improve.json"])["repairs"];
    is(&rows(first), &["ann", "bert", "carl"], &["dora", "emil"]);
    assert_eq!(
        (&first["opened"], &first["waiting"]),
        (&json!(3), &json!(2))
    );
    assert_eq!(waiting(), 2);

    // Nobody merged anything. The command by itself knows whose turn it is as well.
    let second = f.json(&["improve", "repairs", "improve.json"]);
    is(&rows(&second), &["dora", "emil", "ann"], &["bert", "carl"]);
    assert_eq!(
        (&second["opened"], &second["waiting"]),
        (&json!(2), &Value::Null)
    );

    // Somebody finds two more holes. They do not wait behind what has its request.
    holes("ann bert carl dora emil fritz gus");
    let third = &f.json(&["improve", "run", "improve.json"])["repairs"];
    let left = ["carl", "dora", "emil", "ann"];
    is(&rows(third), &["fritz", "gus", "bert"], &left);
    assert_eq!(third["opened"], 2, "{third}");
    assert_eq!(waiting(), Value::Null);
    let pulls = fs::read(f.root().join("pulls.json")).unwrap();
    let pulls: Value = serde_json::from_slice(&pulls).unwrap();
    assert_eq!(pulls.as_array().unwrap().len(), 7, "{pulls}");
}

#[cfg(unix)]
#[test]
fn a_loop_that_repairs_dependencies_says_so_meanwhile() {
    let f = with_packages(&["ann"]);
    let root = f.root();
    fs::write(root.join("holes"), "ann").unwrap();
    fs::write(root.join("hold"), "").unwrap();
    let mut run = f.spool(&["improve", "run", "improve.json"]);
    let run = run.stdout(Stdio::null()).stderr(Stdio::null());
    let mut run = run.spawn().unwrap();
    let end = Instant::now() + Duration::from_secs(60);
    while !root.join("held").exists() {
        assert!(Instant::now() < end && run.try_wait().unwrap().is_none());
        sleep(Duration::from_millis(20));
    }
    let doing = f.json(&["improve", "status"])["dependency_repairs"].clone();
    fs::remove_file(root.join("hold")).unwrap();
    assert!(run.wait().unwrap().success());
    assert_eq!(doing["now"], "pypi", "{doing}");
    assert!(doing["since"].as_u64().unwrap() > 0, "{doing}");
    // It has ended, and nothing is left to repair.
    let status = f.json(&["improve", "status"]);
    assert_eq!(status["dependency_repairs"], Value::Null, "{status}");
}

/// A change fails a check there, and before anything was done about it, what somebody else merged
/// clashes with another one of ours.
#[cfg(unix)]
fn red_and_in_the_way(slow: &str) -> Factory {
    let f = four_wait("import a, b, c, d");
    f.ships();
    f.slow(&format!(
        "import d\n{slow}if d.value():\n    raise SystemExit('It took too long.')\n"
    ));
    assert_eq!(f.pass()["landed"], 4);
    conflict_in_the_delivered_pair(&f);
    let link = "https://github.com/acme/app/actions/runs/1/job/22";
    f.checks(json!([{"name":"Linux","with":["d.py","return 1"],"detailsUrl":link}]));
    let said = "✗ slow 0.1 s\nIt took too long.";
    fs::write(f.root().join("said22"), said).unwrap();
    f
}

#[cfg(unix)]
#[test]
fn what_fails_there_is_found_although_another_change_no_longer_fits() {
    let f = red_and_in_the_way("");
    f.until("merged", json!(1));
    f.git(&["fetch", "-q", "origin", "main"]);
    for (file, value) in [("a", "int(False)"), ("b", "1"), ("c", "1"), ("d", "0")] {
        let there = f.git(&["show", &format!("origin/main:{file}.py")]);
        assert!(there.contains(&format!("return {value}")), "{file}");
    }
}

/// The next one that is asked adds something to `b`.
#[cfg(unix)]
fn one_more(f: &Factory) {
    let more = json!({"b.py":"def value():\n    return 1\n\n\nANY = 1\n",
        "check_b.py":"from b import value\nassert value() in (0, 1)\n\
            assert value() == 1, 'case_of_b'\nfrom b import ANY\nassert ANY == 1\n"});
    let brief = "Name what is there. Nobody could.";
    let change = json!({"brief":brief,"edits":more});
    fs::write(f.root().join("change"), change.to_string()).unwrap();
    f.json(&["improve", "continue"]);
}

#[cfg(unix)]
#[test]
fn other_changes_land_while_it_looks_for_what_failed() {
    let f = red_and_in_the_way("import time\ntime.sleep(2)\n");
    one_more(&f);
    let run = |args: &[&str]| f.spool(args).stdout(Stdio::null()).spawn().unwrap();
    let time = ["--for-seconds", "60"];
    let mut both = [
        run(&[&["queue", "work", "--live"], &time[..]].concat()),
        run(&[
            &["improve", "run", "improve.json", "--interval-seconds", "1"],
            &time[..],
        ]
        .concat()),
    ];
    let start = Instant::now();
    let went_on = loop {
        let now = f.json(&["improve", "status"]);
        let looks = now["delivery"]["why"].as_str().unwrap_or_default();
        // The one in the way is gone, and the new one is there.
        let new = now["overtaken"] == 1 && now["landed"] == 4;
        if looks.contains("Looking for the change") && new {
            break true;
        }
        if now["delivery"]["merged"] == 1 || start.elapsed() > Duration::from_secs(50) {
            break false;
        }
        sleep(Duration::from_millis(200));
    };
    f.json(&["queue", "stop"]);
    for one in &mut both {
        one.wait().unwrap();
    }
    assert!(went_on, "{}", f.json(&["improve", "status"]));
}

/// A search on GitHub ends in the middle, because what somebody else merged clashes with another
/// change. What it sent last is still on the branch there.
#[cfg(unix)]
#[test]
fn what_a_search_sent_is_never_taken_for_the_work_of_somebody_else() {
    let f = four_wait("import a, b, c, d");
    f.ships();
    f.slow("import c\nif c.value():\n    raise SystemExit('It took too long.')\n");
    assert_eq!(f.pass()["landed"], 4);
    f.checks(json!([{"name":"slow","with":["c.py","return 1"]}]));
    let there = || f.git(&["ls-remote", "origin", "refs/heads/spool/improve"]);
    let sent = there();
    for _ in 0..9 {
        if there() != sent {
            break;
        }
        f.pass();
    }
    assert!(there() != sent, "no search began");
    conflict_in_the_delivered_pair(&f);
    f.until("merged", json!(1));
    f.git(&["fetch", "-q", "origin", "main"]);
    let said = f.git(&["log", "--format=%B", "origin/main"]);
    let mut jobs: Vec<_> = said
        .lines()
        .filter(|l| l.starts_with("Spool-Job: "))
        .collect();
    let all = jobs.len();
    jobs.sort_unstable();
    jobs.dedup();
    assert_eq!((jobs.len(), all), (4, 4), "{said}");
    for (file, value) in [("a", "int(False)"), ("b", "1"), ("c", "0"), ("d", "1")] {
        let there = f.git(&["show", &format!("origin/main:{file}.py")]);
        assert!(there.contains(&format!("return {value}")), "{file}");
    }
}

#[cfg(unix)]
#[test]
fn a_request_only_gets_smaller_until_it_is_merged() {
    let f = four_wait("import a, b, c, d");
    f.ships();
    let link = "https://github.com/acme/app/actions/runs/1/job/22";
    f.checks(json!([{"name":"Windows","with":["c.py","return 1"],"detailsUrl":link}]));
    fs::write(f.root().join("said"), "KeyError: 'nt'").unwrap();
    assert_eq!(f.pass()["landed"], 4);
    one_more(&f);
    for _ in 0..4 {
        f.turns(1);
        if f.pass()["landed"] == 5 {
            break;
        }
    }
    let there = |file: &str| {
        f.git(&["fetch", "-q", "origin", "main"]);
        f.git(&["show", &format!("origin/main:{file}.py")])
    };
    // The first two passed on the way.
    f.until("merged", json!(1));
    let done = f.until("merged", json!(2));
    assert_eq!((&done["landed"], &done["broke"]), (&json!(4), &json!(1)));
    for (file, value) in [("a", 1), ("b", 1), ("c", 0), ("d", 1)] {
        assert!(there(file).contains(&format!("return {value}")), "{file}");
    }
    // What landed since is with the next one.
    assert!(!there("b").contains("ANY"));
    f.until("merged", json!(3));
    assert!(there("b").contains("ANY"));
}
