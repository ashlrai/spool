//! Local queue outcomes can break a routing tie. Only the engine supplies
//! candidates. An outcome cannot add a route, authorize a call or change cost.
pub(crate) mod recovery;

use crate::{
    engine::Engine,
    spec::{Map, Pool, digest, hash},
    store::{Ledger, Record, run_dir, save, tree_hash},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs::File, io::Read, path::Path};

const LIMIT: usize = 512;
const MAX_BYTES: u64 = 512 * 1024;
const MIN_TASKS: u64 = 2;
const FILE: &str = "outcomes.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    pool: String,
    live: bool,
    family: String,
    action: String,
    task: String,
    verified: bool,
    attempts: u8,
    units: u32,
}

impl Receipt {
    fn key(&self) -> (&str, bool, &str, &str, &str) {
        (
            &self.pool,
            self.live,
            &self.family,
            &self.action,
            &self.task,
        )
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    version: u8,
    rows: Vec<Receipt>,
    digest: String,
}

impl Snapshot {
    fn rows(state: &Path) -> Result<Vec<Receipt>> {
        let path = state.join(FILE);
        if !path.try_exists()? {
            return Ok(vec![]);
        }
        ensure!(path.symlink_metadata()?.is_file(), "invalid outcome file");
        let mut bytes = vec![];
        File::open(path)?
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 <= MAX_BYTES, "outcome history too large");
        let data: Self = serde_json::from_slice(&bytes)
            .map_err(|_| anyhow::anyhow!("invalid outcome history"))?;
        let mut seen = BTreeSet::new();
        ensure!(
            data.version == 1
                && data.rows.len() <= LIMIT
                && data.digest == hash(&data.rows)?
                && data.rows.iter().all(|r| {
                    (1..=8).contains(&r.attempts)
                        && r.units >= u32::from(r.attempts)
                        && [&r.pool, &r.family, &r.action, &r.task]
                            .iter()
                            .all(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
                        && seen.insert(r.key())
                }),
            "inconsistent outcome history"
        );
        Ok(data.rows)
    }

