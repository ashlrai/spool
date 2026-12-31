use super::{
    Graph, LOCAL, Map, Value,
    catalog::{self, Scan},
};
use crate::{providers, vault};

/// The model service each well-known key belongs to.
const KEYS: [(&str, &str); 11] = [
    ("ANTHROPIC_API_KEY", "anthropic"),
    ("DEEPSEEK_API_KEY", "deepseek"),
    ("GEMINI_API_KEY", "gemini"),
    ("GROK_BUILD_API_KEY", "grok"),
    ("GROQ_API_KEY", "groq"),
    ("META_API_KEY", "meta"),
    ("MISTRAL_API_KEY", "mistral"),
    ("OPENAI_API_KEY", "openai"),
    ("OPENROUTER_API_KEY", "openrouter"),
    ("XAI_API_KEY", "xai"),
    ("ZAI_CODING_PLAN_KEY", "glm"),
];

const SCOPES: [(&str, &str, &str); 2] = [
    ("ANTHROPIC_API_KEY", "ANTHROPIC_WORKSPACE_ID", "Workspace"),
    ("OPENAI_API_KEY", "OPENAI_ORGANIZATION_ID", "Organization"),
];

fn fresh(at: u64, stamp: u64) -> bool {
    stamp <= at.saturating_add(300) && at.saturating_sub(stamp) < 86400
}

fn brand(tool: &str) -> &str {
    match tool {
        "claude-desktop" | "claude-duet" => "claude",
        "codex-app" => "codex",
        "devin-desktop" => "devin",
        "grok-bot" => "grok",
        "cursor-cli" => "cursor",
        _ => tool,
    }
}
fn surface(tool: &str) -> &'static str {
    match tool {
        "claude-duet" | "grok-bot" => "agent",
        "ollama" | "lms" | "lm-studio" => "local",
        "claude-desktop" | "chatgpt" | "codex-app" | "devin-desktop" | "chrome" | "cursor" => "app",
        _ => "cli",
    }
}
pub(crate) fn title(id: &str) -> &str {
    match id {
        "codex" => "Codex",
        "claude" => "Claude Code",
        "devin" => "Devin",
        "grok" => "Grok Build",
        "grok-bot" => "Grok Bot",
        "chatgpt" => "ChatGPT",
        "claude-duet" => "Claude Duet",
        "claude-desktop" => "Claude Desktop",
        "devin-desktop" => "Devin Desktop",
        "cursor-cli" => "Cursor CLI",
        "gemini" => "Gemini CLI",
        "agy" => "Antigravity",
        "claude-console" => "Anthropic Console",
        "lm-studio" => "LM Studio",
        _ => id,
    }
}

impl Graph {
    /// Which services this computer has a key for. Only names are looked at.
    pub(super) fn keys(&mut self) {
        let kept = vault::names();
        for (name, provider) in KEYS {
            let place = if kept.iter().any(|k| k.rsplit('/').next() == Some(name)) {
                "Kept in the Spool vault"
            } else if providers::present(name) {
                "Set where Spool was started"
            } else {
                continue;
            };
            let id = format!("key:{LOCAL}:{name}");
            let n = self.add(&id, name, "configured", Some(provider));
            n.surface = Some("api");
            n.evidence.push(place.into());
            // Which bill a call lands on depends on this, not on the key alone.
            for (key, scope, label) in SCOPES {
                if key == name {
                    let set = if providers::present(scope) {
                        "set"
                    } else {
                        "not set"
                    };
                    n.evidence.push(format!("{label} {set}"));
                }
            }
            self.link(&id, &format!("host:{LOCAL}"), "available_on");
        }
    }

