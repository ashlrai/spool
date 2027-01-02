//! Project a complete dispatch from one ledger snapshot. Planning and the
//! operator's report share the arithmetic. Only Ledger::stage_at can spend.
mod mix;

use crate::{
    credit::{self, Credit},
    quota::Window,
    spec::{Action, Map, Pool, Resource},
    store::{Ledger, Occupancy},
};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[derive(Serialize, Debug)]
pub(crate) struct Pace {
    workers: usize,
    pub funded: u64,
    limiting_groups: Vec<String>,
    limiting_windows: Vec<String>,
    pub free_slots: u64,
    paused: bool,
    pub spend_by: Option<u64>,
    pub next_hour: Option<u64>,
    // For comparable solo options, an extra allowance resetting at this
    // deadline can be used by the same dispatch on a scoped model.
    pub expiring_windows: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    notes: Vec<String>,
}

#[derive(Default)]
struct Demand {
    units: u64,
    readers: u64,
}

// The CLI already read the ledger to construct its usage response. Use the
// balances in that response, without reopening a concurrently changing file.
#[derive(Clone, Copy)]
enum Source<'a> {
    Report(&'a Value),
    Live(&'a Ledger, Option<&'a Occupancy>),
}

impl Source<'_> {
    /// Whether an account gives only what would be lost, and now nothing would.
    fn closed(self, pool: &Pool, id: &str, at: u64) -> bool {
        match self {
            Self::Report(data) => {
                let choice = &data["groups"][id]["may_use"];
                choice["how"] == "leftover" && choice["lost_until"].is_null()
            }
            Self::Live(l, _) => l.closed(pool, id, at),
        }
    }

    // Offers can change the order of work. Capacity always comes from
    // the actual window and account debits, including during a 2x period.
    fn benefit(self, pool: &Pool, id: &str, at: u64) -> Option<u64> {
        match self {
            Self::Report(data) => data["windows"][id]["benefit_until"]
                .as_u64()
                .filter(|t| *t > at),
            Self::Live(l, _) => l.claude_offer.as_ref()?.deadline(pool, id, at),
        }
    }
    fn group(self, pool: &Pool, id: &str, at: u64) -> (u64, u64, bool) {
        let group = &pool.groups[id];
        let (places, units, active, paused) = match self {
            Self::Report(data) => {
                let row = &data["groups"][id];
                (
                    row["places"].as_u64().unwrap_or(group.slots.into()),
                    row["remaining"].as_u64().unwrap_or(0),
                    row["active"].as_u64().unwrap_or(u64::MAX),
                    row["paused_until"].is_u64(),
                )
            }
            Self::Live(l, occupancy) => (
                crate::extra::places(l, pool, id, at).into(),
                group.limit.saturating_sub(*l.spent.get(id).unwrap_or(&0)),
                occupancy.map_or_else(
                    || l.busy(pool, id) as u64,
                    |groups| u64::from(groups.busy(id, group)),
                ),
                l.paused_until(id, at).is_some(),
            ),
        };
        let expired = group.expires_at.is_some_and(|t| t <= at);
        let free = if paused || expired {
            0
        } else {
            places.saturating_sub(active)
        };
        let none = expired || self.closed(pool, id, at);
        (if none { 0 } else { units }, free, paused)
    }

    /// What is left of a credit and all of it, in millionths of a dollar. The units of its
    /// limit are parts of the whole, which say nothing about how many calls that is.
    fn credit(self, id: &str) -> Option<(u64, u64)> {
        match self {
            Self::Report(data) => {
                let credit = &data["windows"][id]["credit"];
                let part = |name: &str| credit[name].as_u64();
                Some((part("left_micro_usd")?, part("of_micro_usd")?))
            }
            Self::Live(l, _) => l.usage.credit(id).map(Credit::money),
        }
    }

    /// What one call of this worker takes from it. Without a known price nobody pays for
    /// it with a credit.
    fn price(self, r: &Resource, id: &str, at: u64) -> u64 {
        match self.credit(id) {
            Some(_) => credit::most(r, at).map_or(u64::MAX, |most| most.max(1)),
            None => r.units.into(),
        }
    }

    /// What can still be used of a limit, and until when.
    fn window(self, pool: &Pool, id: &str, at: u64) -> (u64, Option<u64>) {
        let (units, end) = self.units(pool, id, at);
        let Some((left, of)) = self.credit(id).filter(|_| units > 0) else {
            return (units, end);
        };
        let limit = u128::from(pool.windows[id].limit().max(1));
        let kept = u128::from(self.kept(pool, id, at)) * u128::from(of) / limit;
        (left.saturating_sub(kept as u64), end)
    }

    fn kept(self, pool: &Pool, id: &str, at: u64) -> u64 {
        match self {
            Self::Report(data) => data["windows"][id]["kept"].as_u64().unwrap_or(0),
            Self::Live(l, _) => l.kept(pool, id, at),
        }
    }

    /// A limit the plan does not have does not set how fast to spend.
    fn absent(self, id: &str) -> bool {
        match self {
            Self::Report(data) => data["windows"][id]["absent"] == true,
            Self::Live(l, _) => l.usage.absent(id),
        }
    }

    /// Whether a shorter limit holds back the longest one of its plan, where that is known. A
    /// call is one unit in both, which does not say how much of each it takes.
    fn holds_back(self, id: &str) -> Option<bool> {
        match self {
            Self::Report(data) => data["windows"][id]["holds_back"].as_bool(),
            Self::Live(l, _) => l.holds_back.get(id).copied(),
        }
    }

    fn units(self, pool: &Pool, id: &str, at: u64) -> (u64, Option<u64>) {
        let window = pool.windows[id];
        let kept = || self.kept(pool, id, at);
        match self {
            Self::Report(data) => {
                let row = &data["windows"][id];
                let end = match window {
                    Window::Expires { expires_at, .. } => Some(expires_at),
                    Window::Rolling { seconds, .. } => {
                        row["reset_at"].as_u64().or_else(|| at.checked_add(seconds))
                    }
                    // Nothing of it can be lost before it has begun and gone by.
                    _ if crate::holdings::waits(id, row) => {
                        crate::holdings::length(pool, id).and_then(|all| at.checked_add(all))
                    }
                    _ => row["reset_at"].as_u64(),
                };
                let left = row["goes_on"].as_u64().or(row["remaining"].as_u64());
                (left.unwrap_or(0).saturating_sub(kept()), end)
            }
            Self::Live(l, _) if !l.unavailable.contains(id) => {
                let (left, end) = l.usage.left_and_end(pool, id, at);
                // Nothing of it can be lost before it has begun and gone by.
                let end = match l.unbegun.contains(id) && !l.usage.absent(id) {
                    true => crate::holdings::length(pool, id).and_then(|all| at.checked_add(all)),
                    false => end,
                };
                (left.saturating_sub(kept()), end)
            }
            _ => (0, None),
        }
    }
}

