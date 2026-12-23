//! The last stretch, with nobody in between: accepted changes go to GitHub as
//! one pull request, are merged once its checks pass, and are released. When a
//! check fails there, what it said becomes the next request.
use super::{Change, Idea, Program, State, Tree, line};
use crate::{accounts, store, transport};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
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

/// Deliver accepted changes without asking anyone. Off unless you add it.
#[derive(schemars::JsonSchema, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Ship {
    /// The Git remote to deliver to, on GitHub.
    #[serde(default = "remote")]
    remote: String,
    /// The branch there that changes are merged into.
    #[serde(default = "into")]
    into: String,
    /// Deliver at most this often. Changes in between go out together.
    #[serde(default = "hourly")]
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
fn hourly() -> u64 {
    60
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
    /// The pull request is open and its checks are running.
    Checking,
    /// They failed. The next accepted change goes on top and is tried again.
    Failing,
    /// Somebody closed it. That stands until there is something new.
    Closed,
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
        let mut all = json!(self);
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
}

fn shorten(text: &mut String, max: usize) {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
}

fn named(check: &Value) -> &str {
    let name = check["name"].as_str().or(check["context"].as_str());
    name.unwrap_or("a check")
}

/// Whether a text names this file, and not one whose path only contains it.
fn mentions(text: &str, file: &str) -> bool {
    let part = |c: char| c.is_alphanumeric() || "/\\._-".contains(c);
    text.match_indices(file).any(|(at, _)| {
        let (before, after) = (&text[..at], &text[at + file.len()..]);
        let before = before.strip_suffix("./").unwrap_or(before);
        // A dot can end a sentence, or go on as in `lead.rs.old`.
        !before.ends_with(part) && !after.trim_start_matches('.').starts_with(part)
    })
}

pub struct Hub<'a> {
    ship: &'a Ship,
    tree: &'a Tree,
    log: &'a [Change],
}

