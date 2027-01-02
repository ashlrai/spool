//! A yes that lasts: what a plan would lose goes to a list of projects, week after week,
//! until the person takes it back. What came of it is kept here and asked of GitHub.
//! `spool service` starts a pass again and again, so one that finds nothing to do ends.
use super::{
    AWAY, DAY, GitHub, Helpers, NO_COMMENT, NO_ROOM, OPEN_PR_LIMIT, Options, SPOOL, STOPPED,
    answer, consent, helpers, keep_tried, packages, person, tried, tried_text, turn, visit,
};
use crate::{
    holdings::{self, called},
    leftover, meter,
    queue::{self, Queue},
    service,
    spec::{self, Map, Pool},
    store::{self, Ledger, now, save},
    transport,
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    collections::BTreeSet,
    fs,
    path::Path,
    sync::{
        atomic::Ordering,
        mpsc::{RecvTimeoutError, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

const YES: &str = "leftovers.json";
const DONE: &str = "contributions.json";
/// Projects that turned Spool away, and what the person said to that.
const NO: &str = "contribute-no.json";
/// Whoever works on an issue holds this together with all others that do.
pub(super) const WORK: &str = "contribute-work.lock";
pub(super) const WORKING: &str = "working";
/// From before its branch goes out until its request is known to be there.
pub(super) const SENDING: &str = "sending";
/// What `spool service` calls it.
const NAME: &str = "contribute";
/// After so many seconds the next round begins, with the pool as it is then.
const ROUND: &str = "3600";
const WEEK: u64 = 7 * DAY;
/// After so many seconds a shift asks again about a request that waits for the person.
const LOOK_AGAIN: u64 = 3600;
/// So many of them are kept, the newest.
const KEPT: usize = 500;
pub(super) const DISCORD: &str = "https://discord.gg/rtBcPuDJxG";

/// What the person said yes to. Nothing beyond it happens, also if the pool gets another
/// account later.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Yes {
    version: u8,
    /// The first that offers a job gets it.
    projects: Vec<String>,
    pub label: String,
    accounts: Vec<String>,
    /// So many percent of each of these accounts in a week.
    most: u8,
    /// So many open requests in one project.
    pub open: usize,
    pub no_numbers: bool,
    check: Vec<String>,
    since: u64,
    /// That it also answers what a maintainer says to an open request. Whoever said yes
    /// before Spool could do that has not said yes to it.
    #[serde(default)]
    pub answers: bool,
    /// That it loads the packages that a check needs with Cargo or Go. The same holds for this.
    #[serde(default)]
    pub packages: bool,
    /// The other tools for which it does that.
    #[serde(default)]
    pub loads: Vec<String>,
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
    pub share: Option<Share>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Why nothing was sent, or `working`, `sending`, `open`, `landed` or `closed`.
    pub state: String,
    /// The number of its "Taking this.", as long as that stands there without a request.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claim: Option<u64>,
    /// When Spool heard that it landed or was closed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended: Option<u64>,
    /// For the first one that landed there: how many people had one, its author included.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<usize>,
    /// The newest commit that Spool sent there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// While it is sent: its branch, as a request names it, and what the request says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// What it did there after it had opened it, the oldest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rounds: Vec<Round>,
    /// Who waits there for whom, as GitHub said it last.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waits: Option<Waits>,
    /// When GitHub was asked last, whether or not it answered.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub looked: Option<u64>,
}

impl Done {
    /// What the person has to do there.
    fn asks_person(&self) -> Option<&Waits> {
        let open = self.state == "open";
        self.waits.as_ref().filter(|w| open && w.on == answer::YOU)
    }
}

impl Done {
    pub(super) fn headline(&self) -> String {
        format!("{} (#{})", self.title, self.issue)
    }

    /// Under this name an answer rests that broke off.
    pub(super) fn answer_key(&self) -> String {
        format!("{}#{} answer", self.repo.to_ascii_lowercase(), self.issue)
    }

    /// For the report of a run.
    pub(super) fn opened(&self) -> Value {
        json!({"issue":self.issue, "url":self.url, "commit":self.commit})
    }
}

/// What a job took of a plan is not known before the plan is read again.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Share {
    /// Percent left when it began.
    before: f64,
    /// When it ended.
    pub since: u64,
}

/// One answer to an open request, or a try.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Round {
    pub at: u64,
    /// `sending` from before the commit goes out until its comment is there, then `sent`.
    /// Otherwise why nothing was sent.
    pub state: String,
    pub account: String,
    pub percent: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub share: Option<Share>,
    /// What it was about, by the names that GitHub has for it, and the hashes of the words.
    pub asked: Vec<String>,
    pub words: Vec<String>,
    pub commit: String,
    /// The comment that goes with the commit.
    pub text: String,
}

