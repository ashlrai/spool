//! Agents that live on a computer of their own, such as a bot in a chat. Spool
//! starts none of them, and nobody can ask them how they are. So it says only what
//! they left themselves: a branch, a pull request, a signed comment or a file.
mod talk;
pub(crate) use talk::{claims, stops};

use crate::{
    agents,
    queue::{
        improve::{Hub, line},
        notes,
    },
    show,
    spec::{Map, Pool, hash, identifier, read},
    store::{now, save, saved},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::mpsc::{RecvTimeoutError, Sender, channel},
    thread,
    time::{Duration, UNIX_EPOCH},
};

const EVERY: Duration = Duration::from_secs(300);
const DAY: u64 = 86400;
const WEEK: u64 = 7 * DAY;
const LIVE_FOR: u64 = 120;
/// How a comment begins that takes an issue, and one that needs a person.
const TAKES: &str = "taking this";
const WAITS: &str = "waiting for";
const FAILED: &str =
    "GitHub did not answer. `gh auth status` says whether somebody is signed in there.";

const QUERY: &str = "query($owner: String!, $name: String!) {
  repository(owner: $owner, name: $name) {
    pullRequests(first: 60, orderBy: {field: UPDATED_AT, direction: DESC}) { nodes { ...pull } }
    issues(first: 40, orderBy: {field: UPDATED_AT, direction: DESC}) { nodes {
      number title url state createdAt bodyText authorAssociation
      comments(last: 20) { nodes { createdAt bodyText url authorAssociation } } } }
    BRANCHES
  }
  PULLS
}
fragment pull on PullRequest {
  number title url state headRefName isCrossRepository createdAt bodyText authorAssociation
  commits(last: 5) { nodes { commit { committedDate parents { totalCount } statusCheckRollup { state } } } }
  comments(last: 20) { nodes { createdAt bodyText url authorAssociation } }
}";

/// One of them, as a pool names it. The key is its name in one word.
#[derive(schemars::JsonSchema, Clone, Default, PartialEq, Deserialize, Serialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Teammate {
    /// What it is: claude-duet, chatgpt-dot, instinct, grok-bot, devin-bot or another word.
    #[schemars(regex(pattern = "^[A-Za-z0-9_-]{1,96}$"))]
    pub kind: String,
    /// What people read. Without this it is the name of its kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    /// Its picture, by the name of one in the catalog of the app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mark: Option<String>,
    /// The repository on GitHub that it works on, as OWNER/REPO.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project: Option<String>,
    /// What its branches there begin with, up to the first slash. Without this it is its name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    branches: Vec<String>,
    /// The full path of a file that only it writes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    file: Option<PathBuf>,
    /// Its number or mail address in Messages. With it Spool may write to it from this Mac.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    messages: Option<String>,
    /// Whether Spool reads what it answers there. macOS asks for Full Disk Access for that.
    #[serde(default, skip_serializing_if = "crate::spec::is_false")]
    answers: bool,
    /// The label of the issues that Spool hands it there by itself, one after the other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) work: Option<String>,
    /// Whether it may merge its own pull requests once every check has passed.
    #[serde(default, skip_serializing_if = "crate::spec::is_false")]
    merges: bool,
    /// Whether it is always there, so Spool keeps it supplied before a metered worker.
    #[serde(
        default,
        alias = "persistent",
        skip_serializing_if = "crate::spec::is_false"
    )]
    unlimited: bool,
    /// How Spool writes to it: `messages` or `app`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    channel: Option<String>,
    /// The desktop app, when the channel is `app`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    app: Option<String>,
    /// Seconds without a reply or a pull request before it is idle. Default 45 minutes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    idle: Option<u64>,
}

