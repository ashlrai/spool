//! Optional read-only estimates. Never feed forecasts into authorization or
//! placement. The queue has already checked eligibility for learned receipts.
mod standby;
use super::*;
use crate::{
    cost,
    engine::{Choice, Engine},
    holdings, leftover, outcomes,
};
use std::collections::{BTreeMap, BTreeSet};

const LOOKBACK: usize = 128;
/// Finished jobs to examine while collecting up to LOOKBACK of one family.
const EXAMINE: usize = 1024;
const MIN_VERIFIED: usize = 3;

// Deserialize only metadata. No prior worker replies, source, hints, or
// verifier paths are needed to estimate wall time from the saved events.
#[derive(Deserialize)]
struct Family {
    family: String,
}

#[derive(Deserialize)]
struct Timing {
    id: String,
    action: String,
    input_sha256: String,
    pool_sha256: String,
    batch_sha256: String,
    live: bool,
    status: String,
    units: u64,
    events: Vec<Event>,
}

#[derive(Deserialize)]
struct Event {
    seq: usize,
    run: String,
    at: u64,
    event: String,
    detail: Detail,
}

#[derive(Deserialize)]
struct Detail {
    all_in: Option<bool>,
    passed: Option<bool>,
}

fn inside(root: &std::path::Path, path: &std::path::Path) -> bool {
    if root.is_symlink() {
        return false;
    }
    let Ok(rest) = path.strip_prefix(root) else {
        return false;
    };
    let mut current = root.to_path_buf();
    for part in rest.components() {
        if !matches!(part, std::path::Component::Normal(_)) {
            return false;
        }
        current.push(part.as_os_str());
        if current.is_symlink() {
            return false;
        }
    }
    let Ok(meta) = std::fs::symlink_metadata(&current) else {
        return false;
    };
    #[cfg(unix)]
    let shared = std::os::unix::fs::MetadataExt::nlink(&meta) > 1;
    #[cfg(not(unix))]
    let shared = false;
    meta.file_type().is_file() && !shared
}

impl Timing {
    fn comparable(&self, engine: &Engine<'_>) -> bool {
        // Only a plan states its permissions. A lost plan is damage, not a mismatch.
        let first = self.events.first().filter(|e| e.event == "plan");
        self.live == engine.permissions.live
            && first.is_none_or(|e| e.detail.all_in.unwrap_or(false) == engine.permissions.all_in)
    }

    fn times(&self, entry: &Entry, engine: &Engine<'_>, checked: bool) -> Option<(u64, u64)> {
        let expected = match entry.status {
            Status::Verified => "verified",
            Status::Failed => "failed",
            _ => return None,
        };
        let first = self.events.first()?;
        let last = self.events.last()?;
        let verified = entry.status == Status::Verified;
        if self.id != entry.run
            || &self.batch_sha256 != entry.binding.as_ref()?
            || self.input_sha256 != entry.identity.input_sha256
            || self.pool_sha256 != entry.identity.pool_sha256
            || &self.action != entry.action.as_ref()?
            || self.units != entry.units
            || !self.comparable(engine)
            || self.status != expected
            || first.event != "plan"
            || (checked && (last.event != "check" || last.detail.passed != Some(verified)))
            // A run cannot start before its job was submitted.
            || entry.submitted_ns / 1_000_000_000 > first.at as _
            || last.at > entry.updated_at
            || self
                .events
                .iter()
                .enumerate()
                .any(|(n, e)| e.seq != n || e.run != self.id)
            || !self.events.is_sorted_by_key(|e| e.at)
        {
            return None;
        }
        Some((first.at, last.at))
    }

    fn ended_before_check(&self, entry: &Entry, engine: &Engine<'_>) -> bool {
        !self.events.iter().any(|e| e.event == "check")
            && self.times(entry, engine, false).is_some()
    }

    fn duration(&self, entry: &Entry, engine: &Engine<'_>) -> Option<u64> {
        let (first, last) = self.times(entry, engine, true)?;
        // Timestamps have one-second precision. Round up, including for
        // completions that land in the same second as the initial plan.
        (last - first).checked_add(1)
    }
}

#[derive(Default)]
struct Samples {
    // Whether each input has already supplied its newest verified duration.
    inputs: Map<bool>,
    verified: Vec<u64>,
}

