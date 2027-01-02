//! A quota refusal is a terminal result for that dispatch, not a failed
//! verification attempt. Keep completed work and move only the unfinished
//! part of the same attempt. A call whose agent may still work never gets here.
use super::*;
use serde_json::Value;
use std::collections::BTreeSet;

const LOST_WORKERS: usize = 3;

fn lost_call(event: &Value) -> bool {
    (event["event"] == "worker_stopped" && event["detail"]["stage"] != "signed_out")
        || (event["event"] == "unknown" && event["detail"]["elapsed_ms"].is_u64())
}

fn lost_workers(rec: &Record, step: u8) -> usize {
    let mut workers = BTreeSet::new();
    let mut reader_answered = false;
    for e in rec.events.iter().rev() {
        let detail = &e["detail"];
        match e["event"].as_str() {
            // A reader reply does not erase a loss in the same parallel dispatch.
            Some("reply") if detail["role"] == "reader" => reader_answered = true,
            Some("dispatch") if reader_answered => break,
            Some(
                "reply" | "asked" | "edit_rejected" | "proposal_rejected" | "worker_recovered",
            ) => {
                break;
            }
            _ => {}
        }
        if detail["step"] == step
            && lost_call(e)
            && let Some(worker) = detail["worker"].as_str()
        {
            workers.insert(worker);
        }
    }
    workers.len()
}

/// The calls that broke off in this attempt since the job last went on after a while, the
/// latest first. An answer of somebody else that was no use changes nothing about them.
fn lost_since(rec: &Record, step: u8) -> Vec<&Value> {
    let since = rec.events.iter().rev();
    let since = since.take_while(|e| e["event"] != "worker_recovered");
    since
        .filter(|e| e["detail"]["step"] == step && lost_call(e))
        .collect()
}

/// How many calls of a worker in this attempt ended without a usable answer, and
/// how many may still have been working after the call broke off.
fn misses(rec: &Record, key: &str, step: u8, role: &str) -> (usize, usize) {
    let (mut ended, mut lost) = (0, 0);
    let mut recovered = false;
    for event in rec.events.iter().rev() {
        recovered |= event["event"] == "worker_recovered";
        let d = &event["detail"];
        let reads = d["role"] == "reader";
        if d["step"] != step
            || d["worker"] != key
            || reads != (role == "reader")
            || (recovered && lost_call(event))
            // Nobody worked on it. It can have its turn once somebody has signed in.
            || d["stage"] == "signed_out"
        {
            continue;
        }
        match event["event"].as_str() {
            Some(
                "edit_rejected" | "proposal_rejected" | "worker_stopped" | "dispatch_declined",
            ) => ended += 1,
            // When Spool itself had stopped, nobody took the time of the call,
            // and that says nothing about the worker.
            Some("unknown") if d["elapsed_ms"].is_u64() => lost += 1,
            _ => {}
        }
    }
    (ended, lost)
}

/// Whether a worker had its turn in this attempt. Each is asked once, and once
/// more after all others if nobody heard from it.
pub(super) fn out(rec: &Record, key: &str, step: u8, role: &str) -> bool {
    let (ended, lost) = misses(rec, key, step, role);
    ended > 0 || lost > 1
}

// The mission and pool are pinned, so a route the plan did not exclude can
// only lose its authority when a resume omits a permission. A queued job can
// come to a new pool, but never to a shift with other permissions.
fn was_planned(rec: &Record, name: &str) -> bool {
    let moved = rec.events.iter().any(|e| e["event"] == "pool_changed");
    !moved
        && rec.events.iter().any(|e| {
            e["event"] == "plan"
                && e["detail"]["excluded"]
                    .as_object()
                    .is_some_and(|excluded| !excluded.contains_key(name))
        })
}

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

struct RepeatedSnapshot<'a> {
    writers: BTreeSet<&'a str>,
    latest: &'a str,
    consecutive: bool,
}

