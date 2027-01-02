//! Generate an offline starter kit. Enable only explicitly selected workers.
use crate::kit;
use crate::quota::Window;
use crate::spec::{Action, Group, Map, Mission, Pool, Resource, digest, find, hash, identifier};
use crate::store::save;
use crate::transport::{self, PYTHON};
use crate::{agents, factories, map, meter, show};
use anyhow::{Context, Result, ensure};
use clap::builder::{PossibleValue, PossibleValuesParser};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fmt::Write,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

pub(crate) const CONSOLE: &str = "claude-console";

#[derive(clap::Args, Default)]
pub struct Options {
    #[arg(default_value = "spool-home")]
    dir: PathBuf,
    /// Enable a local model already installed on this machine.
    #[arg(long)]
    model: Option<String>,
    /// Use an OpenAI-compatible loopback port instead of Ollama.
    #[arg(long, requires="model", value_parser=clap::value_parser!(u16).range(1..))]
    port: Option<u16>,
    /// Add a named SSH peer. ALIAS=MODEL uses Ollama, ALIAS@PORT=MODEL uses a local HTTP server.
    #[arg(
        long = "peer",
        requires = "model",
        value_name = "ALIAS[@PORT]=MODEL",
        value_delimiter = ','
    )]
    peers: Vec<String>,
    /// Configure collectors or dashboard windows without contacting providers.
    #[arg(long, value_delimiter = ',', value_parser = profiles())]
    track: Vec<String>,
    /// Budget monitored accounts to one basis point per dispatch, with no percentage reserve.
    #[arg(long)]
    all_in: bool,
    /// Your own limit for an account whose sign-in shows none, such as claude=12/5h for 12 calls in any five hours. Takes the place of its --track.
    #[arg(long, requires = "all_in", value_delimiter = ',', value_name = "ACCOUNT=CALLS/TIME", value_parser = own_limit)]
    limit: Vec<(String, Window)>,
    /// Enable agents by name. Some need --all-in with --track or --limit, all others --project. Verify the account, credit scope and spending controls first.
    #[arg(long, value_delimiter = ',', value_parser = agents::names())]
    connect: Vec<String>,
    /// Git repository that connected agents without --track or --limit work in, in a copy of it.
    #[arg(long, requires = "connect", value_name = "PATH")]
    project: Option<PathBuf>,
    /// Let agents work that may cost money, where Spool cannot see who pays. Without it, a terminal asks.
    #[arg(long, requires = "project")]
    may_cost_money: bool,
    /// Pin the model covered by your Z.ai Coding Plan. Required for --connect glm.
    #[arg(long, requires = "connect", value_name = "MODEL")]
    glm_model: Option<String>,
    /// Pin an API model covered by the scoped OpenAI organization grant.
    #[arg(long, requires = "connect", value_name = "MODEL")]
    openai_model: Option<String>,
    /// Pin a model covered by the Anthropic organization grant.
    #[arg(long, requires = "connect", value_name = "MODEL")]
    anthropic_model: Option<String>,
    /// Absolute, empty folder already trusted by Devin. Required for --connect devin.
    #[arg(long, requires = "connect", value_name = "PATH")]
    devin_workspace: Option<PathBuf>,
    /// Use a metered Devin model instead of requiring included SWE High.
    #[arg(long, requires = "devin_workspace", value_name = "UID")]
    devin_model: Option<String>,
    /// Use this non-SWE UID only while the signed-in CLI marks it Free.
    #[arg(
        long,
        requires = "devin_workspace",
        conflicts_with = "devin_model",
        value_name = "UID"
    )]
    devin_preview: Option<String>,
    /// Allow every model that the signed-in CLI marks Free, not only SWE.
    #[arg(
        long,
        requires = "devin_workspace",
        conflicts_with_all = ["devin_model", "devin_preview"]
    )]
    devin_free: bool,
    /// Ask bundled writers for exact text replacements. Readers are unchanged.
    #[arg(long)]
    replace: bool,
    /// Show what a pack of mission templates would run and write. Makes nothing.
    #[arg(long, value_name = "PACK")]
    pack: Option<PathBuf>,
    /// The sha256 that showing the pack printed. Copies that pack into the new kit.
    #[arg(long, requires = "pack", value_name = "SHA256")]
    expect: Option<String>,
}

/// Reads a pack of mission templates. The adapter never runs a command from it.
const PACKS: &str = include_str!("../adapters/template_packs.py");

const CLAUDE_INSTALL: [&str; 8] = [
    "npm",
    "ci",
    "--prefix",
    "./claude-usage",
    "--omit=optional",
    "--ignore-scripts",
    "--no-audit",
    "--no-fund",
];
const CLAUDE_USAGE: [(&str, &str); 2] = [
    kit::PACKAGE,
    (
        "claude-usage/package-lock.json",
        include_str!("../adapters/claude-usage/package-lock.json"),
    ),
];
/// Calls of an account whose limits nobody reads, until a person changes that.
const FEW: u64 = 5;
const SOURCE: &str = "def free_slots(total, busy):\n    return max(0, total + busy)\n";
// Compare bytes instead of importing a model's proposed Python program.
pub(crate) const CHECK: &str = r#"import os
import stat

expected = b"def free_slots(total, busy):\n    return max(0, total - busy)"
path = "slots.py"
if os.path.islink(path):
    raise SystemExit(1)
flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0)
try:
    with os.fdopen(os.open(path, flags), "rb") as file:
        if not stat.S_ISREG(os.fstat(file.fileno()).st_mode):
            raise SystemExit(1)
        actual = file.read(len(expected) + 2)
except OSError:
    raise SystemExit(2)
raise SystemExit(0 if actual in (expected, expected + b"\n") else 1)
"#;

/// What `--track` takes. The names with `dual` are from when a person had to know how many
/// limits a plan has. They still work, and nobody has to choose between them any more.
fn profiles() -> PossibleValuesParser {
    const NAMES: [&str; 18] = [
        "codex",
        "codex-dual",
        "agy",
        "claude",
        "claude-web",
        "claude-cli",
        "claude-cli-dual",
        "duet",
        "fable",
        "grok",
        "grok-cli",
        "glm",
        "muse",
        "devin-pro",
        "devin-max",
        "devin-max-cli",
        "openai",
        "anthropic",
    ];
    let name = |name: &'static str| PossibleValue::new(name).hide(name.ends_with("-dual"));
    PossibleValuesParser::new(NAMES.map(name))
}

fn own_limit(text: &str) -> Result<(String, Window), String> {
    let (id, rest) = text.split_once('=').unwrap_or_default();
    let (calls, time) = rest.split_once('/').unwrap_or_default();
    let limit = calls.parse();
    let limit = limit.map_err(|_| "use ACCOUNT=CALLS/TIME, such as claude=12/5h")?;
    let seconds = map::seconds(time)?;
    Ok((id.into(), Window::Rolling { limit, seconds }))
}

/// Whose plan a worker draws from.
fn account(worker: &str) -> &str {
    match worker {
        "opus" | "fable" => "claude",
        own => own,
    }
}

struct Peer<'a> {
    host: &'a str,
    model: &'a str,
    port: Option<u16>,
}

fn validate_model(name: &str, port: Option<u16>) -> Result<()> {
    // The server receives an identifier, never a path to open here. OpenSSH
    // joins argv, so even absolute MLX IDs must fit one literal shell word.
    ensure!(
        name.bytes().next().is_some_and(
            |b| b.is_ascii_alphanumeric() || (port.is_some() && b == b'/' && name.len() > 1)
        ) && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:/-+@".contains(&b)),
        "expected a model ID such as org/model:tag or an absolute path with --port"
    );
    ensure!(
        !name.split('/').any(|part| part == ".."),
        "model ID or path cannot contain .. segments"
    );
    if let Some(port) = port {
        ensure!(port > 0, "model server port must be 1 through 65535");
    }
    // Ollama serves its cloud models on an OpenAI-compatible port too.
    // An absolute path names a file, whatever its ending.
    let lower = name.to_ascii_lowercase();
    ensure!(
        name.starts_with('/') || !(lower.ends_with("-cloud") || lower.ends_with(":cloud")),
        "choose a local Ollama model"
    );
    Ok(())
}

fn parse_peers(specs: &[String]) -> Result<Vec<Peer<'_>>> {
    ensure!(specs.len() <= 16, "at most 16 readers per team");
    let mut hosts = BTreeSet::new();
    let mut peers = Vec::new();
    for spec in specs {
        let (alias, model) = spec
            .split_once('=')
            .context("use --peer ALIAS=MODEL or ALIAS@PORT=MODEL")?;
        let (host, port) = if let Some((host, raw)) = alias.split_once('@') {
            let port = if raw.bytes().all(|b| b.is_ascii_digit()) {
                raw.parse::<u16>().ok().filter(|&port| port > 0)
            } else {
                None
            }
            .with_context(|| {
                format!(
                    "invalid peer port in {spec}; use ALIAS@PORT=MODEL with port 1 through 65535"
                )
            })?;
            (host, Some(port))
        } else {
            (alias, None)
        };
        crate::spec::ssh_alias(host)?;
        ensure!(
            host.bytes()
                .next()
                .is_some_and(|b| b.is_ascii_alphanumeric()),
            "expected an SSH alias starting with a letter or digit"
        );
        ensure!(
            hosts.insert(host.to_ascii_lowercase()),
            "duplicate SSH alias {host}; remove or rename one --peer"
        );
        validate_model(model, port)?;
        peers.push(Peer { host, model, port });
    }
    Ok(peers)
}

fn action(writer: &str, readers: Vec<String>) -> Action {
    Action {
        max_attempts: None,
        readers,
        writer: writer.into(),
    }
}

fn group(billing: &str, limit: u64) -> Group {
    Group {
        name: None,
        windows: vec![],
        slots: 1,
        limit,
        billing: billing.into(),
        expires_at: None,
        spare: None,
        shared: false,
    }
}

fn resource(
    group: &str,
    host: Option<&str>,
    entry: [&str; 2],
    args: &[&str],
    env: &[&str],
) -> Resource {
    Resource {
        target: None,
        _follow: (),
        windows: vec![],
        group: group.into(),
        command: [entry[0], "-I", entry[1]]
            .into_iter()
            .chain(args.iter().copied())
            .map(String::from)
            .collect(),
        env: env.iter().copied().map(String::from).collect(),
        units: 1,
        context_bytes: 32_768,
        host: host.map(String::from),
        capabilities: vec!["python".into()],
        apps: vec![],
        probe: true,
        pick: None,
        disabled: true,
    }
}