impl Teammate {
    pub fn validate(&self, name: &str) -> Result<()> {
        identifier(name)?;
        identifier(&self.kind)?;
        self.mark.as_deref().map_or(Ok(()), identifier)?;
        ensure!(
            self.name
                .as_ref()
                .is_none_or(|n| line(n, 60) == *n && !n.is_empty()),
            "the name of teammate {name} has to be one line of at most 60 letters"
        );
        // These go into a question to GitHub, so they hold nothing that could end a word.
        let word = |s: &str| {
            let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_.".contains(&b);
            (1..=100).contains(&s.len()) && s.bytes().all(plain)
        };
        let project = self.project.as_ref().map(|p| p.split_once('/'));
        ensure!(
            project.is_none_or(|p| p.is_some_and(|(owner, name)| word(owner) && word(name))),
            "the project of teammate {name} has to be OWNER/REPO"
        );
        ensure!(
            self.branches.iter().all(|b| word(b)),
            "a branch of teammate {name} is only what stands before the slash"
        );
        ensure!(
            self.file.as_ref().is_none_or(|f| f.is_absolute()),
            "the file of teammate {name} has to be a full path"
        );
        ensure!(
            self.messages.as_deref().is_none_or(talk::address),
            "`messages` of teammate {name} has to be a number such as +15550100000 or a mail address"
        );
        ensure!(
            !self.answers || self.messages.is_some(),
            "`answers` of teammate {name} needs its address in `messages` too"
        );
        ensure!(
            self.work.is_none()
                || self.unlimited
                || self
                    .work()
                    .is_some_and(|(_, l, _)| line(l, 50) == l && !l.is_empty()),
            "`work` of teammate {name} is a label of at most 50 letters, and needs `project` and `messages` too"
        );
        ensure!(
            self.work
                .as_deref()
                .is_none_or(|l| line(l, 50) == l && !l.is_empty()),
            "`work` of teammate {name} is a label of at most 50 letters"
        );
        ensure!(
            self.project.is_some() || self.file.is_some(),
            "teammate {name} needs a project or a file, where its work can be seen"
        );
        if self.unlimited {
            let channel = self.channel.as_deref().unwrap_or("");
            ensure!(
                matches!(channel, "messages" | "app"),
                "unlimited teammate {name} needs `channel` as `messages` or `app`"
            );
            ensure!(
                self.project.is_some(),
                "unlimited teammate {name} needs a project"
            );
            ensure!(
                channel != "messages" || self.messages.is_some(),
                "unlimited teammate {name} needs its address in `messages`"
            );
            ensure!(
                channel != "app"
                    || self
                        .app
                        .as_deref()
                        .is_some_and(|app| line(app, 60) == app && !app.is_empty()),
                "unlimited teammate {name} needs the name of its `app`"
            );
            ensure!(
                self.idle.is_none_or(|idle| (60..=DAY).contains(&idle)),
                "`idle` of teammate {name} is a number of seconds from 60 to a day"
            );
        } else {
            ensure!(
                self.channel.is_none() && self.app.is_none() && self.idle.is_none(),
                "`channel`, `app` and `idle` of teammate {name} need `unlimited`"
            );
        }
        Ok(())
    }

    /// Whether Spool keeps this one supplied before a metered worker.
    pub(crate) fn unlimited(&self) -> bool {
        self.unlimited
    }

    /// Seconds without a sign before it is idle.
    pub(crate) fn idle_for(&self) -> u64 {
        self.idle.unwrap_or(45 * 60)
    }

    /// The project, the label and how to reach it, for one that Spool keeps supplied
    /// because it is unlimited.
    pub(crate) fn feed(&self) -> Option<(&str, &str, &str)> {
        if !self.unlimited {
            return None;
        }
        Some((
            self.project.as_deref()?,
            self.work.as_deref().unwrap_or("agent ready"),
            self.channel.as_deref()?,
        ))
    }

    /// Where it leaves its signs. The rest of the entry says nothing about them.
    fn leaves(&self) -> (&Option<String>, &[String], &Option<PathBuf>) {
        (&self.project, &self.branches, &self.file)
    }

    /// The project, the label there and the address, for one that Spool keeps supplied.
    fn work(&self) -> Option<(&str, &str, &str)> {
        Some((
            self.project.as_deref()?,
            self.work.as_deref()?,
            self.messages.as_deref()?,
        ))
    }

