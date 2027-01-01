//! What the places of the agents did in each hour: at work, or idle and why. A
//! shift looks every two seconds and only keeps the sums, because afterwards
//! nobody can tell why a free place got no job.
use super::DAY;
use crate::{
    health,
    queue::{Queue, Status},
    report::countdown,
    spec::{Map, Pool, read},
    store::{Ledger, now, run_dir, save},
};
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    time::{Duration, Instant, UNIX_EPOCH},
};

const FILE: &str = "queue/places.json";
const LOOK: Duration = Duration::from_secs(2);
/// A job that starts can have its call at once, and the time until the next look counts as
/// what the last one saw. So the first look after a start comes this soon, and each later
/// one after twice the time.
const START: Duration = Duration::from_millis(100);
const SAVE: Duration = Duration::from_secs(60);
const HOUR_MS: u64 = 3_600_000;
/// Hours kept, a week and today.
const HOURS: u64 = 8 * 24;

pub(crate) const WORKS: &str = "works";
const NO_JOB: &str = "no_job";
/// Idle time that could have been used.
const OPEN_ISSUE: &str = "open_issue";
const RAN: &str = "ran";
/// Why a shift gives out no more jobs.
pub(crate) const NEW_VERSION: &str = "new_version";
pub(crate) const SHIFT_ENDS: &str = "shift_ends";
/// Why a job that could start leaves a free place empty.
pub(crate) const WAITS_FOR_QUICKER: &str = "waits_for_quicker";
pub(crate) const STANDS_BACK: &str = "stands_back";
/// What a place does, by the word in the file.
const DOES: [(&str, &str); 20] = [
    (WORKS, "at work"),
    ("starts", "held for a job that runs its first check"),
    ("lost", "held by a call that nobody heard from again"),
    (NO_JOB, "no job was waiting"),
    (
        OPEN_ISSUE,
        "no job was waiting, but open issues with the loop's label were there",
    ),
    ("no_fitting_job", "no waiting job may go there"),
    ("limit", "its allowance is used up"),
    ("off", "turned off"),
    (
        "unreadable",
        "nobody could read what is left of its allowance",
    ),
    ("unreachable", "signed out or out of reach"),
    ("full_disk", "the disk where it works is full"),
    (
        "too_many_jobs",
        "as many jobs ran as the queue may run at once",
    ),
    (WAITS_FOR_QUICKER, "the job waited for a quicker agent"),
    (
        STANDS_BACK,
        "a model of your own left the job to a plan that was only busy",
    ),
    ("gave_share", "the credit gave its share for the day"),
    (
        "kept",
        "the last tenth of the plan is kept for judges and urgent jobs",
    ),
    (
        NEW_VERSION,
        "the shift let its calls end for a new version of Spool",
    ),
    (SHIFT_ENDS, "the shift was over and only finished its jobs"),
    ("paused", "the queue was paused"),
    ("other", "for no reason that Spool knows"),
];

/// What a place does that no code can shorten, why jobs wait then, and what helps.
const BEYOND: [(&str, &str, &str); 7] = [
    (
        WORKS,
        "every agent had its hands full",
        "Another plan, more places or a model of your own would help",
    ),
    (
        "limit",
        "the plans with a free place were used up",
        "Another plan or a model of your own would help, or a higher limit in the pool",
    ),
    (
        "off",
        "the agents with a free place are turned off",
        "Turn one of them on",
    ),
    (
        "unreadable",
        "nobody could read what is left of the plans",
        "See what `spool usage` says about them",
    ),
    (
        "unreachable",
        "the agents with a free place are signed out or out of reach",
        "Sign in to them again",
    ),
    (
        "full_disk",
        "the disk where the agents work is full",
        "Make room with `spool storage`",
    ),
    ("paused", "the queue was paused", "Let it go on"),
];

/// Milliseconds by hour, account and what its places did. The account without a name says
/// how long a shift looked.
type Hours = BTreeMap<u64, Map<Map<u64>>>;

/// A job that waits: which accounts may do it, if that is known, and why it does not start
/// although it could.
pub(crate) struct Waiting {
    pub(crate) groups: Option<Vec<String>>,
    pub(crate) on_purpose: Option<&'static str>,
}