    fn insert(state: &Path, row: Receipt) -> Result<()> {
        // Independent of the capacity lock. Serialize concurrent completions,
        // keep the first result per task/action, and evict in completion order.
        let guard = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(state.join("outcomes.lock"))?;
        guard.lock()?;
        let mut rows = Self::rows(state)?;
        if rows.iter().any(|r| r.key() == row.key()) {
            return Ok(());
        }
        if rows.len() == LIMIT {
            rows.remove(0);
        }
        rows.push(row);
        save(
            &state.join(FILE),
            &Self {
                version: 1,
                digest: hash(&rows)?,
                rows,
            },
        )
    }
}

// Require a clean sequence of completed attempts. In particular, the initial
// action is not evidence for a substitute writer, and a quota stop is not a
// verifier rejection. Reconstruct each checked snapshot from the saved reply.
pub(crate) fn proof(pool: &Pool, engine: &Engine<'_>, rec: &Record) -> Option<u8> {
    u8::try_from(trace_proof(pool, engine, rec, false)?.len()).ok()
}

// Validate the entire trace, including attempts after an unsuccessful
// transfer. Single-action ranking never accepts a transfer at any step.
fn trace_proof<'a>(
    pool: &Pool,
    engine: &Engine<'_>,
    rec: &'a Record,
    allow_transfers: bool,
) -> Option<Vec<&'a str>> {
    fn take<'a>(events: &mut impl Iterator<Item = &'a Value>, name: &str) -> Option<&'a Value> {
        let e = events.next()?;
        (e["event"] == name).then_some(&e["detail"])
    }
    let initial = pool.actions.get(&rec.action)?;
    let last = rec.events.last()?;
    let attempts = u8::try_from(last["detail"]["step"].as_u64()?).ok()?;
    let verified = rec.status == "verified";
    let ceiling = initial.attempts(engine.mission);
    if attempts == 0
        || attempts > ceiling
        || (!verified && attempts != ceiling)
        || last["event"] != "check"
        || last["detail"]["changed"] != true
        || rec.units > u64::from(engine.mission.budget)
        || rec.replies.len() != usize::from(attempts) * (initial.readers.len() + 1)
        || rec
            .events
            .iter()
            .enumerate()
            .any(|(i, e)| e["seq"] != i || e["run"] != rec.id)
    {
        return None;
    }
    let mut events = rec
        .events
        .iter()
        .filter(|e| e["event"] != "probe")
        .peekable();
    let mut actions = Vec::with_capacity(usize::from(attempts));
    let plan = take(&mut events, "plan")?;
    let baseline = take(&mut events, "baseline")?;
    if plan["action"] != rec.action
        || plan["live"] != rec.live
        || plan["policy_sha256"] != rec.policy_sha256
        || plan["pool_sha256"] != rec.pool_sha256
        || plan["input_sha256"] != rec.input_sha256
        || baseline["passed"] != false
        || baseline["snapshot_sha256"] != hash(&engine.files).ok()?
    {
        return None;
    }
    let mut charged = 0;
    for step in 1..=attempts {
        let action = if allow_transfers && step > 1 && events.peek()?["event"] == "handoff" {
            let handoff = take(&mut events, "handoff")?;
            let id = handoff["action"].as_str()?;
            let other = pool.actions.get(id)?;
            if !initial.readers.is_empty()
                || !other.readers.is_empty()
                || other.writer == initial.writer
                || other.units(pool) > initial.units(pool)
                || step > other.attempts(engine.mission)
                || handoff["step"] != step
                || handoff["initial_action"] != rec.action
                || handoff["writer"] != other.writer
                || handoff["input_sha256"] != rec.input_sha256
                || handoff["completed_readers"] != 0
                || handoff["forwarded_readers"] != 0
            {
                return None;
            }
            actions.push(id);
            other
        } else {
            actions.push(&rec.action);
            initial
        };
        charged += action.units(pool);
        for (role, workers) in [
            ("reader", action.readers.as_slice()),
            ("writer", std::slice::from_ref(&action.writer)),
        ] {
            if workers.is_empty() {
                continue;
            }
            let dispatch = take(&mut events, "dispatch")?;
            // An operator's note helped this agent. Its result says nothing
            // about how the route does with the frozen mission alone.
            if !dispatch["notes"].is_null() {
                return None;
            }
            let cost: u64 = workers
                .iter()
                .map(|k| u64::from(pool.resources[k].units))
                .sum();
            if dispatch["role"] != role
                || dispatch["step"] != step
                || dispatch["workers"] != json!(workers)
                || dispatch["units"] != cost
            {
                return None;
            }
            for worker in workers {
                let event = take(&mut events, "reply")?;
                let reply = rec.replies.get(&format!("{step}-{role}-{worker}"))?;
                if event["role"] != role
                    || event["step"] != step
                    || event["worker"] != *worker
                    || event["reply_sha256"] != hash(reply).ok()?
                    || (role == "reader" && !reply.edits.is_empty())
                {
                    return None;
                }
            }
            let joined = take(&mut events, "joined")?;
            if joined["role"] != role || joined["step"] != step {
                return None;
            }
        }
        let edits = &rec
            .replies
            .get(&format!("{step}-writer-{}", action.writer))?
            .edits;
        if edits.is_empty() || edits.keys().any(|k| !engine.mission.writable.contains(k)) {
            return None;
        }
        let mut files = engine.files.clone();
        files.extend(edits.clone());
        let check = take(&mut events, "check")?;
        let passed = verified && step == attempts;
        let sha = hash(&files).ok()?;
        if check["step"] != step
            || check["changed"] != (files != engine.files)
            || check["passed"] != passed
            || check["snapshot_sha256"] != sha
            || (passed && rec.candidate_sha256.as_ref() != Some(&sha))
        {
            return None;
        }
    }
    (events.next().is_none() && charged == rec.units).then_some(actions)
}

/// True when this task qualifies as evidence, even if recorded previously.
pub fn record(state: &Path, pool: &Pool, engine: &Engine<'_>, rec: &Record) -> Result<bool> {
    if rec.batch_sha256.is_none()
        || !matches!(rec.status.as_str(), "verified" | "failed")
        || rec.live != engine.permissions.live
        || rec.pool_sha256 != hash(pool)?
        || rec.input_sha256 != engine.input_hash()?
        || rec.candidate_sha256.is_some() != (rec.status == "verified")
        || Ledger::load(state)?.pending.contains_key(&rec.id)
    {
        return Ok(false);
    }
    let Some(attempts) = proof(pool, engine, rec) else {
        return Ok(false);
    };
    if let Some(expected) = &rec.candidate_sha256 {
        let dir = run_dir(state, &rec.id)?;
        ensure!(
            tree_hash(&dir.join("candidate"))? == *expected,
            "verified candidate has changed"
        );
    }
    // Moving a checkout, renaming a run or relocating verifier inputs must
    // not turn a repeat into a second vote. Keep only local digests.
    let mut checks: Vec<_> = engine.verifier.values().collect();
    checks.sort_unstable();
    Snapshot::insert(
        state,
        Receipt {
            pool: rec.pool_sha256.clone(),
            live: rec.live,
            family: digest(engine.mission.family.as_bytes()),
            action: digest(rec.action.as_bytes()),
            task: hash(&(&engine.mission.goal, &engine.files, checks))?,
            verified: rec.status == "verified",
            attempts,
            units: u32::try_from(rec.units)?,
        },
    )?;
    Ok(true)
}

