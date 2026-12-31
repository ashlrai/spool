//! One limit that two computers used. Each of them counted only its own calls since the
//! last time that both had the same numbers.
use super::*;

impl Usage {
    /// Adds what was used `there` since `before`, the last numbers that both had. How a
    /// limit works is up to the pool here, so another kind of that name says nothing.
    pub(crate) fn join(&mut self, there: &Self, before: &Self, now: u64) {
        for (id, theirs) in &there.0 {
            let theirs = theirs.by(now);
            let Some(own) = self.0.get_mut(id) else {
                self.0.insert(id.clone(), theirs);
                continue;
            };
            let clock = own.window.clock();
            let before = before.0.get(id).filter(|c| c.window.clock() == clock);
            if theirs.window.clock() == clock {
                own.join(theirs, before, now);
            }
        }
        // A limit that nothing was used of has no counter.
        self.0.retain(|_, c| c.observation.is_some() || c.used > 0);
    }
}

impl Counter {
    /// The same with no time after now, because the clock of the other computer can be ahead.
    fn by(&self, now: u64) -> Self {
        let mut counter = self.clone();
        counter.last_at = self.last_at.min(now);
        if let Some(o) = &mut counter.observation {
            o.observed_at = o.observed_at.min(now);
            o.last_charge_at = o.last_charge_at.map(|at| at.min(now));
        }
        let mut events = BTreeMap::new();
        for (at, units) in &self.events {
            *events.entry(*at.min(&now)).or_default() += units;
        }
        counter.events = events.into_iter().collect();
        counter
    }

    fn join(&mut self, theirs: Self, before: Option<&Self>, now: u64) {
        if self.credit.is_some() || theirs.credit.is_some() {
            self.join_credit(theirs, before);
        } else if self.observation.is_some() {
            self.join_reading(theirs, before);
        } else if let Window::Rolling { seconds, .. } = self.window {
            self.join_events(&theirs, before, seconds);
        } else if let Ok((start, _)) = self.window.period(now) {
            let used = |c: &Self| if c.last_at >= start { c.used } else { 0 };
            let used = (used(self) + used(&theirs)).saturating_sub(before.map_or(0, used));
            if used > 0 {
                self.used = used.min(self.window.limit());
                self.last_at = self.last_at.max(theirs.last_at);
            }
        }
    }

    fn join_events(&mut self, theirs: &Self, before: Option<&Self>, seconds: u64) {
        // By the group that a charge counts in, the last time of it and its units.
        let mut groups: BTreeMap<u64, (u64, u64)> = BTreeMap::new();
        for (at, units) in self.events.iter().chain(&theirs.events) {
            let (last, sum) = groups.entry(rolling_bucket(*at, seconds)).or_default();
            (*last, *sum) = ((*last).max(*at), *sum + units);
        }
        for (at, units) in before.iter().flat_map(|c| &c.events) {
            if let Some((_, sum)) = groups.get_mut(&rolling_bucket(*at, seconds)) {
                *sum = sum.saturating_sub(*units);
            }
        }
        let limit = self.window.limit();
        let (mut events, mut used) = (VecDeque::new(), 0);
        // Both together can have used more than there is. Then the newest say when it is free.
        for (at, units) in groups.into_values().rev() {
            let units = units.min(limit - used);
            if units > 0 {
                used += units;
                events.push_front((at, units));
            }
        }
        self.last_at = events.back().map_or(self.last_at, |(at, _)| *at);
        (self.events, self.used) = (events, used);
    }

