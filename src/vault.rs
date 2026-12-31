//! Keys an agent can use and never see.
//!
//! A key lives in the login keychain on a Mac and in a private file elsewhere.
//! The list beside it holds names and the hosts each key may go to, never a
//! value. `run` gives a program stand-ins, and a small local proxy
//! (adapters/vault.py) swaps each one for its key on the way to those hosts.
use crate::{accounts, spec::*, store::*, terminal, transport};
use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Subcommand};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, IsTerminal, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc::channel,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Subcommand)]
pub enum Action {
    /// Keep a key. Its value is read from stdin and never shown again.
    Set(Set),
    /// Show the names of your keys and where each may go. Never prints a value.
    List,
    /// Forget a key.
    Remove { name: String },
    /// Keep every key Spool recognizes in a .env file.
    Import {
        file: PathBuf,
        /// Take the values out of the file afterwards.
        #[arg(long)]
        clean: bool,
    },
    /// Run a program that can use your keys but cannot read them.
    Run(Run),
    /// Copy a key to another of your computers over SSH.
    Send {
        name: String,
        /// An SSH alias of a computer with Spool.
        #[arg(long)]
        to: String,
    },
}

#[derive(Args)]
pub struct Set {
    /// The variable programs look for, such as OPENAI_API_KEY. Put an account
    /// and a slash before it to keep it for that account: work/GH_TOKEN.
    name: String,
    /// The only host this key may go to. Repeat for more.
    #[arg(long = "for", value_name = "HOST", value_delimiter = ',')]
    hosts: Vec<String>,
    /// Hand programs the key itself. For tools that cannot use a stand-in.
    #[arg(long, conflicts_with = "hosts")]
    open: bool,
    /// Replace a kept key without changing where it may go.
    #[arg(long, conflicts_with_all = ["hosts", "open"])]
    replace: bool,
}

