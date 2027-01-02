//! The last stretch, with nobody in between: accepted changes go to GitHub as
//! one pull request, are merged once its checks pass, and are released. A change
//! that fails there is looked for, and left out.
mod repair;

use super::{Change, Idea, Program, Queue, State, Tree, code, line, look, unlinked};
use crate::queue::tree::{Landing, Line, ORDER, jobs, mentions};
use crate::{
    accounts::{self, GITHUB, Place, Whose},
    checks,
    flow::Sent,
    report::countdown,
    store, transport,
};
use anyhow::{Context, Result, bail, ensure};
pub(super) use repair::advance_repair;
pub(crate) use repair::{called_test, verify};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    sync::{Mutex, PoisonError},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const LOOK: Duration = Duration::from_secs(20);
const RETRY: Duration = Duration::from_secs(300);
const DAY: u64 = 86_400;

/// Where the last answer from GitHub never came, and until when nobody asks there again. The
/// loop has one thread, so each of those who ask would hold up all other work once more.
static SILENT: Mutex<BTreeMap<PathBuf, Instant>> = Mutex::new(BTreeMap::new());
const NO_ANSWER: &str = "GitHub gives no answer.";
/// How long a transfer may take on a slow line. One that brings nothing ends long before, see
/// `Hub::command`.
const TRANSFER_MS: u64 = 60 * 60 * 1000;
/// What Git and `ssh` say when they ended one for that.
const STALLED: [&str; 2] = ["Operation too slow", "Timeout, server"];
/// What a loop is about, for the folder with all its worktrees.
static ABOUT: Mutex<BTreeMap<PathBuf, About>> = Mutex::new(BTreeMap::new());

#[derive(Clone)]
struct About {
    /// The Git remote that it delivers to. Its owner decides about the account.
    remote: String,
    /// In a clone of a fork, `gh` takes the project that it was forked from unless somebody names
    /// one. And `gh api` asks github.com unless somebody names the host.
    place: Option<Place>,
    /// That is GitHub for certain.
    sure: bool,
    /// Nobody said that it is, but the project has no checks that could run here instead.
    bare: bool,
}

fn known(dir: &Path) -> Option<About> {
    let all = ABOUT.lock().unwrap_or_else(PoisonError::into_inner);
    dir.ancestors().find_map(|dir| all.get(dir)).cloned()
}

/// Git hosts that are not GitHub. Any other can be a GitHub Enterprise Server.
const NOT_GITHUB: [&str; 7] = [
    "gitlab.com",
    "bitbucket.org",
    "codeberg.org",
    "gitea.com",
    "git.sr.ht",
    "dev.azure.com",
    "ssh.dev.azure.com",
];

/// How long a call to GitHub may take, where `usual` is enough for each that only asks.
pub(crate) fn patience(argv: &[&str], usual: u64) -> u64 {
    let moves = match argv {
        ["gh", what @ ..] => what.starts_with(&["repo", "clone"]),
        _ => argv.iter().any(|word| ["fetch", "push"].contains(word)),
    };
    if moves { TRANSFER_MS } else { usual }
}

/// Bring what this commit has and a clone made with `--filter` lacks. Git gets it only when it
/// needs it, and then as Spool, whom a private project does not know. Here it asks as the person.
pub(crate) fn complete(dir: &Path, commit: &str) -> Result<()> {
    let ask = [
        "config",
        "--name-only",
        "--get-regexp",
        r"^remote\..*\.promisor$",
    ];
    let named = transport::project_git(dir, &ask, &[], None)?.stdout;
    let named = String::from_utf8(named)?;
    let from = named.lines().next().and_then(|name| {
        let name = name.strip_prefix("remote.")?;
        name.strip_suffix(".promisor")
    });
    let Some(from) = from else {
        return Ok(());
    };
    // Without its folders too, each round only shows the next level of them.
    for _ in 0..64 {
        let list = [
            "rev-list",
            "--objects",
            "--missing=print",
            "--no-object-names",
        ];
        let list = [&list[..], &["--no-walk", commit]].concat();
        let all = transport::project_git(dir, &list, &[], None)?;
        ensure!(all.success, "git rev-list failed in {}", dir.display());
        let all = String::from_utf8(all.stdout)?;
        let lacks = all.lines().filter_map(|line| line.strip_prefix('?'));
        let lacks: String = lacks.map(|id| format!("{id}\n")).collect();
        if lacks.is_empty() {
            return Ok(());
        }
        // As Git itself does. It must not say what is here, because the other side would take
        // it that all of that is whole.
        let get = [
            "git",
            "-c",
            "fetch.negotiationAlgorithm=noop",
            "fetch",
            "--quiet",
        ];
        let more = [
            "--no-tags",
            "--no-write-fetch-head",
            "--recurse-submodules=no",
        ];
        let get = [
            &get[..],
            &more,
            &["--filter=blob:none", "--stdin", "--", from],
        ]
        .concat();
        let got = Hub::call(dir, &get, lacks.as_bytes())?;
        ensure!(
            got.success,
            "this clone lacks files of the project, as after `git clone --filter`, and Git cannot get them. \
             `git archive {commit} > {}` in {} brings them",
            transport::git_null(),
            dir.display()
        );
    }
    Ok(())
}

/// From now on, all that `gh` is asked in this worktree and beside it is about the repository
/// behind `remote`, with the account of its owner.
pub(super) fn goes_to(tree: &Path, remote: &str) -> Result<()> {
    let dir = tree.parent().context("a worktree without a folder")?;
    let ask = ["remote", "get-url", remote];
    let url = transport::project_git(tree, &ask, &[], None)?;
    let place = String::from_utf8_lossy(&url.stdout);
    let place = accounts::place(&place).filter(|_| url.success);
    let about = About {
        remote: remote.into(),
        sure: place.as_ref().is_some_and(|place| place.host == GITHUB),
        bare: false,
        place,
    };
    let mut all = ABOUT.lock().unwrap_or_else(PoisonError::into_inner);
    all.insert(dir.into(), about);
    Ok(())
}

/// Find out whether that is GitHub, as long as no request shows it. A company can have GitHub
/// on a host of its own, and then only `gh` can tell.
pub(super) fn meets(tree: &Path, ship: &Ship, d: &Delivery) -> Result<()> {
    let about = known(tree).context("nobody said what the loop is about")?;
    if let Some(place) = &about.place {
        ensure!(
            !NOT_GITHUB.contains(&&*place.host),
            "`ship` delivers to GitHub, and {} is on {}. Take `ship` out of improve.json. Then changes land on the branch here, once your own checks have passed",
            ship.remote,
            place.host
        );
    }
    // This is answered at once. If it is not, nothing else here waits for GitHub.
    _ = Hub::call(tree, &["git", "ls-remote", &ship.remote, "HEAD"], &[]);
    if !about.sure && !d.opened() {
        let name = about.place.map(|place| place.name);
        let path = format!("repos/{}", name.as_deref().unwrap_or("{owner}/{repo}"));
        let ask = ["gh", "api", &path, "--jq", ".full_name"];
        let sure = Hub::call(tree, &ask, &[]).is_ok_and(|out| out.success);
        let own = format!("HEAD:{}", checks::FILE);
        let own = transport::project_git(tree, &["cat-file", "-e", &own], &[], None)?;
        let mut all = ABOUT.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(about) = tree.parent().and_then(|dir| all.get_mut(dir)) {
            (about.sure, about.bare) = (sure, !sure && !own.success);
        }
    }
    Ok(())
}
const STUCK_AFTER: u64 = 3600;
/// The same where these checks fail on the branch it goes to as well. Then it is no change of
/// the loop, and nothing gets through until somebody repairs it.
const STUCK_THERE_TOO: u64 = 600;
/// A project without checks on GitHub is merged on the strength of its own.
const NO_CHECKS_AFTER: u64 = 120;
/// A project with GitHub workflows waits longer before no checks count as none.
const WORKFLOW_CHECKS_AFTER: u64 = 30 * 60;
/// GitHub stops its own checks after six hours. What has not ended by then
/// belongs to a service that never answers, and somebody should know.
const LATE_AFTER: u64 = 6 * 3600;
/// How long a search waits for the other checks of a part that could be merged.
const OTHERS_AFTER: u64 = 1800;
const THEN_MS: u64 = 3 * 3_600_000;
const FOLLOW_UP: &str = "the follow-up failed";
const AGAIN: &str = "What failed on GitHub runs once more";

/// Deliver accepted changes without asking anyone. Off unless you add it.
#[derive(Clone, schemars::JsonSchema, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Ship {
    /// The Git remote to deliver to, on GitHub.
    #[serde(default = "remote")]
    pub(super) remote: String,
    /// The branch there that changes are merged into.
    #[serde(default = "into")]
    pub(super) into: String,
    /// Begin a request at most this often, and only once the last one is merged.
    /// Changes in between go out together. Once nothing else is left to do, they wait no longer.
    #[serde(default = "often")]
    #[schemars(range(max = 10080))]
    every_minutes: u64,
    /// Run after each merge in a clean copy of what was merged, for example to
    /// publish a release. It must be safe to run twice.
    #[serde(default)]
    then: Vec<String>,
    /// Names of checks there that hold nothing up and stop nothing, for a
    /// service that only comments.
    #[serde(default)]
    ignore: Vec<String>,
}
fn remote() -> String {
    "origin".into()
}
fn into() -> String {
    "main".into()
}
fn often() -> u64 {
    5
}

impl Ship {
    pub(super) fn repair_prs(into: &str) -> Self {
        Self {
            remote: remote(),
            into: into.into(),
            every_minutes: often(),
            then: vec![],
            ignore: vec![],
        }
    }

