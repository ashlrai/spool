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
    Permissions, activity, compute, factories, fleet, inbox, overview,
    queue::{self, improve},
    show::{self, pick},
    spec::{self, Pool, identifier},
    store::{held, lock, now, save},
    transport,
};
use anyhow::{Context, Result, bail, ensure};
use http::{Reply, Request};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::sync::OnceLock;
use std::{
    borrow::Cow,
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, ErrorKind, IsTerminal, Read, Seek, SeekFrom, Write},
    net::{Ipv4Addr, TcpListener},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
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
const FRESH: Duration = Duration::from_millis(900);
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
    /// Remove one phone or more. They lose access at once.
    Revoke {
        #[arg(required_unless_present = "all")]
        id: Vec<String>,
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
    /// For the app. A shift from away uses only the pool that a person allowed in there.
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

impl Pairing {
    /// A clock that was set back must not keep a code open for longer. A small
    /// correction does no harm.
    fn valid(&self) -> bool {
        let left = self.expires_at.saturating_sub(now());
        self.attempts > 0 && (1..=2 * PAIR_SECONDS).contains(&left)
    }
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
    let before = json!(book);
    let result = f(&mut book)?;
    if json!(book) != before {
        save(&state.join("remote.json"), &book)?;
    }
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
        .filter(|c| !c.is_whitespace() && !matches!(*c, '-' | '\u{2010}'..='\u{2015}'))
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
        .filter(|name| !name.contains(':'))
        .unwrap_or(host.as_str())
        .to_owned();
    ensure!(
        host.split_once(':').is_none_or(|(_, port)| {
            // A browser drops a leading zero, so its Host would never match.
            !port.starts_with('0')
                && port.bytes().all(|b| b.is_ascii_digit())
                && port.parse::<u16>().is_ok_and(|port| port != 0)
        }) && !host.is_empty()
            && host.len() <= 253
            && host.contains('.')
            && host.split(':').next().is_some_and(|name| {
                let name = name.strip_suffix('.').unwrap_or(name);
                name.split('.').all(|label| {
                    !label.is_empty()
                        && label.len() <= 63
                        && !label.starts_with('-')
                        && !label.ends_with('-')
                })
            })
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
    static ACCOUNT_HOME: OnceLock<Option<String>> = OnceLock::new();
    ACCOUNT_HOME
        .get_or_init(|| {
            let out = Command::new("/bin/sh")
                .args(["-c", "u=$(id -un) && case \"x$u\" in x|x*[!A-Za-z0-9._-]*) exit 1;; esac && eval \"h=~$u\" && printf %s \"$h\""])
                .output()
                .ok()?;
            let home = String::from_utf8(out.stdout).ok()?;
            (out.status.success() && Path::new(&home).is_absolute()).then_some(home)
        })
        .clone()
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
    // Only the name of this computer counts, and a network can have thousands of others.
    let (_, found) = tailscale(&["status", "--json", "--peers=false"])?;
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
    let (name, port) = host.split_once(':').unwrap_or((host, "443"));
    let key = format!("{}:{port}", name.trim_end_matches('.'));
    let named = |field: &str| {
        // What runs in a terminal, without --bg, has a config of its own and goes first.
        let sessions = config["Foreground"].as_object().into_iter();
        sessions
            .flat_map(|all| all.values())
            .chain([&config])
            .filter_map(|one| one[field].as_object())
            .flatten()
            .find(|(k, _)| k.eq_ignore_ascii_case(&key))
            .map(|(_, v)| v.clone())
    };
    let root = named("Web").map(|web| web["Handlers"]["/"].clone());
    Some(Front {
        program,
        proxy: root
            .filter(|root| !root.is_null())
            .map(|root| root["Proxy"].as_str().unwrap_or("other").to_owned()),
        public: named("AllowFunnel") == Some(json!(true)),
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
    let private = |front: &Front| -> Result<()> {
        ensure!(
            !front.public,
            "Tailscale Funnel makes https://{host} public. Turn Funnel off for it first"
        );
        Ok(())
    };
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
        private(&before)?;
        // Serving over it would silently replace whatever the operator put there.
        ensure!(
            mine || before.proxy.is_none(),
            "Tailscale already serves something else at https://{host}. If nobody needs that, run {} serve --https=443 --set-path=/ off, then connect again",
            before.program
        );
        if !mine {
            let port = port.to_string();
            approve = change(before.program, &["serve", "--bg", &port])?;
        }
    }
    let connected = if approve.is_some() || (off && !mine) || (!off && mine) {
        mine
    } else {
        let after = front(&host).context("Could not check whether Tailscale kept the change")?;
        if !off {
            private(&after)?;
        }
        after.leads_to(port)
    };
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
            "all {MAX_DEVICES} places are taken, so remove a phone or chat before adding another. spool remote devices lists them, and spool remote revoke ID removes one"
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
    let pairing = book.pairing.filter(Pairing::valid);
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
                // All or none, so a wrong ID never leaves half of them behind unnoticed.
                for id in &id {
                    ensure!(
                        book.devices.iter().any(|d| d.id == *id),
                        "no phone has that ID. spool remote devices lists every phone and chat. Because of {id} nothing was removed"
                    );
                }
                book.devices.retain(|d| !all && !id.contains(&d.id));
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
    /// The turns before it, once they were read.
    turns: Option<Value>,
}

struct Server {
    options: Serve,
    state: PathBuf,
    pool: PathBuf,
    /// The pool as the parent reviewed it. In a terminal nobody has to.
    reviewed: Option<String>,
    cache: Mutex<Option<(Instant, Vec<u8>)>>,
    /// Whoever starts one now.
    shift: Mutex<()>,
    asking: Mutex<Option<Question>>,
    /// The leader's turns as they were last read.
    history: Mutex<Option<(Instant, Value)>>,
    /// The chat services that are connected now.
    lines: chat::Lines,
    /// What a number means in each chat, by the device.
    numbers: Mutex<BTreeMap<String, Vec<Value>>>,
    open: AtomicUsize,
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

fn serve(options: Serve, state: &Path, pool: &Path) -> Result<Value> {
    let config: Pool = spec::read(pool)?;
    config.validate()?;
    for id in &options.leader {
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
    let server = Arc::new(Server {
        options: Serve { port, ..options },
        state: state.to_owned(),
        pool: pool.canonicalize()?,
        reviewed: attached.then(|| spec::hash(&config)).transpose()?,
        cache: Mutex::new(None),
        shift: Mutex::new(()),
        asking: Mutex::new(None),
        history: Mutex::new(None),
        lines: Default::default(),
        numbers: Default::default(),
        open: AtomicUsize::new(0),
    });
    println!(
        "{}",
        json!({"version":1, "event":"listening", "address":format!("http://127.0.0.1:{port}")})
    );
    std::io::stdout().flush()?;
    chat::watch(&server);
    push::watch(&server);
    if attached {
        thread::spawn(|| {
            let mut rest = Vec::new();
            let _ = std::io::stdin().read_to_end(&mut rest);
            // Every write is atomic, so there is nothing to finish. A shift
            // started here is its own process and ends on its own schedule.
            std::process::exit(0);
        });
    }
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        let slot = Slot(server.clone());
        let open = server.open.fetch_add(1, Ordering::AcqRel);
        if (MAX_CONNECTIONS..2 * MAX_CONNECTIONS).contains(&open) {
            // Closing before the request is read could lose the reply.
            thread::spawn(move || {
                let _slot = slot;
                http::refuse(&mut stream, &fail(503, "Too many connections"));
            });
            continue;
        }
        if open >= MAX_CONNECTIONS {
            // This is the thread that accepts everyone, so it never waits for
            // one slow reader. A reply this short fits an empty buffer.
            let _ = stream.set_nonblocking(true);
            http::write(&mut stream, &fail(503, "Too many connections"));
            continue;
        }
        thread::spawn(move || {
            let reply = match http::read(&mut stream) {
                Ok(request) => slot.0.handle(&request),
                Err(Some(408)) => fail(408, "The request took too long to arrive"),
                Err(Some(status)) => {
                    return http::refuse(&mut stream, &fail(status, "Request refused"));
                }
                Err(None) => return,
            };
            http::write(&mut stream, &reply);
        });
    }
    Ok(Value::Null)
}

fn json_reply(status: u16, body: Vec<u8>) -> Reply {
    Reply {
        status,
        kind: "application/json",
        body: body.into(),
    }
}
fn fail(status: u16, message: &str) -> Reply {
    json_reply(status, json!({"error":message}).to_string().into_bytes())
}
fn good(value: &Value) -> Reply {
    json_reply(200, value.to_string().into_bytes())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PairBody {
    code: String,
    name: String,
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

fn body<T: serde::de::DeserializeOwned>(request: &Request) -> Result<T> {
    transport::object(&request.body).context("Invalid request")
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
            && let Some(mut reply) = asset(&request.path)
            && let Cow::Borrowed(file) = reply.body
        {
            let tag = http::tag(file);
            if request
                .cached
                .as_ref()
                .is_some_and(|c| c == "*" || c.contains(tag))
            {
                reply.status = 304;
            }
            return reply;
        }
        if request.post && request.path == "/api/pair" {
            return match self.join(request) {
                Ok(value) => good(&value),
                Err(err) => fail(403, &short(&err)),
            };
        }
        let Some(device) = known(request, &book) else {
            return fail(401, "Pair this phone again");
        };
        let _ = self.seen(&device);
        let result = match (request.post, request.path.as_str()) {
            (false, "/api/state") => {
                return match self.snapshot() {
                    Ok(body) => json_reply(200, body),
                    Err(err) => fail(503, &short(&err)),
                };
            }
            (false, "/api/leader") => self.leader(),
            (false, "/api/tell") => self.told(&device),
            (false, "/api/notice") => self.notice(),
            (false, "/api/cost") => self.cost().map(|words| json!({"words":words})),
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
                ensure!(
                    answer.is_none() || text.is_none(),
                    "Choose an answer or words, not both"
                );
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
            (true, "/api/leave") => edit(&self.state, |book| {
                book.devices.retain(|d| d.id != device.id);
                Ok(json!({"left":true}))
            })
            .inspect(|_| self.log(&device.id, "leave", None)),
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
            if on_tailnet(&request.host)
                && request
                    .login
                    .as_deref()
                    .is_none_or(|login| login.is_empty())
            {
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
        let PairBody { code, name } = body(request)?;
        let name = name.trim();
        ensure!(
            !name.is_empty() && name.len() <= 60 && !name.chars().any(char::is_control),
            "Give this phone a short name"
        );
        let (token, device) = self.accept(&code, name, request.login.clone(), None)?;
        Ok(json!({"token":token, "id":device.id}))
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
            if !open.valid() {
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
        ensure!(
            joined,
            "That code is wrong or no longer valid. Check it, or make a new one with spool remote pair"
        );
        self.log(&device.id, "paired", None);
        Ok((token, device))
    }

    fn seen(&self, device: &Device) -> Result<()> {
        let at = now();
        if at >= device.seen_at && at - device.seen_at < 60 {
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
        let path = self.state.join("remote.log");
        // An interrupted write leaves half a row. This one starts below it.
        let mut last = *b"\n";
        if let Ok(mut file) = fs::File::open(&path) {
            let _ = file
                .seek(SeekFrom::End(-1))
                .and_then(|_| file.read_exact(&mut last));
        }
        if let Ok(mut file) = fs::File::options().create(true).append(true).open(&path) {
            let start = if last == *b"\n" { "" } else { "\n" };
            // In one piece, so two phones at once do not mix their rows.
            let _ = file.write_all(format!("{start}{row}\n").as_bytes());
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

    /// It reads the runs of a day, so it is no part of what a phone asks for all the time.
    fn cost(&self) -> Result<String> {
        crate::analytics::last_day(&spec::read(&self.pool)?, &self.state)
    }

    fn working(&self) -> Result<bool> {
        queue::Queue::new(&self.state).consumer_active()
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
        let report = overview::run(&pool, &self.state, overview::Options::offline())?;
        let queue = &report["queue"];
        let known = self.reviewed.as_deref();
        let reviewed = known.is_none_or(|known| report["pool_sha256"] == known);
        let rows = |key: &str, keys: &[&str]| -> serde_json::Map<_, _> {
            let all = report[key].as_object().into_iter().flatten();
            all.map(|(id, row)| (id.clone(), pick(row, keys))).collect()
        };
        let mut jobs: Vec<_> = queue["jobs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|j| j["pool_sha256"] == report["pool_sha256"])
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
        jobs.sort_by_key(|j| {
            (
                j["status"] != "running",
                std::cmp::Reverse(j["updated_at"].as_u64()),
            )
        });
        jobs.truncate(60);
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
        // A damaged record of the loop is missing too. Without `waits` it
        // keeps its changes to itself.
        let status = improve::Action::Status {
            id: LOOP.into(),
            all: true,
        };
        let all = improve::run(&pool, &self.state, status).unwrap_or_default();
        let ship = &all["delivery"];
        let shipping = ship["waits"].is_array().then(|| {
            let mut row = pick(ship, &["stage", "number", "url", "waits", "last"]);
            row["paused"] = all["paused"].clone();
            row["running"] = all["running"].clone();
            row["releasing"] = json!(ship["then"].is_string());
            // The reason can name private paths. A phone hears that there is one.
            row["trouble"] = json!(ship["why"].is_string());
            row
        });
        // Only Spool's own words. Those of a check can name private files.
        let still = report["still"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|event| {
                let mut row = pick(event, &["id", "kind", "since", "what"]);
                let says = |key: &str| event[key].as_str().unwrap_or_default();
                row["says"] = json!(format!(
                    "{}: {}. {}",
                    says("what"),
                    says("why"),
                    says("does")
                ));
                row
            });
        let still: Vec<_> = still.collect();
        let (name, elsewhere) = factories::beside(&self.pool);
        Ok(json!({
            "version":1, "as_of":report["as_of"], "name":name, "elsewhere":elsewhere,
            "queue":pick(queue, &["counts","units","paused","stopping","consumer_active","awake","storage","hold"]),
            "still":still, "inbox":inbox::away(&self.state, &report["inbox"], reviewed),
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
        Ok(json!({"id":id, "goal":about["goal"], "files":files, "notes":notes}))
    }

    fn note(&self, id: String, text: String, device: &Device) -> Result<Value> {
        identifier(&id)?;
        let told = self.queue(queue::Command::Note {
            id: id.clone(),
            text: Some(text),
        })?;
        self.log(&device.id, "note", Some(&id));
        Ok(told)
    }

    fn control(&self, action: &str, id: Option<String>, device: &Device) -> Result<Value> {
        let job = || -> Result<String> {
            let id = id.context("Choose a job")?;
            identifier(&id)?;
            Ok(id)
        };
        let command = match action {
            "pause" => queue::Command::Pause,
            "resume" => {
                self.reviewed()?;
                queue::Command::Resume
            }
            "checkpoint" => queue::Command::Stop {
                checkpoint: true,
                hand_over: false,
            },
            "cancel" => queue::Command::Cancel { id: job()? },
            "retry" => {
                self.reviewed()?;
                queue::Command::Retry { id: job()? }
            }
            _ => bail!("Unknown action. Choose pause, resume, checkpoint, cancel or retry"),
        };
        // Only an ID that was checked goes into the record.
        let target = match &command {
            queue::Command::Cancel { id } | queue::Command::Retry { id } => Some(id.clone()),
            _ => None,
        };
        let told = self.queue(command)?;
        self.log(&device.id, action, target.as_deref());
        // An agent at work has to end first.
        Ok(json!({"done":action, "soon":told["cancels"].is_string()}))
    }

    /// Pausing the loop stops new requests. What was accepted still goes out.
    fn improve(&self, paused: bool, device: &Device) -> Result<Value> {
        let id = LOOP.to_owned();
        let (pool, name, action) = if paused {
            (
                spec::read(&self.pool)?,
                "improve-pause",
                improve::Action::Pause { id },
            )
        } else {
            (
                self.reviewed()?,
                "improve-continue",
                improve::Action::Continue { id },
            )
        };
        improve::run(&pool, &self.state, action)?;
        self.log(&device.id, name, None);
        Ok(json!({"paused":paused}))
    }

    /// The pool, unless it is another one than somebody reviewed.
    fn reviewed(&self) -> Result<Pool> {
        let pool: Pool = spec::read(&self.pool)?;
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
        let pool = self.reviewed()?;
        let (state, path, asked) = (self.state.clone(), self.pool.clone(), id.to_owned());
        let (done, answered) = mpsc::channel();
        thread::spawn(move || {
            let _ = done.send(inbox::answer((&pool, &state, &path), &asked, &said, true));
        });
        // Until the inbox took it, the ID is only what a phone wrote.
        let (id, told) = match answered.recv_timeout(Duration::from_secs(5)) {
            Ok(told) => (Some(id), told?),
            Err(_) => (None, json!({"version":1,"answered":[]})),
        };
        self.log(&device.id, "answer", id);
        Ok(told)
    }

    /// Leave one kind of what waits to Spool, or ask the person again.
    fn always(&self, kind: &str, on: bool, device: &Device) -> Result<Value> {
        let pool = self.reviewed()?;
        let told = inbox::always((&pool, &self.state, &self.pool), kind, on)?;
        self.log(&device.id, if on { "always" } else { "ask" }, Some(kind));
        Ok(told)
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

    fn start(&self, hours: u8, device: &Device) -> Result<Value> {
        ensure!(
            self.options.start,
            "Starting work from away is turned off on your computer. Restart spool remote serve with --start there"
        );
        ensure!(
            hours <= self.options.max_hours,
            "That shift is too long. Choose at most {}h",
            self.options.max_hours
        );
        let _one = self.shift.lock().expect("remote shift");
        ensure!(!self.working()?, "The queue is already running");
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
        // It says so if it cannot run.
        let out = command.stdin(Stdio::null()).output()?;
        if !out.status.success() {
            let said = String::from_utf8_lossy(&out.stderr);
            let line = said.lines().find(|l| !l.trim().is_empty());
            bail!("{}", line.unwrap_or("The shift could not start"));
        }
        self.log(&device.id, "start", None);
        Ok(json!({"started":true}))
    }

    fn turns(&self) -> Result<Value> {
        // Phones look often while the leader answers. One reading serves them all.
        if let Some(Question {
            turns: Some(turns), ..
        }) = &*self.asking.lock().expect("remote leader")
        {
            return Ok(turns.clone());
        }
        let mut history = self.history.lock().expect("remote history");
        if let Some((at, turns)) = &*history
            && at.elapsed() < FRESH
        {
            return Ok(turns.clone());
        }
        let turns = self.read_turns()?;
        *history = Some((Instant::now(), turns.clone()));
        Ok(turns)
    }

    fn read_turns(&self) -> Result<Value> {
        let command = self.spool(&["lead", "--history", "--include-text", "--limit", "20"])?;
        let out = transport::run(command, b"", 10_000, 4 << 20)?;
        let report: Value = transport::object(&out.stdout).context("Leader history unavailable")?;
        Ok(report["turns"].clone())
    }

    fn leader(&self) -> Result<Value> {
        ensure!(
            !self.options.leader.is_empty(),
            "Messaging the leader from away is turned off on your computer. Restart spool remote serve with --leader WORKER there"
        );
        let asking = self
            .asking
            .lock()
            .expect("remote leader")
            .as_ref()
            .map(|q| json!({"id":q.id, "message":q.message, "at":q.at}));
        Ok(json!({"turns":self.turns()?, "asking":asking}))
    }

    fn ask(&self, message: String, device: &Device) -> Result<String> {
        ensure!(
            !self.options.leader.is_empty(),
            "Messaging the leader from away is turned off on your computer. Restart spool remote serve with --leader WORKER there"
        );
        ensure!(
            !message.trim().is_empty() && message.len() <= 8192,
            "Write a message of up to 8,192 bytes"
        );
        let id = format!("lead-{}", &secret()?[..24]);
        {
            let mut asking = self.asking.lock().expect("remote leader");
            ensure!(asking.is_none(), "The leader is still answering");
            *asking = Some(Question {
                id: id.clone(),
                message: message.clone(),
                at: now(),
                turns: None,
            });
        }
        // Read after taking the place, so the answer before this one is in it.
        let result = self.read_turns().and_then(|earlier| {
            if let Some(question) = &mut *self.asking.lock().expect("remote leader") {
                question.turns = Some(earlier.clone());
            }
            self.log(&device.id, "leader", None);
            self.answer(&id, &message, &earlier)
        });
        // The answer changes what the next reading finds.
        *self.history.lock().expect("remote history") = None;
        *self.asking.lock().expect("remote leader") = None;
        result?;
        Ok(id)
    }

    fn answer(&self, id: &str, message: &str, earlier: &Value) -> Result<()> {
        // The last few checked answers give a follow-up its meaning.
        let mut history = Vec::new();
        let mut size = 0;
        for turn in earlier.as_array().into_iter().flatten() {
            let (Some(asked), Some(answer)) = (turn["message"].as_str(), turn["answer"].as_str())
            else {
                continue;
            };
            // A focused answer may quote a message meant only for that turn.
            if turn["status"] != "verified" || !turn["focus"].is_null() {
                continue;
            }
            size += asked.len() + answer.len();
            if history.len() == 8 || size > 40_000 {
                break;
            }
            history.push(json!({"role":"assistant", "text":answer}));
            history.push(json!({"role":"user", "text":asked}));
        }
        history.reverse();
        let input = json!({"version":1, "message":message, "history":history}).to_string();
        let workers = self.options.leader.join(",");
        let mut command = self.spool(&["lead", "--id", id, "--resource", &workers])?;
        self.permit(&mut command);
        let out = transport::run(command, input.as_bytes(), 30 * 60_000, 4 << 20)?;
        // Details stay in the private receipt on the computer.
        ensure!(out.success, "The leader could not answer");
        Ok(())
    }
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
const JS: &str = "text/javascript; charset=utf-8";

/// The desktop app's marks. Their sources and terms are in NOTICE.txt there.
fn brand(name: &str) -> Option<&'static [u8]> {
    // Each name is also the name of its file.
    macro_rules! marks {
        ($($mark:literal)*) => {
            match name {
                $($mark => include_bytes!(concat!("../desktop/public/brands/", $mark)),)*
                _ => return None,
            }
        };
    }
    Some(marks!(
        "anthropic.svg" "antigravity.svg" "chatgpt-dot.svg" "claude.svg" "claude-duet.svg"
        "codex.svg" "devin.svg" "devin-bot.svg" "gemini.svg" "grok.svg" "grokbot.svg"
        "instinct.svg" "muse.svg" "ollama.svg" "openai.svg" "openclaw.svg" "qwen.svg"
        "xai.svg" "zai.svg"
    ))
}

fn asset(path: &str) -> Option<Reply> {
    let (kind, body): (_, &[u8]) = match path {
        "/" => (
            "text/html; charset=utf-8",
            include_bytes!("remote/page/index.html"),
        ),
        "/app.js" => (JS, include_bytes!("remote/page/app.js")),
        "/worker.js" => (JS, include_bytes!("remote/page/worker.js")),
        "/markdown.mjs" => (JS, include_bytes!("../desktop/src/markdown.mjs")),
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
}
