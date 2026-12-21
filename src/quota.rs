//! Named allowances shared by any number of groups and resources. All times
//! are UNIX seconds supplied by the caller, including in simulations.
use crate::spec::{Map, Pool, identifier};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeSet, VecDeque};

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
    fn clock(mut self) -> Self {
        match &mut self {
            Self::Periodic {
                limit,
                seconds,
                anchor,
            } => {
                *limit = 0;
                if *seconds > 0 {
                    *anchor %= *seconds;
                }
            }
            Self::Monthly { limit } | Self::Rolling { limit, .. } | Self::Expires { limit, .. } => {
                *limit = 0
            }
            // Observed percentages were converted using this exact limit.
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
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Counter {
    window: Window,
    last_at: u64,
    used: u64,
    // Group rolling charges within each second. Fixed periods need no history.
    events: VecDeque<(u64, u64)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    observation: Option<Observation>,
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

impl Usage {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn observed_at(&self, id: &str) -> Option<u64> {
        Some(self.0.get(id)?.observation?.observed_at)
    }

    pub(crate) fn revision(&self, id: &str) -> Option<u64> {
        Some(self.0.get(id)?.observation?.revision)
    }

    fn prior(&self, id: &str, window: Window, at: u64) -> Result<Option<&Counter>> {
        let prior = self.0.get(id);
        if let Some(counter) = prior {
            ensure!(
                counter.window.clock() == window.clock(),
                "window {id} schedule changed"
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
                        && o.last_charge_at.is_none_or(|t| t <= counter.last_at),
                    "invalid observation for {id}"
                );
            }
        }
        Ok(prior)
    }

    /// A new sample may lower available units, but never replenish the same
    /// period. Resetting requires a sample taken after the old period ended.
    pub fn observe(
        &mut self,
        pool: &Pool,
        id: &str,
        remaining_bps: u16,
        reset_at: u64,
        observed_at: u64,
        at: u64,
    ) -> Result<()> {
        let window = *pool.windows.get(id).context("unknown quota window")?;
        let Window::Observed {
            limit,
            max_age_seconds,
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
        let remaining = (u128::from(limit) * u128::from(remaining_bps) / 10_000) as u64;
        let mut used = limit - remaining;
        let mut observation = Observation {
            observed_at,
            reset_at,
            revision: 1,
            remaining_bps: Some(remaining_bps),
            full_since_reset: remaining_bps == 10_000,
            last_charge_at: None,
        };
        if let Some(counter) = self.prior(id, window, at)? {
            let old = counter.observation.context("missing observation")?;
            observation.revision = old
                .revision
                .checked_add(1)
                .context("observation revision overflow")?;
            ensure!(
                observed_at >= old.observed_at,
                "observation moved backwards for {id}"
            );
            if observed_at < old.reset_at {
                // Some providers report now + duration while idle, then fix
                // the deadline on the first provider-visible use. Never extend
                // a full reading over local debits or after the old deadline.
                let idle = counter.used == 0 && old.last_charge_at.is_none();
                let sliding = old.full_since_reset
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
            },
        );
        Ok(())
    }

    fn balance(&self, id: &str, window: Window, at: u64) -> Result<Balance> {
        let prior = self.prior(id, window, at)?;
        let mut used = prior.map_or(0, |c| c.used);
        let mut prune = 0;
        let mut reset_at = None;
        let mut expired = false;
        if let Window::Observed {
            max_age_seconds, ..
        } = window
        {
            let o = prior
                .and_then(|c| c.observation)
                .with_context(|| format!("missing observation for {id}"))?;
            ensure!(
                at - o.observed_at < max_age_seconds && at < o.reset_at,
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
        let g = pool.groups.get(&r.group).context("unknown group")?;
        Ok(g.windows.iter().chain(&r.windows).collect())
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
        let mut changes = Vec::new();
        for id in ids {
            let window = *pool.windows.get(id).context("unknown quota window")?;
            let balance = self.balance(id, window, at)?;
            ensure!(!balance.expired, "expired window {id}");
            ensure!(balance.remaining >= units, "quota exhausted in window {id}");
            changes.push((id, window, balance));
        }
        for (id, window, balance) in changes {
            let counter = self.0.entry(id.clone()).or_insert_with(|| Counter {
                window,
                last_at: at,
                used: 0,
                events: VecDeque::new(),
                observation: None,
            });
            counter.window = window;
            counter.last_at = at;
            counter.used = balance.used + units;
            if let Some(o) = &mut counter.observation {
                o.last_charge_at = Some(at);
            }
            if matches!(window, Window::Rolling { .. }) {
                counter.events.drain(..balance.prune);
                match counter.events.back_mut() {
                    Some((time, total)) if *time == at => *total += units,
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
                row["observed_remaining_bps"] = json!(observation.and_then(|o| o.remaining_bps));
                row["valid_until"] = json!(observation.map(|o| {
                    o.reset_at
                        .min(o.observed_at.saturating_add(max_age_seconds))
                }));
            }
            match self.balance(id, window, at) {
                Ok(b) => {
                    row["used"] = json!(b.used);
                    row["remaining"] = json!(b.remaining);
                    row["reset_at"] = json!(b.reset_at);
                    row["expired"] = json!(b.expired);
                    row["error"] = Value::Null;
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
mod tests {
    use super::*;

    fn pool(window: Value) -> Pool {
        let p: Pool = serde_json::from_value(json!({
            "version":1, "default":"run",
            "windows":{"cap":window},
            "groups":{"cpu":{"slots":3,"billing":"local","limit":999,"windows":["cap"]}},
            "resources":{
                "a":{"group":"cpu","units":2,"command":["a"],"context_bytes":1,"windows":["cap"]},
                "b":{"group":"cpu","units":1,"command":["b"],"context_bytes":1}
            },
            "actions":{"run":{"writer":"a"}}
        }))
        .unwrap();
        p.validate().unwrap();
        p
    }

    #[test]
    fn shared_overlap_is_atomic_and_charges_each_window_once() -> Result<()> {
        let mut p = pool(json!({"kind":"periodic","limit":8,"seconds":100}));
        p.windows.insert(
            "promo".into(),
            Window::Expires {
                limit: 3,
                expires_at: 50,
            },
        );
        p.resources
            .get_mut("a")
            .unwrap()
            .windows
            .push("promo".into());
        let mut usage = Usage::default();
        assert_eq!(usage.priority(&p, "a", 0), Some(50));
        usage.charge(&p, "a", 0)?;
        usage.charge(&p, "b", 1)?;
        let report = usage.report(&p, 1);
        assert_eq!(report["cap"]["used"], 3);
        assert_eq!(report["promo"]["remaining"], 1);
        assert_eq!(usage.priority(&p, "a", 1), None);
        assert!(usage.charge(&p, "a", 1).is_err());
        assert_eq!(usage.report(&p, 1), report);
        assert_eq!(usage.report(&p, 50)["promo"]["remaining"], 0);
        assert_eq!(usage.report(&p, 50)["promo"]["expired"], true);
        assert_eq!(usage.report(&p, 100)["cap"]["remaining"], 8);
        assert!(usage.charge(&p, "a", 100).is_err());
        Ok(())
    }

    #[test]
    fn periodic_anchors_extend_in_both_directions() -> Result<()> {
        let mut p = pool(json!({"kind":"periodic","limit":2,"seconds":10,"anchor":103}));
        let window = p.windows["cap"];
        assert_eq!(window.period(0)?, (0, 3));
        assert_eq!(window.period(3)?, (3, 13));
        assert_eq!(window.period(102)?, (93, 103));
        assert_eq!(window.period(103)?, (103, 113));
        assert!(window.period(u64::MAX).is_err());
        let mut usage = Usage::default();
        usage.charge(&p, "a", 2)?;
        assert!(usage.charge(&p, "b", 2).is_err());
        usage.charge(&p, "a", 3)?;
        p.windows.insert(
            "cap".into(),
            Window::Periodic {
                limit: 3,
                seconds: 10,
                anchor: 3,
            },
        );
        assert_eq!(usage.report(&p, 4)["cap"]["remaining"], 1);
        usage.charge(&p, "b", 4)?;
        assert!(usage.charge(&p, "b", 3).is_err());
        p.windows.insert(
            "cap".into(),
            Window::Periodic {
                limit: 30,
                seconds: 20,
                anchor: 3,
            },
        );
        assert!(usage.charge(&p, "a", 50).is_err());
        assert!(usage.report(&p, 50)["cap"]["error"].is_string());
        Ok(())
    }

    #[test]
    fn utc_calendar_includes_leap_years_and_century_exceptions() -> Result<()> {
        let p = pool(json!({"kind":"monthly","limit":2}));
        for (start, end) in [
            (0, 2_678_400),                   // Jan 1970
            (1_706_745_600, 1_709_251_200),   // Feb 2024
            (1_733_011_200, 1_735_689_600),   // Dec 2024
            (4_105_123_200, 4_107_542_400),   // Feb 2100
            (13_572_144_000, 13_574_649_600), // Feb 2400
        ] {
            assert_eq!(month(start)?, (start, end));
            assert_eq!(month(end - 1)?, (start, end));
            let mut usage = Usage::default();
            usage.charge(&p, "a", start)?;
            assert!(usage.charge(&p, "b", end - 1).is_err());
            usage.charge(&p, "b", end)?;
            assert_eq!(usage.report(&p, end)["cap"]["remaining"], 1);
        }
        assert!(month(u64::MAX).is_err());
        Ok(())
    }

    #[test]
    fn rolling_releases_per_second_and_survives_restart() -> Result<()> {
        let p = pool(json!({"kind":"rolling","limit":5,"seconds":18000}));
        let mut usage = Usage::default();
        assert_eq!(usage.priority(&p, "a", 0), Some(18_000));
        usage.charge(&p, "a", 0)?;
        usage.charge(&p, "b", 0)?;
        usage.charge(&p, "a", 10)?;
        assert_eq!(usage.0["cap"].events.len(), 2);
        assert!(usage.charge(&p, "b", 17_999).is_err());
        let mut reloaded: Usage = serde_json::from_slice(&serde_json::to_vec(&usage)?)?;
        assert_eq!(reloaded.report(&p, 18_000)["cap"]["remaining"], 3);
        assert_eq!(reloaded.priority(&p, "a", 18_000), Some(18_010));
        reloaded.charge(&p, "b", 18_000)?;
        assert_eq!(reloaded.0["cap"].events.front(), Some(&(10, 2)));
        assert!(reloaded.charge(&p, "b", 17_999).is_err());
        assert_eq!(reloaded.report(&p, 36_000)["cap"]["remaining"], 5);
        assert_eq!(reloaded.priority(&p, "b", 36_000), Some(54_000));
        reloaded.charge(&p, "b", 36_000)?;
        assert_eq!(reloaded.0["cap"].events.len(), 1);
        reloaded.0.get_mut("cap").unwrap().events.clear();
        assert!(reloaded.charge(&p, "b", 36_001).is_err());
        Ok(())
    }

    #[test]
    fn observations_never_refund_a_reservation_or_revive_an_expired_period() -> Result<()> {
        let mut p = pool(json!({"kind":"observed","limit":11,"max_age_seconds":30}));
        let mut u = Usage::default();
        assert!(u.charge(&p, "a", 100).is_err());
        assert_eq!(u.report(&p, 100)["cap"]["remaining"], 0);
        u.observe(&p, "cap", 5000, 200, 100, 100)?;
        assert_eq!(u.report(&p, 100)["cap"]["remaining"], 5);
        assert_eq!(u.priority(&p, "a", 100), Some(200));
        u.charge(&p, "a", 105)?;
        u.observe(&p, "cap", 5000, 200, 100, 106)?; // replay
        u.observe(&p, "cap", 10000, 200, 110, 111)?; // higher sample
        assert_eq!(u.report(&p, 111)["cap"]["remaining"], 3);
        u.observe(&p, "cap", 2000, 200, 120, 120)?;
        let mut u: Usage = serde_json::from_slice(&serde_json::to_vec(&u)?)?;
        assert_eq!(u.report(&p, 149)["cap"]["remaining"], 2);
        assert!(u.charge(&p, "b", 150).is_err());
        let stale = u.report(&p, 150);
        assert_eq!(stale["cap"]["observed_at"], 120);
        assert_eq!(stale["cap"]["reset_at"], 200);
        assert_eq!(stale["cap"]["remaining"], 0);
        u.observe(&p, "cap", 10000, 200, 198, 198)?;
        assert_eq!(u.report(&p, 199)["cap"]["remaining"], 2);
        assert!(u.charge(&p, "b", 200).is_err());
        assert!(u.observe(&p, "cap", 10000, 300, 199, 200).is_err());
        u.observe(&p, "cap", 10000, 300, 200, 200)?;
        assert_eq!(u.report(&p, 200)["cap"]["remaining"], 11);
        p.windows.insert(
            "cap".into(),
            Window::Observed {
                limit: 22,
                max_age_seconds: 30,
            },
        );
        assert!(u.charge(&p, "b", 201).is_err());
        assert!(u.observe(&p, "cap", 10000, 300, 201, 201).is_err());
        Ok(())
    }

    #[test]
    fn idle_deadlines_can_slide_only_until_provider_usage_begins() -> Result<()> {
        let p = pool(json!({"kind":"observed","limit":100,"max_age_seconds":60}));
        let mut u = Usage::default();
        u.observe(&p, "cap", 10_000, 200, 100, 100)?;
        u.observe(&p, "cap", 10_000, 205, 105, 105)?;
        assert_eq!(u.priority(&p, "a", 105), Some(205));
        assert_eq!(u.report(&p, 105)["cap"]["remaining"], 100);
        assert!(u.observe(&p, "cap", 10_000, 204, 106, 106).is_err());
        assert!(u.observe(&p, "cap", 10_000, 300, 204, 205).is_err());
        u.observe(&p, "cap", 8_000, 210, 110, 110)?;
        assert_eq!(u.report(&p, 110)["cap"]["remaining"], 80);
        assert!(u.observe(&p, "cap", 7_000, 211, 111, 111).is_err());
        // A transient high report cannot make the same window idle again.
        u.observe(&p, "cap", 10_000, 210, 112, 112)?;
        assert!(u.observe(&p, "cap", 10_000, 213, 113, 113).is_err());
        assert!(u.observe(&p, "cap", 9_000, 213, 113, 113).is_err());
        assert_eq!(u.report(&p, 113)["cap"]["remaining"], 80);
        Ok(())
    }

    #[test]
    fn first_provider_debit_preserves_local_spend_across_restart() -> Result<()> {
        let p = pool(json!({"kind":"observed","limit":100,"max_age_seconds":60}));
        let mut u = Usage::default();
        u.observe(&p, "cap", 10_000, 200, 100, 100)?;
        u.charge(&p, "a", 105)?;
        let mut u: Usage = serde_json::from_slice(&serde_json::to_vec(&u)?)?;
        assert_eq!(u.report(&p, 105)["cap"]["observed_remaining_bps"], 10_000);
        assert!(u.observe(&p, "cap", 10_000, 206, 106, 106).is_err());
        assert!(u.observe(&p, "cap", 9_900, 206, 100, 106).is_err());
        u.observe(&p, "cap", 9_900, 207, 107, 107)?;
        let row = &u.report(&p, 107)["cap"];
        assert_eq!(row["remaining"], 98);
        assert_eq!(row["observed_remaining_bps"], 9_900);
        assert_eq!(row["reset_at"], 207);
        assert!(u.observe(&p, "cap", 9_800, 208, 108, 108).is_err());
        u.observe(&p, "cap", 10_000, 307, 207, 207)?;
        assert_eq!(u.report(&p, 207)["cap"]["remaining"], 100);
        Ok(())
    }

    #[test]
    fn invalid_samples_leave_balances_intact() -> Result<()> {
        let p = pool(json!({"kind":"observed","limit":u64::MAX,"max_age_seconds":10}));
        let mut u = Usage::default();
        u.observe(&p, "cap", 10000, 100, 50, 50)?;
        assert_eq!(u.report(&p, 50)["cap"]["remaining"], u64::MAX);
        u.charge(&p, "b", 53)?;
        let first = json!(u);
        for (bps, reset, sample, now) in [
            (10001, 100, 54, 54),
            (0, 100, 60, 54),
            (0, 100, 50, 60),
            (0, 100, 49, 55),
            (0, 100, 51, 54),
            (0, 100, 50, 51),
            (10_000, 101, 54, 54),
            (0, 90, 54, 54),
            (0, 100, 100, 100),
        ] {
            assert!(u.observe(&p, "cap", bps, reset, sample, now).is_err());
        }
        assert!(u.observe(&p, "other", 500, 100, 54, 54).is_err());
        assert_eq!(json!(u), first);
        Ok(())
    }

    #[test]
    fn invalid_configuration_cannot_be_charged() {
        let mut p = pool(json!({"kind":"rolling","limit":2,"seconds":1}));
        let mut u = Usage::default();
        assert!(u.observe(&p, "cap", 500, 100, 54, 54).is_err());
        assert!(u.charge(&p, "a", u64::MAX).is_err());
        p.windows.insert(
            "cap".into(),
            Window::Rolling {
                limit: 2,
                seconds: 0,
            },
        );
        assert!(validate(&p).is_err());
        p.windows.clear();
        assert!(validate(&p).is_err());
        assert!(u.charge(&p, "a", 0).is_err());
        assert!(u.is_empty());
    }
}
