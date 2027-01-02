//! A branch that only Spool writes to, in a worktree of its own. A change is
//! applied there, committed aside and checked together with all that landed
//! before it. Only then does the branch move. Your checkout is never touched.
use super::*;
use crate::{checks, transport};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

mod first;
mod left;
pub(super) use first::Line;

#[derive(Clone)]
pub(super) struct Tree {
    pub(super) dir: PathBuf,
    pub(super) branch: String,
    /// Every check has to pass. Otherwise those that failed before may go on
    /// failing, and a project without a list of checks has none to fail.
    pub(super) strict: bool,
    /// Everything is checked on GitHub before it is merged. So nothing waits for
    /// a check here, and a landing gets no more than a short look.
    pub(super) elsewhere: bool,
    /// Other computers of this person that may run some of the checks.
    pub(super) hosts: Vec<String>,
}

/// Settles each file that clashes in this index. False if `fit` cannot do that in one of them, or
/// if none clashes.
fn settle(dir: &Path, index: &Path, fit: Fit) -> Result<bool> {
    let all = settled(dir, Some(index), fit)?;
    let Some(all) = all.into_iter().collect::<Option<Vec<_>>>() else {
        return Ok(false);
    };
    put_in(dir, Some(index), &all)?;
    Ok(!all.is_empty())
}

/// Puts these contents into an index.
fn put_in(dir: &Path, index: Option<&Path>, entries: &[String]) -> Result<()> {
    for entry in entries {
        let args = ["update-index", "--cacheinfo", entry];
        let done = transport::project_git(dir, &args, &[], index)?;
        ensure!(done.success, "cannot settle a conflict");
    }
    Ok(())
}

/// What a file has to be, from what was there and what each side made of it.
type Fit = fn(&str, &str, &str) -> Result<Option<String>>;

/// Each file that clashes in this index, with what `fit` makes of what was there and both sides.
/// None for one that it cannot settle, or that only one side still has.
fn settled(dir: &Path, index: Option<&Path>, fit: Fit) -> Result<Vec<Option<String>>> {
    let said = |args: &[&str], input: &[u8]| {
        let out = transport::project_git(dir, args, input, index)?;
        ensure!(out.success, "cannot read both sides of a conflict");
        Ok(out.stdout)
    };
    let Ok(listed) = String::from_utf8(said(&["ls-files", "--unmerged", "-z"], &[])?) else {
        return Ok(vec![None]);
    };
    let mut clash: BTreeMap<&str, Vec<(&str, &str)>> = BTreeMap::new();
    for row in listed.split_terminator('\0') {
        let (what, name) = row.split_once('\t').context("a file that clashes")?;
        let mut what = what.split(' ');
        let side = what.next().zip(what.next()).context("its content")?;
        clash.entry(name).or_default().push(side);
    }
    let one = |(name, sides): (&str, Vec<(&str, &str)>)| {
        // Where one side made it or took it away, there are only two. A link or another
        // repository has no lines.
        let file = sides.iter().all(|(mode, _)| mode.starts_with("100"));
        let ([(_, base), (mode, one), (_, two)], true) = (&sides[..], file) else {
            return Ok(None);
        };
        let text = |blob| said(&["cat-file", "blob", blob], &[]).map(String::from_utf8);
        let (Ok(base), Ok(one), Ok(two)) = (text(base)?, text(one)?, text(two)?) else {
            return Ok(None);
        };
        let Some(both) = fit(&base, &one, &two)? else {
            return Ok(None);
        };
        let blob = said(&["hash-object", "-w", "--stdin"], both.as_bytes())?;
        Ok(Some(format!(
            "{mode},{},{name}",
            String::from_utf8(blob)?.trim()
        )))
    };
    clash.into_iter().map(one).collect()
}

/// The checks that the project's latest commits fail by themselves, and how that is said.
#[derive(Debug)]
pub(super) struct Unsound(pub(super) String, pub(super) String);

impl std::fmt::Display for Unsound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}

impl std::error::Error for Unsound {}

/// Nothing can be put on commits that fail by themselves.
fn sound(failing: &[String]) -> Result<()> {
    let failing = failing.join(", ");
    let said = format!("the project's latest commits fail its own checks: {failing}");
    ensure!(failing.is_empty(), Unsound(failing, said));
    Ok(())
}

/// The jobs whose changes a commit with this text has. A squash can have many.
pub(super) fn jobs(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .filter_map(|line| line.strip_prefix("Spool-Job: "))
}

/// How long that may take, however busy this computer is.
const LOOK: Duration = Duration::from_secs(60);

/// What the project's own tools did to many changes at once is a commit, but no
/// change of anyone's.
pub(super) const ORDER: &str = "Put the latest changes in order";

/// A merge of changes that the project has already, with other commits than these.
pub(super) struct Arrival {
    commit: String,
    /// The commit of the project that has them, and the last one of them here.
    pub(super) with: String,
    head: String,
    pub(super) changes: Vec<String>,
}

/// The worktree of this project that has a branch.
fn elsewhere(repo: &Path, full: &str) -> Option<String> {
    let list = ["worktree", "list", "--porcelain"];
    let out = transport::project_git(repo, &list, &[], None).ok()?.stdout;
    let out = String::from_utf8(out).ok()?;
    let mut blocks = out.split("\n\n");
    let has = |block: &&str| {
        block
            .lines()
            .any(|line| line.strip_prefix("branch ") == Some(full))
    };
    let block = blocks.find(has)?;
    Some(block.lines().next()?.strip_prefix("worktree ")?.into())
}

/// A branch of the project that leaves no room for this one. Git keeps branches like files
/// in folders, so `spool` and `spool/ready` cannot both be there.
fn in_the_way(repo: &Path, full: &str) -> Option<String> {
    let below = format!("{full}/");
    let above = full.match_indices('/').skip(2).map(|(at, _)| &full[..at]);
    let names: Vec<_> = above.chain([&*below]).collect();
    let args = [&["for-each-ref", "--format=%(refname)"], &*names].concat();
    let out = transport::project_git(repo, &args, &[], None).ok()?.stdout;
    let out = String::from_utf8(out).ok()?;
    let mut found = out
        .lines()
        .filter(|name| names.contains(name) || name.starts_with(&below));
    Some(found.next()?.strip_prefix("refs/heads/")?.into())
}

/// Let Git make this branch or a worktree for it from `base`, or say why there is none.
fn make(repo: &Path, branch: &str, base: &str, args: &[&str]) -> Result<()> {
    let git = transport::project_command(repo, args)?;
    let (made, said) = transport::heard(git, &[], 120_000, 1 << 16)?;
    ensure!(made.success, refused(repo, branch, base, &said));
    Ok(())
}

