//! One foreground pass over a frozen mailbox selection. Never turn an
//! inbound event, an existing turn or the receipt of a reply into new work.
use super::*;
use crate::{
    Permissions, health,
    store::{Ledger, run_dir},
};
use std::{
    collections::{BTreeSet, VecDeque},
    thread,
};

#[derive(clap::Args)]
#[command(
    after_help = "Requires --live. Each new reply stays with its assigned worker, including in --all-in mode."
)]
pub(super) struct Options {
    /// Only these team IDs may receive work. Each must have an enabled worker.
    #[arg(long, required = true, value_delimiter = ',')]
    agent: Vec<String>,
    /// Require the reviewed team revision before selecting any work.
    #[arg(long,value_parser=clap::value_parser!(u64).range(1..))]
    revision: Option<u64>,
    /// Only these pending top-level operator messages. All must match.
    #[arg(long, value_delimiter = ',')]
    message: Vec<String>,
    /// Maximum parallel responses, further limited by each account.
    #[arg(long,default_value_t=2,value_parser=clap::value_parser!(u8).range(1..=8))]
    jobs: u8,
    /// Maximum new requests to try. Existing turns never consume this allowance.
    #[arg(long,default_value_t=8,value_parser=clap::value_parser!(u8).range(1..=32))]
    limit: u8,
    #[command(flatten)]
    permissions: Permissions,
}

/// Its worker cannot read so much at once. Others can still go there.
const TOO_LONG: &str = "too_long";

struct Request<'a> {
    key: &'a str,
    message: &'a Message,
    worker: &'a String,
    run: String,
}

enum Prior {
    Fresh,
    Receipt,
    Held(&'static str),
}

impl Request<'_> {
    fn prior(&self, state: &Path, dir: &Path, ledger: &Ledger, scope: &str) -> Result<Prior> {
        // A queue consumer may already be working even if the mailbox
        // commit was interrupted. Preserve this pass for other requests.
        if crate::queue::Queue::new(state).has_job(&promote::job_id(scope, self.key))? {
            return Ok(Prior::Held("queue_receipt"));
        }
        if ledger.pending.contains_key(&self.run) {
            return Ok(Prior::Held("unsettled"));
        }
        let turn = run_dir(state, &self.run)?;
        if respond::planned(&turn)? {
            if respond::exists(&turn.join("lead-completion.json"))?
                && respond::exists(&turn.join("candidate"))?
            {
                return Ok(Prior::Receipt);
            }
            return Ok(Prior::Held(match respond::failed(&turn) {
                true => "failed_turn",
                false => "existing_turn",
            }));
        }
        let claim = respond::claimed(dir, &self.run);
        // One that was cut off before it asked anybody begins anew.
        let over = respond::starting(&claim) || respond::turn_exists(&turn)?;
        if respond::exists(&claim)? && !over {
            return Ok(Prior::Held("claimed"));
        }
        Ok(Prior::Fresh)
    }

    fn row(&self, mut result: Value) -> Value {
        result["message_id"] = json!(self.key);
        result["at"] = json!(self.message.at);
        result["agent"] = json!(self.message.to);
        result["id"] = json!(self.run);
        result
    }

    fn hold(&self, reason: &str) -> Value {
        self.row(json!({"status":"held","reason":reason}))
    }

    fn attempt(&self, pool: &Pool, state: &Path, opts: &Options, restore: bool) -> Value {
        let mode = if restore {
            respond::Mode::Restore(self.message)
        } else {
            respond::Mode::New(self.message)
        };
        let args = respond::Options {
            id: self.key.to_owned(),
            fallback: Vec::new(),
            resume: false,
            permissions: Permissions {
                live: true,
                all_in: opts.permissions.all_in,
                allow: opts.permissions.allow.clone(),
            },
        };
        // Only the response projection crosses this boundary. Worker errors,
        // command paths, input and reply bodies stay out of the pass report.
        match respond::dispatch(pool, state, args, Some(mode)) {
            Ok(result) => self.row(result),
            Err(_) if restore => self.hold("unverified_receipt"),
            Err(error) if error.is::<crate::lead::TooLong>() => self.hold(TOO_LONG),
            Err(_) => self.hold("admission_or_claim"),
        }
    }

    fn unavailable(&self, pool: &Pool, ledger: &Ledger, opts: &Options) -> Option<&'static str> {
        let r = &pool.resources[self.worker];
        if !r.probe {
            return Some("probe_required");
        }
        if health::authorize(pool, &opts.permissions, self.worker).is_err() {
            return Some("access_or_model");
        }
        if !pool
            .actions
            .values()
            .any(|a| a.writer == *self.worker && a.readers.is_empty())
        {
            return Some("no_solo_action");
        }
        let at = now();
        if ledger.off.contains(self.worker)
            || ledger.paused_until(&r.group, at).is_some()
            || !ledger
                .can_recover(pool, &[self.worker], at)
                .unwrap_or(false)
        {
            return Some("capacity");
        }
        None
    }
}

