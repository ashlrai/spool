//! Private, pool-bound collaboration. Only explicit response commands may
//! dispatch workers. Receiving or reading a message cannot start a model.
pub(crate) mod bus;
mod context;
mod focus;
mod promote;
pub(crate) mod proposal;
mod respond;
mod roster;
mod sources;
mod state;
mod work;
use crate::{
    spec::{Map, Pool, digest, hash},
    store::{now, run_dir},
    topology::Graph,
};
use anyhow::{Context, Result, ensure};
use context::Contribution;
pub(crate) use context::for_leader;
pub(crate) use focus::{Focus, Focused};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use state::{Agent, Memory, Message, Team, edit, key, load, text_ok};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

/// How a refusal begins, and what an agent can do about it that has no terminal. Of all others an
/// assistant only hears that it failed, because they can name a path of this computer.
const REFUSED: [(&str, &str); 13] = [
    (
        "message ID already used",
        "Not sent. This ID belongs to another message. Choose a new one.",
    ),
    (
        "Spool keeps message IDs",
        "Not sent. Spool keeps this ID for itself. Choose another one.",
    ),
    (
        "unknown team member",
        "Not sent. Nobody has this name. spool_team_brief lists all members.",
    ),
    (
        "only the operator writes to this channel",
        "Not sent. Only a person writes to this channel. Send it to `operator` and ask for it.",
    ),
    (
        "invalid handoff",
        "Not sent. A message goes to somebody else, and its text is not empty.",
    ),
    (
        "wrong reply thread",
        "Not sent. `reply_to` has to name a message that this member sent to you.",
    ),
    (
        "team storage limit reached",
        "Not saved. The team has no room for more. A person has to run `spool team prune`.",
    ),
    (
        "memory changed",
        "Not saved. A note has this ID. Read it in spool_team_brief, then pass its `sha256` as `expect`.",
    ),
    (
        "expected memory is missing",
        "Not saved. No note has this ID. Leave out `expect` to begin one.",
    ),
    (
        "expired memory",
        "Not saved. The time of the note with this ID is over. Choose another one.",
    ),
    (
        "only the author or operator",
        "Not saved. Somebody else wrote the note with this ID. Choose another one.",
    ),
    (
        "unknown message",
        "No message has this ID. spool_team_inbox lists yours.",
    ),
    (
        "only the recipient",
        "This message is not for you. spool_team_inbox lists yours.",
    ),
];

/// What the MCP server passes on of an error of this command.
pub(crate) fn told(why: &str) -> Option<&'static str> {
    let row = REFUSED.iter().find(|(begins, _)| why.starts_with(begins));
    row.map(|(_, told)| *told)
}

const OPERATOR: &str = "operator";
const LEADER: &str = "leader";

#[derive(clap::Args)]
pub struct Options {
    /// Pin the pool revision when binding an agent bridge.
    #[arg(long)]
    expect_pool: Option<String>,
    #[command(subcommand)]
    command: Action,
}