#[derive(Args)]
pub struct Run {
    /// Lend this key. Without any, lends every key that is tied to a host.
    #[arg(long = "with", value_name = "NAME", value_delimiter = ',')]
    with: Vec<String>,
    #[arg(last = true, required = true)]
    command: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Place {
    Keychain,
    File,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Key {
    /// Where the key may go. Empty when programs get the key itself.
    hosts: Vec<String>,
    kept: Place,
    since: u64,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Keys {
    version: u8,
    keys: BTreeMap<String, Key>,
}

type Base = Option<(&'static str, &'static str)>;

/// Keys whose host is public knowledge, with the variable that points the
/// service's own library somewhere else, where one is documented.
#[rustfmt::skip]
const KNOWN: &[(&str, &str, Base)] = &[
    ("ANTHROPIC_API_KEY", "api.anthropic.com", Some(("ANTHROPIC_BASE_URL", ""))),
    ("CLOUDFLARE_API_TOKEN", "api.cloudflare.com", None),
    ("DEEPSEEK_API_KEY", "api.deepseek.com", None),
    ("GEMINI_API_KEY", "generativelanguage.googleapis.com", Some(("GOOGLE_GEMINI_BASE_URL", ""))),
    ("GH_TOKEN", "api.github.com", None),
    ("GITHUB_TOKEN", "api.github.com", None),
    ("GROQ_API_KEY", "api.groq.com", Some(("GROQ_BASE_URL", ""))),
    ("HF_TOKEN", "huggingface.co", Some(("HF_ENDPOINT", ""))),
    ("LINEAR_API_KEY", "api.linear.app", None),
    ("META_API_KEY", "api.meta.ai", None),
    ("MISTRAL_API_KEY", "api.mistral.ai", None),
    ("NOTION_API_KEY", "api.notion.com", None),
    ("OPENAI_API_KEY", "api.openai.com", Some(("OPENAI_BASE_URL", "/v1"))),
    ("OPENROUTER_API_KEY", "openrouter.ai", None),
    ("RESEND_API_KEY", "api.resend.com", Some(("RESEND_BASE_URL", ""))),
    ("SENTRY_AUTH_TOKEN", "sentry.io", None),
    ("SLACK_BOT_TOKEN", "slack.com", None),
    ("STRIPE_SECRET_KEY", "api.stripe.com", None),
    ("SUPABASE_ACCESS_TOKEN", "api.supabase.com", None),
    ("VERCEL_TOKEN", "api.vercel.com", None),
    ("XAI_API_KEY", "api.x.ai", None),
    ("ZAI_CODING_PLAN_KEY", "api.z.ai", None),
];

/// Python needs less than a second, and on a full computer a few.
const STARTS_WITHIN: Duration = Duration::from_secs(30);

/// Left in a cleaned .env file. Values already in the environment win over it.
const CLEANED: &str = "kept-in-spool-vault";

/// Whether a variable of the environment holds something. An empty value, and the
/// words that a cleaned .env file has in place of a key, count as not set. Whoever
/// wants to know whether a key is there has to ask this, or they would not agree.
pub(crate) fn real(value: &std::ffi::OsStr) -> bool {
    !value.is_empty() && value != CLEANED
}

/// The account, if any, and the variable a key is kept under.
fn split(name: &str) -> Result<(Option<&str>, &str)> {
    let (account, name) = match name.split_once('/') {
        Some((account, name)) => (Some(account), name),
        None => (None, name),
    };
    if let Some(account) = account {
        identifier(account)?;
    }
    ensure!(
        name.len() <= 96
            && name.starts_with(|c: char| c.is_ascii_uppercase() || c == '_')
            && name
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_'),
        "name the key like a variable, such as OPENAI_API_KEY"
    );
    Ok((account, name))
}

/// Accepts a pasted address too, and keeps only its host.
fn host(text: &str) -> Result<String> {
    let text = text.trim().to_ascii_lowercase();
    let text = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"))
        .unwrap_or(&text);
    let host = text.split('/').next().unwrap_or_default();
    let (name, port) = host.split_once(':').unwrap_or((host, "443"));
    ensure!(
        (name.contains('.') || name == "localhost")
            && name.len() <= 253
            && name.split('.').all(|part| !part.is_empty()
                && !part.starts_with('-')
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
            && port.parse::<u16>().is_ok_and(|p| p > 0),
        "expected one host, such as api.example.com"
    );
    Ok(host.to_owned())
}

/// The macOS login keychain, through Apple's own tool, so a new version of
/// Spool can still read what an older one kept.
mod keychain {
    use super::*;

    // Tests must never touch a person's keychain, and run in debug builds.
    pub const HERE: bool = cfg!(target_os = "macos") && !cfg!(debug_assertions);

    fn security(args: &[&str], input: &str) -> Option<transport::Output> {
        let argv: Vec<_> = ["/usr/bin/security"]
            .iter()
            .chain(args)
            .map(|s| s.to_string())
            .collect();
        // A locked keychain would ask a person who may not be there.
        let env = ["HOME".to_owned()];
        transport::invoke(
            &argv,
            &crate::storage::temp(),
            input.as_bytes(),
            20_000,
            1 << 16,
            &env,
        )
        .ok()
    }

    pub fn get(name: &str) -> Option<String> {
        let hex = security(
            &["find-generic-password", "-s", "Spool", "-a", name, "-w"],
            "",
        )
        .filter(|o| o.success)?;
        let bytes: Option<Vec<u8>> = hex
            .stdout
            .trim_ascii()
            .chunks(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
            .collect();
        String::from_utf8(bytes?).ok()
    }

    /// The command goes in over stdin, because every program on the computer
    /// can read another's arguments. Reads the key back to be sure.
    pub fn put(name: &str, value: &str) -> bool {
        let hex: String = value.bytes().map(|b| format!("{b:02x}")).collect();
        // `security` reads lines of up to 4 KB.
        HERE && hex.len() < 3800
            && security(
                &["-i"],
                &format!("add-generic-password -U -s Spool -a {name} -w {hex}\n"),
            )
            .is_some_and(|o| o.success)
            && get(name).as_deref() == Some(value)
    }

    /// Whether it is gone. `security` ends with 44 when there was none.
    pub fn remove(name: &str) -> bool {
        HERE && security(&["delete-generic-password", "-s", "Spool", "-a", name], "")
            .is_some_and(|o| o.success || o.code == Some(44))
    }
}

pub(crate) struct Vault {
    home: PathBuf,
    list: Keys,
}

impl Vault {
    pub(crate) fn open() -> Result<Self> {
        let home = home()?;
        let path = home.join("vault.json");
        let list: Keys = if path.exists() {
            read(&path)?
        } else {
            Keys {
                version: 1,
                ..Keys::default()
            }
        };
        ensure!(
            list.version == 1,
            "a newer Spool made this vault. Update Spool to use it"
        );
        Ok(Self { home, list })
    }

    /// Change the list while nobody else can. Written only if it did change.
    fn edit<T>(change: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let home = home()?;
        fs::create_dir_all(home.join("vault"))?;
        let _held = lock(&home.join("vault.lock"))?;
        let mut vault = Self::open()?;
        let before = json!(vault.list);
        let done = change(&mut vault)?;
        if json!(vault.list) != before {
            vault.save()?;
        }
        Ok(done)
    }

    fn save(&self) -> Result<()> {
        save(&self.home.join("vault.json"), &self.list)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.home.join("vault").join(name.replace('/', "."))
    }

    /// An empty file. Its time is when a program last used the key. The name
    /// of a key has no hyphen, so this is never another key's file.
    fn mark(&self, name: &str) -> PathBuf {
        self.file(&format!("{name}-used"))
    }

    /// The key itself, for a program. It gets it on a full disk too.
    fn hand_over(&self, name: &str) -> Result<String> {
        let value = self.value(name)?;
        let _ = fs::File::create(self.mark(name)).and_then(|f| f.set_modified(SystemTime::now()));
        Ok(value)
    }

    fn show(&self, name: &str) -> Value {
        let key = &self.list.keys[name];
        let used = saved(&self.mark(name)).and_then(|t| t.duration_since(UNIX_EPOCH).ok());
        json!({"name": name, "hosts": key.hosts, "kept": key.kept, "since": key.since,
            "used_at": used.map(|t| t.as_secs()),
            "given": if key.hosts.is_empty() { "itself" } else { "stand_in" }})
    }

    fn value(&self, name: &str) -> Result<String> {
        let found = match self.list.keys[name].kept {
            Place::Keychain => keychain::get(name),
            Place::File => read(&self.file(name)).ok(),
        };
        found.with_context(|| {
            format!("{name} is listed but cannot be read. Unlock the keychain or set it again")
        })
    }

    fn put(&mut self, name: &str, value: &str, hosts: Vec<String>) -> Result<()> {
        // Their files would be one and the same on most Macs.
        let same = |n: &&String| **n != name && n.eq_ignore_ascii_case(name);
        if let Some(other) = self.list.keys.keys().find(same) {
            bail!("there is a key called {other} already, so nothing was kept");
        }
        // Cut short after the value, the list must not send it to the old hosts.
        let old = self
            .list
            .keys
            .get(name)
            .filter(|k| k.hosts != hosts)
            .cloned();
        if old.is_some() {
            self.list.keys.remove(name);
            self.save()?;
        }
        let written = if keychain::put(name, value) {
            let _ = fs::remove_file(self.file(name));
            Ok(Place::Keychain)
        } else {
            save(&self.file(name), &value).map(|()| Place::File)
        };
        let kept = match written {
            Ok(kept) => kept,
            Err(error) => {
                if let Some(old) = old {
                    self.list.keys.insert(name.to_owned(), old);
                    let _ = self.save();
                }
                return Err(error);
            }
        };
        let _ = fs::remove_file(self.mark(name));
        let since = now();
        let key = Key { hosts, kept, since };
        self.list.keys.insert(name.to_owned(), key);
        Ok(())
    }

    fn forget(&mut self, name: &str) -> Result<()> {
        let key = self.list.keys.remove(name).with_context(|| missing(name))?;
        // Also when it is in a file now, since an older value may be left there.
        let gone = keychain::remove(name);
        ensure!(
            gone || key.kept == Place::File,
            "{name} is still in the keychain. Unlock it and try again"
        );
        let _ = fs::remove_file(self.mark(name));
        match fs::remove_file(self.file(name)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(e).with_context(|| format!("{name} is still there"))
            }
            _ => Ok(()),
        }
    }

    /// The key's full name. An account's own key comes before a shared one,
    /// and another account's key is never lent.
    fn find(&self, name: &str, account: Option<&str>) -> Result<String> {
        let (owner, bare) = split(name)?;
        if let (Some(owner), Some(account)) = (owner, account) {
            ensure!(
                owner == account,
                "{name} belongs to another account, not {account}"
            );
        }
        let own = owner.or(account).map(|a| format!("{a}/{bare}"));
        let shared = owner.is_none().then(|| bare.to_owned());
        own.into_iter()
            .chain(shared)
            .find(|n| self.list.keys.contains_key(n))
            .with_context(|| missing(name))
    }
}

fn missing(name: &str) -> String {
    let bare = split(name).map(|(_, bare)| bare).unwrap_or(name);
    let known = KNOWN.iter().any(|k| k.0 == bare);
    let host = if known { "" } else { " --for HOST" };
    format!("there is no key called {name}. Add it with: spool vault set {name}{host}")
}

/// A pool names the variables its workers need. One that is not set may be a
/// key in the vault, so a key kept once works everywhere.
pub(crate) fn variable(name: &str) -> Option<String> {
    // Tests run in debug builds and must not depend on whose computer it is.
    if cfg!(debug_assertions) && std::env::var_os("XDG_CONFIG_HOME").is_none() {
        return None;
    }
    split(name).ok()?;
    let vault = Vault::open().ok()?;
    vault.list.keys.contains_key(name).then_some(())?;
    vault.hand_over(name).ok()
}

/// What the keys here are called. Never opens a value.
pub(crate) fn names() -> Vec<String> {
    if cfg!(debug_assertions) && std::env::var_os("XDG_CONFIG_HOME").is_none() {
        return vec![];
    }
    Vault::open().map_or_else(|_| vec![], |v| v.list.keys.into_keys().collect())
}

/// Whether a worker that names this key would get it. Never opens a value.
pub(crate) fn has(name: &str) -> bool {
    crate::providers::present(name) || names().iter().any(|kept| kept == name)
}

/// What a program gets instead of keys, for as long as it runs.
#[derive(Default)]
pub(crate) struct Loan {
    env: Vec<(String, String)>,
    /// Keys handed over as they are, to take out of what the program prints.
    bare: Vec<(String, String)>,
    /// Ends when this is dropped, because its input closes.
    proxy: Option<Child>,
}

impl Loan {
    pub(crate) fn new(with: &[String], account: Option<&str>) -> Result<Self> {
        let vault = Vault::open()?;
        let names: Vec<String> = if with.is_empty() {
            let mut names = BTreeMap::new();
            // Shared keys sort in first, so the account's own replace them.
            for own in [false, true] {
                for (name, key) in &vault.list.keys {
                    let (owner, bare) = split(name)?;
                    // To gh or aws a shared key is somebody else's sign-in.
                    let foreign = account.is_some() && accounts::signs_in(bare);
                    if owner.is_some() == own
                        && (!own || owner == account)
                        && (own || !key.hosts.is_empty() && !foreign)
                    {
                        names.insert(bare.to_owned(), name.clone());
                    }
                }
            }
            names.into_values().collect()
        } else {
            let found = with.iter().map(|n| vault.find(n, account));
            found.collect::<Result<_>>()?
        };
        let mut loan = Self::default();
        let mut lent = Vec::new();
        for name in &names {
            let (hosts, bare) = (&vault.list.keys[name].hosts, split(name)?.1);
            if hosts.is_empty() {
                let value = vault.hand_over(name)?;
                loan.env.push((bare.to_owned(), value.clone()));
                loan.bare.push((bare.to_owned(), value));
            } else {
                let ticket = ticket()?;
                loan.env.push((bare.to_owned(), ticket.clone()));
                lent.push((bare, hosts, vault.value(name)?, ticket, vault.mark(name)));
            }
        }
        if lent.is_empty() {
            return Ok(loan);
        }
        let port = loan.serve(
            &json!({"keys": lent.iter().map(|(name, hosts, value, ticket, mark)| {
            json!({"name": name, "hosts": hosts, "secret": value, "ticket": ticket,
                "mark": mark.to_string_lossy()})
        }).collect::<Vec<_>>()}),
        )?;
        let door = format!("http://127.0.0.1:{port}");
        for (name, hosts, ..) in &lent {
            loan.env
                .push((format!("{name}_URL"), format!("{door}/{}", hosts[0])));
            let known = KNOWN.iter().find(|k| k.0 == *name && k.1 == hosts[0]);
            if let Some((_, host, Some((variable, path)))) = known {
                loan.env
                    .push((variable.to_string(), format!("{door}/{host}{path}")));
            }
        }
        loan.env.push(("SPOOL_VAULT_URL".into(), door));
        Ok(loan)
    }

    fn serve(&mut self, setup: &Value) -> Result<u16> {
        let mut proxy = transport::isolated_python(include_str!("../adapters/vault.py"))
            .context("Python 3 is needed to lend a key")?;
        // Ctrl-C is for the program, which may go on and still need its keys.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut proxy, 0);
        let mut child = proxy
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut input = child.stdin.take().context("missing proxy input")?;
        // A program that ended already does not read this. Below it names no port.
        let _ = writeln!(input, "{setup}");
        child.stdin = Some(input);
        let output = child.stdout.take().context("missing proxy output")?;
        self.proxy = Some(child);
        // Which Python it was is all that a person needs to look further.
        port(output, STARTS_WITHIN).with_context(|| {
            let python = proxy.get_program().display();
            format!("the vault's local proxy did not start with {python}")
        })
    }

    /// Run the program to its end and leave with its exit code.
    pub(crate) fn run(mut self, mut command: Command) -> Result<Value> {
        command.envs(self.env.drain(..));
        #[cfg(unix)]
        let mut command = crate::own_umask(command);
        // A person at a terminal sees what the program prints. An agent reads
        // a pipe, where a key handed over as it is must not come back.
        let out = !self.bare.is_empty() && !std::io::stdout().is_terminal();
        let err = !self.bare.is_empty() && !std::io::stderr().is_terminal();
        if out {
            command.stdout(Stdio::piped());
        }
        if err {
            command.stderr(Stdio::piped());
        }
        let name = command.get_program().to_string_lossy().into_owned();
        let mut child = command
            .spawn()
            .with_context(|| format!("cannot start {name}"))?;
        #[cfg(unix)]
        signals::pass_to(child.id());
        let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
        let status = std::thread::scope(|scope| {
            if let Some(from) = stdout {
                scope.spawn(|| scrub(from, std::io::stdout(), &self.bare));
            }
            if let Some(from) = stderr {
                scope.spawn(|| scrub(from, std::io::stderr(), &self.bare));
            }
            let status = child.wait();
            // What the program left running may hold its output for much longer.
            #[cfg(unix)]
            signals::stop();
            end(self.proxy.take());
            status
        })?;
        #[cfg(unix)]
        let signal = std::os::unix::process::ExitStatusExt::signal(&status).unwrap_or(1);
        #[cfg(windows)]
        let signal = 1;
        std::process::exit(status.code().unwrap_or(128 + signal))
    }
}

/// The port that the proxy names first. A Python that hangs names none.
fn port(output: impl Read + Send + 'static, limit: Duration) -> Result<u16> {
    let (told, line) = channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let read = BufReader::new(output).read_line(&mut line);
        let _ = told.send(read.map(|_| line));
    });
    Ok(line.recv_timeout(limit)??.trim().parse()?)
}

impl Drop for Loan {
    fn drop(&mut self) {
        end(self.proxy.take());
    }
}

fn end(proxy: Option<Child>) {
    if let Some(mut proxy) = proxy {
        drop(proxy.stdin.take());
        let _ = proxy.kill();
        let _ = proxy.wait();
    }
}

/// Spool only waits here, so a signal meant to end it is for the program.
#[cfg(unix)]
mod signals {
    use std::sync::atomic::{AtomicI32, Ordering};
    static CHILD: AtomicI32 = AtomicI32::new(0);

    extern "C" fn pass(signal: libc::c_int) {
        // SAFETY: kill is async-signal-safe, and the child is not reaped yet.
        unsafe { libc::kill(CHILD.load(Ordering::Relaxed), signal) };
    }

    /// A terminal sends these to everything in front of it, so there the
    /// program has it already.
    extern "C" fn pass_unless_typed(signal: libc::c_int) {
        // SAFETY: each call is async-signal-safe, and the path ends in a zero.
        let typed = unsafe {
            let terminal = libc::open(c"/dev/tty".as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC);
            let front = terminal >= 0 && libc::tcgetpgrp(terminal) == libc::getpgrp();
            libc::close(terminal);
            front
        };
        if !typed {
            pass(signal);
        }
    }

    pub fn pass_to(child: u32) {
        CHILD.store(child as i32, Ordering::Relaxed);
        let pass = pass as extern "C" fn(libc::c_int) as libc::sighandler_t;
        let unless_typed = pass_unless_typed as extern "C" fn(libc::c_int) as libc::sighandler_t;
        // SAFETY: the handlers make only async-signal-safe calls.
        unsafe {
            libc::signal(libc::SIGTERM, pass);
            libc::signal(libc::SIGHUP, pass);
            libc::signal(libc::SIGINT, unless_typed);
            libc::signal(libc::SIGQUIT, unless_typed);
        }
    }

    /// The program has ended, so from here on a signal is for Spool.
    pub fn stop() {
        for signal in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT, libc::SIGQUIT] {
            // SAFETY: this installs no handler.
            unsafe { libc::signal(signal, libc::SIG_DFL) };
        }
    }
}

/// Common ways a program writes a key besides the bytes themselves.
fn forms(secret: &str) -> Vec<String> {
    let raw = secret.as_bytes();
    let mut out = vec![secret.to_owned()];
    let hex: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    out.push(hex.clone());
    out.push(hex.to_ascii_uppercase());
    out.push(base64(raw, false));
    out.push(base64(raw, true));
    out.push(
        raw.iter()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    (*b as char).to_string()
                }
                _ => format!("%{b:02X}"),
            })
            .collect(),
    );
    out.retain(|form| form.len() >= 6);
    out.sort();
    out.dedup();
    out
}