    /// What people call it.
    pub(crate) fn title(&self, name: &str) -> String {
        let known = || agents::get(&self.kind).map(|known| known.name.clone());
        let own = self.name.clone().or_else(known);
        own.unwrap_or_else(|| name.into())
    }

    fn branches<'a>(&'a self, name: &'a String) -> &'a [String] {
        match self.branches.is_empty() {
            true => std::slice::from_ref(name),
            false => &self.branches,
        }
    }
}

/// Something it did itself.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Sign {
    at: u64,
    what: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    /// What it waits for, in its own words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    asks: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct Seen {
    /// Whose signs these are. They say nothing about one that is declared otherwise.
    of: Teammate,
    #[serde(default)]
    last: Option<Sign>,
    /// The pull requests and issues it works on.
    #[serde(default)]
    open: Vec<Value>,
    #[serde(default)]
    checked_at: Option<u64>,
    #[serde(default)]
    failed: Option<String>,
    /// Whether macOS did not let Spool read its answers.
    #[serde(default, skip_serializing_if = "crate::spec::is_false")]
    closed: bool,
}

impl Seen {
    fn heard(&mut self, signs: impl IntoIterator<Item = Sign>) {
        let signs = signs.into_iter().chain(self.last.take());
        // Whoever writes a commit chooses its time.
        let signs = signs.map(|sign| Sign {
            at: sign.at.min(now()),
            ..sign
        });
        self.last = signs.max_by_key(|sign| sign.at);
        self.checked_at = Some(now());
        self.failed = None;
    }

    /// Verified is whoever left something in the last week. Nothing else counts.
    fn state(&self, at: u64) -> &'static str {
        let since = |age| self.last.as_ref().is_some_and(|sign| sign.at + age > at);
        match &self.last {
            _ if !since(WEEK) => "unseen",
            Some(sign) if sign.asks.is_some() => "waits",
            _ if !self.open.is_empty() && since(DAY) => "working",
            _ => "idle",
        }
    }

    /// It left a sign once, and none for a day. One that never reported is not this.
    fn quiet(&self, at: u64) -> bool {
        self.last.as_ref().is_some_and(|sign| sign.at + DAY <= at)
    }
}

/// The seconds of a time as GitHub writes it, such as 2026-01-02T08:00:00Z.
pub fn seconds(time: &Value) -> Option<u64> {
    let part = |at: usize, long: usize| time.as_str()?.get(at..at + long)?.parse::<u64>().ok();
    let (year, month, day) = (part(0, 4)?, part(5, 2)?, part(8, 2)?);
    // A year that begins in March has its leap day at the end.
    let (year, month) = match month {
        3.. => (year, month - 3),
        _ => (year.checked_sub(1)?, month + 9),
    };
    let days = year * 365 + year / 4 - year / 100 + year / 400 + (153 * month + 2) / 5 + day;
    let days = days.checked_sub(719_469)?;
    Some(days * DAY + part(11, 2)? * 3600 + part(14, 2)? * 60 + part(17, 2)?)
}

/// Whether a comment ends with this name, in a sentence or a line of its own.
/// Many agents write with the account of their owner.
fn signed(text: &str, name: &str) -> bool {
    let text = text.trim_end().trim_end_matches('.');
    let at = text.len().checked_sub(name.len());
    let Some((before, end)) = at.and_then(|at| text.split_at_checked(at)) else {
        return false;
    };
    let line = before.trim_end_matches([' ', '-', '–', '—']);
    let apart = before.is_empty() || !before.ends_with(|c: char| c.is_alphanumeric() || c == '.');
    end.eq_ignore_ascii_case(name)
        && apart
        && (line.is_empty() || line.ends_with(['.', '!', '?', ':', '\n']))
}

fn begins(said: &str, with: &str) -> bool {
    let start = said.trim_start().get(..with.len());
    start.is_some_and(|start| start.eq_ignore_ascii_case(with))
}