// Compare the complete checked files, not the reply or its subset of edits.
// Only the most recent failure can trigger a change of route. A quota stop
// or a reply waiting for verification has no failed check and cannot count.
// An attempt without a usable answer has none either and hides no earlier one.
fn repeated_snapshot(rec: &Record, step: u8) -> Result<Option<RepeatedSnapshot<'_>>> {
    let mut failed = (1..step).rev().filter_map(|n| {
        rec.events.iter().rev().find_map(|event| {
            let detail = &event["detail"];
            if event["event"] == "check" && detail["step"] == n && detail["passed"] == false {
                detail["snapshot_sha256"].as_str().map(|digest| (n, digest))
            } else {
                None
            }
        })
    });
    let Some((last, digest)) = failed.next() else {
        return Ok(None);
    };
    let Some((latest, _)) = saved_writer(rec, last)? else {
        return Ok(None);
    };
    let mut writers = BTreeSet::from([latest]);
    let mut repeated = false;
    let mut consecutive = false;
    // The first one left is the failure right before the latest.
    for (i, (n, snapshot)) in failed.enumerate() {
        if snapshot == digest
            && let Some((writer, _)) = saved_writer(rec, n)?
        {
            repeated |= !writers.insert(writer);
            consecutive |= i == 0 && writer == latest;
        }
    }
    Ok(repeated.then_some(RepeatedSnapshot {
        writers,
        latest,
        consecutive,
    }))
}

