//! An operator can describe the surfaces an agent can reach. A passive
//! hardware sample has a separate lifetime and can never create a worker.
use super::*;
use crate::{compute::Sample, fleet};
use std::collections::BTreeSet;

#[derive(clap::Args)]
pub(super) struct Sharing {
    /// Agent already associated with the hosted computer.
    #[arg(long)]
    owner: String,
    /// Replace the member list with these agent IDs.
    #[arg(long, value_delimiter = ',', required_unless_present = "clear")]
    agent: Vec<String>,
    /// Stop sharing this computer with manually linked members.
    #[arg(long, conflicts_with = "agent")]
    clear: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Device {
    pub agent: String,
    pub host: Option<String>,
    pub observed_at: u64,
    pub platform: Option<String>,
    reported_os: Option<String>,
    sample: Option<Sample>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    shared_by: Vec<String>,
}

#[derive(clap::Args)]
pub(super) struct Options {
    /// One or more agents known to use this machine.
    #[arg(long, value_delimiter = ',', required = true)]
    agent: Vec<String>,
    /// Operator-reported access to a specific approved host.
    #[arg(long,conflicts_with_all=["hosted","measurement"],required_unless_present_any=["hosted","measurement"])]
    host: Option<String>,
    /// Operator-reported provider computer, independent from any connected Mac.
    #[arg(long,value_parser=["linux","macos","windows","unknown"],conflicts_with="measurement")]
    hosted: Option<String>,
    /// Read a recent v1 compute.py measurement from this provider computer via stdin.
    #[arg(long)]
    measurement: bool,
}

impl Device {
    fn key(&self) -> String {
        format!(
            "{}:{}",
            self.agent,
            self.host
                .as_ref()
                .map(|h| format!("host:{h}"))
                .unwrap_or_else(|| "hosted".into())
        )
    }
    pub fn valid(&self, id: &str, pool: &Pool, t: &Team) -> bool {
        id == self.key()
            && self.observed_at > 0
            && t.agents.contains_key(&self.agent)
            && self
                .host
                .as_deref()
                .is_none_or(|h| fleet::allowed(pool, h).is_ok())
            && (self.host.is_none() || self.shared_by.is_empty())
            && self.shared_by.windows(2).all(|p| p[0] < p[1])
            && self
                .shared_by
                .iter()
                .all(|id| id != &self.agent && t.agents.contains_key(id))
            && self
                .reported_os
                .as_deref()
                .is_none_or(|p| matches!(p, "linux" | "macos" | "windows" | "unknown"))
            && match &self.sample {
                None => {
                    self.platform.is_none() && self.host.is_some() != self.reported_os.is_some()
                }
                Some(s) => {
                    s.valid()
                        && self.host.is_none()
                        && self.platform.as_ref() == Some(&s.platform)
                        && self.observed_at == s.observed_at
                }
            }
    }
    fn state(&self, at: u64) -> &'static str {
        match &self.sample {
            None => "reported",
            Some(s) if s.fresh(at) => "observed",
            Some(_) => "stale",
        }
    }
    pub fn row(&self, at: u64) -> Value {
        let mut row = json!({"agent":self.agent,"kind":if self.host.is_some(){"connected"}else{"hosted"},
            "state":self.state(at),"observed_at":self.observed_at});
        if let Some(h) = &self.host {
            row["host"] = json!(h)
        }
        if let Some(os) = self.platform.as_ref().or(self.reported_os.as_ref()) {
            row["platform"] = json!(os)
        }
        if let Some(s) = &self.sample {
            row["cpu_threads"] = json!(s.cpu_threads);
            row["ram_total_bytes"] = json!(s.ram_total_bytes);
            if let Some(n) = s.disk_free_bytes {
                row["disk_free_bytes"] = json!(n)
            }
            if let Some(metrics) = s.live_metrics(at) {
                row.as_object_mut().unwrap().extend(metrics);
            }
        }
        row
    }
    fn members(&self, t: &Team) -> BTreeSet<String> {
        let mut members: BTreeSet<_> = self.shared_by.iter().cloned().collect();
        // The product's bots share a single account computer. Give each a
        // relationship to it, never one execution surface per conversation.
        if self.host.is_none()
            && self.agent == "grok-bot"
            && t.agents[&self.agent].provider == "grok"
            && let Some(roster) = &t.roster
        {
            members.extend(t.agents.keys().filter(|id| roster.contains(id)).cloned());
        }
        members
    }
    pub fn graph(&self, t: &Team, g: &mut Graph, at: u64) {
        let id = format!("agent:{}", self.agent);
        if let Some(host) = &self.host {
            g.link(&id, &format!("host:{host}"), "reported_access");
        } else {
            let computer = format!("computer:agent:{}", self.agent);
            let n = g.add(
                &computer,
                &format!("{} · hosted computer", self.agent),
                self.state(at),
                Some(&t.agents[&self.agent].provider),
            );
            n.observed_at = Some(self.observed_at);
            if let Some(os) = self.platform.as_ref().or(self.reported_os.as_ref()) {
                n.evidence.push(format!("Platform · {os}"))
            }
            if let Some(s) = &self.sample {
                n.evidence.push(format!(
                    "{} threads · {} GiB RAM",
                    s.cpu_threads,
                    s.ram_total_bytes >> 30
                ));
            } else {
                n.evidence
                    .push("Reported by operator. Hardware unverified.".into())
            }
            g.link(&id, &computer, "hosted_on");
            for member in self.members(t) {
                g.link(&format!("agent:{member}"), &computer, "shares_computer");
            }
        }
    }
}
pub(super) fn register(pool: &Pool, state: &Path, opts: Options) -> Result<Value> {
    let sample = if opts.measurement {
        ensure!(
            opts.agent.len() == 1,
            "a measurement belongs to one provider computer"
        );
        let s: Sample = input()?;
        ensure!(
            s.valid() && s.fresh(now()),
            "stale or invalid computer receipt"
        );
        Some(s)
    } else {
        None
    };
    if let Some(h) = &opts.host {
        fleet::allowed(pool, h)?
    }
    edit(pool, state, None, |t| {
        let mut changed = false;
        for agent in opts.agent {
            ensure!(t.agents.contains_key(&agent), "unknown member");
            ensure!(
                opts.host.is_some() || !agent.starts_with("gb-"),
                "link the shared Grok Bot computer"
            );
            let mut row = Device {
                agent,
                shared_by: vec![],
                host: opts.host.clone(),
                reported_os: opts.hosted.clone(),
                observed_at: sample.as_ref().map_or_else(now, |s| s.observed_at),
                platform: sample.as_ref().map(|s| s.platform.clone()),
                sample: sample.clone(),
            };
            let id = row.key();
            if let Some(old) = t.bus.devices.get(&id) {
                row.shared_by.clone_from(&old.shared_by);
                if old.host == row.host
                    && row.sample.is_none()
                    && old.reported_os == row.reported_os
                {
                    continue;
                }
                ensure!(
                    old.observed_at <= row.observed_at,
                    "out of order computer receipt"
                );
                if let (Some(a), Some(b)) = (&old.sample, &row.sample)
                    && a.observed_at == b.observed_at
                {
                    ensure!(hash(a)? == hash(b)?, "conflicting computer receipts");
                    continue;
                }
            }
            changed = true;
            t.bus.devices.insert(id, row);
        }
        Ok(changed)
    })?;
    super::status(pool, state)
}

