//! A subscription can regain capacity before the advertised reset. Require
//! two fresh, opted-in polls of the same exhausted period under the same
//! pool. Default collection and passive observations cannot restore units.
use super::*;
use crate::{meter, store::Ledger};
use sha2::{Digest, Sha256};

const CONFIRM_SECONDS: u64 = 30;

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Receipt {
    Pending {
        pool: [u8; 32],
        first_at: u64,
        committed_at: u64,
        units: u64,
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

#[derive(Default)]
pub(crate) struct Policy {
    pool: [u8; 32],
    groups: Map<BTreeSet<String>>,
}

impl Policy {
    pub fn new(pool: &Pool, windows: &[String]) -> Result<Self> {
        if windows.is_empty() {
            return Ok(Self::default());
        }
        let mut groups = Map::new();
        for id in windows {
            ensure!(
                meter::collected(pool, id)
                    && matches!(pool.windows.get(id), Some(Window::Observed { max_age_seconds, .. })
                        if *max_age_seconds > CONFIRM_SECONDS),
                "recovery needs a collected window lasting more than 30 seconds"
            );
            let mut accounts = BTreeSet::new();
            for (name, group) in &pool.groups {
                if group.windows.contains(id)
                    || pool
                        .resources
                        .values()
                        .any(|r| r.group == *name && r.windows.contains(id))
                {
                    ensure!(
                        group.billing == "subscription",
                        "only subscription windows can recover"
                    );
                    accounts.insert(name.clone());
                }
            }
            ensure!(
                !accounts.is_empty(),
                "recovery needs an attached subscription"
            );
            groups.insert(id.clone(), accounts);
        }
        Ok(Self {
            pool: Sha256::digest(serde_json::to_vec(pool)?).into(),
            groups,
        })
    }

    // Do not wait for the usual minute-long polling interval. The first
    // reading may expire before then, especially on a short-lived meter.
    pub fn due(&self, ledger: &Ledger, id: &str, at: u64) -> bool {
        self.groups.contains_key(id)
            && !ledger.unavailable.contains(id)
            && matches!(ledger.usage.0.get(id).and_then(|c| c.observation?.recovery),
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
        } = counter.window
        else {
            return;
        };
        let Some(o) = &mut counter.observation else {
            return;
        };
        if counter.used != limit || o.recovery.is_some() {
            return;
        }
        let bps = o.remaining_bps.unwrap_or_default();
        let units = (u128::from(limit) * u128::from(bps) / 10_000) as u64;
        // Count every local debit, even if the provider already included
        // it. For pre-upgrade periods with unknown local charges the entire
        // lifetime ledger is an upper bound, even if aliases have changed.
        let withheld = o.local_units.unwrap_or_else(|| {
            if o.last_charge_at.is_none() {
                0
            } else {
                ledger.spent.values().copied().fold(0, u64::saturating_add)
            }
        });
        if units <= withheld || o.last_charge_at.is_some_and(|t| t >= o.observed_at) {
            return;
        }
        let prior = before.usage.0.get(id).and_then(|c| c.observation);
        if let Some(old) = prior
            && let Some(Receipt::Pending {
                pool,
                first_at,
                committed_at,
                units: first,
            }) = old.recovery
            && pool == self.pool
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
                counter.used = limit - restored;
                o.recovery = Some(Receipt::Confirmed {
                    first_at,
                    confirmed_at: o.observed_at,
                    restored,
                    withheld,
                });
            } else {
                // A fast poll must neither grant capacity nor starve a
                // slower poll. Keep the lowest reading across the interval.
                o.recovery = Some(Receipt::Pending {
                    pool,
                    first_at,
                    committed_at,
                    units: lower,
                });
            }
        } else {
            o.recovery = Some(Receipt::Pending {
                pool: self.pool,
                first_at: o.observed_at,
                committed_at: at,
                units,
            });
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