fn hourly(funded: u64, seconds: u64) -> u64 {
    // Round only after taking the ratio. A reset within one hour makes
    // every remaining whole attempt due. u64::MAX is a valid group cap.
    (u128::from(funded) * u128::from(seconds.min(3600))).div_ceil(u128::from(seconds)) as u64
}

fn demand(
    pool: &Pool,
    source: Source<'_>,
    at: u64,
    readers: &[String],
    writer: &str,
) -> (Map<Demand>, Map<u64>) {
    let mut groups = Map::<Demand>::new();
    let mut windows = Map::<u64>::new();
    for (key, reader) in readers
        .iter()
        .map(|k| (k.as_str(), true))
        .chain([(writer, false)])
    {
        let r = &pool.resources[key];
        let group = groups.entry(r.group.clone()).or_default();
        group.units += u64::from(r.units);
        group.readers += u64::from(reader);
        // A scope repeated at account and model level charges the worker
        // once. Two distinct workers sharing it each owe their own units.
        for id in pool.limits(r).collect::<BTreeSet<_>>() {
            let all = windows.entry(id.clone()).or_default();
            *all = all.saturating_add(source.price(r, id, at));
        }
    }

    (groups, windows)
}

impl Demand {
    // The writer can reuse a reader slot only after the readers finish.
    fn slots(&self) -> u64 {
        self.readers.max(1)
    }
}

#[derive(Clone, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Limit {
    Account(String),
    Slots(String),
    Window(String),
}

/// Each entry describes the available balance and one whole attempt's
/// demand. Hypothetical peers must share all three kinds of limits.
pub(crate) fn costs(
    pool: &Pool,
    ledger: &Ledger,
    at: u64,
    action: &Action,
) -> Vec<(Limit, u64, u64)> {
    let source = Source::Live(ledger, None);
    let (groups, windows) = demand(pool, source, at, &action.readers, &action.writer);
    let mut costs = Vec::with_capacity(2 * groups.len() + windows.len());
    for (id, d) in groups {
        let (left, free, _) = source.group(pool, &id, at);
        costs.push((Limit::Account(id.clone()), left, d.units));
        costs.push((Limit::Slots(id), free, d.slots()));
    }
    for (id, units) in windows {
        let (left, _) = source.window(pool, &id, at);
        costs.push((Limit::Window(id), left, units));
    }
    costs
}

