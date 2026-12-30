//! Which change of a long branch breaks something. A branch can be thousands of changes ahead
//! of the project, so only the states that the search looks at are made, each with one merge.
use super::*;

/// A part of the branch without a merge of the project in it.
struct Part {
    end: String,
    start: String,
}

/// One landing, or a merge of what landed beside the branch.
struct Step {
    part: usize,
    commit: String,
    before: String,
    beside: Option<String>,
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
        let own = self.text(&["rev-list", &format!("{base}..{head}")])?;
        self.first_up_to(head, head, &[base], &own.lines().collect(), fails)
    }

    /// The same for the branch up to `end` and without what is `known`. `bad` has all of that,
    /// and fails.
    fn first_up_to(
        &self,
        end: &str,
        bad: &str,
        known: &[&str],
        own: &BTreeSet<&str>,
        fails: &dyn Fn(&str) -> Result<bool>,
    ) -> Result<Option<String>> {
        let line = ["rev-list", "--first-parent", "--parents", end, "--not"];
        let line = self.text(&[&line, known].concat())?;
        let part = |end: &str| Part {
            end: end.into(),
            start: end.into(),
        };
        // Both with the newest first.
        let (mut parts, mut steps) = (vec![part(end)], vec![]);
        for ids in line.lines() {
            let mut ids = ids.split(' ').map(str::to_owned);
            let (Some(commit), Some(before)) = (ids.next(), ids.next()) else {
                return Ok(None);
            };
            let beside = ids.next();
            let last = parts.len() - 1;
            if beside.as_ref().is_some_and(|id| !own.contains(&**id)) {
                parts[last].start = commit;
                parts.push(part(&before));
            } else {
                parts[last].start = before.clone();
                steps.push(Step {
                    part: last,
                    commit,
                    before,
                    beside,
                });
            }
        }
        // Each part as it ends, with all that is newer undone.
        let mut ends = vec![bad.to_owned()];
        // The branch without so many of the newest steps.
        let mut without = |n: usize| {
            let last = parts.len() - 1;
            let (at, to) = match steps.get(n) {
                Some(step) => (step.part, &step.commit),
                None => (last, &parts[last].start),
            };
            while ends.len() <= at {
                let above = &parts[ends.len() - 1];
                let whole = ends.last().expect("a state");
                ends.push(self.undo(whole, &above.end, &above.start)?);
            }
            self.undo(&ends[at], &parts[at].end, to)
        };
        let (mut low, mut high, mut bad) = (0, steps.len(), bad.to_owned());
        while high - low > 1 {
            let at = (low + high) / 2;
            let state = without(at)?;
            match fails(&state)? {
                true => (low, bad) = (at, state),
                false => high = at,
            }
        }
        // A merge of the project can also have changed something by itself.
        if high == steps.len() && fails(&without(high)?)? {
            return Ok(None);
        }
        let Some(step) = steps.get(low) else {
            return Ok(None);
        };
        match &step.beside {
            None => Ok(Some(step.commit.clone())),
            Some(end) => {
                let known = [known, &[&*step.before]].concat();
                self.first_up_to(end, &bad, &known, own, fails)
            }
        }
    }

    /// `whole` without what the branch did between two commits. The rest stays, such as the
    /// project's newest commits. Where both changed the same lines, it stays there, too: what the
    /// branch did there was left out already.
    fn undo(&self, whole: &str, from: &str, to: &str) -> Result<String> {
        if from == to {
            return Ok(whole.to_owned());
        }
        // To Git, both came out of `from`. One of them only takes back what is in between.
        let commit = |files: &str, on: &str| {
            self.text(&["commit-tree", files, "-p", on, "-m", "Look for the cause"])
        };
        let ours = commit(&format!("{whole}^{{tree}}"), from)?;
        let theirs = commit(&format!("{to}^{{tree}}"), from)?;
        let beside = self.beside("searching", &ours)?;
        let merge = ["merge", "--no-commit", "--no-ff", "-X", "ours", &theirs];
        if !beside.git(&merge, &[])?.success {
            // Only one of them still has the file.
            let left = beside.listed(&["diff", "--name-only", "-z", "--diff-filter=U"])?;
            beside.put(&ours, &left.into_iter().collect())?;
        }
        commit(&beside.text(&["write-tree"])?, whole)
    }
}