/// What somebody needs from a person, in its own words.
fn waits(said: &str) -> Option<String> {
    begins(said, WAITS).then(|| line(said.trim_start().lines().next().unwrap_or(""), 300))
}

fn nodes(of: &Value) -> impl Iterator<Item = &Value> {
    of["nodes"].as_array().into_iter().flatten()
}

fn ask(dir: &Path, project: &str, branches: &[&String]) -> Result<Value> {
    let (owner, name) = project.split_once('/').context("project")?;
    let refs = branches.iter().enumerate().map(|(n, branch)| {
        format!("b{n}: refs(refPrefix: \"refs/heads/{branch}/\", first: 100) {{ nodes {{ name target {{ ... on Commit {{ committedDate }} }} }} }}\n")
    });
    // Where many work, those that changed last are all of the last hour.
    let pulls = branches.iter().enumerate().map(|(n, branch)| {
        format!("p{n}: search(query: \"repo:{project} is:pr head:{branch}/ sort:updated-desc\", type: ISSUE, first: 10) {{ nodes {{ ...pull }} }}\n")
    });
    let query = QUERY
        .replace("BRANCHES", &refs.collect::<String>())
        .replace("PULLS", &pulls.collect::<String>());
    let fields = [
        format!("owner={owner}"),
        format!("name={name}"),
        format!("query={query}"),
    ];
    let mut argv = vec!["gh", "api", "graphql"];
    argv.extend(fields.iter().flat_map(|field| ["-f", field]));
    let out = Hub::call(dir, &argv, &[]).ok().filter(|out| out.success);
    let mut said: Value = serde_json::from_slice(&out.context(FAILED)?.stdout).context(FAILED)?;
    let mut found = said["data"]["repository"].take();
    let pulls = found["pullRequests"]["nodes"].as_array_mut();
    let own = (0..branches.len()).map(|n| &said["data"][format!("p{n}")]);
    pulls.context(FAILED)?.extend(own.flat_map(nodes).cloned());
    Ok(found)
}

/// What one of them left in a repository, and what it has open there.
fn signs(found: &Value, project: &str, name: &String, of: &Teammate) -> (Vec<Sign>, Vec<Value>) {
    let (mut signs, mut open) = (vec![], vec![]);
    let mut sign = |at: &Value, what: String, url: &str, asks: Option<String>| {
        signs.extend(seconds(at).map(|at| Sign {
            at,
            what,
            url: Some(url.into()),
            asks,
        }));
    };
    let text = |row: &Value, key: &str| line(row[key].as_str().unwrap_or_default(), 160);
    let work = |row: &Value| json!({"number":row["number"],"title":text(row, "title"),"url":text(row, "url")});
    for branch in of.branches(name) {
        for row in nodes(&found["branches"][branch]) {
            let whole = format!("{branch}/{}", text(row, "name"));
            let url = format!("https://github.com/{project}/tree/{whole}");
            let at = &row["target"]["committedDate"];
            sign(at, format!("Pushed to {whole}"), &url, None);
        }
    }
    for pull in nodes(&found["pullRequests"]) {
        // Anybody can call a branch in a copy of the project like this.
        let head = pull["headRefName"].as_str().and_then(|h| h.split_once('/'));
        let own = head.is_some_and(|(first, _)| of.branches(name).iter().any(|b| b == first));
        if !own || pull["isCrossRepository"] != false {
            continue;
        }
        let (number, url) = (&pull["number"], text(pull, "url"));
        sign(&pull["createdAt"], format!("Opened #{number}"), &url, None);
        // Others merge the newest code into it.
        let single = |c: &&Value| c["commit"]["parents"]["totalCount"].as_u64() < Some(2);
        if let Some(last) = nodes(&pull["commits"]).filter(single).last() {
            let at = &last["commit"]["committedDate"];
            sign(at, format!("Pushed to #{number}"), &url, None);
        }
        let mut work = work(pull);
        // Then it is somebody else's turn.
        if let Some(last) = nodes(&pull["commits"]).last()
            && last["commit"]["statusCheckRollup"]["state"] == "SUCCESS"
        {
            work["green"] = json!(true);
        }
        if pull["state"] == "OPEN" && !open.contains(&work) {
            open.push(work);
        }
    }
    for (kind, row) in ["pullRequests", "issues"]
        .iter()
        .flat_map(|kind| nodes(&found[*kind]).map(move |row| (*kind, row)))
    {
        // The first words there are those of whoever opened it.
        for comment in std::iter::once(row).chain(nodes(&row["comments"])) {
            let said = comment["bodyText"].as_str().unwrap_or_default();
            let trusted = comment["authorAssociation"].as_str();
            let trusted = matches!(trusted, Some("OWNER" | "MEMBER" | "COLLABORATOR"));
            if !trusted || !signed(said, name) {
                continue;
            }
            let (at, number) = (&comment["createdAt"], &row["number"]);
            let what = match begins(said, TAKES) {
                _ if std::ptr::eq(comment, row) => "Opened",
                true => "Took",
                false => "Wrote in",
            };
            let asks = waits(said);
            sign(at, format!("{what} #{number}"), &text(comment, "url"), asks);
            let lately = seconds(at).is_some_and(|at| at + DAY > now());
            let work = work(row);
            if kind == "issues"
                && begins(said, TAKES)
                && lately
                && row["state"] == "OPEN"
                && !open.contains(&work)
            {
                open.push(work);
            }
        }
    }
    (signs, open)
}

