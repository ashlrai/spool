//! When somebody who is not looking hears that something waits, and in what words.
//!
//! Whatever came, it is one notification. It says how many things wait and of
//! what kind, and never what is asked, because anybody can read a locked screen.
//! A place is what shows it: the app, or a phone or chat by its ID. Each hears of
//! an entry once.
use super::{Book, QUESTION, rows, said};
use crate::{
    agents, leftover,
    spec::Map,
    store::{now, went_by},
};
use anyhow::{Context, Result, ensure};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

/// What comes within this time is told together.
const GATHER: u64 = 60;
/// How long nothing follows after that.
pub(crate) const PAUSE: u64 = 600;
const DAY: u64 = 24 * 60;
pub(crate) const APP: &str = "app";
/// What somebody settles and what can then come back under its old name. A later
/// beginning of any other kind can also mean that Spool only looked again.
const RETURNS: [&str; 7] = [
    super::HELD,
    "unclear",
    "changed",
    super::MATE,
    "signin",
    super::FAILING,
    "disk",
];
/// The answers that only let work go on. Nobody has to read the question first.
const QUICK: [&str; 3] = ["retry", "resume", "yourself"];

#[derive(Clone, Copy, Default, PartialEq, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum About {
    /// Whatever waits for you.
    #[default]
    Everything,
    /// Only what a job waits for.
    Stops,
}

#[derive(clap::Args)]
pub(crate) struct Choice {
    /// What you want to be told.
    #[arg(long)]
    about: Option<About>,
    /// Hours without a word by this computer's clock, such as 22:00-07:00, or "none".
    #[arg(long, value_name = "HOURS")]
    quiet: Option<String>,
    /// Whether the app on this computer tells you: "on" or "off".
    #[arg(long, value_name = "SWITCH", value_parser = ["on", "off"])]
    app: Option<String>,
    /// What the app has to show now. It gets that once.
    #[arg(long, hide = true, conflicts_with_all = ["about", "quiet", "app"])]
    next: bool,
    /// A version of the pool file that waits for a yes, which only the app knows.
    #[arg(long, hide = true, requires = "next")]
    pool_waits: Option<String>,
}

impl Choice {
    pub(super) fn shows_next(&self) -> bool {
        self.next
    }

    pub(super) fn looks(&self) -> bool {
        !self.next && self.about.is_none() && self.quiet.is_none() && self.app.is_none()
    }
}

/// Nobody is told anything before they turned it on where they want to see it.
#[derive(Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Tell {
    about: About,
    /// From when to when, in minutes of the day.
    quiet: Option<(u64, u64)>,
    app: bool,
    places: Map<Place>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Place {
    /// When it was told something last.
    last: u64,
    /// Since when it knows each entry, and whether it was told.
    known: Map<(u64, bool)>,
}

impl Place {
    /// What it knows of this entry, unless that was settled and came back since.
    fn knows(&self, entry: &Value) -> Option<(u64, bool)> {
        let known = self.known.get(said(entry, "id")).copied();
        known.filter(|(at, told)| {
            let back = *told && RETURNS.contains(&said(entry, "kind"));
            !back || entry["since"].as_u64().is_none_or(|since| since <= *at)
        })
    }
}

fn hours(text: &str) -> Result<Option<(u64, u64)>> {
    let minute = |time: &str| {
        let (hour, minute) = time.trim().split_once(':').unwrap_or((time.trim(), "0"));
        let (hour, minute) = (hour.parse::<u64>().ok()?, minute.parse::<u64>().ok()?);
        (hour < 24 && minute < 60).then_some(hour * 60 + minute)
    };
    if text == "none" {
        return Ok(None);
    }
    let span = text.split_once('-');
    let span = span.and_then(|(from, to)| Some((minute(from)?, minute(to)?)));
    let (from, to) = span.context("give the hours as 22:00-07:00, or \"none\"")?;
    ensure!(from != to, "quiet hours need a beginning and another end");
    Ok(Some((from, to)))
}

