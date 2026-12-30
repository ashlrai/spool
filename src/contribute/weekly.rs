//! A yes that lasts: what a plan would lose goes to a list of projects, week after week,
//! until the person takes it back. What came of it is kept here and asked of GitHub.
//! `spool service` starts a pass again and again, so one that finds nothing to do ends.
use super::{
    DAY, GitHub, Helpers, OPEN_PR_LIMIT, Options, SPOOL, STOPPED, consent, helpers, keep_tried,
    tried, turn, visit,
};
use crate::{
    holdings::{self, called},
    leftover,
    queue::{self, Queue},
    service,
    spec::{self, Map, Pool},
    store::{Ledger, now, save},
    transport,
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    path::Path,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

const YES: &str = "leftovers.json";
const DONE: &str = "contributions.json";
/// What `spool service` calls it.
const NAME: &str = "contribute";
/// After so many seconds the next round begins, with the pool as it is then.
const ROUND: &str = "3600";
const WEEK: u64 = 7 * DAY;
/// So many of them are kept, the newest.
const KEPT: usize = 500;
pub(super) const DISCORD: &str = "https://discord.gg/rtBcPuDJxG";

/// What the person said yes to. Nothing beyond it happens, also if the pool gets another
/// account later.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Yes {
    version: u8,
    /// The first that offers a job gets it.
    projects: Vec<String>,
    label: String,
    accounts: Vec<String>,
    /// So many percent of each of these accounts in a week.
    most: u8,
    /// So many open requests in one project.
    open: usize,
    no_numbers: bool,
    check: Vec<String>,
    since: u64,
}

/// One job that an agent did for a project, or tried to.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Done {
    pub at: u64,
    pub repo: String,
    pub issue: u64,
    pub title: String,
    pub account: String,
    pub agent: String,
    pub model: String,
    /// How much less was left of the plan afterwards, in percent. What else used it
    /// meanwhile is in there too, so it is never too little.
    pub percent: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Why nothing was sent, or `open`, `landed` or `closed`.
    pub state: String,
    /// For the first one that landed there: how many people had one, its author included.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<usize>,
}

fn load<T: serde::de::DeserializeOwned>(state: &Path, name: &str) -> Result<Option<T>> {
    let path = state.join(name);
    path.try_exists()?.then(|| spec::read(&path)).transpose()
}

pub(super) fn on(state: &Path) -> bool {
    matches!(load::<Yes>(state, YES), Ok(Some(_)))
}

pub(super) fn note(state: &Path, done: Done) -> Result<()> {
    let _turn = turn(state)?;
    let mut all: Vec<Done> = load(state, DONE)?.unwrap_or_default();
    all.push(done);
    all.drain(..all.len().saturating_sub(KEPT));
    save(&state.join(DONE), &all)
}

/// Percent left of the longest limit of an account, which is its plan.
pub(super) fn left(pool: &Pool, state: &Path, account: &str) -> Option<f64> {
    let windows = pool.groups[account].windows.iter();
    let id = windows.max_by_key(|id| holdings::length(pool, id))?;
    let left = Ledger::load(state).ok()?.usage.remaining(pool, id, now());
    Some(100.0 * left.ok()? as f64 / pool.windows[id].limit() as f64)
}

/// What the last seven days took of each account.
fn took(all: &[Done], at: u64) -> Map<f64> {
    let mut took = Map::new();
    for done in all.iter().filter(|done| done.at + WEEK > at) {
        *took.entry(done.account.clone()).or_default() += done.percent.unwrap_or(0.0);
    }
    took
}

/// Whether an account has given less in the last seven days than its person allows.
pub(super) fn within(state: &Path, account: &str, most: u8) -> bool {
    let all: Result<Option<Vec<Done>>> = load(state, DONE);
    // If nobody knows, it could have given all of it.
    all.is_ok_and(|all| {
        let took = took(&all.unwrap_or_default(), now());
        took.get(account).copied().unwrap_or(0.0) < most.into()
    })
}

