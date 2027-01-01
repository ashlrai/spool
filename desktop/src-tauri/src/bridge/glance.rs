//! What the item in the menu bar says. It only rewords the engine's status
//! report, the same one the window shows, and keeps no state of its own.
use super::{Bridge, inbox::version};
pub mod companion;
use crate::{requests::Request, session::Workspace};
use anyhow::Result;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    sync::{LazyLock, MutexGuard},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// A little longer than the window takes, so that its reports come first.
pub const EVERY: Duration = Duration::from_secs(5);
/// The window asks more often than this, however long its reports are.
pub const SILENT: Duration = Duration::from_secs(45);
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
    pub view: View,
    /// What waits for the person, whether the engine has something new to say
    /// about it, and what the notification stands for that is on the screen.
    /// Nobody knows either before the first look.
    pub waits: Option<Vec<String>>,
    pub news: bool,
    /// When the engine was asked last whether to tell of a pool file that waits.
    pub pool_told: Option<Instant>,
    pub shown: Option<Vec<String>>,
    /// What the companion shows, and of which pool.
    pub threads: Vec<companion::Thread>,
    pub pool: Value,
    // Keep the workspace identity here. It never goes into the scene.
    source: String,
    /// Whether what is shown comes from a report on it.
    read: bool,
    status: Option<companion::Status>,
}
impl Default for Look {
    fn default() -> Self {
        Self {
            asked: Instant::now(),
            alone: false,
            view: only("No factory is open"),
            waits: None,
            news: false,
            pool_told: None,
            shown: None,
            threads: vec![],
            pool: Value::Null,
            source: String::new(),
            read: false,
            status: None,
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

/// The rule of `ofPool` in model.ts: a step of a plan, a find and a message of a team are
/// approved for one version of the pool. Any other job at work goes on after an edit.
fn of_pool(report: &Value, job: &Value) -> bool {
    let pins = ["plan", "grant_sha256", "team_sha256"];
    job["pool_sha256"] == report["pool_sha256"]
        || job["status"] == "running" && pins.iter().all(|pin| job[*pin].is_null())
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
        let (remaining, limit) = (u128::from(limit.saturating_sub(used)), u128::from(limit));
        (reading["kind"] != "observed" && limit > 0)
            .then(|| ((remaining * 10_000 + limit / 2) / limit) as u64)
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
const PAUSE: &str = "Pause new work";
/// The menu while there is no report.
fn only(line: &str) -> View {
    let (tip, rows) = (format!("Spool: {line}"), menu(row("open", line), vec![]));
    View {
        tip,
        rows,
        ..View::default()
    }
}

/// The menu for a factory whose file has a mistake, with what the engine says of it. What
/// runs there goes on, so a person can still pause it.
fn broken(ws: &Workspace, why: &str, paused: bool) -> View {
    let (file, name) = (ws.file.to_string_lossy(), ws.file.file_name());
    let name = name.unwrap_or_default().to_string_lossy();
    let why: String = why.replace(&*file, &name).chars().take(120).collect();
    let line = if paused {
        format!("Paused. {LOST}")
    } else {
        LOST.into()
    };
    let mut rows = vec![
        Row::default(),
        row("", "Needs you"),
        page("overview", why),
        Row::default(),
        row("pause", PAUSE),
    ];
    rows.truncate(if paused { 3 } else { 5 });
    View {
        waits: true,
        tip: format!("Spool: {line}. Needs you"),
        rows: menu(page("overview", line), rows),
        ..View::default()
    }
}

/// The start of a question. A menu gets as wide as its longest line.
fn brief(ask: &str) -> String {
    const MOST: usize = 60;
    if ask.chars().count() <= MOST {
        return ask.into();
    }
    let start: String = ask.chars().take(MOST).collect();
    let words = start.rsplit_once(' ').map_or(&*start, |(words, _)| words);
    format!("{words}…")
}

/// The menu for one report. `trusted` says whether the app may pause the queue and let it
/// go on, and `changed` that a new version of the pool file waits for a yes.
pub fn view(report: &Value, trusted: bool, changed: bool) -> View {
    let (queue, now) = (&report["queue"], number(&report["as_of"]));
    let other = &report["elsewhere"];
    let count = |state: &str| number(&queue["counts"][state]);
    // The oldest first. What only an earlier version of the pool allowed is only counted.
    let jobs = |states: &[&str]| {
        let mut jobs: Vec<_> = queue["jobs"].as_array().into_iter().flatten().collect();
        jobs.retain(|job| of_pool(report, job) && states.contains(&text(&job["status"])));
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

    // The engine's list, after what only the app knows. The window shows the
    // question that is chosen here.
    let inbox = report["inbox"]["entries"].as_array().into_iter().flatten();
    let inbox = inbox.map(|entry| {
        // Only the words of an agent do not name the work.
        let theirs = entry["kind"] == "question";
        let job = entry["job"].as_str().filter(|_| theirs);
        let job = job.map(|id| job_name(id) + ": ");
        let words = job.unwrap_or_default() + &brief(text(&entry["ask"]));
        row(json!({"page":"overview","ask":entry["id"]}), words)
    });
    let pool = (!trusted).then(|| page("overview", "Allow the pool file of this factory"));
    let waits: Vec<_> = pool.into_iter().chain(inbox).collect();

    let mut plans: Vec<_> = entries(&report["windows"])
        .filter_map(|(id, reading)| {
            let left = left(reading, now)?;
            let time = |key| Some(duration(reading[key].as_u64()? - now));
            let end = match (time("reset_at"), time("expires_at")) {
                // The end that its reading names only stands in.
                _ if reading["unbegun"] == true => ", has not started".into(),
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
    if trusted || changed && !paused {
        rows.extend([
            Row::default(),
            match paused {
                true => row("resume", "Allow new work"),
                false => row("pause", PAUSE),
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
        let mut view = self.looked().view.clone();
        // Before the last line, which leaves Spool.
        let turn = if self.companion() { "Hide" } else { "Show" };
        let line = row("companion", format!("{turn} the desktop companion"));
        view.rows.insert(view.rows.len() - 1, line);
        Some(view)
    }

    /// What was read last, or now if that is too long ago.
    pub(super) fn looked(&self) -> MutexGuard<'_, Look> {
        let mut look = self.look.lock().unwrap();
        if look.asked.elapsed() >= EVERY {
            look.asked = Instant::now();
            drop(look);
            let selected = self.present();
            if let Ok(Some(ws)) = &selected {
                // The answer comes through `tell`, whoever asked. Only the companion
                // shows jobs that are over.
                let now = SystemTime::now().duration_since(UNIX_EPOCH);
                let now = now.map_or(0, |now| now.as_secs());
                let on = self.companion();
                let since = if on { now - companion::KEEP } else { u64::MAX };
                let refresh = false;
                let _ = self.handle(&ws.token, Request::Snapshot { refresh, since });
            }
            // Its file has a mistake, and what runs in it goes on all the same.
            let lost = selected.as_ref().err().and_then(|_| self.unread());
            let paused = lost.as_ref().is_some_and(|ws| {
                let queue = self.engine.json(Some(&ws.file), &["queue", "status"], None);
                queue.is_ok_and(|queue| queue["paused"] == true)
            });
            look = self.look.lock().unwrap();
            look.alone = true;
            if let Err(why) = &selected {
                (look.status, look.read) = (None, false);
                look.view = only(LOST);
                if let Some(ws) = lost {
                    look.view = broken(&ws, &why.to_string(), paused);
                    look.waits = Some(vec![format!("pool-{}", version(&ws))]);
                    look.news = false;
                }
            }
        }
        look
    }

    /// Pass on what was read. The item sleeps until then.
    pub(super) fn tell(&self, report: &Result<Value>, live: bool, ws: &Workspace) {
        let mut look = self.look.lock().unwrap();
        look.status = None;
        look.read = report.is_ok() || live && look.read;
        match report {
            Ok(report) => {
                look.view = view(report, ws.access.trusted, self.waits(ws));
                // Two factories may have identical pool files and different jobs.
                if look.source != ws.token {
                    look.threads.clear();
                    look.source.clone_from(&ws.token);
                }
                if ws.access.trusted {
                    look.status = companion::status(report, look.view.running);
                }
                look.threads = companion::threads(&look, report);
                look.pool = report["pool_sha256"].clone();
                let inbox = &report["inbox"];
                let waits = inbox["entries"].as_array().into_iter().flatten();
                let ids = waits.map(|entry| text(&entry["id"]).to_owned());
                let pool = self.waits(ws).then(|| format!("pool-{}", version(ws)));
                look.waits = Some(ids.chain(pool).collect());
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
        let mut look = self.look.lock().unwrap();
        (look.status, look.read) = (None, false);
        look.view = View {
            waits: true,
            ..only(why)
        };
        drop(look);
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
        let look = self.look.lock().unwrap();
        // Only the item notices at once that the window is silent, and it can be off.
        let alone = look.alone || look.asked.elapsed() >= SILENT;
        drop(look);
        alone && self.worker.try_lock().is_ok()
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
        old["plan"] = json!("night");
        let mut called = job("community-pace", 59, json!("codex"));
        called["calling"] = json!({"workers":["local","opus"]});
        let mut routed = job("a_job", 300, Value::Null);
        routed["action"] = json!("team");
        let report = json!({
            "as_of":100_000, "pool_sha256":"now", "actions":{"team":{"writer":"agy"}},
            "queue":{"counts":{"running":6,"queued":1,"blocked":2,"paused":3,"uncertain":1,"interrupted":1}, "jobs":[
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
        let view = view(&report, true, false);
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
                "Plans",
                "mine, 0% left",
                "Grok weekly, 66.67% left, ends in 1m",
                "No current reading for 3 plans",
                "",
                "Pause new work",
                "",
                "Open Spool",
                "Quit Spool",
            ]
        );
    }

    #[test]
    fn a_limit_that_nobody_began_does_not_start_over_in_some_minutes() {
        let reading = json!({"kind":"observed","observed_remaining_bps":10_000,"reset_at":1_240});
        let mut report = json!({"as_of":1_000, "pool_sha256":"now", "queue":{},
            "windows":{"claude-short":reading}});
        let says = |report: &Value| {
            let rows = view(report, true, false).rows;
            let mut plans = rows.into_iter().filter(|row| row.text.contains("% left"));
            plans.next().unwrap().text
        };
        // An older engine does not tell.
        assert_eq!(says(&report), "Claude 5 hours, 100% left, resets in 4m");
        report["windows"]["claude-short"]["unbegun"] = json!(true);
        assert_eq!(says(&report), "Claude 5 hours, 100% left, has not started");
    }

    #[test]
    fn a_session_on_its_makers_computers_counts_like_a_job_here() {
        let away = |id: &str, status: &str, at: u64| json!({"id":id,"status":status,"updated_at":at,"writer":"claude-cloud","away":{}});
        let report = json!({"as_of":1_000, "pool_sha256":"now", "queue":{"counts":{"running":1},
            "jobs":[{"id":"a_job","status":"running","updated_at":940,"writer":"codex","pool_sha256":"now"}],
            "away":[away("improve-main-mean-1", "running", 400), away("improve-main-mean-2", "verified", 500)]}});
        let view = view(&report, true, false);
        assert_eq!((view.running, view.rows[0].text.as_str()), (2, "2 running"));
        let rows: Vec<_> = view.rows[2..5]
            .iter()
            .map(|row| row.text.as_str())
            .collect();
        assert_eq!(
            rows,
            [
                "Running",
                "improve-main-mean-1, Claude Cloud, 10m",
                "a_job, Codex, 1m",
            ]
        );
    }

    #[test]
    fn a_job_that_goes_on_after_an_edit_of_the_pool_has_its_name() {
        let job = |id: &str, more: Value| {
            let mut job = json!({"id":id,"status":"running","updated_at":940,"writer":"codex","pool_sha256":"then"});
            job.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            job
        };
        let jobs = [
            job("a_job", json!({})),
            job("a-step", json!({"plan":"night"})),
            job("find-1", json!({"grant_sha256":"a"})),
        ];
        let report =
            json!({"as_of":1_000,"pool_sha256":"now","queue":{"counts":{"running":3},"jobs":jobs}});
        let view = view(&report, true, false);
        let rows: Vec<_> = view.rows[..5].iter().map(|row| &*row.text).collect();
        assert_eq!(rows, ["3 running", "", "Running", "a_job, Codex, 1m", ""]);
    }

    #[test]
    fn it_asks_what_the_engine_asks_and_first_what_only_the_app_knows() {
        let long = "May I delete the 14 old build folders of last year, or do you still need one of them for the audit?";
        let entries = json!([
            {"id":"signin-codex-local","ask":"Sign in to Codex on this computer."},
            {"id":"held-fix","kind":"held","ask":"The check of “Fix” broke. Try again?","job":"fix"},
            {"id":"question-2","kind":"question","ask":"Which one?","job":format!("find-{}", "0123456789abcdef".repeat(4))},
            {"id":"question-1","ask":long},
        ]);
        let report = json!({"as_of":1_000, "inbox":{"entries":entries}});
        let asked = |trusted| {
            let view = view(&report, trusted, false);
            assert!(view.waits && view.tip.ends_with(". Needs you"));
            let rows = view.rows.into_iter();
            let rows = rows.skip_while(|row| row.text != "Needs you").skip(1);
            rows.take_while(|row| !row.text.is_empty())
                .collect::<Vec<_>>()
        };
        let rows = asked(true);
        let words: Vec<_> = rows.iter().map(|row| row.text.as_str()).collect();
        let expected = [
            "Sign in to Codex on this computer.",
            "The check of “Fix” broke. Try again?",
            "Repair 01234567: Which one?",
            "May I delete the 14 old build folders of last year, or do…",
        ];
        assert_eq!(words, expected);
        // The window opens that one, and not only its page.
        assert_eq!(rows[1].id, r#"{"ask":"held-fix","page":"overview"}"#);
        let all = asked(false);
        assert_eq!(all[0].text, "Allow the pool file of this factory");
        assert_eq!(all[1..], rows);
        assert!(!view(&json!({"as_of":1_000}), true, false).waits);
        // A changed pool file keeps nobody from a pause, but from more.
        let turns = |trusted, waits, paused| {
            let view = view(&json!({"queue":{"paused":paused}}), trusted, waits);
            let mut rows = view.rows.into_iter().map(|row| row.id);
            rows.find(|id| ["pause", "resume"].contains(&&**id))
        };
        assert_eq!(turns(false, true, false).as_deref(), Some("pause"));
        assert_eq!(turns(false, true, true), None);
        assert_eq!(turns(false, false, false), None);
        assert_eq!(turns(true, false, true).as_deref(), Some("resume"));
    }
}
