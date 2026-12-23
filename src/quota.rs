//! Named allowances shared by any number of groups and resources. All times
//! are UNIX seconds supplied by the caller, including in simulations.
use crate::{
    credit::Credit,
    leftover::Level,
    spec::{Map, Pool, identifier, is_false},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeSet, VecDeque};

const WEEK: u64 = 7 * 86_400;

pub(crate) mod recovery;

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

fn month(at: u64) -> Result<(u64, u64)> {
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
        identifier(id)?;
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

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Reading {
    #[schemars(range(max = 10000))]
    pub(crate) remaining_bps: u16,
    #[schemars(range(min = 1))]
    pub(crate) reset_at: u64,
    #[serde(default)]
    grant: Option<GrantProof>,
}

impl Reading {
    pub(crate) fn has_grant_proof(&self) -> bool {
        self.grant.is_some()
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct GrantProof {
    #[schemars(regex(pattern = "^[0-9a-f]{64}$"))]
    scope_sha256: String,
    #[schemars(regex(pattern = "^[0-9a-f]{64}$"))]
    row_sha256: String,
    #[schemars(length(max = 31))]
    #[schemars(extend("uniqueItems" = true, "items" = {"type":"string", "pattern":"^[0-9a-f]{64}$"}))]
    depleted: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct GrantAnchor {
    binding: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rollover: Option<GrantRollover>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct GrantRollover {
    depleted_reset_at: u64,
    observed_at: u64,
}

fn valid_digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

impl GrantProof {
    // The window may be attached directly, via the group or both.
    // Unbound meters are usable for display but cannot switch early.
    fn billing(pool: &Pool, id: &str) -> (bool, bool) {
        let linked = |windows: &[String]| windows.iter().any(|name| name == id);
        let aliases = pool.groups.values().filter(|g| linked(&g.windows)).chain(
            pool.resources
                .values()
                .filter(|r| linked(&r.windows))
                .map(|r| &pool.groups[&r.group]),
        );
        let (mut credit, mut other) = (false, false);
        for group in aliases {
            if group.billing == "credit" {
                credit = true;
            } else {
                other = true;
            }
        }
        (credit, other)
    }

    fn bind(&self, pool: &Pool, id: &str) -> Result<(GrantAnchor, BTreeSet<String>)> {
        use crate::spec::hash;
        ensure!(
            valid_digest(&self.scope_sha256)
                && valid_digest(&self.row_sha256)
                && self.depleted.len() <= 31
                && self
                    .depleted
                    .iter()
                    .all(|v| valid_digest(v) && *v != self.row_sha256),
            "invalid grant evidence"
        );
        // Persist one opaque binding. No organization label, dollar amount,
        // raw row or list of inactive grants is needed in the ledger.
        let scope = hash(&("grant-v1", hash(pool)?, id, &self.scope_sha256))?;
        let binding = hash(&(&scope, &self.row_sha256))?;
        let old = self
            .depleted
            .iter()
            .map(|row| hash(&(&scope, row)))
            .collect::<Result<BTreeSet<_>>>()?;
        ensure!(old.len() == self.depleted.len(), "duplicate grant evidence");
        Ok((
            GrantAnchor {
                binding,
                rollover: None,
            },
            old,
        ))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recovery: Option<recovery::Receipt>,
    // A second pending confirmation must never displace the completed
    // one. Plain refreshes clear only the unconfirmed part.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rolling: Option<recovery::Rolling>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Usage(Map<Counter>);

struct Balance {
    used: u64,
    remaining: u64,
    reset_at: Option<u64>,
    expired: bool,
    prune: usize,
}

impl Counter {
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

    fn credit(&self, id: &str) -> Option<&Credit> {
        self.0.get(id)?.credit.as_ref()
    }

    /// What is left of the limits Spool counts itself, since the last charge.
    pub(crate) fn counted(&self) -> impl Iterator<Item = (String, Level)> {
        self.0.iter().filter_map(|(id, c)| {
            if let Some(credit) = &c.credit {
                let level = Level::new(c.last_at, credit.share().into(), credit.ends_at);
                return Some((id.clone(), level));
            }
            let (_, end) = c.window.period(c.last_at).ok()?;
            let limit = c.window.limit().max(1);
            let left = u128::from(limit.saturating_sub(c.used)) * 10_000 / u128::from(limit);
            Some((id.clone(), Level::new(c.last_at, left as u64, end)))
        })
    }

    pub(crate) fn observed_at(&self, id: &str) -> Option<u64> {
        Some(self.0.get(id)?.observation?.observed_at)
    }

    pub(crate) fn charged_after(&self, id: &str, at: u64) -> bool {
        let last = |c: &Counter| c.observation?.last_charge_at;
        self.0.get(id).and_then(last).is_some_and(|t| t > at)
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

    fn prior(&self, id: &str, window: Window, at: u64) -> Result<Option<&Counter>> {
        let prior = self.0.get(id);
        if let Some(counter) = prior {
            ensure!(
                counter.window.clock() == window.clock(),
                "window {id} schedule changed; restore {} in the pool to keep its usage",
                json!(counter.window.with_limit(window.limit()))
            );
            ensure!(
                counter.last_at <= at,
                "clock moved backwards for window {id}"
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
                        && counter.last_at < o.reset_at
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

    #[cfg(test)]
    pub fn observe(
        &mut self,
        pool: &Pool,
        id: &str,
        remaining_bps: u16,
        reset_at: u64,
        observed_at: u64,
        at: u64,
    ) -> Result<()> {
        self.apply_reading(
            pool,
            id,
            &Reading {
                remaining_bps,
                reset_at,
                grant: None,
            },
            observed_at,
            at,
            false,
        )
    }

    /// Observations cannot refund usage in a period. A different grant can
    /// start a distinct period early only with an exact zero in the same
    /// scoped reading. Cumulative group charges are outside this counter.
    pub(crate) fn apply_reading(
        &mut self,
        pool: &Pool,
        id: &str,
        value: &Reading,
        observed_at: u64,
        at: u64,
        settled: bool,
    ) -> Result<()> {
        const CENTURY: u64 = 36_525 * 86_400;
        let Reading {
            remaining_bps,
            reset_at,
            ..
        } = *value;
        let window = *pool.windows.get(id).context("unknown quota window")?;
        let Window::Observed {
            limit,
            max_age_seconds,
            ..
        } = window
        else {
            bail!("window {id} does not accept observations");
        };
        ensure!(remaining_bps <= 10_000, "invalid remaining basis points");
        ensure!(observed_at <= at, "future observation for {id}");
        ensure!(
            at - observed_at < max_age_seconds && at < reset_at,
            "stale observation for {id}"
        );
        // A reset in milliseconds would hold this window for every later job.
        ensure!(reset_at - at <= CENTURY, "implausible reset for {id}");
        // Debits end at the provider reset. A later reading may therefore
        // start a period with a changed limit or sample lifetime.
        let schedule = self.schedule(id, window, observed_at);
        let mut prior = self.prior(id, schedule, at)?;
        if let Some(credit) = prior.and_then(|c| c.credit.as_ref()) {
            // A reading of the page is better, but does not say whether calls get through.
            ensure!(credit.blocked_until(at).is_none(), "{id} is blocked");
            prior = None;
        }
        let changing = prior
            .and_then(|c| c.observation)
            .is_some_and(|o| observed_at < o.reset_at && reset_at != o.reset_at);
        let (credit, other) = if value.grant.is_some() || changing {
            GrantProof::billing(pool, id)
        } else {
            (false, false)
        };
        let (mut grant, depleted) = if let Some(proof) = &value.grant {
            ensure!(
                !other && remaining_bps > 0 && at - observed_at <= 30,
                "invalid grant scope"
            );
            let (anchor, prior) = proof.bind(pool, id)?;
            (Some(anchor), prior)
        } else {
            (None, BTreeSet::new())
        };
        let remaining = (u128::from(limit) * u128::from(remaining_bps) / 10_000) as u64;
        let mut used = limit - remaining;
        let mut observation = Observation {
            observed_at,
            reset_at,
            revision: self.revision(id).map_or(1, |last| last.saturating_add(1)),
            remaining_bps: Some(remaining_bps),
            full_since_reset: remaining_bps == 10_000,
            last_charge_at: None,
            local_units: None,
            recovery: None,
            rolling: None,
        };
        if let Some(counter) = prior {
            let old = counter.observation.context("missing observation")?;
            observation.revision = old
                .revision
                .checked_add(1)
                .context("observation revision overflow")?;
            ensure!(
                observed_at >= old.observed_at,
                "observation moved backwards for {id}"
            );
            if changing && let Some(next) = &mut grant {
                ensure!(
                    credit
                        && settled
                        && at < old.reset_at
                        && reset_at > old.reset_at
                        && observed_at > old.observed_at
                        && old.last_charge_at.is_none_or(|t| observed_at > t)
                        && counter
                            .grant
                            .as_ref()
                            .is_some_and(|p| depleted.contains(&p.binding)),
                    "unconfirmed grant change for {id}"
                );
                next.rollover = Some(GrantRollover {
                    depleted_reset_at: old.reset_at,
                    observed_at,
                });
            } else if observed_at < old.reset_at {
                if let Some(prev) = &counter.grant {
                    let current = grant.as_mut().context("missing scoped grant evidence")?;
                    ensure!(
                        current.binding == prev.binding,
                        "conflicting grant for {id}"
                    );
                    current.rollover = prev.rollover;
                }
                // Some providers report now + duration while idle, then fix
                // the deadline on the first provider-visible use. Never extend
                // a full reading over local debits or after the old deadline.
                let idle = counter.used == 0 && old.last_charge_at.is_none();
                let sliding = !credit
                    && grant.is_none()
                    && old.full_since_reset
                    && at < old.reset_at
                    && reset_at > old.reset_at
                    && (idle || remaining_bps < 10_000);
                ensure!(
                    reset_at == old.reset_at || sliding,
                    "conflicting reset for {id}"
                );
                // An idempotent replay cannot refund a local reservation.
                // Reject new samples predating that reservation: their totals
                // may exclude it, even if the reported balance also fell.
                ensure!(
                    (observed_at == old.observed_at && reset_at == old.reset_at)
                        || old.last_charge_at.is_none_or(|t| observed_at >= t),
                    "observation predates a charge for {id}"
                );
                used = used.max(counter.used);
                observation.last_charge_at = old.last_charge_at;
                observation.full_since_reset &= old.full_since_reset;
                observation.local_units = old.local_units;
                // Any intervening sample breaks an unconfirmed pair. A
                // completed return stays spent through this entire period.
                observation.recovery = old.recovery.filter(recovery::Receipt::confirmed);
                observation.rolling = old.rolling.map(recovery::Rolling::interrupted);
            }
        }
        self.0.insert(
            id.to_owned(),
            Counter {
                window,
                last_at: at,
                used,
                events: VecDeque::new(),
                observation: Some(observation),
                grant,
                credit: None,
            },
        );
        Ok(())
    }

    /// Somebody read a credit on its page. Whatever was known before is void.
    pub(crate) fn enter(&mut self, pool: &Pool, id: &str, credit: Credit, at: u64) -> Result<()> {
        let reading = Reading {
            remaining_bps: credit.share(),
            reset_at: credit.ends_at,
            grant: None,
        };
        let last = self.revision(id).unwrap_or(0);
        self.0.remove(id);
        self.apply_reading(pool, id, &reading, at, at, false)?;
        let counter = self.0.get_mut(id).context("missing counter")?;
        counter.credit = Some(credit);
        let observation = counter.observation.as_mut();
        observation.context("missing observation")?.revision = last.saturating_add(1);
        Ok(())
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
                && at < credit.ends_at
            {
                credit.settle(&pool.resources[key], sent, cost);
                counter.follow(at);
            }
        }
        Ok(())
    }

    fn balance(&self, id: &str, window: Window, at: u64) -> Result<Balance> {
        let prior = self.prior(id, self.schedule(id, window, at), at)?;
        let mut used = prior.map_or(0, |c| c.used);
        let mut prune = 0;
        let mut reset_at = None;
        let mut expired = false;
        if let Window::Observed {
            max_age_seconds,
            estimate,
            ..
        } = window
        {
            if let Some(credit) = prior.and_then(|c| c.credit.as_ref()) {
                let expired = at >= credit.ends_at;
                let blocked = credit.blocked_until(at);
                let open = !expired && blocked.is_none();
                return Ok(Balance {
                    used,
                    remaining: if open { window.limit() - used } else { 0 },
                    reset_at: blocked.or(Some(credit.ends_at)),
                    expired,
                    prune: 0,
                });
            }
            let last = prior.and_then(|c| c.observation);
            if estimate && last.is_none_or(|o| at >= o.reset_at) {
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
                estimate || at - o.observed_at < max_age_seconds && at < o.reset_at,
                "stale observation for {id}"
            );
            reset_at = Some(o.reset_at);
        } else if let Window::Rolling { seconds, .. } = window {
            ensure!(
                seconds > 0 && at.checked_add(seconds).is_some(),
                "invalid rolling deadline for {id}"
            );
            if let Some(counter) = prior {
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
                    if release <= at {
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

    pub(crate) fn remaining(&self, pool: &Pool, id: &str, at: u64) -> Result<u64> {
        let window = *pool.windows.get(id).context("unknown quota window")?;
        Ok(self.balance(id, window, at)?.remaining)
    }

    pub fn charge(&mut self, pool: &Pool, key: &str, at: u64) -> Result<()> {
        let ids = self.windows(pool, key)?;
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
            });
            counter.window = window;
            counter.last_at = at;
            counter.used = balance.used + units;
            if let Some(o) = &mut counter.observation {
                if o.last_charge_at.is_none() || o.local_units.is_some() {
                    o.local_units = Some(o.local_units.unwrap_or_default().saturating_add(units));
                }
                if let Some(rolling) = &mut o.rolling {
                    rolling.charge(units);
                }
                o.last_charge_at = Some(at);
            }
            if let Window::Rolling { seconds, .. } = window {
                // Every balance walks this history, so bound its length. The
                // latest time in a group stands for all: never release early.
                let step = (seconds / 10_000).max(1);
                counter.events.drain(..balance.prune);
                match counter.events.back_mut() {
                    Some((time, total)) if *time / step == at / step => {
                        *time = at;
                        *total += units;
                    }
                    _ => counter.events.push_back((at, units)),
                }
            }
        }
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
            Window::Observed { .. } => balance.reset_at.or_else(|| at.checked_add(WEEK)),
            _ => balance.reset_at,
        }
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
        let mut report = serde_json::Map::new();
        for (id, &window) in &pool.windows {
            let mut row = json!(window);
            let expires_at = if let Window::Expires { expires_at, .. } = window {
                Some(expires_at)
            } else {
                None
            };
            row["expires_at"] = json!(expires_at);
            let observation = self.0.get(id).and_then(|c| c.observation);
            if let Window::Observed {
                max_age_seconds, ..
            } = window
            {
                row["observed_at"] = json!(observation.map(|o| o.observed_at));
                if let Some(receipt) = self
                    .0
                    .get(id)
                    .and_then(|c| c.grant.as_ref())
                    .and_then(|g| g.rollover)
                {
                    row["grant_rollover"] = json!(receipt);
                }
                if let Some(receipt) = observation.and_then(|o| o.recovery) {
                    row["recovery"] = receipt.report();
                }
                if let Some(rolling) = observation.and_then(|o| o.rolling) {
                    row["rolling_return"] = rolling.report();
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
            match self.balance(id, read, at) {
                Ok(b) => {
                    row["used"] = json!(b.used);
                    row["remaining"] = json!(b.remaining);
                    row["reset_at"] = json!(b.reset_at);
                    row["expired"] = json!(b.expired);
                    row["error"] = Value::Null;
                    if let Some(credit) = self.credit(id) {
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
            report.insert(id.clone(), row);
        }
        Value::Object(report)
    }
}

#[cfg(test)]
mod tests;
