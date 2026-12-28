//! Only the outstanding start request can return its own window charges.
use super::*;

pub(crate) struct Debit {
    at: u64,
    pub(crate) units: u64,
    windows: Map<(Window, Option<(u64, u64)>)>,
}

impl Usage {
    /// Immediately after staging under the capacity lock. An estimate without
    /// a current reading took nothing. Money held on credit is not in units.
    pub(crate) fn debit(&self, pool: &Pool, key: &str, at: u64) -> Debit {
        let resource = &pool.resources[key];
        let units = u64::from(resource.units);
        let charged = |id: &String| {
            let c = self.0.get(id)?;
            if c.last_at != at || c.used < units || c.credit.is_some() {
                return None;
            }
            let reading = if let Some(o) = c.observation {
                if o.last_charge_at != Some(at) || o.local_units? < units {
                    return None;
                }
                Some((o.revision, o.reset_at))
            } else {
                None
            };
            Some((id.clone(), (c.window, reading)))
        };
        Debit {
            at,
            units,
            windows: pool.limits(resource).filter_map(charged).collect(),
        }
    }

    pub(crate) fn refund(&mut self, debit: Debit, unavailable: &BTreeSet<String>, now: u64) {
        let Debit { at, units, windows } = debit;
        for (id, (mut window, reading)) in windows {
            // Validate the live history before changing either total. Even
            // an estimated plan needs a fresh reading to return units.
            if unavailable.contains(&id) || self.credit(&id).is_some() {
                continue;
            }
            if let Window::Observed { estimate, .. } = &mut window {
                *estimate = false;
            }
            let Ok(balance) = self.balance(&id, window, now) else {
                continue;
            };
            let Some(c) = self.0.get_mut(&id) else {
                continue;
            };
            if c.last_at < at
                || c.used < units
                || balance.expired
                || c.window.clock() != window.clock()
            {
                continue;
            }
            match window {
                Window::Observed { .. } => {
                    let Some(o) = &mut c.observation else {
                        continue;
                    };
                    // Even another poll in the same second can replace the
                    // local floor. Old ledgers may have no exact local sum.
                    if reading != Some((o.revision, o.reset_at))
                        || o.revision == 0
                        || o.remaining_bps.is_none()
                        || o.doubt.is_some()
                        || o.last_charge_at.is_none_or(|t| t < at)
                    {
                        continue;
                    }
                    let Some(left) = o.local_units.and_then(|n| n.checked_sub(units)) else {
                        continue;
                    };
                    o.local_units = (left > 0).then_some(left);
                    if left == 0 {
                        o.last_charge_at = None;
                    }
                }
                Window::Rolling { seconds, .. } => {
                    let bucket = rolling_bucket(at, seconds);
                    let Some(i) = c.events.iter().position(|&(time, total)| {
                        time >= at && rolling_bucket(time, seconds) == bucket && total >= units
                    }) else {
                        continue;
                    };
                    if i < balance.prune {
                        continue;
                    }
                    c.events[i].1 -= units;
                    if c.events[i].1 == 0 {
                        c.events.remove(i);
                        if let Some(&(last, _)) = c.events.back() {
                            c.last_at = last;
                        }
                    }
                }
                _ => {
                    if !window.period(at).is_ok_and(|(_, end)| now < end) {
                        continue;
                    }
                }
            }
            c.used -= units;
            // Only observed counters can be empty and still carry evidence.
            if c.used == 0 && c.observation.is_none() {
                self.0.remove(&id);
            }
        }
    }
}