#[derive(clap::Subcommand)]
enum Action {
    /// Share a scoped code request and check one proposed change locally.
    Proposal(proposal::Options),
    /// Inspect members, memory metadata and handoff receipts. Omits message text.
    Status,
    /// Restore missed queue links and settled, verified replies offline.
    Recover,
    /// Register the operator, leader and enabled workers. Local only by default.
    Init {
        #[arg(long)]
        share_all: bool,
    },
    /// Change the audience only at the reviewed team revision.
    Sharing {
        #[arg(value_parser=["all","local"])]
        mode: String,
        #[arg(long)]
        revision: u64,
    },
    /// Add one local MCP mailbox at a reviewed team revision. No worker or client starts.
    AddClient {
        #[arg(long)]
        id: String,
        /// Provider label only. The client keeps its provider's local sign-in.
        #[arg(long, default_value = "custom")]
        provider: String,
        #[arg(long)]
        revision: u64,
    },
    /// Read the visible Grok Bot roster on macOS. No chat previews.
    Sync {
        #[arg(long, required = true)]
        grok_bot: bool,
    },
    /// Preview a team export. Use --expect DIGEST to apply those exact records.
    Import {
        path: PathBuf,
        #[arg(long)]
        expect: Option<String>,
    },
    /// Preview selected project instructions such as AGENTS.md and CLAUDE.md.
    Project {
        root: PathBuf,
        #[arg(long)]
        expect: Option<String>,
    },
    /// Retrieve ranked active memories. Offset pages through the complete set.
    Brief {
        #[arg(long)]
        agent: String,
        #[arg(long, default_value = "")]
        query: String,
        #[arg(long, default_value_t = 0)]
        offset: usize,
    },
    /// Store a contribution from JSON stdin {"text":"..."}. Changes require the prior digest.
    Remember {
        #[arg(long)]
        agent: String,
        #[arg(long)]
        id: String,
        #[arg(long)]
        expect: Option<String>,
        #[arg(long)]
        expires_at: Option<u64>,
        #[arg(long,value_parser=["all","local"])]
        audience: Option<String>,
    },
    /// Remove a project memory from future briefs after checking its digest.
    Forget {
        #[arg(long)]
        id: String,
        #[arg(long)]
        expect: String,
    },
    /// Make room in a full mailbox. Shows which done messages can go, and removes them with
    /// the team revision that you have seen. Open ones stay, and what you sent through a
    /// channel, or what a job or a later answer needs.
    Prune {
        /// Only what has been done for so many days.
        #[arg(long, default_value_t = 7, value_parser = clap::value_parser!(u64).range(..=3650))]
        days: u64,
        #[arg(long)]
        revision: Option<u64>,
    },
    /// Read one operator-selected memory or local handoff.
    Read {
        #[arg(long,value_parser=["message","memory"])]
        kind: String,
        #[arg(long)]
        id: String,
    },
    /// Write a local handoff from JSON stdin {"text":"..."}. Retries are idempotent.
    Send {
        #[arg(long)]
        from: String,
        #[arg(long)]
        to: String,
        #[arg(long)]
        id: String,
        #[arg(long)]
        reply_to: Option<String>,
    },
    /// Read up to sixteen unacknowledged handoffs without marking them delivered.
    Inbox {
        #[arg(long)]
        agent: String,
        /// Continue from next_offset in a previous page.
        #[arg(long, default_value_t=0, value_parser=clap::value_parser!(u16).range(0..=2048))]
        offset: u16,
        /// Reject a page if the team changed since the first read.
        #[arg(long,value_parser=clap::value_parser!(u64).range(1..))]
        revision: Option<u64>,
    },
    /// Answer an operator handoff with the recipient's gated worker.
    Respond(respond::Options),
    /// Review a trusted mission for a pending operator handoff. Submit only the pinned preview.
    Promote(promote::Options),
    /// Answer a bounded set of new operator requests with their assigned workers.
    Work(work::Options),
    /// Acknowledge one handoff or a comma-separated list as the recipient.
    Ack {
        #[arg(long)]
        agent: String,
        #[arg(long)]
        id: String,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    text: String,
}

fn message() -> Result<String> {
    let mut buf = vec![];
    io::stdin().take(32769).read_to_end(&mut buf)?;
    ensure!(buf.len() <= 32768, "input too large");
    // Windows PowerShell can put a UTF-8 byte order mark before piped text.
    let body = buf.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&buf);
    let data: Input = crate::transport::object(body).context("expected JSON text on stdin")?;
    ensure!(text_ok(&data.text), "expected 1–4096 bytes of plain text");
    Ok(data.text)
}
fn plain_instructions(root: &Path) -> Result<()> {
    for name in ["AGENTS.md", "CLAUDE.md", "GEMINI.md"] {
        let path = root.join(name);
        if let Ok(metadata) = fs::symlink_metadata(&path) {
            ensure!(
                metadata.is_file() || sources::beside(root, &path),
                "expected plain project instruction files"
            );
        }
    }
    Ok(())
}
fn no_grok_bot_imports(path: &Path) -> Result<()> {
    let data: Value = serde_json::from_slice(&fs::read(path)?)?;
    ensure!(
        data["agents"]
            .as_array()
            .into_iter()
            .flatten()
            .all(|agent| { agent["id"].as_str().is_none_or(|id| !id.starts_with("gb-")) }),
        "team exports cannot create Grok Bot members"
    );
    Ok(())
}
/// Whether a request of this name ever began. What says so outlives its message, because
/// nothing that was paid may begin twice. A second one of that name would never be answered.
fn began_before(pool: &Pool, state: &Path, id: &str) -> Result<bool> {
    let (run, _) = respond::names(&hash(pool)?, id)?;
    let claim = respond::claimed(&state::directory(state, pool, false)?, &run);
    Ok(respond::exists(&claim)? || respond::turn_exists(&run_dir(state, &run)?)?)
}
fn get(pool: &Pool, state: &Path) -> Result<Team> {
    load(pool, state)?.context("initialize the team first with `spool team init`")
}
/// Inside an edit the revision is already advanced, so compare the one before it.
fn reviewed(team: &Team, revision: u64) -> Result<()> {
    ensure!(
        team.revision - 1 == revision,
        "team changed (now revision {}); run `spool team status` to review the current members",
        team.revision - 1
    );
    Ok(())
}

