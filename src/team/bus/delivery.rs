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
    // Only the built-in Slack bridge supplies the sender at claim time.
    // Older and manual receipts remain readable without asserting an identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sender_sha256: Option<String>,
    // Service time and local submission time use different clocks. Older
    // claims keep the original, strict local submission bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    service_time: Option<u64>,
    pub delivered: Option<u64>,
    external_id: Option<String>,
    #[serde(default, deserialize_with = "unique_map")]
    received: Map<String>,
    // When an answer that was read before came back with another text.
    #[serde(
        default,
        deserialize_with = "unique_map",
        skip_serializing_if = "Map::is_empty"
    )]
    corrected: Map<u64>,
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
    sender_sha256: Option<String>,
}

pub(super) fn digest_ok(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn valid_sender(transport: &str, sender: Option<&str>) -> bool {
    sender.is_none_or(|s| transport == "slack" && digest_ok(s))
}

fn valid_time(service: Option<u64>, submitted: u64, sender_bound: bool) -> bool {
    service.is_none_or(|time| sender_bound && time.abs_diff(submitted) <= 5)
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
    fn matches(&self, d: &Observation) -> bool {
        self.transport == d.transport && self.workspace == d.workspace && self.target == d.target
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
    pub(super) transport: &'a str,
    // The originating inbound message was observed before any response to it.
    // Slack's IDs are times. Compare those, never a remote clock to a local one.
    inbound: &'a str,
}

pub(super) fn thread_parent<'a>(team: &'a Team, msg: &Message) -> Result<Option<Parent<'a>>> {
    let Some(parent) = msg.reply_to.as_deref() else {
        return Ok(None);
    };
    let (inbound, thread) = confirmed_inbound(team, parent)?;
    ensure!(inbound.from == msg.to, "reply destination changed");
    Ok(Some(thread))
}

/// Nobody reads the mailbox of a Slack channel here. What can never be posted there would lie
/// in it for good, so its writer hears that at once. Members on other ways can read theirs.
pub(in crate::team) fn can_go_out(team: &Team, msg: &Message) -> Result<()> {
    let route = team.bus.routes.get(&msg.to);
    if route.is_none_or(|r| r.transport != "slack") {
        return Ok(());
    }
    ensure!(
        msg.from == OPERATOR,
        "only the operator writes to this channel, so send it to operator"
    );
    thread_parent(team, msg).map(drop).context(
        "this answer has no thread in Slack to go to; write it as a new message, without --reply-to",
    )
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
        original.agent == inbound.from
            && inbound.to == OPERATOR
            && team
                .messages
                .get(root)
                .is_some_and(|m| m.reply_to.is_none()),
        "only a received reply can select a thread"
    );
    let (observed, _) = original
        .received
        .iter()
        .find(|(remote, local)| {
            *local == parent && inbound_id(&original.digest, remote).is_ok_and(|id| id == parent)
        })
        .context("only a received reply can select a thread")?;
    Ok((
        inbound,
        Parent {
            local: root,
            transport: &original.transport,
            inbound: observed,
            remote: original
                .external_id
                .as_deref()
                .context("thread has no receipt")?,
        },
    ))
}

fn without_bidi_controls(text: &str) -> bool {
    !text.chars().any(|c| {
        matches!(
            c as u32,
            0x061c | 0x200e..=0x200f | 0x202a..=0x202e | 0x2066..=0x2069
        )
    })
}

fn inbound_id(digest: &str, remote: &str) -> Result<String> {
    Ok(format!(
        "inbound-{}",
        &hash(&("incoming-v1", digest, remote))?[..48]
    ))
}