fn project(pool: &Pool, source: Source<'_>, at: u64, readers: &[String], writer: &str) -> Pace {
    let (groups, windows) = demand(pool, source, at, readers, writer);
    let mut hard = None;
    let mut paused = false;
    let mut free_slots = u64::MAX;
    let mut notes = Vec::new();
    let mut accounts = Map::new();
    for (id, demand) in groups {
        let (left, free, stopped) = source.group(pool, &id, at);
        paused |= stopped;
        free_slots = free_slots.min(free / demand.slots());
        hard = hard.into_iter().chain(pool.groups[&id].expires_at).min();
        // Raising a limit cannot restore expired access. Without a note
        // this looks the same as a spent account.
        if let Some(end) = pool.groups[&id].expires_at.filter(|t| *t <= at) {
            notes.push(format!(
                "group {id} expired at {end}; renew its access and set a later expires_at in the pool, or use another worker"
            ));
        } else if left < demand.units && source.closed(pool, &id, at) {
            notes.push(format!(
                "group {id} gives only what would be lost, and now nothing would"
            ));
        } else if left < demand.units {
            notes.push(format!(
                "group {id} cannot fund one whole attempt; raise its limit in the pool, or use another worker"
            ));
        }
        accounts.insert(id, left / demand.units);
    }

    let mut allowances = Map::new();
    let (mut binding, mut holding) = (None, None);
    let mut resets = Vec::new();
    let mut expiries = Vec::new();
    for (id, units) in windows {
        let (left, deadline) = source.window(pool, &id, at);
        if let Some(end) = source.benefit(pool, &id, at) {
            hard = hard.into_iter().chain([end]).min();
            expiries.push(end);
        }
        let calls = left / units;
        // The configured limit of a missing window is no allowance to pace against.
        if source.absent(&id) {
            continue;
        }
        if let Window::Expires { expires_at, .. } = pool.windows[&id] {
            hard = hard.into_iter().chain([expires_at]).min();
            // No reset follows an expired or spent grant. Without a note
            // this looks the same as a renewable window waiting to reset.
            if expires_at <= at {
                notes.push(format!(
                    "window {id} expired at {expires_at}; add a renewed grant to the pool as a new window, or use another worker"
                ));
            } else if left < units {
                notes.push(format!(
                    "window {id} cannot fund one whole attempt; raise its limit or add a new window in the pool, or use another worker"
                ));
            }
            // An equally binding reset cannot release this grant early.
            resets.push((calls, expires_at));
        } else if let Some(end) = deadline {
            match source.holds_back(&id) {
                // It comes back before the longer one needs it.
                Some(false) => {
                    allowances.insert(id, calls);
                    continue;
                }
                Some(true) => holding = holding.into_iter().chain([end]).min(),
                None => {}
            }
            resets.push((calls, end));
        }
        binding = binding.into_iter().chain([calls]).min();
        allowances.insert(id, calls);
    }
    let funded = *accounts
        .values()
        .chain(allowances.values())
        .min()
        .expect("writer group");
    // A short window with 40 calls left cannot make a single remaining
    // weekly call expire in five minutes. If two windows bind equally,
    // only the later reset releases their intersection. A hard expiry
    // always caps the opportunity, including on a nonbinding grant.
    // No reset renews an account cap. When the cap is below every window,
    // its calls stay usable past the short resets, so pace to the last.
    let renewal = resets
        .iter()
        .filter(|(calls, _)| Some(*calls) == binding || binding > Some(funded))
        .map(|(_, end)| *end)
        .max();
    // What a limit does not use is lost if it holds a longer one back.
    let renewal = holding.or(renewal);
    let spend_by = hard
        .into_iter()
        .chain(renewal)
        .min()
        .filter(|&end| funded > 0 && end > at);
    let expiring_windows = resets
        .iter()
        .map(|(_, end)| *end)
        .chain(expiries)
        .filter(|end| Some(*end) == spend_by)
        .count();
    let limiting = |balances: Map<u64>| {
        balances
            .into_iter()
            .filter_map(|(id, calls)| (calls == funded).then_some(id))
            .collect()
    };
    Pace {
        workers: readers.len() + 1,
        funded,
        limiting_groups: limiting(accounts),
        limiting_windows: limiting(allowances),
        free_slots,
        paused,
        spend_by,
        expiring_windows,
        next_hour: spend_by.map(|end| hourly(funded, end - at)),
        notes,
    }
}

pub(crate) fn action(pool: &Pool, ledger: &Ledger, at: u64, action: &Action) -> Pace {
    action_with_occupancy(pool, ledger, at, action, None)
}

pub(crate) fn action_with_occupancy(
    pool: &Pool,
    ledger: &Ledger,
    at: u64,
    action: &Action,
    occupancy: Option<&Occupancy>,
) -> Pace {
    project(
        pool,
        Source::Live(ledger, occupancy),
        at,
        &action.readers,
        &action.writer,
    )
}

