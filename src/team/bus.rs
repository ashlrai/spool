//! Durable mailbox events, explicitly scoped external delivery, and computer
//! observations. Routes never contain credentials or grant model permissions.
mod delivery;
pub(super) mod devices;
mod events;
pub(super) mod relay;
mod slack;

use super::*;
use crate::spec::unique_map;
pub(super) use delivery::can_go_out;
pub(super) use events::Before;
pub(crate) use slack::next as slack_next;
use std::collections::{BTreeMap, VecDeque};

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Bus {
    pub(super) head: u64,
    events: VecDeque<events::Event>,
    #[serde(deserialize_with = "unique_map")]
    routes: Map<delivery::Route>,
    #[serde(deserialize_with = "unique_map")]
    deliveries: Map<delivery::Delivery>,
    #[serde(deserialize_with = "unique_map")]
    devices: Map<devices::Device>,
}

impl Bus {
    pub(super) fn outgoing(&self, id: &str) -> bool {
        self.deliveries.contains_key(id)
    }

    /// The messages as they were written, the oldest first. The events count each one, while the
    /// clock only knows seconds and can go back. Those without an event are older than all others.
    pub(super) fn ordered<'a>(&self, messages: &'a Map<Message>) -> Vec<(&'a String, &'a Message)> {
        let replies = self
            .deliveries
            .values()
            .flat_map(delivery::Delivery::reply_order)
            .collect::<BTreeMap<_, _>>();
        let count = events::written(&self.events);
        let mut rows: Vec<_> = messages
            .iter()
            .map(|(id, m)| {
                let seq = count.get(id.as_str()).copied().unwrap_or(0);
                ((m.at, 0), seq, id, m)
            })
            .collect();
        rows.sort_by_key(|(at, seq, id, _)| (*seq, *at, *id));
        // What came before another one has no later time than that.
        let mut next = (u64::MAX, 0);
        for (at, _, id, _) in rows.iter_mut().rev() {
            *at = match replies.get(id.as_str()) {
                // Slack counts its own.
                Some(sent) => *sent,
                None => {
                    next = next.min(*at);
                    next
                }
            };
        }
        rows.sort_by_key(|(at, seq, ..)| (*at, *seq));
        rows.into_iter().map(|(_, _, id, m)| (id, m)).collect()
    }

    pub fn validate(&self, pool: &Pool, team: &Team) -> Result<()> {
        ensure!(
            events::validate(&self.events, self.head)
                && self.routes.len() <= 512
                && self
                    .routes
                    .iter()
                    .all(|(id, r)| team.agents.get(id).is_some_and(|a| r.valid(a)))
                && self.deliveries.iter().all(|(id, d)| d.valid(id, team))
                && self.devices.len() <= 2048
                && self.devices.iter().all(|(id, d)| d.valid(id, pool, team)),
            "invalid network state"
        );
        Ok(())
    }
    pub fn graph(&self, t: &Team, g: &mut Graph, at: u64) {
        for (id, route) in &self.routes {
            let channel = format!("channel:route:{id}");
            let n = g.add(
                &channel,
                &format!("{} · {id}", route.transport),
                route.status(at),
                Some(&route.transport),
            );
            n.observed_at = route.checked_at;
            n.evidence
                .push("Delivery route pinned to a single destination".into());
            g.link(&format!("agent:{id}"), &channel, "reachable_via");
        }
        for d in self.devices.values() {
            d.graph(t, g, at)
        }
    }
}

