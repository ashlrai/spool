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
    collections::{BTreeMap, BTreeSet, HashMap},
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
    /// Jobs this change takes back or whose lines it undoes.
    pub(crate) undoes: &'a [String],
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
    /// Where it is. A number alone can be that of another project too.
    pub(crate) request: Option<&'a str>,
    /// Whether every check had passed by then. A person can merge it before that.
    pub(crate) passed: bool,
}

#[derive(Serialize, Deserialize)]
struct Arrival {
    job: String,
    area: String,
    to: String,
    at: u64,
    /// Seconds in each part of the way.
    took: Map<u64>,
    /// Jobs this change takes back or whose lines it undoes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    undoes: Vec<String>,
    /// The pull request that brought it in, and whether its checks had passed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    request: Option<String>,
    #[serde(default, skip_serializing_if = "crate::spec::is_false")]
    passed: bool,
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

/// A change that takes another back. It is not in the way of the last day.
fn take_back(job: &str) -> bool {
    job.starts_with("undo-")
}

/// Write down how a change got here.
pub(crate) fn arrived(state: &Path, way: &Way) -> Result<()> {
    let events = if take_back(way.job) {
        vec![]
    } else {
        let run = state.join("runs").join(format!("q-{}", way.job));
        let record: Record = record_head(&run.join("record.json"), MOST)?;
        record.events
    };
    let arrival = Arrival {
        job: way.job.into(),
        area: way.area.into(),
        to: way.to.into(),
        at: way.sent.map_or(way.landed, |sent| sent.merged),
        took: parts(way, &events),
        undoes: way.undoes.to_vec(),
        request: way.sent.and_then(|sent| sent.request).map(Into::into),
        passed: way.sent.is_some_and(|sent| sent.passed),
    };
    // One write, so that the lines of two loops never mix.
    let line = serde_json::to_string(&arrival)? + "\n";
    let mut file = File::options()
        .create(true)
        .append(true)
        .open(state.join(FILE))?;
    Ok(file.write_all(line.as_bytes())?)
}

#[cfg(test)]
thread_local! {
    static ARRIVAL_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static UNDO_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn load(state: &Path, since: u64) -> Vec<Arrival> {
    let raw = File::open(state.join(FILE)).and_then(|mut file| {
        let size = file.metadata()?.len();
        file.seek(SeekFrom::Start(size.saturating_sub(MOST)))?;
        let mut raw = vec![];
        #[cfg(test)]
        ARRIVAL_READS.set(ARRIVAL_READS.get() + 1);
        file.take(MOST).read_to_end(&mut raw)?;
        Ok(raw)
    });
    // Nothing arrived without the file. A damaged line costs only what it said.
    let raw = raw.unwrap_or_default();
    let lines = raw.split(|b| *b == b'\n');
    lines
        .filter_map(|line| serde_json::from_slice(line).ok())
        .filter(|a: &Arrival| a.at > since)
        .collect()
}

/// A crash can repeat a job. Keep its first line within the requested window.
fn unique<'a>(all: impl IntoIterator<Item = &'a Arrival>) -> Vec<&'a Arrival> {
    let mut seen = BTreeSet::new();
    all.into_iter().filter(|a| seen.insert(&a.job)).collect()
}

fn undo_times<'a>(all: impl IntoIterator<Item = &'a Arrival>) -> HashMap<&'a str, Vec<u64>> {
    let mut times = HashMap::<_, Vec<_>>::new();
    for a in all {
        #[cfg(test)]
        UNDO_CHECKS.set(UNDO_CHECKS.get() + 1 + a.undoes.len());
        for job in &a.undoes {
            times.entry(job.as_str()).or_default().push(a.at);
        }
    }
    times
}

// Each retained job is unique, so each undo time is checked at most once.
fn undone_within(a: &Arrival, times: &HashMap<&str, Vec<u64>>, window: u64) -> bool {
    #[cfg(test)]
    UNDO_CHECKS.set(UNDO_CHECKS.get() + 1);
    let Some(times) = times.get(a.job.as_str()) else {
        return false;
    };
    times.iter().any(|&at| {
        #[cfg(test)]
        UNDO_CHECKS.set(UNDO_CHECKS.get() + 1);
        at >= a.at && at - a.at <= window
    })
}

