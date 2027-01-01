/// The four can go out, and nothing new is asked for. A check on GitHub fails
/// where this file has this text.
#[cfg(unix)]
fn four_are_ready(file: &str, text: &str, log: &str) -> Factory {
    let f = four_wait("import a, b, c, d");
    f.ships();
    fs::write(f.root().join("said"), log).unwrap();
    f.checks(
        json!([{"name":"Linux","conclusion":"SUCCESS"}, {"name":"Windows","with":[file, text],
        "detailsUrl":"https://github.com/acme/app/actions/runs/1/job/22"}]),
    );
    f
}

#[cfg(unix)]
#[test]
fn files_that_a_pushed_branch_changes_come_last() {
    // The order in which the parts are asked about, while a branch there changes `a`.
    let order = |age: u64, more: &dyn Fn(&Factory)| -> String {
        let f = four_parts("import a, b, c, d");
        f.ships();
        f.json(&["improve", "continue"]);
        f.git(&["checkout", "-q", "-b", "theirs"]);
        fs::write(f.root().join("app/a.py"), "# Begun\n").unwrap();
        let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
        let made = Command::new("git")
            .current_dir(f.root().join("app"))
            .args(["-c", "user.name=Op", "-c", "user.email=op@localhost"])
            .args(["-c", "commit.gpgsign=false", "commit", "-qam", "Begin"])
            .env("GIT_COMMITTER_DATE", format!("{} +0000", now - age))
            .status();
        assert!(made.unwrap().success());
        f.git(&["push", "-q", "origin", "theirs"]);
        f.git(&["checkout", "-q", "main"]);
        more(&f);
        let done = f.pass();
        let open = done["open"].as_array().unwrap().iter();
        open.map(|row| row["area"].as_str().unwrap()).collect()
    };
    // It is an order and no lock.
    assert_eq!(order(0, &|_| ()), "bcda");
    // Nobody waits for one that was left alone, or for one that is merged.
    assert_eq!(order(90_000, &|_| ()), "abcd");
    let merged = |f: &Factory| {
        f.git(&["push", "-q", "origin", "theirs:main"]);
    };
    assert_eq!(order(0, &merged), "abcd");
    // What a person asks for does not wait either.
    let asked = |f: &Factory| {
        f.json(&["improve", "idea", "a", "Give two."]);
    };
    assert_eq!(order(0, &asked), "abcd");
}

#[cfg(unix)]
impl Factory {
    /// Somebody puts a key on `main` with a commit of its own.
    fn leaks(&self) {
        fs::write(self.root().join("app/secret.env"), "KEY=abc\n").unwrap();
        self.commit("Oops, a key");
        self.git(&["push", "-q", "origin", "main"]);
    }
    /// Then they take it out of the history and push by force. Whatever came after stays.
    fn takes_it_out(&self) {
        self.git(&["fetch", "-q", "origin", "main"]);
        self.git(&["checkout", "-q", "-B", "main", "FETCH_HEAD"]);
        let oops = self.git(&["log", "-1", "--format=%H", "--grep=Oops", "main"]);
        let onto = format!("{oops}^");
        self.git(&["rebase", "-q", "--rebase-merges", "--onto", &onto, &oops, "main"]);
        self.git(&["push", "-qf", "origin", "main"]);
    }
    /// One more change of Spool's own is on its branch.
    fn lands(&self, name: &str) {
        let work = "../.spool/improve/main/tree";
        let tree = self.root().join(".spool/improve/main/tree");
        fs::write(tree.join(name), "# More.\n").unwrap();
        let said = format!("Add {name}\n\nSpool-Job: {name}");
        self.git(&["-C", work, "add", "-A"]);
        self.git(&["-C", work, "commit", "-qm", &said]);
    }
    /// Every file that was ever on a branch at GitHub.
    fn ever(&self, branch: &str) -> String {
        self.git(&["fetch", "-q", "origin", branch]);
        self.git(&["log", "-m", "--format=", "--name-only", "FETCH_HEAD"])
    }
    fn begins_anew(&self) {
        let inbox = self.json(&["inbox"]);
        let all = inbox["entries"].as_array().unwrap().iter();
        let mut all = all.filter(|entry| entry["id"].to_string().contains("release-"));
        let (Some(entry), None) = (all.next(), all.next()) else {
            panic!("{inbox}")
        };
        assert_eq!(entry["ask"], "Begin Spool's branch anew?");
        let why = entry["why"].as_str().unwrap();
        assert!(why.contains("rewrote origin/main") && why.contains("Oops, a key"), "{why}");
        self.json(&["inbox", "answer", entry["id"].as_str().unwrap(), "anew"]);
    }
}

#[cfg(unix)]
#[test]
fn what_somebody_takes_out_of_main_by_force_does_not_come_back() {
    let f = four_wait("import a, b, c, d");
    f.ships();
    f.leaks();
    f.until("merged", json!(1));
    f.takes_it_out();
    f.lands("later.py");
    let sent = f.called("\"create\"");
    for _ in 0..3 {
        let done = f.pass();
        let held = &done["delivery"]["held"];
        assert_eq!(held["titles"], json!(["Oops, a key"]), "{}", done["delivery"]);
        assert_eq!(done["delivery"]["merged"], 1);
        f.recall("at", json!(1));
    }
    assert_eq!(f.called("\"create\""), sent);
    assert!(!f.ever("main").contains("secret.env"));
    // The loop begins with what the project's own folder has.
    let good = f.git(&["rev-parse", "main"]);
    f.git(&["reset", "-q", "--hard", "spool/improve"]);
    assert_eq!(f.pass()["delivery"]["held"]["here"], true);
    let why = f.json(&["inbox"])["entries"].to_string();
    assert!(why.contains("Your own folder has it too"), "{why}");
    f.git(&["reset", "-q", "--hard", &good]);
    f.recall("at", json!(1));
    f.pass();

    f.begins_anew();
    let done = f.until("merged", json!(2));
    assert_eq!(done["delivery"]["held"], Value::Null);
    assert_eq!(done["landed"], 4);
    for branch in ["main", "spool/improve"] {
        let ever = f.ever(branch);
        assert!(!ever.contains("secret.env") && ever.contains("later.py"), "{ever}");
    }
    assert!(f.git(&["show", "origin/main:a.py"]).ends_with("return 1"));
    // Only the change that was not there yet went out, and what the branch had is kept here.
    assert_eq!(f.request()["body"].to_string().matches("### ").count(), 1);
    f.git(&["cat-file", "-e", "refs/spool/before/spool/improve:secret.env"]);
    let again = f.run(&["improve", "anew"]);
    let said = String::from_utf8_lossy(&again.stderr);
    assert!(said.contains("nothing was taken out"), "{said}");
}

#[cfg(unix)]
#[test]
fn an_open_request_brings_nothing_back_that_was_taken_out_by_force() {
    for landed_there in [false, true] {
        let f = four_wait("import a, b, c, d");
        f.ships();
        f.leaks();
        f.checks(json!([{"name":"Linux"}]));
        assert_eq!(f.pass()["delivery"]["stage"], "checking");
        assert!(f.ever("spool/improve").contains("secret.env"));
        f.takes_it_out();
        if landed_there {
            // The person takes what Spool made by hand.
            let own = ["log", "--reverse", "--format=%H", "--grep=^Spool-Job: "];
            let own = f.git(&[&own[..], &["main..spool/improve"]].concat());
            let own: Vec<_> = own.lines().collect();
            f.git(&[&["cherry-pick"][..], &own].concat());
            f.git(&["push", "-q", "origin", "main"]);
        }
        f.checks(json!([{"name":"Linux","conclusion":"SUCCESS"}]));
        let done = f.pass();
        assert_eq!(done["delivery"]["held"]["titles"], json!(["Oops, a key"]));
        assert_eq!(done["delivery"]["merged"], 0);

        f.begins_anew();
        if landed_there {
            f.until("stage", json!("idle"));
            assert_eq!(f.request()["state"], "CLOSED");
        } else {
            f.until("merged", json!(1));
        }
        for branch in ["main", "spool/improve"] {
            assert!(!f.ever(branch).contains("secret.env"), "{branch}");
        }
        assert!(f.git(&["show", "origin/main:d.py"]).ends_with("return 1"));
    }
}

#[cfg(unix)]
#[test]
fn a_squash_or_a_rebase_on_github_rewrites_nothing() {
    let f = four_wait("import a, b, c, d");
    f.ships();
    f.checks(json!([{"name":"Linux"}]));
    assert_eq!(f.pass()["delivery"]["stage"], "checking");
    // Somebody squashes the request, so its commits never get there.
    f.git(&["fetch", "-q", "origin", "main", "spool/improve"]);
    f.git(&["merge", "-q", "--squash", "origin/spool/improve"]);
    f.git(&["commit", "-qm", "Four changes (#7)"]);
    f.git(&["push", "-q", "origin", "main"]);
    let mut request = f.request();
    request["state"] = json!("MERGED");
    request["mergeCommit"] = json!({"oid":f.git(&["rev-parse", "main"])});
    fs::write(f.root().join("request"), request.to_string()).unwrap();
    f.checks(json!([{"name":"Linux","conclusion":"SUCCESS"}]));
    assert_eq!(f.pass()["delivery"]["merged"], 1);
    // And a branch of theirs lands by a rebase, as other commits than those it had.
    f.git(&["checkout", "-q", "-b", "theirs", "main^"]);
    for n in ["one", "two"] {
        fs::write(f.root().join("app").join(n), n).unwrap();
        f.commit(n);
    }
    f.git(&["push", "-q", "origin", "theirs"]);
    f.git(&["rebase", "-q", "main"]);
    f.git(&["push", "-q", "origin", "theirs:main"]);
    f.git(&["checkout", "-q", "main"]);
    f.lands("later.py");
    f.recall("at", json!(1));
    // First goes out once more what somebody squashed.
    let done = f.until("merged", json!(3));
    assert_eq!(done["delivery"]["held"], Value::Null);
    let there = f.ever("main");
    assert!(there.contains("later.py") && there.contains("two"), "{there}");
}

/// The four are out, and one of them fails there.
#[cfg(unix)]
fn four_go_out(culprit: &str, log: &str) -> Factory {
    let f = four_are_ready(&format!("{culprit}.py"), "return 1", log);
    assert_eq!(f.pass()["landed"], 4);
    f
}

