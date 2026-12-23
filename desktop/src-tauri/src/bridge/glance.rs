//! What the item in the menu bar says. It only rewords the engine's status
//! report, the same one the window shows, and keeps no state of its own.
use super::Bridge;
use crate::requests::Request;
use anyhow::Result;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    sync::LazyLock,
    time::{Duration, Instant},
};

/// A little longer than the window takes, so that its reports come first.
pub const EVERY: Duration = Duration::from_secs(5);
const MOST: usize = 5;

type Names = HashMap<String, HashMap<String, String>>;
static NAMES: LazyLock<Names> = LazyLock::new(|| {
    let mut names: Names =
        serde_json::from_str(include_str!("../../../src/labels.json")).expect("a table of names");
    let agents: Vec<Value> =
        serde_json::from_str(include_str!("../../../../adapters/agents.json")).expect("agents");
    // The window adds the same ones in model.ts.
    let agents = agents.iter().filter(|agent| agent["kind"].is_string());
    let text = |agent: &Value, key: &str| agent[key].as_str().unwrap_or_default().to_owned();
    names
        .entry("workers".into())
        .or_default()
        .extend(agents.map(|agent| (text(agent, "id"), text(agent, "name"))));
    names
});

/// A line of the menu. `id` says what choosing it does: an action, or as JSON
/// a place in the window. A heading has none, and a divider has no text either.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Row {
    pub id: String,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct View {
    pub running: u64,
    /// Something waits for the person.
    pub waits: bool,
    /// The whole item in one line.
    pub tip: String,
    pub rows: Vec<Row>,
}

/// What the bridge remembers for the item.
pub struct Look {
    /// When the queue was read last, by the window or for the item.
    pub asked: Instant,
    /// Whether that was for the item, because no window asks.
    pub alone: bool,
    /// The agents as the last live check found them. A plain report leaves
    /// that out, and the window remembers it for a while too.
    pub checked: Value,
    pub view: View,
    /// What waits for the person, whether the engine has something new to say
    /// about it, and what the notification stands for that is on the screen.
    /// Nobody knows either before the first look.
    pub waits: Option<Vec<String>>,
    pub news: bool,
    pub shown: Option<Vec<String>>,
}
impl Default for Look {
    fn default() -> Self {
        Self {
            asked: Instant::now(),
            alone: false,
            checked: Value::Null,
            view: only("No factory is open"),
            waits: None,
            news: false,
            shown: None,
        }
    }
}

fn row(id: impl ToString, text: impl Into<String>) -> Row {
    let (id, text) = (id.to_string(), text.into());
    Row { id, text }
}
fn page(name: &str, text: impl Into<String>) -> Row {
    row(json!({ "page": name }), text)
}
fn sheet(kind: &str, id: &str, text: impl Into<String>) -> Row {
    row(json!({"sheet":{"type":kind,"id":id}}), text)
}
fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}
fn number(value: &Value) -> u64 {
    value.as_u64().unwrap_or_default()
}
fn entries(value: &Value) -> impl Iterator<Item = (&String, &Value)> {
    value.as_object().into_iter().flatten()
}

fn pretty(id: &str) -> String {
    let words = id.replace(['_', '-'], " ");
    let first = words.chars().next().map(|c| c.to_ascii_uppercase());
    first.into_iter().chain(words.chars().skip(1)).collect()
}
fn worker_name(id: &str) -> String {
    let known = &NAMES["workers"];
    let of = |kind: &str, own: &str| Some(format!("{} {}", known.get(kind)?, pretty(own)));
    let first = id.split_once('-').and_then(|(kind, own)| of(kind, own));
    let last = id.rsplit_once('-').and_then(|(own, kind)| of(kind, own));
    let name = known.get(id).cloned().or(first).or(last);
    name.unwrap_or_else(|| id.into())
}
fn job_name(id: &str) -> String {
    if let Some(finding) = id.strip_prefix("find-") {
        return format!("Repair {}", finding.get(..8).unwrap_or(finding));
    }
    if let Some(case) = id.strip_prefix("community-") {
        return format!("Community {case}");
    }
    // A long digest says nothing to a person.
    let digest =
        |s: &str| s.len() > 32 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    let parts = id.split('-').map(|s| match digest(s) {
        true => format!("{}…", &s[..8]),
        false => s.into(),
    });
    parts.collect::<Vec<_>>().join("-")
}
fn many(n: u64, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}
fn duration(seconds: u64) -> String {
    match (seconds / 86_400, seconds / 3600 % 24, seconds / 60 % 60) {
        (0, 0, 0) => format!("{seconds}s"),
        (0, 0, m) => format!("{m}m"),
        (0, h, m) => format!("{h}h {m}m"),
        (d, h, _) => format!("{d}d {h}h"),
    }
}

