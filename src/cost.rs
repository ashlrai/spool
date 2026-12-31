//! What a job takes from each account, in what that account is paid with: a share of a
//! plan, money, or the time and the memory of a computer. People, the leader and other
//! agents read the same sentence. What nobody measured is not known, and it says so.
use crate::{
    compute, holdings, leftover, outcomes, show,
    spec::Pool,
    storage,
    trace::{long, many},
};
use serde_json::{Value, json};
use std::path::Path;

/// Fewer jobs say little about their share, because people use the same plan.
pub(crate) const ENOUGH: f64 = 5.0;

/// Adds it to the rows that `holdings::list` made.
pub(crate) fn add(pool: &Pool, state: &Path, at: u64, accounts: &mut Value) {
    let mut history = outcomes::History::default();
    // Without it nothing is known, and that is what each sentence says.
    let _ = history.refresh(state);
    let levels = leftover::load(state);
    let machines = compute::History::for_route(state, pool).unwrap_or_default();
    let mut shelves = storage::Shelves::new(pool, state);
    for account in accounts.as_array_mut().into_iter().flatten() {
        let ids = account["workers"].as_array().into_iter().flatten();
        let ids: Vec<_> = ids.filter_map(Value::as_str).collect();
        let (jobs, since) = history.of(&ids, at);
        // An average, and how many jobs it is from.
        let average = |all: Vec<u64>| {
            let sum: u64 = all.iter().sum();
            Some((sum.checked_div(all.len() as u64)?, all.len() as u64))
        };
        let ms = average(jobs.iter().map(|job| job.ms).collect());
        let money = average(jobs.iter().filter_map(|job| job.micro_usd).collect());
        // The plan is the longest limit that holds for all of its workers. Of several, the
        // first has the plainest name, and the others are for one model.
        let limits = account["limits"].as_array().into_iter().flatten().rev();
        let whole = limits.filter(|l| l["only_for"].is_null() && l["id"] != holdings::OWN);
        let whole = whole.filter_map(|l| l["id"].as_str());
        let limit = whole.max_by_key(|id| holdings::length(pool, id));
        let took = limit.and_then(|id| {
            let times: Vec<_> = jobs.iter().map(|job| job.worked()).collect();
            let (bps, seen) =
                leftover::took(levels.get(id)?, holdings::length(pool, id), since, &times);
            (seen >= ENOUGH).then(|| (bps / seen / 100.0, seen.round() as u64))
        });
        let share = took.map(|(share, _)| share).filter(|share| *share > 0.0);
        let plan = limit.map_or("this plan".into(), |id| holdings::called(pool, id));
        let kind = account["kind"].as_str().unwrap_or_default();
        let own = matches!(kind, "Local model" | "Computer");
        let local = if kind == "Local model" { &ids[..] } else { &[] };
        // What a server held in all says something about a model only if there is no other one.
        let alone = (local.len() == 1).then(|| machines.held(pool.resources[local[0]].computer()?));
        let size = |id: &&str| {
            let model = shelves.behind(id);
            let memory = model.and_then(|model| model.memory_bytes);
            let mut size = json!({"disk_bytes":model.map(|model| model.bytes),
                "memory_bytes":memory.or(alone.flatten())});
            show::trim(&mut size);
            size.as_object()
                .is_some_and(|size| !size.is_empty())
                .then(|| ((*id).to_owned(), size))
        };
        let sizes: serde_json::Map<_, _> = local.iter().filter_map(size).collect();
        let first = ids.first().filter(|_| own);
        let model = first.and_then(|id| shelves.behind(id));
        let disk = model.map(|model| model.bytes);
        // Only Ollama tells it of the model itself.
        let memory = model.and_then(|model| model.memory_bytes);
        let memory = memory.or_else(|| machines.held(pool.resources[*first?].computer()?));
        let from = |jobs| many(jobs, "job");
        let of = |n: Option<(u64, u64)>| n.map(|(_, jobs)| jobs);
        let (says, jobs) = match (kind, account["mark"].as_str()) {
            (_, Some("claude-duet")) => {
                let says = "A task takes from its own credit while there is some, then from \
                    the Claude plan. How much is not known.";
                (says.into(), None)
            }
            (_, Some("chatgpt-dot")) => {
                let says = "A task takes from a limit at OpenAI that nobody can read. How \
                    much is not known.";
                (says.into(), None)
            }
            ("API key" | "API credit" | "Organization", _) => {
                let says = match money {
                    Some((money, jobs)) => {
                        format!(
                            "A job costs about {}, from {}.",
                            show::usd(money),
                            from(jobs)
                        )
                    }
                    None => "What a job costs is not known yet.".into(),
                };
                (says, of(money))
            }
            _ if own => {
                let time = match ms {
                    Some((ms, jobs)) => format!(
                        "A job keeps the computer busy for about {}, from {}.",
                        long(ms),
                        from(jobs)
                    ),
                    None => "How long a job keeps the computer busy is not known yet.".into(),
                };
                let size = match (memory.map(show::size), disk.map(show::size)) {
                    _ if kind == "Computer" => String::new(),
                    (None, None) => {
                        " How much memory and disk its model takes is not known.".into()
                    }
                    (held, disk) => {
                        let held = held.map_or(
                            "How much memory its model takes is not known.".into(),
                            |held| format!("Its model server held {held} of memory."),
                        );
                        let disk = disk.map_or("The size on disk is not known.".into(), |disk| {
                            format!("The model takes {disk} on disk.")
                        });
                        format!(" {held} {disk}")
                    }
                };
                (time + &size, of(ms))
            }
            _ => {
                let says = match (took, share.map(percent)) {
                    (Some((_, jobs)), Some(share)) => {
                        let jobs = from(jobs);
                        format!("A job takes at most about {share} of {plan}, from {jobs}.")
                    }
                    (Some((_, jobs)), None) => {
                        let jobs = from(jobs);
                        format!("{jobs} took too little of {plan} to see it in its readings.")
                    }
                    (None, _) => format!("What a job takes of {plan} is not known yet."),
                };
                (says, took.map(|(_, jobs)| jobs))
            }
        };
        let mut cost = json!({
            "says":says, "jobs":jobs, "limit":share.and(limit),
            "percent_per_job":share.map(|share| (share * 1000.0).round() / 1000.0),
            "micro_usd_per_job":money.map(|(money, _)| money),
            "seconds_per_job":ms.map(|(ms, _)| ms.div_ceil(1000)),
            "memory_bytes":memory, "disk_bytes":disk,
        });
        show::trim(&mut cost);
        account["cost"] = cost;
        if !sizes.is_empty() {
            account["sizes"] = Value::Object(sizes);
        }
    }
}

fn percent(share: f64) -> String {
    match share {
        ..0.01 => "0.01%".into(),
        ..1.0 => format!("{share:.2}%"),
        _ => format!("{share:.1}%"),
    }
}

#[cfg(test)]
mod tests;