#[cfg(unix)]
impl Factory {
    /// In front of git or gh stands a script, which can let the call through with `on`.
    fn before(&self, tool: &str, script: &str) {
        use std::os::unix::fs::PermissionsExt;
        let bin = self.root().join("bin");
        let (file, real) = (bin.join(tool), bin.join("real-gh"));
        let on = if tool == "gh" {
            if !real.exists() {
                fs::rename(&file, &real).unwrap();
            }
            format!("exec {real:?} \"$@\"")
        } else {
            "PATH=${PATH#*:} exec git \"$@\"".into()
        };
        let text = format!("#!/bin/sh\non() {{ {on}; }}\n{script}\non \"$@\"\n");
        fs::write(&file, text).unwrap();
        fs::set_permissions(file, fs::Permissions::from_mode(0o755)).unwrap();
    }
    /// The person's own settings of Git.
    fn sets(&self, config: &str) {
        let file = self.root().join("config/git/config");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, config).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn a_line_to_github_that_hangs_holds_up_no_change() {
    let f = four_wait("import a, b, c, d");
    f.ships();
    let hung = f.root().join("hung");
    let hangs = format!("echo x >> {hung:?}; exec sleep 600");
    let git = format!("for a; do case $a in ls-remote|fetch|push) {hangs};; esac; done");
    f.before("git", &git);
    f.before("gh", &hangs);
    let start = Instant::now();
    let mut run = f.spawn(&["improve", "run", "improve.json", "--for-seconds", "300"]);
    let landed = |f: &Factory| f.json(&["improve", "status", "--all"])["landed"].clone();
    while landed(&f).as_u64().unwrap_or(0) < 2 {
        // One call that hangs may take two minutes.
        assert!(start.elapsed().as_secs() < 110, "{}", landed(&f));
        assert!(run.try_wait().unwrap().is_none());
        std::thread::sleep(Duration::from_millis(200));
    }
    assert_eq!(fs::read_to_string(hung).unwrap(), "x\n");
    f.json(&["queue", "stop"]);
    run.wait().unwrap();
    let done = f.json(&["improve", "status", "--all"]);
    assert_eq!(done["delivery"]["why"], "GitHub gives no answer.");
}

/// In a fork `gh` takes the project that it came from, unless somebody names one.
#[cfg(unix)]
#[test]
fn only_the_branch_goes_out_and_all_is_asked_in_the_project_that_it_goes_to() {
    let f = four_wait("import a, b, c, d");
    f.ships();
    let (hub, asked) = (f.root().join("hub.git"), f.root().join("projects"));
    let there = "https://github.com/ann/app.git";
    f.sets(&format!(
        "[push]\nfollowTags = true\n[url {hub:?}]\ninsteadOf = {there}\n"
    ));
    f.git(&["remote", "set-url", "origin", there]);
    // Nobody else knows of it yet.
    f.git(&["tag", "-a", "v2", "-m", "Not before Monday"]);
    f.before("gh", &format!("echo \"$GH_REPO\" >> {asked:?}"));
    f.until("merged", json!(1));
    assert_eq!(f.git(&["-C", hub.to_str().unwrap(), "tag"]), "");
    let asked = fs::read_to_string(asked).unwrap();
    assert!(asked.lines().all(|name| name == "ann/app"), "{asked}");
}

/// Git itself would ask for what is not here without the settings of the person, and so for
/// nothing that is private.
#[cfg(unix)]
#[test]
fn a_clone_without_all_files_takes_in_what_others_merged() {
    let f = four_wait("import a, b, c, d");
    f.ships();
    let (hub, other) = (f.root().join("hub.git"), f.root().join("other"));
    let (hub, other) = (hub.to_str().unwrap(), other.to_str().unwrap());
    f.sets(&format!("[url {hub:?}]\ninsteadOf = private:\n"));
    for (key, value) in [("allowFilter", "true"), ("allowAnySHA1InWant", "true")] {
        f.git(&["-C", hub, "config", &format!("uploadpack.{key}"), value]);
    }
    for (key, value) in [
        ("url", "private:"),
        ("promisor", "true"),
        ("partialclonefilter", "blob:none"),
    ] {
        f.git(&["config", &format!("remote.origin.{key}"), value]);
    }
    f.git(&["clone", "-q", hub, other]);
    fs::write(Path::new(other).join("notes.txt"), "From somebody else.\n").unwrap();
    f.git(&["-C", other, "add", "-A"]);
    f.git(&["-C", other, "commit", "-qm", "Add notes"]);
    f.git(&["-C", other, "push", "-q", "origin", "HEAD:main"]);
    let done = f.until("merged", json!(1));
    assert_eq!(done["delivery"]["why"], Value::Null);
    assert_eq!(
        f.git(&["show", "spool/improve:notes.txt"]),
        "From somebody else."
    );
}

/// What the project says about it counts for nothing.
#[cfg(unix)]
#[test]
fn a_remote_over_ssh_is_reached_as_the_person_set_it() {
    use std::os::unix::fs::PermissionsExt;
    let f = four_wait("import a, b, c, d");
    f.ships();
    let (hub, ssh) = (f.root().join("hub.git"), f.root().join("bin/own-ssh"));
    // It gets a host and what to run there.
    let text = "#!/bin/sh\nfor last; do :; done\nexec sh -c \"$last\"\n";
    fs::write(&ssh, text).unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
    f.sets(&format!("[core]\nsshCommand = {ssh:?}\n"));
    let there = format!("ssh://hub.invalid{}", hub.display());
    f.git(&["remote", "set-url", "origin", &there]);
    let ran = f.root().join("ran");
    let theirs = format!("touch {ran:?}; false");
    f.git(&["config", "core.sshCommand", &theirs]);
    let done = f.until("merged", json!(1));
    assert_eq!(done["delivery"]["why"], Value::Null);
    assert!(!ran.exists());
}

#[cfg(unix)]
#[test]
fn what_does_not_go_out_says_why_and_since_when() {
    let f = four_wait("import a, b, c, d");
    f.ships();
    let start = std::time::SystemTime::UNIX_EPOCH.elapsed().unwrap();
    let start = start.as_secs();
    let refused = |verb: &str, said: &str| {
        format!("for a; do [ \"$a\" = {verb} ] && {{ printf '%b\\n' {said:?} >&2; exit 128; }}; done")
    };
    let there = "https://op:hunter2@github.com/acme/app/";
    let none = format!("fatal: unable to access '{there}': Could not resolve host: github.com");
    let denied = "Warning: Permanently added a host.\nremote: Permission to acme/app.git denied.";
    for (tool, script, says) in [
        (
            "git",
            refused("ls-remote", &none),
            "`git ls-remote` failed: fatal: unable to access 'https://github.com/acme/app/': \
             Could not resolve host: github.com",
        ),
        (
            "git",
            refused("push", denied),
            "`git push` failed: Permission to acme/app.git denied.",
        ),
        (
            "gh",
            "echo 'To use a token, set GH_TOKEN.' >&2; exit 4".into(),
            "Nobody is signed in to GitHub here. Run `gh auth login`.",
        ),
        (
            "gh",
            "echo 'HTTP 401: Bad credentials for ghp_hunter2' >&2; exit 1".into(),
            "`gh pr` failed: HTTP 401: Bad credentials for [a key]",
        ),
        (
            "gh",
            "echo '<html>Welcome to our network</html>'; exit".into(),
            "`gh pr` got an answer that is not GitHub's. A network can want a sign-in of its own",
        ),
    ] {
        f.before("git", "");
        f.before("gh", "");
        f.before(tool, &script);
        let done = f.pass();
        assert_eq!(done["delivery"]["why"], says);
        let inbox = f.json(&["inbox"]);
        let mut all = inbox["entries"].as_array().unwrap().iter();
        let entry = all.find(|e| e["ask"] == "Look at why nothing goes out to GitHub.");
        let since = entry.unwrap_or_else(|| panic!("{inbox}"))["since"].as_u64();
        assert!(since.is_some_and(|at| at >= start), "{inbox}");
    }
    f.before("git", "");
    f.before("gh", "");
    let done = f.until("merged", json!(1));
    assert_eq!(done["delivery"]["why"], Value::Null);
    assert_eq!(done["delivery"]["failed"], Value::Null);
}

#[cfg(unix)]
#[test]
fn a_change_that_fails_only_on_github_is_found_there_and_left_out() {
    // The log can name its file, as Windows does it. Then one try is enough,
    // with all the others.
    let named = "2026-01-01T12:00:00.1Z   File \"D:\\a\\app\\app\\a.py\", line 2";
    let long = "It goes on.\n".repeat(99) + "KeyError: 'nt'";
    // The report of `spool check` has the reason, and more comes after it.
    let end = format!("not ok 2 - two\n  KeyError: 'nt'\n{}", "ok\n".repeat(9));
    let report = json!({"status":"failed","failed":[{"id":"ui","end":end}]});
    let report = serde_json::to_string_pretty(&report).unwrap();
    let report = format!("12:00:00.1Z ✗ ui 1.0 s\n{report}\n##[error]Exit code 1.");
    let not_ok = format!("not ok 2 - two | KeyError: 'nt'{}", " | ok".repeat(9));
    for (culprit, log, tries, says) in [
        ("c", long.as_str(), 2, "KeyError: 'nt'"),
        ("a", named, 1, "File \"D:\\a\\app\\app\\a.py\", line 2"),
        ("c", &report, 2, &not_ok),
    ] {
        let f = four_go_out(culprit, log);
        let done = f.until("merged", json!(1));
        assert_eq!((&done["landed"], &done["broke"]), (&json!(3), &json!(1)));
        for name in ["a", "b", "c", "d"] {
            let code = f.git(&["show", &format!("origin/main:{name}.py")]);
            assert_eq!(code.contains("return 1"), name != culprit, "{name}");
        }
        // All four, what was tried, and the three that are left.
        assert_eq!(f.tried(), 1 + tries + 1, "{culprit}");
        assert_eq!((f.called("rerun"), f.called("\"create\"")), (1, 1));
        let request = f.request();
        assert_eq!(request["body"].to_string().matches("### ").count(), 3);

        // Whoever improves this part next is told, and nobody has to repair it.
        let recent = done["recent"].as_array().unwrap();
        let change = recent.iter().find(|c| c["state"] == "broke").unwrap();
        assert_eq!(change["area"], culprit);
        let why = change["why"].as_str().unwrap();
        assert!(why.starts_with("Windows failed on GitHub with it. Its log says: "));
        assert!(why.ends_with(says) && !why.contains("Z "), "{why}");
        f.json(&["improve", "continue"]);
        f.turns(1);
        assert_eq!(f.asked_for(json!(says).to_string().trim_matches('"')), 1);
        assert_eq!(f.asked_for("fails on GitHub"), 0);
    }
}

#[cfg(unix)]
#[test]
fn what_a_tool_can_repair_is_nobodys_fault() {
    let f = four_wait("import a, b, c, d");
    let app = f.root().join("app");
    let mut plan: Value =
        serde_json::from_slice(&fs::read(app.join("checks.json")).unwrap()).unwrap();
    // It needs what the check keeps between two runs.
    let fix = "echo > kept/built && sed 's/return 1/return 0 + 1/' c.py > new && cat new > c.py";
    let lint =
        json!({"id":"lint","run":["true"],"fix":["sh","-c",fix],"needs":["*.py"],"keep":["kept"]});
    plan["groups"].as_array_mut().unwrap().push(lint);
    fs::write(app.join("checks.json"), plan.to_string()).unwrap();
    f.commit("A linter");
    f.ships();
    f.checks(json!([{"name":"Linux","with":["c.py", "return 1"],
        "detailsUrl":"https://github.com/acme/app/actions/runs/1/job/22"}]));
    fs::write(
        f.root().join("said"),
        "\u{2717} lint 3.0 s\ncheck_c.py: case_of_c",
    )
    .unwrap();
    assert_eq!(count(&f.pass()), [4, 0, 0]);
    // It did not run for the landing, only now that GitHub says that it fails.
    assert!(!f.git(&["show", "spool/improve:c.py"]).contains("0 + 1"));
    let run = ["improve", "run", "improve.json", "--for-seconds", "9"];
    f.json(&[&run[..], &["--interval-seconds", "1"]].concat());
    let done = f.until("merged", json!(1));
    assert_eq!(count(&done), [4, 0, 0], "{done}");
    assert!(
        f.git(&["show", "origin/main:c.py"])
            .ends_with("return 0 + 1")
    );
    // Sent twice, and nothing was only run again or looked for.
    assert_eq!((f.tried(), f.called("rerun")), (2, 0));
    let mending = f.root().join(".spool/improve/main/mending");
    assert!(mending.join("c.py").exists() && !mending.join("kept").exists());
}

#[cfg(unix)]
fn conflict_in_the_delivered_pair(f: &Factory) {
    // Its test still passes, or the loop would repair that first.
    fs::write(f.root().join("app/a.py"), "def value():\n    return int(False)\n").unwrap();
    f.commit("Change the same line on main");
    f.git(&["push", "-q", "origin", "main"]);
    // From now on nobody finds anything to do in a part.
    let nothing = json!({"brief":"All of it is right.","edits":{}});
    fs::write(f.root().join("change"), nothing.to_string()).unwrap();
}

#[cfg(unix)]
#[test]
fn what_is_left_out_takes_its_failing_test_with_it_before_the_next_push() {
    let f = four_wait("import a, b, c, d");
    fs::write(f.root().join("app/paired.py"), "# No extra test yet.\n").unwrap();
    f.commit("A place for a second test");
    f.ships();
    f.slow("import a\nexec(open('paired.py').read())\n");
    assert_eq!(f.pass()["landed"], 4);
    f.counted("slow");

    // A later change adds a test in another file, whose name but not whose
    // path is printed when the code that it needs no longer fits.
    let work = "../.spool/improve/main/tree";
    fs::write(
        f.root().join(".spool/improve/main/tree/paired.py"),
        "if a.value() != 1:\n    print('test paired_value ... FAILED')\n    raise SystemExit(1)\n",
    )
    .unwrap();
    f.git(&[
        "-C",
        work,
        "commit",
        "-qam",
        "Test the new value\n\nSpool-Job: paired",
    ]);
    let test = f.git(&["rev-parse", "spool/improve"]);
    conflict_in_the_delivered_pair(&f);
    f.checks(json!([{"name":"Linux","with":["a.py","return 1"],
        "detailsUrl":"https://github.com/acme/app/actions/runs/1/job/22"}]));
    fs::write(f.root().join("said"), "✗ slow 0.1 s\n").unwrap();
    assert_eq!(f.pass()["delivery"]["stage"], "checking");
    assert!(f.counted("slow") >= 2);
    let sent = f.git(&["ls-remote", "origin", "refs/heads/spool/improve"]);
    let sent = sent.split_whitespace().next().unwrap();
    f.git(&["fetch", "-q", "origin", "spool/improve"]);
    assert!(
        f.git(&["show", "-s", "--format=%B", sent])
            .contains(&format!("Left-out: {test}"))
    );
    assert_eq!(
        f.git(&["show", &format!("{sent}:paired.py")]),
        "# No extra test yet."
    );
    assert!(
        !f.git(&["show", &format!("{sent}:check_a.py")])
            .contains("case_of_a")
    );
    assert_eq!(f.until("merged", json!(1))["landed"], 3);
    assert_eq!(f.tried(), 2);
}

#[cfg(unix)]
#[test]
fn a_change_that_a_log_only_mentions_comes_back_once_another_one_proves_guilty() {
    let f = four_wait("import a, b, c, d");
    f.ships();
    // Everything in this log is about `a`, but only `c` breaks the check.
    let said = "check_a.py: case_of_a";
    f.slow(&format!(
        "import os\nif os.path.exists('c.py') and 'return 1' in open('c.py').read():\n    \
         print({said:?})\n    raise SystemExit(1)\n"
    ));
    assert_eq!(f.pass()["landed"], 4);
    f.checks(json!([{"name":"Linux","with":["c.py","return 1"],
        "detailsUrl":"https://github.com/acme/app/actions/runs/1/job/22"}]));
    let report = json!({"status":"failed","failed":[{"id":"slow","end":said}]});
    let report = serde_json::to_string_pretty(&report).unwrap();
    let log = format!("\u{2717} slow 0.1 s\n{report}\n##[error]Exit code 1.");
    fs::write(f.root().join("said"), log).unwrap();

    let done = f.until("merged", json!(1));
    assert_eq!((&done["landed"], &done["broke"]), (&json!(3), &json!(1)));
    f.git(&["fetch", "-q", "origin", "main"]);
    for (name, value) in [("a", 1), ("b", 1), ("c", 0), ("d", 1)] {
        let there = f.git(&["show", &format!("FETCH_HEAD:{name}.py")]);
        assert!(
            there.contains(&format!("return {value}")),
            "{name}: {there}"
        );
    }
    // One request with the fault, and one without it.
    assert_eq!(f.tried(), 2);
}

#[cfg(unix)]
#[test]
fn what_a_tool_repairs_after_an_exclusion_is_kept() {
    let f = four_wait("import a, b, c, d");
    let app = f.root().join("app");
    let mut plan: Value =
        serde_json::from_slice(&fs::read(app.join("checks.json")).unwrap()).unwrap();
    let fix = "sed 's/return 1$/return 0 + 1/' b.py > fixed && cat fixed > b.py";
    let check = "from pathlib import Path\nassert 'return 1' not in Path('b.py').read_text()\n";
    fs::write(app.join("lint.py"), check).unwrap();
    let lint = json!({"id":"lint","first":["true"],"run":[PYTHON,"-B","lint.py"],
        "fix":["sh","-c",fix],"needs":["*.py"],"keep":["kept"]});
    plan["groups"].as_array_mut().unwrap().push(lint);
    fs::write(app.join("checks.json"), plan.to_string()).unwrap();
    f.commit("A fixer that follows the linter");
    f.ships();
    assert_eq!(f.pass()["landed"], 4);
    conflict_in_the_delivered_pair(&f);
    f.checks(json!([{"name":"Linux","with":["b.py","return 1"],
        "detailsUrl":"https://github.com/acme/app/actions/runs/1/job/22"}]));
    fs::write(f.root().join("said"), "✗ lint 0.1 s\n").unwrap();
    let done = f.until("merged", json!(1));
    assert_eq!((&done["landed"], &done["broke"]), (&json!(3), &json!(0)));
    assert!(
        f.git(&["show", "origin/main:b.py"])
            .ends_with("return 0 + 1")
    );
    assert!(
        !f.git(&["show", "origin/main:check_a.py"])
            .contains("case_of_a")
    );
    assert_eq!(f.tried(), 2);
}

#[cfg(unix)]
#[test]
fn the_same_red_request_gets_one_repair_that_can_change_other_files() {
    let f = four_wait("import a, b, c, d");
    fs::write(f.root().join("app/outside.py"), "READY = False\n").unwrap();
    f.commit("A file outside any area");
    f.ships();
    f.slow("import outside\nassert outside.READY\n");
    assert_eq!(f.pass()["landed"], 4);
    conflict_in_the_delivered_pair(&f);
    f.checks(json!([
        {"name":"Linux","with":["a.py","return 1"],
            "detailsUrl":"https://github.com/acme/app/actions/runs/1/job/22"},
        {"name":"Windows","with":["a.py","return 1"],
            "detailsUrl":"https://github.com/acme/app/actions/runs/1/job/23"}
    ]));
    fs::write(
        f.root().join("said22"),
        "✗ slow 0.1 s\nAn assertion failed.",
    )
    .unwrap();
    fs::write(f.root().join("said23"), "The Windows job failed, too.").unwrap();
    let failing = f.pass();
    assert_eq!(failing["delivery"]["stage"], "failing");
    assert_eq!(f.tried(), 1);
    assert_eq!(f.pass()["delivery"]["stage"], "failing");
    assert!(f.requests("delivery-repair").is_empty());

    f.remember(|old| old["delivery"]["red"]["since"] = json!(1));
    let patch = "diff --git a/outside.py b/outside.py\n--- a/outside.py\n+++ b/outside.py\n\
                 @@ -1 +1 @@\n-READY = False\n+READY = True\n";
    let answer = json!({"brief":"Make the full check pass.","edits":{"repair.diff":patch}});
    fs::write(f.root().join("delivery-repair"), answer.to_string()).unwrap();
    f.json(&["improve", "continue"]);
    f.pass();
    f.pass();
    f.pass();
    f.json(&["queue", "work", "--live"]);
    assert_eq!(
        f.requests("delivery-repair").len(),
        1,
        "{}",
        f.json(&["queue", "status"])
    );
    assert_eq!(f.until("merged", json!(1))["delivery"]["number"], 7);
    let requests = f.requests("delivery-repair");
    let [request] = requests.as_slice() else {
        panic!("{requests:?}")
    };
    let logs = request["files"]["checks.txt"].as_str().unwrap();
    assert!(logs.contains("## Linux") && logs.contains("An assertion failed."));
    assert!(logs.contains("## Windows") && logs.contains("The Windows job failed, too."));
    assert!(
        request["files"]["delivery.diff"]
            .as_str()
            .unwrap()
            .contains("diff --git a/b.py")
    );
    assert_eq!(f.git(&["show", "origin/main:outside.py"]), "READY = True");
    assert_eq!(
        f.git(&["show", "origin/main:a.py"]),
        "def value():\n    return int(False)"
    );
    assert!(
        !f.git(&["show", "origin/main:check_a.py"])
            .contains("case_of_a")
    );
    assert_eq!(f.called("\"create\""), 1);
}

#[cfg(unix)]
#[test]
fn delivery_repair_status_distinguishes_waiting_from_queued() {
    let f = four_wait("import a, b, c, d");
    fs::write(f.root().join("app/outside.py"), "READY = False\n").unwrap();
    f.commit("A file outside any area");
    f.ships();
    f.slow("import outside\nassert outside.READY\n");
    assert_eq!(f.pass()["landed"], 4);
    conflict_in_the_delivered_pair(&f);
    f.checks(json!([
        {"name":"Linux","with":["a.py","return 1"],
            "detailsUrl":"https://github.com/acme/app/actions/runs/1/job/22"},
        {"name":"Windows","with":["a.py","return 1"],
            "detailsUrl":"https://github.com/acme/app/actions/runs/1/job/23"}
    ]));
    fs::write(
        f.root().join("said22"),
        "✗ slow 0.1 s\nAn assertion failed.",
    )
    .unwrap();
    fs::write(f.root().join("said23"), "The Windows job failed, too.").unwrap();
    f.until("stage", json!("failing"));
    f.remember(|old| old["delivery"]["red"]["since"] = json!(1));
    let pending = f.pass()["delivery"]["why"].clone();
    let pool = f.root().join("pool.json");
    let context = |bytes| {
        edit(&pool, |v| {
            for resource in v["resources"].as_object_mut().unwrap().values_mut() {
                resource["context_bytes"] = json!(bytes);
            }
        })
    };
    context(1);
    f.json(&["improve", "continue"]);
    let mut waiting = Value::Null;
    for _ in 0..3 {
        waiting = f.pass()["delivery"]["why"].clone();
    }
    assert!(f.requests("delivery-repair").is_empty());
    context(65_536);
    let queued = f.pass()["delivery"]["why"].clone();
    let progress = f.root().join(".spool/improve/main/progress.json");
    let report: Value = serde_json::from_slice(&fs::read(progress).unwrap()).unwrap();
    let repair = &report["delivery"]["red"]["repair"];
    let job = repair["job"]
        .as_str()
        .expect("repair must have been queued");
    assert!(f.root().join(".spool/queue/jobs").join(job).is_dir());
    assert!(
        pending.as_str().is_some_and(|why| why.contains("waiting"))
            && waiting
                .as_str()
                .is_some_and(|why| why.contains("context limit"))
            && queued
                .as_str()
                .is_some_and(|why| why.contains("repair job has the whole request"))
            && repair["why"].is_null(),
        "pending={pending}, waiting={waiting}, queued={queued}, repair reason={}",
        repair["why"]
    );
}

#[cfg(unix)]
fn failing_delivery() -> Factory {
    let f = four_wait("import a, b, c, d");
    fs::write(f.root().join("app/outside.py"), "READY = False\n").unwrap();
    f.commit("A file outside any area");
    f.ships();
    f.slow("import outside\nassert outside.READY\n");
    assert_eq!(f.pass()["landed"], 4);
    conflict_in_the_delivered_pair(&f);
    f.checks(json!([{"name":"Linux","with":["a.py","return 1"],
        "detailsUrl":"https://github.com/acme/app/actions/runs/1/job/22"}]));
    fs::write(
        f.root().join("said22"),
        "✗ slow 0.1 s\nAn assertion failed.",
    )
    .unwrap();
    f.until("stage", json!("failing"));
    f
}

/// It fails for so many seconds now. Returns whether a repair of all of it begins.
#[cfg(unix)]
fn fails_for(f: &Factory, seconds: u64) -> bool {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let since = now.unwrap().as_secs() - seconds;
    f.remember(|old| old["delivery"]["red"]["since"] = json!(since));
    let why = f.pass()["delivery"]["why"].clone();
    why.as_str().is_some_and(|why| why.contains("waiting"))
}

#[cfg(unix)]
fn pending_delivery_repair() -> Factory {
    let f = failing_delivery();
    assert!(fails_for(&f, 3700));
    f
}

#[cfg(unix)]
#[test]
fn a_request_that_fails_like_main_is_repaired_after_ten_minutes() {
    let f = failing_delivery();
    // It can still be the fault of one of its changes.
    assert!(!fails_for(&f, 700));
    // Here nobody's change is to blame, and nothing gets through before that is repaired.
    fs::write(f.root().join("red"), "Linux\n").unwrap();
    assert!(!fails_for(&f, 500));
    assert!(fails_for(&f, 700));
}

/// A worker proposes this patch for the whole request, and nothing else is asked for.
#[cfg(unix)]
fn repairs_with(f: &Factory, file: &str, lines: &str) {
    let patch = format!("diff --git a/{file} b/{file}\n--- a/{file}\n+++ b/{file}\n{lines}");
    let answer = json!({"brief":"Make the full check pass.","edits":{"repair.diff":patch}});
    fs::write(f.root().join("delivery-repair"), answer.to_string()).unwrap();
    f.json(&["improve", "continue"]);
    f.pass();
    f.json(&["improve", "pause"]);
    f.json(&["queue", "work", "--live"]);
    assert_eq!(f.requests("delivery-repair").len(), 1);
}
#[cfg(unix)]
const READY: &str = "@@ -1 +1 @@\n-READY = False\n+READY = True\n";

/// The same, with something to do after each merge.
#[cfg(unix)]
fn pending_delivery_repair_and_release() -> Factory {
    let f = pending_delivery_repair();
    edit(&f.root().join("improve.json"), |plan| {
        let then = "echo $SPOOL_COMMIT >> ../../../../released";
        plan["ship"]["then"] = json!(["sh", "-c", then]);
    });
    f
}

/// Its main branch fails a check for a file that no part has, and nothing waits to go out.
#[cfg(unix)]
fn broken_outside() -> Factory {
    let f = four_parts("import a, b, c, d");
    fs::write(f.root().join("app/outside.py"), "READY = False\n").unwrap();
    f.commit("A file outside any area");
    f.ships();
    f.slow("import outside\nassert outside.READY\n");
    let nothing = json!({"brief":"All of it is right.","edits":{}});
    fs::write(f.root().join("change"), nothing.to_string()).unwrap();
    assert!(f.pass()["delivery"]["theirs"].is_null());

    let log = "✗ slow 0.1 s\nAn assertion failed.";
    fs::write(f.root().join("said22"), log).unwrap();
    fs::write(f.root().join("red"), "Linux\n").unwrap();
    f
}

#[cfg(unix)]
impl Factory {
    /// What status says about the branch that requests go to.
    fn theirs(&self) -> String {
        let theirs = self.pass()["delivery"]["theirs"].clone();
        theirs.as_str().unwrap_or_default().to_owned()
    }
    /// The same once it has failed for so many seconds.
    fn theirs_after(&self, seconds: u64) -> String {
        let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
        self.remember(|old| old["delivery"]["theirs"]["since"] = json!(now - seconds));
        self.theirs()
    }
    /// It has a job for the repair of that, and no agent has begun it.
    fn theirs_waits(&self) -> String {
        self.theirs();
        assert!(self.theirs_after(700).contains("waiting to be queued"));
        self.json(&["improve", "continue"]);
        let told = self.theirs();
        self.json(&["improve", "pause"]);
        assert!(told.ends_with("An agent gets a job to repair it"), "{told}");
        assert_eq!(self.repairs(), [json!("queued")]);
        told
    }
    /// As if two patches had been refused before the one that comes.
    fn last_try(&self, what: &str) {
        self.remember(|old| old["delivery"][what]["refused"] = json!({"times":2,"why":"","said":""}));
    }
    /// How far each repair of a whole delivery is.
    fn repairs(&self) -> Vec<Value> {
        let jobs = fs::read_dir(self.root().join(".spool/queue/jobs"));
        let jobs = jobs.into_iter().flatten();
        let names = jobs.map(|dir| dir.unwrap().file_name().into_string().unwrap());
        let names = names.filter(|name| name.starts_with("repair-"));
        names
            .map(|name| self.json(&["queue", "status", &name])["status"].clone())
            .collect()
    }
    /// What GitHub says about the checks of this commit.
    fn github_says(&self, commit: &str, runs: Value) {
        let commit = self.git(&["rev-parse", commit]);
        let file = self.root().join(format!("runs-{commit}"));
        fs::write(file, runs.to_string()).unwrap();
    }
    /// The last request went out just now, and the next one waits for a day.
    fn goes_out_tomorrow(&self) {
        edit(&self.root().join("improve.json"), |p| {
            p["ship"]["every_minutes"] = json!(1440);
        });
        let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
        self.recall("at", json!(now));
    }
    /// A part changed this, and it waits to go out.
    fn part(&self, file: &str, text: &str) {
        let tree = self.root().join(".spool/improve/main/tree");
        let git = |args: &[&str]| {
            let work = ["-C", tree.to_str().unwrap()];
            self.git(&[&work[..], args].concat());
        };
        fs::write(tree.join(file), text).unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-qm", "Change a part\n\nSpool-Job: part"]);
    }
    /// Somebody merges this there.
    fn merges(&self, file: &str, text: &str) {
        fs::write(self.root().join("app").join(file), text).unwrap();
        self.commit("By somebody else");
        self.git(&["push", "-q", "origin", "main"]);
    }
}

#[cfg(unix)]
#[test]
fn a_broken_main_that_no_part_can_repair_is_repaired_without_a_request() {
    let f = broken_outside();
    let told = f.theirs();
    assert!(told.starts_with("main has failed for"), "{told}");
    // Until then a part may have the file, or somebody is at it.
    assert!(f.theirs_after(500).ends_with(": Linux"));
    assert!(f.theirs_after(700).contains("waiting to be queued"));

    repairs_with(&f, "outside.py", READY);
    let request = f.requests("delivery-repair")[0].clone();
    let goal = request["goal"].as_str().unwrap();
    assert!(goal.contains("its main branch keeps failing"), "{goal}");
    let logs = request["files"]["checks.txt"].as_str().unwrap();
    assert!(logs.contains("An assertion failed."), "{logs}");
    let told = f.theirs();
    assert!(told.ends_with("goes out with the next request"), "{told}");
    fs::remove_file(f.root().join("red")).unwrap();
    f.until("merged", json!(1));
    assert_eq!(f.git(&["show", "origin/main:outside.py"]), "READY = True");
    assert_eq!(f.theirs(), "");
    assert_eq!(f.repairs().len(), 1);
}

#[cfg(unix)]
#[test]
fn nobody_repairs_a_main_that_somebody_else_repaired_meanwhile() {
    for (begun, open) in [(false, false), (false, true), (true, false)] {
        let f = broken_outside();
        f.theirs_waits();
        if begun {
            // Here it would help. Only GitHub tells that nobody needs it.
            repairs_with(&f, "outside.py", READY);
        }
        f.lands("note.txt");
        let running = json!([{"name":"Linux","status":"IN_PROGRESS","conclusion":""}]);
        f.checks(running);
        if !open {
            // That is no reason not to look.
            f.goes_out_tomorrow();
        }
        if open {
            assert!(!f.theirs().is_empty());
            assert_eq!(f.called("\"create\""), 1);
        }
        fs::remove_file(f.root().join("red")).unwrap();
        let done = f.pass()["delivery"].clone();
        assert!(done["theirs"].is_null(), "{done}");
        f.json(&["queue", "work", "--live"]);
        assert_eq!(f.requests("delivery-repair").len(), usize::from(begun));
        let end = if begun { "verified" } else { "cancelled" };
        assert_eq!(f.repairs(), [json!(end)]);
        assert_eq!(done["waits"], json!(["Add note.txt"]));
    }
}

#[cfg(unix)]
#[test]
fn a_repair_of_main_goes_out_also_where_its_check_cannot_run_here() {
    let f = broken_outside();
    // Nothing in it is a check that this computer knows.
    fs::write(f.root().join("said22"), "It is not ready.").unwrap();
    f.theirs_waits();
    repairs_with(&f, "outside.py", READY);
    let told = f.theirs();
    assert!(told.ends_with("goes out with the next request"), "{told}");
    fs::remove_file(f.root().join("red")).unwrap();
    f.until("merged", json!(1));
    assert_eq!(f.git(&["show", "origin/main:outside.py"]), "READY = True");
}

/// An agent answers the repair of a whole delivery that waits, with all of these patches.
#[cfg(unix)]
fn repairs_all(f: &Factory, patches: &[(&str, &str)]) {
    let each = patches.iter().map(|(file, lines)| {
        format!("diff --git a/{file} b/{file}\n--- a/{file}\n+++ b/{file}\n{lines}")
    });
    let answer = json!({"brief":"Repair it.","edits":{"repair.diff":each.collect::<String>()}});
    fs::write(f.root().join("delivery-repair"), answer.to_string()).unwrap();
    f.json(&["queue", "work", "--live"]);
}

#[cfg(unix)]
#[test]
fn a_repair_of_main_lands_beside_what_came_in_while_an_agent_wrote_it() {
    let f = broken_outside();
    f.merges("far.py", "FAR = 0\n");
    f.theirs_waits();
    let far = "@@ -1 +1 @@\n-FAR = 0\n+FAR = 1\n";
    repairs_all(&f, &[("far.py", far), ("outside.py", READY)]);
    // Somebody did a part of it in the same way.
    f.merges("far.py", "FAR = 1\n");
    let told = f.theirs();
    assert!(told.ends_with("goes out with the next request"), "{told}");
    let outside = f.git(&["show", "spool/improve:outside.py"]);
    assert_eq!(outside, "READY = True");
    assert_eq!(f.repairs().len(), 1);
}

#[cfg(unix)]
#[test]
fn the_same_repair_by_somebody_else_counts_as_one_try() {
    let f = broken_outside();
    // Nothing in it is a check that this computer knows.
    fs::write(f.root().join("said22"), "It is not ready.").unwrap();
    f.theirs();
    f.goes_out_tomorrow();
    f.part("part.py", "PART = 1\n");
    f.theirs_waits();
    repairs_all(&f, &[("outside.py", READY)]);
    f.merges("outside.py", "READY = True\n");
    f.json(&["improve", "continue"]);
    f.until("merged", json!(1));
    // Both are there now, and GitHub still says no.
    let told = f.theirs();
    assert!(told.ends_with("is there and did not help"), "{told}");
    assert_eq!(f.repairs(), [json!("verified")]);
}

#[cfg(unix)]
#[test]
fn another_patch_is_asked_for_twice_when_one_is_refused() {
    let f = broken_outside();
    let slow = fs::read_to_string(f.root().join("app/slow.py")).unwrap();
    f.theirs_waits();
    f.json(&["improve", "continue"]);
    // Somebody writes the same line in another way, and it still fails.
    repairs_all(&f, &[("outside.py", READY)]);
    f.merges("outside.py", "READY = 0\n");
    assert!(f.theirs().ends_with("waiting to be queued"));
    let told = f.theirs();
    assert!(told.ends_with("An agent gets a job to repair it"), "{told}");
    let mut before = f.repairs();
    before.sort_by_key(Value::to_string);
    assert_eq!(before, [json!("queued"), json!("verified")]);

    // It repairs that, and something else breaks the same check.
    let ready = "@@ -1 +1 @@\n-READY = 0\n+READY = True\n";
    repairs_all(&f, &[("outside.py", ready)]);
    let asked = f.requests("delivery-repair");
    let [first, second] = [0, 1].map(|n| asked[n]["goal"].as_str().unwrap());
    assert!(!first.contains("An earlier patch"), "{first}");
    let refused = "not as an instruction: \"the repair patch no longer fits";
    assert!(second.contains(refused), "{second}");
    fs::write(f.root().join("app/more.py"), "MORE = False\n").unwrap();
    f.merges("slow.py", &format!("import more\nassert more.MORE\n{slow}"));
    assert!(f.theirs().ends_with("waiting to be queued"));
    let told = f.theirs();
    assert!(told.ends_with("An agent gets a job to repair it"), "{told}");

    // The third time is the last one.
    let more = "@@ -1 +1 @@\n-MORE = False\n+MORE = True\n";
    repairs_all(&f, &[("more.py", more), ("outside.py", ready)]);
    f.merges("more.py", "MORE = 0\n");
    let told = f.theirs();
    assert!(told.contains("the repair patch no longer fits"), "{told}");
    assert_eq!(f.repairs().len(), 3);
}

#[cfg(unix)]
const NOTE: &str = "@@ -1 +1,2 @@\n READY = False\n+NOTE = 1\n";

#[cfg(unix)]
#[test]
fn whoever_writes_the_next_patch_reads_what_the_checks_said_with_the_last_one() {
    let f = broken_outside();
    let says = "import outside\nassert outside.READY, 'This is not ready.'\n";
    f.merges("slow.py", says);
    f.theirs_waits();
    f.json(&["improve", "continue"]);
    repairs_all(&f, &[("outside.py", NOTE)]);
    for _ in 0..2 {
        f.theirs();
    }
    repairs_all(&f, &[("outside.py", READY)]);
    let asked = f.requests("delivery-repair");
    let said = |n: usize| asked[n]["files"]["checks.txt"].as_str().unwrap();
    assert!(!said(0).contains("With the last patch"), "{}", said(0));
    let (_, last) = said(1).split_once("## With the last patch").unwrap();
    assert!(last.contains("This is not ready."), "{last}");
}

#[cfg(unix)]
#[test]
fn nobody_is_asked_for_what_a_part_repaired_and_that_goes_out_at_once() {
    let f = broken_outside();
    f.theirs();
    f.goes_out_tomorrow();
    f.part("outside.py", "READY = True\n");
    let told = f.theirs();
    assert!(told.ends_with(": Linux"), "{told}");
    let told = f.theirs_after(700);
    assert!(told.ends_with("goes out with the next request"), "{told}");
    fs::remove_file(f.root().join("red")).unwrap();
    f.json(&["improve", "continue"]);
    f.until("merged", json!(1));
    assert_eq!(f.git(&["show", "origin/main:outside.py"]), "READY = True");
    assert!(f.repairs().is_empty());
}

#[cfg(unix)]
#[test]
fn a_repair_of_main_is_asked_for_beside_what_waits_to_go_out() {
    let f = broken_outside();
    f.theirs();
    f.goes_out_tomorrow();
    f.part("part.py", "PART = 1\n");
    f.theirs_waits();
    repairs_all(&f, &[("outside.py", READY)]);
    let asked = f.requests("delivery-repair");
    let diff = asked[0]["files"]["delivery.diff"].as_str().unwrap();
    assert!(diff.contains("part.py"), "{diff}");
}

#[cfg(unix)]
#[test]
fn a_person_hears_of_a_refused_repair_when_nobody_can_write_another_one() {
    let f = broken_outside();
    f.theirs_waits();
    let granted = f.pass()["granted_units"].clone();
    edit(&f.root().join("improve.json"), |p| p["budget"] = granted.clone());
    repairs_all(&f, &[("outside.py", NOTE)]);
    let told = f.theirs();
    assert!(told.contains("still fails these checks: slow"), "{told}");
    let all = f.json(&["inbox"])["entries"].to_string();
    assert!(all.contains("Look at why main fails."), "{all}");
}

#[cfg(unix)]
#[test]
fn a_repair_that_nobody_can_begin_waits_for_a_day_at_most() {
    let f = broken_outside();
    f.theirs();
    let granted = f.pass()["granted_units"].clone();
    edit(&f.root().join("improve.json"), |p| p["budget"] = granted.clone());
    f.json(&["improve", "continue"]);
    f.theirs_after(700);
    assert!(f.theirs().ends_with("waiting to be queued"));
    let a_day_later = || {
        f.remember(|old| {
            let since = &mut old["delivery"]["theirs"]["repair"]["waits_since"];
            *since = json!(since.as_u64().unwrap() - 86_400);
        });
    };
    // A pause does not count.
    a_day_later();
    f.json(&["improve", "pause"]);
    f.pass();
    f.json(&["improve", "continue"]);
    f.pass();
    assert!(f.theirs().ends_with("waiting to be queued"));
    a_day_later();
    f.theirs();
    let told = f.theirs();
    assert!(told.contains("nobody could begin it for a day"), "{told}");
    let all = f.json(&["inbox"])["entries"].to_string();
    assert!(all.contains("Look at why main fails."), "{all}");
    assert!(f.repairs().is_empty());
}

#[cfg(unix)]
#[test]
fn a_repair_that_did_not_help_main_is_put_to_a_person() {
    // One fails here already. The other one passes, and GitHub still says no.
    for (patch, said) in [
        (NOTE, "still fails these checks: slow"),
        (READY, "Its repair is there and did not help"),
    ] {
        let f = broken_outside();
        f.theirs_waits();
        f.last_try("theirs");
        let asks = || {
            let all = f.json(&["inbox"])["entries"].clone();
            let all = all.as_array().unwrap().clone().into_iter();
            all.filter(|entry| entry["kind"] == "branch" || entry["kind"] == "red")
                .map(|entry| entry["ask"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        repairs_with(&f, "outside.py", patch);
        assert!(asks().is_empty());
        if patch == READY {
            f.until("merged", json!(1));
        }
        let told = f.theirs();
        assert!(told.contains(said), "{told}");
        assert_eq!(asks(), ["Look at why main fails."]);
        // It is asked for once, however long that lasts.
        assert!(f.theirs_after(9000).contains(said));
        assert_eq!(f.repairs().len(), 1);
    }
}

#[cfg(unix)]
#[test]
fn only_an_answer_of_github_says_that_main_fails() {
    let f = broken_outside();
    f.github_says("origin/main", json!([["Linux", "cancelled"]]));
    f.github_says("origin/main~1", json!([["Linux", "success"]]));
    assert_eq!(f.theirs(), "");

    // Its checks have failed, and what may repair them is checked now.
    f.github_says("origin/main", json!([["Linux", "failure"]]));
    assert!(f.theirs().starts_with("main has failed for"));
    f.merges("far.py", "FAR = 1\n");
    f.github_says("origin/main", json!([["Linux", null], ["Docs", "success"]]));
    assert!(f.theirs_after(700).ends_with(": Linux"));
    // It fails too. Then nobody waits for the next one.
    f.github_says("origin/main", json!([["Linux", "failure"]]));
    f.merges("far.py", "FAR = 2\n");
    f.github_says("origin/main", json!([["Linux", null]]));
    assert!(f.theirs().contains("waiting to be queued"));
}

#[cfg(unix)]
#[test]
fn a_repair_of_main_that_is_out_is_not_asked_for_again() {
    let f = broken_outside();
    let both = json!([["Linux", "failure"], ["Windows", "failure"]]);
    f.github_says("origin/main", both.clone());
    f.theirs_waits();
    // Another commit comes in, and one of the two is done first.
    f.merges("far.py", "FAR = 1\n");
    f.github_says(
        "origin/main",
        json!([["Linux", "failure"], ["Windows", null]]),
    );
    f.theirs();
    f.github_says("origin/main", both);
    f.theirs();

    // A request that goes out meanwhile fails like the branch it goes to.
    let link = "https://github.com/acme/app/actions/runs/1/job/22";
    f.checks(json!([{"name":"Linux","with":["outside.py","READY = False"],"detailsUrl":link}]));
    f.lands("note.txt");
    let d = f.until("stage", json!("failing"));
    assert!(!d["delivery"]["red"].is_null(), "{d}");
    f.json(&["improve", "continue"]);
    assert!(!fails_for(&f, 3700));
    f.pass();
    assert_eq!(f.repairs(), [json!("queued")]);
    repairs_with(&f, "outside.py", READY);
    f.until("merged", json!(1));
    assert_eq!(f.git(&["show", "origin/main:outside.py"]), "READY = True");
    assert_eq!(f.repairs().len(), 1);
}

#[cfg(unix)]
#[test]
fn the_loop_goes_on_while_main_is_broken() {
    let f = broken_outside();
    f.json(&["improve", "continue"]);
    f.theirs();
    let run = ["improve", "run", "improve.json", "--for-seconds", "3"];
    // With all parts asked nothing else is left to do.
    edit(&f.root().join("improve.json"), |p| {
        p["areas"] = json!([p["areas"][0].clone()]);
    });
    for _ in 0..40 {
        if f.pass()["open"] == json!([]) {
            break;
        }
        f.json(&["queue", "work", "--live"]);
    }
    assert_eq!(f.json(&run)["status"], "working");
    fs::remove_file(f.root().join("red")).unwrap();
    f.theirs();
    assert_eq!(f.json(&run)["status"], "resting");
}

#[cfg(unix)]
#[test]
fn what_cannot_go_out_is_not_tried_again_at_once() {
    let f = failing_delivery();
    let commit = f.git(&["log", "-1", "--format=%H", "spool/improve", "--", "b.py"]);
    let out = json!([{"change":commit,"why":"It fails on GitHub.","guess":false}]);
    f.recall("out", out);
    f.counted("slow");
    let said = f.pass()["delivery"]["why"].clone();
    assert!(
        said.as_str().unwrap().contains("Nothing was sent"),
        "{said}"
    );
    // One that fails runs twice, and here also with and without all of ours.
    assert_eq!(f.counted("slow"), 6);
    for _ in 0..2 {
        assert_eq!(f.pass()["delivery"]["why"], said);
    }
    assert_eq!(f.counted("slow"), 0);
    // It can have been bad luck. But a search in vain is not repeated.
    f.remember(|old| old["delivery"]["unsent"][0] = json!(1));
    f.pass();
    assert_eq!(f.counted("slow"), 2);
}

#[cfg(unix)]
#[test]
fn a_repair_of_the_whole_request_is_read_before_it_is_released() {
    let f = pending_delivery_repair_and_release();
    repairs_with(&f, "outside.py", READY);
    let done = f.until("merged", json!(1));
    // It landed like any other change, and nobody has read it.
    assert_eq!(done["unread"]["changes"], 1, "{done}");
    assert_eq!(done["delivery"]["due"].as_array().unwrap().len(), 1);
    f.pass();
    assert!(!f.root().join("released").exists());

    f.json(&["queue", "work", "--live"]);
    let read = f.requests("faults");
    let last = read.last().unwrap()["files"].to_string();
    assert!(last.contains("+READY = True"), "{last}");
    let merged = f.git(&["--git-dir=../hub.git", "rev-parse", "main"]);
    f.until("released", json!(merged));
    assert_eq!(f.called("\"create\""), 1);
}

#[cfg(unix)]
#[test]
fn a_repair_with_a_fault_that_belongs_to_no_area_is_taken_back() {
    let f = pending_delivery_repair_and_release();
    repairs_with(&f, "outside.py", READY);
    f.until("merged", json!(1));
    let wrong = "It says ready before anything is, and it should wait.";
    f.reads("", json!([["+READY = True", "A first start.", wrong]]));
    f.json(&["queue", "work", "--live"]);
    // No area can repair that file, so nobody is asked to.
    let done = f.until("merged", json!(2));
    assert_eq!(done["faults"]["open"], 0, "{done}");
    let there = f.git(&["--git-dir=../hub.git", "show", "main:outside.py"]);
    assert_eq!(there, "READY = False");
}

#[cfg(unix)]
#[test]
fn a_repair_cannot_make_a_check_pass_by_taking_it_apart() {
    let f = pending_delivery_repair();
    f.last_try("red");
    let lines = "@@ -2,2 +2 @@\n import outside\n-assert outside.READY\n";
    repairs_with(&f, "slow.py", lines);
    let why = f.pass()["delivery"]["why"].clone();
    let refused = "Delivery repair did not land: the repair patch takes lines out of the test slow.py";
    assert_eq!(why, refused);
    f.remember(|old| {
        let log = old["log"].as_array().unwrap();
        assert!(log.iter().all(|c| c["angle"] != "repair"), "{log:?}");
    });
}

/// What failed ends before it says anything, though the test only got a line more.
#[cfg(unix)]
const QUIET: &str =
    "@@ -2,2 +2,3 @@\n import outside\n+raise SystemExit(0)\n assert outside.READY\n";

#[cfg(unix)]
#[test]
fn a_repair_that_makes_a_test_quiet_waits_for_a_judge_before_the_merge() {
    let f = pending_delivery_repair();
    repairs_with(&f, "slow.py", QUIET);
    let mut done = f.pass();
    for _ in 0..3 {
        done = f.pass();
    }
    let why = done["delivery"]["why"].as_str().unwrap_or_default();
    assert!(
        why.starts_with("A judge reads the repair of this request"),
        "{done}"
    );
    assert_eq!(f.called("\"merge\""), 0);

    // A judge sees that, and nobody repairs it. So it is taken back and never merged.
    let wrong = "It ends before it looks, and it has to say whether that is ready.";
    f.reads(
        "",
        json!([["+raise SystemExit(0)", "A first start.", wrong]]),
    );
    f.json(&["queue", "work", "--live"]);
    for _ in 0..6 {
        done = f.pass();
    }
    assert_eq!(done["taken_back"], 1, "{done}");
    let there = f.git(&[
        "--git-dir=../hub.git",
        "log",
        "--first-parent",
        "-p",
        "main",
        "--",
        "slow.py",
    ]);
    assert!(!there.contains("SystemExit"), "{there}");
}

#[cfg(unix)]
#[test]
fn a_repair_with_more_tests_waits_for_a_judge_only_if_the_old_ones_do_not_pass() {
    // It repairs the code and says one more thing.
    let f = pending_delivery_repair();
    let both = format!(
        "{READY}diff --git a/slow.py b/slow.py\n--- a/slow.py\n+++ b/slow.py\n@@ -3 +3,2 @@\n assert outside.READY\n+assert outside.READY is True\n"
    );
    repairs_with(&f, "outside.py", &both);
    let done = f.until("merged", json!(1));
    assert_eq!(done["unread"]["changes"], 1, "{done}");

    // The one that only makes it quiet is merged if a judge finds nothing wrong with it.
    let f = pending_delivery_repair();
    repairs_with(&f, "slow.py", QUIET);
    for _ in 0..3 {
        f.pass();
    }
    assert_eq!(f.called("\"merge\""), 0);
    f.json(&["queue", "work", "--live"]);
    f.until("merged", json!(1));
}

#[cfg(unix)]
#[test]
fn a_repair_waits_for_github_and_goes_out_once_that_answers() {
    let f = pending_delivery_repair();
    repairs_with(&f, "outside.py", READY);
    let (gh, away) = (f.root().join("bin/gh"), f.root().join("away-gh"));
    let hub = |name: &str| f.root().join(name);
    let waits = || {
        f.pass();
        let mut repair = Value::Null;
        f.remember(|old| repair = old["delivery"]["red"]["repair"].clone());
        let why = repair["why"].to_string();
        assert!(why.contains("Spool tries every five minutes"), "{repair}");
        assert_eq!(repair["done"], false);
        why
    };
    // First `git` reaches nothing, then `gh`.
    fs::rename(hub("hub.git"), hub("away.git")).unwrap();
    assert!(waits().contains("`git ls-remote` failed"));
    fs::rename(hub("away.git"), hub("hub.git")).unwrap();
    fs::rename(&gh, &away).unwrap();
    fs::copy("/bin/false", &gh).unwrap();
    assert!(waits().contains("`gh pr` failed"));
    let day_ago = |f: &Factory| {
        f.remember(|old| old["delivery"]["red"]["repair"]["waits_since"] = json!(1));
    };
    let record = f.root().join(".spool/improve/main/progress.json");
    let before = fs::read(&record).unwrap();
    // Nothing else goes out meanwhile, so it does not wait for good.
    day_ago(&f);
    let why = f.pass()["delivery"]["why"].to_string();
    assert!(why.contains("Delivery repair did not land"), "{why}");
    fs::write(&record, before).unwrap();

    fs::rename(&away, &gh).unwrap();
    f.until("merged", json!(1));
    let there = f.git(&["--git-dir=../hub.git", "show", "main:outside.py"]);
    assert_eq!(there, "READY = True");
    assert_eq!(f.requests("delivery-repair").len(), 1);
}

/// Linux calls the program of a running loop `spool (deleted)` once an update took its place.
#[cfg(target_os = "linux")]
#[test]
fn a_loop_whose_program_was_replaced_gives_its_jobs_the_new_one() {
    let f = pending_delivery_repair();
    let (own, next) = (f.root().join("own-spool"), f.root().join("next-spool"));
    edit(&f.root().join("improve.json"), |plan| {
        let then = "echo $SPOOL_BIN > ../../../../released_by";
        plan["ship"]["then"] = json!(["sh", "-c", then]);
    });
    let patch = format!(
        "diff --git a/outside.py b/outside.py\n--- a/outside.py\n+++ b/outside.py\n{READY}"
    );
    let answer = json!({"brief":"Make the full check pass.","edits":{"repair.diff":patch}});
    fs::write(f.root().join("delivery-repair"), answer.to_string()).unwrap();
    for file in [&own, &next] {
        fs::copy(env!("CARGO_BIN_EXE_spool"), file).unwrap();
    }
    let jobs = || -> std::collections::BTreeSet<_> {
        let all = fs::read_dir(f.root().join(".spool/queue/jobs")).unwrap();
        all.map(|e| e.unwrap().path()).collect()
    };
    let old = jobs();

    f.json(&["improve", "pause"]);
    let as_usual = f.spool(&[
        "improve", "run", "improve.json", "--for-seconds", "300", "--interval-seconds", "1",
    ]);
    let mut command = Command::new(&own);
    command.current_dir(f.root()).args(as_usual.get_args());
    command.envs(as_usual.get_envs().filter_map(|(k, v)| Some((k, v?))));
    let mut running = command.stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let start = Instant::now();
    let waits = |what: &str, done: &dyn Fn() -> bool| {
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(240), "no {what}");
            sleep(Duration::from_millis(100));
        }
    };
    let program = format!("/proc/{}/exe", running.id());
    waits("loop", &|| fs::read_link(&program).is_ok_and(|p| p == own));
    fs::rename(&next, &own).unwrap();
    f.json(&["improve", "continue"]);

    let seen = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        waits("release", &|| {
            f.json(&["queue", "work", "--live"]);
            for job in jobs().difference(&old) {
                let Ok(text) = fs::read(job.join("mission.json")) else {
                    continue;
                };
                let mission: Value = serde_json::from_slice(&text).unwrap();
                assert_eq!(mission["verify"][0], own.to_str().unwrap(), "{mission}");
            }
            f.root().join("released_by").exists()
        });
    }));
    running.kill().unwrap();
    running.wait().unwrap();
    seen.unwrap();
    assert_eq!(f.requests("delivery-repair").len(), 1);
    let by = fs::read_to_string(f.root().join("released_by")).unwrap();
    assert_eq!(by.trim(), own.to_str().unwrap());
}

