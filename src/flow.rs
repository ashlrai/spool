//! How long a change takes from the idea to where it was to go, and which part of
//! that is the longest. The loop writes a line for each change that arrives, as
//! the records alone do not say when it was sent and what it waited for there.
pub(crate) mod places;
pub(crate) mod requests;

use crate::{
    spec::Map,
    store::{Record, now, record_head},
    trace::{long, many},
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};

/// Beside the results of the agents. Nothing cuts it, a line is that short.
const FILE: &str = "queue/arrived.jsonl";
/// The most a report reads of it.
const MOST: u64 = 8 * 1024 * 1024;
const DAY: u64 = 86_400;

/// The parts of the way in their order, and what each is in a sentence.
const PARTS: [(&str, &str); 11] = [
    ("idea", "waiting for its turn"),
    ("place", "waiting for an agent with room"),
    ("agent", "the work of its agent"),
    ("proof", "its own test"),
    ("again", "another try after that test failed"),
    ("judge", "waiting for a judge and the verdict"),
    ("landing", "waiting to land here"),
    ("sending", "waiting for the pull request before it"),
    (
        "repair",
        "sending it again after a failed check or a conflict",
    ),
    ("computer", "waiting for a computer at GitHub"),
    ("github", "the checks at GitHub"),
];

pub(crate) fn known(part: &str) -> bool {
    PARTS.iter().any(|(id, _)| *id == part)
}

/// What the loop knows of a change that arrived.
#[derive(Default)]
pub(crate) struct Way<'a> {
    pub(crate) job: &'a str,
    pub(crate) area: &'a str,
    /// The branch it was to get to.
    pub(crate) to: &'a str,
    /// When somebody had the idea, if it did not come up with the job.
    pub(crate) idea: Option<u64>,
    pub(crate) asked: u64,
    /// When a judge accepted it, if one had to.
    pub(crate) approved: Option<u64>,
    pub(crate) landed: u64,
    pub(crate) sent: Option<Sent<'a>>,
}

/// The pull request that brought it in.
#[derive(Clone, Copy)]
pub(crate) struct Sent<'a> {
    /// Each time it was sent or its checks began once more.
    pub(crate) times: &'a [u64],
    /// Seconds in which no check ran since the last time, because all that were
    /// left waited for a computer.
    pub(crate) queued: u64,
    pub(crate) merged: u64,
}

#[derive(Serialize, Deserialize)]
struct Arrival {
    job: String,
    area: String,
    to: String,
    at: u64,
    /// Seconds in each part of the way.
    took: Map<u64>,
}

/// Every second between the idea and the end belongs to exactly one part.
fn parts(way: &Way, events: &[Value]) -> Map<u64> {
    let (mut took, mut since) = (Map::new(), way.idea.unwrap_or(way.asked));
    let mut until = |part: &str, at: u64| {
        if at > since {
            *took.entry(part.to_owned()).or_default() += at - since;
            since = at;
        }
        since
    };
    until("idea", way.asked);
    let mut checked = false;
    for event in events {
        let part = match event["event"].as_str() {
            Some("dispatch") => "place",
            Some("joined") => "agent",
            Some("check") => "proof",
            _ => continue,
        };
        let part = if checked { "again" } else { part };
        until(part, event["at"].as_u64().unwrap_or(0));
        checked |= event["event"] == "check";
    }
    until("judge", way.approved.unwrap_or(0));
    until("landing", way.landed);
    if let Some(sent) = way.sent {
        let mut times = sent.times.iter().filter(|at| **at >= way.landed);
        until("sending", times.next().copied().unwrap_or(0));
        let last = until("repair", times.next_back().copied().unwrap_or(0));
        until("computer", (last + sent.queued).min(sent.merged));
        until("github", sent.merged);
    }
    took
}

