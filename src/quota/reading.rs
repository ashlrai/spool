//! How a reading of a provider gets into a window, and when it may not.
use super::*;
use crate::spec::Group;

const CENTURY: u64 = 36_525 * 86_400;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Reading {
    #[schemars(range(max = 10000))]
    pub(crate) remaining_bps: u16,
    #[schemars(range(min = 1))]
    pub(crate) reset_at: u64,
    #[serde(default)]
    grant: Option<GrantProof>,
}

impl Reading {
    pub(crate) fn has_grant_proof(&self) -> bool {
        self.grant.is_some()
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct GrantProof {
    #[schemars(regex(pattern = "^[0-9a-f]{64}$"))]
    scope_sha256: String,
    #[schemars(regex(pattern = "^[0-9a-f]{64}$"))]
    row_sha256: String,
    #[schemars(length(max = 31))]
    #[schemars(extend("uniqueItems" = true, "items" = {"type":"string", "pattern":"^[0-9a-f]{64}$"}))]
    depleted: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct GrantAnchor {
    binding: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) rollover: Option<GrantRollover>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub(super) struct GrantRollover {
    depleted_reset_at: u64,
    observed_at: u64,
}

/// How far apart two readings have to be that prove something together, in seconds.
const APART: u64 = 30;
/// Ends that are this close are the same. Some tools say only how long it is until then.
pub(crate) const CLOSE: u64 = 300;
/// What is this much later than now, in seconds, was written with a wrong clock.
const LATE: u64 = 120;

/// A reading that says more is left than there can be, or that the limit ends at another
/// time. One can be wrong. If the next one says the same, the limit has started over
/// early or gave something back.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Doubt {
    at: u64,
    reset_at: u64,
    /// What it says is used up. If that is more than before, it counts at once.
    pub(super) used: u64,
}

impl Doubt {
    /// The end of a limit that waits for its first use moves along with the clock.
    fn same(&self, next: &Self) -> bool {
        next.reset_at.abs_diff(self.reset_at) <= next.at.saturating_sub(self.at) + CLOSE
    }
}

/// Whether only plans use it. They refuse a call and charge nothing, so a mistake there
/// costs no money. A cloud session that is the only worker of a credit group and draws on
/// the same plan does not change that. A plan in the cloud still counts, and so does a
/// local worker that shares a group with a cloud session.
fn planned(pool: &Pool, id: &str) -> bool {
    let cloud_credit = |name: &String, group: &Group| {
        if group.billing == "subscription" {
            return false;
        }
        let mut workers = pool
            .resources
            .values()
            .filter(|worker| worker.group == *name)
            .peekable();
        workers.peek().is_some() && workers.all(crate::hosted::is)
    };
    let mut plans = users(pool, id)
        .filter(|(name, group)| !cloud_credit(name, group))
        .peekable();
    plans.peek().is_some() && plans.all(|(_, group)| group.billing == "subscription")
}

/// The accounts that need this window, for all their workers or for some.
pub(crate) fn users<'a>(
    pool: &'a Pool,
    id: &'a str,
) -> impl Iterator<Item = (&'a String, &'a Group)> {
    pool.groups.iter().filter(move |(name, group)| {
        let mut own = pool.resources.values().filter(|r| r.group == **name);
        group.windows.iter().any(|w| w == id) || own.any(|r| pool.limits(r).any(|w| w == id))
    })
}

fn valid_digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

impl GrantProof {
    // The window may be attached directly, via the group or both.
    // Unbound meters are usable for display but cannot switch early.
    fn billing(pool: &Pool, id: &str) -> (bool, bool) {
        let (mut credit, mut other) = (false, false);
        for (_, group) in users(pool, id) {
            if group.billing == "credit" {
                credit = true;
            } else {
                other = true;
            }
        }
        (credit, other)
    }

    fn bind(&self, pool: &Pool, id: &str) -> Result<(GrantAnchor, BTreeSet<String>)> {
        use crate::spec::hash;
        ensure!(
            valid_digest(&self.scope_sha256)
                && valid_digest(&self.row_sha256)
                && self.depleted.len() <= 31
                && self
                    .depleted
                    .iter()
                    .all(|v| valid_digest(v) && *v != self.row_sha256),
            "invalid grant evidence"
        );
        // Persist one opaque binding. No organization label, dollar amount,
        // raw row or list of inactive grants is needed in the ledger.
        let scope = hash(&("grant-v1", hash(pool)?, id, &self.scope_sha256))?;
        let binding = hash(&(&scope, &self.row_sha256))?;
        let old = self
            .depleted
            .iter()
            .map(|row| hash(&(&scope, row)))
            .collect::<Result<BTreeSet<_>>>()?;
        ensure!(old.len() == self.depleted.len(), "duplicate grant evidence");
        Ok((
            GrantAnchor {
                binding,
                rollover: None,
            },
            old,
        ))
    }
}

impl Usage {
    #[cfg(test)]
    pub fn observe(
        &mut self,
        pool: &Pool,
        id: &str,
        remaining_bps: u16,
        reset_at: u64,
        observed_at: u64,
        at: u64,
    ) -> Result<()> {
        self.apply_reading(
            pool,
            id,
            &Reading {
                remaining_bps,
                reset_at,
                grant: None,
            },
            observed_at,
            at,
            false,
        )
        .map(drop)
    }

