//! A quota refusal is a terminal result for that dispatch, not a failed
//! verification attempt. Keep completed work and move only the unfinished
//! part of the same attempt. An ambiguous transport never reaches this code.
use super::*;
use std::collections::BTreeSet;

fn saved_writer(rec: &Record, step: u8) -> Result<Option<(&str, &Reply)>> {
    let prefix = format!("{step}-writer-");
    let mut saved = rec
        .replies
        .iter()
        .filter_map(|(k, v)| k.strip_prefix(&prefix).map(|id| (id, v)));
    let first = saved.next();
    ensure!(saved.next().is_none(), "ambiguous writer checkpoint");
    Ok(first)
}

impl Engine<'_> {
    pub(super) fn attempt(&self, dir: &Path, rec: &mut Record, step: u8) -> Result<Option<Reply>> {
        if let Some((_, reply)) = saved_writer(rec, step)? {
            // A crash after a join but before verification costs no new call.
            return Ok(Some(reply.clone()));
        }
        let pool = self.pool;
        let initial = &pool.actions[&rec.action];
        let flexible = self.permissions.all_in;
        let budget = u64::from(self.mission.budget);
        let prior = saved_writer(rec, step - 1)?.map_or(initial.writer.as_str(), |(id, _)| id);
        let feedback = feedback::Feedback::for_attempt(self.mission, rec, prior, step)?;
        let reader_id = |key: &str| format!("{step}-reader-{key}");
        let missing: Vec<_> = initial
            .readers
            .iter()
            .filter(|k| !rec.replies.contains_key(&reader_id(k)))
            .cloned()
            .collect();
        let cost = |id: &str| u64::from(pool.resources[id].units);
        let required = missing.iter().map(|id| cost(id)).sum::<u64>() + cost(&initial.writer);
        let fits = rec.units + required <= budget;
        if fits && !missing.is_empty() {
            // The original writer must still be able to accept the request
            // before starting any new reader. Successful readers are retained.
            let preflight = self.writer_request(&initial.writer, &[], &feedback);
            if !flexible || preflight.is_ok() {
                preflight?;
                let input = self.request("reader", &[], &feedback.reader)?;
                self.dispatch(dir, rec, step, "reader", &missing, input)?;
            }
        }
        // A standalone successor may still benefit from a previous review
        // of the same frozen files. That review cannot satisfy a required
        // reader for a new verification attempt on the original team.
        let complete = initial
            .readers
            .iter()
            .all(|id| rec.replies.contains_key(&reader_id(id)));
        let briefs: Vec<_> = initial
            .readers
            .iter()
            .filter_map(|id| {
                (1..=step).rev().find_map(|n| {
                    rec.replies
                        .get(&format!("{n}-reader-{id}"))
                        .map(|r| r.brief.clone())
                })
            })
            .collect();
        let ledger = Ledger::load(self.state)?;
        let at = now();
        let mut routes: Vec<_> = pool
            .actions
            .iter()
            .filter(|(id, action)| {
                if **id == rec.action {
                    complete
                } else {
                    // A different action may consume existing briefs but may
                    // never bypass a required review team of its own.
                    flexible && action.readers.is_empty() && step <= action.attempts(self.mission)
                }
            })
            .collect();
        routes.sort_by_key(|(id, a)| {
            let key = &a.writer;
            let group = &pool.groups[&pool.resources[key].group];
            let deadline = ledger.usage.priority(pool, key, at);
            (
                *id != &rec.action,
                deadline.is_none(),
                deadline.unwrap_or(u64::MAX),
                !matches!(group.billing.as_str(), "subscription" | "credit"),
                cost(key),
            )
        });

        let mut seen = BTreeSet::new();
        let mut cheapest = required;
        for (name, action) in routes {
            let key = &action.writer;
            if !seen.insert(key) {
                continue;
            }
            if let Err(error) = self.allowed(key) {
                if flexible {
                    continue;
                }
                return Err(error);
            }
            cheapest = cheapest.min(cost(key));
            if rec.units + cost(key) > budget {
                continue;
            }
            let request = match self.writer_request(key, &briefs, &feedback) {
                Ok(request) => request,
                Err(_) if flexible => continue,
                Err(error) => return Err(error),
            };
            let keys = std::slice::from_ref(key);
            if flexible
                && Ledger::load(self.state)?
                    .stage_at(pool, keys, now())
                    .is_err()
            {
                continue;
            }
            if name != &rec.action {
                rec.event(
                    dir,
                    "handoff",
                    json!({
                        "step":step, "initial_action":rec.action, "action":name, "writer":key,
                        "completed_readers":briefs.len(), "input_sha256":rec.input_sha256,
                    }),
                )?;
            }
            if let Some(reply) = self
                .dispatch(dir, rec, step, "writer", keys, request)?
                .pop()
            {
                return Ok(Some(reply));
            }
            // No reader or writer is repeated here. dispatch returns an empty
            // writer set only after a preflight decline or confirmed pause.
        }
        if rec.units + cheapest > budget {
            rec.status = "failed".into();
            rec.event(
                dir,
                "budget_exhausted",
                json!({"step":step,"required":cheapest}),
            )?;
        } else {
            rec.status = "paused".into();
            if !rec.events.last().is_some_and(|e| e["event"] == "paused") {
                rec.event(
                    dir,
                    "paused",
                    json!({"step":step,"completed_readers":briefs.len()}),
                )?;
            }
        }
        Ok(None)
    }
}
