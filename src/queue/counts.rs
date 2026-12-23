use super::{Entry, Ledger, Map, Queue, Status, Value, read, save, show, sync_directory};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{cmp::Reverse, fs, path::PathBuf, time::SystemTime};

#[derive(Deserialize, Serialize)]
pub(super) struct Counts {
    version: u8,
    jobs_changed: Option<SystemTime>,
    statuses: Map<usize>,
    units: u64,
    latest: Vec<Recent>,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
struct Recent {
    id: String,
    at: u64,
    priority: u8,
    submitted: u64,
    status: Status,
    units: u64,
}

impl Recent {
    fn of(e: &Entry) -> Self {
        Self {
            id: e.id.clone(),
            at: e.updated_at,
            priority: e.priority,
            submitted: e.submitted_ns,
            status: e.status,
            units: e.units,
        }
    }
}

fn name(status: Status) -> Result<String> {
    serde_json::to_value(status)?
        .as_str()
        .map(str::to_owned)
        .context("invalid receipt status")
}

impl Counts {
    fn add(&mut self, e: &Entry) -> Result<()> {
        *self.statuses.entry(name(e.status)?).or_default() += 1;
        self.units = self.units.checked_add(e.units).context("unit overflow")?;
        self.latest.push(Recent::of(e));
        self.latest.sort_by(|a, b| {
            let key = |r: &Recent| (r.at, Reverse(r.priority), r.submitted);
            (key(b), &b.id).cmp(&(key(a), &a.id))
        });
        self.latest.truncate(show::LATEST);
        Ok(())
    }

    pub(super) fn add_omitted(&self, counts: &mut Map<usize>, units: &mut u64) -> Result<usize> {
        let mut statuses = self.statuses.clone();
        let mut left = self.units;
        for row in &self.latest {
            let total = statuses
                .get_mut(&name(row.status)?)
                .context("invalid queue counts")?;
            *total = total.checked_sub(1).context("invalid queue counts")?;
            left = left.checked_sub(row.units).context("invalid queue units")?;
        }
        let mut older = 0;
        for (key, n) in statuses {
            if n != 0 {
                *counts.entry(key).or_default() += n;
                older += n;
            }
        }
        *units = units.checked_add(left).context("unit overflow")?;
        Ok(older)
    }

    fn valid(&self) -> bool {
        let total = self
            .statuses
            .values()
            .try_fold(0usize, |a, b| a.checked_add(*b));
        self.version == 1
            && total.is_some_and(|n| n.min(show::LATEST) == self.latest.len())
            && self.statuses.keys().all(|s| {
                serde_json::from_value::<Status>(Value::String(s.clone()))
                    .is_ok_and(Status::finished)
            })
            && self.latest.iter().all(|r| r.status.finished())
            && self.add_omitted(&mut Map::new(), &mut 0).is_ok()
    }
}

impl Queue<'_> {
    fn counts_path(&self) -> PathBuf {
        self.dir.join("counts.json")
    }

    fn jobs_changed(&self) -> Option<SystemTime> {
        fs::metadata(self.dir.join("jobs")).ok()?.modified().ok()
    }

    pub(super) fn read_counts(&self) -> Option<Counts> {
        let counts: Counts = read(&self.counts_path()).ok()?;
        (counts.jobs_changed == self.jobs_changed() && counts.valid()).then_some(counts)
    }

    pub(super) fn save_counts(&self, mut counts: Counts) -> Result<()> {
        counts.jobs_changed = self.jobs_changed();
        save(&self.counts_path(), &counts)
    }

    pub(super) fn invalidate_counts(&self) -> Result<()> {
        match fs::remove_file(self.counts_path()) {
            Ok(()) => sync_directory(&self.dir),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    // The edit lock covers this receipt and its two indexes. Remove the old
    // count first, so a stopped writer leaves a rebuild, not a wrong total.
    pub(super) fn save_receipt(&self, old: &Entry, new: &Entry) -> Result<()> {
        let done = new.status.finished();
        let was_done = old.status.finished();
        let mut counts = (done && !was_done).then(|| self.read_counts()).flatten();
        if done || was_done {
            self.invalidate_counts()?;
        }
        if was_done && !done && self.has_active_dir()? {
            Self::mark_active(&self.active_dir(), &new.id)?;
            sync_directory(&self.active_dir())?;
        }
        save(&self.receipt(&new.id), new)?;
        if done {
            self.forget_active(&new.id)?;
        }
        if let Some(counts) = &mut counts {
            counts.add(new)?;
        }
        if let Some(counts) = counts {
            self.save_counts(counts)?;
        }
        Ok(())
    }

    pub(super) fn compact_entries(
        &self,
        ledger: &Ledger,
    ) -> Result<(Vec<Entry>, Vec<String>, Option<Counts>)> {
        if self.has_active_dir().unwrap_or(false)
            && let Some(counts) = self.read_counts()
        {
            let mut entries = Vec::new();
            let mut unreadable = Vec::new();
            let mut stale = false;
            for id in self.active_ids(false)? {
                match self.get_at(&id, Some(ledger)) {
                    Ok(e) if e.open() => entries.push(e),
                    Ok(_) => stale = true,
                    Err(_) if self.has_job(&id)? => unreadable.push(id),
                    Err(_) => {}
                }
            }
            for recent in &counts.latest {
                match self.get_at(&recent.id, Some(ledger)) {
                    Ok(e) if Recent::of(&e) == *recent && !e.in_hand(ledger) => entries.push(e),
                    _ => stale = true,
                }
            }
            if !stale {
                Self::order(&mut entries);
                unreadable.sort();
                return Ok((entries, unreadable, Some(counts)));
            }
        }
        let (entries, unreadable) = self.entries_at(Some(ledger))?;
        if self.has_active_dir().is_ok() {
            let _ = self.rebuild_counts(&entries, &unreadable, ledger);
        }
        Ok((entries, unreadable, None))
    }

    fn rebuild_counts(
        &self,
        entries: &[Entry],
        unreadable: &[String],
        ledger: &Ledger,
    ) -> Result<()> {
        let mut counts = Counts {
            version: 1,
            jobs_changed: None,
            statuses: Map::new(),
            units: 0,
            latest: Vec::new(),
        };
        self.invalidate_counts()?;
        if !self.has_active_dir()? {
            self.publish_active(entries, unreadable)?;
        } else {
            let active = self.active_dir();
            for e in entries {
                if e.open() {
                    Self::mark_active(&active, &e.id)?;
                } else {
                    self.forget_active(&e.id)?;
                }
            }
            for id in unreadable {
                Self::mark_active(&active, id)?;
            }
            sync_directory(&active)?;
        }
        for e in entries.iter().filter(|e| e.status.finished()) {
            if e.in_hand(ledger) {
                return Ok(());
            }
            counts.add(e)?;
        }
        self.save_counts(counts)
    }
}
