//! A loop changes its own program only after it has proved itself.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{
    fs::{self, File},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant, UNIX_EPOCH},
};

const SPOOL: &str = env!("CARGO_BIN_EXE_spool");
const GH: &str = r#"#!/bin/sh
case "$2" in
    */check-runs*) printf 'Linux\tsuccess\n' ;;
    list) echo '[]' ;;
    *) echo '[]' ;;
esac
"#;
const BUILD: &str = r#"#!/bin/sh
set -eu
git rev-parse HEAD > "$TEST_ROOT/built"
cp src/program made
"#;
const PROGRAM: &str = r#"#!/bin/sh
set -eu
if [ "$1" = --kept ]; then shift; fi
case "$1 ${2-}" in
    'queue work'|'improve run')
        printf '%s\n' "$1 $2" >> "$TEST_ROOT/changed"
        if [ -f "$TEST_ROOT/ends" ]; then exit 7; fi
        if [ "$1" = improve ]; then "$TEST_SPOOL" "$@" --plan > /dev/null; fi
        exit 0 ;;
    'queue status')
        if [ -f "$TEST_ROOT/unreadable" ]; then
            echo "Cannot read the queue"
            exit 2
        fi ;;
    'activity ')
        test ! -e .spool/runs/working/record.json
        if [ -f .spool/runs/legacy/record.json ]; then
            echo "Cannot read the old run"
            exit 2
        fi ;;
    'up example')
        test -f .spool/known
        echo "Tried the job" > "$TEST_ROOT/tried" ;;
esac
exec "$TEST_SPOOL" "$@"
"#;
const TERMINAL: &str = r#"
import os, select, subprocess, sys
ours, theirs = os.openpty()
run = subprocess.Popen(sys.argv[1:], stdout=theirs)
while run.poll() is None:
    if select.select([ours], [], [], 0.01)[0]:
        sys.stdout.buffer.write(os.read(ours, 4096))
while select.select([ours], [], [], 0)[0]:
    sys.stdout.buffer.write(os.read(ours, 4096))
raise SystemExit(run.returncode)
"#;

fn now() -> u64 {
    UNIX_EPOCH.elapsed().unwrap().as_secs()
}

