//! Account-safe integration catalog. An advertised connector is evidence
//! about the host application only. It never grants permissions to a worker.
use crate::{
    agents,
    fleet::{self, LOCAL, Scope, Snapshot},
    spec::{Map, Pool, Resource, hash, unique_map},
    store::now,
    upkeep::tools,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};

const SCRIPT: &str = include_str!("../adapters/integrations.py");
const AHEAD: &str = "machine clock mismatch";
const SOURCES: [&str; 6] = [
    "codex_mcp",
    "codex_apps",
    "codex_plugins",
    "claude_plugins",
    "python_sdks",
    "node_sdks",
];

#[derive(clap::Args, Default)]
pub struct Options {
    /// Read installed connector metadata from the selected machines.
    #[arg(long)]
    pub refresh: bool,
    /// Inspect saved Colab subscription or runtime spec JSON on stdin, offline.
    #[arg(long, conflicts_with_all = ["refresh", "host", "fleet"])]
    pub colab_stdin: bool,
    #[command(flatten)]
    scope: Scope,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    id: String,
    enabled: Option<bool>,
    reachable: Option<bool>,
    callable: Option<bool>,
    auth: String,
    tools: Option<u32>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    state: String,
    items: Vec<Item>,
    other: u32,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Inventory {
    version: u8,
    observed_at: u64,
    refresh: bool,
    #[serde(deserialize_with = "unique_map")]
    sources: Map<Source>,
}

#[cfg(test)]
#[allow(dead_code)]
pub(crate) static LABEL_PARSES: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

fn labels() -> &'static BTreeSet<&'static str> {
    use std::sync::OnceLock;
    static LABELS: OnceLock<BTreeSet<&'static str>> = OnceLock::new();
    LABELS.get_or_init(|| {
        #[cfg(test)]
        LABEL_PARSES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let parsed: BTreeSet<&'static str> = SCRIPT
            .split_once("LABELS = \"\"\"")
            .and_then(|(_, rest)| rest.split_once("\"\"\""))
            .map(|(ids, _)| ids.split_ascii_whitespace().collect())
            .unwrap_or_default();
        parsed
    })
}

// The scanner and the receiver share one allowlist. In particular, do
// not trust remote peers to redact arbitrary MCP names or local paths.
fn service(id: &str) -> bool {
    labels().contains(id)
}

#[cfg(test)]
#[allow(dead_code)]
pub(crate) fn known_connector(id: &str) -> bool {
    service(id)
}
fn sdk(id: &str) -> bool {
    matches!(
        id,
        "anthropic"
            | "claude-agent"
            | "gemini"
            | "mcp"
            | "meta"
            | "ollama"
            | "openai"
            | "openai-agents"
            | "xai"
            | "codex"
            | "vercel-ai"
    )
}
impl Snapshot for Inventory {
    const NAME: &'static str = "integrations";
    fn observed_at(&self) -> u64 {
        self.observed_at
    }
    fn validate(&self) -> Result<()> {
        ensure!(
            self.version == 1 && self.refresh && self.sources.len() == SOURCES.len(),
            "invalid inventory"
        );
        ensure!(self.observed_at <= now() + 300, AHEAD);
        for (id, source) in &self.sources {
            let mut seen = BTreeSet::new();
            ensure!(
                SOURCES.contains(&id.as_str())
                    && matches!(
                        source.state.as_str(),
                        "ok" | "failed" | "unsupported" | "offline" | "missing"
                    )
                    && source.items.len() <= 128
                    && source.other <= 1024
                    && (source.state == "ok" || (source.items.is_empty() && source.other == 0)),
                "invalid integration source"
            );
            for item in &source.items {
                let known = if id.ends_with("_sdks") {
                    sdk(&item.id)
                } else {
                    service(&item.id)
                };
                ensure!(
                    known
                        && seen.insert(&item.id)
                        && (item.auth == "unknown"
                            || (id == "codex_mcp" && item.auth == "signed_out"))
                        && item.tools.is_none_or(|n| n <= 65535)
                        && (!id.ends_with("_sdks") || item.enabled.is_none())
                        && (id != "codex_mcp" || item.enabled != Some(true))
                        && (id == "codex_apps" || item.callable.is_none())
                        && (item.callable != Some(true)
                            || (id == "codex_apps" && item.enabled == Some(true)))
                        && (id == "codex_mcp"
                            || (item.tools.is_none() && item.reachable.is_none())),
                    "invalid connector metadata"
                );
            }
        }
        Ok(())
    }
}

// Only recognize documented adapter argument positions. Never echo a
// custom command, credential name, private endpoint or workspace path.
pub(crate) fn adapter<'a>(r: &'a Resource, billing: &str) -> (&'static str, Option<&'a str>) {
    if let Some(t) = &r.target {
        return ("external", Some(&t.provider));
    }
    let script = r.command.windows(2).position(|pair| {
        matches!(
            pair[0].rsplit(['/', '\\']).next(),
            Some("worker.py" | "worker-models.py")
        )
    });
    // What precedes the adapter belongs to its launcher.
    let args = script.map_or(&[][..], |at| &r.command[at + 1..]);
    match args.first().map(String::as_str) {
        Some(id @ ("openai" | "anthropic" | "xai" | "meta" | "openrouter" | "litellm")) => {
            ("api", Some(id))
        }
        Some("codex") => ("cli", Some("codex")),
        Some("grok") => ("cli", Some("grok")),
        Some("glm") => ("cli", Some("glm")),
        Some("agy") => ("cli", Some("agy")),
        // It has a sign-in of its own, and an organization pays.
        Some("claude") if args.iter().any(|a| a == "--console") => ("cli", Some("claude-console")),
        Some("claude") => ("cli", Some("claude")),
        Some("devin") => ("cli", Some("devin")),
        Some("acp" | "command") => ("cli", program(args)),
        Some("ollama") => ("local_api", Some("ollama")),
        Some("local") => ("local_api", None),
        _ if matches!(billing, "api" | "credit") => ("api", None),
        _ => ("worker", None),
    }
}

