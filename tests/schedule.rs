//! `spool queue schedule` with a real queue. No agent is started.
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

struct Example(tempfile::TempDir);

impl Example {
    /// One schedule that is due all the time: its last time is never more than an hour ago.
    fn new(precheck: &str) -> Self {
        let example = Self(tempfile::tempdir().unwrap());
        let made = Command::new("python3")
            .args(["-I", "-S", "examples/discover/prepare.py"])
            .arg(example.root())
            .status();
        assert!(made.unwrap().success());
        let mission = example.root().join("mission.json");
        let mut value: Value = serde_json::from_slice(&fs::read(&mission).unwrap()).unwrap();
        value["files"] = json!(["src/quota.py"]);
        value["writable"] = value["files"].clone();
        fs::write(mission, value.to_string()).unwrap();
        fs::write(
            example.root().join("precheck.py"),
            format!("import os, sys\nopen('seen', 'a').write('.')\n{precheck}\n"),
        )
        .unwrap();
        example.approve(&"0".repeat(64), json!({}));
        example
    }

    fn root(&self) -> PathBuf {
        self.0.path().join("discovery example")
    }

    fn approve(&self, sha: &str, other: Value) {
        let mut tidy = json!({
            "name":"tidy", "enabled":true, "mission":"mission.json", "mission_sha256":sha,
            "schedule":{"kind":"hourly","minute":0}, "daily_limit":24,
            "precheck":["python3","-I","precheck.py"]
        });
        for (key, value) in other.as_object().unwrap() {
            tidy[key] = value.clone();
        }
        let off = json!({
            "name":"later", "mission":"mission.json", "mission_sha256":sha,
            "schedule":{"kind":"daily","at":"02:30","offset":"+02:00"}, "daily_limit":1,
            "precheck":["python3","-I","precheck.py"]
        });
        let all = json!({"version":1,"schedules":[tidy, off]});
        fs::write(self.root().join("nightly.json"), all.to_string()).unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_spool"));
        command.current_dir(self.root()).arg("queue").args(args);
        command.env("SPOOL_TEST_SECRET", "PRIVATE");
        command
    }

    fn run(&self, args: &[&str]) -> Value {
        let out = self.command(args).output().unwrap();
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?} {error}");
        serde_json::from_slice(&out.stdout).unwrap()
    }

    /// The file as the person who reads the answer would approve it.
    fn approve_what_it_names(&self) {
        let sha = self.run(&["schedule", "nightly.json"])["schedules"]["tidy"]["mission_sha256"]
            .as_str()
            .expect("the sum of the mission as it is")
            .to_owned();
        self.approve(&sha, json!({}));
    }

    fn jobs(&self) -> usize {
        let all = self.run(&["status", "--all"]);
        all["jobs"].as_array().unwrap().len()
    }
}

#[test]
fn an_approved_mission_that_is_due_gets_into_the_queue_once() {
    let example = Example::new("sys.exit('SPOOL_TEST_SECRET' in os.environ)");
    // Nobody has approved the mission as it is, so it is not added. The answer says how.
    let out = example.run(&["schedule", "nightly.json"]);
    assert_eq!(
        out["schedules"]["tidy"]["state"], "mission_changed",
        "{out}"
    );
    assert_eq!(out["schedules"]["later"]["state"], "disabled", "{out}");
    assert_eq!(example.jobs(), 0);
    assert!(!example.root().join("seen").exists(), "a precheck ran");

    example.approve_what_it_names();
    let out = example.run(&["schedule", "nightly.json"]);
    let job = out["added"][0].as_str().unwrap_or_else(|| panic!("{out}"));
    assert_eq!(
        out["schedules"]["tidy"],
        json!({"state":"queued","job":job})
    );
    assert_eq!(example.run(&["status", job])["status"], "queued");
    assert!(out["summary"].as_str().unwrap().contains(job), "{out}");

    // Another start for the same time adds nothing, and runs no precheck.
    let out = example.run(&["schedule", "nightly.json", "--for-seconds", "1"]);
    assert_eq!(out["added"], json!([]), "{out}");
    assert_eq!(example.jobs(), 1);
    let seen = fs::read_to_string(example.root().join("seen")).unwrap();
    assert_eq!(seen, ".");
    // What it remembers is no file of the project.
    let names = fs::read_dir(example.root()).unwrap();
    let names = names.map(|file| file.unwrap().file_name());
    assert!(
        !names
            .into_iter()
            .any(|name| name.to_string_lossy().contains("state"))
    );
}

