//! Device login, link and status talk to a local stand-in. The token is kept
//! and never printed.
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

const SPOOL: &str = env!("CARGO_BIN_EXE_spool");
const TOKEN: &str = "device-token-secret";
const COOKIE: &str = "sessioncookievaluefortest";

struct Factory {
    dir: tempfile::TempDir,
    home: tempfile::TempDir,
}

impl Factory {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let group = json!({"billing":"local","slots":1,"limit":100});
        let worker = json!({"group":"a","units":1,"context_bytes":8192,"command":["true"]});
        let pool = json!({"version":1,"default":"a","groups":{"a":group},
            "resources":{"a":worker},"actions":{"a":{"writer":"a"}}});
        fs::write(dir.path().join("pool.json"), pool.to_string()).unwrap();
        Self {
            dir,
            home: tempfile::tempdir().unwrap(),
        }
    }
    fn spool(&self, url: &str, args: &[&str]) -> std::process::Output {
        self.command(url, args).output().unwrap()
    }
    fn command(&self, url: &str, args: &[&str]) -> Command {
        let mut command = Command::new(SPOOL);
        command
            .arg("--pool")
            .arg(self.dir.path().join("pool.json"))
            .args(["--json", "cloud"])
            .args(args)
            .env("SPOOL_CLOUD_URL", url)
            .env("XDG_CONFIG_HOME", self.home.path())
            .env("HOME", self.home.path())
            .current_dir(self.dir.path());
        command
    }
}

