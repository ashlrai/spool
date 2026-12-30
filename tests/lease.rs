//! The writer lease moves only after the holder is offline, and a stale epoch
//! cannot start a job. The clock is made up.
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    process::{Command, Output, Stdio},
    thread,
};

const SPOOL: &str = env!("CARGO_BIN_EXE_spool");

struct Factory(tempfile::TempDir);

impl Factory {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let group = serde_json::json!({"billing":"local","slots":1,"limit":100});
        let worker =
            serde_json::json!({"group":"a","units":1,"context_bytes":8192,"command":["true"]});
        let pool = serde_json::json!({"version":1,"default":"a","groups":{"a":group},
            "resources":{"a":worker},"actions":{"a":{"writer":"a"}}});
        fs::write(dir.path().join("pool.json"), pool.to_string()).unwrap();
        Self(dir)
    }
    fn lease(&self, at: u64, args: &[&str]) -> Value {
        let out = Command::new(SPOOL)
            .arg("--pool")
            .arg(self.0.path().join("pool.json"))
            .args(["--json", "lease", "--at", &at.to_string()])
            .args(args)
            .env("XDG_CONFIG_HOME", self.0.path())
            .env_remove("SPOOL_LEASE_URL")
            .env_remove("SPOOL_LEASE_TOKEN")
            .current_dir(self.0.path())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }
    fn lease_fails(&self, at: u64, args: &[&str]) -> String {
        let out = Command::new(SPOOL)
            .arg("--pool")
            .arg(self.0.path().join("pool.json"))
            .args(["--json", "lease", "--at", &at.to_string()])
            .args(args)
            .env("XDG_CONFIG_HOME", self.0.path())
            .env_remove("SPOOL_LEASE_URL")
            .env_remove("SPOOL_LEASE_TOKEN")
            .current_dir(self.0.path())
            .output()
            .unwrap();
        assert!(!out.status.success());
        String::from_utf8_lossy(&out.stderr).into_owned()
    }
}

#[test]
fn a_blip_keeps_the_lease_and_a_quiet_holder_loses_it() {
    let factory = Factory::new();
    let held = factory.lease(1_000, &["beat", "--host", "laptop"]);
    assert_eq!(held["holder"], "laptop");
    assert_eq!(held["epoch"], 1);
    let blip = factory.lease_fails(1_014, &["claim", "--host", "standby"]);
    assert!(blip.contains("not offline"), "{blip}");
    let still = factory.lease(1_014, &["status"]);
    assert_eq!(still["holder"], "laptop");
    assert_eq!(still["epoch"], 1);
    let taken = factory.lease(1_025, &["claim", "--host", "standby"]);
    assert_eq!(taken["holder"], "standby");
    assert_eq!(taken["epoch"], 2);
}

#[test]
fn a_stale_epoch_cannot_dispatch_and_a_job_starts_once() {
    let factory = Factory::new();
    factory.lease(1_000, &["beat", "--host", "laptop"]);
    factory.lease(
        1_000,
        &[
            "dispatch", "--host", "laptop", "--epoch", "1", "--job", "one",
        ],
    );
    let again = factory.lease_fails(
        1_000,
        &[
            "dispatch", "--host", "laptop", "--epoch", "1", "--job", "one",
        ],
    );
    assert!(again.contains("not started twice"), "{again}");
    factory.lease(1_025, &["claim", "--host", "standby"]);
    let stale = factory.lease_fails(
        1_025,
        &[
            "dispatch", "--host", "standby", "--epoch", "1", "--job", "two",
        ],
    );
    assert!(stale.contains("stale epoch"), "{stale}");
    let started = factory.lease(
        1_025,
        &[
            "dispatch", "--host", "standby", "--epoch", "2", "--job", "two",
        ],
    );
    assert_eq!(started["started"], serde_json::json!(["two"]));
}

#[test]
fn handback_waits_for_a_checkpoint_then_the_laptop_claims_the_next_epoch() {
    let factory = Factory::new();
    factory.lease(1_000, &["beat", "--host", "laptop"]);
    factory.lease(1_025, &["claim", "--host", "standby"]);
    let early = factory.lease_fails(1_030, &["handback", "--host", "laptop"]);
    assert!(early.contains("checkpoint"), "{early}");
    factory.lease(1_030, &["checkpoint"]);
    let back = factory.lease(1_031, &["handback", "--host", "laptop"]);
    assert_eq!(back["holder"], "laptop");
    assert_eq!(back["epoch"], 3);
}

/// The same moment for all of them, as when a shift and a second one start together.
fn at_once(factory: &Factory, jobs: &[String]) -> usize {
    let start = |job: &String| {
        Command::new(SPOOL)
            .arg("--pool")
            .arg(factory.0.path().join("pool.json"))
            .args(["--json", "lease", "--at", "1001", "dispatch"])
            .args(["--host", "laptop", "--epoch", "1", "--job", job])
            .env("XDG_CONFIG_HOME", factory.0.path())
            .env_remove("SPOOL_LEASE_URL")
            .env_remove("SPOOL_LEASE_TOKEN")
            .current_dir(factory.0.path())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    };
    let started: Vec<_> = jobs.iter().map(start).collect();
    let ended = started.into_iter().map(|mut one| one.wait().unwrap());
    ended.filter(|end| end.success()).count()
}

#[test]
fn many_who_ask_at_once_start_each_job_once_and_none_is_forgotten() {
    let factory = Factory::new();
    factory.lease(1_000, &["beat", "--host", "laptop"]);
    for round in 0..4 {
        let same = vec![format!("same-{round}"); 12];
        assert_eq!(at_once(&factory, &same), 1, "round {round}");
        let own: Vec<_> = (0..12).map(|n| format!("own-{round}-{n}")).collect();
        assert_eq!(at_once(&factory, &own), 12, "round {round}");
    }
    let book = factory.lease(1_001, &["status"]);
    assert_eq!(book["started"].as_array().unwrap().len(), 4 * 13, "{book}");
}

