//! More places for a plan while something of it would be lost. `slots` in the pool is
//! what a person thought right for every day. Try one more place at a time, or up to
//! four in the last hour of work when there may be no time to wait for calls to finish.
use crate::{
    spec::{Map, Pool},
    store::{Ledger, change, now, went_by},
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};

const HOUR: u64 = 3600;
/// Whoever names a time further away means a limit that is used up, not too many calls.
const SOON: u64 = 600;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Extra {
    /// Beside `slots`. Below zero after a refusal.
    places: i64,
    /// A shift that ended does not leave them for ever.
    until: u64,
    /// When what is left expires.
    ends_at: u64,
    /// After "too many" it stays as it is for a while.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refused_at: Option<u64>,
    /// When it got the last one. What that takes shows only after a while.
    #[serde(default)]
    grown_at: u64,
    /// With these the plan is used up by its end.
    #[serde(default)]
    enough: bool,
}

/// A session on a maker's computers keeps the places its pool names.
fn hosted(pool: &Pool, group: &str) -> bool {
    pool.resources
        .values()
        .any(|worker| worker.group == group && crate::hosted::is(worker))
}

/// How many calls this account may have at once.
pub(crate) fn places(ledger: &Ledger, pool: &Pool, group: &str, at: u64) -> u32 {
    let slots = pool.groups[group].slots;
    if hosted(pool, group) {
        return slots;
    }
    let extra = ledger.extra.get(group).filter(|extra| extra.until > at);
    extra.map_or(slots, |extra| {
        let all = i64::from(slots).saturating_add(extra.places);
        u32::try_from(all.max(1)).unwrap_or(u32::MAX)
    })
}

/// How many calls at once use up what each account has left, when that expires, and when the
/// work until then is over if no shift ever pauses.
pub(crate) type Needed = BTreeMap<String, (f64, u64, u64)>;

/// Beside what the pool says, for all accounts together.
pub(crate) fn all(ledger: &Ledger, pool: &Pool, at: u64) -> usize {
    let places = |id: &String| places(ledger, pool, id, at) as usize;
    pool.groups.keys().map(places).sum()
}

/// Gives more places to accounts that would lose something, and takes back what one has
/// too many. Within one place of what it needs nothing changes, or it would go up and down.
fn plan(all: &Map<Extra>, pool: &Pool, needed: &Needed, at: u64) -> Map<Extra> {
    let mut next = all.clone();
    let quiet = |extra: &Extra| {
        let then = extra.refused_at;
        then.is_some_and(|then| !went_by(then, HOUR, at))
    };
    for (id, &(needs, ends_at, over_at)) in needed {
        // A key costs only what it is used for, and a computer has more tomorrow.
        let paid = |billing: &str| !matches!(billing, "api" | "local");
        let Some(group) = pool
            .groups
            .get(id)
            .filter(|g| paid(&g.billing) && !hosted(pool, id))
        else {
            continue;
        };
        let slots = i64::from(group.slots);
        let lacks = |places: i64| needs >= (slots + places) as f64 + 0.5;
        if !next.contains_key(id) && !lacks(0) {
            continue;
        }
        let extra = next.entry(id.clone()).or_insert(Extra {
            places: 1,
            until: 0,
            ends_at,
            refused_at: None,
            grown_at: at,
            enough: false,
        });
        if !quiet(extra) {
            if needs <= (slots + extra.places - 1) as f64 {
                extra.places = needs.ceil() as i64 - slots;
            }
            if (1..=HOUR).contains(&over_at.saturating_sub(at)) && lacks(extra.places) {
                let last = (needs.min(1e6) as i64 - slots).min(slots.clamp(1, 4));
                extra.places = extra.places.max(last);
            }
        }
        extra.enough = !lacks(extra.places);
        extra.ends_at = ends_at;
        if extra.enough && extra.places <= 0 && !quiet(extra) {
            extra.until = 0;
        } else if extra.until < ends_at.min(at + HOUR / 2) || extra.until > ends_at {
            // Not in every round, or each of them would write.
            extra.until = ends_at.min(at + HOUR);
        }
    }
    next.retain(|id, extra| !hosted(pool, id) && (extra.until > at || quiet(extra)));
    next
}

/// Before a shift hands out jobs. Whether anything is different now.
pub(crate) fn look(
    pool: &Pool,
    state: &Path,
    ledger: &mut Ledger,
    needed: &Needed,
) -> Result<bool> {
    let at = now();
    if plan(&ledger.extra, pool, needed, at) == ledger.extra {
        return Ok(false);
    }
    change(state, |l| {
        l.extra = plan(&l.extra, pool, needed, at);
        ledger.extra = l.extra.clone();
        Ok(())
    })?;
    Ok(true)
}