/// The agents of a running job. Between two calls, while checks run, that is
/// its last writer, or the one its route starts with.
fn agents<'a>(report: &'a Value, job: &'a Value) -> Vec<&'a str> {
    if let Some(ids) = job["calling"]["workers"].as_array() {
        return ids.iter().filter_map(Value::as_str).collect();
    }
    let route = &report["actions"][text(&job["action"])]["writer"];
    job["writer"]
        .as_str()
        .or(route.as_str())
        .into_iter()
        .collect()
}

/// What is left of a plan in hundredths of a percent, if a reading still says so.
fn left(reading: &Value, now: u64) -> Option<u64> {
    let past = |key| reading[key].as_u64().is_some_and(|at| at <= now);
    if reading["expired"] == true
        || !text(&reading["error"]).is_empty()
        || ["valid_until", "reset_at", "expires_at"]
            .into_iter()
            .any(past)
    {
        return None;
    }
    reading["observed_remaining_bps"].as_u64().or_else(|| {
        let (used, limit) = (reading["used"].as_u64()?, number(&reading["limit"]));
        (reading["kind"] != "observed" && limit > 0)
            .then(|| (limit.saturating_sub(used) * 10_000 + limit / 2) / limit)
    })
}

/// The first line, what follows it, and how to open and leave Spool.
fn menu(line: Row, more: Vec<Row>) -> Vec<Row> {
    let last = [
        Row::default(),
        row("open", "Open Spool"),
        row("quit", "Quit Spool"),
    ];
    [vec![line], more, last.into()].concat()
}

pub const LOST: &str = "Spool cannot read this factory";
/// The menu while there is no report.
fn only(line: &str) -> View {
    let (tip, rows) = (format!("Spool: {line}"), menu(row("open", line), vec![]));
    View {
        tip,
        rows,
        ..View::default()
    }
}

