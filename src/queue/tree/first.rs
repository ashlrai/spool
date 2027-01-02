//! Which change of a long branch breaks something. A branch can be thousands of changes ahead
//! of the project, so only the states that the search looks at are made, each with one merge.
use super::*;

/// A state from which some of the steps are taken back.
struct Anchor {
    /// The commit of the branch that it stands for. It also has all that is not of the branch.
    end: String,
    /// It is this other state up to one of its commits.
    up: Option<(usize, String)>,
    made: Option<String>,
}

/// The way back from a branch to what it began with, one change after the other.
pub(in crate::queue) struct Line {
    anchors: Vec<Anchor>,
    /// Each change with the state to take it from, the newest first.
    steps: Vec<(usize, String)>,
    /// Where the branch began.
    start: (usize, String),
    base: String,
    /// Whether one of the states was not plain to make.
    clash: bool,
    /// `base` with the first change, with the first two and so on, all made once more. None if
    /// they lead to something else than the branch.
    again: Option<Option<Vec<String>>>,
}

/// A search can run beside the loop, and both look in the same folder.
fn turn() -> std::sync::MutexGuard<'static, ()> {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    TURN.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Line {
    /// `whole` has the branch up to `end`, or most of it, and the project's commits in `base`.
    pub(in crate::queue) fn new(tree: &Tree, base: &str, end: &str, whole: &str) -> Result<Self> {
        let range = format!("{base}..{end}");
        let arrived = tree.arrivals(&range)?;
        // What has arrived is the project's, and so is the merge that says so.
        let heads = arrived.iter().map(|one| &*one.head);
        let known: Vec<_> = [base].into_iter().chain(heads).collect();
        let own = tree.text(&[&["rev-list", end, "--not"], &*known].concat())?;
        let mut own: BTreeSet<_> = own.lines().collect();
        own.retain(|id| !arrived.iter().any(|one| one.commit == *id));
        let first = Anchor {
            end: end.into(),
            up: None,
            made: Some(whole.into()),
        };
        let mut line = Self {
            anchors: vec![first],
            steps: vec![],
            start: (0, end.into()),
            base: base.into(),
            clash: false,
            again: None,
        };
        line.walk(tree, 0, &known, &own)?;
        // What a merge left out makes no difference to any of the states.
        let left = tree.left_out(&range)?;
        line.skip(&left.lines().map(str::to_owned).collect::<Vec<_>>());
        Ok(line)
    }

    /// Adds what led to one of the states, without what is `known`.
    fn walk(
        &mut self,
        tree: &Tree,
        mut at: usize,
        known: &[&str],
        own: &BTreeSet<&str>,
    ) -> Result<()> {
        let end = self.anchors[at].end.clone();
        let args = ["rev-list", "--first-parent", "--parents", &end, "--not"];
        let commits = tree.text(&[&args, known].concat())?;
        for ids in commits.lines() {
            let ids: Vec<_> = ids.split(' ').collect();
            let (id, before) = (ids[0], *ids.get(1).context("a branch without a start")?);
            let mut anchor = |end: &str| {
                self.anchors.push(Anchor {
                    end: end.into(),
                    up: Some((at, id.into())),
                    made: None,
                });
                self.anchors.len() - 1
            };
            match ids.get(2) {
                None => self.steps.push((at, id.into())),
                // What landed beside the branch came in with one merge.
                Some(beside) if own.contains(beside) => {
                    let inner = anchor(beside);
                    self.walk(tree, inner, &[known, &[before]].concat(), own)?;
                }
                // The project's commits stay.
                Some(_) => at = anchor(before),
            }
            self.start = (at, before.into());
        }
        Ok(())
    }

    fn anchor(&mut self, tree: &Tree, at: usize) -> Result<String> {
        if let Some(made) = &self.anchors[at].made {
            return Ok(made.clone());
        }
        let (up, to) = self.anchors[at].up.clone().context("a state")?;
        let whole = self.anchor(tree, up)?;
        let made = tree.undo(&whole, &self.anchors[up].end, &to, &mut self.clash)?;
        self.anchors[at].made = Some(made.clone());
        Ok(made)
    }

    /// The branch without so many of its newest changes.
    fn without(&mut self, tree: &Tree, newest: usize) -> Result<String> {
        if let Some(Some(all)) = &self.again {
            let at = (all.len() - newest).checked_sub(1);
            return Ok(at.map_or(&self.base, |at| &all[at]).clone());
        }
        let (at, to) = self.steps.get(newest).unwrap_or(&self.start).clone();
        let whole = self.anchor(tree, at)?;
        let made = tree.undo(&whole, &self.anchors[at].end, &to, &mut self.clash)?;
        if !self.clash || self.again.is_some() {
            return Ok(made);
        }
        // Whatever settles what clashes, nobody ever had these files. All changes one after the
        // other do lead there, and take longer.
        let whole = self.anchors[0].made.clone().context("the whole branch")?;
        let changes: Vec<_> = self.steps.iter().rev().map(|(_, id)| id.clone()).collect();
        let turn = turn();
        let beside = tree.beside("searching", &self.base)?;
        self.again = Some(beside.once_more(&self.base, &changes, &whole)?);
        drop(turn);
        self.without(tree, newest)
    }

    pub(in crate::queue) fn len(&self) -> usize {
        self.steps.len()
    }

    /// The newest of the first so many changes.
    pub(in crate::queue) fn change(&self, n: usize) -> Option<&String> {
        let newest = self.steps.len().checked_sub(n)?;
        self.steps.get(newest).map(|(_, commit)| commit)
    }

    /// Never look at these. The branch in question does not have them.
    pub(in crate::queue) fn skip(&mut self, changes: &[String]) {
        let changes: BTreeSet<_> = changes.iter().collect();
        self.steps.retain(|(_, commit)| !changes.contains(commit));
    }

    /// The first so many changes in one commit on `base`. It says what the newest of them says.
    pub(in crate::queue) fn with(&mut self, tree: &Tree, base: &str, n: usize) -> Result<String> {
        let newest = self.steps.len() - n;
        let said = match self.steps.get(newest) {
            Some((_, commit)) => tree.text(&["show", "-s", "--format=%B", commit])?,
            None => "No change".into(),
        };
        let files = format!("{}^{{tree}}", self.without(tree, newest)?);
        let args = ["commit-tree", &files, "-p", base, "-F", "-"];
        let made = tree.git(&args, said.as_bytes())?;
        ensure!(made.success, "cannot make a state to look at");
        Ok(String::from_utf8(made.stdout)?.trim().to_owned())
    }
}