pub(crate) struct Places {
    path: PathBuf,
    hours: Hours,
    /// Since the last look: account, what, and how many places.
    now: Vec<(String, &'static str, u64)>,
    looked: Instant,
    /// The time until the next look.
    next: Duration,
    saved: Instant,
}

impl Places {
    pub(crate) fn new(state: &Path) -> Self {
        let path = state.join(FILE);
        Self {
            // A damaged file costs only the past.
            hours: read(&path).unwrap_or_default(),
            path,
            now: vec![],
            looked: Instant::now(),
            next: LOOK,
            saved: Instant::now(),
        }
    }

    pub(crate) fn due(&self) -> bool {
        self.now.is_empty() || self.looked.elapsed() >= self.next
    }

    /// Count the time since the last look, and go on with what they do now. One of them may
    /// just have `begun`.
    pub(crate) fn turn(&mut self, now_do: Vec<(String, &'static str, u64)>, begun: bool) {
        self.next = match now_do.iter().any(|(_, what, _)| *what == "starts") {
            true if begun => START,
            true => (2 * self.next).min(LOOK),
            false => LOOK,
        };
        let now_ms = UNIX_EPOCH.elapsed().unwrap_or_default().as_millis() as u64;
        let looked = Instant::now();
        let elapsed_ms = looked.duration_since(self.looked).as_millis() as u64;
        self.looked = looked;
        self.turn_at(now_ms, elapsed_ms);
        self.now = now_do;
        if self.saved.elapsed() >= SAVE {
            self.keep();
        }
    }

    fn turn_at(&mut self, now_ms: u64, elapsed_ms: u64) {
        // Skip expired hours before walking the interval, even after a long sleep.
        let first = (now_ms / HOUR_MS).saturating_sub(HOURS - 1);
        let mut start = now_ms.saturating_sub(elapsed_ms).max(first * HOUR_MS);
        while start < now_ms {
            let hour = start / HOUR_MS;
            let ms = (now_ms - start).min(HOUR_MS - start % HOUR_MS);
            let ran = (String::new(), RAN, 1);
            let ran = (!self.now.is_empty()).then_some(&ran);
            for (group, what, places) in self.now.iter().chain(ran) {
                let row = self
                    .hours
                    .entry(hour)
                    .or_default()
                    .entry(group.clone())
                    .or_default();
                *row.entry((*what).into()).or_default() += ms * places;
            }
            start += ms;
        }
    }

    /// What cannot be written now comes along the next time.
    fn keep(&mut self) {
        self.saved = Instant::now();
        let first = (now() / 3600).saturating_sub(HOURS);
        self.hours.retain(|hour, _| *hour > first);
        _ = save(&self.path, &self.hours);
    }
}

impl Drop for Places {
    fn drop(&mut self) {
        self.turn(vec![], false);
        self.keep();
    }
}

/// How long the places of each account were at work.
pub(crate) struct Worked {
    hours: Hours,
    at: u64,
    /// The part of the time in which a shift ran, for a queue that works only at night. One
    /// that paused for days goes on longer than that.
    pub(crate) ran: f64,
}

impl Worked {
    pub(crate) fn load(state: &Path, at: u64) -> Self {
        Self::new(read(&state.join(FILE)).unwrap_or_default(), at)
    }

    pub(crate) fn new(hours: Hours, at: u64) -> Self {
        // An older version did not note how long it looked.
        let looked = |(hour, all): (&u64, &Map<Map<u64>>)| Some((*hour, *all.get("")?.get(RAN)?));
        let looked: Vec<_> = hours.iter().filter_map(looked).collect();
        let first = looked.first().map_or(at, |(hour, _)| hour * 3600);
        let ran = looked.iter().map(|(_, ms)| ms).sum::<u64>() as f64 / 1000.0;
        let ran = (ran / at.saturating_sub(first).max(1) as f64).clamp(0.25, 1.0);
        Self { hours, at, ran }
    }