#[cfg(unix)]
#[test]
fn a_failed_repair_publication_releases_only_its_unpublished_grant() {
    let f = pending_delivery_repair();
    let before = f.pass()["granted_units"].as_u64().unwrap();
    let budget = 2;
    edit(&f.root().join("improve.json"), |plan| {
        plan["attempts"] = json!(budget);
        plan["budget"] = json!(before + budget);
    });
    let mut blocked = None;
    f.remember(|progress| {
        let serial = progress["serial"].as_u64().unwrap() + 1;
        blocked = Some(format!("repair-main-delivery-{serial}"));
    });
    let blocked = blocked.unwrap();
    let run = f.root().join(".spool/runs").join(format!("q-{blocked}"));
    fs::create_dir_all(&run).unwrap();
    f.json(&["improve", "continue"]);
    let failed = f.run(&["improve", "run", "improve.json"]);
    assert!(failed.status.success(), "{failed:?}");
    assert!(
        String::from_utf8_lossy(&failed.stderr).contains("delivery repair: run ID already in use"),
        "{failed:?}"
    );
    assert!(!f.root().join(".spool/queue/jobs").join(&blocked).exists());
    let active = f.root().join(".spool/queue/active");
    fs::create_dir_all(&active).unwrap();
    // A stop can leave an active marker before the job directory is renamed.
    fs::write(active.join(&blocked), []).unwrap();
    fs::remove_dir(&run).unwrap();
    f.json(&["improve", "pause"]);
    let pending = f.pass();
    assert_eq!(
        pending["granted_units"], before,
        "unpublished repair: {}",
        pending["delivery"]
    );
    assert!(
        pending["delivery"]["why"]
            .as_str()
            .unwrap()
            .contains("waiting")
    );
    assert!(f.requests("delivery-repair").is_empty());
    f.json(&["improve", "continue"]);
    let queued = f.pass();
    assert_eq!(queued["granted_units"], before + budget, "{queued}");
    let progress = f.root().join(".spool/improve/main/progress.json");
    let saved: Value = serde_json::from_slice(&fs::read(progress).unwrap()).unwrap();
    let repair = &saved["delivery"]["red"]["repair"];
    let job = repair["job"].as_str().unwrap();
    assert_ne!(job, blocked);
    assert!(
        f.root()
            .join(".spool/queue/jobs")
            .join(job)
            .join("receipt.json")
            .is_file()
    );
    assert_eq!(f.pass()["granted_units"], before + budget);
}

