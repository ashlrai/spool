//! Named allowances shared by any number of groups and resources. All times
//! are UNIX seconds supplied by the caller, including in simulations.
use crate::{
    credit::Credit,
    leftover::Level,
    spec::{Map, Pool, is_false, named},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, VecDeque},
};

const WEEK: u64 = 7 * 86_400;

mod clock;
mod reading;
mod refund;
mod together;
use clock::Ahead;
pub(crate) use reading::{CLOSE, Reading, users};
use reading::{Doubt, GrantAnchor};
pub(crate) use refund::Debit;

#[derive(schemars::JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Window {
    Periodic {
        #[schemars(range(min = 1))]
        limit: u64,
        #[schemars(range(min = 1))]
        seconds: u64,
        #[serde(default)]
        anchor: u64,
    },
    Monthly {
        #[schemars(range(min = 1))]
        limit: u64,
    },
    Rolling {
        #[schemars(range(min = 1))]
        limit: u64,
        #[schemars(range(min = 1))]
        seconds: u64,
    },
    Observed {
        #[schemars(range(min = 1))]
        limit: u64,
        #[schemars(range(min = 1))]
        max_age_seconds: u64,
        /// Whether work goes on while nobody can read it, until its provider says that
        /// it is used up. Only for a plan that then refuses a call and charges nothing.
        #[serde(default, skip_serializing_if = "is_false")]
        estimate: bool,
    },
    Expires {
        #[schemars(range(min = 1))]
        limit: u64,
        #[schemars(range(min = 1))]
        expires_at: u64,
    },
}

impl Window {
    pub fn limit(&self) -> u64 {
        match *self {
            Self::Periodic { limit, .. }
            | Self::Monthly { limit }
            | Self::Rolling { limit, .. }
            | Self::Observed { limit, .. }
            | Self::Expires { limit, .. } => limit,
        }
    }

    // A new limit can change headroom, but a change to the clock would
    // silently reinterpret or discard debits already made under this ID.
    fn clock(self) -> Self {
        let mut window = self.with_limit(0);
        if let Self::Periodic {
            seconds, anchor, ..
        } = &mut window
            && *seconds > 0
        {
            *anchor %= *seconds;
        }
        if let Self::Observed { estimate, .. } = &mut window {
            *estimate = false;
        }
        window
    }

    // Restoring a clock must not undo a limit the operator has since changed.
    fn with_limit(mut self, value: u64) -> Self {
        match &mut self {
            Self::Periodic { limit, .. }
            | Self::Monthly { limit }
            | Self::Rolling { limit, .. }
            | Self::Expires { limit, .. } => *limit = value,
            // The recorded limit is part of an observed window's clock.
            Self::Observed { .. } => {}
        }
        self
    }

    /// Fixed interval [start, end). An anchor is any known boundary, even
    /// a future reset. Rolling windows instead release each debit separately.
    pub fn period(&self, at: u64) -> Result<(u64, u64)> {
        match *self {
            Self::Expires { expires_at, .. } => Ok((0, expires_at)),
            Self::Monthly { .. } => month(at),
            Self::Periodic {
                seconds, anchor, ..
            } => {
                ensure!(seconds > 0, "invalid period");
                let elapsed = if at >= anchor {
                    (at - anchor) % seconds
                } else {
                    (seconds - (anchor - at) % seconds) % seconds
                };
                let end = at
                    .checked_add(seconds - elapsed)
                    .context("reset time overflow")?;
                Ok((at.saturating_sub(elapsed), end))
            }
            Self::Observed { .. } => bail!("observed windows need a provider reset"),
            Self::Rolling { .. } => bail!("rolling windows have no fixed period"),
        }
    }
}

pub(crate) fn month(at: u64) -> Result<(u64, u64)> {
    // Gregorian month lengths repeat every 400 years (97 leap years).
    // Bound the walk independently of timestamp, time zone and libc time_t.
    const DAY: u64 = 86_400;
    let mut day = at / DAY % (400 * 365 + 97);
    for year in 1970_u64..2370 {
        let leap =
            year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
        let feb = if leap { 29 } else { 28 };
        if day >= 337 + feb {
            day -= 337 + feb;
            continue;
        }
        for length in [31, feb, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31] {
            if day < length {
                let start = (at / DAY - day) * DAY;
                return Ok((
                    start,
                    start
                        .checked_add(length * DAY)
                        .context("month end overflow")?,
                ));
            }
            day -= length;
        }
    }
    bail!("invalid calendar date")
}

