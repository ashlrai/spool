//! Release a single reviewed local body to a named bridge. A missing
//! response is a durable hold. The network cannot authorize a second send.
use super::*;
use crate::spec::unique_map;
mod pages;
pub(super) use pages::receive_page;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Route {
    pub transport: String,
    workspace: String,
    target: String,
    pub checked_at: Option<u64>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Delivery {
    pub agent: String,
    pub transport: String,
    digest: String,
    pub submitted: u64,
    pub delivered: Option<u64>,
    external_id: Option<String>,
    #[serde(default, deserialize_with = "unique_map")]
    received: Map<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scan: Option<pages::Scan>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Destination {
    transport: String,
    workspace: String,
    target: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Observation {
    transport: String,
    workspace: String,
    target: String,
    external_id: String,
    thread: Option<String>,
    text: String,
}

pub(super) fn slack(id: &str, accepted: &[u8]) -> bool {
    (8..=24).contains(&id.len())
        && accepted.contains(&id.as_bytes()[0])
        && id
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

pub(super) fn remote_id(transport: &str, id: &str) -> bool {
    if transport == "slack" {
        id.split_once('.').is_some_and(|(s, n)| {
            (10..=12).contains(&s.len())
                && n.len() == 6
                && !s.starts_with('0')
                && s.bytes().chain(n.bytes()).all(|b| b.is_ascii_digit())
        })
    } else {
        key(id)
    }
}

impl Route {
    pub fn valid(&self, profile: &Agent) -> bool {
        match self.transport.as_str() {
            "slack" => slack(&self.workspace, b"T") && slack(&self.target, b"CG"),
            "imessage" => {
                profile.channel == "imessage" && self.workspace == "local" && key(&self.target)
            }
            "dot" | "duet" | "grok-bot" | "mcp" => key(&self.workspace) && key(&self.target),
            _ => false,
        }
    }
    fn binding(&self, team: &Team, id: &str, msg: &Message) -> Result<String> {
        ensure!(msg.relay.is_none(), "a local relay cannot be posted");
        let digest = hash(&(
            "bus-send-v1",
            &team.pool_sha256,
            id,
            &msg.from,
            &msg.to,
            msg.at,
            &msg.text,
            &self.transport,
            &self.workspace,
            &self.target,
        ))?;
        if let Some(parent) = thread_parent(team, msg)? {
            // Bind a separate operator approval to the inbound message,
            // the original delivery and the remote thread. Old root receipts
            // retain their digest across upgrades.
            return hash(&(
                "bus-reply-v1",
                digest,
                &msg.reply_to,
                parent.local,
                parent.remote,
            ));
        }
        Ok(digest)
    }
    pub fn status(&self, at: u64) -> &'static str {
        match self.checked_at {
            None => "configured",
            Some(t) if at.checked_sub(t).is_some_and(|v| v < 86_400) => "verified",
            _ => "stale",
        }
    }
}

// Only a reply observed through this exact route can supply a thread.
// A locally authored message or pasted Slack timestamp is insufficient.
pub(super) struct Parent<'a> {
    pub local: &'a str,
    pub(super) remote: &'a str,
}

pub(super) fn thread_parent<'a>(team: &'a Team, msg: &Message) -> Result<Option<Parent<'a>>> {
    let Some(parent) = msg.reply_to.as_deref() else {
        return Ok(None);
    };
    let (inbound, thread) = confirmed_inbound(team, parent)?;
    ensure!(inbound.from == msg.to, "reply destination changed");
    Ok(Some(thread))
}

pub(super) fn confirmed_inbound<'a>(
    team: &'a Team,
    parent: &str,
) -> Result<(&'a Message, Parent<'a>)> {
    let inbound = team
        .messages
        .get(parent)
        .context("missing inbound message")?;
    let root = inbound
        .reply_to
        .as_deref()
        .context("reply needs an external thread")?;
    let original = team
        .bus
        .deliveries
        .get(root)
        .context("no original delivery")?;
    ensure!(
        original.transport == "slack"
            && original.agent == inbound.from
            && inbound.to == OPERATOR
            && team
                .messages
                .get(root)
                .is_some_and(|m| m.reply_to.is_none())
            && original
                .received
                .iter()
                .any(|(remote, local)| local == parent
                    && inbound_id(&original.digest, remote).is_ok_and(|id| id == parent)),
        "only a received Slack reply can select a thread"
    );
    Ok((
        inbound,
        Parent {
            local: root,
            remote: original
                .external_id
                .as_deref()
                .context("thread has no receipt")?,
        },
    ))
}

