use super::{Entry, Ledger, Map, Queue, Status, Value, read, save, show, sync_directory};
use crate::inbox::WEEK;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Reverse,
    collections::BTreeSet,
    fs::{self, File},
    path::PathBuf,
    time::SystemTime,
};

/// Older ones are counted anew. An older Spool can run beside this one, and with two numbers
/// each would count all jobs again after the other. So what it can read keeps its number.
const VERSION: u8 = 2;
/// So many jobs a phone lists at most.
pub(crate) const LAST: usize = 60;

/// When a job ended and its place in line, so that the last one is the first and those of
/// one second stand as in the queue.
type Ended = (Reverse<u64>, Reverse<u8>, u64, String);

pub(super) fn ended(e: &Entry) -> Ended {
    let (at, priority) = (Reverse(e.updated_at), Reverse(e.priority));
    (at, priority, e.submitted_ns, e.id.clone())
}

#[derive(Deserialize, Serialize)]
pub(super) struct Counts {
    version: u8,
    jobs_changed: Option<SystemTime>,
    statuses: Map<usize>,
    units: u64,
    latest: Vec<Recent>,
    /// The same sums for the jobs of each pool.
    pools: Map<Sums>,
    last_finished: Option<u64>,
    /// When a job ended that somebody may have to look at, for a week.
    asking: Vec<(u64, String)>,
    /// Whether those whose check passed already are among them. An older Spool leaves them
    /// out and does not write this, so then a look at every job finds them.
    #[serde(default)]
    passing: bool,
    /// Their runs can know more than their receipts.
    abandoned: Vec<String>,
    /// How many of these are smaller pieces of a job that was split. An older Spool does not
    /// say it, and then all are counted anew.
    #[serde(default)]
    pieces: Option<Map<usize>>,
    /// The jobs that ended last, for a phone. They can be fewer than it lists, as after an
    /// older Spool saved this, but none is missing between them.
    #[serde(default)]
    last: BTreeSet<Ended>,
}

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Sums {
    pub(super) statuses: Map<usize>,
    /// How many of these are smaller pieces of another job, which stands for them.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub(super) pieces: Map<usize>,
    pub(super) units: u64,
    pub(super) last_verified: Option<u64>,
}

/// What a report about all jobs needs, without those that only count.
pub(super) struct Known {
    pub(super) entries: Vec<Entry>,
    pub(super) unreadable: Vec<String>,
    /// The sums of all finished jobs that are not among the entries.
    pub(super) rest: Map<Sums>,
    pub(super) last_finished: Option<u64>,
}

impl Known {
    pub(super) fn all(entries: Vec<Entry>, unreadable: Vec<String>) -> Self {
        Self {
            entries,
            unreadable,
            rest: Map::new(),
            last_finished: None,
        }
    }
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
struct Recent {
    id: String,
    at: u64,
    priority: u8,
    submitted: u64,
    status: Status,
    units: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    piece: bool,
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
            piece: e.piece_of().is_some(),
        }
    }
}

fn name(status: Status) -> Result<String> {
    serde_json::to_value(status)?
        .as_str()
        .map(str::to_owned)
        .context("invalid receipt status")
}

/// Take one job out of status counts and units. None if it was never counted.
fn subtract(statuses: &mut Map<usize>, units: &mut u64, e: &Entry) -> Option<()> {
    let key = name(e.status).ok()?;
    let total = statuses.get_mut(&key)?;
    *total = total.checked_sub(1)?;
    // A rebuild makes no entry for a status nobody has.
    if *total == 0 {
        statuses.remove(&key);
    }
    *units = units.checked_sub(e.units)?;
    Some(())
}

/// The same for how many of them are pieces, by `add` one more or one less.
fn piece(pieces: &mut Map<usize>, e: &Entry, add: bool) -> Option<()> {
    if e.piece_of().is_none() {
        return Some(());
    }
    let key = name(e.status).ok()?;
    let n = pieces.entry(key.clone()).or_default();
    *n = if add { *n + 1 } else { n.checked_sub(1)? };
    if *n == 0 {
        pieces.remove(&key);
    }
    Some(())
}