    /// The hours of all calls of this account together, between two times.
    pub(crate) fn hours(&self, group: &str, from: u64, to: u64) -> f64 {
        let hours = self.hours.range(from / 3600..=to / 3600);
        let part = |(hour, all): (&u64, &Map<Map<u64>>)| {
            let works = *all.get(group)?.get(WORKS)? as f64 / HOUR_MS as f64;
            // Of the hour that is not over yet, only what has gone by is written down.
            let (start, end) = (hour * 3600, (hour + 1) * 3600);
            let long = self.at.clamp(start + 1, end) - start;
            let both = to.min(start + long).saturating_sub(from.max(start));
            Some(works * both as f64 / long as f64)
        };
        hours.filter_map(part).sum()
    }
}

/// What keeps every worker of an account from a call, whatever waits.
fn held(pool: &Pool, ledger: &Ledger, group: &str, at: u64) -> Option<&'static str> {
    let own = &pool.groups[group];
    let spent = ledger.spent.get(group).copied().unwrap_or(0);
    let mut why = None;
    for (id, worker) in pool.resources.iter().filter(|(_, r)| r.group == group) {
        let units = u64::from(worker.units);
        let left = |id: &String| match ledger.usage.remaining(pool, id, at) {
            Ok(left) if left >= units => None,
            Ok(_) => Some("limit"),
            Err(_) => Some("unreadable"),
        };
        let unread = |id: &&String| ledger.unavailable.contains(*id);
        let one = if worker.disabled || ledger.off.contains(id) {
            Some("off")
        } else if worker.computer().is_some_and(|c| ledger.full.contains(c)) {
            Some("full_disk")
        } else if ledger.paused_until(group, at).is_some()
            || own.limit.saturating_sub(spent) < units
            || own.expires_at.is_some_and(|end| end <= at)
        {
            Some("limit")
        } else if pool.limits(worker).any(|id| unread(&id)) {
            Some("unreadable")
        } else {
            pool.limits(worker).find_map(left)
        };
        // One of them can still work. What another lacks says more than a switch.
        match one {
            None => return None,
            Some("off") if why.is_some() => {}
            one => why = one,
        }
    }
    why
}

/// The accounts that get no job because nobody could read what is left of them.
pub(crate) fn unread<'a>(pool: &'a Pool, ledger: &Ledger, at: u64) -> Vec<&'a String> {
    let unread = |id: &&String| held(pool, ledger, id, at) == Some("unreadable");
    pool.groups.keys().filter(unread).collect()
}

/// What a shift sees when it looks.
pub(crate) struct Look<'a> {
    pub(crate) pool: &'a Pool,
    /// With the jobs under way in it.
    pub(crate) ledger: &'a Ledger,
    /// The accounts that this shift may use, and those that do not answer.
    pub(crate) accounts: BTreeSet<&'a String>,
    pub(crate) silent: BTreeSet<&'a String>,
    /// The runs that somebody still works on.
    pub(crate) running: BTreeSet<&'a String>,
    pub(crate) waiting: Vec<Waiting>,
    /// How many open issues have the label of a loop and nobody works on them.
    pub(crate) issues: usize,
    pub(crate) paused: bool,
    /// Why nothing new begins until the shift is over, if it is about to be.
    pub(crate) over: Option<&'static str>,
    /// No other job may start before one ends.
    pub(crate) full: bool,
}