/// What an open request waits for.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Waits {
    /// `you` or `spool`.
    pub on: String,
    pub why: String,
    /// When the last of it was said.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
    /// The same until something is added there.
    pub key: String,
}

/// Why a project gets nothing until the person says otherwise.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct No {
    /// When somebody there said it, or when the person answered it.
    pub at: u64,
    pub url: String,
    pub why: String,
    /// What the person wants now: `on` or `never`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub then: String,
}

const ON: &str = "on";
const NEVER: &str = "never";

/// Why this project gets nothing, if it turned Spool away and the person did not say to go on.
pub(super) fn away(state: &Path, repo: &str) -> Option<String> {
    let all = match load::<Map<No>>(state, NO) {
        Ok(all) => all?,
        Err(error) => return Some(format!("{repo} gets nothing: {error:#}")),
    };
    let no = all.get(&repo.to_ascii_lowercase())?;
    let again = format!("spool contribute {repo} --go-on");
    match &*no.then {
        ON => None,
        NEVER => Some(format!(
            "{repo} gets nothing, because you said so. To change that: {again}"
        )),
        _ => Some(format!(
            "{repo} gets nothing until you answer. {} See {}. To go on there: {again}. To leave it alone for good: spool contribute {repo} --leave",
            no.why, no.url
        )),
    }
}

/// What the person says to these projects from now on.
pub(super) fn answer(state: &Path, repos: &[String], leave: bool) -> Result<Value> {
    let then = if leave { NEVER } else { ON };
    fs::create_dir_all(state)?;
    let _turn = turn(state)?;
    let mut all: Map<No> = load(state, NO)?.unwrap_or_default();
    for repo in repos {
        let no = all.entry(repo.to_ascii_lowercase()).or_default();
        (no.at, no.then) = (now(), then.into());
    }
    save(&state.join(NO), &all)?;
    let repos = repos.join(" and ");
    let why = match leave {
        true => format!("Nothing of yours goes to {repos} any more."),
        false => format!("{repos} can get something again."),
    };
    Ok(json!({"version":1,"status":then,"why":why,"summary":why}))
}

/// The projects that turned Spool away and wait for the person, for the inbox.
pub(crate) fn turned_away(state: &Path) -> Vec<Value> {
    let all: Map<No> = load(state, NO).ok().flatten().unwrap_or_default();
    let all = all.iter().filter(|(_, no)| no.then.is_empty());
    all.map(|(repo, no)| json!({"at":no.at, "repo":repo, "url":no.url, "why":no.why}))
        .collect()
}

fn load<T: serde::de::DeserializeOwned>(state: &Path, name: &str) -> Result<Option<T>> {
    let path = state.join(name);
    path.try_exists()?.then(|| spec::read(&path)).transpose()
}

fn on(state: &Path) -> bool {
    matches!(load::<Yes>(state, YES), Ok(Some(_)))
}

/// The yes that lasts, if it is about this project and this account.
pub(super) fn yes_to(state: &Path, repo: &str, account: &str) -> Option<Yes> {
    let yes: Yes = load(state, YES).ok()??;
    let mut projects = yes.projects.iter();
    let here = projects.any(|project| project.eq_ignore_ascii_case(repo));
    (here && yes.accounts.iter().any(|id| id == account)).then_some(yes)
}

