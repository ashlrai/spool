//! What a job depends on is its own request, its files and that somebody can take it. So it
//! outlives an edit of the pool. One that no agent had yet is placed as if it were new. One
//! that is under way keeps what its agents wrote and goes on.
use super::*;

impl Queue<'_> {
    /// Take a job on which nobody works to the pool of this shift. `None` if its agent is
    /// gone and nobody else may go on with it.
    pub(super) fn take_along(
        &self,
        old: &Entry,
        pool: &Pool,
        digest: &str,
        opts: &Options,
    ) -> Result<Option<Entry>> {
        let _lock = self.edit()?;
        let mut next = self.get(&old.id)?;
        if (next.status, &next.binding) != (old.status, &old.binding) {
            // Somebody was faster, so it stays for the next look.
            return Ok(Some(next));
        }
        let bind = |e: &Entry| job_binding(e, &opts.permissions, opts.learn).map(Some);
        let before = bind(&next)?;
        next.identity.pool_sha256 = digest.into();
        // A crash between the two files leaves the receipt behind. Then this comes again.
        let after = bind(&next)?;
        if next.binding.is_some() {
            next.binding.clone_from(&after);
        }
        let dir = run_dir(self.state, &old.run)?;
        let rec = read::<Record>(&dir.join("record.json")).ok();
        let own = |rec: &Record| {
            rec.id == old.run
                && rec.input_sha256 == old.identity.input_sha256
                && (rec.batch_sha256 == before || rec.batch_sha256 == after)
        };
        // Whatever else is there, the shift holds the job for it and says so.
        let rec = rec.filter(own);
        if self.lost_its_run(&next) || rec.as_ref().is_some_and(|rec| rec.units == 0) {
            if dir.try_exists()? {
                // All of it goes at once. Whoever is killed now leaves no half of a run.
                let away = tempfile::tempdir_in(self.state.join("runs"))?;
                rename(&dir, &away.path().join("run"))?;
            }
            (next.binding, next.action, next.why) = (None, None, None);
            next.learned = false;
            next.set(Status::Queued, None);
        } else if old.binding.is_some()
            && let Some(mut rec) = rec
        {
            let mut detail = json!({"pool_sha256":digest});
            if !pool.actions.contains_key(&rec.action) {
                let Some(name) = successor(self, old, pool, opts)? else {
                    return Ok(None);
                };
                detail["original_action"] = json!(rec.action);
                rec.action.clone_from(name);
            }
            next.action = Some(rec.action.clone());
            if rec.pool_sha256 != digest {
                rec.pool_sha256 = digest.into();
                rec.batch_sha256 = after;
                rec.event(&dir, "pool_changed", detail)?;
            }
        }
        save(&self.receipt(&old.id), &next)?;
        Ok(Some(next))
    }

    /// Whether this job began, had no call yet, and nothing is left of its run but at most the
    /// lock. A shift that is killed while it takes the folder away leaves that.
    pub(super) fn lost_its_run(&self, e: &Entry) -> bool {
        let lock =
            |item: std::io::Result<fs::DirEntry>| item.is_ok_and(|i| i.file_name() == "lock");
        let gone = |dir: PathBuf| match fs::read_dir(dir) {
            Ok(mut items) => items.all(lock),
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        };
        e.binding.is_some() && e.units == 0 && run_dir(self.state, &e.run).is_ok_and(gone)
    }
}

/// Who may go on with a job whose own action is no longer in the pool.
fn successor<'a>(
    queue: &Queue,
    old: &Entry,
    pool: &'a Pool,
    opts: &Options,
) -> Result<Option<&'a String>> {
    let entry = Entry {
        action: None,
        ..old.clone()
    };
    // The shift holds a job whose files changed, whoever has it.
    let Ok(task) = Task::load(queue, entry) else {
        return Ok(Some(&pool.default));
    };
    let may = task.candidates(pool, &opts.permissions)?;
    let may = |a: &Action| may.iter().any(|one| std::ptr::eq(*one, a));
    let ids = pool
        .actions
        .iter()
        .filter(|(_, a)| may(a))
        .map(|(id, _)| id);
    Ok(ids.min_by_key(|id| **id != pool.default))
}
