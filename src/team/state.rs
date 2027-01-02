//! The team belongs to one exact pool and the OS user that owns the pool.
//! Agent IDs are routing lanes. They are never network credentials.
use super::*;
use crate::{
    integrations,
    spec::{read, unique_map},
    store::{lock_within, save},
};
use std::{fs, path::PathBuf};

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Agent {
    pub id: String,
    pub role: String,
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    pub channel: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Memory {
    pub author: String,
    pub source: String,
    // Local-only ownership marker for chunks of a reviewed project import.
    // Omitted on manually authored memories and all exported metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub revision: u64,
    pub updated_at: u64,
    pub expires_at: Option<u64>,
    pub text: String,
}
impl Memory {
    pub fn active(&self, at: u64) -> bool {
        self.expires_at.is_none_or(|t| t > at)
    }
    pub fn metadata(&self, id: &str) -> Value {
        let mut result = json!({"id":id,"author":self.author,"source":self.source,"revision":self.revision,
            "updated_at":self.updated_at,"bytes":self.text.len(),"sha256":digest(self.text.as_bytes())});
        if let Some(end) = self.expires_at {
            result["expires_at"] = json!(end)
        }
        result
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Message {
    pub from: String,
    pub to: String,
    pub at: u64,
    pub acknowledged_at: Option<u64>,
    pub reply_to: Option<String>,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<respond::Receipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<bus::relay::Relay>,
}
impl Message {
    pub(super) fn is_operator_request(&self) -> bool {
        self.from == OPERATOR
            && self.receipt.is_none()
            && self.reply_to.is_none()
            && self.relay.is_none()
    }

    pub fn metadata(&self, id: &str) -> Value {
        let mut v = json!({"id":id,"from":self.from,"to":self.to,"at":self.at});
        if let Some(r) = &self.receipt {
            v["receipt"] = json!(r)
        }
        if let Some(t) = self.acknowledged_at {
            v["acknowledged_at"] = json!(t)
        }
        if let Some(reply) = &self.reply_to {
            v["reply_to"] = json!(reply)
        }
        if let Some(relay) = &self.relay {
            v["relay"] = relay.metadata()
        }
        v
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Team {
    version: u8,
    pub pool_sha256: String,
    pub revision: u64,
    pub share_all: bool,
    #[serde(deserialize_with = "unique_map")]
    pub agents: Map<Agent>,
    #[serde(deserialize_with = "unique_map")]
    pub memories: Map<Memory>,
    #[serde(deserialize_with = "unique_map")]
    pub messages: Map<Message>,
    #[serde(
        default,
        deserialize_with = "unique_map",
        skip_serializing_if = "Map::is_empty"
    )]
    pub promoted: Map<String>,
    #[serde(
        default,
        deserialize_with = "unique_map",
        skip_serializing_if = "Map::is_empty"
    )]
    pub proposals: Map<proposal::Record>,
    pub roster: Option<roster::Roster>,
    #[serde(default)]
    pub bus: bus::Bus,
}

pub(super) fn key(name: &str) -> bool {
    name.len() <= 64
        && name
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
}

// Bidirectional overrides can show a reviewer another order than a worker reads.
// Checked on new text only, so a mailbox saved earlier still loads.
pub(super) fn reorders(text: &str) -> bool {
    text.chars()
        .any(|c| matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
}

pub(super) fn text_ok(text: &str) -> bool {
    !text.trim().is_empty()
        && text.len() <= 4096
        && text
            .chars()
            .all(|c| matches!(c, '\n' | '\r' | '\t') || !c.is_control())
}

impl Team {
    fn new(pool: &Pool, share_all: bool) -> Result<Self> {
        let mut agents = Map::new();
        let mut add = |id: &str,
                       role: &str,
                       provider: &str,
                       parent: Option<&str>,
                       worker: Option<&str>,
                       channel: &str| {
            let agent = Agent {
                id: id.into(),
                role: role.into(),
                provider: provider.into(),
                parent: parent.map(String::from),
                worker: worker.map(String::from),
                channel: channel.into(),
            };
            agents.insert(id.into(), agent);
        };
        add(OPERATOR, "human", "spool", None, None, "desktop");
        add(LEADER, "leader", "spool", None, None, "leader");
        for (name, r) in &pool.resources {
            if r.disabled {
                continue;
            }
            let (kind, provider) = integrations::adapter(r, &pool.groups[&r.group].billing);
            let id = if key(name)
                && !matches!(name.as_str(), OPERATOR | LEADER)
                && !name.starts_with("gb-")
                && !name.starts_with("w-")
            {
                name.clone()
            } else {
                format!("w-{}", &digest(name.as_bytes())[..32])
            };
            add(
                &id,
                "worker",
                provider.unwrap_or("custom"),
                Some(LEADER),
                Some(name),
                kind,
            );
        }
        Ok(Self {
            version: 1,
            pool_sha256: hash(pool)?,
            revision: 0,
            share_all,
            agents,
            memories: Map::new(),
            messages: Map::new(),
            promoted: Map::new(),
            proposals: Map::new(),
            roster: None,
            bus: bus::Bus::default(),
        })
    }

    pub fn agent(&self, id: &str) -> Result<&Agent> {
        let row = self.agents.get(id).context("unknown team member")?;
        ensure!(self.share_all || id == OPERATOR, "team is local only");
        Ok(row)
    }
    pub fn profiles(&self) -> Vec<Value> {
        let mut counts = Map::<usize>::new();
        for msg in self
            .messages
            .values()
            .filter(|m| m.acknowledged_at.is_none())
        {
            *counts.entry(msg.to.clone()).or_default() += 1;
        }
        self.agents
            .values()
            .map(|a| {
                let mut row = json!(a);
                row["reporting"] = json!(if a.parent.is_some() {
                    "configured"
                } else if matches!(a.id.as_str(), LEADER | OPERATOR) {
                    "root"
                } else {
                    "unknown"
                });
                row["pending"] = json!(counts.get(&a.id).copied().unwrap_or_default());
                row
            })
            .collect()
    }
    pub fn status(&self) -> Value {
        let mut notes: Vec<_> = self.memories.iter().map(|(id, n)| n.metadata(id)).collect();
        notes.sort_by_key(|n| std::cmp::Reverse(n["revision"].as_u64()));
        let origins = self.bus.received_via();
        let messages: Vec<_> = self
            .bus
            .ordered(&self.messages)
            .into_iter()
            .rev()
            .map(|(id, m)| {
                let mut row = m.metadata(id);
                if let Some(via) = origins.get(id.as_str()) {
                    row["transport"] = json!(via);
                }
                if self.bus.outgoing(id) {
                    row["outbound"] = json!(true);
                }
                if let Some(job) = self.promoted.get(id) {
                    row["job"] = json!(job);
                }
                row
            })
            .collect();
        let mut report = json!({"version":1,"pool_sha256":self.pool_sha256,"enabled":true,"share_all":self.share_all,
            "revision":self.revision,"bus_head":self.bus.head,"agents":self.profiles(),"memories":notes,"messages":messages});
        if let Some(r) = &self.roster {
            report["roster"] = r.metadata()
        }
        report
    }

    pub fn validate(&self, pool: &Pool) -> Result<()> {
        ensure!(
            self.version == 1
                && self.pool_sha256 == hash(pool)?
                && self.revision > 0
                && self.agents.len() <= 512
                && self.memories.len() <= 512
                && self.messages.len() <= MAX_MESSAGES
                && self.agents.get(OPERATOR).is_some_and(|a| a.role == "human"
                    && a.channel == "desktop"
                    && a.parent.is_none())
                && self.agents.get(LEADER).is_some_and(|a| a.role == "leader"
                    && a.channel == "leader"
                    && a.parent.is_none()),
            "invalid team scope or size"
        );
        self.bus.validate(pool, self)?;
        proposal::validate(self)?;
        if let Some(roster) = &self.roster {
            roster.validate()?
        }
        for (id, a) in &self.agents {
            let special = matches!(id.as_str(), OPERATOR | LEADER);
            ensure!(
                id == &a.id
                    && key(id)
                    && crate::providers::public_id(&a.provider)
                    && (special
                        || matches!(
                            a.role.as_str(),
                            "orchestrator" | "worker" | "reviewer" | "agent" | "observer"
                        ))
                    && matches!(
                        a.channel.as_str(),
                        "worker"
                            | "local_api"
                            | "api"
                            | "cli"
                            | "external"
                            | "mcp"
                            | "grok-bot"
                            | "imessage"
                            | "slack"
                            | "desktop"
                            | "leader"
                            | "local"
                            | "browser"
                    )
                    && a.worker
                        .as_ref()
                        .is_none_or(|w| pool.resources.get(w).is_some_and(|r| !r.disabled))
                    && (!id.starts_with("gb-")
                        || (a.provider == "grok" && a.channel == "grok-bot" && roster::opaque(id)))
                    && (a.parent.is_some() || special || a.role == "agent"),
                "invalid team member"
            );
            let mut parent = a.parent.as_ref();
            for depth in 0..=16 {
                let Some(next) = parent else { break };
                let p = self.agents.get(next).context("unknown agent parent")?;
                ensure!(
                    depth < 16
                        && next != id
                        && matches!(p.role.as_str(), "leader" | "orchestrator"),
                    "invalid reporting hierarchy"
                );
                parent = p.parent.as_ref();
            }
        }
        for (id, n) in &self.memories {
            ensure!(
                key(id)
                    && self.agents.contains_key(&n.author)
                    && key(&n.source)
                    && n.updated_at > 0
                    && n.project.as_ref().is_none_or(|key| n.author == OPERATOR
                        && key.len() == 64
                        && key.bytes().all(|b| b.is_ascii_hexdigit()))
                    && (1..=self.revision).contains(&n.revision)
                    && text_ok(&n.text)
                    && n.expires_at.is_none_or(|t| t > n.updated_at),
                "invalid project memory"
            );
        }
        for (id, job) in &self.promoted {
            ensure!(
                *job == promote::job_id(&self.pool_sha256, id)
                    && self
                        .messages
                        .get(id)
                        .is_some_and(|m| m.is_operator_request() && m.acknowledged_at.is_some()),
                "invalid promoted handoff"
            );
        }
        for (id, m) in &self.messages {
            ensure!(
                key(id)
                    && m.from != m.to
                    && self.agents.contains_key(&m.from)
                    && self.agents.contains_key(&m.to)
                    && m.at > 0
                    && m.acknowledged_at.is_none_or(|t| t >= m.at)
                    && m.relay
                        .as_ref()
                        .map_or_else(|| !bus::relay::reserved(id), |r| r.valid(self, id, m))
                    && (if let Some(verified) = &m.receipt {
                        verified.valid(id, m, pool)
                    } else {
                        !id.starts_with("reply-") && text_ok(&m.text)
                    })
                    && m.reply_to.as_ref().is_none_or(|r| r != id
                        && self
                            .messages
                            .get(r)
                            .is_some_and(|p| p.from == m.to && p.to == m.from && m.at >= p.at)),
                "invalid handoff"
            );
        }
        Ok(())
    }
}

/// The pool of a team lies beside it. So a proposal that somebody still works on can go on after
/// an edit of the pool, which begins another team.
const POOL: &str = "pool.json";
const MAX_STATE: u64 = 16 * 1024 * 1024;
pub(super) const MAX_MESSAGES: usize = 2048;
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(5);

#[derive(Debug)]
pub(super) struct MailboxFull;
impl std::fmt::Display for MailboxFull {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "team storage limit reached (2,048 messages or 16 MiB), no changes saved; \
             run `spool team prune` to see which done messages can go",
        )
    }
}
impl std::error::Error for MailboxFull {}
pub(super) fn directory(state: &Path, pool: &Pool, create: bool) -> Result<PathBuf> {
    let mut path = state.to_path_buf();
    for piece in ["", "team", &hash(pool)?] {
        if !piece.is_empty() {
            path.push(piece)
        }
        if create {
            let builder = fs::DirBuilder::new();
            #[cfg(unix)]
            let builder = {
                use std::os::unix::fs::DirBuilderExt;
                let mut builder = builder;
                builder.mode(0o700);
                builder
            };
            if let Err(e) = builder.create(&path)
                && e.kind() != std::io::ErrorKind::AlreadyExists
            {
                return Err(e.into());
            }
        }
        match path.symlink_metadata() {
            Ok(md) => ensure!(md.is_dir(), "team state must be a plain directory"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !create => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(path)
}
pub(super) fn load(pool: &Pool, state: &Path) -> Result<Option<Team>> {
    let file = directory(state, pool, false)?.join("state.json");
    let meta = match file.symlink_metadata() {
        Ok(md) => md,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let wrong = || format!("invalid team state in {}", file.display());
    ensure!(meta.is_file() && meta.len() <= MAX_STATE, wrong());
    // What stands there is private, so nothing of it is told.
    let team: Team = serde_json::from_slice(&fs::read(&file)?)
        .ok()
        .context("it is damaged, or from a newer Spool")
        .with_context(wrong)?;
    team.validate(pool).with_context(wrong)?;
    Ok(Some(team))
}

/// Where the teams of other pools are.
fn others(pool: &Pool, state: &Path) -> Result<Vec<PathBuf>> {
    let scope = hash(pool)?;
    let all = fs::read_dir(state.join("team")).into_iter().flatten();
    let all = all.flatten().filter(|dir| dir.file_name() != *scope);
    Ok(all.map(|dir| dir.path()).collect())
}

/// The teams from before an edit of the pool, each with that pool. The last one comes first.
pub(super) fn earlier(pool: &Pool, state: &Path) -> Result<Vec<(Pool, Team)>> {
    let mut all = vec![];
    for dir in others(pool, state)? {
        // One that cannot be read must not stand in the way of the others.
        if let Ok(old) = read::<Pool>(&dir.join(POOL))
            && dir.ends_with(hash(&old)?)
            && let Ok(Some(team)) = load(&old, state)
        {
            all.push((crate::store::saved(&dir.join("state.json")), old, team));
        }
    }
    all.sort_by_key(|(at, ..)| std::cmp::Reverse(*at));
    Ok(all.into_iter().map(|(_, old, team)| (old, team)).collect())
}

/// Whether one of them came from a Spool that did not keep its pool.
pub(super) fn without_pool(pool: &Pool, state: &Path) -> Result<bool> {
    let lost = |dir: &PathBuf| dir.join("state.json").is_file() && !dir.join(POOL).is_file();
    Ok(others(pool, state)?.iter().any(lost))
}

pub(super) fn edit(
    pool: &Pool,
    state: &Path,
    init: Option<bool>,
    f: impl FnOnce(&mut Team) -> Result<bool>,
) -> Result<Value> {
    edit_checked(pool, state, init, f, || Ok(()))
}

// An external publication must see an admissible mailbox update before the
// acknowledgment is persisted. Only promotion uses the commit hook.
pub(super) fn edit_checked(
    pool: &Pool,
    state: &Path,
    init: Option<bool>,
    f: impl FnOnce(&mut Team) -> Result<bool>,
    commit: impl FnOnce() -> Result<()>,
) -> Result<Value> {
    let root = directory(state, pool, true)?;
    let path = root.join("team.lock");
    if let Ok(md) = path.symlink_metadata() {
        ensure!(md.is_file(), "invalid team lock")
    }
    // One of the others who write here takes some milliseconds. The end of a paid check or an
    // answer cannot be told a second time.
    let _guard = lock_within(&path, PATIENCE)?;
    let mut team = match (load(pool, state)?, init) {
        (None, None) => anyhow::bail!("initialize the team first"),
        (None, Some(share)) => Team::new(pool, share)?,
        (Some(t), Some(share)) => {
            ensure!(
                share == t.share_all,
                "team already initialized with different sharing"
            );
            return Ok(t.status());
        }
        (Some(t), None) => t,
    };
    let before = bus::Before::new(&team)?;
    let previous = team.revision;
    team.revision = team
        .revision
        .checked_add(1)
        .context("team revision overflow")?;
    let changed = f(&mut team)?;
    if changed {
        proposal::revoke_changed(&mut team)?;
        ensure!(team.messages.len() <= MAX_MESSAGES, MailboxFull);
        before.record(&mut team)?;
        team.validate(pool)?;
        ensure!(
            serde_json::to_vec_pretty(&team)?.len() as u64 <= MAX_STATE,
            MailboxFull
        );
    } else {
        team.revision = previous;
    }
    commit()?;
    if changed {
        if !root.join(POOL).exists() {
            save(&root.join(POOL), pool)?;
        }
        save(&root.join("state.json"), &team)?;
    }
    Ok(team.status())
}