    pub fn check(&self) -> Result<()> {
        let plain =
            |s: &String| !s.is_empty() && !s.starts_with('-') && !s.contains([' ', ':', '\0']);
        ensure!(
            plain(&self.remote) && plain(&self.into) && self.every_minutes <= 10_080,
            "`ship` needs a remote, a branch and at most a week between deliveries"
        );
        ensure!(
            self.then.is_empty() || crate::spec::command_ok(&self.then),
            "`then` in `ship` must be a command"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Stage {
    #[default]
    Idle,
    /// The pull request is open and its checks are running, for all of it or in
    /// a search.
    Checking,
    /// They failed, and no change is known to be the cause. The next accepted
    /// one goes on top and is tried again.
    Failing,
    /// Somebody closed it, or nothing of it was left. That stands until there is
    /// something new.
    Closed,
}

/// The way to the change that a check fails with.
#[derive(Clone, Serialize, Deserialize)]
struct Search {
    checks: Vec<String>,
    /// Those of ours, if the search was on this computer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    here: Vec<String>,
    /// How the log of the first one ends.
    said: String,
    /// What they had there before all of it.
    base: String,
    /// Commits to try: no change, the first one, the first two and so on. One that nobody
    /// has asked for yet is empty.
    steps: Vec<String>,
    /// How many of them change no file that the log names.
    #[serde(default)]
    others: usize,
    /// The changes that are last.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    last: Vec<String>,
    /// Everything but these. Each state before them is made from it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    whole: String,
    /// All before `low` pass, and `high` fails.
    low: usize,
    high: usize,
    /// The steps that have the commits of our branch, so each of them can be merged as it is.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    parts: Vec<usize>,
    /// How many changes were merged that way, and what the next part begins from.
    #[serde(default, skip_serializing_if = "none")]
    merged: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from: Option<String>,
    /// GitHub did not take one, so it is not tried again.
    #[serde(default, skip_serializing_if = "crate::spec::is_false")]
    whole_only: bool,
}

fn none(count: &usize) -> bool {
    *count == 0
}

impl Search {
    /// What to try next. A log often names the culprit's own files, and then it
    /// passes with all the others. Without that, half of them drop out each time.
    fn next(&self) -> usize {
        match self.others {
            others if others > 0 && (self.low..self.high).contains(&others) => others,
            _ => (self.low + self.high) / 2,
        }
    }

    /// The way from `base` to `head` with these changes at the end. None if they do not fit there.
    fn new(tree: &Tree, base: &str, head: &str, last: Vec<String>) -> Result<Option<Self>> {
        let Some(whole) = tree.taken_back(head, &last)? else {
            return Ok(None);
        };
        let mut search = Self {
            checks: vec![],
            here: vec![],
            said: String::new(),
            base: base.into(),
            steps: vec![],
            others: 0,
            last,
            whole,
            low: 0,
            high: 0,
            parts: vec![],
            merged: 0,
            from: None,
            whole_only: false,
        };
        let mut line = search.line(tree, head)?;
        search.others = line.len();
        search.steps.resize(line.len() + 1, String::new());
        if !search.last.is_empty() {
            let on = search.state(tree, &mut line, search.others)?;
            let Some(more) = tree.once_more(&on, &search.last, head)? else {
                return Ok(None);
            };
            search.steps.extend(more);
        }
        search.high = search.steps.len() - 1;
        Ok(Some(search))
    }

    fn line(&self, tree: &Tree, head: &str) -> Result<Line> {
        let mut line = Line::new(tree, &self.base, head, &self.whole)?;
        line.skip(&self.last);
        Ok(line)
    }

    /// The commit with so many of the changes. A branch can have thousands, so it is made
    /// only when somebody asks for it.
    fn state(&mut self, tree: &Tree, line: &mut Line, n: usize) -> Result<String> {
        if self.steps[n].is_empty() {
            self.steps[n] = line.with(tree, &self.base, n)?;
        }
        Ok(self.steps[n].clone())
    }

    /// The change that came last to get to this state.
    fn change<'l>(&'l self, line: &'l Line, n: usize) -> Option<&'l String> {
        match n.checked_sub(self.others + 1) {
            Some(at) => self.last.get(at),
            None => line.change(n),
        }
    }

    /// Make this state so that it can be merged, if that is worth a request. Each one takes a
    /// while, so it needs a quarter of what still waits.
    fn part(&mut self, tree: &Tree, line: &Line, head: &str, n: usize) -> Result<()> {
        let waits = self.steps.len() - 1 - self.merged;
        let new = n.saturating_sub(self.merged);
        if self.whole_only || !self.last.is_empty() || new == 0 || new * 4 < waits {
            return Ok(());
        }
        let Some(change) = line.change(n) else {
            return Ok(());
        };
        let from = self.from.as_ref().unwrap_or(&self.base);
        if let Some(part) = tree.up_to(&self.steps[n], change, from, &self.base, head)? {
            self.steps[n] = part;
            self.parts.push(n);
        }
        Ok(())
    }

    /// Which part this commit is.
    fn part_of(&self, commit: &str) -> Option<usize> {
        let mut parts = self.parts.iter().copied();
        parts.find(|n| self.steps[*n] == commit)
    }
}

/// A change that a check fails with.
#[derive(Clone, Serialize, Deserialize)]
struct Out {
    change: String,
    why: String,
    /// Only a log points at it. No try has shown that it is the cause.
    guess: bool,
    /// The one of our checks that it is blamed for, if that is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    check: Option<String>,
    /// The checks that began to fail with it on this computer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    here: Vec<String>,
    /// They fail with it beside all that goes out, too.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    proven: bool,
    /// The branch is without it now, because a part of the request was merged.
    #[serde(skip)]
    over: bool,
}

impl Out {
    /// Whether it was only guessed that this check fails because of it.
    fn guessed(&self, id: &str) -> bool {
        // Before `check` was written down, only the reason named it.
        let named = || self.why.starts_with(&still_fails(id));
        self.guess && self.check.as_ref().map_or_else(named, |check| check == id)
    }

    /// The first change with which this check fails here.
    fn found(change: String, id: &str, said: &str) -> Self {
        Self {
            change,
            why: format!("{id} fails here with it and not without it: {said}"),
            guess: false,
            check: Some(id.to_owned()),
            here: vec![id.to_owned()],
            proven: false,
            over: false,
        }
    }

    /// Whether the same check began to fail with another one.
    fn shares(&self, other: &Self) -> bool {
        self.change != other.change && self.here.iter().any(|id| other.here.contains(id))
    }
}

/// What fails here although no log points at a change that is left. To find that one takes many
/// tries, so it runs beside all else. Nothing goes out before it is over.
#[derive(Clone, Serialize, Deserialize)]
struct Blame {
    base: String,
    head: String,
    /// Each check that fails, and what it says.
    checks: Vec<(String, String)>,
    /// What came out of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    found: Option<Out>,
}

impl Blame {
    fn look(self, tree: Tree) -> JoinHandle<Result<Option<Out>>> {
        crate::transport::apart(move || {
            for (id, said) in &self.checks {
                if let Some(change) = culprit(&tree, &self.base, &self.head, id)? {
                    return Ok(Some(Out::found(change, id, said)));
                }
            }
            Ok(None)
        })
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Red {
    names: Vec<String>,
    since: u64,
    /// Where the latest full results came from, not a step of a search.
    head: String,
    ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    repair: Option<repair::Request>,
    /// Only for the branch that requests go to: the commit of it that showed this first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    first: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refused: Option<repair::Refused>,
    /// One earlier job gave no answer. Keep its receipt across new heads and restarts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    unanswered: Option<Box<repair::Request>>,
}

impl Red {
    fn repairing(&self) -> bool {
        self.repair.as_ref().is_some_and(|repair| !repair.done)
    }

    /// A repair of it waits here to go out.
    fn mended(&self) -> bool {
        let repair = self.repair.as_ref();
        repair.is_some_and(|repair| repair.landed.is_some())
    }

    fn repair_status(&self) -> Option<String> {
        let repair = self.repair.as_ref().filter(|repair| !repair.done)?;
        Some(repair.why.clone().unwrap_or_else(|| {
            let status = if repair.queued() {
                "A repair job has the whole request"
            } else {
                "The repair is waiting to be queued"
            };
            format!(
                "Still failing on GitHub: {}. {status}",
                self.names.join(", ")
            )
        }))
    }

    /// What status says while these checks fail. Those of a request say nothing about the
    /// branch that it goes to.
    fn told(&self, what: &str) -> String {
        let time = countdown(store::now().saturating_sub(self.since).max(1));
        let checks = [&self.names, &self.ids].into_iter().find(|c| !c.is_empty());
        let checks = checks.map_or_else(|| "a check".into(), |checks| checks.join(", "));
        format!("{what} has failed for {time}: {checks}")
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Delivery {
    stage: Stage,
    /// When the last delivery started.
    at: u64,
    /// What was sent.
    commit: String,
    /// When this request was sent, and each time its checks began once more.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    sent: Vec<u64>,
    /// Seconds since then in which its checks only waited for a computer, and
    /// since when they do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    queued_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    queued_at: Option<u64>,
    /// When somebody was last asked to fix a check that failed there.
    #[serde(default)]
    asked: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    number: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    why: Option<String>,
    /// The last step ended with an error, which `why` says. Otherwise that only tells what
    /// it waits for.
    #[serde(default, skip_serializing_if = "crate::spec::is_false")]
    stuck: bool,
    /// Since when no step of it works, and what the last one said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failed: Option<(u64, String)>,
    /// What failed was started once more, because it may have been bad luck.
    #[serde(default, skip_serializing_if = "crate::spec::is_false")]
    again: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    search: Option<Search>,
    /// What searches sent that are over. It stays on the branch there until something else goes
    /// out, and is nobody else's work.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tried: Vec<String>,
    /// What was not sent with the rest. It stays on the branch here until the
    /// rest is merged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    out: Vec<Out>,
    /// The checks that fail on the open request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    red: Option<Red>,
    /// The checks that fail on the branch that requests go to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    theirs: Option<Red>,
    /// The last request got no checks there. So all of them run here, before
    /// anything lands or goes out.
    #[serde(default, skip_serializing_if = "crate::spec::is_false")]
    unchecked: bool,
    /// GitHub was told to merge it, and has not done so yet.
    #[serde(default, skip_serializing_if = "crate::spec::is_false")]
    queued: bool,
    /// What they had there when a search found none of our changes to blame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    in_vain: Option<String>,
    /// The newest change here that this request has. What landed since goes out with the next
    /// one, so this one only gets smaller until all of it passes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    newest: Option<String>,
    /// When the rest last failed here with nobody to blame, and what it was made of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    unsent: Option<(u64, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    blame: Option<Blame>,
    merged: u64,
    /// Merged commits that wait until a judge has read what is new in them, and
    /// what was wrong is repaired. The oldest comes first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    due: Vec<String>,
    /// A merged commit whose follow-up has not finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    then: Option<String>,
    /// That follow-up failed when it ran last. `why` is about the open request, if there is one.
    #[serde(default, skip_serializing_if = "crate::spec::is_false")]
    fails: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    released: Option<String>,
    /// The last merge with nothing left to do, and when that was so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last: Option<(String, u64)>,
    /// Where it delivers to, as Git calls it here. Empty while it does not.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    there: String,
    /// What our branch is called on GitHub, since another Spool has the one of that name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    branch: Option<String>,
    /// When changes of another Spool were seen on our branch there, and the commit it ended
    /// with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    met: Option<(u64, String)>,
    /// The name of that branch, and the commit it ended with when it was last looked at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seen: Option<(String, String)>,
    /// Commits it ended with before, which are not in its history any more. Somebody
    /// rewrote it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    rewritten: Vec<String>,
    /// While this is here, nothing goes out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    held: Option<Held>,
}

/// What somebody took out of the branch there by force, and ours still has.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Held {
    since: u64,
    titles: Vec<String>,
    /// The project's own folder has it too, and the loop begins with what is there.
    here: bool,
}

/// Why a change of ours counts as refused once a person took it out by force.
const TAKEN_OUT: &str = "Somebody took it out of the project by force.";

/// In the folder of the loop, once a person said that its branch may begin anew.
pub(super) const ANEW: &str = "anew";

impl Delivery {
    /// A step of it ended with this.
    fn failed(&mut self, error: &anyhow::Error) {
        let said = line(&error.to_string(), 400);
        let since = self
            .failed
            .take()
            .map_or_else(store::now, |(since, _)| since);
        self.failed = Some((since, said.clone()));
        self.why = Some(said);
    }

    fn end_search(&mut self) {
        let steps = self.search.take().map(|search| search.steps);
        let steps = steps.into_iter().flatten();
        self.tried.extend(steps.filter(|step| !step.is_empty()));
    }

    /// The changes that were left out.
    fn gone(&self) -> Vec<String> {
        self.out.iter().map(|out| out.change.clone()).collect()
    }

    /// How long a step that failed waits for its next try. GitHub is mostly back in a moment.
    /// Where it is not, each wait is as long as the trouble so far.
    fn pause(&self, now: u64) -> Duration {
        let since = self.failed.as_ref().map_or(now, |(since, _)| *since);
        let lasts = now.saturating_sub(since);
        Duration::from_secs(lasts).clamp(LOOK, RETRY)
    }

    fn exclude(&mut self, one: Out) {
        if !self.out.iter().any(|out| out.change == one.change) {
            self.out.push(one);
        }
    }

    /// Says what fails here without a change to blame, unless a repair came to nothing before.
    fn nobody(&mut self, checks: &[(String, String)], so: &str) {
        let last = self.red.as_ref().and_then(|red| red.repair.as_ref());
        self.why = last.and_then(|repair| repair.why.clone()).or_else(|| {
            let names: Vec<_> = checks.iter().map(|(id, _)| id.as_str()).collect();
            Some(format!("{} still fails here. {so}", names.join(", ")))
        });
    }

    /// Nothing goes out with what fails now. Where that is `new`, the change that it fails with is
    /// looked for.
    fn ask(
        &mut self,
        base: &str,
        head: &str,
        checks: Vec<(String, String)>,
        state: String,
        new: bool,
    ) -> Option<String> {
        let so = if new { LOOKING } else { NOBODY };
        self.nobody(&checks, so);
        self.unsent = Some((store::now(), state));
        self.blame = new.then(|| Blame {
            base: base.into(),
            head: head.into(),
            checks,
            found: None,
        });
        self.stage = Stage::Failing;
        self.end_search();
        self.again = true;
        None
    }

    /// Count the time in which GitHub had no computer for its checks.
    fn wait(&mut self, queued: bool) {
        let now = store::now();
        if queued {
            self.queued_at.get_or_insert(now);
        } else if let Some(since) = self.queued_at.take() {
            *self.queued_seconds.get_or_insert(0) += now.saturating_sub(since);
        }
    }

    /// Which of the checks that fail there `spool check` can run too.
    pub(super) fn repeats(&self, tree: &Path) -> Vec<String> {
        let red = self.red.as_ref();
        red.map_or_else(Vec::new, |red| checks::known(tree, &red.ids))
    }

    /// Whether we pushed this commit, for a request or a search.
    pub(super) fn sent(&self, commit: &str) -> bool {
        let steps = self.search.iter().flat_map(|search| &search.steps);
        commit == self.commit || steps.chain(&self.tried).any(|step| step == commit)
    }

    /// The number of our open request.
    pub(super) fn request(&self) -> Option<u64> {
        self.number
    }

    /// Our branch on GitHub.
    pub(super) fn branch<'n>(&'n self, tree: &'n Tree) -> &'n str {
        self.branch.as_deref().unwrap_or(&tree.branch)
    }

    /// Whether a request of this loop was ever there.
    fn opened(&self) -> bool {
        self.number.is_some() || self.merged > 0
    }

    pub fn open(&self) -> bool {
        // One whose repair is over waits for somebody else.
        let theirs = self.theirs.as_ref();
        let theirs = theirs.is_some_and(|red| red.repair.is_none() || red.repairing());
        // What is ready here goes out once there is a connection again.
        let failed = self.failed.as_ref().filter(|_| self.stuck);
        let again = failed.is_some_and(|(_, said)| unreached(said));
        let waits = matches!(self.stage, Stage::Checking | Stage::Failing) || again;
        waits || self.then.is_some() || theirs
    }

    /// Whether nothing goes out until a person says what happens to our branch.
    pub(super) fn held(&self) -> bool {
        self.held.is_some()
    }

    /// Whether something landed here that no request has had yet.
    fn more(&self, tree: &Tree) -> Result<bool> {
        let made = tree.made(&format!("{}..HEAD", self.there))?;
        Ok(!made.is_empty() && !tree.within("HEAD", &self.commit)?)
    }

    /// Whether that goes out by itself, if only later. What failed for more than the lack of a
    /// connection needs a person first.
    pub(super) fn later(&self, tree: &Tree) -> bool {
        !self.there.is_empty() && !self.held() && !self.stuck && self.more(tree).unwrap_or(false)
    }

    /// The record, and in the words of its commits what waits and what went
    /// out last, or only how many those are.
    pub(super) fn view(&self, tree: &Tree, words: bool) -> Value {
        let own = Self {
            search: None,
            tried: vec![],
            out: vec![],
            sent: vec![],
            red: None,
            theirs: None,
            newest: None,
            unsent: None,
            blame: None,
            seen: None,
            rewritten: vec![],
            ..self.clone()
        };
        let mut all = json!(own);
        if let Some(red) = &self.red {
            let request = match self.number {
                Some(number) => format!("Pull request {number}"),
                None => "The pull request".into(),
            };
            all["red"] = json!(red.told(&request));
        }
        if let Some(red) = &self.theirs {
            // Without the name of the remote.
            let branch = self.there.splitn(4, '/').nth(3);
            let mut told = red.told(branch.unwrap_or("The branch that requests go to"));
            if let Some(repair) = &red.repair {
                let status = match &repair.why {
                    Some(why) => why,
                    None if repair.done => "Its repair landed and goes out with the next request",
                    None if repair.queued() => "An agent gets a job to repair it",
                    None => "Its repair is waiting to be queued",
                };
                told.push_str(&format!(". {status}"));
            }
            all["theirs"] = json!(told);
        }
        if self.there.is_empty() {
            return all;
        }
        let titles = |from: &str, to: &str| {
            let made = tree.made(&format!("{from}..{to}")).unwrap_or_default();
            let first = |(_, text): &(_, String)| text.lines().next().map(str::to_owned);
            let titles: Vec<_> = made.iter().filter_map(first).collect();
            if words {
                json!(titles)
            } else {
                json!(titles.len())
            }
        };
        let before = |merge: &String| format!("{merge}^");
        // What is merged and not released yet still waits.
        let from = match (self.then.as_ref().or(self.due.first()), &self.last) {
            (None, _) => self.there.clone(),
            (Some(_), Some((last, _))) => last.clone(),
            (Some(first), None) => before(first),
        };
        let (waits, sent) = std::thread::scope(|scope| {
            let sent = self.last.as_ref();
            let sent = sent
                .map(|(last, _)| crate::transport::beside(scope, || titles(&before(last), last)));
            let waits = titles(&from, "HEAD");
            (waits, sent.map(|sent| sent.join().expect("titles")))
        });
        all["waits"] = waits;
        if let Some((last, at)) = &self.last {
            let released = self.released.as_ref() == Some(last);
            all["last"] = json!({"titles":sent, "at":at, "released":released});
        }
        all
    }
}

/// What of a delivery can stand still: what follows a merge, and the open request.
pub fn still(d: &Delivery) -> Vec<(&'static str, crate::still::Event)> {
    use crate::still::{Event, RELEASE, REQUEST, known};
    let mut rows = vec![];
    // That names a log on this computer. The rest is about the request.
    let (follow_up, why_open) = match d.why.as_deref() {
        Some(why) if why.starts_with(FOLLOW_UP) => (true, None),
        why => (false, why),
    };
    if d.then.is_some() && (d.fails || follow_up) {
        let does = "Spool runs it again every five minutes.";
        let event = Event {
            evidence: known([("commit", json!(d.then))]),
            ..Event::new("the command in `then` failed", does)
        };
        rows.push((RELEASE, event));
    }
    let (why, does) = match d.stage {
        Stage::Checking => (
            "its checks have not all passed yet",
            "Spool merges it once its checks pass.",
        ),
        Stage::Failing => (
            "a check fails there",
            "Spool asked for a repair of what fails there.",
        ),
        Stage::Idle | Stage::Closed => return rows,
    };
    let key = d.number.map(|number| format!("-{number}"));
    let row = Event {
        key: key.unwrap_or_default(),
        evidence: known([("request", json!(d.number)), ("stage", json!(d.stage))]),
        ..Event::new(why, does).said("GitHub", why_open)
    };
    rows.push((REQUEST, row));
    rows
}

/// What only this process knows.
#[derive(Default)]
pub struct Watch {
    next: Option<Instant>,
    /// The follow-up that runs, and the merge it is for.
    then: Option<(String, JoinHandle<Result<bool>>)>,
    /// A search on this computer, and what was sent when it began.
    here: Option<(String, JoinHandle<Result<Option<Search>>>)>,
    blame: Option<JoinHandle<Result<Option<Out>>>>,
    /// All checks of what was sent, because none ran there.
    all: Option<(String, JoinHandle<Result<bool>>)>,
    /// What was sent and failed, and its repair while that runs.
    mend: Option<(String, Option<Mending>)>,
    /// When the checks of the branch that requests go to are looked at again.
    there: Option<Instant>,
    /// The next request does not wait for `every_minutes`.
    hurry: bool,
}
type Mending = JoinHandle<Result<Vec<u8>>>;

/// What the checks say about the branch that requests go to.
pub(super) enum There {
    Passes,
    Fails {
        /// The newest commit of it that failed one, and a commit from before that.
        head: String,
        base: String,
        bad: Vec<Value>,
        /// One of them runs again, on a newer commit.
        waits: bool,
    },
}

/// Take back the job of a repair that no agent has begun, with what it was granted.
fn withdraw(q: &Queue, red: &mut Red, granted: &mut u64) -> Result<bool> {
    // It keeps to itself what it was made from, and its record says it.
    if let Some(job) = json!(red.repair)["job"].as_str() {
        // One that is not there or cannot be read is told where the repair is looked at.
        let Ok(entry) = q.get(job) else {
            return Ok(false);
        };
        if !entry.unbegun() {
            return Ok(false);
        }
        let budget = q.stored_snapshot(&entry)?.mission.budget;
        if !q.take_back(job).unwrap_or(false) {
            return Ok(false);
        }
        *granted = granted.saturating_sub(budget.into());
    }
    // A cancelled replacement spent no grant. Restore the terminal job unless
    // another patch has already used that turn and been refused.
    red.repair = if red.refused.is_none() {
        red.unanswered.take().map(|before| *before)
    } else {
        None
    };
    Ok(true)
}

pub(in crate::queue) fn shorten(text: &mut String, max: usize) {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
}

/// What these lines of a log say, from the first that tells what failed.
fn reason(lines: &[impl AsRef<str>]) -> String {
    let lines = lines.iter().map(|l| l.as_ref().trim());
    let from = lines.clone().position(checks::fails);
    let text = lines
        .skip(from.unwrap_or(0))
        .filter(|l| l.contains(char::is_alphanumeric));
    let mut text = text.collect::<Vec<_>>().join(" | ");
    if from.is_none() {
        return end(&text, 800);
    }
    shorten(&mut text, 1400);
    text
}

pub(crate) fn check_lines(log: &str) -> Vec<String> {
    // Each line begins with its job, its step and the time.
    let mut lines: Vec<_> = log
        .lines()
        .map(|line| {
            let text = line.splitn(3, '\t').last().unwrap_or(line);
            let (time, rest) = text.split_once(' ').unwrap_or(("", text));
            let timed = time.ends_with('Z') && time.starts_with(|c: char| c.is_ascii_digit());
            if timed { rest } else { text }.trim_end().to_owned()
        })
        .collect();
    if let Some(last) = lines.iter().rposition(|l| l.starts_with("##[error]")) {
        lines.truncate(last + 1);
    }
    lines
}

/// The last try counts within a job, not across systems or shards.
fn failed_across_jobs(logs: impl IntoIterator<Item = String>) -> Vec<String> {
    logs.into_iter()
        .flat_map(|log| checks::failed(&log))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn report(lines: &[String]) -> Option<Value> {
    let start = lines.iter().rposition(|l| l == "{")?;
    let text = lines[start..].join("\n");
    serde_json::Deserializer::from_str(&text)
        .into_iter()
        .next()?
        .ok()
}

/// The last letters of a text. A log says at its end what went wrong.
fn end(text: &str, most: usize) -> String {
    let skip = text.chars().count().saturating_sub(most);
    text.chars().skip(skip).collect()
}

pub fn named(check: &Value) -> &str {
    let name = check["name"].as_str().or(check["context"].as_str());
    name.unwrap_or("a check")
}
/// Actions report a conclusion, older services only a state.
pub fn result(check: &Value) -> &str {
    let ended = check["conclusion"].as_str().filter(|s| !s.is_empty());
    ended.or(check["state"].as_str()).unwrap_or_default()
}
pub fn running(check: &Value) -> bool {
    matches!(result(check), "" | "PENDING" | "EXPECTED")
}
/// No check runs, and one waits for a computer.
fn queued(checks: &[Value]) -> bool {
    let is = |status: &str| checks.iter().any(|c| c["status"] == status);
    is("QUEUED") && !is("IN_PROGRESS")
}
fn failed(check: &Value) -> bool {
    !running(check) && !matches!(result(check), "SUCCESS" | "NEUTRAL" | "SKIPPED")
}

/// The run of GitHub's own that a check belongs to.
fn run(check: &Value) -> Option<&str> {
    let link = check["detailsUrl"].as_str()?;
    let id = link.split_once("/actions/runs/")?.1.split('/').next()?;
    id.bytes().all(|b| b.is_ascii_digit()).then_some(id)
}

fn count(changes: usize) -> String {
    match changes {
        1 => "1 change".into(),
        n => format!("{n} changes"),
    }
}

fn why(checks: &str, said: &str) -> String {
    format!("{checks} failed on GitHub with it. Its log says: {said}")
}

fn still_fails(id: &str) -> String {
    format!("{id} still fails here after leaving changes out")
}

/// The first change with which a check fails on this computer. None if it fails
/// without all of them, or if what it fails with is not ours to take back.
fn culprit(tree: &Tree, base: &str, head: &str, id: &str) -> Result<Option<String>> {
    let only = [id.to_owned()];
    let fails = |commit: &str| Ok(!tree.failing(commit, &only)?.is_empty());
    let Some(change) = tree.first(base, head, &fails)? else {
        return Ok(None);
    };
    let text = tree.text(&["show", "-s", "--format=%B", &change])?;
    Ok(text.contains("\nSpool-Job: ").then_some(change))
}

/// What stands before the issues that only the changes of another Spool close.
const THEIRS: &str = "Another Spool put changes here, too.";

/// Whether the branch that ends with this commit has changes that a Spool made and that are not
/// of this loop.
pub(super) fn strange(tree: &Tree, log: &[Change], there: &str, commit: &str) -> Result<bool> {
    let made = tree.made(&format!("{there}..{commit}"))?;
    let new = tree.text(&["rev-list", &format!("HEAD..{commit}")])?;
    let new: BTreeSet<_> = new.lines().collect();
    let known = |id: &String| log.iter().any(|c| c.commit.as_ref() == Some(id));
    let mut made = made
        .iter()
        .filter(|(_, text)| text.contains("\nSpool-Job: "));
    Ok(made.any(|(id, _)| new.contains(&**id) && !known(id)))
}

/// What GitHub says about a commit.
pub struct Seen<'a> {
    pub head: &'a str,
    pub checks: Vec<&'a Value>,
    /// Runs that need not end, because a check in them holds nothing up.
    excused: Vec<&'a str>,
}

impl Watch {
    /// Nothing else is left to do, so what waits goes out now. False if it was told already.
    pub fn hurry(&mut self) -> bool {
        if self.hurry {
            return false;
        }
        (self.hurry, self.next) = (true, None);
        true
    }

    /// Whether nothing of it runs now.
    pub fn quiet(&self) -> bool {
        self.then.is_none()
            && self.here.is_none()
            && self.blame.is_none()
            && self.all.is_none()
            && !self.mend.as_ref().is_some_and(|(_, run)| run.is_some())
    }

    /// Whether a background step has finished and is ready to be joined.
    pub fn finished(&self) -> bool {
        self.then.as_ref().is_some_and(|(_, run)| run.is_finished())
            || self.here.as_ref().is_some_and(|(_, run)| run.is_finished())
            || self.blame.as_ref().is_some_and(JoinHandle::is_finished)
            || self.all.as_ref().is_some_and(|(_, run)| run.is_finished())
            || self
                .mend
                .as_ref()
                .is_some_and(|(_, run)| run.as_ref().is_some_and(JoinHandle::is_finished))
    }
}

impl<'a> Seen<'a> {
    /// Whether all of them passed, or all of them ran `here` because GitHub had none.
    fn passed(&self, here: bool) -> bool {
        if self.checks.is_empty() {
            return here;
        }
        self.bad().is_empty() && !self.checks.iter().any(|c| running(c))
    }

    /// The checks that did not pass.
    pub fn bad(&self) -> Vec<&'a Value> {
        let mut bad = self.checks.clone();
        bad.retain(|c| failed(c));
        // One failure can end the others early, and those say nothing.
        let real = |c: &&Value| result(c) != "CANCELLED";
        if bad.iter().any(real) {
            bad.retain(real);
        }
        bad
    }
}

const LOOKING: &str = "Looking for the change to blame";
const NOBODY: &str = "No single change is to blame. Nothing was sent";
const NO_GH: &str =
    "`gh` is missing. Get it from https://cli.github.com, then run `gh auth login`.";

/// Whether nobody is signed in there. `gh` has a number for that only while it knows no host at
/// all, and naming one is enough to know it.
fn signed_out(out: &transport::Output, said: &str) -> bool {
    let asks = said.contains("Try authenticating with") && !said.contains("Bad credentials");
    out.code == Some(4) || !out.success && asks
}

fn no_login(dir: &Path) -> String {
    let place = known(dir).and_then(|about| about.place);
    match place.filter(|place| place.host != GITHUB) {
        Some(Place { host, .. }) => format!(
            "Nobody is signed in to GitHub on {host}. Run `gh auth login --hostname {host}`."
        ),
        None => "Nobody is signed in to GitHub here. Run `gh auth login`.".into(),
    }
}

/// Whether `git` or `gh` said that they reached nobody, which can end by itself. A missing
/// sign-in or a remote that does not exist stays until a person does something.
fn unreached(said: &str) -> bool {
    let said = said.to_ascii_lowercase();
    let words = [
        "gives no answer",
        "could not resolve host",
        "couldn't connect",
        "failed to connect",
        "error connecting to",
        "connect to host",
        "connection refused",
        "connection reset",
        "connection closed",
        "connection was",
        "timed out",
        "i/o timeout",
        "handshake timeout",
        "no such host",
        "is unreachable",
        "no route to host",
        ": eof",
        "http 5",
        "returned error: 5",
    ];
    words.iter().any(|words| said.contains(words))
}

fn missing(error: &anyhow::Error) -> bool {
    let cause = error.root_cause().downcast_ref::<std::io::Error>();
    cause.is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

/// What git or gh said first about a failure, and the rules that GitHub names after that. An
/// address can have a key in it.
pub(crate) fn said(text: &str) -> Option<String> {
    let plain = |line: &str| line.trim().trim_start_matches("remote:").trim().to_owned();
    let idle = |line: &str| {
        let line = line.to_ascii_lowercase();
        line.is_empty()
            || ["hint:", "warning:", "to "]
                .iter()
                .any(|w| line.starts_with(w))
    };
    let mut lines = text.lines().map(plain).skip_while(|line| idle(line));
    let first = lines.next()?;
    // Such a first line only says that there is a rule, as in "GH013: Repository rule violations".
    let refused = first.contains(": GH0");
    // For a merge each rule has a line, and the last one names what was asked for.
    let merge = first.ends_with("rule violations found");
    let rules = lines.filter_map(|line| {
        if merge {
            return (!line.is_empty() && !line.starts_with('(')).then_some(line);
        }
        let rule = ["- ", "error: "].iter().find_map(|m| line.strip_prefix(m));
        rule.filter(|rule| refused && !rule.starts_with("failed to push"))
            .map(str::to_owned)
    });
    let keys = ["GH_TOKEN", "GITHUB_TOKEN"].into_iter();
    let keys = keys.filter_map(|name| Some((name.to_owned(), std::env::var(name).ok()?)));
    let keys: Vec<_> = keys.filter(|(_, key)| !key.is_empty()).collect();
    let all = std::iter::once(first.clone()).chain(rules.take(3));
    let all = all.filter_map(|said| crate::trace::shown(&line(&keyless(&said), 150), &keys));
    let all = all.collect::<Vec<_>>().join(" ");
    (!all.is_empty()).then_some(all)
}

fn keyless(line: &str) -> String {
    let words = line.split(' ').map(|word| {
        if let Some((way, rest)) = word.split_once("://")
            && let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()))
            && let Some((_, host)) = host.rsplit_once('@')
        {
            return format!("{way}://{host}{path}");
        }
        let keys = ["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_"];
        let key = keys.iter().any(|key| word.contains(key));
        if key { "[a key]" } else { word }.to_owned()
    });
    words.collect::<Vec<_>>().join(" ")
}

/// How many times a refused read is tried again.
const TRIES: u32 = 3;
/// The longest one wait may be.
const MOST_WAIT: u64 = 60;

fn reading(argv: &[&str]) -> bool {
    match argv {
        [
            "gh",
            "pr",
            "merge" | "review" | "create" | "close" | "edit" | "comment",
            ..,
        ] => false,
        [
            "gh",
            "issue",
            "comment" | "create" | "close" | "edit" | "reopen",
            ..,
        ] => false,
        ["gh", "run", "rerun", ..] => false,
        ["gh", "api", rest @ ..] => {
            let write = rest.iter().any(|word| {
                matches!(*word, "-X" | "--method")
                    || word.eq_ignore_ascii_case("POST")
                    || word.eq_ignore_ascii_case("PATCH")
                    || word.eq_ignore_ascii_case("PUT")
                    || word.eq_ignore_ascii_case("DELETE")
                    || word.contains("mutation")
            });
            // `-X` is followed by the method, so a GET written that way is still a read.
            let named = rest
                .windows(2)
                .find(|pair| pair[0] == "-X" || pair[0] == "--method")
                .map(|pair| pair[1]);
            !write || named.is_some_and(|method| method.eq_ignore_ascii_case("GET"))
        }
        ["gh", ..] => true,
        _ => false,
    }
}

fn limited(out: &transport::Output, stderr: &str) -> bool {
    let text = format!("{} {stderr}", String::from_utf8_lossy(&out.stdout)).to_ascii_lowercase();
    let refused = text.contains("403") || text.contains("429") || out.code == Some(1);
    refused && (text.contains("api rate limit exceeded") || text.contains("secondary rate limit"))
}

/// Another header can name this one, so it has to begin a line.
fn header(text: &str, name: &str) -> Option<u64> {
    let mut lines = text.lines().filter_map(|line| line.split_once(':'));
    let (_, value) = lines.find(|(said, _)| said.trim().eq_ignore_ascii_case(name))?;
    value.trim().parse().ok()
}

fn pause(seconds: u64) {
    let seconds = seconds.clamp(1, MOST_WAIT);
    eprintln!("Waited {seconds} seconds on GitHub.");
    if let Ok(path) = std::env::var("SPOOL_GH_CLOCK") {
        let _ = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .and_then(|mut file| writeln!(file, "{seconds}"));
        return;
    }
    thread::sleep(Duration::from_secs(seconds));
}

/// How long until GitHub answers again, as far as it says so.
fn wait_for(whose: Whose, said: &str, attempt: u32) -> u64 {
    if let Some(after) = header(said, "retry-after") {
        return after;
    }
    if let Some(reset) = header(said, "x-ratelimit-reset") {
        return reset.saturating_sub(store::now());
    }
    // GitHub asks for a minute then, and shows this limit nowhere.
    if said.to_ascii_lowercase().contains("secondary rate limit") {
        return MOST_WAIT;
    }
    // Asking for the limits counts for none of them.
    let limits = spoke(whose, &["gh", "api", "rate_limit"], &[]).ok();
    let limits = limits.and_then(|(out, _)| serde_json::from_slice::<Value>(&out.stdout).ok());
    let used_up = ["core", "graphql", "search"]
        .into_iter()
        .filter_map(|name| {
            let limit = &limits.as_ref()?["resources"][name];
            (limit["remaining"] == 0).then(|| limit["reset"].as_u64())?
        });
    match used_up.max() {
        Some(reset) => reset.saturating_sub(store::now()),
        None => 1 << attempt.min(5),
    }
}

fn spoke(whose: Whose, argv: &[&str], input: &[u8]) -> Result<(transport::Output, String)> {
    // The log of a check that failed can be long.
    transport::heard(Hub::command(whose, argv)?, input, 120_000, 64 << 20)
}

fn gh_call(whose: Whose, argv: &[&str], input: &[u8]) -> Result<(transport::Output, String)> {
    let mut attempt = 0;
    loop {
        let (out, stderr) = spoke(whose, argv, input)?;
        if out.success || !reading(argv) || !limited(&out, &stderr) || attempt >= TRIES {
            return Ok((out, stderr));
        }
        let said = format!("{}\n{stderr}", String::from_utf8_lossy(&out.stdout));
        pause(wait_for(whose, &said, attempt));
        attempt += 1;
    }
}

pub struct Hub<'a> {
    ship: &'a Ship,
    tree: &'a Tree,
    log: &'a [Change],
    /// Where the loop keeps its own files.
    dir: &'a Path,
}

/// What a pull request of a dependency repair is of.
#[derive(Deserialize, Serialize)]
pub(super) struct Repair {
    pub folder: String,
    pub package: String,
    pub version: String,
    /// Spool closed it, because the version was gone. It opens it again if that comes back.
    #[serde(default)]
    pub closed: bool,
}

fn about(repo: &str, ecosystem: &str, head: &str) -> Result<String> {
    let id = crate::spec::hash(&(repo, head))?;
    Ok(format!("refs/spool/{ecosystem}-repair-about/{id}"))
}

impl<'a> Hub<'a> {
    /// For what others hand in, which has nothing to do with our own log.
    pub(super) fn new(ship: &'a Ship, tree: &'a Tree, dir: &'a Path) -> Self {
        let log = &[];
        Self {
            ship,
            tree,
            log,
            dir,
        }
    }
    pub fn remote(&self) -> &str {
        &self.ship.remote
    }
    /// The branch there that changes are merged into.
    pub fn target(&self) -> &str {
        &self.ship.into
    }
    /// Something was merged there, so whatever comes after a merge is due.
    pub fn landed(&self, d: &mut Delivery, commit: &str) {
        d.merged += 1;
        if self.ship.then.is_empty() {
            d.last = Some((commit.into(), store::now()));
        } else {
            d.due.push(commit.into());
        }
    }

    /// Git and gh act as the operator here, on the account the repository
    /// belongs to when one was added.
    pub fn call<'w>(
        whose: impl Into<Whose<'w>>,
        argv: &[&str],
        input: &[u8],
    ) -> Result<transport::Output> {
        Ok(Self::heard(whose.into(), argv, input)?.0)
    }
    /// With what it said about a failure.
    fn heard(whose: Whose, argv: &[&str], input: &[u8]) -> Result<(transport::Output, String)> {
        // This one asks for some names only.
        let short = matches!(argv, ["git", "ls-remote", ..]);
        let asks = short || matches!(argv, ["gh", ..] | ["git", "fetch" | "push", ..]);
        let silent = || SILENT.lock().unwrap_or_else(PoisonError::into_inner);
        let until = silent().get(whose.dir()).copied().filter(|_| asks);
        if let Some(until) = until {
            ensure!(Instant::now() >= until, NO_ANSWER);
            if !short {
                // It may still be so, and this is the fastest way to hear it.
                Self::heard(whose, &["git", "ls-remote", "origin", "HEAD"], &[])?;
            }
        }
        let out = if argv[0] == "gh" {
            gh_call(whose, argv, input)
        } else {
            let time = if short { 20_000 } else { 120_000 };
            let time = patience(argv, time);
            transport::heard(Self::command(whose, argv)?, input, time, 8 << 20)
        };
        let silent_there = match &out {
            Ok((out, why)) => !out.success && STALLED.iter().any(|said| why.contains(said)),
            Err(error) => transport::late(error),
        };
        if asks && silent_there {
            silent().insert(whose.dir().into(), Instant::now() + RETRY);
            bail!(NO_ANSWER);
        }
        if until.is_some() {
            silent().remove(whose.dir());
        }
        out
    }
    /// What `gh` answered, also if GitHub refused. `failed` is what to say for any other reason
    /// than the two that a person can end at once.
    pub(crate) fn gh<'w>(
        whose: impl Into<Whose<'w>>,
        argv: &[&str],
        failed: &'static str,
    ) -> Result<transport::Output> {
        let whose = whose.into();
        // GitHub has no part in this one.
        whose.account()?;
        let (out, said) = Self::heard(whose, argv, &[])
            .map_err(|error| anyhow::anyhow!(if missing(&error) { NO_GH } else { failed }))?;
        ensure!(!signed_out(&out, &said), no_login(whose.dir()));
        Ok(out)
    }
    pub fn command<'w>(whose: impl Into<Whose<'w>>, argv: &[&str]) -> Result<Command> {
        let whose = whose.into();
        let dir = whose.dir();
        let about = known(dir);
        let whose = match (whose, &about) {
            (Whose::Folder(dir), Some(about)) => Whose::Remote(dir, &about.remote),
            _ => whose,
        };
        let whose = match whose {
            // A folder is about this one anyway, or about its only one.
            Whose::Remote(dir, "origin") => Whose::Folder(dir),
            _ => whose,
        };
        let mut full: Vec<String> = vec![];
        if let Some(account) = whose.account()? {
            let me = crate::upkeep::program()?;
            full.push(me.to_str().context("expected a UTF-8 path")?.into());
            full.extend(["as".into(), account]);
            if let Whose::Remote(_, remote) = whose {
                full.extend(["--remote".into(), remote.into()]);
            }
            full.push("--".into());
        }
        full.extend(argv.iter().map(|a| (*a).to_owned()));
        let keep = [
            "HOME",
            "USER",
            "LOGNAME",
            "TMPDIR",
            "XDG_CONFIG_HOME",
            "SSH_AUTH_SOCK",
            "GH_TOKEN",
            "GITHUB_TOKEN",
            "GH_HOST",
            "GH_CONFIG_DIR",
            "APPDATA",
            "LOCALAPPDATA",
        ];
        // `git` may sit behind `spool as --`. Its own config must not start a
        // program, even when the operator's global settings stay for credentials.
        if let Some(at) = full.iter().position(|word| word == "git") {
            let mut guarded = full[..=at].to_vec();
            guarded.extend(transport::git_guard(dir, false)?);
            guarded.extend(full[at + 1..].iter().cloned());
            full = guarded;
        }
        // GitHub too can be reached through a proxy alone.
        let keep: Vec<_> = keep
            .map(str::to_owned)
            .into_iter()
            .chain(transport::network())
            .collect();
        let mut command = transport::command(&full, dir, &keep)?;
        command
            .envs(transport::GUARD_ENV)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_HTTP_LOW_SPEED_LIMIT", "1")
            .env("GIT_HTTP_LOW_SPEED_TIME", "120")
            .env("GH_PROMPT_DISABLED", "1")
            .env("NO_COLOR", "1")
            .env("GIT_ATTR_NOSYSTEM", "1");
        if argv.first() == Some(&"gh")
            && let Some(place) = about.and_then(|about| about.place)
        {
            command.env("GH_REPO", place.name);
            command.env("GH_HOST", place.host);
        }
        Ok(command)
    }
    /// Dependency repairs can go to another remote than the changes of the loop.
    fn whose(&self) -> Whose<'_> {
        Whose::Remote(&self.tree.dir, &self.ship.remote)
    }
    fn run(&self, argv: &[&str], input: &[u8]) -> Result<transport::Output> {
        Self::call(self.whose(), argv, input)
    }
    pub fn text(&self, argv: &[&str], input: &[u8]) -> Result<String> {
        let (gh, what) = (argv[0] == "gh", format!("`{} {}`", argv[0], argv[1]));
        let (out, why) = Self::heard(self.whose(), argv, input).map_err(|error| {
            if gh && missing(&error) {
                return anyhow::anyhow!(NO_GH);
            }
            error
        })?;
        ensure!(!gh || !signed_out(&out, &why), no_login(&self.tree.dir));
        if !out.success {
            match said(&why) {
                Some(why) => bail!("{what} failed: {why}"),
                None => bail!("{what} failed"),
            }
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    }
    pub fn hub(&self, argv: &[&str], input: &[u8]) -> Result<Value> {
        serde_json::from_str(&self.text(argv, input)?).with_context(|| {
            format!(
                "`{} {}` got an answer that is not GitHub's. A network can want a sign-in of its own",
                argv[0], argv[1]
            )
        })
    }

    /// Signing in to GitHub does not help where the project is not on GitHub.
    fn maybe_elsewhere(&self, d: &Delivery, error: anyhow::Error) -> anyhow::Error {
        let about = known(&self.tree.dir);
        let (sure, place) = about.map_or((false, None), |about| (about.sure, about.place));
        let said = error.to_string();
        if sure || d.opened() || place.is_none() && !said.contains("known GitHub host") {
            return error;
        }
        let what = place.map_or_else(|| self.ship.remote.clone(), |place| place.host);
        anyhow::anyhow!(
            "{}. Spool delivers only to GitHub. If {what} is something else, take `ship` out of improve.json",
            said.trim_end_matches('.')
        )
    }

    pub fn there(&self) -> String {
        format!("refs/remotes/{}/{}", self.ship.remote, self.ship.into)
    }
    pub fn within(&self, a: &str, b: &str) -> Result<bool> {
        Ok(self
            .tree
            .git(&["merge-base", "--is-ancestor", a, b], &[])?
            .success)
    }
    fn has_workflows(&self, commit: &str) -> Result<bool> {
        let out = self.tree.git(
            &["ls-tree", "--name-only", commit, "--", ".github/workflows/"],
            &[],
        )?;
        Ok(out.success && !out.stdout.trim_ascii().is_empty())
    }
    /// Take in a branch from the remote and say where it is. None when it does
    /// not exist there.
    fn fetch(&self, branch: &str) -> Result<Option<String>> {
        let remote = &self.ship.remote;
        let listed = self.run(
            &[
                "git",
                "ls-remote",
                "--exit-code",
                remote,
                &format!("refs/heads/{branch}"),
            ],
            &[],
        )?;
        if !listed.success {
            // An empty answer and an unreachable remote both end here.
            self.text(&["git", "ls-remote", remote, "HEAD"], &[])?;
            return Ok(None);
        }
        // The answer starts with the commit. Often it is already here.
        let there = String::from_utf8_lossy(&listed.stdout);
        let there = there.split_whitespace().next().unwrap_or_default();
        let here = format!("refs/remotes/{remote}/{branch}");
        let known = self
            .tree
            .git(&["rev-parse", "--verify", "--quiet", &here], &[])?;
        if known.success && there.as_bytes() == known.stdout.trim_ascii() {
            return Ok(Some(there.into()));
        }
        let spec = format!("+refs/heads/{branch}:{here}");
        self.text(
            &["git", "fetch", "--quiet", "--no-tags", remote, &spec],
            &[],
        )?;
        complete(&self.tree.dir, there)?;
        Ok(Some(there.into()))
    }

    /// Put a commit on our branch there, in place of what was just seen there
    /// and of nothing newer.
    fn push(&self, branch: &str, commit: &str, seen: Option<&str>, options: &[&str]) -> Result<()> {
        let name = format!("refs/heads/{branch}");
        let lease = format!("--force-with-lease={name}:{}", seen.unwrap_or_default());
        let spec = format!("{commit}:{name}");
        // `push.followTags` and `push.recurseSubmodules` of the person would send more along.
        let alone = ["--no-follow-tags", "--recurse-submodules=no"];
        let argv = [
            &["git", "push", "--quiet"][..],
            &alone,
            options,
            &[&lease, &self.ship.remote, &spec],
        ];
        self.text(&argv.concat(), &[]).map(|_| ())
    }

    fn pull(
        &self,
        repo: &[&str],
        branch: &str,
        state: &str,
        base: Option<&str>,
    ) -> Result<Option<Value>> {
        let args = [
            "gh",
            "pr",
            "list",
            "--head",
            branch,
            "--state",
            state,
            "--json",
            "number,url,isCrossRepository,baseRefName,state,author,body",
        ];
        let base = base.map(|base| ["--base", base]);
        let known = self.hub(
            &[&args[..], repo, base.as_ref().map_or(&[], |args| &args[..])].concat(),
            &[],
        )?;
        Ok(known
            .as_array()
            .context("missing pull requests")?
            .iter()
            .find(|p| p["isCrossRepository"] == false)
            .cloned())
    }

    fn open(&self, repo: &[&str], branch: &str, title: &str, body: &str) -> Result<(u64, String)> {
        let args = [
            "gh",
            "pr",
            "create",
            "--head",
            branch,
            "--base",
            self.target(),
            "--title",
            title,
            "--body-file",
            "-",
        ];
        let made = self.text(&[&args[..], repo].concat(), body.as_bytes())?;
        let url = made.lines().last().context("missing address")?.trim();
        let number = url
            .rsplit('/')
            .next()
            .and_then(|n| n.parse().ok())
            .context("missing number")?;
        Ok((number, url.into()))
    }

    /// The repository for repairs that were tested at `base`, and where its branch is now. Others
    /// merge while a repair is tested, so the branch may have moved on.
    pub(super) fn repair_repo(&self, base: &str) -> Result<(String, String)> {
        let origin = self.text(&["git", "remote", "get-url", self.remote()], &[])?;
        let push = self.text(
            &["git", "remote", "get-url", "--push", "--all", self.remote()],
            &[],
        )?;
        ensure!(
            origin == push,
            "repair delivery needs one matching origin fetch and push URL"
        );
        let tip = self.fetch(self.target())?.unwrap_or_default();
        ensure!(
            tip == base || (!tip.is_empty() && self.within(base, &tip)?),
            "repair delivery needs the tested baseline at origin/{}",
            self.target()
        );
        let name = self.text(&["gh", "repo", "view", "--json", "url", "--", &origin], &[])?;
        let info: Value = serde_json::from_str(&name)?;
        let (_, repo) = info["url"]
            .as_str()
            .and_then(|url| url.split_once("://"))
            .context("missing repository URL")?;
        Ok((repo.trim_end_matches('/').into(), tip))
    }

    /// Whether this Spool pushed what is on a repair branch now, and nobody after it.
    fn pushed_repair(&self, receipt: &str, seen: &str) -> Result<bool> {
        let pushed = ["rev-parse", "--verify", "--quiet", receipt];
        let pushed = self.tree.git(&pushed, &[])?;
        Ok(pushed.success && pushed.stdout.trim_ascii() == seen.as_bytes())
    }

    /// What the repair on a branch is of. Somebody can change the title of its pull request.
    fn repair(&self, repo: &str, ecosystem: &str, head: &str) -> Result<Option<Repair>> {
        let name = about(repo, ecosystem, head)?;
        let kept = self.tree.git(&["cat-file", "blob", &name], &[])?;
        Ok(kept
            .success
            .then(|| serde_json::from_slice(&kept.stdout).ok())
            .flatten())
    }

    pub(super) fn keep_repair(
        &self,
        repo: &str,
        ecosystem: &str,
        head: &str,
        repair: &Repair,
    ) -> Result<()> {
        let text = serde_json::to_vec(repair)?;
        let made = self.tree.git(&["hash-object", "-w", "--stdin"], &text)?;
        ensure!(made.success, "cannot keep what a repair is of");
        let made = String::from_utf8(made.stdout)?;
        let name = about(repo, ecosystem, head)?;
        self.tree.text(&["update-ref", &name, made.trim()])?;
        Ok(())
    }

    /// Close the open repairs whose vulnerable version is `gone` from the branch. Another repair
    /// often takes it along. Those that somebody else changed stay open.
    pub(super) fn close_repairs(
        &self,
        repo: &str,
        ecosystem: &str,
        gone: impl Fn(&Repair) -> bool,
    ) -> Result<Vec<Value>> {
        let args = ["gh", "pr", "list", "--state", "open", "--limit", "1000"];
        let fields = "number,title,url,headRefName,headRefOid,isCrossRepository";
        let of = ["--base", self.target(), "--json", fields, "--repo", repo];
        let open = self.hub(&[&args[..], &of].concat(), &[])?;
        let mut closed = Vec::new();
        for row in open.as_array().context("missing pull requests")? {
            let text = |key: &str| row[key].as_str().unwrap_or_default();
            let (title, head) = (text("title"), text("headRefName"));
            if row["isCrossRepository"] != false
                || !head.starts_with(&format!("spool/{ecosystem}-repair-prs/"))
            {
                continue;
            }
            let id = crate::spec::hash(&(repo, head))?;
            let receipt = format!("refs/spool/{ecosystem}-repair-pushes/{id}");
            let repair = self.repair(repo, ecosystem, head)?;
            let Some(mut repair) = repair.filter(&gone) else {
                continue;
            };
            if !self.pushed_repair(&receipt, text("headRefOid"))? {
                continue;
            }
            let number = row["number"].as_u64().context("missing number")?;
            let said = format!(
                "Spool looked at `{}` again and no longer finds this vulnerable version there, so nothing is left to repair here.",
                self.target()
            );
            let number = number.to_string();
            self.text(
                &[
                    "gh",
                    "pr",
                    "close",
                    &number,
                    "--comment",
                    &said,
                    "--repo",
                    repo,
                ],
                &[],
            )?;
            repair.closed = true;
            self.keep_repair(repo, ecosystem, head, &repair)?;
            closed.push(json!({"status":"closed","title":title,"url":text("url")}));
        }
        Ok(closed)
    }

    /// Publish a tested change without updating any pull request or enabling merge.
    pub(super) fn offer_repair(
        &self,
        repo: &str,
        ecosystem: &str,
        branch: &str,
        commit: &str,
        title: &str,
        body: &str,
    ) -> Result<Value> {
        let forge = ["--repo", repo];
        let id = crate::spec::hash(&(repo, branch))?;
        let receipt = format!("refs/spool/{ecosystem}-repair-pushes/{id}");
        let push = |seen: Option<&str>| {
            self.push(branch, commit, seen, &["--no-follow-tags"])?;
            self.tree.text(&["update-ref", &receipt, commit])
        };
        if let Some(mut open) = self.pull(&forge, branch, "all", None)? {
            if open["baseRefName"] != self.target() {
                return Ok(
                    json!({"status":"retargeted","url":open["url"],"base":open["baseRefName"]}),
                );
            }
            // Spool closed it when the version was gone, and now somebody brought that back.
            if open["state"] == "CLOSED"
                && self
                    .repair(repo, ecosystem, branch)?
                    .is_some_and(|repair| repair.closed)
            {
                let number = open["number"].as_u64().context("missing number")?;
                let number = number.to_string();
                let again = ["gh", "pr", "reopen", &number];
                self.text(&[&again[..], &forge].concat(), &[])?;
                open["state"] = json!("OPEN");
            }
            // Repairs change the same lockfile, so what is merged can shut out the others for good.
            // Nobody else's commit is replaced, and nothing that still fits.
            if open["state"] == "OPEN"
                && let Some(seen) = self.fetch(branch)?.filter(|seen| seen != commit)
                && self.pushed_repair(&receipt, &seen)?
                && self.clashes(&json!("UNKNOWN"), &seen)?
            {
                let number = open["number"].as_u64().context("missing number")?;
                let number = number.to_string();
                let edit = ["gh", "pr", "edit", &number, "--title", title];
                let edit = [&edit[..], &["--body-file", "-"], &forge].concat();
                self.text(&edit, body.as_bytes())?;
                push(Some(&seen))?;
                return Ok(json!({"status":"renewed","url":open["url"]}));
            }
            return Ok(json!({"status":"already_opened","url":open["url"]}));
        }
        let seen = self.fetch(branch)?;
        if seen.as_deref() != Some(commit) {
            if let Some(seen) = &seen {
                ensure!(
                    self.pushed_repair(&receipt, seen)?,
                    "remote repair branch {branch} has a different commit"
                );
            }
            push(seen.as_deref())?;
        }
        let (_, url) = self.open(&forge, branch, title, body)?;
        Ok(json!({"status":"opened","url":url}))
    }

    /// Take in the branch that changes are merged into.
    pub fn fetch_target(&self) -> Result<()> {
        ensure!(
            self.fetch(&self.ship.into)?.is_some(),
            "{} has no branch {}. Set `into` in `ship` to the branch there that changes are merged into",
            self.ship.remote,
            self.ship.into
        );
        Ok(())
    }

    /// Whether this commit no longer fits what they have there. GitHub works that
    /// out only when asked, and again after each merge. Until then Git tells here.
    fn clashes(&self, said: &Value, head: &str) -> Result<bool> {
        if said != "UNKNOWN" {
            return Ok(said == "CONFLICTING");
        }
        self.fetch_target()?;
        let args = ["merge-tree", "--write-tree", &self.there(), head];
        // It has no answer without that commit, or before Git 2.38.
        Ok(self.tree.git(&args, &[])?.code == Some(1))
    }

    /// Merge a request if this is its newest commit. Where the project takes no merge commits, all
    /// of it becomes one, with this text or else with what GitHub writes.
    pub fn merge(&self, number: &str, head: &str, text: Option<&str>) -> Result<()> {
        let go = |way: &[&str], input: &str| {
            let argv = ["gh", "pr", "merge", number, "--match-head-commit", head];
            self.text(&[&argv[..], way].concat(), input.as_bytes())
        };
        // A rule for a linear history says it in other words, and these are in both.
        let only_squash =
            |error: &anyhow::Error| error.to_string().to_lowercase().contains("merge commits");
        match go(&["--merge"], "") {
            Err(error) if only_squash(&error) => match text {
                // By itself GitHub could say all that the branch ever had.
                Some(text) => go(&["--squash", "--body-file", "-"], text),
                None => go(&["--squash"], ""),
            },
            done => done,
        }?;
        Ok(())
    }

    /// Whether GitHub refused a merge only because others merged since. A branch can have the rule
    /// that each request needs the newest commit first, and its checks with that.
    fn behind(&self, number: &str, head: &str, refused: &anyhow::Error) -> Result<bool> {
        // Before GitHub has worked out how it stands, it is asked and refuses in other words.
        let state = ["gh", "pr", "view", number, "--json", "mergeStateStatus"];
        let old = refused.to_string().contains("not up to date")
            || self
                .hub(&state, &[])
                .is_ok_and(|now| now["mergeStateStatus"] == "BEHIND");
        if old {
            self.fetch_target()?;
        }
        Ok(old && !self.within(&self.there(), head)?)
    }

    /// Whether GitHub will still merge this request by itself.
    pub fn queued(&self, number: &str) -> Result<bool> {
        const ASK: &str = "query=query($owner:String!,$name:String!,$number:Int!){repository(owner:$owner,name:$name){pullRequest(number:$number){isInMergeQueue autoMergeRequest{enabledAt}}}}";
        let number = format!("number={number}");
        let argv = [
            &["gh", "api", "graphql", "-F", "owner={owner}"][..],
            &["-F", "name={repo}", "-F", &number, "-f", ASK],
            &["--jq", ".data.repository.pullRequest"],
        ];
        let now = self.hub(&argv.concat(), &[])?;
        Ok(now["isInMergeQueue"] == true || !now["autoMergeRequest"].is_null())
    }

    /// Take in what has changed on GitHub before preparing the next delivery.
    fn prepare(&self, d: &mut Delivery) -> Result<(Option<String>, Vec<String>)> {
        let mut seen = self.fetch(d.branch(self.tree))?;
        // What someone else added to either branch is kept, and checked too.
        // What was sent or tried there last is our own.
        if let Some(theirs) = seen.clone().filter(|c| !d.sent(c)) {
            if self.shares(d, &theirs, None)? {
                self.part(d)?;
                seen = self.fetch(d.branch(self.tree))?;
            } else {
                ensure!(
                    self.brings_back(d, &theirs)?.is_empty(),
                    "{} on GitHub has commits of somebody else, and also what was taken out of {} by force. Save what you need of it and delete it there",
                    d.branch(self.tree),
                    self.ship.into
                );
                self.tree.take(&theirs)?;
            }
        }
        let left = self.tree.take(&self.there())?;
        // It may have landed with only the quick ones, and now all of them count.
        if !self.tree.elsewhere && !self.tree.failing(&self.tree.head()?, &[])?.is_empty() {
            self.tree.sift(&self.there())?;
        }
        Ok((seen, left))
    }

    /// Whether another factory works on our branch there, which then ends with the commit `seen`.
    /// Its changes can also be our own from before this record was lost or put back to an older
    /// one. So they count only if the request is somebody else's, or once more of them come.
    fn shares(&self, d: &mut Delivery, seen: &str, open: Option<&Value>) -> Result<bool> {
        let at = store::now();
        let met = d.met.take_if(|(since, _)| !store::went_by(*since, DAY, at));
        if let Some(met) = met.as_ref().filter(|(_, last)| last == seen) {
            d.met = Some(met.clone());
            return Ok(false);
        }
        if !strange(self.tree, self.log, &self.there(), seen)? {
            d.met = met;
            return Ok(false);
        }
        d.met = Some((at, seen.into()));
        let listed = match open {
            Some(_) => None,
            None => self.pull(&[], d.branch(self.tree), "open", Some(self.target()))?,
        };
        let by = open
            .or(listed.as_ref())
            .map(|open| &open["author"]["login"]);
        // An app has no such name, and then only time can tell.
        let me = || {
            self.text(&["gh", "api", "user", "--jq", ".login"], &[])
                .ok()
        };
        let other = by.and_then(Value::as_str).is_some_and(|by| {
            me().is_some_and(|me| !me.is_empty() && !me.eq_ignore_ascii_case(by))
        });
        Ok(other || met.is_some())
    }

    /// Leave our branch there, with its request, to the other factory. Two that push to one undo
    /// each other's search for a change that fails. Ours go on with a branch of their own.
    fn part(&self, d: &mut Delivery) -> Result<()> {
        if !d.out.is_empty() {
            self.closed(d, "")?;
        }
        let head = self.tree.head()?;
        let own = format!("{}-", self.tree.branch);
        // It can have one from before its record was lost.
        let all = [
            "git",
            "ls-remote",
            "--heads",
            self.remote(),
            &format!("{own}*"),
        ];
        let all = self.text(&all, &[])?;
        let mut all = all
            .lines()
            .filter_map(|row| row.split_once("\trefs/heads/"));
        let known = |commit: &str| {
            let there = self.within(commit, &self.there()).unwrap_or(true);
            !there && self.within(commit, &head).unwrap_or(false)
        };
        let known = all.find(|(commit, _)| known(commit));
        let name = known.map_or_else(|| format!("{own}{}", &head[..6]), |(_, name)| name.into());
        eprintln!(
            "another Spool has {} on GitHub, so this one goes on with {name}",
            d.branch(self.tree)
        );
        self.leave_foreign(d);
        (d.branch, d.met) = (Some(name), None);
        Ok(())
    }

    /// What this commit would bring back that somebody took out of the branch there by
    /// force, by its titles.
    fn brings_back(&self, d: &Delivery, commit: &str) -> Result<BTreeSet<String>> {
        let back = taken_out(self.tree, &self.there(), &d.rewritten, commit)?;
        let title = |text: &str| line(text.lines().next().unwrap_or_default(), 100);
        Ok(back.iter().map(|text| title(text)).collect())
    }

    /// Look at where the branch there is, and whether nothing may go out because ours still
    /// has what somebody took out of that one by force.
    fn held(&self, d: &mut Delivery) -> Result<bool> {
        let there = self.there();
        let now = self.tree.text(&["rev-parse", &there])?;
        let before = d.seen.replace((there, now.clone()));
        let before = before.filter(|(name, _)| Some(name) == d.seen.as_ref().map(|(name, _)| name));
        d.rewritten.extend(before.map(|(_, was)| was));
        // It is in there: nobody rewrote it, or somebody put it back. What Git does not have
        // any more is on no branch here.
        let mut rewritten = std::mem::take(&mut d.rewritten);
        rewritten.retain(|was| {
            self.tree
                .git(&["cat-file", "-e", was], &[])
                .is_ok_and(|o| o.success)
        });
        for was in rewritten {
            if !self.within(&was, &now)? {
                d.rewritten.push(was);
            }
        }
        let titles = Vec::from_iter(self.brings_back(d, "HEAD")?);
        if titles.is_empty() {
            if d.held.take().is_some() {
                d.why = None;
            }
            return Ok(false);
        }
        let here = self.brings_back(d, "main-worktree/HEAD");
        let here = here.is_ok_and(|back| !back.is_empty());
        d.why = Some(format!(
            "Somebody rewrote {} on GitHub, and {}{} still has what was taken out: {}",
            self.ship.into,
            self.tree.branch,
            if here { ", like your own folder," } else { "" },
            titles.join(", ")
        ));
        let since = d.held.take().map_or_else(store::now, |held| held.since);
        d.held = Some(Held {
            since,
            titles,
            here,
        });
        Ok(true)
    }

    /// Send all that is ready.
    fn send(&self, d: &mut Delivery) -> Result<()> {
        if d.blame.is_none() {
            d.newest = None;
        }
        self.send_less(d)
    }

    /// Once something was left out, send only the rest of the same changes.
    fn send_less(&self, d: &mut Delivery) -> Result<()> {
        if d.blame.is_some() || self.held(d)? {
            return Ok(());
        }
        let (seen, left) = self.prepare(d)?;
        // What somebody else added to it is on our branch now, on top of all.
        if d.out.is_empty() || seen.as_ref().is_some_and(|commit| !d.sent(commit)) {
            d.newest = None;
        }
        let newest = self.tree.head()?;
        let mut head = self.same(d, &d.gone())?;
        let range = format!("{}..{head}", self.there());
        if d.newest.is_some() && self.tree.made(&range)?.is_empty() {
            // Nothing of it is left, so the others take its place.
            d.newest = None;
            head = self.rest(d)?;
        }
        if let Some(red) = &d.red {
            let already = !d.commit.is_empty()
                && !self
                    .tree
                    .left_out(&format!("{}..{head}", d.commit))?
                    .is_empty();
            if !d.out.is_empty() || !left.is_empty() || already {
                let ids = red.ids.clone();
                let Some(checked) = self.check_rest(d, head, &ids)? else {
                    return Ok(());
                };
                head = checked;
            }
        }
        self.send_head(d, &head, seen.as_deref())?;
        d.newest.get_or_insert(newest);
        Ok(())
    }

    /// Prove the remainder before asking GitHub to check it again.
    fn check_rest(
        &self,
        d: &mut Delivery,
        mut head: String,
        ids: &[String],
    ) -> Result<Option<String>> {
        let base = self.there();
        let state = |head: &str| {
            let files = self
                .tree
                .text(&["rev-parse", &base, &format!("{head}^{{tree}}")])?;
            Ok::<_, anyhow::Error>(format!("{files}\n{}", ids.join(" ")).replace('\n', " "))
        };
        // The same fails the same way. It is tried again now and then, but not each time.
        let known = d.unsent.as_ref().map(|(_, state)| state.clone());
        if let Some((at, had)) = &d.unsent
            && !store::went_by(*at, RETRY.as_secs(), store::now())
            && *had == state(&head)?
        {
            d.stage = Stage::Failing;
            d.end_search();
            d.again = true;
            return Ok(None);
        }
        loop {
            let failing = self.tree.delivery_checks(&head, ids)?;
            if failing.is_empty() {
                if self.brought_back(d)? {
                    head = self.same(d, &d.gone())?;
                    continue;
                }
                return Ok(Some(head));
            }
            let fixes = failing.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>();
            let fixes = checks::mends(&self.tree.dir, &fixes)?;
            if !fixes.is_empty() {
                if d.newest.take().is_some() {
                    // That goes on top of all that is here.
                    head = self.same(d, &d.gone())?;
                    continue;
                }
                let patch = self.tree.mended(&head, &fixes)?;
                if !patch.is_empty() {
                    let tree = self.tree.beside("delivery", &head)?;
                    if let Some(fixed) = tree
                        .stack(&head, &[(patch, ORDER.into())], false)?
                        .pop()
                        .flatten()
                    {
                        let remaining = tree.delivery_checks(&fixed, ids)?;
                        if remaining.is_empty() {
                            self.tree.advance(&self.tree.head()?, &fixed)?;
                            return Ok(Some(fixed));
                        }
                    }
                }
            }
            let range = format!("{base}..{head}");
            let made = self.tree.made(&range)?;
            let own = || {
                made.iter()
                    .filter(|(_, text)| text.contains("\nSpool-Job: "))
                    .map(|(change, _)| change)
            };
            // A log also names what is innocent. If what it pointed at is gone and the
            // same check still fails, only trying tells.
            let wrong = failing
                .iter()
                .find(|(id, _)| d.out.iter().any(|out| out.guessed(id)));
            if let Some(wrong) = wrong {
                d.out.retain(|out| !out.guessed(&wrong.0));
                let whole = self.same(d, &d.gone())?;
                let state = state(&whole)?;
                let new = known.as_ref() != Some(&state);
                return Ok(d.ask(&base, &whole, vec![wrong.clone()], state, new));
            }
            let n = d.out.len();
            for (id, said) in &failing {
                let found = self.tree.test_change(said, &range, own())?;
                let found = match found {
                    Some(found) => Some(found),
                    None => {
                        let since = self
                            .tree
                            .text(&["merge-base", &base, &head])
                            .unwrap_or_else(|_| base.to_owned());
                        self.tree.pointed(said, &head, &since, own())?
                    }
                };
                if let Some(change) = found {
                    d.exclude(Out {
                        change: change.clone(),
                        why: format!("{}: {said}", still_fails(id)),
                        guess: true,
                        check: Some(id.clone()),
                        here: vec![],
                        proven: false,
                        over: false,
                    });
                }
            }
            if d.out.len() == n {
                // One wrong change can hide the next one that fails the same check, and a request
                // that no longer fits comes here before anything was found.
                let state = state(&head)?;
                let new = known.as_ref() != Some(&state);
                return Ok(d.ask(&base, &head, failing, state, new));
            }
            head = self.same(d, &d.gone())?;
        }
    }

    /// A change that broke a check when it came can have been mended by a later one, and then
    /// only something else breaks it now. So where several had to go for one check, each of
    /// them has to fail it beside all that goes out. Says whether one of them came back.
    fn brought_back(&self, d: &mut Delivery) -> Result<bool> {
        for at in 0..d.out.len() {
            let one = d.out[at].clone();
            if one.here.is_empty() || one.proven {
                continue;
            }
            if d.out.iter().any(|other| one.shares(other)) {
                let others = d.out.iter().map(|out| &out.change);
                let others: Vec<_> = others.filter(|c| **c != one.change).cloned().collect();
                let with = self.same(d, &others)?;
                if self.tree.delivery_checks(&with, &one.here)?.is_empty() {
                    d.out.remove(at);
                    // They proved it without this one.
                    for other in d.out.iter_mut().filter(|other| one.shares(other)) {
                        other.proven = false;
                    }
                    return Ok(true);
                }
            }
            // The only one for its check failed it when all the rest was there.
            d.out[at].proven = true;
        }
        Ok(false)
    }

    fn send_head(&self, d: &mut Delivery, head: &str, seen: Option<&str>) -> Result<()> {
        let branch = &d.branch(self.tree).to_owned();
        let made = self.tree.made(&format!("{}..{head}", self.there()))?;
        if made.is_empty() && !d.out.is_empty() {
            // There is none while this only changes its branch.
            if let Some(number) = d.number {
                let (number, said) = (number.to_string(), self.reasons(d));
                self.text(&["gh", "pr", "close", &number, "--comment", &said], &[])?;
            }
            return self.closed(d, "Every change in it failed a check.");
        }
        let old = !self.brings_back(d, &d.commit)?.is_empty();
        self.push(branch, head, seen, &[])?;
        if made.is_empty() && old {
            // Its request would only bring back what was taken out.
            if let Some(open) = self.pull(&[], branch, "open", Some(self.target()))? {
                let number = open["number"]
                    .as_u64()
                    .context("missing number")?
                    .to_string();
                let said = format!(
                    "Nothing of this is left that {} does not have.",
                    self.target()
                );
                self.text(&["gh", "pr", "close", &number, "--comment", &said], &[])?;
            }
            (d.stage, d.commit, d.why) = (Stage::Idle, head.into(), None);
            return Ok(());
        }
        let open = self.pull(&[], branch, "open", Some(self.target()))?;
        let before = open.as_ref().and_then(|open| open["body"].as_str());
        let ours = seen.is_some_and(|seen| d.sent(seen));
        let (title, body) = self.words(&made, before.unwrap_or_default(), ours);
        if let Some(open) = open {
            d.number = open["number"].as_u64();
            d.url = open["url"].as_str().map(str::to_owned);
            let number = d.number.context("missing number")?.to_string();
            self.text(
                &[
                    "gh",
                    "pr",
                    "edit",
                    &number,
                    "--title",
                    &title,
                    "--body-file",
                    "-",
                ],
                body.as_bytes(),
            )?;
        } else {
            let (number, url) = self.open(&[], branch, &title, &body)?;
            if d.number != Some(number) {
                d.red = None;
                d.asked = 0;
            }
            d.number = Some(number);
            d.url = Some(url);
        }
        d.stage = Stage::Checking;
        d.at = store::now();
        d.commit = head.into();
        d.why = None;
        d.again = false;
        d.search = None;
        d.tried.clear();
        d.unchecked = !self.tree.elsewhere;
        d.queued = false;
        Ok(())
    }

    /// Title and body of the request for these changes. `Closes` is written
    /// here, not in the commits, because a change left out later stays in the
    /// history, and an issue edited after the request went out must not close.
    ///
    /// What another Spool made is in none of our records, so what the request said about its
    /// issues stays. `ours` says that we wrote it.
    fn words(&self, made: &[(String, String)], before: &str, ours: bool) -> (String, String) {
        let first = made.first().and_then(|(_, text)| text.lines().next());
        let title = match (first, made.len()) {
            (None, _) => "Bring the branches together".into(),
            (Some(one), 1) => one.to_owned(),
            (Some(one), all) => format!("{one} and {} more", all - 1),
        };
        let mut body = "Written and tested by Spool.".to_owned();
        // First, where a long text cannot push it out.
        for (commit, _) in made {
            let change = self
                .log
                .iter()
                .find(|c| c.commit.as_deref() == Some(commit));
            // Taken back since then, also if that only goes out with the next request.
            let kept = |c: &&Change| !self.log.iter().any(|other| other.takes_back(&c.job));
            if let Some((issue, more)) = change.filter(kept).and_then(|c| Some((c.issue?, c.more)))
            {
                let word = if more { "Part of" } else { "Closes" };
                let says = format!("\n\n{word} #{issue}");
                if !body.contains(&says) {
                    body.push_str(&says);
                }
            }
        }
        let known = |commit: &String| self.log.iter().any(|c| c.commit.as_ref() == Some(commit));
        let others = made
            .iter()
            .filter(|(_, text)| text.contains("\nSpool-Job: "));
        if others.clone().any(|(commit, _)| !known(commit)) {
            let head = before.split("\n### ").next().unwrap_or_default();
            let from = if ours { THEIRS } else { "" };
            let head = head.split_once(from).map_or("", |(_, rest)| rest);
            let own = |line: &str| {
                let issue = line.rsplit_once('#').and_then(|(_, n)| n.parse().ok());
                issue.is_none_or(|n| self.log.iter().any(|c| c.issue == Some(n)))
            };
            let kept = head.lines().map(str::trim);
            let kept = kept.filter(|line| {
                ["Closes #", "Part of #"]
                    .iter()
                    .any(|w| line.starts_with(w))
            });
            let kept: Vec<_> = kept.filter(|line| !own(line)).collect();
            if !kept.is_empty() {
                body.push_str(&format!("\n\n{THEIRS}\n\n{}", kept.join("\n\n")));
            }
        }
        for (_, text) in made {
            body.push_str("\n\n### ");
            body.push_str(text);
        }
        shorten(&mut body, 60_000);
        (title, body)
    }

    /// Rewrite the open request from the log as it is now, without sending a
    /// new commit or starting the checks again.
    fn refresh(&self, d: &Delivery, head: &str, before: &Value) -> Result<String> {
        let made = self.waiting(d, head)?;
        let before = before.as_str().unwrap_or_default();
        let (title, body) = self.words(&made, before, d.sent(head));
        let number = d.number.context("missing number")?.to_string();
        self.text(
            &[
                "gh",
                "pr",
                "edit",
                &number,
                "--title",
                &title,
                "--body-file",
                "-",
            ],
            body.as_bytes(),
        )?;
        Ok(body)
    }

    /// The checks in an answer about a pull request, without those to ignore.
    pub fn seen<'v>(&self, now: &'v Value) -> Result<Seen<'v>> {
        let head = now["headRefOid"].as_str().context("missing commit")?;
        let all = now["statusCheckRollup"]
            .as_array()
            .context("missing checks")?;
        let ignored = |c: &&Value| self.ship.ignore.iter().any(|name| name == named(c));
        let (ignored, checks): (Vec<_>, Vec<_>) = all.iter().partition(ignored);
        let excused = ignored.into_iter().filter(|c| running(c)).filter_map(run);
        let excused = excused.collect();
        Ok(Seen {
            head,
            checks,
            excused,
        })
    }

    /// The branch without what was left out, as the commit that goes out.
    fn rest(&self, d: &Delivery) -> Result<String> {
        self.tree.without(&self.there(), &d.gone())
    }

    /// The branch without these, and without what landed here since the request began.
    fn same(&self, d: &Delivery, out: &[String]) -> Result<String> {
        let (there, head) = (self.there(), self.tree.head()?);
        if let Some(newest) = &d.newest
            && self.within(newest, &head)?
            && !self.tree.made(&format!("{newest}..{head}"))?.is_empty()
        {
            return self.tree.beside("delivery", newest)?.without(&there, out);
        }
        self.tree.without(&there, out)
    }

    /// Why nothing of a request is left.
    fn reasons(&self, d: &Delivery) -> String {
        let mut said = "Every change in this request fails a check.".to_owned();
        for out in &d.out {
            let made = |c: &&Change| c.commit.as_ref() == Some(&out.change);
            let title = self.log.iter().find(made).and_then(|c| c.title.as_deref());
            let title = title.unwrap_or(&out.change);
            // What a check printed on this computer stays on it. A log of GitHub is there.
            let why = match &out.check {
                Some(id) if out.guess => {
                    format!("{} fails, and what it says points at this.", code(id))
                }
                Some(id) => format!("{} fails with it and not without it.", code(id)),
                None => out.why.clone(),
            };
            said.push_str(&unlinked(&format!("\n\n### {title}\n\n{why}")));
        }
        shorten(&mut said, 60_000);
        said
    }

    /// The request is closed. What was left out of it leaves the branch too, and
    /// the rest waits for the next one.
    fn closed(&self, d: &mut Delivery, why: &str) -> Result<()> {
        let rest = self.rest(d)?;
        self.tree.advance(&self.tree.head()?, &rest)?;
        // It is nothing new.
        d.commit = rest;
        d.stage = Stage::Closed;
        d.end_search();
        d.red = None;
        d.why = Some(why.into());
        Ok(())
    }

    /// Whether nothing more will come. A job that waits for another one is not
    /// among the checks until it starts.
    pub fn over(&self, since: u64, seen: &Seen) -> Result<bool> {
        let head = seen.head;
        let path = format!("repos/{{owner}}/{{repo}}/actions/runs?head_sha={head}&per_page=100");
        let states = "[.workflow_runs[] | [(.id | tostring), .status]]";
        let runs = self.hub(&["gh", "api", &path, "--jq", states], &[])?;
        let runs = runs.as_array().context("missing runs")?;
        if runs.is_empty() {
            let workflows = seen.checks.is_empty() && self.has_workflows(head)?;
            let wait = if workflows {
                WORKFLOW_CHECKS_AFTER
            } else {
                NO_CHECKS_AFTER
            };
            return Ok(store::went_by(since, wait, store::now()));
        }
        let excused = |run: &Value| seen.excused.iter().any(|id| run[0] == *id);
        Ok(runs.iter().all(|run| run[1] == "completed" || excused(run)))
    }

    /// Start what failed once more, where GitHub itself runs it.
    fn repeat(&self, bad: &[&Value]) -> Result<bool> {
        let runs: BTreeSet<_> = bad.iter().filter_map(|c| run(c)).collect();
        let mut any = false;
        for id in runs {
            let argv = ["gh", "run", "rerun", id, "--failed"];
            any |= self.run(&argv, &[])?.success;
        }
        Ok(any)
    }

    /// Look on this computer for the change that these checks fail with, while
    /// they run once more there. That takes no run from GitHub. None if the log
    /// names no check that could run here.
    fn here(
        &self,
        d: &Delivery,
        bad: &[&Value],
    ) -> Result<Option<JoinHandle<Result<Option<Search>>>>> {
        let ids = failed_across_jobs(bad.iter().map(|c| self.log(c)));
        if ids.is_empty() {
            return Ok(None);
        }
        let Some(mut search) = self.search(d, bad)? else {
            return Ok(None);
        };
        let tree = Tree {
            elsewhere: false,
            ..self.tree.clone()
        };
        let head = d.commit.clone();
        Ok(Some(crate::transport::apart(move || {
            let mut line = search.line(&tree, &head)?;
            let mut fails = |search: &mut Search, n: usize| {
                let state = search.state(&tree, &mut line, n)?;
                Ok::<_, anyhow::Error>(!tree.failing(&state, &ids)?.is_empty())
            };
            // Only there, or only now and then.
            let all = search.high;
            if !fails(&mut search, all)? {
                return Ok(None);
            }
            while search.low < search.high {
                let at = search.next();
                if fails(&mut search, at)? {
                    search.high = at;
                } else {
                    search.low = at + 1;
                }
            }
            search.here = ids;
            // Without any change it can be this computer that is to blame.
            Ok((search.high > 0).then_some(search))
        })))
    }

    /// What it builds on, and which of these checks did not fail there before
    /// any of it came. The others are nobody's fault here.
    fn new_failures<'v>(
        &self,
        d: &Delivery,
        bad: &[&'v Value],
    ) -> Result<(String, Vec<&'v Value>)> {
        let base = self.tree.text(&["merge-base", &self.there(), &d.commit])?;
        let red = self.fails_on(&base)?;
        let mut bad = bad.to_vec();
        bad.retain(|c| !red.lines().any(|name| name == named(c)));
        Ok((base, bad))
    }

    /// The names of the checks that failed on this commit, one in each line. Some say so as a
    /// status of the commit.
    pub(super) fn fails_on(&self, commit: &str) -> Result<String> {
        let failed = |what: &str, red: &str| {
            let path = format!("repos/{{owner}}/{{repo}}/commits/{commit}/{what}?per_page=100");
            self.text(&["gh", "api", &path, "--paginate", "--jq", red], &[])
        };
        let runs = ".check_runs[] | select(.conclusion == \"failure\") | .name";
        let said = ".statuses[] | select(.state == \"failure\" or .state == \"error\") | .context";
        Ok(failed("check-runs", runs)? + "\n" + &failed("status", said)?)
    }

    /// Whether the open request failed for so long that one repair of all of it is due.
    fn stuck(&self, d: &Delivery) -> bool {
        let Some(red) = d.red.as_ref().filter(|red| red.repair.is_none()) else {
            return false;
        };
        self.repair_due(d, red)
    }

    fn repair_due(&self, d: &Delivery, red: &Red) -> bool {
        // What repairs the branch it goes to repairs the request too, and is not asked twice.
        let same = |theirs: &&Red| red.names.iter().all(|name| theirs.names.contains(name));
        let theirs = d.theirs.as_ref().filter(same);
        let asked = theirs.and_then(|theirs| theirs.repair.as_ref());
        let sent = || self.within(&self.tree.head()?, &d.commit);
        if asked.is_some_and(|r| !r.done || r.why.is_none() && !sent().unwrap_or(true)) {
            return false;
        }
        let fail_too = || {
            let there = self.tree.text(&["rev-parse", "--verify", &self.there()]);
            let there = there.and_then(|there| self.fails_on(&there));
            there.is_ok_and(|there| red.names.iter().all(|n| there.lines().any(|t| t == n)))
        };
        let waited = store::now().saturating_sub(red.since);
        waited > STUCK_AFTER || waited > STUCK_THERE_TOO && asked.is_none() && fail_too()
    }

    /// The changes that the logs of these checks point at.
    fn suspects(&self, d: &Delivery, bad: &[&Value]) -> Result<Vec<Out>> {
        let (base, bad) = self.new_failures(d, bad)?;
        let mut made = self.tree.made(&format!("{base}..{}", d.commit))?;
        // What somebody else pushed there is not for us to take back.
        made.retain(|(_, text)| text.contains("\nSpool-Job: "));
        let mut out = vec![];
        for check in bad {
            for (id, said) in self.faults(check) {
                let made = made.iter().map(|(c, _)| c);
                if let Some(change) = self.tree.pointed(&said, &d.commit, &base, made)? {
                    out.push(Out {
                        change: change.clone(),
                        why: why(named(check), &said),
                        guess: true,
                        check: id,
                        here: vec![],
                        proven: false,
                        over: false,
                    });
                }
            }
        }
        Ok(out)
    }

    /// Let the project's own tools repair what failed there, once and on all of
    /// it, beside the loop. Then nobody is to blame. Returns false when they
    /// cannot, or could not.
    fn mend(&self, d: &mut Delivery, bad: &[&Value], watch: &mut Watch) -> Result<bool> {
        if watch
            .mend
            .as_ref()
            .is_none_or(|(sent, _)| *sent != d.commit)
        {
            let ids = d.red.as_ref().map(|r| r.ids.as_slice()).unwrap_or_default();
            let ids = checks::mends(&self.tree.dir, ids)?;
            let (tree, commit) = (self.tree.clone(), d.commit.clone());
            let run = (!ids.is_empty())
                .then(|| crate::transport::apart(move || tree.mended(&commit, &ids)));
            watch.mend = Some((d.commit.clone(), run));
        }
        let run = watch.mend.as_mut().and_then(|(_, run)| run.take());
        let Some(run) = run else {
            return Ok(false);
        };
        if !run.is_finished() {
            watch.mend = Some((d.commit.clone(), Some(run)));
            d.why = Some(format!(
                "{} failed on GitHub. Repairing it on this computer",
                named(bad[0])
            ));
            return Ok(true);
        }
        let Ok(Ok(patch)) = run.join() else {
            return Ok(false);
        };
        let ids = d.red.as_ref().map(|r| r.ids.as_slice()).unwrap_or_default();
        let fix = checks::mends(&self.tree.dir, ids)?;
        let landing = self.tree.land((patch, ORDER.into()), |commit| {
            let failing = self.tree.delivery_checks(commit, &fix)?;
            Ok(failing.into_iter().map(|(id, _)| id).collect())
        })?;
        if !matches!(landing, Landing::Landed(_)) {
            return Ok(false);
        }
        self.send(d)?;
        Ok(true)
    }

    /// Send the rest without these.
    fn leave(&self, d: &mut Delivery, out: Vec<Out>) -> Result<()> {
        for one in out {
            d.exclude(one);
        }
        self.send_less(d)
    }

    /// What to try to find the change that these checks fail with. None when
    /// that would lead nowhere.
    fn search(&self, d: &Delivery, bad: &[&Value]) -> Result<Option<Search>> {
        let (base, bad) = self.new_failures(d, bad)?;
        if bad.is_empty() || d.in_vain.as_ref() == Some(&base) {
            return Ok(None);
        }
        let said = self.said(bad[0]);
        let made = self.tree.every(&format!("{base}..{}", d.commit))?;
        let ids: Vec<_> = made.iter().map(|(change, _)| change.as_str()).collect();
        let files = self.tree.files_of(&ids)?;
        let named_there = |id: &&str| {
            let files = files.get(*id);
            files.is_some_and(|files| files.iter().any(|file| mentions(&said, file)))
        };
        let last = ids.into_iter().filter(named_there);
        let last = last.map(str::to_owned).collect();
        let new = |last| Search::new(self.tree, &base, &d.commit, last);
        let search = match new(last)? {
            // One of the others needs them.
            None => new(vec![])?,
            search => search,
        };
        let checks: BTreeSet<_> = bad.iter().map(|c| named(c).to_owned()).collect();
        Ok(search.map(|search| Search {
            checks: checks.into_iter().collect(),
            said,
            ..search
        }))
    }

    /// Take in how a try of the search went. Then start the next one or end it.
    fn narrow(&self, d: &mut Delivery, seen: Option<&Seen>) -> Result<()> {
        let search = d.search.as_mut().context("missing search")?;
        let at = search.next();
        let answered = |s: &&Seen| search.low < search.high && s.head == search.steps[at];
        if let Some(seen) = seen.filter(answered) {
            let mine = |c: &&&Value| search.checks.iter().any(|name| name == named(c));
            let mine: Vec<_> = seen.checks.iter().filter(mine).collect();
            let missing = |name: &String| !mine.iter().any(|c| name == named(c));
            if mine.iter().any(|c| failed(c)) {
                search.high = at;
            } else if mine.iter().any(|c| running(c))
                // It can still come. Or it has nothing to do without the change.
                || search.checks.iter().any(missing) && !self.over(d.at, seen)?
            {
                return Ok(());
            } else {
                search.low = at + 1;
            }
        }
        let failed = search.checks.join(", ");
        if search.low < search.high {
            let at = search.next();
            let branch = d.branch.as_ref().unwrap_or(&self.tree.branch);
            let there = self.fetch(branch)?;
            let known = |c: &String| *c == d.commit || search.steps.contains(c);
            // GitHub can take the branch away after a merge.
            let ours = there.as_ref().map_or(d.number.is_none(), known);
            if !ours {
                // Somebody added something. All of it is checked once more.
                return self.send(d);
            }
            let left = count(search.high + 1 - search.low.max(1));
            d.why = Some(format!(
                "{failed} failed on GitHub. Looking for the cause among {left}"
            ));
            if search.steps[at].is_empty() {
                let mut line = search.line(self.tree, &d.commit)?;
                search.state(self.tree, &mut line, at)?;
                search.part(self.tree, &line, &d.commit, at)?;
                // It goes out the next time, when it is on record as ours. Then a restart in
                // between does not take it for somebody else's work.
                if seen.is_some() || d.number.is_none() {
                    return Ok(());
                }
            }
            let next = &search.steps[at];
            // GitHub can be slow to show what is there already.
            if there.as_ref() != Some(next) {
                self.push(branch, next, there.as_deref(), &[])?;
                d.at = store::now();
            }
            if d.number.is_none() {
                // The last part was merged, and the rest needs a request of its own.
                let made = self.waiting(d, &d.commit)?;
                let (title, body) = self.words(&made, "", true);
                let (number, url) = match self.pull(&[], branch, "open", Some(self.target()))? {
                    Some(open) => (
                        open["number"].as_u64().context("missing number")?,
                        open["url"].as_str().unwrap_or_default().to_owned(),
                    ),
                    None => self.open(&[], branch, &title, &body)?,
                };
                (d.number, d.url) = (Some(number), Some(url));
            }
            return Ok(());
        }
        let why = why(&failed, &search.said);
        let (base, here) = (search.base.clone(), search.here.clone());
        let made = self.tree.every(&format!("{base}..{}", d.commit))?;
        // What was put on last to get there, or nothing.
        let line = search.line(self.tree, &d.commit)?;
        let last = search.change(&line, search.high);
        let found = made.into_iter().find(|(id, _)| Some(id) == last);
        // What somebody else pushed there is not for us to take back.
        let Some((change, _)) = found.filter(|(_, text)| text.contains("\nSpool-Job: ")) else {
            self.send(d)?;
            d.in_vain = Some(base);
            d.again = true;
            return Ok(());
        };
        self.fetch(&self.ship.into)?;
        let out = Out {
            change,
            why,
            guess: false,
            check: None,
            here,
            proven: false,
            over: false,
        };
        self.leave(d, vec![out])
    }

    /// The changes up to this commit that are not there yet, also where a part of them was
    /// merged with other commits.
    fn waiting(&self, d: &Delivery, head: &str) -> Result<Vec<(String, String)>> {
        let mut made = self.tree.made(&format!("{}..{head}", self.there()))?;
        if d.search.is_some() {
            let arrived = self.tree.arrivals(&format!("{}..HEAD", self.there()))?;
            made.retain(|(id, _)| !arrived.iter().any(|one| one.changes.contains(id)));
        }
        Ok(made)
    }

    /// Whether the part that a search looks at can be merged. None while nobody knows it yet.
    fn part_passes(&self, d: &Delivery, seen: &Seen) -> Result<Option<bool>> {
        let search = d.search.as_ref().context("missing search")?;
        let looked = search.low < search.high && search.steps[search.next()] == seen.head;
        if d.queued {
            return Ok(Some(true));
        }
        if !looked
            || search.whole_only
            || search.part_of(seen.head).is_none()
            || seen.checks.is_empty()
            || !seen.bad().is_empty()
        {
            return Ok(Some(false));
        }
        if seen.checks.iter().any(|c| running(c)) || !self.over(d.at, seen)? {
            // The search itself needs only some of them.
            return Ok((store::now() >= d.at + OTHERS_AFTER).then_some(false));
        }
        Ok(Some(true))
    }

    /// A part of the open request was merged, and the search goes on in the rest.
    fn part_merged(
        &self,
        d: &mut Delivery,
        part: usize,
        commit: &str,
        squashed: bool,
    ) -> Result<()> {
        let tree = self.tree;
        let files = |commit: &str| tree.text(&["rev-parse", &format!("{commit}^{{tree}}")]);
        let search = d.search.as_mut().context("missing search")?;
        let head = &search.steps[part];
        let left = tree.left_out(&format!("{}..{head}", search.base))?;
        for out in &mut d.out {
            out.over = left.lines().any(|id| id == out.change);
        }
        // Where somebody else merged too, a later part must not take that back.
        if files(commit)? == files(head)? {
            search.from = Some(commit.into());
        }
        (search.merged, search.low) = (part, search.low.max(part + 1));
        if squashed {
            // What the request began with does not know of this merge.
            d.newest = None;
        }
        (d.number, d.url, d.queued) = (None, None, false);
        self.landed(d, commit);
        Ok(())
    }

    /// What the steps of a check wrote that failed.
    fn log(&self, check: &Value) -> String {
        let link = check["detailsUrl"].as_str().unwrap_or_default();
        let job = link
            .rsplit("/job/")
            .next()
            .filter(|j| *j != link && j.bytes().all(|b| b.is_ascii_digit()));
        job.and_then(|j| {
            self.run(&["gh", "run", "view", "--job", j, "--log-failed"], &[])
                .ok()
        })
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
    }

    fn check_ids(&self, bad: &[&Value]) -> Vec<String> {
        let mut ids = BTreeSet::new();
        for check in bad {
            let log = self.log(check);
            let progress = checks::failed(&log);
            if progress.is_empty() {
                ids.insert(named(check).to_owned());
            }
            ids.extend(progress);
            if let Some(report) = report(&check_lines(&log)) {
                ids.extend(
                    report["failed"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|row| row["id"].as_str().map(str::to_owned)),
                );
            }
        }
        ids.into_iter().collect()
    }

    fn observe_red(&self, d: &mut Delivery, head: &str, bad: &[&Value]) {
        let names: BTreeSet<_> = bad.iter().map(|c| named(c).to_owned()).collect();
        let names: Vec<_> = names.into_iter().collect();
        if let Some(red) = &mut d.red
            && red.names == names
        {
            if red.head != head {
                red.head = head.into();
                red.ids = self.check_ids(bad);
            }
        } else {
            d.asked = 0;
            d.red = Some(Red {
                names,
                since: store::now(),
                head: head.into(),
                ids: self.check_ids(bad),
                ..Red::default()
            });
        }
    }

    /// What the checks say about the branch that requests go to. None while they say nothing.
    pub(super) fn checked_there(&self) -> Result<Option<There>> {
        Ok(self.answers_there()?.0)
    }

    /// The same, and the checks that run there now and never ended on one of these commits.
    pub(super) fn answers_there(&self) -> Result<(Option<There>, BTreeSet<String>)> {
        let range = ["rev-list", "--first-parent", "--max-count=10"];
        let made = self.tree.text(&[&range[..], &[&self.there()]].concat())?;
        let made: Vec<_> = made.lines().collect();
        // The newest answer of each check counts, because the one of the newest commit can
        // still be on its way. What a green commit does not have fails nowhere.
        let mut last: BTreeMap<String, (usize, Value)> = BTreeMap::new();
        let mut waits = BTreeSet::new();
        let mut base = made.len().saturating_sub(1);
        for (at, commit) in made.iter().enumerate() {
            let path = format!("repos/{{owner}}/{{repo}}/commits/{commit}/check-runs?per_page=100");
            let form = ".check_runs[] | {name, conclusion, detailsUrl: .details_url}";
            let runs = self.text(&["gh", "api", &path, "--paginate", "--jq", form], &[])?;
            let (mut any, mut green) = (false, true);
            for run in runs.lines() {
                let run: Map<String, Value> = serde_json::from_str(run)?;
                let mut run = Value::Object(run);
                let name = named(&run).to_owned();
                if self.ship.ignore.contains(&name) {
                    continue;
                }
                let end = run["conclusion"].as_str().unwrap_or_default();
                run["conclusion"] = json!(end.to_uppercase());
                any = true;
                // One that somebody or a newer push ended says nothing.
                let silent = running(&run) || result(&run) == "CANCELLED";
                green &= !silent && !failed(&run);
                if silent {
                    if running(&run) && !last.contains_key(&name) {
                        waits.insert(name);
                    }
                } else if last
                    .get(&name)
                    .is_none_or(|(other, had)| *other == at && !failed(had))
                {
                    last.insert(name, (at, run));
                }
            }
            if any && green {
                base = at;
                break;
            }
        }
        let mut open = waits.clone();
        open.retain(|name| !last.contains_key(name));
        if last.is_empty() {
            return Ok((None, open));
        }
        last.retain(|_, (_, run)| failed(run));
        let Some(head) = last.values().map(|(at, _)| *at).min() else {
            return Ok((Some(There::Passes), open));
        };
        let fails = There::Fails {
            head: made[head].into(),
            base: made[base].into(),
            waits: last.keys().any(|name| waits.contains(name)),
            bad: last.into_values().map(|(_, run)| run).collect(),
        };
        Ok((Some(fails), open))
    }

    /// Look whether what they have there fails its checks. Often a part repairs that, or a
    /// person does. While no request is open to show it, one repair of all of it is due after
    /// as long as for a request that fails the same, because no part may have a file for it.
    fn guard(&self, q: &Queue, d: &mut Delivery, granted: &mut u64) -> Result<()> {
        let Some(there) = self.checked_there()? else {
            return Ok(());
        };
        let (head, base, bad, waits) = match there {
            There::Passes => {
                // An agent that has begun is told so where its repair would land.
                if let Some(red) = d.theirs.as_mut().filter(|red| red.repairing()) {
                    withdraw(q, red, granted)?;
                }
                d.theirs.take_if(|red| !red.repairing());
                return Ok(());
            }
            There::Fails {
                head,
                base,
                bad,
                waits,
            } => (head, base, bad, waits),
        };
        let bad = Vec::from_iter(&bad);
        let names: BTreeSet<_> = bad.iter().map(|c| named(c).to_owned()).collect();
        let had = |red: &Red| red.names.iter().filter(|n| names.contains(*n)).count();
        if let Some(red) = d.theirs.as_mut().filter(|red| red.repairing()) {
            // Its repair is about what failed when it was asked for.
            if had(red) > 0 || !withdraw(q, red, granted)? {
                return Ok(());
            }
            d.theirs = None;
        }
        let old = d.theirs.take();
        let mut red = match old {
            // One check less asks for no other repair.
            Some(red)
                if had(&red) == names.len()
                    && (red.repair.is_some() || red.names.len() == names.len()) =>
            {
                red
            }
            old => {
                let old = old.filter(|red| red.repair.is_none() && had(red) > 0);
                Red {
                    names: names.into_iter().collect(),
                    since: old.as_ref().map_or_else(store::now, |red| red.since),
                    first: old.and_then(|red| red.first).or(Some(head.clone())),
                    ..Red::default()
                }
            }
        };
        if red.head != head {
            red.ids = self.check_ids(&bad);
            red.head.clone_from(&head);
        }
        let waited = store::now().saturating_sub(red.since);
        // Whoever pushed since then may have repaired it. Where that failed too, or takes too
        // long, nobody waits for the next one.
        let hopes = waits && red.first.as_ref() == Some(&head) && waited <= STUCK_AFTER;
        let quiet = matches!(d.stage, Stage::Idle | Stage::Closed);
        let mut made = Ok(());
        if quiet && red.repair.is_none() && waited > STUCK_THERE_TOO && !hopes {
            // What waits here to go out may have repaired it, or a part of it.
            made = self.rest(d).and_then(|here| {
                let repair = repair::Request::there(&here, &base, &bad);
                red.repair = Some(repair);
                if self.repaired(&here, &self.there(), &red.ids)? {
                    self.tree.advance(&self.tree.head()?, &here)?;
                    red.repair = red.repair.take().map(|repair| repair.unneeded(here));
                }
                Ok(())
            });
        }
        if let Some(repair) = red.repair.as_mut() {
            let there = |commit: &String| self.has(&head, commit).unwrap_or(false);
            if repair.landed.take_if(|commit| there(commit)).is_some() {
                repair.why = Some("Its repair is there and did not help".into());
                // Then an agent is asked after all.
                red.repair.take_if(|repair| !repair.asked());
            }
        }
        d.theirs = Some(red);
        made
    }

    /// Whether these checks pass here on the one commit and not on the other. A part may have
    /// repaired them, and that goes out with the next request. Only a check that fails here
    /// too can tell.
    fn repaired(&self, head: &str, before: &str, ids: &[String]) -> Result<bool> {
        let work = self.tree.beside("delivery-repair", head)?;
        Ok(work.delivery_checks(head, ids)?.is_empty()
            && !work.delivery_checks(before, ids)?.is_empty())
    }

    fn repair_stuck(
        &self,
        q: &Queue,
        d: &mut Delivery,
        head: &str,
        bad: &[&Value],
        can_retry: bool,
    ) -> Result<bool> {
        let Some(red) = &d.red else {
            return Ok(false);
        };
        let retry = can_retry
            && !d.held()
            && red.unanswered.is_none()
            && red.refused.is_none()
            && red
                .repair
                .as_ref()
                .is_some_and(|request| request.unanswered(q, head));
        if (red.repair.is_none() || retry) && self.repair_due(d, red) {
            self.fetch_target()?;
            let candidate = if self.within(&self.there(), head)? {
                head.to_owned()
            } else if retry {
                // Wait for the full request checked on top of the current target.
                return Ok(false);
            } else {
                self.rest(d)?
            };
            let next = repair::Request::new(self, head, &candidate, bad)?;
            let red = d.red.as_mut().expect("recorded failed checks");
            if let Some(before) = &red.repair {
                if !before.changed(self, &next)? {
                    return Ok(false);
                }
                red.unanswered = red.repair.take().map(Box::new);
            }
            red.repair = Some(next);
        }
        let red = d.red.as_ref().expect("recorded failed checks");
        if let Some(why) = red.repair_status() {
            d.stage = Stage::Failing;
            d.why = Some(why);
            return Ok(true);
        }
        Ok(false)
    }

    /// Whether what they have there goes out before the repair that a request waits for. An
    /// agent that has begun gets the request as it was. One that has not would only repair
    /// what may work by now. So its job is cancelled, and what that was granted is free again.
    fn cured(&self, q: &Queue, d: &mut Delivery, granted: &mut u64) -> Result<bool> {
        let Some(red) = d.red.as_mut().filter(|red| red.repairing()) else {
            return Ok(false);
        };
        let there = self.tree.text(&["rev-parse", "--verify", &self.there()])?;
        if self.within(&there, &d.commit)? {
            return Ok(false);
        }
        let repair = json!(red.repair);
        let mut cured = repair["base"] != there.as_str();
        if let Some(job) = repair["job"].as_str() {
            let Ok(entry) = q.get(job) else {
                return Ok(false);
            };
            // Where others merge every few minutes, they always have something new there. So
            // what they had when the job was made leaves an agent an hour to begin.
            cured |= store::now() >= entry.submitted_ns / 1_000_000_000 + STUCK_AFTER;
        }
        Ok(cured && withdraw(q, red, granted)?)
    }

    /// What the log of a failed check says about it, as one line of text.
    fn said(&self, check: &Value) -> String {
        let faults = self.faults(check).into_iter().map(|(_, said)| said);
        let mut text = faults.collect::<Vec<_>>().join(" | ");
        shorten(&mut text, 1400);
        text
    }

    /// The same, one for each of ours that failed in it. A job runs many of them,
    /// and each can be the fault of another change. The name of each comes first.
    fn faults(&self, check: &Value) -> Vec<(Option<String>, String)> {
        let lines = check_lines(&self.log(check));
        if let Some(report) = report(&lines) {
            let failed = report["failed"].as_array().into_iter().flatten();
            let ends: Vec<_> = failed
                .filter_map(|f| Some((&f["id"], f["end"].as_str()?)))
                .map(|(id, end)| {
                    let said = reason(&Vec::from_iter(end.lines()));
                    (id.as_str().map(str::to_owned), said)
                })
                .collect();
            if !ends.is_empty() {
                return ends;
            }
        }
        vec![(None, reason(&lines))]
    }

    /// The commit that a request ended with, if it was merged without its commits.
    fn squashed<'v>(&self, number: u64, now: &'v Value, merge: &str) -> Result<Option<&'v str>> {
        let head = now["headRefOid"].as_str().unwrap_or_default();
        let here = || self.tree.git(&["cat-file", "-e", head], &[]);
        if !head.is_empty() && !here()?.success {
            // Somebody else added to it, and its branch may be gone.
            let there = format!("refs/pull/{number}/head");
            let fetch = [
                "git",
                "fetch",
                "--quiet",
                "--no-tags",
                self.remote(),
                &there,
            ];
            self.run(&fetch, &[])?;
        }
        // It can also have gone to another branch than ours do.
        let squashed = !head.is_empty()
            && here()?.success
            && self.within(merge, &self.there())?
            && !self.within(head, merge)?;
        Ok(squashed.then_some(head))
    }

    /// Whether a commit there has this change, also with another commit.
    fn has(&self, commit: &str, change: &String) -> Result<bool> {
        if self.within(change, commit)? {
            return Ok(true);
        }
        let arrived = self.tree.arrivals(&format!("{commit}..HEAD"))?;
        let mut with = arrived.iter().filter(|one| one.changes.contains(change));
        Ok(with.any(|one| self.within(&one.with, commit).unwrap_or(false)))
    }

    /// Write down how long these changes were under way until the merge, and whether every
    /// check had passed.
    fn arrived(&self, d: &mut Delivery, range: &str, passed: bool) -> Result<()> {
        d.wait(false);
        let times = std::mem::take(&mut d.sent);
        // One that was open before this was measured says nothing.
        ensure!(!times.is_empty(), "nobody knows when it was sent");
        let sent = Sent {
            times: &times,
            queued: d.queued_seconds.unwrap_or(0),
            merged: store::now(),
            request: d.url.as_deref(),
            passed,
        };
        let state = self.dir.ancestors().nth(2).context("missing state")?;
        for (_, text) in self.tree.made(range)? {
            let job = text
                .lines()
                .find_map(|line| line.strip_prefix("Spool-Job: "));
            if let Some(change) = self.log.iter().find(|c| Some(c.job.as_str()) == job) {
                change.arrived(state, &self.ship.into, Some(sent))?;
            }
        }
        Ok(())
    }

    /// Whether the request of our number is one of somebody else, because the project now has
    /// another repository. One that only got another name still has our commit.
    fn foreign(&self, d: &Delivery, now: &Value) -> bool {
        let other = now["headRefName"]
            .as_str()
            .is_some_and(|branch| branch != d.branch(self.tree));
        let head = now["headRefOid"].as_str().unwrap_or_default();
        let moved = match (now["url"].as_str(), &d.url) {
            (Some(url), Some(ours)) => !url.eq_ignore_ascii_case(ours),
            _ => false,
        };
        other || moved && !d.sent(head)
    }

    /// Forget a request that is not ours, so the next step opens one of our own.
    fn leave_foreign(&self, d: &mut Delivery) {
        d.stage = Stage::Idle;
        d.newest = None;
        d.end_search();
        (d.number, d.url, d.red, d.why) = (None, None, None, None);
        (d.again, d.queued) = (false, false);
        d.commit.clear();
    }

    /// Take in that the pull request was merged, if it was.
    fn merged(&self, d: &mut Delivery, now: &Value) -> Result<bool> {
        if now["state"] != "MERGED" {
            return Ok(false);
        }
        let commit = now["mergeCommit"]["oid"]
            .as_str()
            .context("missing merge commit")?;
        self.fetch(&self.ship.into)?;
        ensure!(
            self.within(commit, &self.there())?,
            "the reported merge is not on the delivery target"
        );
        let squashed = self.squashed(d.number.context("missing number")?, now, commit)?;
        let range = match squashed {
            Some(head) => format!("{commit}..{head}"),
            None => format!("{commit}^1..{commit}"),
        };
        let passed = self.seen(now).is_ok_and(|seen| seen.passed(d.unchecked));
        let head = now["headRefOid"].as_str().unwrap_or_default();
        let part = d.search.as_ref().and_then(|search| {
            let part = search.part_of(head)?;
            (part < search.low || d.queued && part == search.next()).then_some(part)
        });
        let times = part.map(|_| d.sent.clone());
        _ = self.arrived(d, &range, passed);
        if let Some(head) = squashed {
            self.tree.settle(commit, head)?;
        }
        self.tree.take(&self.there())?;
        if let Some(part) = part {
            d.sent = times.unwrap_or_default();
            self.part_merged(d, part, commit, squashed.is_some())?;
            return Ok(true);
        }
        d.stage = Stage::Idle;
        d.queued = false;
        d.why = None;
        d.end_search();
        d.red = None;
        d.newest = None;
        self.landed(d, commit);
        Ok(true)
    }

    fn request_state(&self, number: &str) -> Result<Value> {
        let what =
            "state,url,headRefName,headRefOid,mergeCommit,mergeable,statusCheckRollup,author,body";
        self.hub(&["gh", "pr", "view", number, "--json", what], &[])
    }

    /// An old failed request may already have merged while another repair was under way.
    /// Check before sending again, without treating that merge as passing checks.
    fn merged_before_resend(&self, d: &mut Delivery) -> Result<bool> {
        let number = d.number.context("missing number")?.to_string();
        let now = self.request_state(&number)?;
        if self.foreign(d, &now) || now["state"] != "MERGED" {
            return Ok(false);
        }
        let merge = now["mergeCommit"]["oid"]
            .as_str()
            .context("missing merge commit")?;
        ensure!(
            !d.commit.is_empty()
                && (now["headRefOid"].as_str() == Some(d.commit.as_str())
                    || self.within(&d.commit, merge)?),
            "the reported merge does not match what was sent"
        );
        self.merged(d, &now)
    }

    /// Look at the open pull request. Returns a check that fails there when no
    /// change is known to be the cause.
    fn look(&self, q: &Queue, d: &mut Delivery, watch: &mut Watch) -> Result<Option<Value>> {
        if d.number.is_none() && d.search.is_some() {
            self.narrow(d, None)?;
            return Ok(None);
        }
        let number = d.number.context("missing number")?.to_string();
        let view = || self.request_state(&number);
        let now = view()?;
        if self.foreign(d, &now) {
            // What went out goes out again, as a request of our own there.
            self.leave_foreign(d);
            return Ok(None);
        }
        if self.merged(d, &now)? {
            return Ok(None);
        }
        match now["state"].as_str() {
            Some("CLOSED") => {
                self.closed(d, "Closed on GitHub without merging.")?;
                return Ok(None);
            }
            Some("OPEN") => {}
            _ => bail!("GitHub gave no state for the pull request"),
        }
        let head = now["headRefOid"].as_str().context("missing commit")?;
        if !d.sent(head) {
            self.fetch_target()?;
            self.fetch(d.branch(self.tree))?;
            if self.shares(d, head, Some(&now))? {
                // Ours go out again, as a request of our own.
                self.part(d)?;
                return Ok(None);
            }
        }
        let seen = self.seen(&now)?;
        if self.clashes(&now["mergeable"], head)? {
            // Someone else's merge came in between. Checks do not even start.
            let bad = seen.bad();
            if d.search.is_none() && head == d.commit && !bad.is_empty() {
                self.observe_red(d, head, &bad);
                // A conflict alone cannot justify asking again.
                if self.repair_stuck(q, d, head, &bad, false)? {
                    return Ok(None);
                }
            }
            self.fetch_target()?;
            self.send_less(d)?;
            return Ok(None);
        }
        let all = now["statusCheckRollup"].as_array();
        d.wait(all.is_some_and(|all| queued(all)));
        if d.search.is_some() {
            if self.stuck(d) {
                // A search checks subsets. Put it back together so the repair
                // sees the checks and the exact changes that went out together.
                let branch = d.branch(self.tree);
                let there = self.fetch(branch)?;
                if there.as_ref().is_some_and(|c| d.sent(c)) {
                    self.push(branch, &d.commit, there.as_deref(), &[])?;
                    d.end_search();
                    d.at = store::now();
                } else {
                    self.send(d)?;
                }
                d.again = true;
                return Ok(None);
            }
            match self.part_passes(d, &seen)? {
                None => {}
                Some(true) if self.let_in(d, &now, &seen)? => {}
                Some(_) => self.narrow(d, Some(&seen))?,
            }
            return Ok(None);
        }
        let (head, checks, bad) = (seen.head, &seen.checks, seen.bad());
        d.unchecked &= checks.is_empty();
        // What failed before may have been run again.
        let failing = std::mem::replace(&mut d.stage, Stage::Checking) == Stage::Failing;
        let first = bad.first();
        let failed = first.map(|c| format!("{} failed on GitHub", named(c)));
        let without = || format!("Running without {} that failed there", count(d.out.len()));
        d.why = failed
            .or_else(|| d.again.then(|| AGAIN.to_owned()))
            .or_else(|| (!d.out.is_empty()).then(without));
        let open = checks.iter().find(|c| running(c));
        if let Some(open) = open {
            let late = store::now() >= d.at + LATE_AFTER;
            if late && bad.is_empty() {
                d.why = Some(format!(
                    "{} has not answered. Name it in `ignore` if nothing depends on it.",
                    named(open)
                ));
            }
            if !late || bad.is_empty() {
                return Ok(None);
            }
        } else if !self.over(d.at, &seen)? {
            if checks.is_empty() && self.has_workflows(head)? {
                d.why = Some(format!(
                    "Waiting for GitHub workflow checks to start. If none do, it merges {} minutes after it was sent.",
                    WORKFLOW_CHECKS_AFTER / 60
                ));
            }
            return Ok(None);
        }
        if let Some(first) = first {
            if head == d.commit {
                self.observe_red(d, head, &bad);
                if self.repair_stuck(q, d, head, &bad, true)? {
                    return Ok(None);
                }
            }
            // Not each time it is looked at again, and only for what was sent.
            let ours = !failing && head == d.commit;
            if ours && self.mend(d, &bad, watch)? {
                return Ok(None);
            }
            // The branch it began from fails the same checks. Another run would say so once more,
            // and what repairs them may be here by now.
            let theirs = ours
                && self
                    .new_failures(d, &bad)
                    .is_ok_and(|(_, new)| new.is_empty());
            if !failing && !theirs && !std::mem::replace(&mut d.again, true) {
                // A change whose own test fails there gets no second try.
                if ours
                    && let Ok(out) = self.suspects(d, &bad)
                    && !out.is_empty()
                {
                    d.again = false;
                    self.leave(d, out)?;
                    return Ok(None);
                }
                if ours && let Ok(Some(run)) = self.here(d, &bad) {
                    watch.here = Some((d.commit.clone(), run));
                }
                if self.repeat(&bad)? {
                    d.at = store::now();
                    d.why = Some(AGAIN.into());
                    return Ok(None);
                }
            }
            if ours
                && watch
                    .here
                    .as_ref()
                    .is_some_and(|(sent, _)| *sent == d.commit)
            {
                d.why = Some(format!(
                    "{} failed on GitHub. Looking for the cause on this computer",
                    named(first)
                ));
                return Ok(None);
            }
            if ours && let Some(search) = self.search(d, &bad)? {
                d.search = Some(search);
                // Their branch can be protected against what a search does to it.
                if self.narrow(d, None).is_ok() {
                    return Ok(None);
                }
                d.end_search();
            }
            d.stage = Stage::Failing;
            return Ok(Some((*first).clone()));
        }
        d.why = None;
        d.red = None;
        if checks.is_empty() && !d.unchecked {
            // Nobody has looked at all of it yet, so that happens here first.
            let tree = Tree {
                elsewhere: false,
                ..self.tree.clone()
            };
            if head != d.commit {
                Hub {
                    tree: &tree,
                    ..*self
                }
                .send(d)?;
            } else {
                d.why = Some("GitHub ran no check, so all of them run here first".into());
                watch.all.get_or_insert_with(|| {
                    let sent = d.commit.clone();
                    let run = move || Ok(tree.failing(&sent, &[])?.is_empty());
                    (d.commit.clone(), crate::transport::apart(run))
                });
            }
            return Ok(None);
        }
        self.let_in(d, &now, &seen)?;
        Ok(None)
    }

    /// Merge this request, now that all its checks have passed. Where that is only a part of what
    /// waits, it says whether that goes on. If not, the search does.
    fn let_in(&self, d: &mut Delivery, now: &Value, seen: &Seen) -> Result<bool> {
        let (head, part) = (seen.head, d.search.is_some());
        let number = d.number.context("missing number")?.to_string();
        let view = || self.request_state(&number);
        let whole_only = |d: &mut Delivery| {
            d.queued = false;
            if let Some(search) = &mut d.search {
                search.whole_only = true;
            }
            Ok(false)
        };
        if d.queued {
            if self.queued(&number)? {
                // The queue merges later. Keep Closes in step with the issues.
                self.refresh(d, head, &now["body"])?;
                d.why = Some("In GitHub's merge queue".into());
            } else {
                let now = view()?;
                if self.foreign(d, &now) {
                    self.leave_foreign(d);
                } else if !self.merged(d, &now)? {
                    if part {
                        return whole_only(d);
                    }
                    // The queue gave it back, because a check failed together with what
                    // landed before it. Taken in, that shows on the request itself.
                    self.fetch_target()?;
                    self.send_less(d)?;
                }
            }
            return Ok(true);
        }
        if self.doubted(d, head)? {
            return Ok(!part);
        }
        // Somebody can have rewritten the branch there since this went out.
        self.fetch_target()?;
        if self.held(d)? {
            return Ok(true);
        }
        if !self.brings_back(d, head)?.is_empty() {
            self.send(d)?;
            return Ok(true);
        }
        // The issue may have been edited since the request went out. GitHub
        // closes whatever the merged text still names.
        let body = self.refresh(d, head, &now["body"])?;
        // Only the exact commit whose checks were read here.
        if let Err(error) = self.merge(&number, head, Some(&body)) {
            if part {
                return whole_only(d);
            }
            if !self.behind(&number, head, &error)? {
                return Err(error);
            }
            self.send(d)?;
            return Ok(true);
        }
        d.queued = true;
        // Mostly it is merged by now. If not, the next look will tell.
        _ = view().and_then(|now| self.merged(d, &now));
        Ok(true)
    }

    /// Whether a repair in this request can have made a test quiet, and still waits for a judge
    /// or for what repairs or takes back that.
    fn doubted(&self, d: &mut Delivery, head: &str) -> Result<bool> {
        for change in self.log.iter().filter(|c| c.read_first) {
            let Some(commit) = change.commit.as_deref() else {
                continue;
            };
            if !self.tree.within(commit, head)? {
                continue;
            }
            let better =
                |c: &&Change| c.state == State::Landed && c.repairs.as_ref() == Some(&change.job);
            let better = self
                .log
                .iter()
                .rfind(better)
                .and_then(|c| c.commit.as_deref());
            let why = if change.unread() {
                "A judge reads the repair of this request before it is merged, because it changes what a test says."
            } else if change.judged_by.is_none() {
                "Nobody could judge the repair of this request, and it changes what a test says. Read it, and then merge the request or close it."
            } else if change.fault.is_none() {
                continue;
            } else if let Some(better) = better {
                if self.tree.within(better, head)? {
                    continue;
                }
                self.send(d)?;
                return Ok(true);
            } else {
                "A judge found a fault in the repair of this request, so that is repaired or taken back first."
            };
            d.why = Some(why.into());
            return Ok(true);
        }
        Ok(false)
    }

    /// Whether a judge has read every change in this commit, and what was wrong
    /// with one is repaired in it too.
    fn sound(&self, commit: &str) -> Result<bool> {
        let all = self.tree.text(&["rev-list", commit])?;
        let mut all: BTreeSet<_> = all.lines().collect();
        let arrived = self.tree.arrivals(&format!("{commit}..HEAD"))?;
        for one in &arrived {
            if all.contains(&*one.with) {
                all.extend(one.changes.iter().map(String::as_str));
            }
        }
        let within = |c: &&Change| c.commit.as_deref().is_some_and(|c| all.contains(c));
        let log: Vec<_> = self.log.iter().filter(within).cloned().collect();
        Ok(!log.iter().any(|c| c.unread() || look::faulty(&log, c)))
    }

    /// The newest commit there that is `wanted` and has passed all its checks, but none
    /// from before one that is not.
    pub fn green(&self, wanted: impl Fn(&str) -> bool) -> Result<Option<String>> {
        let args = ["git", "rev-list", "--first-parent", "-12", &self.there()];
        let log = self.text(&args, &[])?;
        for commit in log.lines().take_while(|commit| wanted(commit)) {
            let path = format!("repos/{{owner}}/{{repo}}/commits/{commit}/check-runs?per_page=100");
            let each = ".check_runs[] | [.name, .conclusion // \"\"] | @tsv";
            let said = self.text(&["gh", "api", &path, "--paginate", "--jq", each], &[])?;
            let passed = |line: &str| {
                let (name, said) = line.split_once('\t').unwrap_or((line, ""));
                ["success", "skipped", "neutral"].contains(&said)
                    || self.ship.ignore.iter().any(|ignored| ignored == name)
            };
            if !said.is_empty() && said.lines().all(passed) {
                return Ok(Some(commit.into()));
            }
        }
        Ok(None)
    }

    /// A clean copy of a commit, beside the progress of the loop.
    pub fn copy(&self, commit: &str, name: &str) -> Result<PathBuf> {
        let room = self.dir.join(name);
        let path = room.to_str().context("expected a UTF-8 path")?;
        if room.join(".git").exists() {
            transport::project_git(&room, &["reset", "--hard", commit], &[], None)?;
            transport::project_git(&room, &["clean", "-fdq"], &[], None)?;
        } else {
            self.tree
                .text(&["worktree", "add", "--force", "--detach", path, commit])?;
        }
        let at = transport::project_git(&room, &["rev-parse", "HEAD"], &[], None)?;
        ensure!(
            String::from_utf8_lossy(&at.stdout).trim() == commit,
            "cannot prepare what was merged"
        );
        Ok(room)
    }

    /// The follow-up runs in a clean copy of what was merged.
    fn then(&self, commit: &str, dir: &Path) -> Result<JoinHandle<Result<bool>>> {
        let room = self.copy(commit, "shipped")?;
        let keep: Vec<String> = std::env::vars().map(|(name, _)| name).collect();
        let mut command = transport::command(&self.ship.then, &room, &keep)?;
        command.env("SPOOL_COMMIT", commit);
        // It can hand a job to this factory, whatever `spool` its path has.
        command.env("SPOOL_BIN", crate::upkeep::spool()?);
        let log = fs::File::create(dir.join("shipped.log"))?;
        Ok(crate::transport::apart(move || {
            transport::run_logged(command, THEN_MS, log)
        }))
    }
}