pub struct History {
    pool: String,
    live: bool,
    actions: Map<String>,
    rows: Vec<Receipt>,
}

pub struct Ranking {
    pub preferred: String,
    pub digest: String,
    pub evidence: Value,
}

#[derive(Default, Serialize)]
struct Counts {
    tasks: u64,
    verified: u64,
    attempts: u64,
    units: u64,
}

impl History {
    pub fn load(state: &Path, pool: &Pool, live: bool) -> Result<Self> {
        let pool_hash = hash(pool)?;
        let rows = Snapshot::rows(state)?
            .into_iter()
            .filter(|r| r.pool == pool_hash && r.live == live)
            .collect();
        let actions = pool
            .actions
            .keys()
            .map(|id| (id.clone(), digest(id.as_bytes())))
            .collect();
        Ok(Self {
            pool: pool_hash,
            live,
            actions,
            rows,
        })
    }

    pub fn ranking(&self, family: &str, eligible: &[String]) -> Result<Option<Ranking>> {
        let family = digest(family.as_bytes());
        let mut names = Map::new();
        for id in eligible {
            let Some(key) = self.actions.get(id) else {
                return Ok(None);
            };
            names.insert(key.clone(), id);
        }
        if names.len() < 2 {
            return Ok(None);
        }
        let mut counts = Map::<Counts>::new();
        let mut rows = vec![];
        for row in &self.rows {
            if row.family != family {
                continue;
            }
            let Some(id) = names.get(&row.action) else {
                continue;
            };
            let c = counts.entry((*id).clone()).or_default();
            c.tasks += 1;
            c.verified += u64::from(row.verified);
            c.attempts += u64::from(row.attempts);
            c.units += u64::from(row.units);
            rows.push(row);
        }
        // Do not suppress a cold route. Compare rates exactly and abstain
        // on ties. Cost remains a separate, deterministic scheduler policy.
        if counts.len() != names.len() || counts.values().any(|c| c.tasks < MIN_TASKS) {
            return Ok(None);
        }
        let (id, best) = counts
            .iter()
            .max_by(|(_, a), (_, b)| (a.verified * b.tasks).cmp(&(b.verified * a.tasks)))
            .unwrap();
        if counts
            .iter()
            .any(|(other, c)| other != id && c.verified * best.tasks == best.verified * c.tasks)
        {
            return Ok(None);
        }
        rows.sort_unstable_by(|a, b| a.key().cmp(&b.key()));
        Ok(Some(Ranking {
            preferred: id.clone(),
            digest: hash(&("queue-outcomes-v1", &self.pool, self.live, &family, rows))?,
            evidence: json!({"minimum_tasks":MIN_TASKS,"actions":counts}),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Permissions,
        spec::Mission,
        store::{Reservation, change},
        transport::PYTHON,
    };
    use std::fs;

    const FAMILY: &str = "PRIVATE_FAMILY";
    const GOOD: &str = "PRIVATE_TEAM";
    const BAD: &str = "PRIVATE_SOLO";

    fn fixtures() -> Result<(Pool, Mission)> {
        let worker = |edits: Value| {
            let reply = json!({"brief":"PRIVATE_REPLY", "edits":edits});
            json!({"group":"g","units":1,"context_bytes":8192,
                   "command":[PYTHON,"-I","-S","-c",
                       "import sys; sys.stdin.buffer.read(); sys.stdout.write(sys.argv[1])",
                       reply.to_string()]})
        };
        let pool: Pool = serde_json::from_value(json!({
            "version":1,"default":BAD,
            "groups":{"g":{"slots":1,"billing":"local","limit":100}},
            "resources":{"reader":worker(json!({})), "good":worker(json!({"code":"fixed\n"})),
                         "bad":worker(json!({"code":"PRIVATE_BAD_EDIT\n"}))},
            "actions":{(GOOD):{"readers":["reader"],"writer":"good"},
                       (BAD):{"writer":"bad"},"cold":{"writer":"good"}}
        }))?;
        pool.validate()?;
        let mission: Mission = serde_json::from_value(json!({
            "version":1,"root":".","family":FAMILY,"goal":"PRIVATE_GOAL",
            "files":["code"],"writable":["code"],
            "verify":[PYTHON,"-I","-S","-c",
                "import pathlib,sys; sys.exit(pathlib.Path('code').read_bytes() != b'fixed\\n')"],
            "budget":4,"timeout_ms":3000,"attempts":2
        }))?;
        Ok((pool, mission))
    }

    #[test]
    fn checked_queue_outcomes_are_scoped_deduplicated_and_content_free() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let state = temp.path();
        let (mut pool, mut mission) = fixtures()?;
        let eligible = [BAD.to_owned(), GOOD.to_owned()];
        let permissions = Permissions::default();
        for (index, source) in ["PRIVATE_ONE", "PRIVATE_ONE", "PRIVATE_TWO"]
            .iter()
            .enumerate()
        {
            let path = state.join(format!("PRIVATE_VERIFIER_{index}"));
            fs::write(&path, "PRIVATE_FIXTURE")?;
            mission.verify_files = vec![path];
            let engine = Engine {
                pool: &pool,
                state,
                permissions: &permissions,
                mission: &mission,
                files: Map::from([("code".into(), source.to_string())]),
                verifier: mission.verifier(state)?,
            };
            for name in &eligible {
                let id = format!("PRIVATE_RUN_{index}_{name}");
                let choice = engine.choose(Some(name), None, false)?;
                let rec = engine.execute_bound(&id, Some(choice), Some(&digest(id.as_bytes())))?;
                assert_eq!(rec.status, if name == GOOD { "verified" } else { "failed" });
                assert!(record(state, &pool, &engine, &rec)?);
                assert!(record(state, &pool, &engine, &rec)?);
            }
            let h = History::load(state, &pool, false)?;
            if index < 2 {
                assert!(h.ranking(FAMILY, &eligible)?.is_none());
            }
        }
        let history = History::load(state, &pool, false)?;
        let rank = history.ranking(FAMILY, &eligible)?.unwrap();
        assert_eq!(rank.preferred, GOOD);
        assert_eq!(
            rank.evidence,
            json!({"minimum_tasks":2,"actions":{
                (GOOD):{"tasks":2,"verified":2,"attempts":2,"units":4},
                (BAD):{"tasks":2,"verified":0,"attempts":4,"units":4}
            }})
        );
        let mut reversed = eligible.to_vec();
        reversed.reverse();
        assert_eq!(
            rank.digest,
            history.ranking(FAMILY, &reversed)?.unwrap().digest
        );
        reversed.push("cold".to_string());
        assert!(history.ranking(FAMILY, &reversed)?.is_none());
        assert!(history.ranking("other", &eligible)?.is_none());
        assert!(history.ranking(FAMILY, &eligible[..1])?.is_none());
        assert!(
            History::load(state, &pool, true)?
                .ranking(FAMILY, &eligible)?
                .is_none()
        );
        pool.default = GOOD.into();
        assert!(
            History::load(state, &pool, false)?
                .ranking(FAMILY, &eligible)?
                .is_none()
        );
        assert_eq!(Snapshot::rows(state)?.len(), 4);
        assert!(!fs::read_to_string(state.join(FILE))?.contains("PRIVATE_"));
        Ok(())
    }

    #[test]
    fn ambiguous_or_incomplete_checks_cannot_become_votes() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let state = temp.path();
        let (mut pool, mission) = fixtures()?;
        pool.default = GOOD.into();
        let permissions = Permissions {
            all_in: true,
            ..Default::default()
        };
        let engine = Engine {
            pool: &pool,
            state,
            permissions: &permissions,
            mission: &mission,
            files: Map::from([("code".into(), "PRIVATE_ONE".into())]),
            verifier: Map::new(),
        };
        let choice = engine.choose(None, None, false)?;
        let rec = engine.execute_bound("proof", Some(choice), Some(&digest(b"queue")))?;
        assert_eq!(rec.status, "verified");
        assert_eq!(proof(&pool, &engine, &rec), Some(1));
        for mutation in [
            "standalone",
            "passed",
            "wrong_sha",
            "handoff",
            "unjoined",
            "edited",
            "extra_charge",
            "paused",
        ] {
            let mut bad: Record = serde_json::from_value(json!(rec))?;
            match mutation {
                "standalone" => bad.batch_sha256 = None,
                "passed" => bad.events[1]["detail"]["passed"] = json!(true),
                "wrong_sha" => {
                    bad.events.last_mut().unwrap()["detail"]["snapshot_sha256"] = json!("other")
                }
                "handoff" => bad.events[2]["event"] = json!("handoff"),
                "unjoined" => bad.events[4]["event"] = json!("unknown"),
                "edited" => bad.replies.values_mut().next().unwrap().brief.clear(),
                "extra_charge" => bad.units += 1,
                "paused" => bad.status = "paused".into(),
                _ => unreachable!(),
            }
            assert!(!record(state, &pool, &engine, &bad)?);
            assert!(!state.join(FILE).exists(), "{mutation}");
        }
        change(state, |l| {
            l.pending.insert(
                rec.id.clone(),
                Reservation {
                    groups: vec!["g".into()],
                    step: 1,
                    role: "writer".into(),
                    total_units: rec.units,
                },
            );
            Ok(())
        })?;
        assert!(!record(state, &pool, &engine, &rec)?);
        assert!(!state.join(FILE).exists());
        change(state, |l| {
            l.pending.clear();
            Ok(())
        })?;
        fs::write(run_dir(state, &rec.id)?.join("candidate/code"), "drift")?;
        assert!(record(state, &pool, &engine, &rec).is_err());
        assert!(!state.join(FILE).exists());
        Ok(())
    }

    fn receipt(pool: &str, action: &str, n: usize, verified: bool) -> Receipt {
        Receipt {
            pool: pool.to_owned(),
            live: false,
            family: digest(FAMILY.as_bytes()),
            action: digest(action.as_bytes()),
            task: digest(n.to_string().as_bytes()),
            verified,
            attempts: 1,
            units: 1,
        }
    }

    #[test]
    fn concurrent_results_tie_by_rate_until_there_is_a_unique_winner() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let state = temp.path();
        let (pool, _) = fixtures()?;
        let key = hash(&pool)?;
        let eligible = [GOOD.into(), BAD.into()];
        // Two of four and one of two give the exact same rate.
        std::thread::scope(|scope| {
            for (action, n) in [(GOOD, 4), (BAD, 2)] {
                for i in 0..n {
                    let row = receipt(&key, action, i, i % 2 == 0);
                    scope.spawn(move || Snapshot::insert(state, row).unwrap());
                }
            }
        });
        assert_eq!(Snapshot::rows(state)?.len(), 6);
        let history = History::load(state, &pool, false)?;
        assert!(history.ranking(FAMILY, &eligible)?.is_none());
        // A rerun of the same item must not change the first vote.
        Snapshot::insert(state, receipt(&key, GOOD, 1, true))?;
        assert!(
            History::load(state, &pool, false)?
                .ranking(FAMILY, &eligible)?
                .is_none()
        );
        Snapshot::insert(state, receipt(&key, BAD, 2, true))?;
        let ranked = History::load(state, &pool, false)?
            .ranking(FAMILY, &eligible)?
            .unwrap();
        assert_eq!(ranked.preferred, BAD);
        Ok(())
    }