impl Tree {
    /// The changes that have to go so that these checks can pass on a merge that nobody checked
    /// yet: the first with which they fail, and one that it contradicts, if there is one. Nobody
    /// where that is not certain.
    pub(super) fn guilty(&self, base: &str, both: &str, checks: &[String]) -> Result<Vec<String>> {
        if !self.strict {
            return Ok(vec![]);
        }
        let fails = |commit: &str| Ok(!self.failing(commit, checks)?.is_empty());
        let Some(later) = self.first(base, both, &fails)? else {
            return Ok(vec![]);
        };
        let change = |id: &str| Ok::<_, anyhow::Error>((self.patch(id, false)?, String::new()));
        let own = change(&later)?;
        // Where it passes alone, it fails only together with an earlier one.
        let with = |commit: &str| {
            let made = self.stack(commit, std::slice::from_ref(&own), false)?;
            self.text(&["reset", "--hard", "HEAD"])?;
            made[0].as_deref().map_or(Ok(false), fails)
        };
        let earlier = self.first(base, both, &with)?.filter(|id| *id != later);
        let mut guilty = vec![later];
        if let Some(earlier) = earlier
            && self.contradicts(base, &change(&earlier)?, &own)?
        {
            guilty.push(earlier);
        }
        Ok(guilty)
    }

    /// The first of the changes in `head` and not in `base` with which something fails. None if
    /// it fails without all of them, or if no single one can be found.
    pub(in crate::queue) fn first(
        &self,
        base: &str,
        head: &str,
        fails: &dyn Fn(&str) -> Result<bool>,
    ) -> Result<Option<String>> {
        if !fails(head)? || fails(base)? {
            return Ok(None);
        }
        let mut line = Line::new(self, base, head, head)?;
        // It fails without `low` of the newest changes, and not without `high` of them.
        let (mut low, mut high) = (0, line.steps.len());
        while high - low > 1 {
            let at = (low + high) / 2;
            match fails(&line.without(self, at)?)? {
                true => low = at,
                false => high = at,
            }
        }
        // A merge of the project can also have changed something by itself.
        if high == line.steps.len() && fails(&line.without(self, high)?)? {
            return Ok(None);
        }
        Ok(line.steps.into_iter().nth(low).map(|(_, commit)| commit))
    }

