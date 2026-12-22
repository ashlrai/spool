//! A branch that only Spool writes to, in a worktree of its own. A change is
//! applied there, committed aside and checked together with all that landed
//! before it. Only then does the branch move. Your checkout is never touched.
use super::*;
use crate::{checks, transport};

pub(super) struct Tree {
    pub(super) dir: PathBuf,
    pub(super) branch: String,
    /// Every check has to pass. Otherwise those that failed before may go on
    /// failing, and a project without a list of checks has none to fail.
    pub(super) strict: bool,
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
        ensure!(
            tree.text(&["symbolic-ref", "--short", "HEAD"])? == branch,
            "Spool's own worktree is on another branch"
        );
        tree.text(&["reset", "--hard", "HEAD"])?;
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
        let to = match within("HEAD", base)? {
            true => Ok((base.to_owned(), vec![])),
            false => self.join(base),
        };
        // Also ends a merge that was only tried.
        self.text(&["reset", "--hard", "HEAD"])?;
        let (to, lost) = to?;
        self.text(&["reset", "--hard", &to])?;
        Ok(lost)
    }

    /// Both lines of work as one commit. Where they do not go together, the
    /// changes here are put on top of `base` one by one, and those that no
    /// longer fit or break a check there are left out.
    fn join(&self, base: &str) -> Result<(String, Vec<String>)> {
        let head = self.head()?;
        let commit = |tree: &str, note: &str| {
            let message = format!("Merge the project's latest commits\n\n{note}");
            let args = ["commit-tree", tree, "-p", &head, "-p", base, "-F", "-"];
            let made = self.git(&args, message.as_bytes())?;
            ensure!(made.success, "cannot commit the merge");
            Ok::<_, anyhow::Error>(String::from_utf8(made.stdout)?.trim().to_owned())
        };
        if self
            .git(&["merge", "--no-commit", "--no-ff", base], &[])?
            .success
        {
            let both = commit(&self.text(&["write-tree"])?, "")?;
            if self.broken(&both, base)?.is_empty() {
                return Ok((both, vec![]));
            }
        }
        let failing = match self.strict {
            true => self.failing(base)?,
            false => vec![],
        };
        ensure!(
            failing.is_empty(),
            "the project's latest commits fail its own checks: {}",
            failing.join(", ")
        );
        let range = format!("{base}..{head}");
        let left = self.left_out(&range)?;
        let mut tree = self.text(&["rev-parse", &format!("{base}^{{tree}}")])?;
        let mut last = base.to_owned();
        let mut lost = vec![];
        let own = self.text(&["rev-list", "--reverse", "--no-merges", &range])?;
        for change in own.lines().filter(|c| !left.contains(c)) {
            self.text(&["read-tree", "--reset", "-u", &tree])?;
            let patch = self.git(&["diff-tree", "-p", "--binary", change], &[])?;
            if self.apply(&patch.stdout)? {
                let next = self.text(&["write-tree"])?;
                let made = commit(&next, "")?;
                if self.broken(&made, &last)?.is_empty() {
                    (tree, last) = (next, made);
                    continue;
                }
            }
            lost.push(change.to_owned());
        }
        let note: String = lost.iter().map(|c| format!("Left-out: {c}\n")).collect();
        Ok((commit(&tree, &note)?, lost))
    }

    /// The commits that merges in this range left out.
    pub(super) fn left_out(&self, range: &str) -> Result<String> {
        let trailer = "--format=%(trailers:key=Left-out,valueonly)";
        self.text(&["log", "--merges", trailer, range])
    }

    /// The changes in this range and what they say about themselves, without
    /// those that were left out.
    pub(super) fn made(&self, range: &str) -> Result<Vec<(String, String)>> {
        let left = self.left_out(range)?;
        let form = "--format=%H%n%s%n%n%b";
        let all = self.text(&["log", "--no-merges", "--reverse", "-z", form, range])?;
        let made = all.split('\0').filter_map(|c| c.split_once('\n'));
        let made = made.filter(|(commit, _)| !left.contains(commit));
        let row = |(commit, text): (&str, &str)| (commit.to_owned(), text.trim().to_owned());
        Ok(made.map(row).collect())
    }

    pub(super) fn apply(&self, patch: &[u8]) -> Result<bool> {
        let args = ["apply", "--3way", "--index", "--whitespace=nowarn", "-"];
        Ok(self.git(&args, patch)?.success)
    }

    /// Let the project's own tools put the files of a change in order, such as
    /// a formatter. What they do to other files stays behind.
    fn tidy(&self) -> Result<()> {
        let args = ["diff", "--cached", "--name-only", "-z", "--diff-filter=d"];
        let names = self.git(&args, &[])?.stdout;
        let each = std::str::from_utf8(&names)?.split_terminator('\0');
        let changed = each.map(|name| (name.to_owned(), Default::default()));
        checks::tidy(&self.dir, &changed.collect())?;
        let args = ["update-index", "-z", "--stdin"];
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

    /// Every check of the project on one exact commit. Returns those that fail.
    pub(super) fn failing(&self, commit: &str) -> Result<Vec<String>> {
        if !self.strict && !self.planned(commit)? {
            return Ok(vec![]);
        }
        let memory = checks::home(&self.dir)?;
        let jobs = checks::jobs();
        let out = checks::run_all(
            &self.dir,
            Some(commit),
            None,
            &memory,
            jobs,
            Default::default(),
        )?;
        let rows = out["failed"].as_array().context("missing result")?;
        Ok(rows
            .iter()
            .filter_map(|r| r["id"].as_str().map(str::to_owned))
            .collect())
    }

    /// The checks that fail on one commit and, unless all have to pass, did not
    /// on the one it builds on.
    pub(super) fn broken(&self, commit: &str, before: &str) -> Result<Vec<String>> {
        let mut failing = self.failing(commit)?;
        if !self.strict && !failing.is_empty() {
            let known = self.failing(before)?;
            failing.retain(|id| !known.contains(id));
        }
        Ok(failing)
    }

    /// Apply, commit aside, check the exact commit, and only then move the
    /// branch. A change that fails is never on it, not even for a moment.
    pub(super) fn land(
        &self,
        patch: &[u8],
        message: &str,
        check: impl FnOnce(&str) -> Result<Vec<String>>,
    ) -> Result<Landing> {
        let head = self.head()?;
        let outcome = (|| {
            if !self.apply(patch)? {
                return Ok(Landing::Overtaken);
            }
            self.tidy()?;
            let tree = self.text(&["write-tree"])?;
            let made = self.git(
                &["commit-tree", &tree, "-p", &head, "-F", "-"],
                message.as_bytes(),
            )?;
            ensure!(made.success, "cannot commit the change");
            let commit = String::from_utf8(made.stdout)?.trim().to_owned();
            let failing = check(&commit)?;
            if !failing.is_empty() {
                return Ok(Landing::Broke(failing));
            }
            let name = format!("refs/heads/{}", self.branch);
            self.text(&["update-ref", &name, &commit, &head])?;
            Ok(Landing::Landed(commit))
        })();
        self.text(&["reset", "--hard", "HEAD"])?;
        outcome
    }
}

pub(super) enum Landing {
    Landed(String),
    /// It no longer fits on top of what landed before it.
    Overtaken,
    /// What spoke against it, such as the checks that failed with it.
    Broke(Vec<String>),
}
