//! Agents whose calls break off one after the other, those with one reason together.
//! It says what changed right before and what only they share, and never more than the
//! ledger knows. It reads no file, so every look at a factory can ask it.
use crate::{
    integrations,
    models::name,
    rests::{CALLS, Rest},
    spec::{Map, Pool, Resource},
    store::Ledger,
    trace::many,
};

pub(crate) struct Broken {
    pub agents: Vec<String>,
    /// When the pool changed, or else when the first of these calls broke off.
    pub since: u64,
    pub calls: u32,
    /// It began when the pool changed.
    pub changed: bool,
    /// What they have in common and nobody has who answered since. Names of the map.
    pub shares: Vec<String>,
    /// In Spool's own words, to follow a colon.
    pub why: String,
}

/// What an agent belongs to and works with, by the names of the map.
fn belongs(pool: &Pool, r: &Resource, model: Option<&str>) -> Vec<String> {
    let billing = &pool.groups[&r.group].billing;
    let tool = integrations::adapter(r, billing).1;
    let all = [
        Some(format!("account:{}", r.group)),
        r.computer().map(|host| format!("computer:{host}")),
        model.map(|model| format!("model:{}", name::bare(model))),
        tool.map(|tool| format!("tool:{tool}")),
    ];
    all.into_iter().flatten().collect()
}

