//! A projection of the same pool, ledger and receipts used for routing.
//! Capability discovery and account authorization stay independent.
mod catalog;
mod machines;
pub(crate) use machines::title;

use crate::{
    Permissions, compute,
    fleet::{LOCAL, Scope},
    health, integrations, meter, providers,
    spec::{Group, Map, Pool, Resource, hash, left_of_limit},
    store::{Ledger, now},
    trace::many,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};

#[derive(clap::Args)]
pub struct Options {
    /// Refresh CLI features and computer presence using bounded local readers.
    #[arg(long)]
    pub refresh: bool,
    /// Show just this node and its immediate relationships.
    #[arg(long)]
    focus: Option<String>,
    #[command(flatten)]
    scope: Scope,
    #[command(flatten)]
    permissions: Permissions,
}

#[derive(schemars::JsonSchema, Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub kind: Environment,
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accelerator: Option<String>,
}
// A named binding must be a map at the protocol boundary. Serde also
// accepts positional arrays for derived structs by default.
pub(crate) fn optional_target<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Target>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Named {
        Empty(()),
        Object(#[serde(deserialize_with = "crate::spec::unique_map")] Map<Value>),
    }
    match Named::deserialize(deserializer)? {
        Named::Empty(()) => Ok(None),
        Named::Object(map) => serde_json::from_value(json!(map))
            .map(Some)
            .map_err(serde::de::Error::custom),
    }
}

#[derive(schemars::JsonSchema, Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Environment {
    HostedSession,
    Vm,
    Serverless,
    Computer,
}

impl Target {
    pub fn validate(&self, worker: &Resource, group: &Group) -> Result<()> {
        ensure!(
            worker.probe && providers::public_id(&self.provider),
            "execution targets need an explicit probe and provider"
        );
        ensure!(
            self.kind == Environment::Computer || group.billing != "local",
            "remote targets need an explicit subscription, credit or API group"
        );
        if let Some(id) = &self.accelerator {
            ensure!(
                providers::public_id(id) && worker.capabilities.contains(id),
                "declare the target accelerator as a worker capability"
            );
        }
        Ok(())
    }
    fn label(&self) -> &'static str {
        match self.kind {
            Environment::HostedSession => "Hosted session",
            Environment::Vm => "Virtual machine",
            Environment::Serverless => "Serverless execution",
            Environment::Computer => "Computer use",
        }
    }
}

#[derive(Serialize)]
pub(crate) struct Node {
    id: String,
    kind: String,
    label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    provider: Option<String>,
    /// What a tool, key or agent is: cli, app, local, sdk, mcp, plugin, api or agent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub surface: Option<&'static str>,
    state: String,
    pub evidence: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remaining_bps: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reset_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active: Option<u64>,
    /// What the group of a hosted session has room for.
    #[serde(skip_serializing_if = "Option::is_none")]
    sessions: Option<Value>,
}
#[derive(Serialize, Ord, PartialOrd, Eq, PartialEq)]
struct Edge {
    from: String,
    to: String,
    relation: String,
}

#[derive(Default)]
pub(crate) struct Graph {
    nodes: Map<Node>,
    edges: BTreeSet<Edge>,
}
impl Graph {
    pub fn add(&mut self, id: &str, label: &str, state: &str, provider: Option<&str>) -> &mut Node {
        self.nodes.entry(id.into()).or_insert_with(|| Node {
            id: id.into(),
            kind: id.split(':').next().unwrap().into(),
            label: label.into(),
            state: state.into(),
            provider: provider.map(str::to_owned),
            surface: None,
            evidence: vec![],
            observed_at: None,
            remaining_bps: None,
            reset_at: None,
            active: None,
            sessions: None,
        })
    }
    pub fn link(&mut self, from: &str, to: &str, relation: &str) {
        self.edges.insert(Edge {
            from: from.into(),
            to: to.into(),
            relation: relation.into(),
        });
    }
    fn output(mut self, focus: Option<&str>, pool: &Pool, at: u64) -> Result<Value> {
        self.edges
            .retain(|e| self.nodes.contains_key(&e.from) && self.nodes.contains_key(&e.to));
        if let Some(key) = focus {
            ensure!(
                self.nodes.contains_key(key),
                "unknown topology node on the selected machines; run topology --fleet to list every node id, and keep --fleet with --focus for a node on another computer"
            );
            self.edges.retain(|e| e.from == key || e.to == key);
            let ids: BTreeSet<_> = self.edges.iter().flat_map(|e| [&e.to, &e.from]).collect();
            self.nodes.retain(|id, _| id == key || ids.contains(id));
        }
        let nodes: Vec<_> = self.nodes.into_values().collect();
        Ok(
            json!({"version":1,"pool_sha256":hash(pool)?,"as_of":at,"nodes":nodes,"edges":self.edges}),
        )
    }