fn path(state: &Path) -> PathBuf {
    state.join("teammates.json")
}

/// A short owner-local assertion, not a provider-authenticated session or a job.
/// This file is separate from Seen so the queue, handoff and sign logic never use it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LocalActivity {
    name: String,
    pool_sha256: String,
    teammate_sha256: String,
    state_sha256: String,
    at: u64,
    active: bool,
}

fn activity_dir(state: &Path) -> PathBuf {
    state.join("teammate-activity")
}

fn activity_path(state: &Path, name: &str) -> PathBuf {
    activity_dir(state).join(format!("{name}.json"))
}

fn real_activity_dir(state: &Path) -> bool {
    fs::symlink_metadata(activity_dir(state)).is_ok_and(|m| m.is_dir())
}

fn local_activity(
    pool: &str,
    state_sha: &str,
    of: &Teammate,
    state: &Path,
    name: &str,
    at: u64,
) -> Option<Value> {
    let path = activity_path(state, name);
    // Read a small receipt only, never a chat, history or arbitrary activity file.
    let data = fs::symlink_metadata(&path).ok()?;
    if !data.is_file() || data.len() > 1024 {
        return None;
    }
    let mut raw = Vec::new();
    fs::File::open(&path)
        .ok()?
        .take(1025)
        .read_to_end(&mut raw)
        .ok()?;
    if raw.len() > 1024 {
        return None;
    }
    let report: LocalActivity = serde_json::from_slice(&raw).ok()?;
    let until = report.at.checked_add(LIVE_FOR)?;
    (report.active
        && report.name == name
        && report.pool_sha256 == pool
        && report.teammate_sha256 == hash(of).ok()?
        && report.state_sha256 == state_sha
        && report.at > 0
        && report.at <= at
        && at < until)
        .then(|| json!({"source":"owner_local","at":report.at,"until":until}))
}

