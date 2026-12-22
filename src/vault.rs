//! Keys an agent can use and never see.
//!
//! A key lives in the login keychain on a Mac and in a private file elsewhere.
//! The list beside it holds names and the hosts each key may go to, never a
//! value. `run` gives a program stand-ins, and a small local proxy
//! (adapters/vault.py) swaps each one for its key on the way to those hosts.
use crate::{spec::*, store::*, transport};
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
    #[arg(long = "for", value_name = "HOST")]
    hosts: Vec<String>,
    /// Hand programs the key itself. For tools that cannot use a stand-in.
    #[arg(long, conflicts_with = "hosts")]
    open: bool,
}

#[derive(Args)]
pub struct Run {
    /// Lend this key. Without any, lends every key that is tied to a host.
    #[arg(long = "with", value_name = "NAME")]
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

#[derive(Serialize, Deserialize)]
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
    ("MISTRAL_API_KEY", "api.mistral.ai", None),
    ("NOTION_API_KEY", "api.notion.com", None),
    ("OPENAI_API_KEY", "api.openai.com", Some(("OPENAI_BASE_URL", "/v1"))),
    ("OPENROUTER_API_KEY", "openrouter.ai", None),
    ("RESEND_API_KEY", "api.resend.com", Some(("RESEND_BASE_URL", ""))),
    ("SENTRY_AUTH_TOKEN", "sentry.io", None),
    ("SLACK_BOT_TOKEN", "slack.com", None),
    ("STRIPE_SECRET_KEY", "api.stripe.com", None),
    ("SUPABASE_ACCESS_TOKEN", "api.supabase.com", None),
    ("TELEGRAM_BOT_TOKEN", "api.telegram.org", None),
    ("VERCEL_TOKEN", "api.vercel.com", None),
    ("XAI_API_KEY", "api.x.ai", None),
];

