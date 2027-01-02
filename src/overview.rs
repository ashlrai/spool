//! One operator view. Probe first, then take a single capacity snapshot for
//! the queue, workers, coupled actions and next-hour estimates.
use crate::{
    Permissions, again,
    engine::compact_input_size,
    flow::places,
    health, holdings, inbox, integrations, meter,
    models::{name, pick},
    pace, queue, report, show, sign_ins,
    spec::{Map, Pool, left_of_limit},
    still,
    store::{Ledger, now},
    teammates, upkeep,
};
use anyhow::Result;
use serde_json::{Value, json};
use std::path::Path;

#[derive(clap::Args)]
pub struct Options {
    /// Return only this run's existing JSON receipt.
    #[arg(conflicts_with_all = ["table", "refresh", "live", "all_in", "allow", "jobs"])]
    pub id: Option<String>,
    /// Include the queue's job receipts in the same JSON snapshot.
    #[arg(long, conflicts_with = "table")]
    pub jobs: bool,
    /// Of the jobs that are over, include only those that changed at this Unix time or later.
    #[arg(long, requires = "jobs", value_name = "SECONDS", default_value_t = 0)]
    pub since: u64,
    /// Also those that are over and that somebody may have to look at.
    #[arg(skip)]
    asking: bool,
    /// Also those of this pool that ended last, as many as a phone lists.
    #[arg(skip)]
    last: bool,
    /// Show a compact operator view instead of JSON.
    #[arg(long)]
    pub table: bool,
    /// Read configured usage collectors before reporting.
    #[arg(long)]
    refresh: bool,
    #[command(flatten)]
    permissions: Permissions,
}

impl Options {
    pub fn online(&self) -> bool {
        self.refresh || self.permissions.live
    }
}

fn count(queue: &Value, key: &str) -> u64 {
    queue["counts"][key].as_u64().unwrap_or(0)
}

/// Of the jobs that are held, those that a person has to settle, and those that go on
/// by themselves or that somebody else takes care of.
fn held(queue: &Value) -> (u64, u64) {
    let all = count(queue, "held");
    let yours = queue["to_settle"].as_u64().unwrap_or(all).min(all);
    (yours, all - yours)
}

// Keep actions advisory. No bulk retry or settlement can be inferred from
// aggregate counts, and a supervisor never starts from the status command.
fn guidance(
    q: &Value,
    routes: usize,
    pending: usize,
    failed: bool,
    checked: bool,
) -> (&'static str, &'static str) {
    // These go on by themselves, after a broken-off call once its agent has ended.
    let waits = ["paused", "uncertain", "interrupted"].map(|state| count(q, state));
    let (yours, others) = held(q);
    let waits = waits.iter().sum::<u64>() + others;
    if q["unreadable"] != 0 || yours > 0 {
        (
            "review",
            "Something waits for you. See what with spool inbox.",
        )
    } else if q["stopping"] == true {
        ("stopping", "The consumer is draining its current claims.")
    } else if pending > 0 && q["consumer_active"] == false {
        (
            "reservations",
            "An agent may still work on a call that broke off. spool queue status shows until when.",
        )
    } else if q["paused"] == true {
        (
            "paused",
            "Admissions are paused. Use spool queue resume when ready.",
        )
    } else if q["hold"]["until"].as_u64().is_some() {
        (
            "holding",
            "New jobs wait while a program is updated. spool queue status says until when.",
        )
    } else if q["other_pool_pending"] != 0 {
        (
            "pool_changed",
            "Inspect work bound to a different pool with spool queue status.",
        )
    } else if count(q, "running") > 0 {
        ("working", "Follow active jobs with spool queue status.")
    } else if q["kept"]["waits"].is_string() && q["consumer_active"] == false {
        (
            "other_computer",
            "Another computer works on this queue now. See why with spool service status.",
        )
    } else if q["kept"].is_object() && q["consumer_active"] == false {
        (
            "between_shifts",
            "The next shift starts by itself. See when with spool service status.",
        )
    } else if count(q, "queued") + waits + q["ready_plans"].as_u64().unwrap_or(0) > 0
        && q["consumer_active"] == false
    {
        (
            "start_consumer",
            "Review the queue and start spool queue work with the intended permissions.",
        )
    } else if count(q, "blocked") + waits > 0 {
        (
            "waiting",
            "Inspect waiting jobs with spool queue status and check their allowed workers.",
        )
    } else if checked && (failed || routes == 0) {
        // Never send the reader back to the command that just ran.
        (
            "check_capacity",
            "Access and usage were just checked. Fix the reasons shown for blocked workers and usage windows, then check again.",
        )
    } else if failed || routes == 0 {
        (
            "check_capacity",
            "Check worker access and usage readings with spool status --all-in --refresh.",
        )
    } else if q["consumer_active"] == true {
        ("listening", "The queue is listening for new work.")
    } else {
        (
            "idle",
            "Nothing is waiting. Add a job with spool queue add or spool queue repair.",
        )
    }
}