#[derive(Default)]
struct Report {
    attempted: usize,
    verified: usize,
    restored: usize,
    held: usize,
    historical_held: usize,
    omitted: usize,
    units: u64,
    results: Vec<Value>,
}
impl Report {
    fn record(&mut self, row: Value, new: bool) {
        if new {
            self.attempted += 1;
            self.units += row["units"].as_u64().unwrap_or_default();
        }
        match row["status"].as_str() {
            Some("verified") => self.verified += 1,
            Some("restored") => self.restored += 1,
            _ => {
                self.held += 1;
                // Bound historical hold details independently of new work.
                if !new {
                    self.historical_held += 1;
                    if self.historical_held > 32 {
                        self.omitted += 1;
                        return;
                    }
                }
            }
        }
        self.results.push(row)
    }

    /// Take the blocked requests out of the queue without using the allowance.
    fn hold_if(
        &mut self,
        queue: &mut VecDeque<Request<'_>>,
        reason: &str,
        blocked: impl Fn(&Request<'_>) -> bool,
    ) {
        queue.retain(|request| {
            let hold = blocked(request);
            if hold {
                self.record(request.hold(reason), false);
            }
            !hold
        });
    }
}

fn drain(
    pool: &Pool,
    state: &Path,
    opts: &Options,
    queue: &mut VecDeque<Request<'_>>,
    report: &mut Report,
) -> Result<()> {
    let (done, results) = std::sync::mpsc::channel();
    let limit = usize::from(opts.limit);
    let dir = state::directory(state, pool, false)?;
    let mut active = Map::<&str>::new();
    let mut ready = BTreeSet::<&str>::new();
    thread::scope(|scope| -> Result<()> {
        loop {
            if !queue.is_empty() && report.attempted + active.len() < limit {
                let Ok(current) = get(pool, state) else {
                    // Keep in-flight results when the mailbox cannot be read.
                    report.hold_if(queue, "mailbox_unreadable", |_| true);
                    continue;
                };
                if current.share_all {
                    // A request acknowledged since selection must not use the allowance.
                    report.hold_if(queue, "no_longer_pending", |r| {
                        current
                            .messages
                            .get(r.key)
                            .is_none_or(|m| m.acknowledged_at.is_some())
                    });
                    let room = state::MAX_MESSAGES.saturating_sub(current.messages.len());
                    if room == 0 {
                        report.hold_if(queue, "mailbox_full", |_| true);
                    }
                    let cap = usize::from(opts.jobs)
                        .min(limit - report.attempted)
                        .min(room);
                    // A worker in flight may already own a ledger reservation.
                    // Count it exactly once and leave open slots available for
                    // independent accounts without waiting for a slow peer.
                    let Ok(snapshot) = Ledger::load(state) else {
                        // Start nothing without a ledger, but keep in-flight results.
                        report.hold_if(queue, "capacity_unreadable", |_| true);
                        continue;
                    };
                    let mut slots = Map::<u32>::new();
                    let others = snapshot
                        .pending
                        .iter()
                        .filter(|(id, _)| !active.contains_key(*id))
                        .flat_map(|(_, r)| &r.groups);
                    for group in active
                        .values()
                        .map(|w| &pool.resources[*w].group)
                        .chain(others)
                    {
                        *slots.entry(group.clone()).or_default() += 1;
                    }
                    while active.len() < cap {
                        let Some(index) = queue.iter().position(|r| {
                            let group = &pool.resources[r.worker].group;
                            slots.get(group).copied().unwrap_or(0) < pool.groups[group].slots
                                && !pool.waits(r.worker, &slots)
                                && (ready.contains(r.worker.as_str())
                                    || !active.values().any(|w| *w == r.worker.as_str()))
                        }) else {
                            break;
                        };
                        let request = queue.remove(index).unwrap();
                        // A turn started elsewhere since selection must not use the allowance.
                        let held = match request.prior(state, &dir, &snapshot, &current.pool_sha256)
                        {
                            // An earlier reply in this pass may have used up the capacity.
                            Ok(Prior::Fresh) => request.unavailable(pool, &snapshot, opts),
                            Ok(Prior::Held(reason)) => Some(reason),
                            Ok(Prior::Receipt) => Some("existing_turn"),
                            Err(_) => Some("invalid_state"),
                        };
                        if let Some(reason) = held {
                            report.record(request.hold(reason), false);
                            continue;
                        }
                        *slots
                            .entry(pool.resources[request.worker].group.clone())
                            .or_default() += 1;
                        active.insert(request.run.clone(), request.worker.as_str());
                        let done = done.clone();
                        crate::transport::beside(scope, move || {
                            let row = std::panic::catch_unwind(|| {
                                request.attempt(pool, state, opts, false)
                            })
                            .unwrap_or_else(|_| request.hold("interrupted"));
                            let _ = done.send((request.run, request.worker, row));
                        });
                    }
                }
            }
            if active.is_empty() {
                break;
            }
            let (id, worker, row) = results.recv()?;
            active.remove(&id);
            // Nothing was spent, so do not check this worker again in this pass, unless it was
            // only this request that it cannot take.
            let refused = row["status"] != "verified"
                && row["reason"] != TOO_LONG
                && row["units"].as_u64().unwrap_or_default() == 0;
            report.record(row, true);
            if refused {
                report.hold_if(queue, "worker_unavailable", |r| r.worker == worker);
            } else {
                ready.insert(worker.as_str());
            }
        }
        Ok(())
    })
}

pub(super) fn run(pool: &Pool, state: &Path, opts: Options) -> Result<Value> {
    ensure!(opts.permissions.live, "team work requires --live");
    let team = get(pool, state)?;
    ensure!(
        opts.revision
            .is_none_or(|revision| revision == team.revision),
        "team changed (now at revision {}), run `spool team status` and review the selected requests again",
        team.revision
    );
    ensure!(team.share_all, "team sharing is disabled");
    let limit = usize::from(opts.limit);
    let messages = opts
        .message
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    ensure!(
        messages.len() == opts.message.len()
            && messages.len() <= limit
            && messages.iter().all(|id| key(id)),
        "select distinct message IDs within the pass limit"
    );
    let mut workers = Map::new();
    for id in &opts.agent {
        let worker = team
            .agent(id)?
            .worker
            .as_ref()
            .context("select worker-backed team members")?;
        ensure!(
            pool.resources.get(worker).is_some_and(|r| !r.disabled)
                && !matches!(id.as_str(), OPERATOR | LEADER)
                && workers.insert(id.clone(), worker).is_none(),
            "select distinct enabled team workers"
        );
    }
    let ordered = team.bus.ordered(&team.messages);
    let selected = ordered
        .iter()
        .filter(|(id, m)| {
            m.is_operator_request()
                && m.acknowledged_at.is_none()
                && !id.starts_with("inbound-")
                && workers.contains_key(&m.to)
                && (messages.is_empty() || messages.contains(id.as_str()))
        })
        .collect::<Vec<_>>();
    // Check the whole reviewed set before any recovery, claim, poll or probe.
    // Committing a reply advances the revision without widening this snapshot.
    let found = selected
        .iter()
        .map(|(id, _)| id.as_str())
        .collect::<BTreeSet<_>>();
    let unmatched = messages.difference(&found).copied().collect::<Vec<_>>();
    ensure!(
        unmatched.is_empty(),
        "not pending from the operator to a selected worker: {}. Check team status, then correct --message or --agent",
        unmatched.join(", ")
    );
    let eligible = selected.len();
    let dir = state::directory(state, pool, false)?;
    respond::exists(&state.join("runs"))?;
    let ledger = Ledger::load(state)?;
    let mut queue = VecDeque::new();
    let mut report = Report::default();
    for (key, message) in selected {
        let worker = workers[&message.to];
        let (run, reply) = respond::names(&team.pool_sha256, key)?;
        let request = Request {
            key,
            message,
            worker,
            run,
        };
        let row = match request.prior(state, &dir, &ledger, &team.pool_sha256) {
            Err(_) => request.hold("invalid_state"),
            _ if team.messages.contains_key(&reply) => request.hold("reply_conflict"),
            Ok(Prior::Held(reason)) => request.hold(reason),
            // A damaged receipt stays pending. It must not use up the allowance.
            Ok(Prior::Receipt) => request.attempt(pool, state, &opts, true),
            Ok(Prior::Fresh) => {
                if let Some(reason) = request.unavailable(pool, &ledger, &opts) {
                    request.hold(reason)
                } else {
                    queue.push_back(request);
                    continue;
                }
            }
        };
        report.record(row, false);
    }
    drain(pool, state, &opts, &mut queue, &mut report)?;
    let place = |row: &Value| ordered.iter().position(|(id, _)| row["message_id"] == **id);
    report.results.sort_by_cached_key(place);
    // This report keeps what a worker says to itself. Asked alone, it says why it refused.
    let refused = |row: &&Value| row["reason"] == "admission_or_claim";
    let refused = report.results.iter().find(refused);
    let next = refused
        .and_then(|row| row["message_id"].as_str())
        .map(|id| {
            let may = &opts.permissions;
            let all_in = if may.all_in { " --all-in" } else { "" };
            let allow: Vec<_> = may.allow.iter().map(String::as_str).collect();
            let allow = match &*allow {
                [] => String::new(),
                some => format!(" --allow {}", some.join(",")),
            };
            format!(
                "`spool team respond --id {id}{all_in}{allow} --live` asks for {id} alone, and \
                 says why if nobody can take it"
            )
        });
    let mut out = json!({
        "version":1,"pool_sha256":team.pool_sha256,"revision":team.revision,
        "jobs":opts.jobs,"limit":opts.limit,"eligible":eligible,"attempted":report.attempted,
        "verified":report.verified,"restored":report.restored,"held":report.held,
        "deferred":queue.len(),"units":report.units,"omitted":report.omitted,"results":report.results
    });
    if let Some(next) = next {
        out["next"] = json!(next);
    }
    Ok(out)
}
