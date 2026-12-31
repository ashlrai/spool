//! Once a day the loop makes the part of the way that takes longest its next job.
//! A day after that change landed it says whether the part got shorter. What
//! three changes did not shorten is for a person.
use super::{Change, Idea, NO_FAULT, Program, Progress, Round, State};
use crate::{
    flow,
    store::{now, went_by},
    trace::long,
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;
/// A part gets another chance after that, as the project is another one by then.
const FORGET: u64 = 30 * DAY;
/// A landed change that no day could measure is let go after that.
const WEEK: u64 = 7 * DAY;
/// With fewer changes in a day an average says little.
const FEW: u64 = 10;
/// The part that also depends on what agents a project has.
const PLACE: &str = "place";
/// So many changes may try to shorten a part.
const TRIES: usize = 3;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Longest {
    /// When it last looked, and when it last chose a part.
    looked: u64,
    chosen: u64,
    /// The longest part, with its sentence and its average, if no area owns it.
    nobody: Option<(String, String, u64)>,
    /// A part that no code can shorten, though it would be next.
    #[serde(skip_serializing_if = "Option::is_none")]
    beyond: Option<Beyond>,
    tries: Vec<Try>,
}

/// A part that is long because of what the project has, and not because of its code.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Beyond {
    part: String,
    /// The part in a sentence.
    what: String,
    ms: u64,
    because: String,
    /// What a person can do about it.
    help: String,
}

/// One change that is to make a part shorter.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Try {
    part: String,
    /// The part in a sentence.
    what: String,
    area: String,
    at: u64,
    /// The average before it, in milliseconds like those below.
    before: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    job: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    /// When its change landed, or came to nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    over: Option<u64>,
    landed: bool,
    /// The average of the day after it landed.
    #[serde(skip_serializing_if = "Option::is_none")]
    after: Option<u64>,
    /// It landed, but too few changes arrived to measure it.
    #[serde(skip_serializing_if = "Option::is_none")]
    unmeasured: Option<u64>,
}

impl Try {
    fn pending(&self) -> bool {
        self.over.is_none() || self.landed && self.after.is_none() && self.unmeasured.is_none()
    }

    /// Less than a tenth is chance.
    fn helped(&self) -> bool {
        self.after
            .is_some_and(|after| after * 10 <= self.before * 9)
    }

    fn says(&self) -> String {
        let named = match &self.title {
            Some(title) => format!("\"{title}\""),
            None => format!("A change to {}", self.area),
        };
        match (self.over, self.after) {
            (None, _) if self.job.is_none() => "The loop takes it on next.".into(),
            (None, _) => format!("The loop works on it in {}.", self.area),
            (_, Some(after)) => {
                let (before, after) = (long(self.before), long(after));
                format!("{named} landed, and it went from {before} to {after}.")
            }
            _ if self.unmeasured.is_some() => {
                format!("{named} landed. Too few changes arrived to say whether it helped.")
            }
            _ if self.landed => format!("{named} landed. Whether it helps shows after a day."),
            _ => format!("{named} came to nothing."),
        }
    }
}

fn rows(way: &Value) -> impl Iterator<Item = &Value> {
    way["parts"].as_array().into_iter().flatten()
}
fn mean(way: &Value, part: &str) -> u64 {
    let row = rows(way).find(|row| row["part"] == part);
    row.and_then(|row| row["mean_ms"].as_u64()).unwrap_or(0)
}
fn enough(way: &Value) -> bool {
    way["changes"].as_u64().unwrap_or(0) >= FEW
}

impl Longest {
    fn of<'a>(&'a self, part: &'a str) -> impl DoubleEndedIterator<Item = &'a Try> {
        self.tries.iter().filter(move |t| t.part == part)
    }

