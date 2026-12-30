//! Device login, link and status talk to a local stand-in. The token is kept
//! and never printed.
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    process::{Child, Command, Stdio},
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

fn serve(seen: Arc<Mutex<Vec<Value>>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let confirmed = Arc::new(Mutex::new(false));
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
                if *confirmed.lock().unwrap() {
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

struct Hosted {
    child: Child,
    url: String,
    cookie: String,
}

impl Drop for Hosted {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn hosted() -> Hosted {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut child = Command::new("node")
        .args(["--input-type=module", "-e", HOSTED])
        .current_dir(&root)
        .env("SESSION_SECRET", "session-test-secret-aaaaaaaaaaaaaaaa")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let ready: Value = serde_json::from_str(line.trim()).unwrap();
    Hosted {
        child,
        url: ready["url"].as_str().unwrap().to_owned(),
        cookie: ready["cookie"].as_str().unwrap().to_owned(),
    }
}

const HOSTED: &str = r#"
import {createServer} from 'node:http'
import {handler as device, reset, accountStore} from './site/api/cloud/device.mjs'
import {handler as link} from './site/api/cloud/link.mjs'
import {handler as status} from './site/api/cloud/status.mjs'
import {sha256} from './site/lib/cloud.mjs'

reset()
const store = accountStore()
await store.ready()
await store.upsertUser({user_id: 'usr_test', github_id: '1', login: 'octocat', name: 'The Octocat'})
const cookie = 'sessioncookievaluefortest'
await store.createSession({
  session_hash: sha256(cookie),
  user_id: 'usr_test',
  expires_at: Math.floor(Date.now() / 1000) + 3600,
})

const origin = 'https://spoolsf.com'
const server = createServer(async (request, response) => {
  const chunks = []
  for await (const chunk of request) chunks.push(chunk)
  const path = new URL(request.url, 'http://127.0.0.1').pathname
  const handler = path === '/api/cloud/status' ? status : path === '/api/cloud/link' ? link : device
  const headers = {origin, 'content-type': request.headers['content-type'] || 'application/json'}
  if (request.headers.cookie) headers.cookie = request.headers.cookie
  if (request.headers.authorization) headers.authorization = request.headers.authorization
  const out = await handler(new Request(origin + path, {
    method: request.method,
    headers,
    ...(request.method === 'GET' ? {} : {body: Buffer.concat(chunks)}),
  }))
  const payload = await out.text()
  response.writeHead(out.status, {'content-type': 'application/json', 'content-length': Buffer.byteLength(payload)})
  response.end(payload)
})
server.listen(0, '127.0.0.1', () => {
  const {port} = server.address()
  process.stdout.write(JSON.stringify({url: 'http://127.0.0.1:' + port, cookie}) + '\n')
})
"#;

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
fn login_against_the_hosted_handler_stores_the_token_once() {
    let factory = Factory::new();
    let hosted = hosted();
    let started = post(&hosted.url, "/api/cloud/device", "{}", None);
    assert_eq!(started.0, 200, "{}", started.1);
    let start: Value = serde_json::from_str(&started.1).unwrap();
    assert_eq!(
        start["verification_uri"],
        "https://spoolsf.com/cloud/device"
    );
    let pending = post(
        &hosted.url,
        "/api/cloud/device/token",
        &json!({"device_code": start["device_code"]}).to_string(),
        None,
    );
    assert!(pending.1.contains("authorization_pending"), "{}", pending.1);
    let signed_out = post(
        &hosted.url,
        "/api/cloud/device/confirm",
        &json!({"user_code": start["user_code"]}).to_string(),
        None,
    );
    assert_eq!(signed_out.0, 401, "{}", signed_out.1);
    let login = login_after_confirm(&factory, &hosted.url, Some(&hosted.cookie));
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
    let status = factory.spool(&hosted.url, &["status"]);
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
