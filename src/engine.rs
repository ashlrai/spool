use crate::{
    feedback, health,
    spec::*,
    store::*,
    transport::{invoke, worker},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::{fs, path::Path, thread, time::Instant};

pub struct Engine<'a> {
    pub pool: &'a Pool,
    pub state: &'a Path,
    pub permissions: &'a crate::Permissions,
    pub mission: &'a Mission,
    pub files: Map<String>,
    pub verifier: Map<String>,
}

pub struct Choice {
    pub next_reset: Option<u64>,
    pub action: String,
    pub policy: String,
    pub excluded: Map<String>,
    pub observations: Map<health::Observation>,
}

impl Engine<'_> {
    fn allowed(&self, id: &str) -> Result<()> {
        let r = &self.pool.resources[id];
        health::authorize(self.pool, self.permissions, id)?;
        let m = self.mission;
        ensure!(
            m.allow_resources.is_empty() || m.allow_resources.iter().any(|x| x == id),
            "outside mission allowlist: {id}"
        );
        ensure!(
            m.requires.iter().all(|need| r.capabilities.contains(need)),
            "capability missing: {id}"
        );
        Ok(())
    }

    fn request(&self, role: &str, briefs: &[String], feedback: &str) -> Result<Vec<u8>> {
        let m = self.mission;
        let writable: &[String] = if role == "writer" { &m.writable } else { &[] };
        Ok(serde_json::to_vec(&Request {
            version: 1,
            role,
            goal: &m.goal,
            files: &self.files,
            writable,
            briefs,
            feedback,
        })?)
    }

    fn writer_request(
        &self,
        writer: &str,
        briefs: &[String],
        feedback: &feedback::Feedback,
    ) -> Result<Vec<u8>> {
        let limit = self.pool.resources[writer].context_bytes;
        let mut request = self.request("writer", briefs, &feedback.writer)?;
        // A structured retry can drop previous edits while retaining every
        // approved hint. Never cut a JSON string to meet a byte ceiling.
        if request.len() > limit
            && !self.mission.verify_hints.is_empty()
            && feedback.writer != feedback.reader
        {
            request = self.request("writer", briefs, &feedback.reader)?;
        }
        ensure!(request.len() <= limit, "handoff exceeds {writer} context");
        Ok(request)
    }

    fn eligible(&self, name: &str, mut ledger: Ledger, at: u64) -> Result<()> {
        let action = self.pool.actions.get(name).context("unknown action")?;
        for (role, keys) in [
            ("reader", action.readers.as_slice()),
            ("writer", std::slice::from_ref(&action.writer)),
        ] {
            let bytes = self.request(role, &[], "")?.len();
            for key in keys {
                let r = &self.pool.resources[key];
                self.allowed(key)?;
                ensure!(r.context_bytes >= bytes, "input too large for {key}");
            }
            ledger.stage_at(self.pool, keys, at)?;
        }
        ensure!(
            action.units(self.pool) <= u64::from(self.mission.budget),
            "mission budget too low"
        );
        Ok(())
    }

    pub fn choose(
        &self,
        forced: Option<&str>,
        policy: Option<&Policy>,
        planner: bool,
    ) -> Result<Choice> {
        self.choose_on(
            forced,
            policy,
            planner,
            &Ledger::load(self.state)?,
            &mut Map::new(),
            now(),
        )
    }

    pub fn choose_on(
        &self,
        forced: Option<&str>,
        policy: Option<&Policy>,
        planner: bool,
        ledger: &Ledger,
        cache: &mut Map<health::Observation>,
        at: u64,
    ) -> Result<Choice> {
        let pool = self.pool;
        let mut excluded = Map::new();
        for name in pool.actions.keys() {
            if let Err(err) = self.eligible(name, ledger.clone(), at) {
                excluded.insert(name.clone(), err.to_string());
            }
        }
        let pinned = if let Some(id) = forced {
            Some((id.to_owned(), hash(&("fixed", id))?))
        } else if planner {
            ensure!(!pool.planner.is_empty(), "pool has no planner");
            let input = serde_json::to_vec(
                &json!({"family":self.mission.family,"goal":self.mission.goal}),
            )?;
            let wd = tempfile::tempdir()?;
            let out = invoke(&pool.planner, wd.path(), &input, 30_000, 4096, &[])?;
            ensure!(out.success, "external planner failed");
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Decision {
                action: String,
            }
            let decision: Decision = serde_json::from_slice(&out.stdout)?;
            Some((decision.action, hash(&pool.planner)?))
        } else if let Some(p) = policy {
            ensure!(
                p.version == 1 && p.pool_sha256 == hash(pool)?,
                "policy belongs to another pool revision"
            );
            Some((
                p.routes
                    .get(&self.mission.family)
                    .unwrap_or(&pool.default)
                    .clone(),
                hash(p)?,
            ))
        } else {
            None
        };
        // Only automatic routing may consider an alternate action. A pinned
        // policy, model planner or explicit action never expands its scope.
        let candidates: Vec<_> = pool
            .actions
            .iter()
            .filter(|(id, _)| {
                !excluded.contains_key(*id) && pinned.as_ref().is_none_or(|(name, _)| name == *id)
            })
            .collect();
        let keys: std::collections::BTreeSet<_> = candidates
            .iter()
            .flat_map(|(_, a)| a.readers.iter().chain([&a.writer]))
            .collect();
        let fresh = health::inspect(
            pool,
            self.permissions,
            keys.iter().copied().filter(|id| !cache.contains_key(*id)),
        );
        cache.extend(fresh);
        let observations = keys
            .into_iter()
            .filter_map(|id| cache.get(id).map(|value| (id.clone(), value.clone())))
            .collect();
        for (id, a) in candidates {
            if let Err(err) = health::require(
                &observations,
                self.permissions,
                a.readers.iter().chain([&a.writer]),
            ) {
                excluded.insert(id.clone(), err.to_string());
            }
        }
        let deadline = |a: &Action| {
            a.readers
                .iter()
                .chain([&a.writer])
                .filter_map(|key| ledger.usage.priority(pool, key, at))
                .min()
        };
        let (name, revision) = if let Some(selection) = pinned {
            selection
        } else {
            let free = pool.actions.keys().filter(|k| !excluded.contains_key(*k));
            // Among otherwise eligible routes, draw down the earliest
            // expiring allowance first. A pin always outranks this heuristic.
            let id = free
                .min_by_key(|id| {
                    let a = &pool.actions[*id];
                    (
                        deadline(a).unwrap_or(u64::MAX),
                        *id != &pool.default,
                        a.units(pool),
                    )
                })
                .unwrap_or(&pool.default);
            (id.clone(), hash(&"earliest-reset-v1")?)
        };
        ensure!(pool.actions.contains_key(&name), "unknown proposed action");
        if let Some(reason) = excluded.get(&name) {
            bail!(
                "ineligible action {name}: {reason}. Exclusions: {}",
                serde_json::to_string(&excluded)?
            );
        }
        Ok(Choice {
            next_reset: deadline(&pool.actions[&name]),
            action: name,
            policy: revision,
            excluded,
            observations,
        })
    }

    fn call(&self, id: &str, input: &[u8], role: &str) -> Result<Reply> {
        let r = &self.pool.resources[id];
        let out = worker(r, Some((input, self.mission.timeout_ms)))?;
        ensure!(out.success, "worker {id} exited with {:?}", out.code);
        let mut reply: Reply = serde_json::from_slice(&out.stdout)
            .map_err(|_| anyhow::anyhow!("invalid worker reply from {id}"))?;
        reply.brief = compact(reply.brief);
        if role == "reader" {
            ensure!(
                reply.edits.is_empty() && !reply.brief.is_empty(),
                "reader must return only a brief"
            );
        } else {
            ensure!(
                !reply.edits.is_empty()
                    && reply
                        .edits
                        .keys()
                        .all(|p| self.mission.writable.contains(p)),
                "writer returned empty or out-of-scope edits"
            );
        }
        Ok(reply)
    }

    fn dispatch(
        &self,
        dir: &Path,
        rec: &mut Record,
        step: u8,
        role: &str,
        keys: &[String],
        input: Vec<u8>,
    ) -> Result<Vec<Reply>> {
        if keys.is_empty() {
            return Ok(vec![]);
        }
        let tag = format!("{step}-{role}");
        let ids: Vec<_> = keys.iter().map(|key| format!("{tag}-{key}")).collect();
        if ids.iter().all(|id| rec.replies.contains_key(id)) {
            return Ok(ids.iter().map(|id| rec.replies[id].clone()).collect());
        }
        let mut units = 0;
        for key in keys {
            self.allowed(key)?;
            let r = &self.pool.resources[key];
            ensure!(
                input.len() <= r.context_bytes,
                "handoff exceeds {key} context"
            );
            units += u64::from(r.units);
        }
        ensure!(
            rec.units + units <= u64::from(self.mission.budget),
            "mission budget exhausted"
        );
        // Recheck the writer before paying for readers and again at handoff.
        // Never wait for a process while holding the shared capacity lock.
        let writer = &self.pool.actions[&rec.action].writer;
        self.allowed(writer)?;
        let required = || keys.iter().chain((role == "reader").then_some(writer));
        let observations = health::inspect(self.pool, self.permissions, required());
        if self.permissions.live {
            rec.event(
                dir,
                "probe",
                json!({"role":role,"step":step,"observations":observations}),
            )?;
        }
        change(self.state, |l| {
            health::require(&observations, self.permissions, required())?;
            ensure!(
                !l.pending.contains_key(&rec.id),
                "dispatch outcome unknown, do not replay"
            );
            let groups = l.stage(self.pool, keys)?;
            if role == "reader" {
                // A competing run may have consumed the writer's last slot
                // during probes. Project the handoff without charging for it.
                l.clone().stage(self.pool, std::slice::from_ref(writer))?;
            }
            l.pending.insert(
                rec.id.clone(),
                Reservation {
                    groups,
                    step,
                    role: role.to_string(),
                    total_units: rec.units + units,
                },
            );
            Ok(())
        })?;
        rec.units += units;
        rec.event(dir,"dispatch",json!({"step":step,"role":role,"workers":keys,"units":units,"input_bytes":input.len(),"request_sha256":digest(&input)}))?;
        let start = Instant::now();
        let results = thread::scope(|scope| {
            let jobs: Vec<_> = keys
                .iter()
                .map(|key| scope.spawn(|| self.call(key, &input, role)))
                .collect();
            jobs.into_iter()
                .map(|h| h.join().expect("worker thread"))
                .collect::<Vec<_>>()
        });
        let mut failed = None;
        for ((id, key), result) in ids.iter().zip(keys).zip(results) {
            match result {
                Ok(reply) => {
                    let detail = json!({"worker":key,"step":step,"role":role,"tokens":reply.tokens,"brief_bytes":reply.brief.len(),"reply_sha256":hash(&reply)?});
                    rec.replies.insert(id.clone(), reply);
                    rec.event(dir, "reply", detail)?;
                }
                Err(err) => {
                    failed = Some(err);
                    rec.event(dir, "unknown", json!({"worker":key,"step":step}))?;
                }
            }
        }
        if let Some(err) = failed {
            rec.status = "uncertain".into();
            rec.event(dir, "held", json!({"step":step}))?;
            return Err(err.context("dispatch outcome uncertain, inspect remote before settling"));
        }
        rec.event(
            dir,
            "joined",
            json!({"step":step,"role":role,"elapsed_ms":start.elapsed().as_millis()}),
        )?;
        change(self.state, |l| {
            l.pending.remove(&rec.id);
            Ok(())
        })?;
        Ok(ids.iter().map(|id| rec.replies[id].clone()).collect())
    }

    fn verify_inputs(&self) -> Result<()> {
        for (path, expected) in &self.verifier {
            ensure!(
                digest(&fs::read(path)?) == *expected,
                "verifier input changed"
            );
        }
        Ok(())
    }

    pub fn check(&self, files: &Map<String>) -> Result<bool> {
        Ok(self.assess(files)?.0)
    }

    fn assess(&self, files: &Map<String>) -> Result<(bool, Vec<String>)> {
        self.verify_inputs()?;
        let dir = tempfile::tempdir()?;
        materialize(dir.path(), files)?;
        let out = invoke(
            &self.mission.verify,
            dir.path(),
            &[],
            self.mission.timeout_ms,
            MAX,
            &[],
        )?;
        ensure!(
            matches!(out.code, Some(0 | 1)),
            "verifier infrastructure failure: {:?}",
            out.code
        );
        self.verify_inputs()?;
        for (name, body) in files {
            ensure!(
                fs::read(dir.path().join(name))? == body.as_bytes(),
                "verifier modified its inputs"
            );
        }
        let ids = if out.success {
            vec![]
        } else {
            feedback::select(&self.mission.verify_hints, &out.stdout)
        };
        Ok((out.success, ids))
    }

    pub fn execute(&self, id: &str, choice: Option<Choice>) -> Result<Record> {
        self.execute_bound(id, choice, None)
    }

    pub fn input_hash(&self) -> Result<String> {
        hash(&(self.mission, &self.files, &self.verifier))
    }

    pub fn execute_bound(
        &self,
        id: &str,
        choice: Option<Choice>,
        batch: Option<&str>,
    ) -> Result<Record> {
        let dir = run_dir(self.state, id)?;
        let path = dir.join("record.json");
        let input = self.input_hash()?;
        let pool_sha = hash(self.pool)?;
        if choice.is_some() {
            fs::create_dir_all(dir.parent().unwrap())?;
            fs::create_dir(&dir).context("run directory exists, inspect status or resume")?;
        }
        let _guard = lock(&dir.join("lock"))?;
        let mut rec = if let Some(c) = choice {
            let mut record = Record {
                batch_sha256: batch.map(str::to_owned),
                id: id.to_string(),
                input_sha256: input,
                pool_sha256: pool_sha,
                policy_sha256: c.policy,
                action: c.action,
                live: self.permissions.live,
                status: "running".into(),
                units: 0,
                events: vec![],
                candidate_sha256: None,
                replies: Map::new(),
                hint_ids: Default::default(),
            };
            record.event(&dir,"plan",json!({"action":record.action,"next_reset":c.next_reset,"policy_sha256":record.policy_sha256,"pool_sha256":record.pool_sha256,"input_sha256":record.input_sha256,"excluded":c.excluded,"live":record.live,"observations":c.observations}))?;
            record
        } else {
            let previous: Record = read(&path)?;
            ensure!(
                previous.id == id
                    && previous.batch_sha256.as_deref() == batch
                    && previous.input_sha256 == input
                    && previous.pool_sha256 == pool_sha,
                "checkpoint inputs changed"
            );
            if let Some(reservation) = Ledger::load(self.state)?.pending.get(id) {
                ensure!(
                    reservation.confirmed(&previous),
                    "unresolved dispatch, inspect before settling"
                );
                change(self.state, |l| {
                    l.pending.remove(id);
                    Ok(())
                })?;
            }
            if previous.status != "running" {
                return Ok(previous);
            }
            ensure!(
                !previous.live || self.permissions.live,
                "resume requires --live"
            );
            Record {
                live: self.permissions.live,
                ..previous
            }
        };
        if !rec.events.iter().any(|e| e["event"] == "baseline") {
            let (passed, ids) = self.assess(&self.files)?;
            let hint_count = ids.len();
            if hint_count > 0 {
                rec.hint_ids.insert(0, ids);
            }
            if passed {
                rec.status = "already_passing".into();
            }
            rec.event(
                &dir,
                "baseline",
                json!({"passed":passed,"snapshot_sha256":hash(&self.files)?,"hint_count":hint_count}),
            )?;
            if passed {
                return Ok(rec);
            }
        }
        let action = &self.pool.actions[&rec.action];
        let attempts = action.attempts(self.mission);
        let attempt_cost = action.units(self.pool);
        for step in 1..=attempts {
            // A committed rejection and its selected hints are one checkpoint.
            if rec
                .events
                .iter()
                .any(|e| e["event"] == "check" && e["detail"]["step"] == step)
            {
                continue;
            }
            let started = rec
                .events
                .iter()
                .any(|e| e["event"] == "dispatch" && e["detail"]["step"] == step);
            if !started {
                if rec.units + attempt_cost > u64::from(self.mission.budget) {
                    rec.status = "failed".into();
                    rec.event(
                        &dir,
                        "budget_exhausted",
                        json!({"step":step,"required":attempt_cost}),
                    )?;
                    break;
                }
                self.eligible(&rec.action, Ledger::load(self.state)?, now())?;
            }
            self.verify_inputs()?;
            let feedback =
                feedback::Feedback::for_attempt(self.mission, &rec, &action.writer, step)?;
            // Reject known context overruns before spending reader units.
            // The full writer request must fit again once briefs arrive.
            let mut request = self.writer_request(&action.writer, &[], &feedback)?;
            if !action.readers.is_empty() {
                let input = self.request("reader", &[], &feedback.reader)?;
                let replies =
                    self.dispatch(&dir, &mut rec, step, "reader", &action.readers, input)?;
                let briefs: Vec<_> = replies.into_iter().map(|r| r.brief).collect();
                request = self.writer_request(&action.writer, &briefs, &feedback)?;
            }
            let reply = self
                .dispatch(
                    &dir,
                    &mut rec,
                    step,
                    "writer",
                    std::slice::from_ref(&action.writer),
                    request,
                )?
                .remove(0);
            let mut files = self.files.clone();
            files.extend(reply.edits);
            let sha = hash(&files)?;
            let changed = files != self.files;
            let (passed, ids) = if changed {
                self.assess(&files)?
            } else {
                // Exact original bytes already failed the frozen baseline.
                (false, rec.hint_ids.get(&0).cloned().unwrap_or_default())
            };
            let hint_count = ids.len();
            if hint_count > 0 {
                rec.hint_ids.insert(step, ids);
            }
            if passed {
                let staged = tempfile::tempdir_in(&dir)?;
                materialize(staged.path(), &files)?;
                let dest = dir.join("candidate");
                if dest.try_exists()? {
                    ensure!(tree_hash(&dest)? == sha, "candidate drift");
                } else {
                    fs::rename(staged.path(), dest)?;
                }
                rec.candidate_sha256 = Some(sha.clone());
                rec.status = "verified".into();
            } else if step == attempts {
                rec.status = "failed".into();
            }
            rec.event(
                &dir,
                "check",
                json!({"step":step,"changed":changed,"passed":passed,"snapshot_sha256":sha,"hint_count":hint_count}),
            )?;
            if passed {
                break;
            }
        }
        Ok(rec)
    }
}