impl Tell {
    fn silent(&self, at: u64) -> bool {
        let minute = leftover::wall(at) / 60 % DAY;
        self.quiet.is_some_and(|(from, to)| match from < to {
            true => (from..to).contains(&minute),
            // It goes over midnight.
            false => minute >= from || minute < to,
        })
    }

    /// What somebody wants to hear of. What they answer right now is not in it.
    fn wanted<'e>(&self, entries: &'e [Value]) -> Vec<&'e Value> {
        let holds = |e: &&Value| self.about == About::Everything || e["waiting"] != 0;
        let open = entries.iter().filter(|e| e["doing"].is_null());
        open.filter(holds).collect()
    }

    fn due(&self, place: &Place, wanted: &[&Value], at: u64) -> bool {
        let since = wanted.iter().map(|e| match place.knows(e) {
            Some((since, told)) => (!told).then_some(since),
            None => Some(at),
        });
        let first = since.flatten().min();
        first.is_some_and(|since| went_by(since, GATHER, at))
            && went_by(place.last, PAUSE, at)
            && !self.silent(at)
    }

    /// Whether the app has a reason to ask what to show.
    fn stirs(&self, entries: &[Value]) -> bool {
        let none = Place::default();
        let place = self.places.get(APP).unwrap_or(&none);
        let wanted = self.wanted(entries);
        let new = |e: &&Value| place.knows(e).is_none();
        self.app && (wanted.iter().any(new) || self.due(place, &wanted, now()))
    }

    fn chosen(&self) -> Value {
        let clock = |minute: u64| format!("{:02}:{:02}", minute / 60, minute % 60);
        let quiet = self.quiet;
        let quiet = quiet.map(|(from, to)| format!("{}-{}", clock(from), clock(to)));
        json!({"about":self.about,"quiet":quiet})
    }

    pub(super) fn report(&self, entries: &[Value]) -> Value {
        let mut report = self.chosen();
        report["app"] = json!(self.app);
        report["news"] = json!(self.stirs(entries));
        report
    }

    fn turn(&mut self, place: &str, entries: &[Value], on: bool) {
        self.places.remove(place);
        if on {
            // What waits already is on the screen of whoever turns it on.
            let known = |e: &Value| (said(e, "id").into(), (now(), true));
            let known = entries.iter().map(known).collect();
            self.places.insert(place.into(), Place { last: 0, known });
        }
    }
}

/// What a person chose, for all places.
pub(crate) fn chosen(state: &Path) -> Result<Value> {
    Ok(Book::load(state)?.tell.chosen())
}

pub(crate) fn set(state: &Path, about: Option<About>, quiet: Option<&str>) -> Result<()> {
    let quiet = quiet.map(hours).transpose()?;
    Book::edit(state, |Book { tell, .. }| {
        tell.about = about.unwrap_or(tell.about);
        tell.quiet = quiet.unwrap_or(tell.quiet);
        Ok(())
    })
}

/// Tell this phone or chat from now on, or no longer.
pub(crate) fn turn(state: &Path, inbox: &Value, place: &str, on: bool) -> Result<()> {
    let entries = rows(inbox, "entries");
    Book::edit(state, |book| {
        book.tell.turn(place, &entries, on);
        Ok(())
    })
}

/// It did not arrive there, so after the pause it is said again.
pub(crate) fn again(state: &Path, place: &str) -> Result<()> {
    Book::edit(state, |book| {
        let place = book.tell.places.get_mut(place);
        for (_, told) in place.into_iter().flat_map(|p| p.known.values_mut()) {
            *told = false;
        }
        Ok(())
    })
}

