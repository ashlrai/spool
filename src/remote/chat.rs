//! Reach a factory from a private chat. A linked chat is a paired device like
//! any phone: the same one-time code, the same fixed permissions, the same
//! way to remove it. The adapter only moves text. Everything a message can do
//! is decided here.
use super::{
    Coming, Device, LISTED, Pairing, SOON, Server, begins, digest, edit, invite, load, now,
    picture, secret, short, spaced, stills, tidy,
};
use crate::{
    inbox::{Said, tell},
    queue, spec,
    store::{Ledger, save, went_by},
    transport,
};
use anyhow::{Context, Result, bail, ensure};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs,
    io::{BufRead, BufReader, IsTerminal, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Stdio},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const ADAPTER: &str = include_str!("../../adapters/chat.py");
/// Acting late can be worse than not acting. "Run 8h" sent last night to a
/// computer that was off must not start anything this morning.
const FRESH: u64 = 600;
const LOOK: Duration = Duration::from_secs(2);
/// For what costs next to nothing to look at.
const GLANCE: Duration = Duration::from_millis(250);
const RETRY: Duration = Duration::from_secs(20);
/// Some services lock an account whose password is refused again and again.
const REFUSED: Duration = Duration::from_secs(300);
/// How long an adapter may take to finish after its input is closed.
const STOP: Duration = Duration::from_secs(2);
/// Message ids already handled. Old enough to leave this window can act once more.
const SEEN: usize = 256;
/// Everything has stood still for so many seconds. Then a person hears it once.
const LONG: u64 = 1800;
/// So many lists with numbers are kept of a chat, and a number counts for a day.
const LISTS: usize = 5;
const DAY: u64 = 86_400;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Service {
    Telegram,
    Discord,
    Slack,
    Email,
}

impl Service {
    const ALL: [Self; 4] = [Self::Telegram, Self::Discord, Self::Slack, Self::Email];
    fn id(self) -> &'static str {
        match self {
            Self::Telegram => "telegram",
            Self::Discord => "discord",
            Self::Slack => "slack",
            Self::Email => "email",
        }
    }
    fn title(self) -> &'static str {
        match self {
            Self::Telegram => "Telegram",
            Self::Discord => "Discord",
            Self::Slack => "Slack",
            Self::Email => "Email",
        }
    }
    fn file(self, state: &Path, kind: &str) -> PathBuf {
        state.join("chat").join(format!("{}.{kind}", self.id()))
    }
    /// Whether this device is a chat linked through this service.
    fn owns(self, device: &Device) -> bool {
        let login = device.login.as_deref().and_then(|l| l.split_once(':'));
        login.is_some_and(|(service, _)| service == self.id())
    }
}

#[derive(clap::Subcommand)]
pub enum Action {
    /// Connect a bot or mailbox that you own. Reads its token from stdin.
    Add(Add),
    /// Make a one-time code that links your own chat.
    Link { service: Service },
    /// Show connected services and linked chats. Never prints a token.
    List,
    /// Disconnect a service, forget its token and unlink its chats.
    Remove { service: Service },
}

#[derive(clap::Args)]
pub struct Add {
    service: Service,
    /// Your user ID in Discord or Slack, or your own email address.
    #[arg(long, required_if_eq_any([("service", "discord"), ("service", "slack"), ("service", "email")]))]
    person: Option<String>,
    /// Incoming mail server, if Spool does not know your provider.
    #[arg(long, requires = "smtp")]
    imap: Option<String>,
    #[arg(long, requires = "imap")]
    smtp: Option<String>,
    #[arg(long, hide = true)]
    chat_adapter: Option<PathBuf>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    version: u8,
    service: Service,
    secret: String,
    person: Option<String>,
    /// Makes a mailbox's address for Spool impossible to guess.
    tag: String,
    imap: Option<String>,
    smtp: Option<String>,
    name: String,
    link: String,
}

#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "snake_case", deny_unknown_fields)]
enum Event {
    Ready {
        name: String,
        link: String,
        chat: Option<String>,
    },
    Invite {
        link: String,
    },
    Trouble {
        state: String,
    },
    /// What had this notice is in the chat. Services say since when, and an older adapter
    /// does not.
    Arrived {
        notice: String,
        at: Option<u64>,
    },
    /// The adapter moved its reading position without a message to act on.
    Cursor {
        cursor: String,
    },
    Message(Message),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Message {
    id: String,
    sender: String,
    chat: String,
    at: u64,
    text: String,
    cursor: String,
}

/// The adapter's own words are a closed list. Nothing a service says gets here.
fn explain(state: &str) -> &'static str {
    match state {
        "bad_secret" => "The token or password was not accepted",
        "bad_person" => "That user ID or address is not right",
        "missing_scope" => "The app is missing a permission. Install it again from Spool’s link",
        "cannot_reach_you" => "The bot cannot message you yet. Add it to a server you are in",
        "used_elsewhere" => "Another program is using this bot",
        "blocked" => "You blocked this bot",
        "unsaved" => "Spool could not save its place in this chat. Check your computer’s disk",
        "unknown_mail_server" => "Add your provider’s mail servers with --imap and --smtp",
        "slow_down" => "The service asked Spool to slow down",
        "offline" => "The service cannot be reached",
        "refused" | "unexpected_reply" => "The service refused the request",
        _ => "The adapter stopped",
    }
}

/// Start the adapter. Its code and its secrets both travel over stdin, so
/// neither appears in a process list or an environment.
fn launch(adapter: Option<&Path>, setup: &Value) -> Result<Child> {
    let code = transport::with_runtime(&match adapter {
        Some(path) => fs::read_to_string(path)?,
        None => ADAPTER.to_owned(),
    });
    // A line cut inside a character must not stop the reader before the end.
    // Python only takes this before it reads anything.
    let boot = "import sys; sys.stdin.reconfigure(errors='replace'); \
        exec(compile(sys.stdin.read(int(sys.stdin.readline())), 'chat', 'exec'))";
    let mut command =
        transport::isolated_python(boot).context("Python 3 is needed for chat apps")?;
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // Not even a token meant for another part of Spool.
    command.envs(std::env::var_os("PATH").map(|path| ("PATH", path)));
    let mut child = command.spawn()?;
    let mut input = child.stdin.take().context("missing adapter input")?;
    input.write_all(format!("{}\n{code}{setup}\n", code.chars().count()).as_bytes())?;
    input.flush()?;
    child.stdin = Some(input);
    Ok(child)
}

fn setup(settings: &Settings, cursor: Option<String>, check: bool) -> Value {
    json!({"service":settings.service, "secret":settings.secret, "person":settings.person,
        "tag":settings.tag, "imap":settings.imap, "smtp":settings.smtp,
        "cursor":cursor, "check":check})
}

fn hidden(service: Service) -> Result<String> {
    let secret = crate::vault::hidden(if service == Service::Email {
        "app password"
    } else {
        "bot token"
    })?;
    ensure!(
        (8..=2048).contains(&secret.len()) && !secret.chars().any(char::is_control),
        "expected one token on stdin"
    );
    Ok(secret)
}

fn add(add: Add, state: &Path) -> Result<Value> {
    let service = add.service;
    let mut settings = Settings {
        version: 1,
        service,
        secret: hidden(service)?,
        person: add.person,
        tag: secret()?[..12].to_owned(),
        imap: add.imap,
        smtp: add.smtp,
        name: String::new(),
        link: String::new(),
    };
    // Try it before keeping it, so a typing error shows up now.
    let mut child = launch(add.chat_adapter.as_deref(), &setup(&settings, None, true))?;
    let output = child.stdout.take().context("missing adapter output")?;
    let (send, lines) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(output.take(64 * 1024))
            .lines()
            .map_while(Result::ok)
        {
            let _ = send.send(line);
        }
    });
    let end = Instant::now() + Duration::from_secs(60);
    let mut open = None;
    let result = loop {
        let line = match lines.recv_timeout(end.saturating_duration_since(Instant::now())) {
            Ok(line) => line,
            Err(mpsc::RecvTimeoutError::Timeout) => break Err("offline".to_owned()),
            Err(mpsc::RecvTimeoutError::Disconnected) => break Err("stopped".to_owned()),
        };
        match serde_json::from_str(&line) {
            Ok(Event::Ready { name, link, .. }) => break Ok((name, link)),
            Ok(Event::Invite { link }) => open = Some(link),
            Ok(Event::Trouble { state }) => break Err(state),
            _ => break Err("unexpected_reply".to_owned()),
        }
    };
    let _ = child.kill();
    let _ = child.wait();
    match result {
        Ok((name, link)) => (settings.name, settings.link) = (name, link),
        // The token works, but the bot shares no server with its owner yet.
        // Keep it, so that only the invitation is left to do.
        Err(state) if state == "cannot_reach_you" && open.is_some() => {
            settings.link = open.clone().unwrap_or_default();
        }
        Err(state) => bail!("{}", explain(&state)),
    }
    fs::create_dir_all(state.join("chat"))?;
    // It holds a token, and the project's own ignore file may not know Spool.
    fs::write(state.join("chat/.gitignore"), "*\n")?;
    let _ = fs::remove_file(service.file(state, "cursor"));
    let _ = fs::remove_file(service.file(state, "state"));
    // The last minutes of the chat are read again, and what was done there is done. Another bot
    // or person has other messages.
    let bot = |of: &Settings| {
        let id = of.secret.split(':').next().unwrap_or_default().to_owned();
        (
            of.person.clone(),
            (service == Service::Telegram).then_some(id),
        )
    };
    let before = self::settings(service, state).ok().flatten();
    if before.is_none_or(|before| bot(&before) != bot(&settings)) {
        let _ = fs::remove_file(service.file(state, "seen"));
    }
    // The same private file mode as every other record here.
    save(&service.file(state, "json"), &settings)?;
    let mut report = link(service, state)?;
    report["invite"] = json!(open);
    Ok(report)
}