pub(super) fn share(pool: &Pool, state: &Path, opts: Sharing) -> Result<Value> {
    let ids: BTreeSet<_> = opts.agent.iter().cloned().collect();
    ensure!(
        (!ids.is_empty() || opts.clear)
            && ids.len() == opts.agent.len()
            && !ids.contains(&opts.owner),
        "choose distinct additional agents"
    );
    edit(pool, state, None, |team| {
        ensure!(
            ids.iter().all(|a| team.agents.contains_key(a)),
            "unknown member"
        );
        let device = team
            .bus
            .devices
            .get_mut(&format!("{}:hosted", opts.owner))
            .context("register the hosted computer first")?;
        let members: Vec<_> = ids.into_iter().collect();
        if device.shared_by == members {
            return Ok(false);
        }
        device.shared_by = members;
        Ok(true)
    })?;
    super::status(pool, state)
}

// Group hosts by the actual configured alias and hosted machines by their
// owner. The presence of additional users never multiplies machine counts.
pub(super) fn inventory(t: &Team, at: u64) -> Vec<Value> {
    let mut rows = vec![];
    let mut hosts = Map::<Vec<&Device>>::new();
    for device in t.bus.devices.values() {
        if let Some(h) = &device.host {
            hosts.entry(h.clone()).or_default().push(device);
            continue;
        }
        let mut row = device.row(at);
        let members = device.members(t);
        if !members.is_empty() {
            row["shared_by"] = json!(members)
        }
        rows.push(row);
    }
    for devices in hosts.values() {
        let mut row = devices[0].row(at);
        if devices.len() > 1 {
            row["shared_by"] = json!(devices[1..].iter().map(|d| &d.agent).collect::<Vec<_>>());
            row["observed_at"] = json!(devices.iter().map(|d| d.observed_at).min());
        }
        rows.push(row);
    }
    rows
}