#[test]
fn a_look_at_the_lease_writes_nothing() {
    let factory = Factory::new();
    factory.lease(1_000, &["status"]);
    assert!(!factory.0.path().join(".spool/lease.json").exists());
}

#[cfg(unix)]
#[test]
fn an_unchanged_lease_is_not_written_again() {
    let factory = Factory::new();
    let path = factory.0.path().join(".spool/lease.json");
    let old = std::time::UNIX_EPOCH;
    // Backdate each time so even two writes in the same clock tick are distinguishable.
    let backdate = || fs::File::open(&path).unwrap().set_modified(old).unwrap();
    let modified = || path.metadata().unwrap().modified().unwrap();

    let held = factory.lease(1_000, &["beat", "--host", "laptop"]);
    backdate();
    assert_eq!(factory.lease(1_001, &["beat", "--host", "standby"]), held);
    assert_eq!(modified(), old);

    let renewed = factory.lease(1_002, &["beat", "--host", "laptop"]);
    assert_eq!(renewed["last_beat"], 1_002);
    assert_ne!(modified(), old);

    factory.lease(1_030, &["claim", "--host", "standby"]);
    backdate();
    let confirmed = factory.lease(1_031, &["checkpoint"]);
    assert_eq!(confirmed["checkpoint"], true);
    assert_ne!(modified(), old);

    backdate();
    assert_eq!(factory.lease(1_032, &["checkpoint"]), confirmed);
    assert_eq!(modified(), old);
    let back = factory.lease(1_033, &["handback", "--host", "laptop"]);
    assert_eq!(back["holder"], "laptop");
    assert_eq!(back["epoch"], 3);
}

/// A stand-in for the lease in the cloud. It hears one request for each answer.
fn cloud(answers: Vec<Value>) -> (String, thread::JoinHandle<Vec<Value>>) {
    let door = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", door.local_addr().unwrap());
    let heard = thread::spawn(move || {
        let hear = |answer: Value| {
            let (mut call, _) = door.accept().unwrap();
            let mut raw = String::new();
            let body = loop {
                let mut some = [0; 1024];
                let n = call.read(&mut some).unwrap();
                raw.push_str(std::str::from_utf8(&some[..n]).unwrap());
                let body = raw.split_once("\r\n\r\n").map(|(_, body)| body);
                if let Some(body) = body.and_then(|body| serde_json::from_str(body).ok()) {
                    break body;
                }
            };
            let text = answer.to_string();
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", text.len());
            call.write_all((head + &text).as_bytes()).unwrap();
            body
        };
        answers.into_iter().map(hear).collect()
    });
    (url, heard)
}

/// Ask on a computer that is signed in to the cloud, with its real clock.
fn ask(factory: &Factory, url: &str, args: &[&str]) -> Output {
    let home = factory.0.path().join("home");
    fs::create_dir_all(home.join("spool")).unwrap();
    let login = json!({"token": "made-up", "factory_id": "one"});
    fs::write(home.join("spool/cloud.json"), login.to_string()).unwrap();
    Command::new(SPOOL)
        .arg("--pool")
        .arg(factory.0.path().join("pool.json"))
        .args(["--json", "lease"])
        .args(args)
        .env("XDG_CONFIG_HOME", &home)
        .env("SPOOL_LEASE_URL", url)
        .env("SPOOL_LEASE_TOKEN", "made-up-lease")
        .current_dir(factory.0.path())
        .output()
        .unwrap()
}

#[test]
fn a_job_that_the_cloud_lease_did_not_answer_for_can_still_start() {
    let factory = Factory::new();
    let dispatch = [
        "dispatch", "--host", "laptop", "--epoch", "1", "--job", "one",
    ];
    // Nobody is there, so nothing starts.
    let (away, gone) = cloud(vec![]);
    gone.join().unwrap();
    let out = ask(&factory, &away, &dispatch);
    assert!(!out.status.success());

    let book = json!({"epoch": 1, "holder": "laptop", "last_beat": 9, "checkpoint": false,
        "started": ["one"]});
    let (url, heard) = cloud(vec![book.clone()]);
    let out = ask(&factory, &url, &dispatch);
    let why = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{why}");
    assert_eq!(serde_json::from_slice::<Value>(&out.stdout).unwrap(), book);
    // The clocks of two computers differ, so the cloud goes by its own.
    let asked = json!({"op": "dispatch", "host": "laptop", "epoch": 1, "job": "one"});
    assert_eq!(heard.join().unwrap(), [asked]);
}

#[test]
fn the_laptop_takes_the_lease_back_from_a_standby_that_took_it_in_the_cloud() {
    let factory = Factory::new();
    // The cloud gave the lease away while this computer was off, so it knows nothing of it.
    let away = json!({"epoch": 2, "holder": "standby", "last_beat": 9, "checkpoint": true,
        "started": ["one"]});
    let back = json!({"epoch": 3, "holder": "laptop", "last_beat": 10, "checkpoint": false,
        "started": []});
    let (url, heard) = cloud(vec![away, back]);
    let out = ask(&factory, &url, &["status"]);
    let seen: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        (&seen["holder"], &seen["epoch"]),
        (&json!("standby"), &json!(2))
    );
    let out = ask(&factory, &url, &["handback", "--host", "laptop"]);
    let why = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{why}");
    let seen: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        (&seen["holder"], &seen["epoch"]),
        (&json!("laptop"), &json!(3))
    );
    assert_eq!(heard.join().unwrap().len(), 2);
}