impl Hub<'_> {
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
    fn text(&self, argv: &[&str], input: &[u8]) -> Result<String> {
        let out = self.run(argv, input)?;
        ensure!(out.success, "`{} {}` failed", argv[0], argv[1]);
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    }
    fn hub(&self, argv: &[&str], input: &[u8]) -> Result<Value> {
        Ok(serde_json::from_str(&self.text(argv, input)?)?)
    }

    fn there(&self) -> String {
        format!("refs/remotes/{}/{}", self.ship.remote, self.ship.into)
    }
    fn within(&self, a: &str, b: &str) -> Result<bool> {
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
    /// Take in a branch from the remote. False when it does not exist there.
    fn fetch(&self, branch: &str) -> Result<bool> {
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
            return Ok(false);
        }
        // The answer starts with the commit. Often it is already here.
        let here = format!("refs/remotes/{remote}/{branch}");
        let known = self
            .tree
            .git(&["rev-parse", "--verify", "--quiet", &here], &[])?;
        if known.success && listed.stdout.starts_with(known.stdout.trim_ascii()) {
            return Ok(true);
        }
        let spec = format!("+refs/heads/{branch}:{here}");
        self.text(
            &["git", "fetch", "--quiet", "--no-tags", remote, &spec],
            &[],
        )?;
        Ok(true)
    }

    /// Take in the branch that changes are merged into.
    fn fetch_target(&self) -> Result<()> {
        ensure!(
            self.fetch(&self.ship.into)?,
            "{} has no branch {}. Set `into` in `ship` to the branch there that changes are merged into",
            self.ship.remote,
            self.ship.into
        );
        Ok(())
    }

    /// Send the branch and open its pull request, or bring the open one up to date.
    fn send(&self, d: &mut Delivery) -> Result<()> {
        let branch = &self.tree.branch;
        // What someone else added to either branch is kept, and checked too.
        if self.fetch(branch)? {
            self.tree
                .take(&format!("refs/remotes/{}/{branch}", self.ship.remote))?;
        }
        self.tree.take(&self.there())?;
        let head = self.tree.head()?;
        let failing = self.tree.failing(&head, &[])?;
        ensure!(
            failing.is_empty(),
            "with the latest commits from {} these checks fail: {}",
            self.ship.into,
            failing.join(", ")
        );
        self.text(
            &[
                "git",
                "push",
                "--quiet",
                &self.ship.remote,
                &format!("{head}:refs/heads/{branch}"),
            ],
            &[],
        )?;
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
        let (into, branch) = (self.ship.into.as_str(), branch.as_str());
        let known = self.hub(
            &[
                "gh",
                "pr",
                "list",
                "--head",
                branch,
                "--base",
                into,
                "--state",
                "open",
                "--json",
                "number,url,isCrossRepository",
            ],
            &[],
        )?;
        // A fork can have a branch of the same name. That one is a stranger's.
        let ours = |p: &&Value| p["isCrossRepository"] == false;
        let known = known.as_array().and_then(|all| all.iter().find(ours));
        if let Some(open) = known {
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
            let made = self.text(
                &[
                    "gh",
                    "pr",
                    "create",
                    "--head",
                    branch,
                    "--base",
                    into,
                    "--title",
                    &title,
                    "--body-file",
                    "-",
                ],
                body.as_bytes(),
            )?;
            let url = made.lines().last().context("missing address")?.trim();
            d.number = Some(
                url.rsplit('/')
                    .next()
                    .and_then(|n| n.parse().ok())
                    .context("missing number")?,
            );
            d.url = Some(url.into());
        }
        d.stage = Stage::Checking;
        d.at = store::now();
        d.commit = head;
        d.asked = 0;
        d.why = None;
        Ok(())
    }

    /// The end of a failed check's log, as one line of text.
    fn said(&self, check: &Value) -> String {
        let link = check["detailsUrl"].as_str().unwrap_or_default();
        let job = link
            .rsplit("/job/")
            .next()
            .filter(|j| *j != link && j.bytes().all(|b| b.is_ascii_digit()));
        let log = job
            .and_then(|j| {
                self.run(&["gh", "run", "view", "--job", j, "--log-failed"], &[])
                    .ok()
            })
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        let tail: Vec<_> = log
            .lines()
            .rev()
            .take(40)
            .map(|l| l.rsplit('\t').next().unwrap_or(l))
            .collect();
        let tail = tail.into_iter().rev().collect::<Vec<_>>().join(" | ");
        let skip = tail.chars().count().saturating_sub(1400);
        tail.chars().skip(skip).collect()
    }

    /// Look at the open pull request. Returns a check that failed.
    fn look(&self, d: &mut Delivery) -> Result<Option<Value>> {
        let number = d.number.context("missing number")?.to_string();
        let now = self.hub(
            &[
                "gh",
                "pr",
                "view",
                &number,
                "--json",
                "state,headRefOid,mergeCommit,mergeable,statusCheckRollup",
            ],
            &[],
        )?;
        match now["state"].as_str() {
            Some("MERGED") => {
                let commit = now["mergeCommit"]["oid"]
                    .as_str()
                    .context("missing merge commit")?;
                self.fetch(&self.ship.into)?;
                self.tree.take(&self.there())?;
                d.stage = Stage::Idle;
                d.merged += 1;
                d.why = None;
                if self.ship.then.is_empty() {
                    d.last = Some((commit.into(), store::now()));
                } else {
                    d.then = Some(commit.into());
                }
                return Ok(None);
            }
            Some("CLOSED") => {
                d.stage = Stage::Closed;
                d.why = Some("Closed on GitHub without merging.".into());
                return Ok(None);
            }
            Some("OPEN") => {}
            _ => bail!("GitHub gave no state for the pull request"),
        }
        if now["mergeable"] == "CONFLICTING" {
            // Someone else's merge came in between. Checks do not even start.
            self.fetch_target()?;
            self.send(d)?;
            return Ok(None);
        }
        let head = now["headRefOid"].as_str().context("missing commit")?;
        let checks: Vec<&Value> = now["statusCheckRollup"]
            .as_array()
            .context("missing checks")?
            .iter()
            .filter(|c| !self.ship.ignore.iter().any(|name| name == named(c)))
            .collect();
        // Actions report a conclusion, older services only a state.
        let result = |c: &Value| {
            c["conclusion"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or(c["state"].as_str())
                .unwrap_or("")
                .to_owned()
        };
        let good = |c: &Value| matches!(result(c).as_str(), "SUCCESS" | "NEUTRAL" | "SKIPPED");
        let running = |c: &Value| matches!(result(c).as_str(), "" | "PENDING" | "EXPECTED");
        if let Some(bad) = checks.iter().find(|&&c| !good(c) && !running(c)) {
            d.stage = Stage::Failing;
            d.why = Some(format!("{} failed on GitHub", named(bad)));
            return Ok(Some((*bad).clone()));
        }
        // What failed before may have been run again.
        d.stage = Stage::Checking;
        d.why = None;
        if let Some(open) = checks.iter().find(|&&c| running(c)) {
            if store::now() >= d.at + LATE_AFTER {
                d.why = Some(format!(
                    "{} has not answered. Name it in `ignore` if nothing depends on it.",
                    named(open)
                ));
            }
            return Ok(None);
        }
        if checks.is_empty() {
            let workflows = self.has_workflows(head)?;
            let wait = if workflows {
                WORKFLOW_CHECKS_AFTER
            } else {
                NO_CHECKS_AFTER
            };
            if store::now() < d.at + wait {
                if workflows {
                    d.why = Some(format!(
                        "Waiting for GitHub workflow checks to start. If none do, it merges {} minutes after it was sent.",
                        wait / 60
                    ));
                }
                return Ok(None);
            }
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
        Ok(None)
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

/// A release that has begun is finished before the loop goes home.
pub fn finish(dir: &Path, progress: &mut super::Progress, watch: &mut Watch) {
    ended(&mut progress.delivery, dir, watch);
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
    let due = watch.next.is_none_or(|t| Instant::now() >= t);
    if due {
        watch.next = Some(Instant::now() + LOOK);
        let heard = (|| {
            if let (Some(commit), None) = (&d.then, &watch.then) {
                watch.then = Some((commit.clone(), hub.then(commit, dir)?));
            }
            if d.stage == Stage::Checking {
                return hub.look(&mut d);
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
                return hub.look(&mut d);
            } else if !new && behind {
                tree.take(&hub.there())?;
            }
            Ok(None)
        })();
        match heard {
            Ok(None) => {}
            Ok(Some(_)) if store::now() < d.asked + ASK_AGAIN => {}
            Ok(Some(bad)) => {
                d.asked = store::now();
                let log = hub.said(&bad);
                let said = format!(
                    "The check {:?} passes here and fails on GitHub. Its log ends with: {log}",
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
            next: None,
            then: Some(("first".into(), std::thread::spawn(|| Ok(true)))),
        };
        ended(&mut d, Path::new("."), &mut watch);
        assert_eq!(d.released.as_deref(), Some("first"));
        assert_eq!(d.then.as_deref(), Some("second"));
    }
}
