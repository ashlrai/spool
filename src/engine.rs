use crate::{
    health,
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

    fn eligible(&self, name: &str, mut ledger: Ledger) -> Result<()> {
        let action = self.pool.actions.get(name).context("unknown action")?;
        let mut cost = 0u64;
        for (role, keys) in [
            ("reader", action.readers.as_slice()),
            ("writer", std::slice::from_ref(&action.writer)),
        ] {
            let bytes = self.request(role, &[], "")?.len();
            for key in keys {
                let r = &self.pool.resources[key];
                self.allowed(key)?;
                ensure!(r.context_bytes >= bytes, "input too large for {key}");
                cost += u64::from(r.units);
            }
            ledger.stage(self.pool, keys)?;
        }
        ensure!(
            cost <= u64::from(self.mission.budget),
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
        let pool = self.pool;
        let ledger = Ledger::load(self.state)?;
        let mut excluded = Map::new();
        for name in pool.actions.keys() {
            if let Err(err) = self.eligible(name, ledger.clone()) {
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
        let observations = health::inspect(
            pool,
            self.permissions,
            candidates
                .iter()
                .flat_map(|(_, a)| a.readers.iter().chain([&a.writer])),
        );
        for (id, a) in candidates {
            if let Err(err) = health::require(
                &observations,
                self.permissions,
                a.readers.iter().chain([&a.writer]),
            ) {
                excluded.insert(id.clone(), err.to_string());
            }
        }
        let (name, revision) = if let Some(selection) = pinned {
            selection
        } else {
            let free = pool.actions.keys().filter(|k| !excluded.contains_key(*k));
            let id = if excluded.contains_key(&pool.default) {
                free.min_by_key(|id| {
                    let a = &pool.actions[*id];
                    a.readers
                        .iter()
                        .chain([&a.writer])
                        .map(|key| u64::from(pool.resources[key].units))
                        .sum::<u64>()
                })
                .unwrap_or(&pool.default)
            } else {
                &pool.default
            };
            (id.clone(), hash(&"default")?)
        };
        ensure!(pool.actions.contains_key(&name), "unknown proposed action");
        if let Some(reason) = excluded.get(&name) {
            bail!(
                "ineligible action {name}: {reason}. Exclusions: {}",
                serde_json::to_string(&excluded)?
            );
        }
        Ok(Choice {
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
        Ok(out.success)
    }

    pub fn execute(&self, id: &str, choice: Option<Choice>) -> Result<Record> {
        let dir = run_dir(self.state, id)?;
        let path = dir.join("record.json");
        let input = hash(&(self.mission, &self.files, &self.verifier))?;
        let pool_sha = hash(self.pool)?;
        if choice.is_some() {
            fs::create_dir_all(dir.parent().unwrap())?;
            fs::create_dir(&dir).context("run directory exists, inspect status or resume")?;
        }
        let _guard = lock(&dir.join("lock"))?;
        let mut rec = if let Some(c) = choice {
            let mut record = Record {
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
            };
            record.event(&dir,"plan",json!({"action":record.action,"policy_sha256":record.policy_sha256,"pool_sha256":record.pool_sha256,"input_sha256":record.input_sha256,"excluded":c.excluded,"live":record.live,"observations":c.observations}))?;
            record
        } else {
            let previous: Record = read(&path)?;
            ensure!(
                previous.id == id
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
            let passed = self.check(&self.files)?;
            if passed {
                rec.status = "already_passing".into();
            }
            rec.event(
                &dir,
                "baseline",
                json!({"passed":passed,"snapshot_sha256":hash(&self.files)?}),
            )?;
            if passed {
                return Ok(rec);
            }
        }
        let action = &self.pool.actions[&rec.action];
        let mut feedback = String::new();
        let attempt_cost = action
            .readers
            .iter()
            .chain([&action.writer])
            .map(|id| u64::from(self.pool.resources[id].units))
            .sum::<u64>();
        for step in 1..=self.mission.attempts {
            // Never rerun a committed rejection, even if the verifier is flaky.
            if step > 1 {
                let previous = format!("{}-writer-{}", step - 1, action.writer);
                feedback = compact(format!(
                    "Previous proposal failed. Try a different edit. Previous edits: {}",
                    serde_json::to_string(
                        &rec.replies
                            .get(&previous)
                            .context("missing writer checkpoint")?
                            .edits
                    )?
                ));
            }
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
                self.eligible(&rec.action, Ledger::load(self.state)?)?;
            }
            self.verify_inputs()?;
            let request = self.request("reader", &[], &feedback)?;
            let replies =
                self.dispatch(&dir, &mut rec, step, "reader", &action.readers, request)?;
            let briefs: Vec<_> = replies.into_iter().map(|r| r.brief).collect();
            let request = self.request("writer", &briefs, &feedback)?;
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
            let passed = changed && self.check(&files)?;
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
            } else if step == self.mission.attempts {
                rec.status = "failed".into();
            }
            rec.event(
                &dir,
                "check",
                json!({"step":step,"changed":changed,"passed":passed,"snapshot_sha256":sha}),
            )?;
            if passed {
                break;
            }
        }
        Ok(rec)
    }
}
