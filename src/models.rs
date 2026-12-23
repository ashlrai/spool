//! Operator-controlled model channels. Public news is always advisory.
//! Readiness requires a matching signed-in inventory and a local verification
//! receipt. Runtime selections never change the serialized pool or its limits.
mod catalog;
pub(crate) mod name;
pub(crate) mod pick;
mod qualify;

use crate::{
    Permissions,
    spec::{Map, Pool, Resource, command_ok, hash, identifier},
    store::{lock, now},
    transport::PYTHON,
};
use anyhow::{Context, Result, ensure};
use catalog::Catalog;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs, path::Path};

#[derive(clap::Args, Default)]
pub struct Options {
    /// Poll configured read-only inventories. Never sends a prompt.
    #[arg(long)]
    refresh: bool,
    /// Read public provider catalogs over HTTPS. These cannot select a worker.
    #[arg(long)]
    releases: bool,
    /// Respect refresh intervals. Suitable for a running supervisor.
    #[arg(long)]
    if_due: bool,
    /// Spend at most one normal writer call per new model to verify a tiny code repair.
    #[arg(long, requires = "live")]
    qualify: bool,
    /// Restrict qualification to these enabled workers.
    #[arg(long, requires = "qualify", value_delimiter = ',')]
    resource: Vec<String>,
    /// Qualify only the exact reviewed candidate on one resource.
    #[arg(long, requires = "resource")]
    expect_model: Option<String>,
    /// Refuse a refresh that would contact SSH model sources.
    #[arg(long, requires = "refresh")]
    local_only: bool,
    /// Recheck a model after a confirmed failed attempt. Held calls never replay.
    #[arg(long, requires = "qualify", requires = "resource")]
    retry_failed: bool,
    #[command(flatten)]
    permissions: Permissions,
}

#[derive(schemars::JsonSchema, Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    /// Optional SSH alias. The worker and its inventory must share a machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// A read-only command returning model IDs and explicit channel assignments.
    #[schemars(length(min = 1))]
    pub command: Vec<String>,
    #[serde(default)]
    pub env: Vec<String>,
}

#[derive(schemars::JsonSchema, Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Track {
    pub source: String,
    pub channel: String,
    /// Only follow IDs beginning with this literal prefix.
    pub prefix: String,
    #[serde(skip)]
    pub active: Option<Active>,
}

#[derive(Clone, Debug)]
pub struct Active {
    pub model: String,
    pub run: String,
    pub valid_until: u64,
}

pub fn configure(pool: &mut Pool, root: &Path) -> Result<()> {
    let models = root.join("models.py");
    let claude = root.join("claude-usage/read.mjs");
    let devin = root.join("devin_inventory.py");
    for (id, provider, channel, prefix) in [
        ("codex", "codex", "default", "gpt-"),
        ("claude", "claude", "sonnet", "claude-sonnet-"),
        ("opus", "claude", "opus", "claude-opus-"),
        ("fable", "claude", "fable", "claude-fable-"),
        ("agy", "agy", "neon-low", "gemini-"),
        ("devin", "devin", "swe-high", "swe-"),
    ] {
        let Some(worker) = pool.resources.get_mut(id).filter(|r| !r.disabled) else {
            continue;
        };
        let preview = worker.command.windows(2).find_map(|pair| {
            (provider == "devin" && pair[0] == "--devin-preview").then_some(pair[1].as_str())
        });
        let (channel, prefix) = preview.map_or((channel, prefix), |uid| ("preview", uid));
        let command = if provider == "devin" {
            // A metered UID is an explicit operator pin. Only the included
            // channel may move, with a fresh price check at dispatch.
            if !worker.command.iter().any(|arg| arg == "--devin-included") {
                continue;
            }
            let mut args = vec![
                PYTHON,
                "-I",
                "-S",
                devin.to_str().context("expected UTF-8 path")?,
                "--channels",
            ];
            if let Some(uid) = preview {
                args.extend(["--devin-preview", uid]);
            }
            args
        } else if provider == "claude" {
            ensure!(
                pool.collectors.contains_key("claude"),
                "following Claude needs --track claude-cli or claude-cli-dual"
            );
            vec![
                "node",
                claude.to_str().context("expected UTF-8 path")?,
                "--models",
            ]
        } else {
            vec![
                PYTHON,
                "-I",
                "-S",
                models.to_str().context("expected UTF-8 path")?,
                provider,
            ]
        };
        pool.model_sources
            .entry(provider.into())
            .or_insert_with(|| Source {
                host: None,
                command: command.into_iter().map(str::to_owned).collect(),
                env: vec!["HOME".into()],
            });
        worker.follow = Some(Track {
            source: provider.into(),
            channel: channel.into(),
            prefix: prefix.into(),
            active: None,
        });
    }
    ensure!(
        !pool.model_sources.is_empty(),
        "no connected model channels to follow"
    );
    Ok(())
}