pub fn run(pool: &Pool, state: &Path, opts: Options, path: &Path) -> Result<Value> {
    let scope = hash(pool)?;
    ensure!(
        opts.expect_pool.as_ref().is_none_or(|s| s == &scope),
        "pool changed (now {}); run `spool team status` to review the connected team",
        scope
    );
    match opts.command {
        Action::Proposal(command) => proposal::run(pool, state, path, command),
        Action::Status => Ok(load(pool, state)?.map(|t| t.status()).unwrap_or_else(|| {
            json!({
                "version":1,"enabled":false,"pool_sha256":scope,"revision":0,"share_all":false,
                "agents":[],"memories":[],"messages":[]
            })
        })),
        Action::Recover => respond::recover(pool, state),
        Action::Init { share_all } => edit(pool, state, Some(share_all), |_| Ok(true)),
        Action::Sharing { mode, revision } => {
            let all = mode == "all";
            let told = edit(pool, state, None, |team| {
                reviewed(team, revision)?;
                let updated = team.share_all != all;
                team.share_all = all;
                Ok(updated)
            })?;
            if !all {
                proposal::end_earlier(pool, state)?;
            }
            Ok(told)
        }
        Action::AddClient {
            id,
            provider,
            revision,
        } => edit(pool, state, None, |team| {
            reviewed(team, revision)?;
            ensure!(
                key(&id)
                    && !id.starts_with("gb-")
                    && !team.agents.contains_key(&id)
                    // Disabled workers are not members, but keep their names.
                    && !pool.resources.contains_key(&id),
                "choose a new MCP team member ID"
            );
            ensure!(
                crate::providers::public_id(&provider),
                "invalid provider label"
            );
            // A mailbox is a local recipient. It grants no route to a
            // provider and cannot be selected by the worker scheduler.
            team.agents.insert(
                id.clone(),
                Agent {
                    id,
                    provider,
                    role: "agent".into(),
                    parent: Some(LEADER.into()),
                    worker: None,
                    channel: "mcp".into(),
                },
            );
            Ok(true)
        }),
        Action::Sync { grok_bot: true } => {
            get(pool, state)?;
            let roster = roster::observe()?;
            edit(pool, state, None, |team| roster.merge(team))
        }
        Action::Sync { grok_bot: false } => anyhow::bail!("choose a reader"),
        Action::Import { path, expect } => {
            no_grok_bot_imports(&path)?;
            sources::apply(pool, state, sources::read_export(&path)?, expect)
        }
        Action::Project { root, expect } => {
            plain_instructions(&root)?;
            sources::apply(pool, state, sources::project(&root)?, expect)
        }
        Action::Brief {
            agent,
            query,
            offset,
        } => get(pool, state)?.brief(&agent, &query, offset, now()),
        Action::Remember {
            agent,
            id,
            expect,
            expires_at,
            audience,
        } => {
            let text = message()?;
            edit(pool, state, None, |team| {
                ensure!(
                    audience.is_none_or(|a| team.share_all == (a == "all")),
                    "memory audience changed"
                );
                team.remember(
                    Contribution {
                        id,
                        source: if agent == OPERATOR {
                            "operator"
                        } else {
                            "agent"
                        }
                        .into(),
                        author: agent,
                        text,
                        expect,
                        expires_at,
                    },
                    now(),
                )
            })
        }
        Action::Forget { id, expect } => edit(pool, state, None, |team| {
            let n = team.memories.get(&id).context("unknown memory")?;
            let current = digest(n.text.as_bytes());
            ensure!(
                current == expect,
                "memory changed (now {current}); run `spool team read --kind memory --id {id}` to review it"
            );
            team.memories.remove(&id);
            Ok(true)
        }),
        Action::Prune { days, revision } => {
            let before = now().saturating_sub(days * 24 * 60 * 60);
            let team = get(pool, state)?;
            let Some(revision) = revision else {
                let done = team.done(before);
                return Ok(
                    json!({"version":1,"pool_sha256":scope,"revision":team.revision,
                    "messages":team.messages.len(),"limit":state::MAX_MESSAGES,"can_go":done.len(),"ids":done}),
                );
            };
            let mut gone = 0;
            edit(pool, state, None, |team| {
                ensure!(
                    team.revision == revision.saturating_add(1),
                    "team changed (now {}); run `spool team prune` again",
                    team.revision - 1
                );
                let done = team.done(before);
                team.messages.retain(|id, _| !done.contains(id));
                gone = done.len();
                Ok(gone > 0)
            })?;
            let team = get(pool, state)?;
            Ok(
                json!({"version":1,"pool_sha256":scope,"revision":team.revision,
                "messages":team.messages.len(),"limit":state::MAX_MESSAGES,"removed":gone}),
            )
        }
        Action::Read { kind, id } => {
            let team = get(pool, state)?;
            let (text, relay) = if kind == "memory" {
                (
                    &team.memories.get(&id).context("unknown memory")?.text,
                    None,
                )
            } else {
                let m = team.messages.get(&id).context("unknown handoff")?;
                (&m.text, m.relay.as_ref())
            };
            let mut row =
                json!({"pool_sha256":scope,"id":id,"text":text,"sha256":digest(text.as_bytes())});
            if let Some(relay) = relay {
                row["relay"] = relay.metadata();
            }
            Ok(row)
        }
        Action::Send {
            from,
            to,
            id,
            reply_to,
        } => {
            // Windows ends a line with two signs, and no service has a use for the first.
            let text = message()?.replace("\r\n", "\n");
            edit(pool, state, None, |team| {
                let asks = from == OPERATOR;
                let new = team.send(id.clone(), from, to, reply_to, text, now())?;
                ensure!(
                    !new || !asks || !began_before(pool, state, &id)?,
                    "a request with this ID began before its message was removed, and none \
                     begins twice; choose another ID"
                );
                Ok(new)
            })
        }
        Action::Inbox {
            agent,
            offset,
            revision,
        } => {
            let t = get(pool, state)?;
            ensure!(
                revision.is_none_or(|n| n == t.revision),
                "inbox changed (now revision {}), restart from the first page",
                t.revision
            );
            t.inbox(&agent, offset.into())
        }
        Action::Respond(options) => respond::run(pool, state, options),
        Action::Promote(options) => {
            ensure!(
                opts.expect_pool.is_some(),
                "promotion requires --expect-pool"
            );
            promote::run(pool, state, options)
        }
        Action::Work(options) => work::run(pool, state, options),
        Action::Ack { agent, id } => edit(pool, state, None, |team| {
            let at = now();
            let mut updated = false;
            for one in id.split(',') {
                updated |= team.ack(&agent, one, at)?;
            }
            Ok(updated)
        }),
    }
}

