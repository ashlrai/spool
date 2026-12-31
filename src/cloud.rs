//! Device login for Spool Cloud. The token stays in the Spool home and is
//! never printed after login. Linking sends the factory id and the pool hash,
//! never the vault. Two computers that share a queue meet at a lease. In the cloud
//! it has a token of its own. On the second computer it needs none, because only who
//! can sign in there over SSH reaches it.
use crate::{
    lease::{
        HOSTS, OFFLINE, TAKEN,
        kept::{self, UNSHARED},
        over_ssh,
    },
    spec::{Pool, digest, hash, ssh_alias},
    store::{self, save},
    transport,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Stdio},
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
    /// Link this factory to the signed-in account, which then keeps its jobs with their files.
    Link,
    /// Take this factory out of the account, with all that it saved there.
    Unlink,
    /// End the sign-in of this computer, there and here.
    Logout,
    /// Show the user, the plan, the link and who holds the lease.
    Status,
    /// Share the queue with a second computer, which goes on while this one is away.
    Standby {
        /// Where the lease is. ssh:HOST on the first computer puts it on the second one, with the
        /// name that ~/.ssh/config has for that. Or on both the address of one in the cloud,
        /// whose token comes from SPOOL_LEASE_TOKEN and is kept for the service.
        #[arg(required_unless_present_any = ["off", "name"], value_name = "URL|ssh:HOST")]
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
    /// Somebody ended this here while the other computer did not answer. It has to hear of it, or
    /// it would go on with this queue once it is there again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ended: bool,
    /// Which computer this is, for a lease that hears of two in one role.
    #[serde(skip)]
    pub computer: Option<String>,
}

/// What tells this computer from one that has a copy of its home folder, as after a move to a new
/// one: macOS asks the hardware, Linux keeps a file, and Windows has a name. Only a hash of that
/// goes out, together with a folder, which is that of the factory for one that shares its queue.
pub(crate) fn computer(folder: &Path) -> Option<String> {
    #[cfg(target_os = "macos")]
    let mut about = {
        let (mut id, wait) = (
            [0u8; 16],
            libc::timespec {
                tv_sec: 1,
                tv_nsec: 0,
            },
        );
        // SAFETY: both live as long as the call, and it writes 16 bytes.
        if unsafe { libc::gethostuuid(id.as_mut_ptr(), &wait) } != 0 {
            return None;
        }
        id.to_vec()
    };
    #[cfg(windows)]
    let mut about = env::var_os("COMPUTERNAME")?.into_encoded_bytes();
    #[cfg(not(any(target_os = "macos", windows)))]
    let mut about = fs::read("/etc/machine-id").unwrap_or_default();
    about.push(0);
    about.extend(folder.as_os_str().as_encoded_bytes());
    Some(digest(&about)[..32].to_owned())
}

/// The address of a lease that this computer keeps itself.
const HERE: &str = "here";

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

const FIRST: &str = "sign in with `spool cloud login` first";
const NOT_LINKED: &str = "This factory is not linked.";
const LINKED: &str = "This factory is linked. While a kept command runs here, Spool Cloud gets its \
    jobs with their source files, their runs and what agents answered, so that another computer can \
    go on. spool cloud unlink deletes all of it there.";

/// What is kept here. After a logout that is only an ID.
fn kept() -> Result<Saved> {
    let path = saved_path()?;
    ensure!(path.try_exists()?, FIRST);
    let raw = fs::read(&path).context("cloud login is unreadable")?;
    serde_json::from_slice(&raw).context("cloud login is unreadable")
}

fn load() -> Result<Saved> {
    let saved = kept()?;
    ensure!(!saved.token.is_empty(), FIRST);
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

/// The IDs of the factories on this computer, each under a hash of its state folder.
type Ids = BTreeMap<String, String>;

fn ids_path() -> Result<PathBuf> {
    Ok(store::home()?.join("cloud-factories.json"))
}

fn ids() -> Result<Ids> {
    match fs::read(ids_path()?) {
        Ok(raw) => serde_json::from_slice(&raw).context("the IDs for the cloud are unreadable"),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Ids::new()),
        Err(err) => Err(err.into()),
    }
}

