//! The last stretch, with nobody in between: accepted changes go to GitHub as
//! one pull request, are merged once its checks pass, and are released. A change
//! that fails there is looked for, and left out.
use super::{Change, Idea, Program, State, Tree, line};
use crate::{accounts, checks, store, transport};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    path::Path,
    thread::JoinHandle,
    time::{Duration, Instant},
};

const LOOK: Duration = Duration::from_secs(20);
const RETRY: Duration = Duration::from_secs(300);
/// How long a request to fix a failed check may take before it is made again.
const ASK_AGAIN: u64 = 3600;
/// A project without checks on GitHub is merged on the strength of its own.
const NO_CHECKS_AFTER: u64 = 120;
/// A project with GitHub workflows waits longer before no checks count as none.
const WORKFLOW_CHECKS_AFTER: u64 = 30 * 60;
/// GitHub stops its own checks after six hours. What has not ended by then
/// belongs to a service that never answers, and somebody should know.
const LATE_AFTER: u64 = 6 * 3600;
const THEN_MS: u64 = 3 * 3_600_000;
const AGAIN: &str = "What failed on GitHub runs once more";

/// Deliver accepted changes without asking anyone. Off unless you add it.
#[derive(Clone, schemars::JsonSchema, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Ship {
    /// The Git remote to deliver to, on GitHub.
    #[serde(default = "remote")]
    remote: String,
    /// The branch there that changes are merged into.
    #[serde(default = "into")]
    into: String,
    /// Begin a request at most this often, and only once the last one is merged.
    /// Changes in between go out together.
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
    /// Somebody closed it. That stands until there is something new.
    Closed,
}

/// The way to the change that a check fails with.
#[derive(Clone, Serialize, Deserialize)]
struct Search {
    checks: Vec<String>,
    /// How the log of the first one ends.
    said: String,
    /// What they had there before all of it.
    base: String,
    /// Commits to try: no change, the first one, the first two and so on.
    steps: Vec<String>,
    /// Those just before and after a change to a file that the log names.
    likely: Vec<usize>,
    /// All before `low` pass, and `high` fails.
    low: usize,
    high: usize,
}