    #[test]
    fn only_the_latest_distinct_results_fit_and_corruption_cannot_vote() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let state = temp.path();
        let path = state.join(FILE);
        let key = digest(b"pool");
        let rows: Vec<_> = (0..LIMIT).map(|n| receipt(&key, GOOD, n, true)).collect();
        save(
            &path,
            &Snapshot {
                version: 1,
                digest: hash(&rows)?,
                rows,
            },
        )?;
        Snapshot::insert(state, receipt(&key, BAD, LIMIT, false))?;
        let mut rows = Snapshot::rows(state)?;
        assert_eq!(rows.len(), LIMIT);
        assert_eq!(rows[0].task, receipt(&key, GOOD, 1, true).task);
        assert_eq!(rows.last().unwrap().action, digest(BAD.as_bytes()));
        let digest = hash(&rows)?;
        rows[0].verified = false;
        save(
            &path,
            &Snapshot {
                version: 1,
                digest,
                rows,
            },
        )?;
        assert!(Snapshot::rows(state).is_err());
        assert!(Snapshot::insert(state, receipt(&key, GOOD, LIMIT + 1, true)).is_err());
        fs::write(&path, vec![b' '; MAX_BYTES as usize + 1])?;
        assert!(Snapshot::rows(state).is_err());
        Ok(())
    }
}