/// Take in how the follow-up went, waiting for it if it still runs.
fn ended(d: &mut Delivery, dir: &Path, watch: &mut Watch) {
    let Some((commit, run)) = watch.then.take() else {
        return;
    };
    if matches!(run.join(), Ok(Ok(true))) {
        // A merge that came in the meantime still needs its own.
        d.then = d.then.take().filter(|next| *next != commit);
        d.released = Some(commit.clone());
        d.last = Some((commit, store::now()));
        // A step of the delivery can have failed meanwhile, and that stands.
        let failed = d.failed.as_ref().filter(|_| d.stuck);
        d.why = failed.map(|(_, said)| said.clone());
        d.fails = false;
    } else {
        let log = dir.join("shipped.log");
        d.why = Some(format!("{FOLLOW_UP}: see {}", log.display()));
        d.fails = true;
        watch.next = Some(Instant::now() + RETRY);
    }
}

/// Take in whether all checks passed here, waiting for them if they still run.
fn tried(d: &mut Delivery, watch: &mut Watch) {
    let Some((sent, run)) = watch.all.take() else {
        return;
    };
    watch.next = None;
    let passed = run.join();
    if sent != d.commit || d.stage != Stage::Checking {
        return;
    }
    match passed {
        Ok(Ok(true)) => d.unchecked = true,
        // It goes out once more, without what fails.
        Ok(Ok(false)) => d.commit.clear(),
        Ok(Err(error)) => {
            d.failed(&error);
            d.stuck = true;
            watch.next = Some(Instant::now() + d.pause(store::now()));
        }
        Err(_) => watch.next = Some(Instant::now() + RETRY),
    }
}

