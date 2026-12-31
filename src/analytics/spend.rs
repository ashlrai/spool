//! What the work cost: tokens, and dollars at the makers' public prices. Work that
//! a plan includes, credits and money paid with a key each have a sum of their own.
use super::{Call, DAY, Detail, Whole, row};
use crate::{
    credit,
    models::name::{key, noted},
    prices::{Used, cost},
    queue::improve::closed,
    show::usd,
    spec::{Map, identifier},
};
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, HashMap},
    path::Path,
};

/// Sums by name. One that no tool told is missing, which is not the same as zero.
type Sums = BTreeMap<&'static str, u64>;

fn add(to: &mut Sums, from: &Sums) {
    for (name, n) in from {
        *to.entry(name).or_default() += n;
    }
}

/// One change that passed, and its lines where the record says them.
fn finished(added: Option<u64>, removed: Option<u64>) -> Sums {
    let mut sums = Sums::from([("finished", 1)]);
    sums.extend(added.map(|n| ("added_lines", n)));
    sums.extend(added.map(|_| ("counted", 1)));
    sums.extend(removed.map(|n| ("removed_lines", n)));
    sums
}

/// How a call ends that brought nothing.
const LOST: [&str; 3] = ["failed_check", "bad_answer", "no_answer"];
/// Who pays for a call.
const PAID: [&str; 3] = ["included_micro_usd", "credit_micro_usd", "paid_micro_usd"];

/// Counts a call once however many of its models have no price. True if one has none.
fn settle(call: &mut Sums) -> bool {
    let priced = PAID.iter().any(|name| call.contains_key(name));
    let unpriced = call.get_mut("unpriced_calls").map(|n| *n = 1).is_some();
    if unpriced && !priced && call.contains_key("finished") {
        call.insert("unpriced_finished", 1);
    }
    unpriced
}

/// What only a whole row can say: how much of the input came from the cache, what each
/// job that passed took, with the tries that failed, and how many lines it changed. The
/// money is at API prices, whoever paid.
fn finish(sums: &mut Sums) {
    let part = |name| sums.get(name).copied().unwrap_or_default();
    let all = part("input_tokens") + part("cached_tokens") + part("written_tokens");
    let share = (part("cached_tokens") * 10_000).checked_div(all);
    if let Some(share) = share.filter(|_| sums.contains_key("cached_tokens")) {
        sums.insert("from_cache_bps", share);
    }
    // A job without a price would make the others look cheaper.
    let unpriced = sums.remove("unpriced_finished").unwrap_or_default();
    let money: Vec<_> = PAID.iter().filter_map(|name| sums.get(name)).collect();
    let finished = sums.get("finished").map(|n| n - unpriced);
    if let Some(finished) = finished.filter(|n| *n > 0 && !money.is_empty()) {
        let all: u64 = money.into_iter().sum();
        sums.insert("per_finished_micro_usd", all / finished);
    }
    // An older record does not say how many lines a change has.
    let counted = sums.remove("counted").unwrap_or_default();
    for (name, each) in [
        ("added_lines", "per_finished_added_lines"),
        ("removed_lines", "per_finished_removed_lines"),
    ] {
        let lines = sums.get(name).and_then(|n| n.checked_div(counted));
        sums.extend(lines.map(|n| (each, n)));
    }
}

/// What one of those that `name` counts took on average.
fn each(mut sums: Sums, name: &'static str) -> Option<Sums> {
    let count = sums.remove(name).filter(|n| *n > 0)?;
    sums.retain(|name, _| !["calls", "finished", "counted"].contains(name));
    for sum in sums.values_mut() {
        *sum /= count;
    }
    sums.insert(name, count);
    Some(sums)
}

/// Keep the list-price estimates for the three billing classes separate.
fn money(sums: &Sums) -> String {
    let words = [
        ("about ", " at API prices, included in your plans"),
        ("about ", " from credits"),
        ("about ", " with API keys at API prices"),
    ];
    let said = PAID.iter().zip(words);
    let said = said
        .filter_map(|(name, (about, how))| Some(format!("{about}{}{how}", usd(*sums.get(name)?))));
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
    /// What the pieces of each split job took, of which kind it is, and whether all is known.
    split: Map<(Option<String>, Sums, bool)>,
}

