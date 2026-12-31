//! When the queue reads the accounts again, and which of those readings it
//! waits for.
use super::*;

/// Queue-only polling state. Deadlines wake a collector; only fresh, committed
/// observations can authorize work. A failed poll consumes its wakeup too.
#[derive(Default)]
pub(crate) struct QueueMeters {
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
        // Nobody looks while no job waits, so one can have ended hours ago. What it read
        // then is too old by now, and its source has to be free to be read again.
        let mut ended = Map::new();
        for i in (0..readers.len()).rev() {
            if readers[i].1.is_finished() {
                let (name, reader) = readers.swap_remove(i);
                ended.insert(name.clone(), join(reader)?);
            }
        }
        self.read(pool, state, ledger, vec![], ended)?;
        let mut sources = self.due(pool, ledger, keys)?;
        let resting = self.resting(pool, ledger, keys);
        sources.retain(|(name, _)| readers.iter().all(|(other, _)| other != name));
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
        let known = |name: &String| {
            let mut busy = readers
                .iter()
                .map(|r| r.0)
                .chain(missing.iter().map(|s| s.0));
            busy.any(|other| other == name)
        };
        let resting = resting
            .into_iter()
            .filter(|(name, _)| !known(name))
            .collect::<Vec<_>>();
        let free = READERS.saturating_sub(readers.len());
        for (name, c) in others.into_iter().chain(resting).take(free) {
            self.begin(name, c);
            readers.push((
                name,
                crate::transport::beside(scope, move || poll(pool, state, name, c, false)),
            ));
        }
        self.read(pool, state, ledger, missing, Map::new())
    }

    /// Sources of accounts that rest until a limit starts over. It can do so early, and
    /// nobody would know without a look now and then.
    fn resting<'a>(
        &self,
        pool: &'a Pool,
        ledger: &Ledger,
        keys: &BTreeSet<&String>,
    ) -> Sources<'a> {
        let at = now();
        let rests = |id: &String| {
            keys.iter().map(|key| &pool.resources[*key]).any(|r| {
                ledger.paused_until(&r.group, at).is_some() && pool.limits(r).any(|w| w == id)
            })
        };
        let due = |name: &String, c: &Collector| {
            let doubted = c.windows.iter().any(|id| ledger.usage.doubted(id));
            let wait = Duration::from_secs(if doubted { 60 } else { 600 });
            self.polled
                .get(name)
                .is_none_or(|last| last.elapsed() >= wait)
        };
        let sources = pool.collectors.iter();
        sources
            .filter(|(name, c)| due(name, c) && c.windows.iter().any(rests))
            .collect()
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
        results.extend(collect(pool, state, sources, false)?);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_account_that_rests_is_read_every_ten_minutes_or_a_minute_after_a_doubt() -> Result<()> {
        let pool: Pool = serde_json::from_value(json!({
            "version": 1, "default": "run",
            "windows": {"week": {"kind": "observed", "limit": 100, "max_age_seconds": 900}},
            "groups": {"plan": {"slots": 1, "billing": "subscription", "windows": ["week"]}},
            "resources": {
                "a": {"group": "plan", "units": 1, "command": ["a"], "context_bytes": 1},
            },
            "collectors": {"page": {"command": ["read"], "windows": ["week"]}},
            "actions": {"run": {"writer": "a"}},
        }))?;
        pool.validate()?;
        let key = "a".to_owned();
        let keys = BTreeSet::from([&key]);
        let (at, end) = (now(), now() + 86_400);
        let mut ledger = Ledger::default();
        ledger.usage.observe(&pool, "week", 0, end, at - 60, at)?;
        let mut meters = QueueMeters::default();
        let mut read = |ledger: &Ledger, ago: Option<u64>| {
            meters.polled.clear();
            if let Some(ago) = ago.and_then(|s| Instant::now().checked_sub(Duration::from_secs(s)))
            {
                meters.polled.insert("page".into(), ago);
            }
            !meters.resting(&pool, ledger, &keys).is_empty()
        };
        assert!(!read(&ledger, None), "nothing rests yet");
        ledger.pause_group(&pool, "a", Some(end), at);
        assert!(read(&ledger, None));
        assert!(!read(&ledger, Some(590)) && read(&ledger, Some(610)));
        // It says something else than before, so another one follows soon.
        let later = end + 86_400;
        ledger.usage.observe(&pool, "week", 9000, later, at, at)?;
        assert!(ledger.usage.doubted("week"));
        assert!(!read(&ledger, Some(50)) && read(&ledger, Some(70)));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_reading_that_ended_long_ago_is_renewed_before_the_next_job_is_given_out() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let state = dir.path();
        let script = format!(
            r#"echo poll >> "$0"
            echo '{{"version":1,"observed_at":'$(date +%s)',"windows":{{"week":
            {{"remaining_bps":9000,"reset_at":{}}}}}}}'"#,
            now() + 86_400
        );
        let pool: Pool = serde_json::from_value(json!({
            "version": 1, "default": "run",
            "windows": {"week": {"kind": "observed", "limit": 100, "max_age_seconds": 300}},
            "groups": {"plan": {"slots": 1, "billing": "subscription", "windows": ["week"]}},
            "resources": {
                "a": {"group": "plan", "units": 1, "command": ["a"], "context_bytes": 1},
            },
            "collectors": {"page": {
                "command": ["sh", "-c", script, state.join("polls")], "windows": ["week"],
            }},
            "actions": {"run": {"writer": "a"}},
        }))?;
        pool.validate()?;
        let key = "a".to_owned();
        let keys = BTreeSet::from([&key]);
        // It began beside the last job, an hour ago, and no job has waited since.
        let (at, then) = (now(), now() - 3600);
        change(state, |ledger| {
            ledger
                .usage
                .observe(&pool, "week", 9000, at + 86_400, then, then)
        })?;
        let mut ledger = Ledger::load(state)?;
        assert!(ledger.usage.remaining(&pool, "week", at).is_err());
        let mut meters = QueueMeters::default();
        let last = Instant::now().checked_sub(Duration::from_secs(3600));
        (meters.polled).extend(last.map(|last| ("page".to_owned(), last)));
        thread::scope(|scope| -> Result<()> {
            let (page, _) = pool.collectors.first_key_value().context("no source")?;
            let mut readers = vec![(page, scope.spawn(move || Ok(Ok(then))))];
            while !readers[0].1.is_finished() {
                thread::yield_now();
            }
            meters.refresh_beside(scope, &mut readers, (&pool, state), &mut ledger, &keys)?;
            assert_eq!(ledger.usage.remaining(&pool, "week", now())?, 90);
            // It was read just now, so the next job waits for nothing.
            meters.refresh_beside(scope, &mut readers, (&pool, state), &mut ledger, &keys)?;
            assert!(readers.is_empty());
            Ok(())
        })?;
        assert_eq!(fs::read_to_string(state.join("polls"))?, "poll\n");
        Ok(())
    }
}