    /// The plan does not have this limit. A later reading of it counts as the first one.
    pub(crate) fn apply_absent(&mut self, pool: &Pool, id: &str, observed_at: u64, at: u64) {
        let observation = Observation {
            observed_at,
            // Its period is over, so nothing holds a later reading to this one.
            reset_at: observed_at,
            revision: self.revision(id).map_or(1, |last| last.saturating_add(1)),
            remaining_bps: None,
            full_since_reset: false,
            last_charge_at: None,
            local_units: None,
            doubt: None,
            absent: true,
        };
        self.0.insert(
            id.to_owned(),
            Counter {
                window: pool.windows[id],
                last_at: at,
                used: 0,
                events: VecDeque::new(),
                observation: Some(observation),
                grant: None,
                credit: None,
                ahead: None,
            },
        );
    }

    /// One reading cannot refund usage in a period, but two that agree can, for a plan.
    /// Then this returns when the period was to end. A different grant can start a
    /// distinct period early only with an exact zero in the same scoped reading.
    /// Cumulative group charges are outside this counter.
    pub(crate) fn apply_reading(
        &mut self,
        pool: &Pool,
        id: &str,
        value: &Reading,
        observed_at: u64,
        at: u64,
        settled: bool,
    ) -> Result<Option<u64>> {
        let Reading {
            remaining_bps,
            reset_at,
            ..
        } = *value;
        let window = *pool.windows.get(id).context("unknown quota window")?;
        let Window::Observed {
            limit,
            max_age_seconds,
            ..
        } = window
        else {
            bail!("window {id} does not accept observations");
        };
        ensure!(remaining_bps <= 10_000, "invalid remaining basis points");
        ensure!(observed_at <= at, "future observation for {id}");
        ensure!(
            at - observed_at < max_age_seconds && at < reset_at,
            "stale observation for {id}"
        );
        // A reset in milliseconds would hold this window for every later job.
        ensure!(reset_at - at <= CENTURY, "implausible reset for {id}");
        // Debits end at the provider reset. A later reading may therefore
        // start a period with a changed limit or sample lifetime.
        let schedule = self.schedule(id, window, observed_at);
        let mut prior = self.prior(id, schedule, at)?.map(Cow::into_owned);
        if let Some(credit) = prior.as_ref().and_then(|c| c.credit.as_ref()) {
            // A reading of the page is better, but does not say whether calls get through.
            ensure!(credit.blocked_until(at).is_none(), "{id} is blocked");
            prior = None;
        }
        let changing = prior
            .as_ref()
            .and_then(|c| c.observation)
            .is_some_and(|o| observed_at < o.reset_at && reset_at != o.reset_at);
        let (credit, other) = if value.grant.is_some() || changing {
            GrantProof::billing(pool, id)
        } else {
            (false, false)
        };
        let (mut grant, depleted) = if let Some(proof) = &value.grant {
            ensure!(
                !other && remaining_bps > 0 && at - observed_at <= 30,
                "invalid grant scope"
            );
            let (anchor, prior) = proof.bind(pool, id)?;
            (Some(anchor), prior)
        } else {
            (None, BTreeSet::new())
        };
        let remaining = (u128::from(limit) * u128::from(remaining_bps) / 10_000) as u64;
        let mut used = limit - remaining;
        let mut observation = Observation {
            observed_at,
            reset_at,
            revision: self.revision(id).map_or(1, |last| last.saturating_add(1)),
            remaining_bps: Some(remaining_bps),
            full_since_reset: remaining_bps == 10_000,
            last_charge_at: None,
            local_units: None,
            doubt: None,
            absent: false,
        };
        let mut early = None;
        if let Some(counter) = &prior {
            let mut old = counter.observation.context("missing observation")?;
            if counter.last_at > at {
                // A call can have started while this one waited for the lock.
                ensure!(
                    counter.last_at > at + LATE,
                    "clock moved backwards for window {id}"
                );
                // The clock was ahead then, so this reading is newer than all of it.
                old.observed_at = old.observed_at.min(observed_at);
                old.last_charge_at = old.last_charge_at.map(|t| t.min(observed_at));
                old.doubt = None;
            }
            observation.revision = old
                .revision
                .checked_add(1)
                .context("observation revision overflow")?;
            ensure!(
                observed_at >= old.observed_at,
                "observation moved backwards for {id}"
            );
            if changing && let Some(next) = &mut grant {
                ensure!(
                    credit
                        && settled
                        && at < old.reset_at
                        && reset_at > old.reset_at
                        && observed_at > old.observed_at
                        && old.last_charge_at.is_none_or(|t| observed_at > t)
                        && counter
                            .grant
                            .as_ref()
                            .is_some_and(|p| depleted.contains(&p.binding)),
                    "unconfirmed grant change for {id}"
                );
                next.rollover = Some(GrantRollover {
                    depleted_reset_at: old.reset_at,
                    observed_at,
                });
            } else if observed_at < old.reset_at {
                if let Some(prev) = &counter.grant {
                    let current = grant.as_mut().context("missing scoped grant evidence")?;
                    ensure!(
                        current.binding == prev.binding,
                        "conflicting grant for {id}"
                    );
                    current.rollover = prev.rollover;
                }
                // Some providers report now + duration while idle, then fix
                // the deadline on the first provider-visible use. Never extend
                // a full reading over local debits or after the old deadline.
                let idle = counter.used == 0 && old.last_charge_at.is_none();
                // A session in the cloud with a credit of its own does not make a plan one.
                let plan = planned(pool, id);
                let sliding = (plan || !credit)
                    && grant.is_none()
                    && old.full_since_reset
                    && at < old.reset_at
                    && reset_at > old.reset_at
                    && (idle || remaining_bps < 10_000);
                let close = if plan { CLOSE } else { 0 };
                let moved = reset_at.abs_diff(old.reset_at) > close && !sliding;
                ensure!(!moved || plan, "conflicting reset for {id}");
                // An idempotent replay cannot refund a local reservation.
                // Reject new samples predating that reservation: their totals
                // may exclude it, even if the reported balance also fell.
                ensure!(
                    (observed_at == old.observed_at && reset_at == old.reset_at)
                        || old.last_charge_at.is_none_or(|t| observed_at >= t),
                    "observation predates a charge for {id}"
                );
                // Readings go up and down a little by themselves.
                let more = remaining > limit.saturating_sub(counter.used) + limit / 20;
                let new = Doubt {
                    at: observed_at,
                    reset_at,
                    used,
                };
                let first = old.doubt.filter(|first| first.same(&new)).unwrap_or(new);
                let doubt = (plan && (moved || more)).then_some(Doubt { used, ..first });
                if moved && at >= old.reset_at {
                    // The period before ended while this was on its way, so it is
                    // about the next one, and nothing before it counts any more.
                } else if doubt.is_some_and(|first| observed_at >= first.at + APART) {
                    early = Some(old.reset_at);
                } else {
                    if moved {
                        // Until then the reading before counts, as long as it is good for.
                        used = counter.used;
                        observation = Observation {
                            revision: observation.revision,
                            ..old
                        };
                    }
                    observation.doubt = doubt;
                    used = used.max(counter.used);
                    observation.last_charge_at = old.last_charge_at;
                    observation.full_since_reset &= old.full_since_reset;
                    observation.local_units = old.local_units;
                }
            }
        }
        self.0.insert(
            id.to_owned(),
            Counter {
                window,
                last_at: at,
                used,
                events: VecDeque::new(),
                observation: Some(observation),
                grant,
                credit: None,
                ahead: None,
            },
        );
        Ok(early)
    }

    /// Somebody read a credit on its page. Whatever was known before is void.
    pub(crate) fn enter(&mut self, pool: &Pool, id: &str, credit: Credit, at: u64) -> Result<()> {
        let reading = Reading {
            remaining_bps: credit.share(),
            // One that nobody knows the end of is empty, and stays so until the next look.
            reset_at: credit.ends_at.unwrap_or(at + CENTURY),
            grant: None,
        };
        let last = self.revision(id).unwrap_or(0);
        self.0.remove(id);
        self.apply_reading(pool, id, &reading, at, at, false)?;
        let counter = self.0.get_mut(id).context("missing counter")?;
        counter.credit = Some(credit);
        let observation = counter.observation.as_mut();
        observation.context("missing observation")?.revision = last.saturating_add(1);
        Ok(())
    }
}