fn settings(service: Service, state: &Path) -> Result<Option<Settings>> {
    let path = service.file(state, "json");
    if !path.try_exists()? {
        return Ok(None);
    }
    Ok(Some(spec::read(&path)?))
}

fn link(service: Service, state: &Path) -> Result<Value> {
    let settings = settings(service, state)?.with_context(|| {
        format!(
            "{} is not connected yet. Run `spool remote chat add {}` first",
            service.title(),
            service.id()
        )
    })?;
    let (code, expires_at) = invite(state, None)?;
    // Telegram and mail can carry the code themselves, so it is one tap.
    let link = match service {
        Service::Telegram => format!("{}?start={code}", settings.link),
        Service::Email => format!("{}&body={code}", settings.link),
        _ => settings.link,
    };
    let rows = picture(&link)?;
    if std::io::stderr().is_terminal() {
        eprintln!("{}\n{link}\nCode: {}", super::blocks(&rows), spaced(&code));
    }
    Ok(
        json!({"version":1, "service":service, "name":settings.name, "link":link,
        "code":spaced(&code), "expires_at":expires_at, "qr":rows, "serving":super::serving(state)}),
    )
}

fn list(state: &Path) -> Result<Value> {
    let book = load(state)?;
    let serving = super::serving(state);
    let mut rows = Vec::new();
    for service in Service::ALL {
        let Some(settings) = settings(service, state)? else {
            continue;
        };
        let live: Value = fs::read(service.file(state, "state"))
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or(Value::Null);
        let status = if serving {
            live["state"].as_str().unwrap_or("starting")
        } else {
            "off"
        };
        let linked: Vec<_> = book
            .devices
            .iter()
            .filter(|d| service.owns(d))
            .map(|d| json!({"id":d.id, "paired_at":d.paired_at, "seen_at":d.seen_at, "muted":d.muted}))
            .collect();
        rows.push(json!({"service":service, "name":settings.name, "link":settings.link,
            "state":status, "problem":live["problem"].as_str().filter(|_| serving), "linked":linked}));
    }
    let more = rows.is_empty().then_some("spool remote chat add telegram");
    Ok(json!({"version":1, "serving":serving, "services":rows, "more":more}))
}

pub(super) fn run(action: Action, state: &Path) -> Result<Value> {
    match action {
        Action::Add(options) => add(options, state),
        Action::Link { service } => link(service, state),
        Action::List => list(state),
        Action::Remove { service } => {
            for kind in ["json", "cursor", "state", "seen"] {
                match fs::remove_file(service.file(state, kind)) {
                    Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                        return Err(err.into());
                    }
                    _ => {}
                }
            }
            edit(state, |book| {
                book.devices.retain(|d| !service.owns(d));
                Ok(())
            })?;
            list(state)
        }
    }
}

/// One running adapter.
pub(super) struct Line {
    service: Service,
    input: Mutex<Option<ChildStdin>>,
    child: Mutex<Option<Child>>,
    ended: AtomicBool,
    /// The service did not take the token or password.
    refused: AtomicBool,
}

impl Line {
    fn write(&self, row: &Value) {
        if let Some(input) = &mut *self.input.lock().expect("chat line") {
            let _ = writeln!(input, "{row}").and_then(|()| input.flush());
        }
    }
    fn send(&self, chat: &str, text: &str, reply: &str) {
        self.write(&json!({"chat":chat, "text":text, "reply":reply}));
    }
    /// How far its clock and the one of this computer can be apart. A mail has the time of
    /// whoever wrote it, and takes a while. The others say when a word arrived there.
    fn blur(&self) -> u64 {
        match self.service {
            Service::Email => 60,
            _ => 0,
        }
    }
    /// Wait until what it already read has been handled. Kill it if it stays.
    fn stop(&self) {
        let wait = || {
            let deadline = Instant::now() + STOP;
            while !self.ended.load(Ordering::Acquire) && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(20));
            }
            self.ended.load(Ordering::Acquire)
        };
        // The adapter finishes what it was given, then leaves.
        self.input.lock().expect("chat line").take();
        if !wait() {
            if let Some(child) = self.child.lock().expect("chat child").as_mut() {
                let _ = child.kill();
            }
            wait();
        }
    }
    /// How long after this one began another may try the same settings.
    fn rest(&self) -> Duration {
        match self.refused.load(Ordering::Acquire) {
            true => REFUSED,
            false => RETRY,
        }
    }
    fn heard(&self, trouble: &str) {
        let refused = trouble == "bad_secret";
        self.refused.store(refused, Ordering::Release);
    }
    /// The reader has consumed every line. Reap the process, then say so.
    fn finish(&self) {
        let child = self.child.lock().expect("chat child").take();
        if let Some(mut child) = child {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.ended.store(true, Ordering::Release);
    }
}

pub(super) type Lines = Arc<Mutex<BTreeMap<Service, Arc<Line>>>>;

/// Follow the connected services for as long as the server runs, so one can
/// be added or removed without starting over.
pub(super) fn watch(server: &Arc<Server>) {
    for follow in [supervise, herald] {
        let server = Arc::downgrade(server);
        thread::spawn(move || follow(&server));
    }
}

fn supervise(server: &Weak<Server>) {
    let mut known: BTreeMap<Service, (String, Instant)> = BTreeMap::new();
    while let Some(server) = server.upgrade() {
        for service in Service::ALL {
            let raw = fs::read_to_string(service.file(&server.state, "json")).ok();
            let print = raw.as_deref().map(digest);
            let previous = {
                let mut open = server.lines.lock().expect("chat lines");
                let old = known.get(&service);
                let same = old.map(|(p, _)| p) == print.as_ref();
                let line = open.get(&service);
                let live = line.is_some_and(|line| !line.ended.load(Ordering::Acquire));
                let rest = line.map_or(RETRY, |line| line.rest());
                if same && (print.is_none() || live) {
                    continue;
                }
                // A line that failed waits its turn. New settings start at once.
                if same && old.is_some_and(|(_, at)| at.elapsed() < rest) {
                    continue;
                }
                open.remove(&service)
            };
            // It can still be reading. Wait until that copy has finished.
            if let Some(line) = previous {
                line.stop();
            }
            known.remove(&service);
            let (Some(raw), Some(print)) = (raw, print) else {
                continue;
            };
            known.insert(service, (print, Instant::now()));
            let started = serde_json::from_str::<Settings>(&raw)
                .map_err(anyhow::Error::from)
                .and_then(|settings| connect(&server, &settings));
            match started {
                Ok(line) => {
                    let mut lines = server.lines.lock().expect("chat lines");
                    lines.insert(service, line);
                }
                Err(_) => server.chat_state(service, "stopped"),
            }
        }
        drop(server);
        thread::sleep(GLANCE);
    }
}

/// The cursor is on disk before the adapter may move a position the service
/// itself forgets. A crash before this rereads. It does not skip.
fn commit(server: &Server, line: &Line, cursor: &str) -> bool {
    if !line.service.file(&server.state, "json").exists() {
        return false;
    }
    if fs::write(line.service.file(&server.state, "cursor"), cursor).is_err() {
        return false;
    }
    line.write(&json!({"ack": cursor}));
    true
}

/// True the first time this id is handled. The record survives a restart.
/// An error means it could not be recorded, so it must not act.
fn claim(state: &Path, service: Service, id: &str) -> Result<bool> {
    static GATE: Mutex<()> = Mutex::new(());
    let _gate = GATE.lock().expect("chat seen");
    let path = service.file(state, "seen");
    let mut ids: Vec<String> = fs::read(&path)
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default();
    if ids.iter().any(|seen| seen == id) {
        return Ok(false);
    }
    ids.push(id.to_owned());
    if ids.len() > SEEN {
        ids.drain(0..ids.len() - SEEN);
    }
    save(&path, &ids)?;
    Ok(true)
}