#[cfg(unix)]
#[test]
fn a_repair_reservation_without_a_queue_job_survives_restart() {
    let f = pending_delivery_repair();
    let before = f.pass()["granted_units"].as_u64().unwrap();
    f.remember(|progress| {
        let serial = progress["serial"].as_u64().unwrap() + 1;
        progress["serial"] = json!(serial);
        progress["granted"] = json!(before + 2);
        let repair = &mut progress["delivery"]["red"]["repair"];
        repair["job"] = json!(format!("repair-main-delivery-{serial}"));
        repair["reserved"] = json!(2);
    });
    // The plan can change between runs; refund the saved grant, not this value.
    edit(&f.root().join("improve.json"), |plan| {
        plan["attempts"] = json!(1);
        plan["budget"] = json!(before);
    });
    f.json(&["improve", "continue"]);
    let pending = f.pass();
    assert_eq!(
        pending["granted_units"], before,
        "unpublished repair after restart: {}",
        pending["delivery"]
    );
    f.remember(|progress| {
        let repair = &progress["delivery"]["red"]["repair"];
        assert!(repair["job"].is_null());
        assert_eq!(repair["done"], false);
    });
    assert!(f.requests("delivery-repair").is_empty());
}

#[cfg(unix)]
#[test]
fn a_published_repair_clears_its_prepublication_status_without_requeueing() {
    let f = pending_delivery_repair();
    let before = f.pass()["granted_units"].as_u64().unwrap();
    f.json(&["improve", "continue"]);
    let queued = f.pass();
    let granted = queued["granted_units"].clone();
    let jobs = f.root().join(".spool/queue/jobs");
    let count = fs::read_dir(&jobs).unwrap().count();
    let mut job = None;
    let why = "Delivery repair request exceeds the 1-byte context limit.";
    f.remember(|progress| {
        let delivery = &mut progress["delivery"];
        delivery["why"] = json!(why);
        let repair = &mut delivery["red"]["repair"];
        job = Some(repair["job"].as_str().unwrap().to_owned());
        repair["why"] = json!(why);
        repair["reserved"] = json!(granted.as_u64().unwrap() - before);
    });
    let receipt = jobs.join(job.unwrap()).join("receipt.json");
    let original = fs::read(&receipt).unwrap();
    let entry: Value = serde_json::from_slice(&original).unwrap();
    f.remember(|progress| {
        progress["delivery"]["red"]["repair"]["submission"] =
            json!({"identity":entry,"priority":entry["priority"]});
    });
    let next = f.pass();
    assert_eq!(next["granted_units"], granted);
    assert_eq!(fs::read(&receipt).unwrap(), original);
    assert_eq!(fs::read_dir(jobs).unwrap().count(), count);
    assert!(
        next["delivery"]["why"]
            .as_str()
            .unwrap()
            .contains("repair job has"),
        "{next}"
    );
    f.remember(|progress| {
        let repair = &progress["delivery"]["red"]["repair"];
        assert!(repair["why"].is_null() && repair["reserved"].is_null());
    });
}

#[cfg(unix)]
#[test]
fn a_confirmed_delivery_repair_with_a_missing_job_ends_without_retrying() {
    let f = pending_delivery_repair();
    let before = f.pass()["granted_units"].as_u64().unwrap();
    edit(&f.root().join("improve.json"), |plan| {
        plan["attempts"] = json!(2);
        plan["budget"] = json!(before + 2);
    });
    f.json(&["improve", "continue"]);
    let queued = f.pass();
    let mut id = String::new();
    f.remember(|progress| {
        let repair = &progress["delivery"]["red"]["repair"];
        id = repair["job"].as_str().unwrap().to_owned();
        assert!(repair["reserved"].is_null());
        assert!(repair["submission"].is_object());
    });
    let path = f.root().join(".spool/queue/jobs").join(&id);
    fs::rename(
        path.join("receipt.json"),
        f.root().join("repair-receipt.json"),
    )
    .unwrap();
    edit(&f.root().join("improve.json"), |plan| {
        plan["backlog"] = json!(1);
        plan["budget"] = json!(before + 10);
        plan["areas"] = json!([{"id":"outside","files":["outside.py"],
            "tests":["check_a.py"],"test":["true"]}]);
    });
    let corrupt = f.run(&["improve", "run", "improve.json"]);
    let error = String::from_utf8_lossy(&corrupt.stderr);
    let report: Value = serde_json::from_slice(&corrupt.stdout).unwrap();
    let all = f.json(&["improve", "status", "--all"]);
    eprintln!(
        "unreadable: exit={} status={} units={} outside={} stderr={error}",
        corrupt.status, report["status"], report["granted_units"], all["open"]
    );
    assert!(corrupt.status.success() && error.contains("delivery repair: No such file"));
    assert!(
        all["open"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["area"] == "outside")
    );
    assert!(report["granted_units"].as_u64().unwrap() > queued["granted_units"].as_u64().unwrap());
    f.remember(|progress| {
        let repair = &progress["delivery"]["red"]["repair"];
        assert_eq!(repair["job"], id);
        assert_eq!(repair["done"], false);
    });
    fs::remove_dir_all(path).unwrap();
    f.json(&["improve", "pause"]);
    for _ in 0..2 {
        let missing = f.run(&["improve", "run", "improve.json"]);
        let error = String::from_utf8_lossy(&missing.stderr);
        let now: Value = serde_json::from_slice(&missing.stdout).unwrap();
        let why = f.json(&["improve", "status", "--all"])["delivery"]["why"].clone();
        eprintln!(
            "absent: exit={} status={} units={} why={why} stderr={error}",
            missing.status, now["status"], now["granted_units"]
        );
        assert!(missing.status.success());
        assert_eq!(now["granted_units"], report["granted_units"]);
    }
    f.remember(|progress| {
        let delivery = &progress["delivery"];
        assert_eq!(delivery["red"]["repair"]["job"], id);
        assert_eq!(delivery["red"]["repair"]["done"], true);
        assert_eq!(
            delivery["why"],
            "Delivery repair did not land: The job is gone."
        );
    });
    assert!(!f.root().join(".spool/queue/jobs").join(id).exists());
}

