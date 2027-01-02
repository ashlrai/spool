/// The four can go out, and nothing new is asked for. A check on GitHub fails
/// where this file has this text.
#[cfg(unix)]
fn four_are_ready(file: &str, text: &str, log: &str) -> Factory {
    let f = four_wait("import a, b, c, d");
    f.waits_for_github(file, text, log);
    f
}

#[cfg(unix)]
impl Factory {
    fn waits_for_github(&self, file: &str, text: &str, log: &str) {
        self.ships();
        fs::write(self.root().join("said"), log).unwrap();
        self.checks(
            json!([{"name":"Linux","conclusion":"SUCCESS"}, {"name":"Windows","with":[file, text],
            "detailsUrl":"https://github.com/acme/app/actions/runs/1/job/22"}]),
        );
    }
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
    /// Every file that was ever on a branch at GitHub.
    fn ever(&self, branch: &str) -> String {
        self.git(&["fetch", "-q", "origin", branch]);
        self.git(&["log", "-m", "--format=", "--name-only", "FETCH_HEAD"])
    }
    /// Somebody squashes the request, so its commits never get there.
    fn squashes(&self) {
        self.git(&["fetch", "-q", "origin", "main", "spool/improve"]);
        let own = "main..origin/spool/improve";
        let said = self.git(&["log", "--reverse", "--format=%B", own]);
        self.git(&["merge", "-q", "--squash", "origin/spool/improve"]);
        self.git(&["commit", "-qm", "Four changes (#7)", "-m", &said]);
        self.git(&["push", "-q", "origin", "main"]);
        let mut request = self.request();
        request["state"] = json!("MERGED");
        request["mergeCommit"] = json!({"oid":self.git(&["rev-parse", "main"])});
        fs::write(self.root().join("request"), request.to_string()).unwrap();
    }
    fn begins_anew(&self, without: &str) {
        let inbox = self.json(&["inbox"]);
        let all = inbox["entries"].as_array().unwrap().iter();
        let mut all = all.filter(|entry| entry["id"].to_string().contains("release-"));
        let (Some(entry), None) = (all.next(), all.next()) else {
            panic!("{inbox}")
        };
        assert_eq!(entry["ask"], "Begin Spool's branch anew?");
        let why = entry["why"].as_str().unwrap();
        assert!(why.contains("rewrote origin/main") && why.contains(without), "{why}");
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

    f.begins_anew("Oops, a key");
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
fn a_change_of_spool_that_somebody_takes_out_of_main_by_force_does_not_come_back_either() {
    for squashed in [false, true] {
        let f = four_wait("import a, b, c, d");
        f.ships();
        let before = f.git(&["rev-parse", "main"]);
        if squashed {
            f.checks(json!([{"name":"Linux"}]));
            assert_eq!(f.pass()["delivery"]["stage"], "checking");
            f.squashes();
            f.checks(json!([{"name":"Linux","conclusion":"SUCCESS"}]));
        }
        f.until("merged", json!(1));
        // One more that was never there, and somebody keeps one of the four with a commit of theirs.
        f.lands("later.py");
        f.git(&["fetch", "-q", "origin", "spool/improve"]);
        let own = format!("{before}..FETCH_HEAD");
        let of_a = f.git(&["log", "--reverse", "--format=%H", &own, "--", "a.py"]);
        f.git(&["checkout", "-q", "-B", "main", &before]);
        f.git(&["cherry-pick", of_a.lines().next().unwrap()]);
        f.git(&["push", "-qf", "origin", "main"]);
        let title = if squashed { "Four changes (#7)" } else { "Return one. Zero was wrong" };
        for _ in 0..3 {
            let done = f.pass();
            let held = &done["delivery"]["held"];
            assert_eq!(held["titles"], json!([title]), "{}", done["delivery"]);
            assert_eq!(done["delivery"]["merged"], 1);
            f.recall("at", json!(1));
        }

        f.begins_anew(title);
        let done = f.until("merged", json!(2));
        assert_eq!(done["delivery"]["held"], Value::Null);
        assert_eq!(
            (&done["landed"], &done["refused"]),
            (&json!(1), &json!(3)),
            "{done}"
        );
        assert!(f.ever("main").contains("later.py"));
        for (file, value) in [("a.py", 1), ("b.py", 0), ("c.py", 0), ("d.py", 0)] {
            let there = f.git(&["show", &format!("FETCH_HEAD:{file}")]);
            assert!(there.ends_with(&format!("return {value}")), "{file}: {there}");
        }
        // Whoever is asked next hears that nobody wants it.
        let asked = f.asked(false).len();
        f.json(&["improve", "continue"]);
        f.turns(1);
        let asked = f.asked(false).split_off(asked);
        assert!(!asked.is_empty());
        for one in asked {
            let goal = one["goal"].as_str().unwrap();
            let told = goal.contains("Do not propose these again:")
                && goal.contains("Somebody took it out of the project by force.");
            assert_eq!(told, !goal.contains("check_a.py"), "{goal}");
        }
    }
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

        f.begins_anew("Oops, a key");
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
impl Factory {
    /// Somebody merges the request by hand, so that its commits never get there.
    fn merges_without_its_commits(&self, how: &str) {
        self.git(&["fetch", "-q", "origin", "main", "spool/improve"]);
        self.git(&["reset", "-q", "--hard", "origin/main"]);
        if how == "squash" {
            return self.squashes();
        }
        // As GitHub does it, each one is made again.
        let own = ["rev-list", "--reverse", "--no-merges", "main..origin/spool/improve"];
        for commit in self.git(&own).lines() {
            self.git(&["cherry-pick", "--allow-empty", "--no-commit", commit]);
            self.git(&["commit", "-q", "--allow-empty", "-C", commit, "--reset-author"]);
        }
        self.git(&["push", "-q", "origin", "main"]);
        edit(&self.root().join("request"), |request| {
            request["state"] = json!("MERGED");
            request["mergeCommit"] = json!({"oid":self.git(&["rev-parse", "main"])});
        });
    }
}

#[cfg(unix)]
#[test]
fn a_squash_or_a_rebase_on_github_rewrites_nothing() {
    for how in ["squash", "rebase"] {
        let f = four_wait("import a, b, c, d");
        f.ships();
        f.checks(json!([{"name":"Linux"}]));
        assert_eq!(f.pass()["delivery"]["stage"], "checking");
        // One that builds on them lands here before anybody hears of the merge.
        let twice = "def value():\n    return 1 or 2\n";
        fs::write(f.root().join(".spool/improve/main/tree/a.py"), twice).unwrap();
        f.lands("later.py");
        f.merges_without_its_commits(how);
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
        f.recall("at", json!(1));
        let done = f.until("merged", json!(1));
        assert_eq!(done["delivery"]["held"], Value::Null);
        // What they have there is there, so only the new one goes out.
        assert_eq!((&done["landed"], &done["overtaken"]), (&json!(4), &json!(0)), "{how}");
        assert_eq!(f.request()["title"], "Add later.py", "{how}");
        assert_eq!(f.request()["body"].to_string().matches("### ").count(), 1);
        f.checks(json!([{"name":"Linux","conclusion":"SUCCESS"}]));
        f.until("merged", json!(2));
        let there = f.ever("main");
        assert!(there.contains("later.py") && there.contains("two"), "{there}");
        assert_eq!(f.git(&["show", "origin/main:a.py"]), twice.trim());
    }
}

/// What comes of it is the same as after a merge: nobody does it twice, and it is released only
/// once a judge has read it.
#[cfg(unix)]
#[test]
fn what_is_merged_without_its_commits_has_arrived() {
    for how in ["squash", "rebase"] {
        let f = on_github();
        let then = "echo $SPOOL_COMMIT >> ../../../../released";
        f.program(json!({"ship":{"every_minutes":0,"then":["sh","-c",then]}}));
        f.lands_first();
        f.ci("");
        f.turns(1);
        assert_eq!(f.pass()["delivery"]["stage"], "checking");
        f.merges_without_its_commits(how);
        let merged = f.git(&["rev-parse", "main"]);
        for _ in 0..2 {
            let done = f.pass();
            assert_eq!((&done["landed"], &done["overtaken"]), (&json!(1), &json!(0)), "{how}");
            let delivery = &done["delivery"];
            assert_eq!((&delivery["merged"], &delivery["stage"]), (&json!(1), &json!("idle")));
            assert_eq!(delivery["due"], json!([merged]), "{how}");
            assert!(!f.root().join("released").exists());
        }
        let arrived = fs::read_to_string(f.root().join(".spool/queue/arrived.jsonl")).unwrap();
        assert!(arrived.contains("/pull/7") && arrived.lines().count() == 1, "{arrived}");
        f.mumbles();
        f.json(&["queue", "work", "--live"]);
        f.until("released", json!(merged));
    }
}

#[cfg(unix)]
fn only(f: &Factory, parts: &[&str]) {
    edit(&f.root().join("improve.json"), |program| {
        let areas = program["areas"].as_array_mut().unwrap();
        areas.retain(|area| parts.contains(&area["id"].as_str().unwrap()));
    });
}

/// The same project with a loop of somebody else, who has `login` on GitHub and these parts.
#[cfg(unix)]
fn colleague(of: &Factory, login: &str, parts: &[&str]) -> Factory {
    let f = four_parts("import a, b, c, d");
    only(&f, parts);
    let (app, hub) = (f.root().join("app"), of.root().join("hub.git"));
    fs::remove_dir_all(&app).unwrap();
    of.git(&["clone", "-q", hub.to_str().unwrap(), app.to_str().unwrap()]);
    edit(&f.root().join("improve.json"), |program| {
        program["ship"] = json!({"every_minutes":0});
    });
    fs::create_dir(f.root().join("bin")).unwrap();
    fs::write(f.root().join("bin/gh"), "").unwrap();
    of.before("gh", "LOGIN=ann; export LOGIN");
    let gh = of.root().join("bin/real-gh");
    f.before("gh", &format!("LOGIN={login} exec {gh:?} \"$@\""));
    f
}

#[cfg(unix)]
impl Factory {
    fn branch_there(&self) -> String {
        let status = self.json(&["improve", "status"]);
        let branch = status["delivery"]["branch"].as_str();
        branch.unwrap_or("spool/improve").to_owned()
    }
    /// What GitHub has on a branch, if it has that.
    fn on_hub(&self, what: &str) -> String {
        let hub = self.root().join("hub.git");
        self.git(&["-C", hub.to_str().unwrap(), "show", what])
    }
}

#[cfg(unix)]
#[test]
fn two_people_with_one_branch_hold_each_other_up_no_more() {
    // An app has no login of its own. Then nobody knows at first whose the request is.
    for login in ["ben", ""] {
        let ann = four_parts("import a, b, c, d");
        only(&ann, &["a", "b", "d"]);
        ann.turns(2);
        // One check fails with a change of Ann, and its log names nobody.
        ann.waits_for_github("a.py", "return 1", "");
        let ben = colleague(&ann, login, &["a", "c"]);
        assert_eq!(ann.pass()["delivery"]["stage"], "checking");
        let first = ann.request();
        // A part that the request changes comes last, also if that branch has our own name.
        let open = ben.pass()["open"].as_array().unwrap().clone();
        let open: Vec<_> = open.iter().map(|row| row["area"].as_str().unwrap()).collect();
        assert_eq!(open, ["c", "a"]);
        ben.round();
        if login == "ben" {
            assert_ne!(ben.branch_there(), "spool/improve");
            assert_eq!(ann.request()["body"], first["body"]);
        }
        let there = |file: &str| ann.on_hub(&format!("main:{file}")).ends_with("return 1");
        for _ in 0..12 {
            if there("b.py") && there("c.py") && there("d.py") {
                break;
            }
            ann.pass();
            ben.pass();
        }
        assert!(there("b.py") && there("c.py") && there("d.py"), "{login:?}");
        assert!(!there("a.py"));
        assert_ne!(ann.branch_there(), ben.branch_there());
        // Nothing in its name says whose it is.
        for branch in [ann.branch_there(), ben.branch_there()] {
            let rest = branch.strip_prefix("spool/improve").unwrap();
            let id = rest.strip_prefix('-').unwrap_or_default();
            assert!(rest.is_empty() || id.len() == 6 && id.bytes().all(|b| b.is_ascii_hexdigit()));
        }
    }
}

/// Whoever merges it, a change closes the issue that it is for.
#[cfg(unix)]
#[test]
fn a_request_that_another_spool_rewrites_still_closes_its_issue() {
    let ann = four_are_ready("a.py", "never there", "");
    let ben = colleague(&ann, "ann", &["c"]);
    edit(&ben.root().join("improve.json"), |program| program["issues"] = json!("agent ready"));
    let set = json!({"createdAt":"2026-01-01T12:00:00Z","label":{"name":"agent ready"},"actor":{"login":"ann"}});
    ann.issues(&[json!({"number":12,"title":"Return one","bodyText":"In c.","lastEditedAt":null,
        "authorAssociation":"OWNER","author":{"login":"ann"},"comments":{"nodes":[]},
        "labels":{"nodes":[{"name":"agent ready"},{"name":"c"}]},"timelineItems":{"nodes":[set]}})]);
    ann.checks(json!([{"name":"Linux"}]));
    ben.round();
    assert!(ann.request()["body"].as_str().unwrap().contains("\n\nCloses #12\n\n"));
    ann.lands("later.py");
    for _ in 0..2 {
        // Sent with what both made, and once more with the next change.
        ann.pass();
        ann.recall("at", json!(1));
        let request = ann.request();
        let body = request["body"].as_str().unwrap();
        assert!(body.contains("Add later.py"), "{body}");
        assert_eq!(body.matches("Closes #12\n").count(), 1, "{body}");
    }
    ann.checks(json!([{"name":"Linux","conclusion":"SUCCESS"}]));
    ann.until("merged", json!(1));
    assert_eq!(ann.still_open(), Vec::<u64>::new());
}

/// The record of a loop can get lost, or it goes on somewhere else. Its request goes on with it.
#[cfg(unix)]
#[test]
fn a_loop_without_its_record_finds_its_own_branch_and_request() {
    let ann = four_are_ready("a.py", "never there", "");
    ann.checks(json!([{"name":"Linux"}]));
    let ben = colleague(&ann, "ben", &["c"]);
    ann.pass();
    ben.round();
    let own = ben.branch_there();
    assert_ne!(own, "spool/improve");
    let record = |f: &Factory| f.root().join(".spool/improve/main/progress.json");
    for f in [&ann, &ben] {
        fs::remove_file(record(f)).unwrap();
        f.json(&["improve", "pause"]);
        f.lands("later.py");
        f.pass();
        assert_eq!(ann.on_hub(&format!("{}:later.py", f.branch_there())), "# More.");
    }
    assert_eq!((ann.branch_there(), ben.branch_there()), ("spool/improve".into(), own));

    // On another computer, with a new clone and a record from before the last change.
    let before = fs::read_to_string(record(&ann)).unwrap();
    ann.lands("last.py");
    fs::remove_file(record(&ann)).unwrap();
    ann.pass();
    ann.on_hub("spool/improve:last.py");
    fs::remove_dir_all(ann.root().join(".spool/improve/main/tree")).unwrap();
    ann.git(&["worktree", "prune"]);
    ann.git(&["branch", "-qD", "spool/improve"]);
    ann.git(&["update-ref", "-d", "refs/remotes/origin/spool/improve"]);
    fs::write(record(&ann), before).unwrap();
    ann.pass();
    ann.checks(json!([{"name":"Linux","conclusion":"SUCCESS"}]));
    ann.until("merged", json!(1));
    ann.on_hub("main:last.py");
    assert_eq!(ann.branch_there(), "spool/improve");
    assert_eq!(ann.called("\"create\""), 2);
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

/// In a fork `gh` takes the project that it came from, unless somebody names one. `gh api` takes
/// github.com, unless somebody names the host.
#[cfg(unix)]
#[test]
fn only_the_branch_goes_out_and_all_is_asked_in_the_project_that_it_goes_to() {
    for (there, place) in [
        ("https://github.com/ann/app.git", "github.com ann/app"),
        ("https://ghe.corp.example/ann/app.git", "ghe.corp.example ann/app"),
        // The settings of ssh say what such a name stands for.
        ("git@work:ann/app.git", "ghe.corp.example ann/app"),
    ] {
        let f = four_wait("import a, b, c, d");
        f.ships();
        let (hub, asked) = (f.root().join("hub.git"), f.root().join("projects"));
        f.sets(&format!(
            "[push]\nfollowTags = true\n[url {hub:?}]\ninsteadOf = {there}\n"
        ));
        f.git(&["remote", "set-url", "origin", there]);
        // Nobody else knows of it yet.
        f.git(&["tag", "-a", "v2", "-m", "Not before Monday"]);
        f.before("ssh", "[ \"$1 $2\" = '-G work' ] && echo hostname ghe.corp.example; exit");
        f.before("gh", &format!("echo \"$GH_HOST $GH_REPO\" >> {asked:?}"));
        f.until("merged", json!(1));
        assert_eq!(f.git(&["-C", hub.to_str().unwrap(), "tag"]), "");
        let asked = fs::read_to_string(asked).unwrap();
        assert!(asked.lines().all(|name| name == place), "{asked}");
    }
}

/// `spool as` takes the variables away with which a tool would sign in as somebody else.
#[cfg(unix)]
#[test]
fn the_account_is_the_one_of_the_owner_that_ship_goes_to() {
    let f = four_wait("import a, b, c, d");
    f.ships();
    let (hub, asked) = (f.root().join("hub.git"), f.root().join("accounts"));
    let [own, theirs] = ["ann", "acme"].map(|owner| format!("https://github.com/{owner}/app.git"));
    f.sets(&format!("[url {hub:?}]\ninsteadOf = {own}\ninsteadOf = {theirs}\n"));
    f.git(&["remote", "set-url", "origin", &own]);
    f.git(&["remote", "add", "client", &theirs]);
    edit(&f.root().join("improve.json"), |program| {
        program["ship"]["remote"] = json!("client");
    });
    let spool = |args: &[&str]| {
        let out = f.spool(args).env("HOME", f.root()).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    };
    for (name, owner) in [("private", "ann"), ("work", "acme")] {
        spool(&["account", "add", name, "--owner", owner]);
    }
    f.before(
        "gh",
        &format!("echo \"$SPOOL_ACCOUNT $GH_HOST $GH_REPO $GH_TOKEN\" >> {asked:?}"),
    );
    for _ in 0..3 {
        spool(&["improve", "run", "improve.json"]);
    }
    assert_eq!(f.request()["state"], "MERGED");
    let asked = fs::read_to_string(asked).unwrap();
    let right = |line: &str| line == "work github.com acme/app ";
    assert!(asked.lines().all(right), "{asked}");
}

/// What `gh` says in a clone from a server that it does not know.
const NO_GITHUB: &str = "none of the git remotes configured for this repository point to a known GitHub host. \
    To tell gh about a new GitHub host, please use `gh auth login`";

#[cfg(unix)]
#[test]
fn what_cannot_go_to_github_is_refused_or_checked_here() {
    let f = four_are_ready("a.py", "never there", "");
    f.slow("import c\nassert c.value() == 0\n");
    f.before("gh", &format!("echo '{NO_GITHUB}' >&2; exit 1"));
    // It can be a GitHub of a company, so it is tried. Until a request is open there, nobody
    // else runs the checks.
    f.turns(1);
    let done = f.pass();
    assert_eq!((&done["landed"], &done["broke"]), (&json!(3), &json!(1)), "{done}");
    assert!(f.counted("slow") > 0);
    let why = done["delivery"]["why"].as_str().unwrap();
    assert!(
        why.contains("If origin is something else, take `ship` out of improve.json"),
        "{why}"
    );

    // Once it answers, the checks there count.
    f.before("gh", "");
    f.checks(json!([{"name":"Linux"}]));
    assert_eq!(f.pass()["delivery"]["stage"], "checking");
    f.counted("slow");

    f.git(&["remote", "set-url", "origin", "https://gitlab.com/acme/app.git"]);
    for more in [&["--plan"][..], &[]] {
        let out = f.run(&[&["improve", "run", "improve.json"][..], more].concat());
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(!out.status.success());
        assert!(said.contains("`ship` delivers to GitHub, and origin is on gitlab.com"), "{said}");
    }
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
    // The first line names no rule.
    let rules = "remote: error: GH013: Repository rule violations found for refs/heads/spool/improve.\n\
                 remote: Review all repository rules at https://github.com/acme/app/rules\nremote: \n\
                 remote: - Commits must have verified signatures.\nremote:   Found 1 violation:\n\
                 error: failed to push some refs to 'origin'";
    let slow = "error: RPC failed; curl 28 Operation too slow. Less than 1 bytes/sec transferred the last \
                120 seconds";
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
            "git",
            refused("push", rules),
            "`git push` failed: error: GH013: Repository rule violations found for \
             refs/heads/spool/improve. Commits must have verified signatures.",
        ),
        (
            "git",
            refused("push", slow),
            "GitHub gives no answer.",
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
        // It goes on without a person only where a connection is all that is missing.
        let waits = says.contains("resolve host") || says.contains("no answer");
        assert_eq!(done["status"] == "working", waits, "{done}");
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
    for (culprit, log, tries, requests, says) in [
        ("c", long.as_str(), 2, 2, "KeyError: 'nt'"),
        ("a", named, 1, 1, "File \"D:\\a\\app\\app\\a.py\", line 2"),
        ("c", &report, 2, 2, &not_ok),
    ] {
        let f = four_go_out(culprit, log);
        // Without a name in the log, the first half is merged on the way.
        let done = f.until("merged", json!(requests));
        assert_eq!((&done["landed"], &done["broke"]), (&json!(3), &json!(1)));
        for name in ["a", "b", "c", "d"] {
            let code = f.git(&["show", &format!("origin/main:{name}.py")]);
            assert_eq!(code.contains("return 1"), name != culprit, "{name}");
        }
        // All four, what was tried, and the three that are left.
        assert_eq!(f.tried(), 1 + tries + 1, "{culprit}");
        assert_eq!((f.called("rerun"), f.called("\"create\"")), (1, requests));
        let request = f.request()["body"].to_string();
        assert_eq!(request.matches("### ").count(), 5 - 2 * requests);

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

/// Everybody can read why a request is closed, and no log on GitHub has what a check said here.
#[cfg(unix)]
#[test]
fn a_closed_request_names_the_check_and_not_what_it_printed_here() {
    let f = four_wait("import a, b, c, d");
    f.ships();
    f.slow(
        "bad = [n for n in 'dcba' if 'return 1' in open(n + '.py').read()]\n\
         if bad:\n    raise SystemExit(f'check_{bad[0]}.py: case_of_{bad[0]} on this-computer')\n",
    );
    assert_eq!(f.pass()["landed"], 4);
    f.checks(json!([{"name":"Linux","conclusion":"FAILURE",
        "detailsUrl":"https://github.com/acme/app/actions/runs/1/job/22"}]));
    let report = json!({"status":"failed","failed":[{"id":"slow","end":"check_a.py: case_of_a"}]});
    let report = serde_json::to_string_pretty(&report).unwrap();
    let log = format!("\u{2717} slow 0.1 s\n{report}\n##[error]Exit code 1.");
    fs::write(f.root().join("said"), log).unwrap();
    f.until("stage", json!("closed"));
    let said = f.request()["said"].as_str().unwrap().to_owned();
    assert_eq!(said.matches("### ").count(), 4, "{said}");
    assert!(said.contains("`slow` fails"), "{said}");
    assert!(!said.contains("this-computer"), "{said}");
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
    // One part is merged while the search goes on, and has nothing of what the log points at. That
    // waits to land once more by then.
    let done = f.until("merged", json!(1));
    assert_eq!((count(&done), &done["delivery"]["stage"]), ([3, 1, 0], &json!("checking")));
    let done = f.until("merged", json!(3));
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
        // The first two are merged by then.
        if sent() == 1 {
            break;
        }
        f.pass();
    }
    let mut request = f.request();
    request["state"] = json!("CLOSED");
    fs::write(f.root().join("request"), request.to_string()).unwrap();
    let done = f.until("stage", json!("closed"));
    assert_eq!((sent(), count(&done)), (1, [3, 0, 1]));
    let code = f.git(&["show", "spool/improve:c.py"]);
    assert_eq!(code, "def value():\n    return 0");
    // That stands until something new lands.
    f.pass();
    assert_eq!(f.called("\"create\""), 2);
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

/// The four are out, and no log says with which of them `slow` fails. Meanwhile somebody merged
/// what no longer fits with `d`.
#[cfg(unix)]
fn a_merge_clashes(slow: &str) -> Factory {
    let log = "12:00:00.1Z ✗ slow 1.0 s\n12:00:00.2Z ✓ whole 0.1 s\nKeyError: 'nt'";
    let f = four_are_ready("b.py", "return 1", log);
    f.slow(&format!("import a, b\n{slow}\n"));
    assert_eq!(f.pass()["landed"], 4);
    fs::write(f.root().join("app/d.py"), "def value():\n    return 2\n").unwrap();
    f.commit("By somebody else");
    f.git(&["push", "-q", "origin", "main"]);
    f
}

/// Here `b` fails it only beside `a`.
#[cfg(unix)]
const TOGETHER: &str = "assert a.value() + b.value() < 2";

/// A busy computer can make a call of Git end too early.
#[cfg(unix)]
#[test]
fn a_search_that_an_error_ended_is_made_again() {
    let f = a_merge_clashes(TOGETHER);
    let broke = f.root().join("broke");
    f.before(
        "git",
        &format!(
            "case \"$*\" in *'Look for the cause'*) [ -e {broke:?} ] || {{ : > {broke:?}; exit 1; }};; esac"
        ),
    );
    let done = f.until("merged", json!(1));
    assert!(broke.exists());
    assert_eq!(count(&done), [2, 0, 1], "{done}");
}

#[cfg(unix)]
#[test]
fn what_fails_only_together_is_found_also_when_a_merge_clashes_with_another_change() {
    for (slow, merged) in [(TOGETHER, 1), ("raise SystemExit(1)", 0)] {
        let f = a_merge_clashes(slow);
        let mut done = f.pass();
        for _ in 0..8 {
            if done["delivery"]["merged"] == merged && done["delivery"]["stage"] != "checking" {
                break;
            }
            done = f.pass();
        }
        assert_eq!(done["delivery"]["merged"], merged, "{}", done["delivery"]);
        if merged == 0 {
            // Main fails it by itself, so nothing is to blame and nothing was left out for it.
            let why = "slow still fails here. No single change is to blame. Nothing was sent";
            assert_eq!(done["delivery"]["why"], why);
            continue;
        }
        for (name, value) in [("a", 1), ("b", 0), ("c", 1), ("d", 2)] {
            let code = f.git(&["show", &format!("origin/main:{name}.py")]);
            assert!(code.ends_with(&format!("return {value}")), "{name}: {done}");
        }
        assert_eq!((count(&done), &done["overtaken"]), ([2, 0, 1], &json!(1)), "{done}");
    }
}

/// The check fails with `a` until `c` comes, and with `d`. So it begins to fail with `a`, which is
/// innocent once all of them are there.
#[cfg(unix)]
#[test]
fn a_change_that_a_later_one_mends_is_not_left_out_with_the_one_that_breaks_the_check() {
    let end = "FAIL: case_of_b\n  File \"check_b.py\", line 3";
    let report = json!({"failed":[{"id":"slow","end":end}]});
    let innocent = serde_json::to_string_pretty(&report).unwrap();
    // One log points at `b`, and the other one at nobody.
    for log in [innocent, "✗ slow 1.0 s\n✓ whole 0.1 s\nKeyError: 'nt'".into()] {
        let f = four_are_ready("d.py", "return 1", &log);
        f.slow("import a, c, d\nassert d.value() == 0\nassert a.value() <= c.value()\n");
        assert_eq!(f.pass()["landed"], 4);
        let done = f.until("merged", json!(1));
        for name in ["a", "b", "c", "d"] {
            let code = f.git(&["show", &format!("origin/main:{name}.py")]);
            assert_eq!(code.contains("return 1"), name != "d", "{name}: {done}");
        }
        assert_eq!(count(&done), [3, 0, 1], "{done}");
    }
}

#[cfg(unix)]
#[test]
fn what_fails_on_github_and_here_too_is_found_here() {
    // It says which check failed. That one did not run here before the landing.
    let log = "12:00:00.1Z ✗ slow 1.0 s\n12:00:00.2Z ✓ whole 0.1 s\nKeyError: 'nt'";
    let fails = "import c\nassert c.value() == 0\n";
    // All four and the three that are left, or what a search there tries too.
    for (here, tried, merged) in [(fails, 2, 1), ("", 4, 2)] {
        let f = four_are_ready("c.py", "return 1", log);
        f.slow(here);
        assert_eq!(f.pass()["landed"], 4);
        f.counted("tidied");
        let done = f.until("merged", json!(merged));
        assert_eq!((&done["landed"], &done["broke"]), (&json!(3), &json!(1)));
        let code = f.git(&["show", "origin/main:c.py"]);
        assert_eq!(code, "def value():\n    return 0");
        assert_eq!(f.tried(), tried, "{here}");
        // They stay as they are, in each of the requests. Only the one is taken back.
        assert_eq!(f.counted("tidied"), merged);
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

/// The budget ends right after a merge, and one more change has landed by then.
#[cfg(unix)]
#[test]
fn what_waits_for_its_time_goes_out_before_the_loop_rests() {
    let f = on_github();
    f.program(json!({"ship":{"every_minutes":1440},"budget":8}));
    f.ci("");
    assert_eq!(f.round()["delivery"]["stage"], "checking");
    f.another();
    assert_eq!(f.round()["landed"], 2);
    f.ci("SUCCESS");
    let done = f.until("merged", json!(1));
    assert_eq!(done["delivery"]["waits"].as_array().unwrap().len(), 1);
    assert_eq!(f.called("\"create\""), 1);

    let args = ["--for-seconds", "600", "--interval-seconds", "1"];
    let mut run = f.spawn(&[&["improve", "run", "improve.json"], &args[..]].concat());
    while f.called("\"create\"") < 2 {
        assert!(run.try_wait().unwrap().is_none(), "it ended before that went out");
        sleep(Duration::from_millis(40));
    }
    f.json(&["queue", "stop"]);
    assert!(run.wait().unwrap().success());
    f.until("merged", json!(2));
    assert_eq!(f.pass()["status"], "resting");
}

#[cfg(unix)]
#[test]
fn a_request_is_merged_while_a_landing_is_checked() {
    // What somebody else added to the project meanwhile can be in its way. GitHub
    // does not always know that yet.
    for (theirs, known, landed, overtaken) in [
        ("", true, 2, 0),
        ("ANY = 2\n", true, 1, 1),
        ("ANY = 2\n", false, 1, 1),
        // Here both belong there.
        ("OTHER = 1\n", true, 2, 0),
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
        let ours = if overtaken == 0 { "ANY = 1\n" } else { "" };
        assert!(code.starts_with(&format!("{theirs}{ours}def ")), "{code}");
        // Nothing of a merge that was only tried is left.
        let tree = f.root().join(".spool/improve/main/tree");
        let left = f.git(&["-C", tree.to_str().unwrap(), "status"]);
        assert!(
            left.ends_with("working tree clean") && !left.contains("merg"),
            "{left}"
        );
    }
}

/// One bad change holds up what came after it, and not the others.
#[cfg(unix)]
#[test]
fn what_passes_in_a_search_is_merged_while_it_goes_on() {
    let no_merges = "Merge commits are not allowed on this repository.";
    for (bad, good, tried, squash) in [
        (&["d"][..], &["a", "b", "c"][..], 3, ""),
        (&["d"], &["a", "b", "c"], 3, no_merges),
        (&["b"], &["a", "c", "d"], 4, ""),
        (&["b", "d"], &["a", "c"], 5, ""),
        (&["b", "d"], &["a", "c"], 5, no_merges),
    ] {
        let f = four_are_ready("d.py", "return 1", "KeyError: 'nt'");
        let fails = |file: &&str| {
            json!({"name":format!("Windows {file}"),"with":[format!("{file}.py"), "return 1"],
                "detailsUrl":"https://github.com/acme/app/actions/runs/1/job/22"})
        };
        f.checks(bad.iter().map(fails).collect());
        if !squash.is_empty() {
            fs::write(f.root().join("squash"), squash).unwrap();
        }
        let done = f.until("merged", json!(1));
        assert_eq!((&done["landed"], &done["delivery"]["stage"]), (&json!(4), &json!("checking")));
        let value = |file: &str| {
            f.git(&["fetch", "-q", "origin", "main"]);
            f.git(&["show", &format!("FETCH_HEAD:{file}.py")]).ends_with("return 1")
        };
        assert!(value("a") && !value("d"), "the first part is there, and the search goes on");

        let done = f.until("merged", json!(2));
        let done = if done["broke"] == bad.len() { done } else { f.pass() };
        assert_eq!((&done["landed"], &done["broke"]), (&json!(good.len()), &json!(bad.len())), "{done}");
        for file in ["a", "b", "c", "d"] {
            assert_eq!(value(file), good.contains(&file), "{file} with {bad:?}");
        }
        assert_eq!(f.tried(), tried, "{bad:?} {squash}");
        // Each of them came once.
        for file in good {
            let file = format!("{file}.py");
            let came = f.git(&["log", "--no-merges", "--format=%h", "FETCH_HEAD", "--", &file]);
            assert_eq!(came.lines().count(), 2, "{came}");
        }
        f.lands("later.py");
        f.checks(json!([{"name":"Windows","conclusion":"SUCCESS"}]));
        f.until("merged", json!(3));
        assert_eq!(f.request()["body"].to_string().matches("### ").count(), 1);
        assert!(good.iter().all(|file| value(file)));
    }
}

#[cfg(unix)]
#[test]
fn where_github_does_not_take_a_part_the_search_goes_on_without() {
    let f = four_go_out("d", "KeyError: 'nt'");
    let refused = f.root().join("refused");
    let refuse = format!("[ \"$2\" = merge ] && [ ! -e {refused:?} ] && {{ touch {refused:?}; echo No. >&2; exit 1; }}");
    f.before("gh", &refuse);
    let done = f.until("merged", json!(1));
    assert!(refused.exists());
    let done = if done["broke"] == 1 { done } else { f.pass() };
    assert_eq!((&done["landed"], &done["broke"]), (&json!(3), &json!(1)), "{done}");
    // All of it, two halves and the rest without the last one.
    assert_eq!(f.tried(), 4);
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

/// The project goes on in another repository, where the number of our request is another one's.
#[cfg(unix)]
#[test]
fn a_request_of_somebody_else_with_our_number_is_left_alone() {
    for state in ["OPEN", "MERGED"] {
        let f = on_github();
        let then = "echo $SPOOL_COMMIT >> ../../../../released";
        f.program(json!({"ship":{"every_minutes":0,"then":["sh","-c",then]}}));
        f.checks(json!([{"name":"Linux","status":"IN_PROGRESS","conclusion":""}]));
        assert_eq!(f.round()["delivery"]["stage"], "checking");
        let hub = f.root().join("hub.git");
        let hub = hub.to_str().unwrap();
        f.git(&["-C", hub, "branch", "-qD", "spool/improve"]);
        f.by_somebody_else("main", "code_.py", "raise SystemExit\n");
        f.git(&["-C", hub, "branch", "-qm", "spool/improve", "their-idea"]);
        f.git(&["fetch", "-q", "--prune", "origin"]);
        let first = f.git(&["-C", hub, "rev-parse", "main"]);
        let theirs = json!({"number":7,"url":"https://github.com/other/app/pull/7","state":state,
            "title":"Try something","body":"Not yet.","mergeCommit":{"oid":first},
            "isCrossRepository":false,"headRefName":"their-idea"});
        fs::write(f.root().join("request"), theirs.to_string()).unwrap();
        f.checks(json!([{"name":"Linux","conclusion":"SUCCESS"}]));

        f.until("merged", json!(1));
        // What went out before goes out there, in a request of its own.
        let calls = fs::read_to_string(f.root().join("calls")).unwrap_or_default();
        let does = |line: &&str| {
            ["create", "edit", "merge"]
                .iter()
                .any(|verb| line.starts_with(&format!("[\"pr\", \"{verb}\"")))
        };
        let did: Vec<_> = calls.lines().filter(does).take(2).collect();
        assert!(
            did.iter().all(|line| line.contains("\"create\"")),
            "{state}: {did:?}"
        );
        let main = f.git(&["-C", hub, "rev-parse", "main"]);
        f.pass();
        let released = fs::read_to_string(f.root().join("released")).unwrap();
        assert_eq!(released.trim(), main, "{state}");
        assert!(!f.git(&["-C", hub, "show", "main:code_.py"]).contains("SystemExit"));
    }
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

/// A usual rule for `main`. One push of somebody else would hold up each request for good.
#[cfg(unix)]
#[test]
fn a_request_that_needs_the_newest_commit_first_takes_it_in() {
    for says in [
        "X Pull request acme/app#7 is not mergeable: the head branch is not up to date with the base branch.",
        // Right after that push, GitHub has not worked it out.
        "GraphQL: Repository rule violations found (mergePullRequest)",
    ] {
        let f = on_github();
        f.program(json!({"ship":{"every_minutes":0}}));
        fs::write(f.root().join("strict"), says).unwrap();
        f.ci("");
        assert_eq!(f.round()["delivery"]["stage"], "checking");
        fs::write(f.root().join("app/notes.txt"), "By somebody else.\n").unwrap();
        f.commit("Notes");
        f.git(&["push", "-q", "origin", "main"]);
        f.ci("SUCCESS");
        let done = f.pass();
        assert_eq!(done["delivery"]["merged"], 0);
        assert_eq!(done["delivery"]["why"], Value::Null, "{done}");
        assert_eq!(f.git(&["show", "spool/improve:notes.txt"]), "By somebody else.");
        // The checks ran once more, on both together.
        f.until("merged", json!(1));
        assert_eq!((f.tried(), f.called("\"merge\"")), (2, 2));
    }
    // Where something else keeps it from being merged, what somebody pushes starts no new checks.
    let f = on_github();
    f.program(json!({"ship":{"every_minutes":0}}));
    f.ci("SUCCESS");
    f.before("gh", "[ \"$2\" = merge ] && { echo 'At least 1 approving review is required.' >&2; exit 1; }");
    f.round();
    fs::write(f.root().join("app/notes.txt"), "By somebody else.\n").unwrap();
    f.commit("Notes");
    f.git(&["push", "-q", "origin", "main"]);
    let why = f.pass()["delivery"]["why"].to_string();
    assert!(why.contains("approving review"), "{why}");
    assert_eq!(f.tried(), 1);
}

/// Many projects take only squash merges, or want a linear history.
#[cfg(unix)]
#[test]
fn where_no_merge_commits_are_taken_each_request_becomes_one_commit() {
    for says in [
        "GraphQL: Merge commits are not allowed on this repository. (mergePullRequest)",
        "GraphQL: Repository rule violations found\n\nThis branch must not contain merge commits.\n\n (mergePullRequest)",
    ] {
        let f = four_wait("import a, b, c, d");
        f.ships();
        fs::write(f.root().join("squash"), says).unwrap();
        let first = f.git(&["rev-parse", "main"]);
        f.until("merged", json!(1));
        f.lands("later.py");
        let done = f.until("merged", json!(2));
        assert_eq!((&done["landed"], &done["delivery"]["waits"]), (&json!(4), &json!([])));
        f.git(&["fetch", "-q", "origin", "main"]);
        // One commit for each request, and the second one has nothing of the first.
        let made = f.git(&["log", "--reverse", "--format=%P:%B%x00", &format!("{first}..FETCH_HEAD")]);
        let made: Vec<_> = made.split_terminator('\0').collect();
        assert_eq!(made.len(), 2, "{made:?}");
        assert!(made[0].contains(&format!("{first}:")), "{made:?}");
        for (one, [changes, later]) in made.iter().zip([[4, 0], [1, 1]]) {
            let counts = [one.matches("Spool-Job: ").count(), one.matches("Spool-Job: later.py").count()];
            assert_eq!(counts, [changes, later], "{one}");
        }
        for file in ["a.py", "b.py", "c.py", "d.py"] {
            assert!(f.git(&["show", &format!("FETCH_HEAD:{file}")]).ends_with("return 1"));
        }
    }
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
