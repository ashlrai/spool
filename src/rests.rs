//! A worker whose calls break off one after the other, while others do the same
//! kind of job, gets no more work for a while. Then a probe tries it again. It is
//! kept with the ledger, so whoever starts a call next knows it.
use crate::{
    spec::Map,
    store::{Ledger, now},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
};

/// So many calls in a row are no bad luck any more.
pub(crate) const CALLS: u32 = 3;
/// Whoever ends within so many milliseconds has not read what it was asked. So that
/// says nothing about the job, only about the worker or the way to it.
pub(crate) const UNREAD_MS: u64 = 5000;
/// A worker that usually begins at once still has so many milliseconds for it. A busy
/// computer, or one that has just started, can need seconds to load a program.
const BEGIN_MS: u64 = 5000;
/// Base rest in seconds, doubled after each failed probe up to the longest.
const FIRST: u64 = 10 * 60;
const LONGEST: u64 = 2 * 60 * 60;
const SPREAD: u64 = 60;

/// How many seconds a job waits after its calls broke off, when it did so often before.
pub(crate) fn pause(before: usize) -> u64 {
    FIRST.saturating_mul(1 << before.min(10)).min(LONGEST)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rest {
    /// How many calls broke off since the last answer, and when the first of them did.
    pub calls: u32,
    pub since: u64,
    /// What kind of job the last one was, and whether somebody else has done one since.
    /// If nobody has, it is not this worker that is broken.
    pub(crate) family: String,
    others: bool,
    /// Who has. One whose own calls break off now shows it no more.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    by: BTreeSet<String>,
    /// No call goes there before this.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub until: u64,
    /// Base duration of the last rest. 0 for one that still works.
    #[serde(default, skip_serializing_if = "is_zero")]
    seconds: u64,
    /// How many of these calls went out with the pool of now, and how many
    /// milliseconds the longest of them took.
    #[serde(default)]
    pub lately: (u32, u64),
}

/// What tells why calls break off: whether the pool changed, and who answers.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Calls {
    /// The pool of the newest calls, the one before, and when the first call with the
    /// newest went out. A job that began before the change still brings the other one.
    pool: String,
    before: String,
    pub changed_at: u64,
    /// When each worker last answered, and whether that was with the newest pool.
    pub answered: Map<(u64, bool)>,
    /// A recovery checkpoint must distinguish answers in the same second.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(crate) answers: u64,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    first_steps: Map<(String, VecDeque<u64>)>,
}

impl Calls {
    pub fn is_empty(&self) -> bool {
        self.pool.is_empty()
    }

    pub(crate) fn silence_ms(&self, id: &str, worker: &str) -> Option<u64> {
        let (revision, recent) = self.first_steps.get(id)?;
        // Allow for slow starts, not just a typical one. A worker has to show
        // how it starts more than once before silence can tell us anything.
        (revision == worker && recent.len() >= 3).then(|| {
            recent
                .iter()
                .copied()
                .max()
                .unwrap_or(1)
                .saturating_mul(8)
                .max(BEGIN_MS)
        })
    }

    pub(crate) fn first_step(&mut self, id: &str, worker: String, ms: u64) {
        let (revision, recent) = self.first_steps.entry(id.into()).or_default();
        if *revision != worker {
            *revision = worker;
            recent.clear();
        }
        while recent.len() >= 8 {
            recent.pop_front();
        }
        recent.push_back(ms);
    }
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// Until when this worker rests, if it does.
pub(crate) fn until<'a>(ledger: &'a Ledger, id: &str, at: u64) -> Option<&'a Rest> {
    ledger.rests.get(id).filter(|rest| rest.until > at)
}

pub(crate) fn needs_probe(ledger: &Ledger, id: &str) -> bool {
    ledger.rests.get(id).is_some_and(|rest| rest.seconds > 0)
}

pub(crate) fn claim_probe(ledger: &mut Ledger, id: &str, at: u64, end: u64) -> bool {
    let Some(rest) = ledger
        .rests
        .get_mut(id)
        .filter(|rest| rest.seconds > 0 && rest.until <= at)
    else {
        return false;
    };
    rest.until = end;
    true
}

pub(crate) fn finish_probe(ledger: &mut Ledger, id: &str, end: u64, ready: bool, at: u64) {
    let Some(rest) = ledger.rests.get_mut(id).filter(|rest| rest.until == end) else {
        return;
    };
    if ready {
        ledger.rests.remove(id);
    } else {
        rest.again(id, at);
    }
}