fn base64(raw: &[u8], pad: bool) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in raw.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        out.push(T[(n >> 18) as usize] as char);
        out.push(T[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(T[((n >> 6) & 63) as usize] as char);
        } else if pad {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(T[(n & 63) as usize] as char);
        } else if pad {
            out.push('=');
        }
    }
    out
}

/// Copy, with each key replaced by its name. Only an ending that could be the
/// start of a key waits for more.
pub(crate) fn scrub(mut from: impl Read, mut to: impl Write, keys: &[(String, String)]) {
    // One key may begin another. The longer one is looked for first, so that
    // its rest does not stay readable. Encoded copies count as the same key.
    let mut keys: Vec<_> = keys
        .iter()
        .flat_map(|(name, secret)| forms(secret).into_iter().map(move |form| (name, form)))
        .collect();
    keys.sort_by_key(|(_, key)| std::cmp::Reverse(key.len()));
    let (mut held, mut out) = (Vec::new(), Vec::new());
    let mut chunk = [0; 16 * 1024];
    loop {
        let n = from.read(&mut chunk).unwrap_or(0);
        held.extend(&chunk[..n]);
        let mut at = 0;
        while let Some(&byte) = held.get(at) {
            let rest = &held[at..];
            let here = |key: &[u8]| rest.starts_with(key) || n > 0 && key.starts_with(rest);
            match keys.iter().find(|(_, key)| here(key.as_bytes())) {
                Some((_, key)) if key.len() > rest.len() => break,
                Some((name, key)) => {
                    out.extend(format!("[{name}]").bytes());
                    at += key.len();
                }
                None => {
                    out.push(byte);
                    at += 1;
                }
            }
        }
        held.drain(..at);
        if to.write_all(&out).and_then(|()| to.flush()).is_err() || n == 0 {
            return;
        }
        out.clear();
    }
}