    pub(super) fn machines(
        &mut self,
        scans: Map<Scan>,
        inventory: &Value,
        compute: Option<&Value>,
        catalogs: &Map<Value>,
        at: u64,
    ) {
        for p in catalog::PROVIDERS {
            let id = format!("cloud:{p}");
            let n = self.add(&id, &format!("{} cloud", title(p)), "documented", Some(p));
            n.evidence
                .push("Account permissions and capacity require confirmation".into());
            if p == "devin" {
                n.evidence
                    .push("GPU type requires an allocation receipt".into())
            }
            if p == "grok" {
                n.evidence
                    .push("Grok Bot supports cloud handoffs. API billing is separate.".into())
            }
        }
        for (host, scan) in scans {
            let id = format!("host:{host}");
            let data = &inventory["machines"][&host];
            let label = if host == LOCAL {
                "This computer"
            } else {
                host.as_str()
            };
            let pressure = compute.map(|d| &d["machines"][&host]);
            let current = pressure.is_some_and(|p| p["fresh"] == true);
            let stamp = scan.catalog.as_ref().map(|s| s.observed_at);
            let recent = !scan.failed && stamp.is_some_and(|t| fresh(at, t));
            let state = if current || recent {
                "observed"
            } else if stamp.is_some() {
                "stale"
            } else {
                "configured"
            };
            let node = self.add(&id, label, state, None);
            node.observed_at = stamp;
            if let Some(v) = pressure
                && current
            {
                let sample = &v["sample"];
                node.observed_at = sample["observed_at"].as_u64().max(stamp);
                if let Some(n) = sample["cpu_busy_bps"].as_u64() {
                    node.evidence.push(format!(
                        "{}% CPU · {} threads",
                        n / 100,
                        sample["cpu_threads"]
                    ))
                }
                if let Some(p) = sample["memory_pressure"].as_str() {
                    node.evidence.push(format!("Memory pressure · {p}"))
                }
                if let Some(n) = sample["disk_free_bytes"].as_u64() {
                    node.evidence.push(format!("{} GiB free", n >> 30))
                }
            }
            if scan.failed {
                node.evidence.push("Last capability scan failed".into())
            }
            if scan.cache_failed {
                node.evidence
                    .push("Capability cache could not be saved".into())
            }
            if compute.is_none() {
                node.evidence
                    .push("Machine history could not be read".into())
            }
            if let Some(s) = &scan.catalog {
                self.execution(&host, s, recent, at);
            }
            self.tools(&host, data, at);
            if let Some(s) = &scan.catalog {
                self.unread(&host, s);
            }
            self.connectors(&host, &data["connectors"], at);
            if let Some(families) = catalogs[&host]["devin"]["families"].as_array() {
                let plan = catalogs[&host]["devin"]["plan"]
                    .as_str()
                    .unwrap_or("unknown");
                let time = catalogs[&host]["devin"]["observed_at"]
                    .as_u64()
                    .unwrap_or_default();
                let count: usize = families
                    .iter()
                    .filter_map(|f| f["tiers"]["free"].as_array())
                    .map(Vec::len)
                    .sum();
                if let Some(tool) = self.nodes.get_mut(&format!("tool:{host}:devin")) {
                    tool.evidence.push(format!(
                        "{}plan {plan} · {} families · {count} free variants",
                        if fresh(at, time) { "" } else { "Last seen · " },
                        families.len()
                    ));
                }
            }
        }
    }

    /// Tools that are there and whose last look failed or gave nothing known.
    fn unread(&mut self, host: &str, s: &catalog::Catalog) {
        for (p, row) in &s.providers {
            let why = match row.state.as_str() {
                "ok" if row.seen_at.is_some() => "Last look at its features failed",
                "failed" => "Last look at its features failed",
                "unrecognized" => "Its version or features are not known here",
                _ => continue,
            };
            let tool = format!("tool:{host}:{p}");
            if !self.nodes.contains_key(&tool) {
                let n = self.add(&tool, title(p), "unverified", Some(p));
                n.surface = Some(surface(p));
                n.observed_at = Some(s.observed_at);
                self.link(&tool, &format!("host:{host}"), "installed_on");
            }
            if let Some(n) = self.nodes.get_mut(&tool) {
                n.evidence.push(why.into());
            }
        }
    }