fn connect(server: &Arc<Server>, settings: &Settings) -> Result<Arc<Line>> {
    let service = settings.service;
    let cursor = fs::read_to_string(service.file(&server.state, "cursor")).ok();
    let mut child = launch(
        server.options.chat_adapter.as_deref(),
        &setup(settings, cursor, false),
    )?;
    let output = child.stdout.take().context("missing adapter output")?;
    let line = Arc::new(Line {
        service,
        input: Mutex::new(child.stdin.take()),
        child: Mutex::new(Some(child)),
        ended: AtomicBool::new(false),
        refused: AtomicBool::new(false),
    });
    server.chat_state(service, "starting");
    let (server, mine) = (Arc::downgrade(server), line.clone());
    thread::spawn(move || {
        let mut strangers = HashSet::new();
        let mut silent = true;
        for row in BufReader::new(output).lines().map_while(Result::ok) {
            let (Some(server), Ok(event)) = (server.upgrade(), serde_json::from_str(&row)) else {
                continue;
            };
            silent = false;
            match event {
                Event::Ready { name, link, chat } => {
                    server.chat_state(service, "ready");
                    server.chat_named(service, name, link);
                    if let Some(chat) = chat {
                        server.greet(&mine, &chat);
                    }
                }
                Event::Trouble { state } => {
                    mine.heard(&state);
                    server.chat_state(service, &state);
                }
                Event::Invite { .. } => {}
                Event::Arrived { notice, at } => server.arrived(&notice, at),
                Event::Cursor { cursor } => {
                    let _ = commit(&server, &mine, &cursor);
                }
                Event::Message(message) => {
                    if commit(&server, &mine, &message.cursor) {
                        server.hear(&mine, message, &mut strangers);
                    } else if service.file(&server.state, "json").exists() {
                        // A later cursor would skip this message. Start again
                        // from the last one saved, and read it then.
                        server.chat_state(service, "unsaved");
                        break;
                    }
                }
            }
        }
        // Without a word from it, nobody would hear that it cannot start.
        // An empty input is a line that this server ended itself.
        let ours = mine.input.lock().expect("chat line").is_none();
        if let Some(server) = server.upgrade().filter(|_| silent && !ours) {
            server.chat_state(service, "stopped");
        }
        mine.finish();
    });
    Ok(line)
}

