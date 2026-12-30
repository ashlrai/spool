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

const REPORTS: [&str; 7] = [
    "status",
    "queue status --all",
    "activity",
    "analytics",
    "trace --summary",
    "lead --history",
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

    // Who has seen the jobs before asks only for those that changed since.
    let jobs = |command: &str| report(&factory, command)["queue"]["jobs"].take();
    let every = jobs("status --jobs");
    let every = every.as_array().unwrap();
    let at = |job: &Value| job["updated_at"].as_u64().unwrap();
    let since = every.iter().map(at).max().unwrap() - 7 * DAY.as_secs();
    let last: Vec<_> = every.iter().filter(|job| at(job) >= since).collect();
    assert!(!last.is_empty() && last.len() < 40);
    assert_eq!(jobs(&format!("status --jobs --since {since}")), json!(last));
    let counts = |command: &str| report(&factory, command)["queue"]["all_counts"].take();
    let later = format!("status --jobs --since {}", u64::MAX);
    assert_eq!(
        (jobs(&later), counts(&later)),
        (json!([]), counts("status"))
    );

    // With so few jobs it is as quick to open each receipt.
    assert!(!factory.join(".spool/queue/receipts.copy").exists());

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

/// To start one takes longer than most reports.
#[test]
#[cfg(unix)]
fn no_report_starts_another_program() {
    let dir = tempfile::tempdir().unwrap();
    let factory = factory(dir.path(), "6");
    let (bin, started) = (dir.path().join("bin"), dir.path().join("started"));
    fs::create_dir(&bin).unwrap();
    // The last one keeps a computer awake.
    for name in ["git", "ssh", "systemd-inhibit"] {
        let text = format!("#!/bin/sh\necho {name} >> '{}'\n", started.display());
        fs::write(bin.join(name), text).unwrap();
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o700);
        fs::set_permissions(bin.join(name), mode).unwrap();
    }
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    for command in REPORTS {
        let out = run(&factory, command).env("PATH", &path).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        assert_eq!(fs::read_to_string(&started).ok(), None, "{command}");
    }
}

fn large_pool(dir: &Path) -> (PathBuf, PathBuf) {
    let factory = factory(dir, "300");
    let copies = factory.join(".spool/queue/receipts.copy");
    // A receipt saved in the last two seconds is left out of the copies. The six
    // jobs this factory ran itself are that new, and filling it may already have
    // written copies without them. Age those receipts and drop the copies so the
    // first list stores every job.
    let old = SystemTime::now() - Duration::from_secs(3);
    for job in fs::read_dir(factory.join(".spool/queue/jobs")).unwrap() {
        let receipt = job.unwrap().path().join("receipt.json");
        let saved = receipt.metadata().unwrap().modified().unwrap();
        if !saved
            .elapsed()
            .is_ok_and(|age| age > Duration::from_secs(2))
        {
            File::options()
                .write(true)
                .open(&receipt)
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
    }
    let _ = fs::remove_file(&copies);
    (factory, copies)
}

#[cfg(unix)]
fn assert_private(copies: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let mode = copies.metadata().unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600, "receipts are private");
}

#[test]
fn large_queue_caches_a_single_newly_finished_receipt() {
    fn rows(text: &str) -> Vec<&str> {
        let mut rows: Vec<_> = text.lines().filter(|line| !line.is_empty()).collect();
        rows.sort_unstable();
        rows
    }

    let dir = tempfile::tempdir().unwrap();
    let (factory, copies) = large_pool(dir.path());
    let list = || report(&factory, "queue status --all")["jobs"].take();
    let first = list();
    assert_eq!(first.as_array().unwrap().len(), 300);
    let good = fs::read_to_string(&copies).unwrap();
    let all = rows(&good);
    assert_eq!(all.len(), 300);
    let missing = all[0];
    let rest = good.replacen(&format!("{missing}\n"), "", 1);
    fs::write(&copies, &rest).unwrap();
    assert!(list() == first);
    let after = fs::read_to_string(&copies).unwrap();
    let added = after.strip_prefix(&rest).expect("keep the existing copies");
    assert!(added.trim() == missing, "append the one missing receipt");

    // Only a reader that reopens this receipt will see nine units.
    swap(
        &factory.join(".spool/queue/jobs/job-00042/receipt.json"),
        |text| text.replace("\"units\": 1,", "\"units\": 9,"),
    );
    // Compact with one new receipt and again with none.
    let obsolete = "gone 0-0 {}\n".repeat(601);
    for current in [&rest, &good] {
        fs::write(&copies, format!("{obsolete}{current}")).unwrap();
        assert!(list() == first);
        let compacted = fs::read_to_string(&copies).unwrap();
        assert!(rows(&compacted) == all, "keep one copy of each receipt");
        #[cfg(unix)]
        assert_private(&copies);
    }

    assert!(list() == first, "use the compacted copies");
    fs::write(&copies, b"\xff{").unwrap();
    let now = list();
    let jobs = now.as_array().unwrap();
    assert_eq!(jobs.len(), 300);
    let job = jobs.iter().find(|job| job["id"] == "job-00042").unwrap();
    assert_eq!(job["units"], 9, "fall back to the original receipts");
}