    fn join_reading(&mut self, theirs: Self, before: Option<&Self>) {
        let (Some(own), Some(new)) = (self.observation, theirs.observation) else {
            return;
        };
        let same = |a: &Observation, b: &Observation| {
            (a.observed_at, a.reset_at, a.remaining_bps)
                == (b.observed_at, b.reset_at, b.remaining_bps)
        };
        let period = |a: &Observation, b: &Observation| a.reset_at.abs_diff(b.reset_at) <= CLOSE;
        let local = |o: &Observation| o.local_units.unwrap_or(0);
        let limit = self.window.limit();
        if same(&own, &new) {
            let before = before.and_then(|c| c.observation);
            // What was charged here since the plan started over, also before this reading.
            let known = before.filter(|o| period(o, &new)).map_or(0, |o| local(&o));
            let more = local(&new).saturating_sub(known);
            self.used = (self.used + more).min(limit);
            self.last_at = self.last_at.max(theirs.last_at);
            let all = Some((local(&own) + more).min(self.used)).filter(|n| *n > 0);
            self.observation = Some(Observation {
                revision: own.revision.max(new.revision),
                last_charge_at: own.last_charge_at.max(new.last_charge_at),
                local_units: all,
                doubt: own.doubt.or(new.doubt),
                ..own
            });
            return;
        }
        // The newer one has all that its provider knew by then, wherever it was used.
        let older = if new.observed_at > own.observed_at {
            std::mem::replace(self, theirs)
        } else {
            theirs
        };
        if let Some(o) = &mut self.observation {
            o.revision = own.revision.max(new.revision).saturating_add(1);
            if period(&own, &new) {
                // Nothing comes back before that.
                self.used = self.used.max(older.used).min(limit);
                o.full_since_reset &= older.observation.is_some_and(|o| o.full_since_reset);
            }
        }
    }