/// Whether what was new in the last word there has arrived. Until then it is as with `again`.
pub(crate) fn arrived(state: &Path, place: &str, yes: bool) -> Result<()> {
    Book::edit(state, |book| {
        if let Some(Place { last, known }) = book.tell.places.get_mut(place) {
            let new = known.values_mut().filter(|(since, _)| since == last);
            new.for_each(|(_, told)| *told = yes);
        }
        Ok(())
    })
}

/// Whether nobody wants to hear anything at this time.
pub(crate) fn silent(state: &Path) -> bool {
    Book::load(state).is_ok_and(|book| book.tell.silent(now()))
}

/// The notice for all that waits, for somebody who asks for it.
pub(crate) fn all(inbox: &Value) -> Value {
    notice(&Tell::default().wanted(&rows(inbox, "entries")))
}

/// The notice for whatever waits right now, also when that is nothing any more.
pub(crate) fn waits(state: &Path, inbox: &Value) -> Result<Value> {
    let entries = rows(inbox, "entries");
    Ok(notice(&Book::load(state)?.tell.wanted(&entries)))
}

pub(crate) fn choose(state: &Path, inbox: &Value, choice: Choice) -> Result<Value> {
    let mut entries = rows(inbox, "entries");
    if choice.next {
        let pool = choice.pool_waits.map(|pool| format!("pool-{pool}"));
        // There is no list while the file cannot be read.
        let kind = if inbox.is_null() { "broken" } else { "pool" };
        entries.extend(pool.map(|id| json!({"id":id,"kind":kind})));
        let told = next(state, &json!({"entries":entries}), &[APP])?;
        return Ok(json!({"version":1,"notice":told.map(|(_, notice)| notice)}));
    }
    if !choice.looks() {
        set(state, choice.about, choice.quiet.as_deref())?;
    }
    if let Some(app) = &choice.app {
        Book::edit(state, |Book { tell, .. }| {
            tell.app = app == "on";
            tell.turn(APP, &entries, tell.app);
            Ok(())
        })?;
    }
    let mut tell = Book::load(state)?.tell.report(&entries);
    tell["version"] = json!(1);
    Ok(tell)
}

/// Which of these places have to say something now, and what. Each gets it once.
/// The app asks for itself, and whoever asks for phones and chats names them all.
pub(crate) fn next(
    state: &Path,
    inbox: &Value,
    places: &[&str],
) -> Result<Option<(Vec<String>, Value)>> {
    let (entries, at) = (rows(inbox, "entries"), now());
    Book::edit(state, |Book { tell, .. }| {
        let mut due = vec![];
        if places != [APP] {
            let there = |name: &String| name == APP || places.contains(&name.as_str());
            tell.places.retain(|name, _| there(name));
        }
        for name in places.iter().filter(|name| **name != APP || tell.app) {
            let mut place = tell.places.remove(*name).unwrap_or_default();
            let wanted = tell.wanted(&entries);
            // What comes back after it was gone for a moment is no news.
            let waits = |id: &String| entries.iter().any(|e| said(e, "id") == id);
            place
                .known
                .retain(|id, (since, _)| waits(id) || at < *since + super::WEEK);
            let told = tell.due(&place, &wanted, at);
            if told {
                due.push((*name).to_owned());
                place.last = at;
            }
            for entry in wanted {
                let known = match place.knows(entry) {
                    Some((_, false)) | None if told => (at, true),
                    known => known.unwrap_or((at, false)),
                };
                place.known.insert(said(entry, "id").into(), known);
            }
            tell.places.insert((*name).into(), place);
        }
        Ok((!due.is_empty()).then(|| (due, notice(&tell.wanted(&entries)))))
    })
}