/// Left in a cleaned .env file. Values already in the environment win over it.
const CLEANED: &str = "kept-in-spool-vault";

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
    let text = text.strip_prefix("https://").unwrap_or(&text);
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

    fn security(args: &[&str], input: &str) -> Option<String> {
        let argv: Vec<_> = ["/usr/bin/security"]
            .iter()
            .chain(args)
            .map(|s| s.to_string())
            .collect();
        // A locked keychain would ask a person who may not be there.
        let env = ["HOME".to_owned()];
        let out = transport::invoke(
            &argv,
            &std::env::temp_dir(),
            input.as_bytes(),
            20_000,
            1 << 16,
            &env,
        );
        let out = out.ok().filter(|o| o.success)?;
        String::from_utf8(out.stdout).ok()
    }

    pub fn get(name: &str) -> Option<String> {
        let hex = security(
            &["find-generic-password", "-s", "Spool", "-a", name, "-w"],
            "",
        )?;
        let bytes: Option<Vec<u8>> = hex
            .trim()
            .as_bytes()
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
            .is_some()
            && get(name).as_deref() == Some(value)
    }

    pub fn remove(name: &str) {
        security(&["delete-generic-password", "-s", "Spool", "-a", name], "");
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

    /// Change the list while nobody else can.
    fn edit<T>(change: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let home = home()?;
        fs::create_dir_all(home.join("vault"))?;
        let _held = lock(&home.join("vault.lock"))?;
        let mut vault = Self::open()?;
        let done = change(&mut vault)?;
        save(&home.join("vault.json"), &vault.list)?;
        Ok(done)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.home.join("vault").join(name.replace('/', "."))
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
        let kept = if keychain::put(name, value) {
            let _ = fs::remove_file(self.file(name));
            Place::Keychain
        } else {
            save(&self.file(name), &value)?;
            Place::File
        };
        let since = now();
        let key = Key { hosts, kept, since };
        self.list.keys.insert(name.to_owned(), key);
        Ok(())
    }

    fn forget(&mut self, name: &str) -> Result<()> {
        let key = self.list.keys.remove(name).with_context(|| missing(name))?;
        if key.kept == Place::Keychain {
            keychain::remove(name);
        }
        let _ = fs::remove_file(self.file(name));
        Ok(())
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
    format!("there is no key called {name}. Add it with: spool vault set {name}")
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
    vault.value(name).ok()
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
                    if owner.is_some() == own
                        && (!own || owner == account)
                        && (own || !key.hosts.is_empty())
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
            let (key, value) = (&vault.list.keys[name], vault.value(name)?);
            let bare = split(name)?.1;
            if key.hosts.is_empty() {
                loan.env.push((bare.to_owned(), value.clone()));
                loan.bare.push((bare.to_owned(), value));
            } else {
                let ticket = ticket()?;
                loan.env.push((bare.to_owned(), ticket.clone()));
                lent.push((bare, &key.hosts, value, ticket));
            }
        }
        if lent.is_empty() {
            return Ok(loan);
        }
        let port = loan.serve(
            &json!({"keys": lent.iter().map(|(name, hosts, value, ticket)| {
            json!({"name": name, "hosts": hosts, "secret": value, "ticket": ticket})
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
        let mut child = transport::isolated_python(include_str!("../adapters/vault.py"))
            .context("Python 3 is needed to lend a key")?
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut input = child.stdin.take().context("missing proxy input")?;
        writeln!(input, "{setup}")?;
        child.stdin = Some(input);
        let mut port = String::new();
        let output = child.stdout.take().context("missing proxy output")?;
        self.proxy = Some(child);
        BufReader::new(output).read_line(&mut port)?;
        port.trim()
            .parse()
            .context("the vault's local proxy did not start")
    }

    /// Run the program to its end and leave with its exit code.
    pub(crate) fn run(mut self, mut command: Command) -> Result<Value> {
        command.envs(self.env.drain(..));
        #[cfg(unix)]
        // SAFETY: umask is async-signal-safe and touches only the new process.
        unsafe {
            use std::os::unix::process::CommandExt;
            let mask = crate::umask();
            command.pre_exec(move || {
                libc::umask(mask);
                Ok(())
            });
        }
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
            child.wait()
        })?;
        drop(self);
        #[cfg(unix)]
        let signal = std::os::unix::process::ExitStatusExt::signal(&status);
        #[cfg(windows)]
        let signal: Option<i32> = None;
        std::process::exit(status.code().unwrap_or(128 + signal.unwrap_or(1)))
    }
}

impl Drop for Loan {
    fn drop(&mut self) {
        if let Some(mut proxy) = self.proxy.take() {
            drop(proxy.stdin.take());
            let _ = proxy.kill();
            let _ = proxy.wait();
        }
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

    pub fn pass_to(child: u32) {
        CHILD.store(child as i32, Ordering::Relaxed);
        let pass = pass as extern "C" fn(libc::c_int) as libc::sighandler_t;
        // SAFETY: the handler makes one async-signal-safe call.
        unsafe {
            libc::signal(libc::SIGTERM, pass);
            libc::signal(libc::SIGHUP, pass);
            // The terminal already sends these to both.
            libc::signal(libc::SIGINT, libc::SIG_IGN);
            libc::signal(libc::SIGQUIT, libc::SIG_IGN);
        }
    }
}

/// Copy, with each key replaced by its name. Only an ending that could be the
/// start of a key waits for more.
fn scrub(mut from: impl Read, mut to: impl Write, keys: &[(String, String)]) {
    let mut held: Vec<u8> = Vec::new();
    let mut chunk = [0; 16 * 1024];
    loop {
        let n = from.read(&mut chunk).unwrap_or(0);
        held.extend(&chunk[..n]);
        for (name, key) in keys {
            let key = key.as_bytes();
            while let Some(at) = held.windows(key.len()).position(|w| w == key) {
                held.splice(at..at + key.len(), format!("[{name}]").into_bytes());
            }
        }
        let wait = |key: &[u8]| {
            let most = held.len().min(key.len() - 1);
            (1..=most).rev().find(|n| held.ends_with(&key[..*n]))
        };
        let wait = keys.iter().filter_map(|(_, k)| wait(k.as_bytes())).max();
        let ready = held.len() - wait.filter(|_| n > 0).unwrap_or(0);
        if to
            .write_all(&held[..ready])
            .and_then(|()| to.flush())
            .is_err()
            || n == 0
        {
            return;
        }
        held.drain(..ready);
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
    let mut secret = String::new();
    if std::io::stdin().is_terminal() {
        eprint!("Paste the {what}, then press Return: ");
        let echo = |on: &str| {
            let _ = Command::new("stty").arg(on).status();
        };
        echo("-echo");
        let read = std::io::stdin().read_line(&mut secret);
        echo("echo");
        eprintln!();
        read?;
    } else {
        std::io::stdin()
            .take(16 * 1024)
            .read_to_string(&mut secret)?;
    }
    // The desktop app sends a JSON string. A person pastes the key itself.
    Ok(serde_json::from_str(&secret).unwrap_or_else(|_| secret.trim().to_owned()))
}

fn usable(value: &str, hosts: &[String]) -> Result<()> {
    ensure!(
        value.len() >= 8,
        "expected a key of at least 8 characters on stdin"
    );
    ensure!(
        hosts.is_empty() || value.bytes().all(|b| b.is_ascii_graphic()),
        "a key for a host must be one line without spaces"
    );
    ensure!(!value.contains('\0'), "expected text");
    Ok(())
}

fn set(options: &Set) -> Result<Value> {
    let (_, bare) = split(&options.name)?;
    let mut hosts: Vec<String> = options
        .hosts
        .iter()
        .map(|h| host(h))
        .collect::<Result<_>>()?;
    if hosts.is_empty() && !options.open {
        let known = KNOWN.iter().find(|k| k.0 == bare);
        let known = known.with_context(|| {
            format!(
                "say which host {bare} is for with --for api.example.com. Use --open only for a tool that needs the key itself"
            )
        })?;
        hosts.push(known.1.to_owned());
    }
    let value = hidden("key")?;
    usable(&value, &hosts)?;
    Vault::edit(|vault| {
        vault.put(&options.name, &value, hosts)?;
        Ok(show(&options.name, &vault.list.keys[&options.name]))
    })
}

fn show(name: &str, key: &Key) -> Value {
    json!({"name": name, "hosts": key.hosts, "kept": key.kept, "since": key.since,
        "given": if key.hosts.is_empty() { "itself" } else { "stand_in" }})
}

/// A value from one line of a .env file, without quotes or a trailing comment.
fn dotenv(line: &str) -> Option<(&str, &str)> {
    let line = line.trim();
    let line = line.strip_prefix("export ").unwrap_or(line);
    let (name, value) = line.split_once('=')?;
    let value = value.trim();
    let quoted = ['"', '\'']
        .iter()
        .find_map(|q| value.strip_prefix(*q)?.split(*q).next());
    let value = quoted.unwrap_or_else(|| value.split(" #").next().unwrap_or_default().trim());
    Some((name.trim(), value))
}

fn import(file: &Path, clean: bool) -> Result<Value> {
    let mut text =
        fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()))?;
    let (mut kept, mut different, mut unknown) = (Vec::new(), Vec::new(), Vec::new());
    let mut found = Vec::new();
    for (name, value) in text.lines().filter_map(dotenv) {
        if value.is_empty() || value == CLEANED {
            continue;
        }
        match KNOWN.iter().find(|k| k.0 == name) {
            Some((_, host, _)) if usable(value, &[host.to_string()]).is_ok() => {
                found.push((name.to_owned(), value.to_owned(), host.to_string()));
            }
            None if secretive(name) => unknown.push(name.to_owned()),
            _ => {}
        }
    }
    Vault::edit(|vault| {
        for (name, value, host) in &found {
            // A person may keep another key under this name on purpose.
            if vault.list.keys.contains_key(name) && vault.value(name)? != *value {
                different.push(name.clone());
                continue;
            }
            vault.put(name, value, vec![host.clone()])?;
            kept.push(name.clone());
        }
        Ok(())
    })?;
    if clean && !kept.is_empty() {
        for (name, value, _) in found.iter().filter(|f| kept.contains(&f.0)) {
            text = text
                .split_inclusive('\n')
                .map(|line| match dotenv(line) {
                    Some((n, v)) if n == name && v == value => {
                        line.replacen(value.as_str(), CLEANED, 1)
                    }
                    _ => line.to_owned(),
                })
                .collect();
        }
        // In place, so the file keeps its own permissions.
        fs::write(file, &text)?;
    }
    Ok(
        json!({"kept": kept, "already_different": different, "needs_a_host": unknown,
        "cleaned": clean && !kept.is_empty()}),
    )
}

/// Whether a variable is named like a credential.
pub(crate) fn secretive(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    [
        "TOKEN",
        "KEY",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "CREDENTIALS",
        "PAT",
    ]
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
    let here = std::env::temp_dir();
    let out = transport::invoke(&argv, &here, value.as_bytes(), 60_000, 1 << 16, &env)?;
    if !out.success {
        bail!(
            "{to} did not take the key. Check that Spool is installed there and signed in over SSH"
        );
    }
    Ok(json!({"name": name, "sent_to": to}))
}

pub fn run(action: Action) -> Result<Value> {
    match action {
        Action::Set(options) => set(&options),
        Action::List => {
            let vault = Vault::open()?;
            let keys: Vec<_> = vault.list.keys.iter().map(|(n, k)| show(n, k)).collect();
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
        let keys = [
            ("K".into(), "secret-1".into()),
            ("L".into(), "other-22".into()),
        ];
        let mut out = Vec::new();
        let parts = Parts(vec!["a secr", "et-1 b sec", "ret other", "-22secret-1 se"]);
        scrub(parts, &mut out, &keys);
        assert_eq!(String::from_utf8(out).unwrap(), "a [K] b secret [L][K] se");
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
        assert!(secretive("DATABASE_PASSWORD") && secretive("X_PAT") && !secretive("MONKEY"));
    }
}