#[derive(Debug, PartialEq)]
enum Order {
    Help,
    Status,
    Usage,
    News,
    Jobs,
    Inbox,
    /// Give this answer to these entries.
    Answer(String, String),
    /// Do this step of this turn of the leader.
    Step(String, usize),
    /// Nobody can tell which list this number is from. Show the last one, which is of this
    /// turn of the leader or else what waits.
    Unclear(Option<String>),
    Run(u8),
    Control(&'static str),
    Job(&'static str, String),
    Note(String, String),
    Mute(bool),
    Unlink,
    Ask,
}

/// The first line, if nothing of a person stands below it. Only a mail signature may
/// follow, after an empty line or its own "--".
fn alone(text: &str) -> Option<&str> {
    let mut lines = text.trim().lines();
    let first = lines.next().unwrap_or_default().trim();
    let more = lines.next().is_some_and(|l| !matches!(l.trim(), "" | "--"));
    (!more).then_some(first)
}

/// Only a message that is exactly a command acts as one. Anything longer or
/// looser is a question for the leader, who can suggest but never act.
fn order(text: &str) -> Order {
    let first = text.trim().lines().next().unwrap_or_default().trim();
    let bare = first
        .strip_prefix('/')
        .unwrap_or(first)
        .trim_end_matches(['.', '!', '?']);
    let lower = bare.to_ascii_lowercase();
    let words: Vec<_> = lower.split_whitespace().collect();
    // IDs keep the case they were written in.
    let written: Vec<_> = bare.split_whitespace().collect();
    // Only a note goes on below its first line.
    if alone(text).is_none() && words.first() != Some(&"note") {
        return Order::Ask;
    }
    match words[..] {
        ["help" | "commands"] => Order::Help,
        // Telegram sends this by itself when a chat opens.
        ["start"] if first.starts_with('/') => Order::Help,
        ["status"] => Order::Status,
        ["usage" | "limits"] => Order::Usage,
        ["news"] => Order::News,
        ["jobs" | "queue"] => Order::Jobs,
        ["inbox"] => Order::Inbox,
        ["run" | "start"] => Order::Run(0),
        ["run" | "start", hours] | ["run" | "start", hours, "h" | "hour" | "hours"] => {
            let digits = hours.strip_suffix('h').unwrap_or(hours);
            digits
                .parse()
                .ok()
                .filter(|h| *h > 0)
                .map_or(Order::Ask, Order::Run)
        }
        ["pause"] => Order::Control("pause"),
        ["resume"] => Order::Control("resume"),
        ["stop"] => Order::Control("checkpoint"),
        ["cancel", _] => Order::Job("cancel", written[1].into()),
        ["retry", _] => Order::Job("retry", written[1].into()),
        ["note", _, ..] => {
            // The note keeps its own spacing and every later line. It may
            // start on one.
            let rest = text.trim().trim_start_matches('/').trim_start()[4..].trim_start();
            let (id, note) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            if note.trim().is_empty() {
                Order::Ask
            } else {
                Order::Note(id.into(), note.trim().into())
            }
        }
        ["mute"] => Order::Mute(true),
        ["unmute"] => Order::Mute(false),
        ["unlink"] => Order::Unlink,
        _ => Order::Ask,
    }
}

/// A pairing code, however a person or a link wrote it.
fn offered(text: &str) -> Option<String> {
    let first = text.trim().lines().next()?.trim();
    let first = first.strip_prefix("/start").unwrap_or(first);
    let code = tidy(first);
    (code.len() == 8 && code.bytes().all(|b| super::ALPHABET.contains(&b))).then_some(code)
}

fn plural(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

fn span(seconds: u64) -> String {
    match seconds {
        86_400.. => format!("{}d {}h", seconds / 86_400, seconds % 86_400 / 3600),
        3600.. => format!("{}h {}m", seconds / 3600, seconds % 3600 / 60),
        _ => format!("{}m", seconds.div_ceil(60).max(1)),
    }
}

fn count(state: &Value, name: &str) -> usize {
    state["queue"]["counts"][name].as_u64().unwrap_or(0) as usize
}

/// The same with every earlier version of the pool. To edit the pool undoes no work.
fn count_ever(state: &Value, name: &str) -> usize {
    state["queue"]["all_counts"][name].as_u64().unwrap_or(0) as usize
}

/// The jobs that go on by themselves while the queue runs.
fn waiting(state: &Value) -> usize {
    let states = ["queued", "blocked", "paused", "uncertain", "interrupted"];
    states.iter().map(|name| count(state, name)).sum()
}

/// Results in the order a person wants them.
fn totals(verified: usize, trouble: usize, waiting: usize) -> String {
    // Verdicts and changes that the loop refused passed their checks as well.
    let mut parts = vec![plural(verified, "verified job")];
    if trouble > 0 {
        parts.push(format!("{trouble} need a look"));
    }
    if waiting > 0 {
        parts.push(format!("{waiting} waiting"));
    }
    parts.join(", ")
}

/// The disks that hold new jobs back: the computer, whether it is `full` or still
/// `cleaning`, and the words for it.
fn disks(state: &Value) -> impl Iterator<Item = (&str, &str, &str)> {
    let holds = state["queue"]["storage"].as_object().into_iter().flatten();
    holds.filter_map(|(host, hold)| {
        Some((
            host.as_str(),
            hold["status"].as_str()?,
            hold["words"].as_str()?,
        ))
    })
}

/// What stands still, the most expensive first.
fn stands(state: &Value) -> impl Iterator<Item = &Value> {
    state["still"].as_array().into_iter().flatten()
}

fn said<'a>(row: &'a Value, key: &str) -> &'a str {
    row[key].as_str().unwrap_or_default()
}

fn status_text(state: &Value) -> String {
    let still: String = stands(state)
        .map(|row| format!("{}\n\n", said(row, "says")))
        .collect();
    let open: Vec<_> = state["runs"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|run| {
            run["calls"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|c| c["outcome"] == "working")
                .map(|c| {
                    format!(
                        "{} on {}, {}",
                        c["worker"].as_str().unwrap_or("An agent"),
                        run["job"].as_str().unwrap_or("a job"),
                        span(now().saturating_sub(c["start"].as_u64().unwrap_or_else(now)))
                    )
                })
        })
        .collect();
    let queue = &state["queue"];
    let mut text = if !open.is_empty() {
        format!(
            "{} working\n{}",
            plural(open.len(), "agent"),
            open.join("\n")
        )
    } else if queue["consumer_active"] == true {
        "Between jobs".to_owned()
    } else {
        "Nothing is running".to_owned()
    };
    if queue["paused"] == true {
        text += "\nThe queue is paused. Send “resume” to continue";
    } else if queue["hold"]["until"].as_u64().is_some() {
        text += "\nNew jobs wait while a program is updated";
    } else if queue["stopping"] == true {
        text += "\nStopping after the current step";
    }
    for (_, _, words) in disks(state) {
        text += "\n";
        text += words;
    }
    let trouble = count(state, "held") + count(state, "failed");
    format!(
        "{still}{text}\n\n{}",
        totals(count(state, "verified"), trouble, waiting(state))
    )
}

fn news_text(rows: &[Value], (read, unread): (bool, usize)) -> String {
    if rows.is_empty() {
        return match unread {
            _ if !read => {
                "Nothing is known about your tools yet, because no page was read. \
                 `spool news check` on your computer does that."
            }
            0 => "Nothing upstream needs you.",
            _ => {
                "There are new entries about your tools, and no agent read them yet. \
                 `spool news status` on your computer lists them."
            }
        }
        .into();
    }
    rows.iter()
        .take(5)
        .map(|f| {
            let part = |k: &str| f[k].as_str().unwrap_or_default();
            format!("{}: {}\n{}", part("tool"), part("summary"), part("advice"))
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn usage_text(state: &Value) -> String {
    let at = now();
    let mut rows: Vec<_> = state["allowances"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(id, w)| {
            let time = |key: &str| w[key].as_u64();
            let stale = w["failed"] == true
                || w["expired"] == true
                || ["valid_until", "reset_at", "expires_at"]
                    .iter()
                    .any(|k| time(k).is_some_and(|t| t <= at));
            let left = w["observed_remaining_bps"]
                .as_f64()
                .map(|bps| bps / 100.0)
                .or_else(|| {
                    let (used, limit) = (w["used"].as_f64()?, w["limit"].as_f64()?);
                    (w["kind"] != "observed" && limit > 0.0)
                        .then(|| (100.0 - used * 100.0 / limit).max(0.0))
                })
                .filter(|_| !stale);
            // A credit that ends does not come back.
            let ends = time("reset_at").map_or("ends", |_| "resets");
            let end = time("reset_at").or(time("expires_at"));
            // The end of one that nobody began only stands in.
            let unbegun = w["unbegun"] == true;
            let end = end.filter(|_| !unbegun);
            let when = match end.filter(|_| !stale) {
                Some(t) => format!(", {ends} in {}", span(t.saturating_sub(at))),
                None if unbegun => {
                    ", has not started. Its time begins with the first request".into()
                }
                None => String::new(),
            };
            let text = match left {
                Some(left) => format!("{id}: {left:.0}% left{when}"),
                None => format!("{id}: no current reading"),
            };
            (left.is_none(), end.unwrap_or(u64::MAX), text)
        })
        .collect();
    rows.sort();
    if rows.is_empty() {
        return "No allowances are tracked in this factory".into();
    }
    rows.into_iter().map(|r| r.2).collect::<Vec<_>>().join("\n")
}

fn jobs_text(state: &Value) -> String {
    let all = state["jobs"].as_array().map_or(0, Vec::len);
    let rows: Vec<_> = state["jobs"]
        .as_array()
        .into_iter()
        .flatten()
        .take(12)
        .map(|j| {
            format!(
                "{}: {}",
                j["id"].as_str().unwrap_or("?"),
                j["status"].as_str().unwrap_or("?").replace('_', " ")
            )
        })
        .collect();
    let before = state["queue"]["all_counts"].as_object();
    if !rows.is_empty() {
        let more = match all.saturating_sub(rows.len()) {
            0 => String::new(),
            // Only so many are read, so there can be more than that.
            more if all == LISTED => format!("\nAnd at least {more} more"),
            more => format!("\nAnd {more} more"),
        };
        rows.join("\n") + &more
    } else if before.is_some_and(|all| !all.is_empty()) {
        "No jobs since your pool changed".into()
    } else {
        "No jobs yet. Add one from your computer".into()
    }
}

impl Server {
    fn chat_state(&self, service: Service, state: &str) {
        let problem = (!matches!(state, "ready" | "starting")).then(|| explain(state));
        let _ = save(
            &service.file(&self.state, "state"),
            &json!({"state":state, "problem":problem, "at":now()}),
        );
    }

    /// A Discord bot learns its owner's chat only once they share a server.
    fn chat_named(&self, service: Service, name: String, link: String) {
        if let Ok(Some(mut found)) = settings(service, &self.state)
            && (&found.name, &found.link) != (&name, &link)
        {
            (found.name, found.link) = (name, link);
            let _ = save(&service.file(&self.state, "json"), &found);
        }
    }

    fn linked(&self, service: Service, sender: &str) -> Option<Device> {
        let mine = format!("{}:{sender}", service.id());
        let devices = load(&self.state).ok()?.devices;
        devices
            .into_iter()
            .find(|d| d.login.as_ref() == Some(&mine))
    }

    /// Discord and Slack open the chat themselves, so say what comes next.
    fn greet(&self, line: &Line, chat: &str) {
        let Ok(book) = load(&self.state) else { return };
        let waiting = book.pairing.is_some_and(|p| p.expires_at > now());
        let linked = book.devices.iter().any(|d| line.service.owns(d));
        if waiting && !linked && line.service != Service::Email {
            line.send(
                chat,
                "Reply with the code shown in Spool to link this chat.",
                "",
            );
        }
    }

    fn hear(self: &Arc<Self>, line: &Arc<Line>, message: Message, strangers: &mut HashSet<String>) {
        let service = line.service;
        // Disconnected a moment ago. The line closes on the next look.
        if !service.file(&self.state, "json").exists() {
            return;
        }
        let device = self.linked(service, &message.sender);
        // A stranger who had the hint hears no more, so there is nothing to record.
        let hinted = strangers.len() >= 32 || strangers.contains(&message.sender);
        if device.is_none() && hinted && offered(&message.text).is_none() {
            return;
        }
        // Recorded before it can act. A crash can lose one, and cannot repeat it.
        match claim(&self.state, service, &message.id) {
            Ok(true) => {}
            Ok(false) => return,
            Err(_) => {
                // The cursor has moved on, so only its sender can repeat it.
                if device.is_some() || offered(&message.text).is_some() {
                    line.send(
                        &message.chat,
                        "Spool could not record this message, so nothing was done. Check your computer’s disk, then send it again.",
                        &message.id,
                    );
                }
                return;
            }
        }
        let Some(device) = device else {
            if let Some(text) = self.introduce(service, &message, strangers) {
                line.send(&message.chat, &text, &message.id);
            }
            return;
        };
        let _ = self.seen(&device);
        if message.at + FRESH < now() {
            line.send(
                &message.chat,
                "This came too late, so nothing was done. Send it again if you still want it.",
                &message.id,
            );
            return;
        }
        if let Some(text) = self.relink(&message, &device) {
            line.send(&message.chat, &text, &message.id);
            return;
        }
        // Only a mail can be without any.
        if message.text.trim().is_empty() {
            line.send(
                &message.chat,
                "There are no words of yours in this mail, so nothing was done. Write them above the quoted text.",
                &message.id,
            );
            return;
        }
        let what = self.picked(&device, &message.text, message.at, line.blur());
        let what = what.unwrap_or_else(|| order(&self.spoken(&message.text)));
        if what != Order::Ask {
            // A person asking "status" means now, not up to a second ago.
            *self.cache.lock().expect("remote cache") = None;
            let said = self.obey(what, &device);
            *self.cache.lock().expect("remote cache") = None;
            self.reply(line, message, device, said);
            return;
        }
        // An answer can take minutes. "Stop" must still work meanwhile.
        let (server, line) = (self.clone(), line.clone());
        thread::spawn(move || {
            let done = Arc::new(AtomicBool::new(false));
            let (busy, wire, chat) = (done.clone(), line.clone(), message.chat.clone());
            thread::spawn(move || {
                while !busy.load(Ordering::Acquire) {
                    wire.write(&json!({"chat":chat, "typing":true}));
                    thread::sleep(Duration::from_secs(5));
                }
            });
            let said = server.consult(message.text.clone(), &device);
            done.store(true, Ordering::Release);
            server.reply_late(&line, message, device, said);
        });
    }

    fn reply(
        self: &Arc<Self>,
        line: &Arc<Line>,
        message: Message,
        device: Device,
        said: Result<Words>,
    ) {
        let said = said.unwrap_or_else(|err| short(&err).into());
        let mut row = json!({"chat":message.chat, "text":said.text, "reply":message.id});
        if let Some(answers) = said.list {
            self.lists(&device.id, "list", answers, &mut row);
        }
        line.write(&row);
        if let Some(later) = said.later {
            let (server, line) = (self.clone(), line.clone());
            thread::spawn(move || {
                let said = later(&server);
                *server.cache.lock().expect("remote cache") = None;
                server.reply_late(&line, message, device, said);
            });
        }
    }

    /// It may have been unlinked meanwhile. Then the answer is not for it.
    fn reply_late(
        self: &Arc<Self>,
        line: &Arc<Line>,
        message: Message,
        device: Device,
        said: Result<Words>,
    ) {
        let still = self.linked(line.service, &message.sender);
        if still.is_some_and(|d| d.id == device.id) {
            self.reply(line, message, device, said);
        }
    }

    /// What to say once this has ended. Until then, if it takes longer, that it has begun.
    fn in_time(
        &self,
        coming: Coming,
        end: impl FnOnce(&Self) -> Result<Words> + Send + 'static,
    ) -> Result<Words> {
        match coming.recv_timeout(SOON) {
            Ok(done) => done.and_then(|_| {
                *self.cache.lock().expect("remote cache") = None;
                end(self)
            }),
            Err(_) => Ok(Words {
                text: "It has begun. You hear here what comes of it.".into(),
                list: None,
                later: Some(Box::new(move |server| {
                    coming.recv()??;
                    end(server)
                })),
            }),
        }
    }

    /// A linked chat can be sent a new code. It uses the code up and stays linked.
    /// A link opened again carries a spent code, which is no question for an agent.
    fn relink(&self, message: &Message, device: &Device) -> Option<String> {
        let code = digest(&offered(&message.text)?);
        let used = edit(&self.state, |book| {
            let open = |p: &mut Pairing| p.code_sha256 == code && p.expires_at > now();
            let used = book.pairing.take_if(open).is_some();
            let found = book.devices.iter_mut().find(|d| d.id == device.id);
            if let Some(d) = found.filter(|_| used) {
                d.chat = Some(message.chat.clone());
            }
            Ok(used)
        });
        if !used.ok()? && !message.text.trim().starts_with("/start") {
            return None;
        }
        Some(format!(
            "This chat is already linked to {}. Send “help” to see what it can do",
            self.name()
        ))
    }

    fn introduce(
        &self,
        service: Service,
        message: &Message,
        strangers: &mut HashSet<String>,
    ) -> Option<String> {
        if message.at + FRESH < now() {
            return None;
        }
        if let Some(code) = offered(&message.text) {
            let login = format!("{}:{}", service.id(), message.sender);
            let chat = Some(message.chat.clone());
            return Some(
                match self.accept(&code, service.title(), Some(login), chat) {
                    Ok(_) => format!("This chat is linked to {}.\n\n{}", self.name(), self.help()),
                    Err(err) => short(&err),
                },
            );
        }
        // One hint each, and only to so many, so nobody can use the bot to
        // send themselves or others a stream of messages.
        (strangers.len() < 32 && strangers.insert(message.sender.clone())).then(|| {
            "This bot is private. To link this chat, send the code shown in Spool on your computer."
                .into()
        })
    }

    fn name(&self) -> String {
        self.pool
            .parent()
            .and_then(Path::file_name)
            .map_or("Spool".into(), |n| n.to_string_lossy().into_owned())
    }

    fn help(&self) -> String {
        let mut text = String::new();
        if !self.options.leader.is_empty() {
            text += "Ask the leader anything in your own words, or send one of these:\n\n";
        }
        text += "status: who is working on what\njobs: recent jobs\ninbox: what waits for you\nusage: what is left, and what the last 24 hours cost\nnews: what changed in the tools you use\n";
        if self.options.start {
            text += "run: work until the queue is empty\nrun 4h: work for four hours\n";
        }
        text + "pause, resume, stop\nnote JOB your message: steer a job\nretry JOB, cancel JOB\nmute, unmute: news about finished work and what waits for you\nunlink: disconnect this chat\n\nWrite here in the chat itself. No thread below a message is read."
    }

    fn state_now(&self) -> Result<Value> {
        Ok(serde_json::from_slice(&self.snapshot()?)?)
    }

    /// "Retry fix auth" is about the job `fix-auth`.
    fn spoken(&self, text: &str) -> String {
        let verb = text.trim_start_matches('/').split(' ').next();
        let verb = verb.unwrap_or_default().to_ascii_lowercase();
        if !["retry", "cancel", "note"].contains(&verb.as_str()) {
            return text.into();
        }
        let now = self.state_now().unwrap_or_default();
        let jobs = now["jobs"].as_array().into_iter().flatten();
        let ids = jobs.filter_map(|job| job["id"].as_str().map(str::to_owned));
        crate::words::Names::of(ids).fix(text)
    }

    fn obey(&self, order: Order, device: &Device) -> Result<Words> {
        let text = match order {
            Order::Help | Order::Ask => self.help(),
            Order::Status => status_text(&self.state_now()?),
            Order::Usage => {
                let (left, cost) = (usage_text(&self.state_now()?), self.cost()?);
                if cost.is_empty() {
                    left
                } else {
                    format!("{left}\n\nLast 24 hours\n{cost}")
                }
            }
            Order::News => news_text(
                &crate::news::brief(&self.state)?,
                crate::news::known_here(&self.state)?,
            ),
            Order::Jobs => jobs_text(&self.state_now()?),
            Order::Inbox => return Ok(asks(&tell::all(&self.inbox()?))),
            Order::Answer(ids, answer) => {
                let coming = self.settling(&ids, Said::Answer(answer), device)?;
                return self.in_time(coming, |server| {
                    Ok(asks(&tell::all(&server.inbox()?)).after("Done\n\n"))
                });
            }
            Order::Step(turn, n) => {
                let coming = self.stepping(&turn, n, false, device)?;
                return self.in_time(coming, move |server| {
                    Ok(server.offers(&server.turn(&turn)?).after("Done"))
                });
            }
            Order::Unclear(turn) => {
                let why = "It is not clear which list that is from, so nothing was done. This is \
                           what you can choose now.";
                return Ok(match turn {
                    Some(turn) => self.offers(&self.turn(&turn)?).after(why),
                    None => asks(&tell::all(&self.inbox()?)).after(&format!("{why}\n\n")),
                });
            }
            Order::Run(_) if self.paused() => {
                "The queue is paused, so nothing starts. Send “resume” first".into()
            }
            Order::Run(hours) => {
                self.start(hours, device)?;
                let what = match hours {
                    0 => "Working until the queue is empty".into(),
                    _ => format!("Working for {}", plural(hours.into(), "hour")),
                };
                what + &self.left_out(&[])
            }
            Order::Control(action) => {
                let works = self.working()?;
                self.control(action, None, device)?;
                match action {
                    "pause" if works => {
                        "Paused. Agents finish what they are doing, and nothing new starts"
                    }
                    "pause" => "Paused. Nothing new starts",
                    "resume" if works => "Resumed",
                    "resume" if self.options.start => {
                        "Resumed. Nobody works now. Send “run” to start work"
                    }
                    "resume" => "Resumed. Nobody works now. Start work on your computer",
                    _ if works => "Stopping after the current step",
                    _ => "Nothing is running. What was going to start by itself no longer does",
                }
                .into()
            }
            Order::Job(action, id) => {
                let soon = self.control(action, Some(id.clone()), device)?["soon"] == true;
                match action {
                    "retry" => format!("Queued {id}"),
                    _ if soon => format!("{id} is cancelled once its agent has ended"),
                    _ => format!("Cancelled {id}"),
                }
            }
            Order::Note(id, text) => {
                self.note(id.clone(), text, device)?;
                format!("Noted. The next agent call on {id} will see it")
            }
            Order::Mute(muted) => {
                edit(&self.state, |book| {
                    if let Some(d) = book.devices.iter_mut().find(|d| d.id == device.id) {
                        d.muted = muted;
                    }
                    Ok(())
                })?;
                if muted {
                    "Muted. You will only get answers"
                } else {
                    "You will hear when work finishes or needs you"
                }
                .into()
            }
            Order::Unlink => {
                edit(&self.state, |book| {
                    book.devices.retain(|d| d.id != device.id);
                    Ok(())
                })?;
                let mut numbers = self.numbers.lock().expect("chat numbers");
                numbers.remove(&device.id);
                self.keep(&numbers);
                drop(numbers);
                self.log(&device.id, "unlinked", None);
                "This chat is no longer linked".into()
            }
        };
        Ok(text.into())
    }

    fn paused(&self) -> bool {
        self.state.join("queue/paused").exists()
    }

    fn turn(&self, id: &str) -> Result<Value> {
        let turns = self.shown(self.turns()?);
        let mut turns = turns.as_array().into_iter().flatten();
        let turn = turns.find(|t| t["id"] == id).cloned();
        turn.context("The leader’s answer is on your computer")
    }

    /// The steps that the leader offers in this turn, each with a number that does it.
    fn offers(&self, turn: &Value) -> Words {
        let steps = turn["steps"].as_array().into_iter().flatten();
        let may =
            |step: &&Value| step["state"] == "offered" && (self.options.start || !begins(step));
        let steps: Vec<_> = steps.filter(may).collect();
        let answer =
            |step: &&Value| json!({"turn":turn["id"], "step":step["n"], "label":step["says"]});
        let list = Some(steps.iter().map(answer).collect());
        let row = |(n, step): (usize, &&Value)| {
            let mut row = format!("{}: {}", n + 1, said(step, "says"));
            if !said(step, "text").is_empty() {
                row += &format!(". “{}”", said(step, "text"));
            }
            if !said(step, "asks").is_empty() {
                row += &format!(". {}", said(step, "asks"));
            }
            row
        };
        let rows: Vec<_> = steps.iter().enumerate().map(row).collect();
        let text = match rows.is_empty() {
            true => String::new(),
            false => format!("\n\n{}\n\nSend a number to do that", rows.join("\n")),
        };
        Words {
            list,
            ..text.into()
        }
    }

    fn consult(&self, text: String, device: &Device) -> Result<Words> {
        if self.options.leader.is_empty() {
            let off = "Messaging the leader is turned off on your computer.";
            return Ok(format!("{off}\n\n{}", self.help()).into());
        }
        let left_out = self.left_out(&self.options.leader);
        let asked = self.ask(text, device);
        let id = asked.map_err(|err| anyhow::anyhow!("{}{left_out}", short(&err)))?;
        let turn = self.turn(&id)?;
        let answer = turn["answer"]
            .as_str()
            .context("The leader could not answer")?;
        // From now on a number means one of its steps. Without any it is meant for the leader.
        let mut offers = self.offers(&turn);
        if turn["status"] == "map" {
            offers.text = format!("Spool, from the map (no model called):\n\n{answer}{left_out}");
            return Ok(offers);
        }
        if !offers.text.is_empty() {
            return Ok(offers.after(answer));
        }
        // The leader only suggests. The person's own word starts anything.
        let next = match turn["action"].as_str() {
            Some("queue") if self.options.start => "run",
            Some("pause") => "pause",
            Some("resume") => "resume",
            Some("checkpoint" | "drain") => "stop",
            _ => return Ok(offers.after(answer)),
        };
        offers.text = format!("{answer}\n\nSend “{next}” to do that.");
        Ok(offers)
    }
}

/// How the queue stood at the last look that read it, and what the files said of it then.
type Stood = (Option<queue::Marks>, Value);

impl Server {
    /// How the queue stands. In a shift that goes on nobody asks for its numbers, and
    /// without one it is read again only once a file of it changed.
    fn queue_now<'a>(&self, read: &'a mut Option<Stood>) -> Option<&'a Value> {
        let working = self.working().ok()?;
        let marks = (!working).then(|| queue::marks(&self.state)).flatten();
        let same = read.as_ref().is_some_and(|(old, state)| {
            let same = working || marks.is_some() && *old == marks;
            same && state["queue"]["consumer_active"] == working
        });
        if !same {
            let state = || -> Result<Value> {
                let pool: spec::Pool = spec::read(&self.pool)?;
                let ledger = Ledger::load(&self.state)?;
                let pool = spec::hash(&pool)?;
                let (queue, _) = queue::activity(&self.state, &ledger, &pool, None, false)?;
                Ok(json!({"queue":queue}))
            };
            *read = Some((marks, state().ok()?));
        }
        read.as_ref().map(|(_, state)| state)
    }
}

/// What a chat knows of the finished work. It changes once the word about that has arrived,
/// so one that got lost, or an end of this server, only means that it comes later.
#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(super) struct Told {
    verified: usize,
    failed: usize,
    /// A shift went on since then.
    worked: bool,
    /// When a word about that was sent of which nobody knows yet whether it arrived.
    #[serde(skip)]
    sent: u64,
}
const TOLD: &str = "chat/told.json";

pub(super) fn told(state: &Path) -> BTreeMap<String, Told> {
    let raw = fs::read(state.join(TOLD)).ok();
    raw.and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default()
}

/// Tell linked chats when a shift ends or everything stands still. Nothing is sent
/// about work that was already over when the chat was linked. What waits for the
/// person is told with the phones.
fn herald(server: &Weak<Server>) {
    let mut last: Option<bool> = None;
    let mut still: BTreeSet<String> = BTreeSet::new();
    let mut looked = Instant::now();
    let mut read = None;
    while let Some(server) = server.upgrade() {
        // Look at once when a shift has started or ended, and until there is
        // a first reading to compare with.
        if last.is_some() && looked.elapsed() < LOOK && server.working().ok() == last {
            drop(server);
            thread::sleep(GLANCE);
            continue;
        }
        looked = Instant::now();
        // What ends in quiet hours is told after them, all of it at once.
        if last.is_some() && tell::silent(&server.state) {
            drop(server);
            thread::sleep(LOOK);
            continue;
        }
        if server.lines.lock().expect("chat lines").is_empty() {
            (last, read) = (None, None);
        } else if let Some(state) = server.queue_now(&mut read) {
            let working = state["queue"]["consumer_active"] == true;
            // A long standstill is told once. An agent that rests and a crash hold up nobody.
            let long = |row: &&Value| {
                let since = row["since"].as_u64().unwrap_or(u64::MAX);
                let long = match said(row, "kind") {
                    "worker" | "crash" | "newest" => return false,
                    // By then the other one has started it again if it can.
                    "ended" => 60,
                    _ => LONG,
                };
                since.saturating_add(long) <= now()
            };
            let stills = stills(&crate::still::told(&server.state).unwrap_or_default());
            let rows: Vec<_> = stills.iter().filter(long).collect();
            let new = rows
                .iter()
                .filter(|row| last.is_some() && !still.contains(said(row, "id")));
            let news: Vec<_> = new.map(|row| said(row, "says").to_owned()).collect();
            still = rows.iter().map(|row| said(row, "id").to_owned()).collect();
            server.tell(&news, state, working);
            last = Some(working);
        }
        drop(server);
        thread::sleep(GLANCE);
    }
}

/// What a chat hears, and the answers that have a number in it. Without a list the
/// numbers of the last one go on.
struct Words {
    text: String,
    list: Option<Vec<Value>>,
    /// What to wait for, and to say after that.
    later: Option<Later>,
}
type Later = Box<dyn FnOnce(&Server) -> Result<Words> + Send>;

impl From<String> for Words {
    fn from(text: String) -> Self {
        Self {
            text,
            list: None,
            later: None,
        }
    }
}

impl Words {
    fn after(mut self, first: &str) -> Self {
        self.text.insert_str(0, first);
        self
    }
}

/// The answers that had a number in one message to a chat.
#[derive(Serialize, Deserialize)]
pub(super) struct Listed {
    notice: String,
    sent: u64,
    /// Since when it is in the chat, by the clock of the service. Nothing means that nobody
    /// knows whether it is there.
    at: Option<u64>,
    answers: Vec<Value>,
}

/// The last lists of each chat, by its device, the newest at the end.
pub(super) type Numbers = BTreeMap<String, Vec<Listed>>;
const NUMBERS: &str = "chat/numbers.json";

/// As they were when this last ran, because the messages are still there too.
pub(super) fn numbers(state: &Path) -> Numbers {
    let path = state.join(NUMBERS);
    let raw = fs::read(&path).ok();
    let kept = raw.and_then(|raw| serde_json::from_slice::<BTreeMap<String, Value>>(&raw).ok());
    let devices = load(state).map(|book| book.devices).unwrap_or_default();
    // An older Spool kept only the answers of the last list, from when that arrived.
    let saved = || {
        let saved = fs::metadata(&path).and_then(|file| file.modified()).ok()?;
        let since = saved.duration_since(std::time::UNIX_EPOCH).ok()?;
        Some(since.as_secs())
    };
    let lists = |kept: Value| {
        serde_json::from_value(kept.clone()).unwrap_or_else(|_| {
            let answers = kept.as_array().cloned().unwrap_or_default();
            let sent = saved().unwrap_or(0);
            let notice = String::new();
            vec![Listed {
                notice,
                sent,
                at: Some(sent),
                answers,
            }]
        })
    };
    let kept = kept.unwrap_or_default().into_iter();
    kept.filter(|(id, _)| devices.iter().any(|d| d.id == *id))
        .map(|(id, kept)| (id, lists(kept)))
        .collect()
}

fn answers(notice: &Value) -> Vec<Value> {
    notice["answers"].as_array().cloned().unwrap_or_default()
}

/// How much waits and of what kind. What is asked stays out of it, because the chat
/// service keeps what it carries. An answer that needs no reading has a number.
fn asked(notice: &Value) -> String {
    let said = |row: &Value, key: &str| row[key].as_str().unwrap_or_default().to_owned();
    let title = said(notice, "title");
    if notice["count"] == 0 {
        return title;
    }
    let answers = notice["answers"].as_array().into_iter().flatten();
    let numbers = answers.enumerate();
    let numbers: String = numbers
        .map(|(n, answer)| format!("{}: {}\n", n + 1, said(answer, "label")))
        .collect();
    let (gap, how) = match numbers.is_empty() {
        true => ("", "Read and answer it"),
        false => ("\n", "Send a number, or read and answer it"),
    };
    let body = said(notice, "body");
    format!("{title}\n{body}\n\n{numbers}{gap}{how} in Spool, on your computer or its phone page")
}

/// What waits, with the answers that have a number in it.
fn asks(notice: &Value) -> Words {
    Words {
        list: Some(answers(notice)),
        ..asked(notice).into()
    }
}

/// What the number or the words in this message do in such a list.
fn stands_for(text: &str, answers: &[Value]) -> Option<Order> {
    let words = |answer: &&Value| {
        let label = said(answer, "label").to_lowercase();
        label.split(", all ").next() == Some(text)
    };
    let number = text.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
    let answer = match number {
        Some(n) => answers.get(n)?,
        None => answers.iter().find(words)?,
    };
    let part = |key: &str| answer[key].as_str().map(str::to_owned);
    if let Some(turn) = part("turn") {
        return Some(Order::Step(turn, answer["step"].as_u64()? as usize));
    }
    Some(Order::Answer(part("ids")?, part("id")?))
}

/// What was chosen with this message, written at that time. It is from the list that was the
/// last one in the chat then. Where several can be meant, it has to be the same in all.
fn chosen(lists: &[Listed], text: &str, at: u64, blur: u64) -> Option<Order> {
    let mut ways: Vec<Order> = vec![];
    for list in lists.iter().rev() {
        // One of which nobody knows can be there from when it was sent.
        let (since, sure) = match list.at {
            Some(there) => (there, there.saturating_add(blur) < at),
            None => (list.sent, false),
        };
        if since > at.saturating_add(blur) {
            continue;
        }
        let way = stands_for(text, &list.answers);
        let old = sure && since.saturating_add(DAY) < at;
        ways.extend(way.filter(|way| !ways.contains(way)));
        if old && !ways.is_empty() || ways.len() > 1 {
            let last = lists.last().and_then(|list| list.answers.first());
            return Some(Order::Unclear(
                last.and_then(|answer| answer["turn"].as_str().map(Into::into)),
            ));
        }
        if sure {
            break;
        }
    }
    ways.pop()
}

impl Server {
    /// The same without having been asked.
    pub(super) fn notify(&self, device: &Device, notice: &Value) {
        if let Some((line, chat)) = self.way_to(device) {
            let mut row = json!({"chat":chat, "text":asked(notice)});
            self.lists(&device.id, "news", answers(notice), &mut row);
            line.write(&row);
        }
    }