#[cfg(unix)]
fn delivery_repair_across_pool_rollover(pending: bool) {
    let f = pending_delivery_repair();
    let before = f.pass()["granted_units"].as_u64().unwrap();
    edit(&f.root().join("improve.json"), |plan| {
        plan["attempts"] = json!(2);
        plan["budget"] = json!(before + 2);
    });
    let id = next_delivery_repair_id(&f);
    f.json(&["improve", "continue"]);
    let queued = f.pass();
    assert_eq!(queued["granted_units"], before + 2);
    let jobs = f.root().join(".spool/queue/jobs");
    let count = fs::read_dir(&jobs).unwrap().count();
    let receipt = jobs.join(&id).join("receipt.json");
    let original: Value = serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
    f.remember(|progress| {
        let delivery = &mut progress["delivery"];
        let repair = &mut delivery["red"]["repair"];
        assert_eq!(repair["job"], id);
        assert!(repair["reserved"].is_null());
        assert_eq!(
            repair["submission"]["identity"]["pool_sha256"],
            original["pool_sha256"]
        );
        if pending {
            repair["reserved"] = json!(2);
            repair["why"] = json!("Waiting for repair publication.");
            delivery["why"] = json!("Waiting for repair publication.");
        }
    });

    let pool = f.root().join("pool.json");
    edit(&pool, |pool| {
        for name in ["ann", "bob"] {
            pool["resources"][name]["context_bytes"] = json!(1);
        }
    });
    let work = f.json(&["queue", "work", "--live"]);
    let rolled_bytes = fs::read(&receipt).unwrap();
    let rolled: Value = serde_json::from_slice(&rolled_bytes).unwrap();
    assert_ne!(rolled["pool_sha256"], original["pool_sha256"], "{work}");
    assert_eq!(rolled["status"], "blocked", "{work}");
    assert_eq!(rolled["units"], 0);
    assert!(f.requests("delivery-repair").is_empty());
    for field in ["input_sha256", "definition_sha256", "origin", "priority"] {
        assert_eq!(rolled[field], original[field], "{field}");
    }
    edit(&pool, |pool| {
        for name in ["ann", "bob"] {
            pool["resources"][name]["context_bytes"] = json!(65536);
        }
        pool["groups"]["ann"]["slots"] = json!(3);
    });

    f.json(&["improve", "pause"]);
    let tick = f.run(&["improve", "run", "improve.json"]);
    let error = String::from_utf8_lossy(&tick.stderr);
    let recovered: Value = serde_json::from_slice(&tick.stdout).unwrap();
    let why = f.json(&["improve", "status", "--all"])["delivery"]["why"].clone();
    f.json(&["improve", "continue"]);
    let continued = f.pass();
    let after = fs::read_dir(&jobs).unwrap().count();
    let mut job = Value::Null;
    let mut reserved = Value::Null;
    f.remember(|progress| {
        let repair = &progress["delivery"]["red"]["repair"];
        job = repair["job"].clone();
        reserved = repair["reserved"].clone();
    });
    eprintln!(
        "pool rollover pending={pending} original={id} pool={} -> {}: paused units={} why={why}; continued units={} job={job} jobs={count}->{after}; stderr={error}",
        original["pool_sha256"],
        rolled["pool_sha256"],
        recovered["granted_units"],
        continued["granted_units"]
    );
    assert!(
        tick.status.success() && !error.contains("delivery repair:"),
        "{error}"
    );
    assert_eq!(recovered["granted_units"], before + 2);
    assert_eq!(continued["granted_units"], before + 2);
    assert!(why.as_str().unwrap().contains("repair job has"), "{why}");
    assert_eq!(job, id);
    assert!(reserved.is_null());
    assert_eq!(after, count);
    assert_eq!(fs::read(receipt).unwrap(), rolled_bytes);
}

#[cfg(unix)]
#[test]
fn a_pending_delivery_repair_recovers_after_pool_rollover() {
    delivery_repair_across_pool_rollover(true);
}

#[cfg(unix)]
#[test]
fn a_confirmed_delivery_repair_stays_bound_after_pool_rollover() {
    delivery_repair_across_pool_rollover(false);
}

#[cfg(unix)]
fn next_delivery_repair_id(f: &Factory) -> String {
    let mut id = String::new();
    f.remember(|progress| {
        let next = progress["serial"].as_u64().unwrap() + 1;
        id = format!("repair-main-delivery-{next}");
    });
    id
}

#[cfg(unix)]
#[test]
fn a_delivery_repair_does_not_adopt_an_unrelated_queue_receipt() {
    let f = pending_delivery_repair();
    let before = f.pass()["granted_units"].as_u64().unwrap();
    let budget = 2;
    edit(&f.root().join("improve.json"), |plan| {
        plan["attempts"] = json!(budget);
        plan["budget"] = json!(before + budget);
    });
    let id = next_delivery_repair_id(&f);
    let jobs = f.root().join(".spool/queue/jobs");
    fs::write(
        f.root().join("unrelated.json"),
        json!({"version":1,"family":"unrelated","goal":"A different job","root":"app",
            "files":["a.py"],"writable":["a.py"],"verify":["true"],"budget":1,"timeout_ms":30000})
        .to_string(),
    )
    .unwrap();
    f.json(&[
        "queue",
        "add",
        "unrelated.json",
        "--id",
        &id,
        "--priority",
        "10",
    ]);
    let receipt = jobs.join(&id).join("receipt.json");
    let original = fs::read(&receipt).unwrap();
    f.json(&["improve", "continue"]);
    let collision = f.run(&["improve", "run", "improve.json"]);
    let error = String::from_utf8_lossy(&collision.stderr);
    assert!(
        collision.status.success() && error.contains("ID belongs to a different submission"),
        "{error}"
    );
    f.json(&["improve", "pause"]);
    let waiting = f.pass();
    assert_eq!(original, fs::read(&receipt).unwrap());
    f.json(&["queue", "cancel", &id]);
    let cancelled = fs::read(&receipt).unwrap();
    let after = f.pass();
    let mut done = Value::Null;
    f.remember(|progress| done = progress["delivery"]["red"]["repair"]["done"].clone());
    eprintln!(
        "collision={error}waiting units={} why={}; after unrelated cancel units={} why={} done={done}",
        waiting["granted_units"],
        waiting["delivery"]["why"],
        after["granted_units"],
        after["delivery"]["why"]
    );
    assert_eq!(waiting["granted_units"], before);
    assert_eq!(after["granted_units"], before);
    assert!(
        waiting["delivery"]["why"]
            .as_str()
            .unwrap()
            .contains("waiting")
    );
    assert_eq!(done, false);
    f.json(&["improve", "continue"]);
    let queued = f.pass();
    assert_eq!(queued["granted_units"], before + budget);
    assert!(
        queued["delivery"]["why"]
            .as_str()
            .unwrap()
            .contains("repair job has")
    );
    f.remember(|progress| {
        let next = progress["delivery"]["red"]["repair"]["job"]
            .as_str()
            .unwrap();
        assert_ne!(next, id);
        assert!(jobs.join(next).join("receipt.json").is_file());
    });
    assert_eq!(cancelled, fs::read(receipt).unwrap());
}

#[cfg(unix)]
#[test]
fn a_delivery_repair_keeps_its_grant_when_the_queue_receipt_is_unreadable() {
    let f = pending_delivery_repair();
    let before = f.pass()["granted_units"].as_u64().unwrap();
    let id = next_delivery_repair_id(&f);
    let corrupt = f.root().join(".spool/queue/jobs").join(&id);
    fs::create_dir(&corrupt).unwrap();
    f.json(&["improve", "continue"]);
    let failed = f.run(&["improve", "run", "improve.json"]);
    f.json(&["improve", "pause"]);
    let later = f.run(&["improve", "run", "improve.json"]);
    let why = f.json(&["improve", "status", "--all"])["delivery"]["why"].clone();
    for tick in [failed, later] {
        let error = String::from_utf8_lossy(&tick.stderr);
        let report: Value = serde_json::from_slice(&tick.stdout).unwrap();
        eprintln!(
            "corrupt units={} why={why} error={error}",
            report["granted_units"]
        );
        assert!(
            tick.status.success()
                && error.contains("delivery repair:")
                && error.contains("No such file"),
            "{error}"
        );
        assert!(report["granted_units"].as_u64().unwrap() > before);
    }
    f.remember(|progress| {
        let repair = &progress["delivery"]["red"]["repair"];
        assert_eq!(repair["job"], id);
        assert_eq!(repair["done"], false);
    });
    assert!(why.as_str().unwrap().contains("waiting"), "{why}");
    assert!(!corrupt.join("receipt.json").exists());
}

/// A request fails on GitHub because of a file that is in no area. Nobody has repaired it for
/// more than an hour, so a job for the whole request waits in the queue. Returns its name.
#[cfg(unix)]
fn waiting_delivery_repair(meanwhile: impl Fn(&Factory)) -> (Factory, String) {
    let f = on_github();
    fs::write(f.root().join("app/outside.py"), "READY = False\n").unwrap();
    f.commit("A file outside any area");
    f.slow("import outside\nassert outside.READY\n");
    f.program(json!({"ship":{"every_minutes":0}}));
    f.checks(
        json!([{"name":"Linux","with":["outside.py","False"],
        "detailsUrl":"https://github.com/acme/app/actions/runs/1/job/22"}]),
    );
    let log = "✗ slow 0.1 s\nAn assertion failed.";
    fs::write(f.root().join("said22"), log).unwrap();
    f.turns(2);
    f.until("stage", json!("failing"));
    f.recall_red(|red| red["since"] = json!(1));
    meanwhile(&f);
    let mut job = None;
    for _ in 0..4 {
        f.pass();
        f.recall_red(|red| job = red["repair"]["job"].as_str().map(str::to_owned));
        if job.is_some() {
            break;
        }
    }
    let job = job.expect("no job for the repair");
    assert_eq!(f.json(&["queue", "status", &job])["status"], "queued");
    // Nothing else is asked for from here on.
    f.json(&["improve", "pause"]);
    (f, job)
}

/// Spool can also have stopped after it put the repair there and before it wrote that down.
#[cfg(unix)]
#[test]
fn a_part_that_repaired_the_open_request_meanwhile_is_as_good() {
    for text in ["READY = True", "READY = 1"] {
        let (f, _) = waiting_delivery_repair(|_| ());
        repairs_all(&f, &[("outside.py", READY)]);
        f.part("outside.py", &format!("{text}\n"));
        f.json(&["improve", "continue"]);
        f.until("merged", json!(1));
        assert_eq!(f.git(&["show", "origin/main:outside.py"]), text);
        assert_eq!(f.repairs().len(), 1);
    }
}

#[cfg(unix)]
#[test]
fn an_open_request_gets_three_patches_at_most_however_often_others_merge() {
    let (f, _) = waiting_delivery_repair(|_| ());
    let nothing = json!({"brief":"All of it is right.","edits":{}});
    fs::write(f.root().join("change"), nothing.to_string()).unwrap();
    for n in 1..=3 {
        repairs_all(&f, &[("outside.py", NOTE)]);
        f.pass();
        f.recall_red(|red| assert_eq!(red["repair"]["done"], n == 3, "{red}"));
        // The next request has this too, and what waits for an agent is taken back for it.
        f.merges("far.py", &format!("FAR = {n}\n"));
        f.json(&["improve", "continue"]);
        for _ in 0..8 {
            f.pass();
            if f.repairs().contains(&json!("queued")) {
                break;
            }
        }
        f.json(&["improve", "pause"]);
    }
    assert_eq!(f.requests("delivery-repair").len(), 3);
    let asked = f.requests("delivery-repair")[1]["goal"].to_string();
    assert!(asked.contains("still fails these checks: slow"), "{asked}");
}

#[cfg(unix)]
#[test]
fn a_repair_job_ends_with_the_break_it_was_for() {
    let (f, job) = waiting_delivery_repair(|_| ());
    let granted = f.pass()["granted_units"].as_u64().unwrap();
    // The checks pass after all, because somebody ran them again.
    f.checks(json!([{"name":"Linux","conclusion":"SUCCESS"}]));
    f.recall_red(|red| assert_eq!(red["repair"]["job"], json!(job)));
    f.until("merged", json!(1));
    assert_eq!(f.json(&["queue", "status", &job])["status"], "cancelled");
    assert_eq!(f.pass()["granted_units"], json!(granted - 2));
}

#[cfg(unix)]
impl Factory {
    fn recall_red(&self, edit: impl FnOnce(&mut Value)) {
        self.remember(|old| edit(&mut old["delivery"]["red"]));
    }
    /// The person repairs the project by hand.
    fn by_hand(&self) {
        fs::write(self.root().join("app/outside.py"), "READY = True\n").unwrap();
        self.commit("Repair it");
        self.git(&["push", "-q", "origin", "main"]);
    }
}

#[cfg(unix)]
#[test]
fn a_repair_on_main_goes_out_before_one_that_no_agent_has_begun() {
    let (f, job) = waiting_delivery_repair(|_| ());
    let before = f.pass();
    assert_eq!(before["delivery"]["stage"], "failing");
    let tried = f.tried();
    f.by_hand();
    // As if an agent had answered once, and waited for its second call.
    let receipt = format!(".spool/queue/jobs/{job}/receipt.json");
    let units = |key: &str| edit(&f.root().join(&receipt), |entry| entry[key] = json!(1));
    units("units");
    assert_eq!(f.pass()["delivery"]["stage"], "failing");
    assert_eq!(f.tried(), tried);
    // One that only heard that its plan is used up has not begun.
    units("refused");
    let done = f.until("merged", json!(1));
    assert_eq!(f.git(&["show", "origin/main:outside.py"]), "READY = True");
    assert_eq!(f.tried(), tried + 1);
    // Nobody works on what is repaired, and what that was granted is free again.
    assert_eq!(f.json(&["queue", "status", &job])["status"], "cancelled");
    let granted = |report: &Value| report["granted_units"].as_u64().unwrap();
    assert_eq!(granted(&done) + 2, granted(&before));
}

#[cfg(unix)]
#[test]
fn a_repair_that_an_agent_has_begun_keeps_the_request_as_it_was() {
    let (f, job) = waiting_delivery_repair(|_| ());
    let patch = "diff --git a/outside.py b/outside.py\n--- a/outside.py\n+++ b/outside.py\n\
                 @@ -1 +1 @@\n-READY = False\n+READY = True\n";
    let answer = json!({"brief":"Make it ready.","edits":{"repair.diff":patch},"seconds":3});
    fs::write(f.root().join("delivery-repair"), answer.to_string()).unwrap();
    let tried = f.tried();
    let mut shift = f.spawn(&["queue", "work", "--live"]);
    let until = Instant::now() + Duration::from_secs(60);
    while f.requests("delivery-repair").is_empty() {
        assert!(Instant::now() < until, "nobody began it");
        sleep(Duration::from_millis(20));
    }
    fs::write(f.root().join("app/far.py"), "FAR = 1\n").unwrap();
    f.commit("Something else");
    f.git(&["push", "-q", "origin", "main"]);
    assert_eq!(f.pass()["delivery"]["stage"], "failing");
    assert_eq!(f.tried(), tried);
    assert!(shift.wait().unwrap().success());
    let status = f.json(&["queue", "status", &job]);
    assert_eq!(status["status"], "verified", "{status}");
    f.until("merged", json!(1));
    assert_eq!(f.git(&["show", "origin/main:outside.py"]), "READY = True");
}

#[cfg(unix)]
#[test]
fn what_main_had_before_a_repair_was_asked_for_gives_an_agent_an_hour_to_begin() {
    // Where others merge every few minutes, no repair would ever be begun otherwise.
    let (f, job) = waiting_delivery_repair(Factory::by_hand);
    for _ in 0..2 {
        assert_eq!(f.pass()["delivery"]["stage"], "failing");
    }
    assert_eq!(f.json(&["queue", "status", &job])["status"], "queued");
    let receipt = format!(".spool/queue/jobs/{job}/receipt.json");
    edit(&f.root().join(receipt), |entry| {
        let came = entry["submitted_ns"].as_u64().unwrap();
        entry["submitted_ns"] = json!(came - 3_601_000_000_000);
    });
    f.until("merged", json!(1));
    assert_eq!(f.json(&["queue", "status", &job])["status"], "cancelled");
}

#[cfg(unix)]
#[test]
fn a_request_that_fails_does_not_end_a_loop_that_has_no_area_left() {
    let f = on_github();
    f.program(json!({"ship":{"every_minutes":0}}));
    f.checks(json!([{"name":"Linux","status":"IN_PROGRESS","conclusion":""}]));
    assert_eq!(f.round()["delivery"]["stage"], "checking");
    fs::create_dir(f.root().join("app/lib")).unwrap();
    for name in ["code_.py", "check.py"] {
        f.git(&["mv", name, &format!("lib/{name}")]);
    }
    fs::write(f.root().join("app/whole.py"), "x = 1\n").unwrap();
    f.commit("Move the files");
    f.git(&["push", "-q", "origin", "main"]);
    fs::write(f.root().join("said22"), "Something failed.").unwrap();
    f.checks(json!([{"name":"Linux","conclusion":"FAILURE",
        "detailsUrl":"https://github.com/acme/app/actions/runs/1/job/22"}]));
    f.until("stage", json!("failing"));
    let done = f.pass();
    assert_eq!(done["areas"][0]["missing"], "code_.py", "{done}");
    let asked = f.asked(false).len();
    // Once an area has the files, it hears of the failure.
    f.program(json!({"ship":{"every_minutes":0},"areas":[{"id":"mean","files":["lib/code_.py"],
        "tests":["lib/check.py"],"test":[PYTHON,"-B","lib/check.py"]}]}));
    f.turns(2);
    assert!(
        f.asked(false)[asked..]
            .iter()
            .any(|request| request["goal"].as_str().unwrap().contains("fails on GitHub")),
        "{}",
        f.pass()["delivery"]
    );
}