/// In a large pool, receipts of finished jobs are opened once. After that one
/// file has them all, and it can be lost or damaged without anyone noticing.
#[test]
fn a_large_pool_opens_the_receipt_of_a_finished_job_only_once() {
    let dir = tempfile::tempdir().unwrap();
    let (factory, copies) = large_pool(dir.path());
    let receipt = |n: usize| factory.join(format!(".spool/queue/jobs/job-{n:05}/receipt.json"));
    let list = || report(&factory, "queue status --all")["jobs"].take();
    let first = list();
    // How many jobs look different from the first time.
    let changed = || {
        let (first, now) = (first.as_array().unwrap(), list());
        let now = now.as_array().unwrap();
        assert_eq!(now.len(), 300);
        first.iter().zip(now).filter(|(a, b)| a != b).count()
    };
    let saved = |n: usize, at: SystemTime| {
        let file = File::options().write(true).open(receipt(n)).unwrap();
        file.set_modified(at).unwrap();
    };
    let good = fs::read(&copies).unwrap();
    #[cfg(unix)]
    assert_private(&copies);

    // Whatever became of the copies, the answer is the same.
    let strange = [b"\xff\0{ no copy".as_slice(), &good[good.len() / 3..]].concat();
    for damaged in [&good[..good.len() / 2], &strange, b"{", b""] {
        fs::write(&copies, damaged).unwrap();
        assert_eq!(changed(), 0);
        assert_eq!(changed(), 0);
    }
    // Copies that are of no use any more do not pile up.
    fs::write(&copies, good.repeat(3)).unwrap();
    for n in 1..=40 {
        saved(n, SystemTime::now() - 90 * DAY);
    }
    assert_eq!(changed(), 0);
    assert!(copies.metadata().unwrap().len() <= good.len() as u64);
    assert_eq!(changed(), 0);

    // Only whoever opens one of these finds nine units in it.
    for n in 1..=294 {
        swap(&receipt(n), |text| {
            text.replace("\"units\": 1,", "\"units\": 9,")
        });
    }
    assert_eq!(changed(), 0, "receipts were opened again");
    for n in [7, 70] {
        saved(n, SystemTime::now() - DAY);
    }
    assert_eq!(changed(), 2, "receipts that were saved again count");
    // Two saves in one moment look the same, so nobody relies on the first. With
    // a clock that was set back, that moment lasts.
    let soon = SystemTime::now() + DAY;
    for (old, new) in [(9, 2), (2, 3)] {
        for n in 101..=140 {
            let text = fs::read_to_string(receipt(n)).unwrap();
            let units = |n| format!("\"units\": {n},");
            fs::write(receipt(n), text.replace(&units(old), &units(new))).unwrap();
            saved(n, soon);
        }
        let now = list();
        let now = now.as_array().unwrap().iter();
        assert_eq!(now.filter(|job| job["units"] == new).count(), 40);
    }
    let size = copies.metadata().unwrap().len();
    list();
    assert_eq!(copies.metadata().unwrap().len(), size);
    fs::remove_file(&copies).unwrap();
    assert_eq!(changed(), 294, "without copies, receipts are opened");
}