fn ticket() -> Result<String> {
    let mut raw = [0u8; 24];
    getrandom::fill(&mut raw).map_err(|_| anyhow::anyhow!("no secure random source"))?;
    let hex: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!("spool-{hex}"))
}

/// One secret from stdin. Echo is off while it is typed or pasted.
pub(crate) fn hidden(what: &str) -> Result<String> {
    const MOST: u64 = 16 * 1024;
    let mut secret = String::new();
    if std::io::stdin().is_terminal() {
        terminal::hide();
        eprint!("Paste the {what}, then press Return: ");
        let read = terminal::line();
        let more = terminal::more(matches!(read, Ok((_, true))));
        terminal::show();
        eprintln!();
        let (line, _) = read?;
        ensure!(
            !more,
            "that was more than one line, so nothing was kept. Put it in a file and add < FILE to the command"
        );
        secret = line;
    } else {
        std::io::stdin()
            .take(MOST + 1)
            .read_to_string(&mut secret)?;
    }
    ensure!(
        secret.len() as u64 <= MOST,
        "expected at most 16 KB, so nothing was kept"
    );
    // The desktop app sends a JSON string. A person pastes the key itself.
    Ok(serde_json::from_str(&secret).unwrap_or_else(|_| secret.trim().to_owned()))
}

