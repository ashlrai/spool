//! Device login for Spool Cloud. The token stays in the Spool home and is
//! never printed after login. Linking sends the factory id and the pool hash,
//! never the vault. Two computers that share a queue meet at a lease, which has
//! a token of its own.
use crate::{
    lease::HOSTS,
    spec::{Pool, digest, hash},
    store::{self, save},
    transport,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Stdio},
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
    /// Share the queue with a second computer, which goes on while this one is away.
    Standby {
        /// Where the lease is. Its token comes from SPOOL_LEASE_TOKEN and is kept for the service.
        #[arg(required_unless_present = "off")]
        url: Option<String>,
        /// On the second computer: the name that the first one gave.
        #[arg(long = "for", value_name = "NAME")]
        name: Option<String>,
        /// Share it no more.
        #[arg(long, conflicts_with_all = ["url", "name"])]
        off: bool,
    },
}

/// The lease that this computer shares with another one.
#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Lease {
    url: String,
    token: String,
    pub factory: String,
    /// Which of the two this computer is.
    pub host: String,
    /// It is asked through the site, by an account that is signed in.
    #[serde(skip)]
    pub site: bool,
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
    keep_private(&saved_path()?, saved)
}

fn keep_private<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    fs::create_dir_all(path.parent().unwrap())?;
    save(path, value)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

