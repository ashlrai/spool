//! An hourly mix of standalone subscription and credit writers. Each worker
//! estimate is an upper bound. Shared balances fund the mix only once.
use super::{Demand, Pace, Source, Window, hourly};
use crate::spec::{Map, Pool};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
};

#[derive(Serialize)]
struct Budget {
    budget: u64,
    planned: u64,
}

impl Budget {
    fn new(left: u64, end: Option<u64>, at: u64, cheapest: u64) -> Self {
        // Round in units once per balance. A long period can otherwise
        // strand even the cheapest whole call until its final hours.
        let budget = match end {
            None => left,
            Some(end) if end > at => hourly(left, end - at).max(cheapest).min(left),
            Some(_) => 0,
        };
        Self { budget, planned: 0 }
    }

    fn remaining(&self) -> u64 {
        self.budget - self.planned
    }
}

struct Writer<'a> {
    id: &'a str,
    group: &'a str,
    /// What each call takes from them.
    windows: Vec<(&'a str, u64)>,
    units: u64,
    deadline: u64,
    target: u64,
    expiring: usize,
}

#[derive(Default)]
struct LastUse {
    groups: Map<u64>,
    windows: Map<u64>,
}

#[cfg(test)]
thread_local! {
    static DEMANDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn demand(
    pool: &Pool,
    source: Source<'_>,
    at: u64,
    readers: &[String],
    writer: &str,
) -> (Map<Demand>, Map<u64>) {
    #[cfg(test)]
    DEMANDS.with(|count| count.set(count.get() + 1));
    super::demand(pool, source, at, readers, writer)
}

// A balance with a distant reset can be spent sooner if every consumer
// loses access before that reset. Include teams and temporarily unavailable
// workers here: a busy slot or an empty renewable window can recover.
// A spent account cap or expiring grant cannot. Neither can a renewable
// window whose full limit is below the cost of one attempt.
fn last_use(pool: &Pool, data: &Value, workers: &Map<Pace>, at: u64) -> LastUse {
    let source = Source::Report(data);
    // Actions that repeat a writer and the same ordered reader list need
    // the same demand. Compute it once per distinct list.
    let mut demands = BTreeMap::new();
    for action in pool.actions.values() {
        let mut keys = action.readers.iter().chain([&action.writer]);
        if keys.all(|id| workers.contains_key(id)) {
            demands
                .entry((action.readers.as_slice(), action.writer.as_str()))
                .or_insert_with(|| demand(pool, source, at, &action.readers, &action.writer));
        }
    }
    let mut last = LastUse::default();
    for action in pool.actions.values() {
        let Some((groups, windows)) =
            demands.get(&(action.readers.as_slice(), action.writer.as_str()))
        else {
            continue;
        };
        if !(groups.iter().all(|(id, d)| {
            let slots: u64 = pool.groups[id].slots.into();
            source.group(pool, id, at).0 >= d.units && slots >= d.slots()
        }) && windows.iter().all(|(id, units)| {
            let most = match pool.windows[id] {
                Window::Expires { .. } => source.window(pool, id, at).0,
                _ => match source.credit(id) {
                    Some((_, of)) => of,
                    None => data["windows"][id]["limit"].as_u64().unwrap_or(u64::MAX),
                },
            };
            most >= *units
        })) {
            continue;
        }
        // A team stops at the first expiry among all its members.
        let until = windows
            .keys()
            .filter_map(|id| match pool.windows[id] {
                Window::Expires { expires_at, .. } => Some(expires_at),
                _ => None,
            })
            .chain(groups.keys().filter_map(|id| pool.groups[id].expires_at))
            .min()
            .unwrap_or(u64::MAX);
        for id in groups.keys() {
            let end = last.groups.entry(id.clone()).or_default();
            *end = (*end).max(until);
        }
        for id in windows.keys() {
            let end = last.windows.entry(id.clone()).or_default();
            *end = (*end).max(until);
        }
    }
    last
}

fn include<'a>(costs: &mut BTreeMap<&'a str, u64>, id: &'a str, units: u64) {
    let cost = costs.entry(id).or_insert(units);
    *cost = (*cost).min(units);
}