/// Whether no allowed route has room for this job. One that Spool split still says so,
/// but goes on as smaller jobs.
fn too_large(state: &Path, job: &Value) -> bool {
    let split = |id| state.join("queue/jobs").join(id).join("split.json");
    job["status"] == "blocked"
        && job["reason"] == "no_eligible_route"
        && job["why"].as_str().and_then(compact_input_size).is_some()
        && !job["id"].as_str().is_some_and(|id| split(id).is_file())
}

/// How much of the time of all places was idle while the queue ran in the last day, and
/// what took most of that. The same numbers as in `spool analytics`.
fn idle(state: &Path) -> Value {
    // A damaged record must not hide the status.
    let report = places::report(state).unwrap_or_default();
    let Some(whole) = report["ms"].as_u64() else {
        return json!({"says":"no record of the last day"});
    };
    let of = report["of"].as_str().unwrap_or_default();
    let rows = report["places"].as_array().into_iter().flatten();
    let rows: Vec<_> = rows.filter(|row| row["does"] != places::WORKS).collect();
    let ms = rows
        .iter()
        .filter_map(|row| row["ms"].as_u64())
        .sum::<u64>();
    // What took most of it is the first.
    let Some(most) = rows.first() else {
        return json!({"ms":0,"share_bps":0,"says":format!("none in {of}")});
    };
    let share = ms * 10_000 / whole;
    let says = format!(
        "{}% of {of}. Most of it, {}%: {}",
        share / 100,
        most["share_bps"].as_u64().unwrap_or(0) / 100,
        most["what"].as_str().unwrap_or_default()
    );
    json!({"ms":ms,"share_bps":share,"most":most,"says":says})
}

pub fn cached(pool: &Pool, state: &Path, permissions: &Permissions) -> Result<Value> {
    run(
        pool,
        state,
        Options {
            jobs: false,
            permissions: Permissions {
                all_in: permissions.all_in,
                allow: permissions.allow.clone(),
                live: false,
            },
            ..Options::offline()
        },
    )
}

impl Options {
    /// Saved readings and the job list. Contacts nothing.
    pub(crate) fn offline() -> Self {
        Self {
            id: None,
            jobs: true,
            since: 0,
            asking: false,
            last: false,
            table: false,
            refresh: false,
            permissions: Permissions::default(),
        }
    }

    /// The same with only the jobs that can wait for a person. How long the history is
    /// makes no difference then.
    pub(crate) fn waiting() -> Self {
        Self {
            since: u64::MAX,
            asking: true,
            ..Self::offline()
        }
    }

    /// The same with only the jobs that a phone lists.
    pub(crate) fn phone() -> Self {
        Self {
            since: u64::MAX,
            last: true,
            ..Self::offline()
        }
    }
}