/// The menu for one report. `checked` holds the agents of the last live check,
/// and `trusted` says whether the app may pause the queue.
pub fn view(report: &Value, checked: &Value, trusted: bool) -> View {
    let (queue, now) = (&report["queue"], number(&report["as_of"]));
    let other = &report["elsewhere"];
    let count = |state: &str| number(&queue["counts"][state]);
    // The oldest first. Jobs of an earlier version of the pool are only counted.
    let jobs = |states: &[&str]| {
        let mut jobs: Vec<_> = queue["jobs"].as_array().into_iter().flatten().collect();
        jobs.retain(|job| {
            job["pool_sha256"] == report["pool_sha256"] && states.contains(&text(&job["status"]))
        });
        jobs.sort_by_key(|job| number(&job["updated_at"]));
        jobs
    };
    // The queue holds no session that works on its maker's computers.
    let away = queue["away"].as_array().into_iter().flatten();
    let away: Vec<_> = away.filter(|job| job["status"] == "running").collect();
    let at_work = count("running") + away.len() as u64;
    let mut running = [jobs(&["running"]), away].concat();
    running.sort_by_key(|job| number(&job["updated_at"]));
    let work = running.iter().map(|job| {
        let (id, names) = (text(&job["id"]), agents(report, job));
        let names: Vec<_> = names.into_iter().map(worker_name).collect();
        let age = duration(now.saturating_sub(number(&job["updated_at"])));
        let mut parts = vec![job_name(id), names.join(", "), age];
        parts.retain(|part| !part.is_empty());
        sheet("job", id, parts.join(", "))
    });

    let mut waits = vec![];
    let busy: Vec<_> = running.iter().flat_map(|job| agents(report, job)).collect();
    for (id, worker) in entries(&report["workers"]) {
        let blocked = text(&worker["blocked"]);
        let probe = &checked[id]["observation"];
        let signed_out = worker["signed_out"] == true
            || blocked.contains("(signed_out)")
            || probe["evidence"] == "signed_out" && number(&probe["checked_at"]) + 90 > now;
        let used = worker["off"] != true && !blocked.contains("requires --allow");
        if signed_out && used && !busy.contains(&id.as_str()) {
            // Several agents of one account need only one sign-in.
            let account = worker["account"].as_str().map(str::to_owned);
            let who = account.unwrap_or_else(|| worker_name(id));
            let row = sheet("agent", id, format!("{who} needs you to sign in again"));
            if !waits.iter().any(|other: &Row| other.text == row.text) {
                waits.push(row);
            }
        }
    }
    for (_, disk) in entries(&queue["storage"]) {
        // The first sentence says what is wrong, and the window says the rest.
        let words = text(&disk["words"]).split(". ").next();
        waits.push(page("compute", words.unwrap_or_default()));
    }
    for job in jobs(&["held"]) {
        let (id, status) = (text(&job["id"]), pretty(text(&job["status"])));
        waits.push(sheet("job", id, format!("{}: {status}", job_name(id))));
    }
    let more = number(&queue["unreadable"]) + number(&queue["other_pool_pending"]);
    if more > 0 {
        waits.push(page(
            "queue",
            format!("{} to review", many(more, "more job")),
        ));
    }

    let mut plans: Vec<_> = entries(&report["windows"])
        .filter_map(|(id, reading)| {
            let left = left(reading, now)?;
            let time = |key| Some(duration(reading[key].as_u64()? - now));
            let end = match (time("reset_at"), time("expires_at")) {
                (Some(time), _) => format!(", resets in {time}"),
                (_, Some(time)) => format!(", ends in {time}"),
                _ => String::new(),
            };
            let name = NAMES["meters"].get(id).unwrap_or(id).replace(" · ", " ");
            let words = format!("{name}, {}% left{end}", left as f64 / 100.0);
            Some((left, page("usage", words)))
        })
        .collect();
    plans.sort_by_key(|(left, _)| *left);
    let unread = entries(&report["windows"]).count() - plans.len();
    let mut plans: Vec<_> = plans.into_iter().map(|(_, row)| row).collect();
    if unread > 0 {
        let plan = many(unread as u64, "plan");
        plans.push(page("usage", format!("No current reading for {plan}")));
    }

    let waiting: u64 = ["queued", "blocked", "paused", "uncertain", "interrupted"]
        .map(count)
        .iter()
        .sum();
    let paused = queue["paused"] == true;
    let mut line = match at_work {
        0 => "Nothing is running".into(),
        n => format!("{n} running"),
    };
    if waiting > 0 {
        line += &format!(", {waiting} waiting");
    }
    if paused {
        line = format!("Paused. {line}");
    } else if queue["hold"]["until"].as_u64().is_some() {
        line = format!("Updating. {line}");
    }
    let needed = !waits.is_empty();
    let sign = if needed { ". Needs you" } else { "" };
    let tip = format!("Spool: {line}{sign}");

    let mut rows = vec![];
    if let (Some(says), id) = (other["says"].as_str(), &other["id"]) {
        rows.push(row(json!({ "factory": id }), format!("{says} Open it")));
    }
    for (title, most, mut list) in [
        ("Running", MOST, work.collect()),
        ("Needs you", MOST, waits),
        ("Plans", usize::MAX, plans),
    ] {
        let title = match list.len() {
            0 => continue,
            all if all > most => format!("{title}, {most} of {all}"),
            _ => title.into(),
        };
        list.truncate(most);
        rows.extend([Row::default(), row("", title)]);
        rows.extend(list);
    }
    if trusted {
        rows.extend([
            Row::default(),
            match paused {
                true => row("resume", "Allow new work"),
                false => row("pause", "Pause new work"),
            },
        ]);
    }
    View {
        running: at_work,
        waits: needed,
        tip,
        rows: menu(page("queue", line), rows),
    }
}

