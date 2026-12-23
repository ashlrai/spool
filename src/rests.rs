//! A worker whose calls break off one after the other, while others do the same
//! kind of job, gets no more work for a while. Then one job tries it again. It is
//! kept with the ledger, so whoever starts a call next knows it.
use crate::{
    spec::Map,
    store::{Ledger, now},
};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// So many calls in a row are no bad luck any more.
pub(crate) const CALLS: u32 = 3;
/// Whoever ends within so many milliseconds has not read what it was asked. So that
/// says nothing about the job, only about the worker or the way to it.
pub(crate) const UNREAD_MS: u64 = 5000;
/// How many seconds the first rest takes. Each one after a failed try takes twice as
/// long, up to the longest.
const FIRST: u64 = 10 * 60;
const LONGEST: u64 = 2 * 60 * 60;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rest {
    /// How many calls broke off since the last answer, and when the first of them did.
    pub calls: u32,
    pub since: u64,
    /// What kind of job the last one was, and whether somebody else has done one since.
    /// If nobody has, it is not this worker that is broken.
    pub(crate) family: String,
    others: bool,
    /// No call goes there before this.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub until: u64,
    /// How many seconds the last rest took. 0 for one that still works.
    #[serde(default, skip_serializing_if = "is_zero")]
    seconds: u64,
    /// Its one job after a rest runs now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    tries: bool,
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
        (revision == worker && recent.len() >= 3)
            .then(|| recent.iter().copied().max().unwrap_or(1).saturating_mul(8))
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

/// A call goes to these workers, and nobody knows before `end` how it went. One that
/// comes from a rest gets no second one until then.
pub(crate) fn sent(ledger: &mut Ledger, pool: &str, ids: &[String], end: u64) {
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
    for id in ids {
        if let Some(rest) = ledger.rests.get_mut(id).filter(|rest| rest.seconds > 0) {
            (rest.until, rest.tries) = (end, true);
        }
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
        // The next job may try it.
        if let Some(rest) = ledger.rests.get_mut(id).filter(|rest| rest.tries) {
            (rest.until, rest.tries) = (at, false);
        }
        return;
    };
    if answered {
        ledger.calls.answers += 1;
        let newest = ledger.calls.pool == pool;
        let last = ledger.calls.answered.entry(id.into()).or_default();
        *last = (at, last.1 || newest);
        ledger.rests.remove(id);
        let same = ledger.rests.values_mut().filter(|r| r.family == family);
        same.for_each(|rest| rest.others = true);
        return;
    }
    let rest = ledger.rests.entry(id.into()).or_insert_with(|| Rest {
        calls: 0,
        since: at,
        family: String::new(),
        others: false,
        until: 0,
        seconds: 0,
        tries: false,
        lately: (0, 0),
    });
    rest.calls += 1;
    if ledger.calls.pool == pool {
        rest.lately = (rest.lately.0 + 1, rest.lately.1.max(ms));
    }
    rest.family = family.into();
    // Calls that ran already when the rest began do not make it longer.
    let sure = rest.others || ms < UNREAD_MS;
    if rest.calls >= CALLS && sure && (rest.tries || rest.until <= at) {
        // If nobody else answers, it can be this computer that is cut off. Then
        // nobody should rest for long after that is over.
        let longest = if rest.others { LONGEST } else { FIRST };
        rest.seconds = (2 * rest.seconds).clamp(FIRST, longest);
        (rest.until, rest.tries) = (at + rest.seconds, false);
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
        assert_eq!(calls.silence_ms("one", "before"), Some(400));
        calls.first_step("one", "after".into(), 500);
        assert_eq!(calls.silence_ms("one", "after"), None);
    }

    /// How long this worker rests from now, in seconds.
    fn rest(ledger: &Ledger, id: &str) -> u64 {
        until(ledger, id, now()).map_or(0, |rest| (rest.until - now()).next_multiple_of(60))
    }

    #[test]
    fn whoever_only_breaks_off_while_others_answer_rests_and_then_gets_one_job() {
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
        calls(&mut ledger, 1);
        assert_eq!(rest(&ledger, "slow"), FIRST);
        assert_eq!(rest(&ledger, "other"), 0);
        // One that ran at the same time says nothing new.
        calls(&mut ledger, 1);
        assert_eq!(rest(&ledger, "slow"), FIRST);
        // After the rest it gets one job, and no second one while that runs.
        ledger.rests.get_mut("slow").unwrap().until = now();
        assert_eq!(rest(&ledger, "slow"), 0);
        sent(
            &mut ledger,
            "",
            &["slow".into(), "other".into()],
            now() + 300,
        );
        assert_eq!(rest(&ledger, "slow"), 300);
        // Its plan was used up, so the next job tries it.
        heard(&mut ledger, "", "slow", "improve", None, 60_000);
        assert_eq!(rest(&ledger, "slow"), 0);
        sent(&mut ledger, "", &["slow".into()], now() + 300);
        calls(&mut ledger, 1);
        assert_eq!(rest(&ledger, "slow"), 2 * FIRST);
        for _ in 0..5 {
            sent(&mut ledger, "", &["slow".into()], now() + 300);
            calls(&mut ledger, 1);
        }
        assert_eq!(rest(&ledger, "slow"), LONGEST);
        // An answer ends it, and what was before counts no more.
        heard(&mut ledger, "", "slow", "improve", Some(true), 60_000);
        calls(&mut ledger, 2);
        assert_eq!(rest(&ledger, "slow"), 0);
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
    fn whoever_ends_at_once_rests_without_a_comparison_but_never_long() {
        let mut ledger = Ledger::default();
        let call = |ledger: &mut Ledger| heard(ledger, "", "away", "improve", Some(false), 400);
        for expected in [0, 0, FIRST, FIRST] {
            call(&mut ledger);
            assert_eq!(rest(&ledger, "away"), expected);
        }
        for _ in 0..5 {
            sent(&mut ledger, "", &["away".into()], now() + 300);
            call(&mut ledger);
            assert_eq!(rest(&ledger, "away"), FIRST);
        }
        // Once somebody else shows that the job can be done, it is this worker.
        heard(&mut ledger, "", "other", "improve", Some(true), 60_000);
        sent(&mut ledger, "", &["away".into()], now() + 300);
        call(&mut ledger);
        assert_eq!(rest(&ledger, "away"), 2 * FIRST);
    }
}