    /// The last changes to a part, if as many as may try did not shorten it.
    fn stuck(&self, part: &str) -> bool {
        let useless = |t: &&Try| !t.pending() && !t.helped();
        // An unmeasured change is no evidence either way.
        let known = |t: &&Try| t.unmeasured.is_none();
        self.of(part)
            .rev()
            .filter(known)
            .take_while(useless)
            .count()
            >= TRIES
    }

    /// The job that an idea became.
    pub fn asked(&mut self, part: &str, job: &str) {
        let new = |t: &&mut Try| t.part == part && t.job.is_none();
        if let Some(t) = self.tries.iter_mut().find(new) {
            t.job = Some(job.into());
        }
    }

    /// Nobody got that job.
    pub fn again(&mut self, job: &str) {
        let own = |t: &&mut Try| t.job.as_deref() == Some(job);
        if let Some(t) = self.tries.iter_mut().find(own) {
            t.job = None;
        }
    }

    /// See how the changes went, and what the parts take since.
    fn learn(&mut self, log: &[Change], way: &Value, at: u64) {
        // Others were faster, or somebody stopped it. That says nothing about the part.
        let untried = |c: &Change| match c.state {
            State::Overtaken => true,
            State::Nothing => c.why.as_deref().is_some_and(|why| NO_FAULT.contains(&why)),
            _ => false,
        };
        self.tries.retain(|t| {
            let change = log.iter().find(|c| t.job.as_ref() == Some(&c.job));
            at < t.at + FORGET && !change.is_some_and(untried)
        });
        for t in &mut self.tries {
            if let (Some(job), None) = (&t.job, t.over) {
                match log.iter().find(|c| c.job == *job) {
                    Some(c) if c.state.open() => {}
                    Some(c) => {
                        t.over = Some(c.at);
                        t.landed = c.state == State::Landed;
                        t.title.clone_from(&c.title);
                    }
                    None => t.over = Some(at),
                }
            }
            let day = t.over.is_some_and(|over| at >= over + DAY);
            let week = t.over.is_some_and(|over| at >= over + WEEK);
            if t.landed && t.after.is_none() && t.unmeasured.is_none() {
                if week {
                    t.unmeasured = Some(at);
                } else if day && enough(way) {
                    t.after = Some(mean(way, &t.part));
                }
            }
        }
    }

    /// The part to work on now, and the area for it.
    fn choose(
        &mut self,
        program: &Program,
        way: &Value,
        places: &Value,
        at: u64,
    ) -> Option<(String, String)> {
        if !enough(way) {
            return None;
        }
        let mut all: Vec<_> = rows(way).collect();
        all.sort_by_key(|row| std::cmp::Reverse(row["mean_ms"].as_u64()));
        let id = |row: &Value| row["part"].as_str().unwrap_or_default().to_owned();
        let owner = |part: &str| {
            let tried = |id: &str| self.of(part).filter(|t| t.area == id).count();
            let owners = program.areas.iter();
            let owners = owners.filter(|a| a.owns.iter().any(|own| own == part));
            owners.min_by_key(|a| tried(&a.id)).map(|a| a.id.clone())
        };
        // Only the longest one is worth a word to a person.
        let beyond = flow::places::beyond(places)
            .and_then(|why| Some((why, *all.first()?)))
            .filter(|(_, row)| row["part"] == PLACE)
            .map(|((because, help), row)| Beyond {
                part: id(row),
                what: row["what"].as_str().unwrap_or_default().to_owned(),
                ms: row["mean_ms"].as_u64().unwrap_or(0),
                because: because.into(),
                help: help.into(),
            });
        let code = |part: &str| part != PLACE || flow::places::beyond(places).is_none();
        let nobody = all.first().filter(|row| owner(&id(row)).is_none());
        let nobody = nobody.filter(|_| beyond.is_none());
        let nobody = nobody.map(|row| {
            let what = row["what"].as_str().unwrap_or_default().to_owned();
            (id(row), what, row["mean_ms"].as_u64().unwrap_or(0))
        });
        let before = &way["day_before"];
        let doubled = |part: &str, row: &Value| {
            let much = row["share_bps"].as_u64().unwrap_or(0) >= 1000;
            much && enough(before) && mean(way, part) >= 2 * mean(before, part).max(1)
        };
        let daily = went_by(self.chosen, DAY, at);
        let found = all.into_iter().find_map(|row| {
            let part = id(row);
            let free = !self.of(&part).any(Try::pending) && !self.stuck(&part);
            let free = free && code(&part);
            let now = free && (daily || doubled(&part, row));
            Some((owner(&part).filter(|_| now)?, part))
        });
        (self.nobody, self.beyond) = (nobody, beyond);
        found.map(|(area, part)| (part, area))
    }