impl Search {
    /// What to try next. A log often names the culprit's own files, and then
    /// two answers are enough. Without that, half of them drop out each time.
    fn next(&self) -> usize {
        let middle = (self.low + self.high) / 2;
        let left = self
            .likely
            .iter()
            .filter(|n| (self.low..self.high).contains(n));
        *left.min_by_key(|n| n.abs_diff(middle)).unwrap_or(&middle)
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Delivery {
    stage: Stage,
    /// When the last delivery started.
    at: u64,
    /// What was sent.
    commit: String,
    /// When somebody was last asked to fix a check that failed there.
    #[serde(default)]
    asked: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    number: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    why: Option<String>,
    /// What failed was started once more, because it may have been bad luck.
    #[serde(default, skip_serializing_if = "crate::spec::is_false")]
    again: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    search: Option<Search>,
    /// The last request got no checks there. So all of them run here, before
    /// anything lands or goes out.
    #[serde(default, skip_serializing_if = "crate::spec::is_false")]
    unchecked: bool,
    /// What they had there when a search found none of our changes to blame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    in_vain: Option<String>,
    merged: u64,
    /// A merged commit whose follow-up has not finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    then: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    released: Option<String>,
    /// The last merge with nothing left to do, and when that was so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last: Option<(String, u64)>,
    /// Where it delivers to, as Git calls it here. Empty while it does not.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    there: String,
}

impl Delivery {
    pub fn open(&self) -> bool {
        matches!(self.stage, Stage::Checking | Stage::Failing) || self.then.is_some()
    }

    /// The record, and in the words of its commits what waits and what went
    /// out last, or only how many those are.
    pub fn view(&self, tree: &Tree, words: bool) -> Value {
        let own = Self {
            search: None,
            ..self.clone()
        };
        let mut all = json!(own);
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
        let from = match (&self.then, &self.last) {
            (None, _) => self.there.clone(),
            (Some(_), Some((last, _))) => last.clone(),
            (Some(first), None) => before(first),
        };
        all["waits"] = titles(&from, "HEAD");
        if let Some((last, at)) = &self.last {
            let released = self.released.as_ref() == Some(last);
            let titles = titles(&before(last), last);
            all["last"] = json!({"titles":titles, "at":at, "released":released});
        }
        all
    }
}

/// What only this process knows.
#[derive(Default)]
pub struct Watch {
    next: Option<Instant>,
    /// The follow-up that runs, and the merge it is for.
    then: Option<(String, JoinHandle<Result<bool>>)>,
    /// A search on this computer, and what was sent when it began.
    here: Option<(String, JoinHandle<Result<Option<Search>>>)>,
}

fn shorten(text: &mut String, max: usize) {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
}

/// The last letters of a text. A log says at its end what went wrong.
pub fn end(text: &str, most: usize) -> String {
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
fn failed(check: &Value) -> bool {
    !running(check) && !matches!(result(check), "SUCCESS" | "NEUTRAL" | "SKIPPED")
}

/// The run of GitHub's own that a check belongs to.
fn run(check: &Value) -> Option<&str> {
    let link = check["detailsUrl"].as_str()?;
    let id = link.split_once("/actions/runs/")?.1.split('/').next()?;
    id.bytes().all(|b| b.is_ascii_digit()).then_some(id)
}

/// Whether a text names this file, and not one whose path only contains it. A
/// log on GitHub often gives the whole path, and on Windows with backslashes.
fn mentions(text: &str, file: &str) -> bool {
    let text = text.replace('\\', "/");
    let part = |c: char| c.is_alphanumeric() || "/._-".contains(c);
    text.match_indices(file).any(|(at, _)| {
        let (before, after) = (&text[..at], &text[at + file.len()..]);
        let folder = &before[before.trim_end_matches(part).len()..];
        let whole = folder.starts_with('/') && folder.ends_with('/');
        // A dot can end a sentence, or go on as in `lead.rs.old`.
        (folder.is_empty() || folder == "./" || whole)
            && !after.trim_start_matches('.').starts_with(part)
    })
}

/// What GitHub says about a commit.
pub struct Seen<'a> {
    pub head: &'a str,
    pub checks: Vec<&'a Value>,
    /// Runs that need not end, because a check in them holds nothing up.
    excused: Vec<&'a str>,
}

impl<'a> Seen<'a> {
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

/// What a look at GitHub leads to.
enum Heard {
    Nothing,
    /// This check fails, and no change is known to be the cause.
    Failed(Value),
    /// This change was left out, and why.
    Blamed(String, String),
}

pub struct Hub<'a> {
    ship: &'a Ship,
    tree: &'a Tree,
    log: &'a [Change],
}

impl<'a> Hub<'a> {
    /// For what others hand in, which has nothing to do with our own log.
    pub fn new(ship: &'a Ship, tree: &'a Tree) -> Self {
        let log = &[];
        Self { ship, tree, log }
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
            d.then = Some(commit.into());
        }
    }

    /// Git and gh act as the operator here, on the account the repository
    /// belongs to when one was added.
    pub fn call(dir: &Path, argv: &[&str], input: &[u8]) -> Result<transport::Output> {
        let mut full: Vec<String> = vec![];
        if accounts::covers(dir) {
            let me = std::env::current_exe()?;
            full.push(me.to_str().context("expected a UTF-8 path")?.into());
            full.extend(["as".into(), "--".into()]);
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
        let mut command = transport::command(&full, dir, &keep.map(str::to_owned))?;
        command
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GH_PROMPT_DISABLED", "1")
            .env("NO_COLOR", "1");
        transport::run(command, input, 120_000, 8 << 20)
    }
    fn run(&self, argv: &[&str], input: &[u8]) -> Result<transport::Output> {
        Self::call(&self.tree.dir, argv, input)
    }
    pub fn text(&self, argv: &[&str], input: &[u8]) -> Result<String> {
        let out = self.run(argv, input)?;
        ensure!(out.success, "`{} {}` failed", argv[0], argv[1]);
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    }
    pub fn hub(&self, argv: &[&str], input: &[u8]) -> Result<Value> {
        Ok(serde_json::from_str(&self.text(argv, input)?)?)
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
        Ok(Some(there.into()))
    }

    /// Put a commit on our branch there, in place of what was just seen there
    /// and of nothing newer.
    fn push(&self, commit: &str, seen: Option<&str>) -> Result<()> {
        let name = format!("refs/heads/{}", self.tree.branch);
        let lease = format!("--force-with-lease={name}:{}", seen.unwrap_or_default());
        let spec = format!("{commit}:{name}");
        let argv = ["git", "push", "--quiet", &lease, &self.ship.remote, &spec];
        self.text(&argv, &[]).map(|_| ())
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

    /// The open pull request of our branch, if there is one.
    fn known(&self) -> Result<Option<Value>> {
        let what = "number,url,isCrossRepository";
        let argv = ["gh", "pr", "list", "--state", "open", "--json", what];
        let ours = ["--head", &self.tree.branch, "--base", self.target()];
        let known = self.hub(&[&argv[..], &ours].concat(), &[])?;
        // A fork can have a branch of the same name. That one is a stranger's.
        let ours = |p: &&Value| p["isCrossRepository"] == false;
        let known = known.as_array().and_then(|all| all.iter().find(ours));
        Ok(known.cloned())
    }

    /// Open one for it. Returns its number and its address.
    fn open(&self, title: &str, body: &str) -> Result<(u64, String)> {
        let argv = ["gh", "pr", "create", "--title", title, "--body-file", "-"];
        let ours = ["--head", &self.tree.branch, "--base", self.target()];
        let made = self.text(&[&argv[..], &ours].concat(), body.as_bytes())?;
        let url = made.lines().last().context("missing address")?.trim();
        let number = url.rsplit('/').next().and_then(|n| n.parse().ok());
        Ok((number.context("missing number")?, url.into()))
    }

    /// Send one commit and open a pull request for it, on a branch of its own.
    /// None when that branch has one already.
    pub fn alone(&self, commit: &str, title: &str, body: &str) -> Result<Option<u64>> {
        if self.known()?.is_some() {
            return Ok(None);
        }
        // An earlier try can have left something there.
        let left = self.fetch(&self.tree.branch)?;
        self.push(commit, left.as_deref())?;
        self.open(title, body).map(|(number, _)| Some(number))
    }

    /// Send the branch and open its pull request, or bring the open one up to date.
    fn send(&self, d: &mut Delivery) -> Result<()> {
        let branch = &self.tree.branch;
        let seen = self.fetch(branch)?;
        // What someone else added to either branch is kept, and checked too.
        // What a search left there is not.
        let tried = |c: &&String| d.search.as_ref().is_some_and(|s| s.steps.contains(c));
        if let Some(theirs) = seen.as_ref().filter(|c| !tried(c)) {
            self.tree.take(theirs)?;
        }
        self.tree.take(&self.there())?;
        // It may have landed with only the quick ones, and now all of them count.
        if !self.tree.failing(&self.tree.head()?, &[])?.is_empty() {
            self.tree.sift(&self.there())?;
        }
        let head = self.tree.head()?;
        self.push(&head, seen.as_deref())?;
        let made = self.tree.made(&format!("{}..{head}", self.there()))?;
        let first = made.first().and_then(|(_, text)| text.lines().next());
        let title = match (first, made.len()) {
            (None, _) => "Bring the branches together".into(),
            (Some(one), 1) => one.to_owned(),
            (Some(one), all) => format!("{one} and {} more", all - 1),
        };
        let mut body = "Written, judged and tested by Spool.".to_owned();
        // Not in the commits, because one that is left out later stays in the
        // history. And first, where a long text cannot push it out.
        for (commit, _) in &made {
            let change = self
                .log
                .iter()
                .find(|c| c.commit.as_deref() == Some(commit));
            if let Some(issue) = change.and_then(|c| c.issue) {
                body.push_str(&format!("\n\nCloses #{issue}"));
            }
        }
        for (_, text) in made {
            body.push_str("\n\n### ");
            body.push_str(&text);
        }
        shorten(&mut body, 60_000);
        if let Some(open) = self.known()? {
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
            let (number, url) = self.open(&title, &body)?;
            (d.number, d.url) = (Some(number), Some(url));
        }
        d.stage = Stage::Checking;
        d.at = store::now();
        d.commit = head;
        d.asked = 0;
        d.why = None;
        d.again = false;
        d.search = None;
        d.unchecked = !self.tree.elsewhere;
        Ok(())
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
            return Ok(store::now() >= since + wait);
        }
        let excused = |run: &Value| seen.excused.iter().any(|id| run[0] == *id);
        Ok(runs.iter().all(|run| run[1] == "completed" || excused(run)))
    }

    /// Start what failed once more, where GitHub itself runs it.
    pub fn repeat(&self, bad: &[&Value]) -> Result<bool> {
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
        let logs: String = bad.iter().map(|c| self.log(c)).collect();
        let ids = checks::failed(&logs);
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
        Ok(Some(std::thread::spawn(move || {
            let fails = |n: usize| {
                let failing = tree.failing(&search.steps[n], &ids)?;
                Ok::<_, anyhow::Error>(!failing.is_empty())
            };
            // Only there, or only now and then.
            if !fails(search.high)? {
                return Ok(None);
            }
            while search.low < search.high {
                let at = search.next();
                if fails(at)? {
                    search.high = at;
                } else {
                    search.low = at + 1;
                }
            }
            // Without any change it can be this computer that is to blame.
            Ok((search.high > 0).then_some(search))
        })))
    }

    /// What to try to find the change that these checks fail with. None when
    /// that would lead nowhere.
    fn search(&self, d: &Delivery, bad: &[&Value]) -> Result<Option<Search>> {
        let base = self.tree.text(&["merge-base", &self.there(), &d.commit])?;
        // What failed there before any of this came is nobody's fault here.
        let path = format!("repos/{{owner}}/{{repo}}/commits/{base}/check-runs?per_page=100");
        let red = ".check_runs[] | select(.conclusion == \"failure\") | .name";
        let red = self.text(&["gh", "api", &path, "--paginate", "--jq", red], &[])?;
        let mut bad = bad.to_vec();
        bad.retain(|c| !red.lines().any(|name| name == named(c)));
        if bad.is_empty() || d.in_vain.as_ref() == Some(&base) {
            return Ok(None);
        }
        let Some(steps) = self.tree.steps(&base, &d.commit)? else {
            return Ok(None);
        };
        let said = self.said(bad[0]);
        let made = self.tree.made(&format!("{base}..{}", d.commit))?;
        let mut likely = vec![];
        for (n, (change, _)) in made.iter().enumerate() {
            let args = ["diff-tree", "-r", "--no-commit-id", "--name-only", change];
            let files = self.tree.text(&args)?;
            if files.lines().any(|file| mentions(&said, file)) {
                likely.extend([n, n + 1]);
            }
        }
        let checks: BTreeSet<_> = bad.iter().map(|c| named(c).to_owned()).collect();
        Ok(Some(Search {
            base,
            checks: checks.into_iter().collect(),
            said,
            low: 0,
            high: made.len(),
            steps,
            likely,
        }))
    }

    /// Take in how a try of the search went. Then start the next one or end it.
    fn narrow(&self, d: &mut Delivery, seen: Option<&Seen>) -> Result<Heard> {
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
                return Ok(Heard::Nothing);
            } else {
                search.low = at + 1;
            }
        }
        let failed = format!("{} failed on GitHub", search.checks.join(", "));
        if search.low < search.high {
            let next = &search.steps[search.next()];
            let there = self.fetch(&self.tree.branch)?;
            let known = |c: &String| *c == d.commit || search.steps.contains(c);
            if !there.as_ref().is_some_and(known) {
                // Somebody added something. All of it is checked once more.
                self.send(d)?;
                return Ok(Heard::Nothing);
            }
            // GitHub can be slow to show what is there already.
            if there.as_ref() != Some(next) {
                self.push(next, there.as_deref())?;
                d.at = store::now();
            }
            let left = match search.high + 1 - search.low.max(1) {
                1 => "1 change".into(),
                n => format!("{n} changes"),
            };
            d.why = Some(format!("{failed}. Looking for the cause among {left}"));
            return Ok(Heard::Nothing);
        }
        let said = end(&search.said, 800);
        let why = format!("{failed} with it. The log ends with: {said}");
        let base = search.base.clone();
        let made = self.tree.made(&format!("{base}..{}", d.commit))?;
        let last = search.high.checked_sub(1);
        let found = last.and_then(|n| made.into_iter().nth(n));
        // What somebody else pushed there is not for us to take back.
        let Some((change, _)) = found.filter(|(_, text)| text.contains("\nSpool-Job: ")) else {
            self.send(d)?;
            d.in_vain = Some(base);
            d.again = true;
            return Ok(Heard::Nothing);
        };
        self.fetch(&self.ship.into)?;
        // It is out already when what comes after this failed the last time.
        let out = self.tree.left_out(&format!("{base}..HEAD"))?;
        if !out.contains(&change) {
            self.tree.drop(&self.there(), &change)?;
        }
        self.send(d)?;
        Ok(Heard::Blamed(change, why))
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

    /// The end of a failed check's log, as one line of text.
    pub fn said(&self, check: &Value) -> String {
        let log = self.log(check);
        // Each line begins with its job, its step and the time.
        let plain = |l: &'_ str| {
            let text = l.splitn(3, '\t').last().unwrap_or(l);
            let (time, rest) = text.split_once(' ').unwrap_or(("", text));
            let timed = time.ends_with('Z') && time.starts_with(|c: char| c.is_ascii_digit());
            if timed { rest } else { text }.trim().to_owned()
        };
        let tail = log.lines().rev().map(plain);
        let tail = tail.filter(|l| l.contains(char::is_alphanumeric));
        let mut tail: Vec<_> = tail.take(40).collect();
        tail.reverse();
        end(&tail.join(" | "), 1400)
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
        self.tree.take(&self.there())?;
        d.stage = Stage::Idle;
        d.why = None;
        d.search = None;
        self.landed(d, commit);
        Ok(true)
    }

