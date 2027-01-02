//! One call of an agent that helps another project. It belongs to no job, but it is on the
//! books of this factory as every other call, and so is what its end says about the agent.
use super::{CALL_MS, Options, weekly};
use crate::{
    Permissions, engine, health, leftover,
    rests::{self, UNREAD_MS},
    sign_ins,
    spec::{Map, Pool, Reply, hash},
    store::{self, Ledger, Reservation, now},
    transport,
};
use anyhow::Result;
use std::{collections::BTreeSet, path::Path, slice::from_ref, time::Instant};

/// Who may help, and who cannot now.
pub(super) struct Helpers<'a> {
    pub all: Vec<&'a String>,
    ready: BTreeSet<&'a String>,
    away: BTreeSet<&'a String>,
}

impl<'a> Helpers<'a> {
    pub(super) fn new(all: Vec<&'a String>) -> Self {
        Self {
            all,
            ready: BTreeSet::new(),
            away: BTreeSet::new(),
        }
    }

    /// It took no call, so the next one is asked for as long as this command runs.
    pub(super) fn leaves(&mut self, helper: &'a String) {
        self.away.insert(helper);
    }

    /// The first one that `fits`, has room for a call and says that it is ready, and by when
    /// the call has to end. Nobody hears of an issue before that.
    pub(super) fn next(
        &mut self,
        pool: &Pool,
        state: &Path,
        options: &Options,
        fits: impl Fn(&String) -> bool,
    ) -> Result<Option<(&'a String, u64)>> {
        loop {
            let there = self.all.iter();
            let there = there.filter(|id| !self.away.contains(*id) && fits(id));
            let there: Vec<_> = there.copied().collect();
            let Some((id, end)) = free(pool, state, &there, options)? else {
                return Ok(None);
            };
            if self.ready.contains(id) || is_ready(pool, state, id) {
                self.ready.insert(id);
                return Ok(Some((id, end)));
            }
            self.away.insert(id);
        }
    }

    /// Why there is none.
    pub(super) fn why(&self, pool: &Pool, state: &Path, options: &Options) -> Result<&'static str> {
        let there = self.all.iter().filter(|id| !self.away.contains(*id));
        let there: Vec<_> = there.copied().collect();
        let all = Options {
            use_plan: true,
            ..Options::default()
        };
        Ok(match free(pool, state, &there, &all)? {
            Some(_) if options.standing => {
                "No agent has room for a job. Of a plan this takes only what the forecast in `spool usage` expects to expire unused, and no more than you allowed in a week. After a job it waits until the plan is read again."
            }
            Some(_) => {
                "No agent has room for a job. Of a plan this takes only what the forecast in `spool usage` expects to expire unused, unless you add --use-plan."
            }
            None => {
                "No agent can take a job now. `spool usage` shows what is left of each, and `spool doctor --all-in --live` whether it is ready."
            }
        })
    }
}

/// The first of these that has room for a call, and by when the call has to end.
fn free<'a>(
    pool: &Pool,
    state: &Path,
    helpers: &[&'a String],
    options: &Options,
) -> Result<Option<(&'a String, u64)>> {
    let (at, ledger) = (now(), Ledger::load(state)?);
    let unused = leftover::unused(pool, state, &ledger, at);
    Ok(helpers.iter().find_map(|&id| {
        let name = &pool.resources[id].group;
        let group = &pool.groups[name];
        if options.standing && !weekly::within(state, name, options.most) {
            return None;
        }
        let any_time = options.use_plan || group.billing == "local";
        let end = if any_time {
            u64::MAX
        } else {
            *unused.get(name)?
        };
        if !sign_ins::may(&ledger, pool, id, at) {
            return None;
        }
        ledger.clone().stage_at(pool, from_ref(id), at).ok()?;
        Some((id, end.min(group.expires_at.unwrap_or(u64::MAX))))
    }))
}

/// A worker without a probe can only show it with a call.
fn is_ready(pool: &Pool, state: &Path, id: &String) -> bool {
    if !pool.resources[id].probe {
        return true;
    }
    let live = Permissions {
        live: true,
        allow: vec!["subscription".into(), "credit".into()],
        ..Default::default()
    };
    let ledger = Ledger::load(state).unwrap_or_default();
    let one = std::iter::once(id);
    let seen = health::inspect_dispatch(pool, state, &live, one, &ledger, &Map::new());
    seen.get(id).is_some_and(health::Observation::ready)
}

pub(super) enum Answer {
    Reply(Reply),
    /// It answered, but nobody can use that.
    Unusable,
    /// It broke off, maybe because of the issue.
    Failed,
    /// It ended before it can have read the issue.
    Broke,
    /// Its provider took no call. Nobody worked on the issue.
    Refused,
}

