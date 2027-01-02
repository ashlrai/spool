//! Choose a first writer without counting the same spare slot or balance
//! for several waiting jobs. Only the head is ever claimed.
use super::*;
use crate::{
    engine::called,
    pace::{self, Limit},
    store::Staging,
};
use std::{collections::BTreeMap, ptr, slice};

const LOOKAHEAD: usize = 8;
const MAX_PEERS: usize = 64;
const MAX_ENTRIES: usize = 1024;
const MAX_STATES: usize = 256;
const MAX_COLUMNS: usize = 512;

pub(super) struct Lookahead<'a> {
    pub entries: &'a [Entry],
    pub slots: usize,
    /// The job that let this one go first.
    pub before: Option<&'a str>,
}

// Columns are assigned as limits are encountered. A state stores only what
// this hypothetical wave consumes, independent of the size of the live ledger.
#[derive(Default)]
struct Columns(BTreeMap<Limit, usize>);

#[derive(PartialEq)]
struct Debit {
    index: usize,
    available: u64,
    cost: u64,
}

impl Columns {
    fn encode(&mut self, costs: Vec<(Limit, u64, u64)>) -> Vec<Debit> {
        costs
            .into_iter()
            .map(|(key, available, cost)| {
                let next = self.0.len();
                Debit {
                    index: *self.0.entry(key).or_insert(next),
                    available,
                    cost,
                }
            })
            .collect()
    }
}

// Equivalent residual capacity has identical future options. Keep the
// preferred head writer for every distinct outcome.
type States = BTreeMap<Vec<u64>, usize>;

fn extend(states: &States, options: &[Vec<Debit>], columns: usize) -> Option<States> {
    let mut next = States::new();
    for (spent, &head) in states {
        for action in options {
            if action.iter().any(|d| {
                d.available
                    .saturating_sub(spent.get(d.index).copied().unwrap_or(0))
                    < d.cost
            }) {
                continue;
            }
            let mut usage = spent.clone();
            usage.resize(columns, 0);
            for d in action {
                usage[d.index] += d.cost;
            }
            let rank = next.entry(usage).or_insert(head);
            *rank = (*rank).min(head);
            // Never select a winner from a partially enumerated layer.
            if next.len() > MAX_STATES {
                return None;
            }
        }
    }
    Some(next)
}

// Only unclaimed work with a verified snapshot can influence another
// job. Neither a probe nor a collector is launched for a hypothetical peer.
fn candidates<'a>(
    queue: &Queue,
    task: &Task,
    pool: &'a Pool,
    permissions: &Permissions,
    ledger: &Ledger,
    open: &BTreeSet<*const Action>,
) -> Option<Vec<&'a Action>> {
    let peer = &task.entry;
    if peer.binding.is_some()
        || !matches!(peer.status, Status::Queued | Status::Blocked)
        || ledger.pending.contains_key(&peer.run)
        || run_dir(queue.state, &peer.run).ok()?.try_exists().ok()?
    {
        return None;
    }
    let mut all = task.candidates(pool, permissions).ok()?;
    all.retain(|action| open.contains(&ptr::from_ref(*action)));
    Some(all)
}

/// What the ledger lets begin now. One that is off or rests is no way out for a later job,
/// so nobody may count on it.
fn open(pool: &Pool, ledger: &Ledger, at: u64) -> BTreeSet<*const Action> {
    let others = ledger.occupancy(true);
    let begins = |action: &&Action| {
        let mut staged = Staging::default();
        let mut stage = |keys| staged.stage(ledger, pool, keys, at, &others);
        stage(&action.readers)
            .and_then(|()| stage(slice::from_ref(&action.writer)))
            .is_ok()
    };
    pool.actions
        .values()
        .filter(begins)
        .map(ptr::from_ref)
        .collect()
}