fn starter_pool(
    worker: &str,
    model: Option<&str>,
    port: Option<u16>,
    peers: &[Peer<'_>],
    glm_model: Option<&str>,
    devin_workspace: Option<&str>,
) -> Pool {
    let mut groups = Map::new();
    for (billing, limit, names) in [
        ("local", 100, &["here", "mini", "studio"][..]),
        (
            "subscription",
            5,
            &["codex", "claude", "grok", "agy", "devin", "glm"][..],
        ),
        ("credit", 5, &["openai", "anthropic"][..]),
    ] {
        for name in names {
            groups.insert((*name).into(), group(billing, limit));
        }
    }

    let mut resources = Map::new();
    let mut actions = Map::new();
    let mut add = |id: &str, group: &str, host: Option<&str>, args: &[&str], env: &[&str]| {
        let entry = if host.is_some() {
            ["python3", "spool-home/worker.py"]
        } else {
            [PYTHON, worker]
        };
        resources.insert(id.into(), resource(group, host, entry, args, env));
        actions.insert(id.into(), action(id, vec![]));
    };

    let writer = if port.is_some() { "local" } else { "ollama" };
    let ollama = [
        "ollama",
        "--model",
        model.filter(|_| port.is_none()).unwrap_or("OLLAMA_MODEL"),
    ];
    add("ollama", "here", None, &ollama, &[]);
    add(
        "local",
        "here",
        None,
        &[
            "local",
            "--model",
            model.filter(|_| port.is_some()).unwrap_or("LOCAL_MODEL"),
            "--port",
            &port.unwrap_or(8000).to_string(),
        ],
        &[],
    );
    for cli in ["codex", "claude", "grok"] {
        add(cli, cli, None, &[cli, "--allow-remote"], &["HOME"]);
    }
    // Keep the worker in the Gemini Models bucket tracked by the agy collector.
    add(
        "agy",
        "agy",
        None,
        &["agy", "--allow-remote", "--model", "gemini-neon"],
        &["HOME"],
    );
    add(
        "devin",
        "devin",
        None,
        &[
            "devin",
            "--allow-remote",
            "--devin-workspace",
            devin_workspace.unwrap_or("/REPLACE/trusted-empty-devin-directory"),
        ],
        &["HOME"],
    );
    add(
        "glm",
        "glm",
        None,
        &[
            "glm",
            "--allow-remote",
            "--model",
            glm_model.unwrap_or("GLM_MODEL"),
        ],
        &["HOME", "ZAI_CODING_PLAN_KEY"],
    );
    add(
        "openai",
        "openai",
        None,
        &["openai", "--allow-remote", "--model", "OPENAI_MODEL"],
        &[
            "OPENAI_API_KEY",
            "OPENAI_ORGANIZATION_ID",
            "OPENAI_PROJECT_ID",
        ],
    );
    add(
        "anthropic",
        "anthropic",
        None,
        &["anthropic", "--allow-remote", "--model", "ANTHROPIC_MODEL"],
        &["ANTHROPIC_API_KEY", "ANTHROPIC_WORKSPACE_ID"],
    );

    // Different hosts may consume the same subscription. Reserve against one group.
    add("mini-ollama", "mini", Some("spool-mini"), &ollama, &[]);
    add(
        "studio-ollama",
        "studio",
        Some("spool-studio"),
        &ollama,
        &[],
    );
    add(
        "mini-codex",
        "codex",
        Some("spool-mini"),
        &["codex", "--allow-remote"],
        &[],
    );
    add(
        "studio-claude",
        "claude",
        Some("spool-studio"),
        &["claude", "--allow-remote"],
        &[],
    );
    let mut readers = Vec::new();
    for (index, peer) in peers.iter().enumerate() {
        let id = format!("peer-{}", index + 1);
        let port_arg = peer.port.map(|p| p.to_string());
        let provider = if peer.port.is_some() {
            "local"
        } else {
            "ollama"
        };
        let mut args = vec![provider, "--model", peer.model];
        if let Some(value) = port_arg.as_deref() {
            args.extend(["--port", value]);
        }
        add(&id, &id, Some(peer.host), &args, &[]);
        groups.insert(id.clone(), groups["here"].clone());
        readers.push(id);
    }
    if model.is_some() {
        resources.get_mut(writer).unwrap().disabled = false;
    }
    if !readers.is_empty() {
        for id in &readers {
            resources.get_mut(id).unwrap().disabled = false;
        }
        actions.insert("team".into(), action(writer, readers));
    }

    for (name, a, b) in [
        ("three-macs", "mini-ollama", "studio-ollama"),
        ("peer-review", "mini-codex", "studio-claude"),
    ] {
        actions.insert(name.into(), action("ollama", vec![a.into(), b.into()]));
    }
    Pool {
        version: 1,
        _model_sources: (),
        windows: Map::new(),
        collectors: Map::new(),
        groups,
        resources,
        actions,
        default: writer.into(),
        planner: vec![],
        check_inside: None,
        storage: Map::new(),
        checks: vec![],
        teammates: Map::new(),
    }
}

#[derive(serde::Serialize)]
struct Step<'a> {
    id: &'static str,
    /// What it is for, in words for a person.
    why: &'static str,
    cwd: &'a Path,
    argv: Vec<&'a str>,
    contacts: Vec<&'a str>,
    command: String,
}

/// How to go to a folder, from where the reader is.
pub(crate) fn cd(root: &Path) -> String {
    let here = std::env::current_dir().and_then(|dir| dir.canonicalize());
    let near = here.ok().and_then(|here| root.strip_prefix(here).ok());
    // Quotes do not stop a shell from reading a leading dash as options.
    let near = near
        .filter(|path| !path.to_string_lossy().starts_with('-'))
        .unwrap_or(root);
    let safe = |b: u8| b.is_ascii_alphanumeric() || b"._-/".contains(&b);
    match near.to_str() {
        Some(name) if name.bytes().all(safe) => format!("cd {name}"),
        _ if cfg!(windows) => format!("Set-Location -LiteralPath {}", quoted(near)),
        _ => format!("cd {}", quoted(near)),
    }
}

#[cfg(unix)]
fn quoted(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"))
}

#[cfg(unix)]
fn setup_command(root: &Path, argv: &[&str]) -> String {
    format!("(cd {} && {})", quoted(root), argv.join(" "))
}

#[cfg(windows)]
fn quoted(root: &Path) -> String {
    // PowerShell location changes can reject the verbatim prefix returned by
    // canonicalize. Only use the shorter spelling if it resolves to this kit.
    let original = root.to_string_lossy();
    let standard = original.strip_prefix(r"\\?\").and_then(|suffix| {
        if let Some(unc) = suffix.strip_prefix(r"UNC\") {
            Some(format!(r"\\{unc}"))
        } else if suffix.as_bytes().get(1) == Some(&b':') {
            Some(suffix.to_owned())
        } else {
            None
        }
    });
    let path = standard
        .as_deref()
        .filter(|s| Path::new(s).canonicalize().as_deref().ok() == Some(root))
        .unwrap_or(&original);
    // PowerShell also treats typographic apostrophes as quotes. Keep those
    // outside the literal so even a pasted command preserves the actual path.
    let mut directory = String::new();
    for c in path.chars() {
        match c {
            '\'' => directory.push_str("''"),
            '\u{2018}'..='\u{201b}' => directory.push_str(&format!("' + [char]{} + '", c as u32)),
            _ => directory.push(c),
        }
    }
    format!("('{directory}')")
}

#[cfg(windows)]
fn setup_command(root: &Path, argv: &[&str]) -> String {
    format!(
        "& {{ Push-Location -LiteralPath {} -ErrorAction Stop; try {{ {} }} finally {{ Pop-Location }} }}",
        quoted(root),
        argv.join(" ")
    )
}

fn create_private(dir: &Path) -> std::io::Result<()> {
    let builder = &mut fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    // Windows inherits permissions from the operator-selected parent.
    builder.create(dir)
}

fn console_worker(
    pool: &mut Pool,
    worker: [&str; 2],
    folder: &Path,
    model: &str,
    all_in: bool,
) -> Result<()> {
    ensure!(cfg!(unix), "Claude Console sign-in needs macOS or Linux");
    ensure!(
        crate::providers::public_id(model)
            && model
                .strip_prefix("claude-")
                .is_some_and(|id| { id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric) })
            && crate::providers::pinned(model),
        "pin an exact claude- model for {CONSOLE}"
    );
    ensure!(
        !pool.resources.contains_key(CONSOLE) && !pool.actions.contains_key(CONSOLE),
        "{CONSOLE} is already in the pool"
    );
    let folder = folder.to_str().context("expected a UTF-8 sign-in folder")?;
    let group = pool
        .groups
        .entry("anthropic".into())
        .or_insert_with(|| group("credit", FEW));
    ensure!(group.billing == "credit", "anthropic needs credit billing");
    // What is left of the credit bounds it then. A limit of the person's own stays.
    if all_in && group.limit == FEW {
        group.limit = crate::spec::unlimited();
    }
    if group.windows.is_empty() {
        group.windows.push("anthropic-grant".into());
    }
    if group.windows.iter().any(|id| id == "anthropic-grant") {
        pool.windows
            .entry("anthropic-grant".into())
            .or_insert(crate::quota::Window::Observed {
                limit: if all_in { 10_000 } else { 100 },
                max_age_seconds: 300,
                estimate: false,
            });
    }
    ensure!(
        pool.groups["anthropic"].windows.iter().any(|id| {
            crate::meter::is_observed(pool, id)
                && !crate::meter::collected(pool, id)
                && crate::holdings::is_credit(pool, id)
        }),
        "anthropic needs a credit window you can enter"
    );
    let mut r = resource(
        "anthropic",
        None,
        worker,
        &[
            "claude",
            "--console",
            folder,
            "--model",
            model,
            "--allow-remote",
        ],
        &["HOME"],
    );
    r.context_bytes = 65_536;
    r.disabled = false;
    pool.resources.insert(CONSOLE.into(), r);
    pool.actions.insert(CONSOLE.into(), action(CONSOLE, vec![]));
    Ok(())
}

