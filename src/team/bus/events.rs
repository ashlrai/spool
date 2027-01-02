//! The outbox and its typed events live in the same atomic state as the
//! messages. A consumer can replay a page, but doing so cannot spend units.
use super::*;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    time::{Duration, Instant},
};

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Event {
    seq: u64,
    at: u64,
    kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    to: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
}

pub(in crate::team) struct Before {
    share: Option<bool>,
    agents: Map<String>,
    memories: Map<u64>,
    messages: Map<bool>,
    corrected: Map<u64>,
    roster: Option<u64>,
    routes: BTreeSet<String>,
    deliveries: Map<bool>,
    devices: Map<(u64, bool, String)>,
    proposals: Map<&'static str>,
}
fn signatures<T: Serialize>(data: &Map<T>) -> Result<Map<String>> {
    data.iter()
        .map(|(key, value)| Ok((key.clone(), hash(value)?)))
        .collect()
}
fn snapshot<T, U>(data: &Map<T>, f: impl Fn(&T) -> U) -> Map<U> {
    data.iter().map(|(id, v)| (id.clone(), f(v))).collect()
}
impl Before {
    pub(in crate::team) fn new(team: &Team) -> Result<Self> {
        let at = now();
        Ok(Self {
            share: (team.revision != 0).then_some(team.share_all),
            agents: if team.revision == 0 {
                Map::new()
            } else {
                signatures(&team.agents)?
            },
            memories: snapshot(&team.memories, |n| n.revision),
            messages: snapshot(&team.messages, |m| m.acknowledged_at.is_some()),
            corrected: (team.bus.corrected())
                .map(|(id, at)| (id.clone(), *at))
                .collect(),
            roster: team.roster.as_ref().map(|r| r.observed_at),
            routes: team.bus.routes.keys().cloned().collect(),
            deliveries: snapshot(&team.bus.deliveries, |d| d.delivered.is_some()),
            devices: team
                .bus
                .devices
                .iter()
                .map(|(id, d)| Ok((id.clone(), d.event_state(at)?)))
                .collect::<Result<_>>()?,
            proposals: snapshot(&team.proposals, |p| p.event()),
        })
    }
    pub(in crate::team) fn record(self, team: &mut Team) -> Result<()> {
        let at = now();
        let messages = team.bus.ordered(&team.messages);
        // An answer that was corrected came in once more.
        let again: BTreeSet<String> = (team.bus.corrected())
            .filter(|(id, at)| self.corrected.get(*id) != Some(at))
            .map(|(id, _)| id.clone())
            .collect();
        let bus = &mut team.bus;
        let mut emit =
            |kind: &str, from: Option<&str>, to: Option<&str>, id: Option<&str>| -> Result<()> {
                bus.head = bus
                    .head
                    .checked_add(1)
                    .context("network sequence overflow")?;
                bus.events.push_back(Event {
                    seq: bus.head,
                    kind: kind.into(),
                    at,
                    from: from.map(str::to_owned),
                    to: to.map(str::to_owned),
                    id: id.map(str::to_owned),
                });
                while bus.events.len() > RETAIN {
                    bus.events.pop_front();
                }
                Ok(())
            };
        for (id, p) in &team.proposals {
            if self.proposals.get(id).copied() != Some(p.event()) {
                let (from, to) = if p.event() == "proposal_submitted" {
                    (p.agent.as_str(), OPERATOR)
                } else {
                    (OPERATOR, p.agent.as_str())
                };
                emit(p.event(), Some(from), Some(to), Some(id))?;
            }
        }
        if self.share != Some(team.share_all) {
            emit(
                if team.share_all {
                    "sharing_enabled"
                } else {
                    "sharing_disabled"
                },
                Some(OPERATOR),
                None,
                None,
            )?;
        }
        for (id, a) in &team.agents {
            let kind = match self.agents.get(id) {
                Some(sha) if *sha == hash(a)? => continue,
                Some(_) => "profile_changed",
                None => "joined",
            };
            emit(kind, Some(id), a.parent.as_deref(), None)?;
        }
        if self.roster != team.roster.as_ref().map(|r| r.observed_at) {
            emit("roster_observed", None, None, None)?;
        }
        for (id, n) in &team.memories {
            if self.memories.get(id) != Some(&n.revision) {
                emit("memory_saved", Some(&n.author), None, Some(id))?;
            }
        }
        for id in self
            .memories
            .keys()
            .filter(|id| !team.memories.contains_key(*id))
        {
            emit("memory_forgotten", Some(OPERATOR), None, Some(id))?;
        }
        for (id, m) in messages {
            if !self.messages.contains_key(id) || again.contains(id) {
                let kind = if m.receipt.is_some() {
                    "reply_verified"
                } else if id.starts_with("inbound-") {
                    "received"
                } else {
                    "queued"
                };
                emit(kind, Some(&m.from), Some(&m.to), Some(id))?;
            }
            if m.acknowledged_at.is_some() && self.messages.get(id) != Some(&true) {
                emit("acknowledged", Some(&m.to), Some(&m.from), Some(id))?;
            }
        }
        // A delivery refreshes checked_at on an immutable destination. Its
        // receipt should not look like a second connection in the timeline.
        for agent in bus.routes.keys() {
            if !self.routes.contains(agent) {
                emit("route_bound", Some(OPERATOR), Some(agent), None)?
            }
        }
        for (id, d) in &bus.deliveries {
            if self.deliveries.get(id) != Some(&d.delivered.is_some()) {
                emit(
                    if d.delivered.is_some() {
                        "delivered"
                    } else {
                        "submitted"
                    },
                    Some(OPERATOR),
                    Some(&d.agent),
                    Some(id),
                )?;
            }
        }
        // Whoever looked before must not go on as if it were still there.
        for id in self
            .devices
            .keys()
            .filter(|id| !bus.devices.contains_key(*id))
        {
            let agent = id.split(':').next();
            emit("profile_changed", agent, None, None)?;
        }
        // A live telemetry refresh on an already-observed computer updates
        // metrics without flooding the timeline with repeated observations.
        for (id, d) in &bus.devices {
            let (observed_at, _, sig) = d.event_state(at)?;
            let changed = match self.devices.get(id) {
                None => true,
                Some((old_at, old_fresh, old_sig)) => {
                    *old_sig != sig || (observed_at != *old_at && !*old_fresh)
                }
            };
            if changed {
                emit(
                    if d.platform.is_some() {
                        "device_observed"
                    } else {
                        "device_reported"
                    },
                    Some(&d.agent),
                    None,
                    None,
                )?;
            }
        }
        Ok(())
    }
}

