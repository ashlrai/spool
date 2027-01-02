//! An issue that reaches into several areas. Whoever looks for its area splits it then, and each
//! part is a change of its own, with its own test. It begins once those before it have landed.
use super::{Change, NO_ANSWER, State, line};
use crate::spec::{Map, is_false};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{collections::BTreeSet, fs, path::Path};

const MOST: usize = 12;
/// How many characters may say what one part is about.
const WHAT: std::ops::RangeInclusive<usize> = 10..=600;
/// So many names of a text are looked for in the project.
const NAMES: usize = 20;

/// The job of a change for an issue or a part of it, and how far that got.
#[derive(Default, Serialize, Deserialize)]
pub struct Made {
    #[serde(default)]
    change: Option<String>,
    #[serde(default)]
    pub state: Option<State>,
    /// Whether one job for it already ended without a usable answer.
    #[serde(default, skip_serializing_if = "is_false")]
    unheard: bool,
    /// What its agent said that found nothing to change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said: Option<String>,
}

impl Made {
    pub fn is(&self, job: &str) -> bool {
        self.change.as_deref() == Some(job)
    }

    /// A job for it goes out, or is at work already.
    pub fn by(&mut self, job: &str, state: Option<State>) {
        (self.change, self.state) = (Some(job.into()), state);
    }

    /// Nobody gave an answer that counts, so it is as ready as before.
    pub fn again(&mut self) {
        (self.change, self.state) = (None, None);
    }

    pub fn works(&self) -> bool {
        self.state.is_some_and(State::open)
    }

    /// Looks how far its change is now. What the log has forgotten stays as it was.
    pub fn follow(&mut self, log: &[Change]) {
        let Some(change) = log.iter().find(|c| self.is(&c.job)) else {
            return;
        };
        let over = !change.state.open();
        // What the loop tried by itself is no answer to the issue, unless it landed.
        let vain =
            change.broke && over && !matches!(change.state, State::Landed | State::Overtaken);
        // One job that brought no answer at all says nothing against it either.
        let unheard = over && change.why.as_deref() == Some(NO_ANSWER);
        if vain || unheard && !std::mem::replace(&mut self.unheard, true) {
            return self.again();
        }
        self.said.clone_from(&change.said);
        self.state = Some(match log.iter().any(|c| c.takes_back(&change.job)) {
            true => State::Nothing,
            false => change.state,
        });
    }

    /// Whether others can go on from it: it has landed, or its agent found all of it there.
    fn done(&self) -> bool {
        self.state == Some(State::Landed) || self.state == Some(State::Nothing) && self.idle()
    }

    fn idle(&self) -> bool {
        self.said.is_some()
    }
}

/// A part as a worker writes it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Asked {
    area: String,
    what: String,
    #[serde(default)]
    after: Vec<usize>,
}

#[derive(Serialize, Deserialize)]
pub struct Part {
    pub area: String,
    what: String,
    /// The numbers of those that have to be there first, counted from one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    after: Vec<usize>,
    #[serde(flatten)]
    pub made: Made,
}

impl Part {
    /// Whether somebody could begin it, once those before it are there.
    pub fn free(&self) -> bool {
        matches!(self.made.state, None | Some(State::Overtaken))
    }
}

/// Which part an idea is about, and what its agent hears of it and of the others.
#[derive(Clone, Serialize, Deserialize)]
pub struct Step {
    pub number: usize,
    pub says: String,
}

/// The parts that a worker named, if that makes sense. Each waits only for some before it, so
/// there is always one that can go on.
pub fn checked(asked: Vec<Asked>, known: impl Fn(&str) -> bool) -> Option<Vec<Part>> {
    let good = |(at, part): (usize, &Asked)| {
        known(&part.area)
            && WHAT.contains(&part.what.trim().chars().count())
            && part.after.iter().all(|n| (1..=at).contains(n))
    };
    let all = (2..=MOST).contains(&asked.len()) && asked.iter().enumerate().all(good);
    let part = |part: Asked| Part {
        area: part.area,
        what: line(&part.what, *WHAT.end()),
        after: part.after,
        made: Made::default(),
    };
    all.then(|| asked.into_iter().map(part).collect())
}

/// How to split an issue, for the worker that looks for its area.
pub fn form(answer: &str) -> String {
    format!(
        "If it needs more than one area, split it into 2 to {MOST} parts. Replace {answer} with {{\"parts\":[{{\"area\":\"ID\",\"what\":\"what to do there, in {} to {} characters\",\"after\":[]}},{{\"area\":\"OTHER\",\"what\":\"…\",\"after\":[1]}}]}} then. \
         Each part becomes a change of its own by another agent, who sees the whole text and what you say of that part. It may edit only the files of its area and has to bring a test there that fails without it. All tests of the project have to pass after each one, also while the others are still to come. `after` has the numbers of the parts that have to be there first, counted from 1, and only parts that stand before it. So to give something another name, first add the new one beside the old one, then change each area that uses it, and take the old one out last.",
        WHAT.start(),
        WHAT.end()
    )
}

/// The parts that can begin now.
pub fn ready(parts: &[Part]) -> Vec<usize> {
    let due = |part: &Part| part.after.iter().all(|n| parts[n - 1].made.done());
    (0..parts.len())
        .filter(|at| parts[*at].free() && due(&parts[*at]))
        .collect()
}