impl Spend {
    /// The calls of one run in the time of the report, and those from before it. Only the
    /// first ones are in the sums, but what the run took in the end is all of it. An answer
    /// of the leader costs something and is no finished change.
    pub(super) fn add(&mut self, calls: &[Call], earlier: &[Call], lead: bool, full: &mut bool) {
        let Some(call) = calls.first() else {
            return;
        };
        let (mut all, gap) = self.count(calls, lead, full);
        let (before, unknown) = Self::default().count(earlier, lead, full);
        add(&mut all, &before);
        if let Some(whole) = call.piece_of.clone().filter(|_| !lead) {
            let (family, sums, known) = self.split.entry(whole).or_insert_with(|| {
                let kind = call.family.clone();
                (kind, Sums::new(), true)
            });
            family.clone_from(&call.family);
            add(sums, &all);
            *known &= !gap && !unknown;
            return;
        }
        if !gap
            && !lead
            && !unknown
            && let (Some(family), Some(end)) = (&call.family, &call.ended)
            && let Some(row) = row(&mut self.known, family.clone(), full)
        {
            add(row, &all);
            self.runs.insert(end.run.clone(), all);
        }
    }

    /// Adds these calls to all sums. Says what they took, and whether something of it is
    /// unknown.
    fn count(&mut self, calls: &[Call], lead: bool, full: &mut bool) -> (Sums, bool) {
        let (mut all, mut gap) = (Sums::new(), false);
        for call in calls {
            let lost = Detail::default();
            let (event, end) = match &call.ended {
                Some(end) => (end.event.as_str(), &end.detail),
                None if call.gone => ("unknown", &lost),
                // It still works, so nobody knows yet.
                None => {
                    gap = true;
                    continue;
                }
            };
            let outcome = match event {
                _ if call.verified => "passed",
                _ if call.check.is_some() => "failed_check",
                "reply" => "answered",
                "edit_rejected" | "proposal_rejected" => "bad_answer",
                // It goes on with the answer of the person.
                "asked" => "asked",
                _ => "no_answer",
            };
            let refused = credit::refused(event, end.stage.as_deref());
            let mut base = Sums::from([("calls", 1)]);
            let counts = call.verified && !lead && call.piece_of.is_none();
            if let Some(check) = call.check.as_ref().filter(|_| counts) {
                add(&mut base, &finished(check.added, check.removed));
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
            let told = if split { &end.used[..] } else { &total };
            for used in told {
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
                    // Nobody sends a bill for a token of your own computer.
                    (Some("local"), _) => Ok(None),
                    // Nor for a call that nobody took.
                    (_, None) if refused => Ok(None),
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
                    Ok(money) => {
                        parts.extend(money);
                        let lost = money.filter(|_| LOST.contains(&outcome));
                        parts.extend(lost.map(|(_, n)| ("lost_micro_usd", n)));
                    }
                    Err(why) => {
                        parts.insert("unpriced_calls", 1);
                        if let Some(row) = row(&mut self.unpriced, why, full) {
                            add(row, &parts);
                        }
                    }
                }
                add(&mut whole, &parts);
                if let Some(model) = used.model {
                    // A helper has an effort of its own, which nobody tells.
                    let same = |id: &String| key(id) == key(&model);
                    let own = told.len() == 1 || end.model.as_ref().is_some_and(same);
                    let effort = end.effort.clone();
                    let effort = effort.filter(|e| own && identifier(e).is_ok());
                    let model = model.strip_suffix("[1m]").unwrap_or(&model).to_owned();
                    if let Some(row) = row(&mut self.models, (model, effort, used.fast), full) {
                        // The job is not the work of a helper.
                        let mut one = Sums::from([("calls", 1)]);
                        if own {
                            one = base.clone();
                        }
                        add(&mut one, &parts);
                        settle(&mut one);
                        add(row, &one);
                    }
                }
            }
            gap |= settle(&mut whole);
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
        (all, gap)
    }

    /// What it took to land a change where a project improves itself, with the
    /// reviews and with all that did not land.
    fn landed(&self, state: &Path) -> Option<Sums> {
        let (mut sums, mut paid) = (Sums::new(), BTreeSet::new());
        for (landed, jobs) in closed(state) {
            let runs = jobs
                .iter()
                .map(|job| self.runs.get(&format!("q-{job}")).cloned());
            let Some(mut runs) = runs.collect::<Option<Vec<_>>>() else {
                continue;
            };
            // No other lines came into the project.
            for run in &mut runs[usize::from(landed)..] {
                run.retain(|name, _| !name.ends_with("_lines"));
            }
            // One review can be about many changes, and still costs once.
            for (job, run) in jobs.into_iter().zip(&mut runs) {
                if !paid.insert(job) {
                    run.clear();
                }
            }
            runs.push(Sums::from([("landed", landed.into())]));
            runs.iter().for_each(|run| add(&mut sums, run));
        }
        each(sums, "landed")
    }

    /// For a person. Empty where nothing cost money.
    pub(super) fn summary(&self) -> String {
        let mut lost = Sums::new();
        for outcome in LOST {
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
        summary.join(" ")
    }

    /// Counts each split job as the one change that it is, once all its pieces are in.
    fn join(&mut self, wholes: &Map<Whole>) {
        for (id, (family, mut sums, known)) in std::mem::take(&mut self.split) {
            let whole = wholes.get(&id);
            let mut known = known;
            if let Some(whole) = whole {
                let mut change = finished(whole.added, whole.removed);
                add(&mut sums, &change);
                known &= whole.added.is_some();
                // Without a price of all its pieces it would make the others look cheaper.
                if sums.contains_key("unpriced_calls") {
                    change.insert("unpriced_finished", 1);
                }
                let jobs = family.as_ref().and_then(|kind| self.jobs.get_mut(kind));
                let day = self.days.entry(whole.at / DAY * DAY).or_default();
                let rows = jobs.into_iter().chain(self.outcomes.get_mut("passed"));
                rows.chain([day, &mut self.total])
                    .for_each(|row| add(row, &change));
            }
            if known && let Some(family) = family {
                add(self.known.entry(family).or_default(), &sums);
                self.runs.insert(format!("q-{id}"), sums);
            }
        }
    }

    pub(super) fn report(mut self, state: &Path, wholes: &Map<Whole>, all: bool) -> Value {
        self.join(wholes);
        let summary = self.summary();
        let tables = [&mut self.accounts, &mut self.jobs, &mut self.outcomes];
        let rows = tables.into_iter().flat_map(|table| table.values_mut());
        let rows = rows.chain(self.models.values_mut());
        let rows = rows.chain(self.days.values_mut());
        rows.chain([&mut self.total]).for_each(finish);
        let landed = self.landed(state);
        let mut models: Vec<_> = self.models.into_iter().collect();
        models.sort_by_key(|(_, sums)| Reverse(sums.get("tokens").copied()));
        let models = models.into_iter().map(|((model, effort, fast), sums)| {
            let mut row = json!(sums);
            row["model"] = json!(model);
            row["effort"] = json!(effort);
            row["fast"] = json!(fast.then_some(true));
            // One name for people, and the exact ID for a program.
            let names = noted(&row).unwrap_or_default();
            row["name"] = names["words"].clone();
            row["mark"] = names["mark"].clone();
            row
        });
        let finished = self.known.into_iter();
        let finished = finished.filter_map(|(kind, sums)| Some((kind, each(sums, "finished")?)));
        let days = self.days.into_iter().map(|(day, mut sums)| {
            sums.insert("day_start", day);
            sums
        });
        json!({
            "summary": summary,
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