/// Keep a job that begins. Its time is its name, so no two have the same one.
pub(super) fn begin(state: &Path, done: &mut Done) -> Result<()> {
    let _turn = turn(state)?;
    let mut all: Vec<Done> = load(state, DONE)?.unwrap_or_default();
    while all.iter().any(|old| old.at == done.at) {
        done.at += 1;
    }
    all.push(done.clone());
    all.drain(..all.len().saturating_sub(KEPT));
    save(&state.join(DONE), &all)
}

/// Keep what is new about it.
pub(super) fn note(state: &Path, done: &Done) -> Result<()> {
    let _turn = turn(state)?;
    let mut all: Vec<Done> = load(state, DONE)?.unwrap_or_default();
    let old = all.iter_mut().find(|old| old.at == done.at);
    *old.context("nothing is known of this job any more")? = done.clone();
    save(&state.join(DONE), &all)
}

/// The issue whose change is ready in this project and is not known to have arrived.
pub(super) fn sending(state: &Path, repo: &str) -> Result<Option<u64>> {
    let all: Vec<Done> = load(state, DONE)?.unwrap_or_default();
    let mut all = all.iter().filter(|done| done.state == SENDING);
    let here = all.find(|done| done.repo.eq_ignore_ascii_case(repo));
    Ok(here.map(|done| done.issue))
}

/// End what broke off, because the computer went away or GitHub did. A change that was on its
/// way is sent if the person says yes to its project, now or with the yes that lasts, and waits
/// for that for a day. For all else, take back what says under an issue that somebody works on
/// it. Returns what was opened.
pub(super) fn sweep(state: &Path, asked: Option<&Options>) -> Result<Vec<Value>> {
    let mut opened = vec![];
    // Whether with its numbers, and the label that its issue has to have.
    let may = |done: &Done| {
        let has = |repo: &String| repo.eq_ignore_ascii_case(&done.repo);
        let asked = asked.filter(|asked| asked.repos.iter().any(has));
        let lasting = || {
            let yes = yes_to(state, &done.repo, &done.account)?;
            Some((!yes.no_numbers, yes.label))
        };
        asked
            .map(|asked| (!asked.no_numbers, asked.label.clone()))
            .or_else(lasting)
    };
    let left = || -> Result<Vec<Done>> {
        let mut all: Vec<Done> = load(state, DONE)?.unwrap_or_default();
        all.retain(|done| done.claim.is_some());
        Ok(all)
    };
    if left()?.is_empty() {
        return Ok(opened);
    }
    // Somebody else is at work, and one of these can be theirs.
    let Ok(_alone) = store::lock(&state.join(WORK)) else {
        return Ok(opened);
    };
    for mut done in left()? {
        let (folder, repo) = (tempfile::tempdir()?, done.repo.clone());
        let gh = GitHub::new(folder.path(), &repo);
        let key = format!("{}#{}", repo.to_ascii_lowercase(), done.issue);
        let gone = away(state, &repo).is_some();
        let may = may(&done).filter(|_| !gone);
        let text = tried_text(state, &key)?.unwrap_or_default();
        // If GitHub does not take it for a day, it does not want it.
        let waits = done.state == SENDING && done.at + DAY > now();
        if let Some((numbers, label)) = may
            && waits
        {
            if !numbers && let Some(text) = &mut done.text {
                let end = text.find(super::NUMBERS).unwrap_or(text.len());
                text.truncate(end);
            }
            match gh.finish(&mut done, &label, &text) {
                Ok(true) => {
                    (done.state, done.claim) = ("open".into(), None);
                    (done.branch, done.text) = (None, None);
                    opened.push(done.opened());
                    keep_tried(state, &key, Some(text))?;
                    note(state, &done)?;
                    continue;
                }
                Ok(false) => {}
                // It is there, and the next round tries it again.
                Err(_) => continue,
            }
        } else if waits && !gone {
            // This run is for other projects, and a yes to this one can still come.
            continue;
        } else if done.state == SENDING {
            keep_tried(state, &key, Some(text))?;
        }
        gh.release(&mut done);
        match &*done.state {
            WORKING => {
                done.state = "broke_off".into();
                // It ended at some point before this.
                done.share.iter_mut().for_each(|share| share.since = now());
            }
            SENDING => done.state = "failed".into(),
            _ => {}
        }
        note(state, &done)?;
    }
    Ok(opened)
}

