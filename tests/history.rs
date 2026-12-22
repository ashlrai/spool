//! A factory that runs day and night has a long memory. A report reads what it
//! is asked about, however much came before.
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    path::Path,
    process::Command,
    time::{Duration, SystemTime},
};

const PYTHON: &str = if cfg!(windows) { "python" } else { "python3" };
const SPOOL: &str = env!("CARGO_BIN_EXE_spool");
const DAY: Duration = Duration::from_secs(86_400);

fn report(factory: &Path, command: &str) -> Value {
    let args = command.split(' ');
    let out = Command::new(SPOOL)
        .args(args)
        .current_dir(factory)
        .env("XDG_CONFIG_HOME", factory.join("config"))
        .output()
        .unwrap();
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
        fs::write(&path, record.to_string()).unwrap();
        let file = File::options().write(true).open(&path).unwrap();
        file.set_modified(saved).unwrap();
        old += 1;
    }
    old
}

#[test]
fn no_report_reads_the_runs_of_jobs_that_ended_long_ago() {
    let dir = tempfile::tempdir().unwrap();
    let factory = dir.path().join("factory");
    let generator = Path::new(env!("CARGO_MANIFEST_DIR")).join("bench/history.py");
    let made = Command::new(PYTHON)
        .args(["-B".as_ref(), generator.as_os_str(), SPOOL.as_ref()])
        .arg(&factory)
        .args(["--jobs", "40", "--days", "80", "--rounds", "0"])
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");

    let all = || {
        [
            "status",
            "queue status --all",
            "activity",
            "analytics",
            "trace --summary",
        ]
        .map(|command| (command, report(&factory, command)))
    };
    let before = all();
    assert_eq!(rewrite_old_runs(&factory), 30);
    for ((command, before), (_, after)) in before.iter().zip(all()) {
        assert!(*before == after, "{command} read an old run");
    }
    // Totals still cover every job.
    assert_eq!(before[0].1["queue"]["units"], 40);
    assert_eq!(before[1].1["jobs"].as_array().unwrap().len(), 40);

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