    fn execution(&mut self, host: &str, s: &catalog::Catalog, recent: bool, at: u64) {
        let machine = format!("host:{host}");
        for (p, row) in &s.providers {
            if row.state != "ok" {
                continue;
            }
            let seen_at = row.seen_at.unwrap_or(s.observed_at);
            let recent = recent && fresh(at, seen_at);
            let state = if recent { "detected" } else { "stale" };
            let tool = format!("tool:{host}:{p}");
            let n = self.add(&tool, title(p), state, Some(p));
            n.surface = Some(surface(p));
            n.observed_at = Some(seen_at);
            if let Some(v) = &row.cli_version {
                n.evidence.push(format!("CLI {v}"))
            }
            n.evidence.extend(row.evidence.iter().map(|e| {
                e.trim_start_matches(p.as_str())
                    .trim_start_matches('_')
                    .replace('_', " ")
            }));
            if recent
                && at.saturating_sub(s.observed_at) <= 90
                && let Some(count) = row.active_local
            {
                n.active = Some(count.into());
                n.evidence.push(format!("{count} local sessions"));
            }
            self.link(
                &tool,
                &machine,
                if row.local {
                    "local_cli_on"
                } else {
                    "installed_on"
                },
            );
            if row.cloud {
                let cloud = format!("cloud:{p}");
                self.link(&tool, &cloud, "advertises");
                if recent && let Some(surface) = self.nodes.get_mut(&cloud) {
                    surface.state = "detected".into();
                    surface.observed_at = surface.observed_at.max(Some(seen_at));
                    surface.evidence.push(format!("CLI feature on {host}"));
                }
            }
        }
        let state = if recent { "detected" } else { "stale" };
        let c = &s.computer_use;
        for (key, name, provider, present) in [
            ("freefall", "Freefall", "freefall", c.freefall),
            ("noca", "NVIDIA NOCA", "nvidia", c.noca),
            ("skydive", "Skydive", "openai", c.chatgpt_desktop),
        ] {
            if !present {
                continue;
            }
            let id = format!("computer:{host}:{key}");
            let app_only = key == "skydive";
            let node = self.add(
                &id,
                name,
                if app_only && recent {
                    "unverified"
                } else {
                    state
                },
                Some(provider),
            );
            node.observed_at = Some(s.observed_at);
            node.evidence.push(
                if app_only {
                    "ChatGPT desktop present. Skydive access unknown."
                } else {
                    "Installation detected. Control permissions unknown."
                }
                .into(),
            );
            self.link(
                &id,
                &machine,
                if app_only {
                    "possible_on"
                } else {
                    "installed_on"
                },
            );
        }
    }

    fn tools(&mut self, host: &str, data: &Value, at: u64) {
        let Some(tools) = data["software"]["tools"].as_object() else {
            return;
        };
        for (name, t) in tools {
            let Some(current) = t["current"].as_str() else {
                continue;
            };
            let key = format!("tool:{host}:{name}");
            let machine = format!("host:{host}");
            if !self.nodes.contains_key(&key) {
                let time = t["observed_at"].as_u64();
                let state = if time.is_some_and(|v| fresh(at, v)) {
                    "detected"
                } else {
                    "stale"
                };
                let n = self.add(&key, title(name), state, Some(brand(name)));
                n.surface = Some(surface(name));
                n.observed_at = time;
                n.evidence.push(format!("Version {current}"));
                self.link(&key, &machine, "installed_on");
            }
            if name == "grok-bot" {
                self.link(&key, "cloud:grok", "supports_handoff")
            }
        }
    }
    fn connectors(&mut self, host: &str, data: &Value, at: u64) {
        let Some(sources) = data["sources"].as_object() else {
            return;
        };
        let time = data["observed_at"].as_u64();
        for (source, collection) in sources {
            let Some(items) = collection["items"].as_array() else {
                continue;
            };
            let platform = source.split('_').next().unwrap_or_default();
            let surface = match source.split_once('_').map(|s| s.1) {
                Some("sdks") => "sdk",
                Some("mcp") => "mcp",
                Some("plugins") => "plugin",
                _ => "app",
            };
            let client = format!("tool:{host}:{platform}");
            let parent = if self.nodes.contains_key(&client) {
                client
            } else {
                format!("host:{host}")
            };
            for item in items {
                let Some(name) = item["id"].as_str() else {
                    continue;
                };
                let id = format!("tool:{host}:{source}:{name}");
                let state = if !time.is_some_and(|t| fresh(at, t)) {
                    "stale"
                } else if item["auth"] == "signed_out" || item["enabled"] == false {
                    "disabled"
                } else if item["callable"] == true || item["reachable"] == true {
                    "connected"
                } else {
                    "detected"
                };
                let n = self.add(&id, title(name), state, Some(name));
                n.surface = Some(surface);
                n.observed_at = time;
                n.evidence.push(source.replace('_', " "));
                if let Some(t) = item["tools"].as_u64() {
                    n.evidence.push(format!("{t} tools"))
                }
                self.link(&parent, &id, "exposes");
            }
        }
    }
}