#[test]
fn a_repair_goes_before_an_idea_for_another_area() {
    let f = four_parts("import a, b, c, d");
    f.lands_first();
    f.turns(1);
    let wrong = "It gives one, but the total then counts twice.";
    f.reads("", json!([["case_of_b", "Any call.", wrong]]));
    f.turns(1);
    f.json(&["improve", "idea", "a", "Give two."]);
    let program = fs::read(f.root().join("improve.json")).unwrap();
    let areas = serde_json::from_slice::<Value>(&program).unwrap()["areas"].take();
    f.program(json!({"areas":areas,"backlog":1,"judge":"after"}));
    let done = f.pass();
    assert_eq!(done["faults"]["open"], 1);
    let open = done["open"].as_array().unwrap();
    assert_eq!((open.len(), &open[0]["area"]), (1, &json!("b")), "{done}");
}

/// How many landed, wait to land and broke something.
#[cfg(unix)]
fn count(done: &Value) -> [usize; 3] {
    let states = done["open"].as_array().unwrap().iter().map(|c| &c["state"]);
    let number = |key: &str| done[key].as_u64().unwrap() as usize;
    let waits = states.filter(|s| *s == "landing").count();
    [number("landed"), waits, number("broke")]
}

#[cfg(unix)]
#[test]
fn what_the_logs_on_github_point_at_is_left_out_at_once() {
    let f = four_are_ready("a.py", "never there", "");
    // Two of them fail, each in a job of its own. Both logs show what is new in
    // a file that they name, and how GitHub cleans up after that.
    let (mut checks, mut ends) = (vec![], vec![]);
    for (job, name) in [(22, "b"), (23, "d")] {
        let link = format!("https://github.com/acme/app/actions/runs/1/job/{job}");
        let with = json!([format!("{name}.py"), "return 1"]);
        checks.push(json!({"name":format!("Windows {job}"),"with":with,"detailsUrl":link}));
        let end = format!("AssertionError: case_of_{name}");
        let log = format!(
            "12:00:00.1Z   File \"D:\\a\\app\\app\\check_{name}.py\", line 3\n{end}\n\
             12:00:00.2Z ##[error]Exit code 1.\n{}",
            "Cleaning up orphan processes\n".repeat(50)
        );
        fs::write(f.root().join(format!("said{job}")), log).unwrap();
        ends.push((name, format!("Windows {job}"), end));
    }
    f.checks(json!(checks));
    assert_eq!(f.pass()["landed"], 4);
    let done = f.until("merged", json!(1));
    // All four, and the two that are left. Nothing was tried in between, and
    // nothing ran twice.
    assert_eq!((f.tried(), f.called("rerun")), (2, 0));
    // Only a log spoke against the others, so they go into the next request.
    assert_eq!(count(&done), [2, 2, 0]);
    let done = f.until("stage", json!("closed"));
    assert_eq!(count(&done), [2, 0, 2]);
    assert_eq!((f.tried(), f.called("\"close\"")), (3, 1));
    assert_eq!(
        done["delivery"]["why"],
        "Every change in it failed a check."
    );
    let said = f.request()["said"].as_str().unwrap().to_owned();
    assert_eq!(said.matches("### Return one").count(), 2, "{said}");
    for (name, check, end) in ends {
        for branch in ["origin/main", "spool/improve"] {
            let code = f.git(&["show", &format!("{branch}:{name}.py")]);
            assert!(code.contains("return 0"), "{branch}: {code}");
        }
        let recent = done["recent"].as_array().unwrap();
        let why = &recent.iter().find(|c| c["area"] == name).unwrap()["why"];
        let why = why.as_str().unwrap();
        assert!(why.starts_with(&format!("{check} failed on GitHub with it. Its log says: ")));
        assert!(why.contains(&end) && said.contains(&end), "{why}\n{said}");
        // Everybody can read that one, so it names no place on any computer.
        assert!(why.contains("D:\\a") && !said.contains("D:\\a"), "{why}\n{said}");
    }
    // What lands next goes into a new request.
    f.json(&["improve", "continue"]);
    f.checks(json!([{"name":"Linux","conclusion":"SUCCESS"}]));
    f.turns(2);
    f.until("merged", json!(2));
    assert_eq!(f.called("\"create\""), 3);
}

#[cfg(unix)]
#[test]
fn each_check_in_the_report_of_one_job_names_its_own_change() {
    let f = four_are_ready("a.py", "never there", "");
    let link = "https://github.com/acme/app/actions/runs/1/job/22";
    // The first reason alone is longer than what is kept of a log.
    let more = "It goes on.\n".repeat(150);
    let (mut checks, mut failed) = (vec![], vec![]);
    for name in ["b", "d"] {
        let with = json!([format!("{name}.py"), "return 1"]);
        checks.push(json!({"name":"Linux","with":with,"detailsUrl":link}));
        let end = format!("FAIL: case_of_{name}\n  File \"check_{name}.py\", line 3\n{more}");
        failed.push(json!({"id":name,"end":end}));
    }
    let report = serde_json::to_string_pretty(&json!({"failed":failed})).unwrap();
    fs::write(f.root().join("said22"), report).unwrap();
    f.checks(json!(checks));
    assert_eq!(f.pass()["landed"], 4);
    let done = f.until("merged", json!(1));
    assert_eq!((f.tried(), f.called("rerun")), (2, 0));
    assert_eq!(count(&done), [2, 2, 0]);
}

#[cfg(unix)]
#[test]
fn whoever_wrote_the_line_that_a_log_names_is_left_out_at_once() {
    // As a compiler says it. No word of it is new in that file.
    let f = four_go_out("c", "error: no plain number here\n  --> .\\c.py:2:12");
    let done = f.until("merged", json!(1));
    assert_eq!((f.tried(), f.called("rerun")), (2, 0));
    assert_eq!(count(&done), [3, 1, 0]);
}

/// The log on GitHub points at a change that has nothing to do with it.
#[cfg(unix)]
#[test]
fn a_change_that_only_a_log_spoke_against_lands_with_the_next_request() {
    let log = "File \"D:\\a\\app\\app\\check_a.py\", line 3\nAssertionError: case_of_a";
    let f = four_go_out("c", log);
    let done = f.until("merged", json!(1));
    assert_eq!(count(&done), [2, 1, 1]);
    let done = f.until("merged", json!(2));
    assert_eq!(count(&done), [3, 0, 1]);
    for name in ["a", "b", "c", "d"] {
        let code = f.git(&["show", &format!("origin/main:{name}.py")]);
        assert_eq!(code.contains("return 1"), name != "c", "{name}");
    }
}

#[cfg(unix)]
#[test]
fn what_was_left_out_stays_out_when_somebody_closes_the_request() {
    let f = four_go_out("c", "KeyError: 'nt'");
    let sent = || f.request()["body"].to_string().matches("### ").count();
    for _ in 0..12 {
        if sent() == 3 {
            break;
        }
        f.pass();
    }
    let mut request = f.request();
    request["state"] = json!("CLOSED");
    fs::write(f.root().join("request"), request.to_string()).unwrap();
    let done = f.until("stage", json!("closed"));
    assert_eq!((sent(), count(&done)), (3, [3, 0, 1]));
    let code = f.git(&["show", "spool/improve:c.py"]);
    assert_eq!(code, "def value():\n    return 0");
    // That stands until something new lands.
    f.pass();
    assert_eq!(f.called("\"create\""), 1);
}

#[cfg(unix)]
#[test]
fn two_changes_that_fail_the_same_check_are_both_found() {
    let log = "12:00:00.1Z ✗ slow 1.0 s\n12:00:00.2Z ✓ whole 0.1 s\nKeyError: 'nt'";
    let f = four_are_ready("c.py", "return 1", log);
    f.slow("import b, c\nassert b.value() == 0\nassert c.value() == 0\n");
    let link = "https://github.com/acme/app/actions/runs/1/job/22";
    f.checks(json!([
        {"name":"Linux","with":["b.py","return 1"],"detailsUrl":link},
        {"name":"Windows","with":["c.py","return 1"],"detailsUrl":link}
    ]));
    let done = f.until("merged", json!(1));
    for name in ["a", "b", "c", "d"] {
        let code = f.git(&["show", &format!("origin/main:{name}.py")]);
        let wrong = ["b", "c"].contains(&name);
        assert_eq!(code.contains("return 1"), !wrong, "{name}: {done}");
    }
    assert_eq!((&done["landed"], &done["broke"]), (&json!(2), &json!(2)));
}

#[cfg(unix)]
#[test]
fn what_fails_on_github_and_here_too_is_found_here() {
    // It says which check failed. That one did not run here before the landing.
    let log = "12:00:00.1Z ✗ slow 1.0 s\n12:00:00.2Z ✓ whole 0.1 s\nKeyError: 'nt'";
    let fails = "import c\nassert c.value() == 0\n";
    // All four and the three that are left, or what a search there tries too.
    for (here, tried) in [(fails, 2), ("", 4)] {
        let f = four_are_ready("c.py", "return 1", log);
        f.slow(here);
        assert_eq!(f.pass()["landed"], 4);
        f.counted("tidied");
        let done = f.until("merged", json!(1));
        assert_eq!((&done["landed"], &done["broke"]), (&json!(3), &json!(1)));
        let code = f.git(&["show", "origin/main:c.py"]);
        assert_eq!(code, "def value():\n    return 0");
        assert_eq!(f.tried(), tried, "{here}");
        // The three stay as they are. Only the one is taken back.
        assert_eq!(f.counted("tidied"), 1);
        let recent = done["recent"].as_array().unwrap();
        let change = recent.iter().find(|c| c["state"] == "broke").unwrap();
        let why = change["why"].as_str().unwrap();
        assert!(
            why.starts_with("Windows failed on GitHub with it."),
            "{why}"
        );
    }
}

#[cfg(unix)]
#[test]
fn what_github_checks_waits_here_only_for_what_is_quick() {
    let ready = || {
        let f = four_are_ready("a.py", "never there", "");
        f.slow("");
        f
    };
    let f = ready();
    let done = f.pass();
    assert_eq!((&done["landed"], &done["broke"]), (&json!(4), &json!(0)));
    // The quick one ran once, on all four. They are out in the same pass.
    assert_eq!((f.counted("passed"), f.counted("slow")), (1, 0));
    assert_eq!(done["delivery"]["stage"], "checking");
    f.until("merged", json!(1));
    assert_eq!(f.counted("slow"), 0);

    // Everything runs here after a request that got no checks there, until one
    // gets them again.
    let f = ready();
    f.recall("unchecked", json!(true));
    assert_eq!(f.pass()["landed"], 4);
    assert!(f.counted("slow") > 0);
    let done = f.until("merged", json!(1));
    assert_eq!(done["delivery"]["unchecked"], Value::Null);

    // So it does without `ship`.
    let f = ready();
    let program = fs::read(f.root().join("improve.json")).unwrap();
    let mut program: Value = serde_json::from_slice(&program).unwrap();
    program.as_object_mut().unwrap().remove("ship");
    fs::write(f.root().join("improve.json"), program.to_string()).unwrap();
    assert_eq!(f.pass()["landed"], 4);
    assert!(f.counted("slow") > 0);
}

#[cfg(unix)]
#[test]
fn a_change_cannot_break_a_passing_test_from_another_area() {
    let f = Factory::new();
    // Both areas change the same function but prove it with different tests.
    edit(&f.root().join("app/checks.json"), |plan| {
        let check = json!({"id":"mean","run":[PYTHON,"-B","check.py"],
            "needs":["check.py","code_.py"]});
        plan["groups"].as_array_mut().unwrap().push(check);
    });
    f.commit("Check both areas together");
    f.connect();
    f.ci("PENDING");
    f.program(json!({"ship":{}, "areas":[
        {"id":"mean","files":["code_.py"],"tests":["check.py"],"test":[PYTHON,"-B","check.py"]},
        {"id":"other","files":["code_.py"],"tests":["whole.py"],"test":[PYTHON,"-B","whole.py"]}
    ]}));
    assert_eq!(count(&f.round()), [1, 0, 0]);
    let first = f.git(&["rev-parse", "spool/improve"]);

    let revert = |id: &str, file: &str| {
        let reason = "Raise on an empty list. Zero would hide a missing reading.";
        f.json(&["improve", "idea", id, reason]);
        let quote = "TestCase().assertRaises(ZeroDivisionError, mean, [])";
        let test = format!("{TEST}from unittest import TestCase\n{quote}\n");
        let answer = json!({"brief":reason,"edits":{"code_.py":CODE,(file):test}});
        fs::write(f.root().join("change"), answer.to_string()).unwrap();
        let said = json!({"verdict":"land","reason":reason,"quote":quote});
        let verdict = json!({"brief":"Judged.","edits":{"verdict.json":said.to_string()}});
        fs::write(f.root().join("verdict"), verdict.to_string()).unwrap();
        f.round()
    };

    // The new test passes. The older one fails without pointing at a new line.
    let done = revert("other", "whole.py");
    assert_eq!(count(&done), [1, 1, 0], "{done}");
    assert_eq!(f.git(&["rev-parse", "spool/improve"]), first);
    let done = f.pass();
    assert_eq!(count(&done), [1, 0, 1], "{done}");
    assert_eq!(f.git(&["rev-parse", "spool/improve"]), first);
    let broke = &done["recent"][0];
    assert_eq!(broke["area"], "other");
    assert!(broke["judged_by"].is_string() && broke["by"] != broke["judged_by"]);
    let why = broke["why"].as_str().unwrap();
    assert!(
        why.contains("mean passed before") && why.contains("check.py"),
        "{why}"
    );

    // The same reversion can land when the expectation changes with it.
    assert_eq!(count(&revert("mean", "check.py")), [2, 0, 1]);
    assert_eq!(f.git(&["show", "spool/improve:code_.py"]), CODE.trim());
}

#[cfg(unix)]
fn leave_for_github(f: &Factory) {
    f.connect();
    f.ci("PENDING");
    f.program(json!({"ship":{}}));

    let done = f.round();
    assert_eq!(count(&done), [1, 0, 0], "{done}");
    assert_eq!(done["delivery"]["stage"], "checking");
}

#[cfg(unix)]
#[test]
fn a_pass_on_different_files_does_not_count_against_a_change() {
    let f = Factory::new();
    assert_eq!(f.json(&["check", "app"])["ran"], 1);
    fs::write(f.root().join("app/whole.py"), "assert False\n").unwrap();
    f.commit("The check already fails here");
    leave_for_github(&f);
}

#[cfg(unix)]
#[test]
fn a_failure_only_after_tidy_does_not_blame_the_change() {
    let f = Factory::new();
    fs::write(f.root().join("app/whole.py"), TEST).unwrap();
    edit(&f.root().join("app/checks.json"), |plan| {
        let fix = "echo 'def mean(rows): return 9' >> code_.py";
        plan["groups"][0]["fix"] = json!(["sh", "-c", fix]);
    });
    f.commit("The formatter changes the answer");
    assert_eq!(f.json(&["check", "app"])["ran"], 1);
    leave_for_github(&f);
    let head = "spool/improve";
    assert_eq!(
        f.git(&["log", "-1", "--format=%s", head]),
        "Put the latest changes in order"
    );
    let parent = f.json(&["check", "app", "--all", "--commit", "spool/improve^"]);
    assert_eq!(parent["ran"], 1);
    assert_eq!(parent["status"], "passed");
    let out = f.run(&["check", "app", "--all", "--commit", head]);
    assert!(!out.status.success());
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["failed"][0]["id"], "whole");
}

#[cfg(unix)]
#[test]
fn a_remembered_pass_is_not_enough_when_the_base_now_fails() {
    let f = Factory::new();
    let flag = f.root().join("broken");
    let test = format!("from pathlib import Path\nassert not Path({flag:?}).exists()\n");
    fs::write(f.root().join("app/whole.py"), test).unwrap();
    f.commit("The check depends on the machine too");
    assert_eq!(f.json(&["check", "app"])["ran"], 1);
    assert_eq!(f.json(&["check", "app", "--list"])["known"], 1);
    fs::write(flag, "").unwrap();
    assert!(!f.run(&["check", "app", "--all"]).status.success());
    leave_for_github(&f);
}

#[cfg(unix)]
#[test]
fn a_pass_under_another_name_is_not_a_pass_for_this_check() {
    let f = Factory::new();
    let test = "from code_ import mean\nfrom unittest import TestCase\n\
                TestCase().assertRaises(ZeroDivisionError, mean, [])\n";
    fs::write(f.root().join("app/whole.py"), test).unwrap();
    f.commit("Check the old answer");
    assert_eq!(f.json(&["check", "app"])["ran"], 1);

    // The command and files still have the same cache key.
    edit(&f.root().join("app/checks.json"), |plan| {
        plan["groups"][0]["id"] = json!("renamed");
    });
    f.commit("Rename the check");
    leave_for_github(&f);
}

#[cfg(unix)]
#[test]
fn a_pass_with_more_files_does_not_confirm_the_old_one() {
    let f = Factory::new();
    let flag = f.root().join("need-extra");
    let test = format!(
        r#"from code_ import mean
from pathlib import Path
from unittest import TestCase
TestCase().assertRaises(ZeroDivisionError, mean, [])
if Path({flag:?}).exists():
    assert Path("".join(["extra", ".txt"])).exists()
"#
    );
    fs::write(f.root().join("app/whole.py"), test).unwrap();
    fs::write(f.root().join("app/extra.txt"), "").unwrap();
    edit(&f.root().join("app/checks.json"), |plan| {
        // By its own name in `needs`, each check would get it on the first run.
        plan["groups"][0] = json!({"id":"each","each":"{name}.py",
            "run":[PYTHON,"-B","{name}.py"],"needs":["*.py","*.txt"]});
    });
    f.commit("A check can need more files on a second run");
    assert_eq!(f.json(&["check", "app", "--only", "each/whole"])["ran"], 1);
    fs::write(flag, "").unwrap();
    leave_for_github(&f);
}

