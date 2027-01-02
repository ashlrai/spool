//! Provider-specific catalogs and account relationships. Discovery never
//! changes authorization or treats a visible model, app or key as a balance.
use crate::{
    fleet::{self, LOCAL, Scope, Snapshot},
    meter,
    models::name::{self, Listed, Offer, Use},
    spec::{Map, Pool, hash, unique_map},
    store::{Ledger, change, now},
    transport,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path, thread};

const DEVIN: &[u8] = include_bytes!("../adapters/devin_inventory.py");
const GROK: &[u8] = include_bytes!("../adapters/grok.py");

#[derive(clap::Args)]
pub struct Options {
    /// Read only CLI model availability, cost tiers and usage capabilities.
    #[arg(long)]
    pub refresh: bool,
    /// Also request Grok Build's model list using its dedicated key on this machine.
    #[arg(long, requires = "refresh")]
    cloud: bool,
    #[command(flatten)]
    scope: Scope,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Family {
    id: String,
    #[serde(deserialize_with = "unique_map")]
    tiers: Map<Vec<String>>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Devin {
    version: u8,
    observed_at: u64,
    plan: String,
    families: Vec<Family>,
    other: u32,
}

pub(crate) fn public_id(s: &str) -> bool {
    s.len() <= 127
        && s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && !s.contains("..")
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"_.-".contains(&c))
}
impl Devin {
    fn valid(&self) -> bool {
        let mut families = BTreeSet::new();
        let mut ids = BTreeSet::new();
        self.version == 1
            && self.observed_at > 0
            && self.other <= 8192
            && (1..=256).contains(&self.families.len())
            && matches!(
                self.plan.as_str(),
                "max" | "pro" | "free" | "teams" | "team" | "enterprise" | "trial" | "unknown"
            )
            && self.families.iter().all(|f| {
                public_id(&f.id)
                    && families.insert(&f.id)
                    && !f.tiers.is_empty()
                    && f.tiers.iter().all(|(tier, variants)| {
                        matches!(
                            tier.as_str(),
                            "free" | "low" | "medium" | "high" | "unknown"
                        ) && !variants.is_empty()
                            && variants
                                .iter()
                                .all(|id| public_id(id) && ids.insert(id) && ids.len() <= 8192)
                    })
            })
    }

    /// Its models as a list like those of other tools. What is free comes first, and
    /// what moves from one model to another by itself is none.
    fn models(&self) -> Map<Offer> {
        let prices = ["free", "low", "medium", "high", "unknown"].into_iter();
        let all = prices.flat_map(|price| {
            let of = self.families.iter().filter_map(move |f| f.tiers.get(price));
            of.flatten().map(move |id| (id, price))
        });
        let all = all.filter(|(id, _)| pinned(id)).take(MOST).zip(0..);
        let row = |((id, price), place): ((&String, &str), u32)| {
            let usual = Use {
                model: Some(id.clone()),
                ..Use::default()
            };
            let price = Some(price.to_owned());
            (
                id.clone(),
                Offer {
                    usual,
                    price,
                    place,
                    ..Offer::default()
                },
            )
        };
        all.map(row).collect()
    }