fn refused(repo: &Path, branch: &str, base: &str, said: &str) -> String {
    let full = format!("refs/heads/{branch}");
    if let Some(other) = elsewhere(repo, &full) {
        return format!(
            "`{branch}` is in use in {other}, such as by another factory. Go on there, or name another `branch` in improve.json"
        );
    }
    match in_the_way(repo, &full) {
        Some(other) => format!(
            "Git cannot have `{branch}` beside your branch `{other}`. Rename yours, or name another branch for Spool"
        ),
        None => {
            let commit = format!("{base}^{{commit}}");
            let there = ["rev-parse", "--verify", "--quiet", &commit];
            let there = transport::project_git(repo, &there, &[], None);
            // Without a commit Git calls `HEAD` a wrong name.
            let why = match there.is_ok_and(|there| there.success) {
                true => crate::checks::gist(said).unwrap_or_default(),
                false => ". Commit your project first".into(),
            };
            format!("cannot create `{branch}`{why}")
        }
    }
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

    pub(super) fn detached<T>(
        repo: &Path,
        base: &str,
        use_tree: impl FnOnce(&Self) -> Result<T>,
    ) -> Result<T> {
        let room = crate::storage::Folder::new()?;
        let dir = room.path().join("tree");
        let path = dir.to_str().context("expected a UTF-8 path")?;
        let git = |args| transport::project_git(repo, args, &[], None);
        let args = ["worktree", "add", "--detach", path, base];
        ensure!(git(&args)?.success, "cannot check out the repair baseline");
        let tree = Self {
            dir: dir.clone(),
            branch: base.into(),
            strict: true,
            elsewhere: false,
            hosts: vec![],
        };
        let answer = use_tree(&tree);
        let removed = git(&["worktree", "remove", "--force", path]);
        let answer = answer?;
        ensure!(removed?.success, "cannot remove the repair worktree");
        Ok(answer)
    }

    /// Whether this project made the worktree, although that points to where nothing is. So
    /// it is once the project's folder has another name.
    fn known(&self, objects: &Path) -> bool {
        let at = fs::read_to_string(self.dir.join(".git")).unwrap_or_default();
        let Some(name) = at.trim().rsplit(['/', '\\']).next() else {
            return false;
        };
        let kept = objects.with_file_name("worktrees").join(name);
        let back = fs::read_to_string(kept.join("gitdir")).unwrap_or_default();
        !back.trim().is_empty()
            && kept.join(back.trim()).canonicalize().ok()
                == self.dir.join(".git").canonicalize().ok()
    }

    /// A worktree has the branches and commits of the project it was made from, so work for
    /// another one would land there and not here.
    fn belongs(&self, repo: &Path) -> Result<()> {
        let of = |dir: &Path| crate::checks::objects(dir);
        let here = of(repo)?;
        if of(&self.dir).is_err() && self.known(&here) {
            transport::project_git(repo, &["worktree", "repair"], &[], None)?;
        }
        // One that cannot be read is told of below.
        let Some(other) = of(&self.dir).ok().filter(|other| *other != here) else {
            return Ok(());
        };
        // It is told as a person knows it: the folder that holds `.git`.
        let name = |objects: &Path| {
            let git = objects.parent().unwrap_or(objects);
            let at = git.parent().filter(|_| git.ends_with(".git"));
            at.unwrap_or(git).display().to_string()
        };
        bail!(
            "{} holds the work for another project, {}. Start this one with `--id NAME`, so that {} has its own",
            self.dir.display(),
            name(&other),
            name(&here)
        );
    }

    /// A worktree of Spool's own, on its own branch. Everything in it is a
    /// commit, so an interrupted round is undone by returning to the last one.
    /// What a person lands by hand is not `strict`. That worktree is on no branch, and only
    /// `advance` moves the one it is for. So the person can have it at any time, also if this
    /// was cut off.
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
        left::recover(repo, &dir, Some(branch))?;
        let tree = Self {
            dir,
            branch: branch.into(),
            strict,
            elsewhere: false,
            hosts: vec![],
        };
        let apart = !strict;
        let how = if apart { "--detach" } else { "--checkout" };
        if apart {
            tree.alone(repo)?;
            let has = ["rev-parse", "--verify", "--quiet", &tree.own()];
            if !transport::project_git(repo, &has, &[], None)?.success {
                make(repo, branch, base, &["branch", branch, base])?;
            }
        }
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
                vec!["worktree", "add", how, dir, branch]
            } else {
                vec!["worktree", "add", "-b", branch, dir, base]
            };
            make(repo, branch, base, &args)?;
        }
        tree.belongs(repo)?;
        let on = tree.git(&["symbolic-ref", "-q", "--short", "HEAD"], &[])?;
        // With -q, Git exits 1 for a detached HEAD, but other failures (for
        // example an unreadable worktree) do not establish a detached state.
        ensure!(
            on.success || (on.code == Some(1) && on.stdout.is_empty()),
            "cannot read Spool's own worktree branch in {}. Preserve that folder and check that Git can read it",
            tree.dir.display()
        );
        let on = String::from_utf8_lossy(&on.stdout);
        let on = match on.trim() {
            "" => "no branch",
            on => on,
        };
        // Only a person can have done this, so what is there may be theirs.
        ensure!(
            on == branch || apart && on == "no branch",
            "Spool's own worktree is on {on}, not on `{branch}`. Save what you need from {}, delete that folder and run this again",
            tree.dir.display()
        );
        tree.clear("HEAD")?;
        if apart {
            tree.text(&["checkout", "--quiet", "--detach", &tree.own()])?;
        }
        Ok(tree)
    }

    /// The branch, by its whole name.
    fn own(&self) -> String {
        format!("refs/heads/{}", self.branch)
    }

    /// What is on the branch must not change under somebody who has it checked out.
    fn alone(&self, repo: &Path) -> Result<()> {
        let at = |dir: &Path| dir.canonicalize().ok();
        if let Some(other) = elsewhere(repo, &self.own())
            && at(Path::new(&other)).is_some_and(|other| Some(other) != at(&self.dir))
        {
            bail!(
                "`{}` is checked out in {other}. Switch to another branch there, or choose one for Spool alone",
                self.branch
            );
        }
        Ok(())
    }

    /// Only what this commit has, also after an interruption.
    fn clear(&self, commit: &str) -> Result<()> {
        self.text(&["reset", "--hard", commit])?;
        // A reset keeps new files that no commit has.
        self.text(&["clean", "-fdq"])?;
        Ok(())
    }

    /// Another worktree of Spool's own with this commit, so that work there
    /// keeps nobody from working here.
    pub(super) fn beside(&self, name: &str, commit: &str) -> Result<Self> {
        let dir = self.dir.with_file_name(name);
        left::recover(&self.dir, &dir, None)?;
        if !dir.join(".git").exists() {
            let dir = dir.to_str().context("expected a UTF-8 path")?;
            self.text(&["worktree", "add", "--force", "--detach", dir, commit])?;
        }
        let beside = Self {
            dir,
            ..self.clone()
        };
        beside.clear(commit)?;
        Ok(beside)
    }

    /// The project's newest commit, before or after a merge. The branch carries on from it.
    pub(super) fn newest(repo: &Path) -> Result<String> {
        let base = transport::project_git(repo, &["rev-parse", "HEAD"], &[], None)?;
        ensure!(base.success, "commit your project first");
        Ok(String::from_utf8(base.stdout)?.trim().into())
    }

    /// Whether one commit is part of the history of another one.
    pub(super) fn within(&self, a: &str, b: &str) -> Result<bool> {
        let args = ["merge-base", "--is-ancestor", a, b];
        Ok(self.git(&args, &[])?.success)
    }

    /// Add another line of work to the branch. It moves once, to a commit that
    /// passed its checks, and keeps its history, so it can always be pushed.
    /// Returns the commits that had to be left out for it.
    pub(super) fn take(&self, base: &str) -> Result<Vec<String>> {
        if self.within(base, "HEAD")? {
            return Ok(vec![]);
        }
        self.go(match self.within("HEAD", base)? {
            true => Ok((base.to_owned(), vec![])),
            false => self.join(base, &[]),
        })
    }

    /// The same with commits that fail by themselves, because a repair can only be made on top of
    /// them. Until that lands, nothing says that the branch passes.
    pub(super) fn take_unsound(&self, base: &str) -> Result<Vec<String>> {
        let unchecked = Self {
            elsewhere: true,
            ..self.clone()
        };
        unchecked.take(base)
    }

    /// The branch with `base` in it, without some changes that fail elsewhere and
    /// without what no longer works then, as a commit beside it.
    pub(super) fn without(&self, base: &str, changes: &[String]) -> Result<String> {
        self.take(base)?;
        if changes.is_empty() {
            return self.head();
        }
        let left = self.left_out(&format!("{base}..HEAD"))?;
        let changes = changes
            .iter()
            .filter(|change| !left.lines().any(|line| line == *change))
            .cloned()
            .collect::<Vec<_>>();
        if changes.is_empty() {
            return self.head();
        }
        let made = self.join(base, &changes);
        self.text(&["reset", "--hard", "HEAD"])?;
        Ok(made?.0)
    }

    /// Take back what makes a check fail here that nobody ran before it landed.
    pub(super) fn sift(&self, base: &str) -> Result<Vec<String>> {
        self.leave_out(base, &[])
    }

    /// The same, and these changes in any case. Returns all that are gone with it.
    pub(super) fn leave_out(&self, base: &str, changes: &[String]) -> Result<Vec<String>> {
        self.go(self.join(base, changes))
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
        let mut lost = without.to_vec();
        while let Some(both) = self.both(base, without, &mut lost)? {
            let failing = self.broken(&both, base)?;
            if failing.is_empty() {
                return Ok((both, lost));
            }
            let mut guilty = self.guilty(base, &both, &failing)?;
            guilty.retain(|change| !lost.contains(change));
            if guilty.is_empty() {
                // With all of them made again, it would fail the same way.
                if self.strict {
                    sound(&self.failing(base, &failing)?)?;
                }
                break;
            }
            lost.extend(guilty);
        }
        let mut last = base.to_owned();
        let own = self.made(&format!("{base}..{head}"))?.into_iter();
        let own = own.filter(|(change, _)| !lost.contains(change));
        let mut own = own
            .map(|(change, _)| Ok((self.patch(&change, false)?, change)))
            .collect::<Result<Vec<_>>>()?;
        let mut made: Vec<Option<String>> = vec![];
        // Where a check failed before, one change can repair it and the next
        // one break it again. Together that would not show.
        let alone = !self.strict && !self.failing(base, &[])?.is_empty();
        while !own.is_empty() {
            let most = if alone { 1 } else { own.len() };
            // Those before one that was taken out are still good.
            let on = made.iter().flatten().next_back().unwrap_or(&last).clone();
            made.extend(self.stack(&on, &own[made.len()..most], !self.elsewhere)?);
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
                    // The later of two that contradict each other fails with it.
                    // Each passes alone, so both stay out.
                    let later = (own[index].0.clone(), String::new());
                    let mut partner = None;
                    for (k, (patch, _)) in own.iter().enumerate().take(index) {
                        let earlier = (patch.clone(), String::new());
                        if self.contradicts(base, &earlier, &later)? {
                            partner = Some(k);
                            break;
                        }
                    }
                    lost.push(own.remove(index).1);
                    if let Some(k) = partner {
                        lost.push(own.remove(k).1);
                        made.clear();
                        last = base.to_owned();
                    }
                }
                Trial::Unsound(failing) => sound(&failing)?,
            }
        }
        let mut files = format!("{last}^{{tree}}");
        if self.elsewhere {
            self.text(&["read-tree", "--reset", "-u", &last])?;
            self.tidy(base)?;
            files = self.text(&["write-tree"])?;
        }
        Ok((self.united(["HEAD", base], without, &files, &lost)?, lost))
    }

    /// A commit of these files that ends both lines of work and says what was left out.
    fn united(
        &self,
        both: [&str; 2],
        without: &[String],
        files: &str,
        lost: &[String],
    ) -> Result<String> {
        let title = match without {
            [] => "Merge the project's latest commits",
            _ => "Leave out what fails elsewhere",
        };
        let note: String = lost.iter().map(|c| format!("Left-out: {c}\n")).collect();
        let message = format!("{title}\n\n{note}");
        let args = [
            "commit-tree",
            files,
            "-p",
            both[0],
            "-p",
            both[1],
            "-F",
            "-",
        ];
        let made = self.git(&args, message.as_bytes())?;
        ensure!(made.success, "cannot commit the merge");
        Ok(String::from_utf8(made.stdout)?.trim().to_owned())
    }

    /// Both lines of work as one commit that nobody has checked, without the changes in `lost`
    /// and without those that clash. None if only making all of them again can tell.
    fn both(
        &self,
        base: &str,
        without: &[String],
        lost: &mut Vec<String>,
    ) -> Result<Option<String>> {
        // Mostly everything else can stay as it is.
        let merge = ["merge", "--no-commit", "--no-ff", base];
        let mut easy = match lost.is_empty() {
            true => self.git(&merge, &[])?.success,
            false => self.within(base, "HEAD")?,
        };
        for change in &*lost {
            easy = easy && self.git(&["revert", "--no-commit", change], &[])?.success;
        }
        // What clashes is mostly in a few files. Only their changes have to be made again, and
        // a branch can be thousands of changes ahead. Where checks may fail already, each one
        // has to be tried alone.
        if !easy && !(self.strict && self.again(base, &self.head()?, lost)?) {
            return Ok(None);
        }
        self.tidy(base)?;
        let files = self.text(&["write-tree"])?;
        self.united(["HEAD", base], without, &files, lost).map(Some)
    }

    /// Leaves both lines of work in the worktree, without the changes in `lost`. In a file where
    /// they clash, the changes here are put on top of `base` one by one. One that does not fit
    /// there any more is lost, also in its other files. False if this does not settle it.
    fn again(&self, base: &str, head: &str, lost: &mut Vec<String>) -> Result<bool> {
        let own = self.every(&format!("{base}..{head}"))?;
        let ids: Vec<_> = own.iter().map(|(id, _)| id.as_str()).collect();
        let files = self.files_of(&ids)?;
        self.text(&["reset", "--hard", "HEAD"])?;
        let mut clash = BTreeSet::new();
        let merge = ["merge", "--no-commit", "--no-ff", base];
        if !self.git(&merge, &[])?.success {
            clash.extend(self.listed(&["diff", "--name-only", "-z", "--diff-filter=U"])?);
            if clash.is_empty() {
                return Ok(false);
            }
            self.put(base, &clash)?;
        }
        // Where each file that clashes is as it has to be, and which of them is not yet.
        let (mut found, mut open) = (BTreeMap::new(), clash.clone());
        let mut gone = lost.clone();
        loop {
            // The newest first, because an older one can be below it.
            gone.sort_by_key(|id| std::cmp::Reverse(ids.iter().position(|own| own == id)));
            for id in &gone {
                let Some(all) = files.get(id) else {
                    return Ok(false);
                };
                let rest: Vec<_> = all.difference(&clash).map(String::as_str).collect();
                // What others made of the file stays, and only the change itself goes.
                if !rest.is_empty() && !self.applied(&self.part(id, true, &rest)?, land::off)? {
                    clash.extend(all.iter().cloned());
                    open.extend(all.iter().cloned());
                    self.put(base, all)?;
                }
            }
            // It also has to fit on a command line of Windows.
            if clash.len() > 256 {
                return Ok(false);
            }
            let there = self.text(&["write-tree"])?;
            if open.is_empty() {
                break;
            }
            let own = own.iter().filter(|(id, _)| !lost.contains(id));
            let own =
                own.filter(|(id, _)| files.get(id).is_some_and(|all| !all.is_disjoint(&open)));
            let own: Vec<_> = own.collect();
            let names: Vec<_> = open.iter().map(String::as_str).collect();
            let mut parts = vec![];
            for some in own.chunks(64) {
                let ids: Vec<_> = some.iter().map(|(id, _)| id.as_str()).collect();
                let mut told = self.tell(&["-p", "--binary"], &ids, &names)?;
                parts.extend(some.iter().map(|(id, text)| {
                    let part = told.remove(id).unwrap_or_default();
                    (part, text.clone())
                }));
            }
            let made = self.stack(base, &parts, false)?;
            let last = made.iter().flatten().next_back();
            let last = last.cloned().unwrap_or_else(|| base.to_owned());
            let done = std::mem::take(&mut open);
            found.extend(done.iter().map(|file| (file.clone(), last.clone())));
            // Nobody misses an order. The project's own tools make it again.
            let own = own.iter().zip(&made).filter(|(_, made)| made.is_none());
            let own = own.filter(|((_, text), _)| text != ORDER);
            gone = own.map(|((id, _), _)| id.clone()).collect();
            lost.extend(gone.iter().cloned());
            let all = gone.iter().flat_map(|id| &files[id]);
            open.extend(
                all.filter(|file| clash.contains(*file) && !done.contains(*file))
                    .cloned(),
            );
            self.text(&["read-tree", "--reset", "-u", &there])?;
            if gone.is_empty() {
                break;
            }
        }
        let mut from: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
        for (file, commit) in found {
            from.entry(commit).or_default().insert(file);
        }
        for (commit, files) in &from {
            self.put(commit, files)?;
        }
        let both = self.text(&["write-tree"])?;
        self.text(&["read-tree", "--reset", "-u", &both])?;
        Ok(true)
    }

    /// Prepare the immutable inputs once for a search. Reordering borrows the
    /// same binary patches, including when a dependency invalidates a hint.
    /// What `git diff-tree` says about each of these commits, or only about some files of them.
    /// One call is for many, because Git takes longer to start than to answer.
    fn tell(
        &self,
        how: &[&str],
        ids: &[&str],
        files: &[&str],
    ) -> Result<BTreeMap<String, Vec<u8>>> {
        let start = ["--literal-pathspecs", "diff-tree", "--stdin"];
        let args = [&start[..], how, &["--"], files].concat();
        let out = match self.git(&args, (ids.join("\n") + "\n").as_bytes()) {
            Err(error) if ids.len() > 1 && transport::too_long(&error) => {
                let (first, second) = ids.split_at(ids.len() / 2);
                let mut told = self.tell(how, first, files)?;
                told.append(&mut self.tell(how, second, files)?);
                return Ok(told);
            }
            out => out?,
        };
        ensure!(out.success, "cannot read what changed");
        let ids: BTreeSet<_> = ids.iter().map(|id| id.as_bytes()).collect();
        let (mut told, mut now) = (BTreeMap::new(), None);
        for piece in out.stdout.split_inclusive(|byte| matches!(byte, b'\n' | 0)) {
            if let Some(id) = ids.get(&piece[..piece.len() - 1]) {
                now = Some(
                    told.entry(String::from_utf8(id.to_vec())?)
                        .or_insert(vec![]),
                );
            } else if let Some(now) = &mut now {
                now.extend_from_slice(piece);
            }
        }
        Ok(told)
    }

    /// The files that each of these commits changed, from one call for all of them.
    pub(super) fn files_of(&self, ids: &[&str]) -> Result<BTreeMap<String, BTreeSet<String>>> {
        let told = self.tell(&["-r", "--name-only", "-z"], ids, &[])?;
        let each = told.into_iter().map(|(id, names)| {
            let names = String::from_utf8(names)?;
            let names = names.split_terminator('\0').map(str::to_owned);
            Ok((id, names.collect()))
        });
        each.collect()
    }

    /// Take these files as they are in a commit. The others stay.
    fn put(&self, commit: &str, files: &BTreeSet<String>) -> Result<()> {
        if files.is_empty() {
            return Ok(());
        }
        let names: String = files.iter().map(|file| format!("{file}\0")).collect();
        let from = ["--pathspec-from-file=-", "--pathspec-file-nul"];
        let args = [&["--literal-pathspecs", "reset", "-q", commit], &from[..]].concat();
        let done = self.git(&args, names.as_bytes())?;
        ensure!(done.success, "cannot take files of {commit}");
        Ok(())
    }

    /// What a commit changed in some of its files, or what takes that back.
    pub(super) fn part(&self, change: &str, back: bool, files: &[&str]) -> Result<Vec<u8>> {
        let mut args = vec!["--literal-pathspecs", "diff-tree"];
        args.extend(back.then_some("-R"));
        args.extend(["-p", "--binary", change, "--"]);
        args.extend(files);
        Ok(self.git(&args, &[])?.stdout)
    }

    /// What a commit changed, or what takes that back.
    pub(super) fn patch(&self, change: &str, back: bool) -> Result<Vec<u8>> {
        let mut args = vec!["diff-tree", "-p", "--binary", change];
        if back {
            args.insert(1, "-R");
        }
        Ok(self.git(&args, &[])?.stdout)
    }

    /// The commits that merges in this range left out.
    pub(super) fn left_out(&self, range: &str) -> Result<String> {
        let trailer = "--format=%(trailers:key=Left-out,valueonly)";
        self.text(&["log", "--merges", trailer, range])
    }

    /// Whether somebody else than the loop changed one of these files between these commits.
    pub(super) fn touched(&self, from: &str, to: &str, files: &[&String]) -> bool {
        let range = format!("{from}..{to}");
        let form = "--format=%x00%(trailers:key=Spool-Job,valueonly)";
        let log = ["log", "--no-merges", form, &range, "--"];
        let files = files.iter().map(|file| file.as_str());
        let log = Vec::from_iter(log.into_iter().chain(files));
        // Without an answer, its turn comes as before.
        let made = self.text(&log).unwrap_or_default();
        made.split('\0').skip(1).any(|job| job.trim().is_empty())
    }

    /// What others changed after this commit, in all files.
    pub(super) fn by_others(&self, from: &str) -> Result<BTreeSet<String>> {
        let range = format!("{from}..HEAD");
        let mut log = vec!["log", "--no-merges", "--invert-grep", "--grep=^Spool-Job: "];
        log.extend(["--format=", "--name-only", "-z", &range]);
        let names = self.text(&log)?;
        let names = names.split('\0').filter(|name| !name.is_empty());
        Ok(names.map(str::to_owned).collect())
    }

    /// The last change of the loop to one of these files between these commits.
    pub(super) fn last_own(&self, from: &str, to: &str, files: &[&String]) -> Option<String> {
        let range = format!("{from}..{to}");
        let log = ["log", "--no-merges", "--max-count=1", "--format=%H"];
        let log = log.into_iter().chain(["--grep=^Spool-Job: ", &range, "--"]);
        let files = files.iter().map(|file| file.as_str());
        let last = self.text(&Vec::from_iter(log.chain(files))).ok();
        last.filter(|commit| !commit.is_empty())
    }

    /// What came between these two commits, for whoever has to find out what broke: the
    /// commits that touched these files and what they did to them, or without one the
    /// names of the last commits.
    pub(super) fn since(&self, from: &str, to: &str, files: &[&String]) -> String {
        let range = format!("{from}..{to}");
        let files = files.iter().map(|file| file.as_str());
        let files = Vec::from_iter(["--"].into_iter().chain(files));
        let log = [
            "log",
            "--no-merges",
            "--max-count=10",
            "--format=%h %s",
            &range,
        ];
        let own = self.text(&[&log[..], &files].concat()).unwrap_or_default();
        if own.is_empty() {
            return self.text(&log).unwrap_or_default();
        }
        let diff = ["diff", "--no-ext-diff", "--no-color", from, to];
        let mut diff = self.text(&[&diff[..], &files].concat()).unwrap_or_default();
        super::improve::shorten(&mut diff, 4000);
        format!("{own}\n\n{diff}")
    }

    /// A person, or a merge queue, can squash or rebase what the loop sent. Then a commit of the
    /// project has all changes up to `head` and none of their commits, and to Git they would
    /// still be missing there. So this takes it in as the merge that it was.
    pub(super) fn settle(&self, with: &str, head: &str) -> Result<()> {
        let made = self.made(&format!("{with}..{head}"))?;
        let note: String = made
            .iter()
            .map(|(c, _)| format!("Arrived: {c}\n"))
            .collect();
        let message = format!("Take in what was merged with other commits\n\n{note}");
        let files = format!("{with}^{{tree}}");
        let args = ["commit-tree", &files, "-p", with, "-p", head, "-F", "-"];
        let both = self.git(&args, message.as_bytes())?;
        ensure!(both.success, "cannot commit the merge");
        self.take(String::from_utf8(both.stdout)?.trim())?;
        Ok(())
    }

    /// Every such merge in this range.
    pub(super) fn arrivals(&self, range: &str) -> Result<Vec<Arrival>> {
        let form = "--format=%H %P %(trailers:key=Arrived,valueonly,separator=%x20)";
        let all = self.text(&["log", "--merges", "--grep=^Arrived: ", form, range])?;
        let each = all.lines().filter_map(|line| {
            let mut ids = line.split_whitespace().map(str::to_owned);
            Some(Arrival {
                commit: ids.next()?,
                with: ids.next()?,
                head: ids.next()?,
                changes: ids.collect(),
            })
        });
        Ok(each.collect())
    }

    /// The changes in this range and what they say about themselves, without
    /// those that were left out or have arrived.
    pub(super) fn made(&self, range: &str) -> Result<Vec<(String, String)>> {
        let mut made = self.every(range)?;
        made.retain(|(_, text)| text != ORDER);
        Ok(made)
    }

    /// The same, and what put them in order.
    pub(super) fn every(&self, range: &str) -> Result<Vec<(String, String)>> {
        // One call also tells what merges left out. Git takes longer to start
        // than to answer.
        let form = "--format=%H %P%n%(trailers:key=Left-out,key=Arrived,valueonly,separator=%x20)%n%s%n%n%b";
        let (mut made, mut left) = (vec![], String::new());
        match self.text(&["log", "--reverse", "-z", form, range]) {
            Ok(all) => Self::read_changes(&all, &mut made, &mut left),
            Err(error) if transport::too_long(&error) => {
                // Take the traversal order once, using only object IDs. Looking
                // up each group without walking cannot introduce its ancestors.
                // The IDs keep the snapshot fixed even if refs move later.
                let ordered = self.text(&["rev-list", "--reverse", range, "--"])?;
                let commits = ordered.lines().collect::<Vec<_>>();
                ensure!(
                    !commits.is_empty()
                        && commits.iter().all(|id| {
                            matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit())
                        }),
                    "git rev-list did not return object IDs"
                );
                // Bound the command line on Windows too. Split a group further
                // only if all of its complete messages cannot fit in one call.
                for group in commits.chunks(128) {
                    self.read_group(form, group, &mut made, &mut left)?;
                }
            }
            Err(error) => return Err(error),
        }
        // A merge can name a change from an earlier group.
        made.retain(|(commit, _)| !left.contains(commit));
        Ok(made)
    }

    fn read_group(
        &self,
        form: &str,
        commits: &[&str],
        made: &mut Vec<(String, String)>,
        left: &mut String,
    ) -> Result<()> {
        let mut args = vec!["log", "--no-walk=unsorted", "-z", form];
        args.extend_from_slice(commits);
        args.push("--");
        match self.text(&args) {
            Ok(all) => Self::read_changes(&all, made, left),
            Err(error) if commits.len() > 1 && transport::too_long(&error) => {
                let (first, second) = commits.split_at(commits.len() / 2);
                self.read_group(form, first, made, left)?;
                self.read_group(form, second, made, left)?;
            }
            Err(error) => return Err(error),
        }
        Ok(())
    }

    fn read_changes(all: &str, made: &mut Vec<(String, String)>, left: &mut String) {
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
    }

    /// What a job changed, as a patch for this commit. It is empty if only line ends differ.
    /// A job can start from a draft that nobody committed. Git needs that file to know
    /// where a change belongs. Otherwise it takes lines that look the same, which can be
    /// those of another function.
    pub(super) fn change(
        &self,
        on: &str,
        before: &Map<String>,
        after: &Map<String>,
    ) -> Result<Vec<u8>> {
        let (mut was, mut now) = (Map::new(), Map::new());
        for (name, next) in edits_between(before, after) {
            let there = self.git(&["cat-file", "blob", &format!("{on}:{name}")], &[])?;
            let there = there.success.then_some(there.stdout);
            let (old, next) = kept_as(there.as_deref(), before.get(&name).cloned(), next);
            // Somebody else has taken it away already.
            if there.is_none() && next.is_none() {
                continue;
            }
            // A job makes a new file out of an empty one.
            if let Some(old) = old.filter(|old| there.is_some() || !old.is_empty()) {
                if there.as_deref() != Some(old.as_bytes()) {
                    let args = ["hash-object", "-w", "--no-filters", "--stdin"];
                    let kept = self.git(&args, old.as_bytes())?;
                    ensure!(kept.success, "cannot keep what {name} was before");
                }
                was.insert(name.clone(), old);
            }
            if let Some(next) = next {
                now.insert(name, next);
            }
        }
        let (before, after) = (was, now);
        if before == after {
            return Ok(vec![]);
        }
        patch::diff_for(&before, &after, self.head()?.len() == 64)
    }

    /// Where it clashes, both sides stay if one of them only adds something that stands by itself.
    pub(super) fn apply(&self, patch: &[u8]) -> Result<bool> {
        self.applied(patch, land::both_fit)
    }

    fn applied(&self, patch: &[u8], fit: Fit) -> Result<bool> {
        let index = |how| ["apply", "--3way", how, "--whitespace=nowarn", "-"];
        // In a copy of the index and without a look at the files. Of one that is stored with
        // other line ends than `.gitattributes` asks for since then, Git says that it has changed
        // in every fresh copy, and changes nothing there.
        let room = crate::storage::Folder::new()?;
        let copy = room.path().join("index");
        fs::copy(
            self.dir
                .join(self.text(&["rev-parse", "--git-path", "index"])?),
            &copy,
        )?;
        let git =
            |args: &[&str], input| transport::project_git(&self.dir, args, input, Some(&copy));
        let fits = git(&index("--cached"), patch)?.success;
        // `spool queue land` keeps both itself, because it first asks the job's own check whether
        // another one has done the same in other words.
        if fits || self.strict && settle(&self.dir, &copy, fit)? {
            let files = git(&["write-tree"], &[])?;
            if files.success {
                let files = String::from_utf8(files.stdout)?;
                self.text(&["read-tree", "--reset", "-u", files.trim()])?;
                return Ok(true);
            }
        }
        // A Git before 2.32 cannot do both at once. Where the patch does not fit, this shows how.
        Ok(self.git(&index("--index"), patch)?.success)
    }

    /// Those of these files that are not what the index has, byte for byte. Each name ends with
    /// a zero. Git also names one that it would only store in another way now.
    fn differ(&self, names: &[u8]) -> Result<Vec<u8>> {
        let kept = self.git(&["ls-files", "--stage", "-z"], &[])?.stdout;
        let kept: BTreeMap<_, _> = std::str::from_utf8(&kept)?
            .split_terminator('\0')
            .filter_map(|row| {
                let (what, name) = row.split_once('\t')?;
                Some((name, what.split(' ').nth(1)?))
            })
            .collect();
        let names = std::str::from_utf8(names)?.split_terminator('\0');
        let file = |name: &&str| {
            let there = self.dir.join(name).symlink_metadata();
            there.is_ok_and(|there| there.is_file())
        };
        let (files, mut differ): (Vec<_>, Vec<_>) = names.partition(file);
        for some in files.chunks(64) {
            let args = [&["hash-object", "--no-filters", "--"], some].concat();
            let now = self.text(&args)?;
            let now = some.iter().zip(now.lines());
            differ.extend(
                now.filter(|(name, now)| kept.get(*name) != Some(now))
                    .map(|(n, _)| *n),
            );
        }
        Ok(differ
            .iter()
            .flat_map(|name| [name.as_bytes(), b"\0"].concat())
            .collect())
    }

    /// Stage what is different in these files.
    fn stage(&self, names: &[u8]) -> Result<()> {
        let args = ["update-index", "--remove", "-z", "--stdin"];
        let done = self.git(&args, &self.differ(names)?)?;
        ensure!(done.success, "cannot stage the change");
        Ok(())
    }

    /// Let the project's own tools put the files changed since a commit in
    /// order, such as a formatter. What they do to other files does not count.
    fn tidy(&self, since: &str) -> Result<()> {
        let args = [
            "diff",
            "--no-ext-diff",
            "--no-textconv",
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
        self.stage(&names)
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

    /// Whether a commit up to this one has or had this file.
    pub(super) fn committed(&self, name: &str) -> Result<bool> {
        let name = format!(":(literal){name}");
        Ok(!self
            .text(&["rev-list", "-1", "HEAD", "--", &name])?
            .is_empty())
    }

    fn check_report(&self, commit: &str, choice: checks::Choice<'_>) -> Result<Value> {
        let memory = checks::home(&self.dir)?;
        let jobs = crate::cores::jobs();
        let out = checks::run_all(&self.dir, Some(commit), None, &memory, jobs, choice)?;
        // Where this computer stood in the way, no change is to blame.
        for row in out["failed"].as_array().into_iter().flatten() {
            if let (Some(id), Some(why)) = (row["id"].as_str(), row["error"].as_str()) {
                bail!("{id} could not be checked: {why}");
            }
        }
        Ok(out)
    }

    /// Every check of the project on one exact commit, or some of them, and
    /// those whatever is remembered: they failed, and this computer can be the
    /// cause. Returns those that fail. Where all must pass, one is enough.
    pub(super) fn failing(&self, commit: &str, only: &[String]) -> Result<Vec<String>> {
        if !self.strict && !self.planned(commit)? {
            return Ok(vec![]);
        }
        let choice = checks::Choice {
            only,
            again: !only.is_empty(),
            quick: self.strict || !only.is_empty(),
            hosts: &self.hosts,
            ..Default::default()
        };
        let out = self.check_report(commit, choice)?;
        let rows = out["failed"].as_array().context("missing result")?;
        Ok(rows
            .iter()
            .filter_map(|r| r["id"].as_str().map(str::to_owned))
            .collect())
    }

    /// The checks that fail on one commit and, unless all have to pass, did not
    /// on the one it builds on. None where GitHub will tell.
    pub(super) fn broken(&self, commit: &str, before: &str) -> Result<Vec<String>> {
        if self.elsewhere {
            return Ok(vec![]);
        }
        let mut failing = self.failing(commit, &[])?;
        if !self.strict && !failing.is_empty() {
            let known = self.failing(before, &[])?;
            failing.retain(|id| !known.contains(id));
        }
        Ok(failing)
    }

    /// Whether this change passes the project's checks on `base` by itself.
    fn passes_alone(&self, base: &str, change: &(Vec<u8>, String)) -> Result<bool> {
        if change.0.is_empty() {
            return Ok(false);
        }
        let made = self.stack(base, std::slice::from_ref(change), false)?;
        let ok = match made.first().and_then(|c| c.as_deref()) {
            Some(commit) => self.failing(commit, &[])?.is_empty(),
            None => false,
        };
        self.text(&["reset", "--hard", "HEAD"])?;
        Ok(ok)
    }

    /// Two changes that each pass alone and fail together contradict each other.
    fn contradicts(
        &self,
        base: &str,
        a: &(Vec<u8>, String),
        b: &(Vec<u8>, String),
    ) -> Result<bool> {
        if !self.passes_alone(base, a)? || !self.passes_alone(base, b)? {
            return Ok(false);
        }
        let made = self.stack(base, &[a.clone(), b.clone()], false)?;
        // A patch that does not fit is a conflict, not a contradiction.
        let together = if !made.iter().all(Option::is_some) {
            true
        } else {
            made.iter()
                .flatten()
                .next_back()
                .map(|commit| self.failing(commit, &[]))
                .transpose()?
                .is_some_and(|failing| failing.is_empty())
        };
        self.text(&["reset", "--hard", "HEAD"])?;
        Ok(!together)
    }

    /// Another change that this one contradicts, if there is one. Only the check that
    /// failed is run for that, and only in the time left. Without an answer there is none.
    fn partner(
        &self,
        base: &str,
        changes: &[(Vec<u8>, String)],
        n: usize,
        (id, until): (&str, Instant),
    ) -> Result<Option<usize>> {
        let passes = |some: &[&(Vec<u8>, String)]| {
            let some: Vec<_> = some.iter().copied().cloned().collect();
            let made = self.stack(base, &some, false)?;
            self.text(&["reset", "--hard", "HEAD"])?;
            // A patch that does not fit is a conflict, not a contradiction.
            let fits = made.iter().all(Option::is_some);
            let last = made.into_iter().flatten().next_back().filter(|_| fits);
            last.map_or(Ok(None), |commit| self.passes(&commit, id, until))
        };
        if changes[n].0.is_empty() || passes(&[&changes[n]])? != Some(true) {
            return Ok(None);
        }
        for (m, other) in changes.iter().enumerate() {
            if m != n
                && !other.0.is_empty()
                && passes(&[other])? == Some(true)
                && passes(&[&changes[n], other])? == Some(false)
            {
                return Ok(Some(m));
            }
        }
        Ok(None)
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
        let failing = self.broken(last, base)?;
        if failing.is_empty() {
            return Ok(Trial::Passed);
        }
        self.breaks(base, &commits, failing)
    }

    /// Which of these commits is the first with which one of these checks fails, if the last
    /// one does.
    fn breaks(
        &self,
        base: &str,
        commits: &[(usize, &str)],
        mut failing: Vec<String>,
    ) -> Result<Trial> {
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
            None if self.strict => Trial::Unsound(failing),
            None => Trial::Passed,
        })
    }

    /// Commits on top of `base` for what waits, as `trial` leaves them where
    /// GitHub checks everything. The project's own tools put them in order
    /// together, as one more commit after them. Then there is a short look. A
    /// change that a failure points at is taken out, with the reason. What points
    /// at nobody is for GitHub to find. Last come the `tests` of all parts that have a changed
    /// file, however long they take.
    pub(super) fn glance(
        &self,
        base: &str,
        changes: &[(Vec<u8>, String)],
        tests: &dyn Fn(&BTreeSet<String>) -> BTreeSet<String>,
    ) -> Result<Glance> {
        let until = Instant::now() + LOOK;
        let (mut changes, mut named) = (changes.to_vec(), BTreeMap::new());
        loop {
            let mut made = self.stack(base, &changes, false)?;
            let Some(last) = made.iter().flatten().next_back().cloned() else {
                return Ok((made, named));
            };
            self.tidy(base)?;
            let files = self.text(&["write-tree"])?;
            if files != self.text(&["rev-parse", &format!("{last}^{{tree}}")])? {
                made.push(Some(self.text(&[
                    "commit-tree",
                    &files,
                    "-p",
                    &last,
                    "-m",
                    ORDER,
                ])?));
            }
            let mut found = false;
            let tip = made.iter().flatten().next_back().unwrap_or(&last);
            let own = made[..changes.len()].iter().flatten();
            let alone = own.clone().count() == 1;
            let failed = self.look(tip, until)?;
            for (id, said) in failed {
                let (commit, why) = match self.pointed(&said, tip, base, own.clone())? {
                    Some(commit) => (commit, "failed with it"),
                    // A regression can name only the older test that caught it.
                    // An ordering commit can break the check on its own.
                    None if alone && tip == &last && self.passed_before(base, &id, until) => {
                        (&last, "passed before this change and failed with it")
                    }
                    None => continue,
                };
                let n = made.iter().position(|c| c.as_ref() == Some(commit));
                let n = n.context("missing change")?;
                // One of two that contradict each other can be the one a log names.
                if let Some(m) = self.partner(base, &changes, n, (&id, until))? {
                    let why = "These two changes contradict each other. Both are left out.";
                    named.insert(n, why.into());
                    named.insert(m, why.into());
                    changes[n].0.clear();
                    changes[m].0.clear();
                    found = true;
                    break;
                }
                named.insert(n, format!("{id} {why}. Its log says: {said}"));
                // Nothing fits an empty patch, so it keeps its place.
                changes[n].0.clear();
                found = true;
                if alone {
                    break;
                }
            }
            if found {
                continue;
            }
            // What cannot run on this computer runs on GitHub.
            let broke = self.breaks_another_part(base, &made[..], changes.len(), tests);
            let broke = broke.unwrap_or_else(|error| {
                eprintln!("The tests of other parts are left to GitHub: {error:#}");
                None
            });
            let Some((n, why)) = broke else {
                return Ok((made, named));
            };
            named.insert(n, why);
            changes[n].0.clear();
        }
    }

    /// The first of so many changes with which a test of another part with the same file fails,
    /// and why. Both parts never wait at once, so what that test wants has landed before. The
    /// look leaves it out if it needs a build or takes long.
    fn breaks_another_part(
        &self,
        base: &str,
        made: &[Option<String>],
        changes: usize,
        tests: &dyn Fn(&BTreeSet<String>) -> BTreeSet<String>,
    ) -> Result<Option<(usize, String)>> {
        let commits = made.iter().enumerate();
        let commits = commits.filter_map(|(n, commit)| Some((n, commit.as_deref()?)));
        let commits: Vec<_> = commits.collect();
        let tip = commits.last().context("missing change")?.1;
        let own = commits.iter().filter(|(n, _)| *n < changes);
        let own: Vec<_> = own.map(|(_, commit)| *commit).collect();
        let files = self.files_of(&own)?.into_values().flatten().collect();
        let plan = self.git(
            &["cat-file", "blob", &format!("{tip}:{}", checks::FILE)],
            &[],
        )?;
        let only = checks::of_tests(&plan.stdout, &tests(&files));
        if only.is_empty() {
            return Ok(None);
        }
        let choice = checks::Choice {
            only: &only,
            quick: true,
            hosts: &self.hosts,
            ..Default::default()
        };
        let failed = self.check_results(tip, choice)?;
        if failed.is_empty() {
            return Ok(None);
        }
        let failing = failed.iter().map(|(id, _)| id.clone()).collect();
        // If it fails without them, or only once they are in order, no change is to blame.
        Ok(match self.breaks(base, &commits, failing)? {
            Trial::Broke(n, failing) if n < changes => {
                let id = &failing[0];
                let said = failed.iter().find(|(failed, _)| failed == id);
                let said = said.map_or("", |(_, said)| said);
                let why = format!(
                    "{id} passes without this change and fails with it. Its log says: {said}"
                );
                Some((n, why))
            }
            _ => None,
        })
    }

    /// Whether one check passes on a commit, unless the time is over before that is
    /// certain. A check that this commit does not have cannot fail on it.
    fn passes(&self, commit: &str, id: &str, until: Instant) -> Result<Option<bool>> {
        if Instant::now() >= until {
            return Ok(None);
        }
        let choice = checks::Choice {
            only: &[id.to_owned()],
            allow_missing: true,
            until: Some(until),
            ..Default::default()
        };
        let passed = self.check_results(commit, choice)?.is_empty();
        Ok((Instant::now() < until).then_some(passed))
    }

    /// A remembered pass can outlive a later failure. Confirm it on the base
    /// in the time left. A skipped check, a timeout or a pass on retry won't do.
    fn passed_before(&self, base: &str, id: &str, until: Instant) -> bool {
        let choice = checks::Choice {
            only: &[id.to_owned()],
            confirm: true,
            until: Some(until),
            ..Default::default()
        };
        Instant::now() < until
            && self.check_report(base, choice).is_ok_and(|out| {
                out["ran"] == 1 && out["status"] == "passed" && Instant::now() < until
            })
    }

    /// The checks that fail on a commit in the time there is, and why.
    fn look(&self, commit: &str, until: Instant) -> Result<Vec<(String, String)>> {
        let choice = checks::Choice {
            until: Some(until),
            hosts: &self.hosts,
            ..Default::default()
        };
        self.check_results(commit, choice)
    }

    /// Repeat the checks reported by GitHub without stopping at the first failure.
    pub(super) fn delivery_checks(
        &self,
        commit: &str,
        only: &[String],
    ) -> Result<Vec<(String, String)>> {
        if only.is_empty() || !self.planned(commit)? {
            return Ok(vec![]);
        }
        let choice = checks::Choice {
            only,
            allow_missing: true,
            ..Default::default()
        };
        self.check_results(commit, choice)
    }

    fn check_results(
        &self,
        commit: &str,
        choice: checks::Choice<'_>,
    ) -> Result<Vec<(String, String)>> {
        let out = self.check_report(commit, choice)?;
        let rows = out["failed"].as_array().context("missing result")?;
        let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        Ok(rows
            .iter()
            .map(|r| (text(&r["id"]), text(&r["end"])))
            .collect())
    }

    /// Find who added a failing test even when the runner didn't name its file.
    pub(super) fn test_change<'a>(
        &self,
        said: &str,
        range: &str,
        made: impl Iterator<Item = &'a String>,
    ) -> Result<Option<&'a String>> {
        let made: Vec<_> = made.collect();
        for line in said.lines().map(str::trim) {
            let test = line
                .strip_prefix("test ")
                .and_then(|line| line.strip_suffix(" ... FAILED"))
                .or_else(|| {
                    ["FAIL: ", "ERROR: ", "--- FAIL: ", "---- ", "FAILED "]
                        .iter()
                        .find_map(|prefix| line.strip_prefix(prefix))
                });
            let Some(test) = test.and_then(|t| t.split_whitespace().next()) else {
                continue;
            };
            let name = test.rsplit("::").next().unwrap_or(test);
            if !name.starts_with(|c: char| c.is_alphabetic() || c == '_')
                || !name.chars().all(|c| c.is_alphanumeric() || c == '_')
            {
                continue;
            }
            let find = format!("-S{name}");
            let found = self.text(&["log", "--no-merges", "--format=%H", &find, range, "--"])?;
            let mut found = made
                .iter()
                .copied()
                .filter(|change| found.lines().any(|hit| hit == *change));
            if let Some(change) = found.next()
                && found.next().is_none()
            {
                return Ok(Some(change));
            }
        }
        Ok(None)
    }

    /// What the project's own tools change on a commit to repair these checks.
    pub(super) fn mended(&self, commit: &str, ids: &[String]) -> Result<Vec<u8>> {
        let tree = self.beside("mending", commit)?;
        checks::mend(&tree.dir, ids)?;
        let now = tree.git(&["diff-files", "--name-only", "-z"], &[])?;
        ensure!(now.success, "cannot see what was repaired");
        tree.stage(&now.stdout)?;
        let files = tree.text(&["write-tree"])?;
        let args = ["diff-tree", "-p", "--binary", commit, &files];
        Ok(tree.git(&args, &[])?.stdout)
    }

    /// The newest first-parent ancestor of `tip` whose tree is already `base`.
    /// After a landing that rewrote commit ids, that is the last delivered work.
    fn batch_base(&self, base: &str, tip: &str) -> Result<String> {
        let Ok(want) = self.text(&["rev-parse", &format!("{base}^{{tree}}")]) else {
            return Ok(base.to_owned());
        };
        // No batch is longer, and the list of a long history would be too long to read.
        let newest = ["log", "-5000", "--first-parent", "--format=%H %T", tip];
        let log = self.text(&newest)?;
        for line in log.lines() {
            let Some((commit, tree)) = line.split_once(' ') else {
                continue;
            };
            if tree == want {
                return Ok(commit.to_owned());
            }
        }
        Ok(base.to_owned())
    }

    /// Which of these commits a log about the last one points at. It names a file
    /// of the change and shows words that this file did not have before, such as
    /// the name of its new test. Or it names a line that the change wrote, as a
    /// compiler does. Only the batch after `base` is read, and only a short log
    /// and a few files, so a long factory history cannot stall delivery.
    pub(super) fn pointed<'a>(
        &self,
        said: &str,
        tip: &str,
        base: &str,
        made: impl Iterator<Item = &'a String>,
    ) -> Result<Option<&'a String>> {
        const SAID: usize = 1400;
        const FILES: usize = 32;
        let mut said = said.to_owned();
        if said.len() > SAID {
            let mut end = SAID;
            while !said.is_char_boundary(end) {
                end -= 1;
            }
            said.truncate(end);
        }
        let base = self.batch_base(base, tip)?;
        let range = format!("{base}..{tip}");
        let batch: BTreeSet<_> = self
            .text(&["rev-list", &range])?
            .lines()
            .map(str::to_owned)
            .collect();
        let show = |commit: &str, file: &str| {
            let text = self.text(&["show", &format!("{commit}:{file}")]);
            text.unwrap_or_default()
        };
        let shown = words(&said);
        let made: Vec<_> = made.filter(|change| batch.contains(*change)).collect();
        let ids: Vec<_> = made.iter().map(|id| id.as_str()).collect();
        let mut files = self.files_of(&ids)?;
        let (mut best, mut named) = ((0, None), BTreeSet::new());
        for &change in &made {
            let mut new = 0;
            let files = files.remove(change).unwrap_or_default().into_iter();
            for file in files.filter(|file| mentions(&said, file)) {
                if named.len() >= FILES && !named.contains(&file) {
                    continue;
                }
                let (old, now) = (show(&format!("{change}^"), &file), show(change, &file));
                let (old, now) = (words(&old), words(&now));
                let own = shown.intersection(&now).filter(|w| !old.contains(*w));
                new += own.count();
                named.insert(file);
            }
            if new > best.0 {
                best = (new, Some(change));
            }
        }
        if best.1.is_some() {
            return Ok(best.1);
        }
        let said = said.replace('\\', "/");
        let since = format!("{base}..{tip}");
        for file in named {
            for (at, _) in said.match_indices(&file) {
                let after = said[at + file.len()..].strip_prefix(':').unwrap_or("");
                let line = after.split(|c: char| !c.is_ascii_digit()).next();
                let Some(line) = line.filter(|line| !line.is_empty()) else {
                    continue;
                };
                let line = format!("-L{line},{line}");
                let args = ["blame", "--porcelain", &line, &since, "--", &file];
                // It can count the lines of another state, and have too few.
                let by = self.text(&args).unwrap_or_default();
                if let Some(change) = made.iter().find(|c| by.starts_with(c.as_str())) {
                    return Ok(Some(change));
                }
            }
        }
        Ok(None)
    }

    /// The names that a command prints with `-z`.
    fn listed(&self, args: &[&str]) -> Result<Vec<String>> {
        let out = self.git(args, &[])?;
        ensure!(out.success, "git {} failed", args[0]);
        let names = String::from_utf8(out.stdout)?;
        Ok(names.split_terminator('\0').map(str::to_owned).collect())
    }

    /// The files that are not the same in two commits.
    pub(super) fn between(&self, a: &str, b: &str) -> Result<BTreeSet<String>> {
        let names = self.listed(&["diff-tree", "-r", "--name-only", "-z", a, b])?;
        Ok(names.into_iter().collect())
    }

    /// The files that a commit changed.
    pub(super) fn files(&self, change: &str) -> Result<Vec<String>> {
        self.listed(&[
            "diff-tree",
            "-r",
            "--no-commit-id",
            "--name-only",
            "-z",
            change,
        ])
    }

    /// A commit for each change, one on top of the other, with `tidy` in the
    /// project's own format. One that does not fit gets none.
    pub(super) fn stack(
        &self,
        on: &str,
        changes: &[(Vec<u8>, String)],
        tidy: bool,
    ) -> Result<Vec<Option<String>>> {
        self.stack_iter(on, changes, tidy)
    }

    fn stack_iter<'a>(
        &self,
        on: &str,
        changes: impl IntoIterator<Item = &'a (Vec<u8>, String)>,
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
            // Otherwise all that is there is in the commit.
            if tidy || !fits {
                clean(&last)?;
            }
        }
        if last != on {
            self.hold("made", &last)?;
        }
        Ok(made)
    }

    /// No branch leads to a commit whose checks still run, so a `git gc --prune=now` of somebody
    /// would remove it. Until the next one of this name, a ref of this worktree does.
    pub(super) fn hold(&self, name: &str, commit: &str) -> Result<()> {
        // Git itself has refs for each worktree, and looks at none of another one when it prunes.
        let place = self.dir.file_name().unwrap_or_default().to_string_lossy();
        let held = format!("refs/spool/{name}/{}/{place}", self.branch);
        self.text(&["update-ref", &held, commit])?;
        Ok(())
    }

    /// Bring these commits together with a branch that moved on meanwhile. Where
    /// one merge does not do, each is made again, and one that no longer fits
    /// gets none. Returns what the branch can move to.
    pub(super) fn meet(&self, made: &mut [Option<String>]) -> Result<Option<String>> {
        let Some(last) = made.iter().flatten().next_back().cloned() else {
            return Ok(None);
        };
        let head = self.head()?;
        let both = self.git(&["merge", "--no-commit", "--no-ff", &last], &[])?;
        if both.success {
            let files = self.text(&["write-tree"])?;
            let title = "Bring what landed together";
            let args = ["commit-tree", &files, "-p", &head, "-p", &last, "-m", title];
            return self.text(&args).map(Some);
        }
        let each = made.iter().flatten().map(|commit| {
            let said = self.text(&["log", "-1", "--format=%B", commit])?;
            Ok((self.patch(commit, false)?, said))
        });
        let new = self.stack(&head, &each.collect::<Result<Vec<_>>>()?, false)?;
        // Else Git would still be at the merge.
        self.text(&["reset", "--hard", "HEAD"])?;
        for (old, new) in made.iter_mut().filter(|c| c.is_some()).zip(new) {
            *old = new;
        }
        Ok(made.iter().flatten().next_back().cloned())
    }

    /// Move the branch to a commit that passed, from where it was then.
    pub(super) fn advance(&self, from: &str, to: &str) -> Result<()> {
        if !self.strict {
            self.alone(&self.dir)?;
        }
        self.text(&["update-ref", &self.own(), to, from])?;
        self.text(&["reset", "--hard", to])?;
        Ok(())
    }

    /// Begin the branch anew from `base`, with Spool's own changes that are not in there yet,
    /// but for those of the jobs in `out`, and nothing else of its history. The one before
    /// stays under `refs/spool/before/`. Returns the commit that each of these changes has
    /// now, or none if it is left out or no longer fits.
    pub(super) fn anew(
        &self,
        base: &str,
        out: &BTreeSet<String>,
    ) -> Result<Vec<(String, Option<String>)>> {
        let head = self.head()?;
        let range = format!("{base}..{head}");
        // What had arrived with a commit that is not there any more is to do again.
        let mut own = vec![];
        for one in self.arrivals(&range)?.iter().rev() {
            if !self.within(&one.with, base)? {
                own.extend(self.made(&format!("{}..{}", one.with, one.head))?);
            }
        }
        own.extend(self.made(&range)?);
        let own = own.into_iter();
        let own = own.filter(|(_, text)| text.contains("\nSpool-Job: "));
        let (mut last, mut moved) = (base.to_owned(), vec![]);
        for (change, text) in own {
            let out = jobs(&text).any(|job| out.contains(job));
            let one = (self.patch(&change, false)?, text);
            let made = self.stack(&last, &[one], true)?.pop().flatten();
            if let Some(commit) = &made {
                // It is in there with another commit, for example after a rebase.
                if self.git(&["diff", "--quiet", &last, commit], &[])?.success {
                    continue;
                }
                if !out {
                    last.clone_from(commit);
                }
            }
            moved.push((change, made.filter(|_| !out)));
        }
        let before = format!("refs/spool/before/{}", self.branch);
        self.text(&["update-ref", &before, &head])?;
        self.advance(&head, &last)?;
        Ok(moved)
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

/// A file before and after a change, with the line ends it has in the repository. Git can
/// give a checkout others, and does so by itself on Windows.
pub(super) fn as_kept(there: &[u8], before: &str, after: &str) -> (String, String) {
    let crlf = |text: &[u8]| text.windows(2).any(|two| two == b"\r\n");
    if !crlf(before.as_bytes()) || crlf(there) {
        return (before.into(), after.into());
    }
    (before.replace("\r\n", "\n"), after.replace("\r\n", "\n"))
}

/// The same where one of the three can be missing.
pub(super) fn kept_as(
    there: Option<&[u8]>,
    before: Option<String>,
    after: Option<String>,
) -> (Option<String>, Option<String>) {
    let text = |text: &Option<String>| text.clone().unwrap_or_default();
    let (was, now) = as_kept(there.unwrap_or_default(), &text(&before), &text(&after));
    (before.map(|_| was), after.map(|_| now))
}

/// The commit of each change that fits, and why some were taken out.
pub(super) type Glance = (Vec<Option<String>>, BTreeMap<usize, String>);

/// Whether a text names this file, and not one whose path only contains it. A
/// log on GitHub often gives the whole path, and on Windows with backslashes.
pub(super) fn mentions(text: &str, file: &str) -> bool {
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

/// Words that can tell one change from another.
fn words(text: &str) -> BTreeSet<&str> {
    let all = text.split(|c: char| !c.is_alphanumeric() && c != '_');
    all.filter(|w| w.len() > 5).collect()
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

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    fn a_branch_that_git_does_not_make_says_why() -> Result<()> {
        let room = tempfile::tempdir()?;
        let repo = room.path().join("app");
        fs::create_dir(&repo)?;
        let git = |args: &[&str]| transport::project_git(&repo, args, &[], None);
        let open = |strict| {
            let made = Tree::open(
                room.path().join("tree"),
                &repo,
                "spool/work",
                "HEAD",
                strict,
            );
            made.err().map(|error| error.to_string())
        };
        git(&["init", "-q"])?;
        let first = Some("cannot create `spool/work`. Commit your project first".to_owned());
        assert_eq!((open(true), open(false)), (first.clone(), first));

        git(&["commit", "--allow-empty", "-qm", "Start"])?;
        // What Git cannot write to because it belongs to somebody else, for everyone.
        let heads = repo.join(".git/refs/heads/spool");
        fs::write(&heads, "")?;
        for strict in [true, false] {
            let why = open(strict).unwrap_or_default();
            assert!(why.starts_with("cannot create `spool/work`: "), "{why}");
            assert!(why.contains("refs/heads/spool"), "{why}");
        }
        fs::remove_file(heads)?;
        assert_eq!(open(true), None);
        Ok(())
    }

    #[test]
    fn oversized_history_keeps_the_order_and_complete_messages() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let tree = Tree {
            dir: dir.path().into(),
            branch: "fixture".into(),
            strict: true,
            elsewhere: false,
            hosts: vec![],
        };
        tree.text(&["init", "-q"])?;
        tree.text(&["commit", "--allow-empty", "-qm", "base"])?;
        let base = tree.head()?;
        let empty = tree.text(&["rev-parse", "HEAD^{tree}"])?;
        let commit = |parents: &[&str], message: &str| -> Result<String> {
            let mut args = vec!["commit-tree", &empty];
            for parent in parents {
                args.extend(["-p", parent]);
            }
            let out = tree.git(&args, message.as_bytes())?;
            ensure!(out.success, "synthetic commit");
            Ok(String::from_utf8(out.stdout)?.trim().to_owned())
        };
        let body = "A complete synthetic message line.\n".repeat(crate::spec::MAX / 96);
        let one_msg = format!("First\n\n{body}");
        let one = commit(&[&base], &one_msg)?;
        let order = commit(&[&one], ORDER)?;
        let removed = commit(&[&one], &format!("Removed\n\n{body}"))?;
        let three_msg = format!("Third\n\n{body}");
        let three = commit(&[&order], &three_msg)?;
        let merge = commit(
            &[&three, &removed],
            &format!("Merge\n\nLeft-out: {removed}\n"),
        )?;
        let last_msg = format!("Last\n\n{body}");
        let last = commit(&[&merge], &last_msg)?;
        let range = format!("{base}..{last}");
        let format = "--format=%H %P%n%(trailers:key=Left-out,valueonly,separator=%x20)%n%s%n%n%b";
        let raw = tree.text(&["log", "--reverse", "-z", format, &range]);
        assert!(transport::too_long(&raw.unwrap_err()));

        let messages = BTreeMap::from([
            (one.as_str(), one_msg.trim()),
            (order.as_str(), ORDER),
            (three.as_str(), three_msg.trim()),
            (last.as_str(), last_msg.trim()),
        ]);
        let revs = tree.text(&["rev-list", "--reverse", &range, "--"])?;
        assert_eq!(
            revs,
            tree.text(&["log", "--reverse", "--format=%H", &range])?
        );
        let expected = revs
            .lines()
            .filter_map(|id| {
                messages
                    .get(id)
                    .map(|message| (id.to_owned(), (*message).to_owned()))
            })
            .collect::<Vec<_>>();
        assert_eq!(expected.len(), 4);
        assert_eq!(tree.every(&range)?, expected);
        assert_eq!(
            tree.made(&range)?,
            expected
                .into_iter()
                .filter(|(_, m)| m != ORDER)
                .collect::<Vec<_>>()
        );

        let huge = commit(
            &[&last],
            &format!("Too big\n\n{}", "x".repeat(crate::spec::MAX)),
        )?;
        let oversized = tree.every(&format!("{last}..{huge}"));
        assert!(transport::too_long(&oversized.unwrap_err()));
        assert!(tree.every("not-a-valid-ref..HEAD").is_err());
        Ok(())
    }

    #[test]
    fn later_history_batch_excludes_a_change_from_the_first_batch() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let tree = Tree {
            dir: dir.path().into(),
            branch: "fixture".into(),
            strict: true,
            elsewhere: false,
            hosts: vec![],
        };
        tree.text(&["init", "-q"])?;
        tree.text(&["commit", "--allow-empty", "-qm", "base"])?;
        let base = tree.head()?;
        let empty = tree.text(&["rev-parse", "HEAD^{tree}"])?;
        let commit = |parents: &[&str], message: &str| -> Result<String> {
            let mut args = vec!["commit-tree", &empty];
            for parent in parents {
                args.extend(["-p", parent]);
            }
            let out = tree.git(&args, message.as_bytes())?;
            ensure!(out.success, "synthetic commit");
            Ok(String::from_utf8(out.stdout)?.trim().to_owned())
        };

        let removed = commit(&[&base], "Exclude this early commit")?;
        let order = commit(&[&removed], ORDER)?;
        let mut messages = BTreeMap::from([(order.clone(), ORDER.to_owned())]);
        let body = "x".repeat(16_000);
        let mut head = order;
        for index in 0..140 {
            let message = format!("Change {index}\n\n{body}\nComplete ending {index}");
            head = commit(&[&head], &message)?;
            messages.insert(head.clone(), message);
        }
        let side = commit(&[&base], "Other parent")?;
        messages.insert(side.clone(), "Other parent".into());
        let merge = commit(&[&head, &side], &format!("Merge\n\nLeft-out: {removed}\n"))?;
        let last = commit(&[&merge], "After the exclusion")?;
        messages.insert(last.clone(), "After the exclusion".into());
        let range = format!("{base}..{last}");
        let form = "--format=%H %P%n%(trailers:key=Left-out,valueonly,separator=%x20)%n%s%n%n%b";
        let raw = tree.text(&["log", "--reverse", "-z", form, &range]);
        assert!(transport::too_long(&raw.unwrap_err()));

        let revs = tree.text(&["rev-list", "--reverse", &range, "--"])?;
        let ids = revs.lines().collect::<Vec<_>>();
        assert!(ids.len() > 128);
        assert!(ids.iter().position(|id| *id == removed).unwrap() < 128);
        assert!(ids.iter().position(|id| *id == merge).unwrap() >= 128);

        // The first batch alone cannot know the exclusion. Applying its
        // filter before later batches would incorrectly retain this commit.
        let (mut first, mut first_left) = (vec![], String::new());
        tree.read_group(form, &ids[..128], &mut first, &mut first_left)?;
        assert!(first.iter().any(|(id, _)| *id == removed));
        assert!(!first_left.contains(&removed));
        let (mut later, mut later_left) = (vec![], String::new());
        tree.read_group(form, &ids[128..], &mut later, &mut later_left)?;
        assert!(later_left.contains(&removed));
        assert!(!later.iter().any(|(id, _)| *id == merge));

        let expected = ids
            .iter()
            .filter_map(|id| messages.get(*id).map(|m| ((*id).to_owned(), m.clone())))
            .collect::<Vec<_>>();
        assert_eq!(expected.len(), 143);
        assert_eq!(tree.every(&range)?, expected);
        assert_eq!(
            tree.made(&range)?,
            expected
                .into_iter()
                .filter(|(_, m)| m != ORDER)
                .collect::<Vec<_>>()
        );
        Ok(())
    }

    /// A branch with many changes to files of their own, beside a project that moved on.
    pub(in crate::queue) struct Long {
        _dir: tempfile::TempDir,
        pub(in crate::queue) tree: Tree,
    }

    impl Long {
        pub(in crate::queue) fn new() -> Result<Self> {
            let dir = tempfile::tempdir()?;
            // Others can stand beside it.
            let tree = Tree {
                dir: dir.path().join("tree"),
                branch: "own".into(),
                strict: true,
                elsewhere: true,
                hosts: vec![],
            };
            fs::create_dir(&tree.dir)?;
            tree.text(&["init", "-qb", "main"])?;
            let long = Self { _dir: dir, tree };
            let shared: String = (0..60).map(|n| format!("line {n}\n")).collect();
            let begin = [("shared", &*shared), ("also", &shared), ("notes", "one\n")];
            long.change("Begin", &begin)?;
            long.tree.text(&["switch", "-qc", "own"])?;
            Ok(long)
        }

        /// Commit files that are written anew, and those that get other words in one line.
        pub(in crate::queue) fn change(
            &self,
            title: &str,
            files: &[(&str, &str)],
        ) -> Result<String> {
            for (name, text) in files {
                let path = self.tree.dir.join(name);
                let text = match text.split_once(" => ") {
                    Some((old, new)) => fs::read_to_string(&path)?.replacen(old, new, 1),
                    None => (*text).to_owned(),
                };
                fs::write(path, text)?;
            }
            self.tree.text(&["add", "-A"])?;
            self.tree.text(&["commit", "-qm", title])?;
            self.tree.head()
        }

        /// Forty changes, each with a file of its own. One program writes them all, because
        /// Windows takes long to start three for each.
        pub(in crate::queue) fn many(&self, name: &str) -> Result<()> {
            let branch = self.tree.text(&["symbolic-ref", "HEAD"])?;
            let who = format!("Op <op@localhost> {} +0000", crate::store::now());
            let mut from = format!("from {}\n", self.tree.head()?);
            let commits = (0..40).map(|n| {
                let (file, title) = (format!("{name}{n}"), format!("Add {name}{n}"));
                let from = std::mem::take(&mut from);
                format!(
                    "commit {branch}\ncommitter {who}\ndata {}\n{title}\n{from}\
                     M 100644 inline {file}\ndata 2\nx\n\n",
                    title.len()
                )
            });
            let commits: String = commits.collect();
            let made = self
                .tree
                .git(&["fast-import", "--quiet"], commits.as_bytes())?;
            ensure!(made.success, "cannot write the changes");
            self.tree.text(&["reset", "-q", "--hard"]).map(drop)
        }

        pub(in crate::queue) fn upstream(&self, files: &[(&str, &str)]) -> Result<String> {
            self.tree.text(&["switch", "-q", "main"])?;
            let base = self.change("Move on", files)?;
            self.tree.text(&["switch", "-q", "own"])?;
            Ok(base)
        }

        fn read(&self, name: &str) -> String {
            fs::read_to_string(self.tree.dir.join(name)).unwrap_or_default()
        }

        pub(in crate::queue) fn objects(&self) -> Result<usize> {
            let count = self.tree.text(&["count-objects"])?;
            Ok(count.split(' ').next().context("a count")?.parse()?)
        }
    }

    /// As in a project that began on Windows and says only since then what is text.
    #[test]
    fn a_file_kept_with_other_line_ends_than_it_should_have_takes_a_change() -> Result<()> {
        let long = Long::new()?;
        let tree = &long.tree;
        long.change(
            "From Windows",
            &[("code", "one\r\ntwo\r\n"), ("other", "x\r\n")],
        )?;
        fs::write(tree.dir.join(".git/info/attributes"), "* text\n")?;
        // A fresh copy, which Git calls changed.
        fs::remove_file(tree.dir.join("code"))?;
        fs::remove_file(tree.dir.join("other"))?;
        tree.text(&["checkout", "--", "code", "other"])?;
        let patch = "--- a/code\n+++ b/code\n@@ -1,2 +1,2 @@\n one\r\n-two\r\n+three\r\n";
        assert!(tree.apply(patch.as_bytes())?);
        let staged = ["diff", "--cached", "--name-only", "HEAD"];
        assert_eq!(tree.text(&staged)?, "code");
        assert_eq!(long.read("code"), "one\r\nthree\r\n");

        // What a tool or an agent did not touch is not staged beside what it did.
        tree.stage(b"code\0other\0")?;
        assert_eq!(tree.text(&staged)?, "code");
        fs::write(tree.dir.join("other"), "y\r\n")?;
        fs::remove_file(tree.dir.join("also"))?;
        tree.stage(b"also\0code\0other\0")?;
        assert_eq!(tree.text(&staged)?, "also\ncode\nother");
        Ok(())
    }

    #[test]
    fn a_log_points_at_its_change_after_a_very_long_history() -> Result<()> {
        let long = Long::new()?;
        let mut all = String::new();
        for n in 0..26_000 {
            all +=
                "commit refs/heads/own\ncommitter A <a@localhost> 1700000000 +0000\ndata 4\nMore\n";
            all += if n == 0 {
                "from refs/heads/own^0\n"
            } else {
                "\n"
            };
        }
        let args = ["fast-import", "--quiet"];
        assert!(long.tree.git(&args, all.as_bytes())?.success);
        let base = long.tree.head()?;
        let change = long.change("Change", &[("shared", "line 30\n => line thirty\n")])?;
        let made = std::iter::once(&change);
        let found = long
            .tree
            .pointed("shared:31: line thirty", &change, &base, made)?;
        assert_eq!(found, Some(&change));
        Ok(())
    }

    #[test]
    fn a_clash_costs_as_much_as_the_changes_to_its_file_and_not_the_whole_branch() -> Result<()> {
        let long = Long::new()?;
        long.many("before")?;
        let kept = [("shared", "line 10\n => line ten\n"), ("kept", "k\n")];
        let kept = long.change("Keep", &kept)?;
        let gone = [("shared", "line 30\n => ours 30\n"), ("gone", "g\n")];
        let gone = long.change("Clash", &gone)?;
        long.change("Later", &[("shared", "line 50\n => line fifty\n")])?;
        long.many("after")?;
        let base = long.upstream(&[("shared", "line 30\n => theirs 30\n")])?;

        let before = long.objects()?;
        assert_eq!(long.tree.take(&base)?, std::slice::from_ref(&gone));
        // Not a commit and its files for each of the 83 changes.
        let new = long.objects()? - before;
        assert!(new < 30, "{new}");

        let shared = long.read("shared");
        for line in ["line ten\n", "theirs 30\n", "line fifty\n"] {
            assert!(shared.contains(line), "{shared}");
        }
        let all = ["kept", "gone", "before0", "after39"].map(|name| long.read(name));
        assert_eq!(all, ["k\n", "", "x\n", "x\n"]);
        assert_eq!(long.tree.text(&["status", "--porcelain"])?, "");
        let made = long.tree.made(&format!("{base}..HEAD"))?;
        assert_eq!(made.len(), 82);
        assert!(made.iter().any(|(id, _)| *id == kept));
        assert!(made.iter().all(|(id, _)| *id != gone));
        Ok(())
    }

    #[test]
    fn what_builds_on_a_change_that_clashes_goes_with_it_and_nothing_else() -> Result<()> {
        let long = Long::new()?;
        let ours = ("also", "line 30\n => ours 30\n");
        let zero = long.change("Clash in another file", &[ours])?;
        let ours = ("shared", "line 30\n => ours 30\n");
        let first = long.change("Clash", &[ours, ("notes", "one\n => two\n")])?;
        let on = ("notes", "two\n => three\n");
        let fifty = ("also", "line 50\n => line fifty\n");
        let second = long.change("Build on it", &[on, fifty, ("more", "m\n")])?;
        long.change(ORDER, &[("shared", "line 10\n => line  10\n")])?;
        long.change("Build on that", &[("shared", "line  10\n => line ten\n")])?;
        long.change("Something else", &[("other", "o\n")])?;
        let theirs = "line 30\n => theirs 30\n";
        let base = long.upstream(&[("shared", theirs), ("also", theirs)])?;

        let lost: BTreeSet<_> = long.tree.take(&base)?.into_iter().collect();
        assert_eq!(lost, BTreeSet::from([zero, first, second]));
        let all = ["notes", "more", "other"].map(|name| long.read(name));
        assert_eq!(all, ["one\n", "", "o\n"]);
        let (shared, also) = (long.read("shared"), long.read("also"));
        assert!(shared.contains("theirs 30\n") && shared.contains("line ten\n"));
        assert!(also.contains("theirs 30\n") && also.contains("line 50\n"));
        Ok(())
    }

    #[test]
    fn what_landed_below_a_change_that_is_taken_out_stays() -> Result<()> {
        let long = Long::new()?;
        let base = long.tree.text(&["rev-parse", "main"])?;
        let file = |names: &[&str]| {
            let tests = names
                .iter()
                .map(|n| format!("\ndef test_{n}():\n    {n}()\n"));
            format!("import sums\n{}", tests.collect::<String>())
        };
        let land = |title, names: &[&str]| long.change(title, &[("tests.py", &file(names))]);
        land("Begin", &[])?;
        let wrong = land("Wrong", &["wrong"])?;
        land("Right", &["wrong", "right"])?;
        land("Also right", &["wrong", "right", "also"])?;

        let lost = long.tree.leave_out(&base, std::slice::from_ref(&wrong))?;
        assert_eq!(lost, [wrong]);
        assert_eq!(long.read("tests.py"), file(&["right", "also"]));
        Ok(())
    }

    /// Most changes add to the end of the same files, and so does everybody else.
    #[test]
    fn the_change_that_breaks_something_is_found_between_what_others_added() -> Result<()> {
        let long = Long::new()?;
        let one = |name: &str| format!("\n\ndef {name}(x):\n    return x + 1\n");
        let file = |names: &[&str]| {
            let all: String = names.iter().map(|name| one(name)).collect();
            format!("def old(x):\n    return x\n{all}")
        };
        let land = |title, names: &[&str]| long.change(title, &[("sums.py", &file(names))]);
        let base = long.upstream(&[("sums.py", &file(&[]))])?;
        long.tree.take(&base)?;
        let first = land("First", &["one"])?;
        let wrong = land("Wrong", &["one", "wrong"])?;
        land("Next", &["one", "wrong", "two"])?;
        land("Last", &["one", "wrong", "two", "three"])?;
        // One of them was left out since, and somebody else added something there.
        assert_eq!(
            long.tree.leave_out(&base, std::slice::from_ref(&first))?,
            [first]
        );
        let base = long.upstream(&[("sums.py", &file(&["theirs"]))])?;
        long.tree.take(&base)?;
        let head = long.tree.head()?;
        let now = long.read("sums.py");
        assert!(
            ["theirs", "wrong", "two", "three"]
                .iter()
                .all(|name| now.contains(&one(name))),
            "{now}"
        );

        let text = |commit: &str| long.tree.text(&["show", &format!("{commit}:sums.py")]);
        let found = long.tree.first(&base, &head, &|commit| {
            let text = text(commit)?;
            assert!(text.contains(one("theirs").trim_end()), "{text}");
            Ok(text.contains("def wrong"))
        })?;
        assert_eq!(found, Some(wrong));
        Ok(())
    }

    /// The branch once had it where the lines of others stand now.
    #[test]
    fn a_change_goes_alone_when_others_added_at_its_place() -> Result<()> {
        let long = Long::new()?;
        let one = |name: &str| {
            format!("\n\nclass T_{name}:\n    def test_it(self):\n        check(sums.{name})\n")
        };
        let file = |names: &[&str]| {
            let all: String = names.iter().map(|name| one(name)).collect();
            format!("import sums\n{all}")
        };
        let land = |title, names: &[&str]| long.change(title, &[("tests.py", &file(names))]);
        let base = long.upstream(&[("tests.py", &file(&["old"]))])?;
        long.tree.take(&base)?;
        let wrong = land("Wrong", &["old", "wrong"])?;
        land("Next", &["old", "wrong", "two"])?;
        land("Last", &["old", "wrong", "two", "three"])?;
        let all = ["old", "their_first", "their_second", "their_third"];
        let base = long.upstream(&[("tests.py", &file(&all))])?;
        long.tree.take(&base)?;
        let gone = long.tree.leave_out(&base, std::slice::from_ref(&wrong))?;
        let now = long.read("tests.py");
        assert_eq!(gone, [wrong], "{now}");
        for name in all.into_iter().chain(["two", "three"]) {
            assert!(now.contains(&one(name)), "{name} in {now}");
        }
        assert!(!now.contains("wrong"), "{now}");
        Ok(())
    }

    /// The same words stand above each of them, so nobody can tell which ones to take back.
    #[test]
    fn the_change_that_breaks_something_is_found_between_the_same_words() -> Result<()> {
        let long = Long::new()?;
        let file = |names: &[&str]| {
            let all = names.iter().map(|name| {
                format!("\n    # As the others do.\n    def {name}(self):\n        return 1\n")
            });
            format!("class Sums:\n    pass\n{}", all.collect::<String>())
        };
        let land = |title, names: &[&str]| long.change(title, &[("sums.py", &file(names))]);
        let base = long.upstream(&[("sums.py", &file(&[]))])?;
        long.tree.take(&base)?;
        let first = land("First", &["one"])?;
        let wrong = land("Wrong", &["one", "wrong"])?;
        land("Next", &["one", "wrong", "two"])?;
        land("Last", &["one", "wrong", "two", "three"])?;
        assert_eq!(
            long.tree.leave_out(&base, std::slice::from_ref(&first))?,
            [first]
        );
        let (head, left) = (long.tree.head()?, ["wrong", "two", "three"]);
        assert_eq!(long.read("sums.py"), file(&left));

        let found = long.tree.first(&base, &head, &|commit| {
            let text = long.tree.text(&["show", &format!("{commit}:sums.py")])?;
            // The branch had just these files, one after the other.
            assert!(
                (0..=3).any(|n| file(&left[..n]).trim_end() == text),
                "{text}"
            );
            Ok(text.contains("wrong"))
        })?;
        assert_eq!(found, Some(wrong));
        assert_eq!(long.tree.head()?, head);
        Ok(())
    }

    #[test]
    fn the_change_that_breaks_something_is_found_from_a_few_states() -> Result<()> {
        let long = Long::new()?;
        let oldest = long.change("Begin", &[("oldest", "the oldest\n")])?;
        long.many("before")?;
        long.change("Needed", &[("needed", "the needed\n")])?;
        let middle = long.change("Middle", &[("shared", "line 50\n => the middle\n")])?;
        long.change("Clash", &[("shared", "line 30\n => ours 30\n")])?;
        // What landed beside the branch comes with one step.
        long.tree.text(&["switch", "-qc", "side"])?;
        long.change("Good", &[("good", "g\n")])?;
        let beside = long.change("Bad", &[("bad", "the one beside\n")])?;
        long.change("Good again", &[("better", "g\n")])?;
        long.tree.text(&["switch", "-q", "own"])?;
        long.many("after")?;
        long.tree.text(&["merge", "-q", "--no-edit", "side"])?;
        let newest = long.change("End", &[("newest", "the newest\n")])?;
        let base = long.upstream(&[("shared", "line 30\n => theirs 30\n")])?;
        assert_eq!(long.tree.take(&base)?.len(), 1);
        let head = long.tree.head()?;

        let looks = std::cell::Cell::new(0);
        // It fails as soon as these words are somewhere, or without those that it needs.
        let first_with = |words: &str, needs: &str| {
            long.tree.first(&base, &head, &|commit| {
                looks.set(looks.get() + 1);
                let there = |words| {
                    let found = long.tree.git(&["grep", "-q", words, commit], &[])?;
                    Ok::<_, anyhow::Error>(found.success)
                };
                assert!(there("theirs 30")?, "not on the newest commit");
                Ok(there(words)? || *commit != *base && !there(needs)?)
            })
        };
        let first = |words: &str| first_with(words, "line");
        let before = long.objects()?;
        assert_eq!(first("the oldest")?, Some(oldest));
        assert_eq!(first("the middle")?, Some(middle));
        assert_eq!(first_with("the one beside", "the needed")?, Some(beside));
        assert_eq!(first("the newest")?, Some(newest));
        // Not one for each of the 87 changes, and not all of them made again, which takes more
        // than 170 objects. The same commit made in another second is one more, so a slow
        // computer has more of them.
        let (looked, new) = (looks.take(), long.objects()? - before);
        assert!(looked < 50, "{looked}");
        assert!(new < 150, "{new}");
        // What fails without the branch, or not at all, is no reason to search.
        assert_eq!((first("line 1")?, first("nowhere")?), (None, None));
        assert_eq!(looks.get(), 3);
        assert_eq!(long.tree.head()?, head);
        assert_eq!(long.tree.text(&["status", "--porcelain"])?, "");
        Ok(())
    }

    #[test]
    fn a_file_that_the_project_removed_takes_only_its_changes_along() -> Result<()> {
        let long = Long::new()?;
        let gone = long.change("Clash", &[("notes", "one\n => two\n")])?;
        long.change("Something else", &[("other", "o\n")])?;
        long.tree.text(&["switch", "-q", "main"])?;
        long.tree.text(&["rm", "-q", "notes"])?;
        long.tree.text(&["commit", "-qm", "Remove it"])?;
        let base = long.tree.head()?;
        long.tree.text(&["switch", "-q", "own"])?;
        assert_eq!(long.tree.take(&base)?, [gone]);
        assert_eq!(long.read("notes") + &long.read("other"), "o\n");
        Ok(())
    }
}