pub fn validate(pool: &Pool) -> Result<()> {
    for (id, window) in &pool.windows {
        named("window", id)?;
        ensure!(window.limit() > 0, "invalid limit for window {id}");
        match *window {
            Window::Periodic { seconds, .. } | Window::Rolling { seconds, .. } => {
                ensure!(seconds > 0, "invalid duration for window {id}");
            }
            Window::Expires { expires_at, .. } => {
                ensure!(expires_at > 0, "invalid expiry for window {id}")
            }
            Window::Observed {
                max_age_seconds, ..
            } => {
                ensure!(
                    max_age_seconds > 0,
                    "invalid sample lifetime for window {id}"
                );
            }
            Window::Monthly { .. } => {}
        }
    }
    for id in pool
        .groups
        .values()
        .flat_map(|g| &g.windows)
        .chain(pool.resources.values().flat_map(|r| &r.windows))
    {
        ensure!(pool.windows.contains_key(id), "unknown window {id}");
    }
    for r in pool.resources.values() {
        ensure!(
            pool.groups
                .get(&r.group)
                .is_none_or(|g| g.billing == "subscription")
                || !pool.limits(r).any(|id| estimates(pool, id)),
            "only a subscription can have an estimated window"
        );
    }
    Ok(())
}

pub(crate) fn estimates(pool: &Pool, id: &str) -> bool {
    matches!(
        pool.windows.get(id),
        Some(Window::Observed { estimate: true, .. })
    )
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Counter {
    window: Window,
    last_at: u64,
    used: u64,
    // Group rolling charges within each second, or each ten-thousandth of a
    // long window. Fixed periods need no history.
    events: VecDeque<(u64, u64)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    observation: Option<Observation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    grant: Option<GrantAnchor>,
    /// Somebody said what is left of it. Then `used` follows from this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    credit: Option<Credit>,
    /// What was used in a period that has not begun by the clock of now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ahead: Option<Ahead>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Observation {
    observed_at: u64,
    reset_at: u64,
    // Distinguish concurrent successful polls even with second-resolution
    // timestamps. Local charges never advance this counter.
    #[serde(default)]
    revision: u64,
    // Older ledgers cannot prove the provider has been at 100% all period.
    #[serde(default)]
    remaining_bps: Option<u16>,
    #[serde(default)]
    full_since_reset: bool,
    last_charge_at: Option<u64>,
    // Older observations may contain a charge timestamp but no exact sum.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    local_units: Option<u64>,
    /// The first reading that does not go with this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    doubt: Option<Doubt>,
    /// The plan has no such limit, so nothing is counted in it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    absent: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Usage(Map<Counter>);

impl Usage {
    pub(crate) fn credited(&self) -> bool {
        self.0.values().any(|counter| counter.credit.is_some())
    }
}

#[derive(Clone, Copy, Debug)]
struct Balance {
    used: u64,
    remaining: u64,
    reset_at: Option<u64>,
    expired: bool,
    prune: usize,
}

/// What a cached balance depends on, besides the instant and the pool window.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Stamp {
    window: Window,
    last_at: u64,
    used: u64,
    events: u64,
    observation: Option<Observation>,
    credit: Option<(u16, Option<u64>, Option<u64>)>,
    ahead: Option<Ahead>,
}

#[derive(Clone, Copy, Debug)]
struct Seen {
    at: u64,
    window: Window,
    stamp: Stamp,
    balance: Balance,
}

thread_local! {
    /// Last balance of each window of the Usage that asked, on this thread.
    static SEEN: RefCell<BTreeMap<(usize, String), Seen>> =
        const { RefCell::new(BTreeMap::new()) };
}

#[cfg(test)]
thread_local! {
    static BALANCE_WALKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn rolling_bucket(time: u64, seconds: u64) -> u64 {
    time / (seconds / 10_000).max(1)
}

impl Counter {
    fn stamp(&self) -> Stamp {
        Stamp {
            window: self.window,
            last_at: self.last_at,
            used: self.used,
            events: self
                .events
                .iter()
                .fold(self.events.len() as u64, |n, &(time, units)| {
                    n.wrapping_mul(16777619) ^ time ^ units.rotate_left(17)
                }),
            observation: self.observation,
            credit: self
                .credit
                .as_ref()
                .map(|credit| (credit.share(), credit.ends_at, credit.blocked_until(0))),
            ahead: self.ahead,
        }
    }

    fn released(&self, at: u64) -> bool {
        let Window::Rolling { seconds, .. } = self.window else {
            return false;
        };
        !self.events.is_empty()
            && self
                .events
                .iter()
                .all(|&(time, _)| time.checked_add(seconds).is_some_and(|end| end <= at))
    }

    /// Whether its numbers hold at this time. A clock that was ahead for a while leaves
    /// later ones, and what was used then counts all the same. Only in a period that has
    /// not begun it says nothing about this one.
    fn goes_on(&self, at: u64) -> bool {
        if self.last_at <= at {
            return true;
        }
        match self.window {
            Window::Rolling { seconds, .. } => self.last_at - at < seconds,
            Window::Observed { .. } => true,
            window => window.period(at).is_ok_and(|(_, end)| self.last_at < end),
        }
    }

    /// Brings `used` in line with a credit that has changed.
    fn follow(&mut self, at: u64) {
        let limit = self.window.limit();
        if let Some(credit) = &self.credit {
            let left = u128::from(limit) * u128::from(credit.share()) / 10_000;
            self.used = limit - left as u64;
            self.last_at = self.last_at.max(at);
        }
    }
}

impl Usage {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn credit(&self, id: &str) -> Option<&Credit> {
        self.0.get(id)?.credit.as_ref()
    }

    /// What is left of the limits Spool counts itself, since the last charge.
    pub(crate) fn counted(&self) -> impl Iterator<Item = (String, Level)> {
        self.0.iter().filter_map(|(id, c)| {
            if let Some(credit) = &c.credit {
                let level = Level::new(c.last_at, credit.unspent().into(), credit.ends_at?);
                return Some((id.clone(), level.of(credit.of)));
            }
            let (_, end) = c.window.period(c.last_at).ok()?;
            let limit = c.window.limit().max(1);
            let left = u128::from(limit.saturating_sub(c.used)) * 10_000 / u128::from(limit);
            let level = Level::new(c.last_at, left as u64, end);
            Some((id.clone(), level.limit(limit)))
        })
    }

    pub(crate) fn observed_at(&self, id: &str) -> Option<u64> {
        Some(self.0.get(id)?.observation?.observed_at)
    }

    pub(crate) fn charged_after(&self, id: &str, at: u64) -> bool {
        let last = |c: &Counter| c.observation?.last_charge_at;
        self.0.get(id).and_then(last).is_some_and(|t| t > at)
    }

    /// Whether one more reading decides if this limit started over early.
    pub(crate) fn doubted(&self, id: &str) -> bool {
        let last = |c: &Counter| c.observation?.doubt;
        self.0.get(id).and_then(last).is_some()
    }

    pub(crate) fn revision(&self, id: &str) -> Option<u64> {
        Some(self.0.get(id)?.observation?.revision)
    }

    // A changed observed window has no usage to keep once its period ended.
    fn schedule(&self, id: &str, window: Window, at: u64) -> Window {
        match self.0.get(id) {
            Some(c)
                if matches!(window, Window::Observed { .. })
                    && c.observation.is_some_and(|o| o.reset_at <= at) =>
            {
                c.window
            }
            _ => window,
        }
    }

    fn prior(&self, id: &str, window: Window, at: u64) -> Result<Option<Cow<'_, Counter>>> {
        let prior = self.0.get(id).map(|counter| counter.by_clock(at));
        if let Some(counter) = &prior {
            let obsolete = matches!(window, Window::Rolling { .. }) && counter.released(at);
            ensure!(
                obsolete || counter.window.clock() == window.clock(),
                "window {id} schedule changed; restore {} in the pool to keep its usage",
                json!(counter.window.with_limit(window.limit()))
            );
            let observed = matches!(window, Window::Observed { .. });
            ensure!(
                observed == counter.observation.is_some()
                    && (observed || counter.used > 0)
                    && counter.used <= counter.window.limit(),
                "invalid window usage for {id}"
            );
            if let Some(o) = counter.observation {
                ensure!(
                    counter.events.is_empty()
                        && o.observed_at <= counter.last_at
                        && o.remaining_bps.is_none_or(|bps| bps <= 10_000)
                        && (!o.full_since_reset || o.remaining_bps == Some(10_000))
                        && o.last_charge_at.is_none_or(|t| t <= counter.last_at)
                        && o.local_units.is_none_or(|n| {
                            n > 0 && n <= counter.used && o.last_charge_at.is_some()
                        }),
                    "invalid observation for {id}"
                );
            }
        }
        Ok(prior)
    }

    /// A call has ended that took from a credit what it could cost at most.
    pub(crate) fn settle(
        &mut self,
        pool: &Pool,
        key: &str,
        sent: u64,
        cost: Option<u64>,
        at: u64,
    ) -> Result<()> {
        for id in self.windows(pool, key)? {
            if let Some(counter) = self.0.get_mut(id)
                && let Some(credit) = &mut counter.credit
                && credit.ends_at.is_none_or(|end| at < end)
            {
                credit.settle(&pool.resources[key], sent, cost);
                counter.follow(at);
            }
        }
        Ok(())
    }

    fn balance(&self, id: &str, window: Window, at: u64) -> Result<Balance> {
        let who = self as *const Self as usize;
        if let Some(counter) = self.0.get(id) {
            let stamp = counter.stamp();
            let hit = SEEN.with(|seen| {
                seen.borrow()
                    .get(&(who, id.to_owned()))
                    .copied()
                    .filter(|seen| seen.at == at && seen.window == window && seen.stamp == stamp)
            });
            if let Some(seen) = hit {
                return Ok(seen.balance);
            }
        }
        let balance = self.compute_balance(id, window, at)?;
        if let Some(counter) = self.0.get(id) {
            SEEN.with(|seen| {
                let mut seen = seen.borrow_mut();
                // A shift clones the ledger often. Keep only recent readings.
                if seen.len() >= 1024 {
                    seen.clear();
                }
                seen.insert(
                    (who, id.to_owned()),
                    Seen {
                        at,
                        window,
                        stamp: counter.stamp(),
                        balance,
                    },
                );
            });
        }
        Ok(balance)
    }

    fn compute_balance(&self, id: &str, window: Window, at: u64) -> Result<Balance> {
        #[cfg(test)]
        BALANCE_WALKS.set(BALANCE_WALKS.get() + 1);
        let prior = self.prior(id, self.schedule(id, window, at), at)?;
        let mut used = prior.as_ref().map_or(0, |c| c.used);
        let mut prune = 0;
        let mut reset_at = None;
        let mut expired = false;
        if let Window::Observed {
            max_age_seconds,
            estimate,
            ..
        } = window
        {
            if let Some(credit) = prior.as_ref().and_then(|c| c.credit.as_ref()) {
                let expired = credit.ends_at.is_some_and(|end| at >= end);
                let blocked = credit.blocked_until(at);
                let open = !expired && blocked.is_none();
                return Ok(Balance {
                    used,
                    remaining: if open { window.limit() - used } else { 0 },
                    reset_at: blocked.or(credit.ends_at),
                    expired,
                    prune: 0,
                });
            }
            let last = prior.as_ref().and_then(|c| c.observation);
            let absent = last.is_some_and(|o| o.absent);
            if absent || estimate && last.is_none_or(|o| at >= o.reset_at) {
                // Nobody knows this period yet, so nothing is counted in it.
                return Ok(Balance {
                    used: 0,
                    remaining: window.limit(),
                    reset_at: None,
                    expired: false,
                    prune: 0,
                });
            }
            let o = last.with_context(|| format!("missing observation for {id}"))?;
            ensure!(
                estimate || at.abs_diff(o.observed_at) < max_age_seconds && at < o.reset_at,
                "stale observation for {id}"
            );
            reset_at = Some(o.reset_at);
            // Of two readings that differ, the one that leaves less counts.
            used = o.doubt.map_or(used, |doubt| used.max(doubt.used));
        } else if let Window::Rolling { seconds, .. } = window {
            ensure!(
                seconds > 0 && at.checked_add(seconds).is_some(),
                "invalid rolling deadline for {id}"
            );
            if let Some(counter) = prior {
                let released = counter.released(at);
                let mut last = None;
                let mut total = 0u64;
                for &(time, units) in &counter.events {
                    ensure!(
                        last.is_none_or(|prev| prev < time) && units > 0,
                        "invalid rolling history for {id}"
                    );
                    last = Some(time);
                    total = total.checked_add(units).context("rolling usage overflow")?;
                    let release = time
                        .checked_add(seconds)
                        .context("rolling deadline overflow")?;
                    if released || release <= at {
                        used = used.checked_sub(units).context("invalid rolling total")?;
                        prune += 1;
                    } else {
                        reset_at.get_or_insert(release);
                    }
                }
                ensure!(
                    last == Some(counter.last_at) && total == counter.used,
                    "incomplete rolling history for {id}"
                );
            }
        } else {
            let (start, end) = window.period(at)?;
            if let Some(counter) = prior {
                ensure!(
                    counter.events.is_empty(),
                    "unexpected rolling history for {id}"
                );
                if counter.last_at < start {
                    used = 0;
                }
            }
            if matches!(window, Window::Expires { .. }) {
                expired = at >= end;
            } else {
                reset_at = Some(end);
            }
        }
        let remaining = if expired {
            0
        } else {
            window.limit().saturating_sub(used)
        };
        Ok(Balance {
            used,
            remaining,
            reset_at,
            expired,
            prune,
        })
    }

    pub(crate) fn windows<'a>(&self, pool: &'a Pool, key: &str) -> Result<BTreeSet<&'a String>> {
        let r = pool.resources.get(key).context("unknown worker")?;
        Ok(pool.limits(r).collect())
    }

    /// Whether a limit leaves no further call to this worker. A reading can be some
    /// minutes old, and one call can take more than a hundredth.
    pub(crate) fn used_up(&self, pool: &Pool, id: &str, key: &str, at: u64) -> bool {
        self.remaining(pool, id, at).is_ok_and(|left| {
            let limit = pool.windows[id].limit();
            let little = matches!(pool.windows[id], Window::Observed { .. }) && left < limit / 100;
            little || left < u64::from(pool.resources[key].units)
        })
    }

    pub(crate) fn remaining(&self, pool: &Pool, id: &str, at: u64) -> Result<u64> {
        let window = *pool.windows.get(id).context("unknown quota window")?;
        Ok(self.balance(id, window, at)?.remaining)
    }

    /// Remaining units and the next deadline, from one balance of this window.
    pub(crate) fn left_and_end(&self, pool: &Pool, id: &str, at: u64) -> (u64, Option<u64>) {
        let Ok(left) = self.remaining(pool, id, at) else {
            return (0, None);
        };
        // A limit the plan does not have ends at no known time.
        let end = if self.absent(id) {
            None
        } else {
            self.window_deadline(pool, id, at, 0)
        };
        (left, end)
    }

    pub(crate) fn absent(&self, id: &str) -> bool {
        self.0
            .get(id)
            .and_then(|counter| counter.observation)
            .is_some_and(|observation| observation.absent)
    }

    // A spent rolling history stays stored until its own window is charged.
    // Any later charge drops that consistent history so readings walk only
    // debits still inside a window.
    fn forget_spent(&mut self, at: u64) {
        self.0.retain(|_, counter| {
            if counter.credit.is_some()
                || counter.observation.is_some()
                || counter.grant.is_some()
                || counter.ahead.is_some()
                || !counter.released(at)
            {
                return true;
            }
            let mut total = 0u64;
            let mut last = None;
            for &(time, units) in &counter.events {
                if last.is_some_and(|prev| prev >= time) || units == 0 {
                    return true;
                }
                last = Some(time);
                let Some(sum) = total.checked_add(units) else {
                    return true;
                };
                total = sum;
            }
            last != Some(counter.last_at) || total != counter.used
        });
    }

    pub fn charge(&mut self, pool: &Pool, key: &str, at: u64) -> Result<()> {
        let ids = self.windows(pool, key)?;
        self.charge_windows(pool, key, at, ids)
    }

    /// Trial debits initially borrow the live balances and copy only touched limits.
    pub(crate) fn charge_from(
        &mut self,
        live: &Self,
        pool: &Pool,
        key: &str,
        at: u64,
    ) -> Result<()> {
        let ids = self.windows(pool, key)?;
        for id in &ids {
            if let Some(counter) = live.0.get(*id) {
                self.0
                    .entry((*id).clone())
                    .or_insert_with(|| counter.clone());
            }
        }
        self.charge_windows(pool, key, at, ids)
    }

    fn charge_windows(
        &mut self,
        pool: &Pool,
        key: &str,
        at: u64,
        ids: BTreeSet<&String>,
    ) -> Result<()> {
        let units = u64::from(pool.resources[key].units);
        // Validate the entire intersection before mutating anything. Rejection
        // cannot consume a second allowance or forget a historical debit.
        let (mut changes, mut credits) = (Vec::new(), Vec::new());
        for id in ids {
            let window = *pool.windows.get(id).context("unknown quota window")?;
            let balance = self.balance(id, window, at)?;
            ensure!(!balance.expired, "expired window {id}");
            if let Some(mut credit) = self.credit(id).cloned() {
                credit.take(id, &pool.resources[key], at)?;
                credits.push((id, credit));
                continue;
            }
            ensure!(balance.remaining >= units, "quota exhausted in window {id}");
            if !matches!(window, Window::Observed { .. }) || balance.reset_at.is_some() {
                changes.push((id, window, balance));
            }
        }
        for (id, credit) in credits {
            let counter = self.0.get_mut(id).context("missing counter")?;
            counter.credit = Some(credit);
            counter.follow(at);
        }
        for (id, window, balance) in changes {
            let counter = self.0.entry(id.clone()).or_insert_with(|| Counter {
                window,
                last_at: at,
                used: 0,
                events: VecDeque::new(),
                observation: None,
                grant: None,
                credit: None,
                ahead: None,
            });
            if let Cow::Owned(own) = counter.by_clock(at) {
                *counter = own;
            }
            // Times in a counter only go up, so nothing is free again too early.
            let at = at.max(counter.last_at);
            counter.window = window;
            counter.last_at = at;
            counter.used = balance.used + units;
            if let Some(o) = &mut counter.observation {
                if o.last_charge_at.is_none() || o.local_units.is_some() {
                    o.local_units = Some(o.local_units.unwrap_or_default().saturating_add(units));
                }
                o.last_charge_at = Some(at);
            }
            if let Window::Rolling { seconds, .. } = window {
                // Every balance walks this history, so bound its length. The
                // latest time in a group stands for all: never release early.
                let bucket = rolling_bucket(at, seconds);
                counter.events.drain(..balance.prune);
                match counter.events.back_mut() {
                    Some((time, total)) if rolling_bucket(*time, seconds) == bucket => {
                        *time = at;
                        *total += units;
                    }
                    _ => counter.events.push_back((at, units)),
                }
            }
        }
        self.forget_spent(at);
        Ok(())
    }

    // A cooldown needs the deadline even if a reservation consumed the last
    // unit. Automatic placement requires enough headroom for the next call.
    pub(crate) fn window_deadline(
        &self,
        pool: &Pool,
        id: &str,
        at: u64,
        required: u64,
    ) -> Option<u64> {
        let window = *pool.windows.get(id)?;
        let balance = self.balance(id, window, at).ok()?;
        if balance.expired || balance.remaining < required {
            return None;
        }
        match window {
            Window::Expires { expires_at, .. } => Some(expires_at),
            Window::Rolling { seconds, .. } => balance.reset_at.or_else(|| at.checked_add(seconds)),
            // Whatever ends at a known time goes first.
            Window::Observed { .. } if !self.absent(id) => {
                balance.reset_at.or_else(|| at.checked_add(WEEK))
            }
            _ => balance.reset_at,
        }
    }

    /// Whether somebody read this limit since it last started over. Work can go on without
    /// that if it is estimated.
    pub(crate) fn read_since_reset(&self, pool: &Pool, id: &str, at: u64) -> bool {
        let last = self.0.get(id).and_then(|counter| counter.observation);
        !estimates(pool, id) || last.is_some_and(|last| at < last.reset_at)
    }

    pub fn priority(&self, pool: &Pool, key: &str, at: u64) -> Option<u64> {
        let r = pool.resources.get(key)?;
        let mut nearest = pool.groups.get(&r.group)?.expires_at;
        if nearest.is_some_and(|end| end <= at) {
            return None;
        }
        for id in self.windows(pool, key).ok()? {
            if let Some(mut credit) = self.credit(id).cloned() {
                credit.take(id, r, at).ok()?;
            }
            let end = self.window_deadline(pool, id, at, u64::from(r.units))?;
            nearest = Some(nearest.map_or(end, |n| n.min(end)));
        }
        nearest
    }

    pub fn report(&self, pool: &Pool, at: u64) -> Value {
        self.report_with(pool, at, None)
    }

    pub(crate) fn report_with(&self, pool: &Pool, at: u64, trial: Option<&Self>) -> Value {
        let mut report = serde_json::Map::new();
        for (id, &window) in &pool.windows {
            let usage = trial.filter(|u| u.0.contains_key(id)).unwrap_or(self);
            let mut row = json!(window);
            let expires_at = if let Window::Expires { expires_at, .. } = window {
                Some(expires_at)
            } else {
                None
            };
            row["expires_at"] = json!(expires_at);
            let observation = usage.0.get(id).and_then(|c| c.observation);
            if let Window::Observed {
                max_age_seconds, ..
            } = window
            {
                row["observed_at"] = json!(observation.map(|o| o.observed_at));
                if let Some(receipt) = usage
                    .0
                    .get(id)
                    .and_then(|c| c.grant.as_ref())
                    .and_then(|g| g.rollover)
                {
                    row["grant_rollover"] = json!(receipt);
                }
                if observation.is_some_and(|o| o.doubt.is_some()) {
                    row["doubt"] = json!(true);
                }
                if observation.is_some_and(|o| o.absent) {
                    row["absent"] = json!(true);
                }
                row["observed_remaining_bps"] = json!(observation.and_then(|o| o.remaining_bps));
                row["valid_until"] = json!(observation.map(|o| {
                    o.reset_at
                        .min(o.observed_at.saturating_add(max_age_seconds))
                }));
            }
            // What stands here was read. Work can go on without it.
            let mut read = window;
            if let Window::Observed { estimate, .. } = &mut read {
                *estimate = false;
            }
            match usage.balance(id, read, at) {
                Ok(b) => {
                    row["used"] = json!(b.used);
                    row["remaining"] = json!(b.remaining);
                    row["reset_at"] = json!(b.reset_at);
                    row["expired"] = json!(b.expired);
                    row["error"] = Value::Null;
                    if let Some(credit) = usage.credit(id) {
                        row["credit"] = credit.report(at);
                        row["observed_remaining_bps"] = json!(credit.share());
                        row["valid_until"] = json!(credit.ends_at);
                        row["reset_at"] = json!(credit.ends_at);
                    }
                }
                Err(e) => {
                    row["used"] = Value::Null;
                    row["remaining"] = json!(0);
                    row["reset_at"] = json!(observation.map(|o| o.reset_at));
                    row["expired"] = json!(
                        expires_at.is_some_and(|t| at >= t)
                            || observation.is_some_and(|o| at >= o.reset_at)
                    );
                    row["error"] = json!(e.to_string());
                }
            }
            if matches!(window, Window::Observed { .. })
                && usage.credit(id).is_none()
                && users(pool, id).next().is_none()
            {
                row["display_only"] = json!(true);
            }
            report.insert(id.clone(), row);
        }
        Value::Object(report)
    }
}

#[cfg(test)]
mod tests;