/// Write down how a change got here.
pub(crate) fn arrived(state: &Path, way: &Way) -> Result<()> {
    let run = state.join("runs").join(format!("q-{}", way.job));
    let record: Record = record_head(&run.join("record.json"), MOST)?;
    let arrival = Arrival {
        job: way.job.into(),
        area: way.area.into(),
        to: way.to.into(),
        at: way.sent.map_or(way.landed, |sent| sent.merged),
        took: parts(way, &record.events),
    };
    // One write, so that the lines of two loops never mix.
    let line = serde_json::to_string(&arrival)? + "\n";
    let mut file = File::options()
        .create(true)
        .append(true)
        .open(state.join(FILE))?;
    Ok(file.write_all(line.as_bytes())?)
}

fn load(state: &Path, since: u64) -> Vec<Arrival> {
    let raw = File::open(state.join(FILE)).and_then(|mut file| {
        let size = file.metadata()?.len();
        file.seek(SeekFrom::Start(size.saturating_sub(MOST)))?;
        let mut raw = vec![];
        file.take(MOST).read_to_end(&mut raw)?;
        Ok(raw)
    });
    // Nothing arrived without the file. A damaged line costs only what it said.
    let raw = raw.unwrap_or_default();
    let lines = raw.split(|b| *b == b'\n');
    let mut all: Vec<Arrival> = lines
        .filter_map(|line| serde_json::from_slice(line).ok())
        .filter(|a: &Arrival| a.at > since)
        .collect();
    // A crash can have a change counted twice.
    let mut seen = std::collections::BTreeSet::new();
    all.retain(|a| seen.insert(a.job.clone()));
    all
}

/// The middle and the worst tenth, in milliseconds like every time in a report.
fn spread(mut all: Vec<u64>) -> (u64, u64) {
    all.sort_unstable();
    let rank = |p: usize| all[(all.len() * p).div_ceil(100) - 1] * 1000;
    (rank(50), rank(90))
}

/// Each part of the way of these changes. The averages add up to the whole.
fn day(all: &[Arrival]) -> Value {
    if all.is_empty() {
        return Value::Null;
    }
    let many = all.len() as u64;
    let whole = |a: &Arrival| a.took.values().sum::<u64>();
    let sum: u64 = all.iter().map(whole).sum();
    let mut rows = vec![];
    for (part, what) in PARTS {
        let took = |a: &Arrival| a.took.get(part).copied().unwrap_or(0);
        let total: u64 = all.iter().map(took).sum();
        if total == 0 {
            continue;
        }
        let (p50, p90) = spread(all.iter().map(took).collect());
        let mut slowest: Vec<_> = all.iter().filter(|a| took(a) > 0).collect();
        slowest.sort_by_key(|a| Reverse(took(a)));
        slowest.truncate(3);
        let slowest = slowest.iter();
        let slowest = slowest.map(|a| json!({"job":a.job, "area":a.area, "ms":took(a) * 1000}));
        rows.push(json!({
            "part":part, "what":what, "share_bps":total * 10_000 / sum.max(1),
            "mean_ms":total * 1000 / many, "p50_ms":p50, "p90_ms":p90,
            "slowest":slowest.collect::<Vec<_>>(),
        }));
    }
    let (p50, p90) = spread(all.iter().map(whole).collect());
    let longest = rows.iter().max_by_key(|row| row["mean_ms"].as_u64());
    json!({"changes":many, "mean_ms":sum * 1000 / many, "p50_ms":p50, "p90_ms":p90,
        "longest":longest.map(|row| row["part"].clone()), "parts":rows})
}

