use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    time::{Duration, SystemTime},
};

const WORKER: &str = r#"
import json, os, sys, time
from pathlib import Path

if "--probe" in sys.argv:
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
else:
    request = json.load(sys.stdin)
    assert request["files"]["code"] == "unfinished\n"
    root = Path(__file__).parent
    if (root / "capture-goal").is_file():
        (root / "goal").write_text(request["goal"])
    if (root / "together").is_file():
        (root / ("arrived-" + str(os.getpid()))).touch()
        deadline = time.monotonic() + 10
        while len(list(root.glob("arrived-*"))) < 2:
            assert time.monotonic() < deadline
            time.sleep(0.01)
    print(json.dumps(dict(brief="done", edits={"code":"finished\n"})))
"#;

struct Factory(tempfile::TempDir);

impl Factory {
    fn new() -> Self {
        let factory = Self(tempfile::tempdir().unwrap());
        let worker = factory.root().join("worker.py");
        fs::write(&worker, WORKER).unwrap();
        let pool = json!({"version":1,"default":"a",
            "resources":{"a":{"group":"local","units":1,"probe":true,
                "context_bytes":8192,"command":["python3","-I","-S",worker]}},
            "groups":{"local":{"billing":"local","slots":2,"limit":100}},
            "actions":{"a":{"writer":"a"}}});
        fs::write(factory.root().join("fleet.json"), pool.to_string()).unwrap();
        fs::write(factory.root().join("code"), "unfinished\n").unwrap();
        let mission = json!({"version":1,"family":"repair","goal":"Finish the job.",
            "root":".","files":["code"],"writable":["code"],"allow_resources":["a"],
            "budget":1,"timeout_ms":20000,
            "verify":["sh","-c","test \"$(< code)\" = finished || grep -qx finished code"]});
        fs::write(factory.root().join("mission.json"), mission.to_string()).unwrap();
        factory
    }

    fn root(&self) -> &Path {
        self.0.path()
    }

    fn queue(&self) -> PathBuf {
        self.root().join(".spool/queue")
    }

    fn runs(&self) -> PathBuf {
        self.root().join(".spool/runs")
    }

    fn last_time_index(&self) -> PathBuf {
        self.root().join(".spool/recent-runs.json")
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_spool"));
        cmd.current_dir(self.root())
            .env("TMPDIR", self.root())
            .env_remove("SPOOL_IO_COUNTS_FILE")
            .args(["--pool", "fleet.json", "queue"])
            .args(args);
        cmd
    }

    fn run(&self, args: &[&str]) -> Value {
        Self::report(self.command(args).output().unwrap())
    }