/// Validate a bridge at startup with the same sharing rules as a native call.
pub(crate) fn validate_actor(pool: &Pool, state: &Path, id: &str) -> Result<()> {
    ensure!(key(id) && id != OPERATOR, "select a non-operator team ID");
    let team = get(pool, state)
        .ok()
        .context("initialize a valid team for this pool first")?;
    team.agent(id)?;
    Ok(())
}

/// What waits here for the operator: messages without an answer, the oldest first, proposed
/// changes, and drafts that nobody has read again.
pub(crate) fn mail(pool: &Pool, state: &Path) -> Result<Value> {
    let Some(team) = load(pool, state)? else {
        return Ok(Value::Null);
    };
    let answered: BTreeSet<_> = team
        .messages
        .values()
        .filter(|m| m.from == OPERATOR)
        .filter_map(|m| m.reply_to.as_ref())
        .collect();
    let ordered = team.bus.ordered(&team.messages);
    let waits = |(id, m): &(&String, &Message)| {
        m.to == OPERATOR && m.acknowledged_at.is_none() && !answered.contains(id)
    };
    let message = |(id, m): (_, &Message)| json!({"id":id,"from":m.from,"at":m.at,"text":m.text,"reply":m.reply_to.is_some()});
    let proposed = team
        .proposals
        .iter()
        .filter(|(_, p)| p.event() == "proposal_submitted");
    Ok(json!({
        "messages":ordered.into_iter().filter(waits).map(message).collect::<Vec<_>>(),
        "proposals":proposed.map(|(id, p)| json!({"id":id,"from":p.agent,"at":p.created_at}))
            .collect::<Vec<_>>(),
        "drafts":bus::drafts(&team),
    }))
}

