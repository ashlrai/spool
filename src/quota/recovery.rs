//! A subscription can regain capacity before the advertised reset. Require
//! two fresh, opted-in polls of the same exhausted period under the same
//! pool. Default collection and passive observations cannot restore units.
use super::*;
use crate::store::Ledger;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const CONFIRM_SECONDS: u64 = 30;

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Receipt {
    Pending {
        pool: [u8; 32],
        first_at: u64,
        committed_at: u64,
        units: u64,
        // Keep early-reset samples separate from ordinary rolling returns.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        claim_at: Option<u64>,
    },
    Confirmed {
        first_at: u64,
        confirmed_at: u64,
        restored: u64,
        withheld: u64,
    },
}

impl Receipt {
    pub(super) fn confirmed(&self) -> bool {
        matches!(self, Self::Confirmed { .. })
    }

    pub(super) fn report(self) -> Value {
        match self {
            Self::Pending {
                first_at,
                committed_at,
                ..
            } => json!({
                "state":"pending", "first_at":first_at,
                "confirm_after":committed_at.saturating_add(CONFIRM_SECONDS)
            }),
            Self::Confirmed { .. } => json!(self),
        }
    }
}

/// Only an explicit rolling policy may confirm a second return. The normal
/// receipt remains the last completed return across failed or passive polls.
#[derive(Default, Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Rolling {
    repeats: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending: Option<Receipt>,
    // For legacy observations without local_units, freeze the conservative
    // lifetime ceiling and add only future charges to this actual window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    legacy_bound: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    insufficient: Option<u64>,
}

impl Rolling {
    pub(super) fn interrupted(mut self) -> Self {
        self.pending = None;
        self.insufficient = None;
        self
    }

    pub(super) fn charge(&mut self, units: u64) {
        if let Some(bound) = &mut self.legacy_bound {
            *bound = bound.saturating_add(units);
        }
        *self = self.interrupted();
    }

    pub(super) fn report(self) -> Value {
        let mut result = json!({"confirmed_repeats":self.repeats});
        if let Some(receipt) = self.pending {
            result["pending"] = receipt.report();
        }
        if let Some(bound) = self.legacy_bound {
            result["legacy_bound"] = json!(bound);
        }
        if let Some(withheld) = self.insufficient {
            result["withheld"] = json!(withheld);
        }
        result
    }
}

#[derive(Default)]
pub(crate) struct Policy {
    pool: [u8; 32],
    groups: Map<BTreeSet<String>>,
    rolling: BTreeSet<String>,
}

impl Policy {
    #[cfg(test)]
    fn new(pool: &Pool, windows: &[String]) -> Result<Self> {
        Self::configured(pool, windows, &[])
    }

    // Index the collected scopes and all account aliases once. The desktop
    // can discover valid return flags without polling providers or hashing
    // the entire pool for every possible window.
    fn scopes(pool: &Pool) -> BTreeMap<&String, BTreeSet<&String>> {
        let mut scopes: BTreeMap<_, _> = crate::meter::collected_windows(pool)
            .filter(|id| {
                matches!(pool.windows.get(*id), Some(Window::Observed { max_age_seconds, .. })
                if *max_age_seconds > CONFIRM_SECONDS)
            })
            .map(|id| (id, BTreeSet::new()))
            .collect();
        let groups = pool.groups.iter().map(|(name, g)| (name, &g.windows));
        let workers = pool.resources.values().map(|r| (&r.group, &r.windows));
        for (name, windows) in groups.chain(workers) {
            for id in windows {
                if let Some(aliases) = scopes.get_mut(id) {
                    aliases.insert(name);
                }
            }
        }
        scopes
    }

    fn subscriptions(pool: &Pool, window: &str, accounts: &BTreeSet<&String>) -> Result<()> {
        ensure!(
            !accounts.is_empty(),
            "recovery needs an attached subscription; window {window} has none"
        );
        for id in accounts {
            ensure!(
                pool.groups
                    .get(*id)
                    .is_some_and(|g| g.billing == "subscription"),
                "only subscription windows can recover; account {id} is not a subscription"
            );
        }
        Ok(())
    }

