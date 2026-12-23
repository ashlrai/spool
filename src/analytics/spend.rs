//! What the work cost: tokens, and dollars at the makers' public prices. Work that
//! a plan includes, credits and money paid with a key each have a sum of their own.
use super::{Call, DAY, row};
use crate::{
    prices::{Used, cost},
    queue::open_receipt,
    show::usd,
    spec::{Map, identifier},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap},
    fs,
    path::Path,
};

/// Sums by name. One that no tool told is missing, which is not the same as zero.
type Sums = BTreeMap<&'static str, u64>;

fn add(to: &mut Sums, from: &Sums) {
    for (name, n) in from {
        *to.entry(name).or_default() += n;
    }
}

/// How much of the input came from the cache.
fn share(sums: &mut Sums) {
    let part = |name| sums.get(name).copied().unwrap_or_default();
    let all = part("input_tokens") + part("cached_tokens") + part("written_tokens");
    let share = (part("cached_tokens") * 10_000).checked_div(all);
    if let Some(share) = share.filter(|_| sums.contains_key("cached_tokens")) {
        sums.insert("from_cache_bps", share);
    }
}

/// What one of those that `name` counts took on average.
fn each(mut sums: Sums, name: &'static str) -> Option<Sums> {
    let count = sums.remove(name).filter(|n| *n > 0)?;
    sums.retain(|name, _| !["calls", "finished"].contains(name));
    for sum in sums.values_mut() {
        *sum /= count;
    }
    sums.insert(name, count);
    Some(sums)
}

/// An estimate and money that was paid are never one number.
fn money(sums: &Sums) -> String {
    let said = [
        (
            "included_micro_usd",
            "about ",
            " at API prices, included in your plans",
        ),
        ("credit_micro_usd", "about ", " from credits"),
        ("paid_micro_usd", "", " paid with keys"),
    ];
    let said = said
        .into_iter()
        .filter_map(|(name, about, how)| Some(format!("{about}{}{how}", usd(*sums.get(name)?))));
    said.collect::<Vec<_>>().join("; ")
}

#[derive(Default)]
pub(super) struct Spend {
    total: Sums,
    accounts: Map<Sums>,
    models: BTreeMap<(String, Option<String>, bool), Sums>,
    jobs: Map<Sums>,
    outcomes: Map<Sums>,
    days: BTreeMap<u64, Sums>,
    /// By the reason why nobody knows their price.
    unpriced: Map<Sums>,
    /// Only runs of which all is known, so that an average over them is right: by
    /// the kind of job, and each of them.
    known: Map<Sums>,
    runs: HashMap<String, Sums>,
}

impl Spend {
    pub(super) fn add(&mut self, calls: &[Call], full: &mut bool) {
        let (mut all, mut gap) = (Sums::new(), false);
        for call in calls {
            // It still works, so nobody knows yet.
            let Some(end) = &call.ended else {
                gap = true;
                continue;
            };
            let outcome = match end.event.as_str() {
                _ if call.verified => "passed",
                _ if call.check.is_some() => "failed_check",
                "reply" => "answered",
                "edit_rejected" | "proposal_rejected" => "bad_answer",
                _ => "no_answer",
            };
            let end = &end.detail;
            let mut base = Sums::from([("calls", 1)]);
            if let Some(check) = call.check.as_ref().filter(|_| call.verified) {
                base.insert("finished", 1);
                base.extend(check.added.map(|n| ("added_lines", n)));
                base.extend(check.removed.map(|n| ("removed_lines", n)));
                // An older record does not say it.
                gap |= check.added.is_none();
            }
            let mut whole = base.clone();
            let split = !end.used.is_empty();
            // Without the parts of its tokens, a call still has a model.
            let total = [Used {
                model: end.model.clone(),
                fast: end.fast,
                ..Used::default()
            }];
            for used in if split { &end.used[..] } else { &total } {
                let Some(mut used) = used.clone().clean() else {
                    continue;
                };
                // The pool can say which one a worker has when its tool does not.
                used.model = used.model.or_else(|| call.route.model.clone());
                let tokens = match split {
                    true => Some(used.tokens()),
                    false => end.tokens.map(u64::from),
                };
                let price = |name| cost(&used, call.at).map(|n| Some((name, n)));
                let price = match (call.route.billing.as_deref(), tokens) {
                    // A computer of your own takes no money for a token.
                    (Some("local"), _) => Ok(None),
                    (_, None) => Err("The tool told nothing.".into()),
                    _ if !split => Err("The tool told only a total.".into()),
                    (Some("api"), _) => price("paid_micro_usd"),
                    (Some("credit"), _) => price("credit_micro_usd"),
                    (Some(_), _) => price("included_micro_usd"),
                    (None, _) => Err("The record does not say who paid.".into()),
                };
                let parts = [
                    ("tokens", tokens),
                    ("input_tokens", used.input),
                    ("cached_tokens", used.cached),
                    ("written_tokens", used.written),
                    ("output_tokens", used.output),
                    ("thinking_tokens", used.thinking),
                ];
                let parts = parts.into_iter().filter_map(|(name, n)| Some((name, n?)));
                let mut parts: Sums = parts.collect();
                match price {
                    Ok(money) => parts.extend(money),
                    Err(why) => {
                        parts.insert("unpriced_calls", 1);
                        if let Some(row) = row(&mut self.unpriced, why, full) {
                            add(row, &parts);
                        }
                    }
                }
                add(&mut whole, &parts);
                if let Some(model) = used.model {
                    let model = model.strip_suffix("[1m]").unwrap_or(&model).to_owned();
                    let effort = end.effort.clone().filter(|e| identifier(e).is_ok());
                    if let Some(row) = row(&mut self.models, (model, effort, used.fast), full) {
                        add(row, &base);
                        add(row, &parts);
                    }
                }
            }
            if let Some(n) = whole.get_mut("unpriced_calls") {
                (*n, gap) = (1, true);
            }
            for (table, key) in [
                (&mut self.accounts, call.route.group.as_ref()),
                (&mut self.jobs, call.family.as_ref()),
                (&mut self.outcomes, Some(&outcome.to_owned())),
            ] {
                if let Some(row) = key.and_then(|key| row(table, key.clone(), full)) {
                    add(row, &whole);
                }
            }
            add(self.days.entry(call.at / DAY * DAY).or_default(), &whole);
            add(&mut self.total, &whole);
            add(&mut all, &whole);
        }
        if let Some(call) = calls.first().filter(|_| !gap)
            && let (Some(family), Some(end)) = (&call.family, &call.ended)
            && let Some(row) = row(&mut self.known, family.clone(), full)
        {
            add(row, &all);
            self.runs.insert(end.run.clone(), all);
        }
    }