fn inbound_id(digest: &str, remote: &str) -> Result<String> {
    Ok(format!(
        "inbound-{}",
        &hash(&("incoming-v1", digest, remote))?[..48]
    ))
}

impl Bus {
    // A profile may speak on several channels. Attribute each inbound
    // message to its actual pinned receipt without exposing service IDs.
    pub(in crate::team) fn received_via(&self) -> std::collections::BTreeMap<&str, &str> {
        let mut routes = std::collections::BTreeMap::new();
        for d in self.deliveries.values() {
            for (remote, local) in &d.received {
                if inbound_id(&d.digest, remote).is_ok_and(|id| id == *local) {
                    routes.insert(local.as_str(), d.transport.as_str());
                }
            }
        }
        routes
    }
}

impl Delivery {
    pub fn reply_count(&self) -> usize {
        self.received.len()
    }
    // Service timestamps stay private. The local receive second alone cannot
    // order a page where every message arrived in one commit.
    pub(super) fn reply_order(&self) -> impl Iterator<Item = (&str, (u64, u32))> {
        self.received.iter().filter_map(|(remote, local)| {
            if self.transport != "slack" {
                return None;
            }
            Some((local.as_str(), stamp(remote).ok()?))
        })
    }
    pub fn valid(&self, id: &str, t: &Team) -> bool {
        t.messages.get(id).is_some_and(|m| {
            m.from == OPERATOR
                && m.to == self.agent
                && self.submitted >= m.at
                && t.bus.routes.get(&self.agent).is_some_and(|r| {
                    r.transport == self.transport
                        && r.binding(t, id, m).is_ok_and(|v| v == self.digest)
                })
        }) && self.valid_scan(id, t)
            && match (&self.external_id, self.delivered) {
                (Some(remote), Some(at)) => {
                    at >= self.submitted && remote_id(&self.transport, remote)
                }
                (None, None) => self.received.is_empty(),
                _ => false,
            }
            && self.received.iter().all(|(remote, local)| {
                remote_id(&self.transport, remote)
                    && t.messages.get(local).is_some_and(|m| {
                        m.from == self.agent
                            && m.to == OPERATOR
                            && m.reply_to.as_deref() == Some(id)
                    })
            })
    }
}

pub(super) fn bind(pool: &Pool, state: &Path, agent: String, d: Destination) -> Result<Value> {
    let route = Route {
        transport: d.transport,
        workspace: d.workspace,
        target: d.target,
        checked_at: None,
    };
    edit(pool, state, None, |team| {
        let member = team.agents.get(&agent).context("unknown destination")?;
        ensure!(
            member.worker.is_none()
                && !matches!(agent.as_str(), OPERATOR | LEADER)
                && route.valid(member),
            "invalid channel route"
        );
        if let Some(old) = team.bus.routes.get(&agent) {
            ensure!(
                old.transport == route.transport
                    && old.workspace == route.workspace
                    && old.target == route.target,
                "channel already pinned, connect a distinct agent"
            );
            return Ok(false);
        }
        team.bus.routes.insert(agent, route);
        Ok(true)
    })?;
    super::status(pool, state)
}

fn reviewed<'a>(team: &'a Team, id: &str) -> Result<(&'a Message, &'a Route, String)> {
    let m = team.messages.get(id).context("unknown message")?;
    ensure!(
        team.share_all && m.from == OPERATOR && m.acknowledged_at.is_none(),
        "select an unacknowledged operator message to an external agent"
    );
    let route = team
        .bus
        .routes
        .get(&m.to)
        .context("bind an external route for this agent")?;
    ensure!(
        !team.bus.deliveries.contains_key(id),
        "message already submitted, check its receipt"
    );
    Ok((m, route, route.binding(team, id, m)?))
}
fn packet(team: &Team, id: &str, m: &Message, r: &Route, sha: &str) -> Result<Value> {
    // The body and raw destination appear only on this explicit local bridge.
    let mut row = json!({"version":1,"pool_sha256":team.pool_sha256,"id":id,"agent":m.to,"transport":r.transport,
        "workspace":r.workspace,"target":r.target,"text":m.text,"expect":sha});
    if let Some(parent) = thread_parent(team, m)? {
        row["thread"] = json!(parent.remote);
        row["thread_root"] = json!(parent.local);
    }
    Ok(row)
}

