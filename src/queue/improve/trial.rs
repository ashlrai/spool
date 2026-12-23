//! Is a second try better since it goes to whoever does best and sees what the first
//! one changed? A lot decides which half of the jobs gets it as it was before. The
//! trial ends by itself, says what came out and keeps what was better.
use super::*;

/// So many second tries each half needs before a clear result ends the trial, and at
/// most. With equal halves this names a winner in about 4 of 100 trials.
const LEAST: u32 = 30;
const MOST: u32 = 150;

#[derive(Default, Serialize, Deserialize)]
pub struct SecondTries {
    now: Half,
    before: Half,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    result: Option<String>,
    /// It was clearly better before.
    #[serde(default, skip_serializing_if = "crate::spec::is_false")]
    back: bool,
}

/// How many second tries passed their check, of how many.
#[derive(Clone, Copy, Default, Serialize, Deserialize)]
struct Half {
    passed: u32,
    tries: u32,
}

impl Half {
    /// Where the true share lies with 95% certainty (Wilson), in percent.
    fn range(self) -> (f64, f64) {
        let (n, z) = (f64::from(self.tries.max(1)), 1.96_f64);
        let p = f64::from(self.passed) / n;
        let middle = p + z * z / (2.0 * n);
        let spread = z * (p * (1.0 - p) / n + z * z / (4.0 * n * n)).sqrt();
        let share = |x: f64| 100.0 * x / (1.0 + z * z / n);
        (share(middle - spread), share(middle + spread))
    }

    fn told(self) -> String {
        let share = 100.0 * f64::from(self.passed) / f64::from(self.tries.max(1));
        let (low, high) = self.range();
        let Self { passed, tries } = self;
        format!(
            "{passed} of {tries} passed ({share:.0}%, with 95% certainty {low:.0} to {high:.0}%)"
        )
    }
}

impl SecondTries {
    /// Whether the second try of this job is as it was before. None if that is not
    /// counted anymore, because it is the same for all.
    pub fn half(&self, job: &str) -> Option<bool> {
        match &self.result {
            None => Some(crate::spec::digest(format!("second {job}").as_bytes()) < *"8"),
            Some(_) => self.back.then_some(true),
        }
    }

    /// Count the second try that this record tells about, if it has one.
    pub fn count(&mut self, rec: &Record) {
        let Some(before) = second(rec).filter(|_| self.result.is_none()) else {
            return;
        };
        let half = if before {
            &mut self.before
        } else {
            &mut self.now
        };
        half.tries += 1;
        half.passed += u32::from(rec.status == "verified");
        let (now, was) = (self.now.range(), self.before.range());
        let fewest = self.now.tries.min(self.before.tries);
        let (better, worse) = (now.0 > was.1, now.1 < was.0);
        if fewest < LEAST || fewest < MOST && !better && !worse {
            return;
        }
        self.back = worse;
        self.result = Some(format!(
            "{} {} {}",
            match (better, worse) {
                (true, _) =>
                    "Second tries are better since they go to the best agent and see the first change.",
                (_, true) =>
                    "Second tries were better before they went to the best agent and saw the first change.",
                _ =>
                    "No clear difference between second tries as they are now and as they were before.",
            },
            self.both(),
            if worse {
                "All are as before again."
            } else {
                "All stay as they are now."
            },
        ));
    }

    fn both(&self) -> String {
        let (now, before) = (self.now.told(), self.before.told());
        format!("Now {now}, before {before}.")
    }

    /// What is known, for a person. Nothing if there is no trial.
    pub fn told(&self, on: bool) -> Option<String> {
        let running = || format!("Still counting. {}", self.both());
        self.result.clone().or_else(|| on.then(running))
    }
}

/// In which half a job was, if its first try failed the check and a second one began.
fn second(rec: &Record) -> Option<bool> {
    let step = |kind: &str, step: u8| {
        let mut events = rec.events.iter();
        events.find(|e| e["event"] == kind && e["detail"]["step"] == step)
    };
    let before = rec.events.first()?["detail"]["as_before"].as_bool()?;
    let failed = step("check", 1)?["detail"]["passed"] == false;
    (failed && step("dispatch", 2).is_some()).then_some(before)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(before: Option<bool>, first: bool, second: Option<bool>) -> Record {
        let mut events = vec![
            json!({"event":"plan", "detail":{"as_before":before}}),
            json!({"event":"dispatch", "detail":{"step":1}}),
            json!({"event":"check", "detail":{"step":1, "passed":first}}),
        ];
        if second.is_some() {
            events.push(json!({"event":"dispatch", "detail":{"step":2}}));
        }
        let verified = first || second == Some(true);
        let status = if verified { "verified" } else { "failed" };
        serde_json::from_value(json!({
            "id":"q-one", "input_sha256":"", "pool_sha256":"", "policy_sha256":"", "action":"a",
            "status":status, "units":1, "events":events, "candidate_sha256":null, "replies":{},
        }))
        .unwrap()
    }

    #[test]
    fn only_second_tries_after_a_failed_check_count() {
        let mut trial = SecondTries::default();
        for rec in [
            job(None, false, Some(true)),
            job(Some(true), true, None),
            job(Some(true), false, None),
            job(Some(true), false, Some(false)),
            job(Some(false), false, Some(true)),
        ] {
            trial.count(&rec);
        }
        assert_eq!(
            trial.told(true).unwrap(),
            "Still counting. Now 1 of 1 passed (100%, with 95% certainty 21 to 100%), before 0 of 1 passed (0%, with 95% certainty 0 to 79%)."
        );
        assert_eq!(trial.told(false), None);
    }

    #[test]
    fn the_trial_ends_by_itself_and_keeps_what_was_better() {
        // How many of ten pass now and passed before.
        for (now, before, tries, says, later) in [
            (9, 4, LEAST, "Second tries are better since", None),
            (4, 9, LEAST, "Second tries were better before", Some(true)),
            (5, 5, MOST, "No clear difference", None),
        ] {
            let mut trial = SecondTries::default();
            let halves = |id: &str| trial.half(id);
            let ids: Vec<_> = (0..1000).map(|n| format!("job-{n}")).collect();
            let some = ids.iter().filter(|id| halves(id) == Some(true)).count();
            assert!((450..550).contains(&some), "{some}");
            for n in 0..tries {
                assert_eq!(trial.result, None);
                trial.count(&job(Some(true), false, Some(n % 10 < before)));
                trial.count(&job(Some(false), false, Some(n % 10 < now)));
            }
            let result = trial.told(false).unwrap();
            assert!(result.starts_with(says), "{result}");
            assert_eq!(trial.half("job-1"), later);
            assert_eq!(trial.half("job-2"), later);
            trial.count(&job(Some(true), false, Some(true)));
            assert_eq!(trial.told(true).unwrap(), result);
        }
    }
}
