//! How long the pull requests of a project wait, whoever sent them. GitHub does
//! not say when one began to conflict, so the loop looks every two minutes.
use super::{DAY, spread};
use crate::{
    queue::{self, improve::Hub},
    spec::{InputSizes, Map, Mission, Pool, read},
    store::{Ledger, now, save},
    topology::Environment,
    trace::long,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    collections::BTreeMap,
    fs,
    path::Path,
    time::{Duration, Instant},
};

/// One file for each project, because each of them can have a loop of its own.
const DIR: &str = "queue/requests";
/// Where an older Spool kept all of them together.
const FILE: &str = "queue/requests.json";
const EVERY: u64 = 120;
/// GitHub finds out about conflicts only once it is asked, and then in seconds.
const SOON: u64 = 10;
/// What one waits for, in the order of its way.
const WAITS: [(&str, &str); 5] = [
    ("draft", "still a draft"),
    ("checks", "its checks"),
    ("failed", "a repair, because a check failed"),
    (
        "conflict",
        "green, but in conflict with what was merged before it",
    ),
    ("ready", "green, and nobody merged it"),
];

const QUERY: &str = "query($owner: String!, $name: String!) {
  repository(owner: $owner, name: $name) {
    nameWithOwner
    open: pullRequests(last: 100, states: OPEN) { nodes {
      number isDraft mergeable
      commits(last: 1) { nodes { commit { statusCheckRollup { state } } } } } }
    merged: pullRequests(first: 100, states: MERGED, orderBy: {field: UPDATED_AT, direction: DESC}) { nodes { number } }
  }
}";

#[derive(Default, Serialize, Deserialize)]
struct Seen {
    waits: String,
    /// Consecutive looks while GitHub is still finding out.
    #[serde(default, skip_serializing_if = "is_zero")]
    unknown: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    merged: Option<u64>,
    /// Seconds for each thing it waited for.
    took: Map<u64>,
}

fn is_zero(n: &u8) -> bool {
    *n == 0
}

#[derive(Default, Serialize, Deserialize)]
struct Record {
    /// On GitHub, as in "owner/name".
    #[serde(default)]
    project: String,
    looked: u64,
    requests: BTreeMap<u64, Seen>,
}

fn nodes(of: &Value) -> impl Iterator<Item = (u64, &Value)> {
    let rows = of["nodes"].as_array().into_iter().flatten();
    rows.filter_map(|row| Some((row["number"].as_u64()?, row)))
}

/// None while GitHub is still finding out.
fn waits(row: &Value) -> Option<&'static str> {
    if row["isDraft"] == true {
        return Some("draft");
    }
    let last = &row["commits"]["nodes"][0]["commit"];
    match last["statusCheckRollup"]["state"].as_str() {
        Some("PENDING" | "EXPECTED") => return Some("checks"),
        Some("FAILURE" | "ERROR") => return Some("failed"),
        _ => {}
    }
    match row["mergeable"].as_str() {
        Some("CONFLICTING") => Some("conflict"),
        Some("MERGEABLE") => Some("ready"),
        _ => None,
    }
}

impl Record {
    /// Returns in how many seconds to look again.
    fn take(&mut self, found: &Value, at: u64) -> u64 {
        // Nobody looked for longer than that, so nobody knows.
        let past = at.saturating_sub(self.looked);
        let past = if past > 3 * EVERY { 0 } else { past };
        self.looked = at;
        let open: BTreeMap<_, _> = nodes(&found["open"]).collect();
        let merged: BTreeMap<_, _> = nodes(&found["merged"]).collect();
        self.requests.retain(|number, seen| {
            if let Some(merged) = seen.merged {
                return at < merged + 2 * DAY;
            }
            *seen.took.entry(seen.waits.clone()).or_default() += past;
            if merged.contains_key(number) {
                seen.merged = Some(at);
            }
            seen.merged.is_some() || open.contains_key(number)
        });
        let mut next = EVERY;
        for (number, row) in open {
            let seen = self.requests.entry(number).or_default();
            match waits(row) {
                Some(waits) => {
                    seen.unknown = 0;
                    seen.waits = waits.into();
                }
                None => {
                    // Four doublings reach the normal interval, so counting further buys nothing.
                    let doublings = seen.unknown.min(4);
                    seen.unknown = doublings + 1;
                    next = next.min(SOON << doublings);
                    if seen.waits.is_empty() {
                        seen.waits = "checks".into();
                    }
                }
            }
        }
        next
    }
}