fn report_activity(
    pool: &Pool,
    state: &Path,
    name: &str,
    active: bool,
    expect: &str,
) -> Result<Value> {
    ensure!(
        std::env::var_os(crate::inbox::WORKER).is_none(),
        "only the owner-local command can report activity"
    );
    identifier(name)?;
    let of = pool.teammates.get(name).context("unknown teammate")?;
    let scope = hash(pool)?;
    ensure!(
        scope == expect,
        "pool changed; check its hash before reporting activity"
    );
    let at = now();
    let path = activity_path(state, name);
    fs::create_dir_all(state)?;
    match fs::create_dir(activity_dir(state)) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e.into()),
    }
    ensure!(
        real_activity_dir(state),
        "activity directory must not be a symlink"
    );
    ensure!(
        fs::symlink_metadata(&path).map_or_else(
            |e| e.kind() == std::io::ErrorKind::NotFound,
            |m| m.is_file()
        ),
        "activity receipt must be a regular file"
    );
    let report = LocalActivity {
        name: name.into(),
        pool_sha256: scope,
        teammate_sha256: hash(of)?,
        state_sha256: hash(&state.canonicalize()?)?,
        at,
        active,
    };
    save(&path, &report)?;
    Ok(
        json!({"activity_report":{"name":name,"source":"owner_local","at":at,
        "until":active.then(||at.saturating_add(LIVE_FOR)),"active":active,"pool_sha256":report.pool_sha256}}),
    )
}

/// One that waits for an answer, and gets it from Spool.
pub(crate) struct Asking {
    pub name: String,
    pub title: String,
    pub at: u64,
    pub text: String,
    pub url: Option<String>,
}

/// Who waits for an answer now, of those that Spool keeps supplied. Nobody else gets a
/// message by itself.
pub(crate) fn asking(pool: &Pool, state: &Path) -> Vec<Asking> {
    if pool.teammates.values().all(|of| of.work().is_none()) {
        return vec![];
    }
    let all: Map<Seen> = read(&path(state)).unwrap_or_default();
    let waits = |(name, seen): (String, Seen)| {
        let of = pool.teammates.get(&name)?;
        let own = (of.work().is_some() || of.feed().is_some()) && of.leaves() == seen.of.leaves();
        if !own || seen.state(now()) != "waits" {
            return None;
        }
        let sign = seen.last?;
        Some(Asking {
            title: of.title(&name),
            name,
            at: sign.at,
            text: sign.asks?,
            url: sign.url,
        })
    };
    all.into_iter().filter_map(waits).collect()
}

/// Look for what each of them did, and keep it.
pub fn look(pool: &Pool, state: &Path) -> Result<()> {
    if pool.teammates.is_empty() {
        return Ok(());
    }
    // `gh` starts there.
    fs::create_dir_all(state)?;
    let mut all: Map<Seen> = read(&path(state)).unwrap_or_default();
    all.retain(|name, seen| {
        let of = pool.teammates.get(name);
        of.is_some_and(|of| of.leaves() == seen.of.leaves())
    });
    let heard = talk::hear(pool, state).unwrap_or_default();
    let mut projects = Map::<Vec<&String>>::new();
    for (name, of) in &pool.teammates {
        let seen = all.entry(name.clone()).or_insert_with(|| Seen {
            of: of.clone(),
            ..Seen::default()
        });
        // Without an answer to this one, GitHub still counts.
        seen.closed = heard.closed && of.answers;
        if let Some((at, asks)) = heard.last.get(name) {
            seen.heard([Sign {
                at: *at,
                what: "Answered in Messages".into(),
                asks: asks.clone(),
                ..Sign::default()
            }]);
        }
        if let Some(project) = &of.project {
            projects.entry(project.clone()).or_default().push(name);
        }
        let written = of.file.as_ref().and_then(|file| saved(file));
        let written = written.and_then(|at| at.duration_since(UNIX_EPOCH).ok());
        if let Some(at) = written {
            seen.heard([Sign {
                at: at.as_secs(),
                what: "Wrote in its file".into(),
                ..Sign::default()
            }]);
        }
    }
    for (project, names) in projects {
        let own = names.iter().flat_map(|n| pool.teammates[*n].branches(n));
        let branches: Vec<_> = own.collect();
        let mut found = ask(state, &project, &branches);
        if let Ok(found) = &mut found {
            for (n, branch) in branches.iter().enumerate() {
                found["branches"][branch.as_str()] = found[format!("b{n}")].take();
            }
        }
        for name in names {
            let seen = all.get_mut(name).context("teammate")?;
            match &found {
                Ok(found) => {
                    let (signs, open) = signs(found, &project, name, &pool.teammates[name]);
                    seen.heard(signs);
                    seen.open = open;
                }
                Err(error) => seen.failed = Some(error.to_string()),
            }
        }
    }
    save(&path(state), &all)
}