fn new_id() -> Result<String> {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(|error| anyhow!("{error}"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn factory_id(saved: &mut Saved) -> Result<String> {
    if saved.factory_id.is_empty() {
        saved.factory_id = new_id()?;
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
    let mut raw = vec![];
    stream.read_to_end(&mut raw)?;
    let end = raw
        .windows(4)
        .position(|four| four == b"\r\n\r\n")
        .context("the cloud API gave no reply")?;
    let (head, body) = (std::str::from_utf8(&raw[..end])?, &raw[end + 4..]);
    if head
        .lines()
        .any(|line| line.eq_ignore_ascii_case("Transfer-Encoding: chunked"))
    {
        return decode_chunked(body);
    }
    Ok(String::from_utf8(body.to_vec())?)
}

/// A piece can end in the middle of a character.
fn decode_chunked(mut body: &[u8]) -> Result<String> {
    const BROKEN: &str = "the cloud API gave a broken reply";
    let mut out = vec![];
    loop {
        let end = body.windows(2).position(|two| two == b"\r\n");
        let (size, rest) = body.split_at(end.context(BROKEN)?);
        let size = std::str::from_utf8(size)?.trim();
        let size = usize::from_str_radix(size, 16).context(BROKEN)?;
        if size == 0 {
            return Ok(String::from_utf8(out)?);
        }
        let rest = &rest[2..];
        out.extend(rest.get(..size).context(BROKEN)?);
        body = rest[size..].strip_prefix(b"\r\n").unwrap_or(&rest[size..]);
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

pub fn run(pool: &Pool, state: &Path, options: Options) -> Result<Value> {
    match options.action {
        Action::Standby { url, name, .. } => standby(state, url, name),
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

/// The service starts with the system and has no variables, so what it needs is kept. Not in
/// the folder of the project, because that can go to other people.
fn lease_path(state: &Path) -> Result<PathBuf> {
    let id = digest(state.as_os_str().as_encoded_bytes());
    Ok(store::home()?.join(format!("lease-{}.json", &id[..12])))
}

fn standby(state: &Path, url: Option<String>, name: Option<String>) -> Result<Value> {
    let path = lease_path(state)?;
    let Some(url) = url else {
        let shared = path.exists();
        if shared {
            fs::remove_file(&path)?;
        }
        return Ok(json!({"version": 1, "shared": false, "summary": if shared {
            "This computer goes on alone. Say the same on the other one, or both do the same jobs."
        } else {
            "This computer shares its queue with no other one."
        }}));
    };
    ensure!(
        url.starts_with("https://") || url.starts_with("http://127.0.0.1:"),
        "the lease needs an address that begins with https://"
    );
    let token = env::var("SPOOL_LEASE_TOKEN")
        .ok()
        .filter(|token| !token.is_empty())
        .context("put the token of the lease into SPOOL_LEASE_TOKEN for this one command")?;
    let before = fs::read(&path)
        .ok()
        .and_then(|raw| serde_json::from_slice::<Lease>(&raw).ok());
    let host = HOSTS[usize::from(name.is_some())].to_owned();
    let factory = match (name, before) {
        (Some(name), _) => name,
        (None, Some(before)) if before.host == host => before.factory,
        _ => new_id()?,
    };
    ensure!(
        !factory.is_empty() && factory.bytes().all(|byte| byte.is_ascii_alphanumeric()),
        "that is no name of a factory"
    );
    let lease = Lease {
        url,
        token,
        factory,
        host,
        site: false,
    };
    // Better to hear now that it is out of reach than from the service later.
    let book = lease.ask(&json!({"op": "status"}))?;
    ensure!(
        book["at"].is_u64(),
        "the cloud lease runs an older program. Deploy it again"
    );
    keep_private(&path, &lease)?;
    let name = &lease.factory;
    let next = if lease.host == HOSTS[0] {
        format!(
            "This computer comes first. On the second one, with the same pool and SPOOL_LEASE_TOKEN: \
             spool cloud standby {} --for {name}",
            lease.url
        )
    } else {
        "This computer goes on once the other one is quiet for 25 seconds.".into()
    };
    Ok(json!({
        "version": 1, "shared": true, "name": name, "host": lease.host, "holder": book["holder"],
        "summary": format!("{next}\nKeep the queue going on both: spool service start queue work --all-in --live"),
    }))
}

impl Lease {
    /// What the variables say, or what was kept for this factory. Without either, an account
    /// that is signed in has a lease at the site.
    pub(crate) fn load(state: &Path) -> Result<Option<Self>> {
        let url = env::var("SPOOL_LEASE_URL").unwrap_or_default();
        let direct = !url.is_empty();
        // Without a home folder nothing was kept.
        if !direct && let Ok(path) = lease_path(state) {
            match fs::read(path) {
                Ok(raw) => {
                    return serde_json::from_slice(&raw)
                        .context("what is kept about the cloud lease is unreadable")
                        .map(Some);
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(err.into()),
            }
        }
        let mut saved = match load() {
            Err(_) if !direct => return Ok(None),
            saved => saved?,
        };
        if saved.factory_id.is_empty() {
            factory_id(&mut saved)?;
            keep(&saved)?;
        }
        let (url, token) = if direct {
            let token = env::var("SPOOL_LEASE_TOKEN")
                .context("SPOOL_LEASE_TOKEN is needed to reach the cloud lease")?;
            (url, token)
        } else {
            (origin(), saved.token)
        };
        Ok(Some(Self {
            url,
            token,
            factory: saved.factory_id,
            host: HOSTS[0].into(),
            site: !direct,
        }))
    }

    /// What the lease answers. A refusal is an error in its own words.
    pub(crate) fn ask(&self, action: &Value) -> Result<Value> {
        Line::default().ask(self, action)
    }
}

/// A connection to a lease that stays open, so a word every few seconds starts no program and
/// greets nobody anew.
#[derive(Default)]
pub(crate) struct Line(Option<(Child, BufReader<ChildStdout>)>);

impl Line {
    pub(crate) fn ask(&mut self, lease: &Lease, action: &Value) -> Result<Value> {
        let base = lease.url.trim_end_matches('/');
        let mut action = action.clone();
        let url = if lease.site {
            action["factory_id"] = json!(lease.factory);
            format!("{base}/api/cloud/writer")
        } else {
            format!("{base}/lease/{}", lease.factory)
        };
        let raw = if url.starts_with("https://") {
            let asked = json!({"url": url, "token": lease.token, "body": action});
            let said = self.pass(&asked);
            if said.is_err() {
                self.hang_up();
            }
            said?
        } else {
            http("POST", &url, Some(&lease.token), Some(&action))?
        };
        let value: Value =
            serde_json::from_str(&raw).context("the cloud lease did not answer with JSON")?;
        ensure!(
            !raw.contains(&lease.token),
            "the cloud lease reply must not print the lease token"
        );
        match value.get("error").and_then(Value::as_str) {
            Some("signed_out") if lease.site => {
                bail!("nobody is signed in any more. Sign in again with spool cloud login")
            }
            Some("signed_out") => bail!("the cloud lease does not take this token"),
            Some("unavailable") => bail!("the cloud has no lease now"),
            Some("lease_timeout") => bail!("the cloud lease did not answer"),
            Some("unlinked") => bail!("this factory is not linked yet. Say spool cloud link"),
            Some(error) => bail!("{error}"),
            None if value.is_object() => Ok(value),
            None => bail!("the cloud lease gave a broken answer"),
        }
    }

    /// One line with the question, and one with the answer.
    fn pass(&mut self, asked: &Value) -> Result<String> {
        const SILENT: &str = "the cloud lease did not answer";
        if self.0.is_none() {
            let mut child = transport::isolated_python(LINE)
                .context("Python 3 is needed for https")?
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()?;
            let answers = BufReader::new(child.stdout.take().context(SILENT)?);
            self.0 = Some((child, answers));
        }
        let (child, answers) = self.0.as_mut().context(SILENT)?;
        let mut line = asked.to_string();
        line.push('\n');
        child
            .stdin
            .as_mut()
            .context(SILENT)?
            .write_all(line.as_bytes())?;
        let mut answer = String::new();
        answers.read_line(&mut answer)?;
        let answer: Value = serde_json::from_str(&answer).context(SILENT)?;
        Ok(answer.as_str().context(SILENT)?.to_owned())
    }

    fn hang_up(&mut self) {
        if let Some((mut child, _)) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        self.hang_up();
    }
}

/// An answer that is no text means that there was none.
const LINE: &str = r#"
import http.client, json, sys, urllib.parse
line = None
def ask(asked):
    global line
    url = urllib.parse.urlsplit(asked["url"])
    head = {"Content-Type": "application/json", "User-Agent": "spool-cloud-lease",
            "Authorization": "Bearer " + asked["token"]}
    while True:
        old = line is not None
        line = line or http.client.HTTPSConnection(url.netloc, timeout=20)
        try:
            line.request("POST", url.path, json.dumps(asked["body"]).encode(), head)
            return line.getresponse().read().decode()
        except (OSError, http.client.HTTPException):
            line.close()
            line = None
            # The other side can have hung up since the last word.
            if not old:
                return None
for asked in sys.stdin:
    print(json.dumps(ask(json.loads(asked))), flush=True)
"#;

/// One question to the lease in the cloud, if this computer has one. No token is ever printed.
pub fn post_lease(state: &Path, action: Value) -> Result<Option<Value>> {
    let lease = Lease::load(state)?;
    lease.map(|lease| lease.ask(&action)).transpose()
}