/// The same for whoever only wants the answer.
pub(super) fn ask(
    pool: &Pool,
    state: &Path,
    worker: &String,
    end: u64,
    request: &[u8],
) -> Result<Option<Reply>> {
    Ok(match call(pool, state, worker, end, request)? {
        Answer::Reply(reply) => Some(reply),
        _ => None,
    })
}

/// Ask one agent once.
pub(super) fn call(
    pool: &Pool,
    state: &Path,
    worker: &String,
    end: u64,
    request: &[u8],
) -> Result<Answer> {
    let mut resource = pool.resources[worker].clone();
    let ledger = Ledger::load(state).ok();
    if let Some(old) = ledger.and_then(|all| crate::rehearsal::fits(&all, pool, worker)) {
        resource.command.extend(["--release".into(), old]);
    }
    let run = format!("contribute-{}", &hash(&(now(), std::process::id()))?[..24]);
    let with = hash(pool)?;
    let mut booked = false;
    store::change(state, |ledger| {
        let at = now();
        if let Ok(groups) = ledger.stage_at(pool, from_ref(worker), at) {
            let call = Reservation {
                groups,
                step: 0,
                role: "writer".into(),
                total_units: u64::from(resource.units),
                until: Some(at + CALL_MS / 1000 + 60),
                first: false,
            };
            booked = ledger.pending.insert(run.clone(), call).is_none();
            rests::sent(ledger, &with);
        }
        Ok(())
    })?;
    if !booked {
        return Ok(Answer::Refused);
    }
    let time = CALL_MS.min(end.saturating_sub(now()).saturating_mul(1000));
    let began = Instant::now();
    let out = transport::worker(&resource, Some((request, time.max(1))), None, None);
    let ms = began.elapsed().as_millis() as u64;
    // Somebody ended it, so how it went says nothing about the agent.
    let stopped = transport::interrupted();
    let (mut answer, limit, signed_in) = heard(out.ok(), ms);
    if let Answer::Reply(reply) = &mut answer {
        let files = serde_json::from_slice::<serde_json::Value>(request)
            .ok()
            .and_then(|asked| asked.get("files").cloned());
        let had = |path: &str, key: &str| {
            files
                .as_ref()
                .and_then(|files| files.get(path))
                .and_then(|text| text.as_str())
                .is_some_and(|text| text.contains(key))
        };
        if reply.keep_keys(&resource, had).is_some() {
            answer = Answer::Unusable;
        }
    }
    store::change(state, |ledger| {
        ledger.pending.remove(&run);
        if stopped {
            return Ok(());
        }
        let group = &resource.group;
        if let Some(said) = &limit {
            if said.of.is_some() {
                ledger.pause_worker(worker, said.resets_at, now());
            } else {
                crate::extra::refused(ledger, pool, group, said.resets_at, now());
                ledger.pause_group(pool, worker, said.resets_at, now());
            }
        }
        if let Some(works) = signed_in {
            sign_ins::heard(ledger, pool, worker, works);
        }
        let answered = match answer {
            Answer::Reply(_) => Some(true),
            Answer::Failed | Answer::Broke => Some(false),
            Answer::Unusable | Answer::Refused => None,
        };
        rests::heard(ledger, &with, worker, "contribute", answered, ms);
        if answered == Some(true) {
            crate::extra::worked(ledger, pool, group, now());
        }
        Ok(())
    })?;
    Ok(answer)
}

/// What the end of a call says: about the issue, about a limit, and about the sign-in.
fn heard(
    out: Option<transport::Output>,
    ms: u64,
) -> (Answer, Option<engine::Receipt>, Option<bool>) {
    let broke = if ms < UNREAD_MS {
        Answer::Broke
    } else {
        Answer::Failed
    };
    let Some(out) = out else {
        return (broke, None, None);
    };
    if out.success {
        return match transport::object(&out.stdout) {
            Some(reply) => (Answer::Reply(reply), None, Some(true)),
            None => (Answer::Unusable, None, None),
        };
    }
    if let Some(said) = engine::confirmed_pause(out.code, &out.stdout) {
        return (Answer::Refused, Some(said), Some(true));
    }
    let said = |status| engine::receipt(&out.stdout, status);
    match out.code {
        Some(65) if said("edit_rejected").is_some() => (Answer::Unusable, None, Some(true)),
        Some(66) if said("proposal_rejected").is_some() => (Answer::Unusable, None, None),
        Some(67) if said("dispatch_declined").is_some() => (Answer::Refused, None, None),
        Some(68)
            if said("worker_stopped")
                .is_some_and(|said| said.stage.as_deref() == Some("signed_out")) =>
        {
            (Answer::Refused, None, Some(false))
        }
        _ => (broke, None, None),
    }
}
