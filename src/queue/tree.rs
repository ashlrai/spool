//! A branch that only Spool writes to, in a worktree of its own. A change is
//! applied there, committed aside and checked together with all that landed
//! before it. Only then does the branch move. Your checkout is never touched.
use super::*;
use crate::{checks, transport};

#[derive(Clone)]
pub(super) struct Tree {
    pub(super) dir: PathBuf,
    pub(super) branch: String,
    /// Every check has to pass. Otherwise those that failed before may go on
    /// failing, and a project without a list of checks has none to fail.
    pub(super) strict: bool,
    /// Everything is checked on GitHub before it is merged. So here only what
    /// is quick, for a branch that others can go on from.
    pub(super) elsewhere: bool,
}

impl Tree {
    pub(super) fn git(&self, args: &[&str], input: &[u8]) -> Result<transport::Output> {
        transport::project_git(&self.dir, args, input, None)
    }
    pub(super) fn text(&self, args: &[&str]) -> Result<String> {
        let out = self.git(args, &[])?;
        ensure!(out.success, "git {} failed on {}", args[0], self.branch);
        Ok(String::from_utf8(out.stdout)?.trim().to_owned())
    }

    /// A worktree of Spool's own, on its own branch. Everything in it is a
    /// commit, so an interrupted round is undone by returning to the last one.
    pub(super) fn open(
        dir: PathBuf,
        repo: &Path,
        branch: &str,
        base: &str,
        strict: bool,
    ) -> Result<Self> {
        let named =
            transport::project_git(repo, &["check-ref-format", "--branch", branch], &[], None)?;
        ensure!(named.success, "`{branch}` is not a valid branch name");
        let head =
            transport::project_git(repo, &["symbolic-ref", "-q", "--short", "HEAD"], &[], None)?;
        ensure!(
            String::from_utf8_lossy(&head.stdout).trim() != branch,
            "`{branch}` is checked out in your project. Choose a branch for Spool alone"
        );
        let tree = Self {
            dir,
            branch: branch.into(),
            strict,
            elsewhere: false,
        };
        if !tree.dir.join(".git").exists() {
            let full = format!("refs/heads/{branch}");
            let known = transport::project_git(
                repo,
                &["show-ref", "--verify", "--quiet", &full],
                &[],
                None,
            )?;
            let dir = tree.dir.to_str().context("expected a UTF-8 path")?;
            // Git still knows a worktree whose folder is gone, and would refuse
            // to add it again. One that is there without its `.git` stays.
            let gone = ["worktree", "remove", "--force", dir];
            transport::project_git(repo, &gone, &[], None)?;
            let args = if known.success {
                vec!["worktree", "add", dir, branch]
            } else {
                vec!["worktree", "add", "-b", branch, dir, base]
            };
            ensure!(
                transport::project_git(repo, &args, &[], None)?.success,
                "cannot create `{branch}`. Commit your project first, and check that no other worktree uses it"
            );
        }
        let on = tree.git(&["symbolic-ref", "-q", "--short", "HEAD"], &[])?;
        let on = String::from_utf8_lossy(&on.stdout);
        let on = match on.trim() {
            "" => "no branch",
            on => on,
        };
        // Only a person can have done this, so what is there may be theirs.
        ensure!(
            on == branch,
            "Spool's own worktree is on {on}, not on `{branch}`. Save what you need from {}, delete that folder and run this again",
            tree.dir.display()
        );
        // Git leaves this behind when it is interrupted, and then refuses to
        // go on. Nobody else works here, so it is not in use.
        let left = tree.text(&["rev-parse", "--git-path", "index.lock"])?;
        let left = tree.dir.join(left);
        if left.exists() {
            fs::remove_file(&left).with_context(|| format!("cannot remove {}", left.display()))?;
        }
        tree.text(&["reset", "--hard", "HEAD"])?;
        // A reset keeps new files that no commit has.
        tree.text(&["clean", "-fdq"])?;
        Ok(tree)
    }

    /// Carry on from the project's newest commit, before or after a merge.
    pub(super) fn follow(&self, repo: &Path) -> Result<Vec<String>> {
        let base = transport::project_git(repo, &["rev-parse", "HEAD"], &[], None)?;
        ensure!(base.success, "commit your project first");
        self.take(String::from_utf8(base.stdout)?.trim())
    }

    /// Add another line of work to the branch. It moves once, to a commit that
    /// passed its checks, and keeps its history, so it can always be pushed.
    /// Returns the commits that had to be left out for it.
    pub(super) fn take(&self, base: &str) -> Result<Vec<String>> {
        let within = |a: &str, b: &str| {
            Ok::<_, anyhow::Error>(
                self.git(&["merge-base", "--is-ancestor", a, b], &[])?
                    .success,
            )
        };
        if within(base, "HEAD")? {
            return Ok(vec![]);
        }
        self.go(match within("HEAD", base)? {
            true => Ok((base.to_owned(), vec![])),
            false => self.join(base, &[]),
        })
    }