    /// The files of `state`, which has all changes up to this one, on the branch as it was then
    /// and on `from`. So Git can tell later which of them have arrived. None if the change came
    /// in beside the branch that goes from `base` to `head`.
    pub(in crate::queue) fn up_to(
        &self,
        state: &str,
        change: &str,
        from: &str,
        base: &str,
        head: &str,
    ) -> Result<Option<String>> {
        let own = self.text(&["rev-list", "--first-parent", head, "--not", base])?;
        if !own.lines().any(|id| id == change) {
            return Ok(None);
        }
        let had = self.left_out(&format!("{base}..{change}"))?;
        let mut lost = vec![];
        for id in self.left_out(&format!("{base}..{head}"))?.lines() {
            if !id.is_empty() && !had.contains(id) && self.within(id, change)? {
                lost.push(id.to_owned());
            }
        }
        self.united([change, from], &[], &format!("{state}^{{tree}}"), &lost)
            .map(Some)
    }

    /// `head` without some of its changes. None if others need them.
    pub(in crate::queue) fn taken_back(
        &self,
        head: &str,
        changes: &[String],
    ) -> Result<Option<String>> {
        let back = changes.iter().rev();
        let back = back.map(|id| Ok((self.patch(id, true)?, "Look for the cause".into())));
        let made = self.stack(head, &back.collect::<Result<Vec<_>>>()?, false)?;
        self.text(&["reset", "--hard", "HEAD"])?;
        let all = made.into_iter().collect::<Option<Vec<_>>>();
        Ok(all.map(|mut all| all.pop().unwrap_or_else(|| head.into())))
    }

    /// Those changes again, one after the other on this commit. None if that does not lead to
    /// the same files as `head`, because then it says nothing about that.
    pub(in crate::queue) fn once_more(
        &self,
        on: &str,
        changes: &[String],
        head: &str,
    ) -> Result<Option<Vec<String>>> {
        let said = |id| self.text(&["show", "-s", "--format=%B", id]);
        let each = changes
            .iter()
            .map(|id| Ok((self.patch(id, false)?, said(id)?)));
        let made = self.stack(on, &each.collect::<Result<Vec<_>>>()?, false)?;
        self.text(&["reset", "--hard", "HEAD"])?;
        let all = made.into_iter().collect::<Option<Vec<_>>>();
        let files = |commit: &str| self.text(&["rev-parse", &format!("{commit}^{{tree}}")]);
        let end = all.iter().flatten().next_back();
        let same = files(end.map_or(on, String::as_str))? == files(head)?;
        Ok(all.filter(|_| same))
    }

    /// `whole` without what the branch did between two commits. The rest stays, such as the
    /// project's newest commits. Where both changed the same lines, only what is plain to find
    /// goes, and the rest stays there, too: what the branch did was left out already.
    /// Then it is a `clash`.
    fn undo(&self, whole: &str, from: &str, to: &str, clash: &mut bool) -> Result<String> {
        if from == to {
            return Ok(whole.to_owned());
        }
        let _turn = turn();
        // To Git, both came out of `from`. One of them only takes back what is in between.
        let commit = |files: &str, on: &str| {
            self.text(&["commit-tree", files, "-p", on, "-m", "Look for the cause"])
        };
        let ours = commit(&format!("{whole}^{{tree}}"), from)?;
        let theirs = commit(&format!("{to}^{{tree}}"), from)?;
        let beside = self.beside("searching", &ours)?;
        let merge = |how: &[&str]| {
            let args = [&["merge", "--no-commit", "--no-ff"], how, &[&theirs]].concat();
            Ok::<_, anyhow::Error>(beside.git(&args, &[])?.success)
        };
        if !merge(&[])? {
            let found = settled(&beside.dir, None, land::back)?;
            *clash |= found.iter().any(Option::is_none);
            beside.clear(&ours)?;
            if !merge(&["-X", "ours"])? {
                // Only one of them still has the file.
                let left = beside.listed(&["diff", "--name-only", "-z", "--diff-filter=U"])?;
                beside.put(&ours, &left.into_iter().collect())?;
            }
            let found: Vec<_> = found.into_iter().flatten().collect();
            put_in(&beside.dir, None, &found)?;
        }
        commit(&beside.text(&["write-tree"])?, whole)
    }
}