fn usable(value: &str, open: bool) -> Result<()> {
    ensure!(
        value.len() >= 8,
        "expected a key of at least 8 characters on stdin"
    );
    ensure!(
        open || value.bytes().all(|b| b.is_ascii_graphic()),
        "a key for a host must be one line without spaces"
    );
    ensure!(!value.contains('\0'), "expected text");
    // Either would take the place of the key and never work. See `ticket`.
    ensure!(
        value != CLEANED && !(value.starts_with("spool-") && value.len() == 54),
        "that is Spool's stand-in and not the key, so nothing was kept. Paste the key itself"
    );
    Ok(())
}

fn set(options: &Set) -> Result<Value> {
    let (_, bare) = split(&options.name)?;
    let mut hosts: Vec<String> = options
        .hosts
        .iter()
        .map(|h| host(h))
        .collect::<Result<_>>()?;
    if hosts.is_empty() && !options.open && !options.replace {
        let known = KNOWN.iter().find(|k| k.0 == bare);
        let known = known.with_context(|| {
            format!(
                "say which host {bare} is for with --for api.example.com. Use --open only for a tool that needs the key itself"
            )
        })?;
        hosts.push(known.1.to_owned());
    }
    let value = hidden("key")?;
    Vault::edit(|vault| {
        if options.replace {
            hosts = vault
                .list
                .keys
                .get(&options.name)
                .with_context(|| missing(&options.name))?
                .hosts
                .clone();
        }
        usable(&value, hosts.is_empty())?;
        vault.put(&options.name, &value, hosts)?;
        Ok(vault.show(&options.name))
    })
}