/// What a kind is called where nobody may read more.
fn called(kind: &str) -> (&'static str, &'static str) {
    match kind {
        "held" => ("a job that broke off", "jobs that broke off"),
        "failed" => ("a failed job", "failed jobs"),
        "plan" => ("a plan that stopped", "plans that stopped"),
        "review" => ("a change to look at", "changes to look at"),
        "question" => ("a question", "questions"),
        "message" => ("a message", "messages"),
        "signin" => ("a sign-in", "sign-ins"),
        "credit" => ("a new credit", "new credits"),
        "page" => ("a page to read", "pages to read"),
        "disk" => ("a full disk", "full disks"),
        "ends" => ("something that ends soon", "things that end soon"),
        "policy" => ("updates to approve", "updates to approve"),
        "install" => ("a new version of Spool", "new versions of Spool"),
        "pool" => ("a new pool file", "new pool files"),
        "broken" => (
            "a pool file that cannot be read",
            "pool files that cannot be read",
        ),
        "proposal" => ("a change from a teammate", "changes from teammates"),
        "mate" => (
            "a persistent agent that needs you",
            "persistent agents that need you",
        ),
        "outbox" => ("a message to send", "messages to send"),
        "closed" => ("a closed pull request", "closed pull requests"),
        "release" => ("a failed release", "failed releases"),
        "loop" => (
            "a project with failing checks",
            "projects with failing checks",
        ),
        "red" => ("a failing pull request", "failing pull requests"),
        "branch" => ("a failing main branch", "failing main branches"),
        "oversized" => ("a job that is too large", "jobs that are too large"),
        "script" => ("a changed script", "changed scripts"),
        "mac" => ("a permission", "permissions"),
        "moved" => ("a factory that was moved", "factories that were moved"),
        "paused" => ("a paused queue", "paused queues"),
        "start" | "off" | "allow" | "nobody" => (
            "work that no agent does",
            "kinds of work that no agent does",
        ),
        _ => ("something to look at", "things to look at"),
    }
}

/// Who it is. Whoever asks says that in their own words, and those can name a file, so
/// only one plain word gets on a locked screen.
fn name(id: &str) -> Option<String> {
    let known = |id: &str| agents::get(id).map(|agent| agent.name.clone());
    let part = || id.split('-').find_map(known);
    let own = || agents::ALL.iter().any(|agent| agent.name == id);
    let plain = || id.chars().all(|c| c.is_alphanumeric() || "-_".contains(c));
    match id {
        "leader" => Some("The leader".into()),
        // Who did not say more is that.
        "agent" => None,
        _ => known(id)
            .or_else(part)
            .or_else(|| (own() || plain()).then(|| id.into())),
    }
}