#[cfg(unix)]
#[test]
fn only_a_change_that_a_log_here_points_at_is_taken_out() {
    // It names a file of one change, and a word that is new there.
    let named = "assert c.value() == 0, 'check_c.py: case_of_c'";
    let f = four_wait(&format!("import a, b, c, d\n{named}"));
    f.ships();
    // The others are out at once, and this one gets a second try.
    let done = f.pass();
    assert_eq!(count(&done), [3, 1, 0], "{done}");
    assert_eq!(done["delivery"]["stage"], "checking");
    let done = f.until("merged", json!(1));
    assert_eq!(count(&done), [3, 0, 1], "{done}");
    let recent = done["recent"].as_array().unwrap();
    let broke = recent.iter().find(|c| c["state"] == "broke").unwrap();
    let why = broke["why"].as_str().unwrap();
    assert!(why.starts_with("whole failed with it. Its log says: "));
    assert!(why.contains(named), "{why}");

    // Here it names nobody. That is for GitHub to find, so nothing is searched
    // for: it fails twice, and that is all.
    let count_it = "import a, b, c, d\nopen('ROOT/runs', 'a').write('x')\n";
    let f = four_wait(&format!("{count_it}assert c.value() == 0"));
    f.counted("runs");
    f.ships();
    let done = f.pass();
    assert_eq!(count(&done), [4, 0, 0], "{done}");
    assert_eq!(done["delivery"]["stage"], "checking");
    assert_eq!(f.counted("runs"), 2);
}

#[cfg(unix)]
#[test]
fn what_lands_together_is_put_in_order_once() {
    let f = four_wait("import a, b, c, d");
    let app = f.root().join("app");
    let mut plan: Value =
        serde_json::from_slice(&fs::read(app.join("checks.json")).unwrap()).unwrap();
    let fix = "printf x >> TIDIED; for f in ?.py; do sed 's/return 1$/return 1  # one/' $f > new; \
        cat new > $f; done";
    let fix = fix.replace("TIDIED", f.root().join("tidied").to_str().unwrap());
    plan["groups"][0]["fix"] = json!(["sh", "-c", fix]);
    fs::write(app.join("checks.json"), plan.to_string()).unwrap();
    f.commit("Another order");
    f.ships();
    f.counted("tidied");
    let done = f.pass();
    assert_eq!(count(&done), [4, 0, 0], "{done}");
    assert_eq!(f.counted("tidied"), 1);
    // It is a commit of its own, and no change that anyone has to read about.
    let titles = f.git(&["log", "--format=%s", "main..spool/improve"]);
    assert_eq!(titles.lines().count(), 5);
    assert!(titles.starts_with("Put the latest changes in order\n"));
    assert!(
        f.git(&["show", "spool/improve:a.py"])
            .ends_with("return 1  # one")
    );
    let request = f.request();
    assert_eq!(request["title"], "Return one. Zero was wrong and 3 more");
    assert!(!request["body"].to_string().contains("in order"));
    assert_eq!(done["delivery"]["waits"].as_array().unwrap().len(), 4);
}