    /// What a writer needs to know: the numbers, examples and what was tried.
    fn text(&self, way: &Value, part: &str) -> String {
        let row = rows(way).find(|row| row["part"] == part);
        let row = row.unwrap_or(&Value::Null);
        let ms = |row: &Value, key: &str| long(row[key].as_u64().unwrap_or(0));
        let slowest = row["slowest"].as_array().into_iter().flatten();
        let slowest = slowest.map(|one| {
            let job = one["job"].as_str().unwrap_or_default();
            format!("{job} with {}", ms(one, "ms"))
        });
        let mut text = format!(
            "The loop that improves this project measures how long a change takes from the idea to where it goes. \
             {} took {}, and {} of that was {}. In the middle that part takes {}, in the worst tenth {} or more. \
             Longest waited: {}. Find what in these files makes it take that long, and change what saves most of it.",
            way["from"].as_str().unwrap_or_default(),
            ms(way, "mean_ms"),
            ms(row, "mean_ms"),
            row["what"].as_str().unwrap_or_default(),
            ms(row, "p50_ms"),
            ms(row, "p90_ms"),
            slowest.collect::<Vec<_>>().join(", "),
        );
        for t in self.of(part) {
            text += &format!(" Earlier: {} Do something else.", t.says());
        }
        text
    }

    /// What is done about a part, in a sentence.
    pub fn does(&self, part: &str) -> Option<String> {
        if let Some(b) = self.beyond.as_ref().filter(|b| b.part == part) {
            return Some(format!("No code can shorten it, because {}.", b.because));
        }
        if self.nobody.as_ref().is_some_and(|n| n.0 == part) {
            return Some("No area of the loop owns it.".into());
        }
        let last = self.of(part).next_back()?;
        Some(match self.stuck(part) {
            true => format!("{TRIES} changes did not shorten it, so it needs you."),
            false => last.says(),
        })
    }

    /// The parts that need a person.
    pub fn needs(&self) -> Vec<Value> {
        let mut parts: Vec<_> = self.tries.iter().map(|t| &t.part).collect();
        parts.sort();
        parts.dedup();
        parts.retain(|part| self.stuck(part));
        let row = |part: &String| {
            let last = self.of(part).next_back()?;
            let ms = last.after.unwrap_or(last.before);
            Some(json!({"part":part, "what":last.what, "ms":ms, "at":last.at}))
        };
        let mut needs: Vec<Value> = parts.into_iter().filter_map(row).collect();
        if let Some(b) = &self.beyond {
            needs.retain(|row| row["part"] != b.part);
            needs.push(
                json!({"part":b.part, "what":b.what, "ms":b.ms, "at":self.looked,
                "because":b.because, "help":b.help}),
            );
        }
        if let Some((part, what, ms)) = &self.nobody {
            needs.push(json!({"part":part, "what":what, "ms":ms, "at":self.looked, "nobody":true}));
        }
        needs
    }