pub fn run(pool: &Pool, state: &Path, opts: Options) -> Result<Value> {
    let p = &opts.permissions;
    // A worker turned off, or in a group with no free slots or remaining
    // units, stays blocked whatever its probe would say. So does one with an
    // exhausted window, unless the collectors are about to read it again.
    let (off, usage) = if p.live {
        let ledger = Ledger::load(state)?;
        let usage = meter::snapshot(pool, &ledger, now(), Default::default())?;
        (ledger.off, usage)
    } else {
        Default::default()
    };
    let probes = health::inspect(
        pool,
        state,
        p,
        pool.resources.keys().filter(|key| {
            let r = &pool.resources[*key];
            let g = &pool.groups[&r.group];
            let group = &usage["groups"][&r.group];
            let mut windows = g.windows.iter().chain(&r.windows);
            !off.contains(*key)
                && group["remaining"]
                    .as_u64()
                    .is_some_and(|left| left >= r.units as u64)
                && group["active"].as_u64() < group["places"].as_u64()
                && (opts.refresh
                    || windows.all(|id| {
                        let window = &usage["windows"][id];
                        window["observed_remaining_bps"] != 0
                            && window["doubt"].is_null()
                            && window["recovery"]["state"] != "pending"
                    }))
        }),
    );
    let collectors = meter::collect_usage(pool, state, opts.refresh, &[])?;
    if opts.refresh {
        // What went wrong there is said with each of them.
        let _ = teammates::look(pool, state);
    }
    let ledger = Ledger::load(state)?;
    let at = now();
    let mut usage = meter::snapshot(pool, &ledger, at, collectors)?;
    crate::leftover::add_report(pool, state, &mut usage);
    let doctor = health::diagnose(pool, p, &probes, &ledger, at)?;
    let (queue, asking) = queue::activity(
        state,
        &ledger,
        usage["pool_sha256"].as_str().unwrap(),
        opts.jobs.then_some(opts.since),
        opts.last,
    )?;
    let mut workers = Map::new();
    let mut available = Map::new();
    let mut disabled = Map::new();
    let signed_out = sign_ins::needed(pool, &ledger);
    let team = teammates::view(pool, state, at);
    let mut accounts = holdings::list(
        pool,
        &ledger,
        &usage,
        &signed_out,
        &doctor["resources"],
        &crate::vault::has,
        &team,
    );
    crate::cost::add(pool, state, at, &mut accounts);
    pick::offer(pool, &ledger, &mut accounts);
    let mut uses = name::fleet(pool, &ledger);
    // A model on a computer of one's own has none.
    let account = |group: &String| {
        let own = |a: &&Value| matches!(a["kind"].as_str(), Some("Local model" | "Computer"));
        let mut all = accounts.as_array().into_iter().flatten();
        let of = |a: &&Value| {
            a["groups"]
                .as_array()
                .is_some_and(|g| g.contains(&json!(group)))
        };
        all.find(of).filter(|a| !own(a)).map(|a| a["name"].clone())
    };
    for (key, r) in &pool.resources {
        let g = &pool.groups[&r.group];
        let (kind, provider) = integrations::adapter(r, &g.billing);
        // A program that Spool does not know may have no model at all.
        let thinks = provider.is_some() && r.target.is_none();
        let uses = uses.remove(key).filter(|u| thinks || !u["model"].is_null());
        let tool = r.tool();
        let model = r.argument(|a| a == "--model");
        let mut seen = std::collections::BTreeSet::new();
        let windows: Vec<_> = g
            .windows
            .iter()
            .chain(&r.windows)
            .filter(|id| usage["windows"][*id]["absent"] != true && seen.insert(*id))
            .collect();
        if r.disabled {
            disabled.insert(
                key.clone(),
                json!({"group":r.group,"billing":g.billing,"windows":windows,"remote":r.host.is_some(),
                    "peer":r.host,"kind":kind,"provider":provider,"tool":tool,"model":model,"uses":uses,
                    "account":account(&r.group)}),
            );
            continue;
        }
        let row = &doctor["resources"][key];
        let state = if row["blocked"].is_string() {
            "blocked"
        } else {
            available.insert(key.clone(), pace::writer(pool, &ledger, at, key));
            if p.live { "ready" } else { "eligible" }
        };
        workers.insert(
            key.clone(),
            json!({
                "group":r.group,"billing":row["billing"],"state":state,"blocked":row["blocked"],"leader_blocked":row["leader_blocked"],
                "observation":row["observation"],"funding":row["funding"],"windows":windows,"remote":r.host.is_some(),
                "peer":r.host,"target":r.target,"capabilities":r.capabilities,"slot_limit":crate::extra::places(&ledger, pool, &r.group, at),
                "probe":r.probe,"context_bytes":r.input_limit(),"units":r.units,
                "kind":kind,"provider":provider,"tool":tool,"model":model,"uses":uses,
                "account":account(&r.group),
                "off":ledger.off.contains(key),"signed_out":signed_out.contains(key),
                "sign_in":sign_ins::own(pool, key)
            }),
        );
    }

    // A reader and writer can fit separately and still overdraw a shared
    // grant. Re-run the same two-stage capacity check before listing a route.
    let mut actions = Map::new();
    for (name, a) in &pool.actions {
        if !a
            .readers
            .iter()
            .chain([&a.writer])
            .all(|k| available.contains_key(k))
        {
            continue;
        }
        let mut trial = ledger.clone();
        if trial.stage_at(pool, &a.readers, at).is_ok()
            && trial
                .stage_at(pool, std::slice::from_ref(&a.writer), at)
                .is_ok()
        {
            actions.insert(name.clone(), pace::action(pool, &ledger, at, a));
        }
    }
    let mix = pace::available_mix(pool, &usage, &available, at);
    // Who looks at limits has nothing from one that the plan does not have.
    if let Some(windows) = usage["windows"].as_object_mut() {
        windows.retain(|_, row| row["absent"] != true);
    }
    let routes = actions.len();
    let mut snapshot = json!({
        "version":1,"as_of":at,"pool_sha256":usage["pool_sha256"],"status":usage["status"],
        "live":p.live,"all_in":p.all_in,"refreshed":opts.refresh,"dispatched":false,
        "collectors":usage["collectors"],"accounts":accounts,"may_use":ledger.for_all(at),"leftovers":crate::contribute::told(pool, state),
        "windows":usage["windows"],"groups":usage["groups"],
        "leftover":usage["leftover"],
        "pending_reservations":ledger.pending.len(),"workers":workers,"disabled_workers":disabled,
        "actions":pool.actions,"eligible_actions":actions,"mix":mix,
        "updates":upkeep::tools::waiting(state, pool),"teammates":team,
        "again":again::today(state),
        "idle":idle(state),
        "idle_why":places::told(pool, state, &ledger, p).unwrap_or_default(),
    });
    if let Some(failed) = usage.get("failed") {
        snapshot["failed"] = failed.clone();
    }
    if Ledger::newer(state) {
        snapshot["newer"] = json!(true);
    }
    if let Some(still) = still::told(state) {
        snapshot["still"] = still;
    }
    snapshot["queue"] = queue;
    // The inbox also needs jobs that nobody asked for here.
    let jobs = snapshot["queue"]["jobs"].as_array_mut().expect("jobs");
    let listed = jobs.len();
    jobs.extend(asking);
    let large = jobs.iter().filter(|job| too_large(state, job)).count();
    snapshot["queue"]["too_large"] = json!(large);
    snapshot["inbox"] = inbox::list(pool, state, &snapshot);
    let queue = &snapshot["queue"];
    let entries = snapshot["inbox"]["entries"]
        .as_array()
        .into_iter()
        .flatten();
    let asks: Vec<_> = entries.map(|entry| &entry["job"]).collect();
    let jobs = queue["jobs"].as_array().into_iter().flatten();
    let held = jobs.filter(|job| job["status"] == "held" && asks.contains(&&job["id"]));
    snapshot["queue"]["to_settle"] = json!(held.count());
    let (next, message) = guidance(
        &snapshot["queue"],
        routes,
        ledger.pending.len(),
        usage["status"] == "blocked",
        p.all_in && opts.refresh,
    );
    // Then nothing can work, and none of the other steps helps.
    let moved = crate::kit::all_stay(pool).err().map(|why| why.to_string());
    let message = moved.as_deref().unwrap_or(message);
    let next = moved.as_ref().map_or(next, |_| "moved");
    snapshot["next"] = json!(next);
    let passed = queue::passed(&snapshot["queue"]["jobs"], &snapshot["queue"]["counts"]);
    let passed = passed.filter(|_| matches!(next, "idle" | "listening" | "check_capacity"));
    snapshot["message"] = json!(match passed {
        Some(patch) => format!("{message} See the change that passed last with {patch}."),
        None => message.to_owned(),
    });
    let jobs = &mut snapshot["queue"]["jobs"];
    if opts.jobs {
        if !opts.asking {
            jobs.as_array_mut().expect("jobs").truncate(listed);
        }
    } else {
        drop(jobs.take());
        show::trim(&mut snapshot);
    }
    Ok(snapshot)
}

