//! Which job a free place takes. While all places are busy, one gets free at a time, and its
//! agent would get the first job in line, however badly it does that. So a job can let one
//! behind it go first that this agent does much better, compared with the others.
use super::*;
use crate::outcomes::{Costs, History};

/// So many jobs behind the first one that could start are looked at, of so many in line.
const NEAR: usize = 12;
pub(super) const LINE: usize = 64;
/// No more than this many go before one that waited longer.
const PASSED: usize = 12;
const DAY_NS: u64 = 86_400 * 1_000_000_000;

#[derive(Default)]
pub(super) struct Suits {
    missions: Map<Option<Mission>>,
    /// What each kind of job costs each team. It counts for one round.
    costs: Map<Option<Costs>>,
    /// How many jobs went before each of them.
    passed: Map<usize>,
    /// The job that goes first now.
    pub(super) first: Option<String>,
}

/// Jobs of one plan, and those of the loops, stay in the order that they came in.
fn line<'a>(e: &'a Entry, family: &str) -> Option<&'a str> {
    let looped = family.split('-').next() == Some("improve");
    e.plan.as_deref().or(looped.then_some("improve"))
}

impl Suits {
    pub(super) fn round(&mut self, waiting: &BTreeSet<&str>) {
        self.costs.clear();
        self.missions.retain(|id, _| waiting.contains(id.as_str()));
        self.passed.retain(|id, _| waiting.contains(id.as_str()));
    }

    /// Whether this job lets another one go first, of those `behind` it that could start.
    /// Nothing that somebody put in order changes its place: a job with a priority or put
    /// first, one that an agent has worked on, a plan, and what a loop writes.
    pub(super) fn aside<'a>(
        &mut self,
        queue: &Queue,
        (engine, choice, costs): (&Engine, &Choice, &Costs),
        (history, all, open, ledger): (&History, &Pool, &[pick::Way], &Ledger),
        (e, behind): (&Entry, impl Iterator<Item = &'a Entry>),
        at: u64,
    ) -> bool {
        let (pool, me) = (engine.pool, &choice.action);
        if !engine.plan(&pool.actions[me]) {
            return false;
        }
        // The time of a good result here, as a part of what the best of the others takes.
        let part = |mission: &Mission, costs: &Costs| {
            let may = |id: &String| {
                let writer = &pool.actions[id].writer;
                mission.permits(writer, &pool.resources[writer]) && !ledger.off.contains(writer)
            };
            let others = pool
                .actions
                .iter()
                .filter(|(id, a)| *id != me && engine.plan(a) && costs.delivers(id) && may(id));
            let best = others.map(|(id, _)| costs.ms[id]).min()?;
            may(me).then(|| costs.ms[me] as f64 / best.max(1) as f64)
        };
        let Some(mine) = part(engine.mission, costs) else {
            return false;
        };
        let passed = &self.passed;
        let stays = |e: &Entry| {
            let old = (at * 1_000_000_000).saturating_sub(e.submitted_ns) >= DAY_NS;
            !e.leaves_last() || old || passed.get(&e.id).is_some_and(|n| *n >= PASSED)
        };
        if stays(e) {
            return false;
        }
        let mut lines = BTreeSet::from_iter(line(e, &engine.mission.family));
        let mut seen = vec![e];
        let mut best: Option<(f64, usize)> = None;
        let behind = behind.filter(|next| next.binding.is_none() && next.ordinary());
        for next in behind.take(NEAR) {
            let read = || read(&queue.path(&next.id).join("mission.json")).ok();
            let mission = self.missions.entry(next.id.clone()).or_insert_with(read);
            let Some(mission) = mission else {
                continue;
            };
            let kind = &mission.family;
            let costs = self.costs.entry(kind.clone()).or_insert_with(|| {
                let picked = history.picked(all, open, ledger, kind, (at, true));
                history.costs(&outcomes::ways(&picked, ledger), kind, at)
            });
            let own = line(next, kind).is_none_or(|line| lines.insert(line));
            let costs = costs.as_ref().filter(|costs| own && costs.delivers(me));
            if let Some(part) = costs.and_then(|costs| part(mission, costs))
                && part < best.map_or(0.8 * mine, |(best, _)| best)
            {
                best = Some((part, seen.len()));
            }
            seen.push(next);
            if stays(next) {
                break;
            }
        }
        let Some((_, n)) = best else {
            return false;
        };
        for e in &seen[..n] {
            *self.passed.entry(e.id.clone()).or_default() += 1;
        }
        self.first = Some(seen[n].id.clone());
        true
    }
}