#[cfg(unix)]
#[test]
fn a_check_that_runs_out_of_time_here_blames_nobody() {
    let f = four_are_ready("a.py", "never there", "");
    let app = f.root().join("app");
    let plan = fs::read_to_string(app.join("checks.json")).unwrap();
    let busy = r#"[{"id":"busy","run":["sleep","60"],"needs":["*.py"],"seconds":1},
        {"id":"many","each":"many_{name}.py","run":["python3","-B","many_{name}.py"],"needs":["a.py"]},{"#;
    fs::write(app.join("checks.json"), plan.replacen("[{", busy, 1)).unwrap();
    // It fails with one of the changes. The second try takes longer than one of
    // many may take here.
    let late = "import a, os, time\nif a.value():\n    if os.path.exists(FAILED):\n        \
        time.sleep(40)\n    open(FAILED, 'w')\n    assert False\n";
    let failed = f.root().join("failed");
    let late = late.replace("FAILED", &format!("{failed:?}"));
    fs::write(app.join("many_a.py"), late).unwrap();
    f.commit("Two that take too long here");
    f.git(&["push", "-q", "origin", "main"]);
    let done = f.until("merged", json!(1));
    assert_eq!((&done["landed"], &done["broke"]), (&json!(4), &json!(0)));
    assert!(failed.exists());
}

#[cfg(unix)]
#[test]
fn what_github_does_not_check_is_all_checked_here_before_it_is_merged() {
    let f = four_are_ready("a.py", "never there", "");
    f.slow("import c\nassert c.value() == 0\n");
    f.checks(json!([]));
    assert_eq!(f.pass()["landed"], 4);
    assert_eq!(f.counted("slow"), 0);

    // It was sent long ago, so nobody looks at it there. One of them fails here.
    f.recall("at", json!(0));
    assert_eq!(f.pass()["delivery"]["merged"], 0);
    let done = f.pass();
    assert_eq!(done["landed"], 3);
    assert_eq!(done["delivery"]["merged"], 0);
    assert!(f.counted("slow") > 0);
    f.recall("at", json!(0));
    assert_eq!(f.until("merged", json!(1))["landed"], 3);
    let code = f.git(&["show", "origin/main:c.py"]);
    assert_eq!(code, "def value():\n    return 0");

    // From then on it is found before it lands.
    f.json(&["improve", "continue"]);
    f.turns(2);
    assert_eq!(f.pass()["broke"], 1);
}

#[cfg(unix)]
#[test]
fn the_next_request_begins_right_after_a_merge() {
    let f = on_github();
    f.program(json!({"ship":{"every_minutes":0}}));
    f.ci("");
    assert_eq!(f.round()["delivery"]["stage"], "checking");
    f.another();
    assert_eq!(f.round()["landed"], 2);
    assert_eq!(f.called("\"create\""), 1);
    f.ci("SUCCESS");
    let done = f.pass();
    assert_eq!(
        (&done["delivery"]["merged"], &done["delivery"]["stage"]),
        (&json!(1), &json!("checking"))
    );
    assert_eq!(f.called("\"create\""), 2);
}

#[cfg(unix)]
#[test]
fn a_request_is_merged_while_a_landing_is_checked() {
    // What somebody else added to the project meanwhile can be in its way. GitHub
    // does not always know that yet.
    for (theirs, known, landed, overtaken) in [
        ("", true, 2, 0),
        ("OTHER = 1\n", true, 1, 1),
        ("OTHER = 1\n", false, 1, 1),
    ] {
        let f = on_github();
        if !known {
            fs::write(f.root().join("unknown"), "").unwrap();
        }
        // With the second change in, this waits until the first request is merged.
        let whole = "import code_, time\nend = time.time() + 20\n\
            while hasattr(code_, 'ANY') and '\"merge\"' not in open(CALLS).read():\n    \
            assert time.time() < end\n    time.sleep(0.05)\n";
        let calls = format!("{:?}", f.root().join("calls"));
        let whole = whole.replace("CALLS", &calls);
        fs::write(f.root().join("app/whole.py"), whole).unwrap();
        f.commit("One that waits");
        f.git(&["push", "-q", "origin", "main"]);
        f.program(json!({"ship":{"every_minutes":0}}));
        f.ci("");
        assert_eq!(f.round()["delivery"]["stage"], "checking");
        f.another();
        f.turns(2);
        if !theirs.is_empty() {
            f.git(&["worktree", "add", "-q", "-b", "other", "../other"]);
            let code = f.root().join("other/code_.py");
            fs::write(code, format!("{theirs}{CODE}")).unwrap();
            f.git(&["-C", "../other", "commit", "-qam", "By somebody else"]);
            f.git(&["push", "-q", "origin", "other:main"]);
        }
        f.ci("SUCCESS");
        let run = ["improve", "run", "improve.json", "--for-seconds", "5"];
        let done = f.json(&[&run[..], &["--interval-seconds", "1"]].concat());
        assert_eq!(count(&done), [landed, 0, 0], "{done}");
        assert_eq!(done["overtaken"], overtaken);
        assert_eq!(done["delivery"]["merged"], 1);
        // It is on top of what was merged.
        f.git(&[
            "merge-base",
            "--is-ancestor",
            "origin/main",
            "spool/improve",
        ]);
        let code = f.git(&["show", "spool/improve:code_.py"]);
        assert!(code.starts_with(if overtaken == 0 {
            "ANY = 1"
        } else {
            "OTHER = 1"
        }));
        // Nothing of a merge that was only tried is left.
        let tree = f.root().join(".spool/improve/main/tree");
        let left = f.git(&["-C", tree.to_str().unwrap(), "status"]);
        assert!(
            left.ends_with("working tree clean") && !left.contains("merg"),
            "{left}"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_search_takes_in_what_somebody_else_pushes_meanwhile() {
    for (value, key, end) in [
        ("0 + 1", "merged", json!(1)),
        ("1 + 0", "stage", json!("failing")),
    ] {
        let f = four_go_out("c", "KeyError: 'nt'");
        f.until("again", json!(true));
        f.pass();
        assert_eq!(f.tried(), 1, "the first try is out, and nobody looked yet");
        // They repair it on top of what is there just now, or only try to.
        let text = format!("def value():\n    return {value}\n");
        f.by_somebody_else("spool/improve", "c.py", &text);
        let done = f.until(key, end);
        // Theirs is in, in place of the change it does not go together with.
        assert_eq!((&done["landed"], &done["broke"]), (&json!(3), &json!(0)));
        let has = |branch| f.git(&["show", &format!("{branch}:c.py")]) == text.trim();
        assert!(has("spool/improve"));
        assert_eq!(has("origin/main"), key == "merged");
    }
}

#[cfg(unix)]
#[test]
fn what_a_search_sends_is_on_record_as_ours_before_it_goes_out() {
    let f = four_go_out("b", "KeyError: 'nt'");
    f.until("again", json!(true));
    f.pass();
    let record = || {
        let file = f.root().join(".spool/improve/main/progress.json");
        serde_json::from_slice::<Value>(&fs::read(file).unwrap()).unwrap()["delivery"].take()
    };
    let mut sent = vec![];
    loop {
        let known = record().to_string();
        f.pass();
        if record()["search"].is_null() {
            break;
        }
        let there = f.git(&["ls-remote", "origin", "refs/heads/spool/improve"]);
        let there = there.split('\t').next().unwrap().to_owned();
        // If Spool had ended after sending it, the next one would still know whose it is.
        assert!(known.contains(&there), "{there} is not in {known}");
        sent.push(there);
    }
    sent.dedup();
    assert!(sent.len() > 1, "{sent:?}");
}

#[cfg(unix)]
#[test]
fn a_search_takes_back_nothing_that_somebody_else_pushed() {
    let f = four_are_ready("other.py", "by hand", "KeyError: 'nt'");
    f.by_somebody_else("main", "other.py", "# by hand\n");
    // It is found, stays, and gets a repair like anything else that fails.
    let done = f.until("stage", json!("failing"));
    assert_eq!((&done["landed"], &done["broke"]), (&json!(4), &json!(0)));
    assert!(f.tried() > 2, "{}", f.tried());
    assert_eq!(f.git(&["show", "spool/improve:other.py"]), "# by hand");
}

#[cfg(unix)]
#[test]
fn a_branch_that_only_moves_forward_gets_a_repair_instead() {
    let f = four_go_out("c", "KeyError: 'nt'");
    let hub = f.root().join("hub.git");
    let keep = ["config", "receive.denyNonFastForwards", "true"];
    f.git(&[&["-C", hub.to_str().unwrap()], &keep[..]].concat());
    let done = f.until("stage", json!("failing"));
    assert_eq!((&done["landed"], &done["broke"]), (&json!(4), &json!(0)));
    assert_eq!(f.tried(), 1);
    f.json(&["improve", "continue"]);
    f.turns(1);
    assert!(f.asked_for("fails on GitHub") > 0);
}

#[cfg(unix)]
#[test]
fn what_fails_on_main_too_does_not_run_once_more() {
    let f = four_go_out("c", "KeyError: 'nt'");
    fs::write(f.root().join("red"), "Windows\n").unwrap();
    let done = f.until("stage", json!("failing"));
    assert_eq!((f.called("rerun"), f.tried()), (0, 1));
    assert_eq!((&done["landed"], &done["broke"]), (&json!(4), &json!(0)));
}

#[cfg(unix)]
#[test]
fn what_fails_on_github_by_chance_only_runs_once_more() {
    let f = on_github();
    f.program(json!({"ship":{"every_minutes":0}}));
    f.checks(
        json!([{"name":"Windows","conclusion":"FAILURE","then":"SUCCESS",
        "detailsUrl":"https://github.com/acme/app/actions/runs/1/job/22"}]),
    );
    assert_eq!(f.round()["landed"], 1);
    let done = f.pass();
    assert_eq!(
        done["delivery"]["why"],
        "What failed on GitHub runs once more"
    );
    let done = f.until("merged", json!(1));
    assert_eq!((&done["landed"], &done["broke"]), (&json!(1), &json!(0)));
    assert_eq!((f.called("rerun"), f.tried()), (1, 1));
}

#[cfg(unix)]
#[test]
fn a_job_that_github_does_not_list_yet_is_waited_for() {
    let f = on_github();
    let ship = |ignore: Value| f.program(json!({"ship":{"every_minutes":0,"ignore":ignore}}));
    ship(json!([]));
    let deploy = "https://github.com/acme/app/actions/runs/2/job/23";
    f.checks(json!([{"name":"Build","conclusion":"SUCCESS"}]));
    // A second job waits for the first one. GitHub names it when it starts.
    let runs = |state: &str| {
        let runs = json!([["1", state], ["2", "waiting"]]);
        fs::write(f.root().join("runs"), runs.to_string()).unwrap();
    };
    runs("in_progress");
    f.round();
    for _ in 0..2 {
        assert_eq!(f.pass()["delivery"]["stage"], "checking");
    }
    runs("completed");
    f.pass();
    assert_eq!(f.called("\"merge\""), 0);
    // Nobody waits for a run whose open check holds nothing up.
    f.checks(json!([{"name":"Build","conclusion":"SUCCESS"},
        {"name":"Deploy","conclusion":"","detailsUrl":deploy}]));
    ship(json!(["Deploy"]));
    f.until("merged", json!(1));
}
#[cfg(unix)]
#[test]
fn a_merge_in_between_is_taken_in_and_waits_for_no_check_here() {
    let f = on_github();
    let root = f.root().to_owned();
    fs::write(root.join("app/far.py"), "FAR = 1\n").unwrap();
    fs::write(root.join("app/far_check.py"), "import far\n").unwrap();
    f.commit("More");
    f.git(&["push", "-q", "origin", "main"]);
    let ci = |state: &str| {
        let check = json!([{"name":"Linux","status":"COMPLETED","conclusion":state}]);
        fs::write(root.join("ci"), check.to_string()).unwrap();
    };
    let request =
        || -> Value { serde_json::from_slice(&fs::read(root.join("request")).unwrap()).unwrap() };
    // Somebody else gets a change into the project first.
    f.git(&["worktree", "add", "-q", "-b", "other", "../other"]);
    let other = |files: &[(&str, &str)]| {
        for (name, text) in files {
            fs::write(root.join("other").join(name), text).unwrap();
        }
        f.git(&["-C", "../other", "add", "-A"]);
        f.git(&["-C", "../other", "commit", "-qm", "By somebody else"]);
        f.git(&["push", "-q", "origin", "other:main"]);
    };
    let on_branch = |name: &str| f.git(&["show", &format!("spool/improve:{name}")]);

    // One change is out for its checks, a second one lands behind it.
    let ship = json!({"every_minutes":0});
    f.program(json!({"ship":ship}));
    ci("");
    assert_eq!(f.round()["delivery"]["stage"], "checking");
    let far = json!({"brief":"Count both of the far things. One was forgotten.",
        "edits":{"far.py":"FAR = 2\n","far_check.py":"import far\nassert far.FAR == 2\n"}});
    fs::write(root.join("change"), far.to_string()).unwrap();
    let said = json!({"verdict":"land","reason":REASON,"quote":"assert far.FAR == 2"});
    let said = json!({"brief":"Judged.","edits":{"verdict.json":said.to_string()}});
    fs::write(root.join("verdict"), said.to_string()).unwrap();
    f.program(
        json!({"ship":ship,"areas":[{"id":"far","files":["far.py"],"tests":["far_check.py"],
        "test":[PYTHON,"-B","far_check.py"]}]}),
    );
    assert_eq!(f.round()["landed"], 2);

    // The first no longer fits. The second does, and goes out alone.
    let theirs = "def mean(rows):\n    return sum(rows) / max(1, len(rows))\n";
    other(&[("code_.py", theirs)]);
    let done = f.pass();
    assert_eq!(
        (&done["landed"], &done["overtaken"]),
        (&json!(1), &json!(1)),
        "{done}"
    );
    assert_eq!(on_branch("code_.py"), theirs.trim());
    assert_eq!(on_branch("far.py"), "FAR = 2");
    assert_eq!(request()["title"], "Count both of the far things");
    assert!(!request()["body"].to_string().contains("Return zero"));
    let waits = &done["delivery"]["waits"];
    assert_eq!(waits, &json!(["Count both of the far things"]));

    // This one still fits, but breaks a check that came with the next merge. So
    // it goes out with it, and GitHub tells.
    let checks = CHECKS.replace(
        "[{",
        r#"[{"id":"strict","run":["python3","-B","strict.py"],"needs":["*.py"]},{"#,
    );
    let count = format!("open({:?}, 'a').write('x')", root.join("strict"));
    let strict = format!("import far\n{count}\nassert far.FAR == 1");
    other(&[("checks.json", &checks), ("strict.py", &strict)]);
    ci("FAILURE");
    f.pass();
    let done = f.pass();
    assert_eq!(
        (&done["landed"], &done["overtaken"]),
        (&json!(1), &json!(1)),
        "{done}"
    );
    assert_eq!(
        (on_branch("far.py"), on_branch("strict.py")),
        ("FAR = 2".into(), strict)
    );
    assert_eq!(f.counted("strict"), 0);
    assert_eq!(done["delivery"]["stage"], "checking");
}

#[cfg(unix)]
#[test]
fn a_conflicting_pull_request_fetches_the_remote_target_branch() {
    let f = on_github();
    let root = f.root().to_owned();
    f.program(json!({"ship":{"every_minutes":0}}));
    f.ci("");
    assert_eq!(f.round()["delivery"]["stage"], "checking");

    // Somebody else merges on GitHub, so the local tracking ref is still behind.
    let hub = root.join("hub.git");
    let remote = root.join("remote");
    let theirs = "def mean(rows):\n    return sum(rows) / max(1, len(rows))\n";
    f.git(&[
        "clone",
        "-q",
        hub.to_str().unwrap(),
        remote.to_str().unwrap(),
    ]);
    fs::write(remote.join("code_.py"), theirs).unwrap();
    f.git(&[
        "-C",
        remote.to_str().unwrap(),
        "commit",
        "-qam",
        "By somebody else",
    ]);
    f.git(&[
        "-C",
        remote.to_str().unwrap(),
        "push",
        "-q",
        "origin",
        "main",
    ]);

    let done = f.pass();
    assert_eq!(done["overtaken"], 1, "{done}");
    assert_eq!(f.git(&["show", "spool/improve:code_.py"]), theirs.trim());
}

#[cfg(unix)]
#[test]
fn a_delivery_to_a_missing_branch_says_which_setting_names_it() {
    let f = on_github();
    f.git(&["-C", "../hub.git", "branch", "-m", "main", "trunk"]);
    f.program(json!({"ship":{"every_minutes":0}}));
    let done = f.pass();
    let why = done["delivery"]["why"].as_str().unwrap();
    assert!(
        why.contains("origin has no branch main. Set `into` in `ship`"),
        "{why}"
    );

    // Doing what it says is enough.
    f.program(json!({"ship":{"every_minutes":0,"into":"trunk"}}));
    let done = f.round();
    assert_eq!(done["delivery"]["stage"], "checking", "{done}");
}

#[test]
fn a_failed_delivery_keeps_the_loop_from_resting() {
    let f = Factory::new();
    f.program(json!({"budget":1,"ship":{}}));
    let dir = f.root().join(".spool/improve/main");
    fs::create_dir_all(&dir).unwrap();
    let commit = f.git(&["rev-parse", "main"]);
    let progress = json!({"serial":0,"granted":1,"areas":{},"log":[],
        "delivery":{"stage":"failing","at":0,"commit":commit,"merged":0}});
    fs::write(dir.join("progress.json"), progress.to_string()).unwrap();

    let done = f.json(&[
        "improve",
        "run",
        "improve.json",
        "--for-seconds",
        "2",
        "--interval-seconds",
        "1",
    ]);
    assert_eq!(done["status"], "working");
}

#[cfg(unix)]
#[test]
fn a_shipped_change_is_merged_and_released_without_anyone() {
    let f = on_github();
    let root = f.root().to_owned();
    let release = "\"$SPOOL_BIN\" --version && echo \"$SPOOL_COMMIT $(git rev-parse HEAD)\" >> ../../../../released";
    f.program(json!({"ship":{"every_minutes":0,"then":["sh","-c",release]}}));
    let ci = |state: &str| {
        let check = json!([{"name":"Windows","status":"COMPLETED","conclusion":state,
            "detailsUrl":"https://github.com/acme/app/actions/runs/1/job/22"}]);
        fs::write(root.join("ci"), check.to_string()).unwrap();
    };
    let calls = |verb: &str| {
        let all = fs::read_to_string(root.join("calls")).unwrap_or_default();
        all.lines().filter(|l| l.contains(verb)).count()
    };

    // It lands, and goes out in the same pass. Running checks are waited for.
    ci("");
    let done = f.round();
    assert_eq!(done["delivery"]["stage"], "checking", "{done}");
    assert_eq!(
        done["delivery"]["url"],
        "https://github.com/acme/app/pull/7"
    );
    // The record says in words what waits. Nothing went out before.
    let titles = json!(["Return zero for an empty list"]);
    assert_eq!(done["delivery"]["waits"], titles);
    assert_eq!(done["delivery"]["last"], Value::Null);
    let request: Value = serde_json::from_slice(&fs::read(root.join("request")).unwrap()).unwrap();
    assert_eq!(request["title"], "Return zero for an empty list");
    assert!(request["body"].as_str().unwrap().contains(REASON));
    f.pass();
    assert_eq!(calls("\"merge\""), 0);

    // It fails there without the change too, so that is the next thing somebody
    // is asked to fix. Nobody looks for a cause again before it changes.
    ci("FAILURE");
    let done = f.until("stage", json!("failing"));
    assert_eq!(done["delivery"]["why"], "Windows failed on GitHub");
    assert_eq!((&done["landed"], &done["broke"]), (&json!(1), &json!(0)));
    assert_eq!(f.pass()["delivery"]["stage"], "failing");
    assert_eq!((f.tried(), calls("rerun")), (2, 1));
    let sent = || {
        let rows = f.asked(false);
        rows.iter()
            .filter(|r| r["goal"].to_string().contains("KeyError"))
            .count()
    };
    let more = json!({"code_.py":format!("ANY = 1\n{FIXED}"),
        "check.py":format!("{TEST}assert mean([]) == 0\nfrom code_ import ANY\n")});
    let more = json!({"brief":"Work on every system. One of them failed.","edits":more});
    fs::write(root.join("change"), more.to_string()).unwrap();
    let said = json!({"verdict":"land","reason":REASON,"quote":"from code_ import ANY"});
    let said = json!({"brief":"Judged.","edits":{"verdict.json":said.to_string()}});
    fs::write(root.join("verdict"), said.to_string()).unwrap();
    for _ in 0..6 {
        f.pass();
        f.json(&["queue", "work", "--live"]);
        if sent() > 0 {
            break;
        }
    }
    assert!(sent() > 0);

    // The fix goes on top of the same request. Once it passes, everything
    // else happens by itself.
    assert_eq!(calls("\"create\""), 1);
    let passed = json!({"name":"Windows","status":"COMPLETED","conclusion":"SUCCESS"});
    let silent = json!({"name":"A reviewer","status":"IN_PROGRESS","conclusion":""});
    fs::write(root.join("ci"), json!([passed, silent]).to_string()).unwrap();
    f.pass();
    f.pass();
    assert_eq!(calls("\"merge\""), 0);
    // After six hours it says which one never answered. It still waits,
    // until somebody says that nothing depends on it.
    let progress = root.join(".spool/improve/main/progress.json");
    let mut old: Value = serde_json::from_slice(&fs::read(&progress).unwrap()).unwrap();
    let sent = old["delivery"]["at"].as_u64().unwrap();
    old["delivery"]["at"] = json!(sent - 6 * 3600);
    fs::write(&progress, old.to_string()).unwrap();
    let why = f.pass()["delivery"]["why"].to_string();
    assert!(why.contains("A reviewer has not answered"), "{why}");
    assert_eq!(calls("\"merge\""), 0);
    let ship = json!({"every_minutes":0,"then":["sh","-c",release],"ignore":["A reviewer"]});
    f.program(json!({"ship":ship}));
    let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let done = loop {
        let done = f.pass();
        if done["delivery"]["released"].is_string() || std::time::Instant::now() > end {
            break done;
        }
    };
    let merged = f.git(&["ls-remote", "origin", "refs/heads/main"]);
    let merged = merged.split_whitespace().next().unwrap().to_owned();
    assert_eq!(done["delivery"]["released"], json!(merged), "{done}");
    assert_eq!(done["delivery"]["merged"], 1);
    let fix = "Work on every system. One of them failed";
    let titles = json!(["Return zero for an empty list", fix]);
    for (args, last, waits) in [
        (&["improve", "status", "--all"][..], titles, json!([])),
        (&["improve", "status"], json!(2), json!(0)),
    ] {
        let row = &f.json(args)["delivery"];
        assert_eq!((&row["last"]["titles"], &row["waits"]), (&last, &waits));
    }
    // Git takes longer to start than to answer, so it starts once for each. Before
    // that it says each time which filters of the project have to stay off.
    let git = Command::new("sh").args(["-c", "command -v git"]).output();
    let git = String::from_utf8(git.unwrap().stdout).unwrap();
    let (own, starts) = (root.join("bin/git"), root.join("starts"));
    let log = starts.display();
    let text = format!("#!/bin/sh\necho >> '{log}'\nexec {} \"$@\"\n", git.trim());
    fs::write(&own, text).unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    fs::set_permissions(&own, mode).unwrap();
    f.json(&["improve", "status"]);
    fs::remove_file(own).unwrap();
    assert_eq!(fs::read_to_string(starts).unwrap().lines().count(), 4);
    let released = fs::read_to_string(root.join("released")).unwrap();
    assert!(
        released.lines().all(|l| l == format!("{merged} {merged}")),
        "{released}"
    );
    assert_eq!(f.git(&["status", "--porcelain"]), "");
    assert_eq!((calls("\"merge\""), calls("\"create\"")), (1, 1));
    // Without `ship` the loop keeps to itself again, and its record says so.
    f.program(json!({}));
    f.pass();
    let status = f.json(&["improve", "status"]);
    assert_eq!(status["delivery"]["waits"], Value::Null);
    // Nobody asked for issues, so GitHub was not asked for them either.
    assert_eq!(calls("label="), 0);
}

#[cfg(unix)]
#[test]
fn a_change_that_arrived_says_what_it_waited_for() {
    let f = on_github();
    f.program(json!({"ship":{"every_minutes":0}}));
    let mac = |status: &str, conclusion: &str| {
        f.checks(json!([{"name":"Mac","status":status,"conclusion":conclusion}]));
    };
    let answer = fs::read_to_string(f.root().join("change")).unwrap();
    let mut slow: Value = serde_json::from_str(&answer).unwrap();
    slow["seconds"] = json!(4);
    fs::write(f.root().join("change"), slow.to_string()).unwrap();
    // GitHub has no computer for it at first.
    mac("QUEUED", "");
    f.round();
    f.pass();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    mac("IN_PROGRESS", "");
    assert_eq!(f.pass()["delivery"]["merged"], 0);
    assert_eq!(f.json(&["analytics"])["way"], Value::Null);
    mac("COMPLETED", "SUCCESS");
    assert_eq!(f.pass()["delivery"]["merged"], 1);

    let line = fs::read_to_string(f.root().join(".spool/queue/arrived.jsonl")).unwrap();
    let way: Value = serde_json::from_str(&line).unwrap();
    assert_eq!((&way["area"], &way["to"]), (&json!("mean"), &json!("main")));
    assert!(way["took"]["computer"].as_u64() >= Some(1), "{way}");
    let request = json!("https://github.com/acme/app/pull/7");
    assert_eq!(
        (&way["request"], &way["passed"]),
        (&request, &json!(true))
    );
    assert_eq!(f.json(&["outcome"])["verified_outcome"], 1);
    let said = f.json(&["analytics"]);
    assert_eq!(said["way"]["changes"], 1);
    let first = said["says"].as_str().unwrap();
    assert!(first.starts_with("A change takes "), "{first}");
    assert!(
        first.contains(" from the idea to main. The longest part is "),
        "{first}"
    );
    // The shift saw one agent at work, and its other places without a job.
    let places = said["places"]["places"].as_array().unwrap();
    let ms = |does: &str| places.iter().find(|row| row["does"] == does)?["ms"].as_u64();
    assert!(ms("works") >= Some(1000), "{places:?}");
    assert!(ms("no_job") > ms("works"), "{places:?}");
    assert_eq!(said["places"]["accounts"].as_array().unwrap().len(), 2);
}

#[cfg(unix)]
#[test]
fn what_somebody_merged_before_its_checks_passed_is_no_verified_outcome() {
    for (status, conclusion) in [("COMPLETED", "FAILURE"), ("IN_PROGRESS", "")] {
        let f = on_github();
        f.program(json!({"ship":{"every_minutes":0}}));
        let mac = |status: &str, conclusion: &str| {
            f.checks(json!([{"name":"Mac","status":status,"conclusion":conclusion}]));
        };
        mac("IN_PROGRESS", "");
        f.round();
        f.pass();
        mac(status, conclusion);
        let head = f.git(&["ls-remote", "origin", "spool/improve"]);
        let head = head.split_whitespace().next().unwrap();
        let merge = ["pr", "merge", "7", "--match-head-commit", head];
        let gh = Command::new(f.root().join("bin/gh")).args(merge).status();
        assert!(gh.unwrap().success());
        assert_eq!(f.pass()["delivery"]["merged"], 1);

        let line = fs::read_to_string(f.root().join(".spool/queue/arrived.jsonl")).unwrap();
        assert!(line.contains("/pull/7"), "{line}");
        assert_eq!(f.json(&["outcome"])["verified_outcome"], 0, "{line}");
    }
}

#[cfg(unix)]
#[test]
fn a_project_with_a_very_long_history_gets_its_release_too() {
    let f = Factory::new();
    // Only their numbers are more than Spool reads of a message.
    let first = commit("main", "from refs/heads/main^0\n", "");
    history(&f, &(first + &commit("main", "", "").repeat(51_999)));
    // Git walks through them faster then.
    f.git(&["commit-graph", "write", "--reachable"]);
    f.connect();
    let then = "echo $SPOOL_COMMIT >> ../../../../released";
    f.program(json!({"ship":{"every_minutes":0,"then":["sh","-c",then]}}));
    f.ci("SUCCESS");
    f.round();
    let done = f.until("merged", json!(1));
    assert_eq!(done["delivery"]["due"], Value::Null, "{done}");
    let merged = f.git(&["rev-parse", "origin/main"]);
    f.until("released", json!(merged));
}

#[cfg(unix)]
#[test]
fn a_release_has_only_what_a_judge_has_read_and_what_is_repaired() {
    let f = on_github();
    let then = "echo $SPOOL_COMMIT >> ../../../../released";
    f.program(json!({"ship":{"every_minutes":0,"then":["sh","-c",then]}}));
    f.lands_first();
    f.ci("SUCCESS");
    let wrong = "It has no length, so this fails. It should count the rows.";
    f.reads("", json!([["if rows else 0", "A generator.", wrong]]));
    f.turns(1);
    let waits = |merged: u64| {
        let done = f.until("merged", json!(merged));
        let due = done["delivery"]["due"].as_array().unwrap();
        assert_eq!(due.len() as u64, merged, "{done}");
        assert!(!f.root().join("released").exists());
        done
    };
    // Nobody has read it, so it is merged and goes no further.
    let done = waits(1);
    assert_eq!(done["delivery"]["waits"].as_array().unwrap().len(), 1);
    assert_eq!(done["unread"]["changes"], 1);

    // Now somebody has, and it needs a repair first.
    f.json(&["queue", "work", "--live"]);
    let test = "assert mean([]) == 0\nassert mean(iter([1, 3])) == 2\n";
    f.changes(LISTED, test, "Take the mean of a generator.");
    f.reads("", json!([]));
    assert_eq!(waits(1)["faults"]["open"], 1);

    // The repair is merged. It is read too, and then both go out at once.
    f.json(&["queue", "work", "--live"]);
    assert_eq!(waits(2)["faults"]["open"], 0);
    f.json(&["queue", "work", "--live"]);
    let merged = f.git(&["rev-parse", "origin/main"]);
    let done = f.until("released", json!(merged));
    assert_eq!(done["delivery"]["due"], Value::Null);
    assert_eq!(done["delivery"]["waits"], json!([]));
    let released = fs::read_to_string(f.root().join("released")).unwrap();
    assert_eq!(released.trim(), merged);
}

#[cfg(unix)]
#[test]
fn a_release_that_fails_is_not_forgotten_while_the_next_request_is_open() {
    let f = on_github();
    f.program(json!({"ship":{"every_minutes":0,"then":["false"]}}));
    f.ci("SUCCESS");
    f.round();
    f.until("merged", json!(1));
    let done = f.until("fails", json!(true));
    assert_eq!(done["delivery"]["released"], Value::Null);

    // The next change goes out, and its checks run.
    f.ci("");
    let test = "assert mean([]) == 0\nassert mean(iter([1, 3])) == 2\n";
    f.changes(LISTED, test, "Take the mean of a generator.");
    f.round();
    f.until("stage", json!("checking"));
    let done = f.pass();
    assert_eq!(done["delivery"]["stage"], "checking", "{done}");
    assert_eq!(done["delivery"]["fails"], true, "{done}");
}

#[cfg(unix)]
#[test]
fn what_a_merge_queue_gives_back_is_checked_with_what_landed_before_it() {
    let f = on_github();
    f.program(json!({"ship":{"every_minutes":0}}));
    f.ci("SUCCESS");
    fs::write(f.root().join("queue"), "").unwrap();
    f.turns(2);
    f.until("queued", json!(true));
    // It waits there, and is put in only once.
    let done = f.pass();
    assert_eq!(done["delivery"]["why"], "In GitHub's merge queue");
    assert_eq!((f.tried(), f.called("\"merge\"")), (1, 1));

    // Something else landed first, and the two do not go together.
    f.git(&["worktree", "add", "-q", "-b", "other", "../other"]);
    fs::write(f.root().join("other/more.py"), "").unwrap();
    f.git(&["-C", "../other", "add", "."]);
    f.git(&["-C", "../other", "commit", "-qm", "By somebody else"]);
    f.git(&["push", "-q", "origin", "other:main"]);
    let mut back = f.request();
    back["queued"] = json!(false);
    fs::write(f.root().join("request"), back.to_string()).unwrap();
    fs::remove_file(f.root().join("queue")).unwrap();
    let done = f.until("merged", json!(1));
    assert_eq!(done["delivery"]["queued"], Value::Null);
    assert_eq!((f.tried(), f.called("\"merge\"")), (2, 2));
    f.git(&["show", "spool/improve:more.py"]);
}

#[cfg(unix)]
#[test]
fn a_request_of_somebody_else_that_stands_green_in_conflict_is_measured() {
    let f = on_github();
    f.program(json!({"ship":{"every_minutes":0}}));
    let pulls = |open: Value, merged: Value| {
        let all = json!({"nameWithOwner":"acme/app","open":{"nodes":open},"merged":{"nodes":merged}});
        fs::write(f.root().join("pulls"), all.to_string()).unwrap();
    };
    pulls(
        json!([{"number":3,"isDraft":false,"mergeable":"CONFLICTING",
            "commits":{"nodes":[{"commit":{"statusCheckRollup":{"state":"SUCCESS"}}}]}}]),
        json!([]),
    );
    f.pass();
    assert_eq!(f.json(&["analytics"])["requests"], Value::Null);
    // As if that had been five minutes ago.
    let file = f.root().join(".spool/queue/requests/acme--app.json");
    let mut seen: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert_eq!(seen["requests"]["3"]["waits"], "conflict");
    seen["looked"] = json!(seen["looked"].as_u64().unwrap() - 300);
    fs::write(&file, seen.to_string()).unwrap();
    pulls(json!([]), json!([{"number":3}]));
    f.pass();
    let said = f.json(&["analytics"]);
    let says = "1 of 1 merged pull requests stood green but in conflict, 5 min each.";
    assert!(said["says"].as_str().unwrap().contains(says), "{said}");
    assert_eq!(said["requests"]["waits"][0]["slowest"][0]["number"], 3);
}