/// How many jobs are in which state, in words for people.
pub fn jobs(q: &Value) -> [(u64, &'static str); 6] {
    let waits = ["blocked", "paused", "uncertain", "interrupted"].map(|state| count(q, state));
    let (yours, others) = held(q);
    [
        (count(q, "running"), "running"),
        (count(q, "queued"), "queued"),
        (waits.iter().sum::<u64>() + others, "waiting"),
        (yours + q["unreadable"].as_u64().unwrap_or(0), "to inspect"),
        (count(q, "verified"), "verified"),
        (count(q, "failed"), "failed"),
    ]
}

/// These side by side behind a name. What has no room left goes on below the first.
fn in_a_row(name: &str, parts: &[String], width: usize) -> String {
    let start = name.len().max(11) + 2;
    let mut out = show::fill(name, start);
    let mut used = start;
    for (n, part) in parts.iter().enumerate() {
        let long = show::seen(part);
        if n > 0 && used + 3 + long > width {
            out += &format!("\n{}", " ".repeat(start));
            used = start;
        } else if n > 0 {
            out += "   ";
            used += 3;
        }
        out += part;
        used += long;
    }
    out
}

pub fn table(data: &Value) -> String {
    let q = &data["queue"];
    let at = data["as_of"].as_u64().unwrap();
    let workers = data["workers"].as_object().unwrap();
    let routes = data["eligible_actions"].as_object().unwrap().len();
    let mode = if data["live"] == true {
        "live probes"
    } else {
        "no probes"
    };
    let active = if q["consumer_active"] == true {
        "active"
    } else {
        "stopped"
    };
    let mut out = still::lines(data);
    let width = show::width();
    let row = |name: &str, parts: &[String]| in_a_row(name, parts, width);
    out += &format!(
        "Spool  ·  {}  ·  consumer {active}  ·  {mode}\n{}\n\n{}",
        data["next"].as_str().unwrap().replace('_', " "),
        data["message"].as_str().unwrap(),
        row(
            "This pool",
            &jobs(q).map(|(count, state)| format!("{count} {state}"))
        ),
    );
    if let Some(n) = q["too_large"].as_u64().filter(|n| *n > 0) {
        let wait = if n == 1 { "waits" } else { "wait" };
        out += &format!("\nToo large    {n} {wait}, since no allowed route has room");
    }
    match data["inbox"]["entries"].as_array().map_or(0, Vec::len) {
        0 => {}
        1 => out += "\nInbox        1 waits for you, see spool inbox",
        n => out += &format!("\nInbox        {n} wait for you, see spool inbox"),
    }
    if data["newer"] == true {
        out +=
            "\nRecords      written by a newer Spool. What this one does not know stays as it is";
    }
    if let Some(n) = data["again"].as_u64().filter(|n| *n > 0) {
        out += &format!("\nStarted again  {n} today");
    }
    if let Some(says) = data["idle"]["says"].as_str() {
        out += &format!(
            "\n{}",
            show::wrap(&format!("Idle places  {says}")).trim_end()
        );
    }
    if q["all_counts"] != q["counts"] {
        let all = &q["all_counts"];
        let all = ["verified", "failed", "abandoned"]
            .map(|state| format!("{} {state}", all[state].as_u64().unwrap_or(0)));
        out += &format!("\n{}", row("All revisions", &all));
    }
    if let Some(t) = q["last_verified_at"].as_u64() {
        out += &format!(
            "\nLast verified in this pool {}",
            if at <= t {
                "just now".into()
            } else {
                format!("{} ago", report::countdown(at - t))
            }
        );
    }
    if !data["windows"].as_object().unwrap().is_empty() {
        out += &format!("\n\n{}", report::table(data));
    }
    if let Some(mates) = data["teammates"].as_object() {
        for (name, row) in mates {
            let issue = row["assignment"]
                .as_u64()
                .map(|n| format!("#{n}"))
                .unwrap_or_else(|| "-".into());
            let answer = row["answer"]
                .as_str()
                .or(row["reply"].as_str())
                .unwrap_or("-");
            out += &format!("\nTeammate {name}  {issue}  {answer}");
        }
    }
    let width = workers.keys().map(String::len).fold(12, usize::max);
    let mut rows: Vec<_> = workers.iter().collect();
    rows.sort_by_key(|(key, row)| {
        (
            row["blocked"].is_string(),
            row["funding"]["spend_by"].as_u64().unwrap_or(u64::MAX),
            *key,
        )
    });
    if !rows.is_empty() {
        out += &format!(
            "\n\n{:width$}  {:>9}  {:>6}  {:>9}  {:>10}  State",
            "Worker", "Funded", "Free", "Next hour", "Spend by"
        );
    }
    for (key, row) in rows {
        let cap = &row["funding"];
        let blocked = row["blocked"].as_str();
        let status = blocked.unwrap_or_else(|| row["state"].as_str().unwrap());
        let due = cap["spend_by"].as_u64().map_or_else(
            || "-".into(),
            |end| report::countdown(end.saturating_sub(at)),
        );
        let target = data["mix"]["calls"][key]
            .as_u64()
            .map_or_else(|| "-".into(), |n| n.to_string());
        let calls = cap["funded"].as_u64().and_then(left_of_limit);
        let calls = calls.map_or_else(|| "no limit".into(), |n| n.to_string());
        let free = cap["free_slots"].as_u64().unwrap();
        out += &format!("\n{key:width$}  {calls:>9}  {free:>6}  {target:>9}  {due:>10}  {status}");
    }
    let routes = crate::trace::many(routes as u64, "eligible route");
    out + &format!("\n\n{routes} before mission checks. Funded calls can overlap.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_of_counts_goes_on_below_itself_in_a_narrow_window() {
        let parts = ["0 running", "2 waiting", "3 verified"].map(str::to_owned);
        let wide = "This pool    0 running   2 waiting   3 verified";
        assert_eq!(in_a_row("This pool", &parts, wide.len()), wide);
        assert_eq!(
            in_a_row("This pool", &parts, wide.len() - 1),
            "This pool    0 running   2 waiting\n             3 verified"
        );
    }
}
