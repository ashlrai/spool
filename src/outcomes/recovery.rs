//! Learn when to switch writers after a failed verification. The retry
//! ledger never contributes to initial placement or completion forecasts.
use super::*;
use std::fs;

// Scope and compare failures by approved ID, leaving the verifier's order
// intact in the checkpoint and the feedback delivered to the next writer.
fn hint_set(ids: &[String]) -> BTreeSet<&str> {
    ids.iter().map(String::as_str).collect()
}

// A linked history folder could read or replace another project's outcomes.
fn eligible(engine: &Engine<'_>, rec: &Record) -> bool {
    !engine.state.join("recovery").is_symlink()
        && rec.batch_sha256.is_some()
        && rec.all_in()
        && engine.permissions.all_in
        && rec.live == engine.permissions.live
        && rec.events[0]["detail"]["learn_retries"] == true
        && engine
            .pool
            .actions
            .get(&rec.action)
            .is_some_and(|a| a.readers.is_empty())
        && rec.hint_ids.get(&1).is_some_and(|ids| {
            !ids.is_empty()
                && ids.len() <= 4
                && hint_set(ids).len() == ids.len()
                && ids
                    .iter()
                    .all(|id| engine.mission.verify_hints.contains_key(id))
        })
}

// Hash the evaluator and first failed check separately from the task. Two
// goals using the same file still represent distinct repairs. Changing the
// checker, its dependencies or even the meaning of a hint starts cold.
fn scope(engine: &Engine<'_>, rec: &Record) -> Result<String> {
    let hints = hint_set(&rec.hint_ids[&1]);
    // The discovered input is already pinned in the grant's job identity.
    // Its selected source and expanded verifier argv vary between findings.
    if let Some(template) = crate::queue::retry_scope(engine, rec)? {
        return hash(&("retry-discovery-v1", template, &rec.action, &hints));
    }
    let m = engine.mission;
    let base = hash(&(
        "retry-v1",
        &m.family,
        &m.verify,
        &m.verify_hints,
        &m.guards,
        &engine.verifier,
        &rec.action,
        &hints,
    ))?;
    match &m.verify_failure_line {
        Some(line) => hash(&("retry-line-v1", base, line)),
        None => Ok(base),
    }
}

fn task(engine: &Engine<'_>) -> Result<String> {
    hash(&(&engine.mission.goal, &engine.files))
}

// Keep one outcome per input and target in a separate bounded snapshot.
// Only A,A,B with a repeated changed edit can prove that it helped to
// switch. An accelerated A,B win must never reinforce its own recommendation.
// A first writer correcting itself on step two, or a failed backup, is
// counterevidence for skipping the original writer's second chance.
pub(crate) fn record(engine: &Engine<'_>, rec: &Record) -> Result<bool> {
    let pool = engine.pool;
    if !eligible(engine, rec)
        || !matches!(rec.status.as_str(), "verified" | "failed")
        || rec.pool_sha256 != hash(pool)?
        || rec.input_sha256 != engine.input_hash()?
        || rec.candidate_sha256.is_some() != (rec.status == "verified")
        || Ledger::load(engine.state)?.pending.contains_key(&rec.id)
    {
        return Ok(false);
    }
    let Some(actions) = trace_proof(pool, engine, rec, true) else {
        return Ok(false);
    };
    let mut checks = rec
        .events
        .iter()
        .filter(|e| e["event"] == "check")
        .map(|e| &e["detail"]);
    let (Some(first), Some(second)) = (checks.next(), checks.next()) else {
        return Ok(false);
    };
    if first["changed"] != true
        || first["hint_count"] != rec.hint_ids[&1].len()
        || second["changed"] != true
    {
        return Ok(false);
    }

    let (target, recovered) = match actions.as_slice() {
        [a, b, ..] if a != b && second["passed"] == false => (*b, false),
        [a, b] if a == b && second["passed"] == true => (*a, false),
        [a, b, c, ..] if a == b && b != c => {
            let repeated = first["snapshot_sha256"] == second["snapshot_sha256"]
                && rec.hint_ids.get(&2).is_some_and(|ids| {
                    ids.len() == rec.hint_ids[&1].len()
                        && hint_set(ids) == hint_set(&rec.hint_ids[&1])
                })
                && first["hint_count"] == second["hint_count"];
            let Some(third) = checks.next().filter(|e| e["changed"] == true) else {
                return Ok(false);
            };
            let recovered = third["passed"] == true;
            // Only a win needs the repeated failure. A loss always counts.
            if recovered && !repeated {
                return Ok(false);
            }
            (*c, recovered)
        }
        _ => return Ok(false),
    };
    if let Some(expected) = &rec.candidate_sha256 {
        let dir = run_dir(engine.state, &rec.id)?;
        ensure!(
            tree_hash(&dir.join("candidate"))? == *expected,
            "candidate changed"
        );
    }
    let dir = engine.state.join("recovery");
    fs::create_dir_all(&dir)?;
    // Damaged history would refuse every later outcome. Keep it for inspection
    // and start cold, so only new checked recoveries can earn a preference.
    let history = dir.join("outcomes.json");
    if history.is_file() && Snapshot::rows(&dir).is_err() {
        let mut kept = dir.join("damaged.json");
        let mut n = 1;
        while kept.exists() {
            n += 1;
            kept = dir.join(format!("damaged-{n}.json"));
        }
        fs::rename(&history, kept)?;
    }
    Snapshot::insert(
        &dir,
        Receipt {
            pool: rec.pool_sha256.clone(),
            live: rec.live,
            family: scope(engine, rec)?,
            action: digest(target.as_bytes()),
            task: task(engine)?,
            verified: recovered,
            attempts: u8::try_from(actions.len())?,
            units: u32::try_from(rec.units)?,
        },
    )?;
    Ok(true)
}

