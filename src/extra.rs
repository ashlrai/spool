//! More places for a plan while something of it would be lost. `slots` in the pool is
//! what a person thought right for every day. Try one more place at a time, or up to
//! four in the last hour when there may be no time to wait for calls to finish.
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
}

/// How many calls this account may have at once.
pub(crate) fn places(ledger: &Ledger, pool: &Pool, group: &str, at: u64) -> u32 {
    let slots = pool.groups[group].slots;
    let extra = ledger.extra.get(group).filter(|extra| extra.until > at);
    extra.map_or(slots, |extra| {
        let all = i64::from(slots).saturating_add(extra.places);
        u32::try_from(all.max(1)).unwrap_or(u32::MAX)
    })
}

/// Beside what the pool says, for all accounts together.
pub(crate) fn all(ledger: &Ledger, pool: &Pool, at: u64) -> usize {
    let places = |id: &String| places(ledger, pool, id, at) as usize;
    pool.groups.keys().map(places).sum()
}

/// Gives more places to accounts that would lose something, and takes them back from the
/// others. `lost` says when what is left of an account expires.
fn plan(all: &Map<Extra>, pool: &Pool, lost: &BTreeMap<String, u64>, at: u64) -> Map<Extra> {
    let mut next = all.clone();
    let quiet = |extra: &Extra| {
        extra
            .refused_at
            .is_some_and(|then| !went_by(then, HOUR, at))
    };
    for (id, extra) in &mut next {
        if !lost.contains_key(id) {
            extra.until = 0;
        }
    }
    next.retain(|id, extra| lost.contains_key(id) || quiet(extra));
    for (id, &ends_at) in lost {
        // A key costs only what it is used for, and a computer has more tomorrow.
        let paid = |billing: &str| !matches!(billing, "api" | "local");
        let Some(group) = pool.groups.get(id).filter(|g| paid(&g.billing)) else {
            continue;
        };
        let extra = next.entry(id.clone()).or_insert(Extra {
            places: 1,
            until: 0,
            ends_at,
            refused_at: None,
        });
        if (1..=HOUR).contains(&ends_at.saturating_sub(at)) && !quiet(extra) {
            extra.places = extra.places.max(i64::from(group.slots.clamp(1, 4)));
        }
        extra.ends_at = ends_at;
        // Not in every round, or each of them would write.
        if extra.until < ends_at.min(at + HOUR / 2) || extra.until > ends_at {
            extra.until = ends_at.min(at + HOUR);
        }
    }
    next
}

/// Before a shift hands out jobs. Whether anything is different now.
pub(crate) fn look(
    pool: &Pool,
    state: &Path,
    ledger: &mut Ledger,
    lost: &BTreeMap<String, u64>,
) -> Result<bool> {
    let at = now();
    if plan(&ledger.extra, pool, lost, at) == ledger.extra {
        return Ok(false);
    }
    change(state, |l| {
        l.extra = plan(&l.extra, pool, lost, at);
        ledger.extra = l.extra.clone();
        Ok(())
    })?;
    Ok(true)
}

/// A call of this account ended well while the ledger still has it. If every place was
/// taken, there may be room for one more.
pub(crate) fn worked(ledger: &mut Ledger, pool: &Pool, group: &str, at: u64) {
    let full = ledger.busy(pool, group) >= places(ledger, pool, group, at) as usize;
    if let Some(extra) = ledger.extra.get_mut(group)
        && full
        && extra.until > at
        && extra.refused_at.is_none_or(|then| went_by(then, HOUR, at))
    {
        extra.places += 1;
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

    fn busy(ledger: &mut Ledger, calls: usize) {
        ledger.pending.clear();
        for n in 0..calls {
            let call = json!({"groups":["plan"],"step":1,"role":"writer","total_units":1});
            let call = serde_json::from_value(call).unwrap();
            ledger.pending.insert(format!("q-{n}"), call);
        }
    }

    #[test]
    fn one_place_more_while_something_would_be_lost_and_the_next_once_that_one_worked() {
        let (pool, at) = (pool(2), 1_000_000);
        let end = at + 24 * HOUR;
        let all = ["plan", "key", "own"].map(|id| (id.to_owned(), end));
        let mut l = Ledger::default();
        let has = |l: &Ledger, at| places(l, &pool, "plan", at);
        assert_eq!(has(&l, at), 2);

        l.extra = plan(&l.extra, &pool, &all.into(), at);
        assert_eq!(has(&l, at), 3);
        assert_eq!(
            Vec::from_iter(l.extra.keys()),
            ["plan"],
            "only a plan loses something"
        );
        // A shift that ended leaves it for an hour at most.
        assert_eq!(has(&l, at + HOUR), 2);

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

        // Nothing would be lost any more.
        l.extra = plan(&l.extra, &pool, &BTreeMap::new(), at);
        assert_eq!((has(&l, at), l.extra.len()), (2, 0));
    }

    #[test]
    fn final_hour_opens_more_places_before_usage_expires() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let state = dir.path();
        let (p, at) = (pool(3), now());
        let end = at + HOUR / 2;
        let lost = ["plan", "key", "own"].map(|id| (id.to_owned(), end)).into();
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
        let later = BTreeMap::from([("plan".to_owned(), at + 2 * HOUR)]);
        l.extra = plan(&l.extra, &p, &later, at);
        assert_eq!(places(&l, &p, "plan", at), 4);
        l.extra = plan(&l.extra, &p, &later, at + HOUR);
        assert_eq!(places(&l, &p, "plan", at + HOUR), 6);

        let wide = pool(10);
        l.extra = plan(&Map::new(), &wide, &lost, at);
        assert_eq!(places(&l, &wide, "plan", at), 14);
        Ok(())
    }

    #[test]
    fn expiring_credit_keeps_places_earned_by_successful_calls() {
        let (mut pool, at) = (pool(4), 1_000_000);
        pool.groups.get_mut("plan").unwrap().billing = "credit".into();
        let lost = BTreeMap::from([("plan".to_owned(), at + 1)]);
        let mut l = Ledger::default();
        l.extra = plan(&l.extra, &pool, &lost, at);
        assert_eq!(places(&l, &pool, "plan", at), 8);

        busy(&mut l, 8);
        worked(&mut l, &pool, "plan", at);
        l.extra = plan(&l.extra, &pool, &lost, at);
        assert_eq!(places(&l, &pool, "plan", at), 9);
    }

    #[test]
    fn after_too_many_calls_there_is_one_fewer_and_never_none() {
        let (pool, at) = (pool(2), 1_000_000);
        let lost = BTreeMap::from([("plan".to_owned(), at + 24 * HOUR)]);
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