/// Look, if it is time.
pub(crate) fn look(dir: &Path, state: &Path, next: &mut Option<Instant>) -> Result<()> {
    if next.is_some_and(|next| Instant::now() < next) {
        return Ok(());
    }
    *next = Some(Instant::now() + Duration::from_secs(EVERY));
    let query = format!("query={QUERY}");
    let argv = [
        &[
            "gh",
            "api",
            "graphql",
            "-F",
            "owner={owner}",
            "-F",
            "name={repo}",
        ][..],
        &["-f", &query],
    ];
    let out = Hub::call(dir, &argv.concat(), &[])?;
    ensure!(out.success, "GitHub did not list the pull requests");
    let said: Value = serde_json::from_slice(&out.stdout)?;
    let found = &said["data"]["repository"];
    found.as_object().context("GitHub gave no repository")?;
    *next = Some(Instant::now() + Duration::from_secs(keep(state, found, now())?));
    Ok(())
}

/// Returns in how many seconds to look again.
fn keep(state: &Path, found: &Value, at: u64) -> Result<u64> {
    let project = found["nameWithOwner"].as_str().unwrap_or_default();
    let path = state.join(DIR);
    // No job may have been there yet.
    fs::create_dir_all(&path)?;
    let path = path.join(format!("{}.json", project.replace('/', "--")));
    // The first loop that looks goes on with what it finds of its own project there.
    let before = Some(state.join(FILE)).filter(|before| !path.exists() && before.exists());
    let mut record: Record = read(before.as_deref().unwrap_or(&path)).unwrap_or_default();
    record.project = project.into();
    let next = record.take(found, at);
    save(&path, &record)?;
    if let Some(before) = before {
        fs::remove_file(before)?;
    }
    Ok(next)
}

fn kept(state: &Path) -> Vec<Record> {
    let files = fs::read_dir(state.join(DIR))
        .into_iter()
        .flatten()
        .flatten();
    let files = files.map(|file| file.path());
    // One without its whole name is still being written, or was cut off.
    let files = files.filter(|file| file.extension().is_some_and(|end| end == "json"));
    let mut files: Vec<_> = files.chain([state.join(FILE)]).collect();
    files.sort();
    files.iter().filter_map(|file| read(file).ok()).collect()
}

/// What those that were merged in the last day waited for.
pub(crate) fn report(state: &Path) -> Value {
    day(&kept(state), now())
}

fn day(records: &[Record], at: u64) -> Value {
    let last = |seen: &Seen| seen.merged.is_some_and(|merged| merged + DAY > at);
    let all: Vec<_> = records
        .iter()
        .flat_map(|record| {
            let requests = record.requests.iter().filter(|(_, s)| last(s));
            requests.map(|(number, seen)| ((&record.project, number), seen))
        })
        .collect();
    let several = all.iter().any(|((project, _), _)| *project != all[0].0.0);
    if all.is_empty() {
        return Value::Null;
    }
    let many = all.len() as u64;
    let sum = all.iter().flat_map(|(_, seen)| seen.took.values());
    let sum = sum.sum::<u64>();
    let mut rows = vec![];
    for (id, what) in WAITS {
        let took = |seen: &Seen| seen.took.get(id).copied().unwrap_or(0);
        let mut slowest: Vec<_> = all.iter().filter(|(_, seen)| took(seen) > 0).collect();
        if slowest.is_empty() {
            continue;
        }
        let stood = slowest.len();
        slowest.sort_by_key(|(_, seen)| Reverse(took(seen)));
        slowest.truncate(3);
        let total: u64 = all.iter().map(|(_, seen)| took(seen)).sum();
        let (p50, p90) = spread(all.iter().map(|(_, seen)| took(seen)).collect());
        let slowest = slowest.iter().map(|((project, number), seen)| {
            let mut row = json!({"number":number, "ms":took(seen) * 1000});
            if several {
                row["project"] = json!(project);
            }
            row
        });
        rows.push(json!({"waits":id, "what":what, "requests":stood, "share_bps":total * 10_000 / sum.max(1),
            "mean_ms":total * 1000 / many, "p50_ms":p50, "p90_ms":p90, "slowest":slowest.collect::<Vec<_>>()}));
    }
    let mut report = json!({"merged":many, "mean_ms":sum * 1000 / many, "waits":rows});
    let conflict = rows.iter().find(|row| row["waits"] == "conflict");
    if let Some(row) = conflict {
        let stood = row["requests"].as_u64().unwrap_or(1);
        let each = row["mean_ms"].as_u64().unwrap_or(0) * many / stood;
        report["says"] = json!(format!(
            "{stood} of {many} merged pull requests stood green but in conflict, {} each.",
            long(each)
        ));
    }
    report
}