/// Nearest rank among sorted durations in seconds.
fn percentile_ms(sorted: &[u64], p: usize) -> u64 {
    sorted[(sorted.len() * p).div_ceil(100) - 1] * 1000
}

/// The middle and the worst tenth, in milliseconds like every time in a report.
fn spread(mut all: Vec<u64>) -> (u64, u64) {
    all.sort_unstable();
    (percentile_ms(&all, 50), percentile_ms(&all, 90))
}

fn whole(a: &Arrival) -> u64 {
    a.took.values().sum()
}

/// The ten areas where changes spent the most time altogether.
fn areas(all: &[&Arrival]) -> Vec<Value> {
    let mut groups: BTreeMap<_, (u64, Vec<_>)> = BTreeMap::new();
    for &a in all {
        let (total, changes) = groups.entry(&a.area).or_default();
        *total += whole(a);
        changes.push(a);
    }
    // A stable sort leaves areas with equal totals in name order.
    let mut groups: Vec<_> = groups.into_iter().collect();
    groups.sort_by_key(|(_, (total, _))| Reverse(*total));
    let mut rows = vec![];
    for (area, (total, changes)) in groups.into_iter().take(10) {
        let mut times: Vec<_> = changes.iter().map(|a| whole(a)).collect();
        times.sort_unstable();
        let (mut longest, mut most) = (None, 0);
        for (part, _) in PARTS {
            let seconds: u64 = changes.iter().filter_map(|a| a.took.get(part)).sum();
            if seconds > most {
                longest = Some(part);
                most = seconds;
            }
        }
        rows.push(json!({
            "area":area, "changes":changes.len(), "total_ms":total * 1000,
            "mean_ms":total * 1000 / changes.len() as u64,
            "p95_ms":percentile_ms(&times, 95), "longest":longest,
        }));
    }
    rows
}

