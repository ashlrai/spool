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
/// units, and into a turn of the leader that nobody can read. It still belongs to
/// its job, so a report that looks at it changes.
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
        fs::write(path.with_file_name("lead.json"), "{}").unwrap();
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

    let all = || {
        [
            "status",
            "queue status --all",
            "activity",
            "analytics",
            "trace --summary",
            "lead --history",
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

    // With so few jobs it is as quick to open each receipt.
    assert!(!factory.join(".spool/queue/receipts.copy").exists());

    // Only a list of jobs says how many notes each has, and `queue status` lists
    // the latest. A pipe holds up whoever reads it, so with the notes of an old
    // job neither would ever end.
    #[cfg(unix)]
    for command in ["status", "queue status"] {
        let notes = factory.join(".spool/queue/jobs/job-00030/notes.json");
        let _ = fs::remove_file(&notes);
        assert!(
            Command::new("mkfifo")
                .arg(notes)
                .status()
                .unwrap()
                .success()
        );
        let mut status = Command::new(SPOOL)
            .args(command.split(' '))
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
            "`{command}` read the notes"
        );
    }
}

/// In a large pool, receipts of finished jobs are opened once. After that one
/// file has them all, and it can be lost or damaged without anyone noticing.
#[test]
fn a_large_pool_opens_the_receipt_of_a_finished_job_only_once() {
    let dir = tempfile::tempdir().unwrap();
    let factory = factory(dir.path(), "300");
    let jobs = factory.join(".spool/queue/jobs");
    let copies = factory.join(".spool/queue/receipts.copy");
    let list = || report(&factory, "queue status --all");
    // How many receipts say something else than they did at first. Those of the
    // six original jobs were saved just now, so they are left out.
    let first = list();
    let opened = || {
        let (first, now) = (first["jobs"].as_array().unwrap(), list());
        let now = now["jobs"].as_array().unwrap();
        assert_eq!(now.len(), 300);
        first.iter().zip(now).filter(|(a, b)| a != b).count()
    };
    #[cfg(unix)]
    {
        let mode =
            std::os::unix::fs::PermissionsExt::mode(&copies.metadata().unwrap().permissions());
        assert_eq!(mode & 0o777, 0o600, "receipts are private");
    }

    // Whatever became of the copies, the answer is the same, and new ones come.
    let good = fs::read(&copies).unwrap();
    let torn = &good[..good.len() - 100];
    let half = &good[..good.len() / 2];
    let strange = [b"\xff\0{ not a copy".as_slice(), &good[good.len() / 3..]].concat();
    for damaged in [torn, half, &strange, b"", b"{"] {
        fs::write(&copies, damaged).unwrap();
        assert_eq!(opened(), 0);
        assert_eq!(opened(), 0);
    }
    // Many times the same makes it no longer than it has to be.
    fs::write(&copies, good.repeat(3)).unwrap();
    let old = |path: &Path| {
        let file = File::options().write(true).open(path).unwrap();
        file.set_modified(SystemTime::now() - 90 * DAY).unwrap();
    };
    let receipt = |n: usize| jobs.join(format!("job-{n:05}/receipt.json"));
    for n in 1..=40 {
        old(&receipt(n));
    }
    assert_eq!(opened(), 0);
    assert!(fs::metadata(&copies).unwrap().len() < good.len() as u64);
    assert_eq!(opened(), 0);

    let more = |text: &str| text.replace("\"units\": 1,", "\"units\": 9,");
    for n in 1..=294 {
        swap(&receipt(n), more);
    }
    assert_eq!(opened(), 0, "receipts were opened again");
    // One that looks different was saved since.
    old(&receipt(7));
    old(&receipt(70));
    assert_eq!(opened(), 2);
    // Two saves in one moment look the same, so nobody relies on the first. A
    // clock that was set back makes that moment last.
    let soon = SystemTime::now() + DAY;
    for units in [2, 3] {
        for n in 101..=140 {
            fs::write(
                receipt(n),
                fs::read_to_string(receipt(n)).unwrap().replace(
                    &format!("\"units\": {},", if units == 2 { 9 } else { 2 }),
                    &format!("\"units\": {units},"),
                ),
            )
            .unwrap();
            let file = File::options().write(true).open(receipt(n)).unwrap();
            file.set_modified(soon).unwrap();
        }
        let now = list();
        let now = now["jobs"].as_array().unwrap().iter();
        assert_eq!(now.filter(|job| job["units"] == units).count(), 40);
    }
    // Without the copies, every receipt counts as it is.
    fs::remove_file(&copies).unwrap();
    assert_eq!(opened(), 294);
}