/// A call of this account ended well while the ledger still has it. If every place was
/// taken, there may be room for one more. Calls that end together show that only once.
pub(crate) fn worked(ledger: &mut Ledger, pool: &Pool, group: &str, at: u64) {
    let full = ledger.busy(pool, group) >= places(ledger, pool, group, at) as usize;
    if let Some(extra) = ledger.extra.get_mut(group)
        && full
        && !extra.enough
        && went_by(extra.grown_at, HOUR / 4, at)
        && extra.until > at
        && extra.refused_at.is_none_or(|then| went_by(then, HOUR, at))
    {
        extra.places += 1;
        extra.grown_at = at;
    }
}

/// This account did not take a call although something of it was left. The ledger still
/// has the call. Whoever is refused together with it says nothing new.
pub(crate) fn refused(ledger: &mut Ledger, pool: &Pool, group: &str, ends: Option<u64>, at: u64) {
    let busy = ledger.busy(pool, group) as i64;
    if ledger.paused_until(group, at).is_some() || ends.is_some_and(|end| end > at + SOON) {
        return;
    }
    let slots = i64::from(pool.groups[group].slots);
    if let Some(extra) = ledger.extra.get_mut(group).filter(|e| e.until > at) {
        extra.places = extra.places.min(busy - 1 - slots).max(1 - slots);
        extra.refused_at = Some(at);
    }
}

/// While this computer has no room, nobody gets a place beside `slots`.
pub(crate) fn only_fewer(ledger: &mut Ledger) {
    ledger.extra.retain(|_, extra| extra.places < 0);
}