impl Engine<'_> {
    fn hold_for_worker(&self, attempt: Attempt, rec: &mut Record) -> Result<()> {
        let answers = Ledger::load(self.state)?.calls.answers;
        let step = attempt.step;
        let lost = lost_since(rec, step);
        let lost = lost.first().and_then(|e| e["at"].as_u64());
        // It may have waited for somebody else since.
        let waited = lost.map_or(0, |at| now().saturating_sub(at));
        rec.status = "held".into();
        rec.event(
            attempt.dir,
            "held",
            json!({"step":step,"reason":"lost_calls","answers":answers,"waited":waited}),
        )
    }

    pub(super) fn too_many_lost(&self, attempt: Attempt, rec: &mut Record) -> Result<bool> {
        let hold = lost_workers(rec, attempt.step) >= LOST_WORKERS;
        if hold {
            self.hold_for_worker(attempt, rec)?;
        }
        Ok(hold)
    }

    /// Whether a writer has a place now, and otherwise whether it had one if only nobody else
    /// kept it busy. Both from one look, because a place can become free between two.
    fn place(&self, writer: &[String]) -> Result<(bool, bool)> {
        let (mut ledger, at) = (self.books()?, now());
        if ledger.clone().stage_at(self.pool, writer, at).is_ok() {
            return Ok((true, false));
        }
        ledger.pending.clear();
        Ok((false, ledger.stage_at(self.pool, writer, at).is_ok()))
    }

    /// Whether only somebody else keeps a writer from taking a call.
    fn busy(&self, writer: &[String]) -> Result<bool> {
        Ok(self.place(writer)?.1)
    }

    // A standalone successor has no required reviewers. Prefer the complete
    // handoff, then keep whole briefs in reader order, skipping oversized
    // ones. Count encoded JSON bytes, including separators and escapes.
    fn successor_request(
        &self,
        key: &str,
        briefs: &[String],
        feedback: &feedback::Feedback,
        extra: Extra,
    ) -> Result<(Vec<u8>, usize)> {
        let full = self.writer_request(key, briefs, feedback, extra);
        if full.is_ok() || briefs.is_empty() {
            return Ok((full?, briefs.len()));
        }
        let base = self.writer_request(key, &[], feedback, extra)?;
        let mut spare = self.takes(key) - base.len();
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
        Ok((
            self.writer_request(key, &kept, feedback, extra)?,
            kept.len(),
        ))
    }

    pub(super) fn attempt(&self, attempt: Attempt, rec: &mut Record) -> Result<Option<Reply>> {
        if self.too_many_lost(attempt, rec)? {
            return Ok(None);
        }
        // Whoever was lost is asked last, so first come all writers that can do
        // without a lost reader.
        let readers = &self.pool.actions[&rec.action].readers;
        let gone = |id: &String| misses(rec, id, attempt.step, "reader").1 > 0;
        if self.permissions.all_in && readers.iter().any(gone) {
            let reply = self.ask(attempt, false, rec)?;
            if reply.is_some() || rec.status != "running" {
                return Ok(reply);
            }
        }
        self.ask(attempt, true, rec)
    }

    /// Ask whoever can take the attempt. Without `review`, nobody is asked for a
    /// missing review, and the attempt stays open.
    fn ask(&self, attempt: Attempt, review: bool, rec: &mut Record) -> Result<Option<Reply>> {
        let Attempt { dir, step, .. } = attempt;
        if let Some((_, reply)) = saved_writer(rec, step)? {
            // A crash after a join but before verification costs no new call.
            return Ok(Some(reply.clone()));
        }
        let pool = self.pool;
        let initial = &pool.actions[&rec.action];
        let flexible = self.permissions.all_in;
        let budget = u64::from(self.mission.budget);
        let retry_feedback = |rec: &Record| {
            let mut last = None;
            for n in 1..step {
                last = saved_writer(rec, n)?.map(|(_, reply)| (n, reply)).or(last);
            }
            feedback::Feedback::for_attempt(self.mission, &self.files, rec, step, last)
        };
        let feedback = retry_feedback(rec)?;
        let reader_id = |key: &str| format!("{step}-reader-{key}");
        let missing: Vec<_> = initial
            .readers
            .iter()
            .filter(|k| !rec.replies.contains_key(&reader_id(k)))
            .cloned()
            .collect();
        let cost = |id: &str| u64::from(pool.resources[id].units);
        let team_cost = |rec: &Record, writer: &str| {
            cost(writer)
                + missing
                    .iter()
                    .filter(|id| !rec.replies.contains_key(&reader_id(id)))
                    .map(|id| cost(id))
                    .sum::<u64>()
        };
        // A completed review is mandatory for this attempt. Even the shortest
        // outstanding review takes one byte plus JSON framing. These placeholder
        // strings are only used to calculate a lower bound, never dispatched.
        let team_fits = |rec: &Record, writer: &str| {
            let minimum: Vec<_> = initial
                .readers
                .iter()
                .map(|id| {
                    rec.replies
                        .get(&reader_id(id))
                        .map_or_else(|| "?".into(), |r| r.brief.clone())
                })
                .collect();
            // Extras are optional, so they never decide whether a team fits.
            self.writer_request(writer, &minimum, &feedback, Extra::default())
                .is_ok()
        };
        // A rejection belongs to a writer for this attempt, across all its
        // actions. Check before paying for reviews on behalf of that writer.
        let rejected = |rec: &Record, key: &str| out(rec, key, step, "writer");
        // No team can work without a reader that had its turn.
        let unread = |rec: &Record| missing.iter().any(|id| out(rec, id, step, "reader"));
        // A live run pins the pool and cannot resume offline. An unavailable
        // probe can recover, but a worker without probe support cannot.
        let supports_mode = |key: &str| !self.permissions.live || pool.resources[key].probe;
        // A fresh review can serve any authorized writer requiring this
        // exact team. A solo successor cannot justify a reader charge.
        let mut teams = Vec::new();
        let before = rec.units;
        let mut checked = Map::new();
        if review && !missing.is_empty() && !unread(rec) {
            let limit = missing.iter().map(|id| self.takes(id)).min().unwrap_or(0);
            let (input, delivery) = with_extra(self.mission, &attempt.notes(rec)?, |extra| {
                let most = self.most(&missing);
                let request = self.request("reader", &[], &feedback.reader, most, extra)?;
                ensure!(
                    extra.notes.is_empty() && !extra.patch || request.len() <= limit,
                    "extras exceed reader context"
                );
                Ok(request)
            })?;
            if !flexible
                || missing
                    .iter()
                    .all(|id| supports_mode(id) && input.len() <= self.takes(id))
            {
                let alternatives = pool.actions.values().filter(|a| {
                    flexible && a.readers == initial.readers && step <= a.attempts(self.mission)
                });
                let mut distinct = BTreeSet::new();
                let mut ungranted = None;
                for action in std::iter::once(initial).chain(alternatives) {
                    let writer = &action.writer;
                    if !distinct.insert(writer)
                        || rejected(rec, writer)
                        || rec.counted() + team_cost(rec, writer) > budget
                    {
                        continue;
                    }
                    if flexible {
                        if !supports_mode(writer) {
                            continue;
                        }
                        if self.may_get(writer).is_err() {
                            // A direct resume can omit the original API grant.
                            // Keep the team recoverable without funding a review.
                            if writer == &initial.writer && team_fits(rec, writer) {
                                ungranted = Some(writer);
                            }
                            continue;
                        }
                        if !team_fits(rec, writer) {
                            continue;
                        }
                    } else {
                        self.writer_request(writer, &[], &feedback, Extra::default())?;
                    }
                    teams.push(writer);
                }
                // Skip known unfunded alternatives before probing. The real
                // reservation still checks the whole team at one fresh instant.
                let mut projected = self.books()?;
                let at = now();
                let readers_fit = !flexible
                    || (missing.iter().all(|id| self.may_get(id).is_ok())
                        && projected.stage_at(pool, &missing, at).is_ok());
                for &writer in &teams {
                    if !readers_fit {
                        break;
                    }
                    if flexible
                        && projected
                            .clone()
                            .stage_at(pool, std::slice::from_ref(writer), at)
                            .is_err()
                    {
                        continue;
                    }
                    if self
                        .dispatch(
                            attempt,
                            rec,
                            Dispatch::Readers {
                                writer,
                                checked: &mut checked,
                            },
                            &missing,
                            (&input, &delivery),
                        )?
                        .is_none()
                    {
                        return Ok(None);
                    }
                    // No other writer can fix a declined shared reader. Never
                    // replay a charged wave, even when every reader hit quota.
                    if rec.units != before
                        || health::require(&checked, self.permissions, missing.iter()).is_err()
                    {
                        break;
                    }
                }
                teams.extend(ungranted);
            }
        }
        // A standalone successor may still benefit from a previous review
        // of the same frozen files. That review cannot satisfy a required
        // reader for a new verification attempt on any team.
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
        let at = now();
        let ledger = self.ledger(at)?;
        let mut routes: Vec<_> = pool
            .actions
            .iter()
            .filter(|(id, action)| {
                if **id == rec.action {
                    complete
                } else {
                    flexible
                        && !ledger.given.contains(&pool.resources[&action.writer].group)
                        && action.accepts_reviews_from(initial)
                        && (action.readers.is_empty() || complete)
                        && step <= action.attempts(self.mission)
                }
            })
            .collect();
        // Reorder only the next funded solo retry. Different action names
        // for the same writer do not help, and a costlier call cannot jump
        // ahead. Normal eligibility and reservation checks still apply.
        let repeated = if flexible && initial.readers.is_empty() {
            repeated_snapshot(rec, step)?
                .and_then(|s| pool.resources.get(s.latest).map(|r| (s, r.units)))
        } else {
            None
        };
        let missed = |key: &str| misses(rec, key, step, "writer").1 > 0;
        // After a failed check it goes to whoever does best at this kind of job, or to the
        // next best if that was who failed. While nobody is known to be good at it, to
        // somebody who had no try yet.
        let plan = rec.events.first().filter(|_| initial.readers.is_empty());
        let failed = (1..step).map(|n| Ok(saved_writer(rec, n)?.map(|(writer, _)| writer)));
        let failed: BTreeSet<_> = failed.collect::<Result<_>>()?;
        let good = |key: &str| plan.and_then(|plan| plan["detail"][key].as_str());
        let goods = [good("best"), good("second")];
        let fresh = |id: &&str| {
            let action = pool.actions.get(*id);
            action.is_some_and(|a| !failed.contains(&Some(a.writer.as_str())))
        };
        let best = goods.into_iter().flatten().find(fresh).or(goods[0]);
        let unproven = plan.is_some_and(|plan| plan["detail"]["unproven"] == true);
        let tried = |key: &str| {
            rec.events.iter().any(|e| {
                let d = &e["detail"];
                e["event"] == "dispatch" && d["role"] == "writer" && d["workers"][0] == key
            })
        };
        let active = self.permissions.all_in.then(|| ledger.occupancy(true));
        let route = Routing {
            ledger: &ledger,
            active: active.as_ref(),
            at,
        };
        routes.sort_by_cached_key(|(id, a)| {
            let key = &a.writer;
            let resource = &pool.resources[key];
            let group = &pool.groups[&resource.group];
            let pace = pace::writer(pool, &ledger, at, key);
            let included = matches!(group.billing.as_str(), "subscription" | "credit");
            // Prefer a fresh writer. If none fit, preserve the previous
            // preference for switching away from a consecutive repeat.
            let (fresh, alternative) = repeated
                .as_ref()
                .filter(|(_, units)| resource.units <= *units)
                .map_or((false, false), |(s, _)| {
                    (
                        !s.writers.contains(key.as_str()),
                        s.consecutive && key != s.latest,
                    )
                });
            (
                missed(key),
                !fresh,
                !alternative,
                step == 1 && *id != &rec.action,
                !(best == Some(id.as_str()) && cost(key) <= cost(&initial.writer)
                    || unproven && a.readers.is_empty() && !self.paid(a) && !tried(key)),
                *id != &rec.action,
                self.priority(a, route),
                cost(key),
                std::cmp::Reverse(included.then_some((pace.next_hour, pace.expiring_windows))),
            )
        });
        // A model that is spare comes after the last plan that may still answer,
        // unless the job began with it and it has not failed yet.
        let spare =
            |a: &Action| flexible && self.spare(a) && (step > 1 || a.writer != initial.writer);
        let plans = routes
            .iter()
            .rposition(|(_, a)| self.plan(a) && !missed(&a.writer));
        routes[..plans.map_or(0, |last| last + 1)].sort_by_key(|(_, a)| spare(a));

        let mut pending: Vec<Vec<&str>> = Vec::new();
        let mut had_rejection = false;
        let mut plan_busy = false;
        let leaves_last = !ledger.last.is_empty() && attempt.leaves_last(rec);
        let mut unaffordable: Option<u64> = None;
        let mut seen = BTreeSet::new();
        let mut cheapest = teams
            .iter()
            .map(|key| team_cost(rec, key))
            .min()
            .unwrap_or_else(|| team_cost(rec, &initial.writer));
        for (name, action) in routes {
            let key = &action.writer;
            if rejected(rec, key) {
                had_rejection = true;
                continue;
            }
            if seen.contains(key) || (flexible && !supports_mode(key)) {
                continue;
            }
            let feedback = retry_feedback(rec)?;
            if let Err(error) = self.may_get(key) {
                if flexible {
                    // Direct resume may be missing a previously granted API
                    // permission. Its absence is not evidence of context failure.
                    let planned = name == &rec.action || was_planned(rec, name);
                    let fits = if action.readers.is_empty() {
                        self.successor_request(key, &briefs, &feedback, Extra::default())
                            .is_ok()
                    } else {
                        team_fits(rec, key)
                    };
                    if planned && fits {
                        cheapest = cheapest.min(cost(key));
                        pending.push(vec![key]);
                    }
                    continue;
                }
                return Err(error);
            }
            cheapest = cheapest.min(cost(key));
            if rec.counted() + cost(key) > budget {
                unaffordable = Some(unaffordable.map_or(cost(key), |min| min.min(cost(key))));
                continue;
            }
            // Only a standalone successor may trim optional briefs.
            let request = with_extra(self.mission, &attempt.notes(rec)?, |extra| {
                if name == &rec.action || !action.readers.is_empty() {
                    self.writer_request(key, &briefs, &feedback, extra)
                        .map(|r| (r, briefs.len()))
                } else {
                    self.successor_request(key, &briefs, &feedback, extra)
                }
            });
            let ((request, forwarded), delivery) = match request {
                Ok(request) => request,
                Err(_) if flexible => continue,
                Err(error) => return Err(error),
            };
            let request = self.with_attempts(key, request, &feedback.attempts, &rec.unfinished)?;
            // A later explicit solo action using the same writer can fit even
            // when its team action could not. Dispatch each writer at most once.
            seen.insert(key);
            let keys = std::slice::from_ref(key);
            // It was away a moment ago, when its team asked for a review. Only
            // a call since then takes long enough to probe it again.
            if rec.units == before
                && checked.contains_key(key)
                && health::require(&checked, self.permissions, keys.iter()).is_err()
            {
                pending.push(vec![key]);
                continue;
            }
            // The queue did not send it there for that reason. It comes back when that changes.
            if leaves_last
                && name != &rec.action
                && ledger.last.contains(&pool.resources[key].group)
            {
                pending.push(vec![key]);
                continue;
            }
            // The job comes back once a plan has a place or the computer has room.
            // Outside of a queue nobody would bring it back.
            if spare(action)
                && attempt.queue.is_some()
                && (plan_busy || self.crowded(action, &self.ledger(now())?))
            {
                pending.push(vec![key]);
                continue;
            }
            let handoff = (name != &rec.action).then(|| {
                json!({
                    "step":step, "initial_action":rec.action, "action":name, "writer":key,
                    "original_writer":pool.actions[&rec.action].writer,
                    "completed_readers":briefs.len(), "forwarded_readers":forwarded,
                    "input_sha256":rec.input_sha256,
                })
            });
            let (paid, until) = (rec.units, Instant::now() + attempt.patience(rec, key));
            // Without another agent to go to, the first look also writes down who is missing.
            // After that the ledger says when there is a place, and no provider is asked.
            let mut first = !flexible;
            loop {
                let (free, mut busy) = match std::mem::take(&mut first) {
                    true => (true, false),
                    false => self.place(keys)?,
                };
                if free {
                    attempt.take_turn(&rec.id)?;
                    let handoff = handoff.clone();
                    let how = Dispatch::Writer {
                        action: name,
                        handoff,
                    };
                    let input = (&request[..], &delivery);
                    let Some(mut replies) = self.dispatch(attempt, rec, how, keys, input)? else {
                        return Ok(None);
                    };
                    if let Some(reply) = replies.pop() {
                        return Ok(Some(reply));
                    }
                    busy = self.busy(keys)?;
                }
                if rec.units > paid
                    || Instant::now() >= until
                    || !busy
                    || attempt.checkpoint_requested()?
                {
                    break;
                }
                let moment = Duration::from_millis(100);
                match attempt.queue {
                    Some(queue) => queue.wait_for_agent(&rec.id, moment),
                    None => thread::sleep(moment),
                }
            }
            if rejected(rec, key) {
                had_rejection = true;
            } else {
                plan_busy |= self.plan(action) && self.busy(keys)?;
                // A preflight decline or quota pause might clear later.
                pending.push(vec![key]);
            }
        }
        if !review {
            return Ok(None);
        }
        // A partial join changes both the remaining cost and minimum
        // context. A rejected solo writer cannot revive its team on resume.
        if unread(rec) {
            had_rejection = true;
        } else if !complete {
            for key in teams {
                if rejected(rec, key) || !team_fits(rec, key) {
                    continue;
                }
                let mut team = vec![key.as_str()];
                team.extend(
                    missing
                        .iter()
                        .filter(|id| !rec.replies.contains_key(&reader_id(id)))
                        .map(String::as_str),
                );
                pending.push(team);
            }
        }
        let rejected_all = had_rejection && pending.is_empty() && unaffordable.is_none();
        let pending_min = pending
            .iter()
            .map(|keys| keys.iter().map(|key| cost(key)).sum::<u64>())
            .min();
        let counted = rec.counted();
        pending.retain(|keys| counted + keys.iter().map(|key| cost(key)).sum::<u64>() <= budget);
        let required = if pending.is_empty() {
            pending_min
                .or(unaffordable.filter(|_| had_rejection))
                .unwrap_or(cheapest)
        } else {
            cheapest
        };
        // Re-read after this attempt's charges. A failed dispatch still
        // consumes its account's cumulative limit and any one-time grant.
        let ledger = self.books()?;
        let mut idle = ledger.clone();
        idle.pending.clear();
        let at = now();
        let (mut later, mut busy) = (false, false);
        let mut waiting_for = Vec::new();
        // When each of them comes back, as far as its limits tell.
        let mut back = Vec::new();
        for keys in &pending {
            let recovers = ledger.can_recover(pool, keys, at)?;
            later |= recovers;
            let keys: Vec<_> = keys.iter().map(|&key| key.to_owned()).collect();
            let occupied = ledger.clone().stage_at(pool, &keys, at).is_err()
                && idle.clone().stage_at(pool, &keys, at).is_ok();
            busy |= occupied;
            if recovers || occupied {
                let ends = keys.iter().filter_map(|key| ledger.back_at(pool, key, at));
                // No clock tells when a call ends.
                back.push(ends.max().filter(|_| !occupied));
                waiting_for.push(keys);
            }
        }
        let mut detail = json!({"step":step});
        // A worker that is only busy is worth waiting for. One that is off, resting
        // or out of reach can stay so for days, so only the last attempt waits for
        // it. The others go on, and the next one may ask everybody again.
        let answered = rec.events.iter().any(|e| {
            e["detail"]["step"] == step
                && matches!(
                    e["event"].as_str(),
                    Some("edit_rejected" | "proposal_rejected")
                )
        });
        let more = answered && step < initial.attempts(self.mission) && !busy && !self.leads();
        if later && !more {
            // Whoever only broke off can be asked again in a while. That others may do it
            // too, and are used up for days, does not keep the job from that.
            let lost = lost_since(rec, step);
            let who = lost.iter().filter_map(|e| e["detail"]["worker"].as_str());
            let who: BTreeSet<_> = who.filter(|id| pool.resources.contains_key(*id)).collect();
            let before = rec.holds().count();
            // The last call that the budget pays for is not for one that broke off twice.
            let again = lost.first().and_then(|e| e["at"].as_u64()).filter(|_| {
                let units = who.iter().map(|id| cost(id)).min();
                let both = units.map(|units| counted + units + pending_min.unwrap_or(0));
                both.is_some_and(|both| before == 0 || both <= budget)
            });
            let again = again.map(|at| at + crate::rests::pause(before));
            if let Some(again) = again {
                let due = again <= at;
                if due || back.iter().all(|back| back.is_some_and(|at| at > again)) {
                    self.hold_for_worker(attempt, rec)?;
                    if due && attempt.queue.is_none() {
                        // Nobody would look after it a moment later.
                        rec.status = "running".into();
                        rec.event(dir, "worker_recovered", json!({}))?;
                        return self.ask(attempt, review, rec);
                    }
                    return Ok(None);
                }
                for id in who {
                    let one = vec![id.to_owned()];
                    if !waiting_for.contains(&one) {
                        waiting_for.push(one);
                    }
                }
            }
            rec.status = "paused".into();
            if !rec
                .events
                .last()
                .is_some_and(|e| e["event"] == "paused" && e["detail"]["reason"].is_null())
            {
                detail["completed_readers"] = json!(briefs.len());
                detail["waiting_for"] = json!(waiting_for);
                if let Some(until) = back.into_iter().flatten().chain(again).min() {
                    detail["until"] = json!(until);
                }
                let out = |key: &&String| sign_ins::ended(&ledger, pool, key).is_some();
                if waiting_for.iter().flatten().any(|key| out(&key)) {
                    detail["signed_out"] = json!(true);
                    detail["why"] = json!("an agent is signed out");
                }
                rec.event(dir, "paused", detail)?;
            }
            return Ok(None);
        }
        if !answered && lost_workers(rec, step) > 0 {
            self.hold_for_worker(attempt, rec)?;
            return Ok(None);
        }
        let failure = if more || rejected_all {
            "no_valid_edit"
        } else if counted + required > budget {
            detail["required"] = json!(required);
            "budget_exhausted"
        } else if pending.is_empty() {
            // The mission, context ceilings, checked hints and completed
            // reviews are immutable on resume. No reset can make them fit.
            detail["why"] = json!(
                "no agent left has room for the files, hints and reviews of this job. \
                 Name fewer files or allow an agent with a larger context_bytes, \
                 then start it as a new job"
            );
            "context_exhausted"
        } else {
            "capacity_exhausted"
        };
        if !more {
            rec.status = "failed".into();
        }
        rec.event(dir, failure, detail)?;
        Ok(None)
    }
}