    /// This message has a list. Its numbers count once it is in the chat, which the adapter
    /// says with the notice.
    fn lists(&self, device: &str, what: &str, answers: Vec<Value>, row: &mut Value) {
        let mut numbers = self.numbers.lock().expect("chat numbers");
        let lists = numbers.entry(device.to_owned()).or_default();
        let (sent, last) = (now(), lists.last());
        let n = last.and_then(|list| list.notice.rsplit(' ').next()?.parse().ok());
        let notice = format!("{what} {device} {}", n.unwrap_or(0u64) + 1);
        (row["notice"], row["stamp"]) = (json!(notice), json!(true));
        lists.push(Listed {
            notice,
            sent,
            at: None,
            answers,
        });
        let old = lists.len().saturating_sub(LISTS);
        lists.drain(..old);
        self.keep(&numbers);
    }

    fn keep(&self, numbers: &Numbers) {
        // Without the file they only end with this process.
        let _ = save(&self.state.join(NUMBERS), numbers);
    }

    fn arrived(&self, notice: &str, at: Option<u64>) {
        let mut parts = notice.split(' ');
        let (Some(what), Some(device)) = (parts.next(), parts.next()) else {
            return;
        };
        let mut numbers = self.numbers.lock().expect("chat numbers");
        let mut lists = numbers.get_mut(device).into_iter().flatten();
        if let Some(list) = lists.find(|list| list.notice == notice) {
            list.at = Some(at.unwrap_or_else(now));
            self.keep(&numbers);
        }
        drop(numbers);
        match what {
            // If that fails, it is only said twice.
            "news" => drop(tell::arrived(&self.state, device, true)),
            "stop" => self.stopped(device, parts.filter_map(|n| n.parse().ok())),
            _ => {}
        }
    }