/// Why an account has more or fewer places than its pool says.
pub(crate) fn why(ledger: &Ledger, pool: &Pool, group: &str, at: u64) -> Option<String> {
    let slots = pool.groups[group].slots;
    let now = places(ledger, pool, group, at);
    let extra = ledger.extra.get(group)?;
    let many = |n: u32| crate::trace::many(n.into(), "job");
    let ends = crate::leftover::told(extra.ends_at, at);
    match extra.refused_at {
        // This stays for up to an hour after a shift, and the forecast is newer.
        _ if now > slots => Some(format!(
            "takes up to {} at once instead of {slots}, because a shift saw that some of its plan would expire {ends}",
            many(now)
        )),
        Some(then) if now < slots => Some(format!(
            "takes up to {} at once instead of {slots}, because it refused more {}",
            many(now),
            crate::leftover::told(then, at)
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pool(slots: u32) -> Pool {
        let account = |billing: &str| json!({"billing":billing,"slots":slots,"limit":100});
        let worker =
            |group: &str| json!({"group":group,"units":1,"context_bytes":8192,"command":["true"]});
        serde_json::from_value(json!({"version":1,"default":"plan",
            "groups":{"plan":account("subscription"),"key":account("api"),"own":account("local")},
            "resources":{"plan":worker("plan"),"key":worker("key"),"own":worker("own")},
            "actions":{"plan":{"writer":"plan"}}}))
        .unwrap()
    }

    fn with_cloud(slots: u32) -> Pool {
        let mut pool = pool(slots);
        let mut cloud = pool.groups["plan"].clone();
        cloud.slots = 1;
        pool.groups.insert("cloud".into(), cloud);
        let worker = serde_json::from_value(json!({
            "group":"cloud","units":1,"context_bytes":8192,"command":["true"],
            "target":{"kind":"hosted_session","provider":"claude"}
        }))
        .unwrap();
        pool.resources.insert("cloud".into(), worker);
        pool
    }

    fn busy(ledger: &mut Ledger, calls: usize) {
        ledger.pending.clear();
        for n in 0..calls {
            let call = json!({"groups":["plan"],"step":1,"role":"writer","total_units":1});
            let call = serde_json::from_value(call).unwrap();
            ledger.pending.insert(format!("q-{n}"), call);
        }
    }

    /// So many calls at once would use up what every account has until then.
    fn needs(calls: f64, end: u64) -> Needed {
        ["plan", "key", "own"]
            .map(|id| (id.to_owned(), (calls, end, end)))
            .into()
    }

    #[test]
    fn a_cloud_session_keeps_the_one_place_its_pool_allows() {
        let (pool, at) = (with_cloud(2), 1_000_000);
        let end = at + 24 * HOUR;
        let mut needed = needs(9.0, end);
        needed.insert("cloud".into(), (9.0, end, end));
        let extra = plan(&Map::new(), &pool, &needed, at);
        let ledger = Ledger {
            extra,
            ..Ledger::default()
        };
        assert_eq!(places(&ledger, &pool, "plan", at), 3);
        assert_eq!(
            places(&ledger, &pool, "cloud", at),
            1,
            "nobody allowed a second cloud session"
        );
    }

    #[test]
    fn one_place_more_while_something_would_be_lost_and_the_next_once_that_one_worked() {
        let (pool, at) = (pool(2), 1_000_000);
        let end = at + 24 * HOUR;
        let mut l = Ledger::default();
        let has = |l: &Ledger, at| places(l, &pool, "plan", at);
        assert_eq!(has(&l, at), 2);
        l.extra = plan(&l.extra, &pool, &needs(2.4, end), at);
        assert_eq!((has(&l, at), l.extra.len()), (2, 0));

        l.extra = plan(&l.extra, &pool, &needs(9.0, end), at);
        assert_eq!(has(&l, at), 3);
        assert_eq!(
            Vec::from_iter(l.extra.keys()),
            ["plan"],
            "only a plan loses something"
        );
        // A shift that ended leaves it for an hour at most.
        assert_eq!(has(&l, at + HOUR), 2);

        let at = at + HOUR / 4;
        busy(&mut l, 2);
        worked(&mut l, &pool, "plan", at);
        assert_eq!(has(&l, at), 3, "the third place was not tried yet");
        busy(&mut l, 3);
        worked(&mut l, &pool, "plan", at);
        assert_eq!(has(&l, at), 4);
        assert!(
            why(&l, &pool, "plan", at)
                .unwrap()
                .starts_with("takes up to 4 jobs at once instead of 2")
        );
        // Four calls that end together show only once that there is room.
        busy(&mut l, 4);
        for _ in 0..4 {
            worked(&mut l, &pool, "plan", at + 60);
        }
        assert_eq!(has(&l, at + 60), 4);
    }

    #[test]
    fn places_stay_where_they_use_up_a_plan_and_only_what_is_too_much_goes() {
        let (pool, start) = (pool(1), 1_000_000);
        let end = start + 48 * HOUR;
        let mut l = Ledger::default();
        // Each call takes a percent in an hour, and 60 percent are left for ten hours.
        let (mut left, mut at) = (60.0, end - 10 * HOUR);
        let mut all = vec![];
        while at < end {
            let ahead = (end - at) as f64 / HOUR as f64;
            l.extra = plan(&l.extra, &pool, &needs(left / ahead, end), at);
            let n = places(&l, &pool, "plan", at);
            busy(&mut l, n as usize);
            worked(&mut l, &pool, "plan", at);
            left -= f64::from(n) / 12.0;
            all.push(n);
            at += 300;
        }
        assert!(left < 1.0, "{left} of 60 is left: {all:?}");
        // One more in a quarter of an hour, up to the six that it takes, or seven because the
        // first hour was slower. They stay until the end.
        assert_eq!(all[..13], [2, 2, 2, 2, 3, 3, 3, 4, 4, 4, 5, 5, 5]);
        assert!(all[13..].iter().all(|n| (6..=7).contains(n)), "{all:?}");

        // Somebody else took much of it.
        let mut l = Ledger::default();
        let has = |l: &Ledger| places(l, &pool, "plan", start);
        l.extra = plan(&l.extra, &pool, &needs(9.0, end), start);
        l.extra.get_mut("plan").unwrap().places = 7;
        for (calls, places) in [(8.4, 8), (7.1, 8), (6.9, 7), (3.2, 4), (1.0, 1)] {
            l.extra = plan(&l.extra, &pool, &needs(calls, end), start);
            assert_eq!(has(&l), places, "{calls}");
        }
        assert!(l.extra.is_empty());
        // Without a reading it keeps them for an hour at most.
        l.extra = plan(&l.extra, &pool, &needs(9.0, end), start);
        let later = |at| places(&l, &pool, "plan", at);
        assert_eq!(plan(&l.extra, &pool, &BTreeMap::new(), start), l.extra);
        assert_eq!((later(start + HOUR - 1), later(start + HOUR)), (2, 1));
    }

    #[test]
    fn final_hour_opens_more_places_before_usage_expires() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let state = dir.path();
        let (p, at) = (pool(3), now());
        let end = at + HOUR / 2;
        let lost = needs(30.0, end);
        let mut l = Ledger::default();
        assert!(look(&p, state, &mut l, &lost)?);
        assert_eq!(places(&l, &p, "plan", at), 6);
        assert_eq!(places(&l, &p, "key", at), 3);
        assert_eq!(places(&l, &p, "own", at), 3);
        assert_eq!(places(&l, &p, "plan", end), 3);
        assert!(!look(&p, state, &mut l, &lost)?);

        change(state, |l| {
            busy(l, 6);
            refused(l, &p, "plan", None, at);
            Ok(())
        })?;
        let mut l = Ledger::load(state)?;
        assert_eq!(places(&l, &p, "plan", at), 5);
        assert!(!look(&p, state, &mut l, &lost)?);
        assert_eq!(places(&l, &p, "plan", at), 5);

        let mut l = Ledger::default();
        let later = needs(30.0, at + 2 * HOUR);
        l.extra = plan(&l.extra, &p, &later, at);
        assert_eq!(places(&l, &p, "plan", at), 4);
        l.extra = plan(&l.extra, &p, &later, at + HOUR);
        assert_eq!(places(&l, &p, "plan", at + HOUR), 6);

        let wide = pool(10);
        l.extra = plan(&Map::new(), &wide, &lost, at);
        assert_eq!(places(&l, &wide, "plan", at), 14);
        // Not more than it takes.
        l.extra = plan(&Map::new(), &wide, &needs(12.2, end), at);
        assert_eq!(places(&l, &wide, "plan", at), 12);

        // The last shift is over in half an hour, long before the plan starts over.
        let mut night = needs(30.0, at + 9 * HOUR);
        night.get_mut("plan").unwrap().2 = end;
        l.extra = plan(&Map::new(), &wide, &night, at);
        assert_eq!(places(&l, &wide, "plan", at), 14);
        Ok(())
    }

    #[test]
    fn expiring_credit_keeps_places_earned_by_successful_calls() {
        let (mut pool, at) = (pool(4), 1_000_000);
        pool.groups.get_mut("plan").unwrap().billing = "credit".into();
        let lost = needs(30.0, at + HOUR);
        let mut l = Ledger::default();
        l.extra = plan(&l.extra, &pool, &lost, at);
        assert_eq!(places(&l, &pool, "plan", at), 8);

        let at = at + HOUR / 4;
        busy(&mut l, 8);
        worked(&mut l, &pool, "plan", at);
        l.extra = plan(&l.extra, &pool, &lost, at);
        assert_eq!(places(&l, &pool, "plan", at), 9);
    }

    #[test]
    fn after_too_many_calls_there_is_one_fewer_and_never_none() {
        let (pool, at) = (pool(2), 1_000_000);
        let lost = needs(9.0, at + 24 * HOUR);
        let mut l = Ledger::default();
        l.extra = plan(&l.extra, &pool, &lost, at);
        let has = |l: &Ledger, at| places(l, &pool, "plan", at);

        busy(&mut l, 3);
        // A limit that is used up is something else, and it names its end.
        refused(&mut l, &pool, "plan", Some(at + 5 * HOUR), at);
        assert_eq!(has(&l, at), 3);
        refused(&mut l, &pool, "plan", None, at);
        assert_eq!(has(&l, at), 2);
        // The two others that were under way are refused as well.
        l.cooldowns.insert("plan".into(), at + 300);
        busy(&mut l, 2);
        refused(&mut l, &pool, "plan", None, at + 1);
        assert_eq!(has(&l, at), 2);

        // It stays so for an hour, also if the forecast changes its mind in between.
        l.cooldowns.clear();
        worked(&mut l, &pool, "plan", at + 400);
        l.extra = plan(&l.extra, &pool, &BTreeMap::new(), at + 500);
        l.extra = plan(&l.extra, &pool, &lost, at + 600);
        assert_eq!(has(&l, at + 600), 2);
        refused(&mut l, &pool, "plan", None, at + 700);
        assert_eq!(has(&l, at + 700), 1);
        assert!(
            why(&l, &pool, "plan", at + 700)
                .unwrap()
                .contains("because it refused more")
        );
        busy(&mut l, 1);
        refused(&mut l, &pool, "plan", None, at + 800);
        assert_eq!(has(&l, at + 800), 1);

        let later = at + 800 + HOUR;
        l.extra = plan(&l.extra, &pool, &lost, later);
        worked(&mut l, &pool, "plan", later);
        assert_eq!(has(&l, later), 2);
    }
}
