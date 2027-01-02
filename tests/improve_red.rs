//! What the improvement loop does about a broken `main` and a red request of its own.
//! The rest is in `improve_ship.rs`, which took longer than all the other checks.
#![cfg(unix)]
#![allow(dead_code, unused_imports)]

#[path = "support/worker.rs"]
mod worker;

include!("support/improve_common.rs");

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
fn externally_merged_failed_request(on_target: bool) -> Factory {
    let f = on_github();
    f.program(json!({"ship":{"every_minutes":0}}));
    f.checks(json!([{"name":"Linux","status":"IN_PROGRESS","conclusion":""}]));
    let checking = f.round();
    assert_eq!(checking["delivery"]["stage"], "checking");
    let sent = checking["delivery"]["commit"].as_str().unwrap();
    let base = f.git(&["rev-parse", "origin/main"]);
    f.json(&["improve", "pause"]);
    let checks = json!([{"name":"Linux","conclusion":"FAILURE"}]);
    f.remember(|old| {
        let d = &mut old["delivery"];
        d["stage"] = json!("failing");
        d["why"] = json!("Delivery repair did not land");
        d["red"] = json!({"names":["Linux"],"since":1,"head":sent,"ids":[],
            "repair":{"sent":sent,"head":sent,"base":base,"checks":checks,
                       "job":null,"done":true,"why":"Delivery repair did not land"}});
    });
    let hub = f.root().join("hub.git");
    let here = hub.to_str().unwrap();
    let tree = f.git(&["-C", here, "rev-parse", &format!("{sent}^{{tree}}")]);
    // Another maintainer merged this exact failed request. The check of the
    // old head is still red, not new evidence that the merge passed.
    let merged = f.git(&[
        "-C",
        here,
        "commit-tree",
        &tree,
        "-p",
        &base,
        "-p",
        sent,
        "-m",
        "External merge",
    ]);
    let target = if on_target {
        merged.clone()
    } else {
        f.git(&[
            "-C",
            here,
            "commit-tree",
            &tree,
            "-p",
            &base,
            "-m",
            "Different update",
        ])
    };
    f.git(&["-C", here, "update-ref", "refs/heads/main", &target, &base]);
    edit(&f.root().join("request"), |row| {
        row["state"] = json!("MERGED");
        row["mergeCommit"] = json!({"oid":merged});
    });
    f.checks(checks);
    let fake = f.root().join("bin/gh");
    let script = fs::read_to_string(&fake).unwrap().replace(
        "verb = argv[1]",
        "verb = argv[1]\nif argv[0] == 'pr' and verb in ('create', 'edit', 'merge', 'close'): sys.exit(89)"
    );
    fs::write(fake, script).unwrap();
    f
}

#[cfg(unix)]
#[test]
fn a_finished_failed_repair_reconciles_an_externally_merged_request_before_resending() {
    let f = externally_merged_failed_request(true);
    let created = f.called("\"create\"");
    let status = f.pass();
    assert_eq!(status["delivery"]["stage"], "idle", "{status}");
    assert_eq!(status["delivery"]["merged"], 1);
    assert_eq!(status["delivery"]["why"], Value::Null);
    assert_eq!(f.called("\"create\""), created);
    assert_eq!(f.pass()["delivery"]["merged"], 1);
    let inbox = f.json(&["inbox"]);
    assert!(
        !inbox["entries"].as_array().unwrap().iter().any(|row| {
            row["id"]
                .as_str()
                .is_some_and(|id| id.starts_with("red-main-"))
        }),
        "{inbox}"
    );
}

