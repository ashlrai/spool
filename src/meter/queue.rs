//! When the queue reads the accounts again, and which of those readings it
//! waits for.
use super::*;
use std::sync::Arc;

/// Queue-only polling state. Deadlines wake a collector; only fresh, committed
/// observations can authorize work. A failed poll consumes its wakeup too.
#[derive(Default)]
pub(crate) struct QueueMeters {
    policy: Arc<Policy>,
    polled: Map<Instant>,
    resets: Map<u64>,
    spent: Map<u64>,
    dirty: BTreeSet<String>,
}

type Sources<'a> = Vec<(&'a String, &'a Collector)>;
/// Sources that read beside the work of a shift.
pub(crate) type Readers<'scope, 'env> = Vec<(
    &'env String,
    thread::ScopedJoinHandle<'scope, Result<Polled>>,
)>;

impl QueueMeters {
    pub fn new(pool: &Pool, windows: &[String], rolling: &[String]) -> Result<Self> {
        Ok(Self {
            policy: Policy::configured(pool, windows, rolling)?.into(),
            ..Self::default()
        })
    }

    pub fn refresh(
        &mut self,
        pool: &Pool,
        state: &Path,
        ledger: &mut Ledger,
        keys: &BTreeSet<&String>,
    ) -> Result<()> {
        let sources = self.due(pool, ledger, keys)?;
        self.read(pool, state, ledger, sources, Map::new())
    }

    /// Like refresh, but a reading that still counts is renewed beside the
    /// work, and what that saves wakes the queue. A missing one is worth the
    /// wait, unless the source just failed.
    pub fn refresh_beside<'scope, 'env>(
        &mut self,
        scope: &'scope thread::Scope<'scope, 'env>,
        readers: &mut Readers<'scope, 'env>,
        (pool, state): (&'env Pool, &'env Path),
        ledger: &mut Ledger,
        keys: &BTreeSet<&String>,
    ) -> Result<()> {
        let mut sources = self.due(pool, ledger, keys)?;
        sources.retain(|(name, _)| readers.iter().all(|(other, _)| other != name));
        let mut ended = Map::new();
        for i in (0..readers.len()).rev() {
            if readers[i].1.is_finished() {
                let (name, reader) = readers.swap_remove(i);
                ended.insert(name.clone(), join(reader)?);
            }
        }
        let at = now();
        let (missing, others): (Sources, Sources) = sources.into_iter().partition(|(name, c)| {
            let first = !self.polled.contains_key(*name);
            c.windows
                .iter()
                .any(|id| match ledger.unavailable.contains(id) {
                    true => first,
                    false => ledger.usage.remaining(pool, id, at).is_err(),
                })
        });
        let free = READERS.saturating_sub(readers.len());
        for (name, c) in others.into_iter().take(free) {
            self.begin(name, c);
            let policy = self.policy.clone();
            readers.push((
                name,
                scope.spawn(move || poll(pool, state, name, c, &policy)),
            ));
        }
        self.read(pool, state, ledger, missing, ended)
    }

    /// What is spent from here on needs another reading.
    fn begin(&mut self, name: &str, source: &Collector) {
        self.polled.insert(name.to_owned(), Instant::now());
        for id in &source.windows {
            self.dirty.remove(id);
        }
    }

    fn due<'a>(
        &mut self,
        pool: &'a Pool,
        ledger: &Ledger,
        keys: &BTreeSet<&String>,
    ) -> Result<Sources<'a>> {
        let at = now();
        let mut needed = BTreeSet::new();
        for key in keys {
            let r = &pool.resources[*key];
            let group = &pool.groups[&r.group];
            if ledger.paused_until(&r.group, at).is_none()
                && group.expires_at.is_none_or(|expiry| expiry > at)
                && group
                    .limit
                    .saturating_sub(ledger.spent.get(&r.group).copied().unwrap_or_default())
                    >= u64::from(r.units)
            {
                let windows = ledger.usage.windows(pool, key)?;
                // No reading gives room in a used up limit of the operator.
                if windows.iter().all(|id| {
                    matches!(pool.windows[*id], Window::Observed { .. })
                        || ledger
                            .usage
                            .remaining(pool, id, at)
                            .is_ok_and(|left| left >= u64::from(r.units))
                }) {
                    needed.extend(windows);
                }
            }
        }
        if needed.is_empty() {
            return Ok(vec![]);
        }

        // Reconcile real usage once the last reservation clears. A different
        // alias may need the same window later, so retain unpolled changes.
        let busy: BTreeSet<_> = ledger.pending.values().flat_map(|r| &r.groups).collect();
        let mut changed = BTreeSet::new();
        for (group, spent) in &ledger.spent {
            if !busy.contains(group) && self.spent.get(group) != Some(spent) {
                self.spent.insert(group.clone(), *spent);
                changed.insert(group);
            }
        }
        for (key, worker) in &pool.resources {
            if changed.contains(&worker.group) {
                self.dirty
                    .extend(ledger.usage.windows(pool, key)?.into_iter().cloned());
            }
        }

        // A newer reading from another process can move a reset forward.
        for id in &needed {
            if ledger.unavailable.contains(*id) {
                self.resets.remove(*id);
            } else if let Some(reset) = ledger.usage.window_deadline(pool, id, at, 0) {
                self.resets.insert((*id).clone(), reset);
            }
        }
        let sources = pool.collectors.iter();
        Ok(sources
            .filter(|(name, c)| {
                let due = self
                    .polled
                    .get(*name)
                    .is_none_or(|last| last.elapsed() >= Duration::from_secs(60));
                c.windows.iter().any(|id| {
                    needed.contains(id)
                        && (due
                            || self.policy.due(ledger, id, at)
                            || self.dirty.contains(id)
                            || self.resets.get(id).is_some_and(|reset| *reset <= at))
                })
            })
            .collect())
    }

    fn read(
        &mut self,
        pool: &Pool,
        state: &Path,
        ledger: &mut Ledger,
        sources: Sources,
        mut results: Map<Polled>,
    ) -> Result<()> {
        sources.iter().for_each(|(name, c)| self.begin(name, c));
        results.extend(collect(pool, state, sources, &self.policy)?);
        if results.is_empty() {
            return Ok(());
        }
        *ledger = Ledger::load(state)?;
        for (name, polled) in results {
            for id in &pool.collectors[&name].windows {
                self.resets.remove(id);
                // Even a reset that elapsed while waiting for a slower
                // peer was a valid deadline at this collector's commit.
                if let Ok(at) = polled
                    && !ledger.unavailable.contains(id)
                    && let Some(reset) = ledger.usage.window_deadline(pool, id, at, 0)
                {
                    self.resets.insert(id.clone(), reset);
                }
            }
        }
        Ok(())
    }
}