    /// The answer that a number or its words stand for in this chat.
    fn picked(&self, device: &Device, text: &str, at: u64, blur: u64) -> Option<Order> {
        let text = alone(text)?
            .trim_end_matches(['.', '!', ')'])
            .to_lowercase();
        let numbers = self.numbers.lock().expect("chat numbers");
        chosen(numbers.get(&device.id)?, &text, at, blur)
    }

    /// The way to this chat, if its service is connected.
    fn way_to(&self, device: &Device) -> Option<(Arc<Line>, String)> {
        let lines = self.lines.lock().expect("chat lines");
        let there =
            |line: &&Arc<Line>| line.service.owns(device) && !line.ended.load(Ordering::Acquire);
        Some((lines.values().find(there)?.clone(), device.chat.clone()?))
    }

    /// Send this news to each chat, and what came of the work since it last heard of that.
    fn tell(&self, news: &[String], state: &Value, working: bool) {
        let Ok(book) = load(&self.state) else { return };
        let now_there = Told {
            verified: count_ever(state, "verified"),
            failed: count_ever(state, "held") + count_ever(state, "failed"),
            worked: working,
            sent: 0,
        };
        let mut told = self.told.lock().expect("chat told");
        let before = told.clone();
        told.retain(|id, _| book.devices.iter().any(|d| d.id == *id));
        for device in book.devices.iter().filter(|d| d.chat.is_some()) {
            let knows = told.entry(device.id.clone()).or_insert(now_there);
            if device.muted {
                *knows = now_there;
                continue;
            }
            knows.worked |= working;
            let mut news = news.to_vec();
            let Some((line, chat)) = self.way_to(device) else {
                continue;
            };
            let mut row = json!({"chat":chat, "reply":""});
            if !working {
                // One that failed and was let go on can fail once more.
                knows.verified = knows.verified.min(now_there.verified);
                knows.failed = knows.failed.min(now_there.failed);
                let (verified, failed) = (now_there.verified, now_there.failed);
                let owed = knows.worked || (knows.verified, knows.failed) != (verified, failed);
                if owed && went_by(knows.sent, tell::PAUSE, now()) {
                    let done = totals(
                        verified - knows.verified,
                        failed - knows.failed,
                        waiting(state),
                    );
                    news.push(format!("Work has stopped. {done}"));
                    row["notice"] = json!(format!("stop {} {verified} {failed}", device.id));
                    knows.sent = now();
                }
            }
            if !news.is_empty() {
                row["text"] = json!(news.join("\n\n"));
                line.write(&row);
            }
        }
        if *told != before {
            let _ = save(&self.state.join(TOLD), &*told);
        }
    }