    /// Each change that was to shorten a part, with its number before and, a day
    /// after it landed, the number since.
    pub fn told(&self) -> Vec<Value> {
        let row = |t: &Try| {
            let mut row = json!({"part":t.part, "area":t.area, "at":t.at,
                "before":long(t.before), "says":t.says()});
            if let Some(job) = &t.job {
                row["job"] = job.as_str().into();
            }
            if let Some(after) = t.after {
                row["after"] = long(after).into();
            }
            row
        };
        self.tries.iter().map(row).collect()
    }
}

/// Look once an hour. A part can double before the day is over.
pub fn step(p: &mut Round) -> Result<bool> {
    let at = now();
    let owned = p.program.areas.iter().any(|a| !a.owns.is_empty());
    if !owned || !went_by(p.progress.longest.looked, HOUR, at) {
        return Ok(false);
    }
    let way = flow::report(p.q.state);
    let Progress {
        longest,
        areas,
        log,
        ..
    } = &mut p.progress;
    longest.looked = at;
    longest.learn(log, &way, at);
    let places = flow::places::report(p.q.state).unwrap_or_default();
    if let Some((part, area)) = longest.choose(&p.program, &way, &places, at) {
        let idea = Idea {
            text: longest.text(&way, &part),
            at: Some(at),
            urgent: true,
            part: Some(part.clone()),
            ..Idea::default()
        };
        areas.entry(area.clone()).or_default().ideas.insert(0, idea);
        let row = rows(&way).find(|row| row["part"] == part);
        longest.chosen = at;
        longest.tries.push(Try {
            what: row.and_then(|r| r["what"].as_str()).unwrap_or(&part).into(),
            before: mean(&way, &part),
            part,
            area,
            at,
            ..Try::default()
        });
    }
    p.save()?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program() -> Program {
        let area = |id: &str, owns: &[&str]| json!({"id":id, "files":[id], "tests":["t"], "test":["true"], "owns":owns});
        serde_json::from_value(json!({"version":1, "repo":".", "budget":9,
            "areas":[area("queue", &["place"]), area("ship", &["sending"]), area("hub", &["sending"])]}))
        .unwrap()
    }

    /// The parts with their averages in minutes.
    fn way(parts: &[(&str, u64)], changes: u64) -> Value {
        let sum: u64 = parts.iter().map(|(_, m)| m).sum();
        let row = |(part, m): &(&str, u64)| {
            let ms = m * 60_000;
            json!({"part":part, "what":format!("waiting for {part}"), "mean_ms":ms, "p50_ms":ms, "p90_ms":ms,
                "share_bps":m * 10_000 / sum, "slowest":[{"job":"improve-x-1", "area":"x", "ms":ms}]})
        };
        json!({"from":"The average of these changes", "changes":changes, "mean_ms":sum * 60_000,
            "parts":parts.iter().map(row).collect::<Vec<_>>()})
    }

    /// One look of the loop, and what it chose.
    fn look(l: &mut Longest, way: &Value, at: u64) -> Option<String> {
        look_at(l, way, &Value::Null, at)
    }

    fn look_at(l: &mut Longest, way: &Value, places: &Value, at: u64) -> Option<String> {
        l.learn(&[], way, at);
        let (part, area) = l.choose(&program(), way, places, at)?;
        l.chosen = at;
        l.tries.push(Try {
            before: mean(way, &part),
            what: format!("waiting for {part}"),
            part: part.clone(),
            area: area.clone(),
            at,
            ..Try::default()
        });
        Some(format!("{part} in {area}"))
    }

    fn over(l: &mut Longest, at: u64, landed: bool) {
        let t = l.tries.last_mut().unwrap();
        (t.job, t.over, t.landed) = (Some("improve-x-2".into()), Some(at), landed);
    }

    #[test]
    fn the_longest_part_is_next_once_a_day_and_at_once_when_it_doubled() {
        let mut l = Longest::default();
        let slow = way(&[("sending", 40), ("place", 10), ("idea", 5)], 50);
        assert_eq!(look(&mut l, &way(&[("sending", 40)], 3), 10 * DAY), None);
        let first = look(&mut l, &slow, 10 * DAY);
        assert_eq!(first.as_deref(), Some("sending in ship"));
        assert_eq!(look(&mut l, &slow, 10 * DAY + HOUR), None);

        let mut worse = way(&[("sending", 40), ("place", 30)], 50);
        worse["day_before"] = way(&[("sending", 40), ("place", 10)], 50);
        let now = look(&mut l, &worse, 10 * DAY + 2 * HOUR);
        assert_eq!(now.as_deref(), Some("place in queue"));
        // Both are being worked on.
        assert_eq!(look(&mut l, &slow, 12 * DAY), None);
    }

    #[test]
    fn a_part_that_three_changes_did_not_shorten_is_for_a_person() {
        let mut l = Longest::default();
        let same = way(&[("sending", 40), ("place", 10)], 50);
        for (n, area) in [(0, "ship"), (1, "hub"), (2, "ship")] {
            let at = (10 + 3 * n) * DAY;
            let chosen = look(&mut l, &same, at);
            assert_eq!(chosen, Some(format!("sending in {area}")));
            over(&mut l, at + HOUR, n > 0);
            assert!(l.needs().is_empty());
            // The number of the whole day after it landed, not one before that.
            l.learn(&[], &same, at + DAY);
            assert_eq!(l.tries.last().unwrap().after, None);
            l.learn(&[], &same, at + HOUR + DAY);
        }
        assert_eq!(l.needs()[0]["part"], "sending");
        let says = l.does("sending").unwrap();
        assert_eq!(says, "3 changes did not shorten it, so it needs you.");
        let next = look(&mut l, &same, 20 * DAY);
        assert_eq!(next.as_deref(), Some("place in queue"));
        // After a month it gets another chance.
        l.learn(&[], &same, 60 * DAY);
        assert!(l.needs().is_empty());
    }

    #[test]
    fn a_change_that_nobody_could_try_says_nothing_about_a_part() {
        let mut l = Longest::default();
        let same = way(&[("sending", 40)], 50);
        let ends = [
            (State::Overtaken, None),
            (State::Nothing, Some(super::super::CANCELLED)),
            (State::Overtaken, None),
            (State::Nothing, Some("No attempt passed its own test.")),
        ];
        for (n, (state, why)) in (0..).zip(ends) {
            let at = (10 + n) * DAY;
            let chosen = look(&mut l, &same, at);
            assert_eq!(chosen.as_deref(), Some("sending in ship"));
            l.asked("sending", "improve-x-2");
            let change = Change {
                job: "improve-x-2".into(),
                state,
                why: why.map(Into::into),
                at,
                ..Change::default()
            };
            l.learn(&[change], &same, at + HOUR);
            assert_eq!(l.tries.len(), usize::from(n == 3));
        }
        assert_eq!(
            l.does("sending").unwrap(),
            "A change to ship came to nothing."
        );
        assert!(l.needs().is_empty());
    }

    #[test]
    fn nobody_writes_code_for_a_part_that_waits_for_a_plan() {
        let slow = way(&[("place", 40), ("sending", 10)], 50);
        let places = |rows: &[(&str, u64)]| {
            let row = |(does, ms): &(&str, u64)| json!({"does":does, "ms":ms});
            json!({"places":rows.iter().map(row).collect::<Vec<_>>()})
        };
        for (did, because) in [
            (
                &[("limit", 60), ("works", 80), ("no_job", 300)][..],
                "the plans with a free place were used up",
            ),
            (
                &[("works", 95), ("limit", 5)],
                "every agent had its hands full",
            ),
            (
                &[("unreachable", 9), ("other", 1)],
                "the agents with a free place are signed out or out of reach",
            ),
        ] {
            let mut l = Longest::default();
            // The next part is worth a job all the same.
            let next = look_at(&mut l, &slow, &places(did), 10 * DAY);
            assert_eq!(next.as_deref(), Some("sending in ship"));
            let says = format!("No code can shorten it, because {because}.");
            assert_eq!(l.does("place"), Some(says));
            let needs = l.needs();
            assert_eq!((needs.len(), &needs[0]["because"]), (1, &json!(because)));
            // Once there is room again, it is about code, and nobody is asked.
            let room = places(&[("works", 80), ("waits_for_quicker", 50)]);
            let next = look_at(&mut l, &slow, &room, 11 * DAY);
            assert_eq!(next.as_deref(), Some("place in queue"));
            assert!(l.needs().is_empty());
        }
        // No reason is clear here, or it is one that code can change.
        for did in [
            &[("limit", 40), ("works", 30), ("other", 40)][..],
            &[("works", 70), ("no_job", 25), ("limit", 5)],
            &[("no_fitting_job", 9)],
            &[],
        ] {
            let mut l = Longest::default();
            let next = look_at(&mut l, &slow, &places(did), 10 * DAY);
            assert_eq!(next.as_deref(), Some("place in queue"));
        }
        // Another part is longer, so the plans are not what matters most.
        let mut l = Longest::default();
        let other = way(&[("sending", 40), ("place", 10)], 50);
        let next = look_at(&mut l, &other, &places(&[("limit", 1)]), 10 * DAY);
        assert_eq!(next.as_deref(), Some("sending in ship"));
        assert!(l.needs().is_empty());
    }

    #[test]
    fn a_writer_reads_the_numbers_and_what_did_not_help() {
        let mut l = Longest::default();
        let before = way(&[("sending", 40), ("idea", 50)], 50);
        look(&mut l, &before, 10 * DAY);
        assert_eq!(l.does("idea").unwrap(), "No area of the loop owns it.");
        over(&mut l, 10 * DAY, true);
        l.tries[0].title = Some("Send two at once".into());
        let after = way(&[("sending", 20)], 50);
        l.learn(&[], &after, 11 * DAY);
        let says = "\"Send two at once\" landed, and it went from 40 min to 20 min.";
        assert_eq!(l.does("sending").unwrap(), says);
        // `idea` is still the longest part, and no area owns it.
        assert_eq!(l.needs().len(), 1);
        assert_eq!(l.needs()[0]["part"], "idea");
        assert_eq!(l.told()[0]["after"], "20 min");
        let text = l.text(&after, "sending");
        for part in [
            says,
            "20 min",
            "waiting for sending",
            "improve-x-1 with 20 min",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
    }

    #[test]
    fn quiet_projects_release_unmeasured_slow_parts() {
        let mut l = Longest::default();
        let slow = way(&[("sending", 40), ("place", 10)], 50);
        let quiet = way(&[("sending", 40), ("place", 10)], 3);
        for (n, area) in [(0, "ship"), (1, "hub"), (2, "ship")] {
            let at = (10 + 8 * n) * DAY;
            let chosen = look(&mut l, &slow, at);
            assert_eq!(chosen, Some(format!("sending in {area}")));
            over(&mut l, at + HOUR, true);
            // A day with too few changes cannot measure it, so it stays pending.
            l.learn(&[], &quiet, at + HOUR + 6 * DAY);
            assert!(l.tries.last().unwrap().pending());
            // Seven days after it landed the loop stops waiting for a number.
            l.learn(&[], &quiet, at + HOUR + 7 * DAY);
            let t = l.tries.last().unwrap();
            assert!(!t.pending() && t.after.is_none());
            let says = format!(
                "A change to {area} landed. Too few changes arrived to say whether it helped."
            );
            assert_eq!(t.says(), says);
        }
        // An unmeasured change is no proof that the part cannot be shortened.
        assert!(!l.stuck("sending"));
        let next = look(&mut l, &slow, 34 * DAY);
        assert_eq!(next.as_deref(), Some("sending in hub"));
    }
}