/// Take the yes and begin.
pub(super) fn start(
    options: &Options,
    pool: &Pool,
    state: &Path,
    keep: impl FnOnce(service::Action) -> Result<Value>,
) -> Result<Value> {
    let helpers = helpers(pool, options)?;
    let folder = tempfile::tempdir()?;
    let login = GitHub::new(folder.path(), &options.repos[0]).login()?;
    if !consent(options, &login, pool, &helpers)? {
        return Ok(cancelled());
    }
    let accounts = helpers.iter().map(|id| pool.resources[*id].group.clone());
    let yes = Yes {
        version: 1,
        projects: options.repos.clone(),
        label: options.label.clone(),
        accounts: accounts.collect::<BTreeSet<_>>().into_iter().collect(),
        most: options.most,
        open: options.max_open_prs,
        no_numbers: options.no_numbers,
        check: options.check.clone(),
        since: now(),
    };
    fs::create_dir_all(state)?;
    save(&state.join(YES), &yes)?;
    let command = ["contribute", "--for-seconds", ROUND].map(String::from);
    let begun = keep(service::Action::Start {
        name: Some(NAME.into()),
        command: command.to_vec(),
    });
    if let Err(error) = begun {
        // Nothing keeps it going, so it must not look as if something did.
        _ = fs::remove_file(state.join(YES));
        return Err(error);
    }
    results(pool, state, false)
}

/// Take the yes back. A job at work ends without sending anything.
pub(super) fn stop(
    state: &Path,
    keep: impl FnOnce(service::Action) -> Result<Value>,
) -> Result<Value> {
    let was = on(state);
    match fs::remove_file(state.join(YES)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    if service::knows(state, NAME) {
        keep(service::Action::Stop {
            name: Some(NAME.into()),
        })?;
    }
    let why = if was {
        "Stopped. Nothing of your plans goes to other projects any more. What is open on GitHub stays there."
    } else {
        "It was not on."
    };
    Ok(json!({"version":1,"status":"stopped","why":why,"summary":why}))
}

/// One round over all projects, for as long as something would be lost.
pub(super) fn pass(pool: &Pool, state: &Path, seconds: u64) -> Result<Value> {
    let end = Instant::now() + Duration::from_secs(seconds);
    let over = || {
        Instant::now() >= end
            || queue::ENDED.load(Ordering::Acquire) > 0
            || transport::interrupted()
    };
    let mut last = json!({"version":1,"status":"stopped","why":"Nobody has said yes to this, or it was taken back."});
    refresh(state);
    let Some(Yes { projects, .. }) = load(state, YES)? else {
        return Ok(last);
    };
    let folder = tempfile::tempdir()?;
    let login = GitHub::new(folder.path(), &projects[0]).login()?;
    let (mut failed, mut who) = (None, Helpers::new(vec![]));
    for project in projects {
        let key = project.to_ascii_lowercase();
        if tried(state)?
            .get(&key)
            .is_some_and(|text| rest(text).0 > now())
        {
            continue;
        }
        while !over() {
            // It can change at any time, and what holds now counts.
            let Some(yes) = load::<Yes>(state, YES)? else {
                return Ok(last);
            };
            // An account that has gone from the pool since then gives nothing.
            let mut accounts = yes.accounts;
            accounts.retain(|id| pool.groups.contains_key(id));
            if accounts.is_empty() {
                return Ok(
                    json!({"version":1,"status":"no_account","why":"None of the accounts that you named is in this pool any more."}),
                );
            }
            if Queue::new(state).at_work()? {
                return Ok(
                    json!({"version":1,"status":"waits","why":"Jobs of your own come first."}),
                );
            }
            let options = Options {
                repos: vec![project.clone()],
                label: yes.label,
                limit: 1,
                max_open_prs: yes.open,
                accounts,
                most: yes.most,
                no_numbers: yes.no_numbers,
                check: yes.check,
                standing: true,
                ..Options::default()
            };
            // Who took no call for one project takes none for the next one either.
            who.all = helpers(pool, &options)?;
            match visit(&options, (&project, &login), 1, pool, state, &mut who) {
                // Another job can be there only if this one was done, or tried.
                Ok(out) if out["attempted"] == 0 => {
                    // To copy it and to run its check costs time, and little changes in an hour.
                    let (rest, why) = match out["status"].as_str() {
                        Some("limit_reached" | STOPPED) => (0, None),
                        Some("no_jobs" | OPEN_PR_LIMIT) => (3600, None),
                        _ => (DAY, out["why"].as_str()),
                    };
                    let mut text = (now() + rest).to_string();
                    text.extend(why.iter().flat_map(|why| [" ", why]));
                    keep_tried(state, &key, Some(text))?;
                    last = out;
                    break;
                }
                Ok(out) => last = out,
                // The next project can do without this one.
                Err(error) => {
                    failed = failed.or(Some(error.context(project.clone())));
                    break;
                }
            }
        }
    }
    failed.map_or(Ok(last), Err)
}

/// Until when a project rests, and why, if that is no matter of an hour.
fn rest(text: &str) -> (u64, Option<&str>) {
    let (until, why) = match text.split_once(' ') {
        Some((until, why)) => (until, Some(why)),
        None => (text, None),
    };
    (until.parse().unwrap_or(0), why)
}

/// Ask GitHub what became of the requests that were open. What it does not say now, it
/// says the next time. That takes a moment, and a job can end meanwhile.
fn refresh(state: &Path) {
    let Ok(Some(mut all)) = load::<Vec<Done>>(state, DONE) else {
        return;
    };
    let mut news = Map::new();
    for at in 0..all.len() {
        if all[at].state != "open" {
            continue;
        }
        let (Some(url), Some(now)) = (all[at].url.clone(), whereabouts(&all[at])) else {
            continue;
        };
        if now == "landed" {
            let first = !all.iter().any(|d| d.repo == all[at].repo && d.state == now);
            let url = all[at].url.as_deref().filter(|_| first);
            all[at].place = url.and_then(|url| place(&all[at].repo, url));
        }
        if now != all[at].state {
            all[at].state = now.into();
            news.insert(url, all[at].clone());
        }
    }
    if news.is_empty() {
        return;
    }
    let keep = || -> Result<()> {
        let _turn = turn(state)?;
        let mut all: Vec<Done> = load(state, DONE)?.unwrap_or_default();
        for done in &mut all {
            if let Some(new) = done.url.as_ref().and_then(|url| news.get(url)) {
                *done = new.clone();
            }
        }
        save(&state.join(DONE), &all)
    };
    _ = keep();
}

fn whereabouts(done: &Done) -> Option<&'static str> {
    #[derive(Deserialize)]
    struct Seen {
        state: String,
    }
    let folder = tempfile::tempdir().ok()?;
    let gh = GitHub::new(folder.path(), &done.repo);
    let args = ["pr", "view", done.url.as_ref()?, "--json", "state"];
    let seen: Seen = gh.json(&args, "GitHub did not answer").ok()?;
    Some(match &*seen.state {
        "MERGED" => "landed",
        "CLOSED" => "closed",
        _ => "open",
    })
}