/// All of it in a few words, without any that somebody wrote.
fn notice(wanted: &[&Value]) -> Value {
    // Several kinds can have the same words.
    let mut kinds: Vec<((&str, &str), usize)> = vec![];
    for kind in wanted.iter().map(|e| called(said(e, "kind"))) {
        match kinds.iter_mut().find(|(known, _)| *known == kind) {
            Some((_, count)) => *count += 1,
            None => kinds.push((kind, 1)),
        }
    }
    let parts = kinds.iter().map(|((one, many), count)| match count {
        1 => (*one).to_owned(),
        _ => format!("{count} {many}"),
    });
    let mut parts: Vec<_> = parts.collect();
    let last = parts.pop().unwrap_or_default();
    let mut body = match parts.is_empty() {
        true => last,
        false => format!("{} and {last}", parts.join(", ")),
    };
    if let Some(first) = body.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    let who = |e: &Value| {
        let who = e["from"].as_str().or(e["provider"].as_str());
        who.and_then(name)
    };
    let title = match wanted {
        [] => "Nothing needs you".into(),
        [one] => match who(one) {
            Some(who) if one["kind"] == QUESTION => format!("{who} asks something"),
            Some(who) => format!("{who} needs you"),
            None if one["kind"] == QUESTION => "An agent asks something".into(),
            None => "Something needs you".into(),
        },
        all => format!("{} things need you", all.len()),
    };
    let held = |e: &&Value| e["waiting"].as_u64().unwrap_or(0);
    let held = match wanted {
        [one] if held(one) == 1 => "1 job waits for it.".into(),
        [one] if held(one) > 1 => format!("{} jobs wait for it.", held(one)),
        [_, ..] if wanted.iter().any(|e| held(e) > 0) => "Jobs wait for that.".into(),
        _ => String::new(),
    };
    body = match wanted {
        [] => "You hear of it here when something does.".into(),
        _ => format!("{body}. {held}").trim_end().into(),
    };
    // One answer for all that it lets go on, as in the list.
    let mut quick: Vec<(String, String, Vec<&str>)> = vec![];
    for entry in wanted {
        let answers = rows(entry, "answers");
        let mut fits = answers
            .iter()
            .filter(|a| a["away"] == true && QUICK.contains(&said(a, "id")));
        let Some(answer) = fits.next() else { continue };
        let (id, label) = (said(answer, "id"), said(answer, "label"));
        match quick.iter_mut().find(|q| (&*q.0, &*q.1) == (id, label)) {
            Some((.., ids)) => ids.push(said(entry, "id")),
            None => quick.push((id.into(), label.into(), vec![said(entry, "id")])),
        }
    }
    let answers = quick.iter().map(|(id, label, ids)| {
        let label = match ids.len() {
            1 => label.clone(),
            all => format!("{label}, all {all}"),
        };
        json!({"id":id,"label":label,"ids":ids.join(",")})
    });
    let answers: Vec<_> = answers.collect();
    let ids: Vec<_> = wanted.iter().map(|e| said(e, "id")).collect();
    let ids = ids.join(",");
    // A notification has one button, and that is for everything in it.
    let answer = answers.first().filter(|answer| answer["ids"] == ids);
    json!({"title":title,"body":body,"count":wanted.len(),"ids":ids,"answer":answer,"answers":answers})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_says_how_much_waits_and_of_what_kind_but_never_what() {
        let entry = |kind: &str, who: Value, waiting: u64, answers: &[&str]| {
            let answers = answers
                .iter()
                .map(|id| json!({"id":id,"label":format!("Do {id}"),"away":true}));
            json!({"id":format!("{kind}-{waiting}"),"kind":kind,"ask":"SECRET","why":"SECRET",
                "from":who,"job":"SECRET","waiting":waiting,"answers":answers.collect::<Vec<_>>()})
        };
        let says = |entries: &[Value]| {
            let all: Vec<_> = entries.iter().collect();
            let notice = notice(&all);
            assert!(!notice.to_string().contains("SECRET"), "{notice}");
            let words = [said(&notice, "title"), said(&notice, "body")];
            let answer = notice["answer"]["label"].as_str().unwrap_or("none");
            format!("{} | {answer}", words.join(" | "))
        };
        let ask = |who: &str, waiting| entry("question", json!(who), waiting, &["1", "yourself"]);
        let held = |waiting| entry("held", Value::Null, waiting, &["retry", "cancel"]);
        let mut sign_in = entry("signin", Value::Null, 4, &["open", "done", "off"]);
        sign_in["provider"] = json!("grok");
        let mut shut = held(1);
        shut["answers"][0]["away"] = json!(false);
        assert_eq!(
            says(&[]),
            "Nothing needs you | You hear of it here when something does. | none"
        );
        for (entries, words) in [
            (
                vec![ask("opus", 1)],
                "Claude Opus asks something | A question. 1 job waits for it. | Do yourself",
            ),
            (
                vec![ask("studio-codex", 0)],
                "Codex asks something | A question. | Do yourself",
            ),
            (
                vec![ask("builder", 0)],
                "builder asks something | A question. | Do yourself",
            ),
            (
                vec![ask("OpenAI Dot", 0)],
                "OpenAI Dot asks something | A question. | Do yourself",
            ),
            // What a program says of itself can name what it works on.
            (
                vec![ask("fix SECRET in src/vault.rs", 0)],
                "An agent asks something | A question. | Do yourself",
            ),
            (
                vec![ask("SECRET.rs", 0)],
                "An agent asks something | A question. | Do yourself",
            ),
            (
                vec![entry("request", json!("Sam SECRET"), 0, &[])],
                "Something needs you | Something to look at. | none",
            ),
            (
                vec![sign_in.clone()],
                "Grok Build needs you | A sign-in. 4 jobs wait for it. | none",
            ),
            (
                vec![held(1), held(2)],
                "2 things need you | 2 jobs that broke off. Jobs wait for that. | Do retry, all 2",
            ),
            (
                vec![held(0), ask("leader", 0), ask("leader", 0), sign_in],
                "4 things need you | A job that broke off, 2 questions and a sign-in. \
                 Jobs wait for that. | none",
            ),
            // Two kinds with the same words are one.
            (
                vec![
                    entry("start", Value::Null, 1, &[]),
                    entry("nobody", Value::Null, 0, &[]),
                ],
                "2 things need you | 2 kinds of work that no agent does. Jobs wait for that. | none",
            ),
            // Nobody reviewed this version of the pool.
            (
                vec![shut],
                "Something needs you | A job that broke off. 1 job waits for it. | none",
            ),
        ] {
            assert_eq!(says(&entries), words);
        }
        // A chat has room for each of several answers.
        let mixed = [held(0), ask("leader", 0), ask("leader", 1)];
        let notice = notice(&mixed.iter().collect::<Vec<_>>());
        let answers = [
            json!({"id":"retry","label":"Do retry","ids":"held-0"}),
            json!({"id":"yourself","label":"Do yourself, all 2","ids":"question-0,question-1"}),
        ];
        assert_eq!(notice["answers"], json!(answers));
        assert_eq!(notice["answer"], Value::Null);
    }

    #[test]
    fn a_notice_from_a_clock_that_was_ahead_holds_back_none_that_follows() {
        let at = 1_800_000_000;
        let new = json!({"id":"new","waiting":1});
        let due = |last: u64, since: u64| {
            let known = [("new".to_owned(), (since, false))].into();
            let place = Place { last, known };
            Tell::default().due(&place, &[&new], at)
        };
        assert!(due(at - PAUSE, at - GATHER));
        assert!(!due(at - PAUSE + 1, at - GATHER));
        assert!(!due(at - PAUSE, at - GATHER + 1));
        let ahead = at + 14 * 86_400;
        assert!(due(ahead, at - GATHER));
        assert!(due(at - PAUSE, ahead));
    }

    #[test]
    fn quiet_hours_can_go_over_midnight() {
        let at = |clock: u64| {
            // Some moment at which the clock on the wall says this.
            let day = now() / 86_400 * 86_400;
            let hit = (0..DAY * 2).map(|minute| day + minute * 60);
            hit.into_iter()
                .find(|at| leftover::wall(*at) / 60 % DAY == clock)
        };
        for (text, quiet, loud) in [
            ("22:00-7", [22 * 60, 0, 7 * 60 - 1], [7 * 60, 22 * 60 - 1]),
            (
                "9-12:30",
                [9 * 60, 11 * 60, 12 * 60 + 29],
                [9 * 60 - 1, 12 * 60 + 30],
            ),
        ] {
            let tell = Tell {
                quiet: hours(text).unwrap(),
                ..Tell::default()
            };
            assert!(
                quiet
                    .map(|m| tell.silent(at(m).unwrap()))
                    .iter()
                    .all(|q| *q),
                "{text}"
            );
            assert!(
                !loud.map(|m| tell.silent(at(m).unwrap())).iter().any(|q| *q),
                "{text}"
            );
        }
        assert_eq!(hours("none").unwrap(), None);
        for text in ["", "22:00", "24-7", "22:60-7", "7-7", "a-b", "-1-7"] {
            assert!(hours(text).is_err(), "{text}");
        }
    }
}