impl Bus {
    pub(in crate::team) fn corrected(&self) -> impl Iterator<Item = (&String, &u64)> {
        self.deliveries.values().flat_map(|d| &d.corrected)
    }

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
                && valid_sender(&self.transport, self.sender_sha256.as_deref())
                && valid_time(
                    self.service_time,
                    self.submitted,
                    self.sender_sha256.is_some(),
                )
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
                    && match t.messages.get(local) {
                        Some(m) => {
                            m.from == self.agent
                                && m.to == OPERATOR
                                && m.reply_to.as_deref() == Some(id)
                        }
                        // `team prune` took the text and left the ID, so that no later look
                        // brings the same answer again.
                        None => inbound_id(&self.digest, remote).is_ok_and(|id| id == *local),
                    }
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
        team.share_all,
        "team sharing is local, enable it with team sharing all"
    );
    ensure!(
        m.from == OPERATOR && m.acknowledged_at.is_none(),
        "select an unacknowledged operator message to an external agent"
    );
    let route = team
        .bus
        .routes
        .get(&m.to)
        .context("bind an external route for this agent")?;
    ensure!(
        !team.bus.outgoing(id),
        "message already submitted, check its receipt"
    );
    Ok((m, route, route.binding(team, id, m)?))
}

/// A queue event can age out long before an operator opens the outbox.
/// Derive the projection from the same selection as preview. It grants
/// no approval, and includes neither the approval digest nor the text.
pub(super) fn outbox(team: &Team) -> impl Iterator<Item = (&str, &Message, &Route)> {
    team.messages.keys().filter_map(|id| {
        let (message, route, _) = reviewed(team, id).ok()?;
        Some((id.as_str(), message, route))
    })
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
pub(super) fn claim(
    pool: &Pool,
    state: &Path,
    id: String,
    expect: String,
    sender_sha256: Option<String>,
    service_time: Option<u64>,
) -> Result<Value> {
    let mut out = Value::Null;
    edit(pool, state, None, |team| {
        let (m, r, sha) = reviewed(team, &id)?;
        ensure!(sha == expect, "body or destination changed");
        ensure!(
            valid_sender(&r.transport, sender_sha256.as_deref()),
            "invalid sender binding"
        );
        // The clock can step back between sending a draft and claiming it.
        let submitted = now().max(m.at);
        ensure!(
            valid_time(service_time, submitted, sender_sha256.is_some()),
            "Slack preflight expired or clock mismatch"
        );
        out = packet(team, &id, m, r, &sha)?;
        let row = Delivery {
            agent: m.to.clone(),
            transport: r.transport.clone(),
            digest: sha,
            submitted,
            service_time,
            sender_sha256,
            delivered: None,
            external_id: None,
            received: Map::new(),
            corrected: Map::new(),
            scan: None,
        };
        team.bus.deliveries.insert(id, row);
        Ok(true)
    })?;
    Ok(out)
}

/// Only a service that said no lets a message go a second time. Without its answer the claim
/// stays, because it can stand there.
pub(super) fn unclaim(pool: &Pool, state: &Path, id: String, expect: String) -> Result<Value> {
    let mut out = Value::Null;
    edit(pool, state, None, |team| {
        let d = team.bus.deliveries.get(&id);
        ensure!(
            d.context("no submitted delivery")?.digest == expect,
            "body or destination changed"
        );
        ensure!(
            d.is_some_and(|d| d.delivered.is_none()),
            "delivery already confirmed"
        );
        team.bus.deliveries.remove(&id);
        out = json!({"version":1,"pool_sha256":team.pool_sha256,"id":id,"state":"awaiting_review"});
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
        let applied = apply(t, &id, &expect, data, inbound, false, now())?;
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
    // The other side wrote this answer anew after it was read.
    corrected: bool,
}

#[derive(Debug)]
struct ReconcileRequired(String);
impl std::fmt::Display for ReconcileRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "reconcile_required: reconcile pending Slack reply {} before continuing",
            self.0
        )
    }
}
impl std::error::Error for ReconcileRequired {}