/// A value from one line of a .env file, without quotes or a trailing comment.
fn dotenv(line: &str) -> Option<(&str, &str)> {
    // Some editors begin a file with this mark.
    let line = line.trim_start_matches('\u{feff}').trim();
    if line.starts_with('#') {
        return None;
    }
    let export = line.strip_prefix("export ");
    let (name, value) = export.unwrap_or(line).split_once('=')?;
    // Node's dotenv takes a backtick as a quote. A shell runs what is in there, and a file
    // with `export` may be for one.
    let quotes = if export.is_some() { "\"'" } else { "\"'`" };
    let quoted = quotes
        .chars()
        .find_map(|q| Some(value.trim().strip_prefix(q)?.split_once(q)?.0));
    // A tab before a comment ends the value as a space does.
    let value = quoted.unwrap_or_else(|| {
        let value = value.trim();
        if value.starts_with('#') {
            return "";
        }
        let mut parts = value.split(" #").flat_map(|v| v.split("\t#"));
        parts.next().unwrap_or_default().trim()
    });
    Some((name.trim(), value))
}

/// Whether the value stands somewhere else, as with `${KEY}`, `$KEY` or `op://vault/key`. A
/// password can have a `$` as well, and in single quotes it never means more than itself.
fn refers(line: &str, value: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let rest = line.split_once('=').map_or("", |(_, rest)| rest.trim());
    let name = value.strip_prefix('$');
    value.contains("://")
        || !rest.starts_with('\'')
            && (value.contains("${")
                || value.contains("$(")
                || name.is_some_and(|name| name.chars().all(plain)))
}

/// Put the new text in place in one step, so that a write cut short loses
/// nothing. A link stays a link, and the file keeps its permissions.
fn rewrite(file: &Path, text: &str) -> Result<()> {
    let file = file.canonicalize()?;
    let mut new = tempfile::NamedTempFile::new_in(file.parent().unwrap())?;
    new.write_all(text.as_bytes())?;
    fs::set_permissions(new.path(), fs::metadata(&file)?.permissions())?;
    replace(new, &file)
}