    /// The word that work has stopped is there, with these numbers.
    fn stopped(&self, device: &str, mut numbers: impl Iterator<Item = usize>) {
        let (Some(verified), Some(failed)) = (numbers.next(), numbers.next()) else {
            return;
        };
        let mut told = self.told.lock().expect("chat told");
        if let Some(knows) = told.get_mut(device) {
            *knows = Told {
                verified,
                failed,
                worked: false,
                sent: 0,
            };
            let _ = save(&self.state.join(TOLD), &*told);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_exact_commands_act_and_everything_else_is_a_question() {
        for (text, want) in [
            ("Status", Order::Status),
            ("/status", Order::Status),
            ("run", Order::Run(0)),
            ("Run 4h", Order::Run(4)),
            ("start 2 hours", Order::Run(2)),
            ("/start", Order::Help),
            ("stop.", Order::Control("checkpoint")),
            ("retry Fix-Auth", Order::Job("retry", "Fix-Auth".into())),
            (
                "note fix-auth keep the\nold  API",
                Order::Note("fix-auth".into(), "keep the\nold  API".into()),
            ),
            (
                "/\u{3000}\u{3000}note fix-auth keep it",
                Order::Note("fix-auth".into(), "keep it".into()),
            ),
            ("unlink", Order::Unlink),
            // Near misses must never start, stop or cancel anything.
            ("run 999h", Order::Ask),
            ("run 0", Order::Ask),
            ("run the tests on main", Order::Ask),
            ("stop the auth job", Order::Ask),
            ("stop\nthe auth job", Order::Ask),
            ("cancel fix-auth\nor should we keep it?", Order::Ask),
            ("status\n-- \nSam", Order::Status),
            ("should I cancel fix-auth?", Order::Ask),
            ("cancel", Order::Ask),
            ("note", Order::Ask),
            ("note fix-auth", Order::Ask),
            (
                "note fix-auth\nkeep it",
                Order::Note("fix-auth".into(), "keep it".into()),
            ),
            ("what is the status of fix-auth", Order::Ask),
            ("", Order::Ask),
        ] {
            assert_eq!(order(text), want, "{text:?}");
        }
    }

    #[test]
    fn a_number_is_from_the_list_that_was_in_the_chat_when_it_was_written() {
        let list = |at: Option<u64>, ids: &[&str]| {
            let answer = |id: &&str| json!({"id":"retry","label":"Try again","ids":id});
            Listed {
                notice: String::new(),
                sent: at.unwrap_or(500_000),
                at,
                answers: ids.iter().map(answer).collect(),
            }
        };
        let answer = |id: &str| Some(Order::Answer(id.into(), "retry".into()));
        let unclear = Some(Order::Unclear(None));
        let (old, new) = (list(Some(1000), &["a", "b"]), list(Some(2000), &["b"]));
        let both = [old, new];
        for (text, at, want) in [
            // Nothing was there yet, and then one after the other.
            ("1", 999, None),
            ("1", 1000, answer("a")),
            ("1", 1999, answer("a")),
            ("1", 2001, answer("b")),
            ("try again", 2001, answer("b")),
            ("2", 1999, answer("b")),
            ("2", 2001, None),
            ("3", 1999, None),
            // Written in the second in which the new one came. Only the old one has a second.
            ("1", 2000, unclear),
            ("2", 2000, answer("b")),
            // That message stands far above by now.
            ("1", 2001 + DAY, Some(Order::Unclear(None))),
        ] {
            assert_eq!(chosen(&both, text, at, 0), want, "{text} at {at}");
        }
        // A mail has the clock of whoever wrote it.
        for (at, want) in [
            (1900, answer("a")),
            (1950, Some(Order::Unclear(None))),
            (2050, Some(Order::Unclear(None))),
            (2100, answer("b")),
        ] {
            assert_eq!(chosen(&both, "1", at, 60), want, "{at}");
        }
        // Nobody knows whether this one came.
        let [old, _] = both;
        let lost = [old, list(None, &["b"])];
        assert_eq!(chosen(&lost, "1", 3000, 0), answer("a"));
        let late = chosen(&lost, "1", 500_000, 0);
        assert_eq!(late, Some(Order::Unclear(None)));
        // One that stays the same is clear in any case.
        let same = [list(Some(499_000), &["b"]), list(None, &["b"])];
        assert_eq!(chosen(&same, "1", 500_001, 0), answer("b"));
    }

    #[test]
    fn the_numbers_of_an_older_spool_still_count() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        fs::create_dir_all(state.join("chat")).unwrap();
        let device = json!({"id":"d","name":"Telegram","login":"telegram:7","chat":"7",
            "token_sha256":"","paired_at":1,"seen_at":1});
        let book = json!({"version":1,"host":null,"pairing":null,"devices":[device]});
        save(&state.join("remote.json"), &book).unwrap();
        let answers = json!([{"id":"retry","label":"Try again","ids":"a"}]);
        save(&state.join(NUMBERS), &json!({"d":answers,"gone":answers})).unwrap();
        let kept = numbers(state);
        assert_eq!(kept.len(), 1);
        let picked = chosen(&kept["d"], "1", now() + 1, 0);
        assert_eq!(picked, Some(Order::Answer("a".into(), "retry".into())));
        // What this one writes is read as it was.
        save(&state.join(NUMBERS), &kept).unwrap();
        assert_eq!(chosen(&numbers(state)["d"], "1", now() + 1, 0), picked);
    }

    #[test]
    fn a_code_is_found_however_it_was_sent() {
        for text in [
            "ABCD-EFGH",
            "abcd efgh",
            "/start ABCDEFGH",
            " abcd-efgh \n\nSent from my phone",
        ] {
            assert_eq!(offered(text).as_deref(), Some("ABCDEFGH"), "{text:?}");
        }
        for text in ["", "/start", "hello", "ABCD-EFG0", "ABCD-EFGHJ", "is it on"] {
            assert_eq!(offered(text), None, "{text:?}");
        }
    }

    #[test]
    fn usage_names_what_is_left_and_never_shows_a_stale_reading() {
        let soon = now() + 7200;
        let state = json!({"allowances":{
            "claude":{"kind":"observed", "observed_remaining_bps":2800, "reset_at":soon + 30},
            "local":{"kind":"units", "used":25, "limit":100},
            "old":{"kind":"observed", "observed_remaining_bps":9000, "reset_at":1},
            "trial":{"kind":"units", "used":25, "limit":100, "expires_at":soon + 86_430},
        }});
        assert_eq!(
            usage_text(&state),
            "claude: 28% left, resets in 2h 0m\ntrial: 75% left, ends in 1d 2h\n\
             local: 75% left\nold: no current reading"
        );
    }

    #[test]
    fn a_limit_that_nobody_began_has_no_end_yet() {
        let soon = now() + 7200;
        let state = json!({"allowances":{
            "a":{"kind":"observed", "observed_remaining_bps":10_000, "reset_at":soon - 7000, "unbegun":true},
            "b":{"kind":"observed", "observed_remaining_bps":2800, "reset_at":soon + 30},
            // Its last reading is old, and says nothing of now.
            "c":{"kind":"observed", "observed_remaining_bps":10_000, "reset_at":1, "unbegun":true},
        }});
        assert_eq!(
            usage_text(&state),
            "b: 28% left, resets in 2h 0m\n\
             a: 100% left, has not started. Its time begins with the first request\n\
             c: no current reading"
        );
    }

    #[test]
    fn every_job_that_goes_on_by_itself_counts_as_waiting() {
        let counts = json!({"verified":1,"queued":1,"blocked":1,"paused":1,"uncertain":1,
            "interrupted":1,"held":1,"failed":1,"cancelled":1});
        let text = status_text(&json!({"queue":{"counts":counts}}));
        let expected = "1 verified job, 2 need a look, 5 waiting";
        assert_eq!(text.lines().last(), Some(expected));
    }

    fn spawn_adapter(script: &str) -> Arc<Line> {
        let mut child = std::process::Command::new(transport::PYTHON)
            .args(["-c", script])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let output = child.stdout.take().unwrap();
        let line = Arc::new(Line {
            service: Service::Telegram,
            input: Mutex::new(child.stdin.take()),
            child: Mutex::new(Some(child)),
            ended: AtomicBool::new(false),
            refused: AtomicBool::new(false),
        });
        let mine = line.clone();
        thread::spawn(move || {
            for _ in BufReader::new(output).lines() {}
            mine.finish();
        });
        line
    }

    #[test]
    fn the_old_adapter_ends_before_a_new_one_can_start() {
        let line = spawn_adapter("import sys\nsys.stdin.read()\n");
        let started = Instant::now();
        line.stop();
        assert!(line.ended.load(Ordering::Acquire));
        assert!(line.child.lock().unwrap().is_none());
        assert!(started.elapsed() < STOP);

        let line = spawn_adapter("import time\ntime.sleep(30)\n");
        let started = Instant::now();
        line.stop();
        let elapsed = started.elapsed();
        assert!(line.ended.load(Ordering::Acquire));
        assert!(line.child.lock().unwrap().is_none());
        assert!(elapsed >= STOP && elapsed < STOP + STOP, "{elapsed:?}");
    }

    #[test]
    fn a_refused_password_waits_longer_than_a_lost_connection() {
        let line = spawn_adapter("");
        for (trouble, rest) in [
            ("offline", RETRY),
            ("bad_secret", REFUSED),
            ("bad_person", RETRY),
        ] {
            line.heard(trouble);
            assert_eq!(line.rest(), rest, "{trouble}");
        }
        line.stop();
    }

    #[test]
    fn a_message_id_is_handled_once_and_remembered_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        let claim = |state: &Path, service, id: &str| claim(state, service, id).unwrap();
        fs::create_dir_all(state.join("chat")).unwrap();
        assert!(claim(state, Service::Telegram, "early"));
        assert!(!claim(state, Service::Telegram, "early"));
        for n in 0..SEEN {
            assert!(claim(state, Service::Telegram, &format!("n{n}")));
        }
        assert!(!claim(state, Service::Telegram, &format!("n{}", SEEN - 1)));
        // The oldest id has left the window, so a later process may see it again.
        assert!(claim(state, Service::Telegram, "early"));
        let ids: Vec<String> =
            serde_json::from_slice(&fs::read(Service::Telegram.file(state, "seen")).unwrap())
                .unwrap();
        assert_eq!(ids.len(), SEEN);
        assert!(ids.contains(&"early".to_owned()));
        assert!(!ids.contains(&"n0".to_owned()));
        assert!(!claim(state, Service::Telegram, "early"));
    }
}