// A single bridge observation and each row in a page use exactly the same
// route checks, duplicate rules and outgoing-echo recognition.
fn apply(
    t: &mut Team,
    id: &str,
    expect: &str,
    data: Observation,
    inbound: bool,
    correct: bool,
    at: u64,
) -> Result<Applied> {
    ensure!(
        valid_sender(&data.transport, data.sender_sha256.as_deref()),
        "invalid sender proof"
    );
    let m = t.messages.get(id).context("unknown message")?;
    let parent = thread_parent(t, m)?;
    let target_thread = parent.as_ref().map(|r| r.remote.to_owned());
    let reply_to = parent
        .filter(|r| r.transport == "slack")
        .map(|r| stamp(r.inbound))
        .transpose()?;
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
                corrected: false,
            });
        }
    }
    ensure!(
        !t.bus.deliveries.iter().any(|(key, d)| key != id
            && (d.external_id.as_ref() == Some(&data.external_id)
                || d.received.contains_key(&data.external_id))
            && t.bus.routes.get(&d.agent).is_some_and(|r| r.matches(&data))),
        "service message already bound to another delivery"
    );
    let route = t.bus.routes.get_mut(&m.to).context("missing route")?;
    let d = t
        .bus
        .deliveries
        .get_mut(id)
        .context("no submitted delivery")?;
    ensure!(
        d.digest == expect && route.matches(&data) && remote_id(&d.transport, &data.external_id),
        "receipt does not match the pinned route"
    );
    if d.transport == "slack" {
        let sent = stamp(&data.external_id)?;
        let known = if inbound {
            d.received.contains_key(&data.external_id)
        } else {
            d.external_id.as_ref() == Some(&data.external_id)
        };
        ensure!(
            sent.0 >= d.service_time.unwrap_or(d.submitted)
                && (known || sent.0 <= at.saturating_add(30)),
            "service receipt outside this submission"
        );
        if inbound {
            ensure!(
                sent > stamp(d.external_id.as_deref().context("waiting for delivery")?)?,
                "reply must follow the root"
            );
        } else if let Some(source) = reply_to {
            ensure!(sent > source, "thread response precedes its source");
        }
    }
    let local_id;
    if inbound {
        ensure!(
            without_bidi_controls(&data.text),
            "reply contains bidirectional controls"
        );
        ensure!(
            t.share_all
                && d.external_id.is_some()
                && data.thread == d.external_id
                && data.thread.as_ref() != Some(&data.external_id)
                && text_ok(&data.text),
            "only a reply in the delivered thread can enter this mailbox"
        );
        if let Some(old) = d.received.get(&data.external_id) {
            // An older Spool kept these three as Slack writes them.
            let plain = |text: &str| {
                let text = text.replace("&lt;", "<").replace("&gt;", ">");
                text.replace("&amp;", "&")
            };
            // Of one that `team prune` removed nobody knows the text any more.
            let kept = t.messages.get(old).map(|m| &m.text);
            let same = kept.is_none_or(|kept| *kept == data.text || plain(kept) == data.text);
            ensure!(same || correct, "reply changed");
            // What went on from the old text, an answer or a copy, stays true to it.
            let uses = |m: &Message| {
                m.reply_to.as_ref() == Some(old) || m.relay.as_ref().is_some_and(|r| r.of(old))
            };
            let fresh = !same && !t.messages.values().any(uses);
            if fresh {
                let msg = t.messages.get_mut(old).context("missing reply")?;
                msg.text = data.text;
                msg.acknowledged_at = None;
                d.corrected.insert(old.clone(), at);
            }
            return Ok(Applied {
                id: old.clone(),
                incoming: true,
                changed: fresh,
                corrected: !same,
            });
        }
        // Everybody shares one mailbox. Text from outside must not take the
        // last places from the operator and the other members.
        ensure!(
            t.messages.len() < state::MAX_MESSAGES - state::MAX_MESSAGES / 8,
            // Bridges know a full mailbox by its type.
            anyhow::Error::new(state::MailboxFull)
                .context("mailbox almost full, the rest is reserved for local messages")
        );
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
            data.thread == target_thread
                && data.text == m.text
                && data.sender_sha256 == d.sender_sha256,
            "published message did not match"
        );
        if let Some(known) = &d.external_id {
            ensure!(known == &data.external_id, "conflicting service receipt");
            return Ok(Applied {
                id: id.to_owned(),
                incoming: false,
                changed: false,
                corrected: false,
            });
        }
        local_id = id.to_owned();
        // The clock can step back between the claim and its receipt.
        d.delivered = Some(at.max(d.submitted));
        d.external_id = Some(data.external_id);
    }
    route.checked_at = Some(at);
    Ok(Applied {
        id: local_id,
        incoming: inbound,
        changed: true,
        corrected: false,
    })
}