fn import(file: &Path, clean: bool) -> Result<Value> {
    let text =
        || fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()));
    let contents = text()?;
    let (mut different, mut unknown, mut found) = (Vec::new(), Vec::new(), Vec::new());
    for line in contents.lines() {
        let Some((name, value)) = dotenv(line) else {
            continue;
        };
        if value.is_empty() || value == CLEANED || refers(line, value) {
            continue;
        }
        if value.contains([';', ' ', '\t', '`']) {
            // A shell ends a value at these or runs it, and dotenv does not. So only a person
            // can say what the key is. An earlier line with this name does not count anyway.
            found.retain(|&(other, _, _): &(&str, _, _)| other != name);
            // To a shell, another key can follow on the same line.
            let words = value.split([';', ' ', '\t']);
            let more = words.filter_map(|word| Some(word.split_once('=')?.0));
            for name in std::iter::once(name).chain(more) {
                if secretive(name) && !unknown.contains(&name) {
                    unknown.push(name);
                }
            }
            continue;
        }
        let known = KNOWN.iter().find(|k| k.0 == name);
        // No known key has these. They are in the first line of a longer value.
        let odd = value.contains(['$', ':', '"', '\'']);
        match known {
            Some((_, host, _)) if !odd && usable(value, false).is_ok() => {
                found.push((name, value, *host));
            }
            // What stays in the file is listed.
            _ if (known.is_some() && odd || known.is_none() && secretive(name))
                && !unknown.contains(&name) =>
            {
                found.retain(|&(other, _, _)| other != name);
                unknown.push(name);
            }
            _ => {}
        }
    }
    let kept = Vault::edit(|vault| {
        let mut kept = BTreeMap::new();
        // When a name is there twice, programs use the last one.
        for &(name, value, host) in found.iter().rev() {
            let other = match kept.get(name) {
                Some(&(last, _)) => last != value,
                // A person may keep another key under this name on purpose.
                None => vault.list.keys.contains_key(name) && vault.value(name)? != value,
            };
            if !other {
                kept.insert(name, (value, host));
            } else if !different.contains(&name) {
                different.push(name);
            }
        }
        // Only now, so that a failure above leaves no key that is not listed.
        for (&name, &(value, host)) in &kept {
            if !vault.list.keys.contains_key(name) {
                vault.put(name, value, vec![host.to_owned()])?;
            }
        }
        Ok(kept)
    })?;
    let cleaned = clean && !kept.is_empty();
    if cleaned {
        // Read again, because the keychain may have taken a while.
        let text: String = text()?
            .split_inclusive('\n')
            .map(|line| match (dotenv(line), line.split_once('=')) {
                (Some((name, value)), Some((start, rest)))
                    if kept.get(name).is_some_and(|&(v, _)| v == value) =>
                {
                    format!("{start}={}", rest.replacen(value, CLEANED, 1))
                }
                _ => line.to_owned(),
            })
            .collect();
        rewrite(file, &text)?;
    }
    let kept: Vec<_> = kept.keys().collect();
    Ok(
        json!({"kept": kept, "already_different": different, "needs_a_host": unknown,
        "cleaned": cleaned}),
    )
}

/// Whether a variable is named like a credential.
pub(crate) fn secretive(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    // Other words end like these by chance, as MONKEY does. PGPASSWORD does not.
    ["PASSWORD", "PASSWD"].iter().any(|end| name.ends_with(end))
        || ["TOKEN", "KEY", "SECRET", "CREDENTIALS", "PAT"]
            .iter()
            .any(|end| name == *end || name.strip_suffix(end).is_some_and(|n| n.ends_with('_')))
}

fn send(name: &str, to: &str) -> Result<Value> {
    ssh_alias(to)?;
    let vault = Vault::open()?;
    let name = vault.find(name, None)?;
    let key = &vault.list.keys[&name];
    // Names and hosts hold no character a shell treats specially.
    let mut words = vec!["spool".into(), "vault".into(), "set".into(), name.clone()];
    if key.hosts.is_empty() {
        words.push("--open".into());
    }
    for host in &key.hosts {
        words.extend(["--for".into(), host.clone()]);
    }
    let mut argv = transport::ssh(to);
    argv.push(format!(
        "PATH=\"$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$PATH\" {}",
        words.join(" ")
    ));
    let env = transport::SSH_ENV.map(String::from);
    let value = json!(vault.value(&name)?).to_string();
    let here = crate::storage::temp();
    let out = transport::invoke(&argv, &here, value.as_bytes(), 60_000, 1 << 16, &env)?;
    if !out.success {
        bail!(
            "{to} did not take the key. Check that Spool is installed there and signed in over SSH"
        );
    }
    Ok(json!({"name": name, "sent_to": to}))
}