/// Each part of the way of these changes. The averages add up to the whole.
fn day(all: &[&Arrival]) -> Value {
    if all.is_empty() {
        return Value::Null;
    }
    let many = all.len() as u64;
    let sum: u64 = all.iter().map(|a| whole(a)).sum();
    let mut rows = vec![];
    for (part, what) in PARTS {
        let took = |a: &&Arrival| a.took.get(part).copied().unwrap_or(0);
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
    let (p50, p90) = spread(all.iter().map(|a| whole(a)).collect());
    let longest = rows.iter().max_by_key(|row| row["mean_ms"].as_u64());
    json!({"changes":many, "mean_ms":sum * 1000 / many, "p50_ms":p50, "p90_ms":p90,
        "longest":longest.map(|row| row["part"].clone()), "parts":rows, "areas":areas(all)})
}

/// So many seconds a landed change has to be taken back or undone to count.
const WEEK: u64 = 7 * DAY;

/// The daily and weekly reports use the same clock and the same lines.
pub(crate) struct Fortnight {
    at: u64,
    all: Vec<Arrival>,
}

impl From<&Path> for Fortnight {
    fn from(state: &Path) -> Self {
        let at = now();
        // A landing of eight days ago still has to be seen not to count.
        let all = load(state, at.saturating_sub(2 * WEEK));
        Self { at, all }
    }
}

/// Landed changes of the last seven days that were taken back or undone within
/// seven days, and the share of those landed changes.
pub(crate) fn week(history: impl Into<Fortnight>) -> Value {
    let Fortnight { at, all } = history.into();
    let all = unique(&all);
    let times = undo_times(all.iter().copied());
    let since = at.saturating_sub(WEEK);
    let landed: Vec<_> = all
        .into_iter()
        .filter(|a| a.at > since && !take_back(&a.job))
        .collect();
    let undone = landed
        .iter()
        .filter(|a| undone_within(a, &times, WEEK))
        .count() as u64;
    let n = landed.len() as u64;
    json!({
        "landed": n,
        "undone": undone,
        "share_bps": undone * 10_000 / n.max(1),
    })
}

/// How many pull requests were merged after their checks had passed, and still count when
/// one that was taken back within so many seconds does not. It was taken back once each of
/// its changes was. One that only takes back is none.
pub(crate) fn verified(state: &Path, window: u64) -> usize {
    let arrivals = load(state, 0);
    let all = unique(&arrivals);
    let times = undo_times(all.iter().copied().filter(|a| take_back(&a.job)));
    let made = all.iter().filter(|a| a.passed && !take_back(&a.job));
    let requests = made.filter(|a| a.request.is_some() && !undone_within(a, &times, window));
    let requests: BTreeSet<_> = requests.map(|a| &a.request).collect();
    requests.len()
}

/// What a change waited for in the last day, beside the day before.
pub(crate) fn report(state: &Path) -> Value {
    let history = Fortnight::from(state);
    let since = history.at.saturating_sub(2 * DAY);
    // An older copy can count for the week without hiding a recent arrival here.
    let mut last = unique(history.all.iter().filter(|a| a.at > since));
    last.retain(|a| !take_back(&a.job));
    let before: Vec<_> = last.extract_if(.., |a| a.at <= history.at - DAY).collect();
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
    way["week"] = week(history);
    way
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(at: u64, event: &str) -> Value {
        json!({"at":at, "event":event})
    }

    fn arrival(job: &str, area: &str, at: u64, took: Value) -> String {
        json!({"job":job, "area":area, "to":"main", "at":at, "took":took}).to_string()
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
            request: None,
            passed: true,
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
        assert_eq!(
            said["day_before"]["areas"],
            json!([{"area":"docs", "changes":1, "total_ms":7_260_000, "mean_ms":7_260_000,
                "p95_ms":7_260_000, "longest":"sending"}])
        );
    }

    #[test]
    fn reports_delivery_time_for_each_area() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        std::fs::create_dir(state.join("queue")).unwrap();
        let at = now();
        let lines = [
            arrival("one", "docs", at, json!({"agent":100})),
            arrival("two", "docs", at, json!({"agent":300})),
            arrival("three", "ship", at, json!({"github":900})),
            arrival("two", "docs", at, json!({"agent":300})),
        ];
        std::fs::write(state.join(FILE), lines.join("\n")).unwrap();

        ARRIVAL_READS.set(0);
        let said = report(state);
        assert_eq!(
            said["areas"],
            json!([
                {"area":"ship", "changes":1, "total_ms":900_000, "mean_ms":900_000,
                    "p95_ms":900_000, "longest":"github"},
                {"area":"docs", "changes":2, "total_ms":400_000, "mean_ms":200_000,
                    "p95_ms":300_000, "longest":"agent"}
            ])
        );
        assert_eq!(ARRIVAL_READS.get(), 1);
        assert_eq!(said["week"], week(state));
    }

    #[test]
    fn each_window_counts_the_first_arrival_of_a_job() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        std::fs::create_dir(state.join("queue")).unwrap();
        let at = now();
        let lines = [
            arrival("one", "docs", at - 8 * DAY, json!({"agent":60})),
            arrival("two", "ship", at - DAY - 60, json!({"github":20})),
            arrival("one", "docs", at - 30, json!({"agent":10})),
            arrival("two", "ship", at - 20, json!({"github":30})),
            json!({"job":"undo-two", "area":"ship", "to":"main", "at":at,
                "took":{"agent":90}, "undoes":["two"]})
            .to_string(),
        ];
        std::fs::write(state.join(FILE), lines.join("\n")).unwrap();
        let said = report(state);
        assert_eq!(said["changes"], 1);
        assert_eq!(said["areas"][0]["total_ms"], 10_000);
        assert_eq!(said["day_before"]["areas"][0]["total_ms"], 20_000);
        assert_eq!(
            said["week"],
            json!({"landed":1, "undone":1, "share_bps":10_000})
        );
        assert_eq!(said["week"], week(state));
    }

    #[test]
    fn areas_rank_whole_changes_and_break_ties_by_part_order_and_area_name() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        std::fs::create_dir(state.join("queue")).unwrap();
        let at = now();
        // The first 19 changes together spent as long in agent as the last did in github.
        let mut lines: Vec<_> = (1..=19)
            .map(|i| arrival(&format!("job-{i}"), "docs", at, json!({"agent":i})))
            .collect();
        lines.push(arrival("last", "docs", at, json!({"github":190})));
        for name in ["j", "i", "h", "g", "f", "e", "d", "c", "b", "a"] {
            lines.push(arrival(name, name, at, json!({"proof":1})));
        }
        std::fs::write(state.join(FILE), lines.join("\n")).unwrap();
        let said = report(state);
        let areas = said["areas"].as_array().unwrap();
        assert_eq!(areas.len(), 10);
        assert_eq!(areas[0]["longest"], "agent");
        assert_eq!(areas[0]["p95_ms"], 19_000);
        assert_eq!(areas[1]["area"], "a");
        assert_eq!(areas[9]["area"], "i");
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
        assert_eq!(
            said["areas"],
            json!([{"area":"code", "changes":1, "total_ms":0, "mean_ms":0,
                "p95_ms":0, "longest":null}])
        );
        assert_eq!(said["day_before"], Value::Null);
    }

    #[test]
    fn a_week_counts_a_reversal_and_a_take_back_undone_within_seven_days() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("queue")).unwrap();
        let at = now();
        let line = |job: &str, at: u64, undoes: Value| {
            json!({"job":job, "area":"code", "to":"main", "at":at, "took":{}, "undoes":undoes})
                .to_string()
        };
        // A made-up week: one reverse, one take-back, and one undo after eight days.
        let start = at - 6 * DAY;
        let lines = [
            line("kept", start, json!([])),
            line("reversed", start + 100, json!([])),
            line("reversal", start + 200, json!(["reversed"])),
            line("taken", start + 300, json!([])),
            line("undo-main-code-1", start + 400, json!(["taken"])),
            line("late", at - 9 * DAY, json!([])),
            line("later", at - DAY, json!(["late"])),
        ];
        std::fs::write(dir.path().join(FILE), lines.join("\n")).unwrap();
        let said = week(dir.path());
        assert_eq!(said["undone"], 2, "{said}");
        assert_eq!(said["landed"], 5, "{said}");
        assert_eq!(said["share_bps"], 4_000, "{said}");
    }

    #[test]
    fn many_reversals_are_counted_with_one_index() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        std::fs::create_dir(state.join("queue")).unwrap();
        let at = now() - 60;
        let mut lines = vec![];
        for i in 0..2_000 {
            lines.push(
                json!({"job":format!("job-{i}"), "area":"code", "to":"main", "at":at,
                    "took":{}, "request":format!("request-{i}"), "passed":true})
                .to_string(),
            );
        }
        let undo = |i: usize, at: u64, jobs: Value| {
            json!({"job":format!("undo-{i}"), "area":"code", "to":"main", "at":at,
                "took":{}, "undoes":jobs})
            .to_string()
        };
        // Both ends of the verification window count, and a repeated line counts once.
        lines.push(undo(0, at, json!(["job-0"])));
        for i in 1..1_000 {
            lines.push(undo(i, at + 60, json!([format!("job-{i}")])));
        }
        lines.push(undo(0, at, json!(["job-0"])));
        lines.push(undo(1_000, at - 1, json!(["job-0", "job-1000"])));
        std::fs::write(state.join(FILE), lines.join("\n")).unwrap();

        UNDO_CHECKS.set(0);
        let said = report(state);
        assert_eq!(said["week"]["landed"], 2_000);
        assert_eq!(said["week"]["undone"], 1_000);
        let weekly_checks = UNDO_CHECKS.get();
        assert_eq!(verified(state, 60), 1_000);
        let checks = UNDO_CHECKS.get();
        assert!(weekly_checks > 0 && checks > weekly_checks);
        let undo_entries = 1_003;
        assert!(
            checks <= 20 * (lines.len() + undo_entries),
            "{checks} undo checks"
        );
    }
}
