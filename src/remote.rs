//! Watch and steer a factory from a phone.
//!
//! The server listens on this computer only. A private network that the
//! operator already trusts, such as Tailscale, carries it to the phone. Each
//! phone pairs once with a short-lived code and can be revoked at any time.
//! What a phone may do is a fixed list. It never sets permissions, spending or
//! commands: a shift it starts uses the flags given to `spool remote serve`.
mod chat;
mod http;
mod mates;
mod push;

use crate::{
    Permissions, activity, compute, factories, fleet, inbox, lead, overview,
    queue::{self, improve},
    show::{self, pick},
    spec::{self, Pool, identifier},
    store::{Ledger, held, lock, now, run_dir, save},
    transport,
};
use anyhow::{Context, Result, bail, ensure};
use http::{Reply, Request};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, ErrorKind, IsTerminal, Read, Write},
    net::{Ipv4Addr, TcpListener},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const PORT: u16 = 8470;
const MAX_DEVICES: usize = 16;
const MAX_CONNECTIONS: usize = 32;
const PAIR_SECONDS: u64 = 600;
const PAIR_ATTEMPTS: u8 = 5;
// No 0, 1, I, L, O or U. A code may be typed from a screen.
const ALPHABET: &[u8; 30] = b"23456789ABCDEFGHJKMNPQRSTVWXYZ";
/// So many jobs a phone lists at most.
const LISTED: usize = queue::LAST;
const FRESH: Duration = Duration::from_millis(900);
/// How long somebody far away waits for what their answer does. It goes on after that.
const SOON: Duration = Duration::from_secs(5);
type Coming = mpsc::Receiver<Result<Value>>;
/// The improvement loop the app shows, and `spool improve` runs by default.
const LOOP: &str = "main";

#[derive(clap::Subcommand)]
pub enum Action {
    /// Serve the phone page on this computer until stopped.
    Serve(Serve),
    /// Create a one-time code and link for one phone.
    Pair {
        /// The private https address your phone uses. Tailscale's is found for you.
        #[arg(long)]
        url: Option<String>,
        #[arg(long, default_value_t = PORT)]
        port: u16,
    },
    /// Let your own Tailscale devices reach the phone page. Nothing is public.
    Connect {
        /// Take the page off the private network again.
        #[arg(long)]
        off: bool,
        #[arg(long, default_value_t = PORT)]
        port: u16,
    },
    /// Reach the leader from Telegram, Discord, Slack or email.
    Chat {
        #[command(subcommand)]
        command: chat::Action,
    },
    /// List paired phones and linked chats.
    Devices,
    /// Remove a phone. It loses access at once.
    Revoke {
        #[arg(required_unless_present = "all")]
        id: Option<String>,
        #[arg(long, conflicts_with = "id")]
        all: bool,
    },
}

#[derive(clap::Args)]
pub struct Serve {
    #[arg(long, default_value_t = PORT)]
    port: u16,
    /// Let a paired phone start a shift with the permissions given here.
    #[arg(long)]
    start: bool,
    /// How many jobs agents work on at once in a shift started from a phone, by default as
    /// many as the pool has places.
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..))]
    jobs: Option<u8>,
    /// Longest shift a phone may start.
    #[arg(long, default_value_t = 8, value_parser = clap::value_parser!(u8).range(1..=24))]
    max_hours: u8,
    /// Let a paired phone message the leader. Workers in order of preference.
    #[arg(long, value_delimiter = ',', value_name = "WORKERS")]
    leader: Vec<String>,
    /// For a parent that reviewed the pool. Start nothing once that changed,
    /// and stop when stdin closes.
    #[arg(long, hide = true)]
    attached: bool,
    /// For the app. Only the pool that a person allowed in there is acted on from away. While
    /// another version waits for their yes, a phone can watch, write notes and pause.
    #[arg(long, hide = true, value_name = "FILE")]
    allowed_pool: Option<PathBuf>,
    /// Stand-in for the chat adapter, for tests.
    #[arg(long, hide = true)]
    chat_adapter: Option<PathBuf>,
    /// Stand-in for the push adapter, for tests.
    #[arg(long, hide = true)]
    push_adapter: Option<PathBuf>,
    #[command(flatten)]
    permissions: Permissions,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Device {
    id: String,
    name: String,
    /// Who paired this: the private network's name for them, or a chat
    /// service and the ID it verified.
    login: Option<String>,
    /// Where a linked chat gets its replies. A phone has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    chat: Option<String>,
    /// A linked chat that asked for answers only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    muted: bool,
    /// Where this phone's browser takes a push, once the person wants one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    push: Option<String>,
    token_sha256: String,
    paired_at: u64,
    seen_at: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pairing {
    code_sha256: String,
    expires_at: u64,
    attempts: u8,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Book {
    version: u8,
    /// The only outside name the server answers to.
    host: Option<String>,
    pairing: Option<Pairing>,
    devices: Vec<Device>,
}

fn load(state: &Path) -> Result<Book> {
    let path = state.join("remote.json");
    if !path.try_exists()? {
        return Ok(Book {
            version: 1,
            ..Default::default()
        });
    }
    let book: Book = spec::read(&path)?;
    ensure!(book.version == 1, "unsupported remote record");
    Ok(book)
}

fn edit<T>(state: &Path, f: impl FnOnce(&mut Book) -> Result<T>) -> Result<T> {
    fs::create_dir_all(state)?;
    // A phone and a terminal can edit at once. Each holds this for a moment.
    let end = Instant::now() + Duration::from_secs(2);
    let _lock = loop {
        match lock(&state.join("remote.lock")) {
            Ok(held) => break held,
            Err(err) if Instant::now() >= end => return Err(err),
            Err(_) => thread::sleep(Duration::from_millis(10)),
        }
    };
    let mut book = load(state)?;
    let result = f(&mut book)?;
    save(&state.join("remote.json"), &book)?;
    Ok(result)
}

fn digest(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

fn secret() -> Result<String> {
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw).map_err(|_| anyhow::anyhow!("no secure random source"))?;
    Ok(raw.iter().map(|b| format!("{b:02x}")).collect())
}

fn code() -> Result<String> {
    let mut code = String::new();
    while code.len() < 8 {
        let mut raw = [0u8; 16];
        getrandom::fill(&mut raw).map_err(|_| anyhow::anyhow!("no secure random source"))?;
        // 240 is a multiple of 30, so every letter stays equally likely.
        for b in raw.into_iter().filter(|b| *b < 240) {
            if code.len() < 8 {
                code.push(ALPHABET[usize::from(b) % ALPHABET.len()].into());
            }
        }
    }
    Ok(code)
}

/// Accept the code however it was typed.
fn tidy(code: &str) -> String {
    code.chars()
        .filter(|c| !matches!(c, ' ' | '-'))
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// `https://name[:port]` as the Host header would carry it.
fn outside(url: &str) -> Result<String> {
    let host = url
        .strip_prefix("https://")
        .context("the phone address must start with https://")?
        .trim_end_matches('/')
        .to_ascii_lowercase();
    let host = host
        .strip_suffix(":443")
        .unwrap_or(host.as_str())
        .to_owned();
    ensure!(
        !host.is_empty()
            && host.len() <= 253
            && host.contains('.')
            && host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':')),
        "use only the address, such as https://mac.example.ts.net"
    );
    Ok(host)
}

/// A name on somebody's private Tailscale network, on any port.
fn on_tailnet(host: &str) -> bool {
    let name = host.split_once(':').map_or(host, |(name, _)| name);
    name.trim_end_matches('.').ends_with(".ts.net")
}

const TAILSCALE: [&str; 2] = [
    "tailscale",
    "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
];

/// The account's own home directory, even when HOME points elsewhere.
/// macOS terminates the sandboxed Tailscale app when given another HOME.
#[cfg(unix)]
fn account_home() -> Option<String> {
    let out = Command::new("/bin/sh")
        .args(["-c", "u=$(id -un) && eval \"h=~$u\" && printf %s \"$h\""])
        .output()
        .ok()?;
    let home = String::from_utf8(out.stdout).ok()?;
    (out.status.success() && Path::new(&home).is_absolute()).then_some(home)
}

#[cfg(not(unix))]
fn account_home() -> Option<String> {
    None
}

fn tailscale_command(program: &str, args: &[&str]) -> Command {
    let mut command = Command::new(program);
    command.args(args);
    if let Some(home) = account_home() {
        command.env("HOME", home);
    }
    command
}

/// The first installed program that answers, with its answer.
fn tailscale(args: &[&str]) -> Option<(&'static str, Value)> {
    TAILSCALE.into_iter().find_map(|program| {
        let command = tailscale_command(program, args);
        let out = transport::run(command, b"", 5_000, 4 << 20).ok()?;
        Some((program, transport::object(&out.stdout)?))
    })
}

/// What to do first where Tailscale gives no answer. The app looks for its first two words.
fn first() -> &'static str {
    let there = |program: &&str| {
        let mut command = tailscale_command(program, &["version"]);
        let quiet = command.stdin(Stdio::null()).stdout(Stdio::null());
        quiet.stderr(Stdio::null()).status().is_ok()
    };
    if TAILSCALE.iter().any(there) {
        "Start Tailscale and sign in first"
    } else {
        "Start Tailscale first. It is not on this computer yet, and https://tailscale.com/download has it"
    }
}