pub(super) fn project(pool: &Pool, data: &Value, workers: &Map<Pace>, at: u64) -> Value {
    let source = Source::Report(data);
    let solo: BTreeSet<_> = pool
        .actions
        .values()
        .filter(|a| a.readers.is_empty())
        .map(|a| a.writer.as_str())
        .collect();
    let mut writers = Vec::new();
    for id in solo {
        let Some(pace) = workers.get(id) else {
            continue;
        };
        let (Some(deadline), Some(target)) = (pace.spend_by, pace.next_hour) else {
            continue;
        };
        let r = &pool.resources[id];
        let g = &pool.groups[&r.group];
        if r.disabled
            || pace.paused
            || pace.free_slots == 0
            || target == 0
            || !matches!(g.billing.as_str(), "subscription" | "credit")
        {
            continue;
        }
        let limits: BTreeSet<_> = pool.limits(r).map(String::as_str).collect();
        let price = |id| (id, source.price(r, id, at));
        writers.push(Writer {
            id,
            group: &r.group,
            windows: limits.into_iter().map(price).collect(),
            units: u64::from(r.units),
            deadline,
            target,
            expiring: pace.expiring_windows,
        });
    }
    if writers.is_empty() {
        return json!({"calls":{},"groups":{},"windows":{}});
    }
    writers.sort_unstable_by_key(|w| {
        (
            w.deadline,
            Reverse(w.target),
            Reverse(w.expiring),
            w.units,
            w.id,
        )
    });
    let mut group_costs = BTreeMap::new();
    let mut window_costs = BTreeMap::new();
    for writer in &writers {
        include(&mut group_costs, writer.group, writer.units);
        for &(key, price) in &writer.windows {
            include(&mut window_costs, key, price);
        }
    }
    let last = last_use(pool, data, workers, at);
    let mut groups: BTreeMap<_, _> = group_costs
        .into_iter()
        .map(|(id, cost)| {
            let (left, _, _) = source.group(pool, id, at);
            // Undated account limits remain full cumulative caps.
            let end = pool.groups[id]
                .expires_at
                .map(|t| t.min(*last.groups.get(id).unwrap_or(&0)));
            (id, Budget::new(left, end, at, cost))
        })
        .collect();
    let mut windows: BTreeMap<_, _> = window_costs
        .into_iter()
        .map(|(id, cost)| {
            let (left, end) = source.window(pool, id, at);
            let end = end.map(|t| t.min(*last.windows.get(id).unwrap_or(&0)));
            (id, Budget::new(left, end, at, cost))
        })
        .collect();
    let mut calls = BTreeMap::new();
    for writer in &writers {
        let group = groups.get_mut(writer.group).unwrap();
        // Divide before multiplying. The debit fits in every residual
        // balance even when an allowance contains u64::MAX units.
        let covered = |n: u64, &(id, price): &(&str, u64)| n.min(windows[id].remaining() / price);
        let funded = writer.target.min(group.remaining() / writer.units);
        let count = writer.windows.iter().fold(funded, covered);
        group.planned += count * writer.units;
        for &(id, price) in &writer.windows {
            windows.get_mut(id).unwrap().planned += count * price;
        }
        calls.insert(writer.id, count);
    }
    json!({"calls":calls,"groups":groups,"windows":windows})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resource(group: &str, units: u32) -> Value {
        json!({"group":group,"units":units,"context_bytes":8192,"command":["unused"]})
    }

    fn estimate(pool: Value, groups: Value) -> Value {
        let pool: Pool = serde_json::from_value(pool).unwrap();
        pool.validate().unwrap();
        let windows = crate::quota::Usage::default().report(&pool, 0);
        let mut data = json!({"as_of":0,"groups":groups,"windows":windows});
        crate::pace::add_report(&pool, &mut data);
        data["pace"]["mix"].take()
    }

    #[test]
    fn different_costs_and_deadlines_draw_from_one_shared_unit_target() {
        let mut fast = resource("team", 2);
        fast["windows"] = json!(["shared", "grant"]);
        let pool = json!({"version":1,"default":"other",
            "groups":{
                "team":{"billing":"subscription","limit":5,"slots":1,"windows":["shared"]},
                "extra":{"billing":"credit","limit":9,"slots":1,"windows":["shared"],"expires_at":7200}
            },
            "windows":{
                "grant":{"kind":"expires","expires_at":600,"limit":5},
                "shared":{"kind":"rolling","seconds":7200,"limit":12}
            },
            "resources":{"fast":fast,"alias":resource("team",1),"other":resource("extra",1)},
            "actions":{"fast":{"writer":"fast"},"alias":{"writer":"alias"},"other":{"writer":"other"}}
        });
        // Fast's grant expires first. Of the other two, the larger
        // hourly target wins the residual two units of the shared cap.
        let mix = estimate(
            pool,
            json!({
                "team":{"remaining":5,"active":0},"extra":{"remaining":9,"active":0}
            }),
        );
        assert_eq!(
            mix,
            json!({
                "calls":{"alias":0,"fast":2,"other":2},
                "groups":{"team":{"budget":5,"planned":4},"extra":{"budget":5,"planned":2}},
                "windows":{"grant":{"budget":5,"planned":4},"shared":{"budget":6,"planned":6}}
            })
        );
    }

    #[test]
    fn only_eligible_solo_writers_set_the_minimum_whole_call() {
        let account = json!({"billing":"subscription","limit":19,"slots":1,"expires_at":604800});
        let mut pool = json!({"version":1,"default":"a",
            "groups":{"g":account},
            "resources":{"a":resource("g",5),"b":resource("g",3),"c":resource("g",3),
                         "reader":resource("g",1),"team_only":resource("g",1),"off":resource("g",1)},
            "actions":{"a":{"writer":"a"},"b":{"writer":"b"},"c":{"writer":"c"},
                       "duplicate":{"writer":"b"},"off":{"writer":"off"},
                       "team":{"readers":["reader"],"writer":"team_only"}}
        });
        pool["resources"]["off"]["disabled"] = json!(true);
        let mut groups = json!({"g":{"remaining":19,"active":0}});
        for id in ["paused", "busy", "api", "local", "empty", "undated"] {
            pool["groups"][id] = account.clone();
            pool["resources"][id] = resource(id, 1);
            pool["actions"][id] = json!({"writer":id});
            groups[id] = groups["g"].clone();
        }
        groups["paused"]["paused_until"] = json!(500);
        groups["busy"]["active"] = json!(1);
        groups["empty"]["remaining"] = json!(0);
        pool["groups"]["undated"]["expires_at"] = Value::Null;
        for id in ["api", "local"] {
            pool["groups"][id]["billing"] = json!(id);
        }
        assert_eq!(
            estimate(pool, groups),
            json!({
                "calls":{"a":0,"b":1,"c":0},
                "groups":{"g":{"budget":3,"planned":3}},"windows":{}
            })
        );
    }

    #[test]
    fn an_empty_mix_does_not_compute_demand() {
        let account = json!({"billing":"subscription","limit":19,"slots":1,"expires_at":604800});
        let mut pool = json!({"version":1,"default":"a",
            "groups":{"g":account},
            "resources":{"a":resource("g",5),"b":resource("g",3),"c":resource("g",3),
                         "reader":resource("g",1),"team_only":resource("g",1),"off":resource("g",1)},
            "actions":{"a":{"writer":"a"},"b":{"writer":"b"},"c":{"writer":"c"},
                       "duplicate":{"writer":"b"},"off":{"writer":"off"},
                       "team":{"readers":["reader"],"writer":"team_only"}}
        });
        let mut groups = json!({"g":{"remaining":19,"active":0}});
        for id in ["paused", "busy", "api", "local", "empty", "undated"] {
            pool["groups"][id] = account.clone();
            pool["resources"][id] = resource(id, 1);
            pool["actions"][id] = json!({"writer":id});
            groups[id] = groups["g"].clone();
        }
        groups["paused"]["paused_until"] = json!(500);
        groups["busy"]["active"] = json!(1);
        groups["empty"]["remaining"] = json!(0);
        pool["groups"]["undated"]["expires_at"] = Value::Null;
        for id in ["api", "local"] {
            pool["groups"][id]["billing"] = json!(id);
        }
        for resource in pool["resources"].as_object_mut().unwrap().values_mut() {
            resource["disabled"] = json!(true);
        }
        let mut pool: Pool = serde_json::from_value(pool).unwrap();
        pool.validate().unwrap();
        let windows = crate::quota::Usage::default().report(&pool, 0);
        let mut data = json!({"as_of":0,"groups":groups,"windows":windows});
        DEMANDS.with(|count| count.set(0));
        crate::pace::add_report(&pool, &mut data);
        assert_eq!(
            data["pace"]["mix"],
            json!({"calls":{},"groups":{},"windows":{}})
        );
        assert_eq!(DEMANDS.with(|count| count.get()), 0);
        pool.resources.get_mut("b").unwrap().disabled = false;
        crate::pace::add_report(&pool, &mut data);
        assert_eq!(data["pace"]["mix"]["calls"]["b"], json!(1));
        // `b` and `duplicate` share one writer and reader list, so their
        // demand is computed once.
        assert_eq!(DEMANDS.with(|count| count.get()), 1);
    }

    #[test]
    fn same_deadline_prefers_more_expiring_windows_without_overflowing() {
        let mut scoped = resource("g", 1);
        scoped["windows"] = json!(["scope"]);
        let pool = json!({"version":1,"default":"a",
            "groups":{"g":{"billing":"subscription","limit":u64::MAX,"slots":1,"expires_at":60}},
            "windows":{"scope":{"kind":"expires","limit":u64::MAX,"expires_at":60}},
            "resources":{"a":resource("g",1),"z":scoped},
            "actions":{"a":{"writer":"a"},"z":{"writer":"z"}}
        });
        let mix = estimate(pool, json!({"g":{"remaining":u64::MAX,"active":0}}));
        assert_eq!(mix["calls"], json!({"a":0,"z":u64::MAX}));
        assert_eq!(mix["groups"]["g"]["planned"], u64::MAX);
        assert_eq!(mix["windows"]["scope"]["planned"], u64::MAX);
    }
}