/// Which person in a row the author of this request is whose change landed there. Nothing if
/// it was not their first one. GitHub shows that to everybody.
pub(super) fn place(repo: &str, url: &str) -> Option<usize> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Row {
        author: Option<Who>,
        url: String,
        merged_at: String,
    }
    #[derive(Deserialize)]
    struct Who {
        login: String,
        #[serde(default)]
        is_bot: bool,
    }
    let folder = tempfile::tempdir().ok()?;
    let gh = GitHub::new(folder.path(), repo);
    let args = [
        "pr",
        "list",
        "--repo",
        repo,
        "--state",
        "merged",
        "--limit",
        "5000",
        "--json",
        "author,url,mergedAt",
    ];
    let rows: Vec<Row> = gh.json(&args, "GitHub did not answer").ok()?;
    let own = rows.iter().find(|row| row.url.eq_ignore_ascii_case(url))?;
    let login = |row: &Row| {
        let who = row.author.as_ref().filter(|who| !who.is_bot);
        who.map(|who| who.login.clone())
    };
    let me = login(own)?;
    // GitHub writes each time in the same way, so the text has the order of the times.
    let before = rows.iter().filter(|row| row.merged_at < own.merged_at);
    let before: BTreeSet<_> = before.filter_map(login).collect();
    (!before.contains(&me)).then(|| before.len() + 1)
}

