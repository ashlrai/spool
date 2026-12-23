//! A qualification spends through the same admission, ledger, timeout,
//! grant and worker protocol as any user job. It has a single approved
//! writer, one attempt, and only a bundled, non-executing fixture.
use super::{
    Active, Options,
    catalog::{Attempt, Catalog, RETRY, fresh},
};
use crate::{
    engine::Engine,
    init,
    meter::QueueMeters,
    spec::{Map, Mission, Pool, digest},
    store::{LONGEST, Ledger, now},
    transport::PYTHON,
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

fn fixture(id: &str, units: u32) -> Result<Mission> {
    Ok(serde_json::from_value(json!({
        "version":1,"family":"model-qualification","root":".",
        "goal":"Fix free_slots in slots.py. Change total + busy to total - busy. Preserve all other text.",
        "files":["slots.py"],"writable":["slots.py"],
        "verify":[PYTHON,"-I","-S","-c",init::CHECK],"timeout_ms":150000,
        "budget":units,"attempts":1,"allow_resources":[id],
    }))?)
}

pub(super) fn run(
    pool: &Pool,
    state: &Path,
    opts: &Options,
    cache: &mut Catalog,
) -> Result<Map<Value>> {
    let mut results = Map::new();
    let mut meters = QueueMeters::new(pool, &[], &[])?;
    let mut proved = false;
    for (id, r) in &pool.resources {
        let Some(track) = &r.follow else { continue };
        if r.disabled || (!opts.resource.is_empty() && !opts.resource.contains(id)) {
            continue;
        }
        let Some(model) = cache.candidate(track).map(str::to_owned) else {
            results.insert(id.clone(), json!({"status":"no_candidate"}));
            continue;
        };
        let prior = cache
            .attempts
            .get(id)
            .into_iter()
            .flatten()
            .rev()
            .find(|a| a.model == model);
        if let Some(a) = prior {
            let skip = match a.status.as_str() {
                // Lost evidence revokes the model, so only a new check restores it.
                // A check that passed before its status was saved is not repeated.
                "verified" | "started"
                    if cache
                        .resolve(state, id, track)
                        .is_some_and(|active| active.model == model) =>
                {
                    Some("already_checked")
                }
                "started" | "uncertain" if fresh(a.at, LONGEST) => Some("held"),
                "failed" | "started" | "uncertain" if !opts.retry_failed => Some("failed"),
                "paused" if opts.if_due && fresh(a.at, RETRY) => Some("paused"),
                _ => None,
            };
            if let Some(status) = skip {
                let mut row = json!({"status":status,"run":a.run,"model":model});
                if status == "failed" {
                    row["next"] = json!(format!(
                        "{model} did not pass its last check and was not called again. To check it once more, run: spool models --qualify --live --resource {id} --retry-failed"
                    ));
                }
                results.insert(id.clone(), row);
                continue;
            }
        }
        if !Ledger::load(state)?.pending.is_empty() {
            results.insert(id.clone(), json!({"status":"waiting_for_idle"}));
            continue;
        }
        let mut check = pool.clone();
        let target = check
            .resources
            .get_mut(id)
            .unwrap()
            .follow
            .as_mut()
            .unwrap();
        target.active = Some(Active {
            model: model.clone(),
            run: String::new(),
            valid_until: now() + 300,
        });
        if crate::health::authorize(&check, &opts.permissions, id).is_err() {
            results.insert(id.clone(), json!({"status":"requires_permission"}));
            continue;
        }
        let mission = fixture(id, r.units)?;
        let engine = Engine {
            pool: &check,
            state,
            permissions: &opts.permissions,
            mission: &mission,
            files: Map::from([("slots.py".into(), init::SOURCE.into())]),
            verifier: Map::new(),
        };
        if !proved {
            crate::sandbox::prove(&check)?;
            ensure!(
                !engine.check(&engine.files)?
                    && engine.check(&Map::from([(
                        "slots.py".into(),
                        init::SOURCE.replace("total + busy", "total - busy")
                    )]))?,
                "qualification verifier did not distinguish the control from the repair"
            );
            proved = true;
        }
        meters.refresh(
            &check,
            state,
            &mut Ledger::load(state)?,
            &BTreeSet::from([id]),
        )?;
        let Ok(choice) = engine.choose(None, None, false) else {
            results.insert(id.clone(), json!({"status":"unavailable","model":model}));
            continue;
        };
        let selected = &check.actions[&choice.action];
        ensure!(
            selected.writer == *id && selected.readers.is_empty(),
            "invalid model qualification route"
        );
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let run = format!(
            "model-{}",
            digest(format!("{stamp}-{id}-{model}").as_bytes())
        );
        // Persist before the reservation. Interrupted calls are held for
        // inspection even if this process dies before it can save the result.
        cache.attempts.entry(id.clone()).or_default().push(Attempt {
            model: model.clone(),
            run: run.clone(),
            at: now(),
            status: "started".into(),
        });
        cache.save(state)?;
        let result = engine.execute(&run, Some(choice));
        let status = match result.as_ref().map(|record| record.status.as_str()) {
            Ok("verified") => "verified",
            Ok("failed") => "failed",
            Ok("paused") => "paused",
            _ => "uncertain",
        };
        cache
            .attempts
            .get_mut(id)
            .unwrap()
            .last_mut()
            .unwrap()
            .status = status.into();
        cache.save(state)?;
        results.insert(
            id.clone(),
            json!({"run":run,"status":status,"model":model,
            "units":result.ok().map(|record|record.units)}),
        );
    }
    Ok(results)
}