impl Samples {
    fn report(mut self, at: u64, reset: Option<u64>) -> Value {
        self.verified.sort_unstable();
        let n = self.verified.len();
        let p90 = (n >= MIN_VERIFIED).then(|| self.verified[(9 * n).div_ceil(10) - 1]);
        let left = reset.map(|r| r.saturating_sub(at));
        let fits = p90.zip(left).map(|(duration, left)| duration < left);
        json!({"tasks":self.inputs.len(), "verified":n, "verified_p90_seconds":p90,
               "next_reset":reset, "seconds_left":left, "fits_before_reset":fits})
    }
}

/// What each plan is likely to leave when it starts over, at the pace `spool usage`
/// goes by, and how many jobs of the usual size fit in that. A plan is the longest
/// limit of an account. What the readings or the jobs do not tell is null.
fn plans(engine: &Engine<'_>, ledger: &Ledger, at: u64) -> Value {
    let pool = engine.pool;
    let mut usage = json!({"as_of":at, "windows":ledger.balances(pool, at)});
    leftover::add_report(pool, engine.state, &mut usage);
    let levels = leftover::load(engine.state);
    let mut history = outcomes::History::default();
    // Without it the usual size is not known.
    let _ = history.refresh(engine.state);
    // Accounts with a limit in common are one plan, and the jobs of all of them count.
    let mut workers: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (id, group) in &pool.groups {
        let limits = group.windows.iter().rev().map(String::as_str);
        let longest = limits.max_by_key(|id| holdings::length(pool, id));
        if group.billing == "subscription"
            && let Some(window) = longest
        {
            let members = pool.resources.iter().filter(|(_, r)| r.group == *id);
            let members = members.map(|(name, _)| name.as_str());
            workers.entry(window).or_default().extend(members);
        }
    }
    let rows = workers.into_iter().map(|(window, ids)| {
        let (jobs, since) = history.of(&ids, at);
        let times: Vec<_> = jobs.iter().map(|job| (job.at, job.ms)).collect();
        let size = levels.get(window).and_then(|levels| {
            let (bps, seen) = leftover::took(levels, holdings::length(pool, window), since, &times);
            (seen >= cost::ENOUGH && bps > 0.0).then_some(bps / seen)
        });
        let row = &usage["windows"][window];
        let left = row["forecast"]["left_bps"].as_u64();
        let fit = left
            .zip(size)
            .map(|(left, size)| (left as f64 / size) as u64);
        let plan = json!({"left_bps":left, "sure":row["forecast"]["sure"].as_bool(),
            "reset_at":row["reset_at"], "bps_per_job":size.map(|size| size.round() as u64),
            "jobs_left":fit});
        (window.to_owned(), plan)
    });
    Value::Object(rows.collect())
}