/// Take in what a search here found, waiting for it if it still runs.
fn found(d: &mut Delivery, watch: &mut Watch) {
    if let Some((sent, run)) = watch.here.take()
        && let Ok(Ok(Some(search))) = run.join()
        && sent == d.commit
        && d.stage == Stage::Checking
    {
        d.search = Some(search);
    }
}

/// Take in which change is to blame, waiting for the search if it still runs.
fn blamed(d: &mut Delivery, watch: &mut Watch) {
    let Some(run) = watch.blame.take() else {
        return;
    };
    let found = run.join();
    let Some(blame) = d.blame.take() else {
        return;
    };
    match found {
        Ok(Ok(Some(found))) => {
            let found = Some(found);
            d.blame = Some(Blame { found, ..blame });
        }
        Ok(Ok(None)) => d.nobody(&blame.checks, NOBODY),
        // It says nothing about the changes, so the next look begins again.
        Ok(Err(error)) => {
            eprintln!("no search for the change to blame: {error:#}");
            d.unsent = None;
        }
        Err(_) => d.unsent = None,
    }
}

/// Whether everything is checked on GitHub before it is merged. That counts
/// until a request got no checks there, and once it is clear that it goes to GitHub.
pub fn checked(program: &Program, progress: &super::Progress, tree: &Path) -> bool {
    let d = &progress.delivery;
    let there = || d.opened() || known(tree).is_some_and(|about| about.sure || about.bare);
    program.ship.is_some() && !d.unchecked && there()
}