fn console_folder(state: &Path) -> Result<PathBuf> {
    match fs::symlink_metadata(state) {
        Ok(info) => ensure!(info.is_dir(), "expected a real .spool directory"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => create_private(state)?,
        Err(error) => return Err(error.into()),
    }
    let folder = state.join(CONSOLE);
    create_private(&folder).context("Claude Console needs a new sign-in folder")?;
    Ok(folder)
}

pub(crate) fn add_console(path: &Path, state: &Path, mut pool: Pool, model: &str) -> Result<Value> {
    let mut commands = pool
        .resources
        .values()
        .filter(|worker| worker.host.is_none());
    let [python, script] = commands
        .find_map(|worker| match worker.command.as_slice() {
            [python, isolate, script, ..]
                if isolate == "-I"
                    && Path::new(script).is_absolute()
                    && Path::new(script)
                        .file_name()
                        .is_some_and(|name| name == "worker.py") =>
            {
                Some([python.clone(), script.clone()])
            }
            _ => None,
        })
        .context("the pool has no worker.py of this computer")?;
    // As in a new factory. There a plan has no limit but its own.
    let mut groups = pool.groups.values();
    let all_in = groups.any(|g| !g.windows.is_empty() && g.limit == crate::spec::unlimited());
    console_worker(
        &mut pool,
        [&python, &script],
        &state.join(CONSOLE),
        model,
        all_in,
    )?;
    pool.validate()?;
    let _one = crate::agents::one_edit(state)?;
    let mut original: Value = crate::spec::read(path)?;
    let configured = pool.file()?;
    for (part, id) in [
        ("groups", "anthropic"),
        ("windows", "anthropic-grant"),
        ("resources", CONSOLE),
        ("actions", CONSOLE),
    ] {
        if original[part].get(id).is_none()
            && let Some(value) = configured[part].get(id)
        {
            original[part][id] = value.clone();
        } else if part == "groups" {
            let group = original[part][id].as_object_mut().context("no group")?;
            for key in ["windows", "limit"] {
                // The file names no limit where there is none.
                match configured[part][id].get(key) {
                    Some(value) => group.insert(key.into(), value.clone()),
                    None => group.remove(key),
                };
            }
        }
    }
    let folder = console_folder(state)?;
    if let Err(error) = save(path, &original) {
        let _ = fs::remove_dir(folder);
        return Err(error);
    }
    let mut summary =
        "Run `spool access --sign-in claude-console`, then enter the credit. Restart \
        any running shift."
            .to_owned();
    let limit = pool.groups["anthropic"].limit;
    if limit < crate::spec::unlimited() {
        summary += &format!(
            " It stops after {limit} calls. To change that, edit the `limit` of `anthropic` in the pool."
        );
    }
    Ok(json!({"connected":[CONSOLE],"pool":path,"contacted":false,"summary":summary}))
}

struct KitCleanup {
    path: PathBuf,
    armed: bool,
}

impl Drop for KitCleanup {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

/// Agents that a factory can also get later. The others need a model, a folder or a grant.
const LATER: [&str; 6] = ["claude", "opus", "fable", "codex", "grok", "agy"];

/// Agents that work with one plan of Claude, each with a model of its own.
const CLAUDES: [&str; 3] = ["claude", "opus", "fable"];

/// What reads the limits that an agent keeps to, the best first.
fn need(id: &str) -> &str {
    match id {
        "claude" | "opus" => "claude-cli",
        "fable" => "claude-cli,fable",
        "devin" => "devin-pro, devin-max or devin-max-cli",
        // The other one gives it no work until Chrome shows a page. This one reads a terminal,
        // which Windows has no way to do.
        "grok" if cfg!(unix) => "grok-cli or grok",
        _ => id,
    }
}

/// The first of them.
pub(crate) fn reads(id: &str) -> &str {
    need(id).split(" or ").next().unwrap_or(id)
}

/// Whose limits are read, and who works within them.
struct Measured<'a> {
    usage: &'a Path,
    track: &'a [String],
    connect: &'a [String],
    all_in: bool,
}

impl Measured<'_> {
    fn set(&self, pool: &mut Pool, limit: Vec<(String, Window)>) -> Result<()> {
        meter::configure(pool, self.usage, self.track)?;
        for (id, window) in limit {
            let group = pool.groups.get_mut(&id);
            let group = group.filter(|group| group.billing == "subscription");
            let group = group.with_context(|| {
                format!(
                    "--limit is for the account of a plan, such as claude or codex, not for {id}"
                )
            })?;
            ensure!(
                self.connect.iter().any(|worker| account(worker) == id),
                "--limit {id} needs --connect {id}"
            );
            // With both it would still wait for the reading.
            ensure!(
                group.windows.is_empty(),
                "choose one --track or one --limit for {id}"
            );
            let name = format!("{id}-your-limit");
            group.windows.push(name.clone());
            pool.windows.insert(name, window);
        }
        let claude_cli = pool.collectors.contains_key("claude");
        let limited = pool.windows.contains_key("claude-your-limit");
        let fable = pool.windows.contains_key("fable");
        let asked = |name: &str| self.connect.iter().any(|id| id == name);
        for (id, wanted) in [
            ("opus", asked("opus")),
            ("fable", fable || limited && asked("fable")),
        ] {
            if (claude_cli || limited) && wanted {
                let mut worker = pool.resources["claude"].clone();
                if fable && id == "fable" {
                    worker.windows.push(id.into());
                }
                worker.command.extend(["--model".into(), id.into()]);
                pool.resources.insert(id.into(), worker);
                let mut action = pool.actions["claude"].clone();
                action.writer = id.into();
                pool.actions.insert(id.into(), action);
            }
        }
        if fable || !pool.groups["claude"].windows.is_empty() {
            // A general worker must not select Fable through the CLI default,
            // even when the operator tracks only the general allowance.
            for key in ["claude", "studio-claude"] {
                pool.resources
                    .get_mut(key)
                    .unwrap()
                    .command
                    .extend(["--model".into(), "sonnet".into()]);
            }
        }
        if self.all_in {
            // A group limit is cumulative across resets. Keep the small default
            // for untracked accounts. For monitored accounts let each fresh
            // window, including the final 0.01%, control placement.
            for key in ["claude", "opus", "glm", "fable"] {
                if let Some(worker) = pool.resources.get_mut(key) {
                    worker.command.push("--quota-events".into());
                }
            }
            for group in pool.groups.values_mut().filter(|g| !g.windows.is_empty()) {
                group.limit = crate::spec::unlimited();
            }
            for window in pool.windows.values_mut() {
                if let crate::quota::Window::Observed { limit, .. } = window {
                    *limit = 10_000;
                }
            }
        }
        Ok(())
    }
}

/// Let these agents work within the limits of their plans.
fn enable(pool: &mut Pool, ids: &[&String], all_in: bool) -> Result<()> {
    let ready = |id: &str| {
        let read = !pool.groups[account(id)].windows.is_empty();
        all_in && read && pool.resources.contains_key(id)
    };
    let missing: Vec<_> = ids.iter().filter(|id| !ready(id)).collect();
    if let Some(first) = missing.first() {
        let list = |words: &mut dyn Iterator<Item = &str>| words.collect::<Vec<_>>().join(",");
        let mut track: Vec<_> = missing.iter().map(|id| need(id)).collect();
        track.dedup();
        let track = list(&mut track.into_iter());
        let named = list(&mut missing.iter().map(|id| id.as_str()));
        let missing = format!("--connect {named} requires --track {track} and --all-in");
        let account = account(first);
        ensure!(pool.groups[account].billing == "subscription", missing);
        anyhow::bail!(
            "{missing}. If its sign-in shows no limits, name --limit {account}=CALLS/TIME in place of --track."
        );
    }
    for id in ids {
        let r = pool.resources.get_mut(*id).context("no such worker")?;
        ensure!(r.disabled, "duplicate connected account: {id}");
        r.disabled = false;
    }
    Ok(())
}

/// The command that gives this factory an agent it was made without.
pub(crate) fn later(pool: &Pool, id: &str) -> Option<String> {
    let known = LATER.contains(&id) && pool.groups.contains_key(account(id));
    let track = reads(id);
    (known && in_the_way(pool, id).is_none())
        .then(|| format!("spool pool --connect {id} --track {track}"))
}

/// The worker that has the plan of this agent already. The models of one plan of Claude can
/// be agents side by side.
fn in_the_way<'a>(pool: &'a Pool, id: &str) -> Option<&'a String> {
    let beside = |own: &str| own != id && [own, id].iter().all(|id| CLAUDES.contains(id));
    let mut workers = pool.resources.iter();
    let used =
        |(own, r): &(&String, &Resource)| r.group == account(id) && !r.disabled && !beside(own);
    workers.find(used).map(|(own, _)| own)
}

/// Take over what is new, and leave what a person wrote. `before` has what stood there when
/// nobody had touched it.
fn adopt(ours: &mut Value, new: &Value, before: &[&Value]) {
    match (ours, new) {
        (Value::Object(ours), Value::Object(new)) => {
            let was = |key: &str| before.iter().filter_map(|b| b.get(key)).collect::<Vec<_>>();
            for (key, value) in new {
                match ours.get_mut(key) {
                    Some(mine) => adopt(mine, value, &was(key)),
                    None => _ = ours.insert(key.clone(), value.clone()),
                }
            }
            ours.retain(|key, value| new.contains_key(key) || !was(key).contains(&&*value));
        }
        (ours, new) if before.contains(&&*ours) => *ours = new.clone(),
        _ => {}
    }
}

/// Whether this word starts the assignments of a settings folder.
fn launches(word: &str) -> bool {
    Path::new(word)
        .file_name()
        .is_some_and(|name| name == "env")
}

/// A new model of Claude uses the same account folder as the worker that already has the plan.
fn inherit_claude_account(
    old: &Pool,
    before: &Value,
    file: &mut Value,
    ids: &[String],
) -> Result<()> {
    let Some(sibling) = CLAUDES
        .iter()
        .find_map(|own| old.resources.get(*own).filter(|r| !r.disabled))
    else {
        return Ok(());
    };
    let prefix: Vec<_> = sibling
        .command
        .iter()
        .take_while(|word| launches(word) || word.contains('='))
        .cloned()
        .collect();
    let prefix = match prefix.first().is_some_and(|word| launches(word)) {
        true => prefix,
        false => vec![],
    };
    if let Some(env) = before["collectors"]["claude"].get("env")
        && let Some(into) = file["collectors"].get_mut("claude")
    {
        into["env"] = env.clone();
    }
    for id in ids.iter().filter(|id| CLAUDES.contains(&id.as_str())) {
        let Some(resource) = file["resources"].get_mut(id.as_str()) else {
            continue;
        };
        resource["env"] = json!(sibling.env);
        if prefix.is_empty() {
            continue;
        }
        let current = resource["command"].as_array().cloned().unwrap_or_default();
        let start = current
            .iter()
            .position(|word| {
                !word.as_str().is_some_and(launches)
                    && !word.as_str().is_some_and(|w| w.contains('='))
            })
            .unwrap_or(0);
        let mut command = prefix.clone();
        command.extend(
            current
                .into_iter()
                .skip(start)
                .filter_map(|word| word.as_str().map(str::to_owned)),
        );
        resource["command"] = json!(command);
    }
    Ok(())
}

/// Give a factory that is there one more agent with a plan of its own, as if it had been made
/// with it.
pub(crate) fn join(path: &Path, ids: &[String], track: &[String]) -> Result<Value> {
    let old: Pool = crate::spec::read(path)?;
    let mut file: Value = crate::spec::read(path)?;
    for id in ids {
        ensure!(
            LATER.contains(&id.as_str()),
            "{id} is connected when you make a factory. See `spool docs providers`"
        );
        if let Some(own) = in_the_way(&old, id) {
            ensure!(own != id, "{id} is connected already");
            anyhow::bail!(
                "{own} is connected already, with the same plan as {id}. Only a new factory can have both"
            );
        }
    }
    let [_, script] = kit::worker(&old)?;
    let root = Path::new(&script).parent().context("no folder")?;
    // Those that work with the same plan already, and go on.
    let on = CLAUDES.iter().filter(|own| {
        let other = !ids.iter().any(|id| id == *own);
        let same = ids.iter().any(|id| account(id) == account(own));
        other && same && old.resources.get(**own).is_some_and(|r| !r.disabled)
    });
    let on: Vec<_> = on.map(|own| (*own).to_owned()).collect();
    let mut track = track.to_vec();
    if on.iter().chain(ids).any(|id| id == "fable") && !track.iter().any(|name| name == "fable") {
        track.push("fable".into());
    }
    let made = |track: &[String], connect: &[String], all_in| {
        let mut pool = starter_pool(&script, None, None, &[], None, None);
        let measured = Measured {
            usage: &root.join("usage.py"),
            track,
            connect,
            all_in,
        };
        measured.set(&mut pool, vec![])?;
        for id in connect {
            let read = !pool.groups[account(id)].windows.is_empty();
            let how = later(&old, id).or_else(|| on.contains(id).then(String::new));
            let how = how.context("this pool has no such account")?;
            ensure!(
                read && pool.resources.contains_key(id),
                "Spool has to read what is left of the plan: `{how}`"
            );
        }
        enable(&mut pool, &connect.iter().collect::<Vec<_>>(), true)?;
        Ok::<_, anyhow::Error>(pool)
    };
    let pool = made(&track, &[ids, &on].concat(), true)?;
    let new = pool.file()?;
    // How a factory can have been made in which the agent does not work yet.
    let mut before = vec![];
    for track in [&[][..], track.as_slice()] {
        for all_in in [false, true] {
            before.push(made(track, &[], all_in)?.file()?);
        }
    }
    // Or with fewer limits to read, for those that work already.
    for left_out in track.iter().filter(|_| !on.is_empty()) {
        let fewer = track.iter().filter(|name| *name != left_out);
        let fewer: Vec<_> = fewer.cloned().collect();
        if let Ok(pool) = made(&fewer, &on, true) {
            before.push(pool.file()?);
        }
    }
    let mut parts = vec![];
    for id in ids {
        parts.extend([("actions", &**id), ("groups", account(id))]);
        let workers = pool.resources.iter();
        let same = workers.filter(|(_, r)| r.group == account(id));
        for (id, worker) in same {
            parts.push(("resources", id));
            parts.extend(worker.windows.iter().map(|window| ("windows", &**window)));
        }
        let windows = pool.groups[account(id)].windows.iter();
        parts.extend(windows.map(|window| ("windows", &**window)));
    }
    parts.extend(pool.collectors.keys().map(|name| ("collectors", &**name)));
    for (part, id) in parts {
        let Some(value) = new[part].get(id) else {
            continue;
        };
        let place = file.as_object_mut().context("expected a pool")?;
        let place = place.entry(part).or_insert_with(|| json!({}));
        let place = place.as_object_mut().context("expected a pool")?;
        match place.get_mut(id) {
            Some(ours) => {
                let was: Vec<_> = before.iter().map(|b| &b[part][id]).collect();
                adopt(ours, value, &was);
            }
            None => _ = place.insert(id.into(), value.clone()),
        }
    }
    inherit_claude_account(&old, &crate::spec::read(path)?, &mut file, ids)?;
    let now: Pool = serde_json::from_value(file.clone())?;
    now.validate()?;
    let mut summary = format!(
        "{} may work now, until nothing is left of the plan. Nobody was contacted.\n",
        ids.join(", ")
    );
    if pool.collectors.contains_key("claude") && !root.join(kit::CLAUDE).exists() {
        for (name, content) in CLAUDE_USAGE {
            fs::create_dir_all(root.join(name).parent().context("no folder")?)?;
            fs::write(root.join(name), content)?;
        }
        kit::add(root, kit::CLAUDE)?;
        let install = CLAUDE_INSTALL.join(" ");
        write!(
            summary,
            "\nInstall what reads Claude's usage:\n  {install}\n"
        )?;
    }
    save(path, &file)?;
    summary += "\nAsk each one how much is left now:\n  spool usage --table --refresh\n";
    summary += "\nA running `spool queue work` takes it up by itself.";
    Ok(json!({"connected":ids, "pool":path, "contacted":false, "summary":summary}))
}