    /// The branch with `base` in it, without some changes that fail elsewhere and
    /// without what no longer works then, as a commit beside it.
    pub(super) fn without(&self, base: &str, changes: &[String]) -> Result<String> {
        self.take(base)?;
        if changes.is_empty() {
            return self.head();
        }
        let made = self.join(base, changes);
        self.text(&["reset", "--hard", "HEAD"])?;
        Ok(made?.0)
    }

    /// Take back what makes a check fail here that nobody ran before it landed.
    pub(super) fn sift(&self, base: &str) -> Result<Vec<String>> {
        self.go(self.join(base, &[]))
    }

    fn go(&self, to: Result<(String, Vec<String>)>) -> Result<Vec<String>> {
        // Also ends a merge that was only tried.
        self.text(&["reset", "--hard", "HEAD"])?;
        let (to, lost) = to?;
        self.text(&["reset", "--hard", &to])?;
        Ok(lost)
    }

    /// Both lines of work as one commit. Where they do not go together, the
    /// changes here are put on top of `base`, and those that no longer fit or
    /// break a check there are left out. So are those in `without` in any case.
    fn join(&self, base: &str, without: &[String]) -> Result<(String, Vec<String>)> {
        let head = self.head()?;
        let commit = |tree: &str, lost: &[String]| {
            let title = match without {
                [] => "Merge the project's latest commits",
                _ => "Leave out what fails elsewhere",
            };
            let note: String = lost.iter().map(|c| format!("Left-out: {c}\n")).collect();
            let message = format!("{title}\n\n{note}");
            let args = ["commit-tree", tree, "-p", &head, "-p", base, "-F", "-"];
            let made = self.git(&args, message.as_bytes())?;
            ensure!(made.success, "cannot commit the merge");
            Ok::<_, anyhow::Error>(String::from_utf8(made.stdout)?.trim().to_owned())
        };
        let mut lost = without.to_vec();
        // Mostly everything else can stay as it is.
        let mut easy = match without {
            [] => {
                self.git(&["merge", "--no-commit", "--no-ff", base], &[])?
                    .success
            }
            _ => true,
        };
        for change in without {
            easy = easy && self.git(&["revert", "--no-commit", change], &[])?.success;
        }
        if easy {
            self.tidy(base)?;
            let both = commit(&self.text(&["write-tree"])?, &lost)?;
            if self.broken(&both, base)?.is_empty() {
                return Ok((both, lost));
            }
        }
        let mut last = base.to_owned();
        let own = self.made(&format!("{base}..{head}"))?.into_iter();
        let own = own.filter(|(change, _)| !lost.contains(change));
        let mut own = own
            .map(|(change, _)| Ok((self.patch(&change)?, change)))
            .collect::<Result<Vec<_>>>()?;
        let mut made: Vec<Option<String>> = vec![];
        // Where a check failed before, one change can repair it and the next
        // one break it again. Together that would not show.
        let alone = !self.strict && !self.failing(base, &[])?.is_empty();
        while !own.is_empty() {
            let most = if alone { 1 } else { own.len() };
            // Those before one that was taken out are still good.
            let on = made.iter().flatten().next_back().unwrap_or(&last).clone();
            made.extend(self.stack(&on, &own[made.len()..most], true)?);
            match self.trial(&last, &made)? {
                Trial::Passed => {
                    for ((_, change), made) in own.drain(..most).zip(made.drain(..)) {
                        match made {
                            Some(commit) => last = commit,
                            None => lost.push(change),
                        }
                    }
                }
                Trial::Broke(index, _) => {
                    made.truncate(index);
                    lost.push(own.remove(index).1);
                }
                Trial::Unsound(failing) => bail!(
                    "the project's latest commits fail its own checks: {}",
                    failing.join(", ")
                ),
            }
        }
        Ok((commit(&format!("{last}^{{tree}}"), &lost)?, lost))
    }

    /// What makes `head` out of `base`, change by change: a commit without any
    /// of them, with the first one, with the first two and so on, and those in
    /// `last` on top. None if the end is not the same as `head`, because then
    /// they say nothing about it.
    pub(super) fn steps(
        &self,
        base: &str,
        head: &str,
        last: &[String],
    ) -> Result<Option<Vec<String>>> {
        let mut own = self.made(&format!("{base}..{head}"))?;
        own.sort_by_key(|(change, _)| last.contains(change));
        let own = own
            .into_iter()
            .map(|(change, text)| Ok((self.patch(&change)?, text)))
            .collect::<Result<Vec<_>>>()?;
        let files = |commit: &str| self.text(&["rev-parse", &format!("{commit}^{{tree}}")]);
        let none = ["commit-tree", &files(base)?, "-p", base, "-m", "No change"];
        let mut steps = vec![self.text(&none)?];
        let made = self.stack(&steps[0], &own, false);
        self.text(&["reset", "--hard", "HEAD"])?;
        steps.extend(made?.into_iter().flatten());
        let same = steps.len() == own.len() + 1 && files(&steps[own.len()])? == files(head)?;
        Ok(same.then_some(steps))
    }