/// Take in background delivery work that has already finished, without starting more.
fn take_finished(d: &mut Delivery, dir: &Path, watch: &mut Watch) {
    if watch
        .then
        .as_ref()
        .is_some_and(|(_, run)| run.is_finished())
    {
        ended(d, dir, watch);
    }
    if watch
        .here
        .as_ref()
        .is_some_and(|(_, run)| run.is_finished())
    {
        found(d, watch);
    }
    if watch.blame.as_ref().is_some_and(JoinHandle::is_finished) {
        blamed(d, watch);
    }
    if watch.all.as_ref().is_some_and(|(_, run)| run.is_finished()) {
        tried(d, watch);
    }
}

/// Take in finished background delivery work while stopping further launches.
/// Returns true when the delivery record changed.
pub fn drain(dir: &Path, progress: &mut super::Progress, watch: &mut Watch) -> bool {
    let mut d = progress.delivery.clone();
    let before = json!(d);
    take_finished(&mut d, dir, watch);
    if watch
        .mend
        .as_ref()
        .is_some_and(|(_, run)| run.as_ref().is_some_and(JoinHandle::is_finished))
        && let Some((_, Some(run))) = watch.mend.take()
    {
        let _ = run.join();
    }
    let changed = json!(d) != before;
    progress.delivery = d;
    changed
}