    fn window(&mut self, key: &str, usage: &Value, provider: Option<&str>, at: u64) {
        let id = format!("window:{key}");
        if let Some(n) = self.nodes.get_mut(&id) {
            if n.provider.as_deref() != provider {
                n.provider = None;
            }
            return;
        }
        let w = &usage["windows"][key];
        let state = if w["expired"] == true {
            "exhausted"
        } else if !w["error"].is_null() {
            if w["valid_until"].as_u64().is_some_and(|t| t <= at) {
                "stale"
            } else {
                "unknown"
            }
        } else if w["remaining"] == 0 {
            "exhausted"
        } else {
            "available"
        };
        let node = self.add(&id, key, state, provider);
        let unbegun = crate::holdings::waits(key, w);
        node.reset_at = w["reset_at"].as_u64().filter(|_| !unbegun);
        if unbegun {
            let words = "It has not started. Its time begins with the first request";
            node.evidence.push(words.into());
        }
        node.observed_at = w["observed_at"].as_u64();
        if w["error"].is_null() {
            node.remaining_bps = w["observed_remaining_bps"].as_u64();
            if let Some(n) = w["remaining"].as_u64() {
                node.evidence.push(format!("{n} units available to Spool"));
            }
        } else {
            node.evidence.push("Awaiting a usable reading".into());
        }
    }

    fn workers(
        &mut self,
        pool: &Pool,
        inventory: &Value,
        usage: &Value,
        live: Option<&Value>,
        at: u64,
    ) {
        for (id, r) in &pool.resources {
            let route = &inventory["routes"][id];
            if route.is_null() {
                continue;
            }
            let provider = route["provider"].as_str();
            let account = format!("account:{}", r.group);
            let worker = format!("worker:{id}");
            let host = r.host.as_deref().unwrap_or(LOCAL);
            let machine = format!("host:{host}");
            let g = &pool.groups[&r.group];
            let a = &usage["groups"][&r.group];
            let balance = if a["expired"] == true || a["remaining"] == 0 {
                "exhausted"
            } else if !a["paused_until"].is_null() {
                "paused"
            } else {
                "configured"
            };
            if !self.nodes.contains_key(&account) {
                let node = self.add(&account, &r.group, balance, provider);
                node.active = a["active"].as_u64();
                node.reset_at = g.expires_at;
                node.evidence = vec![
                    format!("{} · {}", g.billing, many(g.slots as u64, "slot")),
                    match left_of_limit(g.limit) {
                        Some(limit) => format!("{} of {limit} units reserved or spent", a["used"]),
                        None => format!("{} units reserved or spent, no limit set", a["used"]),
                    },
                ];
            } else if let Some(n) = self.nodes.get_mut(&account)
                && n.provider.as_deref() != provider
            {
                n.provider = None;
            }
            let probe = live.map(|v| &v["resources"][id]);
            let state = if r.disabled {
                "disabled"
            } else if let Some(p) = probe {
                if p["blocked"].is_null() {
                    "available"
                } else {
                    "blocked"
                }
            } else if balance != "configured" {
                "blocked"
            } else if r.target.is_some() {
                "unverified"
            } else {
                "configured"
            };
            let node = self.add(&worker, id, state, provider);
            node.evidence.push(format!(
                "{} {} per call",
                r.units,
                if r.units == 1 { "unit" } else { "units" }
            ));
            if let Some(e) = probe.and_then(|p| p["observation"]["evidence"].as_str()) {
                node.evidence.push(e.replace('_', " "));
                node.observed_at = probe.and_then(|p| p["observation"]["checked_at"].as_u64());
            }
            self.link(
                &worker,
                &machine,
                if r.target.is_some() {
                    "launched_from"
                } else {
                    "runs_on"
                },
            );
            self.link(&worker, &account, "draws_from");
            if let Some(t) = &r.target {
                let kind = if t.kind == Environment::Computer {
                    "computer"
                } else {
                    "cloud"
                };
                let target = format!("{kind}:target:{id}");
                let n = self.add(&target, t.label(), state, provider);
                n.evidence.push("Requires a fresh allocation check".into());
                if t.kind == Environment::HostedSession {
                    n.sessions = Some(sessions(g, r.units, a));
                }
                if let Some(gpu) = &t.accelerator {
                    n.evidence.push(format!("Requested hardware · {gpu}"))
                }
                self.link(&worker, &target, "executes_in");
                self.link(&target, &format!("cloud:{}", t.provider), "provided_by");
            } else if let Some(p) = provider
                && route["kind"] == "cli"
            {
                self.link(&worker, &format!("tool:{host}:{p}"), "uses");
            }
            if let Some(model) = route["model"].as_str() {
                let key = format!("model:{}:{model}", provider.unwrap_or("worker"));
                self.add(&key, model, "observed", provider);
                self.link(&worker, &key, "uses");
            }
            if r.host.is_none() {
                for name in &r.env {
                    self.link(&worker, &format!("key:{LOCAL}:{name}"), "uses");
                }
            }
            for window in g.windows.iter().chain(&r.windows) {
                if usage["windows"][window]["absent"] == true {
                    continue;
                }
                self.window(window, usage, provider, at);
                let key = format!("window:{window}");
                self.link(
                    if g.windows.contains(window) {
                        &account
                    } else {
                        &worker
                    },
                    &key,
                    "limited_by",
                );
            }
        }
        // An unsettled dispatch survives a restart. It may have stopped, so
        // represent a reservation without asserting that a process still runs.
        if let Some(pending) = usage["pending"].as_object() {
            for (index, (id, job)) in pending.iter().enumerate() {
                let Some(groups) = job["groups"].as_array() else {
                    continue;
                };
                let key = format!("session:{}", crate::spec::digest(id.as_bytes()));
                for group in groups.iter().filter_map(Value::as_str) {
                    let account = format!("account:{group}");
                    if self.nodes.contains_key(&account) {
                        let s = self.add(
                            &key,
                            &format!("Pending reservation {}", index + 1),
                            "reserved",
                            None,
                        );
                        s.evidence = vec!["Unsettled reservation".into()];
                        self.link(&key, &account, "reserves");
                    }
                }
            }
        }
    }
}