fn private_name() -> Option<String> {
    let (_, found) = tailscale(&["status", "--json"])?;
    let name = found["Self"]["DNSName"].as_str()?;
    outside(&format!("https://{}", name.trim_end_matches('.'))).ok()
}

/// What Tailscale does with the bare private address, if anything.
struct Front {
    program: &'static str,
    proxy: Option<String>,
    public: bool,
}

impl Front {
    fn leads_to(&self, port: u16) -> bool {
        self.proxy.as_ref().is_some_and(|proxy| {
            let proxy = proxy.trim_end_matches('/');
            proxy == format!("http://127.0.0.1:{port}")
                || proxy == format!("http://localhost:{port}")
        })
    }
}

fn front(host: &str) -> Option<Front> {
    let (program, config) = tailscale(&["serve", "status", "--json"])?;
    let key = format!("{host}:443");
    let named = |map: &Value| {
        let map = map.as_object()?;
        map.iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(&key))
            .map(|(_, v)| v.clone())
    };
    let root = named(&config["Web"]).map(|web| web["Handlers"]["/"].clone());
    Some(Front {
        program,
        proxy: root
            .filter(|root| !root.is_null())
            .map(|root| root["Proxy"].as_str().unwrap_or("other").to_owned()),
        public: named(&config["AllowFunnel"]) == Some(json!(true)),
    })
}

/// Run a serve change, but stop at once if Tailscale asks for its one-time
/// approval, which only the network's owner can give on Tailscale's own page.
fn change(program: &str, args: &[&str]) -> Result<Option<String>> {
    let mut child = tailscale_command(program, args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("could not run Tailscale")?;
    let stdout = child.stdout.take().context("missing Tailscale output")?;
    let (send, found) = mpsc::channel();
    thread::spawn(move || {
        let approve = BufReader::new(stdout.take(64 * 1024))
            .lines()
            .map_while(Result::ok)
            .find_map(|line| {
                let line = line.trim();
                (line.starts_with("https://login.tailscale.com/")
                    && line.len() <= 512
                    && line.bytes().all(|b| b.is_ascii_graphic()))
                .then(|| line.to_owned())
            });
        let _ = send.send(approve);
    });
    match found.recv_timeout(Duration::from_secs(20)) {
        Ok(None) => {
            ensure!(
                child.wait()?.success(),
                "Tailscale refused the change. Open it and check that you are signed in"
            );
            Ok(None)
        }
        other => {
            // It may be waiting for the approval. Asking again later is free.
            let _ = child.kill();
            let _ = child.wait();
            other.map_err(|_| anyhow::anyhow!("Tailscale did not answer. Open it and try again"))
        }
    }
}

fn connect(off: bool, port: u16) -> Result<Value> {
    let host = private_name().with_context(first)?;
    let before = front(&host).with_context(first)?;
    let mine = before.leads_to(port);
    let mut approve = None;
    if off {
        if mine {
            // Only this one address. Anything else served here is not ours.
            change(
                before.program,
                &["serve", "--https=443", "--set-path=/", "off"],
            )?;
        }
    } else {
        ensure!(
            !before.public,
            "Tailscale Funnel makes https://{host} public. Turn Funnel off for it first"
        );
        // Serving over it would silently replace whatever the operator put there.
        ensure!(
            mine || before.proxy.is_none(),
            "Tailscale already serves something else at https://{host}"
        );
        if !mine {
            let port = port.to_string();
            approve = change(before.program, &["serve", "--bg", &port])?;
        }
    }
    let connected = front(&host).is_some_and(|f| f.leads_to(port));
    ensure!(
        connected != off || approve.is_some(),
        "Tailscale did not keep the change"
    );
    Ok(json!({"version":1, "address":format!("https://{host}"),
        "connected":connected, "approve":approve}))
}

/// Open one short-lived code. A new code replaces the last one, so only one
/// can ever be open.
fn invite(state: &Path, host: Option<&String>) -> Result<(String, u64)> {
    let code = code()?;
    let expires_at = now() + PAIR_SECONDS;
    edit(state, |book| {
        ensure!(
            book.devices.len() < MAX_DEVICES,
            "remove a phone or chat before adding another"
        );
        if let Some(host) = host {
            book.host = Some(host.clone());
        }
        book.pairing = Some(Pairing {
            code_sha256: digest(&code),
            expires_at,
            attempts: PAIR_ATTEMPTS,
        });
        Ok(())
    })?;
    Ok((code, expires_at))
}

fn spaced(code: &str) -> String {
    format!("{}-{}", &code[..4], &code[4..])
}

fn picture(link: &str) -> Result<Vec<String>> {
    let qr = qrcodegen::QrCode::encode_text(link, qrcodegen::QrCodeEcc::Medium)
        .map_err(|_| anyhow::anyhow!("address too long for a QR code"))?;
    Ok((0..qr.size())
        .map(|y| {
            (0..qr.size())
                .map(|x| if qr.get_module(x, y) { '1' } else { '0' })
                .collect()
        })
        .collect())
}

fn pair(state: &Path, url: Option<&str>, port: u16) -> Result<Value> {
    let saved = load(state)?.host;
    let host = match url {
        Some(url) => outside(url)?,
        None => private_name()
            .or(saved)
            .with_context(|| format!("{}. Or pass your own private address with --url", first()))?,
    };
    let (code, expires_at) = invite(state, Some(&host))?;
    // The code follows '#', which browsers never send to a server or a proxy.
    let link = format!("https://{host}/#pair={code}");
    let rows = picture(&link)?;
    let private = on_tailnet(&host);
    let reachable = private.then(|| front(&host).is_some_and(|f| f.leads_to(port)));
    if std::io::stderr().is_terminal() {
        eprintln!("{}\n{link}", blocks(&rows));
    }
    Ok(json!({
        "version":1, "link":link, "address":format!("https://{host}"),
        "code":spaced(&code), "expires_at":expires_at, "qr":rows,
        "serving":serving(state), "reachable":reachable,
        // Changing the operator's network is theirs to do, once.
        "connect":(reachable == Some(false)).then(|| if port == PORT {
            "spool remote connect".to_owned()
        } else {
            format!("spool remote connect --port {port}")
        }),
    }))
}

/// A person has seen the picture. Its rows are for programs.
pub fn text(report: &Value) -> String {
    let mut report = report.clone();
    report.as_object_mut().map(|all| all.remove("qr"));
    show::text(&report)
}

/// Two QR rows per line of text, dark on light whatever the terminal's theme.
fn blocks(rows: &[String]) -> String {
    let width = rows.len() + 4;
    let dark = |x: usize, y: usize| {
        x >= 2
            && y >= 2
            && rows
                .get(y - 2)
                .and_then(|row| row.as_bytes().get(x - 2))
                .is_some_and(|b| *b == b'1')
    };
    (0..width)
        .step_by(2)
        .map(|y| {
            let line: String = (0..width)
                .map(|x| match (dark(x, y), dark(x, y + 1)) {
                    (true, true) => '█',
                    (true, false) => '▀',
                    (false, true) => '▄',
                    _ => ' ',
                })
                .collect();
            format!("\x1b[30;107m{line}\x1b[0m\n")
        })
        .collect()
}

fn serving(state: &Path) -> bool {
    held(&state.join("remote-serve.lock"))
}

fn devices(state: &Path) -> Result<Value> {
    let book = load(state)?;
    let rows: Vec<_> = book
        .devices
        .iter()
        .map(|d| {
            json!({"id":d.id, "name":d.name, "login":d.login, "chat":d.chat.is_some(),
                "paired_at":d.paired_at, "seen_at":d.seen_at})
        })
        .collect();
    let pairing = book
        .pairing
        .filter(|p| p.expires_at > now() && p.attempts > 0);
    let more = rows.is_empty().then_some("spool remote pair");
    Ok(json!({
        "version":1, "serving":serving(state), "devices":rows, "more":more,
        "address":book.host.map(|h| format!("https://{h}")),
        "pairing_expires_at":pairing.map(|p| p.expires_at),
    }))
}

pub fn run(action: Action, state: &Path, pool: &Path) -> Result<Value> {
    match action {
        Action::Serve(options) => serve(options, state, pool),
        Action::Pair { url, port } => pair(state, url.as_deref(), port),
        Action::Connect { off, port } => connect(off, port),
        Action::Chat { command } => chat::run(command, state),
        Action::Devices => devices(state),
        Action::Revoke { id, all } => {
            edit(state, |book| {
                let before = book.devices.len();
                book.devices.retain(|d| !all && id.as_ref() != Some(&d.id));
                ensure!(all || book.devices.len() < before, "no phone has that ID");
                if all {
                    // An unused code would let the next phone in.
                    book.pairing = None;
                }
                Ok(())
            })?;
            devices(state)
        }
    }
}

struct Question {
    id: String,
    message: String,
    at: u64,
    /// It has its answer.
    over: bool,
}

struct Server {
    options: Serve,
    state: PathBuf,
    pool: PathBuf,
    /// The pool as a parent reviewed it that keeps no answers. In a terminal nobody has to.
    reviewed: Option<String>,
    cache: Mutex<Option<(Instant, Vec<u8>)>>,
    /// Whoever starts one now.
    shift: Mutex<()>,
    /// The last message to the leader that came from away.
    asking: Mutex<Option<Question>>,
    /// The chat services that are connected now.
    lines: chat::Lines,
    /// What a number means in each chat, by the device.
    numbers: Mutex<chat::Numbers>,
    /// What each chat knows of the finished work.
    told: Mutex<BTreeMap<String, chat::Told>>,
    open: AtomicUsize,
    /// The name that a page tells this factory from another one by, which the same address
    /// can lead to later.
    factory: String,
    /// The phone that came last. If the reply gets lost, it asks once more with the same words.
    joined: Mutex<Option<Joined>>,
}

struct Joined {
    /// The code, and what only that page knows.
    asked: String,
    at: Instant,
    reply: Value,
}

struct Slot(Arc<Server>);
impl Drop for Slot {
    fn drop(&mut self) {
        self.0.open.fetch_sub(1, Ordering::AcqRel);
    }
}

/// The workers a pool has, as a sentence for whoever named another one.
fn workers(pool: &Pool) -> String {
    let names: Vec<_> = pool.resources.keys().map(String::as_str).collect();
    match names.split_last() {
        None => "It has no workers".into(),
        Some((last, [])) => format!("Its only worker is {last}"),
        Some((last, rest)) => format!("Its workers are {} and {last}", rest.join(", ")),
    }
}

/// Drawn once. It says nothing about the factory, because everybody who can reach it reads it.
fn named(state: &Path) -> Result<String> {
    let path = state.join("remote-name");
    let known = fs::read_to_string(&path).unwrap_or_default();
    if known.len() == 16 && known.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(known);
    }
    let new = secret()?[..16].to_owned();
    fs::write(&path, &new)?;
    Ok(new)
}