pub(crate) fn sharing(pool: &Pool, state: &Path) -> Result<bool> {
    Ok(load(pool, state)?.is_some_and(|t| t.share_all))
}

/// The computers of the team's members. No SSH leads to a hosted one, so what
/// is known about it is what it said.
pub(crate) fn computers(pool: &Pool, state: &Path) -> Vec<Value> {
    let team = load(pool, state).ok().flatten();
    team.map_or(vec![], |team| bus::devices::inventory(&team, now()))
}

pub(crate) fn attach(pool: &Pool, state: &Path, graph: &mut Graph, at: u64) -> Result<()> {
    let Some(team) = load(pool, state)? else {
        return Ok(());
    };
    team.bus.graph(&team, graph, at);
    let root = "team:project";
    let n = graph.add(root, "Project team", "configured", None);
    n.evidence = vec![
        format!("{} members", team.agents.len()),
        format!(
            "{} active memories",
            team.memories.values().filter(|m| m.active(at)).count()
        ),
        if team.share_all {
            "Shared with team"
        } else {
            "Local only"
        }
        .into(),
    ];
    if let Some(r) = &team.roster {
        let channel = graph.add("channel:grok-bot", "Grok Bot", "observed", Some("grok"));
        channel.observed_at = Some(r.observed_at);
        channel.evidence = vec![
            format!("Sidebar · {}", r.state),
            "Reporting links require confirmation".into(),
        ];
        graph.link("channel:grok-bot", "cloud:grok", "supports_handoff");
    }
    let unread: Vec<_> = team
        .messages
        .values()
        .filter(|m| m.acknowledged_at.is_none())
        .collect();
    for a in team.agents.values() {
        let id = format!("agent:{}", a.id);
        let bot = roster::opaque(&a.id);
        let visible = team.roster.as_ref().filter(|r| r.contains(&a.id));
        let status = if !bot {
            "configured"
        } else if visible.is_some_and(|r| at.checked_sub(r.observed_at).is_some_and(|t| t < 86400))
        {
            "observed"
        } else {
            "stale"
        };
        let label = if bot {
            format!("Grok Bot · {}", &a.id[3..9])
        } else {
            a.id.clone()
        };
        let n = graph.add(&id, &label, status, Some(&a.provider));
        // Workers, the leader and the person are shown as what they are.
        if a.worker.is_none() && !matches!(a.role.as_str(), "human" | "leader") {
            n.surface = Some("agent");
        }
        n.observed_at = visible.map(|r| r.observed_at);
        n.evidence.push(format!("Role · {}", a.role));
        let pending = unread.iter().filter(|m| m.to == a.id).count();
        if a.parent.is_none() && a.role == "agent" {
            n.evidence.push("Reporting link unknown".into())
        }
        if pending > 0 {
            n.evidence.push(format!("{pending} pending handoffs"))
        }
        let channel = format!("channel:{}", a.channel);
        graph.add(&channel, &a.channel, "configured", None);
        graph.link(&id, &channel, "uses");
        graph.link(&id, root, "member_of");
        if let Some(worker) = &a.worker {
            graph.link(&id, &format!("worker:{worker}"), "operates")
        }
        if let Some(parent) = &a.parent {
            graph.link(&id, &format!("agent:{parent}"), "reports_to")
        }
    }
    for m in unread {
        graph.link(
            &format!("agent:{}", m.from),
            &format!("agent:{}", m.to),
            "awaiting_receipt",
        )
    }
    Ok(())
}