// Invoked only for a changed first proposal that failed a real check. A
// previous stop, refusal, substitute or ambiguous dispatch cannot qualify.
pub(crate) fn recommend(engine: &Engine<'_>, rec: &Record) -> Result<Option<Value>> {
    if !eligible(engine, rec) {
        return Ok(None);
    }
    let initial = &engine.pool.actions[&rec.action];
    let sequence = rec
        .events
        .iter()
        .filter_map(|e| e["event"].as_str())
        .filter(|&s| s != "probe");
    if !sequence.eq(["plan", "baseline", "dispatch", "reply", "joined"])
        || rec.units != initial.units(engine.pool)
        || !rec
            .replies
            .contains_key(&format!("1-writer-{}", initial.writer))
    {
        return Ok(None);
    }
    let family = scope(engine, rec)?;
    let current = task(engine)?;
    let rows: Vec<_> = Snapshot::rows(&engine.state.join("recovery"))?
        .into_iter()
        .filter(|r| r.pool == rec.pool_sha256 && r.live == rec.live && r.family == family)
        .collect();
    // A self-correction keeps the original writer's second chance. A failed
    // backup only rules out itself, not a successor proven on other tasks.
    let lost = |name: &str| {
        let target = digest(name.as_bytes());
        rows.iter().any(|r| !r.verified && r.action == target)
    };
    if rows.len() < MIN_TASKS as usize || lost(&rec.action) {
        return Ok(None);
    }
    // Only one clear successor, proven on other tasks, can be recommended.
    let mut qualified = engine.pool.actions.iter().filter_map(|(name, action)| {
        let target = digest(name.as_bytes());
        let n = rows
            .iter()
            .filter(|r| r.task != current && r.action == target)
            .count();
        (n >= MIN_TASKS as usize
            && !lost(name)
            && action.readers.is_empty()
            && action.writer != initial.writer
            && action.attempts(engine.mission) >= 2
            && action.units(engine.pool) <= initial.units(engine.pool)
            && rec.units + action.units(engine.pool) <= u64::from(engine.mission.budget)
            && engine.allowed(&action.writer).is_ok())
        .then_some((name, n))
    });
    let (Some((action, n)), None) = (qualified.next(), qualified.next()) else {
        return Ok(None);
    };
    Ok(Some(
        json!({"action":action, "recoveries":n, "history_sha256":hash(&rows)?}),
    ))
}