pub(super) fn nth(n: usize) -> String {
    let end = match (n % 10, n % 100) {
        (1, 1 | 21..) => "st",
        (2, 2 | 22..) => "nd",
        (3, 3 | 23..) => "rd",
        _ => "th",
    };
    format!("{n}{end}")
}

/// What somebody hears whose first change landed.
fn welcome(done: &Done) -> Option<String> {
    let place = done.place?;
    let mut text = format!(
        "Your first change is in {}: {}. You are the {} person whose change landed there. Thank you!",
        done.repo,
        done.title,
        nth(place)
    );
    if done.repo.eq_ignore_ascii_case(SPOOL) {
        text += &format!(" Come and meet the others: {DISCORD}");
    }
    Some(text)
}

/// What is on and what came of it, from what this computer knows. None if it was never used.
pub(crate) fn told(pool: &Pool, state: &Path) -> Option<Value> {
    let yes: Option<Yes> = load(state, YES).ok()?;
    let all: Vec<Done> = load(state, DONE).ok()?.unwrap_or_default();
    if yes.is_none() && all.is_empty() {
        return None;
    }
    let count = |what: &str| all.iter().filter(|done| done.state == what).count();
    let mut took = took(&all, now());
    took.retain(|id, _| pool.groups.contains_key(id));
    let first = all.iter().rev().find_map(welcome);
    Some(json!({
        "yes":yes, "runs":service::keeps(state, NAME), "welcome":first,
        "landed":count("landed"), "open":count("open"), "tried":all.len(), "took":took,
        "latest":all.iter().rev().take(20).collect::<Vec<_>>(),
    }))
}

/// The same for a person.
pub(super) fn results(pool: &Pool, state: &Path, ask: bool) -> Result<Value> {
    if ask {
        refresh(state);
    }
    let Some(mut told) = told(pool, state) else {
        return Ok(
            json!({"version":1,"summary":"Nothing of your plans went to another project yet. To begin: spool contribute --weekly"}),
        );
    };
    let mut lines = vec![];
    if let Some(yes) = load::<Yes>(state, YES)? {
        lines.push(format!(
            "What your plans would lose goes to {}, at most {}% of each in a week.",
            yes.projects.join(", then "),
            yes.most
        ));
        if !service::keeps(state, NAME) {
            lines
                .push("Nothing keeps it going now. Say it again: spool contribute --weekly".into());
        }
        let known = tried(state)?;
        for project in &yes.projects {
            let text = known.get(&project.to_ascii_lowercase());
            if let Some((until, Some(why))) = text.map(|text| rest(text))
                && until > now()
            {
                let until = leftover::told(until, now());
                lines.push(format!("{project} gets nothing until {until}. {why}"));
            }
        }
        lines.push("To stop it: spool contribute --stop".into());
    } else {
        lines.push("It is off. To begin: spool contribute --weekly".into());
    }
    lines.push(format!(
        "\n{} of {} jobs landed, {} still open.",
        told["landed"], told["tried"], told["open"]
    ));
    for (id, percent) in told["took"].as_object().into_iter().flatten() {
        let longest = pool.groups[id].windows.iter();
        let longest = longest.max_by_key(|id| holdings::length(pool, id));
        let name = longest.map_or_else(|| id.clone(), |id| called(pool, id));
        let percent = percent.as_f64().unwrap_or(0.0);
        lines.push(format!(
            "In the last seven days they took {percent:.1}% of {name}."
        ));
    }
    lines.extend(told["welcome"].as_str().map(|text| format!("\n{text}")));
    lines.push(String::new());
    let all: Vec<Done> = load(state, DONE)?.unwrap_or_default();
    for done in all.iter().rev().take(20) {
        let what = done
            .url
            .clone()
            .unwrap_or_else(|| format!("{}#{}", done.repo, done.issue));
        let state = done.state.replace('_', " ");
        lines.push(format!("{state}  {what}  {}, {}", done.title, done.model));
    }
    told["version"] = json!(1);
    told["summary"] = json!(lines.join("\n"));
    Ok(told)
}

pub(super) fn cancelled() -> Value {
    json!({"version":1,"status":"cancelled","why":"You did not say yes, so nothing happened."})
}

#[cfg(test)]
mod tests;