    fn report(out: Output) -> Value {
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn add(&self, id: &str) {
        self.run(&["add", "mission.json", "--id", id]);
    }

    fn receipt(&self, id: &str) -> PathBuf {
        self.queue().join("jobs").join(id).join("receipt.json")
    }

    fn marker(&self, id: &str) -> PathBuf {
        self.queue().join("active").join(id)
    }

    fn counts(&self) -> PathBuf {
        self.queue().join("counts.json")
    }

    fn seed(&self, total: usize) {
        self.add("past-0000");
        self.run(&["cancel", "past-0000"]);
        let mut receipt: Value =
            serde_json::from_slice(&fs::read(self.receipt("past-0000")).unwrap()).unwrap();
        for n in 1..total {
            let id = format!("past-{n:04}");
            receipt["id"] = json!(id);
            receipt["run"] = json!(format!("q-{id}"));
            let path = self.receipt(&id);
            fs::create_dir(path.parent().unwrap()).unwrap();
            fs::write(path, receipt.to_string()).unwrap();
        }
        self.run(&["work", "--jobs", "1"]);
    }

    fn measured_work(&self) -> (Value, Value) {
        self.measured(&["work", "--live", "--jobs", "1"])
    }

    fn measured(&self, args: &[&str]) -> (Value, Value) {
        let file = self.root().join("io.json");
        let report = Self::report(
            self.command(args)
                .env("SPOOL_IO_COUNTS_FILE", &file)
                .output()
                .unwrap(),
        );
        let counts = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
        (report, counts)
    }
}

#[test]
fn dispatch_with_finished_history() {
    let mut previous = None;
    let mut full_preview = None;
    for total in [10, 100, 1_000] {
        let factory = Factory::new();
        factory.seed(total);
        factory.add("fresh-a");
        factory.add("fresh-b");
        let (status, status_counts) = factory.measured(&["status"]);
        assert_eq!(status["counts"]["cancelled"], total);
        assert_eq!(status["counts"]["queued"], 2);
        if total > 20 {
            assert_eq!(status["older"], total - 20);
        }
        println!("{total} historical jobs (status): {status_counts}");
        let (report, counts) = factory.measured_work();
        assert_eq!(report["finished"], 2);
        assert_eq!(report["counts"]["verified"], 2, "{report}");
        assert_eq!(report["counts"]["cancelled"], total);
        println!("{total} historical jobs: {counts}");
        let visited = counts["queue_dir_entries_read"].as_u64().unwrap();
        assert!(visited > 0);
        assert_eq!(*previous.get_or_insert(visited), visited, "{counts}");
        assert_eq!(status_counts["dir_entries_read"], 2);
        assert!(
            counts["dir_entries_read"].as_u64().unwrap() < 20,
            "{counts}"
        );
        assert!(
            status_counts["files_read"].as_u64().unwrap() < 30,
            "{status_counts}"
        );
        assert!(counts["files_read"].as_u64().unwrap() < 90, "{counts}");
        if total >= 100 {
            let (status_before, work_before) =
                full_preview.get_or_insert_with(|| (status_counts.clone(), counts.clone()));
            for (before, after) in [(status_before, &status_counts), (work_before, &counts)] {
                for key in ["dir_entries_read", "files_read"] {
                    assert_eq!(before[key], after[key], "{after}");
                }
                let bytes = |counts: &Value| counts["bytes_read"].as_u64().unwrap();
                assert!(bytes(before).abs_diff(bytes(after)) < 256, "{after}");
            }
        }
    }
}

#[test]
fn compact_status_rebuilds_missing_and_damaged_counts() {
    let factory = Factory::new();
    factory.add("first");
    factory.run(&["cancel", "first"]);
    assert!(!factory.counts().exists());

    let (legacy, io) = factory.measured(&["status"]);
    assert_eq!(legacy["counts"], json!({"cancelled": 1}));
    assert!(factory.counts().is_file());
    assert_eq!(io["dir_entries_read"], 1);
    assert_eq!(factory.measured(&["status"]).1["dir_entries_read"], 0);

    fs::write(factory.counts(), "damaged").unwrap();
    assert_eq!(factory.run(&["status"]), legacy);
    assert_eq!(factory.measured(&["status"]).1["dir_entries_read"], 0);
    assert_eq!(
        factory.run(&["status", "--all"])["counts"],
        legacy["counts"]
    );

    factory.run(&["retry", "first"]);
    assert_eq!(factory.run(&["status"])["counts"], json!({"queued": 1}));
    assert_eq!(factory.measured_work().0["counts"], json!({"verified": 1}));
}

#[test]
fn dispatch_with_finished_run_history() {
    let template = Factory::new();
    template.add("template");
    assert_eq!(template.measured_work().0["counts"]["verified"], 1);
    let record: Value =
        serde_json::from_slice(&fs::read(template.runs().join("q-template/record.json")).unwrap())
            .unwrap();

    for total in [10, 100, 1_000] {
        let factory = Factory::new();
        for n in 0..total {
            let id = format!("q-past-{n:04}");
            let dir = factory.runs().join(&id);
            fs::create_dir_all(&dir).unwrap();
            let mut record = record.clone();
            record["id"] = json!(id);
            fs::write(dir.join("record.json"), record.to_string()).unwrap();
        }
        factory.add("warmup");
        assert_eq!(factory.measured_work().0["counts"]["verified"], 1);
        factory.add("measured");
        let (report, counts) = factory.measured_work();
        assert_eq!(report["finished"], 1);
        assert_eq!(report["counts"]["verified"], 2, "{report}");
        println!("{total} historical runs: {counts}");
        assert_eq!(counts["run_dir_entries_read"], 0, "{counts}");
    }
}

#[test]
fn last_time_backfills_from_an_existing_run() {
    let factory = Factory::new();
    factory.add("first");
    assert_eq!(factory.measured_work().0["counts"]["verified"], 1);
    let path = factory.runs().join("q-first/record.json");
    let original = fs::read(&path).unwrap();
    fs::remove_file(factory.last_time_index()).unwrap();
    fs::write(factory.root().join("capture-goal"), "").unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(3600))
        .unwrap();
    let mut unrelated: Value = serde_json::from_slice(&original).unwrap();
    for (prefix, status) in [("q-open", "running"), ("standalone", "verified")] {
        for n in 0..100 {
            let id = format!("{prefix}-{n}");
            let dir = factory.runs().join(&id);
            fs::create_dir(&dir).unwrap();
            unrelated["id"] = json!(id);
            unrelated["status"] = json!(status);
            fs::write(dir.join("record.json"), unrelated.to_string()).unwrap();
        }
    }

    factory.add("second");
    let (report, counts) = factory.measured_work();
    assert_eq!(report["counts"]["verified"], 2);
    assert!(counts["run_dir_entries_read"].as_u64().unwrap() > 0);
    assert_eq!(fs::read(path).unwrap(), original);
    let goal = fs::read_to_string(factory.root().join("goal")).unwrap();
    assert!(goal.contains("The job ended as verified."), "{goal}");
    assert!(factory.last_time_index().is_file());