#[cfg(unix)]
#[test]
fn a_reported_merge_not_on_the_target_cannot_clear_the_failure() {
    let f = externally_merged_failed_request(false);
    let created = f.called("\"create\"");
    let status = f.pass();
    assert_eq!(status["delivery"]["stage"], "failing", "{status}");
    assert_eq!(status["delivery"]["merged"], 0);
    assert_eq!(f.called("\"create\""), created);
    assert!(
        status["delivery"]["why"]
            .as_str()
            .unwrap()
            .contains("not on the delivery target"),
        "{status}"
    );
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
fn a_repair_is_no_larger_than_what_somebody_with_something_left_can_read() {
    let f = failing_delivery();
    let line = "A line of the log that says nothing, again and again.\n";
    let log = format!("{}✗ slow 0.1 s\nAn assertion failed.", line.repeat(4000));
    fs::write(f.root().join("said22"), log).unwrap();
    edit(&f.root().join("pool.json"), |pool| {
        pool["resources"]["ann"]["context_bytes"] = json!(65536);
        pool["resources"]["bob"]["context_bytes"] = json!(1 << 20);
        pool["groups"]["bob"]["limit"] = json!(1);
    });
    let patch = "diff --git a/outside.py b/outside.py\n--- a/outside.py\n+++ b/outside.py\n@@ -1 +1 @@\n-READY = False\n+READY = True\n";
    let answer = json!({"brief":"Make the full check pass.","edits":{"repair.diff":patch}});
    fs::write(f.root().join("delivery-repair"), answer.to_string()).unwrap();
    assert!(fails_for(&f, 3700));
    f.json(&["improve", "continue"]);
    for _ in 0..3 {
        f.pass();
        f.json(&["queue", "work", "--live"]);
    }
    let asked = f.requests("delivery-repair");
    assert_eq!(asked.len(), 1, "{}", f.json(&["queue", "status"]));
    let size = asked[0].to_string().len();
    assert!((60_000..=65_536).contains(&size), "{size}");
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

#[cfg(unix)]
#[test]
fn a_check_can_say_as_a_status_that_main_fails_it_too() {
    let f = failing_delivery();
    fs::write(f.root().join("statuses"), "Linux\n").unwrap();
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
        self.remember(|old| {
            old["delivery"][what]["refused"] = json!({"times":2,"why":"","said":""})
        });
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
    edit(&f.root().join("improve.json"), |p| {
        p["budget"] = granted.clone()
    });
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
    edit(&f.root().join("improve.json"), |p| {
        p["budget"] = granted.clone()
    });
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
fn a_repair_waits_for_a_day_at_most_whatever_keeps_agents_from_it() {
    for (what, said, since) in [
        ("too dear", "private writer within budget.", "waits_since"),
        ("too small", "-byte context limit.", "waits_since"),
        ("in line", "gets a job to repair it", "in_line_since"),
    ] {
        let f = broken_outside();
        f.theirs();
        edit(&f.root().join("pool.json"), |pool| {
            for resource in pool["resources"].as_object_mut().unwrap().values_mut() {
                match what {
                    "too dear" => resource["units"] = json!(3),
                    "too small" => resource["context_bytes"] = json!(1),
                    _ => {}
                }
            }
        });
        f.json(&["improve", "continue"]);
        f.theirs_after(700);
        let granted = f.pass()["granted_units"].as_u64().unwrap();
        assert!(f.theirs().ends_with(said), "{what}: {}", f.theirs());
        // The reason is the same after a pause, and the day begins again.
        f.json(&["improve", "pause"]);
        f.pass();
        f.json(&["improve", "continue"]);
        f.pass();
        f.remember(|old| {
            let since = &mut old["delivery"]["theirs"]["repair"][since];
            let from = since.as_u64().unwrap_or_else(|| panic!("{what}: no time"));
            *since = json!(from - 86_400);
        });
        f.theirs();
        let told = f.theirs();
        assert!(
            told.contains("nobody could begin it for a day"),
            "{what}: {told}"
        );
        let all = f.json(&["inbox"])["entries"].to_string();
        assert!(all.contains("Look at why main fails."), "{what}: {all}");
        if what == "in line" {
            assert_eq!(f.repairs(), [json!("cancelled")]);
            assert_eq!(f.pass()["granted_units"], json!(granted - 2));
        }
    }
}

#[cfg(unix)]
#[test]
fn a_repair_of_the_request_that_nobody_begins_for_a_day_holds_nothing_up() {
    let (f, job) = waiting_delivery_repair(|_| ());
    f.json(&["improve", "continue"]);
    f.pass();
    f.recall_red(|red| {
        let since = &mut red["repair"]["in_line_since"];
        *since = json!(since.as_u64().unwrap() - 86_400);
    });
    f.json(&["improve", "continue"]);
    f.pass();
    f.recall_red(|red| {
        let why = red["repair"]["why"].as_str().unwrap();
        assert!(why.contains("nobody could begin it for a day"), "{why}");
    });
    assert_eq!(f.json(&["queue", "status", &job])["status"], "cancelled");
    let sent = f.git(&["rev-parse", "origin/spool/improve"]);
    f.lands("note.txt");
    f.pass();
    f.git(&["fetch", "-q"]);
    assert_ne!(f.git(&["rev-parse", "origin/spool/improve"]), sent);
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
    let refused =
        "Delivery repair did not land: the repair patch takes lines out of the test slow.py";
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
    // A Mac has `false` in another folder.
    let fails = ["/bin/false", "/usr/bin/false"].map(std::path::Path::new);
    let fails = fails.into_iter().find(|path| path.exists()).unwrap();
    std::os::unix::fs::symlink(fails, &gh).unwrap();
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
        "improve",
        "run",
        "improve.json",
        "--for-seconds",
        "300",
        "--interval-seconds",
        "1",
    ]);
    let mut command = Command::new(&own);
    command.current_dir(f.root()).args(as_usual.get_args());
    command.envs(as_usual.get_envs().filter_map(|(k, v)| Some((k, v?))));
    let mut running = command
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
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
    f.checks(json!([{"name":"Linux","with":["outside.py","False"],
        "detailsUrl":"https://github.com/acme/app/actions/runs/1/job/22"}]));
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
fn an_unanswered_repair_gets_one_more_chance_on_a_changed_request() {
    let (f, job) = waiting_delivery_repair(|_| ());
    let empty = json!({"brief":"", "edits":{}});
    fs::write(f.root().join("delivery-repair"), empty.to_string()).unwrap();
    f.json(&["queue", "work", "--live"]);
    f.pass();
    let receipt = f
        .root()
        .join(".spool/queue/jobs")
        .join(&job)
        .join("receipt.json");
    let first = fs::read(&receipt).unwrap();
    let mut original = Value::Null;
    f.recall_red(|red| original = red["repair"].clone());
    assert_eq!(original["job"], job);
    assert_eq!(original["done"], true);
    assert_eq!(
        original["why"],
        "Delivery repair did not land: No agent gave an answer that could be used."
    );

    // A rerun and a new head made only by taking in main leave the patch intact.
    f.checks(json!([{"name":"Linux","with":["outside.py","False"],
        "detailsUrl":"https://github.com/acme/app/actions/runs/1/job/23"}]));
    fs::write(f.root().join("said23"), "✗ slow 0.2 s\nA new diagnostic.").unwrap();
    f.json(&["improve", "continue"]);
    f.pass();
    f.merges("far.py", "FAR = 1\n");
    f.until("stage", json!("failing"));
    f.recall_red(|red| {
        assert_ne!(red["head"], original["sent"]);
        assert_eq!(red["repair"], original);
    });
    let granted = f.pass()["granted_units"].as_u64().unwrap();
    assert_eq!(f.repairs().len(), 1);

    // The changed request fails the same check. A pause still forbids a new job.
    f.json(&["improve", "pause"]);
    f.part("part.py", "NEW = 1\n");
    f.until("stage", json!("failing"));
    assert_eq!(f.pass()["granted_units"], granted);
    assert_eq!(f.repairs().len(), 1);
    f.json(&["improve", "continue"]);
    let next = f.pass();
    assert_eq!(
        f.repairs().len(),
        2,
        "the changed request never got a repair"
    );
    assert_eq!(next["granted_units"], granted + 2);
    f.recall_red(|red| {
        assert_eq!(red["unanswered"], original);
        assert_ne!(red["repair"]["job"], job);
        assert_eq!(red["repair"]["sent"], red["head"]);
        assert!(
            red["repair"]["checks"][0]["detailsUrl"]
                .as_str()
                .unwrap()
                .ends_with("/23")
        );
    });
    assert_eq!(f.pass()["granted_units"], granted + 2);

    // No third unanswered job, even after another change and restart.
    f.json(&["queue", "work", "--live"]);
    f.pass();
    f.part("part.py", "NEW = 2\n");
    f.until("stage", json!("failing"));
    assert!(f.pass()["delivery"]["red"].is_string());
    assert_eq!(f.repairs(), [json!("failed"), json!("failed")]);
    assert_eq!(fs::read(receipt).unwrap(), first);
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
    f.program(
        json!({"ship":{"every_minutes":0},"areas":[{"id":"mean","files":["lib/code_.py"],
        "tests":["lib/check.py"],"test":[PYTHON,"-B","lib/check.py"]}]}),
    );
    f.turns(2);
    assert!(
        f.asked(false)[asked..].iter().any(|request| request["goal"]
            .as_str()
            .unwrap()
            .contains("fails on GitHub")),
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

/// The project's own checks run the test of its only part too.
fn checked_by_its_test() -> Factory {
    let f = Factory::new();
    fs::write(f.root().join("app/whole.py"), "import check\n").unwrap();
    f.commit("Check all of it");
    f
}

/// What the inbox says about checks that no change is to blame for.
fn checks_to_repair(f: &Factory) -> usize {
    let inbox = f.json(&["inbox"]);
    let entries = inbox["entries"].as_array().unwrap().iter();
    let ask = "Repair the checks of your project.";
    entries.filter(|entry| entry["ask"] == ask).count()
}

#[test]
fn what_broke_is_repaired_also_where_the_checks_of_the_project_run_that_test() {
    for branch_has in ["nothing", "a file", "the same line"] {
        let f = checked_by_its_test();
        match branch_has {
            "the same line" => assert_eq!(f.round()["landed"], 1),
            _ => {
                f.fails("Nothing here helps.");
                f.turns(1);
            }
        }
        if branch_has == "a file" {
            f.lands("later.py");
        }
        let was = f.asked(false).len();
        f.breaks();
        f.mends();
        let done = f.round();
        assert_eq!(done["recent"][0]["state"], "landed", "{branch_has}: {done}");
        assert_eq!(f.asked(false).len(), was + 1, "{branch_has}");
        assert_eq!(done["trouble"], json!(null), "{branch_has}: {done}");
        assert_eq!(checks_to_repair(&f), 0, "{branch_has}");
        let code = f.git(&["show", "spool/improve:code_.py"]);
        assert_eq!(code, CODE.trim(), "{branch_has}");
        if branch_has == "a file" {
            f.git(&["cat-file", "-e", "spool/improve:later.py"]);
        }
    }
}

#[test]
fn two_parts_that_broke_together_are_repaired_together() {
    let f = four_parts("import check_a, check_c");
    let change = fs::read(f.root().join("change")).unwrap();
    f.fails("Nothing here helps.");
    f.turns(1);
    for name in ["a", "b", "c"] {
        let text = match name {
            // Somebody was there, and nothing broke.
            "b" => "def value():\n    return 0 # Zero.\n",
            _ => "def value():\n    return 2\n",
        };
        fs::write(f.root().join("app").join(format!("{name}.py")), text).unwrap();
    }
    f.commit("Return two");
    fs::write(f.root().join("change"), change).unwrap();
    f.turns(4);
    let done = f.pass();
    assert_eq!(done["landed"], 2, "{done}");
    assert_eq!(done["trouble"], json!(null), "{done}");
    let landed = done["landings"].as_array().unwrap().iter();
    let areas: Vec<_> = landed
        .map(|change| change["area"].as_str().unwrap())
        .collect();
    assert_eq!(areas, ["a", "c"]);
}

#[test]
fn a_break_that_no_agent_repairs_is_in_the_inbox_and_costs_nothing_more() {
    let f = checked_by_its_test();
    f.fails("Nothing here helps.");
    f.turns(1);
    let broken = f.breaks();
    f.miscounts(&broken);
    f.turns(1);
    let asked = f.asked(false).len();
    for _ in 0..3 {
        let out = f.run(&["improve", "run", "improve.json"]);
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && said.contains("fails its own checks"),
            "{said}"
        );
        assert_eq!(checks_to_repair(&f), 1);
        f.json(&["queue", "work", "--live"]);
    }
    assert_eq!(f.asked(false).len(), asked);

    fs::write(f.root().join("app/code_.py"), CODE).unwrap();
    f.commit("Count the rows as before");
    assert_eq!(f.pass()["open"][0]["area"], "mean");
    assert_eq!(checks_to_repair(&f), 0);
}

#[test]
fn checks_that_nobody_can_repair_here_are_in_the_inbox_and_the_branch_stays() {
    for branch_has in [&[][..], &["later.py"]] {
        let f = Factory::new();
        f.fails("Nothing here helps.");
        f.turns(1);
        branch_has.iter().for_each(|name| f.lands(name));
        fs::write(f.root().join("app/whole.py"), "raise SystemExit(1)\n").unwrap();
        f.commit("Break what no part has");
        let out = f.run(&["improve", "run", "improve.json"]);
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && said.contains("fail"), "{said}");
        assert_eq!(checks_to_repair(&f), 1, "{branch_has:?}");
        if !branch_has.is_empty() {
            let has = f.git(&["show", "spool/improve:whole.py"]);
            assert_eq!(has, "import code_");
        }
    }
}

#[test]
fn a_test_that_somebody_broke_is_put_back_and_read_before_it_goes_out() {
    for code_too in [false, true] {
        let f = Factory::new();
        f.lands_first();
        // The test that has to come back is one of the loop itself, which did not look at it since.
        f.turns(1);
        assert_eq!(f.pass()["landed"], 1);
        f.git(&["merge", "-q", "--ff-only", "spool/improve"]);
        let check = f.root().join("app/check.py");
        let good = fs::read_to_string(&check).unwrap();
        fs::write(&check, good.replace("== 2", "== 22")).unwrap();
        f.commit("Write the test in a simpler way");
        f.take_back();
        let code = if code_too {
            format!("# Exact.\n{FIXED}")
        } else {
            FIXED.into()
        };
        let test = good.strip_prefix(TEST).unwrap();
        f.changes(
            &code,
            test,
            "Expect two again. The test was changed by mistake.",
        );
        let done = f.round();
        let last = &done["recent"][0];
        assert_eq!(last["state"], "landed", "{done}");
        assert_eq!(last["read_first"], true, "{last}");
        assert_eq!(f.git(&["show", "spool/improve:check.py"]), good.trim());
        let goal = f.asked(false).last().unwrap()["goal"].clone();
        let goal = goal.as_str().unwrap();
        assert!(goal.contains("put it back exactly as it was"), "{goal}");
    }
}

#[test]
fn a_part_that_no_agent_could_repair_is_in_the_inbox_until_it_passes() {
    let f = Factory::new();
    f.fails("Nothing here helps.");
    f.turns(1);
    let asks = || {
        let inbox = f.json(&["inbox"]);
        let entries = inbox["entries"].as_array().unwrap().iter();
        let ask = "Repair the tests of mean.";
        entries.filter(|entry| entry["ask"] == ask).count()
    };
    // Its code changed on purpose, and nobody thought of the test.
    let whole = CODE.replace("sum(rows) / len(rows)", "sum(rows) // len(rows) + 1");
    fs::write(f.root().join("app/code_.py"), &whole).unwrap();
    f.commit("Round up");
    let edits = json!({"code_.py": whole, "check.py": TEST.replace("== 2", "== 3")});
    let answer = json!({"brief": "Expect what it gives now.", "edits": edits});
    fs::write(f.root().join("change"), answer.to_string()).unwrap();
    f.pass();
    assert_eq!(asks(), 0, "an agent is at it");
    f.json(&["queue", "work", "--live"]);
    let asked = f.asked(false).len();
    f.turns(3);
    assert_eq!((asks(), f.asked(false).len()), (1, asked));
    fs::write(f.root().join("app/check.py"), TEST.replace("== 2", "== 3")).unwrap();
    f.commit("Expect what it gives now");
    f.pass();
    assert_eq!(asks(), 0);
}