/// The open requests in these projects that Spool sent, the oldest first.
pub(super) fn open(state: &Path, repos: &[String]) -> Result<Vec<Done>> {
    let mut all: Vec<Done> = load(state, DONE)?.unwrap_or_default();
    all.retain(|done| {
        let named = repos
            .iter()
            .any(|repo| repo.eq_ignore_ascii_case(&done.repo));
        named && done.state == "open" && done.url.is_some()
    });
    Ok(all)
}

/// Change what is kept about one request.
pub(super) fn change(state: &Path, url: &str, change: impl FnOnce(&mut Done)) -> Result<()> {
    let _turn = turn(state)?;
    let mut all: Vec<Done> = load(state, DONE)?.unwrap_or_default();
    let done = all.iter_mut().find(|done| done.url.as_deref() == Some(url));
    change(done.context("nothing is known of this request any more")?);
    save(&state.join(DONE), &all)
}

/// What waits for the person, for the inbox.
pub(crate) fn waiting(state: &Path) -> Vec<Value> {
    let all: Vec<Done> = load(state, DONE).ok().flatten().unwrap_or_default();
    let away: Map<No> = load(state, NO).ok().flatten().unwrap_or_default();
    // The project itself is in the inbox then, or was answered.
    let known = |repo: &str, waits: &Waits| {
        let no = away.get(&repo.to_ascii_lowercase());
        waits.why.ends_with(&format!("{}.", person::NO))
            && no.is_some_and(|no| waits.at.is_none_or(|at| at <= no.at))
    };
    let row = |done: &Done| {
        let waits = done.asks_person().filter(|w| !known(&done.repo, w))?;
        Some(
            json!({"at":waits.at.unwrap_or(done.at), "repo":done.repo, "url":done.url, "title":done.title,
                "why":waits.why, "key":waits.key}),
        )
    };
    all.iter().filter_map(row).collect()
}

/// The person answers on GitHub, or the project takes the change, and nobody tells Spool. The
/// inbox itself asks nobody, so a shift looks again at what is in it, until the answer of this is
/// dropped.
pub(crate) fn follow(state: &Path) -> Sender<()> {
    let (stop, stopped) = channel();
    let state = state.to_owned();
    thread::spawn(move || {
        loop {
            refresh(&state, |done| {
                let before = done.looked.map_or(0, |at| at + LOOK_AGAIN);
                done.asks_person().is_some() && before <= now()
            });
            if stopped.recv_timeout(Duration::from_secs(60)) != Err(RecvTimeoutError::Timeout) {
                break;
            }
        }
    });
    stop
}

/// Whether the person still says that it may answer.
pub(super) fn answers(state: &Path) -> bool {
    matches!(load::<Yes>(state, YES), Ok(Some(yes)) if yes.answers)
}

/// Percent left of the longest limit of an account, which is its plan, and when somebody
/// read that. What Spool counts by itself is always read.
fn left(pool: &Pool, ledger: &Ledger, account: &str) -> Option<(f64, u64)> {
    let windows = pool.groups.get(account)?.windows.iter();
    let id = windows.max_by_key(|id| holdings::length(pool, id))?;
    let left = ledger.usage.remaining(pool, id, now()).ok()?;
    let read = match meter::is_observed(pool, id) {
        true => ledger.usage.observed_at(id)?,
        false => u64::MAX,
    };
    Some((100.0 * left as f64 / pool.windows[id].limit() as f64, read))
}

