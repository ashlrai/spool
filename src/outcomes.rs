//! What agents needed lately decides which of them gets the next job. Only the
//! engine supplies candidates. An outcome cannot add a route or authorize a call.
pub(crate) mod recovery;

use crate::{
    engine::Engine,
    spec::{Map, Pool, digest, hash},
    store::{Ledger, Record, run_dir, save, tree_hash},
    trace::{long, many},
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
            if helped(dispatch) {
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

/// An operator's note or comment helped this agent. Its result says nothing
/// about how the route does with the frozen mission alone.
fn helped(dispatch: &Value) -> bool {
    !dispatch["notes"].is_null() || !dispatch["earlier_patch"].is_null()
}

/// Tries older than a day say little about how an agent does now. Leaving them
/// out also gives one that kept failing another chance without anybody asking.
const DAY: u64 = 86_400;
const RECENT: usize = 20;

/// One request to one action, from its first dispatch to its check or stop.
struct Try {
    family: String,
    action: String,
    at: u64,
    ms: u64,
    passed: bool,
}

// Count the time a job lost, not only what it got: a stopped or unusable
// answer and a failed check took theirs too. A quota pause, a declined call
// and one whose end is unknown say nothing about the agent. Neither does a
// call that the operator helped, or one that the first check helped.
fn tries(rec: &Record) -> Vec<Try> {
    let mut done = Vec::new();
    let mut action = rec.action.clone();
    // The open try, whether a note helped it and whether it stopped.
    let mut open: Option<(Try, bool, bool)> = None;
    for e in &rec.events {
        let d = &e["detail"];
        match e["event"].as_str().unwrap_or("") {
            "handoff" => action = d["action"].as_str().unwrap_or(&action).into(),
            "dispatch" => {
                let (_, noted, _) = open.get_or_insert_with(|| {
                    let family = d["family"].as_str().unwrap_or("").into();
                    let action = action.clone();
                    (
                        Try {
                            family,
                            action,
                            at: 0,
                            ms: 0,
                            passed: false,
                        },
                        false,
                        false,
                    )
                });
                *noted |= helped(d);
            }
            "worker_stopped" | "proposal_rejected" | "edit_rejected" => {
                if let Some((_, _, stopped)) = &mut open {
                    *stopped = true;
                }
            }
            "quota_paused" | "dispatch_declined" | "unknown" => open = None,
            kind @ ("joined" | "check") => {
                if let Some((mut t, noted, stopped)) = open.take() {
                    t.ms = t.ms.saturating_add(d["elapsed_ms"].as_u64().unwrap_or(0));
                    if kind == "joined" && !stopped {
                        open = Some((t, noted, stopped));
                    // More than a day is a damaged number or too old to count.
                    } else if !noted && t.ms <= DAY * 1000 {
                        t.at = e["at"].as_u64().unwrap_or(0);
                        t.passed = d["passed"] == true;
                        done.push(t);
                    }
                }
                if kind == "check" {
                    break;
                }
            }
            _ => {}
        }
    }
    done
}

/// What each action needed lately, from the queue's runs with this pool and
/// live mode. Only runs that changed are read again.
#[derive(Default)]
pub(crate) struct History {
    runs: Map<Vec<Try>>,
    seen: u64,
}

pub(crate) struct Costs {
    /// Milliseconds an action needs for each checked result, its failures
    /// included. One without a recent try counts as quick as the best, so
    /// that it gets a chance.
    pub(crate) ms: Map<u64>,
    pub(crate) evidence: Value,
}

impl Costs {
    /// Whether an action lately had a checked result of this kind.
    pub(crate) fn delivers(&self, action: &str) -> bool {
        self.evidence["actions"][action]["verified"].as_u64() > Some(0)
    }

    /// What was measured, for a person.
    pub(crate) fn told(&self, action: &str) -> String {
        let row = &self.evidence["actions"][action];
        let count = |key: &str| row[key].as_u64().unwrap_or(0);
        let tries = count("tries");
        let Some(ms) = count("ms").checked_div(tries) else {
            return "no recent call".into();
        };
        let calls = many(tries, "recent call");
        format!(
            "{} of {calls} passed, about {} each",
            count("verified"),
            long(ms)
        )
    }
}

impl History {
    /// As if each action had passed so many tries that took this long.
    pub(crate) fn passed<'a>(
        family: &str,
        at: u64,
        actions: impl IntoIterator<Item = (&'a str, u64, u8)>,
    ) -> Self {
        let runs = actions.into_iter().map(|(action, ms, count)| {
            let one = |_| Try {
                family: family.into(),
                action: action.into(),
                at,
                ms,
                passed: true,
            };
            (action.to_owned(), (0..count).map(one).collect())
        });
        Self {
            runs: runs.collect(),
            seen: at,
        }
    }

    pub(crate) fn refresh(&mut self, state: &Path, pool: &str, live: bool, at: u64) -> Result<()> {
        // A run can change again within the second it was read in.
        let since = self.seen.saturating_sub(1).max(at.saturating_sub(DAY));
        let most = crate::activity::MAX_RUNS;
        let (runs, _, _) = crate::activity::scan(state, since, most, |_, rec, _| {
            let ours = rec.pool_sha256 == pool && rec.live == live && rec.batch_sha256.is_some();
            let found = if ours { tries(&rec) } else { vec![] };
            (rec.id, found)
        })?;
        self.runs.extend(runs);
        self.runs
            .retain(|_, tries| tries.iter().any(|t| t.at.saturating_add(DAY) > at));
        self.seen = at;
        Ok(())
    }

    // The latest tries of each action, in the order they ended.
    fn recent(&self, family: &str, at: u64) -> Map<Vec<&Try>> {
        let mut rows = Map::<Vec<(&String, &Try)>>::new();
        for (run, tries) in &self.runs {
            for t in tries {
                if t.family == family && t.at.saturating_add(DAY) > at {
                    rows.entry(t.action.clone()).or_default().push((run, t));
                }
            }
        }
        rows.into_iter()
            .map(|(id, mut v)| {
                v.sort_by_key(|(run, t)| (t.at, *run));
                let old = v.len().saturating_sub(RECENT);
                (id, v.into_iter().skip(old).map(|(_, t)| t).collect())
            })
            .collect()
    }

    /// How long one try of this action usually takes. None without a recent one.
    pub(crate) fn usual(&self, family: &str, action: &str, at: u64) -> Option<u64> {
        let tries = self.recent(family, at).remove(action)?;
        Some(tries.iter().map(|t| t.ms).sum::<u64>() / tries.len() as u64)
    }

    /// None until some action delivered a checked result of this kind lately.
    pub(crate) fn costs(&self, pool: &Pool, family: &str, at: u64) -> Option<Costs> {
        let stats: Vec<_> = self
            .recent(family, at)
            .into_iter()
            // A damaged run can name anything. Only the pool's actions count.
            .filter(|(id, _)| pool.actions.contains_key(id))
            .map(|(id, v)| {
                let ms: u64 = v.iter().map(|t| t.ms).sum();
                let passed = v.iter().filter(|t| t.passed).count() as u64;
                (id, v.len() as u64, passed, ms)
            })
            .collect();
        let total_ms: u64 = stats.iter().map(|s| s.3).sum();
        let total_passed: u64 = stats.iter().map(|s| s.2).sum();
        let average = total_ms.checked_div(total_passed)?;
        // Every action starts with one average result, so that one lucky or
        // unlucky try decides nothing. A failed try costs one more, because
        // somebody has to do the job again. Giving up at once is not quick.
        let (mut costs, mut evidence) = (Map::new(), Map::new());
        for (id, tries, passed, ms) in stats {
            let failed = tries - passed;
            costs.insert(id.clone(), (average * (1 + failed) + ms) / (1 + passed));
            evidence.insert(id, json!({"tries":tries,"verified":passed,"ms":ms}));
        }
        let best = *costs.values().min()?;
        for id in pool.actions.keys() {
            costs.entry(id.clone()).or_insert(best);
        }
        Some(Costs {
            ms: costs,
            evidence: json!({"average_ms":average,"actions":evidence}),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Permissions,
        engine::{Desk, Running},
        spec::Mission,
        store::Reservation,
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

    fn event(kind: &str, at: u64, detail: Value) -> Value {
        json!({"event":kind,"at":at,"detail":detail})
    }

    fn run(action: &str, events: Value) -> Record {
        serde_json::from_value(json!({
            "id":"q-job","input_sha256":"","pool_sha256":"","policy_sha256":"","action":action,
            "status":"running","units":1,"events":events,"candidate_sha256":null,"replies":{}
        }))
        .unwrap()
    }

    #[test]
    fn tries_count_with_their_time_until_the_first_check() {
        let dispatch = |at, detail: Value| {
            let mut all = json!({"family":"fix","step":1,"role":"writer","workers":["x"]});
            all.as_object_mut()
                .unwrap()
                .extend(detail.as_object().unwrap().clone());
            event("dispatch", at, all)
        };
        let joined = |at, ms: u64| event("joined", at, json!({"elapsed_ms":ms}));
        let found = |events: Value| -> Vec<_> {
            tries(&run("a", events))
                .into_iter()
                .map(|t| (t.family, t.action, t.at, t.ms, t.passed))
                .collect()
        };
        let want = |action: &str, at, ms, passed| ("fix".into(), action.into(), at, ms, passed);
        let checked = found(json!([
            event("plan", 1, json!({"action":"a"})),
            dispatch(2, json!({})),
            event("quota_paused", 3, json!({"worker":"x"})),
            joined(3, 1000),
            dispatch(4, json!({})),
            event("worker_stopped", 9, json!({"worker":"x"})),
            joined(9, 7000),
            event("handoff", 9, json!({"action":"b"})),
            // Readers and the writer of a team belong to one try.
            dispatch(9, json!({"role":"reader"})),
            joined(12, 3000),
            dispatch(12, json!({})),
            event("reply", 14, json!({"worker":"x"})),
            joined(14, 2000),
            event("check", 15, json!({"passed":false})),
            // This one had the feedback of the check.
            dispatch(15, json!({})),
            joined(19, 4000),
            event("check", 20, json!({"passed":true})),
        ]));
        assert_eq!(
            checked,
            [want("a", 9, 7000, false), want("b", 15, 5000, false)]
        );
        // A note, or a change that was sent back with a comment.
        for help in [json!({"notes":[1]}), json!({"earlier_patch":false})] {
            let helped = found(json!([
                dispatch(2, help),
                joined(3, 1000),
                event("check", 3, json!({"passed":true})),
            ]));
            assert_eq!(helped, []);
        }
        let damaged = found(json!([
            dispatch(2, json!({})),
            joined(3, u64::MAX),
            event("check", 3, json!({"passed":true,"elapsed_ms":1})),
        ]));
        assert_eq!(damaged, []);
    }

    fn history(tries: &[(&str, u64, u64, bool)]) -> History {
        let runs = tries
            .iter()
            .enumerate()
            .map(|(n, (action, at, ms, passed))| {
                let t = Try {
                    family: "fix".into(),
                    action: action.to_string(),
                    at: *at,
                    ms: *ms,
                    passed: *passed,
                };
                (format!("q-{n}"), vec![t])
            });
        History {
            runs: runs.collect(),
            seen: 0,
        }
    }

    #[test]
    fn only_new_and_changed_runs_of_this_pool_are_read() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let at = crate::store::now();
        let write = |id: &str, pool: &str, ms: u64, age: u64| -> Result<()> {
            let mut rec = run(
                "a",
                json!([
                    event("dispatch", at, json!({"family":"fix"})),
                    event("joined", at, json!({"elapsed_ms":ms})),
                    event("check", at, json!({"passed":true})),
                ]),
            );
            (rec.id, rec.pool_sha256) = (id.into(), pool.into());
            rec.batch_sha256 = Some("queue".into());
            let dir = temp.path().join("runs").join(id);
            fs::create_dir_all(&dir)?;
            save(&dir.join("record.json"), &rec)?;
            let file = File::options().write(true).open(dir.join("record.json"))?;
            file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(at - age))?;
            Ok(())
        };
        let mut history = History::default();
        let mut usual = |at| {
            history.refresh(temp.path(), "ours", false, at).unwrap();
            history.usual("fix", "a", at)
        };
        write("q-one", "ours", 1000, 60)?;
        write("q-other", "theirs", 9000, 60)?;
        assert_eq!(usual(at), Some(1000));
        write("q-two", "ours", 3000, 0)?;
        assert_eq!(usual(at), Some(2000), "one that ended since then counts");
        write("q-one", "ours", 5000, 60)?;
        assert_eq!(usual(at), Some(2000), "an old one is not opened again");
        assert_eq!(usual(at + DAY), None, "after a day it is forgotten");
        Ok(())
    }

    /// Three plans and a paid API with two slots each. A paid reader can also
    /// help the writer of a plan.
    fn accounts() -> Pool {
        let command = json!([PYTHON, "-c", ""]);
        let (mut groups, mut resources) = (json!({}), json!({}));
        let mut actions = json!({"helped":{"readers":["api"],"writer":"fast"}});
        for (id, billing) in [
            ("api", "api"),
            ("fast", "subscription"),
            ("slow", "subscription"),
            ("slowest", "subscription"),
        ] {
            groups[id] = json!({"slots":2,"billing":billing,"limit":100});
            resources[id] = json!({"group":id,"units":1,"context_bytes":8192,"command":command});
            actions[id] = json!({"writer":id});
        }
        serde_json::from_value(json!({"version":1,"default":"slow","groups":groups,
            "resources":resources,"actions":actions}))
        .unwrap()
    }

    fn deciding(pool: &Pool, test: impl FnOnce(&Engine) -> Result<()>) -> Result<()> {
        let temp = tempfile::tempdir()?;
        let permissions = Permissions {
            allow: vec!["subscription".into(), "api".into()],
            ..Default::default()
        };
        test(&Engine {
            pool,
            state: temp.path(),
            permissions: &permissions,
            mission: &fixtures()?.1,
            files: Map::from([("code".into(), "x".into())]),
            verifier: Map::new(),
        })
    }

    const AT: u64 = 10_000;

    /// Fast delivers in 10 seconds and the slow ones in 100 and 500. With the
    /// API it takes 1.
    fn known() -> Vec<(&'static str, u64, u64, bool)> {
        [
            ("fast", 10),
            ("slow", 100),
            ("slowest", 500),
            ("api", 1),
            ("helped", 1),
        ]
        .map(|(id, seconds)| (id, AT, seconds * 1000, true))
        .repeat(4)
    }

    #[test]
    fn an_action_costs_the_time_its_recent_tries_took() {
        let pool = accounts();
        let day = DAY + 1000;
        // Slow never delivered, and what a day ago says about fast is old.
        let mut tries = vec![("fast", 1, 900_000, false), ("slow", 5000, 60_000, false)];
        tries.extend((0..3).map(|n| ("fast", 6000 + n, 10_000, true)));
        let costs = history(&tries).costs(&pool, "fix", 1000 + DAY).unwrap();
        // The average is 90 seconds of work over three results.
        assert_eq!(costs.ms["fast"], (30_000 + 30_000) / 4);
        // A failed try costs one more average result than the time it took.
        assert_eq!(costs.ms["slow"], 2 * 30_000 + 60_000);
        assert_eq!(
            costs.ms["api"], costs.ms["fast"],
            "an untried agent gets a chance"
        );
        for (id, told) in [
            ("fast", "3 of 3 recent calls passed, about 10 s each"),
            ("slow", "0 of 1 recent call passed, about 60 s each"),
            ("api", "no recent call"),
        ] {
            assert_eq!(costs.told(id), told);
        }
        assert_eq!(
            costs.evidence["actions"]["slow"],
            json!({"tries":1,"verified":0,"ms":60_000})
        );
        // Only the latest tries count, and nothing without a checked result.
        let many: Vec<_> = (0..RECENT as u64 + 5)
            .map(|n| ("fast", day + n, if n < 5 { 1_000_000 } else { 1000 }, true))
            .collect();
        assert_eq!(history(&many).usual("fix", "fast", day + 30), Some(1000));
        assert!(
            history(&[("slow", 5000, 1, false)])
                .costs(&pool, "fix", 6000)
                .is_none()
        );
        assert!(history(&many).costs(&pool, "other", day).is_none());
        let foreign = history(&[("foreign", 5000, 1, true)]);
        assert!(foreign.costs(&pool, "fix", 6000).is_none());
    }

    #[test]
    fn a_job_leaves_a_slow_agent_but_never_for_a_paid_api() -> Result<()> {
        let mut pool = accounts();
        let costs = history(&known()).costs(&pool, "fix", AT).unwrap();
        let mut tries = known();
        tries.retain(|(id, ..)| *id != "fast");
        let untried = history(&tries).costs(&pool, "fix", AT).unwrap();
        let slow = "slow (4 of 4 recent calls passed, about 100 s each).";
        let slowest = "slowest (4 of 4 recent calls passed, about 8 min each).";
        for (usual, billing, other) in [
            ("slow", "subscription", slow),
            // It may also leave a paid API, but not for another one.
            ("slow", "api", slow),
            ("fast", "subscription", slowest),
        ] {
            pool.default = usual.into();
            pool.groups.get_mut("slow").unwrap().billing = billing.into();
            let sooner = "fast usually delivers this kind of job sooner \
                (4 of 4 recent calls passed, about 10 s each) than";
            let first = "fast gets a try at this kind of job before";
            deciding(&pool, |engine| {
                let ledger = Ledger::default();
                for (costs, why) in [(&costs, sooner), (&untried, first)] {
                    let mut choice =
                        engine.choose_on(None, None, false, &ledger, &mut Map::new(), AT)?;
                    assert_eq!(choice.why, format!("{usual} is the usual first choice."));
                    engine.rank_queue_choice(&mut choice, costs, &ledger, AT)?;
                    assert_eq!(choice.action, "fast");
                    assert_eq!(choice.why, format!("{why} {other}"));
                    assert_eq!(choice.learning.unwrap()["default_action"], usual);
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    #[test]
    fn a_job_waits_for_a_busy_agent_only_while_that_is_quicker() -> Result<()> {
        let pool = accounts();
        let costs = history(&known()).costs(&pool, "fix", AT).unwrap();
        deciding(&pool, |engine| {
            let mut ledger = Ledger::default();
            // This consumer has a call that runs for `past` of its usual 10
            // seconds, and so many milliseconds of work wait for fast already.
            let wait = |costs: &Costs, ledger: &Ledger, past: Option<u64>, ahead| {
                let choice = engine.choose_on(None, None, false, ledger, &mut Map::new(), AT)?;
                assert_eq!(choice.action, "slow");
                let running = past.map(|past| Running {
                    groups: vec!["api".into(), "fast".into()],
                    past,
                    usual: 10_000,
                });
                let desk = Desk {
                    running: running.into_iter().collect(),
                    waiting: Map::from([("fast".into(), ahead)]),
                };
                engine.worth_waiting(&choice, costs, ledger, AT, &desk)
            };
            let hold = |ledger: &mut Ledger, run: &str| {
                let call = Reservation {
                    groups: vec!["api".into(), "fast".into()],
                    step: 1,
                    role: "writer".into(),
                    total_units: 1,
                    until: None,
                };
                ledger.pending.insert(run.into(), call);
            };
            hold(&mut ledger, "q-one");
            let free = wait(&costs, &ledger, Some(5000), 0)?;
            assert!(free.is_none(), "fast can still take another job");
            hold(&mut ledger, "q-two");
            let found = wait(&costs, &ledger, Some(5000), 0)?.unwrap();
            assert_eq!(
                (&*found.group, found.work),
                ("fast", costs.ms["fast"]),
                "never for the paid API, however quick"
            );
            assert_eq!(
                found.why,
                "Waits for fast, which is busy but should deliver in about 37 s, sooner than \
                 slow, which is free (4 of 4 recent calls passed, about 100 s each)."
            );
            // It decides again once that call took so long that slow would win.
            let spare = costs.ms["slow"] - costs.ms["fast"];
            assert_eq!(found.until, AT + (spare - 5000).div_ceil(1000));
            for (past, ahead, waits) in [
                (Some(spare - 1), 0, true),
                // Such a call may hang.
                (Some(spare), 0, false),
                (Some(spare * 9), 0, false),
                // Nobody knows when a stranger's call ends.
                (None, 0, false),
                // Both slots work off what waits for them.
                (Some(5000), spare, true),
                (Some(5000), spare * 2, false),
            ] {
                let found = wait(&costs, &ledger, past, ahead)?;
                assert_eq!(found.is_some(), waits, "{past:?} {ahead}");
            }
            let mut tries = known();
            tries.retain(|(id, ..)| *id != "fast");
            let untried = history(&tries).costs(&pool, "fix", AT).unwrap();
            let found = wait(&untried, &ledger, Some(5000), 0)?;
            assert!(found.is_none(), "it delivered nothing lately");
            ledger.spent.insert("fast".into(), 100);
            let found = wait(&costs, &ledger, Some(5000), 0)?;
            assert!(found.is_none(), "its allowance is used up");
            Ok(())
        })
    }

    #[test]
    fn ambiguous_or_incomplete_checks_prove_nothing() -> Result<()> {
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
            assert_eq!(proof(&pool, &engine, &bad), None, "{mutation}");
        }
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
    fn concurrent_results_are_all_kept_once() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let state = temp.path();
        let key = digest(b"pool");
        std::thread::scope(|scope| {
            for (action, n) in [(GOOD, 4), (BAD, 2)] {
                for i in 0..n {
                    let row = receipt(&key, action, i, i % 2 == 0);
                    scope.spawn(move || Snapshot::insert(state, row).unwrap());
                }
            }
        });
        assert_eq!(Snapshot::rows(state)?.len(), 6);
        // A rerun of the same item must not change the first result.
        Snapshot::insert(state, receipt(&key, GOOD, 1, true))?;
        let rows = Snapshot::rows(state)?;
        assert_eq!(rows.len(), 6);
        assert_eq!(rows.iter().filter(|r| r.verified).count(), 3);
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