/// How each of them is, by its name.
pub fn view(pool: &Pool, state: &Path, at: u64) -> Value {
    let all: Map<Seen> = match pool.teammates.is_empty() {
        true => Map::new(),
        false => read(&path(state)).unwrap_or_default(),
    };
    let scope = real_activity_dir(state)
        .then(|| Some((hash(pool).ok()?, hash(&state.canonicalize().ok()?).ok()?)))
        .flatten();
    let rows = pool.teammates.iter().map(|(name, of)| {
        let none = Seen::default();
        let seen = all.get(name).filter(|seen| seen.of.leaves() == of.leaves()).unwrap_or(&none);
        let last = seen.last.as_ref();
        let known = agents::ALL.iter().find(|agent| agent.id == of.kind);
        let row = json!({
            "kind":of.kind,"name":of.name.as_ref().or(known.map(|k| &k.name)),
            "mark":of.mark.as_ref().or(known.map(|k| &k.mark)),"state":seen.state(at),"seen_at":last.map(|l| l.at),"seen":last.map(|l| &l.what),
            "url":last.and_then(|l| l.url.as_ref()),"asks":last.and_then(|l| l.asks.as_ref()),
            "open":seen.open,"checked_at":seen.checked_at,"failed":seen.failed,
            "quiet":seen.quiet(at).then_some(true),
            "activity":scope.as_ref().and_then(|(pool,state_sha)| local_activity(pool,state_sha,of,state,name,at)),
            "closed":(of.answers && seen.closed).then_some(true),
            "unlimited":of.unlimited.then_some(true),
            "channel":of.channel.as_ref(),
            "assignment":talk::assignment(state, name),
            "reply":talk::reply(state, name),
        });
        (name.clone(), row)
    });
    let mut rows = Value::Object(rows.collect());
    show::trim(&mut rows);
    rows
}

#[derive(clap::Args)]
pub struct Options {
    /// Report one configured teammate working now, for two minutes, from this owner's computer.
    /// This is display-only, not a provider-authenticated session or a queue job.
    #[arg(long, value_name = "NAME", requires = "expect_pool", conflicts_with_all = ["inactive", "refresh", "hand", "talk", "go_on", "resume", "write"])]
    active: Option<String>,
    /// End this owner-local activity report now.
    #[arg(long, value_name = "NAME", requires = "expect_pool", conflicts_with_all = ["active", "refresh", "hand", "talk", "go_on", "resume", "write"])]
    inactive: Option<String>,
    /// The current pool fingerprint, to scope an activity report to this factory.
    #[arg(long, value_name = "SHA")]
    expect_pool: Option<String>,
    /// Look now. Otherwise this is what the queue saw in the last minutes.
    #[arg(long)]
    refresh: bool,
    /// Write the words that hand one issue to this one. You send them, or --send does.
    #[arg(long, value_name = "NAME", requires = "issue", conflicts_with_all = ["refresh", "talk"])]
    pub hand: Option<String>,
    /// The number of that issue.
    #[arg(long, value_name = "NUMBER", requires = "hand")]
    issue: Option<u64>,
    /// Send them from Messages on this Mac, to the address in the pool.
    #[arg(long, requires = "hand")]
    send: bool,
    /// Look, then thank, hand over the next issue and ask where nothing moves, as the
    /// queue does every five minutes. This can send messages.
    #[arg(long, conflicts_with_all = ["hand", "talk"])]
    go_on: bool,
    /// Read all that was said with this one.
    #[arg(long, value_name = "NAME", conflicts_with = "refresh")]
    talk: Option<String>,
    /// Go on with these after you took away what stopped it. What Messages refused goes
    /// out now, and one that gave no answer gets work again.
    #[arg(long, value_name = "NAME", value_delimiter = ',', conflicts_with_all = ["hand", "talk", "refresh", "go_on"])]
    resume: Vec<String>,
    /// Write to this one yourself, in Messages. Read {"text":"…"} from stdin and send it
    /// once, as it is.
    #[arg(long, value_name = "NAME", conflicts_with_all = ["hand", "talk", "refresh", "go_on", "resume"])]
    write: Option<String>,
    /// These are Spool's own words.
    #[arg(long, requires = "write", hide = true)]
    answer: bool,
}
pub use talk::text;