    /// Look at the open pull request.
    fn look(&self, d: &mut Delivery, watch: &mut Watch) -> Result<Heard> {
        let number = d.number.context("missing number")?.to_string();
        let view = || {
            let what = "state,headRefOid,mergeCommit,mergeable,statusCheckRollup";
            self.hub(&["gh", "pr", "view", &number, "--json", what], &[])
        };
        let now = view()?;
        if self.merged(d, &now)? {
            return Ok(Heard::Nothing);
        }
        match now["state"].as_str() {
            Some("CLOSED") => {
                d.stage = Stage::Closed;
                d.why = Some("Closed on GitHub without merging.".into());
                return Ok(Heard::Nothing);
            }
            Some("OPEN") => {}
            _ => bail!("GitHub gave no state for the pull request"),
        }
        if now["mergeable"] == "CONFLICTING" {
            // Someone else's merge came in between. Checks do not even start.
            self.fetch_target()?;
            self.send(d)?;
            return Ok(Heard::Nothing);
        }
        let seen = self.seen(&now)?;
        if d.search.is_some() {
            return self.narrow(d, Some(&seen));
        }
        let (head, checks, bad) = (seen.head, &seen.checks, seen.bad());
        d.unchecked &= checks.is_empty();
        // What failed before may have been run again.
        let failing = std::mem::replace(&mut d.stage, Stage::Checking) == Stage::Failing;
        let first = bad.first();
        let failed = first.map(|c| format!("{} failed on GitHub", named(c)));
        d.why = failed.or_else(|| d.again.then(|| AGAIN.to_owned()));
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
                return Ok(Heard::Nothing);
            }
        } else if !self.over(d.at, &seen)? {
            if checks.is_empty() && self.has_workflows(head)? {
                d.why = Some(format!(
                    "Waiting for GitHub workflow checks to start. If none do, it merges {} minutes after it was sent.",
                    WORKFLOW_CHECKS_AFTER / 60
                ));
            }
            return Ok(Heard::Nothing);
        }
        if let Some(first) = first {
            // Not each time it is looked at again, and only for what was sent.
            let ours = !failing && head == d.commit;
            if !failing && !std::mem::replace(&mut d.again, true) {
                if ours && let Ok(Some(run)) = self.here(d, &bad) {
                    watch.here = Some((d.commit.clone(), run));
                }
                if self.repeat(&bad)? {
                    d.at = store::now();
                    d.why = Some(AGAIN.into());
                    return Ok(Heard::Nothing);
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
                return Ok(Heard::Nothing);
            }
            if ours && let Some(search) = self.search(d, &bad)? {
                d.search = Some(search);
                // Their branch can be protected against what a search does to it.
                if self.narrow(d, None).is_ok() {
                    return Ok(Heard::Nothing);
                }
                d.search = None;
            }
            d.stage = Stage::Failing;
            return Ok(Heard::Failed((*first).clone()));
        }
        d.why = None;
        if checks.is_empty() && !d.unchecked {
            // Nobody has looked at all of it yet, so that happens here first.
            let tree = &Tree {
                elsewhere: false,
                ..self.tree.clone()
            };
            if head != d.commit || !tree.failing(head, &[])?.is_empty() {
                Hub { tree, ..*self }.send(d)?;
                return Ok(Heard::Nothing);
            }
            d.unchecked = true;
        }
        // Only the exact commit whose checks were read here.
        self.text(
            &[
                "gh",
                "pr",
                "merge",
                &number,
                "--merge",
                "--match-head-commit",
                head,
            ],
            &[],
        )?;
        // Mostly it is merged by now. If not, the next look will tell.
        _ = view().and_then(|now| self.merged(d, &now));
        Ok(Heard::Nothing)
    }

    /// A clean copy of what was merged, for the follow-up to run in.
    fn then(&self, commit: &str, dir: &Path) -> Result<JoinHandle<Result<bool>>> {
        let room = dir.join("shipped");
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
        let keep: Vec<String> = std::env::vars().map(|(name, _)| name).collect();
        let mut command = transport::command(&self.ship.then, &room, &keep)?;
        command.env("SPOOL_COMMIT", commit);
        let log = fs::File::create(dir.join("shipped.log"))?;
        Ok(std::thread::spawn(move || {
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
        d.why = None;
    } else {
        let log = dir.join("shipped.log");
        d.why = Some(format!("the follow-up failed: see {}", log.display()));
        watch.next = Some(Instant::now() + RETRY);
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

/// Whether everything is checked on GitHub before it is merged. That counts
/// until a request got no checks there.
pub fn checked(program: &Program, progress: &super::Progress) -> bool {
    program.ship.is_some() && !progress.delivery.unchecked
}

/// A release or a search that has begun is finished before the loop goes home.
pub fn finish(dir: &Path, progress: &mut super::Progress, watch: &mut Watch) {
    ended(&mut progress.delivery, dir, watch);
    found(&mut progress.delivery, watch);
}

/// Move the delivery one step on. A failure here never stops the improving.
/// Returns true when something changed.
pub fn step(
    program: &Program,
    tree: &Tree,
    dir: &Path,
    progress: &mut super::Progress,
    watch: &mut Watch,
) -> bool {
    let Some(ship) = &program.ship else {
        progress.delivery.there.clear();
        return false;
    };
    let hub = Hub {
        ship,
        tree,
        log: &progress.log,
    };
    let mut d = progress.delivery.clone();
    let before = json!(d);
    d.there = hub.there();
    if watch
        .then
        .as_ref()
        .is_some_and(|(_, run)| run.is_finished())
    {
        ended(&mut d, dir, watch);
    }
    if watch
        .here
        .as_ref()
        .is_some_and(|(_, run)| run.is_finished())
    {
        found(&mut d, watch);
    }
    let due = watch.next.is_none_or(|t| Instant::now() >= t);
    if due {
        watch.next = Some(Instant::now() + LOOK);
        let heard = (|| {
            if let (Some(commit), None) = (&d.then, &watch.then) {
                watch.then = Some((commit.clone(), hub.then(commit, dir)?));
            }
            if d.stage == Stage::Checking {
                let heard = hub.look(&mut d, watch)?;
                // The next request begins right after a merge.
                if d.stage != Stage::Idle {
                    return Ok(heard);
                }
            }
            hub.fetch_target()?;
            let head = tree.head()?;
            let new = !hub.within(&head, &hub.there())? && head != d.commit;
            let behind = !hub.within(&hub.there(), &head)?;
            let failing = d.stage == Stage::Failing;
            // What came in there since can be the cause, or the cure.
            if failing && (new || behind) || new && store::now() >= d.at + ship.every_minutes * 60 {
                hub.send(&mut d)?;
            } else if failing {
                // It may have been a passing trouble, or run again by someone.
                watch.next = Some(Instant::now() + RETRY);
                return hub.look(&mut d, watch);
            } else if !new && behind {
                tree.take(&hub.there())?;
            }
            Ok(Heard::Nothing)
        })();
        match heard {
            Ok(Heard::Nothing) => {}
            Ok(Heard::Blamed(commit, why)) => {
                let mut log = progress.log.iter_mut();
                if let Some(change) = log.find(|c| c.commit.as_ref() == Some(&commit)) {
                    change.turn(State::Broke);
                    change.why = Some(why);
                }
            }
            Ok(Heard::Failed(_)) if store::now() < d.asked + ASK_AGAIN => {}
            Ok(Heard::Failed(bad)) => {
                d.asked = store::now();
                let log = hub.said(&bad);
                let said = format!(
                    "The check {:?} fails on GitHub. Its log ends with: {log}",
                    named(&bad)
                );
                // Whoever has a file that the log names is asked to make it right,
                // and without a name whoever changed the project last.
                let told = program.areas.iter().filter(|a| {
                    let mut files = a.files.iter().chain(&a.tests);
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
                d.why = Some(line(&error.to_string(), 400));
                watch.next = Some(Instant::now() + RETRY);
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
}