pub(crate) fn forecast(
    engine: &Engine<'_>,
    choice: &Choice,
    ledger: &Ledger,
    at: u64,
) -> Result<Value> {
    let queue = Queue::new(engine.state);
    let pool_hash = hash(engine.pool)?;
    let mut samples: Map<Samples> = engine
        .pool
        .actions
        .keys()
        .filter(|id| !choice.excluded.contains_key(*id))
        .map(|id| (id.clone(), Samples::default()))
        .collect();
    let (mut entries, unreadable) = queue.entries()?;
    entries.retain(|e| {
        e.evidence_recorded
            && matches!(
                e.status,
                Status::Verified | Status::Failed | Status::Unanswered
            )
            && e.identity.pool_sha256 == pool_hash
            && e.handoffs == 0
            && e.action.as_ref().is_some_and(|id| samples.contains_key(id))
    });
    entries.sort_unstable_by_key(|e| std::cmp::Reverse((e.updated_at, e.submitted_ns)));
    let mut damaged = Vec::new();
    // Inputs whose family has already been read from mission.json.
    let mut families: BTreeMap<&str, bool> = BTreeMap::new();
    // A job counts toward the lookback once its family is known to match,
    // before the repeat, pending and damage skips below, just as the fixed
    // window counted every job it reached. A burst of another family then
    // cannot hide the newest jobs of this one, however recently they ran.
    let mut selected = 0;
    for e in entries.iter().take(EXAMINE) {
        if selected == LOOKBACK {
            break;
        }
        let input = &e.identity.input_sha256;
        let family_match = families.get(input.as_str()).copied();
        if family_match == Some(false) {
            continue;
        }
        if family_match.is_none() {
            let mission = queue.path(&e.id).join("mission.json");
            if !inside(queue.state, &mission) {
                damaged.push(e.id.as_str());
                continue;
            }
            let Ok(family) = read::<Family>(&mission) else {
                damaged.push(e.id.as_str());
                continue;
            };
            let matched = family.family == engine.mission.family;
            families.insert(input.as_str(), matched);
            if !matched {
                continue;
            }
        }
        selected += 1;
        let Some(group) = e.action.as_ref().and_then(|id| samples.get_mut(id)) else {
            continue;
        };
        // An older repeat adds nothing once its input is timed, nor does an
        // older failure once its input is counted. Do not read their files.
        if group
            .inputs
            .get(input)
            .is_some_and(|timed| *timed || e.status != Status::Verified)
        {
            continue;
        }
        if ledger.pending.contains_key(&e.run) {
            continue;
        }
        let path = run_dir(queue.state, &e.run)?.join("record.json");
        if !inside(queue.state, &path) {
            damaged.push(e.id.as_str());
            continue;
        }
        let Ok(record) = read::<Timing>(&path) else {
            damaged.push(e.id.as_str());
            continue;
        };
        let Some(seconds) = record.duration(e, engine) else {
            // A failed run may end before its check, which is not damage.
            // Any other contradictory run under these permissions is damage
            // and must be reported instead of hiding the lost sample.
            if e.status == Status::Failed && record.ended_before_check(e, engine) {
                group.inputs.entry(record.input_sha256).or_default();
            } else if (e.status != Status::Unanswered
                || record.events.iter().any(|l| l.event == "check"))
                && record.comparable(engine)
            {
                damaged.push(e.id.as_str());
            }
            continue;
        };
        // Count failed inputs too, but never use their duration as
        // evidence of how quickly a repair can finish successfully.
        // A later failure must not hide an earlier verified duration.
        let timed = group.inputs.entry(record.input_sha256).or_default();
        if e.status == Status::Verified && !std::mem::replace(timed, true) {
            group.verified.push(seconds);
        }
    }
    let actions: Map<_> = samples
        .into_iter()
        .map(|(name, rows)| {
            let reset = engine.deadline(&engine.pool.actions[&name], ledger, at);
            (name, rows.report(at, reset))
        })
        .collect();
    let mut result = json!({"as_of":at, "minimum_verified":MIN_VERIFIED, "lookback":LOOKBACK,
              "unreadable":unreadable.len() + damaged.len(), "actions":actions,
              "plans":plans(engine, ledger, at)});
    if !damaged.is_empty() || !unreadable.is_empty() {
        let mut next = String::new();
        if !damaged.is_empty() {
            // A few names are enough to start on. `unreadable` counts them all.
            let more = damaged.len().saturating_sub(3);
            let mut named = damaged[..damaged.len() - more].join(", ");
            if more > 0 {
                named.push_str(&format!(" and {more} more"));
            }
            next.push_str(&format!(
                "No usable times for saved jobs: {named}. Inspect each with spool queue status ID. "
            ));
        }
        if !unreadable.is_empty() {
            next.push_str(
                "Some saved queue entries could not be read. Inspect with spool queue status --all. ",
            );
        }
        next.push_str("The forecast leaves them out. New verified repairs will replace them.");
        result["next"] = json!(next);
    }
    if engine.permissions.all_in {
        result["handoff"] = standby::project(engine, choice, ledger, at)?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_rank_only_after_warmup_and_strictly_before_deadline() {
        let stats = |n: u64, end| {
            Samples {
                verified: (1..=n).rev().collect(),
                inputs: (1..=n).map(|i| (i.to_string(), true)).collect(),
            }
            .report(100, end)
        };
        assert!(stats(2, Some(400))["verified_p90_seconds"].is_null());
        assert!(stats(3, None)["fits_before_reset"].is_null());
        assert_eq!(stats(10, Some(109))["verified_p90_seconds"], 9);
        assert_eq!(stats(10, Some(109))["fits_before_reset"], false);
        assert_eq!(stats(11, Some(111))["fits_before_reset"], true);
        assert_eq!(stats(11, Some(95))["seconds_left"], 0);
    }
}