    /// Let everybody who asks for models know them, if a worker here uses Devin.
    fn keep(&self, pool: &Pool, state: &Path) -> Result<()> {
        let mut workers = pool.resources.values();
        if !workers.any(|r| name::tool(r) == Some("devin")) {
            return Ok(());
        }
        let (at, models) = (self.observed_at, self.models());
        let known = Ledger::load(state)?.listed;
        if known.get("devin").is_some_and(|old| old.models == models) {
            return Ok(());
        }
        change(state, |ledger| {
            // Two can look at once, and the one that looked first can end last.
            if ledger.listed.get("devin").is_none_or(|old| old.at <= at) {
                ledger.listed.insert("devin".into(), Listed { at, models });
            }
            Ok(())
        })
    }
}

/// More models than anybody looks through.
const MOST: usize = 256;

/// Whether a name stays on one model. The provider decides what an alias means.
pub(crate) fn pinned(name: &str) -> bool {
    !name
        .to_ascii_lowercase()
        .split(['-', '_', '.'])
        .any(|part| matches!(part, "auto" | "latest" | "default"))
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Grok {
    version: u8,
    observed_at: u64,
    cli: String,
    cli_version: Option<String>,
    usage: String,
    used_percent: Option<u8>,
    reset_at: Option<u64>,
    cloud_key: bool,
    billing: String,
}
impl Grok {
    fn valid(&self) -> bool {
        self.version == 1
            && self.observed_at > 0
            && self.billing == "unknown"
            && matches!(
                self.cli.as_str(),
                "ok" | "missing" | "unsupported" | "failed" | "timeout"
            )
            && matches!(
                self.usage.as_str(),
                "offline"
                    | "missing"
                    | "unsupported"
                    | "failed"
                    | "unrecognized"
                    | "timeout"
                    | "invalid_response"
                    | "missing_home"
            )
            && self
                .cli_version
                .as_deref()
                .is_none_or(crate::upkeep::tools::version)
            && self.used_percent.is_none()
            && self.reset_at.is_none()
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cloud {
    version: u8,
    observed_at: u64,
    cloud_key: bool,
    state: String,
    models: Vec<String>,
    billing: String,
}
impl Cloud {
    fn valid(&self) -> bool {
        self.version == 1
            && self.observed_at > 0
            && self.billing == "unknown"
            && matches!(
                self.state.as_str(),
                "ok" | "missing"
                    | "unauthorized"
                    | "forbidden"
                    | "rate_limited"
                    | "failed"
                    | "timeout"
                    | "invalid_response"
                    | "offline"
            )
            && (self.state == "ok" || self.models.is_empty())
            && self.models.len() <= 128
            && self.models.iter().all(|id| {
                id.strip_prefix("grok-")
                    .or_else(|| id.strip_prefix("composer-"))
                    .is_some_and(|v| {
                        !v.starts_with('0')
                            && (1..=3).contains(&v.split('.').count())
                            && v.split('.').all(|s| {
                                (1..=3).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_digit())
                            })
                    })
            })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    version: u8,
    observed_at: u64,
    devin: Option<Devin>,
    grok: Option<Grok>,
    cloud: Option<Cloud>,
}

impl Snapshot for Catalog {
    const NAME: &'static str = "providers";
    fn observed_at(&self) -> u64 {
        self.observed_at
    }
    fn validate(&self) -> Result<()> {
        ensure!(
            self.version == 1
                && self.devin.as_ref().is_none_or(Devin::valid)
                && self.grok.as_ref().is_none_or(Grok::valid)
                && self.cloud.as_ref().is_none_or(Cloud::valid),
            "invalid account catalog"
        );
        Ok(())
    }
}

fn cloud() -> Result<Cloud> {
    let dir = tempfile::tempdir()?;
    let env = std::iter::once("GROK_BUILD_API_KEY".into());
    let env: Vec<_> = env.chain(transport::network()).collect();
    let out = transport::invoke(
        &[
            transport::PYTHON.into(),
            "-I".into(),
            "-S".into(),
            "-".into(),
            "cloud".into(),
        ],
        dir.path(),
        &transport::with_runtime_bytes(GROK),
        45_000,
        64 * 1024,
        &env,
    )?;
    let data: Cloud = transport::object(&out.stdout).context("cloud catalog unavailable")?;
    ensure!(out.success && data.valid(), "invalid cloud catalog");
    Ok(data)
}

pub(crate) fn present(key: &str) -> bool {
    std::env::var_os(key).is_some_and(|value| crate::vault::real(&value))
}

fn inspect(state: &Path, pool: &Pool, host: &str, with_cloud: bool) -> Result<Value> {
    let (devin, grok, cloud) = thread::scope(|scope| {
        let devin = scope.spawn(|| {
            fleet::invoke_script::<Devin>(pool, host, DEVIN, &[], 35_000)
                .ok()
                .filter(|d| d.valid() && now().abs_diff(d.observed_at) <= 120)
        });
        let grok = scope.spawn(|| {
            fleet::invoke_script::<Grok>(
                pool,
                host,
                GROK,
                &["inventory".into(), "--usage".into()],
                29_000,
            )
            .ok()
            .filter(|d| d.valid() && now().abs_diff(d.observed_at) <= 120)
        });
        let cloud = if host == LOCAL && with_cloud {
            cloud()
                .ok()
                .filter(|d| d.valid() && now().abs_diff(d.observed_at) <= 120)
        } else {
            None
        };
        (
            devin.join().ok().flatten(),
            grok.join().ok().flatten(),
            cloud,
        )
    });
    let cached = Catalog::cached(state, pool, host).ok().flatten();
    let (devin, grok, cloud) = match &cached {
        Some(c) => (
            devin.filter(|d| {
                c.devin
                    .as_ref()
                    .is_none_or(|p| d.observed_at >= p.observed_at)
            }),
            grok.filter(|d| {
                c.grok
                    .as_ref()
                    .is_none_or(|p| d.observed_at >= p.observed_at)
            }),
            cloud.filter(|d| {
                c.cloud
                    .as_ref()
                    .is_none_or(|p| d.observed_at >= p.observed_at)
            }),
        ),
        None => (devin, grok, cloud),
    };
    // An unreachable computer must not replace its last catalog with nothing.
    ensure!(
        devin.is_some() || grok.is_some() || cloud.is_some(),
        "no account reader answered"
    );
    // A reader that gave no answer keeps its last one and the time it was read.
    let (devin, grok, cloud) = match cached {
        Some(c) => (devin.or(c.devin), grok.or(c.grok), cloud.or(c.cloud)),
        None => (devin, grok, cloud),
    };
    let row = Catalog {
        version: 1,
        observed_at: now(),
        devin,
        grok,
        cloud,
    };
    let mut data = json!(row);
    // The answers are still good when only saving them failed.
    let devin = row.devin.as_ref().filter(|_| host == LOCAL);
    let keep = |()| devin.map_or(Ok(()), |devin| devin.keep(pool, state));
    if row.store(state, pool, host).and_then(keep).is_err() {
        data["cache_error"] = json!(
            "account catalog could not be saved; check free space and permissions of the state directory, then refresh again"
        );
    }
    Ok(data)
}

pub fn scan(
    pool: &Pool,
    state: &Path,
    hosts: &[String],
    refresh: bool,
    with_cloud: bool,
) -> Map<Value> {
    fleet::parallel(hosts, |host| {
        let data = if refresh {
            inspect(state, pool, host, with_cloud)
        } else {
            Catalog::cached(state, pool, host).map(|v| json!(v))
        };
        data.unwrap_or_else(|_| json!({"scan_failed":true}))
    })
}

pub fn run(pool: &Pool, state: &Path, opts: Options) -> Result<Value> {
    let hosts = opts.scope.select(pool)?;
    ensure!(
        !opts.cloud || hosts.iter().any(|h| h == LOCAL),
        "cloud discovery is coordinator only"
    );
    let machines = scan(pool, state, &hosts, opts.refresh, opts.cloud);
    let usage = meter::usage(pool, state, false, &[])?;
    let mut accounts = Map::new();
    for (id, g) in &pool.groups {
        if g.billing == "local" {
            continue;
        }
        let mut workers = Map::new();
        let mut windows: BTreeSet<_> = g.windows.iter().collect();
        for (key, r) in &pool.resources {
            if &r.group == id {
                windows.extend(&r.windows);
                workers.insert(key.clone(),json!({"enabled":!r.disabled,"host":r.host.as_deref().unwrap_or(LOCAL),
                    "model":r.argument(|a|a=="--model"),
                    "windows":r.windows,"included_only":r.command.iter().any(|s|s=="--devin-included")}));
            }
        }
        let windows: Map<_> = windows
            .into_iter()
            .map(|w| (w.clone(), &usage["windows"][w]))
            .collect();
        accounts.insert(id.clone(),json!({"billing":g.billing,"slots":g.slots,"workers":workers,"windows":windows,
            "active":usage["groups"][id]["active"],"spent":usage["groups"][id]["used"],"limit":g.limit}));
    }
    // Presence is reported independently from selection or authentication.
    // No credential and no tenant name enters a cache or worker request.
    let settings = json!({
        "openai":{"configured":present("OPENAI_API_KEY"),"scoped":present("OPENAI_ORGANIZATION_ID")},
        "anthropic":{"configured":present("ANTHROPIC_API_KEY"),"scoped":present("ANTHROPIC_WORKSPACE_ID")},
        "glm":{"configured":present("ZAI_CODING_PLAN_KEY")},
        "grok_build":{"configured":present("GROK_BUILD_API_KEY")}
    });
    Ok(
        json!({"version":1,"as_of":now(),"pool_sha256":hash(pool)?,"machines":machines,"accounts":accounts,"settings":settings,"sessions":sessions(pool)}),
    )
}

/// Cloud session routes, and whether each is set up. Jules is left out.
const ROUTES: [(&str, &[&str]); 6] = [
    ("codex", &["codex"]),
    ("claude", &["claude", "claude-console"]),
    ("devin", &["devin"]),
    ("grok", &["grok"]),
    ("antigravity", &["agy", "antigravity"]),
    ("gemini", &["gemini"]),
];

/// The session route a hosted provider belongs to. Jules is left out.
pub(crate) fn session_route(provider: &str) -> Option<&'static str> {
    ROUTES
        .into_iter()
        .find(|(_, ids)| ids.contains(&provider))
        .map(|(name, _)| name)
}

/// Read the pool. Starts no session and runs no worker.
pub(crate) fn sessions(pool: &Pool) -> Map<&'static str> {
    ROUTES
        .into_iter()
        .map(|(name, ids)| (name.to_owned(), route(pool, ids)))
        .collect()
}

fn route(pool: &Pool, ids: &[&str]) -> &'static str {
    let hosted = pool.resources.values().any(|r| {
        r.target.as_ref().is_some_and(|t| {
            t.kind == crate::topology::Environment::HostedSession
                && ids.contains(&t.provider.as_str())
        })
    });
    if hosted {
        return "hosted_session";
    }
    let local = pool.resources.values().any(|r| {
        if r.target.is_some() {
            return false;
        }
        crate::integrations::adapter(r, &pool.groups[&r.group].billing)
            .1
            .is_some_and(|id| ids.contains(&id))
    });
    if local { "local" } else { "none" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_that_was_read_earlier_never_replaces_a_newer_one() {
        let tmp = tempfile::tempdir().unwrap();
        let group = json!({"name":"a","billing":"subscription","windows":[],"slots":1});
        let worker = json!({"group":"a","windows":[],"units":1,"context_bytes":9,"command":["python3","worker.py","devin"]});
        let pool = json!({"version":1,"default":"none","actions":{},"groups":{"a":group},"resources":{"w":worker}});
        let pool: Pool = serde_json::from_value(pool).unwrap();
        let read = |at: u64, id: &str| -> Devin {
            serde_json::from_value(json!({"version":1,"observed_at":at,"plan":"max","other":0,
                "families":[{"id":"glm","tiers":{"free":[id]}}]}))
            .unwrap()
        };
        let known = || {
            let listed = Ledger::load(tmp.path()).unwrap().listed;
            listed["devin"].models.keys().cloned().collect::<Vec<_>>()
        };
        for (at, id, want) in [
            (5, "glm-5.3", "glm-5.3"),
            (7, "glm-5.4", "glm-5.4"),
            (6, "glm-5.3", "glm-5.4"),
        ] {
            read(at, id).keep(&pool, tmp.path()).unwrap();
            assert_eq!(known(), [want], "{at}");
        }
    }
}