fn executable(path: &Path, text: &str) {
    fs::write(path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn success(out: Output) -> String {
    assert!(
        out.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

struct Factory(tempfile::TempDir);

impl Factory {
    fn new() -> Self {
        let f = Self(tempfile::tempdir().unwrap());
        for dir in ["bin", "repo/src", ".spool"] {
            fs::create_dir_all(f.root().join(dir)).unwrap();
        }
        executable(&f.root().join("bin/gh"), GH);
        executable(&f.root().join("repo/src/program"), PROGRAM);
        executable(&f.root().join("repo/build"), BUILD);
        fs::create_dir_all(f.root().join("repo/src/queue")).unwrap();
        fs::write(f.root().join("repo/src/queue/work.rs"), "").unwrap();
        f.git(&["init", "-q", "-b", "main"]);
        f.git(&["add", "build", "src/queue/work.rs"]);
        f.git(&["commit", "-qm", "Start"]);
        f.git(&["add", "src/program"]);
        f.git(&["commit", "-qm", "Change the program"]);
        f.git(&["clone", "-q", "--bare", ".", "../hub.git"]);
        let hub = f.root().join("hub.git");
        f.git(&["remote", "add", "origin", hub.to_str().unwrap()]);
        f.save(
            "pool.json",
            json!({"version":1,"default":"one",
                "resources":{"one":{"group":"one","units":1,"context_bytes":65536,"command":["true"]},
                    "two":{"group":"two","units":1,"context_bytes":65536,"command":["true"]}},
                "groups":{"one":{"billing":"local","slots":1,"limit":90},
                    "two":{"billing":"local","slots":1,"limit":90}},
                "actions":{"one":{"writer":"one"},"two":{"writer":"two"}}}),
        );
        fs::write(f.root().join(".spool/known"), "A record to copy.").unwrap();
        f.json(&["improve", "pause"]);
        f
    }

    fn root(&self) -> &Path {
        self.0.path()
    }

    fn tool(&self, program: &str) -> Command {
        let path = std::env::var("PATH").unwrap_or_default();
        let mut command = Command::new(program);
        command
            .current_dir(self.root())
            .env("HOME", self.root())
            .env("XDG_CONFIG_HOME", self.root().join("config"))
            .env("XDG_CACHE_HOME", self.root().join("cache"))
            .env(
                "PATH",
                format!("{}:{path}", self.root().join("bin").display()),
            )
            .env("TEST_ROOT", self.root())
            .env("TEST_SPOOL", SPOOL)
            // Long ago, because a computer that has just started excuses a bad hour.
            .env("SPOOL_TEST_STARTED", "1")
            .env_remove("DISABLE_UPDATES")
            .env_remove("SPOOL_TEST_UPDATES");
        command
    }

    fn git(&self, args: &[&str]) -> String {
        success(
            self.tool("git")
                .current_dir(self.root().join("repo"))
                .args([
                    "-c",
                    "user.name=Writer",
                    "-c",
                    "user.email=writer@localhost",
                ])
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .output()
                .unwrap(),
        )
        .trim()
        .into()
    }

    fn spool(&self, args: &[&str]) -> Output {
        self.tool(SPOOL).args(args).output().unwrap()
    }

    fn json(&self, args: &[&str]) -> Value {
        serde_json::from_str(&success(self.spool(args))).unwrap()
    }

    fn words(&self, args: &[&str]) -> String {
        success(
            self.tool("python3")
                .args(["-c", TERMINAL, SPOOL])
                .args(args)
                .output()
                .unwrap(),
        )
    }

    fn save(&self, name: &str, value: Value) {
        let path = self.root().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        // The loop may read it just now, and takes half a record for none.
        let whole = path.with_extension("new");
        fs::write(&whole, value.to_string()).unwrap();
        fs::rename(whole, path).unwrap();
    }

    fn read(&self, name: &str) -> Value {
        serde_json::from_slice(&fs::read(self.root().join(name)).unwrap()).unwrap()
    }

    fn config(&self, switch: bool) {
        let mut program = json!({"version":1,"repo":"repo","budget":90,
            "areas":[{"id":"shift","files":["src/program","src/queue/work.rs"],"tests":["build"],"test":["true"]}],
            "ship":{"every_minutes":0,"remote":"origin"}});
        if switch {
            program["newest"] = json!({"every_hours":1,"build":["./build"],"program":"made"});
        }
        self.save("improve.json", program);
    }

    fn run(&self, seconds: &str) -> Output {
        self.spool(&[
            "improve",
            "run",
            "improve.json",
            "--for-seconds",
            seconds,
            "--interval-seconds",
            "1",
        ])
    }

    /// With nothing to improve the loop ends by itself once its build is over. So this only
    /// says when to give up, and a busy computer may take its time.
    fn run_to_its_end(&self) -> Output {
        self.run("90")
    }

    fn newest(&self) -> Value {
        self.json(&["improve", "status"])["newest"].clone()
    }

    fn build(&self) {
        self.config(true);
        self.run_until_built();
    }

    fn run_until_built(&self) {
        let mut loop_ = self
            .tool(SPOOL)
            .args([
                "improve",
                "run",
                "improve.json",
                "--for-seconds",
                "90",
                "--interval-seconds",
                "1",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let began = Instant::now();
        let record = self.root().join(".spool/newest/record.json");
        while began.elapsed() < Duration::from_secs(85) && loop_.try_wait().unwrap().is_none() {
            let result: Value = fs::read(&record)
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .unwrap_or_default();
            if result["stage"] == "ready" || result["why"].is_string() {
                self.json(&["queue", "stop"]);
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        success(loop_.wait_with_output().unwrap());
        let green = self.git(&["rev-parse", "main"]);
        assert_eq!(
            fs::read_to_string(self.root().join("built"))
                .unwrap()
                .trim(),
            green
        );
    }

    fn ready(&self) {
        self.landings(4);
        self.build();
        let record = self.newest();
        assert_eq!(record["stage"], "ready", "{record}");
        assert_eq!(record["before"]["landed"], 4);
        assert!(self.root().join("tried").is_file());
        assert!(!self.root().join(".spool/newest/trial").exists());
    }

    fn shift(&self) -> Output {
        self.spool(&["queue", "work", "--for-seconds", "2"])
    }

    fn change(&self, edit: impl FnOnce(&mut Value)) {
        let file = ".spool/newest/record.json";
        let mut record = self.read(file);
        edit(&mut record);
        self.save(file, record);
    }

    fn age(&self) {
        self.change(|row| row["since"] = json!(now() - 5401));
    }

    /// As if the loop had asked for changes all the time. The factory has it paused, so that
    /// nobody is asked, and that excuses a bad hour.
    fn asks(&self) {
        self.json(&["improve", "continue"]);
        let name = ".spool/improve/main/progress.json";
        let mut progress = self.read(name);
        assert!(progress["idle_at"].as_u64().unwrap() > now() - 60);
        progress["idle_at"] = json!(0);
        self.save(name, progress);
    }

    fn lock_loop(&self) -> File {
        let lock = File::open(self.root().join(".spool/improve/main/lock")).unwrap();
        lock.lock().unwrap();
        lock
    }

    fn landings(&self, count: usize) {
        let log: Vec<_> = (0..count)
            .map(|i| {
                json!({"job":format!("made-{i}"),"area":"shift","angle":"A change",
                "state":"landed","at":now(),"title":"A made-up change"})
            })
            .collect();
        self.save(
            ".spool/improve/record/progress.json",
            json!({"serial":count,"granted":0,"areas":{},"log":log}),
        );
    }

    fn changed(&self) -> String {
        fs::read_to_string(self.root().join("changed")).unwrap_or_default()
    }

    /// As if this one had ended after its change, with some of its time left.
    fn ended(&self, name: &str, program: Option<PathBuf>) {
        let path = format!(".spool/again/{name}.json");
        let mut note = self.read(&path);
        note["back"] = json!(0);
        note["ends"] = json!(now() + 20);
        if let Some(program) = program {
            note["program"] = json!(program);
        }
        self.save(&path, note);
    }

    fn another_shift(&self) {
        self.ended("queue", None);
        // A loop that still runs can be faster, so this may find nothing to do.
        self.json(&["queue", "again"]);
        let began = Instant::now();
        while self.read(".spool/again/queue.json")["tries"] == 0 {
            assert!(began.elapsed() < Duration::from_secs(20), "no other shift");
            thread::sleep(Duration::from_millis(100));
        }
    }

    fn candidate(&self) -> PathBuf {
        PathBuf::from(
            self.read(".spool/newest/record.json")["to"]
                .as_str()
                .unwrap(),
        )
    }
}

#[test]
fn the_shift_changes_first_then_the_loop_and_both_can_go_back() {
    let f = Factory::new();
    f.ready();
    success(f.shift());
    assert_eq!(f.changed(), "queue work\n");
    assert_eq!(f.newest()["stage"], "shift");
    f.age();
    success(f.spool(&["queue", "work"]));
    assert_eq!(f.newest()["stage"], "loop_ready");
    f.age();
    success(f.spool(&["queue", "work"]));
    assert_eq!(f.newest()["stage"], "loop_ready");
    success(f.run("4"));
    assert_eq!(f.changed(), "queue work\nimprove run\n");
    assert_eq!(f.newest()["stage"], "loop");
    assert!(f.newest()["loop_since"].as_u64().unwrap() >= now() - 5);

    // The loop ended after the change, before it proved itself. Its old program
    // starts again with the same arguments and leaves a normal report.
    f.ended("improve-main", Some(f.candidate()));
    assert_eq!(
        f.json(&["queue", "again"])["started"],
        json!(["improve-main"])
    );
    assert_eq!(f.newest()["stage"], "back");
    f.another_shift();
    assert_eq!(f.changed(), "queue work\nimprove run\n");
    f.json(&["queue", "stop"]);
}

#[test]
fn a_program_that_ends_at_once_is_left_out() {
    let f = Factory::new();
    f.ready();
    fs::write(f.root().join("ends"), "").unwrap();
    assert_eq!(f.shift().status.code(), Some(7));
    f.another_shift();
    let record = f.newest();
    assert_eq!(record["stage"], "back");
    assert_eq!(record["why"], "its shift ended without being told to");
    assert_eq!(f.changed(), "queue work\n");
    f.change(|row| row["looked"] = json!(0));
    fs::remove_file(f.root().join("built")).unwrap();
    success(f.run("2"));
    assert!(!f.root().join("built").exists());
}

#[test]
fn a_supervised_shift_does_not_restart_the_trial_that_crashed() {
    let f = Factory::new();
    f.ready();
    fs::write(f.root().join("ends"), "").unwrap();
    let supervised = || {
        let mut child = f
            .tool(SPOOL)
            .args(["--kept", "queue", "work", "--for-seconds", "2"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let _parent = child.stdin.take().unwrap();
        child.wait_with_output().unwrap()
    };
    assert_eq!(supervised().status.code(), Some(7));
    success(supervised());
    assert_eq!(f.newest()["stage"], "back");
    assert_eq!(f.changed(), "queue work\n");
}

#[test]
fn a_program_that_cannot_read_the_state_never_gets_work() {
    let f = Factory::new();
    fs::write(f.root().join("unreadable"), "").unwrap();
    f.build();
    let record = f.newest();
    assert_eq!(record["stage"], "rest");
    assert_eq!(
        record["why"],
        "`spool queue status` failed: Cannot read the queue"
    );
    success(f.shift());
    assert!(f.changed().is_empty());
}

#[test]
fn a_trial_reads_old_runs_without_taking_live_ones() {
    let f = Factory::new();
    for id in ["legacy", "working"] {
        f.save(&format!(".spool/runs/{id}/record.json"), json!({}));
    }
    let lock = File::create(f.root().join(".spool/runs/working/lock")).unwrap();
    lock.lock().unwrap();
    f.build();
    let record = f.newest();
    assert_eq!(record["stage"], "rest");
    assert_eq!(
        record["why"],
        "`spool activity` failed: Cannot read the old run"
    );
}

#[test]
fn a_bad_hour_brings_the_former_program_back_and_gives_the_loop_an_idea() {
    let f = Factory::new();
    f.ready();
    success(f.shift());
    // Keep restart out of this comparison: there is no missing shift in the
    // hour we are measuring.
    fs::remove_file(f.root().join(".spool/again/queue.json")).unwrap();
    f.landings(1);
    f.age();
    f.asks();
    {
        let _loop = f.lock_loop();
        success(f.spool(&["queue", "work"]));
    }
    let record = f.newest();
    assert_eq!(record["stage"], "back");
    assert_eq!(record["before"]["landed"], 4);
    assert_eq!(record["after"]["landed"], 1);
    let status = f.words(&["status"]);
    assert!(
        status.contains("Spool went back to its former version"),
        "{status}"
    );
    // A paused one keeps the idea and gives it to nobody yet.
    f.json(&["improve", "pause"]);
    success(f.run("1"));
    let progress = fs::read_to_string(f.root().join(".spool/improve/main/progress.json")).unwrap();
    assert!(
        progress.contains("Find the cause and repair it"),
        "{progress}"
    );
}

#[test]
fn a_stop_while_the_loop_changes_programs_ends_the_next_one() {
    let f = Factory::new();
    f.ready();
    f.change(|row| row["stage"] = json!("loop_ready"));
    // Somebody stops the queue after the former program has let go and before this one works.
    fs::copy(SPOOL, f.root().join("next")).unwrap();
    let stops =
        "#!/bin/sh\n\"$TEST_SPOOL\" queue stop > /dev/null\nexec \"$TEST_ROOT/next\" \"$@\"\n";
    fs::write(f.candidate(), stops).unwrap();
    let run = f.run("8");
    let report: Value = serde_json::from_slice(&run.stdout).unwrap();
    assert_eq!(f.newest()["stage"], "loop");
    assert_eq!(report["status"], "stopped");
}

#[test]
fn a_new_shift_that_compares_nothing_is_judged_by_the_loop() {
    let f = Factory::new();
    f.ready();
    success(f.shift());
    fs::remove_file(f.root().join(".spool/again/queue.json")).unwrap();
    f.landings(1);
    f.age();
    f.asks();
    // It is at work and says nothing.
    let shift = File::open(f.root().join(".spool/queue/worker.lock")).unwrap();
    shift.lock().unwrap();
    success(f.run("4"));
    let record = f.newest();
    assert_eq!(record["stage"], "back");
    assert_eq!(record["why"], "1 changes landed in an hour, and 4 before");
}

#[test]
fn a_paused_queue_explains_a_bad_hour() {
    let f = Factory::new();
    f.ready();
    success(f.shift());
    fs::remove_file(f.root().join(".spool/again/queue.json")).unwrap();
    f.landings(1);
    f.age();
    f.json(&["queue", "pause"]);
    let _loop = f.lock_loop();
    success(f.spool(&["queue", "work"]));
    let record = f.newest();
    assert_eq!(record["stage"], "shift");
    assert_eq!(record["after"]["landed"], 1);
    assert!(
        f.read(".spool/newest/record.json")["not_before"]
            .as_u64()
            .unwrap()
            > now()
    );
}

#[test]
fn an_hour_without_requests_says_nothing_about_a_version() {
    for (paused, budget) in [(true, 90), (false, 1), (false, 90)] {
        let f = Factory::new();
        f.ready();
        success(f.shift());
        fs::remove_file(f.root().join(".spool/again/queue.json")).unwrap();
        f.landings(1);
        f.age();
        f.asks();
        let mut config = f.read("improve.json");
        config["budget"] = json!(budget);
        f.save("improve.json", config);
        if paused {
            f.json(&["improve", "pause"]);
        }
        let shift = File::open(f.root().join(".spool/queue/worker.lock")).unwrap();
        shift.lock().unwrap();
        success(f.run("2"));
        let excused = paused || budget == 1;
        let record = f.read(".spool/newest/record.json");
        let told = format!("paused {paused}, budget {budget}: {record}");
        assert_eq!(record["stage"] == "shift", excused, "{told}");
        assert_eq!(record["bad"] == json!([]), excused, "{told}");
        assert_eq!(
            record["not_before"].as_u64() > Some(now()),
            excused,
            "{told}"
        );
    }
}

#[test]
fn a_computer_that_starts_again_is_no_fault_of_a_new_version() {
    let f = Factory::new();
    f.ready();
    fs::write(f.root().join("ends"), "").unwrap();
    let kept = |started: u64| {
        let mut child = f
            .tool(SPOOL)
            .args(["--kept", "queue", "work", "--for-seconds", "2"])
            .env("SPOOL_TEST_STARTED", started.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let _parent = child.stdin.take().unwrap();
        child.wait_with_output().unwrap()
    };
    // The new version is at work, and the power goes.
    assert_eq!(kept(1).status.code(), Some(7));
    fs::remove_file(f.root().join("ends")).unwrap();
    let note = File::options()
        .append(true)
        .open(f.root().join(".spool/again/queue.json"));
    let long = UNIX_EPOCH + Duration::from_secs(now() - 100);
    note.unwrap().set_modified(long).unwrap();
    success(kept(now() - 50));
    assert_eq!(f.newest()["stage"], "shift");
    assert_eq!(f.changed(), "queue work\nqueue work\n");

    // What did not land while it was off counts against nobody either.
    f.landings(1);
    f.age();
    f.asks();
    let _loop = f.lock_loop();
    let look = |started: u64| {
        let mut shift = f.tool(SPOOL);
        shift.args(["queue", "work"]);
        success(
            shift
                .env("SPOOL_TEST_STARTED", started.to_string())
                .output()
                .unwrap(),
        );
        f.newest()["stage"].clone()
    };
    assert_eq!(look(now() - 5000), "shift");
    f.change(|row| row["not_before"] = json!(0));
    assert_eq!(look(now() - 6000), "back");
}

#[test]
fn without_the_switch_the_loop_says_nothing_about_new_programs() {
    let f = Factory::new();
    f.config(false);
    success(f.run("1"));
    assert!(!f.root().join("built").exists());
    assert!(f.newest().is_null());
    assert!(!f.words(&["improve", "status"]).contains("Hour before"));
}

#[test]
fn turning_updates_off_prevents_a_staged_switch() {
    let f = Factory::new();
    f.ready();
    success(
        f.tool(SPOOL)
            .env("DISABLE_UPDATES", "1")
            .args(["queue", "work", "--for-seconds", "1"])
            .output()
            .unwrap(),
    );
    assert_eq!(f.newest()["stage"], "ready");
    assert!(f.changed().is_empty());
}

#[test]
fn embedded_installer_change_builds_a_new_program() {
    for script in ["install.py", "source_build.py"] {
        let f = Factory::new();
        f.config(true);
        let mut config = f.read("improve.json");
        config["budget"] = json!(0);
        f.save("improve.json", config);
        f.json(&["improve", "continue"]);
        f.save(
            ".spool/newest/record.json",
            json!({"stage":"kept", "commit":f.git(&["rev-parse", "main"]),
                "to":fs::canonicalize(SPOOL).unwrap(), "looked":1}),
        );

        let release = f.root().join("repo/release");
        fs::create_dir(&release).unwrap();
        let push = |file: &str| {
            fs::write(release.join(file), "# Change\n").unwrap();
            f.git(&["add", "release"]);
            f.git(&["commit", "-qm", file]);
            f.git(&["push", "origin", "main"]);
        };
        push("README.md");
        success(f.run_to_its_end());
        assert!(!f.root().join("built").exists());

        f.change(|row| row["looked"] = json!(1));
        push(script);
        f.run_until_built();
        assert_eq!(f.newest()["stage"], "ready", "{script}");
    }
}

#[test]
fn failed_update_build_looks_for_another_green_commit_sooner() {
    let f = Factory::new();
    f.config(true);
    let mut config = f.read("improve.json");
    config["budget"] = json!(0);
    config["ship"]["into"] = json!("updates");
    config["newest"]["every_hours"] = json!(6);
    f.save("improve.json", config);
    f.json(&["improve", "continue"]);

    // The first commit has the build script but no program to copy. A download can break
    // off once, so it gets a second try.
    let failed = f.git(&["rev-parse", "main^"]);
    f.git(&["push", "origin", "main^:refs/heads/updates"]);
    let mut looked = 0;
    for bad in [json!([]), json!([failed])] {
        let began = now();
        success(f.run_to_its_end());
        let record = f.read(".spool/newest/record.json");
        assert_eq!(record["bad"], bad);
        assert_eq!(
            record["why"],
            "its build failed: see newest.log beside the progress of the loop"
        );
        looked = record["looked"].as_u64().unwrap();
        let due = looked + 6 * 3600;
        assert!(
            (began + 600..=now() + 600).contains(&due),
            "next look due in {} seconds",
            due.saturating_sub(now())
        );
        f.change(|row| row["looked"] = json!(looked - 600));
    }

    f.git(&["push", "origin", "main:updates"]);
    f.change(|row| row["looked"] = json!(looked - 600));
    let began = now();
    success(f.run_to_its_end());
    let record = f.read(".spool/newest/record.json");
    assert_eq!(record["stage"], "ready");
    assert_eq!(record["commit"], f.git(&["rev-parse", "main"]));
    assert_eq!(record["bad"], json!([failed]));
    assert!(record["why"].is_null());
    assert!((began..=now()).contains(&record["looked"].as_u64().unwrap()));
}

#[test]
fn a_failed_call_of_gh_is_told_and_puts_off_the_next_look_by_ten_minutes() {
    let f = Factory::new();
    f.config(true);
    let mut config = f.read("improve.json");
    config["newest"]["every_hours"] = json!(6);
    f.save("improve.json", config);
    executable(&f.root().join("bin/gh"), "#!/bin/sh\nexit 1\n");
    let began = now();
    success(f.run("2"));
    let record = f.read(".spool/newest/record.json");
    assert_eq!(record["trouble"], "`gh api` failed");
    let due = record["looked"].as_u64().unwrap() + 6 * 3600;
    assert!((began + 600..=now() + 600).contains(&due), "{record}");
    let status = f.words(&["improve", "status"]);
    let status = status.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        status.contains("The last look for a newer commit failed: `gh api` failed."),
        "{status}"
    );

    executable(&f.root().join("bin/gh"), GH);
    f.change(|row| row["looked"] = json!(0));
    f.run_until_built();
    let record = f.newest();
    assert_eq!(
        (&record["stage"], &record["trouble"]),
        (&json!("ready"), &Value::Null)
    );
}

#[test]
fn a_shift_that_ends_its_calls_in_a_version_that_was_left_can_still_go_back() {
    let f = Factory::new();
    f.ready();
    success(f.shift());
    let left = f.candidate();
    f.change(|row| {
        row["stage"] = json!("back");
        row["bad"] = json!([row["commit"]]);
        row["looked"] = json!(0);
    });
    fs::write(f.root().join("repo/src/queue/work.rs"), "// Another one\n").unwrap();
    f.git(&["commit", "-qam", "Change it again"]);
    f.git(&["push", "-q", "origin", "main"]);
    fs::remove_file(f.root().join("built")).unwrap();
    let shift = File::open(f.root().join(".spool/queue/worker.lock")).unwrap();
    shift.lock().unwrap();
    let note = ".spool/again/queue.json";
    let mut run = f.read(note);
    run["program"] = json!(left);
    f.save(note, run);
    success(f.run("3"));
    assert!(!f.root().join("built").exists());

    // One in a terminal leaves no note. So the file it runs stays in any case.
    fs::remove_file(f.root().join(note)).unwrap();
    f.run_until_built();
    assert!(left.is_file() && f.candidate().is_file() && left != f.candidate());
    let former = f.read(".spool/newest/record.json")["former"].to_string();
    assert!(former.contains(left.to_str().unwrap()), "{former}");
}

#[test]
fn a_loop_with_nothing_left_to_improve_finishes_its_build() {
    let f = Factory::new();
    f.config(true);
    let mut config = f.read("improve.json");
    config["budget"] = json!(0);
    f.save("improve.json", config);
    f.json(&["improve", "continue"]);
    success(f.run_to_its_end());
    assert_eq!(f.newest()["stage"], "ready");
}

#[test]
fn status_says_what_runs_and_when_and_what_both_hours_gave() {
    let f = Factory::new();
    f.ready();
    success(f.shift());
    let ready = f.words(&["improve", "status"]);
    assert!(ready.contains("Hour after: Not measured yet."), "{ready}");
    f.age();
    success(f.run("4"));
    let status = f.words(&["improve", "status"]);
    let commit = f.git(&["rev-parse", "main"]);
    assert!(
        status.contains(&format!("The shift began running commit {commit}")),
        "{status}"
    );
    assert!(
        status
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .contains("The loop joined it less than a minute ago."),
        "{status}"
    );
    let hour = "4 changes landed, 0 calls ended and 0 calls failed.";
    for label in ["Hour before", "Hour after"] {
        assert!(status.contains(&format!("{label}: {hour}")), "{status}");
    }
    let forced = f.words(&["improve", "status", "--json"]);
    assert_eq!(
        serde_json::from_str::<Value>(&forced).unwrap()["newest"]["commit"],
        commit
    );
}

#[test]
fn status_names_each_time_it_went_back_and_the_rule() {
    let f = Factory::new();
    f.ready();
    let flat = || {
        let words = f.words(&["improve", "status"]);
        words.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let earlier = "Earlier versions that Spool went back from:";
    // It never went back.
    assert_eq!(f.newest()["returns"], json!([]));
    assert!(!flat().contains(earlier), "{}", flat());

    let _loop = f.lock_loop();
    // As if this commit had been at work for a good while, with nothing else to blame.
    let bad_hour = |commit: &str, before: Value| {
        f.change(|row| {
            row["stage"] = json!("shift");
            row["since"] = json!(now() - 5401);
            row["commit"] = json!(commit);
            row["before"] = before;
        });
        success(f.spool(&["queue", "work"]));
        assert_eq!(f.newest()["stage"], "back", "{commit}");
    };
    f.landings(1);
    f.asks();
    bad_hour("a1", json!({"landed":4,"calls":0,"failed":0,"accounts":2}));
    let first = "1 changes landed in an hour, and 4 before";
    let returns = f.newest()["returns"].clone();
    assert_eq!(returns.as_array().unwrap().len(), 1);
    assert_eq!(
        returns[0],
        json!({"at":f.newest()["since"],"commit":"a1","rule":"fewer_landings","why":first})
    );
    // The first lines are about this one, so it is not said twice.
    assert!(!flat().contains(earlier), "{}", flat());

    let calls: Vec<_> = (0..8)
        .flat_map(|i| {
            let worker = json!({"workers":[format!("w{i}")]});
            let end = if i < 5 { "worker_stopped" } else { "reply" };
            [
                json!({"seq":i * 2,"run":"broken","at":now() - 60,"event":"dispatch","detail":worker}),
                json!({"seq":i * 2 + 1,"run":"broken","at":now() - 30,"event":end,
                    "detail":{"worker":format!("w{i}")}}),
            ]
        })
        .collect();
    f.save(
        ".spool/runs/broken/record.json",
        json!({"id":"broken","input_sha256":"","pool_sha256":"","policy_sha256":"","action":"",
            "status":"ended","units":1,"replies":{},"events":calls}),
    );
    bad_hour("b2", json!({"landed":1,"calls":10,"failed":1,"accounts":2}));
    let second = "62 % of the calls of an hour broke off, and 10 % before";
    let returns = f.newest()["returns"].clone();
    assert_eq!(returns[0]["commit"], "a1");
    assert_eq!(returns[1]["commit"], "b2");
    assert_eq!(returns[1]["rule"], "more_failed_calls");
    assert_eq!(returns[1]["why"], second);
    let status = flat();
    assert!(status.contains(&format!("Reason: {second}.")), "{status}");
    let line = format!("{earlier} Commit a1, less than a minute ago. Fewer landings: {first}.");
    assert!(status.contains(&line), "{status}");
    assert!(!status.contains("Commit b2, "), "{status}");

    // Another version is ready, so both of them are earlier ones now.
    f.change(|row| {
        row["stage"] = json!("ready");
        row["why"] = Value::Null;
    });
    let status = flat();
    let line =
        format!("Commit b2, less than a minute ago. More failed calls: {second}. Commit a1,");
    assert!(status.contains(&line), "{status}");
}

#[test]
fn a_proved_loop_ready_transition_does_not_launch_delivery_follow_up_first() {
    let f = Factory::new();
    f.ready();
    success(f.shift());
    f.age();
    success(f.spool(&["queue", "work"]));
    assert_eq!(f.newest()["stage"], "loop_ready");

    let mut config = f.read("improve.json");
    config["ship"]["then"] = json!(["sh", "-c", "touch \"$TEST_ROOT/sentinel\" && sleep 5"]);
    f.save("improve.json", config);

    let main = f.git(&["rev-parse", "main"]);
    let mut progress = f.read(".spool/improve/main/progress.json");
    progress["delivery"]["then"] = json!(main);
    f.save(".spool/improve/main/progress.json", progress);

    success(f.run("3"));
    assert!(
        !f.root().join("sentinel").exists(),
        "old loop launched delivery follow-up before switching to proved loop_ready program"
    );
    assert_eq!(f.newest()["stage"], "loop");
    assert_eq!(f.changed(), "queue work\nimprove run\n");
    assert_eq!(
        f.read(".spool/improve/main/progress.json")["delivery"]["then"],
        json!(main)
    );
}

#[test]
fn an_early_stop_and_expired_deadline_preserve_stop_generation_and_do_not_switch() {
    let f = Factory::new();
    f.ready();
    success(f.shift());
    f.age();
    success(f.spool(&["queue", "work"]));
    assert_eq!(f.newest()["stage"], "loop_ready");

    let mut config = f.read("improve.json");
    config["ship"]["then"] = json!(["sh", "-c", "touch \"$TEST_ROOT/sentinel\""]);
    f.save("improve.json", config);

    let main = f.git(&["rev-parse", "main"]);
    let mut progress = f.read(".spool/improve/main/progress.json");
    progress["delivery"]["then"] = json!(main);
    f.save(".spool/improve/main/progress.json", progress);

    // A stop that arrived since generation 0 stops the loop before any switch or launch.
    f.json(&["queue", "stop"]);
    let stopped: Value = serde_json::from_str(&success(f.spool(&[
        "improve",
        "run",
        "improve.json",
        "--for-seconds",
        "5",
        "--interval-seconds",
        "1",
        "--stops-before",
        "0",
    ])))
    .unwrap();
    assert_eq!(stopped["status"], "stopped");
    assert!(stopped.get("goes_on").is_none());
    assert_eq!(f.newest()["stage"], "loop_ready");
    assert!(!f.root().join("sentinel").exists());
    assert_eq!(f.changed(), "queue work\n");

    // With zero time left (--for-seconds 0), the loop respects its deadline and does not switch.
    let mut progress = f.read(".spool/improve/main/progress.json");
    progress["delivery"]["then"] = Value::Null;
    f.save(".spool/improve/main/progress.json", progress);
    let single: Value = serde_json::from_str(&success(f.run("0"))).unwrap();
    assert!(single.get("goes_on").is_none());
    assert_ne!(single["status"], "changes");
    assert_eq!(f.newest()["stage"], "loop_ready");
    assert_eq!(f.changed(), "queue work\n");
}

#[test]
fn ongoing_delivery_work_is_joined_and_recorded_before_switching() {
    let f = Factory::new();
    f.ready();
    success(f.shift());
    assert_eq!(f.newest()["stage"], "shift");

    let script = r#"#!/bin/sh
set -eu
printf '%s\n' "$SPOOL_COMMIT" >> "$TEST_ROOT/followups"
touch "$TEST_ROOT/started"
i=0
while [ ! -f "$TEST_ROOT/release" ] && [ "$i" -lt 100 ]; do
    sleep 0.1
    i=$((i + 1))
done
"#;
    executable(&f.root().join("bin/followup"), script);
    let mut config = f.read("improve.json");
    config["ship"]["then"] = json!(["followup"]);
    f.save("improve.json", config);

    let main = f.git(&["rev-parse", "main"]);
    let mut progress = f.read(".spool/improve/main/progress.json");
    progress["delivery"]["then"] = json!(main);
    f.save(".spool/improve/main/progress.json", progress);

    let mut loop_ = f
        .tool(SPOOL)
        .args([
            "improve",
            "run",
            "improve.json",
            "--for-seconds",
            "15",
            "--interval-seconds",
            "1",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let began = Instant::now();
    while !f.root().join("started").exists() {
        assert!(
            began.elapsed() < Duration::from_secs(10),
            "ongoing follow-up never started"
        );
        thread::sleep(Duration::from_millis(50));
    }

    // Prove loop_ready while the already-started follow-up is still running.
    f.age();
    success(f.spool(&["queue", "work"]));
    assert_eq!(f.newest()["stage"], "loop_ready");
    assert!(loop_.try_wait().unwrap().is_none());

    // Release the already-started follow-up; the old loop joins it, saves the receipt, and switches.
    fs::write(f.root().join("release"), "").unwrap();
    success(loop_.wait_with_output().unwrap());

    assert_eq!(
        fs::read_to_string(f.root().join("followups")).unwrap(),
        format!("{main}\n")
    );
    let progress = f.read(".spool/improve/main/progress.json");
    assert_eq!(progress["delivery"]["released"], json!(main));
    assert!(progress["delivery"]["then"].is_null());
    assert_eq!(progress["delivery"]["last"][0], json!(main));
    assert_eq!(f.newest()["stage"], "loop");
    assert_eq!(f.changed(), "queue work\nimprove run\n");
}

#[test]
fn mixed_version_handoff_runs_deferred_delivery_follow_up_in_new_program() {
    let f = Factory::new();
    f.ready();
    success(f.shift());
    f.age();
    success(f.spool(&["queue", "work"]));
    assert_eq!(f.newest()["stage"], "loop_ready");

    let next = f.root().join("next");
    fs::copy(SPOOL, &next).unwrap();
    let wrapper = "#!/bin/sh\nprintf '%s\\n' \"$*\" > \"$TEST_ROOT/handoff_args\"\nexec \"$TEST_ROOT/next\" \"$@\"\n";
    executable(&f.candidate(), wrapper);

    let mut config = f.read("improve.json");
    config["ship"]["then"] = json!([
        "sh",
        "-c",
        "printf '%s\\n%s\\n' \"$SPOOL_BIN\" \"$SPOOL_COMMIT\" > \"$TEST_ROOT/ran_by\""
    ]);
    f.save("improve.json", config);

    let main = f.git(&["rev-parse", "main"]);
    let mut progress = f.read(".spool/improve/main/progress.json");
    progress["delivery"]["then"] = json!(main);
    f.save(".spool/improve/main/progress.json", progress);

    let out = success(f.run("6"));
    let report: Value = serde_json::from_str(&out).unwrap();
    assert_ne!(report["status"], "changes");
    assert_eq!(f.newest()["stage"], "loop");

    let args = fs::read_to_string(f.root().join("handoff_args")).unwrap();
    assert!(args.contains("--for-seconds"), "{args}");
    assert!(args.contains("--stops-before 1"), "{args}");

    let ran_by = fs::read_to_string(f.root().join("ran_by")).unwrap();
    let mut lines = ran_by.lines();
    let bin = PathBuf::from(lines.next().unwrap()).canonicalize().unwrap();
    assert_eq!(bin, next.canonicalize().unwrap());
    assert_eq!(lines.next().unwrap(), main);

    let progress = f.read(".spool/improve/main/progress.json");
    assert_eq!(progress["delivery"]["released"], json!(main));
    assert!(progress["delivery"]["then"].is_null());
    assert_eq!(progress["delivery"]["last"][0], json!(main));
}

#[test]
fn early_handoff_preserves_persisted_issue_linked_idea_and_teammate() {
    let f = Factory::new();
    f.ready();
    success(f.shift());
    f.age();
    success(f.spool(&["queue", "work"]));
    assert_eq!(f.newest()["stage"], "loop_ready");

    let mut progress = f.read(".spool/improve/main/progress.json");
    progress["areas"]["shift"] = json!({
        "source": "",
        "next": 0,
        "tried": 0,
        "asked_at": 0,
        "ideas": [{
            "text": "Fix issue 42",
            "judge": false,
            "issue": 42,
            "urgent": false
        }]
    });
    progress["tracker"]["offers"]["jobs"] = json!({
        "42": {
            "job": "offer-42",
            "area": "shift",
            "angle": "correctness",
            "idea": null,
            "source": "",
            "at": 1,
            "title": "Fix issue 42",
            "comment": null,
            "teammate": "agent-a",
            "heard": 1,
            "session": null,
            "pulls": {},
            "over": null,
            "withdrawn": false,
            "done": null,
            "merged": null,
            "judged": 0
        }
    });
    f.save(".spool/improve/main/progress.json", progress);

    success(f.run("3"));
    assert_eq!(f.newest()["stage"], "loop");
    assert_eq!(f.changed(), "queue work\nimprove run\n");

    let after = f.read(".spool/improve/main/progress.json");
    let ideas = after["areas"]["shift"]["ideas"].as_array().unwrap();
    assert_eq!(ideas.len(), 1);
    assert_eq!(ideas[0]["issue"], json!(42));
    assert_eq!(ideas[0]["text"], json!("Fix issue 42"));
    assert_eq!(
        after["tracker"]["offers"]["jobs"]["42"]["teammate"],
        json!("agent-a")
    );
}

#[test]
fn stop_during_drain_exits_stopped_without_blocking_on_running_work() {
    let f = Factory::new();
    f.ready();
    success(f.shift());
    assert_eq!(f.newest()["stage"], "shift");

    let script = r#"#!/bin/sh
set -eu
touch "$TEST_ROOT/started"
i=0
while [ ! -f "$TEST_ROOT/release" ] && [ "$i" -lt 100 ]; do
    sleep 0.1
    i=$((i + 1))
done
"#;
    executable(&f.root().join("bin/followup"), script);
    let mut config = f.read("improve.json");
    config["ship"]["then"] = json!(["followup"]);
    f.save("improve.json", config);

    let main = f.git(&["rev-parse", "main"]);
    let mut progress = f.read(".spool/improve/main/progress.json");
    progress["delivery"]["then"] = json!(main);
    f.save(".spool/improve/main/progress.json", progress);

    let loop_ = f
        .tool(SPOOL)
        .args([
            "improve",
            "run",
            "improve.json",
            "--for-seconds",
            "15",
            "--interval-seconds",
            "1",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let began = Instant::now();
    while !f.root().join("started").exists() {
        assert!(
            began.elapsed() < Duration::from_secs(10),
            "ongoing follow-up never started"
        );
        thread::sleep(Duration::from_millis(50));
    }

    // Prove loop_ready while the follow-up is still running, then request stop.
    f.age();
    success(f.spool(&["queue", "work"]));
    assert_eq!(f.newest()["stage"], "loop_ready");

    let stopped_at = Instant::now();
    f.json(&["queue", "stop"]);
    let out = success(loop_.wait_with_output().unwrap());
    let elapsed = stopped_at.elapsed();
    fs::write(f.root().join("release"), "").unwrap();

    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(report["status"], "stopped");
    assert!(report.get("goes_on").is_none());
    assert!(
        elapsed < Duration::from_secs(5),
        "stop during drain blocked on unfinished follow-up for {elapsed:?}"
    );
    assert_eq!(f.newest()["stage"], "loop_ready");
    assert_eq!(
        f.read(".spool/improve/main/progress.json")["delivery"]["then"],
        json!(main)
    );
}