impl Rest {
    fn again(&mut self, id: &str, at: u64) {
        // Without another answer, this computer may be the one that is cut off.
        let longest = if self.others { LONGEST } else { FIRST };
        self.seconds = self.seconds.saturating_mul(2).clamp(FIRST, longest);
        // Spread probes even once the base reaches the two-hour cap.
        let mut jitter = DefaultHasher::new();
        (id, at).hash(&mut jitter);
        let delay = self.seconds.min(LONGEST - SPREAD) + jitter.finish() % (SPREAD + 1);
        self.until = at + delay;
    }
}

pub(crate) fn sent(ledger: &mut Ledger, pool: &str) {
    let last = &mut ledger.calls;
    if ![&last.pool, &last.before]
        .iter()
        .any(|known| *known == pool)
    {
        last.before = std::mem::replace(&mut last.pool, pool.into());
        // Nobody knows since when the first one is in use.
        last.changed_at = if last.before.is_empty() { 0 } else { now() };
        let rests = ledger.rests.values_mut();
        rests.for_each(|rest| rest.lately = (0, 0));
        let answered = ledger.calls.answered.values_mut();
        answered.for_each(|(_, newest)| *newest = false);
    }
}

/// Keep how a call of this worker with this pool went, and after how long. None says
/// nothing about it.
pub(crate) fn heard(
    ledger: &mut Ledger,
    pool: &str,
    id: &str,
    family: &str,
    answered: Option<bool>,
    ms: u64,
) {
    let at = now();
    let Some(answered) = answered else {
        return;
    };
    if answered {
        ledger.calls.answers += 1;
        let newest = ledger.calls.pool == pool;
        let last = ledger.calls.answered.entry(id.into()).or_default();
        *last = (at, last.1 || newest);
        if !needs_probe(ledger, id) {
            ledger.rests.remove(id);
        }
        for (other, rest) in &mut ledger.rests {
            if other != id && rest.family == family {
                rest.others = true;
                rest.by.insert(id.into());
            }
        }
        return;
    }
    for (other, rest) in &mut ledger.rests {
        if other != id && rest.family == family && rest.by.remove(id) && rest.by.is_empty() {
            // They all fail now, so it is not that worker, and it can try again.
            rest.others = false;
            (rest.seconds, rest.until) = (0, 0);
        }
    }
    let rest = ledger.rests.entry(id.into()).or_insert_with(|| Rest {
        calls: 0,
        since: at,
        family: String::new(),
        others: false,
        by: BTreeSet::new(),
        until: 0,
        seconds: 0,
        lately: (0, 0),
    });
    rest.calls += 1;
    if ledger.calls.pool == pool {
        rest.lately = (rest.lately.0 + 1, rest.lately.1.max(ms));
    }
    rest.family = family.into();
    // Calls that ran already when the rest began do not make it longer.
    let sure = rest.others || ms < UNREAD_MS;
    if rest.seconds == 0 && rest.calls >= CALLS && sure {
        rest.again(id, at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_uses_recent_first_steps_from_the_same_worker() {
        let mut calls = Calls::default();
        calls.first_step("one", "before".into(), 900);
        calls.first_step("one", "before".into(), 80);
        assert_eq!(calls.silence_ms("one", "before"), None);

        calls.first_step("one", "before".into(), 40);
        assert_eq!(calls.silence_ms("one", "before"), Some(7200));
        assert_eq!(calls.silence_ms("one", "after"), None);
        assert_eq!(calls.silence_ms("two", "before"), None);

        for _ in 0..8 {
            calls.first_step("one", "before".into(), 50);
        }
        assert_eq!(calls.silence_ms("one", "before"), Some(BEGIN_MS));
        calls.first_step("one", "after".into(), 500);
        assert_eq!(calls.silence_ms("one", "after"), None);
    }

    fn rest(ledger: &Ledger, id: &str) -> u64 {
        let at = now();
        until(ledger, id, at).map_or(0, |rest| (rest.until - at).next_multiple_of(60))
    }

    fn scheduled(ledger: &Ledger, id: &str, at: u64, base: u64) {
        let entry = &ledger.rests[id];
        let earliest = base.min(LONGEST - SPREAD);
        assert_eq!(entry.seconds, base);
        assert!((at + earliest..=at + earliest + SPREAD).contains(&entry.until));
    }

    #[test]
    fn whoever_only_breaks_off_while_others_answer_rests_then_gets_one_probe() {
        let mut ledger = Ledger::default();
        let calls = |ledger: &mut Ledger, n: u32| {
            for _ in 0..n {
                heard(ledger, "", "slow", "improve", Some(false), 60_000);
            }
        };
        // Nobody else shows that such a job can be done.
        calls(&mut ledger, 5);
        heard(&mut ledger, "", "other", "review", Some(true), 60_000);
        calls(&mut ledger, 1);
        assert_eq!(rest(&ledger, "slow"), 0);
        // Now somebody does.
        heard(&mut ledger, "", "other", "improve", Some(true), 60_000);
        assert_eq!(rest(&ledger, "slow"), 0);
        let at = now();
        calls(&mut ledger, 1);
        let first_until = ledger.rests["slow"].until;
        assert!((at + FIRST..=now() + FIRST + SPREAD).contains(&first_until));
        assert_eq!(rest(&ledger, "other"), 0);
        // One that ran at the same time says nothing new.
        calls(&mut ledger, 1);
        assert_eq!(ledger.rests["slow"].until, first_until);
        // After the rest it gets one probe, and no second one while that runs.
        ledger.rests.get_mut("slow").unwrap().until = now();
        assert_eq!(rest(&ledger, "slow"), 0);
        let at = now();
        let end = at + 300;
        assert!(claim_probe(&mut ledger, "slow", at, end));
        assert!(!claim_probe(&mut ledger, "slow", at, end));
        assert!(!claim_probe(&mut ledger, "other", at, end));
        assert_eq!(rest(&ledger, "slow"), 300);
        // A late result from a prior call or probe cannot lift the rest.
        heard(&mut ledger, "", "slow", "improve", Some(true), 60_000);
        calls(&mut ledger, 1);
        finish_probe(&mut ledger, "slow", end - 1, true, at);
        assert_eq!(rest(&ledger, "slow"), 300);
        finish_probe(&mut ledger, "slow", end, false, at);
        scheduled(&ledger, "slow", at, 2 * FIRST);
        for _ in 0..5 {
            ledger.rests.get_mut("slow").unwrap().until = at;
            assert!(claim_probe(&mut ledger, "slow", at, end));
            finish_probe(&mut ledger, "slow", end, false, at);
        }
        scheduled(&ledger, "slow", at, LONGEST);
        // A successful probe ends it, and what was before counts no more.
        ledger.rests.get_mut("slow").unwrap().until = at;
        assert!(claim_probe(&mut ledger, "slow", at, end));
        finish_probe(&mut ledger, "slow", end, true, at);
        assert!(!needs_probe(&ledger, "slow"));
        calls(&mut ledger, 2);
        assert_eq!(rest(&ledger, "slow"), 0);
    }

    #[test]
    fn whoever_rests_tries_again_once_all_others_of_its_kind_fail_too() {
        let call = |ledger: &mut Ledger, id: &str, family: &str, answered: bool| {
            heard(ledger, "", id, family, Some(answered), 60_000);
        };
        let mut ledger = Ledger::default();
        call(&mut ledger, "a", "improve", false);
        call(&mut ledger, "b", "improve", true);
        call(&mut ledger, "c", "improve", true);
        // Only this one fails, so it rests.
        for _ in 1..CALLS {
            call(&mut ledger, "a", "improve", false);
        }
        assert!(needs_probe(&ledger, "a"));
        assert!(rest(&ledger, "a") >= FIRST);
        // One of the others still shows that such a job can be done.
        call(&mut ledger, "b", "improve", false);
        assert!(needs_probe(&ledger, "a"));
        // Another kind of job says nothing about this one.
        call(&mut ledger, "c", "review", false);
        assert!(needs_probe(&ledger, "a"));
        call(&mut ledger, "c", "improve", false);
        assert!(!needs_probe(&ledger, "a"));
        assert_eq!(rest(&ledger, "a"), 0);
        // While all of them fail, nobody rests.
        for id in ["a", "b", "c", "a", "b", "c"] {
            call(&mut ledger, id, "improve", false);
            assert!(!needs_probe(&ledger, id), "{id}");
        }
        // Once another one answers, it is this worker again.
        call(&mut ledger, "c", "improve", true);
        call(&mut ledger, "a", "improve", false);
        assert!(needs_probe(&ledger, "a"));
        assert!(rest(&ledger, "a") >= FIRST);
    }

    #[test]
    fn a_rest_that_an_older_version_wrote_down_still_counts() {
        let old = r#"{"calls":3,"since":1,"family":"improve","others":true,"until":9,"seconds":600,"lately":[0,0]}"#;
        let mut ledger = Ledger::default();
        ledger
            .rests
            .insert("a".into(), serde_json::from_str(old).unwrap());
        // It does not say who the others were, so none of them takes it back.
        heard(&mut ledger, "", "b", "improve", Some(false), 60_000);
        assert!(needs_probe(&ledger, "a"));
        let new = serde_json::to_value(&ledger.rests["a"]).unwrap();
        assert_eq!(new, serde_json::from_str::<serde_json::Value>(old).unwrap());
    }

    #[test]
    fn a_few_failures_are_no_reason_to_rest() {
        let mut ledger = Ledger::default();
        for _ in 0..4 {
            for _ in 0..CALLS - 1 {
                heard(&mut ledger, "", "a", "improve", Some(false), 60_000);
                heard(&mut ledger, "", "b", "improve", Some(true), 60_000);
            }
            heard(&mut ledger, "", "a", "improve", Some(true), 60_000);
        }
        assert_eq!(rest(&ledger, "a"), 0);
        // One that never failed is not even kept.
        assert!(ledger.rests.is_empty());
    }

    #[test]
    fn simultaneous_outage_does_not_synchronize_recovery_probes() {
        let mut ledger = Ledger::default();
        let workers = 48;
        let names: Vec<_> = (0..workers).map(|n| format!("worker-{n}")).collect();
        for _ in 0..CALLS {
            for id in &names {
                heard(&mut ledger, "pool", id, "work", Some(false), 18_000);
            }
            heard(&mut ledger, "pool", "spare", "work", Some(true), 18_000);
        }
        assert!(names.iter().all(|id| needs_probe(&ledger, id)));
        // All leases were due before this shift began.
        let start = 1 << 40;
        assert!(ledger.rests.values().all(|rest| rest.until <= start));
        let mut probes = vec![1; workers];
        let mut ready = 0;
        for id in &names {
            assert!(claim_probe(&mut ledger, id, start, start + 60));
            finish_probe(&mut ledger, id, start + 60, false, start);
        }

        let mut waves = std::collections::BTreeMap::<u64, usize>::new();
        while let Some(at) = ledger.rests.values().map(|rest| rest.until).min() {
            assert!(at <= start + 6 * FIRST + 2 * SPREAD);
            for (n, id) in names.iter().enumerate() {
                let end = at + 60;
                if !claim_probe(&mut ledger, id, at, end) {
                    continue;
                }
                *waves.entry(at - start).or_default() += 1;
                probes[n] += 1;
                for _ in 0..8 {
                    assert!(!claim_probe(&mut ledger, id, at, end));
                }
                let answers = probes[n] == if n % 2 == 0 { 2 } else { 3 };
                finish_probe(&mut ledger, id, end, answers, at);
                ready += usize::from(answers);
                assert_eq!(needs_probe(&ledger, id), !answers);
            }
        }

        let peak = waves.values().copied().max().unwrap();
        let (first, last) = (
            waves.first_key_value().unwrap().0,
            waves.last_key_value().unwrap().0,
        );
        eprintln!(
            "workers={workers} recovered={ready} probes={} retry_seconds={} peak_per_second={peak} first_retry={first}s last_retry={last}s",
            probes.iter().sum::<usize>(),
            waves.len(),
        );
        assert_eq!(ready, workers);
        assert_eq!(probes.iter().sum::<usize>(), 120);
        assert!(peak <= 8, "{peak} retry probes were due in one second");
        assert!(waves.len() >= 25);
        assert!((2 * FIRST..=2 * FIRST + SPREAD).contains(first));
        assert!((6 * FIRST..=6 * FIRST + 2 * SPREAD).contains(last));
    }

    #[test]
    fn whoever_ends_at_once_rests_without_a_comparison_but_never_long() {
        let mut ledger = Ledger::default();
        let call = |ledger: &mut Ledger| heard(ledger, "", "away", "improve", Some(false), 400);
        for expected in [0, 0, FIRST, FIRST] {
            let at = now();
            call(&mut ledger);
            let entry = &ledger.rests["away"];
            assert_eq!(entry.seconds, expected);
            if expected == 0 {
                assert_eq!(entry.until, 0);
            } else {
                assert!((at + FIRST..=now() + FIRST + SPREAD).contains(&entry.until));
            }
        }
        for _ in 0..5 {
            let at = now();
            ledger.rests.get_mut("away").unwrap().until = at;
            assert!(claim_probe(&mut ledger, "away", at, at + 300));
            finish_probe(&mut ledger, "away", at + 300, false, at);
            scheduled(&ledger, "away", at, FIRST);
        }
        // Once somebody else shows that the job can be done, it is this worker.
        heard(&mut ledger, "", "other", "improve", Some(true), 60_000);
        let at = now();
        ledger.rests.get_mut("away").unwrap().until = at;
        assert!(claim_probe(&mut ledger, "away", at, at + 300));
        finish_probe(&mut ledger, "away", at + 300, false, at);
        scheduled(&ledger, "away", at, 2 * FIRST);
    }
}