pub(crate) fn writer(pool: &Pool, ledger: &Ledger, at: u64, key: &str) -> Pace {
    project(pool, Source::Live(ledger, None), at, &[], key)
}

pub(crate) fn available_mix(pool: &Pool, data: &Value, workers: &Map<Pace>, at: u64) -> Value {
    mix::project(pool, data, workers, at)
}

pub(crate) fn add_report(pool: &Pool, data: &mut Value) {
    let at = data["as_of"].as_u64().expect("usage timestamp");
    let source = Source::Report(data);
    let workers: Map<_> = pool
        .resources
        .iter()
        .filter(|(_, r)| !r.disabled)
        .map(|(k, _)| (k.clone(), project(pool, source, at, &[], k)))
        .collect();
    let actions: Map<_> = pool
        .actions
        .iter()
        .filter(|(_, a)| {
            a.readers
                .iter()
                .chain([&a.writer])
                .all(|k| workers.contains_key(k))
        })
        .map(|(k, a)| (k.clone(), project(pool, source, at, &a.readers, &a.writer)))
        .collect();
    let mix = mix::project(pool, data, &workers, at);
    data["pace"] = json!({"workers":workers,"actions":actions,"mix":mix});
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Ledger;
    use serde_json::json;

    #[test]
    fn round_fractional_calls_up_without_overflowing() {
        assert_eq!(hourly(0, 1), 0);
        assert_eq!(hourly(u64::MAX, 3599), u64::MAX);
        assert_eq!(hourly(u64::MAX, u64::MAX), 3600);
        assert_eq!(hourly(2, 7200), 1);
        assert_eq!(hourly(2, 7199), 2);
    }

    #[test]
    fn what_a_shorter_limit_has_left_is_lost_only_if_it_holds_the_longer_one_back() {
        let observed = json!({"kind":"observed","limit":10_000,"max_age_seconds":300});
        let p: Pool = serde_json::from_value(json!({
            "version":1, "default":"run", "windows":{"short":observed,"week":observed},
            "groups":{"plan":{"slots":1,"billing":"subscription","limit":99_999,"windows":["short","week"]}},
            "resources":{"a":{"group":"plan","units":1,"command":["a"],"context_bytes":1}},
            "actions":{"run":{"writer":"a"}}
        }))
        .unwrap();
        let (short, week) = (100 + 3600, 100 + 6 * 86_400);
        let pace = |left: u16, holds: Option<bool>| {
            let mut ledger = Ledger::default();
            for (id, left, end) in [("short", left, short), ("week", 8500, week)] {
                let usage = &mut ledger.usage;
                usage.observe(&p, id, left, end, 100, 100).unwrap();
            }
            ledger.holds_back = holds
                .map(|holds| ("short".into(), holds))
                .into_iter()
                .collect();
            let pace = writer(&p, &ledger, 100, "a");
            (pace.spend_by, pace.funded)
        };
        // Its five hours come back often enough, however little of them is left now.
        assert_eq!(pace(6000, Some(false)), (Some(week), 6000));
        assert_eq!(pace(0, Some(false)), (None, 0));
        // They let less through than the week has left, so they are used while they are there,
        // also if all of them is.
        assert_eq!(pace(10_000, Some(true)), (Some(short), 8500));
        assert_eq!(pace(6000, Some(true)), (Some(short), 6000));
        // As long as nobody knows, the one with fewer calls left decides.
        assert_eq!(pace(10_000, None), (Some(week), 8500));
        assert_eq!(pace(6000, None), (Some(short), 6000));
    }

    #[test]
    fn a_missing_short_limit_below_the_week_still_spends_by_the_week() {
        let p: Pool = serde_json::from_value(json!({
            "version":1, "default":"run",
            "windows":{
                "cap":{"kind":"observed","limit":11,"max_age_seconds":300},
                "week":{"kind":"observed","limit":22,"max_age_seconds":300}
            },
            "groups":{"cpu":{"slots":1,"billing":"subscription","limit":999,"windows":["cap","week"]}},
            "resources":{"a":{"group":"cpu","units":1,"command":["a"],"context_bytes":1}},
            "actions":{"run":{"writer":"a"}}
        }))
        .unwrap();
        p.validate().unwrap();
        let mut ledger = Ledger::default();
        let week = 100 + 3 * 86_400;
        ledger.usage.apply_absent(&p, "cap", 100, 100);
        ledger
            .usage
            .observe(&p, "week", 10_000, week, 100, 100)
            .unwrap();
        let pace = writer(&p, &ledger, 100, "a");
        assert_eq!(pace.spend_by, Some(week));
        assert_eq!(pace.limiting_windows, vec!["week".to_string()]);
    }
}