/// The share of a job that begins now.
pub(super) fn share(pool: &Pool, state: &Path, account: &str) -> Option<Share> {
    let (before, read) = left(pool, &Ledger::load(state).ok()?, account)?;
    // This reading is not one from after the job, however short that is.
    let since = now().max(read.saturating_add(1).min(now() + 1));
    Some(Share { before, since })
}

/// Write down what jobs took of each plan that was read since.
pub(super) fn settle(pool: &Pool, state: &Path) -> Result<()> {
    let _turn = turn(state)?;
    let mut all: Vec<Done> = load(state, DONE)?.unwrap_or_default();
    let mut open: Vec<_> = all
        .iter_mut()
        .filter(|done| done.state != WORKING)
        .flat_map(|done| {
            let later = done.rounds.iter_mut();
            let later = later.map(|r| (&r.account, &mut r.percent, &mut r.share));
            later.chain([(&done.account, &mut done.percent, &mut done.share)])
        })
        .filter(|(.., share)| share.is_some())
        .collect();
    if open.is_empty() {
        return Ok(());
    }
    // The newest first. What was left before it is what was left after the one before.
    open.sort_by_key(|(.., share)| Reverse(share.as_ref().map(|share| share.since)));
    let (ledger, mut after) = (Ledger::load(state)?, Map::new());
    for (account, percent, share) in open {
        let (Some(Share { before, since }), Some((left, read))) =
            (share.clone(), left(pool, &ledger, account))
        else {
            continue;
        };
        let end = after.insert(account.clone(), before).unwrap_or(left);
        // One from a clock that was ahead ended before now.
        if read >= since || since > now() + 1 {
            *percent = Some((before - end).max(0.0));
            *share = None;
        }
    }
    save(&state.join(DONE), &all)
}

/// What the last seven days took of each account.
fn took(all: &[Done], at: u64) -> Map<f64> {
    let mut took = Map::new();
    for done in all {
        let first = [(done.at, &done.account, done.percent)].into_iter();
        let later = done.rounds.iter().map(|r| (r.at, &r.account, r.percent));
        for (_, account, percent) in first.chain(later).filter(|(when, ..)| when + WEEK > at) {
            *took.entry(account.clone()).or_default() += percent.unwrap_or(0.0);
        }
    }
    took
}

/// Whether an account has given less in the last seven days than its person allows. As long
/// as nobody knows what its last job took, it gives nothing more.
pub(super) fn within(state: &Path, account: &str, most: u8) -> bool {
    let all: Result<Option<Vec<Done>>> = load(state, DONE);
    // If nobody knows, it could have given all of it.
    all.is_ok_and(|all| {
        let all = all.unwrap_or_default();
        let took = took(&all, now());
        !unread(&all, account) && took.get(account).copied().unwrap_or(0.0) < most.into()
    })
}