/// Whether a leader may ask DeepWiki by itself. The makers of Devin run it, so it learns
/// nothing that a worker of Devin would not tell them anyway.
pub(crate) fn deepwiki(pool: &Pool) -> bool {
    let mut on = pool.resources.values().filter(|r| !r.disabled);
    on.any(|r| adapter(r, &pool.groups[&r.group].billing).1 == Some("devin"))
}

/// The program after the adapter's `--`, if it is one that Spool knows by name.
fn program(args: &[String]) -> Option<&'static str> {
    let mut words = args.iter().skip_while(|word| *word != "--");
    let file = words.nth(1)?.rsplit(['/', '\\']).next()?;
    // Windows names the same program with a suffix.
    let stem = [".exe", ".cmd"]
        .into_iter()
        .find_map(|end| file.strip_suffix(end));
    let name = stem.unwrap_or(file);
    agents::programs().find_map(|(id, program)| (program == name).then_some(id))
}

/// The new reading, and why it could not be saved if it was not.
fn collect(state: &Path, pool: &Pool, host: &str) -> Result<(Inventory, Option<String>)> {
    let sample: Inventory = fleet::invoke_script(
        pool,
        host,
        SCRIPT.as_bytes(),
        &["--refresh".into()],
        100_000,
    )?;
    sample.validate()?;
    let unsaved = sample
        .store(state, pool, host)
        .err()
        .map(|error| error.to_string());
    Ok((sample, unsaved))
}

pub fn observe(pool: &Pool, state: &Path, hosts: &[String], refresh: bool) -> Result<Value> {
    let machines = fleet::parallel(hosts, |host| {
        let (software, connectors) = std::thread::scope(|s| {
            let scan = s.spawn(|| {
                if refresh {
                    collect(state, pool, host).map(|(sample, unsaved)| (Some(sample), unsaved))
                } else {
                    Inventory::cached(state, pool, host).map(|sample| (sample, None))
                }
            });
            let software = tools::inventory(state, pool, host, refresh);
            (software, scan.join().expect("connector inventory"))
        });
        let failed = connectors.is_err();
        let ahead = matches!(&connectors, Err(error) if error.to_string() == AHEAD);
        let (connectors, unsaved) = connectors.unwrap_or_else(|_| {
            // Without a refresh, the saved reading is what just failed.
            let saved = refresh.then(|| Inventory::cached(state, pool, host).ok().flatten());
            (saved.flatten(), None)
        });
        let mut machine = json!({"scan_failed":failed,"connectors":connectors,"software":software});
        if failed {
            let problem = if refresh && ahead {
                "The connector scan failed; any connectors shown were saved earlier. \
                 The clock of this machine is more than five minutes ahead. Set it, then"
            } else if refresh {
                "The connector scan failed; any connectors shown were saved earlier. \
                 Check that this machine is online and has python3, then"
            } else {
                "The saved connector reading could not be read. To replace it,"
            };
            machine["scan_error"] = json!(format!(
                "{problem} run integrations --host {host} --refresh"
            ));
        }
        if let Some(error) = unsaved {
            machine["cache_error"] = json!(error);
        }
        machine
    });
    let routes:Map<_>=pool.resources.iter().filter_map(|(id,r)|{
        let host=r.host.as_deref().unwrap_or(LOCAL);
        if !machines.contains_key(host){return None}
        let group=&pool.groups[&r.group];
        let (kind,provider)=adapter(r,&group.billing);
        let windows=group.windows.iter().chain(&r.windows).collect::<BTreeSet<_>>();
        Some((id.clone(),json!({"host":host,"enabled":!r.disabled,"kind":kind,"provider":provider,"group":r.group,
            "billing":group.billing,"probe":r.probe,"target":r.target,"capabilities":r.capabilities,"windows":windows,
            "model":r.argument(|a|a=="--model")})))
    }).collect();
    let mut found = json!({"version":1,"as_of":now(),"pool_sha256":hash(pool)?,"machines":machines,"routes":routes});
    // What comes with an account and is no program on any computer.
    if deepwiki(pool) {
        found["services"] = json!({"deepwiki":{"with":"devin","leader":true,"try":"spool wiki OWNER/REPO QUESTION"}});
    }
    Ok(found)
}

pub fn run(pool: &Pool, state: &Path, opts: Options) -> Result<Value> {
    observe(pool, state, &opts.scope.select(pool)?, opts.refresh)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unknown_names_and_impossible_claims_never_pass() {
        let mut sources = Map::new();
        for id in SOURCES {
            sources.insert(
                id.to_string(),
                Source {
                    state: "ok".into(),
                    items: vec![],
                    other: 0,
                },
            );
        }
        let mut inv = Inventory {
            version: 1,
            observed_at: now(),
            refresh: true,
            sources,
        };
        let item = Item {
            id: "github".into(),
            enabled: Some(true),
            reachable: None,
            callable: Some(true),
            auth: "unknown".into(),
            tools: None,
        };
        inv.sources.get_mut("codex_apps").unwrap().items.push(item);
        assert!(inv.validate().is_ok());
        inv.sources.get_mut("codex_apps").unwrap().items[0].enabled = Some(false);
        assert!(inv.validate().is_err());
        let item = &mut inv.sources.get_mut("codex_apps").unwrap().items[0];
        item.enabled = Some(true);
        item.id = "my-private-project".into();
        assert!(inv.validate().is_err());
    }
}