#[derive(clap::Args)]
pub struct Options {
    /// Require this exact pool when using a connector or reading a cursor.
    #[arg(long)]
    expect_pool: Option<String>,
    #[command(subcommand)]
    command: Action,
}
#[derive(clap::Subcommand)]
enum Action {
    /// Recent activity, delivery states and device observations. Omits bodies and endpoints.
    Status,
    /// Read events after a durable cursor. Advance the cursor only after processing the page.
    Events {
        #[arg(long, default_value_t = 0)]
        after: u64,
        #[arg(long,default_value_t=128,value_parser=clap::value_parser!(u16).range(1..=512))]
        limit: u16,
        #[arg(long,default_value_t=0,value_parser=clap::value_parser!(u64).range(0..=60))]
        wait: u64,
    },
    /// Pin one external transport and destination for a member from JSON stdin.
    Bind {
        #[arg(long)]
        agent: String,
    },
    /// Check, post, reconcile or read replies for one pinned Slack thread.
    Slack(slack::Options),
    /// Preview a confirmed Slack reply for one local MCP inbox. Requires bus --expect-pool.
    Relay {
        /// Local inbound ID of a Slack reply. Its text is untrusted external data.
        #[arg(long)]
        source: String,
        /// One shared MCP member without a worker.
        #[arg(long)]
        agent: String,
        /// Queue only this reviewed digest. Never posts externally or starts work.
        #[arg(long)]
        expect: Option<String>,
    },
    /// Record a connected or hosted execution environment without granting access.
    Device(devices::Options),
    /// Set the additional agents sharing one hosted computer. Does not add capacity.
    Share(devices::Sharing),
    /// Inspect a private operator message and its exact destination before sending.
    Preview {
        #[arg(long)]
        id: String,
    },
    /// Reserve one external attempt before a bridge contacts the service.
    Claim {
        #[arg(long)]
        id: String,
        #[arg(long)]
        expect: String,
        /// The private Slack bridge binds the authenticated sender before sending.
        #[arg(long)]
        sender_sha256: Option<String>,
        /// Slack's HTTP Date on the final channel check before this attempt.
        #[arg(long, requires = "sender_sha256")]
        service_time: Option<u64>,
    },
    /// Take an attempt back after the service refused it for certain. Never after a missing
    /// answer, because the message would then go out twice.
    Unclaim {
        #[arg(long)]
        id: String,
        #[arg(long)]
        expect: String,
    },
    /// Read the original private request for a held attempt. Cannot submit it again.
    Pending {
        #[arg(long)]
        id: String,
    },
    /// Attach a matching provider readback from JSON stdin.
    Deliver {
        #[arg(long)]
        id: String,
        #[arg(long)]
        expect: String,
    },
    /// Read the private provider reference for one delivered thread.
    Thread {
        #[arg(long)]
        id: String,
    },
    /// Append a bounded reply from exactly this thread. Never runs a command.
    Receive {
        #[arg(long)]
        id: String,
        #[arg(long)]
        expect: String,
    },
    /// Atomically import one Slack page from a pinned private bridge.
    ReceivePage {
        #[arg(long)]
        id: String,
        #[arg(long)]
        expect: String,
    },
}