/// Waiting jobs, and whether a configured cloud session route may take each.
/// Starts nothing.
pub(crate) fn cloud(
    pool: &Pool,
    state: &Path,
    mission: &Mission,
    files: &Map<String>,
) -> Result<Value> {
    let mut jobs = waiting(state)?;
    jobs.push(("plan".into(), mission.clone(), files.clone()));
    let rows = jobs.into_iter().map(|(id, mission, files)| {
        let (may, why) = may_take(pool, &mission, &files)?;
        Ok(json!({"id":id, "may":may, "why":why}))
    });
    Ok(Value::Array(rows.collect::<Result<_>>()?))
}

fn waiting(state: &Path) -> Result<Vec<(String, Mission, Map<String>)>> {
    let ledger = Ledger::load(state)?;
    let mut jobs = vec![];
    for (entry, status) in queue::jobs(state, &ledger, None)? {
        if !matches!(status.as_str(), "queued" | "blocked" | "paused") {
            continue;
        }
        let dir = state.join("queue/jobs").join(&entry.id);
        let Ok(mission) = read::<Mission>(&dir.join("mission.json")) else {
            continue;
        };
        let Ok(files) = mission.snapshot(&dir) else {
            continue;
        };
        jobs.push((entry.id, mission, files));
    }
    Ok(jobs)
}