    fn join_credit(&mut self, theirs: Self, before: Option<&Self>) {
        match (&mut self.credit, &theirs.credit) {
            (Some(own), Some(new)) if own.same(new) => {
                own.join(new, before.and_then(|c| c.credit.as_ref()));
                self.follow(theirs.last_at);
            }
            // The last word about it counts.
            (Some(own), Some(new)) if own.newer(new) => {}
            (Some(_), None) if self.last_at >= theirs.last_at => {}
            (None, _) if self.last_at > theirs.last_at => {}
            _ => *self = theirs,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool(window: Value) -> Pool {
        serde_json::from_value(json!({
            "version":1, "default":"run", "windows":{"cap":window},
            "groups":{"cpu":{"slots":3,"billing":"subscription","limit":999}},
            "resources":{"a":{"group":"cpu","units":1,"command":["a"],"context_bytes":1,
                "windows":["cap"]}},
            "actions":{"run":{"writer":"a"}}
        }))
        .unwrap()
    }

    fn charged(usage: &Usage, pool: &Pool, times: &[u64]) -> Usage {
        let mut usage = usage.clone();
        for at in times {
            usage.charge(pool, "a", *at).unwrap();
        }
        usage
    }

    #[test]
    fn what_both_used_since_then_adds_up_in_every_kind_of_limit() {
        for window in [
            json!({"kind":"periodic","limit":10,"seconds":1000}),
            json!({"kind":"rolling","limit":10,"seconds":1000}),
            json!({"kind":"expires","limit":10,"expires_at":5000}),
            json!({"kind":"monthly","limit":10}),
        ] {
            let p = pool(window);
            let left = |usage: &Usage, at: u64| usage.remaining(&p, "cap", at).unwrap();
            let before = charged(&Usage::default(), &p, &[100, 101, 101]);
            let here = charged(&before, &p, &[102]);
            let there = charged(&before, &p, &[102, 103]);
            let mut both = here.clone();
            both.join(&there, &before, 110);
            assert_eq!(left(&both, 110), 4, "{p:?}");
            // The same numbers once more add nothing.
            both.join(&there, &there, 111);
            assert_eq!(left(&both, 111), 4);
            // Neither of them had used anything when they last met.
            let mut both = here.clone();
            both.join(&there, &Usage::default(), 110);
            assert_eq!(left(&both, 110), 1);
            // One of the two has never used it.
            let mut new = Usage::default();
            new.join(&there, &Usage::default(), 110);
            assert_eq!(left(&new, 110), 5);

            // More than there is, and then nothing is left. A call here goes on as usual.
            let mut over = charged(&before, &p, &[104; 6]);
            over.join(&there, &before, 110);
            assert_eq!(left(&over, 110), 0);
            assert!(over.charge(&p, "a", 111).is_err());
            // The clock of the other one can be ahead.
            let mut early = here;
            early.join(&there, &before, 102);
            assert_eq!(left(&early, 102), 4);
            early.charge(&p, "a", 102).unwrap();
        }
    }

    #[test]
    fn what_was_used_before_it_started_over_is_forgotten() {
        for kind in ["periodic", "rolling"] {
            let p = pool(json!({"kind":kind,"limit":10,"seconds":1000}));
            let before = charged(&Usage::default(), &p, &[10, 11]);
            let there = charged(&before, &p, &[1500]);
            let mut here = charged(&before, &p, &[12]);
            here.join(&there, &before, 1600);
            assert_eq!(here.remaining(&p, "cap", 1600).unwrap(), 9, "{kind}");
        }
    }

    #[test]
    fn the_newer_reading_of_a_plan_counts_with_what_it_does_not_know() {
        let p = pool(json!({"kind":"observed","limit":100,"max_age_seconds":900}));
        let read = |usage: &Usage, left: u16, at: u64| {
            let mut usage = usage.clone();
            usage.observe(&p, "cap", left * 100, 9000, at, at).unwrap();
            usage
        };
        let left = |usage: &Usage| usage.remaining(&p, "cap", 200).unwrap();
        let before = charged(&read(&Usage::default(), 80, 100), &p, &[110]);
        // Nobody has read it since.
        let mut here = charged(&before, &p, &[120, 121]);
        here.join(&charged(&before, &p, &[120]), &before, 200);
        assert_eq!(left(&here), 80 - 4);
        // The one there has, and that has the calls of both in it.
        let there = read(&before, 70, 130);
        let mut here = charged(&before, &p, &[120, 121]);
        here.join(&there, &before, 200);
        assert_eq!(left(&here), 70);
        // The one here has.
        let mut here = there.clone();
        here.join(&charged(&before, &p, &[120]), &before, 200);
        assert_eq!(left(&here), 70);
        // Both read the same at once, and what they had used before that is in it.
        let read_then = read(&before, 70, 130);
        let mut here = charged(&read_then, &p, &[140]);
        here.join(&charged(&read_then, &p, &[141]), &before, 200);
        assert_eq!(left(&here), 70 - 2);
        // When it has started over since then, none of that counts any more.
        let over = |usage: &Usage| {
            let mut usage = usage.clone();
            usage.observe(&p, "cap", 9000, 20_000, 9100, 9100).unwrap();
            charged(&usage, &p, &[9101])
        };
        let mut late = over(&before);
        late.join(&over(&before), &before, 9200);
        assert_eq!(late.remaining(&p, "cap", 9200).unwrap(), 90 - 2);
        // A plan gives nothing back before it starts over, whatever a reading says.
        let more = charged(&before, &p, &[140; 15]);
        let mut here = more.clone();
        here.join(&there, &before, 200);
        assert_eq!(left(&here), left(&more));
        // Whoever began to read it before that sees that it has changed.
        let revision = |usage: &Usage| usage.revision("cap").unwrap();
        assert!(revision(&here) > revision(&more).max(revision(&there)));
        // It can be read and charged again afterwards.
        let mut here = charged(&read(&here, 60, 201), &p, &[202]);
        here.join(&before, &before, 203);
        assert_eq!(here.remaining(&p, "cap", 203).unwrap(), 59);
    }

    #[test]
    fn another_kind_of_limit_with_the_same_name_says_nothing() {
        let (here, there) = (
            pool(json!({"kind":"rolling","limit":10,"seconds":1000})),
            pool(json!({"kind":"periodic","limit":10,"seconds":1000})),
        );
        for (here, there) in [(&here, &there), (&there, &here)] {
            let mut usage = charged(&Usage::default(), here, &[100]);
            let other = charged(&Usage::default(), there, &[100, 101]);
            usage.join(&other, &Usage::default(), 200);
            assert_eq!(usage.remaining(here, "cap", 200).unwrap(), 9);
        }
    }
}