fn input<T: serde::de::DeserializeOwned>() -> Result<T> {
    let mut buf = vec![];
    io::stdin().take(32769).read_to_end(&mut buf)?;
    ensure!(buf.len() <= 32768, "network input too large");
    crate::transport::object(&buf).context("invalid network record")
}
pub fn run(pool: &Pool, state: &Path, opts: Options, path: &Path) -> Result<Value> {
    if let Some(ref expect) = opts.expect_pool {
        ensure!(hash(pool)? == *expect, "network pool changed")
    }
    match opts.command {
        Action::Status => status(pool, state),
        Action::Slack(options) => slack::run(pool, path, opts.expect_pool.as_deref(), options),
        Action::Relay {
            source,
            agent,
            expect,
        } => {
            ensure!(
                opts.expect_pool.is_some(),
                "a Slack relay requires --expect-pool"
            );
            relay::run(pool, state, &source, &agent, expect.as_deref())
        }
        Action::Events { after, limit, wait } => {
            events::page(pool, state, after, limit.into(), wait)
        }
        Action::Bind { agent } => delivery::bind(pool, state, agent, input()?),
        Action::Device(opts) => devices::register(pool, state, opts),
        Action::Share(opts) => devices::share(pool, state, opts),
        Action::Preview { id } => delivery::preview(pool, state, id),
        Action::Claim {
            id,
            expect,
            sender_sha256,
            service_time,
        } => {
            ensure!(
                sender_sha256.is_none() || opts.expect_pool.is_some(),
                "a Slack sender binding requires --expect-pool"
            );
            delivery::claim(pool, state, id, expect, sender_sha256, service_time)
        }
        Action::Unclaim { id, expect } => delivery::unclaim(pool, state, id, expect),
        Action::Pending { id } => delivery::pending(pool, state, &id),
        Action::Thread { id } => delivery::thread(pool, state, &id),
        Action::Deliver { id, expect } => {
            delivery::observe(pool, state, id, expect, input()?, false)
        }
        Action::Receive { id, expect } => {
            delivery::observe(pool, state, id, expect, input()?, true)
        }
        Action::ReceivePage { id, expect } => {
            ensure!(
                opts.expect_pool.is_some(),
                "a Slack page requires --expect-pool"
            );
            delivery::receive_page(pool, state, &id, &expect)
        }
    }
}
/// What goes to another service once a person has read it again.
pub(super) fn drafts(team: &Team) -> Vec<Value> {
    let row = |(id, m, _): (&str, &Message, _)| json!({"id":id,"to":m.to,"at":m.at});
    delivery::outbox(team).map(row).collect()
}

fn status(pool: &Pool, state: &Path) -> Result<Value> {
    let at = now();
    let Some(t) = load(pool, state)? else {
        return Ok(
            json!({"version":1,"enabled":false,"share_all":false,"as_of":at,"pool_sha256":hash(pool)?,
            "agents":[],"head":0,"oldest":0,"routes":[],"outbox":[],"deliveries":[],"devices":[],"events":[]}),
        );
    };
    let b = &t.bus;
    let mut awaiting = Map::<usize>::new();
    let mut outbox = vec![];
    for (id, message, route) in delivery::outbox(&t) {
        *awaiting.entry(message.to.clone()).or_default() += 1;
        let mut draft = json!({"id":id,"agent":message.to,"transport":route.transport,
            "at":message.at,"state":"awaiting_review"});
        if let Some(parent) = delivery::thread_parent(&t, message)? {
            draft["thread_root"] = json!(parent.local);
        }
        outbox.push(draft);
    }
    let routes: Vec<_> = b
        .routes
        .iter()
        .map(|(agent, r)| {
            let mut v = json!({"agent":agent,"transport":r.transport,"state":r.status(at)});
            v["awaiting_review"] = json!(awaiting.get(agent).copied().unwrap_or_default());
            if let Some(time) = r.checked_at {
                v["checked_at"] = json!(time)
            }
            v
        })
        .collect();
    let deliveries: Vec<_> = b
        .deliveries
        .iter()
        .map(|(id, d)| -> Result<Value> {
            let ack = t.messages[id].acknowledged_at;
            let (state, time) = match (d.delivered, ack) {
                (None, _) => ("submitted", d.submitted),
                (Some(delivered), None) => ("delivered", delivered),
                (Some(delivered), Some(ack)) => ("acknowledged", ack.max(delivered)),
            };
            let mut row = json!({"id":id,"agent":d.agent,"transport":d.transport,"state":state,
            "at":time,"replies":d.reply_count()});
            if let Some(parent) = delivery::thread_parent(&t, &t.messages[id])? {
                row["thread_root"] = json!(parent.local);
            } else if d.transport == "slack" && d.delivered.is_some() {
                d.scan_status(&mut row);
            }
            Ok(row)
        })
        .collect::<Result<_>>()?;
    let devices = devices::directory(&t, at);
    let events: Vec<_> = b
        .events
        .iter()
        .skip(b.events.len().saturating_sub(128))
        .collect();
    Ok(
        json!({"version":1,"enabled":true,"share_all":t.share_all,"pool_sha256":t.pool_sha256,"as_of":at,"head":b.head,
        "oldest":if b.head==0{0}else{b.head-b.events.len() as u64+1},"agents":t.profiles(),
        "mailbox":{"messages":t.messages.len(),"limit":state::MAX_MESSAGES,"remaining":state::MAX_MESSAGES.saturating_sub(t.messages.len())},
        "events":events,"routes":routes,"outbox":outbox,"deliveries":deliveries,"devices":devices}),
    )
}