impl Bridge {
    /// What the item shows, or nothing while the person has turned it off. It
    /// reads by itself only when the window has not asked for a while.
    pub fn glance(&self) -> Option<View> {
        if !self.menu_bar() {
            return None;
        }
        let mut look = self.look.lock().unwrap();
        if look.asked.elapsed() >= EVERY {
            look.asked = Instant::now();
            drop(look);
            let mut selected = self.selected();
            if selected.is_err() {
                // Its file changed. Go on with the new version.
                let _ = self.handle("", Request::Bootstrap {});
                selected = self.selected();
            }
            if let Ok(Some(ws)) = &selected {
                // The answer comes through `tell`, whoever asked. Jobs that are over
                // do not show here.
                let (refresh, since) = (false, u64::MAX);
                let _ = self.handle(&ws.token, Request::Snapshot { refresh, since });
            }
            look = self.look.lock().unwrap();
            look.alone = true;
            if selected.is_err() {
                look.view = only(LOST);
            }
        }
        Some(look.view.clone())
    }

    /// Pass on what was read. The item sleeps until then.
    pub(super) fn tell(&self, report: &Result<Value>, live: bool, trusted: bool) {
        let mut look = self.look.lock().unwrap();
        match report {
            Ok(report) => {
                if live {
                    look.checked = report["workers"].clone();
                }
                look.view = view(report, &look.checked, trusted);
                let inbox = &report["inbox"];
                let waits = inbox["entries"].as_array().into_iter().flatten();
                let ids = waits.map(|entry| text(&entry["id"]).to_owned());
                look.waits = Some(ids.collect());
                look.news = inbox["tell"]["news"] == true;
            }
            // The queue can still be read when only a live check failed.
            Err(_) if live => {}
            Err(_) => look.view = only(LOST),
        }
        drop(look);
        self.wake();
    }
    /// No factory can be opened before a person has done something.
    pub(super) fn stuck(&self, why: &str) {
        self.look.lock().unwrap().view = View {
            waits: true,
            ..only(why)
        };
        self.wake();
    }
    fn wake(&self) {
        if let Some(item) = self.item.get() {
            item.unpark();
        }
    }

    /// Whether the readings go stale unless somebody else asks for them. A
    /// visible window does, and so does a shift.
    #[allow(dead_code)] // The desktop_test harness has no supervisor.
    pub fn unattended(&self) -> bool {
        let alone = self.look.lock().unwrap().alone;
        alone && self.menu_bar() && self.worker.try_lock().is_ok()
    }