fn setup_steps<'a>(root: &'a Path, pool: &'a Pool, connected: bool) -> Vec<Step<'a>> {
    let mut steps = vec![];
    // The directory is the only user input in a shell command. Keep every
    // argv word fixed by the starter kit, including the local action name.
    let mut add = |id, why, argv: Vec<&'a str>, contacts| {
        let command = setup_command(root, &argv);
        steps.push(Step {
            id,
            why,
            cwd: root,
            argv,
            contacts,
            command,
        });
    };
    let local = !pool.resources[&pool.default].disabled;
    if !pool.windows.is_empty() {
        add(
            "usage",
            "See how much each plan has left",
            vec!["spool", "usage", "--table"],
            vec![],
        );
    } else if !local {
        add(
            "pool",
            "See what Spool can use",
            vec!["spool", "pool"],
            vec![],
        );
    }
    let read = |id: &String| meter::is_observed(pool, id);
    if pool.groups["devin"].windows.iter().any(read) && !pool.collectors.contains_key("devin") {
        let plan = if pool.windows.contains_key("devin-pro-day") {
            "pro"
        } else {
            "max"
        };
        add(
            "devin-demo",
            "See how the reading of Devin's usage looks, with made-up numbers",
            vec![
                PYTHON,
                "-I",
                "desktop.py",
                "devin",
                "--plan",
                plan,
                "--demo",
            ],
            vec![],
        );
    }
    if pool.collectors.contains_key("claude") {
        add(
            "install-claude",
            "Install what reads Claude's usage",
            CLAUDE_INSTALL.to_vec(),
            vec!["npm"],
        );
    }
    if !pool.collectors.is_empty() {
        add(
            "refresh",
            "Ask each one how much is left now",
            vec!["spool", "usage", "--table", "--refresh"],
            pool.collectors.keys().map(String::as_str).collect(),
        );
    }
    if connected {
        // A forecast reads the ledger and never polls a provider or starts work.
        add(
            "forecast",
            "See who would get the first job",
            vec!["spool", "plan", "mission.json", "--all-in", "--forecast"],
            vec![],
        );
    }
    // A team plan also checks the local writer. Do not ask it twice.
    if local && !pool.actions.contains_key("team") {
        add(
            "local-plan",
            "See whether your local model is ready",
            vec![
                "spool",
                "plan",
                "mission.json",
                "--action",
                &pool.default,
                "--live",
            ],
            vec!["loopback"],
        );
    }
    if pool.actions.contains_key("team") {
        add(
            "team-plan",
            "See whether the whole team is ready",
            vec![
                "spool",
                "plan",
                "mission.json",
                "--action",
                "team",
                "--live",
                "--allow",
                "ssh",
            ],
            vec!["loopback", "ssh"],
        );
    }
    steps
}

