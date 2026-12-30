//! What `spool cloud` says when the site refuses, or does not answer for a moment.
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    process::{Command, Output},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

const TOKEN: &str = "device-token-secret";

struct Factory(tempfile::TempDir);

impl Factory {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let pool = json!({"version":1,"default":"a",
            "groups":{"a":{"billing":"local","slots":1,"limit":100}},
            "resources":{"a":{"group":"a","units":1,"context_bytes":8192,"command":["true"]}},
            "actions":{"a":{"writer":"a"}}});
        fs::write(dir.path().join("pool.json"), pool.to_string()).unwrap();
        Self(dir)
    }

    /// A computer that is signed in and has an ID.
    fn signed_in() -> Self {
        let factory = Self::new();
        let home = factory.0.path().join("spool");
        fs::create_dir_all(&home).unwrap();
        let saved = json!({"token":TOKEN,"factory_id":"mine"});
        fs::write(home.join("cloud.json"), saved.to_string()).unwrap();
        factory
    }

    fn spool(&self, url: &str, what: &str) -> Output {
        Command::new(env!("CARGO_BIN_EXE_spool"))
            .args(["--json", "cloud", what])
            .env("SPOOL_CLOUD_URL", url)
            .env("XDG_CONFIG_HOME", self.0.path())
            .env("HOME", self.0.path())
            .current_dir(self.0.path())
            .output()
            .unwrap()
    }
}

fn said(out: &Output) -> String {
    let text = String::from_utf8_lossy;
    format!("{}{}", text(&out.stdout), text(&out.stderr))
}

fn read_request(stream: &mut TcpStream) -> String {
    let mut raw = Vec::new();
    let mut buf = [0u8; 1024];
    loop {
        let n = stream.read(&mut buf).unwrap_or(0);
        raw.extend_from_slice(&buf[..n]);
        let text = String::from_utf8_lossy(&raw).into_owned();
        let length = text
            .lines()
            .find_map(|line| line.strip_prefix("Content-Length: "));
        let length: usize = length.and_then(|n| n.trim().parse().ok()).unwrap_or(0);
        let whole = text.find("\r\n\r\n").map(|head| head + 4 + length);
        if n == 0 || whole.is_some_and(|whole| raw.len() >= whole) {
            return text;
        }
    }
}

/// Gives these answers one after the other, the last one again and again, and keeps what
/// was asked. An answer of nothing hangs up.
fn answers(replies: Vec<Value>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    thread::spawn(move || {
        for (at, stream) in listener.incoming().flatten().enumerate() {
            let mut stream = stream;
            let line = read_request(&mut stream);
            let line = line.lines().next().unwrap_or_default();
            seen.lock().unwrap().push(line.replace(" HTTP/1.1", ""));
            let reply = &replies[at.min(replies.len() - 1)];
            if reply.is_null() {
                continue;
            }
            let reply = reply.to_string();
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            );
        }
    });
    (url, asked)
}

#[test]
fn what_the_site_refuses_is_an_error_that_says_what_to_do() {
    let factory = Factory::signed_in();
    for (error, says) in [
        ("signed_out", "spool cloud login"),
        ("unavailable", "Try again in a minute"),
        ("slow_down", "Try again in a minute"),
        ("something_new", "something_new"),
        ("\u{1b}[31m of a stranger", "refused it"),
    ] {
        for what in ["link", "status", "login"] {
            let (url, _) = answers(vec![json!({ "error": error })]);
            let out = factory.spool(&url, what);
            assert_eq!(out.status.code(), Some(2), "{what}: {}", said(&out));
            assert!(out.stdout.is_empty(), "{what}: {}", said(&out));
            assert!(said(&out).contains(says), "{what}: {}", said(&out));
            assert!(!said(&out).contains("stranger"), "{what}: {}", said(&out));
        }
    }
}

#[test]
fn the_status_is_about_the_factory_of_this_computer() {
    let factory = Factory::signed_in();
    let whole = |id: &str| json!({"user":{"login":"octocat"},"entitlement":{"plan":"pro"},"link":{"factory_id":id},"lease":{"holder":"laptop"},"outcomes":{"verified":3}});
    let (url, asked) = answers(vec![whole("mine")]);
    let out = factory.spool(&url, "status");
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report, whole("mine"));
    assert_eq!(
        *asked.lock().unwrap(),
        ["GET /api/cloud/status?factory_id=mine"]
    );
    // This one is not linked. Another one of the same person is.
    let (url, _) = answers(vec![json!({"error":"unlinked"}), whole("other")]);
    let out = factory.spool(&url, "status");
    assert!(out.status.success(), "{}", said(&out));
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["user"]["login"], "octocat");
    assert_eq!(report["entitlement"]["plan"], "pro");
    assert_eq!(report["link"], Value::Null);
    assert_eq!(report["lease"], Value::Null);
    assert!(report.get("outcomes").is_none(), "{report}");
}

#[test]
fn a_moment_without_an_answer_does_not_end_a_login_and_the_end_of_its_code_does() {
    let factory = Factory::new();
    let start = |seconds: u64| json!({"device_code":"dev","user_code":"ABCD","verification_uri":"https://spoolsf.com/cloud/device","interval":0,"expires_in":seconds});
    let pending = json!({"error":"authorization_pending"});
    let (url, asked) = answers(vec![
        start(60),
        pending.clone(),
        Value::Null,
        json!({"error":"unavailable"}),
        json!({"error":"slow_down"}),
        json!({"device_token":TOKEN}),
    ]);
    let began = Instant::now();
    let out = factory.spool(&url, "login");
    assert!(out.status.success(), "{}", said(&out));
    assert_eq!(asked.lock().unwrap().len(), 6);
    // Told that it asks too often, it waits longer.
    assert!(began.elapsed() > Duration::from_secs(6));
    let began = Instant::now();
    let (url, _) = answers(vec![start(2), pending]);
    let out = factory.spool(&url, "login");
    assert_eq!(out.status.code(), Some(2), "{}", said(&out));
    assert!(said(&out).contains("run spool cloud login again"));
    assert!(began.elapsed() < Duration::from_secs(20));
}

#[test]
fn a_computer_that_changes_its_account_gets_an_id_of_its_own_for_it() {
    let factory = Factory::signed_in();
    let taken = json!({"error":"taken"});
    let (url, asked) = answers(vec![taken.clone(), json!({"linked":true})]);
    let out = factory.spool(&url, "link");
    assert!(out.status.success(), "{}", said(&out));
    assert_eq!(asked.lock().unwrap().len(), 2);
    let saved = fs::read(factory.0.path().join("spool/cloud.json")).unwrap();
    let saved: Value = serde_json::from_slice(&saved).unwrap();
    assert_eq!(saved["token"], TOKEN);
    assert_eq!(saved["factory_id"].as_str().unwrap().len(), 16, "{saved}");

    // Nobody can have the new one too, so it asks no third time.
    let (url, asked) = answers(vec![taken]);
    let out = factory.spool(&url, "link");
    assert_eq!(out.status.code(), Some(2), "{}", said(&out));
    assert_eq!(asked.lock().unwrap().len(), 2);
}