/// What its agent hears about the one at `at`.
pub fn step(parts: &[Part], at: usize) -> Step {
    let mut says = format!(
        "It is split into {} parts, and each is a change of its own. Yours is part {}: {}\n\n\
         Do all of that and nothing of the others. Everything has to work also while those are still to come.",
        parts.len(),
        at + 1,
        json!(parts[at].what)
    );
    for (index, part) in parts.iter().enumerate().filter(|(index, _)| *index != at) {
        let stands = match &part.made {
            made if made.done() => "is there",
            made if made.works() => "is being written",
            _ => "is still to come",
        };
        says.push_str(&format!(
            "\n- Part {} {stands}, in {}: {}",
            index + 1,
            part.area,
            json!(line(&part.what, 160))
        ));
    }
    Step {
        number: at + 1,
        says,
    }
}

/// What can be done about an issue of which a part did not land, or needed no change.
pub const ISSUE: [&str; 2] = [
    "Edit it, then set the label again.",
    "Close it if it is done, or edit it and set the label again.",
];
/// The same for an idea.
pub const IDEA: [&str; 2] = [
    "Drop it, or say it once more in other words.",
    "Drop it if it is done, or say it once more in other words.",
];

/// Whether there are some and all of them have landed.
pub fn landed(parts: &[Part]) -> bool {
    let landed = |part: &Part| part.made.state == Some(State::Landed);
    !parts.is_empty() && parts.iter().all(landed)
}

/// How an issue or an idea stands of which no part is in line, and what can be done then.
pub fn stands(parts: &[Part], [failed, idle]: [&str; 2]) -> String {
    let (of, left) = (parts.len(), counted(parts));
    if let Some((at, part)) = parts
        .iter()
        .enumerate()
        .find(|(_, part)| part.made.state.is_some() && !part.made.done())
    {
        return format!(
            "No change landed for part {} of {of}, in {}. {left} {failed}",
            at + 1,
            part.area
        );
    }
    // Only a person closes it then. What an agent says is no proof.
    match parts.iter().find_map(|part| part.made.said.as_ref()) {
        Some(said) => format!(
            "{left} An agent changed nothing for another one: {} {idle}",
            json!(said)
        ),
        None => "Landed on the branch.".into(),
    }
}

pub fn counted(parts: &[Part]) -> String {
    let landed = |part: &&Part| part.made.state == Some(State::Landed);
    let landed = parts.iter().filter(landed).count();
    format!("{landed} of {} parts landed.", parts.len())
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
}

/// The names in a text that can come from code: what stands between marks of code, and words
/// that nobody writes otherwise.
fn names(text: &str) -> BTreeSet<&str> {
    let mut names = BTreeSet::new();
    for (at, piece) in text.split('`').enumerate() {
        for name in words(piece).filter(|name| name.len() > 2) {
            let inner = name.trim_matches('_');
            let bends = |two: &[u8]| two[0].is_ascii_lowercase() && two[1].is_ascii_uppercase();
            let odd = inner.contains('_') || inner.as_bytes().windows(2).any(bends);
            let plain = name.chars().all(|c| c.is_ascii_digit());
            if !plain && (odd || at % 2 == 1) {
                names.insert(name);
            }
        }
    }
    names
}

/// Which areas have the names of this text in their files, so that whoever splits it forgets
/// none. A name that most of them have says nothing.
pub fn named<'a>(
    text: &str,
    project: &Path,
    areas: impl Iterator<Item = (&'a String, &'a Vec<String>)>,
) -> Map<Vec<&'a String>> {
    let (names, mut found, mut all) = (names(text), Map::<Vec<&String>>::new(), 0);
    for (id, files) in areas {
        all += 1;
        let texts = files
            .iter()
            .filter_map(|file| fs::read_to_string(project.join(file)).ok());
        let mut here = BTreeSet::<&str>::new();
        for text in texts {
            here.extend(words(&text).filter_map(|word| names.get(word).copied()));
        }
        for name in here {
            found.entry(name.into()).or_default().push(id);
        }
    }
    found.retain(|_, ids| ids.len() <= 8.max(all / 2));
    found.into_iter().take(NAMES).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_names_of_code_are_looked_for() {
        let text = "Say `amount` in place of cents_of and TotalSum, see 2026 and https://a.b/c.";
        assert_eq!(
            names(text).into_iter().collect::<Vec<_>>(),
            ["TotalSum", "amount", "cents_of"]
        );
    }

    #[test]
    fn a_part_waits_only_for_some_before_it() {
        let asked = |after: &[&[usize]]| {
            let part = |after: &&[usize]| Asked {
                area: "a".into(),
                what: "Add the new name.".into(),
                after: after.to_vec(),
            };
            checked(after.iter().map(part).collect(), |id| id == "a").is_some()
        };
        assert!(asked(&[&[], &[1], &[1, 2]]));
        for bad in [
            &[&[] as &[usize]] as &[&[usize]],
            &[&[1], &[]],
            &[&[2], &[]],
            &[&[], &[0]],
            &[&[] as &[usize]; 13],
        ] {
            assert!(!asked(bad), "{bad:?}");
        }
    }
}
