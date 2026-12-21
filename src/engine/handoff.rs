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

// Only completed checks count. A reply waiting for verification on resume,
// a quota stop, or a rejected proposal is not a failed verification attempt.
fn repeating_writer(rec: &Record, step: u8) -> Result<Option<&str>> {
    if step < 3 {
        return Ok(None);
    }
    let failed = |n: u8| {
        rec.events.iter().rev().any(|event| {
            event["event"] == "check"
                && event["detail"]["step"] == n
                && event["detail"]["passed"] == false
        })
    };
    if failed(step - 1)
        && failed(step - 2)
        && let Some((writer, last)) = saved_writer(rec, step - 1)?
        && let Some((previous, earlier)) = saved_writer(rec, step - 2)?
        && writer == previous
        && last.edits == earlier.edits
    {
        return Ok(Some(writer));
    }
    Ok(None)
}

impl Engine<'_> {
    // A standalone successor has no required reviewers. Prefer the complete
    // handoff, then keep whole briefs in reader order, skipping oversized
    // ones. Count encoded JSON bytes, including separators and escapes.
    fn successor_request(
        &self,
        key: &str,
        briefs: &[String],
        feedback: &feedback::Feedback,
    ) -> Result<(Vec<u8>, usize)> {
        let full = self.writer_request(key, briefs, feedback);
        if full.is_ok() || briefs.is_empty() {
            return Ok((full?, briefs.len()));
        }
        let base = self.writer_request(key, &[], feedback)?;
        let mut spare = self.pool.resources[key].input_limit() - base.len();
        let mut kept = Vec::new();
        for brief in briefs {
            let bytes = serde_json::to_vec(brief)?.len() + usize::from(!kept.is_empty());
            if bytes <= spare {
                spare -= bytes;
                kept.push(brief.clone());
            }
        }
        if kept.is_empty() {
            return Ok((base, 0));
        }
        Ok((self.writer_request(key, &kept, feedback)?, kept.len()))
    }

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
        let team_cost = |rec: &Record| {
            cost(&initial.writer)
                + missing
                    .iter()
                    .filter(|id| !rec.replies.contains_key(&reader_id(id)))
                    .map(|id| cost(id))
                    .sum::<u64>()
        };
        // A completed review is mandatory for this attempt. Even the shortest
        // outstanding review takes one byte plus JSON framing. These placeholder
        // strings are only used to calculate a lower bound, never dispatched.
        let team_fits = |rec: &Record| {
            let minimum: Vec<_> = initial
                .readers
                .iter()
                .map(|id| {
                    rec.replies
                        .get(&reader_id(id))
                        .map_or_else(|| "?".into(), |r| r.brief.clone())
                })
                .collect();
            self.writer_request(&initial.writer, &minimum, &feedback)
                .is_ok()
        };
        // A rejection belongs to a writer for this attempt, across all its
        // actions. Check before paying for reviews on behalf of that writer.
        let rejected = |rec: &Record, key: &str| {
            rec.events.iter().any(|e| {
                matches!(
                    e["event"].as_str(),
                    Some("edit_rejected" | "proposal_rejected")
                ) && e["detail"]["step"] == step
                    && e["detail"]["worker"] == key
            })
        };
        let mut pending_team = false;
        if !missing.is_empty()
            && !rejected(rec, &initial.writer)
            && rec.units + team_cost(rec) <= budget
        {
            let input = self.request("reader", &[], &feedback.reader)?;
            if !flexible {
                self.writer_request(&initial.writer, &[], &feedback)?;
            }
            if !flexible
                || (team_fits(rec)
                    && missing
                        .iter()
                        .all(|id| input.len() <= pool.resources[id].input_limit()))
            {
                self.dispatch(dir, rec, step, Dispatch::Readers, &missing, input)?;
                // A quota stop can leave part of the original team unfinished.
                // Wait for it only if the reviews we already have can still fit.
                if missing
                    .iter()
                    .any(|id| !rec.replies.contains_key(&reader_id(id)))
                    && team_fits(rec)
                {
                    pending_team = true;
                }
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
        // Reorder only the next funded solo retry. Different action names
        // for the same writer do not help, and a costlier call cannot jump
        // ahead. Normal eligibility and reservation checks still apply.
        let repeated = if flexible && initial.readers.is_empty() {
            repeating_writer(rec, step)?
                .and_then(|id| pool.resources.get(id).map(|r| (id, r.units)))
        } else {
            None
        };
        routes.sort_by_key(|(id, a)| {
            let key = &a.writer;
            let resource = &pool.resources[key];
            let group = &pool.groups[&resource.group];
            let deadline = ledger.usage.priority(pool, key, at);
            let alternative =
                repeated.is_some_and(|(writer, units)| key != writer && resource.units <= units);
            (
                !alternative,
                *id != &rec.action,
                deadline.is_none(),
                deadline.unwrap_or(u64::MAX),
                !matches!(group.billing.as_str(), "subscription" | "credit"),
                cost(key),
            )
        });

        let mut pending: Vec<Vec<&str>> = Vec::new();
        let mut had_rejection = false;
        let mut seen = BTreeSet::new();
        let mut cheapest = team_cost(rec);
        for (name, action) in routes {
            let key = &action.writer;
            if rejected(rec, key) {
                had_rejection = true;
                continue;
            }
            if seen.contains(key) {
                continue;
            }
            if let Err(error) = self.allowed(key) {
                if flexible {
                    // Direct resume may be missing a previously granted API
                    // permission. Its absence is not evidence of context failure.
                    if name == &rec.action && team_fits(rec) {
                        pending.push(vec![key]);
                    }
                    continue;
                }
                return Err(error);
            }
            cheapest = cheapest.min(cost(key));
            if rec.units + cost(key) > budget {
                continue;
            }
            let request = if name == &rec.action {
                self.writer_request(key, &briefs, &feedback)
                    .map(|r| (r, briefs.len()))
            } else {
                self.successor_request(key, &briefs, &feedback)
            };
            let (request, forwarded) = match request {
                Ok(request) => request,
                Err(_) if flexible => continue,
                Err(error) => return Err(error),
            };
            // A later explicit solo action using the same writer can fit even
            // when its team action could not. Dispatch each writer at most once.
            seen.insert(key);
            let keys = std::slice::from_ref(key);
            if flexible
                && Ledger::load(self.state)?
                    .stage_at(pool, keys, now())
                    .is_err()
            {
                pending.push(vec![key]);
                continue;
            }
            let handoff = (name != &rec.action).then(|| {
                json!({
                    "step":step, "initial_action":rec.action, "action":name, "writer":key,
                    "completed_readers":briefs.len(), "forwarded_readers":forwarded,
                    "input_sha256":rec.input_sha256,
                })
            });
            if let Some(reply) = self
                .dispatch(dir, rec, step, Dispatch::Writer { handoff }, keys, request)?
                .pop()
            {
                return Ok(Some(reply));
            }
            if rejected(rec, key) {
                had_rejection = true;
            } else {
                // A preflight decline or quota pause might clear later.
                pending.push(vec![key]);
            }
        }
        // The team's writer may have just rejected a proposal as a solo
        // successor. Recovering readers cannot revive it on this attempt.
        if pending_team && !rejected(rec, &initial.writer) {
            let mut team = vec![initial.writer.as_str()];
            team.extend(
                missing
                    .iter()
                    .filter(|key| !rec.replies.contains_key(&reader_id(key)))
                    .map(String::as_str),
            );
            pending.push(team);
        }
        // Re-read after this attempt's charges. A failed dispatch still
        // consumes its account's cumulative limit and any one-time grant.
        let can_resume = |routes: &[Vec<&str>]| -> Result<bool> {
            let ledger = Ledger::load(self.state)?;
            let at = now();
            for keys in routes {
                if ledger.can_recover(pool, keys, at)? {
                    return Ok(true);
                }
            }
            Ok(false)
        };
        let rejected_all = had_rejection && pending.is_empty();
        pending.retain(|keys| rec.units + keys.iter().map(|key| cost(key)).sum::<u64>() <= budget);
        if rec.units + cheapest > budget {
            rec.status = "failed".into();
            rec.event(
                dir,
                "budget_exhausted",
                json!({"step":step,"required":cheapest}),
            )?;
        } else if rejected_all {
            rec.status = "failed".into();
            rec.event(dir, "no_valid_edit", json!({"step":step}))?;
        } else if pending.is_empty() {
            // The mission, context ceilings, checked hints and completed
            // reviews are immutable on resume. No reset can make them fit.
            rec.status = "failed".into();
            rec.event(dir, "context_exhausted", json!({"step":step}))?;
        } else if !can_resume(&pending)? {
            rec.status = "failed".into();
            rec.event(dir, "capacity_exhausted", json!({"step":step}))?;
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