/// A release or a search that has begun is finished before the loop goes home.
pub fn finish(dir: &Path, progress: &mut super::Progress, watch: &mut Watch) {
    ended(&mut progress.delivery, dir, watch);
    found(&mut progress.delivery, watch);
    blamed(&mut progress.delivery, watch);
    tried(&mut progress.delivery, watch);
    // The next run repairs it again.
    if let Some((_, Some(run))) = watch.mend.take() {
        let _ = run.join();
    }
}

/// What this commit has that was in one of the `rewritten` ends of the branch `there`, and that
/// somebody took out of it by force: what each of these changes says about itself.
fn taken_out(tree: &Tree, there: &str, rewritten: &[String], commit: &str) -> Result<Vec<String>> {
    let mut back = vec![];
    if rewritten.is_empty() || commit.is_empty() {
        return Ok(back);
    }
    let with = tree.made(&format!("{there}..{commit}"))?;
    let with: BTreeSet<_> = with.into_iter().map(|(change, _)| change).collect();
    for was in rewritten {
        // Most of it can be there with other commits. A person looks for the rest.
        let args = ["rev-list", "--cherry-pick", "--right-only", "--no-merges"];
        let only = tree.text(&[&args[..], &[&format!("{there}...{was}")]].concat())?;
        let only: BTreeSet<_> = only.lines().collect();
        let only = |(change, _): &(String, String)| only.contains(change.as_str());
        let mut gone = tree.made(&format!("{there}..{was}"))?;
        gone.retain(|one| with.contains(&one.0));
        // Our own change that is there with another commit may go out again.
        let all = !gone.iter().any(only);
        gone.retain(|one| only(one) || all && jobs(&one.1).next().is_none());
        back.extend(gone.into_iter().map(|(_, text)| text));
    }
    Ok(back)
}