fn unread(all: &[Done], account: &str) -> bool {
    let rounds = all.iter().flat_map(|done| &done.rounds);
    let rounds = rounds.map(|round| (&round.account, &round.share));
    let jobs = all.iter().map(|done| (&done.account, &done.share));
    let mut all = jobs.chain(rounds);
    all.any(|(of, share)| of == account && share.is_some())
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
    let open = answer::told(state, &options.repos);
    if !consent(options, &login, pool, &helpers, &open)? {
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
        answers: true,
        packages: true,
        loads: packages::MORE.map(String::from).to_vec(),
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
    sweep(state, None)?;
    refresh(state, |_| true);
    let Some(Yes { projects, .. }) = load(state, YES)? else {
        return Ok(last);
    };
    let folder = tempfile::tempdir()?;
    let login = GitHub::new(folder.path(), &projects[0]).login()?;
    let rested: Vec<_> = projects.iter().map(|name| rests(state, name)).collect();
    if rested.iter().all(|rests| matches!(rests, Ok(true))) {
        last = json!({"version":1,"status":"rests","why":"Each project of your yes rests now, some for an hour and some for a day. `spool contribute --results` says why."});
    }
    let (mut failed, mut who) = (None, Helpers::new(vec![]));
    let mut before = BTreeSet::new();
    // Somebody who waits for an answer comes before every new issue.
    while !over() && answers(state) {
        let options = match allowed(pool, state, &projects)? {
            Ok(options) => options,
            Err(out) if out.is_null() => return Ok(last),
            Err(out) => return Ok(out),
        };
        who.all = helpers(pool, &options)?;
        match answer::go_on(&options, 1, &mut before, pool, state, &mut who) {
            Ok(told) if told.attempted == 0 => break,
            Ok(told) => last = told.alone(),
            // A new issue can do without this one.
            Err(error) => {
                failed = Some(error);
                break;
            }
        }
    }
    for project in projects {
        let key = project.to_ascii_lowercase();
        if rests(state, &key)? {
            continue;
        }
        while !over() {
            let options = match allowed(pool, state, std::slice::from_ref(&project))? {
                Ok(options) => options,
                Err(out) if out.is_null() => return Ok(last),
                Err(out) => return Ok(out),
            };
            // Who took no call for one project takes none for the next one either.
            who.all = helpers(pool, &options)?;
            match visit(&options, (&project, &login), 1, pool, state, &mut who) {
                // Another job can be there only if this one was done, or tried.
                Ok(out) if out["attempted"] == 0 => {
                    // To copy it and to run its check costs time, and little changes in an hour.
                    let (rest, why) = match out["status"].as_str() {
                        Some("limit_reached" | STOPPED | AWAY | SENDING) => (0, None),
                        Some("no_jobs" | OPEN_PR_LIMIT) => (3600, None),
                        Some(NO_ROOM | NO_COMMENT) => (3600, out["why"].as_str()),
                        _ => (DAY, out["why"].as_str()),
                    };
                    let mut text = (now() + rest).to_string();
                    text.extend(why.iter().flat_map(|why| [" ", why]));
                    keep_tried(state, &key, Some(text))?;
                    last = out;
                    break;
                }
                Ok(out) => {
                    last = out;
                    // Somebody can have turned it away meanwhile.
                    refresh(state, |_| true);
                }
                // The next project can do without this one.
                Err(error) => {
                    rest_after(state, &key, &error)?;
                    failed = failed.or(Some(error.context(project.clone())));
                    break;
                }
            }
        }
    }
    failed.map_or(Ok(last), Err)
}

/// What the yes allows for these projects now, or why nothing happens. It can change at any
/// time, and what holds now counts. Null if it was taken back, or names none of them now.
fn allowed(pool: &Pool, state: &Path, projects: &[String]) -> Result<Result<Options, Value>> {
    let Some(yes) = load::<Yes>(state, YES)? else {
        return Ok(Err(Value::Null));
    };
    let mut repos = projects.to_vec();
    repos.retain(|repo| yes.projects.contains(repo));
    if repos.is_empty() {
        return Ok(Err(Value::Null));
    }
    // An account that has gone from the pool since then gives nothing.
    let mut accounts = yes.accounts;
    accounts.retain(|id| pool.groups.contains_key(id));
    if accounts.is_empty() {
        return Ok(Err(
            json!({"version":1,"status":"no_account","why":"None of the accounts that you named is in this pool any more."}),
        ));
    }
    if Queue::new(state).at_work()? {
        return Ok(Err(
            json!({"version":1,"status":"waits","why":"Jobs of your own come first."}),
        ));
    }
    Ok(Ok(Options {
        repos,
        label: yes.label,
        limit: 1,
        max_open_prs: yes.open,
        accounts,
        most: yes.most,
        no_numbers: yes.no_numbers,
        check: yes.check,
        standing: true,
        never: packages::never(yes.packages, &yes.loads),
        ..Options::default()
    }))
}

/// What broke has cost time, such as a copy and a whole check, and would break again now.
pub(super) fn rest_after(state: &Path, key: &str, error: &anyhow::Error) -> Result<()> {
    if transport::interrupted() {
        return Ok(());
    }
    let text = format!("{} {error:#}", now() + 3600);
    keep_tried(state, key, Some(text))
}

pub(super) fn rests(state: &Path, key: &str) -> Result<bool> {
    let known = tried(state)?;
    Ok(rest(&known, key).is_some())
}

/// Until when something rests, and why, if a person has to know that.
fn rest<'a>(known: &'a Map<String>, key: &str) -> Option<(u64, Option<&'a str>)> {
    let text = known.get(&key.to_ascii_lowercase())?;
    let (until, why) = match text.split_once(' ') {
        Some((until, why)) => (until, Some(why)),
        None => (&**text, None),
    };
    let until = until.parse().ok()?;
    // Nothing rests longer than a day. A clock that was set back must not make it so.
    (now() < until && until <= now() + DAY).then_some((until, why))
}