fn head_options<'a>(
    pool: &'a Pool,
    engine: &Engine,
    choice: &Choice,
    ledger: &Ledger,
    at: u64,
) -> (Vec<&'a String>, usize) {
    let selected = &pool.actions[&choice.action];
    let billing = |a: &Action| &pool.groups[&pool.resources[&a.writer].group].billing;
    let deadline = choice.pace.as_ref().and_then(|p| p.spend_by);
    let price = selected.units(pool);
    // Aliases with equal costs are one choice and must not crowd out others.
    let mut seen = BTreeSet::from([pace::costs(pool, ledger, at, selected)]);
    let default = pool
        .actions
        .get_key_value(&choice.action)
        .expect("chosen action")
        .0;
    let mut tied = vec![default];
    let mut later = Vec::new();
    for (id, a) in &pool.actions {
        if choice.excluded.contains_key(id)
            || !a.readers.is_empty()
            || billing(a) != billing(selected)
            || a.units(pool) > price
            || a.attempts(engine.mission) != selected.attempts(engine.mission)
            || !seen.insert(pace::costs(pool, ledger, at, a))
        {
            continue;
        }
        let end = pace::writer(pool, ledger, at, &a.writer).spend_by;
        if end == deadline && a.units(pool) == price {
            tied.push(id);
            if tied.len() == LOOKAHEAD {
                break;
            }
        } else if matches!(billing(a).as_str(), "subscription" | "credit")
            && let (Some(first), Some(other)) = (deadline, end)
            && other > first
        {
            later.push((other, a.units(pool), id));
        }
    }
    let same = tied.len();
    later.sort_unstable();
    tied.extend(
        later
            .into_iter()
            .take(LOOKAHEAD - same)
            .map(|(_, _, id)| id),
    );
    (tied, same)
}