    fn patch(&self, change: &str) -> Result<Vec<u8>> {
        let args = ["diff-tree", "-p", "--binary", change];
        Ok(self.git(&args, &[])?.stdout)
    }

    /// The commits that merges in this range left out.
    pub(super) fn left_out(&self, range: &str) -> Result<String> {
        let trailer = "--format=%(trailers:key=Left-out,valueonly)";
        self.text(&["log", "--merges", trailer, range])
    }

    /// The changes in this range and what they say about themselves, without
    /// those that were left out.
    pub(super) fn made(&self, range: &str) -> Result<Vec<(String, String)>> {
        // One call also tells what merges left out. Git takes longer to start
        // than to answer.
        let form = "--format=%H %P%n%(trailers:key=Left-out,valueonly,separator=%x20)%n%s%n%n%b";
        let all = self.text(&["log", "--reverse", "-z", form, range])?;
        let (mut made, mut left) = (vec![], String::new());
        for one in all.split('\0') {
            let mut parts = one.splitn(3, '\n');
            let (Some(ids), Some(out), text) = (parts.next(), parts.next(), parts.next()) else {
                continue;
            };
            match ids.split_once(' ') {
                // It has more than one parent, so it is a merge.
                Some((_, parents)) if parents.contains(' ') => left.push_str(out),
                Some((commit, _)) => {
                    let text = text.unwrap_or_default().trim();
                    made.push((commit.to_owned(), text.to_owned()));
                }
                None => {}
            }
        }
        made.retain(|(commit, _)| !left.contains(commit));
        Ok(made)
    }

    pub(super) fn apply(&self, patch: &[u8]) -> Result<bool> {
        let args = ["apply", "--3way", "--index", "--whitespace=nowarn", "-"];
        Ok(self.git(&args, patch)?.success)
    }

    /// Let the project's own tools put the files changed since a commit in
    /// order, such as a formatter. What they do to other files does not count.
    fn tidy(&self, since: &str) -> Result<()> {
        let args = [
            "diff",
            "--cached",
            "--name-only",
            "-z",
            "--diff-filter=d",
            since,
        ];
        let names = self.git(&args, &[])?.stdout;
        let each = std::str::from_utf8(&names)?.split_terminator('\0');
        let changed = each.map(|name| (name.to_owned(), Default::default()));
        checks::tidy(&self.dir, &changed.collect())?;
        let args = ["update-index", "--remove", "-z", "--stdin"];
        ensure!(self.git(&args, &names)?.success, "cannot stage the change");
        Ok(())
    }

    /// Whether a patch fits on some commit. Nothing of it stays behind.
    pub(super) fn fits(&self, patch: &[u8], commit: &str) -> Result<bool> {
        let there = self.text(&["read-tree", "--reset", "-u", commit]);
        let fits = there.and_then(|_| self.apply(patch));
        self.text(&["reset", "--hard", "HEAD"])?;
        fits
    }

    pub(super) fn head(&self) -> Result<String> {
        self.text(&["rev-parse", "HEAD"])
    }

    /// Whether the project says there what has to pass.
    pub(super) fn planned(&self, commit: &str) -> Result<bool> {
        let plan = format!("{commit}:{}", checks::FILE);
        Ok(self.git(&["cat-file", "-e", &plan], &[])?.success)
    }

    /// Every check of the project on one exact commit, or some of them, and
    /// those whatever is remembered: they failed, and this computer can be the
    /// cause. Returns those that fail. Where all must pass, one is enough.
    pub(super) fn failing(&self, commit: &str, only: &[String]) -> Result<Vec<String>> {
        if !self.strict && !self.planned(commit)? {
            return Ok(vec![]);
        }
        let memory = checks::home(&self.dir)?;
        let choice = checks::Choice {
            only,
            again: !only.is_empty(),
            quick: self.strict || !only.is_empty(),
            // To find out which change fails, each answer has to count.
            light: self.elsewhere && only.is_empty(),
            ..Default::default()
        };
        let jobs = crate::cores::jobs();
        let out = checks::run_all(&self.dir, Some(commit), None, &memory, jobs, choice)?;
        let rows = out["failed"].as_array().context("missing result")?;
        Ok(rows
            .iter()
            .filter_map(|r| r["id"].as_str().map(str::to_owned))
            .collect())
    }