/// Ask GitHub what became of the requests that were open, or of `which` of them. What it does
/// not say now, it says the next time. That takes a moment, and a job can end meanwhile.
pub(super) fn refresh(state: &Path, which: impl Fn(&Done) -> bool) {
    let Ok(Some(mut all)) = load::<Vec<Done>>(state, DONE) else {
        return;
    };
    let (mut looked, mut news, mut said) = (BTreeSet::new(), Map::new(), vec![]);
    for at in 0..all.len() {
        if all[at].state != "open" || !which(&all[at]) {
            continue;
        }
        let Some(url) = all[at].url.clone() else {
            continue;
        };
        looked.insert(url.clone());
        let Some(now) = whereabouts(&all[at]) else {
            continue;
        };
        if now == "landed" {
            let first = !all.iter().any(|d| d.repo == all[at].repo && d.state == now);
            let url = all[at].url.as_deref().filter(|_| first);
            all[at].place = url.and_then(|url| place(&all[at].repo, url));
        }
        let seen = (now != "landed").then(|| answer::look(&all[at]));
        let waits = match seen {
            None => None,
            Some(Ok((waits, no))) => {
                said.extend(no.map(|no| (all[at].repo.clone(), no)));
                waits
            }
            // If GitHub does not say it, what is known stays.
            Some(Err(_)) if now == "open" => all[at].waits.clone(),
            // The last words count too, so it is not over before they are known.
            Some(Err(_)) => continue,
        };
        if now != all[at].state || waits != all[at].waits {
            all[at].ended = (now != "open").then(store::now);
            all[at].state = now.into();
            all[at].waits = waits;
            news.insert(url, all[at].clone());
        }
    }
    // A no that cannot be kept is read again, because its request is not over then.
    if note_no(state, &all, said).is_err() || looked.is_empty() {
        return;
    }
    let keep = || -> Result<()> {
        let _turn = turn(state)?;
        let mut all: Vec<Done> = load(state, DONE)?.unwrap_or_default();
        for done in &mut all {
            if done.url.as_ref().is_some_and(|url| looked.contains(url)) {
                done.looked = Some(now());
            }
            if let Some(new) = done.url.as_ref().and_then(|url| news.get(url)) {
                done.state = new.state.clone();
                done.ended = new.ended;
                done.place = new.place;
                done.waits = new.waits.clone();
            }
        }
        save(&state.join(DONE), &all)
    };
    _ = keep();
}

