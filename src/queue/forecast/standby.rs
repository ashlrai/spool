//! A conservative preview of losing the first writer after all reviews.
//! Alternatives are independent what-if scenarios, never reservations.
use super::*;

pub(super) fn project(
    engine: &Engine<'_>,
    choice: &Choice,
    ledger: &Ledger,
    at: u64,
) -> Result<Value> {
    let pool = engine.pool;
    let primary = &pool.actions[&choice.action];
    let original = &primary.writer;
    let account = &pool.resources[original].group;
    let budget = u64::from(engine.mission.budget);
    let first_units = primary.units(pool);
    let windows = ledger.usage.windows(pool, original)?;

    // A meter can go stale well before its period resets. Group expiry,
    // the first window change and reading validity all matter for this view.
    let balances = ledger.balances(pool, at);
    let horizon = |writer: &str| -> Result<Option<u64>> {
        Ok(ledger
            .usage
            .windows(pool, writer)?
            .into_iter()
            .filter_map(|key| balances[key]["valid_until"].as_u64())
            .chain(ledger.usage.priority(pool, writer, at))
            .min())
    };
    let mut primary_end = horizon(original)?;
    for reader in &primary.readers {
        primary_end = primary_end.into_iter().chain(horizon(reader)?).min();
    }
    let mut recheck = primary_end;

    // Stage readers as one concurrent wave. The writer can reuse their slots,
    // but their charges and the cost of the stopped dispatch are permanent.
    let mut stopped = ledger.clone();
    stopped.stage_at(pool, &primary.readers, at)?;
    stopped.stage_at(pool, std::slice::from_ref(original), at)?;
    stopped.pause_group(pool, original, None, at);

    let mut alternatives = Map::new();
    let mut eligible_groups = BTreeSet::new();
    for (name, action) in &pool.actions {
        let writer = &action.writer;
        // Only reuse the initial plan's authorized, affordable, probed routes.
        // Do not issue more probes or infer a route from a failed check.
        if writer == original || choice.excluded.contains_key(name) {
            continue;
        }
        let resource = &pool.resources[writer];
        let units = first_units + u64::from(resource.units);
        let end = primary_end.into_iter().chain(horizon(writer)?).min();
        let scopes = ledger.usage.windows(pool, writer)?;
        let shares: Vec<_> = windows.intersection(&scopes).collect();
        let mut reasons = Vec::new();
        if &resource.group == account {
            reasons.push("same_account");
        } else if !shares.is_empty() {
            // Different accounts can still fail together on a shared grant.
            reasons.push("shared_window");
        }
        if !action.accepts_reviews_from(primary) {
            reasons.push("required_reviews");
        }
        if units > budget {
            reasons.push("mission_budget");
        }
        if &resource.group != account
            && stopped
                .clone()
                .stage_at(pool, std::slice::from_ref(writer), at)
                .is_err()
        {
            reasons.push("capacity");
        }
        if reasons.is_empty() {
            eligible_groups.insert(&resource.group);
            recheck = recheck.into_iter().chain(end).min();
        }
        alternatives.insert(name.clone(), json!({
            "writer":writer, "group":resource.group, "units":units, "extra_units":units.saturating_sub(budget),
            "shares":shares, "reasons":reasons, "recheck_by":end,
        }));
    }
    let uncovered = eligible_groups.is_empty();
    let mut projection = json!({
        "writer":original,"group":account,"reviews":primary.readers.len(),"first_units":first_units,
        "budget":budget,"eligible_groups":eligible_groups,"alternatives":alternatives,"recheck_by":recheck,
    });
    if uncovered {
        let detail = if alternatives.is_empty() {
            "No other actions are available in this plan. Inspect excluded, change the pool or mission, and run spool plan again."
        } else {
            "Inspect the reasons in alternatives, change the pool or mission, and run spool plan again."
        };
        let next = format!("No independent group can take over if {original} is lost. {detail}");
        projection["next"] = json!(next);
    }
    Ok(projection)
}
