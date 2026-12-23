//! A factory that runs day and night has a long memory. A report reads what it
//! is asked about, however much came before.
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime},
};

const PYTHON: &str = if cfg!(windows) { "python" } else { "python3" };
const SPOOL: &str = env!("CARGO_BIN_EXE_spool");
const DAY: Duration = Duration::from_secs(86_400);

const REPORTS: [&str; 6] = [
    "status",
    "queue status --all",
    "activity",
    "analytics",
    "trace --summary",
    "usage",
];

fn run(factory: &Path, command: &str) -> Command {
    let mut spool = Command::new(SPOOL);
    spool.args(command.split(' ')).current_dir(factory);
    spool.env("XDG_CONFIG_HOME", factory.join("config"));
    spool
}

fn report(factory: &Path, command: &str) -> Value {
    let out = run(factory, command).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let mut report: Value = serde_json::from_slice(&out.stdout).unwrap();
    for now in ["as_of", "since"] {
        report.as_object_mut().unwrap().remove(now);
    }
    report
}

/// Every run from before last week turns into one without events that cost seven
/// units. It still belongs to its job, so a report that reads it changes.
fn rewrite_old_runs(factory: &Path) -> usize {
    let mut old = 0;
    for run in fs::read_dir(factory.join(".spool/runs")).unwrap() {
        let path = run.unwrap().path().join("record.json");
        let saved = path.metadata().unwrap().modified().unwrap();
        if saved + 9 * DAY > SystemTime::now() {
            continue;
        }
        let mut record: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        record["units"] = json!(7);
        record["events"] = json!([]);
        fs::write(&path, serde_json::to_vec_pretty(&record).unwrap()).unwrap();
        let file = File::options().write(true).open(&path).unwrap();
        file.set_modified(saved).unwrap();
        old += 1;
    }
    old
}

/// A factory with that many finished jobs from the last eighty days.
fn factory(dir: &Path, jobs: &str) -> PathBuf {
    let factory = dir.join("factory");
    let generator = Path::new(env!("CARGO_MANIFEST_DIR")).join("bench/history.py");
    let made = Command::new(PYTHON)
        .args(["-B".as_ref(), generator.as_os_str(), SPOOL.as_ref()])
        .arg(&factory)
        .args(["--jobs", jobs, "--days", "80", "--rounds", "0"])
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
    factory
}

/// Puts something else into a file that looks the same from outside, so only
/// whoever opens it can tell.
fn swap(path: &Path, change: impl Fn(&str) -> String) {
    let saved = path.metadata().unwrap().modified().unwrap();
    let text = fs::read_to_string(path).unwrap();
    let new = change(&text);
    assert!(new != text && new.len() == text.len(), "{new}");
    fs::write(path, new).unwrap();
    let file = File::options().write(true).open(path).unwrap();
    file.set_modified(saved).unwrap();
}

#[test]
fn no_report_reads_the_runs_of_jobs_that_ended_long_ago() {
    let dir = tempfile::tempdir().unwrap();
    let factory = factory(dir.path(), "40");

    let all = || REPORTS.map(|command| (command, report(&factory, command)));
    let before = all();
    assert_eq!(rewrite_old_runs(&factory), 30);
    for ((command, before), (_, after)) in before.iter().zip(all()) {
        assert!(*before == after, "{command} read an old run");
    }
    // Totals still cover every job.
    assert_eq!(before[0].1["queue"]["units"], 40);
    assert_eq!(before[1].1["jobs"].as_array().unwrap().len(), 40);

    // What the agents answered is most of a record, and no report needs it.
    let before = all();
    for run in fs::read_dir(factory.join(".spool/runs")).unwrap() {
        swap(&run.unwrap().path().join("record.json"), |text| {
            let (head, answers) = text.split_once("\n  \"replies\": ").unwrap();
            format!("{head}\n  \"replies\": {}", "?".repeat(answers.len()))
        });
    }
    for ((command, before), (_, after)) in before.iter().zip(all()) {
        assert!(*before == after, "{command} read what the agents answered");
    }

    // Only a list of jobs says how many notes each has. A pipe holds up whoever
    // reads it, so without the list `status` would never end.
    #[cfg(unix)]
    {
        let notes = factory.join(".spool/queue/jobs/job-00030/notes.json");
        assert!(
            Command::new("mkfifo")
                .arg(notes)
                .status()
                .unwrap()
                .success()
        );
        let mut status = Command::new(SPOOL)
            .arg("status")
            .current_dir(&factory)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let ended = (0..3000).find_map(|_| {
            std::thread::sleep(Duration::from_millis(10));
            status.try_wait().unwrap()
        });
        let _ = status.kill();
        status.wait().unwrap();
        assert!(
            ended.is_some_and(|code| code.success()),
            "it read the notes"
        );
    }
}