pub(super) fn preview(pool: &Pool, state: &Path, id: String) -> Result<Value> {
    let team = get(pool, state)?;
    let (m, r, sha) = reviewed(&team, &id)?;
    packet(&team, &id, m, r, &sha)
}
pub(super) fn claim(pool: &Pool, state: &Path, id: String, expect: String) -> Result<Value> {
    let mut out = Value::Null;
    edit(pool, state, None, |team| {
        let (m, r, sha) = reviewed(team, &id)?;
        ensure!(sha == expect, "body or destination changed");
        out = packet(team, &id, m, r, &sha)?;
        let row = Delivery {
            agent: m.to.clone(),
            transport: r.transport.clone(),
            digest: sha,
            submitted: now(),
            delivered: None,
            external_id: None,
            received: Map::new(),
            scan: None,
        };
        team.bus.deliveries.insert(id, row);
        Ok(true)
    })?;
    Ok(out)
}

pub(super) fn observe(
    pool: &Pool,
    state: &Path,
    id: String,
    expect: String,
    data: Observation,
    inbound: bool,
) -> Result<Value> {
    let mut out = Value::Null;
    edit(pool, state, None, |t| {
        let applied = apply(t, &id, &expect, data, inbound, now())?;
        out = json!({"version":1,"pool_sha256":t.pool_sha256,"id":applied.id,
            "state":if applied.incoming {"received"} else {"delivered"}});
        Ok(applied.changed)
    })?;
    Ok(out)
}

// Keep the integer and microsecond components separate. A float can
// collapse two adjacent service IDs into the same pagination boundary.
fn stamp(id: &str) -> Result<(u64, u32)> {
    ensure!(remote_id("slack", id), "invalid Slack timestamp");
    let (s, f) = id.split_once('.').context("invalid Slack timestamp")?;
    Ok((s.parse()?, f.parse()?))
}

struct Applied {
    id: String,
    incoming: bool,
    changed: bool,
}

// A single bridge observation and each row in a page use exactly the same
// route checks, duplicate rules and outgoing-echo recognition.
fn apply(
    t: &mut Team,
    id: &str,
    expect: &str,
    data: Observation,
    inbound: bool,
    at: u64,
) -> Result<Applied> {
    let m = t.messages.get(id).context("unknown message")?;
    let target_thread = thread_parent(t, m)?.map(|r| r.remote.to_owned());
    if inbound {
        ensure!(
            target_thread.is_none(),
            "read replies from the original delivery"
        );
        // A thread read includes our own responses. A known response
        // remains one outbound delivery, never a new inbound message.
        if let Some(sent) = own_response(t, id, expect, &data)? {
            return Ok(Applied {
                id: sent,
                incoming: false,
                changed: false,
            });
        }
    }
    ensure!(
        !t.bus.deliveries.iter().any(|(key, d)| key != id
            && (d.external_id.as_ref() == Some(&data.external_id)
                || d.received.contains_key(&data.external_id))
            && t.bus
                .routes
                .get(&d.agent)
                .is_some_and(|r| r.transport == data.transport
                    && r.workspace == data.workspace
                    && r.target == data.target)),
        "service message already bound to another delivery"
    );
    let route = t.bus.routes.get_mut(&m.to).context("missing route")?;
    let d = t
        .bus
        .deliveries
        .get_mut(id)
        .context("no submitted delivery")?;
    ensure!(
        d.digest == expect
            && route.transport == data.transport
            && route.workspace == data.workspace
            && route.target == data.target
            && remote_id(&d.transport, &data.external_id),
        "receipt does not match the pinned route"
    );
    if d.transport == "slack" {
        let sent = stamp(&data.external_id)?;
        ensure!(
            sent.0 >= d.submitted && sent.0 <= at.saturating_add(30),
            "service receipt outside this submission"
        );
        if inbound {
            ensure!(
                sent > stamp(d.external_id.as_deref().context("waiting for delivery")?)?,
                "reply must follow the root"
            );
        } else if let Some(root) = &target_thread {
            ensure!(sent > stamp(root)?, "thread response precedes its root");
        }
    }
    let local_id;
    if inbound {
        ensure!(
            t.share_all
                && d.external_id.is_some()
                && data.thread == d.external_id
                && data.thread.as_ref() != Some(&data.external_id)
                && text_ok(&data.text),
            "only a reply in the delivered thread can enter this mailbox"
        );
        if let Some(old) = d.received.get(&data.external_id) {
            ensure!(t.messages[old].text == data.text, "reply changed");
            return Ok(Applied {
                id: old.clone(),
                incoming: true,
                changed: false,
            });
        }
        local_id = inbound_id(&d.digest, &data.external_id)?;
        ensure!(
            !t.messages.contains_key(&local_id),
            "incoming identity conflict"
        );
        let msg = Message {
            from: m.to.clone(),
            to: OPERATOR.into(),
            at,
            acknowledged_at: None,
            reply_to: Some(id.to_owned()),
            text: data.text,
            receipt: None,
            relay: None,
        };
        d.received.insert(data.external_id, local_id.clone());
        t.messages.insert(local_id.clone(), msg);
    } else {
        ensure!(
            data.thread == target_thread && data.text == m.text,
            "published message did not match"
        );
        if let Some(known) = &d.external_id {
            ensure!(known == &data.external_id, "conflicting service receipt");
            return Ok(Applied {
                id: id.to_owned(),
                incoming: false,
                changed: false,
            });
        }
        local_id = id.to_owned();
        d.delivered = Some(at);
        d.external_id = Some(data.external_id);
    }
    route.checked_at = Some(at);
    Ok(Applied {
        id: local_id,
        incoming: inbound,
        changed: true,
    })
}