    /// What it took to land a change where a project improves itself, with the
    /// reviews and with all that did not land.
    fn landed(&self, state: &Path) -> Option<Sums> {
        #[derive(Deserialize)]
        struct Progress {
            log: Vec<Change>,
        }
        #[derive(Deserialize)]
        struct Change {
            job: String,
            judge: Option<String>,
            state: String,
        }
        let mut sums = Sums::new();
        for dir in fs::read_dir(state.join("improve")).ok()?.flatten() {
            let file = open_receipt(&dir.path().join("progress.json")).ok();
            let progress = file.and_then(|file| serde_json::from_reader(file).ok());
            for change in progress.map_or(vec![], |p: Progress| p.log) {
                // It may still land.
                if ["writing", "judging", "landing"].contains(&change.state.as_str()) {
                    continue;
                }
                let jobs = [Some(change.job), change.judge].into_iter().flatten();
                let runs = jobs.map(|job| self.runs.get(&format!("q-{job}")).cloned());
                let Some(mut runs) = runs.collect::<Option<Vec<_>>>() else {
                    continue;
                };
                // No other lines came into the project.
                let landed = usize::from(change.state == "landed");
                for run in &mut runs[landed..] {
                    run.retain(|name, _| !name.ends_with("_lines"));
                }
                runs.push(Sums::from([("landed", landed as u64)]));
                runs.iter().for_each(|run| add(&mut sums, run));
            }
        }
        each(sums, "landed")
    }

    pub(super) fn report(mut self, state: &Path, all: bool) -> Value {
        let mut lost = Sums::new();
        for outcome in ["failed_check", "bad_answer", "no_answer"] {
            add(
                &mut lost,
                self.outcomes.get(outcome).unwrap_or(&Sums::new()),
            );
        }
        let mut summary = vec![];
        for (what, sums) in [("Cost", &self.total), ("For nothing", &lost)] {
            let money = money(sums);
            if !money.is_empty() {
                summary.push(format!("{what}: {money}."));
            }
        }
        if let Some(n) = self.total.get("unpriced_calls") {
            let calls = self.total["calls"];
            summary.push(format!("Without a price: {n} of {calls} calls."));
        }

        let tables = [&mut self.accounts, &mut self.jobs, &mut self.outcomes];
        let rows = tables.into_iter().flat_map(|table| table.values_mut());
        let rows = rows.chain(self.models.values_mut());
        let rows = rows.chain(self.days.values_mut());
        rows.chain([&mut self.total]).for_each(share);
        let landed = self.landed(state);
        let mut models: Vec<_> = self.models.into_iter().collect();
        models.sort_by_key(|(_, sums)| Reverse(sums.get("tokens").copied()));
        let models = models.into_iter().map(|((model, effort, fast), sums)| {
            let mut row = json!(sums);
            row["model"] = json!(model);
            row["effort"] = json!(effort);
            row["fast"] = json!(fast.then_some(true));
            row
        });
        let finished = self.known.into_iter();
        let finished = finished.filter_map(|(kind, sums)| Some((kind, each(sums, "finished")?)));
        let days = self.days.into_iter().map(|(day, mut sums)| {
            sums.insert("day_start", day);
            sums
        });
        json!({
            "summary": summary.join(" "),
            "total": self.total,
            "accounts": self.accounts,
            "models": models.collect::<Vec<_>>(),
            "jobs": self.jobs,
            "outcomes": self.outcomes,
            "per_finished_change": finished.collect::<Map<_>>(),
            "per_landed_change": landed,
            "unpriced": self.unpriced,
            "days": all.then(|| days.collect::<Vec<_>>()),
        })
    }
}