/// Begin our branch anew, if a person said so because of what somebody took out of the
/// one that it goes to. Nothing else may be on its way to it now.
pub fn anew(
    tree: &Tree,
    dir: &Path,
    progress: &mut super::Progress,
    watch: &mut Watch,
) -> Result<bool> {
    let said = dir.join(ANEW);
    if !said.try_exists()? {
        return Ok(false);
    }
    let d = &mut progress.delivery;
    if d.held.is_some() {
        let out = taken_out(tree, &d.there, &d.rewritten, "HEAD").map(|gone| {
            let jobs = gone.iter().flat_map(|text| jobs(text));
            jobs.map(str::to_owned).collect::<BTreeSet<_>>()
        });
        match out.and_then(|out| Ok((tree.anew(&d.there, &out)?, out))) {
            Ok((moved, out)) => {
                for (old, new) in moved {
                    let mut log = progress.log.iter_mut();
                    if let Some(change) = log.find(|c| c.commit.as_ref() == Some(&old)) {
                        if out.contains(&change.job) {
                            // So no agent is asked for the same again.
                            change.turn(State::Refused);
                            change.why = Some(TAKEN_OUT.into());
                        } else if new.is_none() {
                            change.state = State::Overtaken;
                        }
                        change.commit = new;
                    }
                }
                d.end_search();
                (d.held, d.why, d.red) = (None, None, None);
                d.out.clear();
                if d.stage == Stage::Checking {
                    // The open request still has the old ones, so this goes out at once.
                    d.stage = Stage::Failing;
                }
            }
            Err(error) => {
                d.why = Some(line(
                    &format!("The branch did not begin anew: {error}"),
                    400,
                ))
            }
        }
        watch.next = None;
    }
    fs::remove_file(said)?;
    Ok(true)
}

/// Look again right when an agent is due for it, and not up to five minutes later.
fn sooner(next: &mut Option<Instant>, red: Option<&Red>) {
    let red = red.filter(|red| red.repair.is_none());
    let left = |red: &Red| {
        let due = [STUCK_THERE_TOO, STUCK_AFTER].map(|after| red.since + after + 1);
        let now = store::now();
        due.into_iter().find(|due| *due > now).map(|due| due - now)
    };
    if let Some(left) = red.and_then(left) {
        let due = Instant::now() + Duration::from_secs(left);
        *next = next.map(|next| next.min(due));
    }
}