impl Sums {
    fn add(&mut self, e: &Entry) -> Result<()> {
        *self.statuses.entry(name(e.status)?).or_default() += 1;
        self.units = self.units.checked_add(e.units).context("unit overflow")?;
        piece(&mut self.pieces, e, true);
        if e.status == Status::Verified && e.piece_of().is_none() {
            self.last_verified = self.last_verified.max(Some(e.updated_at));
        }
        Ok(())
    }

    /// None if it was never added.
    fn take(&mut self, e: &Entry) -> Option<()> {
        piece(&mut self.pieces, e, false)?;
        subtract(&mut self.statuses, &mut self.units, e)
    }
}

impl Counts {
    fn new() -> Self {
        Self {
            version: VERSION,
            jobs_changed: None,
            statuses: Map::new(),
            units: 0,
            latest: Vec::new(),
            pools: Map::new(),
            last_finished: None,
            asking: Vec::new(),
            passing: true,
            abandoned: Vec::new(),
            last: BTreeSet::new(),
            pieces: Some(Map::new()),
        }
    }

    fn total(&self) -> usize {
        self.statuses.values().sum()
    }

    /// Whether these are all, or as many as a phone lists.
    fn knows_last(&self) -> bool {
        self.last.len() >= self.total().min(LAST)
    }

    fn add(&mut self, e: &Entry) -> Result<()> {
        let (job, all) = (ended(e), self.last.len() == self.total());
        // If it ended before all of these, others can have ended in between.
        if all || self.last.last().is_some_and(|last| job < *last) {
            self.last.insert(job);
        }
        if self.last.len() > LAST {
            self.last.pop_last();
        }
        let pool = &e.identity.pool_sha256;
        self.pools.entry(pool.clone()).or_default().add(e)?;
        if e.worked() {
            self.last_finished = self.last_finished.max(Some(e.updated_at));
        }
        let lately = super::now().saturating_sub(WEEK);
        self.asking.retain(|(at, _)| *at > lately);
        if e.asks_after_its_end() && e.updated_at > lately {
            self.asking.push((e.updated_at, e.id.clone()));
        }
        if e.status == Status::Abandoned {
            self.abandoned.push(e.id.clone());
        }
        *self.statuses.entry(name(e.status)?).or_default() += 1;
        self.units = self.units.checked_add(e.units).context("unit overflow")?;
        piece(self.pieces.get_or_insert_default(), e, true);
        self.latest.push(Recent::of(e));
        self.latest.sort_by(|a, b| {
            let key = |r: &Recent| (r.at, Reverse(r.priority), r.submitted);
            (key(b), &b.id).cmp(&(key(a), &a.id))
        });
        self.latest.truncate(show::LATEST);
        Ok(())
    }

    /// Take out a job that is finished no more. None when only a rebuild can
    /// count the rest: one of `latest` is gone, or its `updated_at` made a
    /// `last_*` that the other jobs cannot give back.
    fn take(&mut self, e: &Entry) -> Option<()> {
        if self.latest.iter().any(|r| r.id == e.id)
            || e.worked() && self.last_finished == Some(e.updated_at)
        {
            return None;
        }
        let pool = self.pools.get_mut(&e.identity.pool_sha256)?;
        if e.status == Status::Verified && pool.last_verified == Some(e.updated_at) {
            return None;
        }
        pool.take(e)?;
        // A rebuild makes no entry for a pool whose counts are all zero.
        if pool.statuses.is_empty() {
            self.pools.remove(&e.identity.pool_sha256);
        }
        subtract(&mut self.statuses, &mut self.units, e)?;
        piece(self.pieces.as_mut()?, e, false)?;
        self.last.remove(&ended(e));
        self.asking.retain(|(_, id)| id != &e.id);
        self.abandoned.retain(|id| id != &e.id);
        Some(())
    }