fn may_take(pool: &Pool, mission: &Mission, files: &Map<String>) -> Result<(bool, String)> {
    let bytes = InputSizes::minimum(mission, files)?.writer;
    let sessions = crate::providers::sessions(pool);
    let mut hosted = vec![];
    for (id, resource) in &pool.resources {
        let Some(target) = &resource.target else {
            continue;
        };
        if target.kind != Environment::HostedSession {
            continue;
        }
        let Some(route) = crate::providers::session_route(&target.provider) else {
            continue;
        };
        if sessions.get(route) != Some(&"hosted_session") {
            continue;
        }
        hosted.push((route, id.as_str(), resource));
    }
    if hosted.is_empty() {
        return Ok((false, "no cloud session route is set up".into()));
    }
    let mut largest = None;
    let mut refused = None;
    let mut turned_off = None;
    for (route, id, resource) in &hosted {
        if resource.disabled {
            turned_off = Some(*route);
            continue;
        }
        if !mission.permits(id, resource) {
            refused = Some(*route);
            continue;
        }
        let limit = resource.input_limit();
        if bytes <= limit {
            return Ok((true, format!("{route} may take it")));
        }
        if largest.is_none_or(|(_, most)| limit > most) {
            largest = Some((*route, limit));
        }
    }
    if let Some((route, limit)) = largest {
        return Ok((
            false,
            format!("the job needs {bytes} bytes, {route} allows {limit}"),
        ));
    }
    if let Some(route) = refused {
        return Ok((false, format!("{route} may not take this job")));
    }
    let route = turned_off.unwrap_or(hosted[0].0);
    Ok((false, format!("{route} is turned off")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(open: &[(u64, &str, &str)], merged: &[u64]) -> Value {
        let row = |(number, checks, mergeable): &(u64, &str, &str)| {
            json!({"number":number, "isDraft":false, "mergeable":mergeable,
            "commits":{"nodes":[{"commit":{"statusCheckRollup":{"state":checks}}}]}})
        };
        let merged = merged.iter().map(|number| json!({"number":number}));
        json!({"open":{"nodes":open.iter().map(row).collect::<Vec<_>>()},
            "merged":{"nodes":merged.collect::<Vec<_>>()}})
    }

    #[test]
    fn a_request_that_is_green_but_in_conflict_says_how_long() {
        let (mut record, at) = (Record::default(), 10 * DAY);
        let looks = [
            found(
                &[(7, "PENDING", "MERGEABLE"), (8, "SUCCESS", "MERGEABLE")],
                &[],
            ),
            found(
                &[(7, "SUCCESS", "CONFLICTING"), (8, "FAILURE", "CONFLICTING")],
                &[],
            ),
            // GitHub looks again after each merge, and knows nothing meanwhile.
            found(
                &[(7, "SUCCESS", "UNKNOWN"), (9, "SUCCESS", "MERGEABLE")],
                &[8],
            ),
            found(
                &[(7, "PENDING", "MERGEABLE"), (9, "SUCCESS", "MERGEABLE")],
                &[8],
            ),
            // One that was closed counts nowhere.
            found(&[], &[7, 8]),
        ];
        let looks = looks.iter().enumerate();
        let next = looks.map(|(n, found)| record.take(found, at + 120 * n as u64));
        assert_eq!(next.collect::<Vec<_>>(), [EVERY, EVERY, SOON, EVERY, EVERY]);
        assert!(!record.requests.contains_key(&9));
        let records = [record];
        let said = day(&records, at + 600);
        assert_eq!(said["merged"], 2);
        let of = |id: &str| {
            let rows = said["waits"].as_array().unwrap();
            rows.iter().find(|row| row["waits"] == id).unwrap().clone()
        };
        let conflict = of("conflict");
        assert_eq!(conflict["slowest"], json!([{"number":7, "ms":240_000}]));
        assert_eq!(of("checks")["mean_ms"], 120_000);
        assert_eq!(of("failed")["slowest"][0]["number"], 8);
        assert_eq!(
            said["says"],
            "1 of 2 merged pull requests stood green but in conflict, 4 min each."
        );
        assert_eq!(day(&records, at + 2 * DAY), Value::Null);
    }

    #[test]
    fn a_file_that_has_not_got_its_name_yet_counts_no_request_twice() {
        let dir = tempfile::tempdir().unwrap();
        let (state, at) = (dir.path(), 10 * DAY);
        for (n, said) in [found(&[(7, "SUCCESS", "MERGEABLE")], &[]), found(&[], &[7])]
            .iter_mut()
            .enumerate()
        {
            said["nameWithOwner"] = json!("one/app");
            keep(state, said, at + 60 * n as u64).unwrap();
        }
        let own = state.join(DIR).join("one--app.json");
        fs::copy(own, state.join(DIR).join(".tmpA1b2C3")).unwrap();
        assert_eq!(day(&kept(state), at + 120)["merged"], 1);
    }

    #[test]
    fn two_projects_with_a_loop_each_do_not_forget_each_others_requests() {
        let dir = tempfile::tempdir().unwrap();
        let (state, at) = (dir.path(), 10 * DAY);
        fs::create_dir_all(state.join("queue")).unwrap();
        // An older Spool kept what one of them had seen so far.
        let mut before = Record::default();
        before.take(&found(&[(7, "FAILURE", "MERGEABLE")], &[]), at - 60);
        save(&state.join(FILE), &before).unwrap();
        for n in 0..3 {
            let look = |project: &str, checks: &str| {
                let mut said = match n {
                    2 => found(&[], &[7]),
                    _ => found(&[(7, checks, "MERGEABLE")], &[]),
                };
                said["nameWithOwner"] = json!(project);
                keep(state, &said, at + 120 * n).unwrap();
            };
            look("one/app", "FAILURE");
            look("two/site", "SUCCESS");
        }
        let said = day(&kept(state), at + 300);
        assert_eq!(said["merged"], 2);
        assert_eq!(
            said["waits"]
                .as_array()
                .unwrap()
                .iter()
                .map(|row| &row["slowest"])
                .collect::<Vec<_>>(),
            [
                &json!([{"number":7, "ms":300_000, "project":"one/app"}]),
                &json!([{"number":7, "ms":240_000, "project":"two/site"}]),
            ]
        );
        assert!(!state.join(FILE).exists());
    }

    #[test]
    fn persistently_unknown_requests_are_polled_less_often() {
        let (mut record, mut at) = (Record::default(), 10 * DAY);
        let unknown = (7, "SUCCESS", "UNKNOWN");
        let first = found(&[unknown], &[]);
        for seconds in [10, 20, 40, 80, 120, 120] {
            assert_eq!(record.take(&first, at), seconds);
            at += seconds;
        }

        let saved = json!(record);
        assert_eq!(saved["requests"]["7"]["unknown"], 5);
        record = serde_json::from_value(saved).unwrap();
        assert_eq!(record.take(&first, at), 120);

        // The new request comes first in the map. Its shorter wait must win.
        let both = found(&[(6, "SUCCESS", "UNKNOWN"), unknown], &[]);
        assert_eq!(record.take(&both, at + 120), 10);
        let ready = (6, "SUCCESS", "MERGEABLE");
        let known = found(&[ready, (7, "SUCCESS", "MERGEABLE")], &[]);
        assert_eq!(record.take(&known, at + 130), 120);

        // A known request has the same shape as one saved before we counted.
        let saved = json!(record);
        assert!(saved["requests"]["7"].get("unknown").is_none());
        record = serde_json::from_value(saved).unwrap();
        let again = found(&[ready, unknown], &[]);
        assert_eq!(record.take(&again, at + 250), 10);
        assert_eq!(record.requests[&7].waits, "ready");
    }

    #[test]
    fn time_in_which_nobody_looked_counts_for_nothing() {
        let mut record = Record::default();
        let green = found(&[(7, "SUCCESS", "CONFLICTING")], &[]);
        record.take(&green, 10 * DAY);
        record.take(&green, 10 * DAY + 3600);
        record.take(&green, 10 * DAY + 3720);
        assert_eq!(record.requests[&7].took["conflict"], 120);
    }

    fn cloud_pool(limit: usize) -> Pool {
        serde_json::from_value(json!({
            "version":1, "default":"work",
            "groups":{
                "here":{"billing":"local","slots":1},
                "claude":{"billing":"subscription","slots":1}
            },
            "resources":{
                "here":{"group":"here","units":1,"context_bytes":65536,"command":["python3","worker.py"]},
                "claude":{"group":"claude","units":1,"context_bytes":limit,"probe":true,
                    "target":{"kind":"hosted_session","provider":"claude"},
                    "command":["python3","hosted.py","claude"]}
            },
            "actions":{"work":{"writer":"here"}}
        }))
        .unwrap()
    }

    fn mission(goal: &str) -> Mission {
        serde_json::from_value(json!({
            "version":1,"family":"fix","goal":goal,"root":".",
            "files":["code"],"writable":["code"],"timeout_ms":20000,"budget":2,
            "verify":["true"]
        }))
        .unwrap()
    }

    fn job(state: &Path, id: &str, text: &str) -> (Mission, Map<String>) {
        let dir = state.join("queue/jobs").join(id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("code"), text).unwrap();
        let mission = mission(id);
        fs::write(
            dir.join("mission.json"),
            serde_json::to_vec(&mission).unwrap(),
        )
        .unwrap();
        fs::write(
            dir.join("receipt.json"),
            json!({
                "version":1,"input_sha256":"a","pool_sha256":"b","definition_sha256":"c",
                "id":id,"run":format!("q-{id}"),"priority":0,"submitted_ns":1,"updated_at":1,
                "status":"queued","units":0,"handoffs":0
            })
            .to_string(),
        )
        .unwrap();
        let files = mission.snapshot(&dir).unwrap();
        (mission, files)
    }

    #[test]
    fn a_cloud_route_marks_jobs_that_fit_and_says_why_not() {
        let tmp = tempfile::tempdir().unwrap();
        let state = tmp.path();
        fs::write(
            state.join("hosted.py"),
            "from pathlib import Path\nPath('started').write_text('ran')\n",
        )
        .unwrap();
        let (small, small_files) = job(state, "small", "ok");
        let fit = InputSizes::minimum(&small, &small_files).unwrap().writer;
        let (_large, _) = job(state, "large", &"x".repeat(fit));
        let pool = cloud_pool(fit);
        let report = cloud(&pool, state, &small, &small_files).unwrap();
        let rows = report.as_array().unwrap();
        let of = |id: &str| rows.iter().find(|row| row["id"] == id).unwrap();
        assert_eq!(of("small")["may"], true, "{report}");
        assert_eq!(of("small")["why"], "claude may take it", "{report}");
        assert_eq!(of("large")["may"], false, "{report}");
        let why = of("large")["why"].as_str().unwrap();
        assert!(
            why.contains("bytes") && why.contains("claude allows"),
            "{why}"
        );
        assert_eq!(of("plan")["may"], true, "{report}");
        assert!(!state.join("started").exists());

        let mut local = cloud_pool(fit);
        local.resources.get_mut("claude").unwrap().target = None;
        let report = cloud(&local, state, &small, &small_files).unwrap();
        for row in report.as_array().unwrap() {
            assert_eq!(row["may"], false, "{report}");
            assert_eq!(row["why"], "no cloud session route is set up", "{report}");
        }
    }
}