    pub(crate) fn supported_windows(pool: &Pool) -> Vec<&String> {
        Self::scopes(pool)
            .into_iter()
            .filter_map(|(id, accounts)| {
                Self::subscriptions(pool, id, &accounts)
                    .is_ok()
                    .then_some(id)
            })
            .collect()
    }

    pub fn configured(pool: &Pool, windows: &[String], rolling: &[String]) -> Result<Self> {
        if windows.is_empty() && rolling.is_empty() {
            return Ok(Self::default());
        }
        let mut groups = Map::new();
        let mut scopes = Self::scopes(pool);
        for id in windows.iter().chain(rolling) {
            ensure!(
                !groups.contains_key(id),
                "duplicate recovery window {id}; list it once"
            );
            let accounts = scopes.remove(id).with_context(|| {
                let need = "recovery needs a collected window lasting more than 30 seconds";
                let supported = Self::supported_windows(pool);
                if supported.is_empty() {
                    format!("{need}, not {id}; this pool has none that can recover")
                } else {
                    format!("{need}, not {id}; available: {supported:?}")
                }
            })?;
            Self::subscriptions(pool, id, &accounts)?;
            groups.insert(id.clone(), accounts.into_iter().cloned().collect());
        }
        Ok(Self {
            pool: Sha256::digest(serde_json::to_vec(pool)?).into(),
            groups,
            rolling: rolling.iter().cloned().collect(),
        })
    }

    fn pending(&self, observation: Observation, id: &str) -> Option<Receipt> {
        match observation.recovery {
            Some(Receipt::Confirmed { .. }) if self.rolling.contains(id) => {
                observation.rolling?.pending
            }
            receipt => receipt,
        }
    }

    /// Tighten a pre-upgrade ceiling without restoring capacity. The caller
    /// supplies settled, same-pool charges from the very same ledger history.
    /// Ignore every charge in a group with even one alias using this window.
    pub(crate) fn reconcile(
        &self,
        id: &str,
        ledger: &mut Ledger,
        credited: &Map<u64>,
        at: u64,
    ) -> Result<Value> {
        let groups = self.groups.get(id).context("untracked subscription")?;
        ensure!(self.rolling.contains(id), "rolling recovery required");
        ensure!(ledger.pending.is_empty(), "outstanding reservations");
        ensure!(!ledger.unavailable.contains(id), "window unavailable");
        let mut lifetime = 0_u64;
        let mut unrelated = 0_u64;
        for (group, &spent) in &ledger.spent {
            lifetime = lifetime
                .checked_add(spent)
                .context("lifetime spend overflow")?;
            if !groups.contains(group) {
                unrelated = unrelated
                    .checked_add(credited.get(group).copied().unwrap_or(0))
                    .context("unrelated spend overflow")?;
            }
        }
        ensure!(
            credited
                .iter()
                .all(|(k, v)| ledger.spent.get(k).is_some_and(|n| v <= n)),
            "queue charges exceed ledger"
        );
        let counter = ledger
            .usage
            .0
            .get_mut(id)
            .context("missing subscription counter")?;
        let o = counter.observation.as_mut().context("missing reading")?;
        ensure!(
            o.local_units.is_none()
                && o.last_charge_at.is_some()
                && at < o.reset_at
                && counter.last_at <= at,
            "no legacy charges for this period"
        );
        let rolling = o.rolling.as_mut().context("no rolling history")?;
        let old = rolling.legacy_bound.context("no legacy reserve")?;
        ensure!(
            old > 0 && old <= lifetime && unrelated < lifetime,
            "contradictory history"
        );
        // The old ceiling may predate some of the jobs we just proved.
        // Subtract from lifetime spend, never from the frozen ceiling.
        let new = old.min(lifetime - unrelated);
        if new < old {
            // Neither half of an earlier pair can fund this reduction.
            // Keep the last completed return and the actual charge counters.
            // Invalidate the before snapshot of any collector still running.
            o.revision = o.revision.checked_add(1).context("revision overflow")?;
            o.recovery = o.recovery.filter(Receipt::confirmed);
            *rolling = rolling.interrupted();
            rolling.legacy_bound = Some(new);
        }
        Ok(
            json!({"lifetime_units":lifetime,"proven_unrelated_units":unrelated,
            "previous_bound":old,"proposed_bound":new,"reset_at":o.reset_at,
            "restored_units":0}),
        )
    }