    /// The checks that fail on one commit and, unless all have to pass, did not
    /// on the one it builds on.
    pub(super) fn broken(&self, commit: &str, before: &str) -> Result<Vec<String>> {
        let mut failing = self.failing(commit, &[])?;
        if !self.strict && !failing.is_empty() {
            let known = self.failing(before, &[])?;
            failing.retain(|id| !known.contains(id));
        }
        Ok(failing)
    }

    /// One run of the checks for commits on top of each other. After a failure,
    /// only what failed is run again on some of them, until it is clear which
    /// is the first to fail. So that costs little, also among many.
    pub(super) fn trial(&self, base: &str, made: &[Option<String>]) -> Result<Trial> {
        let commits = made.iter().enumerate();
        let commits = commits.filter_map(|(n, commit)| Some((n, commit.as_deref()?)));
        let commits: Vec<_> = commits.collect();
        let Some((_, last)) = commits.last() else {
            return Ok(Trial::Passed);
        };
        let mut failing = self.broken(last, base)?;
        if failing.is_empty() {
            return Ok(Trial::Passed);
        }
        let (mut low, mut high) = (0, commits.len());
        while low < high {
            let at = (low + high) / 2;
            let commit = if at == 0 { base } else { commits[at - 1].1 };
            let now = self.failing(commit, &failing)?;
            if now.is_empty() {
                low = at + 1;
            } else {
                (high, failing) = (at, now);
            }
        }
        Ok(match high.checked_sub(1) {
            Some(first) => Trial::Broke(commits[first].0, failing),
            // It can be this computer that is to blame. GitHub will tell.
            None if self.strict && !self.elsewhere => Trial::Unsound(failing),
            None => Trial::Passed,
        })
    }

    /// A commit for each change, one on top of the other, with `tidy` in the
    /// project's own format. One that does not fit gets none.
    fn stack(
        &self,
        on: &str,
        changes: &[(Vec<u8>, String)],
        tidy: bool,
    ) -> Result<Vec<Option<String>>> {
        let (mut last, mut made) = (on.to_owned(), vec![]);
        // Nothing else stays, also not of a change that does not fit.
        let clean = |commit: &str| {
            self.text(&["read-tree", "--reset", "-u", commit])?;
            self.text(&["clean", "-fdq"])
        };
        clean(on)?;
        for (patch, message) in changes {
            let fits = self.apply(patch)?;
            if fits {
                if tidy {
                    self.tidy(&last)?;
                }
                let tree = self.text(&["write-tree"])?;
                let args = ["commit-tree", &tree, "-p", &last, "-F", "-"];
                let commit = self.git(&args, message.as_bytes())?;
                ensure!(commit.success, "cannot commit the change");
                last = String::from_utf8(commit.stdout)?.trim().to_owned();
            }
            made.push(fits.then(|| last.clone()));
            clean(&last)?;
        }
        Ok(made)
    }

    /// Commit changes aside. The branch and its files stay as they are, so
    /// other work goes on there while these commits are checked.
    pub(super) fn aside(&self, changes: &[(Vec<u8>, String)]) -> Result<Vec<Option<String>>> {
        let made = self.stack(&self.head()?, changes, true);
        self.text(&["reset", "--hard", "HEAD"])?;
        made
    }

    /// Move the branch to a commit that passed, from where it was then.
    pub(super) fn advance(&self, from: &str, to: &str) -> Result<()> {
        let name = format!("refs/heads/{}", self.branch);
        self.text(&["update-ref", &name, to, from])?;
        self.text(&["reset", "--hard", "HEAD"])?;
        Ok(())
    }

    /// Commit one change aside, check the exact commit, and only then move the
    /// branch. A change that fails is never on it, not even for a moment.
    pub(super) fn land(
        &self,
        change: (Vec<u8>, String),
        check: impl FnOnce(&str) -> Result<Vec<String>>,
    ) -> Result<Landing> {
        let head = self.head()?;
        let landing = (|| {
            let Some(commit) = self.stack(&head, &[change], true)?.remove(0) else {
                return Ok(Landing::Overtaken);
            };
            let failing = check(&commit)?;
            Ok(if failing.is_empty() {
                self.advance(&head, &commit)?;
                Landing::Landed(commit)
            } else {
                Landing::Broke(failing)
            })
        })();
        self.text(&["reset", "--hard", "HEAD"])?;
        landing
    }
}

/// What the checks say about commits that wait beside the branch.
pub(super) enum Trial {
    Passed,
    /// The first change that fails, and what fails with it.
    Broke(usize, Vec<String>),
    /// These fail without any of the changes, so none of them is to blame.
    Unsound(Vec<String>),
}

pub(super) enum Landing {
    Landed(String),
    /// It no longer fits on what landed before.
    Overtaken,
    /// What spoke against it, such as the checks that failed.
    Broke(Vec<String>),
}