pub(crate) fn clean_id(id: &str) -> bool {
    id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && id.len() <= 128
        && !id.contains("..")
        && !id.contains("//")
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-:+/".contains(&b))
}
fn channel(name: &str) -> bool {
    name.len() <= 32 && identifier(name).is_ok()
}

pub fn validate(pool: &Pool) -> Result<()> {
    ensure!(
        pool.model_sources.len() <= 16,
        "limit model inventories to 16"
    );
    for (id, source) in &pool.model_sources {
        identifier(id)?;
        ensure!(
            command_ok(&source.command) && source.env.iter().all(|k| identifier(k).is_ok()),
            "invalid model source"
        );
        if let Some(host) = &source.host {
            ensure!(
                host != crate::fleet::LOCAL
                    && source.env.is_empty()
                    && source.command.iter().all(|s| !s.is_empty()
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"._/-:=+".contains(&b)))
                    && pool.resources.values().any(|r| !r.disabled
                        && r.host.as_ref() == Some(host)
                        && r.follow.as_ref().is_some_and(|t| t.source == *id)),
                "remote inventories require an enabled worker on the same peer and simple host-local arguments"
            );
        }
    }
    for (id, r) in &pool.resources {
        let Some(t) = &r.follow else { continue };
        ensure!(
            pool.model_sources.contains_key(&t.source)
                && channel(&t.channel)
                && clean_id(&t.prefix),
            "invalid model channel for {id}"
        );
        ensure!(
            r.host == pool.model_sources[&t.source].host
                && r.probe
                && matches!(
                    pool.groups[&r.group].billing.as_str(),
                    "subscription" | "local"
                ),
            "a tracked channel needs a matching, probe-capable launcher on a subscription or local group"
        );
        ensure!(
            pool.actions
                .values()
                .any(|a| a.writer == *id && a.readers.is_empty()),
            "a tracked model must have a solo qualification route"
        );
        let mut switches = r
            .command
            .iter()
            .enumerate()
            .filter(|(_, s)| s.as_str() == "--model");
        if let Some((i, _)) = switches.next() {
            ensure!(
                i > 0
                    && r.command.get(i + 1).is_some_and(|m| clean_id(m))
                    && switches.next().is_none(),
                "invalid model argument"
            );
        }
        ensure!(
            !r.command
                .iter()
                .any(|s| s.starts_with("--model=") || s == "--"),
            "ambiguous model argument"
        );
        if t.source == "claude" {
            ensure!(
                matches!(t.channel.as_str(), "opus" | "sonnet" | "haiku" | "fable")
                    && t.prefix == format!("claude-{}-", t.channel),
                "a Claude channel must stay in one model family"
            );
        }
        // Any source whose prefix admits Fable could select it, whatever its name.
        // An ID may name its provider first, like anthropic/claude-fable-5.
        let family = t.prefix.rsplit('/').next().unwrap_or_default();
        if t.prefix.contains("claude-fable-") || "claude-fable-".starts_with(family) {
            ensure!(
                r.windows
                    .iter()
                    .chain(&pool.groups[&r.group].windows)
                    .any(|w| w == "fable"),
                "Claude Fable requires a separate fable allowance"
            );
        }
    }
    Ok(())
}

pub fn require_ready(r: &Resource) -> Result<()> {
    if let Some(t) = r.follow.as_ref().filter(|_| r.pick.is_none()) {
        ensure!(
            t.active.as_ref().is_some_and(|a| now() < a.valid_until),
            "model requires current inventory and qualification"
        );
    }
    Ok(())
}

/// Use the same concrete model for readiness and execution. Selection is
/// immutable for one command, including retries and concurrent readers.
pub fn command(r: &Resource) -> Result<Vec<String>> {
    let mut argv = r.command.clone();
    if let Some(pick) = &r.pick {
        // It takes the place of all that the command says about this.
        for (flag, value) in [("--model", 1), ("--effort", 1), ("--fast", 0)] {
            if let Some(i) = argv.iter().position(|s| s == flag) {
                argv.drain(i..argv.len().min(i + 1 + value));
            }
        }
        let (model, effort) = (&pick.uses.model, &pick.uses.effort);
        for (flag, value) in [("--model", model), ("--effort", effort)] {
            let words = value.iter().flat_map(|value| [flag, value]);
            argv.extend(words.map(str::to_owned));
        }
        argv.extend(pick.uses.fast.map(|_| "--fast".to_owned()));
        return Ok(argv);
    }
    if let Some(t) = &r.follow {
        let a = t.active.as_ref().context("missing qualified model")?;
        if let Some(i) = argv.iter().position(|s| s == "--model") {
            argv[i + 1].clone_from(&a.model);
        } else {
            argv.extend(["--model".into(), a.model.clone()]);
        }
    }
    Ok(argv)
}