pub fn run(pool: &Pool, state: &Path, options: &Options) -> Result<Value> {
    if let Some(name) = options.active.as_deref().or(options.inactive.as_deref()) {
        return report_activity(
            pool,
            state,
            name,
            options.active.is_some(),
            options
                .expect_pool
                .as_deref()
                .context("expected pool hash")?,
        );
    }
    ensure!(
        options.expect_pool.is_none(),
        "--expect-pool needs --active or --inactive"
    );
    if let (Some(name), Some(issue)) = (&options.hand, options.issue) {
        fs::create_dir_all(state)?;
        return talk::hand(pool, state, name, issue, options.send);
    }
    if let Some(name) = &options.talk {
        return talk::said(pool, state, name);
    }
    if let Some(name) = &options.write {
        ensure!(
            std::env::var_os(crate::inbox::WORKER).is_none(),
            "an agent cannot write for a person"
        );
        let by = if options.answer { "spool" } else { "you" };
        return talk::write(pool, state, name, notes::stdin()?, by);
    }
    if !options.resume.is_empty() {
        return talk::resume(pool, state, &options.resume);
    }
    if options.refresh || options.go_on {
        look(pool, state)?;
    }
    if options.go_on {
        talk::go_on(pool, state)?;
    }
    let mut out = json!({"teammates":view(pool, state, now())});
    if pool.teammates.is_empty() {
        out["more"] = json!("spool docs persistent-agents");
    }
    Ok(out)
}

/// Look, then keep unlimited teammates supplied. The queue shift does this too.
pub fn feed(pool: &Pool, state: &Path) -> Result<()> {
    look(pool, state)?;
    talk::go_on(pool, state)
}

/// Look now and then, until the answer of this is dropped.
pub fn follow(pool: &Pool, state: &Path) -> Sender<()> {
    let (stop, stopped) = channel();
    if pool.teammates.is_empty() || crate::storage::trial(state) {
        return stop;
    }
    let often = pool.teammates.values().any(Teammate::unlimited);
    let wait = if often {
        Duration::from_secs(60)
    } else {
        EVERY
    };
    let (pool, state) = (pool.clone(), state.to_owned());
    thread::spawn(move || {
        loop {
            let _ = look(&pool, &state).and_then(|()| talk::go_on(&pool, &state));
            if stopped.recv_timeout(wait) != Err(RecvTimeoutError::Timeout) {
                break;
            }
        }
    });
    stop
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_of_github_has_the_seconds_it_should_have() {
        for (time, at) in [
            ("1970-01-01T00:00:00Z", 0),
            ("2000-02-29T12:00:00Z", 951_825_600),
            ("2026-12-23T04:59:12Z", 1_798_001_952),
        ] {
            assert_eq!(seconds(&json!(time)), Some(at), "{time}");
        }
        for bad in [
            json!(null),
            json!(""),
            json!("yesterday"),
            json!("0000-01-01T00:00:00Z"),
        ] {
            assert_eq!(seconds(&bad), None, "{bad}");
        }
    }

    #[test]
    fn only_the_last_word_signs_a_comment() {
        for text in [
            "Taking this. dot",
            "Taking this. Dot.",
            "It is done.\n— dot",
            "Done!\ndot\n",
            "dot",
        ] {
            assert!(signed(text, "dot"), "{text}");
        }
        for text in [
            "I like this dot",
            "Taking this.",
            "See v1.dot",
            "Ask the polka-dot",
            "dot. No",
            "",
            "ot",
            "…t",
        ] {
            assert!(!signed(text, "dot"), "{text}");
        }
    }
}