/// What of a text is no emoji. Slack gives one back as its name, such as `:tada:`.
fn words(text: &str) -> String {
    let name = |s: &str| {
        let sign = |b: u8| b.is_ascii_alphanumeric() || b"_+'-".contains(&b);
        !s.is_empty() && s.bytes().all(sign)
    };
    let (mut signs, mut rest) = (String::new(), text);
    while let Some((before, after)) = rest.split_once(':') {
        signs += before;
        rest = match after.split_once(':') {
            Some((inner, next)) if name(inner) => next,
            _ => {
                signs.push(':');
                after
            }
        };
    }
    signs += rest;
    // A digit in a box is one sign too.
    let signs: Vec<char> = signs.chars().filter(|c| *c != '\u{fe0f}').collect();
    let shown = |(at, c): (usize, &char)| {
        let letter = c.is_alphanumeric()
            && !matches!(c, '\u{2139}' | '\u{24c2}' | '\u{1f000}'..='\u{1faff}');
        let kept = c.is_ascii() || c.is_whitespace() || letter;
        (kept && signs.get(at + 1) != Some(&'\u{20e3}')).then_some(*c)
    };
    signs.iter().enumerate().filter_map(shown).collect()
}

fn own_response(t: &Team, root: &str, expect: &str, data: &Observation) -> Result<Option<String>> {
    let delivery = t.bus.deliveries.get(root).context("unknown delivery")?;
    let route = &t.bus.routes[&delivery.agent];
    ensure!(
        t.share_all
            && delivery.digest == expect
            && route.matches(data)
            && data.thread.is_some()
            && data.thread == delivery.external_id,
        "unverified reply route"
    );
    // An earlier imported reply or confirmed echo wins over any ambiguous
    // pending reply with the same text, regardless of local ID sort order.
    if delivery.received.contains_key(&data.external_id) {
        return Ok(None);
    }
    let mut pending = None;
    for (id, sent) in &t.bus.deliveries {
        if sent.agent != delivery.agent || id == root {
            continue;
        }
        let known = sent.external_id.as_ref() == Some(&data.external_id);
        let msg = &t.messages[id];
        // Only Slack says who wrote a row and when, so only there can it be one without a receipt.
        let open = sent.external_id.is_none() && sent.transport == "slack";
        if !known && !(open && words(&msg.text) == words(&data.text)) {
            continue;
        }
        let Some(parent) = thread_parent(t, msg)?.filter(|p| p.local == root) else {
            continue;
        };
        if known {
            ensure!(
                sent.sender_sha256.is_none() || sent.sender_sha256 == data.sender_sha256,
                "thread response sender changed"
            );
            return Ok(Some(id.clone()));
        }
        // A missing author is not proof that a matching row is someone
        // else's. Bound and historical claims both retain this protection.
        let other = matches!((&sent.sender_sha256, &data.sender_sha256),
            (Some(claim), Some(author)) if claim != author);
        // A row from before the claim's time bound cannot be its post, and
        // could never be reconciled with it either.
        let observed = stamp(&data.external_id)?;
        if !other
            && observed > stamp(parent.inbound)?
            && observed.0 >= sent.service_time.unwrap_or(sent.submitted)
        {
            pending.get_or_insert(id);
        }
    }
    if let Some(id) = pending {
        anyhow::bail!(ReconcileRequired(id.clone()));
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
        team.share_all,
        "team sharing is local, enable it with team sharing all"
    );
    if d.external_id.is_some() {
        let thread = thread_parent(&team, &team.messages[id])?.map_or(id, |parent| parent.local);
        anyhow::bail!(
            "delivery already confirmed, read its thread with bus thread --id {}",
            thread
        );
    }
    let mut row = packet(
        &team,
        id,
        &team.messages[id],
        &team.bus.routes[&d.agent],
        &d.digest,
    )?;
    row["submitted"] = json!(d.submitted);
    if let Some(service_time) = d.service_time {
        row["service_time"] = json!(service_time);
    }
    if let Some(sender) = &d.sender_sha256 {
        row["sender_sha256"] = json!(sender);
    }
    Ok(row)
}
