use super::{Action, Engine, Ledger, Record, now};
use crate::meter::{QueueMeters, collected};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeSet;

impl Engine<'_> {
    fn needs_refresh(&self, rec: &Record) -> bool {
        self.permissions.all_in
            && !self.pool.collectors.is_empty()
            && rec.counted() < u64::from(self.mission.budget)
    }

    /// Whether the job and the permissions leave this attempt to the writer of an action.
    fn may_try(&self, rec: &Record, action: &Action, step: u8) -> bool {
        let worker = &self.pool.resources[&action.writer];
        step <= action.attempts(self.mission)
            && rec.counted() + u64::from(worker.units) <= u64::from(self.mission.budget)
            && self.allowed(&action.writer).is_ok()
            && (!self.permissions.live || worker.probe)
            && action.accepts_reviews_from(&self.pool.actions[&rec.action])
    }

    /// After a joined reader group or a confirmed writer stop, a different
    /// account can still depend on the very same allowance. Poll only if a
    /// remaining writer could use that allowance on this attempt.
    pub(super) fn refresh_shared(&self, rec: &Record, step: u8, keys: &[String]) -> Result<()> {
        if !self.needs_refresh(rec) {
            return Ok(());
        }
        let mut ledger = Ledger::load(self.state)?;
        ensure!(
            !ledger.pending.contains_key(&rec.id),
            "dispatch still pending"
        );
        let mut charged = BTreeSet::new();
        for key in keys {
            charged.extend(ledger.usage.windows(self.pool, key)?);
        }
        charged.retain(|id| collected(self.pool, id));
        if charged.is_empty() {
            return Ok(());
        }

        let mut writers = BTreeSet::new();
        for action in self.pool.actions.values() {
            let key = &action.writer;
            if !self.may_try(rec, action, step)
                || action
                    .readers
                    .iter()
                    .any(|id| !rec.replies.contains_key(&format!("{step}-reader-{id}")))
                || ledger.usage.windows(self.pool, key)?.is_disjoint(&charged)
                || super::handoff::out(rec, key, step, "writer")
            {
                continue;
            }
            // The initial sample can expire during a long call. QueueMeters
            // checks the recipient's group limits before refreshing it.
            writers.insert(key);
        }
        QueueMeters::default().refresh(self.pool, self.state, &mut ledger, &writers)
    }

    /// The caller has just persisted a failed check with another attempt
    /// available. A reservation estimates cost; one call may use much more.
    pub(super) fn refresh_after_check(&self, rec: &Record, step: u8) -> Result<()> {
        if !self.needs_refresh(rec) {
            return Ok(());
        }

        // A successor can belong to a different account than the plan's
        // writer. Only actual, joined dispatches identify what was spent.
        let mut keys = BTreeSet::new();
        let mut dispatch = None;
        for event in rec.events.iter().filter(|e| e["detail"]["step"] == step) {
            let detail = &event["detail"];
            match event["event"].as_str() {
                Some("dispatch") => {
                    ensure!(dispatch.is_none(), "unconfirmed dispatch");
                    dispatch = Some(detail);
                }
                Some("joined") => {
                    let call = dispatch.take().context("missing dispatch")?;
                    ensure!(call["role"] == detail["role"], "dispatch role mismatch");
                    for id in call["workers"].as_array().context("missing workers")? {
                        let id = id.as_str().context("invalid worker")?;
                        let (key, _) = self
                            .pool
                            .resources
                            .get_key_value(id)
                            .context("unknown worker")?;
                        keys.insert(key);
                    }
                }
                _ => {}
            }
        }
        ensure!(dispatch.is_none(), "unconfirmed dispatch");
        let mut ledger = Ledger::load(self.state)?;
        ensure!(
            !ledger.pending.contains_key(&rec.id),
            "dispatch still pending"
        );
        // The next attempt can go to anybody. If no other job waits, nobody has read their
        // accounts since this call began, and one that is not known gets nothing. Whoever
        // could not be read a moment ago would only hold this job up again.
        let at = now();
        let old = |id: &String| match ledger.failure(id, at) {
            Some(failure) => at - failure.at >= 600,
            None => ledger.usage.remaining(self.pool, id, at).is_err(),
        };
        for action in self.pool.actions.values() {
            let key = &action.writer;
            if self.may_try(rec, action, step + 1)
                && ledger.usage.windows(self.pool, key)?.into_iter().any(old)
            {
                keys.insert(key);
            }
        }
        // One poll per intersecting collector, outside the capacity lock.
        // A failed poll withdraws its readings. The next dispatch rechecks
        // the ledger and can use another funded writer or pause.
        QueueMeters::default().refresh(self.pool, self.state, &mut ledger, &keys)
    }
}