pub fn init(options: Options) -> Result<Value> {
    let Options {
        dir,
        model,
        port,
        peers,
        track,
        all_in,
        limit,
        connect,
        project,
        may_cost_money,
        glm_model,
        openai_model,
        anthropic_model,
        devin_workspace,
        devin_model,
        devin_preview,
        devin_free,
        replace,
        pack,
        expect,
    } = options;
    if let Some(pack) = &pack {
        let shown = pack_report(pack, None)?;
        let Some(expect) = &expect else {
            let summary = pack_words(&shown);
            return Ok(json!({"version":1, "pack":shown, "summary":summary}));
        };
        ensure!(
            shown["sha256"].as_str() == Some(expect.as_str()),
            "the pack changed since it was shown"
        );
    }
    let described = agents::described(&connect);
    // Where no plan is read, there is none to use up.
    let unread = !described.is_empty() && described.len() == connect.len();
    ensure!(
        !all_in || unread || !track.is_empty() || !limit.is_empty(),
        "--all-in needs --track or --limit <ACCOUNT=CALLS/TIME>, which say what each plan has left. \
         For example: spool init factory --all-in --track claude-cli,codex --connect claude,codex"
    );
    if let Some(agent) = described.first() {
        ensure!(
            project.is_some(),
            "--connect {} needs --project REPOSITORY",
            agent.id
        );
    }
    ensure!(
        connect.iter().any(|id| id == "devin") == devin_workspace.is_some()
            && (devin_model.is_none() || devin_workspace.is_some()),
        "use --connect devin and --devin-workspace PATH together"
    );
    if let Some(uid) = &devin_model {
        // Same public UID grammar as the signed-in CLI inventory.
        ensure!(
            crate::providers::public_id(uid),
            "expected a Devin model UID from the CLI catalog"
        );
    }
    if let Some(uid) = &devin_preview {
        ensure!(
            devin_workspace.is_some()
                && devin_model.is_none()
                && crate::providers::public_id(uid)
                && uid.split(['-', '_', '.']).next() != Some("swe")
                && crate::providers::pinned(uid),
            "name one exact non-SWE model of Devin with --devin-preview"
        );
    }
    let console = connect.iter().any(|id| id == CONSOLE);
    ensure!(
        !console || (anthropic_model.is_some() && !connect.iter().any(|id| id == "anthropic")),
        "use --connect {CONSOLE} and --anthropic-model MODEL for sign-in instead of --connect anthropic"
    );
    ensure!(
        connect.iter().filter(|id| *id == CONSOLE).count() <= 1,
        "duplicate connected account: {CONSOLE}"
    );
    let grants = [
        ("openai", openai_model),
        (
            "anthropic",
            if console {
                None
            } else {
                anthropic_model.clone()
            },
        ),
    ];
    for (id, model) in &grants {
        ensure!(
            connect.iter().any(|v| v == id) == model.is_some(),
            "use --connect {id} and --{id}-model MODEL together"
        );
        if let Some(name) = model {
            let prefix = if *id == "openai" { "gpt-" } else { "claude-" };
            ensure!(
                crate::providers::public_id(name)
                    && name.strip_prefix(prefix).is_some_and(|s| s
                        .as_bytes()
                        .first()
                        .is_some_and(u8::is_ascii_alphanumeric)),
                "expected a {prefix} model for {id}"
            );
        }
    }
    ensure!(
        connect.iter().any(|id| id == "glm") == glm_model.is_some(),
        "use --connect glm and --glm-model MODEL together"
    );
    if let Some(name) = &glm_model {
        // Validate the identifier offline. Model entitlement belongs to the operator.
        ensure!(
            name.len() <= 128
                && name
                    .to_ascii_lowercase()
                    .strip_prefix("glm-")
                    .is_some_and(|id| {
                        id.split(['.', '-']).all(|part| {
                            !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric())
                        })
                    }),
            "expected a GLM model ID from your Coding Plan"
        );
    }
    let models = grants.iter().filter_map(|(_, model)| model.as_ref());
    ensure!(
        models
            .chain(&glm_model)
            .chain(&devin_model)
            .all(|name| crate::providers::pinned(name)),
        "pin an exact model, not a name that can move to another one"
    );
    ensure!(
        model.is_some() || (port.is_none() && peers.is_empty()),
        "--port and --peer require --model"
    );
    if let Some(name) = &model {
        validate_model(name, port)?;
    }
    let peers = parse_peers(&peers)?;
    // Resolve only the existing parent so parameter errors leave no partial kit.
    let name = dir.file_name().with_context(|| {
        format!(
            "{} is there already, and a factory gets a new folder. Name one, as in `spool init spool-home`",
            dir.display()
        )
    })?;
    let parent = dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent_dir = find(parent).with_context(|| {
        format!(
            "parent directory {} does not exist or cannot be accessed",
            parent.display()
        )
    })?;
    ensure!(
        parent_dir.is_dir(),
        "parent {} is not a directory",
        parent.display()
    );
    let root = parent_dir.join(name);
    // A trailing slash or dot would make the symlink check follow the link.
    let devin_workspace: Option<PathBuf> = devin_workspace.map(|path| path.components().collect());
    let devin_workspace = if let Some(path) = &devin_workspace {
        ensure!(
            path.is_absolute(),
            "--devin-workspace must be an absolute path; pass the full path to an empty pre-trusted directory"
        );
        ensure!(
            !path.is_symlink(),
            "--devin-workspace cannot be a symlink; pass the real path to an empty pre-trusted directory"
        );
        ensure!(
            path.is_dir(),
            "--devin-workspace must be an existing directory; create an empty directory and trust it in Devin first"
        );
        let real = path.canonicalize().with_context(|| {
            format!(
                "--devin-workspace {} cannot be accessed; check its permissions",
                path.display()
            )
        })?;
        let mut entries = fs::read_dir(&real).with_context(|| {
            format!(
                "--devin-workspace {} cannot be read; check its permissions",
                path.display()
            )
        })?;
        ensure!(
            entries
                .next()
                .transpose()
                .with_context(|| {
                    format!(
                        "--devin-workspace {} cannot be read; check its permissions",
                        path.display()
                    )
                })?
                .is_none(),
            "--devin-workspace must be empty; choose or create an empty directory trusted by Devin"
        );
        ensure!(
            !root.starts_with(&real),
            "the kit directory cannot be inside --devin-workspace; choose another folder for the kit or workspace"
        );
        Some(
            real.to_str()
                .context("expected a UTF-8 Devin workspace")?
                .to_owned(),
        )
    } else {
        None
    };
    let script = root.join("worker.py");
    let script_text = script.to_str().context("expected a UTF-8 path")?;
    let mut pool = starter_pool(
        script_text,
        model.as_deref(),
        port,
        &peers,
        glm_model.as_deref(),
        devin_workspace.as_deref(),
    );
    let measured = Measured {
        usage: &root.join("usage.py"),
        track: &track,
        connect: &connect,
        all_in,
    };
    measured.set(&mut pool, limit)?;
    let claude_cli = pool.collectors.contains_key("claude");
    let mut told = String::new();
    if let Some(project) = &project {
        ensure!(
            !described.is_empty(),
            "--project is for agents without --track or --limit"
        );
        let free = agents::may_work(&pool, &described, may_cost_money)?;
        told = agents::connect(&mut pool, [PYTHON, script_text], project, &described, free)?;
    }
    let own: Vec<_> = connect
        .iter()
        .filter(|id| *id != CONSOLE && !described.iter().any(|agent| agent.id == **id))
        .collect();
    enable(&mut pool, &own, all_in)?;
    for (id, model) in grants {
        if let Some(model) = model {
            let r = pool
                .resources
                .get_mut(id)
                .context("missing credit account")?;
            let slot = r
                .command
                .iter_mut()
                .find(|arg| arg.ends_with("_MODEL"))
                .context("missing API model placeholder")?;
            *slot = model;
            r.command.push("--require-account".into());
        }
    }
    if devin_workspace.is_some() {
        let r = pool.resources.get_mut("devin").unwrap();
        let uid = devin_model
            .as_deref()
            .or(devin_preview.as_deref())
            .unwrap_or("swe-high");
        r.command.extend(["--model".into(), uid.into()]);
        if devin_model.is_none() {
            // Keep observing the paid windows. Only the worker whose CLI rechecks
            // the Free tier before each dispatch can run independently of them.
            r.command
                .extend(["--devin-included".into(), "--decline-events".into()]);
            if let Some(uid) = devin_preview {
                r.command.extend(["--devin-preview".into(), uid]);
            }
            if devin_free {
                r.command.push("--devin-free".into());
            }
            r.group = "devin-included".into();
            let mut group = pool.groups["devin"].clone();
            // A limit of your own holds for every call.
            let windows = &pool.windows;
            group
                .windows
                .retain(|id| !matches!(windows[id], Window::Observed { .. }));
            pool.groups.insert(r.group.clone(), group);
        }
    }
    if console {
        console_worker(
            &mut pool,
            [PYTHON, script_text],
            &root.join(".spool").join(CONSOLE),
            anthropic_model.as_deref().unwrap(),
            all_in,
        )?;
    }
    if replace {
        for worker in pool.resources.values_mut() {
            worker.command.push("--replace".into());
        }
    }
    pool.validate()?;
    let team = pool.actions.get("team");
    let budget = team.map_or(3, |action| action.units(&pool));
    let mission: Mission = serde_json::from_value(json!({
        "version": 1, "family": "capacity", "root": ".",
        "goal": "Fix free_slots in slots.py. Change total + busy to total - busy. Preserve all other text.",
        "files": ["slots.py"], "writable": ["slots.py"], "budget": budget,
        "timeout_ms": 120_000, "verify": [PYTHON, "-I", "-S", root.join("check.py")],
        "verify_files": [root.join("check.py")]
    }))?;
    ensure!(
        !root.join("pool.json").is_file(),
        "{} is a factory already. In it, `spool pool --connect NAME --track NAME` adds an agent. For a new one, name another folder.",
        dir.display()
    );
    ensure!(
        // A link to a missing folder or a file named with a trailing slash
        // does not pass dir.exists(), so check the resolved path.
        !root.exists() && !root.is_symlink(),
        "{} is already there. Delete it or name another folder.",
        dir.display()
    );
    create_private(&root).context("choose a new directory under an existing parent")?;
    let mut cleanup = KitCleanup {
        path: root.clone(),
        armed: true,
    };
    if console {
        console_folder(&root.join(".spool"))?;
    }
    if claude_cli {
        create_private(&root.join("claude-usage"))?;
        for (name, content) in CLAUDE_USAGE {
            fs::write(root.join(name), content)?;
        }
    }
    let mut scripts = kit::SCRIPTS.to_vec();
    scripts.retain(|(name, _)| claude_cli || *name != kit::CLAUDE);
    kit::put(&root, &scripts, Map::new())?;
    fs::write(root.join("slots.py"), SOURCE)?;
    fs::write(root.join("check.py"), CHECK)?;
    // Inside a project, none of this belongs into its next commit or its checks.
    let inside = crate::checks::objects(&root).is_ok();
    let kept = ".spool/\npool.json\nbrowser.json\nclaude-usage/node_modules/\n";
    fs::write(root.join(".gitignore"), if inside { "*\n" } else { kept })?;
    mission.snapshot(&root)?;
    mission.verifier(&root)?;
    save(&root.join("mission.json"), &mission)?;
    save(&root.join("pool.json"), &pool.file()?)?;
    let installed = match (&pack, &expect) {
        (Some(pack), Some(expect)) => Some(pack_report(pack, Some((&root.join("pack"), expect)))?),
        _ => None,
    };
    cleanup.armed = false;
    factories::remember(&root.join("pool.json"), &pool);
    let peer_info: Vec<_> = team
        .iter()
        .flat_map(|a| &a.readers)
        .zip(&peers)
        .map(|(id, peer)| {
            json!({
                "id":id, "host":peer.host, "model":peer.model, "port":peer.port,
                "provider": if peer.port.is_some() { "local" } else { "ollama" }
            })
        })
        .collect();
    let steps = setup_steps(&root, &pool, all_in && (!own.is_empty() || console));
    let enabled: Vec<_> = pool
        .resources
        .iter()
        .filter(|(_, r)| !r.disabled)
        .map(|(id, _)| id.as_str())
        .collect();
    let mut summary = match enabled.as_slice() {
        [] => "Your factory is ready. No agent may work yet.".to_owned(),
        ids => format!(
            "Your factory is ready and may use {}. Nobody was contacted.",
            ids.join(", ")
        ),
    };
    if !told.is_empty() {
        write!(summary, "\n{told}")?;
    }
    write!(summary, "\n\n  {}\n", cd(&root))?;
    if let Some(agents) = crate::help::planned().filter(|_| enabled.is_empty()) {
        write!(
            summary,
            "\nLet the agents work that you have here:\n  spool pool {agents}\n"
        )?;
    }
    if console {
        write!(
            summary,
            "\nSign in to Claude Code for the organization, then enter the credit:\n  spool access --sign-in {CONSOLE}\n"
        )?;
    }
    for step in &steps {
        write!(summary, "\n{}:\n  {}\n", step.why, step.argv.join(" "))?;
    }
    if let Some(pack) = &installed {
        summary += "\nThe pack is in the folder pack. These add its jobs:\n";
        for mission in pack["missions"].as_array().into_iter().flatten() {
            let file = format!("pack/{}", mission["file"].as_str().unwrap_or_default());
            let id = mission["id"].as_str().filter(|id| identifier(id).is_ok());
            writeln!(
                summary,
                "  spool queue add {} --id {}",
                pasted(&file),
                id.unwrap_or("NAME")
            )?;
        }
    }
    let mut result = json!({
        "summary": summary,
        "track":track,"all_in":all_in,"directory": root, "pool": root.join("pool.json"), "mission": root.join("mission.json"),
        "enabled": enabled,
        "peers":peer_info, "worker": script, "worker_sha256":digest(&fs::read(&script)?), "contacted":false,
        "pool_sha256": hash(&pool)?, "steps": steps, "next": steps[0].command,
        "team_plan": steps.iter().find(|s| s.id == "team-plan").map(|s| &s.command)
    });
    if let Some(pack) = installed {
        result["pack"] = pack;
    }
    Ok(result)
}

/// A word for a shell. Somebody else can have named the file.
fn pasted(word: &str) -> String {
    let bare = |c: char| c.is_ascii_alphanumeric() || "_-./".contains(c);
    if word.chars().all(bare) {
        word.to_owned()
    } else {
        quoted(Path::new(&show::plain(word)))
    }
}

/// What a pack would run and write, for a person who has to say whether it may.
fn pack_words(shown: &Value) -> String {
    let words = |value: &Value| show::line(value.as_str().unwrap_or_default());
    let about = &shown["pack"];
    let mut text = format!(
        "{} {} by {}, license {}, {} files\nNothing was made, and nothing in it ran.\n",
        words(&about["name"]),
        words(&about["version"]),
        words(&about["author"]),
        words(&about["license"]),
        shown["file_count"]
    );
    for mission in shown["missions"].as_array().into_iter().flatten() {
        text += &format!("\n{}\n", words(&mission["file"]));
        for command in mission["commands"].as_array().into_iter().flatten() {
            let argv = command.as_array().into_iter().flatten();
            let argv = show::command(argv.filter_map(Value::as_str));
            text += &format!("  runs    {argv}\n");
        }
        for path in mission["writable"].as_array().into_iter().flatten() {
            text += &format!("  writes  {}\n", words(path));
        }
    }
    let hash = words(&shown["sha256"]);
    text + &format!(
        "\nTo make a factory with it, give the same command again with\n  --expect {hash}\n"
    )
}

