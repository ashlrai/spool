//! Whoever comes to a computer finds the factory that works there. The person's
//! own folder is one of the test, so only its factories count.
mod support;

use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

const WORKER: &str = r#"
import json, pathlib, sys, time
root = pathlib.Path(__file__).parent
request = json.load(sys.stdin)
(root / "started").touch()
deadline = time.monotonic() + 30
while (root / "hold").exists() and time.monotonic() < deadline:
    time.sleep(0.02)
print(json.dumps(dict(brief="done", edits={"code": "fixed\n"})))
"#;

struct Computer(tempfile::TempDir);

impl Computer {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    /// The real path, as Spool writes it down.
    fn path(&self, name: &str) -> PathBuf {
        self.0.path().canonicalize().unwrap().join(name)
    }

    /// A factory with one worker and a job that it can do.
    fn factory(&self, name: &str) -> PathBuf {
        let root = self.path(name);
        fs::create_dir_all(&root).unwrap();
        let python = if cfg!(windows) { "python" } else { "python3" };
        let pool = json!({"version":1,"default":"solo",
            "resources":{"solo":{"group":"here","units":1,"context_bytes":32768,
                "command":[python,"-I","-S",root.join("worker.py")]}},
            "groups":{"here":{"billing":"local","slots":1,"limit":30}},
            "actions":{"solo":{"writer":"solo"}}});
        let check = "import sys;sys.exit(open('code').read().replace('\\r','')!='fixed\\n')";
        let job = json!({"version":1,"family":"repair","goal":"Fix the code file.","root":".",
            "files":["code"],"writable":["code"],"verify":[python,"-c",check],"budget":2,
            "timeout_ms":60000});
        for (file, text) in [
            ("worker.py", WORKER.into()),
            ("code", "broken\n".into()),
            ("pool.json", pool.to_string()),
            ("job.json", job.to_string()),
        ] {
            fs::write(root.join(file), text).unwrap();
        }
        root
    }

    fn spool(&self, dir: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_spool"));
        command.env("XDG_CONFIG_HOME", self.path("config"));
        command.current_dir(dir).args(args);
        command
    }

    fn run(&self, dir: &Path, args: &[&str]) -> Value {
        answer(self.spool(dir, args).output().unwrap())
    }

    fn list(&self) -> Vec<Value> {
        let list = self.run(&self.path(""), &["factories"]);
        list["factories"].as_array().unwrap().clone()
    }

    /// What is written down.
    fn records(&self) -> usize {
        fs::read_dir(self.path("config/spool/factories")).map_or(0, Iterator::count)
    }
}

fn answer(out: Output) -> Value {
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    serde_json::from_str(&text).unwrap()
}

fn until(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(60), "no {what}");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn the_factory_at_work_comes_first_with_what_it_does() {
    let here = Computer::new();
    assert!(here.list().is_empty());

    let (busy, calm) = (here.factory("busy"), here.factory("calm"));
    here.run(&calm, &["queue", "add", "job.json", "--id", "one"]);
    here.run(&calm, &["queue", "work"]);
    here.run(&calm, &["queue", "add", "job.json", "--id", "left"]);
    for id in ["one", "two"] {
        here.run(&busy, &["queue", "add", "job.json", "--id", id]);
    }
    // Nobody named the pool to `spool factories`. Its queue wrote it down.
    fs::write(busy.join("hold"), "").unwrap();
    let mut work = here.spool(&busy, &["queue", "work"]);
    let work = work.stdout(Stdio::piped()).spawn().unwrap();
    until("agent at work", || busy.join("started").exists());

    let [first, second] = here.list().try_into().unwrap();
    assert_eq!(
        first,
        json!({"name":"busy","pool":busy.join("pool.json"),"state":"working","running":1,
            "waiting":1,"finished_at":null,"says":"The factory in busy is working: 1 job running."})
    );
    assert!(second["finished_at"].is_u64());
    assert_eq!(
        second,
        json!({"name":"calm","pool":calm.join("pool.json"),"state":"resting","running":0,
            "waiting":1,"finished_at":second["finished_at"]})
    );

    fs::remove_file(busy.join("hold")).unwrap();
    let done = answer(work.wait_with_output().unwrap());
    assert_eq!(done["counts"]["verified"], 2);
    // Now both rest, and the one that finished something last comes first.
    let [first, second] = here.list().try_into().unwrap();
    assert_eq!(first["name"], "busy");
    assert_eq!(first["state"], "resting");
    assert!(first["finished_at"].as_u64() >= second["finished_at"].as_u64());
    // Nobody started what waits in the other one.
    let queue = here.run(&calm, &["queue", "status"]);
    assert_eq!(queue["counts"], json!({"queued":1,"verified":1}));
}