fn approve_while_waiting(example: &Example, before_approval: impl FnOnce()) -> String {
    let file = example.root().join("nightly.json");
    let mut approved: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let out = example.run(&["schedule", "nightly.json"]);
    approved["schedules"][0]["mission_sha256"] = out["schedules"]["tidy"]["mission_sha256"].clone();
    approved["schedules"].as_array_mut().unwrap().pop();

    thread::scope(|scope| {
        let waiting = scope.spawn(|| {
            example
                .command(&["schedule", "nightly.json", "--for-seconds", "20"])
                .output()
                .unwrap()
        });
        thread::sleep(Duration::from_secs(2));
        assert_eq!(example.jobs(), 0);
        before_approval();
        let replacement = file.with_extension("tmp");
        fs::write(&replacement, approved.to_string()).unwrap();
        fs::rename(replacement, file).unwrap();

        let end = Instant::now() + Duration::from_secs(10);
        let mut jobs = example.jobs();
        while jobs == 0 && Instant::now() < end {
            thread::sleep(Duration::from_millis(100));
            jobs = example.jobs();
        }
        example.run(&["stop"]);
        let output = waiting.join().unwrap();
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(output.status.success(), "{error}");
        let result: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(jobs, 1, "no job within ten seconds: {result}");
        let job = result["added"][0].as_str().unwrap();
        assert_eq!(result["added"], json!([job]));
        assert_eq!(example.run(&["status", job])["status"], "queued");
        assert_eq!(
            result["schedules"],
            json!({"tidy": {"state":"queued", "job":job}})
        );
        error
    })
}

#[test]
fn an_approved_schedule_edit_wakes_the_waiting_command() {
    approve_while_waiting(&Example::new(""), || {});
}

