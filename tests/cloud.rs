//! Device login, link and status talk to a local stand-in. The token is kept
//! and never printed.
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    process::{Command, Stdio},
    rc::Rc,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

const SPOOL: &str = env!("CARGO_BIN_EXE_spool");
const TOKEN: &str = "device-token-secret";
const COOKIE: &str = "sessioncookievaluefortest";

struct Factory {
    dir: tempfile::TempDir,
    home: Rc<tempfile::TempDir>,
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
            home: Rc::new(tempfile::tempdir().unwrap()),
        }
    }
    /// Another folder on the same computer.
    fn beside(&self) -> Self {
        Self {
            home: self.home.clone(),
            ..Self::new()
        }
    }
    fn spool(&self, url: &str, args: &[&str]) -> std::process::Output {
        self.command(url, args).output().unwrap()
    }
    fn command(&self, url: &str, args: &[&str]) -> Command {
        self.any(url, &[&["cloud"], args].concat())
    }
    fn any(&self, url: &str, args: &[&str]) -> Command {
        let mut command = Command::new(SPOOL);
        command
            .arg("--pool")
            .arg(self.dir.path().join("pool.json"))
            .arg("--json")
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

fn serve(seen: Arc<Mutex<Vec<Value>>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let confirmed = Arc::new(Mutex::new(false));
    let issued = Arc::new(Mutex::new(false));
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let mut raw = Vec::new();
            let mut buf = [0u8; 1024];
            loop {
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&buf[..n]);
                if raw.windows(4).any(|part| part == b"\r\n\r\n") {
                    let text = String::from_utf8_lossy(&raw);
                    let len = text
                        .lines()
                        .find_map(|line| line.strip_prefix("Content-Length: "))
                        .and_then(|n| n.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    let head = text.find("\r\n\r\n").unwrap() + 4;
                    if raw.len() >= head + len {
                        break;
                    }
                }
            }
            let text = String::from_utf8_lossy(&raw);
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
            } else if text.starts_with("POST /api/cloud/unlink") {
                let nobody = body.contains(r#""factory_id":"""#);
                let error = if nobody { "missing" } else { "unlinked" };
                (400, json!({"error": error}))
            } else if text.starts_with("POST /api/cloud/writer") {
                if text.contains(&format!("Bearer {TOKEN}")) {
                    (
                        200,
                        json!({"holder": "laptop", "epoch": 1, "checkpoint": false, "at": 100,
                            "last_beat": 100, "other": 0, "stored": true}),
                    )
                } else {
                    (401, json!({"error": "signed_out"}))
                }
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
    // From here on the site keeps the work of this factory, and that is said.
    let said: Value = serde_json::from_slice(&link.stdout).unwrap();
    let said = said["summary"].as_str().unwrap();
    assert!(said.contains("jobs with their source files"), "{said}");
    assert!(said.contains("spool cloud unlink"), "{said}");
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
fn a_signed_in_service_beats_and_stores_the_checkpoint_without_lease_settings() {
    let factory = Factory::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let url = serve(seen.clone());
    let login = login_after_confirm(&factory, &url, Some(COOKIE));
    assert!(
        login.status.success(),
        "{}",
        String::from_utf8_lossy(&login.stderr)
    );
    // Whoever only signed in has shared nothing yet.
    let quiet = seen.lock().unwrap().len();
    let mut lease = factory.any(&url, &["lease", "status"]);
    assert!(lease.output().unwrap().status.success());
    let status = factory.spool(&url, &["status"]);
    let status: Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(status["link"], Value::Null, "{status}");
    assert_eq!(seen.lock().unwrap().len(), quiet, "{seen:?}");
    assert!(
        !factory
            .home
            .path()
            .join("spool/cloud-factories.json")
            .exists()
    );
    assert!(factory.spool(&url, &["link"]).status.success());
    let pool = factory.dir.path().join("pool.json");
    let state = factory.dir.path().join(".spool");
    fs::create_dir_all(state.join("queue")).unwrap();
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
        .env_remove("SPOOL_LEASE_URL")
        .env_remove("SPOOL_LEASE_TOKEN")
        .env("XDG_CONFIG_HOME", factory.home.path())
        .env("HOME", factory.home.path())
        .current_dir(factory.dir.path())
        .spawn()
        .unwrap();
    let mut beat = false;
    for _ in 0..40 {
        let rows = seen.lock().unwrap();
        if rows
            .iter()
            .any(|body| body["op"] == "beat" && body["host"] == "laptop")
            && rows.iter().any(|body| {
                let records = body["records"].as_object();
                body["op"] == "save_checkpoint"
                    && body["factory_id"].is_string()
                    && records.is_some_and(|records| records.contains_key("head"))
            })
        {
            beat = true;
            break;
        }
        drop(rows);
        thread::sleep(std::time::Duration::from_millis(250));
    }
    let _ = service.kill();
    let _ = service.wait();
    assert!(
        beat,
        "a signed-in service never beat the cloud lease or stored the checkpoint"
    );
}

/// Gives these answers one after the other, and says what was asked. Without one it only
/// hangs up.
fn answers(all: Vec<Option<(u16, Value)>>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let asked = Arc::new(Mutex::new(vec![]));
    let seen = asked.clone();
    thread::spawn(move || {
        for answer in all {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let (mut line, mut long) = (String::new(), 0);
            reader.read_line(&mut line).unwrap();
            seen.lock().unwrap().push(line.replace(" HTTP/1.1\r\n", ""));
            line.clear();
            while reader.read_line(&mut line).unwrap() > 2 {
                if let Some(size) = line.strip_prefix("Content-Length: ") {
                    long = size.trim().parse().unwrap();
                }
                line.clear();
            }
            reader.read_exact(&mut vec![0; long]).unwrap();
            if let Some((status, body)) = answer {
                let body = body.to_string();
                let size = body.len();
                let head = format!("HTTP/1.1 {status} Said\r\nContent-Length: {size}\r\n\r\n");
                stream.write_all((head + &body).as_bytes()).unwrap();
            }
        }
    });
    (url, asked)
}

fn started() -> Option<(u16, Value)> {
    Some((
        200,
        json!({"device_code":"dev","user_code":"ABCD","verification_uri":"page","interval":1}),
    ))
}

#[test]
fn a_token_that_no_longer_counts_is_an_error_that_says_what_to_do() {
    let factory = Factory::new();
    fs::create_dir_all(factory.home.path().join("spool")).unwrap();
    let saved = json!({"token":TOKEN,"factory_id":"abc"});
    let file = factory.home.path().join("spool/cloud.json");
    fs::write(file, saved.to_string()).unwrap();
    for command in ["link", "status"] {
        let (url, _) = answers(vec![Some((401, json!({"error":"signed_out"})))]);
        let out = factory.spool(&url, &[command]);
        let error = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(2), "{command}: {error}");
        assert!(error.contains("spool cloud login"), "{command}: {error}");
    }
    let (url, _) = answers(vec![Some((429, json!({"error":"slow_down"})))]);
    let out = factory.any(&url, &["lease", "status"]).output().unwrap();
    let error = String::from_utf8(out.stderr).unwrap();
    assert!(error.contains("in a minute"), "{error}");
    let (url, _) = answers(vec![Some((400, json!({"error":"missing"})))]);
    let out = factory.spool(&url, &["link"]);
    let error = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(2), "{error}");
    assert!(error.contains("missing"), "{error}");
}

#[test]
fn a_login_waits_for_the_person_also_when_an_answer_is_lost() {
    let factory = Factory::new();
    let pending = || Some((400, json!({"error":"authorization_pending"})));
    let busy = Some((429, json!({"error":"slow_down"})));
    let away = Some((503, json!({"error":"unavailable"})));
    let token = Some((200, json!({"device_token":TOKEN})));
    let (url, _) = answers(vec![started(), pending(), None, busy, away, token]);
    let out = factory.spool(&url, &["login"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(factory.home.path().join("spool/cloud.json").is_file());

    // The service can be asked too often, before there is any code.
    let (url, _) = answers(vec![Some((429, json!({"error":"slow_down"})))]);
    let out = factory.spool(&url, &["login"]);
    let error = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(2), "{error}");
    assert!(error.contains("in a minute"), "{error}");
}

#[test]
fn whoever_never_signed_in_reads_only_how_to() {
    let factory = Factory::new();
    for args in [&["status"][..], &["link"]] {
        let out = factory.spool("http://127.0.0.1:9", args);
        assert_eq!(out.status.code(), Some(2));
        let said: Value = serde_json::from_slice(&out.stderr).unwrap();
        assert_eq!(said["error"], "sign in with `spool cloud login` first");
    }
}

/// A computer that is signed in and has an ID.
fn signed_in() -> Factory {
    let factory = Factory::new();
    fs::create_dir_all(factory.home.path().join("spool")).unwrap();
    let saved = json!({"token":TOKEN,"factory_id":"mine"});
    let file = factory.home.path().join("spool/cloud.json");
    fs::write(file, saved.to_string()).unwrap();
    factory
}

#[test]
fn the_status_is_about_the_factory_of_this_computer() {
    let factory = signed_in();
    let whole = |id: &str| {
        json!({"user":{"login":"octocat"},"entitlement":{"plan":"pro"},"link":{"factory_id":id},
            "lease":{"holder":"laptop"},"outcomes":{"verified":3},"progress":{"total":7}})
    };
    let status = |all| {
        let (url, asked) = answers(all);
        let out = factory.spool(&url, &["status"]);
        let error = String::from_utf8(out.stderr).unwrap();
        assert!(out.status.success(), "{error}");
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        (report, asked.lock().unwrap().clone())
    };
    let (report, asked) = status(vec![Some((200, whole("mine")))]);
    assert_eq!(report, whole("mine"));
    assert_eq!(asked, ["GET /api/cloud/status?factory_id=mine"]);

    // This one is not linked. Another one of the same person is.
    let no = Some((400, json!({"error":"unlinked"})));
    let (report, _) = status(vec![no, Some((200, whole("other")))]);
    let own =
        json!({"user":{"login":"octocat"},"entitlement":{"plan":"pro"},"link":null,"lease":null});
    assert_eq!(report, own);
}

#[test]
fn a_computer_that_changes_its_account_gets_an_id_of_its_own_for_it() {
    let factory = signed_in();
    let taken = || Some((409, json!({"error":"taken"})));
    let (url, _) = answers(vec![taken(), Some((200, json!({"linked":true})))]);
    let out = factory.spool(&url, &["link"]);
    let error = String::from_utf8(out.stderr).unwrap();
    assert!(out.status.success(), "{error}");
    let saved = fs::read(factory.home.path().join("spool/cloud.json")).unwrap();
    let saved: Value = serde_json::from_slice(&saved).unwrap();
    assert_eq!(saved["token"], TOKEN);
    assert_eq!(saved["factory_id"].as_str().unwrap().len(), 16, "{saved}");

    // Nobody can have the new one too, so it asks no third time.
    let (url, asked) = answers(vec![taken(), taken(), None]);
    let out = factory.spool(&url, &["link"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(asked.lock().unwrap().len(), 2);
    // Without a link the site hears nothing of this factory.
    let any = Some((200, json!({"user":{"login":"octocat"}})));
    let (asked, done) = asks(&factory, &["status"], vec![any]);
    assert!(done);
    assert_eq!(asked, ["GET /api/cloud/status"]);
    assert_eq!(asks(&factory, &["unlink"], vec![None]), (vec![], true));
}

/// Runs it with these answers, and gives back what was asked and whether all went well.
fn asks(factory: &Factory, args: &[&str], all: Vec<Option<(u16, Value)>>) -> (Vec<String>, bool) {
    let (url, asked) = answers(all);
    let done = factory.spool(&url, args).status.success();
    let asked = asked.lock().unwrap().clone();
    (asked, done)
}

#[test]
fn each_folder_on_a_computer_is_a_factory_of_its_own() {
    let first = signed_in();
    let second = first.beside();
    let linked = || Some((200, json!({"linked":true})));
    let shown = || Some((200, json!({"link":{}})));
    // The ID that was there before goes to the folder that asks first.
    assert!(asks(&first, &["link"], vec![linked()]).1);
    let (asked, _) = asks(&first, &["status"], vec![shown()]);
    assert_eq!(asked, ["GET /api/cloud/status?factory_id=mine"]);
    // The other one is none of the site's business before somebody links it.
    let (asked, _) = asks(&second, &["status"], vec![shown()]);
    assert_eq!(asked, ["GET /api/cloud/status"]);
    assert!(asks(&second, &["link"], vec![linked()]).1);
    let (asked, _) = asks(&second, &["status"], vec![shown()]);
    let own = asked[0].split_once("factory_id=").unwrap().1.to_owned();
    assert!(own.len() == 16 && own != "mine", "{own}");
    assert_eq!(asks(&second, &["status"], vec![shown()]).0, asked);
    // The service asks the lease for the same ones.
    let heard = Arc::new(Mutex::new(Vec::new()));
    let url = serve(heard.clone());
    for factory in [&first, &second] {
        let mut lease = factory.any(&url, &["lease", "status"]);
        assert!(lease.output().unwrap().status.success());
    }
    let heard = heard.lock().unwrap();
    let heard: Vec<_> = heard.iter().map(|body| &body["factory_id"]).collect();
    assert_eq!(heard, ["mine", &own]);

    // Signing out is about all of them. A second computer works on the queue of one.
    let both = || vec![holds("laptop", 99), holds("standby", 99), None];
    let (asked, done) = asks(&first, &["logout"], both());
    assert!(!done && asked.len() == 2, "{asked:?}");

    // The end of one link leaves the other one as it is.
    let gone = Some((200, json!({"unlinked":true})));
    assert!(asks(&second, &["unlink"], vec![holds("laptop", 99), gone]).1);
    assert_eq!(kept(&first), json!({"token":TOKEN,"factory_id":"mine"}));
    let (asked, _) = asks(&first, &["status"], vec![shown()]);
    assert_eq!(asked, ["GET /api/cloud/status?factory_id=mine"]);
    assert!(asks(&second, &["link"], vec![linked()]).1);
    let (asked, _) = asks(&second, &["status"], vec![shown()]);
    assert!(
        asked[0].contains("factory_id=") && !asked[0].contains(&own),
        "it is another factory from now on"
    );
}

/// The ID with which this folder asks the site. One that nobody linked has none.
fn id_of(factory: &Factory) -> Option<String> {
    let (asked, _) = asks(factory, &["status"], vec![Some((200, json!({"link":{}})))]);
    let (_, id) = asked[0].split_once("factory_id=")?;
    Some(id.to_owned())
}

/// Somebody renames the folder of the first one, or moves it, to where the second one is.
fn moved(from: &Factory, to: &Factory) {
    fs::remove_dir_all(to.dir.path()).unwrap();
    fs::rename(from.dir.path(), to.dir.path()).unwrap();
}

#[test]
fn a_folder_that_moves_is_the_same_factory_and_a_copy_is_another_one() {
    let first = signed_in();
    let linked = || Some((200, json!({"linked":true})));
    assert!(asks(&first, &["link"], vec![linked()]).1);

    let copy = first.beside();
    let state = |factory: &Factory| factory.dir.path().join(".spool");
    fs::create_dir(state(&copy)).unwrap();
    for file in fs::read_dir(state(&first)).unwrap().flatten() {
        fs::copy(file.path(), state(&copy).join(file.file_name())).unwrap();
    }
    assert_eq!(id_of(&copy), None, "nobody linked this one");
    assert!(asks(&copy, &["link"], vec![linked()]).1);
    let own = id_of(&copy).unwrap();
    assert!(own.len() == 16 && own != "mine", "{own}");
    let mine = Some("mine".to_owned());
    assert_eq!(id_of(&first), mine);

    let second = first.beside();
    moved(&first, &second);
    // Another project can be at the old place by now.
    fs::create_dir(first.dir.path()).unwrap();
    let pool = |factory: &Factory| factory.dir.path().join("pool.json");
    fs::copy(pool(&second), pool(&first)).unwrap();
    assert_eq!(id_of(&second), mine);
    assert_eq!(id_of(&first), None);
    // A new computer has a copy of the home folder, in which this one can be elsewhere.
    let third = Factory::new();
    fs::create_dir(third.home.path().join("spool")).unwrap();
    for file in ["cloud.json", "cloud-factories.json"] {
        let [from, to] = [&first, &third].map(|one| one.home.path().join("spool").join(file));
        fs::copy(from, to).unwrap();
    }
    moved(&second, &third);
    assert_eq!(id_of(&third), mine);
    // The copy goes its own way, also after the first one is gone.
    fs::remove_dir_all(third.dir.path()).unwrap();
    assert_eq!(id_of(&copy), Some(own));
}

#[cfg(unix)]
#[test]
fn a_folder_that_left_a_link_behind_is_the_same_factory() {
    let first = signed_in();
    assert_eq!(id_of(&first).unwrap(), "mine");
    let second = first.beside();
    moved(&first, &second);
    std::os::unix::fs::symlink(second.dir.path(), first.dir.path()).unwrap();
    assert_eq!(id_of(&second).unwrap(), "mine");
    fs::remove_file(first.dir.path()).unwrap();
}

#[test]
fn a_folder_from_another_computer_takes_no_factory_that_was_at_its_place_here() {
    let (mut first, mut other) = (signed_in(), signed_in());
    let theirs = json!({"token":TOKEN,"factory_id":"theirs"});
    let file = other.home.path().join("spool/cloud.json");
    fs::write(file, theirs.to_string()).unwrap();
    // Both computers have a project in the same place. This one is gone.
    std::mem::swap(&mut first.home, &mut other.home);
    assert_eq!(id_of(&first).unwrap(), "theirs");
    let _ = fs::remove_dir_all(first.dir.path().join(".spool"));
    std::mem::swap(&mut first.home, &mut other.home);
    assert_eq!(id_of(&first).unwrap(), "mine");
    moved(&first, &other);
    assert_eq!(id_of(&other), None);
}

#[test]
fn a_folder_that_moves_still_shares_its_queue() {
    let first = Factory::new();
    let (url, asked) = answers(vec![
        holds("laptop", 99),
        holds("laptop", 99),
        holds("laptop", 99),
    ]);
    let mut share = first.command(&url, &["standby", &url]);
    let shared = share.env("SPOOL_LEASE_TOKEN", "made-up").output().unwrap();
    assert!(shared.status.success());
    let asks = |factory: &Factory| {
        let out = factory.any(&url, &["lease", "status"]).output().unwrap();
        assert!(out.status.success());
        asked.lock().unwrap().last().unwrap().clone()
    };
    let name = asks(&first);
    assert!(name.starts_with("POST /lease/"), "{name}");
    let second = first.beside();
    moved(&first, &second);
    // Without it both computers would do the same jobs.
    assert_eq!(asks(&second), name);
    assert_eq!(asked.lock().unwrap().len(), 3);
}

/// What this computer keeps about the cloud.
fn kept(factory: &Factory) -> Value {
    let file = factory.home.path().join("spool/cloud.json");
    serde_json::from_slice(&fs::read(file).unwrap()).unwrap()
}

/// Who works on the queue, as the lease says it.
fn holds(holder: &str, last_beat: u64) -> Option<(u16, Value)> {
    Some((
        200,
        json!({"holder":holder,"epoch":1,"at":100,"last_beat":last_beat}),
    ))
}

#[test]
fn a_factory_is_unlinked_and_the_next_link_begins_anew() {
    let factory = signed_in();
    let done = Some((200, json!({"unlinked":true,"factory_id":"mine"})));
    let (url, asked) = answers(vec![holds("laptop", 99), done]);
    let out = factory.spool(&url, &["unlink"]);
    let error = String::from_utf8(out.stderr).unwrap();
    assert!(out.status.success(), "{error}");
    let said: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(said["linked"], false);
    let all = asked.lock().unwrap().clone();
    assert_eq!(all, ["POST /api/cloud/writer", "POST /api/cloud/unlink"]);
    assert_eq!(kept(&factory), json!({"token":TOKEN,"factory_id":""}));

    // Said once more, or after somebody was quicker on the page of the account.
    for factory in [factory, signed_in()] {
        let out = factory.spool(&serve(Arc::default()), &["unlink"]);
        let error = String::from_utf8(out.stderr).unwrap();
        assert!(out.status.success(), "{error}");
        let said: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(said["summary"], "This factory is not linked.");
    }
}

#[test]
fn a_factory_that_the_cloud_cannot_delete_now_stays_linked() {
    let factory = signed_in();
    let no = Some((503, json!({"error":"still_kept"})));
    let (url, _) = answers(vec![holds("laptop", 99), no]);
    let out = factory.spool(&url, &["unlink"]);
    let error = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(2), "{error}");
    assert!(error.contains("nothing changed. Try again"), "{error}");
    assert_eq!(kept(&factory)["factory_id"], "mine");
}

#[test]
fn nobody_leaves_the_cloud_while_the_other_computer_works_on_the_queue() {
    for command in ["unlink", "logout"] {
        let factory = signed_in();
        let (url, asked) = answers(vec![holds("standby", 99), None]);
        let out = factory.spool(&url, &[command]);
        let error = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(2), "{command}: {error}");
        assert!(error.contains("the other computer works"), "{error}");
        assert_eq!(asked.lock().unwrap().len(), 1, "{command}");
        assert_eq!(kept(&factory)["token"], TOKEN);

        // It had the queue last, and is gone for a while.
        let (url, asked) = answers(vec![holds("standby", 10), Some((200, json!({})))]);
        assert!(factory.spool(&url, &[command]).status.success());
        assert_eq!(asked.lock().unwrap().len(), 2, "{command}");
    }
}

#[test]
fn a_computer_that_signs_out_forgets_its_token_and_keeps_its_id() {
    let factory = signed_in();
    // Without an answer the token still counts there, so nobody may think that it is over.
    let (url, _) = answers(vec![holds("laptop", 99), None]);
    let out = factory.spool(&url, &["logout"]);
    let error = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(2), "{error}");
    assert!(error.contains("still signed in"), "{error}");
    assert_eq!(kept(&factory)["token"], TOKEN);

    // The second time the page of the account has ended it already.
    let ended = Some((200, json!({"signed_out":true})));
    for said in [ended, Some((401, json!({"error":"signed_out"})))] {
        let factory = signed_in();
        let (url, asked) = answers(vec![holds("laptop", 99), said]);
        let out = factory.spool(&url, &["logout"]);
        let error = String::from_utf8(out.stderr).unwrap();
        assert!(out.status.success(), "{error}");
        assert_eq!(asked.lock().unwrap()[1], "POST /api/cloud/logout");
        assert_eq!(kept(&factory), json!({"token":"","factory_id":"mine"}));
        let out = factory.spool("http://127.0.0.1:9", &["status"]);
        let said: Value = serde_json::from_slice(&out.stderr).unwrap();
        assert_eq!(said["error"], "sign in with `spool cloud login` first");
        // Whoever signs in again has the same factory as before.
        let again = Some((200, json!({"device_token":"another"})));
        let (url, _) = answers(vec![started(), again]);
        assert!(factory.spool(&url, &["login"]).status.success());
        let now = json!({"token":"another","factory_id":"mine"});
        assert_eq!(kept(&factory), now);
    }
}