/// What the state folder says of itself. The home folder keeps the ID and the lease of a factory
/// under a hash of that folder, so this leads to them after somebody renamed or moved it. Nothing
/// here opens anything: the tokens stay in the home folder.
#[derive(Default, Deserialize, Serialize)]
struct Place {
    folder: PathBuf,
    /// What the site or a lease calls this factory.
    names: BTreeSet<String>,
}

impl Place {
    fn load(state: &Path) -> Self {
        let raw = fs::read(state.join("place.json")).unwrap_or_default();
        serde_json::from_slice(&raw).unwrap_or_default()
    }

    /// Without it only a later move goes unnoticed, so nothing fails with it. A folder that is
    /// gone stays gone, also when a service of it still asks.
    fn save(&self, state: &Path) {
        let _ = fs::create_dir(state);
        let _ = save(&state.join("place.json"), self);
    }
}

/// Notes where a factory is that is known by this name.
fn stay(state: &Path, name: &str) {
    let mut place = Place::load(state);
    if place.names.insert(name.to_owned()) || place.folder != state {
        place.folder = state.to_owned();
        place.save(state);
    }
}

/// A folder that somebody renamed or moved is still the same factory, and what is kept here
/// about it comes along. A copy is another factory: what it was made from is still there.
fn follow(state: &Path) -> Result<()> {
    let mut place = Place::load(state);
    let was = std::mem::replace(&mut place.folder, state.to_owned());
    // Without a home folder nothing was kept.
    if was.as_os_str().is_empty() || was == state || !store::home().is_ok_and(|home| home.is_dir())
    {
        return Ok(());
    }
    let there = match was.canonicalize() {
        // It can lead here, by a link that was left behind, or because the disk takes large and
        // small letters for the same. And another project can be there by now.
        Ok(real) => real != state && Place::load(&real).folder == was,
        Err(err) => err.kind() != std::io::ErrorKind::NotFound,
    };
    if there {
        place.names.clear();
    } else {
        let _alone = store::wait(&ids_path()?.with_extension("lock"))?;
        let (mut ids, old) = (ids()?, folder(&was));
        // The folder can come from another computer, and this one had a factory of that path too.
        if ids.get(&old).is_some_and(|id| place.names.contains(id)) {
            let id = ids.remove(&old).unwrap_or_default();
            ids.insert(folder(state), id);
            keep_private(&ids_path()?, &ids)?;
        }
        let lease = Lease::kept(&was).ok().flatten();
        if lease.is_some_and(|lease| place.names.contains(&lease.factory)) {
            fs::rename(lease_path(&was)?, lease_path(state)?)?;
        }
    }
    place.save(state);
    Ok(())
}

fn factory_id(state: &Path) -> Result<String> {
    let id = id_here(state)?;
    stay(state, &id);
    Ok(id)
}

/// The ID under which somebody linked this factory here. Of one that nobody linked the site
/// hears nothing.
fn linked_id(state: &Path) -> Result<Option<String>> {
    let (ids, saved) = (ids()?, kept()?);
    let before = !saved.factory_id.is_empty() && ids.values().all(|id| *id != saved.factory_id);
    if before || ids.contains_key(&folder(state)) {
        return factory_id(state).map(Some);
    }
    Ok(None)
}

/// Two projects on one computer have a queue each. cloud.json has room for one ID, and an older
/// Spool reads only that, so it stays there and belongs to the folder that asked first.
fn id_here(state: &Path) -> Result<String> {
    let folder = folder(state);
    if let Some(id) = ids()?.get(&folder) {
        return Ok(id.clone());
    }
    let _alone = store::wait(&ids_path()?.with_extension("lock"))?;
    let (mut ids, mut saved) = (ids()?, kept()?);
    if let Some(id) = ids.get(&folder) {
        return Ok(id.clone());
    }
    let free = !saved.factory_id.is_empty() && ids.values().all(|id| *id != saved.factory_id);
    let id = if free {
        saved.factory_id.clone()
    } else {
        new_id()?
    };
    ids.insert(folder, id.clone());
    keep_private(&ids_path()?, &ids)?;
    if saved.factory_id.is_empty() {
        saved.factory_id = id.clone();
        keep(&saved)?;
    }
    Ok(id)
}