impl Lookahead<'_> {
    pub(super) fn place(
        &self,
        queue: &Queue,
        engine: &Engine,
        choice: &mut Choice,
        ledger: &Ledger,
        at: u64,
    ) -> Result<()> {
        let pool = engine.pool;
        let selected = &pool.actions[&choice.action];
        if self.entries.is_empty()
            || self.slots < 2
            || !engine.permissions.all_in
            || choice.learning.is_some()
            || !selected.readers.is_empty()
        {
            return Ok(());
        }
        let (mut heads, same) = head_options(pool, engine, choice, ledger, at);
        if heads.len() < 2 {
            return Ok(());
        }
        let open = open(pool, ledger, at);
        let can_start = |actions: &[&Action]| {
            actions.iter().any(|a| {
                let costs = pace::costs(pool, ledger, at, a);
                let keys = || a.readers.iter().chain([&a.writer]);
                !costs.iter().any(|(_, left, cost)| left < cost)
                    && keys().all(|id| !ledger.off.contains(id))
                    && (!engine.permissions.live
                        || keys().all(|id| choice.observations.contains_key(id)))
                    && health::require(&choice.observations, engine.permissions, keys()).is_ok()
            })
        };
        // Count only runnable peers, but keep their queue positions for deadlines.
        let mut peers = self
            .entries
            .iter()
            .take(MAX_ENTRIES)
            .scan(0, |runnable, peer| {
                if *runnable == MAX_PEERS {
                    return None;
                }
                let task = Task::load(queue, peer.clone());
                let actions = task.as_ref().ok().and_then(|task| {
                    candidates(queue, task, pool, engine.permissions, ledger, &open)
                });
                // A damaged job is held at its turn. An intact, already started
                // job still prevents a later peer from covering a deadline.
                let skip = match &actions {
                    Some(all) if can_start(all) => {
                        *runnable += 1;
                        false
                    }
                    Some(_) => true,
                    None => task.is_err(),
                };
                Some((actions, skip))
            })
            .skip_while(|(_, skip)| *skip)
            .map(|(actions, _)| actions);
        let Some(first) = peers.next() else {
            return Ok(());
        };
        // A later deadline can serve the flexible head only if the very
        // next job can consume exactly the earlier account AND model
        // allowances now. A shared account alone does not prove that.
        if heads.len() > same {
            let selected_costs = pace::costs(pool, ledger, at, selected);
            let covered = first.as_ref().is_some_and(|actions| {
                actions.iter().any(|a| {
                    let costs = pace::costs(pool, ledger, at, a);
                    a.readers.is_empty()
                        && !costs.iter().any(|(_, left, cost)| left < cost)
                        && costs
                            .iter()
                            .map(|cost| &cost.0)
                            .eq(selected_costs.iter().map(|cost| &cost.0))
                        && !ledger.off.contains(&a.writer)
                        && health::require(
                            &choice.observations,
                            engine.permissions,
                            std::iter::once(&a.writer),
                        )
                        .is_ok()
                })
            });
            if !covered {
                heads.truncate(same);
            }
        }
        if heads.len() < 2 {
            return Ok(());
        }

        let mut columns = Columns::default();
        let mut states = States::new();
        for (rank, id) in heads.iter().enumerate() {
            let action = columns.encode(pace::costs(pool, ledger, at, &pool.actions[*id]));
            let mut usage = vec![0; columns.0.len()];
            for d in action {
                usage[d.index] = d.cost;
            }
            states.entry(usage).or_insert(rank);
        }
        if columns.0.len() > MAX_COLUMNS {
            return Ok(());
        }
        let mut fit = 1;
        let mut examined = 0;
        let mut limited = false;
        for (position, actions) in std::iter::once(first).chain(peers).enumerate() {
            if position == 1 && fit == 1 && heads.len() > same {
                // A failed capacity test or expired probe on the immediate
                // peer cannot justify moving to a later deadline.
                states.retain(|_, rank| *rank < same);
            }
            let first_rank = states.values().next();
            // Only peers that could start now count, not those behind a used-up plan.
            if fit == self.slots
                || examined == LOOKAHEAD
                || states.values().all(|rank| Some(rank) == first_rank)
            {
                break;
            }
            let Some(actions) = actions else { continue };
            let mut options = Vec::new();
            let mut unknown = false;
            for action in actions {
                // Bound the search without ignoring a peer with many routes.
                if options.len() == LOOKAHEAD {
                    break;
                }
                let costs = pace::costs(pool, ledger, at, action);
                if costs.iter().any(|(_, left, cost)| left < cost) {
                    continue;
                }
                let keys = || action.readers.iter().chain([&action.writer]);
                if engine.permissions.live && keys().any(|id| !choice.observations.contains_key(id))
                {
                    unknown = true;
                    break;
                }
                if health::require(&choice.observations, engine.permissions, keys()).is_ok() {
                    // Aliases with equal costs must not crowd out others.
                    let option = columns.encode(costs);
                    if !options.contains(&option) {
                        options.push(option);
                    }
                }
            }
            if unknown || options.is_empty() {
                continue;
            }
            examined += 1;
            if columns.0.len() > MAX_COLUMNS {
                limited = true;
                break;
            }
            let Some(next) = extend(&states, &options, columns.0.len()) else {
                limited = true;
                break;
            };
            // Earlier peers win every tie. A job that cannot fit any
            // surviving assignment yields to the next one.
            if !next.is_empty() {
                states = next;
                fit += 1;
            }
        }
        let rank = *states.values().min().expect("eligible head");
        let winner = heads[rank];
        if examined > 0 {
            choice.placement = Some(json!({
                "initial_action": choice.action, "choices": heads.len(),
                "peers_examined": examined, "projected_jobs": fit,
                "free_slots": self.slots, "state_limit_reached": limited,
                "deadline_covered_by_peer": rank >= same,
            }));
        }
        if winner != &choice.action {
            choice.policy = hash(&("queue-peer-v2", &choice.policy, &choice.action, winner))?;
            choice.why = format!(
                "{} leaves {} free for a later job that needs it.",
                called(engine.pool, winner, ledger),
                called(engine.pool, &choice.action, ledger)
            );
            engine.update_choice(choice, winner.clone(), ledger, at);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collapse_equal_states_and_discard_an_incomplete_layer() {
        let states = States::from([(vec![0, 1], 1), (vec![1, 0], 0)]);
        let debit = |index| {
            vec![Debit {
                index,
                available: 1,
                cost: 1,
            }]
        };
        let result = extend(&states, &[debit(0), debit(1)], 2).unwrap();
        assert_eq!(result, States::from([(vec![1, 1], 0)]));
        let many = (0..MAX_STATES)
            .map(|i| (vec![0, 0, i as u64], i % 2))
            .collect();
        assert!(extend(&many, &[debit(0), debit(1)], 3).is_none());
    }
}