/// Which event began each message. An ID that was free again counts from its last beginning.
pub(super) fn written(events: &VecDeque<Event>) -> BTreeMap<&str, u64> {
    let began = |e: &&Event| matches!(&*e.kind, "queued" | "reply_verified" | "received");
    let events = events.iter().filter(began);
    events
        .filter_map(|e| Some((e.id.as_deref()?, e.seq)))
        .collect()
}

pub(super) const RETAIN: usize = 4096;
pub(super) fn validate(events: &VecDeque<Event>, head: u64) -> bool {
    let n = events.len() as u64;
    n <= RETAIN as u64
        && n <= head
        && (head == 0 || n > 0)
        && events.iter().enumerate().all(|(i, e)| {
            e.seq == head - n + i as u64 + 1
                && e.at > 0
                && matches!(
                    e.kind.as_str(),
                    "sharing_enabled"
                        | "proposal_offered"
                        | "proposal_submitted"
                        | "proposal_checking"
                        | "proposal_verified"
                        | "proposal_failed"
                        | "proposal_closed"
                        | "sharing_disabled"
                        | "joined"
                        | "profile_changed"
                        | "roster_observed"
                        | "memory_saved"
                        | "memory_forgotten"
                        | "queued"
                        | "reply_verified"
                        | "received"
                        | "acknowledged"
                        | "route_bound"
                        | "submitted"
                        | "delivered"
                        | "device_observed"
                        | "device_reported"
                )
                && [&e.id, &e.from, &e.to]
                    .into_iter()
                    .flatten()
                    .all(|v| key(v))
        })
}

fn state_modified(path: &Path) -> Result<std::time::SystemTime> {
    match path.metadata().and_then(|m| m.modified()) {
        Ok(at) => Ok(at),
        Err(error) => {
            let message = if error.kind() == std::io::ErrorKind::NotFound {
                "network state file is missing"
            } else {
                "network state file is unreadable"
            };
            Err(error).context(message)
        }
    }
}

pub(super) fn page(
    pool: &Pool,
    state: &Path,
    after: u64,
    limit: usize,
    wait: u64,
) -> Result<Value> {
    let end = Instant::now() + Duration::from_secs(wait);
    let path = state::directory(state, pool, false)?.join("state.json");
    let mut stamp = state_modified(&path)?;
    let mut team = get(pool, state)?;
    while team.bus.head == after && Instant::now() < end {
        std::thread::sleep(
            Duration::from_millis(50).min(end.saturating_duration_since(Instant::now())),
        );
        let updated = state_modified(&path)?;
        if updated != stamp || Instant::now() >= end {
            team = get(pool, state)?;
            stamp = updated;
        }
    }
    let bus = &team.bus;
    let first = bus.head - bus.events.len() as u64;
    ensure!(
        after >= first && after <= bus.head,
        "event cursor outside retention, refresh bus status"
    );
    let events: Vec<_> = bus
        .events
        .iter()
        .skip((after - first) as usize)
        .take(limit)
        .collect();
    Ok(
        json!({"version":1,"pool_sha256":team.pool_sha256,"events":events,"head":bus.head,
        "next":after+events.len() as u64,"more":after+(events.len() as u64)<bus.head}),
    )
}
