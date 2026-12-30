//! Device login for Spool Cloud. The token stays in the Spool home and is
//! never printed after login. Linking sends the factory id and the pool hash,
//! never the vault.
use crate::{
    spec::{Pool, hash},
    store::{self, save},
    transport,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{Read, Write},
    net::TcpStream,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

/// How long the service takes the code of a sign-in.
const CODE: Duration = Duration::from_secs(600);

#[derive(clap::Args)]
pub struct Options {
    #[command(subcommand)]
    action: Action,
}

#[derive(clap::Subcommand)]
enum Action {
    /// Sign in with a device code and keep the token.
    Login,
    /// Link this factory to the signed-in account.
    Link,
    /// Show the user, the plan, the link and who holds the lease.
    Status,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    token: String,
    factory_id: String,
}

fn origin() -> String {
    env::var("SPOOL_CLOUD_URL").unwrap_or_else(|_| "https://spoolsf.com".into())
}

fn saved_path() -> Result<PathBuf> {
    Ok(store::home()?.join("cloud.json"))
}

fn load() -> Result<Saved> {
    let path = saved_path()?;
    let raw = fs::read(&path).context("sign in with spool cloud login first")?;
    let saved: Saved = serde_json::from_slice(&raw).context("cloud login is unreadable")?;
    ensure!(
        !saved.token.is_empty(),
        "sign in with spool cloud login first"
    );
    Ok(saved)
}

fn keep(saved: &Saved) -> Result<()> {
    let path = saved_path()?;
    fs::create_dir_all(path.parent().unwrap())?;
    save(&path, saved)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

fn factory_id(saved: &mut Saved) -> Result<String> {
    if saved.factory_id.is_empty() {
        let mut bytes = [0u8; 8];
        getrandom::fill(&mut bytes).map_err(|error| anyhow!("{error}"))?;
        saved.factory_id = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    }
    Ok(saved.factory_id.clone())
}

fn call(method: &str, path: &str, token: Option<&str>, body: Option<&Value>) -> Result<Value> {
    let url = format!("{}{path}", origin().trim_end_matches('/'));
    let raw = if url.starts_with("https://") {
        https(method, &url, token, body)?
    } else {
        http(method, &url, token, body)?
    };
    let value: Value =
        serde_json::from_str(&raw).context("the cloud API did not answer with JSON")?;
    Ok(value)
}

fn http(method: &str, url: &str, token: Option<&str>, body: Option<&Value>) -> Result<String> {
    let rest = url
        .strip_prefix("http://")
        .context("SPOOL_CLOUD_URL must be http or https")?;
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let path = format!("/{path}");
    let payload = body.map(Value::to_string).unwrap_or_default();
    let mut stream = TcpStream::connect(host).with_context(|| format!("cannot reach {host}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
        payload.len()
    );
    if let Some(token) = token {
        request.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(&payload);
    stream.write_all(request.as_bytes())?;
    let mut raw = String::new();
    stream.read_to_string(&mut raw)?;
    let (head, body) = raw
        .split_once("\r\n\r\n")
        .context("the cloud API gave no reply")?;
    if head
        .lines()
        .any(|line| line.eq_ignore_ascii_case("Transfer-Encoding: chunked"))
    {
        return decode_chunked(body);
    }
    Ok(body.to_owned())
}

fn decode_chunked(mut body: &str) -> Result<String> {
    let mut out = String::new();
    loop {
        let (size, rest) = body
            .split_once("\r\n")
            .context("the cloud API gave a broken reply")?;
        let size =
            usize::from_str_radix(size.trim(), 16).context("the cloud API gave a broken reply")?;
        if size == 0 {
            return Ok(out);
        }
        ensure!(rest.len() >= size, "the cloud API gave a broken reply");
        out.push_str(&rest[..size]);
        body = rest[size..].strip_prefix("\r\n").unwrap_or(&rest[size..]);
    }
}

fn https(method: &str, url: &str, token: Option<&str>, body: Option<&Value>) -> Result<String> {
    let script = r#"
import json, sys, urllib.error, urllib.request
req = json.load(sys.stdin)
data = None if req["body"] is None else json.dumps(req["body"]).encode()
call = urllib.request.Request(req["url"], data=data, method=req["method"])
call.add_header("Content-Type", "application/json")
if req["token"]:
    call.add_header("Authorization", "Bearer " + req["token"])
try:
    with urllib.request.urlopen(call, timeout=20) as reply:
        sys.stdout.write(reply.read().decode())
except urllib.error.HTTPError as error:
    sys.stdout.write(error.read().decode())
"#;
    let child = transport::isolated_python(script).context("Python 3 is needed for https")?;
    let input = json!({"method": method, "url": url, "token": token, "body": body});
    let out = transport::run(child, input.to_string().as_bytes(), 25_000, 65_536)?;
    ensure!(out.success, "the cloud API did not answer");
    Ok(String::from_utf8(out.stdout)?)
}

fn without_token(mut value: Value) -> Value {
    if let Some(map) = value.as_object_mut() {
        map.remove("device_token");
        map.remove("token");
    }
    value
}

pub fn run(pool: &Pool, options: Options) -> Result<Value> {
    match options.action {
        Action::Login => login(),
        Action::Link => link(pool),
        Action::Status => status(),
    }
}

fn login() -> Result<Value> {
    let start = call("POST", "/api/cloud/device", None, Some(&json!({})))?;
    if start["error"] == "slow_down" {
        bail!("Spool Cloud gets many sign-ins just now. Try again in a minute");
    }
    let device = start["device_code"]
        .as_str()
        .context("the cloud API gave no device code")?;
    let user = start["user_code"].as_str().unwrap_or("");
    let page = start["verification_uri"].as_str().unwrap_or("");
    let interval = start["interval"].as_u64().unwrap_or(1).max(1);
    // The person needs the short code. The device code stays off the reply.
    eprintln!("Open {page} and confirm {user}");
    let end = Instant::now() + CODE;
    let mut lost = None;
    while Instant::now() < end {
        let body = json!({"device_code": device});
        // The person confirms it in a browser meanwhile. One answer that is lost, on a
        // train for example, does not undo that.
        let answer = match call("POST", "/api/cloud/device/token", None, Some(&body)) {
            Ok(answer) => answer,
            Err(error) => {
                lost = Some(error);
                thread::sleep(Duration::from_secs(interval));
                continue;
            }
        };
        lost = None;
        if let Some(token) = answer["device_token"].as_str() {
            let mut saved = load().unwrap_or_default();
            saved.token = token.to_owned();
            factory_id(&mut saved)?;
            keep(&saved)?;
            return Ok(json!({"signed_in": true, "user_code": user, "verification_uri": page}));
        }
        let error = answer["error"].as_str().unwrap_or("");
        if error == "expired" {
            bail!("the device code expired; run spool cloud login again");
        }
        // It gets too many questions, or its database is away for a moment. That passes.
        let waits = ["", "authorization_pending", "slow_down", "unavailable"];
        ensure!(
            waits.contains(&error),
            "the cloud API refused the device login"
        );
        thread::sleep(Duration::from_secs(interval));
    }
    match lost {
        Some(error) => Err(error),
        None => bail!("the device login was not confirmed"),
    }
}

/// What a signed-in computer asks for. The service says no with a word.
fn ask(method: &str, path: &str, saved: &Saved, body: Option<&Value>) -> Result<Value> {
    let answer = call(method, path, Some(&saved.token), body)?;
    match answer["error"].as_str() {
        None => Ok(answer),
        Some("signed_out") => bail!(
            "Spool Cloud does not know this computer any more. Sign in again with spool cloud login"
        ),
        Some(error) => bail!("Spool Cloud refused that: {error}"),
    }
}

fn link(pool: &Pool) -> Result<Value> {
    let mut saved = load()?;
    let id = factory_id(&mut saved)?;
    keep(&saved)?;
    let body = json!({"factory_id": id, "pool_sha256": hash(pool)?});
    let answer = ask("POST", "/api/cloud/link", &saved, Some(&body))?;
    Ok(without_token(answer))
}

fn status() -> Result<Value> {
    let saved = load()?;
    let answer = ask("GET", "/api/cloud/status", &saved, None)?;
    let clean = without_token(answer);
    let text = clean.to_string();
    ensure!(
        !text.contains(&saved.token),
        "status must not print the device token"
    );
    Ok(clean)
}

/// Post one lease action to the Cloudflare Worker when SPOOL_LEASE_URL is set.
/// The device token is not used here. The lease token stays in the environment.
pub fn post_lease(action: Value) -> Result<Option<Value>> {
    let Ok(base) = env::var("SPOOL_LEASE_URL") else {
        return Ok(None);
    };
    if base.is_empty() {
        return Ok(None);
    }
    let token = env::var("SPOOL_LEASE_TOKEN")
        .context("SPOOL_LEASE_TOKEN is needed to reach the cloud lease")?;
    let mut saved = load()?;
    let id = factory_id(&mut saved)?;
    keep(&saved)?;
    let url = format!("{}/lease/{id}", base.trim_end_matches('/'));
    let raw = if url.starts_with("https://") {
        lease_https(&url, &token, &action)?
    } else {
        http("POST", &url, Some(&token), Some(&action))?
    };
    let value: Value =
        serde_json::from_str(&raw).context("the cloud lease did not answer with JSON")?;
    ensure!(
        !raw.contains(&token),
        "the cloud lease reply must not print the lease token"
    );
    if let Some(error) = value.get("error").and_then(Value::as_str) {
        bail!("{error}");
    }
    Ok(Some(value))
}

fn lease_https(url: &str, token: &str, body: &Value) -> Result<String> {
    let script = r#"
import json, sys, urllib.error, urllib.request
req = json.load(sys.stdin)
data = json.dumps(req["body"]).encode()
call = urllib.request.Request(req["url"], data=data, method="POST")
call.add_header("Content-Type", "application/json")
call.add_header("Authorization", "Bearer " + req["token"])
call.add_header("User-Agent", "spool-cloud-lease")
try:
    with urllib.request.urlopen(call, timeout=20) as reply:
        sys.stdout.write(reply.read().decode())
except urllib.error.HTTPError as error:
    sys.stdout.write(error.read().decode())
"#;
    let child = transport::isolated_python(script).context("Python 3 is needed for https")?;
    let input = json!({"url": url, "token": token, "body": body});
    let out = transport::run(child, input.to_string().as_bytes(), 25_000, 65_536)?;
    ensure!(out.success, "the cloud lease did not answer");
    Ok(String::from_utf8(out.stdout)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader},
        net::TcpListener,
    };

    #[test]
    fn what_the_service_says_with_an_error_status_is_an_answer() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        // The same program talks to both. A certificate is all that is missing here.
        let url = format!("http://{}/token", listener.local_addr().unwrap());
        let service = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let head = BufReader::new(stream.try_clone().unwrap()).lines();
            let asked: Vec<_> = head
                .map_while(Result::ok)
                .take_while(|l| !l.is_empty())
                .collect();
            let body = r#"{"error":"authorization_pending"}"#;
            let size = body.len();
            let head = "HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: ";
            write!(stream, "{head}{size}\r\n\r\n{body}").unwrap();
            asked
        });
        let said = https("GET", &url, Some("abc"), None).unwrap();
        assert_eq!(said, r#"{"error":"authorization_pending"}"#);
        let asked = service.join().unwrap();
        assert!(
            asked.contains(&"Authorization: Bearer abc".into()),
            "{asked:?}"
        );
    }
}