fn serve(options: Serve, state: &Path, pool: &Path) -> Result<Value> {
    let raw = fs::read(pool).with_context(|| format!("read {}", pool.display()))?;
    let config: Pool = spec::parse(pool, &raw)?;
    config.validate()?;
    let answer = options.allowed_pool.as_deref();
    let allowed = answer.is_none_or(|answer| queue::app_allows(answer, pool, &raw).is_ok());
    // The version that somebody chose the leader in can have had other workers.
    for id in options.leader.iter().filter(|_| allowed) {
        ensure!(
            config.resources.contains_key(id),
            "--leader names {id}, which is not a worker in this pool. {}",
            workers(&config)
        );
    }
    fs::create_dir_all(state)?;
    let _one = lock(&state.join("remote-serve.lock")).context("already serving this factory")?;
    // Loopback only. Reaching it from anywhere else takes a private network
    // that the operator set up themself.
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, options.port)).map_err(|err| {
        let why = match err.kind() {
            ErrorKind::AddrInUse => "is in use",
            _ => "could not be opened",
        };
        anyhow::Error::new(err).context(format!(
            "port {} {why}. Pass another --port, and the same one to pair and connect",
            options.port
        ))
    })?;
    let port = listener.local_addr()?.port();
    let attached = options.attached;
    let pinned = attached && options.allowed_pool.is_none();
    let server = Arc::new(Server {
        options: Serve { port, ..options },
        state: state.to_owned(),
        pool: pool.canonicalize()?,
        reviewed: pinned.then(|| spec::hash(&config)).transpose()?,
        cache: Mutex::new(None),
        shift: Mutex::new(()),
        asking: Mutex::new(None),
        lines: Default::default(),
        numbers: Mutex::new(chat::numbers(state)),
        told: Mutex::new(chat::told(state)),
        open: AtomicUsize::new(0),
        factory: named(state)?,
        joined: Mutex::new(None),
    });
    println!(
        "{}",
        json!({"version":1, "event":"listening", "address":format!("http://127.0.0.1:{port}")})
    );
    std::io::stdout().flush()?;
    chat::watch(&server);
    push::watch(&server);
    if attached {
        crate::transport::apart(|| {
            let mut rest = Vec::new();
            let _ = std::io::stdin().read_to_end(&mut rest);
            // Every write is atomic, so there is nothing to finish. A shift
            // started here is its own process and ends on its own schedule.
            let _ = crate::io_counts::finish();
            std::process::exit(0);
        });
    }
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        let slot = Slot(server.clone());
        if server.open.fetch_add(1, Ordering::AcqRel) >= MAX_CONNECTIONS {
            // This is the thread that accepts everyone, so it never waits for
            // one slow reader. A reply this short fits an empty buffer.
            let _ = stream.set_nonblocking(true);
            http::write(&mut stream, &fail(503, "Too many connections"));
            continue;
        }
        crate::transport::apart(move || {
            let reply = match http::read(&mut stream) {
                Ok(request) => slot.0.handle(&request),
                Err(Some(408)) => fail(408, "The request took too long to arrive"),
                Err(Some(status)) => fail(status, "Request refused"),
                Err(None) => return,
            };
            http::write(&mut stream, &reply);
        });
    }
    Ok(Value::Null)
}