    pub(super) fn add_omitted(&self, counts: &mut Map<usize>, units: &mut u64) -> Result<usize> {
        let mut statuses = self.statuses.clone();
        let mut pieces = self.pieces.clone().context("missing pieces")?;
        let mut left = self.units;
        let less = |from: &mut Map<usize>, status: &String| {
            let total = from.get_mut(status).context("invalid queue counts")?;
            *total = total.checked_sub(1).context("invalid queue counts")?;
            anyhow::Ok(())
        };
        for row in &self.latest {
            let status = name(row.status)?;
            less(&mut statuses, &status)?;
            if row.piece {
                less(&mut pieces, &status)?;
            }
            left = left.checked_sub(row.units).context("invalid queue units")?;
        }
        let mut older = 0;
        for (key, n) in statuses {
            older += n;
            let pieces = pieces.get(&key).copied().unwrap_or(0);
            let whole = n.checked_sub(pieces).context("invalid queue counts")?;
            if whole != 0 {
                *counts.entry(key).or_default() += whole;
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
        let passed = || self.statuses.contains_key("already_passing");
        self.version == VERSION
            && (self.passing || !passed())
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
        let mut counts: Counts = read(&self.counts_path()).ok()?;
        let fits = counts.jobs_changed == self.jobs_changed() && counts.valid();
        // None is missing now, and the next one is counted here.
        counts.passing = true;
        fits.then_some(counts)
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
        // What changes after the end is seldom something that counts here.
        let sums = |e: &Entry| (Recent::of(e), e.identity.pool_sha256.clone());
        if done && was_done && sums(old) == sums(new) {
            return save(&self.receipt(&new.id), new);
        }
        let mut counts = (done != was_done).then(|| self.read_counts()).flatten();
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
        if let Some(kept) = counts.as_mut() {
            if done {
                kept.add(new)?;
            } else if kept.take(old).is_none() {
                counts = None;
            }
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
                match self.usable(&id, Some(ledger)) {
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

    /// The jobs that a report about all of them shows: the open ones, those that somebody
    /// may have to look at, with `since` those that ended from then on, and with `last` those
    /// that ended last. None where only a look at every job can tell.
    pub(super) fn known(&self, ledger: &Ledger, since: Option<u64>, last: bool) -> Option<Known> {
        // Whoever reads waits for no shift, and no shift for them.
        let _edit = self.dir.is_dir().then(|| self.edit_now())??;
        if !self.has_active_dir().ok()? {
            return None;
        }
        if let Some(counts) = self.read_counts() {
            // Only so many of the last ones are kept by their time.
            let oldest = counts.latest.last().map_or(0, |r| r.at);
            if since.is_some_and(|at| at <= oldest) && counts.total() > counts.latest.len() {
                return None;
            }
            if (!last || counts.knows_last())
                && let Some(known) = self.indexed(counts, ledger, since, last)
            {
                return Some(known);
            }
        }
        let (entries, unreadable) = self.entries_at(Some(ledger)).ok()?;
        let settled = |e: &Entry| !e.status.finished() || !e.in_hand(ledger);
        if entries.iter().all(settled) {
            let _ = self.rebuild_counts(&entries, &unreadable, ledger);
        }
        Some(Known::all(entries, unreadable))
    }

    /// None if the index does not fit the receipts.
    fn indexed(
        &self,
        counts: Counts,
        ledger: &Ledger,
        since: Option<u64>,
        last: bool,
    ) -> Option<Known> {
        let (mut entries, mut unreadable) = (vec![], vec![]);
        let active = self.active_ids(false).ok()?;
        for id in &active {
            match self.usable(id, Some(ledger)) {
                // The run of one that is open can say that it was given up.
                Ok(e) if !e.status.finished() || e.status == Status::Abandoned => entries.push(e),
                Ok(_) => return None,
                Err(_) if self.has_job(id).ok()? => unreadable.push(id.clone()),
                Err(_) => {}
            }
        }
        let lately = super::now().saturating_sub(WEEK);
        let latest = counts.latest.iter();
        let latest = latest.filter(|r| since.is_some_and(|at| r.at >= at));
        let asking = counts.asking.iter().filter(|(at, _)| *at > lately);
        // Nobody has to look at one that was given up.
        let listed = since.is_some_and(|at| at < u64::MAX);
        let abandoned = counts.abandoned.iter().filter(|_| listed);
        // A job that ended can still have a call that nobody has settled.
        let held = ledger
            .pending
            .keys()
            .filter_map(|run| run.strip_prefix("q-"));
        let held = held.filter(|id| !active.iter().any(|a| a == id) && self.path(id).is_dir());
        let mut rest = counts.pools;
        let last = counts.last.iter().filter(|_| last);
        let ended: BTreeSet<&str> = (latest.map(|r| &*r.id))
            .chain(asking.map(|(_, id)| &**id))
            .chain(abandoned.map(|id| &**id))
            .chain(held)
            .chain(last.map(|(.., id)| &**id))
            .collect();
        for id in ended {
            let e = self.get_at(id, Some(ledger)).ok()?;
            if !e.status.finished() {
                return None;
            }
            rest.get_mut(&e.identity.pool_sha256)?.take(&e)?;
            entries.push(e);
        }
        Self::order(&mut entries);
        unreadable.sort();
        Some(Known {
            entries,
            unreadable,
            rest,
            last_finished: counts.last_finished,
        })
    }

    /// The lock of `edit`, unless somebody has it.
    fn edit_now(&self) -> Option<File> {
        let file = crate::store::lock_file(&self.dir.join("edit.lock")).ok()?;
        file.try_lock().ok()?;
        crate::io_counts::locked();
        Some(file)
    }

    fn rebuild_counts(
        &self,
        entries: &[Entry],
        unreadable: &[String],
        ledger: &Ledger,
    ) -> Result<()> {
        let mut counts = Counts::new();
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn job(id: &str, at: u64) -> Entry {
        let job = json!({
            "version":1,"input_sha256":"input","pool_sha256":"old","definition_sha256":"mission",
            "id":id,"run":format!("q-{id}"),"priority":at % 3,"submitted_ns":at % 5,
            "updated_at":at,"status":"verified","units":1,"handoffs":0
        });
        serde_json::from_value(job).unwrap()
    }

    #[test]
    fn no_job_is_missing_between_those_that_ended_last() {
        let (mut counts, mut all, mut random, mut known) = (Counts::new(), vec![], 7_u64, 0);
        for n in 0..2000 {
            random = random
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let any = (random >> 33) as usize;
            // Most end one after the other, some long before, and some go back in line.
            if any.is_multiple_of(5) && !all.is_empty() {
                let e: Entry = all.swap_remove(any / 5 % all.len());
                if counts.take(&e).is_none() {
                    // Then only a look at every job can tell.
                    counts = Counts::new();
                    all.iter().for_each(|e| counts.add(e).unwrap());
                }
            } else {
                let ago = if any.is_multiple_of(7) {
                    any / 7 % 900
                } else {
                    0
                };
                let mut e = job(&format!("job-{n}"), (1000 + n / 4 - ago) as u64);
                // An edit of the pool file makes another pool.
                e.identity.pool_sha256 = format!("pool-{}", n / 300);
                counts.add(&e).unwrap();
                all.push(e);
            }
            let mut last: Vec<_> = all.iter().map(ended).collect();
            last.sort();
            assert!(counts.last.iter().eq(&last[..counts.last.len()]), "{n}");
            assert!(counts.last.len() <= LAST);
            known += usize::from(counts.knows_last());
        }
        assert!((200..2000).contains(&known), "{known}");
    }

    #[test]
    fn what_an_older_spool_counted_beside_this_one_lacks_no_job() {
        let dir = tempfile::tempdir().unwrap();
        let q = Queue::new(dir.path());
        fs::create_dir_all(q.active_dir()).unwrap();
        fs::write(q.dir.join("edit.lock"), "").unwrap();
        let ledger = Ledger::default();
        let add = |id: &str, status: Status| {
            let mut e = job(id, super::super::now());
            e.status = status;
            fs::create_dir_all(q.path(&e.id)).unwrap();
            save(&q.receipt(&e.id), &e).unwrap();
        };
        // It writes the same number, without this field and without the jobs it does not know.
        let older = || {
            let path = q.counts_path();
            let mut file: Value = read(&path).unwrap();
            assert_eq!(file["version"], 2);
            file.as_object_mut().unwrap().remove("passing");
            let asking = file["asking"].as_array_mut().unwrap();
            asking.retain(|row| row[1] != "passes");
            fs::write(path, file.to_string()).unwrap();
        };
        let asks = || {
            // Another test that starts a program just now can hold a copy of the lock. Then
            // nothing was looked at.
            let found = std::cell::OnceCell::new();
            let look = || q.known(&ledger, Some(u64::MAX), false);
            assert!(crate::store::soon(
                || look().is_some_and(|known| found.set(known).is_ok())
            ));
            let known = found.into_inner().unwrap();
            let mut ids: Vec<_> = known.entries.into_iter().map(|e| e.id).collect();
            ids.sort();
            ids
        };
        add("done", Status::Verified);
        add("fails", Status::Failed);
        // The first look counts all of them.
        assert_eq!(asks(), ["done", "fails"]);
        assert_eq!(asks(), ["fails"]);
        // Without such a job nothing is missing, and nobody looks at all of them again.
        older();
        assert_eq!(asks(), ["fails"]);
        add("passes", Status::AlreadyPassing);
        q.invalidate_counts().unwrap();
        assert_eq!(asks(), ["done", "fails", "passes"]);
        for _ in 0..2 {
            older();
            assert_eq!(asks(), ["done", "fails", "passes"]);
            // One look repairs it.
            assert_eq!(asks(), ["fails", "passes"]);
        }
    }

    #[test]
    fn retrying_an_old_finished_job_keeps_the_saved_counts() {
        let dir = tempfile::tempdir().unwrap();
        let q = Queue::new(dir.path());
        fs::create_dir_all(q.active_dir()).unwrap();
        let ledger = Ledger::default();
        let mut entries = Vec::new();
        for i in 0..25_u64 {
            let mut e: Entry = serde_json::from_value(json!({
                "version":1,"input_sha256":"input","pool_sha256":"old","definition_sha256":"mission",
                "id":"name","run":"q-name","priority":10,"submitted_ns":1,"updated_at":1,
                "status":"queued","units":0,"handoffs":0
            }))
            .unwrap();
            e.id = format!("job-{i}");
            e.run = format!("q-{}", e.id);
            e.submitted_ns = i + 1;
            e.updated_at = i + 1;
            e.units = 1;
            e.status = if i == 0 {
                Status::Failed
            } else {
                Status::Verified
            };
            fs::create_dir_all(q.path(&e.id)).unwrap();
            save(&q.receipt(&e.id), &e).unwrap();
            entries.push(e);
        }
        q.rebuild_counts(&entries, &[], &ledger).unwrap();

        // `spool queue retry` puts a finished job back in line this way.
        let old = entries[0].clone();
        let mut new = old.clone();
        new.status = Status::Queued;
        new.updated_at = 26;
        q.save_receipt(&old, &new).unwrap();

        let counts = q.read_counts().expect("saved counts kept after a retry");
        assert!(!counts.statuses.contains_key("failed"));
        let kept = serde_json::to_value(counts).unwrap();
        let mut rest = entries.clone();
        rest[0] = new;
        q.rebuild_counts(&rest, &[], &ledger).unwrap();
        let rebuilt = serde_json::to_value(q.read_counts().unwrap()).unwrap();
        assert_eq!(kept, rebuilt);
    }
}