pub(crate) fn broken(pool: &Pool, ledger: &Ledger) -> Vec<Broken> {
    let past = &ledger.calls;
    let answered = |id: &str| past.answered.get(id).copied().unwrap_or_default();
    let mut groups = Map::<Vec<(&String, &Resource, &Rest)>>::new();
    let rests = ledger.rests.iter().filter(|(_, rest)| rest.calls >= CALLS);
    // Whoever turned one off does not wait for it.
    for (id, rest) in rests.filter(|(id, _)| !ledger.off.contains(*id)) {
        let Some(r) = pool.resources.get(id).filter(|r| !r.disabled) else {
            continue;
        };
        // One that broke before as well, or answered since, has another reason.
        let changed = past.changed_at > 0
            && !answered(id).1
            && rest.lately.0 >= CALLS
            && rest.calls - rest.lately.0 < CALLS;
        let reason = if changed { "" } else { &r.group };
        groups.entry(reason.into()).or_default().push((id, r, rest));
    }
    if groups.is_empty() {
        return vec![];
    }
    let models = name::fleet(pool, ledger);
    let belongs = |id: &str, r| belongs(pool, r, models[id]["model"].as_str());
    let groups = groups.into_iter().map(|(reason, all)| {
        let changed = reason.is_empty();
        let first = all.iter().map(|(_, _, rest)| rest.since).min();
        let since = if changed {
            past.changed_at
        } else {
            first.unwrap_or(0)
        };
        let works = |id: &str| {
            let (at, newest) = answered(id);
            let since = if changed { newest } else { at >= since };
            since && all.iter().all(|(other, ..)| *other != id)
        };
        let others = pool.resources.iter().filter(|(id, _)| works(id));
        let others: Vec<_> = others.collect();
        let mut shares = vec![];
        let mut place = "";
        if all.len() > 1 && !others.is_empty() {
            shares = belongs(all[0].0, all[0].1);
            shares.retain(|own| {
                let has = |id: &str, r| belongs(id, r).contains(own);
                all.iter().all(|(id, r, _)| has(id, r)) && !others.iter().any(|(id, r)| has(id, r))
            });
            let far = |r: &Resource| r.host.is_some();
            if all.iter().all(|(_, r, _)| far(r)) && !others.iter().any(|(_, r)| far(r)) {
                place = " on other computers";
            }
        }
        let count = |rest: &Rest| if changed { rest.lately.0 } else { rest.calls };
        let calls = all.iter().map(|(_, _, rest)| count(rest)).sum();
        let longest = all
            .iter()
            .map(|(_, _, rest)| rest.lately.1)
            .max()
            .unwrap_or(0);
        // Of the calls with another pool nobody kept how long they took.
        let known = all.iter().all(|(_, _, rest)| rest.lately.0 == count(rest));
        let within = match longest.div_ceil(1000) {
            seconds @ 1..=60 if known => format!(" within {}", many(seconds, "second")),
            _ => String::new(),
        };
        let (first, when) = match changed {
            true => ("all", " since the pool changed"),
            false => ("the last", ""),
        };
        Broken {
            agents: all.iter().map(|(id, ..)| (*id).clone()).collect(),
            since,
            calls,
            changed,
            shares,
            why: format!("{first} {calls} calls{place}{when} broke off{within}"),
        }
    });
    groups.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{rests, store::now};
    use serde_json::json;

    /// Two agents on other computers with one account, and two others here.
    fn pool() -> Pool {
        let agent = |group: &str, host: Option<&str>| json!({"group":group,"command":["worker"],"units":1,"context_bytes":4096,"host":host});
        let group = json!({"billing":"subscription","slots":9,"limit":99});
        let pool = json!({"version":1,"default":"one","groups":{"far":group,"here":group},
            "resources":{"air":agent("far", Some("a")),"mini":agent("far", Some("b")),
                "one":agent("here", None),"two":agent("here", None)},
            "actions":{"one":{"writer":"one"}}});
        serde_json::from_value(pool).unwrap()
    }

    fn calls(ledger: &mut Ledger, pool: &str, id: &str, n: u32, answered: bool) {
        for _ in 0..n {
            rests::sent(ledger, pool);
            rests::heard(ledger, pool, id, "fix", Some(answered), 900);
        }
    }

    #[test]
    fn a_changed_pool_is_a_reason_only_for_those_who_broke_since() {
        let (pool, mut ledger) = (pool(), Ledger::default());
        calls(&mut ledger, "old", "air", 1, true);
        calls(&mut ledger, "old", "two", CALLS, false);
        assert_eq!(
            broken(&pool, &ledger)[0].why,
            "the last 3 calls broke off within 1 second"
        );
        for id in ["air", "mini"] {
            calls(&mut ledger, "new", id, CALLS, false);
        }
        calls(&mut ledger, "new", "one", 1, true);
        // One of them was at it when the pool changed. That is no change back.
        calls(&mut ledger, "old", "one", 1, true);
        let all = broken(&pool, &ledger);
        let [new, old] = &all[..] else {
            panic!("{} groups", all.len());
        };
        assert_eq!(
            (&new.agents[..], new.calls),
            (&["air".into(), "mini".into()][..], 6)
        );
        let why = "all 6 calls on other computers since the pool changed broke off within 1 second";
        assert_eq!((new.changed, &*new.why), (true, why));
        assert_eq!(new.shares, ["account:far"]);
        assert_eq!(new.since, ledger.calls.changed_at);
        // This one broke before too.
        assert_eq!((old.changed, &old.agents[..]), (false, &["two".into()][..]));
        // More of the same changes neither when it began nor what they share.
        calls(&mut ledger, "new", "air", 2, false);
        let next = &broken(&pool, &ledger)[0];
        assert_eq!(
            (next.since, &next.shares, next.calls),
            (new.since, &new.shares, 8)
        );
    }

    #[test]
    fn two_bad_calls_are_no_fault_and_a_successful_probe_ends_one() {
        let (pool, mut ledger) = (pool(), Ledger::default());
        calls(&mut ledger, "old", "one", CALLS - 1, false);
        assert!(broken(&pool, &ledger).is_empty());
        calls(&mut ledger, "old", "one", 1, false);
        assert_eq!(broken(&pool, &ledger).len(), 1);
        calls(&mut ledger, "old", "one", 1, true);
        assert_eq!(broken(&pool, &ledger).len(), 1);
        let at = ledger.rests["one"].until;
        let end = at.max(now()) + 60;
        assert!(rests::claim_probe(&mut ledger, "one", at, end));
        rests::finish_probe(&mut ledger, "one", end, true, at);
        assert!(broken(&pool, &ledger).is_empty());
    }
}