/// What every place does now.
pub(crate) fn now_do(look: Look) -> Vec<(String, &'static str, u64)> {
    let Look {
        pool,
        ledger,
        mut waiting,
        mut issues,
        ..
    } = look;
    let at = now();
    let mut all: BTreeMap<(String, &'static str), u64> = BTreeMap::new();
    let mut free: Vec<(Option<&str>, &String, u64)> = vec![];
    for id in look.accounts {
        let mut busy = 0;
        for (run, call) in &ledger.pending {
            let what = match call.role.as_str() {
                "projection" => "starts",
                _ if look.running.contains(run) => WORKS,
                _ => "lost",
            };
            let places = call.groups.iter().filter(|g| *g == id).count() as u64;
            busy += places;
            if places > 0 {
                *all.entry((id.clone(), what)).or_default() += places;
            }
        }
        let left = u64::from(crate::extra::places(ledger, pool, id, at)).saturating_sub(busy);
        if left > 0 {
            free.push((held(pool, ledger, id, at), id, left));
        }
    }
    // A job takes one place. So the accounts that could have it come first, and
    // of what is left the others only miss what they could have done.
    free.sort_by_key(|&(held, id, places)| {
        (held.is_some() || look.silent.contains(id), held, id, places)
    });
    for (held, id, places) in free {
        let empty = waiting.is_empty();
        let could = held.is_none() && !look.silent.contains(id) && !look.full;
        for taken in 0..places {
            let fits = |w: &Waiting| w.groups.as_ref().is_none_or(|g| g.contains(id));
            let job = waiting.iter().position(fits).map(|n| waiting.remove(n));
            let why = match (job, held, look.over) {
                _ if look.paused => "paused",
                // The rest of its places would have had nothing to do anyway.
                (None, _, _) if empty || taken > 0 => {
                    // Like a job, an issue is missing at one place only.
                    if could && issues > 0 {
                        issues -= 1;
                        OPEN_ISSUE
                    } else {
                        NO_JOB
                    }
                }
                (None, _, _) => "no_fitting_job",
                (_, Some(held), _) => held,
                _ if look.silent.contains(id) => "unreachable",
                _ if look.full => "too_many_jobs",
                (_, _, Some(why)) => why,
                // The job may go on waiting for another reason, but this place keeps itself.
                _ if ledger.given.contains(id) => "gave_share",
                _ if ledger.last.contains(id) => "kept",
                (Some(job), _, _) => match job.on_purpose {
                    // It is the model that stands back, and no other place.
                    Some(STANDS_BACK) if !pool.stands_in(id) => "other",
                    why => why.unwrap_or("other"),
                },
            };
            *all.entry((id.clone(), why)).or_default() += 1;
        }
    }
    all.into_iter()
        .map(|((id, what), n)| (id, what, n))
        .collect()
}

/// What each idle worker does now, by the same keys as `now_do`. A worker at
/// work is left out. The phrases stay in `DOES`.
pub(crate) fn told(
    pool: &Pool,
    state: &Path,
    ledger: &Ledger,
    permissions: &crate::Permissions,
) -> Result<Map<String>> {
    let queue = Queue::new(state);
    let mut ledger = ledger.clone();
    if permissions.all_in {
        let standing = crate::leftover::standing(pool, state, &ledger, now());
        (ledger.given, ledger.last) = (standing.given, standing.last);
    }
    let ledger = &ledger;
    let entries = queue.active_entries().unwrap_or_default();
    let waiting = entries.iter().filter(|e| {
        matches!(e.status, Status::Queued | Status::Blocked | Status::Paused)
            && !e.behind()
            && !ledger.pending.contains_key(&e.run)
    });
    let waiting = waiting.map(|e| {
        let team = e.binding.as_ref().and(e.action.as_ref());
        let own =
            team.and_then(|id| Some(&pool.resources.get(&pool.actions.get(id)?.writer)?.group));
        Waiting {
            groups: own.map(|group| vec![group.clone()]),
            on_purpose: None,
        }
    });
    let used: Vec<_> = pool
        .resources
        .iter()
        .filter(|(id, r)| !r.disabled && health::authorize(pool, permissions, id).is_ok())
        .map(|(id, _)| id)
        .collect();
    let group = |id: &String| &pool.resources[id].group;
    let accounts: BTreeSet<_> = used.iter().map(|id| group(id)).collect();
    let running: BTreeSet<_> = ledger
        .pending
        .keys()
        .filter(|run| {
            entries.iter().any(|e| e.run == **run)
                || run_dir(state, run).is_ok_and(|dir| crate::activity::alive(&dir))
        })
        .collect();
    let at = now();
    let busy = entries.iter().any(|e| {
        matches!(e.status, Status::Running | Status::Uncertain)
            || ledger.pending.contains_key(&e.run)
    });
    let full = busy && ledger.pending.len() >= crate::extra::all(ledger, pool, at);
    let seen = now_do(Look {
        pool,
        ledger,
        silent: BTreeSet::new(),
        accounts,
        running,
        waiting: waiting.collect(),
        issues: crate::queue::improve::still::waiting_issues(state),
        paused: queue.paused().unwrap_or(false),
        over: if queue.hold().ok().flatten().is_some() {
            Some(NEW_VERSION)
        } else if queue.stopping().unwrap_or(false) {
            Some(SHIFT_ENDS)
        } else {
            None
        },
        full,
    });
    let mut why = Map::new();
    for (id, worker) in &pool.resources {
        if worker.disabled || ledger.off.contains(id) {
            why.insert(id.clone(), "off".into());
            continue;
        }
        let works = entries.iter().any(|e| {
            e.writer.as_deref() == Some(id.as_str())
                && (matches!(e.status, Status::Running | Status::Uncertain)
                    || ledger.pending.contains_key(&e.run))
        });
        if works {
            continue;
        }
        let idle = |what: &&str| !matches!(*what, WORKS | "starts" | "lost");
        let rows = seen
            .iter()
            .filter(|(group, what, _)| group == &worker.group && idle(what));
        let pick = rows
            .clone()
            .find(|(_, what, _)| *what == OPEN_ISSUE)
            .or_else(|| rows.max_by_key(|(_, _, n)| *n));
        if let Some((_, what, _)) = pick {
            why.insert(id.clone(), (*what).into());
        }
    }
    Ok(why)
}

/// Why jobs waited for an agent in the last day, where no code of a project can change
/// that, and what a person can do about it.
pub(crate) fn beyond(report: &Value) -> Option<(&'static str, &'static str)> {
    let rows = report["places"].as_array()?;
    let ms = |row: &&Value| row["ms"].as_u64().unwrap_or(0);
    let whole: u64 = rows.iter().map(|row| ms(&row)).sum();
    // Below a tenth of the time it is not what matters.
    let busy = |row: &&Value| row["does"] == WORKS && 10 * ms(row) >= 9 * whole;
    // A place was free, and a job waited beside it.
    let beside = |row: &&Value| {
        ![WORKS, NO_JOB, OPEN_ISSUE]
            .iter()
            .any(|does| row["does"] == *does)
    };
    let idle: u64 = rows.iter().filter(beside).map(|row| ms(&row)).sum();
    let most = || rows.iter().filter(beside).max_by_key(ms);
    let most = most().filter(|row| 2 * ms(row) > idle && 10 * ms(row) >= whole);
    let most = rows.iter().find(busy).or(most)?;
    let (_, because, help) = BEYOND.iter().find(|(id, ..)| most["does"] == *id)?;
    Some((because, help))
}

/// What the places did in the last day, by account.
pub(crate) fn report(state: &Path) -> Result<Value> {
    let path = state.join(FILE);
    if !path.try_exists()? {
        return Ok(Value::Null);
    }
    let mut hours: Hours = read(&path)?;
    let hours = hours.split_off(&((now() - DAY) / 3600 + 1));
    let mut sum = Map::<u64>::new();
    let mut accounts = Map::<Map<u64>>::new();
    // An older version did not note how long it looked.
    let looked = |hour: &Map<Map<u64>>| hour.get("")?.get(RAN).copied();
    let ran = hours.values().map(looked).sum::<Option<u64>>();
    let rows = hours.into_values().flatten();
    for (group, row) in rows.filter(|(group, _)| !group.is_empty()) {
        for (what, ms) in row {
            *sum.entry(what.clone()).or_default() += ms;
            *accounts
                .entry(group.clone())
                .or_default()
                .entry(what)
                .or_default() += ms;
        }
    }
    let rows = |did: &Map<u64>| {
        let whole = did.values().sum::<u64>().max(1);
        let known = DOES
            .iter()
            .filter_map(|(id, what)| Some((id, what, *did.get(*id)?)));
        let mut rows: Vec<_> = known.collect();
        rows.sort_by_key(|(id, _, ms)| (**id != WORKS, std::cmp::Reverse(*ms)));
        let row = |(id, what, ms): &(&&str, &&str, u64)| json!({"does":id, "what":what, "ms":ms, "share_bps":ms * 10_000 / whole});
        rows.iter().map(row).collect::<Vec<_>>()
    };
    let whole = sum.values().sum::<u64>();
    if whole == 0 {
        return Ok(Value::Null);
    }
    let all = rows(&sum);
    let work = sum.get(WORKS).copied().unwrap_or(0) * 100 / whole;
    let long = ran.map_or("time".into(), |ms| countdown((ms / 1000).max(1)));
    let of = format!("the {long} that the queue ran in the last day");
    let mut says = format!("The places of the agents were at work for {work}% of {of}.");
    if let Some(most) = all.iter().find(|row| row["does"] != WORKS) {
        let share = most["share_bps"].as_u64().unwrap_or(0) / 100;
        let what = most["what"].as_str().unwrap_or_default();
        says += &format!(" Most of the rest, {share}%: {what}.");
    }
    let accounts = accounts
        .iter()
        .map(|(id, did)| json!({"account":id, "ms":did.values().sum::<u64>(), "places":rows(did)}));
    Ok(
        json!({"says":says, "of":of, "ran_ms":ran, "ms":whole, "places":all, "accounts":accounts.collect::<Vec<_>>()}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Reservation;

    fn pool() -> Pool {
        let worker = |group: &str| json!({"group":group, "command":["true"], "units":1, "context_bytes":8192});
        let group = |slots: u8| json!({"billing":"local", "slots":slots, "limit":10});
        serde_json::from_value(json!({"version":1, "default":"a",
            "resources":{"a":worker("a"), "b":worker("b"), "c":worker("c")},
            "groups":{"a":group(3), "b":group(2), "c":group(1)},
            "actions":{"a":{"writer":"a"}, "b":{"writer":"b"}, "c":{"writer":"c"}}}))
        .unwrap()
    }

    fn call(group: &str, role: &str) -> Reservation {
        Reservation {
            groups: vec![group.into()],
            step: 1,
            role: role.into(),
            total_units: 1,
            until: None,
            first: false,
        }
    }

    fn waits(groups: &[&str], on_purpose: bool) -> Waiting {
        let groups = groups.iter().map(|g| (*g).to_owned()).collect();
        Waiting {
            groups: Some(groups),
            on_purpose: on_purpose.then_some(WAITS_FOR_QUICKER),
        }
    }

    #[test]
    fn what_was_at_work_between_two_times_counts_in_part() {
        let hours =
            |ms: u64| json!({"":{"ran":ms / 2}, "a":{"works":ms, "limit":7}, "b":{"limit":ms}});
        // What an older version wrote does not say how long a shift ran.
        let old = json!({"a":{"works":HOUR_MS}});
        let kept =
            json!({"4":old, "10":hours(2 * HOUR_MS), "11":hours(HOUR_MS), "12":hours(HOUR_MS)});
        let at = 12 * 3600 + 1800;
        let worked = Worked::new(serde_json::from_value(kept).unwrap(), at);
        assert_eq!(worked.hours("a", 10 * 3600, 11 * 3600), 2.0);
        assert_eq!(worked.hours("a", 10 * 3600 + 1800, 11 * 3600 + 900), 1.25);
        // Half of the last hour has gone by, with two at once.
        assert_eq!(worked.hours("a", 12 * 3600, at), 1.0);
        assert_eq!(worked.hours("a", at - 900, at), 0.5);
        assert_eq!(worked.hours("b", 0, at), 0.0);
        // A shift ran for two of the two and a half hours.
        assert_eq!(worked.ran, 0.8);
        assert_eq!(Worked::new(Hours::new(), at).ran, 0.25);
    }

    #[test]
    fn every_place_is_at_work_or_says_why_not() {
        let pool = pool();
        let mut ledger = Ledger::default();
        let here = "here".to_owned();
        ledger.pending.insert(here.clone(), call("a", "writer"));
        ledger.pending.insert("gone".into(), call("a", "writer"));
        let see = |ledger: &Ledger, waiting: Vec<Waiting>, full: bool| {
            let all = now_do(Look {
                pool: &pool,
                ledger,
                accounts: pool.groups.keys().collect(),
                silent: BTreeSet::new(),
                running: BTreeSet::from([&here]),
                waiting,
                issues: 0,
                paused: false,
                over: None,
                full,
            });
            let all = all.iter().map(|(id, what, n)| format!("{id} {n} {what}"));
            all.collect::<Vec<_>>()
        };
        assert_eq!(
            see(&ledger, vec![], false),
            [
                "a 1 lost",
                "a 1 no_job",
                "a 1 works",
                "b 2 no_job",
                "c 1 no_job"
            ]
        );
        // One job is missing at one place only, however many could have it.
        ledger.off.insert("c".into());
        let two = || vec![waits(&["b", "c"], true), waits(&["c"], false)];
        assert_eq!(
            see(&ledger, two(), false),
            [
                "a 1 lost",
                "a 1 no_fitting_job",
                "a 1 works",
                "b 1 no_job",
                "b 1 waits_for_quicker",
                "c 1 off"
            ]
        );
        // Whoever has used up what it has is no reason while nothing waits.
        ledger.off.clear();
        ledger.spent.insert("b".into(), 10);
        let one = || vec![waits(&["b"], false)];
        assert_eq!(
            see(&ledger, one(), true)[3..],
            ["b 1 limit", "b 1 no_job", "c 1 no_fitting_job"]
        );
        ledger.spent.clear();
        assert_eq!(
            see(&ledger, one(), true)[3..],
            ["b 1 no_job", "b 1 too_many_jobs", "c 1 no_job"]
        );
    }

    #[test]
    fn a_place_that_is_kept_or_stands_back_does_not_wait_for_a_quicker_agent() {
        let mut pool = pool();
        for id in ["a", "b"] {
            pool.groups.get_mut(id).unwrap().billing = "subscription".into();
        }
        let see = |ledger: &Ledger, why| {
            let job = |id: &str| Waiting {
                groups: Some(vec![id.into()]),
                on_purpose: Some(why),
            };
            let all = now_do(Look {
                pool: &pool,
                ledger,
                accounts: pool.groups.keys().collect(),
                silent: BTreeSet::new(),
                running: BTreeSet::new(),
                waiting: ["a", "b", "c"].map(job).into(),
                issues: 0,
                paused: false,
                over: None,
                full: false,
            });
            let all = all.into_iter().filter(|(_, what, _)| *what != NO_JOB);
            all.map(|(_, what, _)| what).collect::<Vec<_>>()
        };
        let mut ledger = Ledger::default();
        assert_eq!(see(&ledger, WAITS_FOR_QUICKER), [WAITS_FOR_QUICKER; 3]);
        // The jobs wait for a plan. Only the model of one's own leaves them to it.
        assert_eq!(see(&ledger, STANDS_BACK), ["other", "other", STANDS_BACK]);
        ledger.given.insert("a".into());
        ledger.last.insert("b".into());
        for why in [WAITS_FOR_QUICKER, STANDS_BACK] {
            assert_eq!(see(&ledger, why), ["gave_share", "kept", why]);
        }
    }

    #[test]
    fn responsive_places_and_waiting_priority_determine_attribution() {
        let pool = pool();
        let mut ledger = Ledger::default();
        let here = "here".to_owned();
        let see = |ledger: &Ledger, silent: BTreeSet<&String>, waiting: Vec<Waiting>| {
            let all = now_do(Look {
                pool: &pool,
                ledger,
                accounts: pool.groups.keys().collect(),
                silent,
                running: BTreeSet::from([&here]),
                waiting,
                issues: 0,
                paused: false,
                over: None,
                full: false,
            });
            all.iter()
                .map(|(id, what, n)| format!("{id} {n} {what}"))
                .collect::<Vec<_>>()
        };
        // A silent group sorts before the responsive one by name.
        assert_eq!(
            see(
                &ledger,
                BTreeSet::from([pool.groups.get_key_value("a").unwrap().0]),
                vec![waits(&["a", "b"], true)],
            ),
            [
                "a 3 no_job",
                "b 1 no_job",
                "b 1 waits_for_quicker",
                "c 1 no_job",
            ]
        );
        // Removing a job must not move the last one ahead of an earlier fit.
        ledger.pending.insert(here.clone(), call("b", "writer"));
        assert_eq!(
            see(
                &ledger,
                BTreeSet::new(),
                vec![
                    waits(&["a"], false),
                    waits(&["b", "c"], true),
                    waits(&["b"], false),
                ],
            ),
            [
                "a 2 no_job",
                "a 1 other",
                "b 1 waits_for_quicker",
                "b 1 works",
                "c 1 no_fitting_job",
            ]
        );
    }

    #[test]
    fn a_place_says_when_nothing_begins_because_the_shift_is_about_to_end() {
        let pool = pool();
        let mut ledger = Ledger::default();
        // What keeps an account from work in any case says more.
        ledger.off.insert("c".into());
        for over in [NEW_VERSION, SHIFT_ENDS] {
            let all = now_do(Look {
                pool: &pool,
                ledger: &ledger,
                accounts: pool.groups.keys().collect(),
                silent: BTreeSet::new(),
                running: BTreeSet::new(),
                waiting: vec![
                    waits(&["a"], false),
                    waits(&["b"], true),
                    waits(&["c"], false),
                ],
                issues: 0,
                paused: false,
                over: Some(over),
                full: false,
            });
            let all: Map<u64> = all
                .into_iter()
                .map(|(id, what, n)| (format!("{id} {what}"), n))
                .collect();
            let row = |id: &str, what: &str, n| (format!("{id} {what}"), n);
            assert_eq!(
                all,
                Map::from([
                    row("a", over, 1),
                    row("a", NO_JOB, 2),
                    row("b", over, 1),
                    row("b", NO_JOB, 1),
                    row("c", "off", 1),
                ])
            );
        }
    }

    #[test]
    fn an_idle_place_says_when_an_open_issue_could_have_been_work() {
        let pool = pool();
        let mut ledger = Ledger::default();
        let c = pool.groups.get_key_value("c").unwrap().0;
        let see = |ledger: &Ledger, waiting: Vec<Waiting>, issues: usize, full: bool| {
            now_do(Look {
                pool: &pool,
                ledger,
                accounts: pool.groups.keys().collect(),
                silent: BTreeSet::from([c]),
                running: BTreeSet::new(),
                waiting,
                issues,
                paused: false,
                over: None,
                full,
            })
        };
        let row = |id: &str, what, n| (id.to_owned(), what, n);
        // Six places are free, and the one of `c` does not answer.
        let none = [
            row("a", NO_JOB, 3),
            row("b", NO_JOB, 2),
            row("c", NO_JOB, 1),
        ];
        assert_eq!(see(&ledger, vec![], 0, false), none);
        assert_eq!(
            see(&ledger, vec![], 3, false),
            [
                row("a", OPEN_ISSUE, 3),
                row("b", NO_JOB, 2),
                row("c", NO_JOB, 1)
            ]
        );
        assert_eq!(
            see(&ledger, vec![], 9, false),
            [
                row("a", OPEN_ISSUE, 3),
                row("b", OPEN_ISSUE, 2),
                row("c", NO_JOB, 1)
            ]
        );
        // As many jobs run as may run.
        assert_eq!(see(&ledger, vec![], 3, true), none);
        // A job that waits comes first, and a used up account could do neither.
        ledger.spent.insert("a".into(), 10);
        assert_eq!(
            see(&ledger, vec![waits(&["b"], true)], 3, false),
            [
                row("a", NO_JOB, 3),
                row("b", OPEN_ISSUE, 1),
                row("b", "waits_for_quicker", 1),
                row("c", NO_JOB, 1)
            ]
        );
    }

    #[test]
    fn a_shift_keeps_the_time_of_every_place_by_the_hour() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("queue")).unwrap();
        assert_eq!(report(dir.path()).unwrap(), Value::Null);
        let mut places = Places::new(dir.path());
        places.turn(
            vec![("a".into(), WORKS, 1), ("a".into(), "no_job", 3)],
            false,
        );
        places.looked -= Duration::from_secs(10);
        drop(places);
        // The next shift goes on with the same file.
        let mut places = Places::new(dir.path());
        places.turn(vec![("b".into(), WORKS, 4)], false);
        places.looked -= Duration::from_secs(10);
        drop(places);
        let said = report(dir.path()).unwrap();
        assert_eq!(said["ms"].as_u64().unwrap() / 1000, 80);
        assert_eq!(
            said["says"],
            "The places of the agents were at work for 62% of the 20s that the queue ran in the last day. Most of the rest, 37%: no job was waiting."
        );
        assert_eq!(said["accounts"][0]["places"][1]["does"], "no_job");
        assert_eq!(said["accounts"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn a_job_that_starts_is_looked_at_again_before_two_seconds_have_passed() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("queue")).unwrap();
        let mut places = Places::new(dir.path());
        let does = |what| vec![("a".to_owned(), what, 1)];
        places.turn(does("starts"), true);
        // How long each look counts for what it saw, while the first check goes on.
        let mut waits = vec![];
        for _ in 0..7 {
            waits.push(places.next.as_millis());
            assert!(!places.due());
            places.looked -= places.next;
            assert!(places.due());
            places.turn(does("starts"), false);
        }
        assert_eq!(waits, [100, 200, 400, 800, 1600, 2000, 2000]);
        // Once it has its call, there is time again.
        places.turn(does(WORKS), false);
        assert_eq!(places.next, LOOK);
        // Another start does not wait for the end of that.
        places.turn(does("starts"), true);
        assert_eq!(places.next, START);
    }

    #[test]
    fn place_time_is_divided_between_the_hours_it_covers() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("queue")).unwrap();
        let mut places = Places::new(dir.path());
        places.turn(vec![("a".into(), WORKS, 2)], false);
        let hour = now() / 3600;
        places.turn_at(hour * HOUR_MS + 30_000, 90_000);
        assert_eq!(places.hours[&hour]["a"][WORKS], 60_000);
        assert_eq!(places.hours[&(hour - 1)]["a"][WORKS], 120_000);

        // A long interval ending on the hour adds nothing to the current hour.
        places.turn_at(hour * HOUR_MS, (HOURS + 1) * HOUR_MS);
        assert!(places.hours.keys().copied().eq(hour + 1 - HOURS..=hour));
        assert_eq!(places.hours[&(hour + 1 - HOURS)]["a"][WORKS], 2 * HOUR_MS);
        assert_eq!(places.hours[&hour]["a"][WORKS], 60_000);

        // Save only the measured intervals, excluding time spent running the test.
        places.now.clear();
        drop(places);
        let full_hours = 23 - (now() / 3600 - hour);
        let said = report(dir.path()).unwrap();
        assert_eq!(said["ms"], 2 * (full_hours * HOUR_MS + 90_000));
        assert_eq!(said["ran_ms"], full_hours * HOUR_MS + 90_000);
    }
}