/// A command given in the project, and not beside the pool, is no reason to make a second one.
#[test]
fn a_command_away_from_the_pool_names_the_factory_that_is_there() {
    let here = Computer::new();
    let project = here.path("project");
    fs::create_dir(&project).unwrap();
    let said = || {
        let land = ["queue", "land", "big-old"];
        let out = here.spool(&project, &land).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        let error: Value = serde_json::from_slice(&out.stderr).unwrap();
        error["error"].as_str().unwrap().to_owned()
    };
    assert!(said().contains("Make a factory with"), "{}", said());
    let one = here.factory("one");
    here.run(&one, &["factories"]);
    let pool = one.join("pool.json").display().to_string();
    let why = said();
    assert!(!why.contains("Make a factory"), "{why}");
    assert!(
        why.contains(&format!("The pool of your factory is {pool}")),
        "{why}"
    );
    here.run(&here.factory("two"), &["factories"]);
    let why = said();
    assert!(why.contains("`spool factories` lists yours."), "{why}");
    assert!(
        !why.contains("Make a factory") && !why.contains(&pool),
        "{why}"
    );
}

#[test]
fn a_factory_that_does_a_job_without_a_queue_is_at_work_too() {
    let here = Computer::new();
    let alone = here.factory("alone");
    // A shift without a job writes down where it is.
    here.run(&alone, &["queue", "work"]);
    fs::write(alone.join("hold"), "").unwrap();
    let mut work = here.spool(&alone, &["run", "job.json", "--id", "first"]);
    let work = work.stdout(Stdio::piped()).spawn().unwrap();
    until("agent at work", || alone.join("started").exists());
    let [seen] = here.list().try_into().unwrap();
    fs::remove_file(alone.join("hold")).unwrap();
    assert_eq!(
        answer(work.wait_with_output().unwrap())["status"],
        "verified"
    );
    assert_eq!(
        (&seen["state"], &seen["running"], &seen["says"]),
        (
            &json!("working"),
            &json!(1),
            &json!("The factory in alone is working: 1 job running.")
        )
    );
    assert_eq!(here.list()[0]["state"], "resting");
}

#[test]
fn a_new_factory_is_known_and_can_have_a_name() {
    let here = Computer::new();
    let elsewhere = here.path("");
    let hello = || here.run(&elsewhere, &[]);
    assert_eq!(hello()["next"], "spool up");
    let init = ["init", "one", "--model", "test"];
    let pool = here.run(&elsewhere, &init)["pool"].clone();
    assert_eq!(here.list()[0]["pool"], pool);
    // An agent that lands here finds it, whatever it types first.
    assert_eq!(hello()["next"], "spool factories");
    let lost = here.spool(&elsewhere, &["status"]).output().unwrap();
    assert!(String::from_utf8_lossy(&lost.stderr).contains("`spool factories`"));

    let name = |name: &str| {
        let args = ["factories", "--name", name];
        here.spool(&here.path("one"), &args).output().unwrap()
    };
    assert_eq!(
        answer(name(" Night shift "))["factories"][0]["name"],
        "Night shift"
    );
    assert_eq!(here.list()[0]["name"], "Night shift");
    // Work writes its factory down again and leaves the name as it is.
    here.run(&here.path("one"), &["queue", "work"]);
    assert_eq!(here.list()[0]["name"], "Night shift");
    for bad in ["x".repeat(61), "a\u{1b}[2Jb".into(), "a\nb".into()] {
        let out = name(&bad);
        assert!(String::from_utf8_lossy(&out.stderr).contains("at most 60 letters"));
    }
    assert_eq!(answer(name(""))["factories"][0]["name"], "one");
    // There is nothing to name here.
    let out = here
        .spool(&elsewhere, &["factories", "--name", "x"])
        .output();
    assert!(String::from_utf8_lossy(&out.unwrap().stderr).contains("--pool"));
}

#[test]
fn several_at_once_are_all_written_down() {
    let here = Computer::new();
    let factories: Vec<_> = (0..12).map(|n| here.factory(&format!("f{n}"))).collect();
    let runs: Vec<_> = factories
        .iter()
        .flat_map(|dir| [dir, dir])
        .map(|dir| {
            let mut command = here.spool(dir, &["factories"]);
            command.stdout(Stdio::piped()).spawn().unwrap()
        })
        .collect();
    for run in runs {
        answer(run.wait_with_output().unwrap());
    }
    assert_eq!(here.list().len(), 12);
    assert_eq!(here.records(), 12);
}