pub fn annotate<'a>(
    pool: &Pool,
    keys: impl Iterator<Item = &'a String> + Clone,
    value: &mut Value,
) {
    let selected: Map<_> = keys
        .clone()
        .filter_map(|id| {
            let a = pool.resources[id].follow.as_ref()?.active.as_ref()?;
            Some((id.clone(), &a.model))
        })
        .collect();
    if !selected.is_empty() {
        value["models"] = json!(selected)
    }
    let picked: Map<_> = keys
        .filter_map(|id| Some((id.clone(), &pool.resources[id].pick.as_ref()?.exact)))
        .collect();
    if !picked.is_empty() {
        value["picked"] = json!(picked)
    }
}

pub fn attach(pool: &mut Pool, state: &Path) -> Result<()> {
    if pool.model_sources.is_empty() {
        return Ok(());
    }
    let key = hash(pool)?;
    // Missing or corrupt cache cannot give a command permission. Keep unrelated
    // static workers and settlement available even if the inventory needs repair.
    let Ok(c) = Catalog::load(state, &key) else {
        return Ok(());
    };
    for (id, r) in &mut pool.resources {
        if let Some(t) = &mut r.follow {
            t.active = c.resolve(state, id, t);
        }
    }
    Ok(())
}

impl Options {
    pub fn online(&self) -> bool {
        self.refresh || self.releases || self.qualify
    }
}

pub fn maintain(
    pool: &Pool,
    state: &Path,
    if_due: bool,
    qualify: bool,
    permissions: Permissions,
) -> Result<Value> {
    run(
        pool,
        state,
        Options {
            refresh: true,
            releases: true,
            if_due,
            qualify,
            permissions,
            ..Default::default()
        },
    )
}

pub fn run(pool: &Pool, state: &Path, opts: Options) -> Result<Value> {
    let key = hash(pool)?;
    let tracked: Vec<_> = pool
        .resources
        .iter()
        .filter(|(_, r)| !r.disabled && r.follow.is_some())
        .map(|(id, _)| id.as_str())
        .collect();
    for id in &opts.resource {
        ensure!(
            tracked.contains(&id.as_str()),
            "Cannot check {id}, select an enabled, tracked worker: {}",
            tracked.join(", ")
        );
    }
    if let Some(expected) = &opts.expect_model {
        ensure!(
            opts.resource.len() == 1 && clean_id(expected),
            "review one model candidate"
        );
    }
    let write = opts.refresh || opts.releases || opts.qualify;
    let _guard = if write {
        fs::create_dir_all(state)?;
        Some(lock(&state.join("models.lock")).context("model update already running")?)
    } else {
        None
    };
    // The cache records earlier attempts, so only the operator may discard it.
    let mut cache = Catalog::load(state, &key).with_context(|| {
        format!(
            "Cannot read the model cache, move {} away and run spool models --refresh, then models need a new check",
            state.join(format!("models-{key}.json")).display()
        )
    })?;
    if opts.refresh || opts.releases {
        let mut due = pool.clone();
        // A disabled worker cannot use a model, so do not wait for its inventory.
        due.resources.retain(|id, r| {
            !r.disabled && (opts.resource.is_empty() || opts.resource.contains(id))
        });
        due.model_sources.retain(|id, _| {
            let mut workers = due.resources.values();
            workers.any(|r| r.follow.as_ref().is_some_and(|t| t.source == *id))
        });
        ensure!(
            !opts.local_only || due.model_sources.values().all(|s| s.host.is_none()),
            "Remote catalogs require fleet access"
        );
        let before = json!(cache);
        cache.refresh(&due, &opts)?;
        // A supervisor asks often, and mostly nothing is due.
        if json!(cache) != before {
            cache.save(state)?;
        }
    }
    let mut checks = Map::new();
    if let Some(expected) = &opts.expect_model {
        let track = pool.resources[&opts.resource[0]]
            .follow
            .as_ref()
            .context("missing channel")?;
        let current = cache
            .candidate(track)
            .context("No current candidate, run spool models --refresh and review the result")?;
        ensure!(
            current == expected,
            "Model changed, review the current candidate {current} and pass --expect-model {current}"
        );
    }
    if opts.qualify {
        checks = qualify::run(pool, state, &opts, &mut cache)?;
    }
    let mut summary = cache.report(pool, state);
    summary["checks"] = json!(checks);
    Ok(summary)
}