pub fn run(action: Action, pool: &Path) -> Result<Value> {
    match action {
        Action::Set(options) => {
            let kept = set(&options)?;
            if options.replace
                && let Ok(path) = pool.canonicalize()
                && let Some(folder) = path.parent()
                && let Ok(pool) = read::<Pool>(&path)
                && pool.validate().is_ok()
            {
                crate::sign_ins::key_replaced(&pool, &folder.join(".spool"), &options.name);
            }
            Ok(kept)
        }
        Action::List => {
            let vault = Vault::open()?;
            let keys: Vec<_> = vault.list.keys.keys().map(|n| vault.show(n)).collect();
            Ok(json!({"keys": keys}))
        }
        Action::Remove { name } => {
            Vault::edit(|vault| vault.forget(&name))?;
            Ok(json!({"removed": name}))
        }
        Action::Import { file, clean } => import(&file, clean),
        Action::Send { name, to } => send(&name, &to),
        Action::Run(options) => {
            let mut command = Command::new(&options.command[0]);
            command.args(&options.command[1..]);
            Loan::new(&options.with, None)?.run(command)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_proxy_that_names_no_port_is_not_waited_for_without_end() {
        let soon = Duration::from_millis(50);
        let (output, proxy) = std::io::pipe().unwrap();
        assert!(port(output, soon).is_err());
        drop(proxy);
        let (output, mut proxy) = std::io::pipe().unwrap();
        proxy.write_all(b"8124\n").unwrap();
        assert_eq!(port(output, STARTS_WITHIN).unwrap(), 8124);
        let (output, _) = std::io::pipe().unwrap();
        assert!(port(output, STARTS_WITHIN).is_err());
    }

    #[test]
    fn a_key_goes_only_to_a_plain_host() {
        assert_eq!(
            host("https://API.example.com/v1").unwrap(),
            "api.example.com"
        );
        assert_eq!(host("localhost:8124").unwrap(), "localhost:8124");
        for bad in [
            "",
            "*",
            "*.example.com",
            "example",
            "a b.com",
            "x@y.com",
            "a.com:0",
            "-a.com",
            "a..com",
        ] {
            assert!(host(bad).is_err(), "{bad}");
        }
        for bad in ["", "lower", "A B", "A;B", "a b/KEY", "../KEY", "1KEY"] {
            assert!(split(bad).is_err(), "{bad}");
        }
        assert_eq!(split("work/GH_TOKEN").unwrap(), (Some("work"), "GH_TOKEN"));
        // The table is searched by name and read by people.
        assert!(KNOWN.is_sorted_by_key(|k| k.0));
        assert!(
            KNOWN
                .iter()
                .all(|k| host(k.1).unwrap() == k.1 && split(k.0).is_ok())
        );
    }

    #[test]
    fn a_printed_key_is_taken_out_even_across_reads() {
        struct Parts(Vec<&'static str>);
        impl Read for Parts {
            fn read(&mut self, to: &mut [u8]) -> std::io::Result<usize> {
                if self.0.is_empty() {
                    return Ok(0);
                }
                let part = self.0.remove(0).as_bytes();
                to[..part.len()].copy_from_slice(part);
                Ok(part.len())
            }
        }
        let clean = |keys: &[(&str, &str)], parts| {
            let keys: Vec<_> = keys.iter().map(|k| (k.0.into(), k.1.into())).collect();
            let mut out = Vec::new();
            scrub(Parts(parts), &mut out, &keys);
            String::from_utf8(out).unwrap()
        };
        let parts = vec!["a secr", "et-1 b sec", "ret other", "-22secret-1 se"];
        assert_eq!(
            clean(&[("K", "secret-1"), ("L", "other-22")], parts),
            "a [K] b secret [L][K] se"
        );
        // A value can be a part of its own name.
        assert_eq!(
            clean(
                &[("DB_PASSWORD", "PASSWORD")],
                vec!["PASS", "WORD PASSWORD"]
            ),
            "[DB_PASSWORD] [DB_PASSWORD]"
        );
        // One key can be the beginning of another.
        let alike = [("SHORT", "key-1234"), ("LONG", "key-1234-5678")];
        assert_eq!(
            clean(&alike, vec!["key-1234-56", "78 key-1234-", "9 key-1234"]),
            "[LONG] [SHORT]-9 [SHORT]"
        );
    }

    #[test]
    fn env_files_are_read_the_way_programs_read_them() {
        assert_eq!(
            dotenv("export A_KEY=\"x y\" # note"),
            Some(("A_KEY", "x y"))
        );
        assert_eq!(dotenv(" B='q#1' "), Some(("B", "q#1")));
        assert_eq!(dotenv("C=abc#1 # note"), Some(("C", "abc#1")));
        assert_eq!(dotenv("# D"), None);
        // A backtick is a quote to Node's dotenv. After `export` it can also run a command.
        assert_eq!(dotenv("E=`x 'y'` # note"), Some(("E", "x 'y'")));
        assert_eq!(dotenv("export F=`x`"), Some(("F", "`x`")));
        assert_eq!(dotenv("G=`x"), Some(("G", "`x")));
        // A mark at the start of the file is no part of the first name.
        assert_eq!(dotenv("\u{feff}export H=x"), Some(("H", "x")));
        assert_eq!(dotenv("\u{feff}# I=x"), None);
        assert!(secretive("DATABASE_PASSWORD") && secretive("X_PAT") && !secretive("MONKEY"));
        assert!(secretive("PGPASSWORD") && !secretive("SSH_ASKPASS"));
    }
}