#[test]
fn a_factory_that_is_gone_or_only_for_practice_is_not_listed() {
    let here = Computer::new();
    let (stays, goes) = (here.factory("stays"), here.factory("goes"));
    for dir in [&stays, &goes] {
        here.run(dir, &["queue", "work"]);
    }
    assert_eq!(here.list().len(), 2);
    fs::remove_file(goes.join("pool.json")).unwrap();
    assert_eq!(here.list().len(), 1);
    assert_eq!(here.records(), 1);

    // One that cannot be read is still there. Its jobs are unknown, also while
    // a newer Spool works on them.
    fs::write(stays.join("pool.json"), "{").unwrap();
    let mut row = json!({"name":"stays","pool":stays.join("pool.json"),"state":"unreadable",
        "running":null,"waiting":null,"finished_at":null});
    assert_eq!(here.list(), [row.clone()]);
    let lock = fs::File::open(stays.join(".spool/queue/worker.lock")).unwrap();
    lock.lock().unwrap();
    row["state"] = json!("working");
    row["says"] = json!("The factory in stays is working.");
    assert_eq!(here.list(), [row]);
    drop(lock);

    let elsewhere = here.path("");
    let practice = ["community", "prepare", "alias-3", "pilot", "--practice"];
    here.run(&elsewhere, &practice);
    here.run(&here.path("pilot"), &["queue", "work"]);
    assert_eq!(here.list().len(), 1);
    // Who stands in one still sees it.
    let list = here.run(&here.path("pilot"), &["factories"]);
    assert_eq!(list["factories"].as_array().unwrap().len(), 2);
    assert_eq!(here.records(), 1);
}

#[test]
fn a_factory_keeps_its_name_while_its_disk_is_away() {
    let here = Computer::new();
    let (disk, away) = (here.factory("disk"), here.path("away"));
    here.run(&disk, &["factories", "--name", "Night shift"]);
    fs::rename(&disk, &away).unwrap();
    assert!(here.list().is_empty());
    assert_eq!(here.records(), 1);
    // The folder for a disk can be there without the disk.
    fs::create_dir(&disk).unwrap();
    assert!(here.list().is_empty());
    assert_eq!(here.records(), 1);
    fs::remove_dir(&disk).unwrap();
    fs::rename(&away, &disk).unwrap();
    let [row] = here.list().try_into().unwrap();
    assert_eq!(row["name"], "Night shift", "{row}");
}

#[cfg(unix)]
#[test]
fn names_come_without_a_look_into_any_folder() {
    let here = Computer::new();
    let dir = here.factory("away");
    here.run(&dir, &["queue", "work"]);
    // Whoever opens this waits for ever, as while macOS asks about a folder.
    let pool = dir.join("pool.json");
    fs::remove_file(&pool).unwrap();
    let made = Command::new("mkfifo").arg(&pool).status().unwrap();
    assert!(made.success());
    let row = json!({"name":"away","pool":pool,"state":"unread",
        "running":null,"waiting":null,"finished_at":null});
    for from in [here.path(""), dir] {
        let list = here.run(&from, &["factories", "--names"]);
        assert_eq!(list["factories"], json!([row]));
    }
}

#[cfg(unix)]
#[test]
fn work_goes_on_where_nothing_can_be_written_down() {
    use std::os::unix::fs::PermissionsExt;
    let here = Computer::new();
    let dir = here.factory("factory");
    let config = here.path("config");
    fs::create_dir(&config).unwrap();
    fs::set_permissions(&config, fs::Permissions::from_mode(0o500)).unwrap();
    here.run(&dir, &["queue", "add", "job.json", "--id", "one"]);
    let run = |args: &[&str]| {
        let mut command = here.spool(&dir, args);
        support::like_anyone(&mut command);
        answer(command.output().unwrap())
    };
    assert_eq!(run(&["queue", "work"])["counts"]["verified"], 1);
    assert_eq!(run(&["factories"])["factories"][0]["name"], "factory");
    assert_eq!(fs::read_dir(&config).unwrap().count(), 0);
}

