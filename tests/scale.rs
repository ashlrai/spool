use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{Duration, SystemTime},
};

const WORKER: &str = r#"
import json, os, sys, time
from pathlib import Path

if "--probe" in sys.argv:
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
else:
    request = json.load(sys.stdin)
    if "answer.json" in request["files"]:
        heard = json.dumps(dict(answer="Heard.", action="none"))
        print(json.dumps(dict(brief="Heard.", edits={"answer.json":heard})))
        sys.exit()
    assert request["files"]["code"] == "unfinished\n"
    root = Path(__file__).parent
    if (root / "capture-goal").is_file():
        (root / "goal").write_text(request["goal"])
    if (root / "change-pool").is_file():
        pool = root / "fleet.json"
        replacement = root / "replacement.json"
        replacement.write_text(pool.read_text().replace('"limit":100', '"limit":101'))
        replacement.replace(pool)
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
            .args(["--pool", "fleet.json"]);
        // The app asks for this one every few seconds.
        match args[0] {
            "snapshot" => cmd.arg("status").args(&args[1..]),
            "inbox" | "usage" | "remote" | "lead" => cmd.args(args),
            _ => cmd.arg("queue").args(args),
        };
        cmd
    }

    /// `spool status` as it stands, and again after a look at every job.
    fn both(&self, args: &[&str]) -> (Value, Value) {
        let args = [&["snapshot"], args].concat();
        // What only says when somebody looked is no part of the answer.
        let ask = || {
            let mut said = self.run(&args)["queue"].take();
            for job in said["jobs"].as_array_mut().into_iter().flatten() {
                job.as_object_mut().unwrap().remove("notes");
            }
            said
        };
        let quick = ask();
        let _ = fs::remove_file(self.counts());
        (quick, ask())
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

    /// One turn of the leader.
    fn ask(&self, id: &str) {
        let said = self.root().join("said");
        fs::write(
            &said,
            r#"{"version":1,"message":"What is new?","history":[]}"#,
        )
        .unwrap();
        let args = ["lead", "--id", id, "--resource", "a", "--all-in", "--live"];
        let mut lead = self.command(&args);
        Self::report(lead.stdin(fs::File::open(said).unwrap()).output().unwrap());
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

    /// So many jobs that wait for an agent whose account is used up.
    fn wait(&self, total: usize) {
        let edit = |name: &str, change: &dyn Fn(&mut Value)| {
            let path = self.root().join(name);
            let mut value: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            change(&mut value);
            fs::write(path, value.to_string()).unwrap();
        };
        edit("fleet.json", &|pool| {
            let mut other = pool["resources"]["a"].clone();
            other["group"] = json!("other");
            pool["resources"]["b"] = other;
            pool["groups"]["other"] = json!({"billing":"local","slots":1,"limit":1});
            pool["actions"]["b"] = json!({"writer":"b"});
        });
        edit("mission.json", &|mission| {
            mission["allow_resources"] = json!(["b"]);
        });
        self.add("last");
        self.run(&["work", "--live", "--jobs", "1"]);
        for n in 0..total {
            self.add(&format!("waits-{n:03}"));
        }
        self.run(&["work", "--live", "--jobs", "1"]);
        edit("mission.json", &|mission| {
            mission["allow_resources"] = json!(["a"]);
        });
        // What was saved just now is read again until it is two seconds old.
        std::thread::sleep(std::time::Duration::from_millis(2100));
    }

    fn seed_results(&self, total: usize) -> usize {
        let at = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let lines: String = (0..total)
            .map(|n| {
                json!({"job":format!("past-{n:04}"),"family":"repair","way":"a",
                "at":at,"ms":900,"passed":true})
                .to_string()
                    + "\n"
            })
            .collect();
        fs::write(self.queue().join("results.jsonl"), &lines).unwrap();
        lines.len()
    }

    fn size_pool(&self, total: usize) -> usize {
        let path = self.root().join("fleet.json");
        let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let mut unused = pool["resources"]["a"].clone();
        unused["disabled"] = json!(true);
        for n in 1..total {
            pool["resources"][format!("unused-{n:04}")] = unused.clone();
        }
        let text = pool.to_string();
        fs::write(path, &text).unwrap();
        text.len()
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

    /// What a phone shows that looks once, and what its server read for that.
    fn phone(&self) -> (Value, Value) {
        let file = self.root().join("io.json");
        let _ = fs::remove_file(&file);
        let mut server = self
            .command(&["remote", "serve", "--port", "0", "--attached"])
            .env("SPOOL_IO_COUNTS_FILE", &file)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        let out = server.stdout.take().unwrap();
        BufReader::new(out).read_line(&mut line).unwrap();
        let hello: Value = serde_json::from_str(&line).unwrap();
        let host = hello["address"].as_str().unwrap();
        let host = host.strip_prefix("http://").unwrap();
        let ask = |head: String, body: &str| -> Value {
            let mut stream = TcpStream::connect(host).unwrap();
            let from = format!("Host: {host}\r\nOrigin: http://{host}\r\n");
            write!(stream, "{head}{from}\r\n{body}").unwrap();
            let mut said = String::new();
            stream.read_to_string(&mut said).unwrap();
            assert!(said.starts_with("HTTP/1.1 200"), "{said}");
            serde_json::from_str(said.split_once("\r\n\r\n").unwrap().1).unwrap()
        };
        let url = "https://phone.example.test";
        let code = self.run(&["remote", "pair", "--url", url])["code"].take();
        let body = json!({"code":code,"name":"Phone"}).to_string();
        let head = format!(
            "POST /api/pair HTTP/1.1\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\n",
            body.len()
        );
        let joined = ask(head, &body);
        let token = joined["token"].as_str().unwrap();
        let head = format!("GET /api/state HTTP/1.1\r\nAuthorization: Bearer {token}\r\n");
        let shown = ask(head, "");
        self.run(&["remote", "revoke", "--all"]);
        // It ends with whoever started it.
        drop(server.stdin.take());
        assert!(server.wait().unwrap().success());
        let counts = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
        (shown, counts)
    }

    /// The jobs that a phone lists of all there are, worked out from their receipts: what
    /// is open first, and of what is over those that ended last, also before an edit of the pool.
    fn listed(&self) -> Vec<Value> {
        let jobs = fs::read_dir(self.queue().join("jobs")).unwrap();
        let read = |path: PathBuf| fs::read(path.join("receipt.json")).unwrap();
        let jobs = jobs.map(|job| read(job.unwrap().path()));
        let jobs = jobs.map(|raw| serde_json::from_slice::<Value>(&raw).unwrap());
        let open = |job: &Value| job["status"] == "queued";
        let mut jobs: Vec<_> = jobs.collect();
        jobs.sort_by_key(|job| {
            let number = |key: &str| job[key].as_u64().unwrap();
            // Those that wait stay in the order in which they begin, whenever they last changed.
            let at = (!open(job)).then(|| number("updated_at"));
            let last = std::cmp::Reverse((at, number("priority")));
            let id = job["id"].as_str().unwrap().to_owned();
            (!open(job), last, number("submitted_ns"), id)
        });
        jobs.truncate(60);
        jobs.iter()
            .map(|job| json!([job["id"], job["status"], job["updated_at"]]))
            .collect()
    }
}

#[test]
fn another_process_keeps_its_slot_only_while_its_run_holds_it() {
    let factory = Factory::new();
    let pool_path = factory.root().join("fleet.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&pool_path).unwrap()).unwrap();
    pool["groups"]["local"]["slots"] = json!(1);
    fs::write(pool_path, pool.to_string()).unwrap();

    factory.add("first");
    assert_eq!(factory.measured_work().0["counts"]["verified"], 1);
    let capacity = factory.root().join(".spool/capacity.json");
    let mut ledger: Value = serde_json::from_slice(&fs::read(&capacity).unwrap()).unwrap();
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    ledger["pending"]["q-first"] = json!({
        "groups":["local"],"step":1,"role":"writer","total_units":1,"until":now + 3600
    });
    fs::write(&capacity, ledger.to_string()).unwrap();
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(factory.runs().join("q-first/lock"))
        .unwrap();
    lock.lock().unwrap();

    factory.add("next");
    assert_eq!(factory.measured_work().0["finished"], 0);
    drop(lock);
    let (work, _) = factory.measured_work();
    assert_eq!(work["counts"]["verified"], 2, "{work}");
    let ledger: Value = serde_json::from_slice(&fs::read(capacity).unwrap()).unwrap();
    assert_eq!(ledger["pending"], json!({}));
    assert_eq!(ledger["spent"]["local"], 2);
}

#[test]
fn dispatch_with_results_and_pool_at_scale() {
    for (source, seed, max_copies) in [
        (
            "historical results",
            Factory::seed_results as fn(&Factory, usize) -> usize,
            2,
        ),
        ("pool agents", Factory::size_pool, 3),
    ] {
        let mut baseline = None;
        for total in [10, 100, 1_000] {
            let factory = Factory::new();
            factory.add("warmup");
            assert_eq!(factory.measured_work().0["counts"]["verified"], 1);
            let size = seed(&factory, total);
            for n in 0..5 {
                factory.add(&format!("fresh-{n}"));
            }
            let (report, counts) = factory.measured_work();
            assert_eq!(report["finished"], 5, "{report}");
            assert_eq!(report["counts"]["verified"], 6, "{report}");
            println!("{total} {source} ({size} bytes): {counts}");
            let bytes = counts["bytes_read"].as_u64().unwrap();
            let files = counts["files_read"].as_u64().unwrap();
            let (small_size, small_bytes, small_files) =
                *baseline.get_or_insert((size, bytes, files));
            // Two jobs that end at once save a round, one that takes long to start gets a few
            // more, and each round reads nine files. Most have less than a kilobyte, but the
            // record of a run has four, and which ones a round reads differs too. So half a
            // copy of what grew is no news, and a whole one is. What grew here is hundreds of
            // entries.
            assert!(files.abs_diff(small_files) <= 90, "{source}: {counts}");
            if size > small_size {
                let added = (size - small_size) as u64;
                let rounds = 1024 * files.saturating_sub(small_files);
                assert!(
                    bytes.saturating_sub(small_bytes) < max_copies * added + added / 2 + rounds,
                    "{source}: {counts}; input grew by {added} bytes"
                );
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn handing_out_a_job_walks_the_pool_no_more_often_with_more_agents() {
    for total in [20, 200] {
        let factory = Factory::new();
        // Each has an account of its own, no plan is there, and any of them may do it.
        let change = |name: &str, edit: &dyn Fn(&mut Value)| {
            let path = factory.root().join(name);
            let mut value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            edit(&mut value);
            fs::write(path, value.to_string()).unwrap();
        };
        change("mission.json", &|mission| {
            mission.as_object_mut().unwrap().remove("allow_resources");
        });
        change("fleet.json", &|pool| {
            for n in 1..total {
                let id = format!("own-{n:03}");
                pool["groups"][&id] = pool["groups"]["local"].clone();
                pool["resources"][&id] = pool["resources"]["a"].clone();
                pool["resources"][&id]["group"] = json!(id);
                pool["actions"][&id] = json!({"writer":id});
            }
        });
        for n in 0..5 {
            factory.add(&format!("fresh-{n}"));
        }
        let (report, counts) = factory.measured_work();
        println!("{total} agents: {counts}");
        assert_eq!(report["counts"]["verified"], 5, "{report}");
        let walked = counts["agents_walked"].as_u64().unwrap();
        assert!(walked <= 5 * 20 * total, "{total}: {counts}");
    }
}

#[test]
fn a_job_that_ends_costs_no_look_at_all_that_wait() {
    let [few, many] = [5, 50].map(|total| {
        let factory = Factory::new();
        factory.wait(total);
        let [short, long] = [2, 6].map(|jobs| {
            for n in 0..jobs {
                factory.add(&format!("runs-{jobs}-{n}"));
            }
            let (report, counts) = factory.measured_work();
            assert_eq!(report["finished"], jobs, "{report}");
            assert_eq!(report["counts"]["blocked"], total, "{report}");
            println!("{jobs} jobs beside {total} that wait: {counts}");
            counts["files_read"].as_u64().unwrap()
        });
        // What four more jobs cost.
        long - short
    });
    // A busy computer makes some rounds more, and each reads nine files. Looks at
    // all that wait, for each of four jobs, made 360.
    assert!(many.abs_diff(few) <= 90, "{few} and {many} files");
}

#[test]
fn replacing_the_pool_between_claims_stops_no_work() {
    let factory = Factory::new();
    for id in ["first", "second"] {
        factory.add(id);
    }
    fs::write(factory.root().join("change-pool"), "").unwrap();
    factory.run(&["work", "--live", "--jobs", "1"]);
    let (first, second) = (
        factory.run(&["status", "first"]),
        factory.run(&["status", "second"]),
    );
    for job in [&first, &second] {
        assert_eq!(job["status"], "verified");
    }
    assert_ne!(first["pool_sha256"], second["pool_sha256"]);
}

#[test]
fn dispatch_with_finished_history() {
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
        // Two jobs in each round, and a busy computer makes some rounds more.
        assert!((1..30).contains(&visited), "{counts}");
        assert_eq!(status_counts["dir_entries_read"], 2);
        assert!(
            counts["dir_entries_read"].as_u64().unwrap() < 20,
            "{counts}"
        );
        assert!(
            status_counts["files_read"].as_u64().unwrap() < 30,
            "{status_counts}"
        );
        assert!(counts["files_read"].as_u64().unwrap() < 120, "{counts}");
        if total >= 100 {
            let before = full_preview.get_or_insert_with(|| status_counts.clone());
            for key in ["dir_entries_read", "files_read"] {
                assert_eq!(before[key], status_counts[key], "{status_counts}");
            }
            let bytes = |counts: &Value| counts["bytes_read"].as_u64().unwrap();
            assert!(
                bytes(before).abs_diff(bytes(&status_counts)) < 256,
                "{status_counts}"
            );
        }
    }
}

#[test]
fn a_look_at_a_factory_does_not_grow_with_its_history() {
    let at = |ago: u64| {
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        (now.unwrap().as_secs() - ago).to_string()
    };
    let mut before = None;
    for total in [100, 1_000] {
        let factory = Factory::new();
        factory.seed(total);
        // One that failed a while ago is still shown for a week, and no other.
        let path = factory.receipt("past-0001");
        let mut old: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        old["status"] = json!("failed");
        old["updated_at"] = json!(at(3600).parse::<u64>().unwrap());
        fs::write(path, old.to_string()).unwrap();
        fs::remove_file(factory.counts()).unwrap();
        factory.add("fresh");
        factory.run(&["snapshot"]);
        let counts = ["snapshot", "inbox"].map(|look| {
            let (said, counts) = factory.measured(&[look]);
            println!("{total} historical jobs ({look}): {counts}");
            assert!(said.to_string().contains("past-0001"), "{said}");
            assert!(counts["files_read"].as_u64().unwrap() < 40, "{counts}");
            assert!(counts["dir_entries_read"].as_u64().unwrap() < 5, "{counts}");
            ["files_read", "dir_entries_read"].map(|key| counts[key].clone())
        });
        assert_eq!(*before.get_or_insert_with(|| counts.clone()), counts);
        // Work goes on, and the index with it.
        assert_eq!(factory.measured_work().0["counts"]["verified"], 1);
        factory.add("next");
        // All of them ended within a second or two.
        let since = (at(0).parse::<u64>().unwrap() + 1).to_string();
        for args in [&[][..], &["--jobs", "--since", &since], &["--jobs"]] {
            let (quick, whole) = factory.both(args);
            assert_eq!(quick["all_counts"]["cancelled"], total - 1);
            assert_eq!(quick, whole, "{args:?}");
        }
        let (_, counts) = factory.measured(&["snapshot", "--jobs", "--since", &since]);
        assert!(counts["dir_entries_read"].as_u64().unwrap() < 5, "{counts}");
    }
}

#[test]
fn a_look_from_a_phone_does_not_grow_with_the_history_of_a_factory() {
    let mut before = None;
    for total in [100, 1_000] {
        let factory = Factory::new();
        factory.seed(total);
        factory.add("fresh");
        let shown = |what: &str, shown: &Value| {
            let jobs = shown["jobs"].as_array().unwrap();
            assert_eq!(jobs.len(), 60, "{what}");
            let row = |job: &Value| json!([job["id"], job["status"], job["updated_at"]]);
            assert_eq!(
                jobs.iter().map(row).collect::<Vec<_>>(),
                factory.listed(),
                "{what}"
            );
            assert_eq!(
                shown["queue"]["counts"],
                json!({"cancelled":total,"queued":1}),
                "{what}"
            );
        };
        // The first look can have to make the index.
        shown("first", &factory.phone().0);
        let (said, counts) = factory.phone();
        println!("{total} historical jobs (phone): {counts}");
        shown("second", &said);
        assert!(counts["files_read"].as_u64().unwrap() < 150, "{counts}");
        assert!(
            counts["dir_entries_read"].as_u64().unwrap() < 10,
            "{counts}"
        );
        let read = ["files_read", "dir_entries_read"].map(|key| counts[key].clone());
        assert_eq!(*before.get_or_insert_with(|| read.clone()), read);
    }
}

#[test]
fn a_phone_lists_from_the_index_what_it_lists_from_every_job() {
    let factory = Factory::new();
    factory.seed(200);
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let now = now.unwrap().as_secs();
    let ended = ["verified", "failed", "cancelled", "abandoned"];
    for n in 0..200_u64 {
        let path = factory.receipt(&format!("past-{n:04}"));
        let mut job: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        job["status"] = json!(ended[n as usize % ended.len()]);
        // Seven end in each second, so the place in line says which are the last. Some
        // were put before others, and some belong to another pool.
        job["updated_at"] = json!(now - 40 - n / 7 * 1000);
        job["priority"] = json!(n % 3);
        job["submitted_ns"] = json!(1000 + n * 37 % 11);
        if n % 5 == 3 {
            job["pool_sha256"] = json!("0".repeat(64));
        }
        fs::write(path, job.to_string()).unwrap();
    }
    let _ = fs::remove_file(factory.counts());
    let index = || -> Value {
        serde_json::from_slice(&fs::read(factory.counts()).expect("an index")).unwrap()
    };
    let same = |what: &str, whole: bool| {
        let (shown, counts) = factory.phone();
        // Whether it had to look at every job.
        let looked = counts["dir_entries_read"].as_u64().unwrap() >= 200;
        assert_eq!(looked, whole, "{what}: {counts}");
        let jobs = shown["jobs"].as_array().unwrap().iter();
        let jobs = jobs.map(|job| json!([job["id"], job["status"], job["updated_at"]]));
        assert_eq!(jobs.collect::<Vec<_>>(), factory.listed(), "{what}");
        // The same as somebody at the computer sees.
        let all = factory.run(&["snapshot", "--jobs"])["queue"].take();
        for key in ["all_counts", "units"] {
            assert_eq!(shown["queue"][key], all[key], "{what}");
        }
        // An older Spool takes no index with more than twenty here.
        let index = index();
        assert_eq!(index["version"], 2, "{what}");
        assert_eq!(index["latest"].as_array().unwrap().len(), 20, "{what}");
    };
    same("no index", true);
    same("the index", false);
    // An older Spool leaves no word of the others, also after a job ended.
    let older = || {
        let mut old = index();
        old.as_object_mut().unwrap().remove("last").unwrap();
        fs::write(factory.counts(), old.to_string()).unwrap();
    };
    older();
    same("the index of an older version", true);
    same("that index once more", false);
    for id in ["one", "two", "three"] {
        factory.add(id);
    }
    same("some that wait", false);
    factory.run(&["cancel", "two"]);
    same("one more over", false);
    // In a later second than the others were added, so it is the one that changed last.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    factory.run(&["retry", "two"]);
    same("one that waits again", true);
    older();
    factory.run(&["cancel", "one"]);
    same("one that ended under an older version", true);
    assert_eq!(factory.measured_work().0["finished"], 2);
    same("after a shift", false);

    // Each edit of the pool file makes another pool. What ended before stays, and what is kept
    // of it is no more than a page.
    let pool = factory.root().join("fleet.json");
    let first = fs::read_to_string(&pool).unwrap();
    for limit in 101..104 {
        let edited = first.replace("\"limit\":100", &format!("\"limit\":{limit}"));
        assert_ne!(edited, first);
        fs::write(&pool, edited).unwrap();
        let id = format!("pool-{limit}");
        factory.add(&id);
        factory.run(&["cancel", &id]);
        same(&id, false);
        assert_eq!(factory.listed().len(), 60);
    }
    assert_eq!(index()["last"].as_array().unwrap().len(), 60);
    fs::write(&pool, &first).unwrap();
    same("back at the first pool", false);
}

#[test]
fn a_look_at_a_factory_hashes_its_pool_no_more_often_with_more_agents() {
    // Each agent has an account of its own, and ten share a computer.
    for total in [20, 200] {
        let factory = Factory::new();
        let path = factory.root().join("fleet.json");
        let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        for n in 1..total {
            let id = format!("own-{n:03}");
            pool["groups"][&id] = pool["groups"]["local"].clone();
            let mut agent = pool["resources"]["a"].clone();
            agent["group"] = json!(id);
            if n >= 10 {
                agent["host"] = json!(format!("box-{}", n / 10));
                agent["command"] = json!(["python3", "worker.py"]);
            }
            pool["resources"][&id] = agent;
        }
        let text = pool.to_string();
        fs::write(path, &text).unwrap();
        factory.add("fresh");
        for look in ["snapshot", "inbox", "usage"] {
            factory.run(&[look]);
            let (_, counts) = factory.measured(&[look]);
            println!("{total} agents ({} bytes, {look}): {counts}", text.len());
            let hashed = counts["bytes_hashed"].as_u64().unwrap();
            // What is left out in the pool file has a place in what is hashed.
            assert!(hashed < 12 * text.len() as u64, "{total} {look}: {counts}");
        }
    }
}

#[test]
fn the_short_look_at_a_factory_says_what_a_look_at_every_job_says() {
    let factory = Factory::new();
    factory.seed(60);
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let now = now.unwrap().as_secs();
    let ended = [
        "verified",
        "failed",
        "cancelled",
        "already_passing",
        "unanswered",
        "abandoned",
    ];
    for n in 0..60 {
        let path = factory.receipt(&format!("past-{n:04}"));
        let mut job: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        job["status"] = json!(ended[n % ended.len()]);
        job["units"] = json!(n % 4);
        // From now to two weeks ago, some of them in another pool.
        job["updated_at"] = json!(now - (n * n * 350) as u64);
        if n % 7 == 3 {
            job["pool_sha256"] = json!("0".repeat(64));
        }
        if n % 11 == 5 {
            job["revises"] = json!("past-0000");
        }
        if n % 13 == 6 {
            job["piece"] = json!({"of":"past-0000"});
        }
        fs::write(path, job.to_string()).unwrap();
    }
    let _ = fs::remove_file(factory.counts());
    let same = |what: &str| {
        // Everybody who asks what waits for a person hears the same.
        let entries = |mut said: Value| said["entries"].take();
        let inbox = entries(factory.run(&["inbox"]));
        assert!(
            inbox.as_array().is_some_and(|all| !all.is_empty()),
            "{what}"
        );
        assert_eq!(
            inbox,
            entries(factory.run(&["snapshot", "--jobs"])["inbox"].take())
        );
        // The first look can find no index, and the second has the one it left.
        factory.run(&["snapshot"]);
        assert!(factory.counts().is_file(), "{what}");
        for since in [now + 1, now - 100, now - 90_000, 0] {
            let since = since.to_string();
            for args in [&["--jobs", "--since", &since][..], &[]] {
                factory.run(&["snapshot"]);
                let (quick, whole) = factory.both(args);
                assert_eq!(quick, whole, "{what}, {args:?}");
                // Some belong to another pool.
                assert_ne!(quick["counts"], quick["all_counts"]);
                // The app asks for all jobs again where it has not as many as these say.
                let counts = quick["all_counts"].as_object().unwrap().values();
                let counted: u64 = counts.map(|n| n.as_u64().unwrap()).sum();
                assert_eq!(quick["pieces"], 5, "{what}, {args:?}");
                let listed = |_: &usize| args.len() == 3 && since == "0";
                if let Some(listed) = quick["jobs"].as_array().map(Vec::len).filter(listed) {
                    assert_eq!(counted + 5, listed as u64, "{what}");
                }
            }
        }
    };
    same("only finished jobs");
    for id in ["one", "two", "three"] {
        factory.add(id);
    }
    same("some that wait");
    factory.run(&["cancel", "two"]);
    same("one more cancelled");
    assert_eq!(factory.measured_work().0["finished"], 2);
    same("two more verified");
    factory.run(&["retry", "two"]);
    same("one that waits again");

    // The call of one that ended can still be open. Then every job is looked at.
    let capacity = factory.root().join(".spool/capacity.json");
    let mut ledger: Value = serde_json::from_slice(&fs::read(&capacity).unwrap()).unwrap();
    ledger["pending"]["q-past-0002"] = json!({
        "groups":["local"],"step":1,"role":"writer","total_units":1,"until":now + 3600
    });
    fs::write(&capacity, ledger.to_string()).unwrap();
    for args in [&["--jobs", "--since", &now.to_string()][..], &[]] {
        let (quick, whole) = factory.both(args);
        assert_eq!(quick, whole, "{args:?}");
        // No index comes of that, because the receipt does not say it all.
        assert!(!factory.counts().exists());
        ledger["pending"] = json!({});
        fs::write(&capacity, ledger.to_string()).unwrap();
        factory.run(&["snapshot"]);
        ledger["pending"]["q-past-0002"] = json!({
            "groups":["local"],"step":1,"role":"writer","total_units":1,"until":now + 3600
        });
        fs::write(&capacity, ledger.to_string()).unwrap();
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
fn a_page_of_the_leader_reads_no_turn_from_before_it() {
    let mut before = None;
    for total in [6, 24] {
        let factory = Factory::new();
        for n in 0..total {
            let id = format!("turn-{n:02}");
            factory.ask(&id);
            if n < total - 3 {
                let record = factory.runs().join(id).join("record.json");
                let record = fs::OpenOptions::new().write(true).open(record).unwrap();
                let at = SystemTime::now() - Duration::from_secs(86_400 - n);
                record.set_modified(at).unwrap();
            }
        }
        let page = ["lead", "--history", "--include-text", "--limit", "3"];
        let (said, counts) = factory.measured(&page);
        println!("{total} turns: {counts}");
        let turns = said["turns"].as_array().unwrap().iter();
        let ids: Vec<_> = turns.map(|turn| turn["id"].as_str().unwrap()).collect();
        assert_eq!(ids, [1, 2, 3].map(|n| format!("turn-{:02}", total - n)));
        assert_eq!(said["turns"][2]["answer"], "Heard.", "{said}");
        // What it asked, its record, that this is still what it was, and its answer.
        let files = counts["files_read"].as_u64().unwrap();
        assert!((12..20).contains(&files), "{counts}");
        let bytes = counts["bytes_read"].as_u64().unwrap();
        let (same, near) = *before.get_or_insert((files, bytes));
        assert_eq!(files, same, "{counts}");
        assert!(bytes.abs_diff(near) < 256, "{counts}");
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

impl Factory {
    fn share_window(&self, total: usize, window: Value) -> usize {
        let path = self.root().join("fleet.json");
        let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        pool["windows"] = json!({"shared": window});
        pool["groups"]["local"]["windows"] = json!(["shared"]);
        pool["groups"]["local"]["slots"] = json!(total);
        pool["groups"]["local"]["limit"] = json!(100_000);
        for n in 1..total {
            let id = format!("a{n:04}");
            pool["resources"][&id] = pool["resources"]["a"].clone();
            pool["actions"][&id] = json!({"writer": id});
        }
        let text = pool.to_string();
        fs::write(path, &text).unwrap();
        text.len()
    }

    fn ledger(&self) -> Value {
        serde_json::from_slice(&fs::read(self.root().join(".spool/capacity.json")).unwrap())
            .unwrap()
    }
}

#[test]
fn usage_of_a_shared_window_stays_flat_as_agents_grow() {
    let mut baseline = None;
    for total in [100, 1_000, 2_000] {
        let factory = Factory::new();
        let size = factory.share_window(
            total,
            json!({"kind":"rolling","limit":100_000,"seconds":3600}),
        );
        factory.add("seed");
        factory.run(&["work", "--live", "--jobs", "1"]);
        let (usage, counts) = factory.measured(&["usage", "--pace"]);
        println!("{total} agents ({size} bytes, usage): {counts}");
        assert_eq!(usage["windows"]["shared"]["used"], 1, "{usage}");
        assert_eq!(counts["files_written"], 0, "{counts}");
        assert_eq!(counts["locks_taken"], 0, "{counts}");
        let files = counts["files_read"].as_u64().unwrap();
        let bytes = counts["bytes_read"].as_u64().unwrap();
        let (small_size, small_files, small_bytes) = *baseline.get_or_insert((size, files, bytes));
        assert_eq!(files, small_files, "{counts}");
        if size > small_size {
            let added = (size - small_size) as u64;
            // The pool is read once. What grew is that file, not another look at it.
            assert!(
                bytes.saturating_sub(small_bytes) < 2 * added,
                "{counts}; pool grew by {added} bytes"
            );
        }
    }
}

#[test]
fn many_agents_cannot_overdraw_a_shared_window_and_a_restart_keeps_it() {
    for total in [100, 1_000] {
        let factory = Factory::new();
        // One that begins now. The next would begin at the hour, even between two jobs.
        let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
        let window = json!({"kind":"periodic","limit":5,"seconds":3600,"anchor":now});
        factory.share_window(total, window);
        for n in 0..12 {
            factory.add(&format!("job-{n:02}"));
        }
        let work = factory.run(&["work", "--live", "--jobs", "4"]);
        assert_eq!(work["counts"]["verified"], 5, "{work}");
        assert_eq!(work["counts"]["blocked"], 7, "{work}");
        let ledger = factory.ledger();
        assert_eq!(ledger["usage"]["shared"]["used"], 5, "{ledger}");
        assert_eq!(ledger["pending"], json!({}));

        // A new process reads the same ledger and still refuses another unit.
        let usage = factory.run(&["usage"]);
        assert_eq!(usage["windows"]["shared"]["remaining"], 0, "{usage}");
        factory.add("after-restart");
        let again = factory.run(&["work", "--live", "--jobs", "1"]);
        assert_eq!(again["counts"]["verified"], 5, "{again}");
        assert_eq!(again["counts"]["blocked"], 8, "{again}");
        assert_eq!(factory.ledger()["usage"]["shared"]["used"], 5);
    }
}

#[test]
fn concurrent_runs_cannot_overdraw_a_shared_window() {
    let factory = Factory::new();
    factory.share_window(
        40,
        json!({"kind":"expires","limit":4,"expires_at": u64::MAX}),
    );
    fs::write(
        factory.root().join("worker.py"),
        r#"
import json, sys
if "--probe" in sys.argv:
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
else:
    request = json.load(sys.stdin)
    name, body = next(iter(request["files"].items()))
    assert body == "unfinished\n"
    print(json.dumps(dict(brief="done", edits={name: "finished\n"})))
"#,
    )
    .unwrap();
    let pool: Value =
        serde_json::from_slice(&fs::read(factory.root().join("fleet.json")).unwrap()).unwrap();
    let mut pool = pool;
    pool["groups"]["local"]["slots"] = json!(40);
    fs::write(factory.root().join("fleet.json"), pool.to_string()).unwrap();

    let mut children = Vec::new();
    for n in 0..16 {
        let code = format!("code-{n}");
        fs::write(factory.root().join(&code), "unfinished\n").unwrap();
        let mission = json!({"version":1,"family":"repair","goal":"Finish the job.",
            "root":".","files":[code.clone()],"writable":[code.clone()],"budget":1,"timeout_ms":20000,
            "verify":["sh","-c", format!("test \"$(< {code})\" = finished || grep -qx finished {code}")]});
        let name = format!("mission-{n}.json");
        fs::write(factory.root().join(&name), mission.to_string()).unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_spool"));
        cmd.current_dir(factory.root())
            .env("TMPDIR", factory.root())
            .args([
                "--pool",
                "fleet.json",
                "run",
                &name,
                "--id",
                &format!("run-{n}"),
            ])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        children.push(cmd.spawn().unwrap());
    }
    let mut ok = 0;
    for child in children {
        let out = child.wait_with_output().unwrap();
        if out.status.success() {
            ok += 1;
        }
    }
    assert_eq!(ok, 4);
    let ledger = factory.ledger();
    assert_eq!(ledger["usage"]["shared"]["used"], 4, "{ledger}");
    assert_eq!(ledger["spent"]["local"], 4, "{ledger}");
    assert_eq!(ledger["pending"], json!({}));
}