/// Let the projects rest that turned Spool away: with a no, or with two requests in a row
/// that were closed. What was there before the last answer of the person is settled.
fn note_no(state: &Path, all: &[Done], mut said: Vec<(String, No)>) -> Result<()> {
    let _turn = turn(state)?;
    let mut away: Map<No> = load(state, NO)?.unwrap_or_default();
    let ended = |done: &Done| done.ended.unwrap_or(done.at);
    let repos: BTreeSet<_> = all.iter().map(|done| &done.repo).collect();
    for repo in repos {
        let since = away.get(&repo.to_ascii_lowercase()).map(|no| no.at);
        let over = |done: &&Done| {
            done.repo == *repo
                && ["landed", "closed"].contains(&&*done.state)
                && since.is_none_or(|at| ended(done) > at)
        };
        let mut over: Vec<_> = all.iter().filter(over).collect();
        over.sort_by_key(|done| ended(done));
        if let [.., first, last] = over[..]
            && [first, last].iter().all(|done| done.state == "closed")
        {
            let no = No {
                at: ended(last),
                url: last.url.clone().unwrap_or_default(),
                why: "Two requests in a row were closed there, and none of them landed.".into(),
                ..No::default()
            };
            said.push((repo.clone(), no));
        }
    }
    let mut news = false;
    for (repo, no) in said {
        let repo = repo.to_ascii_lowercase();
        // One question for each project, and none about what was answered.
        let new = |old: &No| old.then == ON && no.at > old.at;
        if away.get(&repo).is_none_or(new) {
            away.insert(repo, no);
            news = true;
        }
    }
    if news {
        save(&state.join(NO), &away)?;
    }
    Ok(())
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
        refresh(state, |_| true);
    }
    let Some(mut told) = told(pool, state) else {
        return Ok(
            json!({"version":1,"summary":"Nothing of your plans went to another project yet. To begin: spool contribute --weekly"}),
        );
    };
    let mut lines = vec![];
    let known = tried(state)?;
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
        for project in &yes.projects {
            if let Some((until, Some(why))) = rest(&known, project) {
                let until = leftover::told(until, now());
                lines.push(format!("{project} gets nothing until {until}. {why}"));
            }
        }
        lines.push("To stop it: spool contribute --stop".into());
    } else {
        lines.push("It is off. To begin: spool contribute --weekly".into());
    }
    let no: Map<No> = load(state, NO)?.unwrap_or_default();
    lines.extend(no.keys().filter_map(|repo| away(state, repo)));
    let all: Vec<Done> = load(state, DONE)?.unwrap_or_default();
    lines.push(format!(
        "\n{} of {} jobs landed, {} still open.",
        told["landed"], told["tried"], told["open"]
    ));
    for (id, percent) in told["took"].as_object().into_iter().flatten() {
        let longest = pool.groups[id].windows.iter();
        let longest = longest.max_by_key(|id| holdings::length(pool, id));
        let name = longest.map_or_else(|| id.clone(), |id| called(pool, id));
        let percent = percent.as_f64().unwrap_or(0.0);
        let open = if unread(&all, id) {
            " What the last one took is not read yet, so no other one begins there."
        } else {
            ""
        };
        lines.push(format!(
            "In the last seven days they took {percent:.1}% of {name}.{open}"
        ));
    }
    lines.extend(told["welcome"].as_str().map(|text| format!("\n{text}")));
    lines.push(String::new());
    let agent = all.iter().find(|done| {
        let waits = done.waits.as_ref();
        waits.is_some_and(|waits| waits.on != answer::YOU)
    });
    if let Some(done) = agent.filter(|_| !answers(state)) {
        let how = match on(state) {
            true => {
                "Your yes is from before Spool answered what people say to a request. Say it again to allow that: spool contribute --weekly".into()
            }
            false => format!("To let an agent answer: spool contribute {}", done.repo),
        };
        lines.push(format!("{how}\n"));
    }
    for done in all.iter().rev().take(20) {
        let what = done
            .url
            .clone()
            .unwrap_or_else(|| format!("{}#{}", done.repo, done.issue));
        let state = done.state.replace('_', " ");
        lines.push(format!("{state}  {what}  {}, {}", done.title, done.model));
        if let Some(waits) = &done.waits {
            let on = if waits.on == answer::YOU {
                "you"
            } else {
                "an agent"
            };
            lines.push(format!("  It waits for {on}. {}", waits.why));
            if let Some((until, Some(why))) = rest(&known, &done.answer_key()) {
                let until = leftover::told(until, now());
                lines.push(format!(
                    "  It is tried again {until}, because this broke: {why}"
                ));
            }
        }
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
