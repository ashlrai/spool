//! Device login, link and status talk to a local stand-in. The token is kept
//! and never printed.
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    process::Command,
    sync::{Arc, Mutex},
    thread,
};

const SPOOL: &str = env!("CARGO_BIN_EXE_spool");
const TOKEN: &str = "device-token-secret";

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
        Command::new(SPOOL)
            .arg("--pool")
            .arg(self.dir.path().join("pool.json"))
            .args(["--json", "cloud"])
            .args(args)
            .env("SPOOL_CLOUD_URL", url)
            .env("XDG_CONFIG_HOME", self.home.path())
            .env("HOME", self.home.path())
            .current_dir(self.dir.path())
            .output()
            .unwrap()
    }
}

fn serve(seen: Arc<Mutex<Vec<Value>>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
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
            let reply = if text.starts_with("POST /api/cloud/device/token") {
                json!({"device_token": TOKEN})
            } else if text.starts_with("POST /api/cloud/device") {
                json!({"device_code":"dev","user_code":"ABCD","verification_uri":"http://stand-in/confirm","interval":1})
            } else if text.starts_with("POST /api/cloud/link") {
                json!({"linked": true})
            } else {
                json!({
                    "user": {"login": "octocat"},
                    "entitlement": {"plan": "pro", "status": "active"},
                    "link": {"factory_id": "linked"},
                    "lease": {"holder": "laptop"}
                })
            };
            let payload = reply.to_string();
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
        }
    });
    url
}

#[test]
fn login_link_and_status_use_the_stand_in_and_never_print_the_token() {
    let factory = Factory::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let url = serve(seen.clone());
    let login = factory.spool(&url, &["login"]);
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