    /// Whether the person wants the item. A file of its own keeps the choice,
    /// because it holds for every factory.
    pub fn menu_bar(&self) -> bool {
        !self.data.join("menu-bar-off").exists()
    }
    pub(super) fn switch_menu_bar(&self, on: Option<bool>) -> Result<Value> {
        let off = self.data.join("menu-bar-off");
        match on {
            Some(false) => {
                fs::create_dir_all(&self.data)?;
                fs::write(off, "")?;
            }
            Some(true) if off.exists() => fs::remove_file(off)?,
            _ => {}
        }
        self.wake();
        Ok(json!(self.menu_bar()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_list_is_cut_and_reads_like_the_window() {
        let digest = "0123456789abcdef".repeat(4);
        let job = |id: &str, age: u64, writer: Value| json!({"id":id,"status":"running","updated_at":100_000 - age,"writer":writer,"pool_sha256":"now"});
        let mut old = job("from-an-earlier-pool", 99_000, Value::Null);
        old["pool_sha256"] = json!("then");
        let mut called = job("community-pace", 59, json!("codex"));
        called["calling"] = json!({"workers":["local","opus"]});
        let mut routed = job("a_job", 300, Value::Null);
        routed["action"] = json!("team");
        let report = json!({
            "as_of":100_000, "pool_sha256":"now", "actions":{"team":{"writer":"agy"}},
            "queue":{"counts":{"running":6,"queued":1,"blocked":2,"paused":3,"uncertain":1,"interrupted":1}, "unreadable":1, "jobs":[
                called, job("sixth", 1, Value::Null), routed, old,
                job(&format!("find-{digest}"), 90_000, json!("devin-swe-1")),
                job(&format!("fix-{digest}"), 3_720, json!("studio-qwen")),
                job("unknown", 61, Value::Null),
            ]},
            "windows":{
                "grok-week":{"kind":"counted","limit":3,"used":1,"expires_at":100_060},
                "mine":{"kind":"observed","limit":3,"used":0,"observed_remaining_bps":0,"reset_at":null},
                "claude-week":{"observed_remaining_bps":5_000,"reset_at":100_000},
                "fable":{"observed_remaining_bps":5_000,"error":"missing observation for fable"},
                "codex-primary":{"kind":"observed","limit":3,"used":1},
            },
        });
        let view = view(&report, &Value::Null, false);
        let rows: Vec<_> = view.rows.iter().map(|row| row.text.as_str()).collect();
        assert_eq!(
            rows,
            [
                "6 running, 8 waiting",
                "",
                "Running, 5 of 6",
                "Repair 01234567, Devin Swe 1, 1d 1h",
                "fix-01234567…, Qwen Studio, 1h 2m",
                "a_job, Antigravity, 5m",
                "unknown, 1m",
                "Community pace, Local model, Claude Opus, 59s",
                "",
                "Needs you",
                "1 more job to review",
                "",
                "Plans",
                "mine, 0% left",
                "Grok weekly, 66.67% left, ends in 1m",
                "No current reading for 3 plans",
                "",
                "Open Spool",
                "Quit Spool",
            ]
        );
    }

    #[test]
    fn a_session_on_its_makers_computers_counts_like_a_job_here() {
        let away = |id: &str, status: &str, at: u64| json!({"id":id,"status":status,"updated_at":at,"writer":"claude-cloud","away":{}});
        let report = json!({"as_of":1_000, "pool_sha256":"now", "queue":{"counts":{"running":1},
            "jobs":[{"id":"a_job","status":"running","updated_at":940,"writer":"codex","pool_sha256":"now"}],
            "away":[away("improve-main-mean-1", "running", 400), away("improve-main-mean-2", "verified", 500)]}});
        let view = view(&report, &Value::Null, false);
        assert_eq!((view.running, view.rows[0].text.as_str()), (2, "2 running"));
        let rows: Vec<_> = view.rows[2..5].iter().map(|row| row.text.as_str()).collect();
        assert_eq!(
            rows,
            [
                "Running",
                "improve-main-mean-1 · Claude · Cloud · 10m",
                "a_job · Codex · 1m",
            ]
        );
    }

    #[test]
    fn it_asks_the_person_only_for_what_the_window_would_ask() {
        let asks = |worker: Value, checked_at: u64, more: Value| {
            let mut report = json!({"as_of":1_000, "pool_sha256":"now", "workers":{"codex":worker},
                "queue":{"counts":{"running":1}}});
            for (key, value) in entries(&more) {
                report["queue"][key] = value.clone();
            }
            let seen = json!({"evidence":"signed_out","checked_at":checked_at});
            let view = view(&report, &json!({"codex":{"observation":seen}}), true);
            let texts = view.rows.into_iter().map(|row| row.text);
            let start = texts.skip_while(|text| text != "Needs you").skip(1);
            let asked: Vec<_> = start.take_while(|text| !text.is_empty()).collect();
            assert_eq!(view.waits, !asked.is_empty());
            asked
        };
        let sign_in = ["Codex needs you to sign in again"];
        let none = Vec::<String>::new();
        assert_eq!(asks(json!({"signed_out":true}), 0, Value::Null), sign_in);
        let plan = json!({"signed_out":true,"account":"Codex subscription"});
        let of_plan = ["Codex subscription needs you to sign in again"];
        assert_eq!(asks(plan, 0, Value::Null), of_plan);
        // What a live check found holds as long as in the window.
        assert_eq!(asks(json!({}), 911, Value::Null), sign_in);
        assert_eq!(asks(json!({}), 910, Value::Null), none);
        // Nobody waits for an agent that is off, not allowed or in a call.
        assert_eq!(asks(json!({"off":true}), 1_000, Value::Null), none);
        let barred = json!({"blocked":"requires --allow subscription"});
        assert_eq!(asks(barred, 1_000, Value::Null), none);
        let call = json!([{"id":"a","status":"running","pool_sha256":"now","writer":"codex"}]);
        assert_eq!(asks(json!({}), 1_000, json!({"jobs":call})), none);

        let words = "The disk of studio has 4.3 GB left. Spool is making room, and new jobs wait.";
        let disk = json!({"storage":{"studio":{"status":"cleaning","words":words}}});
        assert_eq!(
            asks(json!({}), 0, disk),
            ["The disk of studio has 4.3 GB left"]
        );
    }
}