    // Do not wait for the usual minute-long polling interval. The first
    // reading may expire before then, especially on a short-lived meter.
    pub fn due(&self, ledger: &Ledger, id: &str, at: u64) -> bool {
        self.groups.contains_key(id)
            && !ledger.unavailable.contains(id)
            && matches!(ledger.usage.0.get(id).and_then(|c| self.pending(c.observation?, id)),
                Some(Receipt::Pending { pool, committed_at, .. })
                    if pool == self.pool && at >= committed_at.saturating_add(CONFIRM_SECONDS))
    }

    // Called under the capacity lock, after the whole snapshot has been
    // validated and applied. A failed poll or intervening observation can
    // never serve as the first half of a confirmation.
    pub fn consider(&self, id: &str, before: &Ledger, ledger: &mut Ledger, at: u64) {
        let Some(groups) = self.groups.get(id) else {
            return;
        };
        let Some(observed_at) = ledger.usage.observed_at(id) else {
            return;
        };
        // A slow poll can finish after a cooldown that was active at
        // capture. A cooldown between two samples invalidates the pair.
        let cooldown = groups
            .iter()
            .flat_map(|g| [before.cooldowns.get(g), ledger.cooldowns.get(g)])
            .flatten()
            .copied()
            .max()
            .unwrap_or_default();
        // An authorized early refill retains the provider's ordinary reset
        // time. A free-reset intent alone never reopens the group. Require
        // a later, increased, nearly full collector reading twice as below.
        let claim_at = ledger.claude_offer.as_ref().and_then(|benefit| {
            if !self.rolling.contains(id) || groups.len() != 1 || !groups.contains("claude") {
                return None;
            }
            let o = ledger.usage.0.get(id)?.observation?;
            if cooldown > observed_at && cooldown != o.reset_at {
                return None;
            }
            let previous = match o.recovery {
                Some(Receipt::Confirmed { confirmed_at, .. }) => Some(confirmed_at),
                _ => None,
            };
            benefit
                .returned(
                    id,
                    o.observed_at,
                    o.remaining_bps?,
                    o.reset_at,
                    previous,
                    &self.pool,
                )
                .filter(|since| o.last_charge_at.is_none_or(|t| t < *since))
        });
        let claimed = claim_at.is_some();
        let cooldown = if claimed { 0 } else { cooldown };
        let idle = |l: &Ledger| {
            !l.pending
                .values()
                .flat_map(|r| &r.groups)
                .any(|g| groups.contains(g))
        };
        if cooldown > observed_at
            || !idle(before)
            || !idle(ledger)
            || groups
                .iter()
                .any(|g| before.spent.get(g) != ledger.spent.get(g))
        {
            return;
        }
        let Some(counter) = ledger.usage.0.get_mut(id) else {
            return;
        };
        let Window::Observed {
            limit,
            max_age_seconds,
            ..
        } = counter.window
        else {
            return;
        };
        let Some(o) = &mut counter.observation else {
            return;
        };
        let rolling = self.rolling.contains(id);
        let lifetime = ledger.spent.values().copied().fold(0, u64::saturating_add);
        if rolling && o.local_units.is_none() && o.last_charge_at.is_some() {
            o.rolling
                .get_or_insert_default()
                .legacy_bound
                .get_or_insert(lifetime);
        }
        if counter.used != limit && !claimed {
            return;
        }
        let repeat = match o.recovery {
            Some(Receipt::Confirmed { confirmed_at, .. })
                if rolling && o.observed_at > confirmed_at =>
            {
                true
            }
            Some(_) => return,
            None => false,
        };
        let bps = o.remaining_bps.unwrap_or_default();
        let units = (u128::from(limit) * u128::from(bps) / 10_000) as u64;
        // Count every local debit, even if the provider already included
        // it. For pre-upgrade periods with unknown local charges the entire
        // lifetime ledger is an upper bound, even if aliases have changed.
        let withheld = o
            .local_units
            .or(o.rolling.filter(|_| rolling).and_then(|r| r.legacy_bound))
            .unwrap_or(if o.last_charge_at.is_some() {
                lifetime
            } else {
                0
            });
        if units <= withheld {
            if rolling && units > 0 {
                o.rolling.get_or_insert_default().insufficient = Some(withheld);
            }
            return;
        }
        if o.last_charge_at.is_some_and(|t| t >= o.observed_at) {
            return;
        }
        let prior = before.usage.0.get(id).and_then(|c| c.observation);
        let mut next = Receipt::Pending {
            pool: self.pool,
            first_at: o.observed_at,
            committed_at: at,
            units,
            claim_at,
        };
        if let Some(old) = prior
            && let Some(Receipt::Pending {
                pool,
                first_at,
                committed_at,
                units: first,
                claim_at: prior_claim,
            }) = self.pending(old, id)
            && pool == self.pool
            && prior_claim == claim_at
            && claim_at.is_none_or(|start| first_at > start)
            && old.reset_at == o.reset_at
            && old.revision.checked_add(1) == Some(o.revision)
            && !before.unavailable.contains(id)
            && first_at >= cooldown
            && first_at <= committed_at
            && committed_at <= at
            && at - first_at < max_age_seconds
            && first > withheld
        {
            let lower = first.min(units);
            if o.observed_at >= committed_at.saturating_add(CONFIRM_SECONDS) {
                let restored = lower - withheld;
                if claimed && limit - restored >= counter.used {
                    return;
                }
                counter.used = limit - restored;
                if claimed
                    && id == "claude-week"
                    && ledger.cooldowns.get("claude") == Some(&o.reset_at)
                {
                    ledger.cooldowns.remove("claude");
                }
                o.recovery = Some(Receipt::Confirmed {
                    first_at,
                    confirmed_at: o.observed_at,
                    restored,
                    withheld,
                });
                if repeat {
                    let history = o.rolling.get_or_insert_default();
                    history.repeats = history.repeats.saturating_add(1);
                }
                return;
            } else {
                // A fast poll must neither grant capacity nor starve a
                // slower poll. Keep the lowest reading across the interval.
                next = Receipt::Pending {
                    pool,
                    first_at,
                    committed_at,
                    units: lower,
                    claim_at,
                };
            }
        }
        if repeat {
            o.rolling.get_or_insert_default().pending = Some(next);
        } else {
            o.recovery = Some(next);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{MeterFailure, Reservation};

    fn pool() -> Pool {
        let p: Pool = serde_json::from_value(json!({
            "version":1, "default":"solo",
            "windows":{"week":{"kind":"observed","limit":100,"max_age_seconds":90}},
            "collectors":{"reader":{"command":["usage"],"windows":["week"]}},
            "groups":{"plan":{"billing":"subscription","slots":1,"limit":150}},
            "resources":{"worker":{"group":"plan","command":["worker"],
                "context_bytes":5000,"units":3,"windows":["week"]}},
            "actions":{"solo":{"writer":"worker"}}
        }))
        .unwrap();
        p.validate().unwrap();
        p
    }

    fn poll(p: &Pool, l: &mut Ledger, at: u64, bps: u16) -> Result<Value> {
        let policy = Policy::new(p, &["week".into()])?;
        let before = l.clone();
        l.usage.observe(p, "week", bps, 500, at, at)?;
        l.clear_window("week");
        policy.consider("week", &before, l, at);
        Ok(l.balances(p, at)["week"].clone())
    }

    #[test]
    fn a_rejected_window_is_named_with_the_ones_that_can_recover() {
        let mut p = pool();
        let error = |p: &Pool| Policy::new(p, &["wek".into()]).err().unwrap().to_string();
        assert!(error(&p).ends_with("not wek; available: [\"week\"]"));
        // Too short to confirm, so nothing is left to suggest.
        p.windows.insert(
            "week".into(),
            Window::Observed {
                limit: 100,
                max_age_seconds: CONFIRM_SECONDS,
                estimate: false,
            },
        );
        assert!(error(&p).ends_with("not wek; this pool has none that can recover"));
    }

    #[test]
    fn cooldown_is_checked_at_capture_even_if_the_poll_returns_late() -> Result<()> {
        let p = pool();
        let mut l = Ledger::default();
        let policy = Policy::new(&p, &["week".into()])?;
        poll(&p, &mut l, 1, 0)?;
        poll(&p, &mut l, 10, 5000)?;
        l.cooldowns.insert("plan".into(), 45);
        let mut fresh = l.clone();
        // Captured during the cooldown. Commit time alone cannot prove availability.
        fresh.usage.observe(&p, "week", 9000, 500, 41, 46)?;
        policy.consider("week", &l, &mut fresh, 46);
        assert_eq!(fresh.balances(&p, 46)["week"]["remaining"], 0);
        assert!(fresh.balances(&p, 46)["week"].get("recovery").is_none());
        // Captured after it ended. Starts a new pair.
        assert_eq!(poll(&p, &mut l, 46, 5000)?["recovery"]["first_at"], 46);
        assert_eq!(poll(&p, &mut l, 76, 5000)?["remaining"], 50);
        Ok(())
    }

    #[test]
    fn queue_wakes_before_the_first_reading_expires() -> Result<()> {
        let mut p = pool();
        p.windows.insert(
            "week".into(),
            Window::Observed {
                limit: 100,
                max_age_seconds: 45,
                estimate: false,
            },
        );
        let policy = Policy::new(&p, &["week".into()])?;
        let mut l = Ledger::default();
        poll(&p, &mut l, 10, 0)?;
        poll(&p, &mut l, 11, 9000)?;
        assert!(!policy.due(&l, "week", 40));
        assert!(!Policy::default().due(&l, "week", 41));
        assert!(policy.due(&l, "week", 41));
        assert_eq!(poll(&p, &mut l, 41, 9000)?["remaining"], 90);
        assert!(!policy.due(&l, "week", 42));
        Ok(())
    }

    #[test]
    fn minimum_across_polls_minus_every_local_charge_can_return_once() -> Result<()> {
        let p = pool();
        let mut l = Ledger::default();
        poll(&p, &mut l, 10, 10000)?;
        for t in [11, 12] {
            l.stage_at(&p, &["worker".into()], t)?;
        }
        assert_eq!(poll(&p, &mut l, 13, 0)?["remaining"], 0);
        let first = poll(&p, &mut l, 14, 2500)?;
        assert_eq!(first["remaining"], 0);
        assert_eq!(
            first["recovery"],
            json!({"state":"pending","first_at":14,"confirm_after":44})
        );
        // Simulate a restart. An early low reading still constrains the pair.
        l = serde_json::from_value(serde_json::to_value(&l)?)?;
        assert_eq!(poll(&p, &mut l, 43, 1500)?["remaining"], 0);
        let restored = poll(&p, &mut l, 44, 9000)?;
        assert_eq!(restored["remaining"], 9);
        assert_eq!(
            restored["recovery"],
            json!({"state":"confirmed","first_at":14,"confirmed_at":44,"restored":9,"withheld":6})
        );
        for t in 45..48 {
            l.stage_at(&p, &["worker".into()], t)?;
        }
        assert!(l.stage_at(&p, &["worker".into()], 48).is_err());
        assert_eq!(l.spent["plan"], 15);
        for t in [50, 81, 180, 211] {
            assert_eq!(poll(&p, &mut l, t, 10000)?["remaining"], 0);
        }
        l.usage.observe(&p, "week", 8000, 1000, 501, 501)?;
        let next = &l.balances(&p, 501)["week"];
        assert!(next.get("recovery").is_none());
        assert_eq!(next["remaining"], 80);
        assert_eq!(l.spent["plan"], 15);
        Ok(())
    }

    #[test]
    fn preceding_charges_of_unknown_size_use_a_conservative_legacy_bound() -> Result<()> {
        let p = pool();
        let mut l = Ledger::default();
        poll(&p, &mut l, 1, 6000)?;
        l.stage_at(&p, &["worker".into()], 2)?;
        l.spent.insert("former-alias".into(), 12);
        let mut old = serde_json::to_value(&l)?;
        old["usage"]["week"]["observation"]
            .as_object_mut()
            .unwrap()
            .remove("local_units");
        l = serde_json::from_value(old)?;
        poll(&p, &mut l, 3, 0)?;
        assert!(poll(&p, &mut l, 4, 1500)?.get("recovery").is_none());
        poll(&p, &mut l, 5, 3200)?;
        let confirmed = poll(&p, &mut l, 35, 2700)?;
        assert_eq!(confirmed["remaining"], 12);
        assert_eq!(confirmed["recovery"]["withheld"], 15);
        assert_eq!(l.spent["plan"], 3);
        Ok(())
    }

    fn rolling(p: &Pool, l: &mut Ledger, at: u64, bps: u16) -> Result<Value> {
        let policy = Policy::configured(p, &[], &["week".into()])?;
        let before = l.clone();
        l.usage.observe(p, "week", bps, 500, at, at)?;
        l.clear_window("week");
        policy.consider("week", &before, l, at);
        Ok(l.balances(p, at)["week"].clone())
    }

    #[test]
    fn reconciled_returns_follow_the_smaller_reading_without_replaying_debits() -> Result<()> {
        let mut p = pool();
        p.resources.get_mut("worker").unwrap().units = 1;
        let policy = Policy::configured(&p, &[], &["week".into()])?;
        let examples: [[u64; 6]; 4] =
            serde_json::from_str(include_str!("../../examples/discover/returns.json"))?;
        for ([bound, attached, other, proven, first, second], expected) in
            examples.into_iter().zip([1, 3, 0, 0])
        {
            let mut ledger = Ledger::default();
            poll(&p, &mut ledger, 1, 10000)?;
            ledger.stage_at(&p, &["worker".into()], 2)?;
            ledger.spent.insert("plan".into(), attached);
            ledger.spent.insert("other".into(), other);
            rolling(&p, &mut ledger, 3, 0)?;
            let mut old = serde_json::to_value(&ledger)?;
            let observation = &mut old["usage"]["week"]["observation"];
            observation["local_units"] = Value::Null;
            observation["rolling"] = json!({"repeats":0,"legacy_bound":bound});
            ledger = serde_json::from_value(old)?;
            // Include valid receipts from the attached group too. None of
            // them may reduce the reserve even with a worker-specific window.
            let credited = Map::from([("plan".into(), attached), ("other".into(), proven)]);
            let pending = rolling(&p, &mut ledger, 10, 9900)?;
            assert_eq!(pending["recovery"]["state"], "pending");
            let audit = policy.reconcile("week", &mut ledger, &credited, 11)?;
            let held = bound.min(attached + (other - proven));
            assert_eq!(audit["proven_unrelated_units"], proven);
            assert_eq!(audit["proposed_bound"], held);
            assert_eq!(ledger.balances(&p, 11)["week"]["remaining"], 0);
            if held == bound {
                // No change must not interfere with a pending pair.
                assert!(policy.due(&ledger, "week", 40));
                rolling(&p, &mut ledger, 15, 0)?;
            } else {
                assert!(!policy.due(&ledger, "week", 40));
                assert_eq!(ledger.usage.revision("week"), Some(4));
            }
            let (x, y) = ((first * 100) as u16, (second * 100) as u16);
            assert_eq!(rolling(&p, &mut ledger, 41, x)?["remaining"], 0);
            ledger = serde_json::from_value(serde_json::to_value(&ledger)?)?;
            assert_eq!(rolling(&p, &mut ledger, 71, y)?["remaining"], expected);
            for at in 72..72 + expected {
                ledger.stage_at(&p, &["worker".into()], at)?;
            }
            assert_eq!(rolling(&p, &mut ledger, 90, x)?["remaining"], 0);
            assert_eq!(rolling(&p, &mut ledger, 120, y)?["remaining"], 0);
            assert_eq!(ledger.spent["plan"], attached + expected);
        }
        Ok(())
    }

    #[test]
    fn repeated_returns_replace_capacity_and_never_erase_a_charge() -> Result<()> {
        let p = pool();
        let mut l = Ledger::default();
        let once = Policy::new(&p, &["week".into()])?;
        let every = Policy::configured(&p, &[], &["week".into()])?;
        poll(&p, &mut l, 1, 0)?;
        poll(&p, &mut l, 2, 900)?;
        let first = poll(&p, &mut l, 32, 900)?;
        assert_eq!(first["remaining"], 9);
        l.stage_at(&p, &["worker".into()], 33)?;
        // A larger reading cannot top up a nonempty counter.
        assert_eq!(rolling(&p, &mut l, 34, 10000)?["remaining"], 6);
        assert_eq!(rolling(&p, &mut l, 35, 0)?["remaining"], 0);
        let pending = rolling(&p, &mut l, 36, 2100)?;
        assert_eq!(pending["recovery"], first["recovery"]);
        assert_eq!(pending["rolling_return"]["pending"]["confirm_after"], 66);
        l = serde_json::from_value(serde_json::to_value(l)?)?;
        assert!(!every.due(&l, "week", 65));
        assert!(!once.due(&l, "week", 66));
        assert!(every.due(&l, "week", 66));
        assert_eq!(rolling(&p, &mut l, 52, 1200)?["remaining"], 0);
        let second = rolling(&p, &mut l, 66, 2000)?;
        assert_eq!(second["remaining"], 9);
        assert_eq!(second["recovery"]["withheld"], 3);
        assert_eq!(second["rolling_return"]["confirmed_repeats"], 1);
        assert!(second["rolling_return"].get("pending").is_none());
        for at in 67..70 {
            l.stage_at(&p, &["worker".into()], at)?;
        }
        for t in [70, 100, 130] {
            let sample = rolling(&p, &mut l, t, 1200)?;
            assert_eq!(sample["remaining"], 0);
            assert_eq!(sample["rolling_return"]["withheld"], 12);
            assert!(!every.due(&l, "week", t));
        }
        assert_eq!(rolling(&p, &mut l, 131, 1600)?["remaining"], 0);
        let third = rolling(&p, &mut l, 161, 1500)?;
        assert_eq!(third["remaining"], 3);
        assert_eq!(third["rolling_return"]["confirmed_repeats"], 2);
        assert_eq!(third["recovery"]["withheld"], 12);
        l.stage_at(&p, &["worker".into()], 162)?;
        assert_eq!(l.spent["plan"], 15);
        l.usage.observe(&p, "week", 8100, 1000, 501, 501)?;
        let next = &l.balances(&p, 501)["week"];
        assert_eq!(next["remaining"], 81);
        assert!(next.get("recovery").is_none() && next.get("rolling_return").is_none());
        Ok(())
    }

    #[test]
    fn interruptions_never_turn_a_repeat_into_an_unspent_first_return() -> Result<()> {
        for mode in [
            "passive", "plain", "stale", "cooldown", "account", "failed", "zero", "pending",
        ] {
            let mut p = pool();
            let mut l = Ledger::default();
            rolling(&p, &mut l, 1, 0)?;
            rolling(&p, &mut l, 2, 6000)?;
            let first = rolling(&p, &mut l, 32, 5000)?;
            rolling(&p, &mut l, 33, 0)?;
            rolling(&p, &mut l, 34, 7000)?;
            match mode {
                "passive" => l.usage.observe(&p, "week", 7000, 500, 35, 35)?,
                "plain" => {
                    poll(&p, &mut l, 35, 7000)?;
                }
                "stale" => {}
                "cooldown" => {
                    l.cooldowns.insert("plan".into(), 40);
                }
                "account" => p.groups.get_mut("plan").unwrap().limit += 1,
                "failed" => l.block_window(
                    "week",
                    MeterFailure {
                        at: 35,
                        passive: false,
                        disabled: false,
                    },
                ),
                "zero" => {
                    rolling(&p, &mut l, 35, 0)?;
                }
                "pending" => {
                    l.pending.insert(
                        "busy".into(),
                        Reservation {
                            groups: vec!["plan".into()],
                            step: 1,
                            role: "writer".into(),
                            total_units: 3,
                            until: None,
                        },
                    );
                }
                _ => unreachable!(),
            }
            let at = if mode == "stale" { 125 } else { 65 };
            let held = rolling(&p, &mut l, at, 8000)?;
            assert_eq!(held["remaining"], 0, "{mode}");
            assert_eq!(held["recovery"], first["recovery"], "{mode}");
            l.pending.clear();
            for time in [at + 30, at + 60] {
                let sample = poll(&p, &mut l, time, 9000)?;
                assert_eq!(sample["remaining"], 0, "{mode}");
                assert_eq!(sample["recovery"], first["recovery"]);
                assert!(sample["rolling_return"].get("pending").is_none());
            }
        }
        Ok(())
    }

    #[test]
    fn legacy_ceiling_survives_unrelated_debits_and_grows_with_window_charges() -> Result<()> {
        let p = pool();
        let mut l = Ledger::default();
        poll(&p, &mut l, 1, 6000)?;
        l.stage_at(&p, &["worker".into()], 2)?;
        l.spent.insert("old".into(), 12);
        let o = l
            .usage
            .0
            .get_mut("week")
            .unwrap()
            .observation
            .as_mut()
            .unwrap();
        o.local_units = None;
        rolling(&p, &mut l, 3, 0)?;
        let held = rolling(&p, &mut l, 4, 1500)?;
        assert_eq!(held["remaining"], 0);
        assert_eq!(held["rolling_return"]["legacy_bound"], 15);
        l.spent.insert("local".into(), 80);
        let mut once = l.clone();
        for t in [5, 35] {
            // An operator switching back retains the original lifetime ceiling.
            assert_eq!(poll(&p, &mut once, t, 2500)?["remaining"], 0);
        }
        rolling(&p, &mut l, 5, 1800)?;
        let first = rolling(&p, &mut l, 35, 2000)?;
        assert_eq!(first["remaining"], 3);
        l.stage_at(&p, &["worker".into()], 36)?;
        l = serde_json::from_value(serde_json::to_value(l)?)?;
        let no_replay = rolling(&p, &mut l, 37, 1800)?;
        assert_eq!(no_replay["remaining"], 0);
        assert_eq!(no_replay["rolling_return"]["legacy_bound"], 18);
        rolling(&p, &mut l, 38, 2100)?;
        let confirmed = rolling(&p, &mut l, 68, 2500)?;
        assert_eq!(confirmed["remaining"], 3);
        assert_eq!(confirmed["recovery"]["withheld"], 18);
        assert_eq!(l.spent.values().sum::<u64>(), 98);
        Ok(())
    }

    #[test]
    fn invalidated_pairs_require_new_evidence() -> Result<()> {
        for mode in [
            "failure", "passive", "zero", "stale", "account", "pending", "cooldown",
        ] {
            let mut p = pool();
            let mut l = Ledger::default();
            poll(&p, &mut l, 10, 0)?;
            poll(&p, &mut l, 11, 9000)?;
            match mode {
                "failure" => l.block_window(
                    "week",
                    MeterFailure {
                        at: 25,
                        passive: false,
                        disabled: false,
                    },
                ),
                "passive" => l.usage.observe(&p, "week", 9000, 500, 25, 25)?,
                "zero" => {
                    poll(&p, &mut l, 25, 0)?;
                }
                "stale" => {}
                "account" => p.groups.get_mut("plan").unwrap().limit += 1,
                "pending" => {
                    l.pending.insert(
                        "job".into(),
                        Reservation {
                            groups: vec!["plan".into()],
                            step: 1,
                            role: "writer".into(),
                            total_units: 3,
                            until: None,
                        },
                    );
                }
                "cooldown" => {
                    l.cooldowns.insert("plan".into(), 200);
                }
                _ => unreachable!(),
            }
            let sample = poll(&p, &mut l, if mode == "stale" { 101 } else { 47 }, 9000)?;
            assert_eq!(sample["remaining"], 0, "{mode}");
            if matches!(mode, "pending" | "cooldown") {
                assert!(sample.get("recovery").is_none());
            } else {
                assert_eq!(
                    sample["recovery"]["first_at"], sample["observed_at"],
                    "{mode}"
                );
            }
        }
        Ok(())
    }
}
