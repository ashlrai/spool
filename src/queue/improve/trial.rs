//! Which parts of a request earn their place? By lot, half of the jobs do without the
//! one that the program names. The trial ends by itself, says what came out and leaves
//! a part out from then on that did not help.
use super::*;
use std::collections::HashSet;

/// So many changes each half needs before a clear result ends the trial, and at most.
/// With equal halves this names a winner in about 5 of 100 trials. Five points more
/// show in about 65 of 100.
const LEAST: u32 = 150;
const MOST: u32 = 1300;
/// So many seconds a change has to stay, neither taken back nor repaired.
const STAY: u64 = 86_400;

/// What a request tells beside the task itself.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, schemars::JsonSchema, Deserialize, Serialize,
)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Part {
    /// Where agents lost time and tokens on these files in the last month.
    Measured,
    /// What a judge refused, and why.
    Refused,
    /// What was improved here already.
    Landed,
    /// What came to nothing or broke other parts of the project, and why.
    LastTime,
}

impl Part {
    /// Every part, in the order a finished trial hands over to one never tried.
    const ALL: [Self; 4] = [Self::Measured, Self::Refused, Self::Landed, Self::LastTime];

    fn name(self) -> &'static str {
        match self {
            Self::Measured => "what was measured",
            Self::Refused => "what was refused",
            Self::Landed => "what landed already",
            Self::LastTime => "what failed the last time",
        }
    }
}

/// The part in `improve.json`. A trial of second tries was `true` there. That one is over.
pub fn named<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Option<Part>, D::Error> {
    match Value::deserialize(from)? {
        Value::Null | Value::Bool(_) => Ok(None),
        name => Part::deserialize(name)
            .map(Some)
            .map_err(serde::de::Error::custom),
    }
}

/// The half a job is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct Lot {
    part: Part,
    pub left_out: bool,
}

/// How many changes landed and stayed, of how many that were not overtaken.
#[derive(Clone, Copy, Default, Serialize, Deserialize)]
struct Half {
    stayed: u32,
    all: u32,
}

impl Half {
    /// Where the true share lies with 95% certainty (Wilson), in percent.
    fn range(self) -> (f64, f64) {
        let (n, z) = (f64::from(self.all.max(1)), 1.96_f64);
        let p = f64::from(self.stayed) / n;
        let middle = p + z * z / (2.0 * n);
        let spread = z * (p * (1.0 - p) / n + z * z / (4.0 * n * n)).sqrt();
        let share = |x: f64| 100.0 * x / (1.0 + z * z / n);
        (share(middle - spread), share(middle + spread))
    }

    fn told(self) -> String {
        let share = 100.0 * f64::from(self.stayed) / f64::from(self.all.max(1));
        let (low, high) = self.range();
        let Self { stayed, all } = self;
        format!(
            "{stayed} of {all} landed and stayed ({share:.0}%, with 95% certainty {low:.0} to {high:.0}%)"
        )
    }
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
struct Count {
    with: Half,
    without: Half,
    /// Set at the end: whether the part stays in every request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stays: Option<bool>,
}

impl Count {
    /// Whether the changes with this part did clearly better, or clearly worse.
    fn clear(&self) -> (bool, bool) {
        let (with, without) = (self.with.range(), self.without.range());
        (with.0 > without.1, with.1 < without.0)
    }

    fn told(&self, part: Part) -> String {
        let what = part.name();
        let (says, then) = match (self.stays, self.clear()) {
            (None, _) => (
                format!("Does it help to tell {what}? Still counting."),
                String::new(),
            ),
            (Some(true), _) => (
                format!("It helps to tell {what}."),
                " Every request has it.".into(),
            ),
            (_, (_, true)) => (
                format!("It does harm to tell {what}."),
                " No request has it anymore.".into(),
            ),
            _ => (
                format!("It makes no clear difference to tell {what}."),
                " No request has it anymore.".into(),
            ),
        };
        let (with, without) = (self.with.told(), self.without.told());
        format!("{says} With it {with}, without it {without}.{then}")
    }
}

/// Each part that was ever on trial.
#[derive(Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Trials(BTreeMap<Part, Count>);

impl Trials {
    fn running(&self) -> Option<Part> {
        let mut open = self.0.iter().filter(|(_, count)| count.stays.is_none());
        open.next().map(|(part, _)| *part)
    }

    /// Begin with the part that the program names, unless another one is still open.
    /// A finished trial hands over to the next part never tried, until all four have
    /// been. Without a name, what is open ends without a result.
    pub fn follow(&mut self, named: Option<Part>) {
        match named {
            None => self.0.retain(|_, count| count.stays.is_some()),
            Some(part) if self.running().is_none() => {
                let at = Part::ALL.iter().position(|p| *p == part).unwrap_or(0);
                let next = (0..Part::ALL.len())
                    .map(|n| Part::ALL[(at + n) % Part::ALL.len()])
                    .find(|next| !self.0.contains_key(next));
                if let Some(next) = next {
                    _ = self.0.entry(next).or_default();
                }
            }
            Some(_) => {}
        }
    }