#[test]
fn a_waiting_schedule_recovers_after_an_invalid_edit() {
    let example = Example::new("");
    let file = example.root().join("nightly.json");
    let error = approve_while_waiting(&example, || {
        fs::write(&file, "{").unwrap();
        thread::sleep(Duration::from_secs(2));
        assert_eq!(example.jobs(), 0);
    });
    // A watcher that overlooked the broken file could also have queued the job.
    assert_eq!(error.matches("invalid").count(), 1, "{error}");

    fs::write(file, "{").unwrap();
    let start = Instant::now();
    let out = example
        .command(&["schedule", "nightly.json", "--for-seconds", "20"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(start.elapsed() < Duration::from_secs(10));
    let error = String::from_utf8(out.stderr).unwrap();
    assert!(error.contains("invalid"), "{error}");
}

#[test]
fn a_mission_edit_during_a_precheck_keeps_the_other_schedules_result() {
    let example = Example::new("open('later.json', 'w').write('{}')\nsys.exit(3)");
    example.approve_what_it_names();
    let root = example.root();
    let mut list: Value =
        serde_json::from_slice(&fs::read(root.join("nightly.json")).unwrap()).unwrap();
    let schedules = list["schedules"].as_array_mut().unwrap();
    schedules[0]["mission"] = json!("../mission.json");
    schedules[0]["precheck"] = json!(["python3", "-I", "../precheck.py"]);
    schedules[1]["enabled"] = json!(true);
    schedules[1]["mission"] = json!("later.json");
    // Look at later before tidy creates its missing mission in the schedules folder.
    schedules.reverse();
    fs::create_dir(root.join("plans")).unwrap();
    fs::write(root.join("plans/nightly.json"), list.to_string()).unwrap();

    let out = example.run(&["schedule", "plans/nightly.json", "--for-seconds", "5"]);
    assert_eq!(
        out["schedules"]["later"]["state"], "mission_changed",
        "{out}"
    );
    // Tidy has already used its due time and says nothing on the second look.
    assert_eq!(
        out["schedules"]["tidy"]["state"], "precheck_failed",
        "{out}"
    );
    assert_eq!(example.jobs(), 0);
}

#[test]
fn a_schedule_says_why_nothing_was_added() {
    let example = Example::new("sys.exit(3)");
    example.approve_what_it_names();
    let out = example.run(&["schedule", "nightly.json"]);
    let tidy = &out["schedules"]["tidy"];
    assert_eq!(
        (&tidy["state"], &tidy["code"]),
        (&json!("precheck_failed"), &json!(3)),
        "{out}"
    );
    assert_eq!(example.jobs(), 0);

    // The queue itself says what is wrong with a mission.
    let example = Example::new("");
    let mission = example.root().join("mission.json");
    fs::write(mission, r#"{"version":1,"goal":"Tidy up"}"#).unwrap();
    example.approve_what_it_names();
    let out = example.run(&["schedule", "nightly.json"]);
    let tidy = &out["schedules"]["tidy"];
    assert_eq!(tidy["state"], "submission_failed", "{out}");
    assert!(
        tidy["why"].as_str().unwrap().contains("missing field"),
        "{out}"
    );

    // And of a schedule, which one and what about it.
    example.approve(&"0".repeat(64), json!({"daily_limit":0}));
    let out = example
        .command(&["schedule", "nightly.json"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let error = String::from_utf8(out.stderr).unwrap();
    for part in ["schedule 1", "daily_limit"] {
        assert!(error.contains(part), "{error}");
    }
}

#[test]
fn a_job_that_never_got_there_keeps_no_later_one_away() {
    let example = Example::new("");
    example.approve_what_it_names();
    // The queue did not answer in time when the last one was due, and never got it.
    let state = example.root().join(".spool/schedules");
    example.run(&["schedule", "nightly.json"]);
    let state = fs::read_dir(state).unwrap().next().unwrap().unwrap().path();
    let mut saved: Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
    let due = saved["schedules"]["tidy"]["due"].as_u64().unwrap();
    let never = format!("recurring-{}", "0".repeat(64));
    saved["schedules"]["tidy"] = json!({"due":due - 3600,"job":never});
    fs::write(state, saved.to_string()).unwrap();
    let out = example.run(&["schedule", "nightly.json"]);
    // The next one was there from before, and it is not added twice.
    assert_eq!(out["schedules"]["tidy"]["state"], "duplicate", "{out}");
    assert_eq!(example.jobs(), 1);
}

#[cfg(unix)]
#[test]
fn a_mission_for_a_public_project_finds_out_that_it_is_public() {
    use std::os::unix::fs::PermissionsExt;
    let example = Example::new("");
    let root = example.root();
    let mission = root.join("mission.json");
    let mut public: Value = serde_json::from_slice(&fs::read(&mission).unwrap()).unwrap();
    public["public"] = json!(true);
    fs::write(mission, public.to_string()).unwrap();
    let git = |args: &[&str]| {
        let done = Command::new("git").current_dir(&root).args(args).status();
        assert!(done.unwrap().success());
    };
    git(&["init", "-q"]);
    git(&["remote", "add", "origin", "https://github.com/made/up.git"]);
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    // It knows only whoever is signed in, and that is in the home folder or where settings are. In
    // a company only a proxy leads there.
    let gh = "#!/bin/sh\ntest -f \"$HOME/signed-in\" \\
              && test \"$HTTPS_PROXY\" && test \"$XDG_CONFIG_HOME\" && echo PUBLIC\n";
    fs::write(bin.join("gh"), gh).unwrap();
    fs::set_permissions(bin.join("gh"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(root.join("signed-in"), "").unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let look = || {
        let mut command = example.command(&["schedule", "nightly.json"]);
        command.env("PATH", &path).env("HOME", &root);
        command.env("HTTPS_PROXY", "http://127.0.0.1:9");
        let out = command.env("XDG_CONFIG_HOME", &root).output();
        serde_json::from_slice::<Value>(&out.unwrap().stdout).unwrap()
    };
    let sha = look()["schedules"]["tidy"]["mission_sha256"].take();
    example.approve(sha.as_str().unwrap(), json!({}));
    let out = look();
    assert_eq!(out["schedules"]["tidy"]["state"], "queued", "{out}");
}

#[test]
fn stopping_the_queue_ends_a_schedule_that_waits() {
    let example = Example::new("");
    example.approve_what_it_names();
    let mut waits = example
        .command(&["schedule", "nightly.json", "--for-seconds", "600"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let end = Instant::now() + Duration::from_secs(60);
    while example.jobs() == 0 {
        assert!(Instant::now() < end, "nothing was added");
        thread::sleep(Duration::from_millis(50));
    }
    assert!(waits.try_wait().unwrap().is_none(), "it did not go on");
    example.run(&["stop"]);
    while waits.try_wait().unwrap().is_none() {
        assert!(Instant::now() < end, "it still waits");
        thread::sleep(Duration::from_millis(50));
    }
    assert!(waits.wait().unwrap().success());
}

/// A schedule whose precheck found something to do, but does not say so before its time is up.
fn slow_precheck() -> Example {
    let example = Example::new(
        "import time\nopen('began', 'w').write(str(os.getpid()))\n\
        for _ in range(900):\n    os.path.exists('go') and sys.exit()\n    time.sleep(0.05)",
    );
    example.approve_what_it_names();
    example
}

fn start(example: &Example) -> Child {
    let mut schedule = example.command(&["schedule", "nightly.json"]);
    schedule.stdout(Stdio::piped()).spawn().unwrap()
}

/// The process of the precheck, once it runs.
fn precheck(example: &Example) -> i32 {
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        assert!(Instant::now() < end, "no precheck began");
        let began = fs::read_to_string(example.root().join("began")).unwrap_or_default();
        if let Ok(id) = began.parse() {
            return id;
        }
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_stop_ends_a_precheck_and_adds_nothing() {
    let example = slow_precheck();
    let schedule = start(&example);
    precheck(&example);
    example.run(&["stop"]);
    let out = schedule.wait_with_output().unwrap();
    fs::write(example.root().join("go"), "").unwrap();
    assert!(out.status.success(), "{out:?}");
    let said: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(said["added"], json!([]), "{said}");
    assert_eq!(example.jobs(), 0);
    // That time is not lost. Whoever starts it again gets the job.
    let out = example.run(&["schedule", "nightly.json"]);
    assert_eq!(out["schedules"]["tidy"]["state"], "queued", "{out}");
}

#[cfg(unix)]
#[test]
fn a_precheck_ends_with_the_command_that_waits_for_it() {
    let example = slow_precheck();
    let mut schedule = start(&example);
    let precheck = precheck(&example);
    // SAFETY: plain calls without memory. Zero asks whether the process is still there.
    let signal = |id: i32, signal: i32| unsafe { libc::kill(id, signal) == 0 };
    assert!(signal(schedule.id() as i32, libc::SIGINT));
    assert!(!schedule.wait().unwrap().success());
    let end = Instant::now() + Duration::from_secs(20);
    while signal(precheck, 0) {
        assert!(Instant::now() < end, "the precheck goes on");
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(example.jobs(), 0);
}