/// Move the delivery one step on. A failure here never stops the improving.
/// Returns true when something changed.
pub fn step(
    q: &Queue,
    program: &Program,
    tree: &Tree,
    dir: &Path,
    progress: &mut super::Progress,
    watch: &mut Watch,
) -> bool {
    let Some(ship) = &program.ship else {
        progress.delivery.there.clear();
        progress.delivery.theirs = None;
        return false;
    };
    let hub = Hub {
        ship,
        tree,
        log: &progress.log,
        dir,
    };
    let mut d = progress.delivery.clone();
    let before = json!(d);
    d.there = hub.there();
    // A person gave it another name since.
    let own = format!("{}-", tree.branch);
    d.branch.take_if(|branch| !branch.starts_with(&own));
    take_finished(&mut d, dir, watch);
    let mended = |(_, run): &(String, Option<Mending>)| {
        let run = run.as_ref();
        run.is_some_and(|run| run.is_finished())
    };
    let due = watch.next.is_none_or(|t| Instant::now() >= t);
    let due = due || watch.mend.as_ref().is_some_and(mended);
    if d.red.is_none() {
        d.blame = None;
    }
    let found = d.blame.take_if(|blame| blame.found.is_some());
    if due || found.is_some() {
        watch.next = Some(Instant::now() + LOOK);
        let failed = (|| {
            if let Some(found) = found.and_then(|blame| blame.found) {
                d.exclude(found);
                d.unsent = None;
                hub.fetch_target()?;
                hub.send_less(&mut d)?;
                return Ok(None);
            }
            if let (Some(commit), None) = (&d.then, &watch.then) {
                watch.then = Some((commit.clone(), hub.then(commit, dir)?));
            }
            // An open request shows the same.
            let quiet = matches!(d.stage, Stage::Idle | Stage::Closed);
            let quiet = quiet && d.held.is_none();
            if (quiet || d.theirs.is_some()) && watch.there.is_none_or(|at| Instant::now() >= at) {
                watch.there = Some(Instant::now() + RETRY);
                // Without an answer nothing else has to wait.
                hub.fetch_target()
                    .and_then(|()| hub.guard(q, &mut d, &mut progress.granted))
                    .unwrap_or_else(|error| eprintln!("checks of {}: {error:#}", ship.into));
            }
            if d.stage == Stage::Checking {
                let failed = hub.look(q, &mut d, watch)?;
                // The next request begins right after a merge, once the log
                // has what was left out.
                if d.stage != Stage::Idle || !d.out.is_empty() {
                    return Ok(failed);
                }
            }
            hub.fetch_target()?;
            if hub.held(&mut d)? {
                // Git compares both whole histories for it.
                watch.next = Some(Instant::now() + RETRY);
                return Ok(None);
            }
            let head = tree.head()?;
            let new = d.more(tree)?;
            let behind = !hub.within(&hub.there(), &head)?;
            let failing = d.stage == Stage::Failing;
            // A pending repair still owns its retry and timeout path. If a
            // finished failed repair cannot be reconciled, retain its reason
            // along with the new read error and do not send blindly.
            let ended = d
                .red
                .as_ref()
                .and_then(|red| red.repair.as_ref())
                .filter(|repair| repair.done && repair.landed.is_none())
                .and_then(|repair| repair.why.clone());
            if failing
                && (new || behind)
                && d.number.is_some()
                && let Some(why) = ended
                && hub.merged_before_resend(&mut d).map_err(|error| {
                    anyhow::anyhow!(
                        "{}; prior request could not be reconciled: {error:#}",
                        line(&why, 180)
                    )
                })?
            {
                return Ok(None);
            }
            let cured = failing && hub.cured(q, &mut d, &mut progress.granted)?;
            // Our branch began anew, and the open request still has the one before.
            let old = failing && !hub.brings_back(&d, &d.commit)?.is_empty();
            if failing && !cured && (d.red.as_ref().is_some_and(Red::repairing) || hub.stuck(&d)) {
                return hub.look(q, &mut d, watch);
            }
            // What came in there since can be the cause, or the cure.
            if cured
                || old
                || failing && (new || behind)
                || new && d.theirs.as_ref().is_some_and(Red::mended)
                || new
                    && (watch.hurry || store::went_by(d.at, ship.every_minutes * 60, store::now()))
            {
                hub.send(&mut d)?;
            } else if failing {
                // It may have been a passing trouble, or run again by someone.
                watch.next = Some(Instant::now() + RETRY);
                return hub.look(q, &mut d, watch);
            } else if !new && behind {
                tree.take(&hub.there())?;
            }
            Ok(None)
        })();
        d.stuck = failed.is_err();
        if !d.stuck
            && let Some((_, said)) = d.failed.take()
            && d.why.as_ref() == Some(&said)
        {
            d.why = None;
        }
        match failed {
            Ok(None) => {}
            // Whoever gets an area again later is asked then.
            Ok(Some(_)) if d.asked != 0 || program.areas.is_empty() => {}
            Ok(Some(bad)) => {
                d.asked = store::now();
                let log = hub.said(&bad);
                let said = format!(
                    "The check {:?} fails on GitHub. Its log says: {log}",
                    named(&bad)
                );
                // Whoever has a file that the log names is asked to make it right,
                // and without a name whoever changed the project last.
                let told = program.areas.iter().filter(|a| {
                    let mut files = a.own();
                    files.any(|f| mentions(&log, f))
                });
                let landed = |a: &&super::Area| {
                    let mine = |c: &Change| c.state == State::Landed && c.area == a.id;
                    progress.log.iter().rposition(mine)
                };
                let told = told.max_by_key(landed).map(|a| a.id.clone());
                let last = progress.log.iter().rev().find(|c| c.state == State::Landed);
                let area = last
                    .map(|c| c.area.clone())
                    .filter(|a| program.area(a).is_some());
                let area = told.or(area);
                let area = area.unwrap_or_else(|| program.areas[0].id.clone());
                let idea = Idea {
                    text: line(&said, 1800),
                    judge: true,
                    urgent: true,
                    at: Some(store::now()),
                    ..Idea::default()
                };
                progress
                    .areas
                    .entry(area)
                    .or_default()
                    .ideas
                    .insert(0, idea);
            }
            Err(error) => {
                d.failed(&hub.maybe_elsewhere(&d, error));
                watch.next = Some(Instant::now() + d.pause(store::now()));
            }
        }
    }
    if let (Some(blame), None) = (&d.blame, &watch.blame) {
        watch.blame = Some(blame.clone().look(tree.clone()));
    }
    sooner(&mut watch.next, d.red.as_ref());
    sooner(&mut watch.there, d.theirs.as_ref());
    if !d.due.is_empty() {
        // The newest one has all that the others have.
        let sound = |commit: &String| hub.sound(commit).unwrap_or(false);
        if let Some(last) = d.due.iter().rposition(sound) {
            d.then = d.due.drain(..=last).next_back();
            watch.next = None;
        }
    }
    let all = matches!(d.stage, Stage::Idle | Stage::Closed);
    let out = std::mem::take(&mut d.out).into_iter();
    let (over, rest): (Vec<_>, Vec<_>) = out.partition(|out| all || out.over);
    d.out = rest;
    // Now the branch is without these.
    for out in over {
        let mut log = progress.log.iter_mut();
        if let Some(change) = log.find(|c| c.commit.as_ref() == Some(&out.change)) {
            if out.guess && !std::mem::replace(&mut change.suspect, true) {
                change.turn(State::Landing);
                change.commit = None;
                change.lines = None;
            } else {
                change.turn(State::Broke);
                change.why = Some(out.why);
            }
        }
        watch.next = None;
    }
    if d.at != progress.delivery.at {
        d.sent.push(d.at);
        (d.queued_seconds, d.queued_at) = (None, None);
        watch.hurry = false;
    }
    // A repair that nobody waits for any more is not begun.
    let had = [&progress.delivery.red, &progress.delivery.theirs];
    for red in had.into_iter().flatten().filter(|red| red.repairing()) {
        let job = |red: &Red| json!(red.repair)["job"].clone();
        let mut has = [&d.red, &d.theirs].into_iter().flatten();
        if !has.any(|other| job(other) == job(red)) {
            // One that an agent has begun goes on, and nobody reads it.
            if let Err(error) = withdraw(q, &mut red.clone(), &mut progress.granted) {
                eprintln!("a repair of the delivery: {error:#}");
            }
        }
    }
    let changed = json!(d) != before;
    progress.delivery = d;
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `gh` would take the project that the fork came from.
    #[test]
    fn what_gh_is_asked_in_a_fork_is_about_the_fork() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let tree = dir.path().join("tree");
        fs::create_dir(&tree)?;
        let git = |args: &[&str]| transport::project_git(&tree, args, &[], None);
        git(&["init", "-q"])?;
        git(&["remote", "add", "origin", "git@github.com:ann/app.git"])?;
        git(&["remote", "add", "upstream", "https://github.com/acme/app"])?;
        let told = |dir: &Path, tool: &str| -> Result<Option<String>> {
            let command = Hub::command(dir, &[tool, "--version"])?;
            let named = ["GH_HOST", "GH_REPO"].map(|name| {
                let mut all = command.get_envs();
                all.find(|(found, _)| *found == name)?.1?.to_str()
            });
            let [Some(host), Some(name)] = named else {
                return Ok(None);
            };
            Ok(Some(format!("{host} {name}")))
        };
        assert_eq!(told(&tree, "gh")?, None);
        goes_to(&tree, "origin")?;
        let ann = Some("github.com ann/app");
        assert_eq!(told(&tree, "gh")?.as_deref(), ann);
        // Other worktrees of the loop lie beside it.
        assert_eq!(told(&dir.path().join("other"), "gh")?.as_deref(), ann);
        assert_eq!(told(&tree, "git")?, None);
        goes_to(&tree, "upstream")?;
        assert_eq!(told(&tree, "gh")?.as_deref(), Some("github.com acme/app"));
        // A company has it on a host of its own.
        git(&[
            "remote",
            "set-url",
            "origin",
            "https://ghe.corp.example/ann/app.git",
        ])?;
        goes_to(&tree, "origin")?;
        let own = Some("ghe.corp.example ann/app");
        assert_eq!(told(&tree, "gh")?.as_deref(), own);
        // Nobody knows what such a name stands for.
        git(&["remote", "set-url", "origin", "hub:ann/app"])?;
        goes_to(&tree, "origin")?;
        assert_eq!(told(&tree, "gh")?, None);
        Ok(())
    }

    /// On a slow line the same part was loaded again every few minutes, and nothing landed.
    #[test]
    fn a_transfer_may_take_long_and_ends_when_nothing_arrives() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let git = |args: &[&str]| transport::project_git(dir.path(), args, &[], None);
        git(&["init", "-q"])?;
        for argv in [
            &["git", "fetch", "--quiet", "origin"][..],
            &["git", "push", "--quiet", "origin"],
            &["git", "-C", "x", "-c", "a=b", "fetch", "origin"],
            &["gh", "repo", "clone", "acme/app"],
        ] {
            assert_eq!(patience(argv, 5), TRANSFER_MS, "{argv:?}");
            let command = Hub::command(dir.path(), argv)?;
            let has = |name: &str, is: &str| {
                let mut all = command.get_envs();
                all.any(|(key, value)| key == name && value.is_some_and(|value| value == is))
            };
            assert!(has("GIT_HTTP_LOW_SPEED_LIMIT", "1") && has("GIT_HTTP_LOW_SPEED_TIME", "120"));
            let mut args = command.get_args().filter_map(|arg| arg.to_str());
            let alive = args.any(|arg| {
                arg.starts_with("core.sshCommand=ssh ") && arg.contains("ServerAliveInterval")
            });
            assert!(alive || argv[0] == "gh", "{command:?}");
        }
        for argv in [
            &["git", "ls-remote", "origin"][..],
            &["gh", "pr", "view", "7"],
        ] {
            assert_eq!(patience(argv, 5), 5, "{argv:?}");
        }
        Ok(())
    }

    #[test]
    fn a_pass_in_another_failed_job_does_not_erase_a_failure() {
        let linux = "Linux 1\tcheck\t2026-01-01T12:00:00.1Z ✗ engine/a 1.0 s\n\
                     ✗ engine/retried 1.0 s\n✓ engine/retried 1.1 s\n✓ engine/b 1.0 s\n";
        let windows = "Windows 1\tcheck\t2026-01-01T12:00:00.2Z ✓ engine/a 1.0 s\n\
                       ✗ engine/b 1.0 s";
        for logs in [[linux, windows], [windows, linux]] {
            assert_eq!(
                failed_across_jobs(logs.map(str::to_owned)),
                ["engine/a", "engine/b"]
            );
        }
        assert_eq!(
            failed_across_jobs([linux.to_owned(), linux.to_owned(), String::new()]),
            ["engine/a"]
        );
        assert!(failed_across_jobs([String::new(), "no check here".into()]).is_empty());
    }

    #[test]
    fn a_step_that_failed_is_soon_tried_again_and_later_every_five_minutes() {
        let mut d = Delivery::default();
        d.failed(&anyhow::anyhow!("`gh pr` failed: HTTP 502: Bad Gateway"));
        let begin = d.failed.as_ref().unwrap().0;
        let (mut waits, mut now) = (vec![], begin);
        while now < begin + 1000 {
            let wait = d.pause(now).as_secs();
            waits.push(wait);
            now += wait;
        }
        assert_eq!(waits, [20, 20, 40, 80, 160, 300, 300, 300]);

        let mut d = Delivery {
            stage: Stage::Checking,
            ..Delivery::default()
        };
        let run = thread::spawn(|| bail!("the disk is full"));
        let mut watch = Watch {
            all: Some((d.commit.clone(), run)),
            ..Watch::default()
        };
        tried(&mut d, &mut watch);
        assert!(watch.next.unwrap() <= Instant::now() + LOOK);
    }

    #[test]
    fn a_release_that_ends_well_keeps_what_a_failed_step_said() {
        let mut watch = Watch::default();
        let mut d = Delivery::default();
        for stuck in [true, false] {
            d.failed(&anyhow::anyhow!("GitHub gives no answer"));
            d.stuck = stuck;
            let run = thread::spawn(|| Ok(true));
            watch.then = Some(("commit".into(), run));
            ended(&mut d, Path::new("."), &mut watch);
            assert_eq!(d.why.is_some(), stuck);
        }
    }

    #[test]
    fn a_delivery_that_reaches_nobody_is_tried_again_and_one_that_never_can_is_not() {
        let open = |said: &str| {
            let mut d = Delivery::default();
            d.failed(&anyhow::anyhow!("{said}"));
            let before = d.open();
            d.stuck = true;
            assert!(!before);
            d.open()
        };
        let git =
            "`git ls-remote` failed: fatal: unable to access 'https://github.com/acme/app/': ";
        for said in [
            NO_ANSWER,
            &format!("{git}Could not resolve host: github.com"),
            &format!("{git}Failed to connect to 127.0.0.1 port 1: Couldn't connect to server"),
            &format!("{git}The requested URL returned error: 502"),
            "`git push` failed: ssh: connect to host github.com port 22: Network is unreachable",
            "`git fetch` failed: kex_exchange_identification: Connection closed by remote host",
            "`gh pr` failed: error connecting to api.github.com",
            "`gh pr` failed: Post \"https://api.github.com/graphql\": EOF",
            "`gh pr` failed: HTTP 503: Service Unavailable",
        ] {
            assert!(open(said), "{said}");
        }
        let timed = "`git push` failed: fatal: unable to access 'https://github.com/acme/connection-timeout/': ";
        for said in [
            NO_GH,
            &no_login(Path::new("nowhere")),
            &format!("{timed}The requested URL returned error: 403"),
            "`git ls-remote` failed: fatal: 'origin' does not appear to be a git repository",
            "`git push` failed: Permission to acme/app.git denied.",
            "`gh pr` failed: HTTP 401: Bad credentials",
        ] {
            assert!(!open(said), "{said}");
        }
    }

    #[test]
    fn a_failure_is_looked_at_again_right_when_an_agent_is_due_for_it() {
        let next = |ago: u64, asked: bool| {
            let mut next = Some(Instant::now() + RETRY);
            let red = Red {
                since: store::now() - ago,
                repair: asked.then(|| repair::Request::there("", "", &[])),
                ..Red::default()
            };
            sooner(&mut next, Some(&red));
            let next = next.unwrap().saturating_duration_since(Instant::now());
            next.as_secs()
        };
        assert!(next(590, false) <= 11);
        assert!(next(400, false) >= 199);
        // Without the same failure there, it is due after an hour.
        assert!(next(3590, false) <= 11);
        // It is too early, over already, or somebody is asked.
        for (ago, asked) in [(10, false), (700, false), (590, true)] {
            assert!(next(ago, asked) >= RETRY.as_secs() - 1);
        }
    }

    #[test]
    fn a_search_makes_a_state_of_a_long_branch_only_when_it_looks_at_it() -> Result<()> {
        let long = crate::queue::tree::tests::Long::new()?;
        let tree = &long.tree;
        let base = tree.head()?;
        long.many("before")?;
        let other = long.change("Needs nobody", &[("shared", "line 10\n => line ten\n")])?;
        let first = long.change("First", &[("shared", "line 30\n => line thirty\n")])?;
        // What landed beside the branch came with one step.
        tree.text(&["switch", "-qc", "side"])?;
        long.change("Beside", &[("beside", "b\n")])?;
        tree.text(&["switch", "-q", "own"])?;
        long.change("Between", &[("shared", "line 50\n => line fifty\n")])?;
        // It needs the first one. Both can come last.
        let second = long.change("Second", &[("shared", "line thirty\n => line 300\n")])?;
        tree.text(&["merge", "-q", "--no-edit", "side"])?;
        long.many("after")?;
        let head = tree.head()?;

        let before = long.objects()?;
        let last = vec![first.clone(), second];
        let mut search = Search::new(tree, &base, &head, last)?.context("they come off")?;
        assert_eq!((search.others, search.low, search.high), (83, 0, 85));
        assert_eq!(search.next(), 83);
        let mut line = search.line(tree, &head)?;
        for (n, title, files, lines) in [
            (0, "No change", 3, [10, 30, 50].as_slice()),
            (40, "Add before39", 43, &[10, 30, 50]),
            (41, "Needs nobody", 43, &[30, 50]),
            (42, "Between", 43, &[30]),
            (43, "Beside", 44, &[30]),
            (83, "Add after39", 84, &[30]),
            (84, "First", 84, &[]),
            (85, "Second", 84, &[300]),
        ] {
            let state = search.state(tree, &mut line, n)?;
            assert_eq!(tree.text(&["show", "-s", "--format=%B", &state])?, title);
            let there = tree.text(&["ls-tree", "--name-only", &state])?;
            assert_eq!(there.lines().count(), files, "{title}");
            let shared = tree.text(&["show", &format!("{state}:shared")])?;
            let there = |n: &&i32| shared.lines().any(|line| line == format!("line {n}"));
            let there: Vec<_> = [10, 30, 50, 300].iter().filter(there).copied().collect();
            assert_eq!(there, lines, "{title}");
            // It has them all from the project's own commit on, and is not made twice.
            tree.text(&["merge-base", "--is-ancestor", &base, &state])?;
            assert_eq!(search.state(tree, &mut line, n)?, state);
        }
        // Not a commit and its files for each of the 85 changes.
        let new = long.objects()? - before;
        assert!(new < 40, "{new}");
        assert_eq!(tree.head()?, head);
        assert_eq!(tree.text(&["status", "--porcelain"])?, "");

        // Alone, the first one cannot.
        assert!(Search::new(tree, &base, &head, vec![first, other])?.is_none());
        assert_eq!(tree.head()?, head);

        // One that a merge left out is in none of the states, so it is not looked at.
        long.change("Clash", &[("notes", "one\n => ours\n")])?;
        let base = long.upstream(&[("notes", "one\n => theirs\n")])?;
        assert_eq!(tree.take(&base)?.len(), 1);
        let search = Search::new(tree, &base, &tree.head()?, vec![])?.context("a search")?;
        assert_eq!(search.high, 85);
        Ok(())
    }

    /// To Git the branch still has what somebody squashed, and the project does not.
    #[test]
    fn a_search_after_a_squash_looks_only_at_what_came_later() -> Result<()> {
        let long = crate::queue::tree::tests::Long::new()?;
        let tree = &long.tree;
        long.change("First", &[("shared", "line 10\n => line ten\n")])?;
        let sent = long.change("Second", &[("new", "new\n")])?;
        // It builds on the first one, and is here before the squash is.
        let early = long.change("Early", &[("shared", "line ten\n => line 10.0\n")])?;
        let with = [("shared", "line 10\n => line ten\n"), ("new", "new\n")];
        long.upstream(&[with[0], with[1], ("theirs", "t\n")])?;
        let with = tree.text(&["rev-parse", "main"])?;
        tree.settle(&with, &sent)?;
        let late = long.change("Late", &[("late", "l\n")])?;
        let base = long.upstream(&[("more", "m\n")])?;
        tree.take(&base)?;
        let head = tree.head()?;
        let made = tree.made(&format!("{base}..{head}"))?;
        let made: Vec<_> = made.iter().map(|(commit, _)| commit).collect();
        assert_eq!(made, [&early, &late]);

        let mut search = Search::new(tree, &base, &head, vec![])?.context("a search")?;
        let mut line = search.line(tree, &head)?;
        for (n, files, ten) in [(0, 0, "ten"), (1, 0, "10.0"), (2, 1, "10.0")] {
            let state = search.state(tree, &mut line, n)?;
            let there = tree.text(&["ls-tree", "--name-only", &state])?;
            // What the project has is in each of them.
            let has = |name: &str| there.lines().filter(|file| *file == name).count();
            assert_eq!(
                ["new", "theirs", "more", "late"].map(has),
                [1, 1, 1, files],
                "{n}"
            );
            let shared = tree.text(&["show", &format!("{state}:shared")])?;
            assert!(shared.contains(&format!("line {ten}\n")), "{n}: {shared}");
        }
        assert_eq!(search.high, 2);
        Ok(())
    }

    #[test]
    fn a_merge_during_a_release_gets_its_own() {
        let mut d = Delivery {
            then: Some("second".into()),
            ..Default::default()
        };
        let mut watch = Watch {
            then: Some(("first".into(), std::thread::spawn(|| Ok(true)))),
            ..Default::default()
        };
        ended(&mut d, Path::new("."), &mut watch);
        assert_eq!(d.released.as_deref(), Some("first"));
        assert_eq!(d.then.as_deref(), Some("second"));
    }

    #[test]
    fn drain_joins_finished_work_without_launching_more() {
        let mut progress = super::super::Progress {
            delivery: Delivery {
                then: Some("second".into()),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut watch = Watch {
            then: Some(("first".into(), std::thread::spawn(|| Ok(true)))),
            mend: Some(("bad".into(), Some(std::thread::spawn(|| Ok(vec![]))))),
            ..Default::default()
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while !(watch.then.as_ref().unwrap().1.is_finished()
            && watch
                .mend
                .as_ref()
                .unwrap()
                .1
                .as_ref()
                .unwrap()
                .is_finished())
        {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(watch.finished());
        assert!(drain(Path::new("."), &mut progress, &mut watch));
        assert!(watch.quiet());
        assert_eq!(progress.delivery.released.as_deref(), Some("first"));
        assert_eq!(progress.delivery.then.as_deref(), Some("second"));
    }

    fn idle_tree(dir: &Path) -> Tree {
        Tree {
            dir: dir.into(),
            branch: String::new(),
            strict: true,
            elsewhere: false,
            hosts: vec![],
        }
    }

    #[test]
    fn status_says_how_long_the_request_fails_and_which_check() {
        let room = tempfile::tempdir().unwrap();
        let tree = idle_tree(room.path());
        let failing = |names: &[&str], ids: &[&str], number| Delivery {
            number,
            red: Some(Red {
                names: names.iter().map(ToString::to_string).collect(),
                since: store::now() - 2 * 3600,
                ids: ids.iter().map(ToString::to_string).collect(),
                ..Default::default()
            }),
            ..Default::default()
        };
        // What fails is the request of the loop. `main` may be fine.
        assert_eq!(
            failing(&["lint"], &["lint"], Some(12)).view(&tree, false)["red"],
            "Pull request 12 has failed for 2h 0m: lint"
        );
        assert_eq!(
            failing(&[], &["engine/a", "unit"], None).view(&tree, false)["red"],
            "The pull request has failed for 2h 0m: engine/a, unit"
        );
        assert!(Delivery::default().view(&tree, false).get("red").is_none());
    }
}