fn pack_report(pack: &Path, install: Option<(&Path, &str)>) -> Result<Value> {
    let pack = pack.to_str().context("expected a UTF-8 path to the pack")?;
    let mut args = vec![pack.to_owned()];
    if let Some((dir, expect)) = install {
        let dir = dir.to_str().context("expected a UTF-8 path for the pack")?;
        args.extend([
            "--install".into(),
            dir.into(),
            "--expect".into(),
            expect.into(),
        ]);
    }
    let mut command = Command::new(PYTHON);
    command.args(["-I", "-S", "-B", "-X", "utf8", "-c", PACKS]);
    command.args(&args);
    let out = transport::run(command, b"", 30_000, 16 << 20)
        .context("Python 3.9 or later is required")?;
    let said: Value = transport::object(&out.stdout).context("the pack could not be read")?;
    if said["status"] == "error" {
        let reason = said["reason"].as_str().unwrap_or("pack_unreadable");
        let shown = if reason.starts_with("manifest") {
            ". `spool docs scripts#projects-and-computers` shows a `pack.json`"
        } else {
            ""
        };
        anyhow::bail!("the pack was refused: {reason}{shown}");
    }
    ensure!(out.success, "the pack could not be read");
    Ok(said)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::read;
    use std::process::Command;

    fn init(
        dir: &Path,
        model: Option<String>,
        port: Option<u16>,
        peers: Vec<String>,
    ) -> Result<Value> {
        super::init(Options {
            dir: dir.into(),
            model,
            port,
            peers,
            ..Default::default()
        })
    }

    #[test]
    fn usage_setup_is_offline_and_separate_from_enabling_workers() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("pool");
        assert!(cli_init(&dir, &["--track", "codex,codex-dual"]).is_err());
        assert!(!dir.exists());
        let result = cli_init(&dir, &["--track", "codex-dual,agy,claude"])?;
        assert_eq!(result["contacted"], false);
        assert_eq!(result["enabled"], json!([]));
        assert_eq!(result["steps"].as_array().unwrap().len(), 2);
        assert_eq!(result["next"], result["steps"][0]["command"]);
        assert_eq!(
            result["steps"][0]["argv"],
            json!(["spool", "usage", "--table"])
        );
        assert_eq!(result["steps"][0]["contacts"], json!([]));
        assert_eq!(
            result["steps"][1]["argv"],
            json!(["spool", "usage", "--table", "--refresh"])
        );
        assert_eq!(result["steps"][1]["contacts"], json!(["agy", "codex"]));
        let pool: Pool = read(&dir.join("pool.json"))?;
        pool.validate()?;
        assert_eq!(pool.collectors.len(), 2);
        assert_eq!(pool.windows.len(), 6);
        assert!(pool.resources["agy"].disabled);
        assert_eq!(pool.groups["agy"].windows, ["google-short", "google-week"]);
        assert_eq!(pool.groups["agy"].limit, 5);
        assert_eq!(pool.groups["codex"].windows, ["codex-short", "codex-week"]);
        assert_eq!(
            pool.groups["claude"].windows,
            ["claude-short", "claude-week"]
        );
        assert!(dir.join("usage.py").is_file());
        assert!(!dir.join(".spool").exists());
        Ok(())
    }

    #[test]
    fn a_codex_profile_asks_for_every_limit_a_plan_can_have() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        for profile in ["codex", "codex-dual"] {
            let dir = tmp.path().join(profile);
            let kit = cli_init(
                &dir,
                &["--track", profile, "--all-in", "--connect", "codex"],
            )?;
            assert_eq!(kit["contacted"], false);
            let pool: Pool = read(&dir.join("pool.json"))?;
            let collector = json!(pool.collectors["codex"]);
            let command = collector["command"].as_array().unwrap();
            assert!(command.contains(&json!("--require-complete")));
            assert!(command.contains(&json!("primary=codex-short")));
            assert!(command.contains(&json!("secondary=codex-week")));
            assert_eq!(collector["windows"], json!(pool.groups["codex"].windows));
        }
        Ok(())
    }

    #[test]
    fn agy_connection_requires_tracking_and_both_fresh_windows() -> Result<()> {
        use crate::store::Ledger;
        use clap::Parser;

        let temp = tempfile::tempdir()?;
        let dir = temp.path().join("kit");
        let connect = |tracked: &str, workers: &str| {
            crate::app(crate::Cli::try_parse_from([
                "spool",
                "init",
                dir.to_str().unwrap(),
                "--all-in",
                "--track",
                tracked,
                "--connect",
                workers,
            ])?)
        };
        assert!(connect("codex", "agy").is_err());
        assert!(connect("agy", "agy,agy").is_err());
        assert!(!dir.exists());
        let kit = connect("agy,codex", "agy")?;
        assert_eq!(kit["contacted"], false);
        assert_eq!(kit["enabled"], json!(["agy"]));
        let pool: Pool = read(&dir.join("pool.json"))?;
        pool.validate()?;
        let r = &pool.resources["agy"];
        assert_eq!(r.group, "agy");
        assert_eq!(r.env, ["HOME"]);
        assert_eq!(
            &r.command[3..],
            ["agy", "--allow-remote", "--model", "gemini-neon"]
        );
        assert!(r.probe && !r.disabled && r.host.is_none());
        assert_eq!(pool.actions["agy"].writer, "agy");
        let group = &pool.groups["agy"];
        assert_eq!(group.billing, "subscription");
        assert_eq!(group.limit, u64::from(u32::MAX));
        assert_eq!(group.windows, ["google-short", "google-week"]);
        assert_eq!(
            json!(pool.collectors["agy"])["windows"],
            json!(group.windows)
        );
        assert_eq!(pool.groups["claude"].limit, 5);
        assert_eq!(pool.default, "ollama");

        let keys = ["agy".to_owned()];
        let mut ledger = Ledger::default();
        for id in &group.windows {
            assert_eq!(pool.windows[id].limit(), 10_000);
            let mut partial = Ledger::default();
            partial.usage.observe(&pool, id, 1, 200, 100, 100)?;
            assert!(partial.stage_at(&pool, &keys, 100).is_err());
            ledger.usage.observe(&pool, id, 1, 200, 100, 100)?;
        }
        assert!(ledger.clone().stage_at(&pool, &keys, 200).is_err());
        ledger.stage_at(&pool, &keys, 100)?;
        let balances = ledger.balances(&pool, 100);
        for id in &group.windows {
            assert_eq!(balances[id]["remaining"], 0);
        }
        assert!(ledger.stage_at(&pool, &keys, 100).is_err());
        assert!(!dir.join(".spool").exists());
        Ok(())
    }

    #[test]
    fn devin_requires_one_explicit_plan_and_keeps_worker_disabled() -> Result<()> {
        use crate::store::Ledger;

        let temp = tempfile::tempdir()?;
        let invalid = temp.path().join("invalid");
        for names in [
            "devin",
            "devin-teams",
            "devin-pro,devin-max",
            "devin-max,devin-max",
        ] {
            assert!(cli_init(&invalid, &["--track", names]).is_err());
        }
        assert!(
            cli_init(
                &invalid,
                &["--track", "devin-pro", "--all-in", "--connect", "devin"]
            )
            .is_err()
        );
        assert!(!invalid.exists());
        for (plan, windows) in [
            ("pro", vec!["devin-pro-day", "devin-pro-week"]),
            ("max", vec!["devin-max-week"]),
        ] {
            let dir = temp.path().join(plan);
            let kit = cli_init(&dir, &["--track", &format!("devin-{plan}"), "--all-in"])?;
            let pool: Pool = read(&dir.join("pool.json"))?;
            assert_eq!(kit["contacted"], false);
            assert_eq!(kit["enabled"], json!([]));
            assert!(pool.resources["devin"].disabled);
            assert_eq!(pool.groups["devin"].windows, windows);
            assert!(pool.collectors.is_empty());
            assert_eq!(pool.windows.len(), windows.len());
            assert_eq!(kit["steps"][0]["id"], "usage");
            let demo = &kit["steps"][1];
            assert_eq!(demo["id"], "devin-demo");
            assert_eq!(demo["contacts"], json!([]));
            assert_eq!(
                demo["argv"],
                json!([
                    PYTHON,
                    "-I",
                    "desktop.py",
                    "devin",
                    "--plan",
                    plan,
                    "--demo"
                ])
            );

            // Simulate a local reservation without starting or enabling the worker.
            let keys = ["devin".to_owned()];
            let mut ledger = Ledger::default();
            for id in windows {
                assert!(ledger.clone().stage_at(&pool, &keys, 100).is_err());
                assert_eq!(pool.windows[id].limit(), 10_000);
                ledger.usage.observe(&pool, id, 1, 200, 100, 100)?;
            }
            assert!(ledger.clone().stage_at(&pool, &keys, 200).is_err());
            ledger.stage_at(&pool, &keys, 100)?;
            assert!(ledger.stage_at(&pool, &keys, 100).is_err());
            assert!(!dir.join(".spool").exists());
        }
        Ok(())
    }

    #[test]
    fn passive_profiles_and_glm_are_scoped_to_independent_balances() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("tracked");
        assert!(cli_init(&dir, &["--track", "claude,claude-web"]).is_err());
        let names = "claude-web,duet,fable,grok,glm,openai,anthropic";
        let result = cli_init(&dir, &["--track", names])?;
        assert_eq!(result["contacted"], false);
        let pool: Pool = read(&dir.join("pool.json"))?;
        pool.validate()?;
        assert_eq!(pool.collectors.len(), 1);
        assert_eq!(pool.windows.len(), 9);
        assert_eq!(pool.groups["claude"].windows, ["claude-week"]);
        assert!(!pool.collectors.contains_key("claude"));
        assert!(!pool.resources.contains_key("fable"));
        assert!(!dir.join("claude-usage").exists());
        assert_eq!(
            &pool.resources["claude"].command[3..],
            ["claude", "--allow-remote", "--model", "sonnet"]
        );
        assert_eq!(pool.groups["openai"].windows, ["openai-grant"]);
        assert_eq!(pool.groups["anthropic"].windows, ["anthropic-grant"]);
        assert_eq!(pool.groups["grok"].windows, ["grok-week"]);
        assert_eq!(pool.groups["glm"].windows, ["glm-short", "glm-week"]);
        assert_eq!(
            json!(pool.collectors["glm"])["env"],
            json!(["ZAI_CODING_PLAN_KEY"])
        );
        for file in ["desktop.py", "desktop.swift", "glm_usage.py", "watch.py"] {
            assert!(dir.join(file).is_file());
        }
        assert!(pool.resources.values().all(|r| r.disabled));
        Ok(())
    }

    #[test]
    fn a_new_folder_inside_a_project_adds_nothing_to_its_next_commit() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(temp.path())
                .output();
            String::from_utf8(out.unwrap().stdout).unwrap()
        };
        cli_init(&temp.path().join("alone"), &[])?;
        let ignored = |name: &str| fs::read_to_string(temp.path().join(name).join(".gitignore"));
        assert!(ignored("alone")?.contains("pool.json"));
        assert_ne!(ignored("alone")?, "*\n");
        fs::remove_dir_all(temp.path().join("alone"))?;

        git(&["init", "-q"]);
        cli_init(&temp.path().join("factory"), &[])?;
        assert_eq!(ignored("factory")?, "*\n");
        assert_eq!(git(&["status", "--short"]), "");
        Ok(())
    }

    fn cli_init(dir: &Path, args: &[&str]) -> Result<Value> {
        use clap::Parser;
        let argv = ["spool", "init", dir.to_str().unwrap()];
        crate::app(crate::Cli::try_parse_from(
            argv.into_iter().chain(args.iter().copied()),
        )?)
    }

    #[cfg(unix)]
    #[test]
    fn setup_commands_use_the_kit_even_with_a_different_parent_pool() -> Result<()> {
        use clap::Parser;
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir()?;
        let parent = tmp.path().canonicalize()?;
        fs::write(parent.join("pool.json"), "decoy")?;
        let dir = parent.join("Pat's $(pwd) & local kit");
        // Stub both executables to show the actual directory and argv. No
        // installation, usage query, worker probe or dispatch can happen.
        for name in ["spool", "npm"] {
            let stub = parent.join(name);
            fs::write(
                &stub,
                "#!/bin/sh\npwd -P\nprintf '%s\\n' \"${0##*/}\" \"$@\"\n",
            )?;
            fs::set_permissions(stub, fs::Permissions::from_mode(0o700))?;
        }
        let kit = cli_init(
            &dir,
            &[
                "--track",
                "claude-cli,fable,codex,grok",
                "--all-in",
                "--connect",
                "codex",
                "--model",
                "writer",
                "--peer",
                "cedar=reader",
            ],
        )?;
        let pool: Pool = read(&dir.join("pool.json"))?;
        assert_eq!(kit["pool_sha256"], hash(&pool)?);
        let steps = kit["steps"].as_array().unwrap();
        let contacts: Vec<_> = steps
            .iter()
            .map(|s| json!([s["id"], s["contacts"]]))
            .collect();
        assert_eq!(
            json!(contacts),
            json!([
                ["usage", []],
                ["install-claude", ["npm"]],
                ["refresh", ["claude", "codex"]],
                ["forecast", []],
                ["team-plan", ["loopback", "ssh"]]
            ])
        );
        assert_eq!(kit["next"], steps[0]["command"]);
        assert_eq!(kit["team_plan"], steps[4]["command"]);
        for step in steps {
            assert_eq!(step["cwd"], json!(dir));
            let output = Command::new("/bin/sh")
                .arg("-c")
                .arg(step["command"].as_str().unwrap())
                .env_clear()
                .env("PATH", &parent)
                .current_dir(&parent)
                .output()?;
            assert!(output.status.success(), "{output:?}");
            let stdout = String::from_utf8(output.stdout)?;
            let mut args = stdout.lines();
            assert_eq!(args.next(), dir.to_str());
            let argv: Vec<_> = args.collect();
            assert_eq!(json!(argv), step["argv"]);
            if argv[0] == "spool" {
                assert!(matches!(
                    crate::Cli::try_parse_from(argv)?.command,
                    Some(crate::Command::Plan { .. } | crate::Command::Usage { .. })
                ));
            }
        }
        assert!(!dir.join(".spool").exists());
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn powershell_setup_enters_the_literal_kit_directory_and_returns() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let parent = tmp.path().canonicalize()?;
        let dir = parent.join("Pat's $(pwd) & [kit] ’");
        let kit = cli_init(&dir, &["--track", "grok"])?;
        let command = kit["next"].as_str().unwrap();
        // Stub Spool to record its argv inside the actual selected directory.
        let script = format!(
            r#"$ErrorActionPreference = 'Stop'
            $before = (Get-Location).Path
            function spool {{ Set-Content -LiteralPath .\called.txt -Encoding ASCII -NoNewline -Value ($args -join ',') }}
            {command}
            if ((Get-Location).Path -ne $before) {{ exit 1 }}"#
        );
        let output = Command::new("pwsh")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .current_dir(&parent)
            .output()?;
        assert!(output.status.success(), "{output:?}");
        assert_eq!(fs::read_to_string(dir.join("called.txt"))?, "usage,--table");
        assert!(!parent.join("called.txt").exists());
        Ok(())
    }

    #[test]
    fn passive_only_setup_does_not_suggest_a_refresh() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let kit = cli_init(
            &temp.path().join("passive"),
            &["--track", "grok,claude-web,duet"],
        )?;
        assert_eq!(kit["steps"].as_array().unwrap().len(), 1);
        assert_eq!(
            kit["steps"][0]["argv"],
            json!(["spool", "usage", "--table"])
        );
        assert_eq!(kit["steps"][0]["contacts"], json!([]));
        Ok(())
    }

    #[test]
    fn replacements_are_opt_in_for_all_workers_only() -> Result<()> {
        let temp = tempfile::tempdir()?;
        for replace in [false, true] {
            let dir = temp.path().join(format!("kit-{replace}"));
            let mut flags = vec![
                "--model",
                "local-id",
                "--port",
                "9000",
                "--peer",
                "left=left-id",
                "--track",
                "claude-cli,fable,glm",
                "--all-in",
                "--connect",
                "fable",
            ];
            if replace {
                flags.push("--replace");
            }
            let kit = cli_init(&dir, &flags)?;
            assert_eq!(kit["enabled"], json!(["fable", "local", "peer-1"]));
            assert_eq!(kit["contacted"], false);
            let pool: Pool = read(&dir.join("pool.json"))?;
            pool.validate()?;
            assert!(pool.resources["glm"].disabled);
            for r in pool.resources.values() {
                assert_eq!(
                    r.command.iter().filter(|a| *a == "--replace").count(),
                    usize::from(replace)
                );
                assert_eq!(r.command.last().unwrap() == "--replace", replace);
            }
            assert!(!json!(pool.collectors).to_string().contains("--replace"));
        }
        Ok(())
    }

    #[test]
    fn quota_events_only_reach_workers_with_the_stream_protocol() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().join("kit");
        let kit = cli_init(
            &dir,
            &[
                "--track",
                "codex,claude-cli,fable,glm",
                "--all-in",
                "--replace",
            ],
        )?;
        assert_eq!(kit["contacted"], false);
        let pool: Pool = read(&dir.join("pool.json"))?;
        for (id, worker) in &pool.resources {
            let enabled = matches!(id.as_str(), "claude" | "fable" | "glm");
            assert_eq!(
                worker.command.iter().any(|a| a == "--quota-events"),
                enabled
            );
            assert!(worker.disabled);
        }
        assert!(
            !json!(pool.collectors)
                .to_string()
                .contains("--quota-events")
        );
        Ok(())
    }

    #[test]
    fn glm_requires_explicit_connection_tracking_and_model() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().join("kit");
        let flags = ["--track", "glm", "--all-in", "--connect", "glm"];
        assert!(cli_init(&dir, &flags).is_err());
        for args in [
            "--track glm --connect glm --glm-model glm-4.7",
            "--track codex --all-in --connect glm --glm-model glm-4.7",
            "--track glm --all-in --glm-model glm-4.7",
            "--track glm,codex --all-in --connect codex --glm-model glm-4.7",
            "--track glm --all-in --connect glm,glm --glm-model glm-4.7",
        ] {
            assert!(cli_init(&dir, &args.split_whitespace().collect::<Vec<_>>()).is_err());
        }
        for id in [
            "",
            "GLM_MODEL",
            "sonnet",
            "glm-",
            "glm-4..7",
            "--flag",
            "glm-4.7;foo",
            "glm-4.7 b",
            "glm-4/7",
            &"glm-1".repeat(32),
        ] {
            let mut args = flags.to_vec();
            args.extend(["--glm-model", id]);
            assert!(cli_init(&dir, &args).is_err());
        }
        assert!(!dir.exists());
        Ok(())
    }

    #[test]
    fn glm_uses_coding_plan_key_and_both_measured_windows() -> Result<()> {
        use crate::store::Ledger;
        let temp = tempfile::tempdir()?;
        let dir = temp.path().join("kit");
        let kit = cli_init(
            &dir,
            &[
                "--track",
                "glm",
                "--all-in",
                "--connect",
                "glm",
                "--glm-model",
                "GLM-4.7",
                "--replace",
            ],
        )?;
        assert_eq!(kit["enabled"], json!(["glm"]));
        assert_eq!(kit["contacted"], false);
        assert!(!dir.join(".spool").exists());
        let pool: Pool = read(&dir.join("pool.json"))?;
        pool.validate()?;
        let r = &pool.resources["glm"];
        assert!(r.probe && r.host.is_none());
        assert_eq!(r.env, ["HOME", "ZAI_CODING_PLAN_KEY"]);
        assert_eq!(
            &r.command[3..],
            [
                "glm",
                "--allow-remote",
                "--model",
                "GLM-4.7",
                "--quota-events",
                "--replace",
            ]
        );
        let probe = Command::new(&r.command[0])
            .args(&r.command[1..])
            .arg("--probe")
            .env_remove("ZAI_CODING_PLAN_KEY")
            .output()?;
        assert!(probe.status.success());
        assert_eq!(
            serde_json::from_slice::<Value>(&probe.stdout)?["evidence"],
            "settings_missing"
        );
        assert!(crate::health::authorize(&pool, &Default::default(), "glm").is_err());
        let group = &pool.groups[&r.group];
        assert_eq!(group.billing, "subscription");
        assert_eq!(group.windows, ["glm-short", "glm-week"]);
        let collector = json!(pool.collectors["glm"]);
        assert_eq!(collector["windows"], json!(group.windows));
        assert_eq!(collector["env"], json!(["ZAI_CODING_PLAN_KEY"]));
        let keys = ["glm".into()];
        for (short, week) in [
            (Some(1), None),
            (None, Some(1)),
            (Some(1), Some(0)),
            (Some(0), Some(1)),
            (Some(1), Some(1)),
        ] {
            let mut ledger = Ledger::default();
            for (window, remaining) in group.windows.iter().zip([short, week]) {
                if let Some(bps) = remaining {
                    ledger.usage.observe(&pool, window, bps, 200, 100, 100)?;
                }
            }
            assert!(ledger.clone().stage_at(&pool, &keys, 200).is_err());
            assert_eq!(
                ledger.stage_at(&pool, &keys, 100).is_ok(),
                short == Some(1) && week == Some(1)
            );
            assert!(ledger.stage_at(&pool, &keys, 100).is_err());
        }
        Ok(())
    }

    #[test]
    fn claude_cli_stages_only_the_selected_meter_offline() -> Result<()> {
        #[cfg(unix)]
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir()?;
        for (profile, fable) in [
            ("claude-cli", false),
            ("claude-cli-dual", false),
            ("claude-cli,fable", true),
            ("fable,claude-cli-dual", true),
        ] {
            let dir = temp.path().join(format!("kit {profile}"));
            let kit = cli_init(&dir, &["--track", profile])?;
            assert_eq!(kit["contacted"], false);
            assert_eq!(kit["enabled"], json!([]));
            assert_eq!(kit["steps"][1]["argv"], json!(CLAUDE_INSTALL));
            assert_eq!(kit["steps"][2]["contacts"], json!(["claude"]));
            let pool: Pool = read(&dir.join("pool.json"))?;
            pool.validate()?;
            let reader = dir.canonicalize()?.join("claude-usage");
            #[cfg(unix)]
            assert_eq!(reader.metadata()?.permissions().mode() & 0o777, 0o700);
            for (name, content) in CLAUDE_USAGE {
                assert_eq!(fs::read_to_string(dir.join(name))?, content);
            }
            assert!(!reader.join("node_modules").exists());
            // Without its package, the reader names this same step.
            let says = fs::read_to_string(reader.join("read.mjs"))?;
            assert!(says.contains(&CLAUDE_INSTALL.join(" ")));
            assert!(
                fs::read_to_string(dir.join(".gitignore"))?.contains("claude-usage/node_modules/")
            );
            let path = reader.join("read.mjs");
            let mut command = vec!["node", path.to_str().unwrap(), "--dual"];
            let mut windows = vec!["claude-short", "claude-week"];
            assert_eq!(pool.groups["claude"].windows, windows);
            assert_eq!(pool.groups["claude"].limit, 5);
            if fable {
                command.push("--fable");
                windows.push("fable");
            }
            assert_eq!(pool.resources.contains_key("fable"), fable);
            assert_eq!(pool.actions.contains_key("fable"), fable);
            assert_eq!(pool.windows.len(), windows.len());
            assert_eq!(
                json!(pool.collectors),
                json!({"claude":{
                    "command":command,"env":["HOME"],"windows":windows
                }})
            );
            for id in ["claude", "studio-claude"] {
                assert_eq!(
                    &pool.resources[id].command[3..],
                    ["claude", "--allow-remote", "--model", "sonnet"]
                );
            }
        }
        Ok(())
    }

    #[test]
    fn passive_general_claude_never_selects_fable_by_default() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        for profile in [
            "claude",
            "claude-web",
            "claude,fable",
            "fable,claude-web",
            "claude-web,fable",
        ] {
            let dir = tmp.path().join(profile);
            let kit = cli_init(
                &dir,
                &["--track", profile, "--all-in", "--connect", "claude"],
            )?;
            assert_eq!(kit["enabled"], json!(["claude"]));
            assert_eq!(kit["contacted"], false);
            let pool: Pool = read(&dir.join("pool.json"))?;
            assert!(!pool.resources.contains_key("fable"));
            assert!(!pool.actions.contains_key("fable"));
            assert!(!pool.collectors.contains_key("claude"));
            assert_eq!(
                pool.windows.contains_key("fable"),
                profile.contains("fable")
            );
            for id in ["claude", "studio-claude"] {
                let worker = &pool.resources[id];
                assert!(worker.windows.is_empty());
                assert!(
                    worker
                        .command
                        .windows(2)
                        .any(|w| w == ["--model", "sonnet"])
                );
                assert_eq!(worker.disabled, id == "studio-claude");
            }
        }
        Ok(())
    }

    #[test]
    fn fable_requires_an_explicit_connection_and_one_claude_profile() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().join("kit");
        for track in [
            "claude,claude-cli",
            "claude-web,claude-cli-dual",
            "claude-cli,claude-cli-dual",
            "claude-cli,claude-cli",
            "claude-cli,fable,fable",
        ] {
            assert!(cli_init(&dir, &["--track", track]).is_err(), "{track}");
        }
        for track in [
            "fable",
            "claude,fable",
            "claude-web,fable",
            "claude-cli",
            "claude-cli-dual",
        ] {
            assert!(
                cli_init(&dir, &["--track", track, "--all-in", "--connect", "fable"]).is_err(),
                "{track}"
            );
        }
        let profile = "claude-cli,fable";
        assert!(cli_init(&dir, &["--track", profile, "--connect", "fable"]).is_err());
        assert!(
            cli_init(
                &dir,
                &["--track", profile, "--all-in", "--connect", "fable,fable"]
            )
            .is_err()
        );
        assert!(!dir.exists());
        for worker in ["fable", "claude"] {
            let dir = temp.path().join(worker);
            let kit = cli_init(&dir, &["--track", profile, "--all-in", "--connect", worker])?;
            assert_eq!(kit["enabled"], json!([worker]));
            let pool: Pool = read(&dir.join("pool.json"))?;
            let permissions = crate::Permissions {
                all_in: true,
                ..Default::default()
            };
            for id in ["fable", "claude", "studio-claude"] {
                assert_eq!(
                    crate::health::authorize(&pool, &permissions, id).is_ok(),
                    worker == id
                );
            }
        }
        Ok(())
    }

    #[test]
    fn fable_spends_both_general_windows_and_its_own_balance() -> Result<()> {
        use crate::store::Ledger;
        let temp = tempfile::tempdir()?;
        let dir = temp.path().join("kit");
        let kit = cli_init(
            &dir,
            &[
                "--track",
                "claude-cli-dual,fable",
                "--all-in",
                "--connect",
                "fable,claude",
            ],
        )?;
        assert_eq!(kit["enabled"], json!(["claude", "fable"]));
        let pool: Pool = read(&dir.join("pool.json"))?;
        for (id, model) in [("claude", "sonnet"), ("fable", "fable")] {
            let r = &pool.resources[id];
            assert_eq!(r.group, "claude");
            assert_eq!(pool.actions[id].writer, id);
            assert_eq!(
                &r.command[3..],
                [
                    "claude",
                    "--allow-remote",
                    "--model",
                    model,
                    "--quota-events"
                ]
            );
            assert_eq!(r.env, ["HOME"]);
        }
        assert!(pool.resources["claude"].windows.is_empty());
        assert_eq!(pool.resources["fable"].windows, ["fable"]);
        assert_eq!(pool.groups["claude"].limit, u64::from(u32::MAX));
        let mut ledger = Ledger::default();
        let keys = ["fable".into()];
        for id in ["fable", "claude-short", "claude-week"] {
            assert!(ledger.clone().stage_at(&pool, &keys, 100).is_err());
            assert_eq!(pool.windows[id].limit(), 10_000);
            ledger
                .usage
                .observe(&pool, id, if id == "fable" { 1 } else { 2 }, 200, 100, 100)?;
        }
        assert!(
            ledger
                .clone()
                .stage_at(&pool, &["claude".into(), "fable".into()], 100)
                .is_err()
        );
        ledger.stage_at(&pool, &keys, 100)?;
        assert!(ledger.stage_at(&pool, &keys, 100).is_err());
        ledger.stage_at(&pool, &["claude".into()], 100)?;
        assert_eq!(ledger.spent["claude"], 2);
        for id in pool.windows.keys() {
            assert_eq!(ledger.usage.remaining(&pool, id, 100)?, 0);
        }
        Ok(())
    }

    #[test]
    fn disabled_templates_match_worker_parser() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("my pool");
        let result = init(&dir, None, None, vec![])?;
        assert_eq!(result["enabled"], json!([]));
        assert_eq!(result["steps"][0]["argv"], json!(["spool", "pool"]));
        let pool: Pool = read(&dir.join("pool.json"))?;
        pool.validate()?;
        assert_eq!(pool.resources.len(), 14);
        for (id, resource) in &pool.resources {
            assert!(resource.disabled);
            assert!(resource.probe);
            assert_eq!(pool.actions[id].writer, *id);
            if resource.host.is_some() {
                assert!(resource.env.is_empty());
                assert_eq!(resource.command[2], "spool-home/worker.py");
            }
            // Parse each generated argv with the embedded adapter. Never invoke a provider.
            let status = Command::new(PYTHON)
                .args([
                    "-I",
                    "-S",
                    "-c",
                    "import runpy,sys; sys.argv.pop(0); runpy.run_path(sys.argv[0])['options']()",
                ])
                .arg(dir.join("worker.py"))
                .args(&resource.command[3..])
                .status()?;
            assert!(status.success(), "bad arguments for {id}");
        }
        for (peer, local) in [("mini-codex", "codex"), ("studio-claude", "claude")] {
            assert_eq!(pool.resources[peer].group, pool.resources[local].group);
        }
        assert!(init(&dir, Some("model".into()), None, vec![]).is_err());
        assert!(read::<Pool>(&dir.join("pool.json"))?.resources["ollama"].disabled);
        Ok(())
    }

    #[test]
    fn local_opt_in_and_text_only_verification() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("home");
        for invalid in ["", "--flag", "a b", "x:cloud", "x-CLOUD", "x;echo"] {
            assert!(init(&dir, Some(invalid.into()), None, vec![]).is_err());
            assert!(!dir.exists());
        }
        // As LM Studio names one of two sizes, here and on another computer.
        let sized = "qwen3-8b@4bit".to_owned();
        let peer = vec![format!("mini@1234={sized}")];
        init(&tmp.path().join("sized"), Some(sized), Some(1234), peer)?;
        let result = init(&dir, Some("org/model:7b".into()), None, vec![])?;
        assert_eq!(result["enabled"], json!(["ollama"]));
        assert_eq!(
            result["steps"][0]["argv"],
            json!([
                "spool",
                "plan",
                "mission.json",
                "--action",
                "ollama",
                "--live"
            ])
        );
        assert_eq!(result["next"], result["steps"][0]["command"]);
        assert_eq!(result["peers"], json!([]));
        assert!(result["team_plan"].is_null());
        let pool: Pool = read(&dir.join("pool.json"))?;
        assert_eq!(
            pool.resources["ollama"].command.last().unwrap(),
            "org/model:7b"
        );
        let mission: Mission = read(&dir.join("mission.json"))?;
        assert_eq!(pool.default, "ollama");
        assert_eq!(
            pool.actions["three-macs"].readers,
            ["mini-ollama", "studio-ollama"]
        );
        assert!(!pool.actions.contains_key("team"));
        assert_eq!(mission.budget, 3);
        assert_eq!(mission.snapshot(&dir)?.len(), 1);
        assert_eq!(mission.verifier(&dir)?.len(), 1);
        let check = || {
            Command::new(&mission.verify[0])
                .args(&mission.verify[1..])
                .current_dir(&dir)
                .status()
                .map(|status| status.code())
        };
        assert_eq!(check()?, Some(1));
        fs::write(dir.join("slots.py"), SOURCE.replace('+', "-"))?;
        assert_eq!(check()?, Some(0));
        fs::write(dir.join("slots.py"), "raise SystemExit(0)\n")?;
        assert_eq!(check()?, Some(1));
        Ok(())
    }

    #[test]
    fn mixed_fleet_preserves_order_and_enables_only_selected_workers() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("my fleet");
        let model = "/opt/models/MLX/v1.2:4bit";
        let summary = init(
            &dir,
            Some(model.into()),
            Some(18437),
            vec![
                "z-mini=org/model:8b".into(),
                "a.studio@65535=/models/reader".into(),
            ],
        )?;
        assert_eq!(summary["contacted"], false);
        assert_eq!(
            summary["worker_sha256"],
            digest(&fs::read(dir.join("worker.py"))?)
        );
        assert_eq!(summary["enabled"], json!(["local", "peer-1", "peer-2"]));
        assert_eq!(
            summary["peers"],
            json!([
                {"id":"peer-1","host":"z-mini","provider":"ollama","model":"org/model:8b","port":null},
                {"id":"peer-2","host":"a.studio","provider":"local","model":"/models/reader","port":65535}
            ])
        );
        assert_eq!(
            summary["steps"][0]["argv"],
            json!([
                "spool",
                "plan",
                "mission.json",
                "--action",
                "team",
                "--live",
                "--allow",
                "ssh"
            ])
        );
        assert_eq!(summary["team_plan"], summary["steps"][0]["command"]);
        let pool: Pool = read(&dir.join("pool.json"))?;
        assert_eq!(pool.default, "local");
        assert_eq!(pool.actions["team"].writer, "local");
        assert_eq!(pool.actions["team"].readers, ["peer-1", "peer-2"]);
        let writer = &pool.resources["local"];
        assert!(writer.host.is_none());
        assert_eq!(
            writer.command[3..],
            ["local", "--model", model, "--port", "18437"]
        );
        assert_eq!(
            pool.resources["peer-1"].command,
            [
                "python3",
                "-I",
                "spool-home/worker.py",
                "ollama",
                "--model",
                "org/model:8b"
            ]
        );
        assert_eq!(
            pool.resources["peer-2"].command,
            [
                "python3",
                "-I",
                "spool-home/worker.py",
                "local",
                "--model",
                "/models/reader",
                "--port",
                "65535"
            ]
        );
        for (id, host) in [("peer-1", "z-mini"), ("peer-2", "a.studio")] {
            let r = &pool.resources[id];
            assert_eq!(r.host.as_deref(), Some(host));
            assert_eq!(r.group, id);
            assert_eq!(pool.groups[id].billing, "local");
            assert_eq!(pool.actions[id].writer, id);
            assert!(r.probe && r.env.is_empty());
        }
        assert!(!dir.join(".spool").exists());
        Ok(())
    }

    #[test]
    fn budget_matches_every_supported_team_size() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        for count in [1, 2, 16] {
            let dir = tmp.path().join(count.to_string());
            let specs = (1..=count).map(|n| format!("host-{n}=model")).collect();
            init(&dir, Some("primary".into()), None, specs)?;
            let pool: Pool = read(&dir.join("pool.json"))?;
            let mission: Mission = read(&dir.join("mission.json"))?;
            let action = &pool.actions["team"];
            assert_eq!(action.writer, "ollama");
            assert_eq!(action.readers.len(), count);
            assert_eq!(action.readers[count - 1], format!("peer-{count}"));
            assert_eq!(mission.budget as usize, count + 1);
            assert_eq!(action.funded_attempts(&pool, &mission), 1);
        }
        Ok(())
    }

    #[test]
    fn invalid_fleet_arguments_create_no_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("invalid");
        let reject = |model: Option<&str>, port, peers| {
            assert!(init(&dir, model.map(str::to_owned), port, peers).is_err());
            assert!(!dir.exists());
        };
        reject(None, Some(8000), vec![]);
        reject(None, None, vec!["mini=model".into()]);
        reject(Some("local"), Some(0), vec![]);
        reject(Some("/path"), None, vec![]);
        reject(
            Some("local"),
            None,
            vec!["mini=m".into(), "MiNi@80=n".into()],
        );
        reject(
            Some("local"),
            None,
            (1..=17).map(|n| format!("h{n}=m")).collect(),
        );
        for bad in [
            "",
            "mini",
            "=model",
            "mini=",
            "user@mini=model",
            "-option=m",
            "m i=m",
            "mini@=m",
            "mini@0=m",
            "mini@+1=m",
            "mini@65536=m",
            "mini@1@2=m",
            "mini@2=--arg",
            "mini=extra=value",
            "mini=model:Cloud",
            "mini=model-CLOUD",
            "mini@1=/path;cmd",
            "mini@1=$(test)",
            "mini@1=foo bar",
            "mini*=m",
        ] {
            reject(Some("model"), None, vec![bad.into()]);
        }
    }
}