/// This folder is another factory from now on.
fn forget_id(state: &Path) -> Result<()> {
    let _alone = store::wait(&ids_path()?.with_extension("lock"))?;
    let (mut ids, mut saved) = (ids()?, kept()?);
    let old = ids.remove(&folder(state));
    keep_private(&ids_path()?, &ids)?;
    if old == Some(saved.factory_id) {
        saved.factory_id = String::new();
        keep(&saved)?;
    }
    Ok(())
}

fn folder(state: &Path) -> String {
    digest(state.as_os_str().as_encoded_bytes())[..12].to_owned()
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
data = None if req["body"] is None else json.dumps(req["body"], ensure_ascii=False).encode()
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
    let alone = matches!(options.action, Action::Standby { off: true, .. });
    follow(state)?;
    let said = act(pool, state, options)?;
    if alone {
        // No job waits for the other computer any more, also after a move without a lease.
        crate::queue::Queue::new(state).keep_all()?;
    }
    Ok(said)
}

fn act(pool: &Pool, state: &Path, options: Options) -> Result<Value> {
    match options.action {
        Action::Standby { off: true, .. } => off(state),
        Action::Standby { url, name, .. } => standby(state, url, name),
        Action::Login => login(),
        Action::Link => link(pool, state),
        Action::Unlink => unlink(state),
        Action::Logout => logout(state),
        Action::Status => status(state),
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
            // The ID stays the same after a logout, so the link does too.
            let mut saved = kept().unwrap_or_default();
            saved.token = token.to_owned();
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

/// What a signed-in computer asked for. The service says no with a word.
fn granted(answer: Value) -> Result<Value> {
    match answer["error"].as_str() {
        None => Ok(answer),
        Some("signed_out") => bail!(
            "Spool Cloud does not know this computer any more. Sign in again with spool cloud login"
        ),
        Some("still_kept") => bail!(
            "Spool Cloud cannot delete what it keeps of this factory just now, so nothing changed. \
             Try again in a minute"
        ),
        Some(error) => bail!("Spool Cloud refused that: {error}"),
    }
}

fn link(pool: &Pool, state: &Path) -> Result<Value> {
    let saved = load()?;
    let pool = hash(pool)?;
    let ask = || {
        let body = json!({"factory_id": factory_id(state)?, "pool_sha256": pool});
        call("POST", "/api/cloud/link", Some(&saved.token), Some(&body))
    };
    let mut known = linked_id(state)?.is_some();
    let mut answer = ask()?;
    if answer["error"] == "taken" {
        // Somebody linked it on this computer with another account, which keeps it.
        forget_id(state)?;
        known = false;
        answer = ask()?;
    }
    if !known && !answer["error"].is_null() {
        // An ID stands for a link, and there is none.
        forget_id(state)?;
    }
    let mut linked = without_token(granted(answer)?);
    linked["summary"] = json!(LINKED);
    Ok(linked)
}

/// Without the lease this computer works on its own. While the other one works on the same
/// queue, both would do the same jobs. Here is what the lease says, if it answers.
fn alone(lease: &Lease) -> Result<Option<Value>> {
    let Ok(book) = Line::default().say(lease, &json!({"op": "status"})) else {
        return Ok(None);
    };
    let at = |key: &str| book[key].as_u64().unwrap_or(0);
    let gone = at("at").saturating_sub(at("last_beat")) >= OFFLINE;
    if book["holder"] == HOSTS[1] && !gone {
        ensure!(
            lease.host != HOSTS[1],
            "this computer has the queue now, and the laptop does not have what it did. Say it again \
             once the laptop has the queue back, or {OFFLINE} seconds after `spool service stop` here"
        );
        bail!(
            "the other computer works on this queue now. Say it again once this one has it back. \
             spool service status shows who has it"
        );
    }
    Ok(Some(book))
}

fn unlink(state: &Path) -> Result<Value> {
    let saved = load()?;
    let Some(id) = linked_id(state)? else {
        return Ok(json!({"version": 1, "linked": false, "summary": NOT_LINKED}));
    };
    alone(&Lease::at_site(state, &saved.token, id.clone()))?;
    let body = json!({"factory_id": id});
    let answer = call("POST", "/api/cloud/unlink", Some(&saved.token), Some(&body))?;
    let linked = answer["error"] != "unlinked";
    if linked {
        granted(answer)?;
    }
    // Whatever comes next is a new factory for the site, and shares its queue with nobody.
    forget_id(state)?;
    Ok(json!({"version": 1, "linked": false, "summary": if linked {
        "Spool Cloud has nothing of this factory any more. This computer keeps all of it and works on."
    } else {
        NOT_LINKED
    }}))
}

fn logout(state: &Path) -> Result<Value> {
    let mut saved = load()?;
    // It ends for every factory on this computer.
    let mut all: BTreeSet<_> = ids()?.into_values().collect();
    all.insert(saved.factory_id.clone());
    for id in all.into_iter().filter(|id| !id.is_empty()) {
        alone(&Lease::at_site(state, &saved.token, id))?;
    }
    let answer = call(
        "POST",
        "/api/cloud/logout",
        Some(&saved.token),
        Some(&json!({})),
    )
    .context(
        "this computer is still signed in, because Spool Cloud does not answer. Try again, or \
         sign out everywhere on the page of your account",
    )?;
    // It can have ended there before, on the page of the account.
    if answer["error"] != "signed_out" {
        granted(answer)?;
    }
    saved.token.clear();
    keep(&saved)?;
    Ok(json!({"version": 1, "signed_in": false,
        "summary": "This computer is signed out. A factory that is linked stays in your account."}))
}

fn status(state: &Path) -> Result<Value> {
    let saved = load()?;
    let ask = |path: &str| call("GET", path, Some(&saved.token), None);
    // Without a name the service answers about any factory of this person.
    let mut answer = match linked_id(state)? {
        Some(id) => ask(&format!("/api/cloud/status?factory_id={id}"))?,
        None => json!({"error": "unlinked"}),
    };
    if answer["error"] == "unlinked" {
        let any = granted(ask("/api/cloud/status")?)?;
        // The rest is about another computer.
        answer = json!({"user": any["user"], "entitlement": any["entitlement"], "link": null, "lease": null});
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
    Ok(store::home()?.join(format!("lease-{}.json", folder(state))))
}

fn off(state: &Path) -> Result<Value> {
    let done = |summary: String| json!({"version": 1, "shared": false, "summary": summary});
    let path = lease_path(state)?;
    if !path.exists() {
        let nobody = "This computer shares its queue with no other one.";
        return Ok(done(nobody.into()));
    }
    let mut summary = String::from(
        "This computer goes on alone. Say the same on the other one, or both do the same jobs.",
    );
    if let Ok(Some(mut lease)) = Lease::kept(state) {
        // It works alone already once that was said here, and only has to tell the other one.
        let book = match lease.ended {
            true => Some(Value::Null),
            false => alone(&lease)?,
        };
        // The lease had what the standby did, and that goes with it.
        let last = book.as_ref().is_some_and(|book| book["holder"] == HOSTS[1]);
        // One of the two keeps the lease, and it ends for both.
        if let Some(host) = lease.ssh().map(str::to_owned) {
            // Who did not answer is not asked a second time, because that takes long.
            match book.and_then(|_| lease.forget().ok()) {
                Some(true) => {
                    summary =
                        format!("This computer goes on alone, and {host} leaves its queue alone.");
                    if last {
                        summary += " What that one did since it had the queue is only there. spool \
                                    peer --checkpoint writes that there for this computer.";
                    }
                }
                // Another computer has this place, and goes on with the lease.
                Some(false) => {}
                None => {
                    lease.ended = true;
                    keep_private(&path, &lease)?;
                    return Ok(done(format!(
                        "This computer goes on alone. {host} does not answer, so it does not know \
                         that yet. While spool service runs here, it hears of it within seconds \
                         once it is there. Start it only while this computer is awake, or both do \
                         the same jobs."
                    )));
                }
            }
        } else if lease.url == HERE && lease.forget()? {
            summary = String::from(
                "This computer shares its queue no more. The laptop starts nothing until you say \
                 spool cloud standby --off there, too. What this one has in its queue it still \
                 does: spool service stop queue ends that.",
            );
            if last {
                summary += " What it did since the laptop left is only here. spool peer \
                            --checkpoint writes that for the laptop.";
            }
        }
    }
    fs::remove_file(&path)?;
    Ok(done(summary))
}

fn standby(state: &Path, url: Option<String>, name: Option<String>) -> Result<Value> {
    let path = lease_path(state)?;
    let mut token = String::new();
    if let Some(host) = url.as_ref().and_then(|url| url.strip_prefix("ssh:")) {
        ssh_alias(host).context(
            "after ssh: comes the name of the other computer in ~/.ssh/config, such as ssh:desk",
        )?;
        ensure!(
            name.is_none(),
            "the lease is on {host} itself. Say there: spool cloud standby --for NAME"
        );
    } else if let Some(url) = &url {
        ensure!(
            url.starts_with("https://") || url.starts_with("http://127.0.0.1:"),
            "the lease needs an address that begins with https://, or ssh: and the name of the \
             other computer"
        );
        token = env::var("SPOOL_LEASE_TOKEN")
            .ok()
            .filter(|token| !token.is_empty())
            .context("put the token of the lease into SPOOL_LEASE_TOKEN for this one command")?;
    }
    let url = url.unwrap_or_else(|| HERE.into());
    let before = Lease::kept(state).ok().flatten();
    if let Some(before) = before
        .as_ref()
        .filter(|before| before.url != url && !before.ended)
        && let Some(host) = before.ssh()
    {
        bail!(
            "this computer shares its queue with {host}, which would go on with it. End that first: \
             spool cloud standby --off"
        );
    }
    let host = HOSTS[usize::from(name.is_some())].to_owned();
    let factory = match (name, &before) {
        (Some(name), _) => name,
        (None, Some(before)) if before.host == host => before.factory.clone(),
        _ => new_id()?,
    };
    kept::name_ok(&factory)?;
    let lease = Lease {
        url,
        token,
        factory,
        host,
        site: false,
        ended: false,
        computer: computer(state),
    };
    let status = json!({"op": "status"});
    if lease.url == HERE && kept::answer(&lease.factory, &status)["error"] == UNSHARED {
        bail!(
            "no laptop shares its queue with this computer under the name {}. On the laptop: \
             spool cloud standby ssh:HOST, with its name for this computer. Then say here what it \
             answers",
            lease.factory
        );
    }
    // Better to hear now that it is out of reach, or that its place is taken, than from the service later.
    let first = if lease.ssh().is_some() {
        "open"
    } else {
        "status"
    };
    let book = lease.ask(&lease.word(first))?;
    ensure!(
        book["at"].is_u64(),
        "the cloud lease runs an older program. Deploy it again"
    );
    keep_private(&path, &lease)?;
    if let Some(before) = before.filter(|old| old.url == HERE && old.factory != lease.factory) {
        let _ = before.forget();
    }
    let name = &lease.factory;
    let next = match (lease.ssh(), lease.host == HOSTS[0]) {
        (Some(host), _) => format!(
            "This computer comes first. On {host}, in the folder with the same pool: \
             spool cloud standby --for {name}"
        ),
        (None, true) => format!(
            "This computer comes first. On the second one, with the same pool and SPOOL_LEASE_TOKEN: \
             spool cloud standby {} --for {name}",
            lease.url
        ),
        (None, false) => "This computer goes on once the other one is quiet for 25 seconds.".into(),
    };
    Ok(json!({
        "version": 1, "shared": true, "name": name, "host": lease.host, "holder": book["holder"],
        "summary": format!("{next}\nKeep the queue going on both: spool service start queue work --all-in --live"),
    }))
}

/// The other computer knows now that this one goes on alone. Somebody can have shared the queue
/// anew meanwhile.
pub(crate) fn heard(state: &Path, lease: &Lease) -> Result<()> {
    if Lease::kept(state).ok().flatten().as_ref() == Some(lease) {
        fs::remove_file(lease_path(state)?)?;
    }
    Ok(())
}

impl Lease {
    /// What the variables say, or what was kept for this factory. Without either, one that is
    /// linked to an account has a lease at the site.
    pub(crate) fn load(state: &Path) -> Result<Option<Self>> {
        follow(state)?;
        let url = env::var("SPOOL_LEASE_URL").unwrap_or_default();
        let direct = !url.is_empty();
        if !direct && let Some(lease) = Self::kept(state)? {
            stay(state, &lease.factory);
            return Ok(Some(lease));
        }
        let saved = match load() {
            Err(_) if !direct => return Ok(None),
            saved => saved?,
        };
        let id = match direct {
            true => factory_id(state)?,
            false => match linked_id(state)? {
                Some(id) => id,
                None => return Ok(None),
            },
        };
        let mut lease = Self::at_site(state, &saved.token, id);
        if direct {
            lease.token = env::var("SPOOL_LEASE_TOKEN")
                .context("SPOOL_LEASE_TOKEN is needed to reach the cloud lease")?;
            (lease.url, lease.site) = (url, false);
        }
        Ok(Some(lease))
    }

    /// What `spool cloud standby` kept for this factory.
    fn kept(state: &Path) -> Result<Option<Self>> {
        // Without a home folder nothing was kept.
        let Ok(path) = lease_path(state) else {
            return Ok(None);
        };
        let raw = match fs::read(path) {
            Ok(raw) => raw,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        let mut lease: Self = serde_json::from_slice(&raw)
            .context("what is kept about the cloud lease is unreadable")?;
        lease.computer = computer(state);
        Ok(Some(lease))
    }

    fn at_site(state: &Path, token: &str, factory: String) -> Self {
        Self {
            url: origin(),
            token: token.to_owned(),
            factory,
            host: HOSTS[0].into(),
            site: true,
            ended: false,
            computer: computer(state),
        }
    }

    /// What a person hears while another computer is what this one wants to be.
    pub(crate) fn taken(&self) -> String {
        format!(
            "another computer is the {} of this queue, and two would do the same jobs. End the work \
             there with `spool service stop`, and this one can go on {OFFLINE} seconds later",
            self.host
        )
    }

    /// The same once somebody ended the lease.
    pub(crate) fn unshared(&self) -> String {
        match self.ssh() {
            Some(host) => format!("{host} shares this queue no more"),
            None => "the laptop goes on alone, so nothing starts here".into(),
        }
    }

    /// The other computer, if the lease is there.
    pub(crate) fn ssh(&self) -> Option<&str> {
        self.url.strip_prefix("ssh:")
    }

    /// Whether one of the two computers keeps it. Such a clock is less right than one in the cloud.
    pub(crate) fn at_home(&self) -> bool {
        self.url == HERE || self.ssh().is_some()
    }

    /// A question that says who asks.
    pub(crate) fn word(&self, op: &str) -> Value {
        json!({"op": op, "host": self.host, "computer": self.computer})
    }

    /// Ends a lease that one of the two computers keeps. It says no where another computer has the
    /// place of this one, because the lease goes on for that one.
    fn forget(&self) -> Result<bool> {
        let answer = Line::default().say(self, &self.word("forget"))?;
        match answer["error"].as_str() {
            None => Ok(true),
            Some(TAKEN) => Ok(false),
            Some(error) => bail!("{error}"),
        }
    }

    /// What the lease answers. A refusal is an error in its own words.
    pub(crate) fn ask(&self, action: &Value) -> Result<Value> {
        Line::default().ask(self, action)
    }
}

/// A connection to a lease that stays open, so a word every few seconds starts no program and
/// greets nobody anew.
#[derive(Default)]
pub(crate) struct Line(
    Option<(Child, BufReader<ChildStdout>)>,
    Option<over_ssh::Talk>,
);

impl Line {
    pub(crate) fn ask(&mut self, lease: &Lease, action: &Value) -> Result<Value> {
        let value = self.say(lease, action)?;
        match value.get("error").and_then(Value::as_str) {
            Some(UNSHARED) => bail!(lease.unshared()),
            Some("signed_out") if lease.site => {
                bail!("nobody is signed in any more. Sign in again with spool cloud login")
            }
            Some("signed_out") => bail!("the cloud lease does not take this token"),
            Some(TAKEN) => bail!(lease.taken()),
            Some("unavailable") => bail!("the cloud has no lease now"),
            Some("lease_timeout") => bail!("the cloud lease did not answer"),
            Some("slow_down") => bail!(
                "Spool Cloud gets too many questions from this account. It answers again in a minute"
            ),
            Some("unlinked") => bail!("this factory is not linked yet. Say spool cloud link"),
            Some(error) => bail!("{error}"),
            None if value.is_object() => Ok(value),
            None => bail!("the cloud lease gave a broken answer"),
        }
    }

    /// The answer as it came, also a refusal.
    fn say(&mut self, lease: &Lease, action: &Value) -> Result<Value> {
        if lease.url == HERE {
            return Ok(kept::answer(&lease.factory, action));
        }
        if let Some(host) = lease.ssh() {
            return over_ssh::ask(&mut self.1, host, &lease.factory, action);
        }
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
        Ok(value)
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
            line.request("POST", url.path, json.dumps(asked["body"], ensure_ascii=False).encode(), head)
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

/// One question to the lease that this computer shares, if it does. No token is ever printed.
pub fn post_lease(state: &Path, action: Value) -> Result<Option<Value>> {
    let lease = Lease::load(state)?.filter(|lease| !lease.ended);
    lease.map(|lease| lease.ask(&action)).transpose()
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

    /// The site takes 4.5 MB at once. With an escape for each letter that is not in English, 2 MB
    /// of a job in Russian were more than that.
    #[test]
    fn letters_of_every_language_go_as_they_are() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/any", listener.local_addr().unwrap());
        let service = thread::spawn(move || {
            let mut heard = vec![];
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut asked = BufReader::new(stream.try_clone().unwrap());
                let (mut line, mut long) = (String::new(), 0);
                while asked.read_line(&mut line).unwrap() > 2 {
                    let line = std::mem::take(&mut line).to_ascii_lowercase();
                    if let Some(size) = line.strip_prefix("content-length: ") {
                        long = size.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; long];
                asked.read_exact(&mut body).unwrap();
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{{}}").unwrap();
                heard.push(String::from_utf8(body).unwrap());
            }
            heard
        });
        let body = json!({"part": "Проверить отчёт. 帳票の日付"});
        https("POST", &url, None, Some(&body)).unwrap();
        // The one that stays open is the same program, but for the certificate.
        let script = LINE.replace("HTTPSConnection", "HTTPConnection");
        let asked = json!({"url": url, "token": "made-up", "body": body}).to_string() + "\n";
        let child = transport::isolated_python(&script).unwrap();
        let out = transport::run(child, asked.as_bytes(), 10_000, 1000).unwrap();
        assert!(out.success);
        for heard in service.join().unwrap() {
            assert!(heard.contains("Проверить отчёт. 帳票の日付"), "{heard}");
        }
    }
}