    /// Whether a trial has shown that this part is not worth its words.
    pub fn over(&self, part: Part) -> bool {
        self.0.get(&part).is_some_and(|c| c.stays == Some(false))
    }

    /// The half of this job, if this part is on trial.
    pub fn lot(&self, part: Part, job: &str) -> Option<Lot> {
        let left_out = digest(format!("{part:?} {job}").as_bytes()).as_str() < "8";
        (self.running() == Some(part)).then_some(Lot { part, left_out })
    }

    /// Count a change of which it is known now whether it stayed.
    fn count(&mut self, lot: Lot, stayed: bool) {
        let count = self.0.get_mut(&lot.part);
        let Some(count) = count.filter(|count| count.stays.is_none()) else {
            return;
        };
        let half = if lot.left_out {
            &mut count.without
        } else {
            &mut count.with
        };
        half.all += 1;
        half.stayed += u32::from(stayed);
        let fewest = count.with.all.min(count.without.all);
        let (better, worse) = count.clear();
        if fewest >= MOST || fewest >= LEAST && (better || worse) {
            count.stays = Some(better);
        }
    }

    /// What is known, for a person. Nothing if there was never a trial.
    pub fn told(&self) -> Option<String> {
        let all: Vec<_> = self.0.iter().map(|(part, c)| c.told(*part)).collect();
        (!all.is_empty()).then(|| all.join("\n"))
    }
}

fn landed_repairs(log: &[Change]) -> HashSet<String> {
    log.iter()
        .filter(|c| {
            #[cfg(test)]
            tests::repair_check();
            c.state == State::Landed
        })
        .filter_map(|c| c.repairs.clone())
        .collect()
}

/// Count each change once a day has shown what became of it, waiting for any repair.
pub fn count(p: &mut Progress) {
    // A trial can end mid-log. Trials::count ignores late results, but pending lots
    // still belong to the trial that was running when we started.
    let running = p.trials.running();
    let mut repairs = None;
    for index in 0..p.log.len() {
        let change = &p.log[index];
        let Some(lot) = change.lot else { continue };
        if change.state == State::Overtaken || running != Some(lot.part) {
            p.log[index].lot = None;
            continue;
        }
        if change.state.open() || now().saturating_sub(change.at) < STAY {
            continue;
        }

        let mut stayed = change.state == State::Landed;
        if stayed && change.fault.is_some() {
            let repairs = repairs.get_or_insert_with(|| landed_repairs(&p.log));
            #[cfg(test)]
            tests::repair_check();
            if repairs.contains(&change.job) {
                stayed = false;
            } else if change.why.is_none() {
                continue;
            }
        }
        p.log[index].lot = None;
        p.trials.count(lot, stayed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        static REPAIR_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    pub(super) fn repair_check() {
        REPAIR_CHECKS.set(REPAIR_CHECKS.get() + 1);
    }

    fn begun(part: Part) -> Trials {
        let mut trials = Trials::default();
        trials.follow(Some(part));
        trials
    }

    #[test]
    fn the_program_names_one_part_and_an_old_trial_is_none() {
        let part = |text: &str| named(&mut serde_json::Deserializer::from_str(text));
        assert_eq!(part("\"last_time\"").unwrap(), Some(Part::LastTime));
        assert_eq!(part("true").unwrap(), None);
        let error = part("\"aim\"").unwrap_err().to_string();
        assert!(
            error.contains("aim") && error.contains("measured"),
            "{error}"
        );
    }

    #[test]
    fn a_trial_ends_with_what_was_better_and_drops_what_does_not_help() {
        use Part::Refused;
        for (with, without, tries, says, over) in [
            (9, 6, LEAST, "It helps to tell what was refused.", false),
            (6, 9, LEAST, "It does harm to tell", true),
            (7, 7, MOST, "It makes no clear difference to tell", true),
        ] {
            let mut trials = begun(Refused);
            for n in 0..tries {
                assert!(trials.running().is_some() && !trials.over(Refused));
                for (left_out, good) in [(true, without), (false, with)] {
                    let part = Refused;
                    trials.count(Lot { part, left_out }, n % 10 < good);
                }
            }
            let told = trials.told().unwrap();
            assert!(told.starts_with(says), "{told}");
            assert_eq!((trials.running(), trials.over(Refused)), (None, over));
            // What comes late changes nothing.
            let (part, left_out) = (Refused, true);
            trials.count(Lot { part, left_out }, true);
            assert_eq!(trials.told().unwrap(), told);
            assert_eq!(trials.lot(Refused, "job-1"), None);
        }
    }

    #[test]
    fn one_part_after_the_other_is_on_trial_for_half_of_the_jobs() {
        let mut trials = begun(Part::Measured);
        trials.follow(Some(Part::Landed));
        assert_eq!(trials.lot(Part::Landed, "job"), None);
        let out = |n: &u32| {
            let lot = trials.lot(Part::Measured, &format!("job-{n}"));
            lot.unwrap().left_out
        };
        let out = (0..1000).filter(out).count();
        assert!((450..550).contains(&out), "{out}");
        // Without a name it ends, and then another one can begin.
        trials.follow(None);
        assert_eq!(trials.told(), None);
        trials.follow(Some(Part::Landed));
        assert!(trials.lot(Part::Landed, "job").is_some());
    }

    #[test]
    fn a_finished_trial_starts_the_next_untried_part() {
        let finish = |trials: &mut Trials, part: Part| {
            while trials.running() == Some(part) {
                for left_out in [true, false] {
                    trials.count(Lot { part, left_out }, !left_out);
                }
            }
        };
        let mut trials = begun(Part::LastTime);
        finish(&mut trials, Part::LastTime);
        // The trial goes on by itself through the parts that were never tried.
        for part in [Part::Measured, Part::Refused, Part::Landed] {
            trials.follow(Some(Part::LastTime));
            assert!(trials.lot(part, "job").is_some(), "{part:?}");
            finish(&mut trials, part);
        }
        trials.follow(Some(Part::LastTime));
        assert_eq!(trials.running(), None);
        trials.follow(None);
        assert_eq!(trials.running(), None);
    }

    #[test]
    fn a_change_counts_once_a_day_shows_what_became_of_it() {
        use State::*;
        let old = now() - STAY;
        let (part, left_out) = (Part::Landed, false);
        let change = |job: &str, state, at, fault: Option<&str>| Change {
            job: job.into(),
            state,
            at,
            fault: fault.map(Into::into),
            lot: Some(Lot { part, left_out }),
            ..Change::default()
        };
        let repair = Change {
            lot: None,
            repairs: Some("repaired".into()),
            ..change("repair", Landed, old, None)
        };
        let mut p = Progress {
            trials: begun(part),
            log: vec![
                change("stayed", Landed, old, None),
                change("repaired", Landed, old, Some("It fails.")),
                change("refused", Refused, old, None),
                change("nothing", Nothing, old, None),
                change("overtaken", Overtaken, now(), None),
                change("new", Landed, now(), None),
                change("faulty", Landed, old, Some("It fails.")),
                change("open", Writing, old, None),
                repair,
            ],
            ..Progress::default()
        };
        for _ in 0..2 {
            count(&mut p);
            let left: Vec<_> = p.log.iter().filter(|c| c.lot.is_some()).collect();
            let left: Vec<_> = left.iter().map(|c| c.job.as_str()).collect();
            assert_eq!(left, ["new", "faulty", "open"]);
            let told = p.trials.told().unwrap();
            assert!(told.contains("With it 1 of 4 landed and stayed"), "{told}");
        }
        // Nobody waits for a trial that ended.
        p.trials.follow(None);
        REPAIR_CHECKS.set(0);
        count(&mut p);
        assert!(p.log.iter().all(|c| c.lot.is_none()));
        assert_eq!(REPAIR_CHECKS.get(), 0);
    }

    #[test]
    fn many_trial_faults_share_one_repair_index() {
        use State::*;
        let old = now() - STAY;
        let part = Part::Landed;
        let fault = |job: &str, state, at| Change {
            job: job.into(),
            state,
            at,
            fault: Some("It fails.".into()),
            lot: Some(Lot {
                part,
                left_out: false,
            }),
            ..Change::default()
        };
        let mut p = Progress {
            trials: begun(part),
            log: (0..1000)
                .map(|i| fault(&format!("job-{i}"), Landed, old))
                .collect(),
            ..Progress::default()
        };
        p.log.extend((0..1000).step_by(2).map(|i| Change {
            job: format!("repair-{i}"),
            state: Landed,
            at: old,
            repairs: Some(format!("job-{i}")),
            ..Change::default()
        }));
        p.log.extend([
            fault("new", Landed, now()),
            Change {
                repairs: Some("job-1".into()),
                ..fault("open", Writing, old)
            },
            fault("overtaken", Overtaken, now()),
        ]);

        REPAIR_CHECKS.set(0);
        count(&mut p);
        let half = p.trials.0[&part].with;
        assert_eq!((half.all, half.stayed), (500, 0));
        let pending: Vec<_> = p
            .log
            .iter()
            .filter(|c| c.lot.is_some())
            .map(|c| c.job.as_str())
            .collect();
        let mut expected: Vec<_> = (1..1000).step_by(2).map(|i| format!("job-{i}")).collect();
        expected.extend(["new".into(), "open".into()]);
        assert_eq!(pending, expected);
        let checks = REPAIR_CHECKS.get();
        let limit = 20 * p.log.len();
        assert!(
            (1..=limit).contains(&checks),
            "{checks} repair checks, limit {limit}"
        );
        // One pass over the log and one lookup per old landed fault.
        assert_eq!(checks, p.log.len() + 1000);
    }
}
