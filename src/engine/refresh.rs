use super::{Engine, Ledger, Record};
use crate::meter::{QueueMeters, collected};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeSet;

impl Engine<'_> {
    fn needs_refresh(&self, rec: &Record) -> bool {
        self.permissions.all_in
            && !self.pool.collectors.is_empty()
            && rec.units < u64::from(self.mission.budget)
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
        for (name, action) in &self.pool.actions {
            let key = &action.writer;
            let worker = &self.pool.resources[key];
            if step > action.attempts(self.mission)
                || rec.units + u64::from(worker.units) > u64::from(self.mission.budget)
                || self.allowed(key).is_err()
                || (self.permissions.live && !worker.probe)
                || (!action.readers.is_empty()
                    && (name != &rec.action
                        || action
                            .readers
                            .iter()
                            .any(|id| !rec.replies.contains_key(&format!("{step}-reader-{id}")))))
                || ledger.usage.windows(self.pool, key)?.is_disjoint(&charged)
                || super::handoff::writer_rejected(rec, key, step)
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
        // One poll per intersecting collector, outside the capacity lock.
        // A failed poll withdraws its readings. The next dispatch rechecks
        // the ledger and can use another funded writer or pause.
        QueueMeters::default().refresh(self.pool, self.state, &mut ledger, &keys)
    }
}
