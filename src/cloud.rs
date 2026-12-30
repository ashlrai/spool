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

/// The answer, unless the site refused. Its words are few and plain. All others stay out,
/// because they could be anybody's.
fn granted(answer: Value) -> Result<Value> {
    let Some(error) = answer.get("error") else {
        return Ok(answer);
    };
    match error.as_str().unwrap_or_default() {
        "signed_out" => bail!(
            "the cloud API does not know this computer any more. Sign in again with spool cloud login"
        ),
        "unavailable" => {
            bail!("the cloud API cannot look into its accounts right now. Try again in a minute")
        }
        "slow_down" => bail!("the cloud API was asked too often. Try again in a minute"),
        word if !word.is_empty() && word.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') => {
            bail!("the cloud API refused it: {word}")
        }
        _ => bail!("the cloud API refused it"),
    }
}

fn login() -> Result<Value> {
    let start = granted(call("POST", "/api/cloud/device", None, Some(&json!({})))?)?;
    let device = start["device_code"]
        .as_str()
        .context("the cloud API gave no device code")?;
    let user = start["user_code"].as_str().unwrap_or("");
    let page = start["verification_uri"].as_str().unwrap_or("");
    let mut interval = start["interval"].as_u64().unwrap_or(1).max(1);
    let lives = Duration::from_secs(start["expires_in"].as_u64().unwrap_or(600));
    let began = Instant::now();
    // The person needs the short code. The device code stays off the reply.
    eprintln!("Open {page} and confirm {user}");
    while began.elapsed() < lives {
        let answer = call(
            "POST",
            "/api/cloud/device/token",
            None,
            Some(&json!({"device_code": device})),
        );
        // The person has the code already. So a moment without an answer ends nothing.
        let answer = answer.unwrap_or(Value::Null);
        if let Some(token) = answer["device_token"].as_str() {
            let mut saved = load().unwrap_or_default();
            saved.token = token.to_owned();
            factory_id(&mut saved)?;
            keep(&saved)?;
            return Ok(json!({"signed_in": true, "user_code": user, "verification_uri": page}));
        }
        match answer["error"].as_str().unwrap_or_default() {
            "" | "authorization_pending" | "unavailable" => {}
            "slow_down" => interval += 5,
            "expired" => break,
            _ => {
                granted(answer)?;
            }
        }
        thread::sleep(Duration::from_secs(interval));
    }
    bail!("nobody confirmed the code in time; run spool cloud login again")
}

fn link(pool: &Pool) -> Result<Value> {
    let mut saved = load()?;
    let id = factory_id(&mut saved)?;
    keep(&saved)?;
    let pool = hash(pool)?;
    let ask = |saved: &Saved, id: &str| {
        let body = json!({"factory_id": id, "pool_sha256": pool});
        call("POST", "/api/cloud/link", Some(&saved.token), Some(&body))
    };
    let mut answer = ask(&saved, &id)?;
    // Somebody linked it on this computer with another account, which keeps it.
    if answer["error"] == "taken" {
        saved.factory_id.clear();
        let id = factory_id(&mut saved)?;
        keep(&saved)?;
        answer = ask(&saved, &id)?;
    }
    Ok(without_token(granted(answer)?))
}

fn status() -> Result<Value> {
    let saved = load()?;
    let ask = |path: &str| call("GET", path, Some(&saved.token), None);
    // Without a name the site answers about any factory of this person.
    let own = format!("/api/cloud/status?factory_id={}", saved.factory_id);
    let mut answer = ask(&own)?;
    if answer["error"] == "unlinked" {
        answer = granted(ask("/api/cloud/status")?)?;
        if let Some(all) = answer.as_object_mut() {
            all.remove("outcomes");
            all.insert("link".into(), Value::Null);
            all.insert("lease".into(), Value::Null);
        }
    }
    let clean = without_token(granted(answer)?);
    let text = clean.to_string();
    ensure!(
        !text.contains(&saved.token),
        "status must not print the device token"
    );
    Ok(clean)
}

/// Post one lease action. A signed-in computer uses the cloud site, so a release
/// needs only `spool cloud login`. SPOOL_LEASE_URL still talks to the Worker directly.
pub fn post_lease(action: Value) -> Result<Option<Value>> {
    if let Ok(base) = env::var("SPOOL_LEASE_URL")
        && !base.is_empty()
    {
        let token = env::var("SPOOL_LEASE_TOKEN")
            .context("SPOOL_LEASE_TOKEN is needed to reach the cloud lease")?;
        let mut saved = load()?;
        let id = factory_id(&mut saved)?;
        keep(&saved)?;
        let url = format!("{}/lease/{id}", base.trim_end_matches('/'));
        return answer(&url, &token, &action);
    }
    let Ok(mut saved) = load() else {
        return Ok(None);
    };
    if saved.token.is_empty() {
        return Ok(None);
    }
    let id = factory_id(&mut saved)?;
    keep(&saved)?;
    let mut body = action;
    if let Some(map) = body.as_object_mut() {
        map.insert("factory_id".into(), json!(id));
    }
    let url = format!("{}/api/cloud/writer", origin().trim_end_matches('/'));
    answer(&url, &saved.token, &body)
}

fn answer(url: &str, token: &str, action: &Value) -> Result<Option<Value>> {
    let raw = if url.starts_with("https://") {
        lease_https(url, token, action)?
    } else {
        http("POST", url, Some(token), Some(action))?
    };
    let value: Value =
        serde_json::from_str(&raw).context("the cloud lease did not answer with JSON")?;
    ensure!(
        !raw.contains(token),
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