#[test]
fn a_pool_folder_does_not_share_its_default_name_with_a_named_factory() {
    let here = Computer::new();
    let default = here.factory("pool");
    let other = here.factory("other");
    here.run(&default, &["factories"]);
    here.run(&other, &["factories", "--name", "My factory"]);
    let list = here.list();
    let names: Vec<_> = list
        .iter()
        .map(|row| row["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names.iter().filter(|&&name| name == "My factory").count(),
        1
    );
    let default_row = list
        .iter()
        .find(|row| row["pool"] == json!(default.join("pool.json")))
        .unwrap();
    assert_ne!(default_row["name"], "My factory");
    assert!(default_row["name"].as_str().unwrap().ends_with("pool"));
}

#[test]
fn a_corrupt_factory_record_is_repaired_when_seen_again() {
    let here = Computer::new();
    let dir = here.factory("repair");
    here.run(&dir, &["factories"]);
    assert_eq!(here.records(), 1);
    let record = fs::read_dir(here.path("config/spool/factories"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::write(&record, "{").unwrap();
    assert!(here.list().is_empty());

    here.run(&dir, &["factories"]);
    let [row] = here.list().try_into().unwrap();
    assert_eq!(row["name"], "repair");
    assert_eq!(row["pool"], json!(dir.join("pool.json")));
}

#[test]
fn a_bad_name_written_down_is_never_said() {
    let here = Computer::new();
    let dir = here.factory("steady");
    here.run(&dir, &["factories"]);
    let record = fs::read_dir(here.path("config/spool/factories"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let pool = dir.join("pool.json");
    fs::write(
        &record,
        json!({"pool":pool,"name":"a\u{1b}[2Jb"}).to_string(),
    )
    .unwrap();
    assert_eq!(here.list()[0]["name"], "steady");
}

#[test]
fn names_do_not_check_or_prune_factory_folders() {
    let here = Computer::new();
    let dir = here.factory("away");
    here.run(&dir, &["factories"]);
    let pool = dir.join("pool.json");
    fs::remove_file(&pool).unwrap();

    let list = here.run(&here.path(""), &["factories", "--names"]);
    assert_eq!(
        list["factories"],
        json!([{"name":"away","pool":pool,"state":"unread",
            "running":null,"waiting":null,"finished_at":null}])
    );
    assert_eq!(here.records(), 1);
    assert!(here.list().is_empty());
    assert_eq!(here.records(), 0);
}

#[test]
fn naming_a_missing_pool_reports_the_path() {
    let here = Computer::new();
    let out = here
        .spool(
            &here.path(""),
            &["factories", "--name", "x", "--pool", "missing.json"],
        )
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("missing.json"), "{stderr}");
    assert!(stderr.contains("--pool"), "{stderr}");
}

#[test]
fn corrupt_factory_records_are_pruned_when_listing() {
    let here = Computer::new();
    let dir = here.factory("steady");
    here.run(&dir, &["factories"]);
    let records = here.path("config/spool/factories");
    for n in 0..20 {
        fs::write(records.join(format!("corrupt-{n}.json")), "{").unwrap();
    }
    assert_eq!(here.records(), 21);

    let list = here.run(&here.path(""), &["factories", "--names"]);
    assert_eq!(list["factories"].as_array().unwrap().len(), 1);
    assert_eq!(here.records(), 21);

    assert_eq!(here.list().len(), 1);
    assert_eq!(here.records(), 1);
}

#[test]
fn a_blank_name_written_down_falls_back_to_the_folder() {
    let here = Computer::new();
    let dir = here.factory("steady");
    here.run(&dir, &["factories"]);
    let record = fs::read_dir(here.path("config/spool/factories"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let pool = dir.join("pool.json");
    for blank in ["", "   "] {
        fs::write(&record, json!({"pool":pool,"name":blank}).to_string()).unwrap();
        assert_eq!(here.list()[0]["name"], "steady");
    }
}

#[test]
fn a_stored_name_with_spaces_is_kept_as_written() {
    let here = Computer::new();
    let dir = here.factory("steady");
    here.run(&dir, &["factories"]);
    let record = fs::read_dir(here.path("config/spool/factories"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let pool = dir.join("pool.json");
    fs::write(&record, json!({"pool":pool,"name":" west "}).to_string()).unwrap();
    assert_eq!(here.list()[0]["name"], " west ");
}

#[test]
fn a_record_whose_name_is_not_text_keeps_its_pool() {
    let here = Computer::new();
    let dir = here.factory("steady");
    here.run(&dir, &["factories"]);
    let record = fs::read_dir(here.path("config/spool/factories"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let pool = dir.join("pool.json");
    fs::write(&record, json!({"pool": pool, "name": 7}).to_string()).unwrap();

    let list = here.list();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["name"], "steady");
    assert_eq!(list[0]["pool"], json!(pool));
    assert_eq!(here.records(), 1);
    let text = fs::read_to_string(record).unwrap();
    assert!(!text.contains("\"name\":7"), "{text}");
    assert!(!text.contains("\"name\": 7"), "{text}");
}

#[cfg(unix)]
#[test]
fn an_unreadable_factory_record_is_left_in_place() {
    use std::os::unix::fs::PermissionsExt;
    let here = Computer::new();
    let dir = here.factory("steady");
    here.run(&dir, &["factories"]);
    let records = here.path("config/spool/factories");
    let record = fs::read_dir(&records)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::set_permissions(&record, fs::Permissions::from_mode(0o000)).unwrap();

    let mut command = here.spool(&here.path(""), &["factories"]);
    support::like_anyone(&mut command);
    let list = answer(command.output().unwrap());
    assert!(list["factories"].as_array().unwrap().is_empty());
    assert_eq!(here.records(), 1);

    fs::set_permissions(&record, fs::Permissions::from_mode(0o600)).unwrap();
    let [row] = here.list().try_into().unwrap();
    assert_eq!(row["name"], "steady");
    assert_eq!(row["pool"], json!(dir.join("pool.json")));
}

#[test]
fn a_record_with_an_empty_pool_is_not_listed() {
    let here = Computer::new();
    let dir = here.factory("steady");
    here.run(&dir, &["factories"]);
    let records = here.path("config/spool/factories");
    fs::write(
        records.join("empty.json"),
        json!({"pool": "", "name": "ghost"}).to_string(),
    )
    .unwrap();

    let list = here.run(&here.path(""), &["factories", "--names"]);
    assert_eq!(list["factories"].as_array().unwrap().len(), 1);
    assert_eq!(list["factories"][0]["name"], "steady");
    assert_eq!(here.records(), 2);

    assert_eq!(here.list().len(), 1);
    assert_eq!(here.records(), 1);
}

#[test]
fn a_name_with_control_characters_explains_why_it_was_rejected() {
    let here = Computer::new();
    let dir = here.factory("steady");
    let out = here
        .spool(&dir, &["factories", "--name", "a\nb"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("control"), "{stderr}");
}

#[test]
fn a_record_with_a_relative_pool_is_not_listed() {
    let here = Computer::new();
    let dir = here.factory("steady");
    here.run(&dir, &["factories"]);
    let other = here.factory("other");
    let records = here.path("config/spool/factories");
    fs::write(
        records.join("relative.json"),
        json!({"pool": "pool.json", "name": "relative"}).to_string(),
    )
    .unwrap();

    let list = here.run(&other, &["factories", "--names"]);
    let rows = list["factories"].as_array().unwrap();
    assert!(!rows.iter().any(|row| row["name"] == "relative"));
    assert_eq!(here.records(), 2);

    assert_eq!(here.list().len(), 1);
    assert_eq!(here.list()[0]["name"], "steady");
    assert_eq!(here.records(), 1);
}

#[cfg(unix)]
#[test]
fn ten_factories_without_readable_state_are_listed_without_opening_their_pools() {
    let here = Computer::new();
    let dirs: Vec<_> = (0..10)
        .map(|n| here.factory(&format!("quiet{n}")))
        .collect();
    for dir in &dirs {
        fs::write(dir.join(".spool"), "{").unwrap();
        here.run(dir, &["factories"]);
    }
    for dir in &dirs {
        let pool = dir.join("pool.json");
        fs::remove_file(&pool).unwrap();
        let made = Command::new("mkfifo").arg(&pool).status().unwrap();
        assert!(made.success());
    }

    let rows = here.list();
    assert_eq!(rows.len(), 10);
    assert!(rows.iter().all(|row| row["state"] == "unreadable"));
}

#[test]
fn a_factory_record_with_the_wrong_pool_is_repaired_when_seen_again() {
    let here = Computer::new();
    let dir = here.factory("repair");
    here.run(&dir, &["factories"]);
    let record = fs::read_dir(here.path("config/spool/factories"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::write(
        &record,
        json!({"pool": "pool.json", "name": null}).to_string(),
    )
    .unwrap();

    here.run(&dir, &["factories"]);
    let [row] = here.list().try_into().unwrap();
    assert_eq!(row["name"], "repair");
    assert_eq!(row["pool"], json!(dir.join("pool.json")));
}

/// The computers of a pool have a list each, and `ssh` here is a script that goes to the
/// home folder of the other one.
#[cfg(unix)]
#[test]
fn the_factories_of_other_computers_are_in_the_list_when_somebody_asks_for_them() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let (here, mini) = (Computer::new(), Computer::new());
    let factory = |computer: &Computer, name: &str| {
        let dir = computer.factory(name);
        computer.run(&dir, &["queue", "add", "job.json", "--id", "one"]);
        computer.run(&dir, &["queue", "work"]);
        dir
    };
    let (ours, theirs) = (factory(&here, "ours"), factory(&mini, "theirs"));
    // Without a name of its own it is called by its folder.
    let folder = "a-client-and-its-project-".repeat(4);
    mini.run(&mini.factory(&folder), &["factories"]);
    // There it is where the installer puts it, which `ssh` alone does not look into.
    fs::create_dir_all(mini.path(".local/bin")).unwrap();
    symlink(env!("CARGO_BIN_EXE_spool"), mini.path(".local/bin/spool")).unwrap();
    let bin = here.path("bin");
    fs::create_dir(&bin).unwrap();
    let ssh = format!(
        "#!/bin/sh\nwhile [ \"$1\" != -- ]; do shift; done\ncase $2 in\n\
         mini) echo 'Welcome to mini'; HOME='{0}' XDG_CONFIG_HOME='{0}/config' exec sh -c \"$3\";;\n\
         new) echo '{{\"version\":1,\"factories\":[]}}';;\n\
         odd) echo '{{\"factories\":[{{\"name\":\"a\\u001b[2J\",\"state\":\"working\"}},{{\"name\":\"x\",\"state\":\"on fire\"}}]}}';;\n\
         *) exit 255;;\nesac\n",
        mini.path("").display()
    );
    fs::write(bin.join("ssh"), ssh).unwrap();
    fs::set_permissions(bin.join("ssh"), fs::Permissions::from_mode(0o700)).unwrap();
    let pool = ours.join("pool.json");
    let mut there: Value = serde_json::from_slice(&fs::read(&pool).unwrap()).unwrap();
    for host in ["mini", "new", "odd", "away"] {
        let worker =
            json!({"group":"here","units":1,"context_bytes":32768,"command":["true"],"host":host});
        there["resources"][host] = worker;
    }
    fs::write(&pool, there.to_string()).unwrap();

    let path = format!("{}:/usr/bin:/bin", bin.display());
    let ask = |args: &[&str]| {
        let mut run = here.spool(&ours, args);
        answer(run.env("PATH", &path).output().unwrap())["factories"].clone()
    };
    let all = ask(&["factories", "--everywhere"]);
    let rows = all.as_array().unwrap();
    let of = |host: &str| {
        rows.iter()
            .filter(|row| row["host"] == host)
            .collect::<Vec<_>>()
    };
    let [local] = of("local")[..] else {
        panic!("{all}")
    };
    assert_eq!(
        (&local["name"], &local["pool"]),
        (&json!("ours"), &json!(pool))
    );
    let [other, cut] = of("mini")[..] else {
        panic!("{all}")
    };
    assert_eq!(
        (&cut["name"], &cut["pool"]),
        (
            &json!(folder[..60]),
            &json!(mini.path(&folder).join("pool.json"))
        )
    );
    assert_eq!(
        *other,
        json!({"host":"mini","name":"theirs","pool":theirs.join("pool.json"),"state":"resting",
            "running":0,"waiting":0,"finished_at":other["finished_at"]})
    );
    assert!(other["finished_at"].is_u64());
    // Nobody takes a computer without a factory for one that does not answer, and what another
    // version says in another way is not passed on.
    assert_eq!(of("new")[0]["state"], "none");
    let [odd] = of("odd")[..] else {
        panic!("{all}")
    };
    assert_eq!(
        (&odd["state"], &odd["name"]),
        (&json!("unknown"), &json!(null))
    );
    assert!(
        odd["why"].as_str().unwrap().contains("cannot read"),
        "{odd}"
    );
    let away = of("away")[0];
    assert_eq!(away["state"], "unknown");
    assert!(away["why"].as_str().unwrap().contains("no answer over SSH"));
    assert_eq!(rows.len(), 6);
    // Without that word nobody else is asked, and the rows are what they were.
    fs::remove_file(bin.join("ssh")).unwrap();
    let plain = ask(&["factories"]);
    assert_eq!(plain.as_array().unwrap().len(), 1);
    assert_eq!(plain[0].get("host"), None);
}