    factory.add("third");
    let (report, counts) = factory.measured_work();
    assert_eq!(report["counts"]["verified"], 3);
    assert_eq!(counts["run_dir_entries_read"], 0);
    let goal = fs::read_to_string(factory.root().join("goal")).unwrap();
    assert!(goal.contains("The job ended as verified."), "{goal}");
}

#[test]
fn last_time_index_does_not_count_as_unreadable_run_history() {
    let factory = Factory::new();
    factory.add("first");
    assert_eq!(factory.measured_work().0["counts"]["verified"], 1);
    assert!(factory.last_time_index().is_file());
    let analytics = Factory::report(
        Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(factory.root())
            .args(["--pool", "fleet.json", "analytics"])
            .output()
            .unwrap(),
    );
    assert_eq!(analytics["coverage"]["unreadable"], 0, "{analytics}");
    assert_eq!(analytics["workload"]["calls"], 1, "{analytics}");
}

#[test]
fn last_time_recovers_a_damaged_index() {
    let factory = Factory::new();
    factory.add("first");
    assert_eq!(factory.measured_work().0["counts"]["verified"], 1);
    fs::write(factory.last_time_index(), "not JSON").unwrap();
    fs::write(factory.root().join("capture-goal"), "").unwrap();

    factory.add("second");
    let (report, counts) = factory.measured_work();
    assert_eq!(report["counts"]["verified"], 2);
    assert!(counts["run_dir_entries_read"].as_u64().unwrap() > 0);
    let goal = fs::read_to_string(factory.root().join("goal")).unwrap();
    assert!(goal.contains("The job ended as verified."), "{goal}");
    let rows: Value =
        serde_json::from_slice(&fs::read(factory.last_time_index()).unwrap()).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 2);
}

#[test]
fn a_factory_without_an_index_keeps_its_existing_jobs() {
    let factory = Factory::new();
    factory.add("old-finished");
    factory.run(&["cancel", "old-finished"]);
    factory.add("old-queued");
    assert!(!factory.queue().join("active").exists());

    factory.run(&["pause"]);
    let paused = factory.run(&["work", "--jobs", "1"]);
    assert_eq!(paused["counts"]["queued"], 1);
    assert_eq!(paused["counts"]["cancelled"], 1);
    assert!(factory.marker("old-queued").is_file());
    assert!(!factory.marker("old-finished").exists());

    factory.run(&["resume"]);
    let work = factory.run(&["work", "--live", "--jobs", "1"]);
    assert_eq!(work["counts"]["verified"], 1);
    assert_eq!(
        factory.run(&["status", "old-finished"])["status"],
        "cancelled"
    );
    assert_eq!(factory.run(&["status", "old-queued"])["status"], "verified");
}

#[test]
fn stale_terminal_and_unpublished_markers_are_pruned() {
    let factory = Factory::new();
    factory.run(&["work"]);
    factory.add("cancelled");
    assert!(factory.marker("cancelled").is_file());
    factory.run(&["cancel", "cancelled"]);
    assert!(!factory.marker("cancelled").exists());

    fs::write(factory.marker("cancelled"), "").unwrap();
    fs::write(factory.marker("unpublished"), "").unwrap();
    let work = factory.run(&["work", "--live"]);
    assert_eq!(work["finished"], 0);
    assert_eq!(work["counts"]["cancelled"], 1);
    assert!(!factory.marker("cancelled").exists());
    assert!(!factory.marker("unpublished").exists());
}

#[test]
fn two_workers_can_complete_together() {
    let factory = Factory::new();
    factory.run(&["work"]);
    fs::write(factory.root().join("together"), "").unwrap();
    for id in ["first", "second"] {
        factory.add(id);
        assert!(factory.marker(id).is_file());
    }

    let work = factory.run(&["work", "--live", "--jobs", "2"]);
    assert_eq!(work["finished"], 2);
    assert_eq!(work["counts"]["verified"], 2, "{work}");
    for id in ["first", "second"] {
        assert_eq!(factory.run(&["status", id])["status"], "verified");
        assert!(!factory.marker(id).exists());
    }
    let rows: Value =
        serde_json::from_slice(&fs::read(factory.last_time_index()).unwrap()).unwrap();
    let mut ids: Vec<_> = rows.as_array().unwrap().iter().map(|r| &r["id"]).collect();
    ids.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
    assert_eq!(ids, [&json!("q-first"), &json!("q-second")]);
}

#[test]
fn a_non_directory_index_is_rejected_without_losing_jobs() {
    let factory = Factory::new();
    factory.add("queued");
    fs::write(factory.queue().join("active"), "not an index").unwrap();

    let out = factory.command(&["work"]).output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("invalid active queue directory"));
    assert_eq!(factory.run(&["status", "queued"])["status"], "queued");
}