/// The places of a group for sessions, and how many more its limit lets start.
/// A window that runs out before that is a node of its own. A group without a
/// limit has a number that nobody knows, which is not the same as no end.
fn sessions(group: &Group, units: u32, used: &Value) -> Value {
    let limit = left_of_limit(group.limit);
    let left = limit.and(used["remaining"].as_u64());
    let told = |n: Option<u64>| n.map_or(json!("unknown"), |n| json!(n));
    json!({"places":used["places"], "taken":used["active"], "limit":told(limit),
        "starts_left":told(left.map(|n| n / u64::from(units.max(1))))})
}

pub(crate) fn refresh(pool: &Pool, state: &Path, hosts: &[String]) -> usize {
    catalog::scan(pool, state, hosts, true)
        .values()
        .filter(|r| r.failed)
        .count()
}

pub fn run(pool: &Pool, state: &Path, opts: Options) -> Result<Value> {
    let hosts = opts.scope.select(pool)?;
    let scans = catalog::scan(pool, state, &hosts, opts.refresh);
    let inventory = integrations::observe(pool, state, &hosts, false)?;
    let compute = compute::report(pool, state, hosts.clone(), false).ok();
    let catalogs = providers::scan(pool, state, &hosts, false, false);
    let ids = pool
        .resources
        .keys()
        .filter(|id| !inventory["routes"][id].is_null());
    let probes = health::inspect(pool, state, &opts.permissions, ids);
    let at = now();
    let ledger = Ledger::load(state)?;
    let usage = meter::snapshot(pool, &ledger, at, Map::new())?;
    let live = opts
        .permissions
        .live
        .then(|| health::diagnose(pool, &opts.permissions, &probes, &ledger, at))
        .transpose()?;
    let mut graph = Graph::default();
    graph.machines(scans, &inventory, compute.as_ref(), &catalogs, at);
    if hosts.iter().any(|h| h == LOCAL) {
        graph.keys();
    }
    // Sign-in status is separate from health, permissions and capacity.
    // Reuse only timely receipts from the approved access reader.
    for (host, row) in crate::access::scan(pool, state, &hosts, false) {
        if row["fresh"] != true {
            continue;
        }
        for (provider, cli) in row["providers"].as_object().into_iter().flatten() {
            let (state, label) = match cli["state"].as_str() {
                Some("signed_in") => ("signed_in", "Signed in on this machine"),
                Some("signed_out") => ("signed_out", "Sign in on this machine to use this CLI"),
                _ => continue,
            };
            if let Some(tool) = graph.nodes.get_mut(&format!("tool:{host}:{provider}")) {
                tool.state = state.into();
                tool.evidence.push(label.into());
                tool.observed_at = tool.observed_at.max(row["observed_at"].as_u64());
            }
        }
    }
    graph.workers(pool, &inventory, &usage, live.as_ref(), at);
    crate::team::attach(pool, state, &mut graph, at)?;
    graph.output(opts.focus.as_deref(), pool, at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_that_nobody_began_does_not_start_over_soon() {
        let shown = |left: u64| {
            let row = json!({"observed_at":1000,"reset_at":1300,"observed_remaining_bps":left,"remaining":7});
            let usage = json!({"windows":{"claude-short":row}});
            let mut graph = Graph::default();
            graph.window("claude-short", &usage, None, 1060);
            json!(graph.nodes["window:claude-short"])
        };
        let words = "It has not started. Its time begins with the first request";
        let node = shown(10_000);
        assert!(node["reset_at"].is_null(), "{node}");
        assert_eq!(node["evidence"][0], words);
        let node = shown(9_900);
        assert_eq!(node["reset_at"], 1300);
        assert_eq!(node["evidence"], json!(["7 units available to Spool"]));
    }

    #[test]
    fn a_hosted_session_says_its_places_and_what_nobody_knows() {
        let hosted = |group: &str, provider: &str, units: u32| {
            json!({"group":group,"units":units,"context_bytes":9,"probe":true,"command":["python3","hosted.py"],
                "target":{"kind":"hosted_session","provider":provider}})
        };
        let pool: Pool = serde_json::from_value(json!({"version":1,"default":"none","actions":{},
            "groups":{"claude-cloud":{"billing":"subscription","slots":3,"limit":20},
                "codex-cloud":{"billing":"subscription","slots":2},
                "spent":{"billing":"credit","slots":1,"limit":2},
                "gpu":{"billing":"credit","slots":1,"limit":2}},
            "resources":{"claude-cloud":hosted("claude-cloud","claude",2),"codex-cloud":hosted("codex-cloud","codex",1),
                "devin-cloud":hosted("spent","devin",1),
                "gpu":{"group":"gpu","units":1,"context_bytes":9,"probe":true,"command":["python3","vm.py"],
                    "target":{"kind":"vm","provider":"devin"}}}}))
        .unwrap();
        let at = now();
        let mut ledger = Ledger::default();
        for (group, units) in [("claude-cloud", 5), ("codex-cloud", 7), ("spent", 2)] {
            ledger.spent.insert(group.into(), units);
        }
        for (job, group) in [
            ("a", "claude-cloud"),
            ("b", "claude-cloud"),
            ("c", "codex-cloud"),
        ] {
            ledger.sessions.insert(job.into(), (group.into(), at + 60));
        }
        let usage = meter::snapshot(&pool, &ledger, at, Map::new()).unwrap();
        let routes: Map<Value> = pool
            .resources
            .iter()
            .map(|(id, r)| {
                let provider = &r.target.as_ref().unwrap().provider;
                (id.clone(), json!({"provider":provider}))
            })
            .collect();
        let mut graph = Graph::default();
        graph.workers(&pool, &json!({"routes":routes}), &usage, None, at);
        let report = graph.output(None, &pool, at).unwrap();
        let sessions = |id: &str| {
            let nodes = report["nodes"].as_array().unwrap();
            let node = nodes.iter().find(|n| n["id"] == id).unwrap();
            node["sessions"].clone()
        };
        // Five of twenty units are spent, and each start takes two.
        assert_eq!(
            sessions("cloud:target:claude-cloud"),
            json!({"places":3,"taken":2,"limit":20,"starts_left":7})
        );
        assert_eq!(
            sessions("cloud:target:codex-cloud"),
            json!({"places":2,"taken":1,"limit":"unknown","starts_left":"unknown"})
        );
        assert_eq!(
            sessions("cloud:target:devin-cloud"),
            json!({"places":1,"taken":0,"limit":2,"starts_left":0})
        );
        for id in [
            "cloud:target:gpu",
            "worker:claude-cloud",
            "account:claude-cloud",
        ] {
            assert_eq!(sessions(id), Value::Null, "{id}");
        }
    }
}