/// What a change waited for in the last day, beside the day before.
pub(crate) fn report(state: &Path) -> Value {
    let at = now();
    let mut last = load(state, at.saturating_sub(2 * DAY));
    let before: Vec<_> = last.extract_if(.., |a| a.at <= at - DAY).collect();
    let mut way = day(&last);
    let Some(arrived) = last.last() else {
        return Value::Null;
    };
    let ms = |row: &Value| long(row["mean_ms"].as_u64().unwrap_or(0));
    let mut says = format!(
        "A change takes {} from the idea to {}.",
        ms(&way),
        arrived.to
    );
    let parts = way["parts"].as_array().into_iter().flatten();
    // None has a part to name if all of them were there within a second.
    if let Some(part) = parts.max_by_key(|row| row["mean_ms"].as_u64()) {
        let what = part["what"].as_str().unwrap_or_default();
        says += &format!(" The longest part is {what}, {}.", ms(part));
    }
    way["says"] = says.into();
    way["from"] = json!(format!(
        "The average of {} in the last day",
        many(last.len() as u64, "change")
    ));
    way["day_before"] = day(&before);
    way
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(at: u64, event: &str) -> Value {
        json!({"at":at, "event":event})
    }

    #[test]
    fn every_second_of_the_way_belongs_to_one_part() {
        let events = [
            event(100, "plan"),
            event(130, "dispatch"),
            event(190, "joined"),
            event(200, "check"),
            event(205, "dispatch"),
            event(300, "joined"),
            event(310, "check"),
        ];
        let sent = Sent {
            // The first request went out before this change had landed.
            times: &[350, 900, 1500, 2000],
            queued: 60,
            merged: 2400,
        };
        let way = Way {
            idea: Some(40),
            asked: 100,
            approved: Some(400),
            landed: 600,
            sent: Some(sent),
            ..Way::default()
        };
        let took = parts(&way, &events);
        let part = |id: &str| took.get(id).copied().unwrap_or(0);
        let all = PARTS.map(|(id, _)| part(id));
        assert_eq!(all, [60, 30, 60, 10, 110, 90, 200, 300, 1100, 60, 340]);
        assert_eq!(all.iter().sum::<u64>(), 2400 - 40);
        // Without a judge, a request or a second try there is nothing to wait for.
        let way = Way {
            asked: 100,
            landed: 220,
            ..Way::default()
        };
        let took = parts(&way, &events[..4]);
        assert_eq!(
            took.keys().collect::<Vec<_>>(),
            ["agent", "landing", "place", "proof"]
        );
        assert_eq!(took["landing"], 20);
    }

    #[test]
    fn a_report_names_the_part_that_takes_longest() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        assert_eq!(report(state), Value::Null);
        std::fs::create_dir(state.join("queue")).unwrap();
        let at = now();
        let line = |job: &str, at: u64, took: Value| {
            json!({"job":job, "area":"docs", "to":"main", "at":at, "took":took}).to_string()
        };
        let lines = [
            line("old", at - DAY - 60, json!({"agent":60, "sending":7200})),
            line("one", at - 60, json!({"agent":120, "github":600})),
            line("two", at - 50, json!({"agent":240, "github":1200})),
            line("two", at - 50, json!({"agent":240, "github":1200})),
            "{\"job\":".into(),
        ];
        std::fs::write(state.join(FILE), lines.join("\n")).unwrap();
        let said = report(state);
        assert_eq!(
            said["says"],
            "A change takes 18 min from the idea to main. The longest part is the checks at GitHub, 15 min."
        );
        assert_eq!(said["changes"], 2);
        assert_eq!(said["longest"], "github");
        let parts = said["parts"].as_array().unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(
            parts[1]["slowest"][0],
            json!({"job":"two", "area":"docs", "ms":1_200_000})
        );
        assert_eq!(said["day_before"]["longest"], "sending");
    }

    #[test]
    fn a_change_that_arrived_within_a_second_has_a_sentence_too() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("queue")).unwrap();
        let line = json!({"job":"one", "area":"code", "to":"main", "at":now(), "took":{}});
        std::fs::write(dir.path().join(FILE), format!("{line}\n")).unwrap();
        let said = report(dir.path());
        assert_eq!(said["changes"], 1);
        assert_eq!(said["says"], "A change takes 0 ms from the idea to main.");
    }
}