// An operator may explicitly share project context with the leader. Supply
// actionable relationships and current evidence without passing endpoints,
// machine aliases, service IDs or another member's messages down the chain.
pub(super) fn briefing(t: &Team, query: &str, at: u64) -> Result<Option<Value>> {
    let b = &t.bus;
    if b.devices.is_empty() && b.routes.is_empty() {
        return Ok(None);
    }
    let mut computers = devices::inventory(t, at);
    let hosted = computers.iter().filter(|r| r["kind"] == "hosted").count();
    let mut awaiting = Map::<usize>::new();
    for (_, message, _) in delivery::outbox(t) {
        *awaiting.entry(message.to.clone()).or_default() += 1;
    }
    let mut summary = json!({
        "unique_hosted_computers":hosted,
        "distinct_connected_hosts":computers.len()-hosted,
        "route_count":b.routes.len(),
        "awaiting_review":awaiting.values().sum::<usize>(),
        "unconfirmed_deliveries":b.deliveries.values().filter(|d|d.delivered.is_none()).count(),
        "reported_access_is_not_dispatch_capacity":true,
        "routes":[],"computers":[]
    });
    let query = query.to_lowercase();
    let mentioned = |name: &str| query.contains(&name.to_lowercase());
    let mut routes: Vec<_> = b.routes.iter().collect();
    routes.sort_by_key(|(id, r)| !(mentioned(id) || mentioned(&r.transport)));
    computers.sort_by_key(|r| {
        !(mentioned(r["agent"].as_str().unwrap())
            || r["shared_by"]
                .as_array()
                .is_some_and(|ids| ids.iter().any(|id| mentioned(id.as_str().unwrap()))))
    });
    let mut left = 2048usize;
    let mut push = |key: &str, row: Value| {
        let bytes = row.to_string().len() + 1;
        if let Some(next) = left.checked_sub(bytes) {
            summary[key].as_array_mut().unwrap().push(row);
            left = next;
        }
    };
    // A route can be verified by a later inbound reply. Count delivery
    // receipts independently so the leader can report actual send times.
    let mut activity = Map::<(usize, u64, usize)>::new();
    for d in b.deliveries.values() {
        if let Some(when) = d.delivered {
            let (sent, latest, replies) = activity.entry(d.agent.clone()).or_default();
            *sent += 1;
            *latest = (*latest).max(when);
            *replies += d.reply_count();
        }
    }
    for (agent, r) in routes.into_iter().take(8) {
        let mut route = json!({"agent":agent,"channel":r.transport,"state":r.status(at)});
        route["awaiting_review"] = json!(awaiting.get(agent).copied().unwrap_or_default());
        if let Some((sent, latest, replies)) = activity.get(agent) {
            route["deliveries"] = json!(sent);
            route["last_delivery_at"] = json!(latest);
            route["replies"] = json!(replies);
        }
        push("routes", route);
    }
    for mut row in computers.into_iter().take(16) {
        row.as_object_mut().unwrap().remove("host");
        if let Some(ids) = row.get("shared_by").and_then(Value::as_array) {
            // Never send a partial member list next to a total. A recipient
            // could count the listed examples a second time.
            let count = ids.len();
            if count > 4 {
                row.as_object_mut().unwrap().remove("shared_by");
            }
            row["other_agents_total"] = json!(count);
        }
        if row["state"] != "observed" {
            for key in ["cpu_threads", "ram_total_bytes", "disk_free_bytes"] {
                row.as_object_mut().unwrap().remove(key);
            }
        }
        push("computers", row);
    }
    Ok(Some(summary))
}