fn fail(status: u16, message: &str) -> Reply {
    Reply {
        status,
        kind: "application/json",
        body: json!({"error":message}).to_string().into_bytes(),
    }
}
fn good(value: &Value) -> Reply {
    Reply {
        status: 200,
        kind: "application/json",
        body: value.to_string().into_bytes(),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PairBody {
    code: String,
    name: String,
    attempt: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoteBody {
    id: String,
    text: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct QueueBody {
    action: String,
    id: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InboxBody {
    id: String,
    /// The name of an answer, or words instead of one.
    answer: Option<String>,
    text: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AlwaysBody {
    kind: String,
    on: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImproveBody {
    paused: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartBody {
    hours: u8,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LeaderBody {
    message: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StepBody {
    turn: String,
    step: usize,
    #[serde(default)]
    undo: bool,
}

fn body<T: serde::de::DeserializeOwned>(request: &Request) -> Result<T> {
    transport::object(&request.body).context("Invalid request")
}

/// Only Spool's own words. Those of a check can name private files.
fn stills(events: &Value) -> Vec<Value> {
    let row = |event: &Value| {
        let mut row = pick(event, &["id", "kind", "since", "what"]);
        let says = |key: &str| event[key].as_str().unwrap_or_default();
        row["says"] = json!(format!(
            "{}: {}. {}",
            says("what"),
            says("why"),
            says("does")
        ));
        row
    };
    events.as_array().into_iter().flatten().map(row).collect()
}

impl Server {
    fn handle(&self, request: &Request) -> Reply {
        let book = match load(&self.state) {
            Ok(book) => book,
            Err(_) => return fail(503, "Spool’s phone record is unreadable"),
        };
        if let Err(reply) = self.admit(request, &book) {
            return reply;
        }
        if !request.post
            && let Some(reply) = asset(&request.path)
        {
            return reply;
        }
        if request.post && request.path == "/api/pair" {
            return match self.join(request) {
                Ok(value) => good(&value),
                Err(err) => fail(403, &err.to_string()),
            };
        }
        let Some(device) = known(request, &book) else {
            let why = json!({"error":"Pair this phone again", "factory":self.factory});
            return Reply {
                body: why.to_string().into_bytes(),
                ..fail(401, "")
            };
        };
        let _ = self.seen(&device);
        let result = match (request.post, request.path.as_str()) {
            (false, "/api/state") => {
                return self.snapshot().map_or_else(
                    |err| fail(503, &short(&err)),
                    |body| Reply {
                        status: 200,
                        kind: "application/json",
                        body,
                    },
                );
            }
            (false, "/api/leader") => self.leader(),
            (false, "/api/tell") => self.told(&device),
            (false, "/api/notice") => self.notice(),
            (false, "/api/cost") => self.cost().map(|words| json!({"words":words})),
            (false, "/api/companion") => self.companion(),
            (false, path) => match path.strip_prefix("/api/jobs/") {
                Some(id) => self.job(id),
                None => return fail(404, "Not found"),
            },
            (true, "/api/note") => {
                body(request).and_then(|NoteBody { id, text }| self.note(id, text, &device))
            }
            (true, "/api/queue") => body(request)
                .and_then(|QueueBody { action, id }| self.control(&action, id, &device)),
            (true, "/api/inbox") => body(request).and_then(|InboxBody { id, answer, text }| {
                let said = answer.map(inbox::Said::Answer);
                let said = said.or(text.map(inbox::Said::Words));
                self.settle(&id, said.context("Choose an answer")?, &device)
            }),
            (true, "/api/always") => {
                body(request).and_then(|AlwaysBody { kind, on }| self.always(&kind, on, &device))
            }
            (true, "/api/tell") => body(request).and_then(|body| self.tell_me(body, &device)),
            (true, "/api/improve") => {
                body(request).and_then(|ImproveBody { paused }| self.improve(paused, &device))
            }
            (true, "/api/start") => {
                body(request).and_then(|StartBody { hours }| self.start(hours, &device))
            }
            (true, "/api/leader") => body(request)
                .and_then(|LeaderBody { message }| Ok(json!({"id":self.ask(message, &device)?}))),
            (true, "/api/step") => body(request)
                .and_then(|StepBody { turn, step, undo }| self.step(&turn, step, undo, &device)),
            (true, "/api/leave") => edit(&self.state, |book| {
                book.devices.retain(|d| d.id != device.id);
                Ok(json!({"left":true}))
            }),
            _ => return fail(404, "Not found"),
        };
        if request.post {
            // The next read should show what this one changed.
            *self.cache.lock().expect("remote cache") = None;
        }
        result.map_or_else(|err| fail(409, &short(&err)), |value| good(&value))
    }

    /// Refuse other websites, renamed hosts and public tunnels before reading
    /// anything else.
    fn admit(&self, request: &Request, book: &Book) -> std::result::Result<(), Reply> {
        let port = self.options.port;
        let local = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
        let scheme = if local.contains(&request.host) {
            if request.forwarded || request.login.is_some() {
                return Err(fail(403, "Unexpected proxy"));
            }
            "http"
        } else if book.host.as_ref() == Some(&request.host) {
            // Tailscale names the caller inside the network, and never does
            // for its public Funnel. No name means the internet.
            if on_tailnet(&request.host) && request.login.is_none() {
                return Err(fail(403, "Open Spool from your private network"));
            }
            "https"
        } else {
            return Err(fail(403, "Unknown address"));
        };
        match &request.origin {
            Some(origin) if *origin != format!("{scheme}://{}", request.host) => {
                Err(fail(403, "Another website cannot use Spool"))
            }
            None if request.post => Err(fail(403, "Missing origin")),
            _ => Ok(()),
        }
    }

    fn join(&self, request: &Request) -> Result<Value> {
        let PairBody {
            code,
            name,
            attempt,
        } = body(request)?;
        let name = name.trim();
        ensure!(
            !name.is_empty() && name.chars().count() <= 40 && !name.chars().any(char::is_control),
            "Give this phone a short name"
        );
        // One at a time, so that a page which asks twice at once gets the same answer.
        let mut last = self.joined.lock().expect("remote pairing");
        let asked = attempt.filter(|own| (32..=64).contains(&own.len()));
        let asked = asked.map(|own| digest(&format!("{} {own}", tidy(&code))));
        let again = |last: &&Joined| {
            Some(&last.asked) == asked.as_ref() && last.at.elapsed() < Duration::from_secs(600)
        };
        if let Some(last) = last.as_ref().filter(again) {
            return Ok(last.reply.clone());
        }
        let (token, device) = self.accept(&code, name, request.login.clone(), None)?;
        let reply = json!({"token":token, "id":device.id, "factory":self.factory});
        *last = asked.map(|asked| Joined {
            asked,
            at: Instant::now(),
            reply: reply.clone(),
        });
        Ok(reply)
    }

    /// Trade a code for lasting access. The only way in, for phones and chats.
    fn accept(
        &self,
        code: &str,
        name: &str,
        login: Option<String>,
        chat: Option<String>,
    ) -> Result<(String, Device)> {
        let token = secret()?;
        let device = Device {
            id: secret()?[..12].to_owned(),
            name: name.into(),
            login,
            chat,
            muted: false,
            push: None,
            token_sha256: digest(&token),
            paired_at: now(),
            seen_at: now(),
        };
        let joined = edit(&self.state, |book| {
            let Some(open) = &mut book.pairing else {
                return Ok(false);
            };
            if open.expires_at <= now() || open.attempts == 0 {
                book.pairing = None;
                return Ok(false);
            }
            if digest(&tidy(code)) != open.code_sha256 {
                // Saved before the reply, so guesses cannot be raced.
                open.attempts -= 1;
                if open.attempts == 0 {
                    book.pairing = None;
                }
                return Ok(false);
            }
            ensure!(
                book.devices.len() < MAX_DEVICES,
                "Too many phones and chats"
            );
            book.pairing = None;
            book.devices.push(device.clone());
            Ok(true)
        })?;
        ensure!(joined, "That code is wrong or no longer valid");
        self.log(&device.id, "paired", None);
        Ok((token, device))
    }

    fn seen(&self, device: &Device) -> Result<()> {
        let at = now();
        if at < device.seen_at + 60 {
            return Ok(());
        }
        edit(&self.state, |book| {
            if let Some(d) = book.devices.iter_mut().find(|d| d.id == device.id) {
                d.seen_at = at;
            }
            Ok(())
        })
    }

    /// What was done and by which phone. Never what was written.
    fn log(&self, device: &str, action: &str, job: Option<&str>) {
        let row = json!({"at":now(), "device":device, "action":action, "job":job});
        if let Ok(mut file) = fs::File::options()
            .create(true)
            .append(true)
            .open(self.state.join("remote.log"))
        {
            // In one write, because another phone can do something at this moment.
            let _ = file.write_all(format!("{row}\n").as_bytes());
        }
    }

    fn queue(&self, command: queue::Command) -> Result<Value> {
        queue::run(command, &self.state, &self.pool)
    }

    fn snapshot(&self) -> Result<Vec<u8>> {
        // Several phones, or one that polls quickly, share a reading.
        let mut cache = self.cache.lock().expect("remote cache");
        if let Some((at, body)) = &*cache
            && at.elapsed() < FRESH
        {
            return Ok(body.clone());
        }
        let body = self.collect()?.to_string().into_bytes();
        *cache = Some((Instant::now(), body.clone()));
        Ok(body)
    }

    /// The same few facts as the desktop companion, from the phone's reading.
    fn companion(&self) -> Result<Value> {
        let body = self.snapshot()?;
        let state: Value = serde_json::from_slice(&body)?;
        Ok(scene(&state))
    }

    /// It reads the runs of a day, so it is no part of what a phone asks for all the time.
    fn cost(&self) -> Result<String> {
        crate::analytics::last_day(&spec::read(&self.pool)?, &self.state)
    }

    fn working(&self) -> Result<bool> {
        queue::Queue::new(&self.state).consumer_active()
    }

    /// What waits, as a phone or a chat may see it.
    fn away(&self, report: &Value) -> Value {
        let reviewed = self.reviewed().is_ok();
        inbox::away(&self.state, &report["inbox"], reviewed)
    }

    /// Chosen field by field, so a new private field cannot reach the phone
    /// just because the engine started reporting it.
    fn collect(&self) -> Result<Value> {
        let pool: Pool = spec::read(&self.pool)?;
        pool.validate()?;
        let hour = activity::Options {
            minutes: 60,
            all: true,
            still: false,
        };
        // The calls first. So the job of each one that works already names it.
        let live = activity::run(&self.state, &hour)?;
        let report = overview::run(&pool, &self.state, overview::Options::phone())?;
        let queue = &report["queue"];
        let rows = |key: &str, keys: &[&str]| -> serde_json::Map<_, _> {
            let all = report[key].as_object().into_iter().flatten();
            all.map(|(id, row)| (id.clone(), pick(row, keys))).collect()
        };
        let mut jobs: Vec<_> = queue["jobs"]
            .as_array()
            .into_iter()
            .flatten()
            // An edit of the pool undoes nothing that ended before it.
            .filter(|j| queue::finished(j) || queue::of_pool(j, &report["pool_sha256"]))
            .map(|j| {
                pick(
                    j,
                    &[
                        "id",
                        "status",
                        "reason",
                        "writer",
                        "calling",
                        "notes",
                        "units",
                        "handoffs",
                        "pending",
                        "until",
                        "cancels",
                        "updated_at",
                    ],
                )
            })
            .collect();
        // What somebody may have to look at must not drop out behind what is newer.
        let place = |j: &Value| match j["status"].as_str() {
            Some("running") => 0,
            Some("queued") => 2,
            _ if queue::finished(j) => 3,
            _ => 1,
        };
        // Those that wait stay in the order in which they begin.
        jobs.sort_by_key(|j| {
            let at = (place(j) != 2).then(|| j["updated_at"].as_u64());
            (place(j), std::cmp::Reverse(at))
        });
        // A long queue leaves room for the latest results.
        let open = jobs.partition_point(|j| !queue::finished(j));
        let results = (jobs.len() - open).min(LISTED / 3);
        jobs.drain(open.min(LISTED - results)..open);
        jobs.truncate(LISTED);
        let mut allowances = rows(
            "windows",
            &[
                "kind",
                "limit",
                "used",
                "remaining",
                "observed_at",
                "observed_remaining_bps",
                "reset_at",
                "expires_at",
                "expired",
                "valid_until",
                "error",
                "reads",
                "unbegun",
            ],
        );
        for row in allowances.values_mut() {
            row["failed"] = json!(!row["error"].is_null());
        }
        let hosts = fleet::machines(&pool);
        // Samples that cannot be read are missing, and the page still works.
        let seen = compute::report(&pool, &self.state, hosts.clone(), false).unwrap_or_default();
        let computers = hosts.into_iter().map(|host| {
            let machine = &seen["machines"][&host];
            let mut row = pick(
                &machine["sample"],
                &[
                    "observed_at",
                    "cpu_busy_bps",
                    "ram_available_bytes",
                    "disk_free_bytes",
                ],
            );
            row["failed"] = json!(machine["scan_failed"] == true);
            (host, row)
        });
        // A damaged record of the loop is missing too. Without `waits` it keeps its
        // changes to itself, and then only one that runs or pauses has news.
        let status = improve::Action::Status {
            id: LOOP.into(),
            all: true,
        };
        let all = improve::run(&pool, &self.state, status).unwrap_or_default();
        let ship = &all["delivery"];
        let ships = ship["waits"].is_array();
        let shipping =
            (ships || [&all["running"], &all["paused"]].contains(&&json!(true))).then(|| {
                let mut row = match ships {
                    true => pick(ship, &["stage", "number", "url", "waits", "last", "queued"]),
                    false => pick(&all, &["landed"]),
                };
                // Whoever made a change gave it its title, and that can name a file.
                for titles in ["/waits", "/last/titles"] {
                    let titles = row.pointer_mut(titles).and_then(Value::as_array_mut);
                    for title in titles.into_iter().flatten() {
                        let said = title.as_str().unwrap_or_default();
                        *title = json!(inbox::unnamed(&self.state, None, said));
                    }
                }
                row["paused"] = all["paused"].clone();
                row["running"] = all["running"].clone();
                row["releasing"] = json!(ship["then"].is_string());
                // The reason can name private paths. A phone hears that there is one.
                // What it only waits for is none. A loop that sends nothing any more keeps the
                // record of its last step.
                row["trouble"] = json!(ships && ship["stuck"] == true || ship["fails"] == true);
                row
            });
        let (name, elsewhere) = factories::beside(&self.pool);
        let mut totals = pick(
            queue,
            &[
                "counts",
                "all_counts",
                "units",
                "paused",
                "stopping",
                "consumer_active",
                "awake",
                "storage",
                "hold",
            ],
        );
        // An edit of the pool undoes no change.
        if let Some(verified) = queue["all_counts"].get("verified") {
            totals["counts"]["verified"] = verified.clone();
        }
        Ok(json!({
            "version":1, "page":page(), "as_of":report["as_of"], "name":name, "elsewhere":elsewhere,
            "factory":self.factory,
            "queue":totals,
            "still":stills(&report["still"]), "inbox":self.away(&report),
            "jobs":jobs, "allowances":allowances, "runs":live["runs"],
            "workers":rows("workers", &["group","billing","kind","provider","windows","peer","signed_out"]),
            "groups":rows("groups", &["limit","remaining","expires_at","paused_until"]),
            "computers":computers.collect::<serde_json::Map<_, _>>(), "improve":shipping,
            "teammates":mates::rows(&report),
            "can":{
                "start":self.options.start.then(|| json!({"max_hours":self.options.max_hours})),
                "leader":!self.options.leader.is_empty()
            }
        }))
    }

    fn job(&self, id: &str) -> Result<Value> {
        identifier(id)?;
        let about = self.queue(queue::Command::Describe { id: id.into() })?;
        let mut notes = self.queue(queue::Command::Notes { id: id.into() })?;
        for note in notes["notes"].as_array_mut().into_iter().flatten() {
            // With an answer comes what the agent asked.
            let text = note["text"].as_str().unwrap_or_default();
            if text.starts_with(inbox::ASKED) {
                note["text"] = json!(inbox::unnamed(&self.state, Some(id), text));
            }
        }
        let files = about["files"].as_array().map_or(0, Vec::len);
        let tries = activity::tries(&run_dir(&self.state, &format!("q-{id}"))?);
        Ok(json!({"id":id, "goal":about["goal"], "files":files, "notes":notes, "tries":tries}))
    }

    fn note(&self, id: String, text: String, device: &Device) -> Result<Value> {
        identifier(&id)?;
        self.log(&device.id, "note", Some(&id));
        self.queue(queue::Command::Note {
            id,
            text: Some(text),
        })
    }

    fn control(&self, action: &str, id: Option<String>, device: &Device) -> Result<Value> {
        let job = || -> Result<String> {
            let id = id.clone().context("Choose a job")?;
            identifier(&id)?;
            Ok(id)
        };
        let (command, target) = match action {
            "pause" => (queue::Command::Pause, None),
            "resume" => (queue::Command::Resume, None),
            "checkpoint" => (
                queue::Command::Stop {
                    checkpoint: true,
                    hand_over: false,
                },
                None,
            ),
            "cancel" => {
                let id = job()?;
                (queue::Command::Cancel { id: id.clone() }, Some(id))
            }
            "retry" => {
                let id = job()?;
                (queue::Command::Retry { id: id.clone() }, Some(id))
            }
            _ => bail!("Unknown action"),
        };
        self.log(&device.id, action, target.as_deref());
        let told = self.queue(command)?;
        // An agent at work has to end first.
        Ok(json!({"done":action, "soon":told["cancels"].is_string()}))
    }

    /// Pausing the loop stops new requests. What was accepted still goes out.
    fn improve(&self, paused: bool, device: &Device) -> Result<Value> {
        let pool = if paused {
            spec::read(&self.pool)?
        } else {
            self.reviewed()?
        };
        let id = LOOP.to_owned();
        let (name, action) = if paused {
            ("improve-pause", improve::Action::Pause { id })
        } else {
            ("improve-continue", improve::Action::Continue { id })
        };
        self.log(&device.id, name, None);
        improve::run(&pool, &self.state, action)?;
        Ok(json!({"paused":paused}))
    }

    /// The pool, unless it is another one than somebody reviewed.
    fn reviewed(&self) -> Result<Pool> {
        let raw = fs::read(&self.pool)?;
        let pool: Pool = spec::parse(&self.pool, &raw)?;
        if let Some(answer) = &self.options.allowed_pool {
            queue::app_allows(answer, &self.pool, &raw)?;
        }
        if let Some(reviewed) = &self.reviewed {
            ensure!(
                spec::hash(&pool)? == *reviewed,
                "The pool changed. Review it in Spool on your computer"
            );
        }
        Ok(pool)
    }

    /// Only what needs nobody at the computer. What takes longer than a phone
    /// waits goes on without it, and the list says how.
    fn settle(&self, id: &str, said: inbox::Said, device: &Device) -> Result<Value> {
        let answered = self.settling(id, said, device)?.recv_timeout(SOON);
        answered.unwrap_or_else(|_| Ok(json!({"version":1,"answered":[]})))
    }

    /// The same for whoever hears later what came of it.
    fn settling(&self, id: &str, said: inbox::Said, device: &Device) -> Result<Coming> {
        let pool = self.reviewed()?;
        self.log(&device.id, "answer", Some(id));
        let (state, path, id) = (self.state.clone(), self.pool.clone(), id.to_owned());
        let (done, answered) = mpsc::channel();
        thread::spawn(move || {
            let _ = done.send(inbox::answer((&pool, &state, &path), &id, &said, true));
        });
        Ok(answered)
    }

    /// Leave one kind of what waits to Spool, or ask the person again.
    fn always(&self, kind: &str, on: bool, device: &Device) -> Result<Value> {
        let pool = self.reviewed()?;
        self.log(&device.id, if on { "always" } else { "ask" }, Some(kind));
        inbox::always((&pool, &self.state, &self.pool), kind, on)
    }

    /// Spool again, for work that outlives a request. A newer one if it came.
    fn spool(&self, args: &[&str]) -> Result<Command> {
        self.reviewed()?;
        let mut command = Command::new(crate::upkeep::program()?);
        command
            .current_dir(self.pool.parent().context("pool folder")?)
            .arg("--pool")
            .arg(&self.pool)
            .args(args);
        Ok(command)
    }

    /// Exactly the permissions the operator gave this server.
    fn permit(&self, command: &mut Command) {
        let p = &self.options.permissions;
        if p.live {
            command.arg("--live");
        }
        if p.all_in {
            command.arg("--all-in");
        }
        if !p.allow.is_empty() {
            command.args(["--allow", &p.allow.join(",")]);
        }
    }

    /// Which of these agents do nothing, because this server was started with fewer
    /// permissions than they need. Nothing if all of them may work.
    fn left_out(&self, ids: &[String]) -> String {
        let Ok(pool) = spec::read::<Pool>(&self.pool) else {
            return String::new();
        };
        let all = Permissions {
            all_in: true,
            live: true,
            ..Default::default()
        };
        let may = |id: &&String, p| {
            pool.resources.contains_key(*id) && crate::health::authorize(&pool, p, id).is_ok()
        };
        let out = |id: &&String| may(id, &all) && !may(id, &self.options.permissions);
        let out: Vec<_> = match ids.is_empty() {
            true => pool.resources.keys().filter(out).collect(),
            false => ids.iter().filter(out).collect(),
        };
        let names: Vec<_> = out.iter().take(3).map(|id| id.as_str()).collect();
        let names = match (&names[..], out.len()) {
            ([], _) => return String::new(),
            ([one], _) => (*one).to_owned(),
            ([.., last], n) if n <= 3 => {
                format!("{} and {last}", names[..names.len() - 1].join(", "))
            }
            (_, n) => format!("{} and {} more", names.join(", "), n - names.len()),
        };
        // The app starts this server itself, with what its own switches say.
        let how = match self.options.attached {
            true => "turn on All-in mode in Factory settings of Spool",
            false => "add --all-in --live to `spool remote serve`",
        };
        format!("\n\nWithout {names}. For that, {how} on your computer.")
    }

    fn start(&self, hours: u8, device: &Device) -> Result<Value> {
        ensure!(
            self.options.start,
            "Starting work from away is turned off on your computer"
        );
        ensure!(hours <= self.options.max_hours, "That shift is too long");
        let _one = self.shift.lock().expect("remote shift");
        ensure!(!self.working()?, "The queue is already running");
        let paused = queue::Queue::new(&self.state).paused()?;
        ensure!(
            !paused,
            "The queue is paused. Resume it, and then start work"
        );
        let seconds = |hours: u8| (u32::from(hours) * 3600).to_string();
        let mut command = self.spool(&[
            "queue",
            "work",
            "--for-seconds",
            &seconds(hours),
            // Without hours it ends when the queue is empty, or here.
            "--at-most",
            &seconds(self.options.max_hours),
            "--learn",
            "--background",
        ])?;
        if let Some(jobs) = self.options.jobs {
            command.args(["--jobs", &jobs.to_string()]);
        }
        if let Some(file) = &self.options.allowed_pool {
            command.arg("--allowed-pool").arg(file);
        }
        self.permit(&mut command);
        self.log(&device.id, "start", None);
        let before = self.jobs()?;
        // It says so if it cannot run.
        let out = command.stdin(Stdio::null()).output()?;
        if !out.status.success() {
            let said = String::from_utf8_lossy(&out.stderr);
            let line = said.lines().find(|l| !l.trim().is_empty());
            bail!("{}", line.unwrap_or("The shift could not start"));
        }
        // Without hours it soon ends if nothing can start, and that has a reason. One that works
        // has a job in hand by then. Before that it can read what the plans have left. The page
        // gives up after 15 seconds.
        let began = Instant::now();
        let wait = Duration::from_secs(8);
        while hours == 0
            && began.elapsed() < wait
            && self.working()?
            && Ledger::load(&self.state)?.pending.is_empty()
        {
            thread::sleep(Duration::from_millis(50) + began.elapsed() / 20);
        }
        if hours == 0 && !self.working()? {
            let after = self.jobs()?;
            if !worked(&before, &after) {
                let waits = self.waiting(after)?;
                ensure!(
                    !waits.is_empty(),
                    "Nothing waits for an agent. Add a job on your computer"
                );
                let jobs = match waits.len() {
                    1 => "the job that waits".to_owned(),
                    n => format!("any of the {n} jobs that wait"),
                };
                bail!("Nobody can take {jobs}: {}{}", waits[0], self.left_out(&[]));
            }
        }
        Ok(json!({"started":true}))
    }

    /// The open jobs and what ended in the last minute.
    fn jobs(&self) -> Result<BTreeMap<String, Value>> {
        let pool = spec::hash(&spec::read::<Pool>(&self.pool)?)?;
        let ledger = Ledger::load(&self.state)?;
        let since = Some(now().saturating_sub(60));
        let (mut queue, _) = queue::activity(&self.state, &ledger, &pool, since, false)?;
        let jobs = queue["jobs"].as_array_mut().map(std::mem::take);
        let named = |job: Value| (job["id"].as_str().unwrap_or_default().to_owned(), job);
        Ok(jobs.into_iter().flatten().map(named).collect())
    }

    /// Why each open job of these waits, in words that fit on a line. The one that changed last
    /// comes first.
    fn waiting(&self, jobs: BTreeMap<String, Value>) -> Result<Vec<&'static str>> {
        let pool = json!(spec::hash(&spec::read::<Pool>(&self.pool)?)?);
        let mut open: Vec<_> = jobs.into_values().collect();
        open.retain(|job| !queue::finished(job));
        open.sort_by_key(|job| std::cmp::Reverse(job["updated_at"].as_u64()));
        let why = |job: Value| {
            let said = match queue::of_pool(&job, &pool) {
                true => job["reason"].as_str().and_then(crate::words::waiting),
                false => Some("It was approved for the pool as it was before an edit"),
            };
            said.unwrap_or("No agent has room for it")
        };
        Ok(open.into_iter().map(why).collect())
    }

    fn turns(&self) -> Result<Value> {
        let command = self.spool(&["lead", "--history", "--include-text", "--limit", "20"])?;
        let out = transport::run(command, b"", 10_000, 4 << 20)?;
        let report: Value = transport::object(&out.stdout).context("Leader history unavailable")?;
        Ok(report["turns"].clone())
    }

    /// The leader knows the project. What a phone or a chat is shown names no file.
    /// What the person wrote themselves stays as it is.
    fn shown(&self, mut turns: Value) -> Value {
        let clean = |row: &mut Value, keys: &[&str]| {
            for key in keys {
                if let Some(text) = row[key].as_str() {
                    row[key] = json!(inbox::unnamed(&self.state, None, text));
                }
            }
        };
        for turn in turns.as_array_mut().into_iter().flatten() {
            clean(turn, &["answer"]);
            for step in turn["steps"].as_array_mut().into_iter().flatten() {
                clean(step, &["says", "text", "why", "asks", "failed"]);
            }
        }
        turns
    }

    fn leader(&self) -> Result<Value> {
        ensure!(
            !self.options.leader.is_empty(),
            "Messaging the leader from away is turned off on your computer"
        );
        let last = |over: bool| {
            let last = self.asking.lock().expect("remote leader");
            let last = last.as_ref().filter(|q| q.over == over);
            last.map(|q| json!({"id":q.id, "message":q.message, "at":q.at}))
        };
        let asking = last(false);
        let mut turns = self.shown(self.turns()?);
        // What begins work needs the same yes from the computer as "Start work".
        if !self.options.start {
            for turn in turns.as_array_mut().into_iter().flatten() {
                for step in turn["steps"].as_array_mut().into_iter().flatten() {
                    step["away"] = json!(!begins(step));
                }
            }
        }
        // A turn has the words of the person as they wrote them. A phone whose line broke
        // finds its message by what it sent.
        Ok(json!({"turns":turns, "asking":asking, "asked":last(true)}))
    }

    /// Do what the leader offered, or take it back, as the buttons on the computer do. What takes
    /// longer than a phone waits goes on without it, and the conversation says how it ended.
    fn step(&self, turn: &str, n: usize, undo: bool, device: &Device) -> Result<Value> {
        let answered = self.stepping(turn, n, undo, device)?.recv_timeout(SOON);
        answered.map_or_else(
            |_| Ok(json!({"goes_on":true})),
            |done| done.map(|_| json!({"done":true})),
        )
    }

    fn stepping(&self, turn: &str, n: usize, undo: bool, device: &Device) -> Result<Coming> {
        ensure!(
            !self.options.leader.is_empty(),
            "Messaging the leader from away is turned off on your computer"
        );
        identifier(turn)?;
        let pool = self.reviewed()?;
        if !self.options.start {
            let turns = self.turns()?;
            let mut turns = turns.as_array().into_iter().flatten();
            let of = turns.find(|t| t["id"] == turn);
            let mut steps = of.and_then(|t| t["steps"].as_array()).into_iter().flatten();
            let known = steps
                .find(|step| step["n"] == n)
                .context("there is no such step")?;
            ensure!(
                !begins(known),
                "Starting work from away is turned off on your computer"
            );
        }
        self.log(&device.id, if undo { "undo" } else { "step" }, None);
        let (state, path, turn) = (self.state.clone(), self.pool.clone(), turn.to_owned());
        let (done, answered) = mpsc::channel();
        thread::spawn(move || {
            let _ = done.send(lead::step((&pool, &state, &path), &turn, n, undo));
        });
        Ok(answered)
    }

    fn ask(&self, message: String, device: &Device) -> Result<String> {
        ensure!(
            !self.options.leader.is_empty(),
            "Messaging the leader from away is turned off on your computer"
        );
        ensure!(
            !message.trim().is_empty() && message.len() <= 8192,
            "Write a message of up to 8,192 bytes"
        );
        let earlier = self.turns()?;
        let id = format!("lead-{}", &secret()?[..24]);
        {
            let mut asking = self.asking.lock().expect("remote leader");
            let free = asking.as_ref().is_none_or(|q| q.over);
            ensure!(free, "The leader is still answering");
            *asking = Some(Question {
                id: id.clone(),
                message: message.clone(),
                at: now(),
                over: false,
            });
        }
        self.log(&device.id, "leader", None);
        let result = self.answer(&id, &message, &earlier);
        let mut asking = self.asking.lock().expect("remote leader");
        // One that failed is not there. It comes back to who wrote it.
        *asking = asking.take().filter(|_| result.is_ok());
        if let Some(asking) = &mut *asking {
            asking.over = true;
        }
        drop(asking);
        result?;
        Ok(id)
    }

    fn answer(&self, id: &str, message: &str, earlier: &Value) -> Result<()> {
        let input = json!({"version":1, "message":message, "history":follows(earlier)}).to_string();
        let workers = self.options.leader.join(",");
        let mut command = self.spool(&["lead", "--id", id, "--resource", &workers])?;
        self.permit(&mut command);
        let out = transport::run(command, input.as_bytes(), 30 * 60_000, 4 << 20)?;
        // Details stay in the private receipt on the computer.
        ensure!(out.success, "The leader could not answer");
        Ok(())
    }
}

/// Whether this step of the leader starts agents.
fn begins(step: &Value) -> bool {
    step["do"] == "again"
}

/// The last few checked answers, which give a follow-up its meaning.
fn follows(earlier: &Value) -> Vec<Value> {
    let mut history = Vec::new();
    let mut size = 0;
    for turn in earlier.as_array().into_iter().flatten() {
        let (Some(asked), Some(answer)) = (turn["message"].as_str(), turn["answer"].as_str())
        else {
            continue;
        };
        // A focused answer may quote a message meant only for that turn. And nobody asked
        // for what the leader said by itself.
        if turn["status"] != "verified" || !turn["focus"].is_null() || asked.is_empty() {
            continue;
        }
        size += asked.len() + answer.len();
        if history.len() == 8 || size > 40_000 {
            break;
        }
        // What was made from the words of others is no reason for a step, later neither.
        history.push(json!({"role":"assistant", "text":answer, "quoted":turn["quoted"] == true}));
        history.push(json!({"role":"user", "text":asked}));
    }
    history.reverse();
    history
}

/// How long a finished job stays on the companion, in seconds.
const KEEP: u64 = 600;

/// Jobs at work, then those that ended in the last ten minutes.
fn scene(state: &Value) -> Value {
    let now = state["as_of"].as_u64().unwrap_or(0);
    let mut threads: Vec<Value> = state["jobs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|job| {
            let passed = match job["status"].as_str()? {
                "running" => Value::Null,
                "verified" => json!(true),
                "failed" => json!(false),
                _ => return None,
            };
            let at = job["updated_at"].as_u64().unwrap_or(0);
            if !passed.is_null() && at.saturating_add(KEEP) <= now {
                return None;
            }
            let id = job["id"].as_str().unwrap_or("");
            let writer = job["writer"].as_str().unwrap_or("");
            Some(json!({
                "id": id,
                "name": id,
                "agent": writer,
                "mark": writer,
                "at": at,
                "passed": passed,
            }))
        })
        .collect();
    threads.sort_by(|a, b| {
        (!a["passed"].is_null(), a["at"].as_u64(), a["id"].as_str()).cmp(&(
            !b["passed"].is_null(),
            b["at"].as_u64(),
            b["id"].as_str(),
        ))
    });
    let running = threads
        .iter()
        .filter(|thread| thread["passed"].is_null())
        .count();
    let waits = state["inbox"]["entries"]
        .as_array()
        .is_some_and(|entries| !entries.is_empty());
    let tip = match (running, waits) {
        (0, false) => "Spool: At rest".into(),
        (0, true) => "Spool: Something waits for you".into(),
        (1, _) => "Spool: 1 job at work".into(),
        (n, _) => format!("Spool: {n} jobs at work"),
    };
    json!({
        "as_of": now,
        "tip": tip,
        "waits": waits,
        "running": running,
        "threads": threads,
    })
}

fn known(request: &Request, book: &Book) -> Option<Device> {
    let token = digest(request.bearer.as_ref()?);
    book.devices
        .iter()
        // A token copied to someone else's phone fails on the second check.
        .find(|d| d.token_sha256 == token && d.login == request.login)
        .cloned()
}

/// The top of an error, without the chain that can name private paths. For a
/// file that cannot be read, the top names one too.
fn short(err: &anyhow::Error) -> String {
    let said = err.to_string();
    if said.contains(['/', '\\']) {
        return "Something went wrong on your computer. Look there for the reason".into();
    }
    said.chars().take(300).collect()
}

const SVG: &str = "image/svg+xml";

/// The desktop app's marks. Their sources and terms are in NOTICE.txt there.
fn brand(name: &str) -> Option<&'static [u8]> {
    Some(match name {
        "anthropic.svg" => include_bytes!("../desktop/public/brands/anthropic.svg"),
        "antigravity.svg" => include_bytes!("../desktop/public/brands/antigravity.svg"),
        "chatgpt-dot.svg" => include_bytes!("../desktop/public/brands/chatgpt-dot.svg"),
        "claude.svg" => include_bytes!("../desktop/public/brands/claude.svg"),
        "claude-duet.svg" => include_bytes!("../desktop/public/brands/claude-duet.svg"),
        "codex.svg" => include_bytes!("../desktop/public/brands/codex.svg"),
        "devin.svg" => include_bytes!("../desktop/public/brands/devin.svg"),
        "devin-bot.svg" => include_bytes!("../desktop/public/brands/devin-bot.svg"),
        "gemini.svg" => include_bytes!("../desktop/public/brands/gemini.svg"),
        "grok.svg" => include_bytes!("../desktop/public/brands/grok.svg"),
        "grokbot.svg" => include_bytes!("../desktop/public/brands/grokbot.svg"),
        "instinct.svg" => include_bytes!("../desktop/public/brands/instinct.svg"),
        "muse.svg" => include_bytes!("../desktop/public/brands/muse.svg"),
        "ollama.svg" => include_bytes!("../desktop/public/brands/ollama.svg"),
        "openai.svg" => include_bytes!("../desktop/public/brands/openai.svg"),
        "openclaw.svg" => include_bytes!("../desktop/public/brands/openclaw.svg"),
        "qwen.svg" => include_bytes!("../desktop/public/brands/qwen.svg"),
        "xai.svg" => include_bytes!("../desktop/public/brands/xai.svg"),
        "zai.svg" => include_bytes!("../desktop/public/brands/zai.svg"),
        _ => return None,
    })
}

/// Which page this program has. One that is open since before an update sees another one here.
fn page() -> &'static str {
    static PAGE: OnceLock<String> = OnceLock::new();
    PAGE.get_or_init(|| {
        let mut all = Sha256::new();
        for path in ["/", "/app.js", "/markdown.mjs", "/app.css"] {
            all.update(asset(path).expect("a part of the page").body);
        }
        format!("{:x}", all.finalize())[..16].to_owned()
    })
}

fn asset(path: &str) -> Option<Reply> {
    let (kind, body): (_, &[u8]) = match path {
        "/" => (
            "text/html; charset=utf-8",
            include_bytes!("remote/page/index.html"),
        ),
        "/app.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!("remote/page/app.js"),
        ),
        "/worker.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!("remote/page/worker.js"),
        ),
        "/markdown.mjs" => (
            "text/javascript; charset=utf-8",
            include_bytes!("../desktop/src/markdown.mjs"),
        ),
        "/app.css" => (
            "text/css; charset=utf-8",
            include_bytes!("remote/page/app.css"),
        ),
        "/spool.svg" => (SVG, include_bytes!("../brand/spool-mark.svg")),
        "/icon.png" => ("image/png", include_bytes!("../brand/spool-app-icon.png")),
        "/app.webmanifest" => (
            "application/manifest+json",
            include_bytes!("remote/page/app.webmanifest"),
        ),
        "/companion" | "/companion.html" => (
            "text/html; charset=utf-8",
            include_bytes!("remote/page/companion.html"),
        ),
        "/companion.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!("remote/page/companion.js"),
        ),
        "/companion.css" => (
            "text/css; charset=utf-8",
            include_bytes!("remote/page/companion.css"),
        ),
        "/companion.webmanifest" => (
            "application/manifest+json",
            include_bytes!("remote/page/companion.webmanifest"),
        ),
        _ => (SVG, brand(path.strip_prefix("/brands/")?)?),
    };
    Some(Reply {
        status: 200,
        kind,
        body: body.into(),
    })
}

#[cfg(test)]
mod view {
    #[test]
    fn a_person_reads_the_code_and_not_the_rows_of_the_picture() {
        let report = serde_json::json!({"code":"ABCD-1234","qr":["1010101","0101010"]});
        let said = super::text(&report);
        assert!(
            said.contains("ABCD-1234") && !said.contains("1010101"),
            "{said}"
        );
    }

    #[test]
    fn a_running_job_and_its_end_are_the_companion_scene() {
        let job = |id: &str, status: &str, at: u64| serde_json::json!({"id":id,"status":status,"updated_at":at,"writer":"solo"});
        let state = |now: u64, jobs: serde_json::Value| serde_json::json!({"as_of":now,"jobs":jobs,"inbox":{"entries":[]}});
        let running = super::scene(&state(
            1_000,
            serde_json::json!([job("job", "running", 900)]),
        ));
        assert_eq!(running["running"], 1);
        assert_eq!(running["threads"][0]["passed"], serde_json::Value::Null);
        let ended = super::scene(&state(
            1_010,
            serde_json::json!([job("job", "verified", 1_005)]),
        ));
        assert_eq!(ended["running"], 0);
        assert_eq!(ended["threads"][0]["passed"], true);
        let gone = super::scene(&state(
            1_005 + super::KEEP,
            serde_json::json!([job("job", "verified", 1_005)]),
        ));
        assert_eq!(gone["threads"], serde_json::json!([]));
    }
}

/// Whether agents did anything between two looks at the jobs. One that asked something leaves its
/// job where it was, and another job can have come and gone meanwhile. So what counts is what was
/// done, not which names are left.
fn worked(before: &BTreeMap<String, Value>, after: &BTreeMap<String, Value>) -> bool {
    let ended = |job: &Value| queue::finished(job) || job["status"] == "held";
    let units = |job: &Value| job["units"].as_u64().unwrap_or(0);
    after.iter().any(|(id, now)| {
        let old = before.get(id);
        units(now) > old.map_or(0, units) || ended(now) && !old.is_some_and(ended)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shift_worked_if_a_job_moved_even_if_all_of_them_still_wait() {
        let jobs = |rows: &[(&str, &str, u64)]| -> BTreeMap<String, Value> {
            let row = |&(id, status, units): &(&str, &str, u64)| {
                (id.to_owned(), json!({"status":status, "units":units}))
            };
            rows.iter().map(row).collect()
        };
        let before = jobs(&[("one", "queued", 0), ("stuck", "held", 2)]);
        let then = |rows| worked(&before, &jobs(rows));
        // Nobody took one.
        assert!(!then(&[("one", "queued", 0), ("stuck", "held", 2)]));
        assert!(!then(&[("one", "blocked", 0), ("stuck", "held", 2)]));
        // Somebody withdrew one meanwhile, and another one was added.
        assert!(!then(&[("stuck", "held", 2), ("two", "queued", 0)]));
        // An agent asks something, or hands it back for another try.
        assert!(then(&[("one", "held", 1), ("stuck", "held", 2)]));
        assert!(then(&[("one", "queued", 1), ("stuck", "held", 2)]));
        // One that came later is done already.
        assert!(then(&[("one", "blocked", 0), ("two", "verified", 1)]));
        assert!(then(&[("one", "verified", 1)]));
    }

    #[test]
    fn a_follow_up_from_away_knows_only_what_somebody_asked_and_who_wrote_it() {
        let turn = |message: &str, answer: &str, quoted: bool| {
            let mut turn =
                json!({"message":message,"answer":answer,"status":"verified","focus":null});
            if quoted {
                turn["quoted"] = json!(true);
            }
            turn
        };
        // The newest comes first. The leader said one of them by itself.
        let earlier = json!([
            turn("", "The loop ended.", false),
            turn("What is new?", "A changelog says so.", true),
            turn("What is next?", "Two jobs.", false),
        ]);
        assert_eq!(
            json!(follows(&earlier)),
            json!([
                {"role":"user","text":"What is next?"},
                {"role":"assistant","text":"Two jobs.","quoted":false},
                {"role":"user","text":"What is new?"},
                {"role":"assistant","text":"A changelog says so.","quoted":true},
            ])
        );
    }
}