fn own_response(t: &Team, root: &str, expect: &str, data: &Observation) -> Result<Option<String>> {
    let delivery = t.bus.deliveries.get(root).context("unknown delivery")?;
    if delivery.transport != "slack" {
        return Ok(None);
    }
    let route = &t.bus.routes[&delivery.agent];
    ensure!(
        t.share_all
            && delivery.digest == expect
            && data.transport == "slack"
            && data.target == route.target
            && data.workspace == route.workspace
            && data.thread.is_some()
            && data.thread == delivery.external_id,
        "unverified reply route"
    );
    for (id, sent) in &t.bus.deliveries {
        if sent.agent != delivery.agent || id == root {
            continue;
        }
        let known = sent.external_id.as_ref() == Some(&data.external_id);
        let msg = &t.messages[id];
        if (known || (sent.external_id.is_none() && msg.text == data.text))
            && thread_parent(t, msg)?.is_some_and(|p| p.local == root)
        {
            ensure!(known, "reconcile the pending thread response first");
            ensure!(msg.text == data.text, "thread response changed");
            return Ok(Some(id.clone()));
        }
    }
    Ok(None)
}

pub(super) fn thread(pool: &Pool, state: &Path, id: &str) -> Result<Value> {
    let team = get(pool, state)?;
    let d = team.bus.deliveries.get(id).context("unknown delivery")?;
    ensure!(
        team.messages[id].reply_to.is_none(),
        "select the original thread"
    );
    let route = &team.bus.routes[&d.agent];
    let remote = d.external_id.as_ref().context("delivery not confirmed")?;
    ensure!(team.share_all, "team sharing disabled");
    let mut packet = json!({"version":1,"pool_sha256":team.pool_sha256,"id":id,"agent":d.agent,
        "transport":d.transport,"workspace":route.workspace,"target":route.target,
        "external_id":remote,"expect":d.digest});
    if d.transport == "slack" {
        packet["after"] = json!(d.position());
        packet["page_sha256"] = json!(d.page_key()?);
    }
    Ok(packet)
}

pub(super) fn pending(pool: &Pool, state: &Path, id: &str) -> Result<Value> {
    let team = get(pool, state)?;
    let d = team.bus.deliveries.get(id).context("unknown delivery")?;
    ensure!(
        d.external_id.is_none() && team.share_all,
        "no unresolved delivery"
    );
    let mut row = packet(
        &team,
        id,
        &team.messages[id],
        &team.bus.routes[&d.agent],
        &d.digest,
    )?;
    row["submitted"] = json!(d.submitted);
    Ok(row)
}