fn post(url: &str, path: &str, body: &str, cookie: Option<&str>) -> (u16, String) {
    let rest = url.strip_prefix("http://").unwrap();
    let mut stream = TcpStream::connect(rest).unwrap();
    let mut request = format!(
        "POST {path} HTTP/1.1\r\nHost: {rest}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
        body.len()
    );
    if let Some(cookie) = cookie {
        request.push_str(&format!("Cookie: spool_session={cookie}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(body);
    stream.write_all(request.as_bytes()).unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).unwrap();
    let status = raw
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or(("", ""));
    let body = if head
        .lines()
        .any(|line| line.eq_ignore_ascii_case("Transfer-Encoding: chunked"))
    {
        decode_chunked(body)
    } else {
        body.to_owned()
    };
    (status, body)
}

fn decode_chunked(mut body: &str) -> String {
    let mut out = String::new();
    loop {
        let Some((size, rest)) = body.split_once("\r\n") else {
            return out;
        };
        let size = usize::from_str_radix(size.trim(), 16).unwrap_or(0);
        if size == 0 || rest.len() < size {
            return out;
        }
        out.push_str(&rest[..size]);
        body = rest[size..].strip_prefix("\r\n").unwrap_or(&rest[size..]);
    }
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
            .find_map(|line| line.strip_prefix("Content-Length: "))
            .and_then(|n| n.trim().parse::<usize>().ok())
            .unwrap_or(0);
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

fn serve(seen: Arc<Mutex<Vec<Value>>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let confirmed = Arc::new(Mutex::new(false));
    let issued = Arc::new(Mutex::new(false));
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let text = read_request(&mut stream);
            let body = text.split("\r\n\r\n").nth(1).unwrap_or("");
            if let Ok(value) = serde_json::from_str::<Value>(body)
                && !body.is_empty()
            {
                seen.lock().unwrap().push(value);
            }
            let signed_in = text.contains(&format!("spool_session={COOKIE}"));
            let (status, reply) = if text.starts_with("POST /api/cloud/device/confirm") {
                if !signed_in {
                    (401, json!({"error": "signed_out"}))
                } else {
                    *confirmed.lock().unwrap() = true;
                    (200, json!({"ok": true}))
                }
            } else if text.starts_with("POST /api/cloud/device/token") {
                if *issued.lock().unwrap() {
                    (400, json!({"error": "expired"}))
                } else if *confirmed.lock().unwrap() {
                    *issued.lock().unwrap() = true;
                    (200, json!({"device_token": TOKEN}))
                } else {
                    (400, json!({"error": "authorization_pending"}))
                }
            } else if text.starts_with("POST /api/cloud/device") {
                (
                    200,
                    json!({"device_code":"dev","user_code":"ABCD","verification_uri":"https://spoolsf.com/cloud/device","interval":1}),
                )
            } else if text.starts_with("POST /api/cloud/link") {
                (200, json!({"linked": true}))
            } else {
                (
                    200,
                    json!({
                        "user": {"login": "octocat"},
                        "entitlement": {"plan": "pro", "status": "active"},
                        "link": {"factory_id": "linked"},
                        "lease": {"holder": "laptop"}
                    }),
                )
            };
            let payload = reply.to_string();
            let _ = write!(
                stream,
                "HTTP/1.1 {status} OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
        }
    });
    url
}

fn wait_for(text: &Arc<Mutex<String>>, needle: &str) -> String {
    let start = Instant::now();
    loop {
        let current = text.lock().unwrap().clone();
        if current.contains(needle) {
            return current;
        }
        if start.elapsed() > Duration::from_secs(10) {
            panic!("did not see {needle} in {current}");
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn login_after_confirm(factory: &Factory, url: &str, cookie: Option<&str>) -> std::process::Output {
    let mut child = factory
        .command(url, &["login"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stderr = Arc::new(Mutex::new(String::new()));
    let seen = stderr.clone();
    let err = child.stderr.take().unwrap();
    thread::spawn(move || {
        let mut reader = BufReader::new(err);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => seen.lock().unwrap().push_str(&line),
            }
        }
    });
    let prompt = wait_for(&stderr, "confirm ");
    let user = prompt
        .split("confirm ")
        .nth(1)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap();
    if let Some(cookie) = cookie {
        let (status, _) = post(
            url,
            "/api/cloud/device/confirm",
            &json!({"user_code": user}).to_string(),
            Some(cookie),
        );
        assert_eq!(status, 200);
    }
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            let mut stdout = String::new();
            child
                .stdout
                .take()
                .unwrap()
                .read_to_string(&mut stdout)
                .unwrap();
            return std::process::Output {
                status,
                stdout: stdout.into_bytes(),
                stderr: stderr.lock().unwrap().clone().into_bytes(),
            };
        }
        if start.elapsed() > Duration::from_secs(15) {
            let _ = child.kill();
            panic!("login did not finish: {}", stderr.lock().unwrap());
        }
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn login_link_and_status_use_the_stand_in_and_never_print_the_token() {
    let factory = Factory::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let url = serve(seen.clone());
    let refused = post(
        &url,
        "/api/cloud/device/confirm",
        r#"{"user_code":"ABCD"}"#,
        None,
    );
    assert_eq!(refused.0, 401);
    assert!(refused.1.contains("signed_out"), "{}", refused.1);
    let login = login_after_confirm(&factory, &url, Some(COOKIE));
    let login_out = format!(
        "{}{}",
        String::from_utf8_lossy(&login.stdout),
        String::from_utf8_lossy(&login.stderr)
    );
    assert!(login.status.success(), "{login_out}");
    assert!(!login_out.contains(TOKEN), "{login_out}");
    let link = factory.spool(&url, &["link"]);
    let link_out = String::from_utf8_lossy(&link.stdout);
    assert!(
        link.status.success(),
        "{}",
        String::from_utf8_lossy(&link.stderr)
    );
    assert!(!link_out.contains(TOKEN), "{link_out}");
    let status = factory.spool(&url, &["status"]);
    let status_out = String::from_utf8_lossy(&status.stdout);
    assert!(
        status.status.success(),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    assert!(!status_out.contains(TOKEN), "{status_out}");
    let report: Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(report["user"]["login"], "octocat");
    assert_eq!(report["entitlement"]["plan"], "pro");
    assert_eq!(report["link"]["factory_id"], "linked");
    assert_eq!(report["lease"]["holder"], "laptop");
    let bodies = seen.lock().unwrap();
    let linked = bodies
        .iter()
        .find(|body| body.get("factory_id").is_some())
        .expect("link body");
    assert!(
        linked["pool_sha256"]
            .as_str()
            .is_some_and(|hash| hash.len() == 64)
    );
    assert!(linked.get("vault").is_none());
    let kept = fs::read_to_string(factory.home.path().join("spool/cloud.json")).unwrap();
    assert!(kept.contains(TOKEN));
}

#[test]
fn login_against_the_stand_in_stores_the_token_once() {
    let factory = Factory::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let url = serve(seen);
    let started = post(&url, "/api/cloud/device", "{}", None);
    assert_eq!(started.0, 200, "{}", started.1);
    let start: Value = serde_json::from_str(&started.1).unwrap();
    assert_eq!(
        start["verification_uri"],
        "https://spoolsf.com/cloud/device"
    );
    let pending = post(
        &url,
        "/api/cloud/device/token",
        &json!({"device_code": start["device_code"]}).to_string(),
        None,
    );
    assert!(pending.1.contains("authorization_pending"), "{}", pending.1);
    let signed_out = post(
        &url,
        "/api/cloud/device/confirm",
        &json!({"user_code": start["user_code"]}).to_string(),
        None,
    );
    assert_eq!(signed_out.0, 401, "{}", signed_out.1);
    let login = login_after_confirm(&factory, &url, Some(COOKIE));
    let login_out = format!(
        "{}{}",
        String::from_utf8_lossy(&login.stdout),
        String::from_utf8_lossy(&login.stderr)
    );
    assert!(login.status.success(), "{login_out}");
    let kept = fs::read_to_string(factory.home.path().join("spool/cloud.json")).unwrap();
    let saved: Value = serde_json::from_str(&kept).unwrap();
    let token = saved["token"].as_str().unwrap();
    assert!(!token.is_empty());
    assert!(!login_out.contains(token), "{login_out}");
    let replay = post(
        &url,
        "/api/cloud/device/token",
        &json!({"device_code": start["device_code"]}).to_string(),
        None,
    );
    assert!(!replay.1.contains(token), "{}", replay.1);
    let status = factory.spool(&url, &["status"]);
    let status_out = format!(
        "{}{}",
        String::from_utf8_lossy(&status.stdout),
        String::from_utf8_lossy(&status.stderr)
    );
    assert!(status.status.success(), "{status_out}");
    assert!(!status_out.contains(token), "{status_out}");
    assert!(!status_out.contains("vault"), "{status_out}");
    let report: Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(report["user"]["login"], "octocat");
}

#[test]
fn a_laptop_beat_reaches_the_cloud_lease_and_hides_the_token() {
    let factory = Factory::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let url = serve(seen.clone());
    let login = login_after_confirm(&factory, &url, Some(COOKIE));
    assert!(
        login.status.success(),
        "{}",
        String::from_utf8_lossy(&login.stderr)
    );
    let beat = Command::new(SPOOL)
        .arg("--pool")
        .arg(factory.dir.path().join("pool.json"))
        .args(["--json", "lease", "beat", "--host", "laptop"])
        .env("SPOOL_CLOUD_URL", &url)
        .env("SPOOL_LEASE_URL", &url)
        .env("SPOOL_LEASE_TOKEN", "lease-token-secret")
        .env("XDG_CONFIG_HOME", factory.home.path())
        .env("HOME", factory.home.path())
        .current_dir(factory.dir.path())
        .output()
        .unwrap();
    let out = format!(
        "{}{}",
        String::from_utf8_lossy(&beat.stdout),
        String::from_utf8_lossy(&beat.stderr)
    );
    assert!(beat.status.success(), "{out}");
    assert!(!out.contains("lease-token-secret"), "{out}");
    let bodies = seen.lock().unwrap();
    assert!(
        bodies
            .iter()
            .any(|body| body["op"] == "beat" && body["host"] == "laptop"),
        "{bodies:?}"
    );
}

#[test]
fn a_running_service_beats_the_cloud_lease_while_the_mac_is_up() {
    let factory = Factory::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let url = serve(seen.clone());
    let login = login_after_confirm(&factory, &url, Some(COOKIE));
    assert!(
        login.status.success(),
        "{}",
        String::from_utf8_lossy(&login.stderr)
    );
    let pool = factory.dir.path().join("pool.json");
    let state = factory.dir.path().join(".spool");
    fs::create_dir_all(&state).unwrap();
    let book = json!({
        "version": 1,
        "program": SPOOL,
        "commands": {
            "usage": {
                "args": ["usage", "--watch", "60"],
                "seconds": 0,
                "folder": factory.dir.path(),
                "pool": pool,
                "turn": 1
            }
        }
    });
    fs::write(state.join("service.json"), book.to_string()).unwrap();
    let mut service = Command::new(SPOOL)
        .arg("--pool")
        .arg(&pool)
        .args(["service", "run"])
        .env("SPOOL_CLOUD_URL", &url)
        .env("SPOOL_LEASE_URL", &url)
        .env("SPOOL_LEASE_TOKEN", "lease-token-secret")
        .env("XDG_CONFIG_HOME", factory.home.path())
        .env("HOME", factory.home.path())
        .current_dir(factory.dir.path())
        .spawn()
        .unwrap();
    let mut beat = false;
    for _ in 0..40 {
        if seen
            .lock()
            .unwrap()
            .iter()
            .any(|body| body["op"] == "beat" && body["host"] == "laptop")
            && seen.lock().unwrap().iter().any(|body| {
                body["op"] == "save_checkpoint" && body["checkpoint"].get("vault").is_none()
            })
        {
            beat = true;
            break;
        }
        thread::sleep(std::time::Duration::from_millis(250));
    }
    let _ = service.kill();
    let _ = service.wait();
    assert!(beat, "the service never beat the cloud lease");
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .any(|body| body["op"] == "save_checkpoint"),
        "the service never stored the checkpoint"
    );
}

/// A computer that is signed in and has an ID.
fn signed_in() -> Factory {
    let factory = Factory::new();
    let home = factory.home.path().join("spool");
    fs::create_dir_all(&home).unwrap();
    let saved = json!({"token":TOKEN,"factory_id":"mine"});
    fs::write(home.join("cloud.json"), saved.to_string()).unwrap();
    factory
}

fn said(out: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

#[test]
fn what_the_site_refuses_is_an_error_that_says_what_to_do() {
    let factory = signed_in();
    for (error, says) in [
        ("signed_out", "spool cloud login"),
        ("unavailable", "Try again in a minute"),
        ("slow_down", "Try again in a minute"),
        ("something_new", "something_new"),
        ("\u{1b}[31m of a stranger", "refused it"),
    ] {
        for what in ["link", "status", "login"] {
            let (url, _) = answers(vec![json!({ "error": error })]);
            let out = factory.spool(&url, &[what]);
            assert_eq!(out.status.code(), Some(2), "{what}: {}", said(&out));
            assert!(out.stdout.is_empty(), "{what}: {}", said(&out));
            assert!(said(&out).contains(says), "{what}: {}", said(&out));
            assert!(!said(&out).contains("stranger"), "{what}: {}", said(&out));
        }
    }
}

#[test]
fn the_status_is_about_the_factory_of_this_computer() {
    let factory = signed_in();
    let whole = |id: &str| json!({"user":{"login":"octocat"},"entitlement":{"plan":"pro"},"link":{"factory_id":id},"lease":{"holder":"laptop"},"outcomes":{"verified":3}});
    let (url, asked) = answers(vec![whole("mine")]);
    let out = factory.spool(&url, &["status"]);
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report, whole("mine"));
    assert_eq!(
        *asked.lock().unwrap(),
        ["GET /api/cloud/status?factory_id=mine"]
    );
    // This one is not linked. Another one of the same person is.
    let (url, _) = answers(vec![json!({"error":"unlinked"}), whole("other")]);
    let out = factory.spool(&url, &["status"]);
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
        json!({"device_token":TOKEN}),
    ]);
    let out = factory.spool(&url, &["login"]);
    assert!(out.status.success(), "{}", said(&out));
    assert_eq!(asked.lock().unwrap().len(), 5);
    let began = Instant::now();
    let (url, _) = answers(vec![start(2), pending]);
    let out = factory.spool(&url, &["login"]);
    assert_eq!(out.status.code(), Some(2), "{}", said(&out));
    assert!(said(&out).contains("run spool cloud login again"));
    assert!(began.elapsed() < Duration::from_secs(20));
}
