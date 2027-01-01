//! An operator can describe the surfaces an agent can reach. A passive
//! hardware sample has a separate lifetime and can never create a worker.
use super::*;
use crate::{compute::Sample, fleet};
use std::collections::BTreeSet;

#[derive(clap::Args)]
pub(super) struct Sharing {
    /// Reject an edit if activity changed since the reviewed bus status.
    #[arg(long)]
    expect_head: Option<u64>,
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
    /// Reject a link if activity changed since the reviewed bus status.
    #[arg(long)]
    expect_head: Option<u64>,
    /// One or more agents known to use this machine.
    #[arg(long, value_delimiter = ',', required = true)]
    agent: Vec<String>,
    /// Operator-reported access to a specific approved host.
    #[arg(long,conflicts_with_all=["hosted","measurement"],required_unless_present_any=["hosted","measurement","remove"])]
    host: Option<String>,
    /// Operator-reported provider computer, independent from any connected Mac.
    #[arg(long,value_parser=["linux","macos","windows","unknown"],conflicts_with="measurement")]
    hosted: Option<String>,
    /// Read a recent v1 compute.py measurement from this provider computer via stdin.
    #[arg(long)]
    measurement: bool,
    /// Forget what was recorded of these agents: this --host, or without one the provider computer.
    #[arg(long, conflicts_with_all = ["hosted", "measurement"])]
    remove: bool,
}

fn place(agent: &str, host: Option<&str>) -> String {
    match host {
        Some(host) => format!("{agent}:host:{host}"),
        None => format!("{agent}:hosted"),
    }
}

impl Device {
    fn key(&self) -> String {
        place(&self.agent, self.host.as_deref())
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
    // Live telemetry refreshes on an already-observed computer update metrics
    // without flooding the event log. Record only durable fields and freshness.
    pub(super) fn event_state(&self, at: u64) -> Result<(u64, bool, String)> {
        let sample = self
            .sample
            .as_ref()
            .map(|s| (&s.platform, s.cpu_threads, s.ram_total_bytes, &s.spool));
        let sig = hash(&(
            &self.agent,
            &self.host,
            &self.platform,
            &self.reported_os,
            &self.shared_by,
            sample,
        ))?;
        let fresh = self.sample.as_ref().is_some_and(|s| s.fresh(at));
        Ok((self.observed_at, fresh, sig))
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
            if let Some(version) = &s.spool {
                row["spool"] = json!(version)
            }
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
// Compare inside the team lock. Even a valid preflight can race an operator
// editing the same computer or a newly observed roster.
fn reviewed(team: &Team, head: Option<u64>) -> Result<()> {
    ensure!(
        head.is_none_or(|n| n == team.bus.head),
        "network changed, review the current computer links"
    );
    Ok(())
}

pub(super) fn register(pool: &Pool, state: &Path, opts: Options) -> Result<Value> {
    let sample = if opts.measurement {
        ensure!(
            opts.agent.len() == 1,
            "a measurement belongs to one provider computer"
        );
        let s: Sample = input()?;
        ensure!(
            s.valid(),
            "invalid computer receipt, pass on what adapters/compute.py prints"
        );
        ensure!(
            s.fresh(now()),
            "stale computer receipt, run adapters/compute.py there again and check its clock"
        );
        Some(s)
    } else {
        None
    };
    if opts.remove {
        return remove(pool, state, &opts);
    }
    if let Some(h) = &opts.host {
        fleet::allowed(pool, h)?
    }
    edit(pool, state, None, |t| {
        reviewed(t, opts.expect_head)?;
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
                // A repeated operator report must not retire a hardware sample, unless that is
                // from long ago and of another system.
                let same =
                    |s: &Sample| s.fresh(now()) || Some(&s.platform) == row.reported_os.as_ref();
                if row.sample.is_none()
                    && (old.reported_os == row.reported_os || old.sample.as_ref().is_some_and(same))
                {
                    continue;
                }
                ensure!(
                    // The time of an operator report does not order samples, nor
                    // does a sample left in the future by a clock that stepped back.
                    old.sample.as_ref().is_none_or(|s| !s.fresh(now()))
                        || old.observed_at <= row.observed_at,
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

fn remove(pool: &Pool, state: &Path, opts: &Options) -> Result<Value> {
    edit(pool, state, None, |t| {
        reviewed(t, opts.expect_head)?;
        for agent in &opts.agent {
            let id = place(agent, opts.host.as_deref());
            ensure!(
                t.bus.devices.remove(&id).is_some(),
                "no such computer is recorded for {agent}, `spool bus status` lists them"
            );
        }
        Ok(true)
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
        reviewed(team, opts.expect_head)?;
        ensure!(
            ids.iter().all(|a| team.agents.contains_key(a)),
            "unknown member"
        );
        let device = team
            .bus
            .devices
            .get_mut(&place(&opts.owner, None))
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

// In the operator directory only, distinguish manual links from automatic
// roster membership. Editing a union must not turn transient bots into pins.
pub(super) fn directory(t: &Team, at: u64) -> Vec<Value> {
    let mut rows = inventory(t, at);
    if let Some(device) = t.bus.devices.get("grok-bot:hosted")
        && t.agents[&device.agent].provider == "grok"
        && let Some(row) = rows
            .iter_mut()
            .find(|r| r["kind"] == "hosted" && r["agent"] == "grok-bot")
    {
        row["manual_shared_by"] = json!(device.shared_by);
    }
    rows
}

// Group hosts by the actual configured alias and hosted machines by their
// owner. The presence of additional users never multiplies machine counts.
pub(in crate::team) fn inventory(t: &Team, at: u64) -> Vec<Value> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_keeps_automatic_members_out_of_the_editor_selection() {
        let bot = "gb-0123456789abcdef0123456789abcdef";
        let mut team: Team = serde_json::from_value(json!({
            "version":1, "pool_sha256":"a".repeat(64), "revision":1, "share_all":true,
            "memories":{}, "messages":{}, "agents":{
                "grok-bot":{"id":"grok-bot","provider":"grok","channel":"grok-bot","role":"agent"},
                "qa":{"id":"qa","provider":"example","channel":"mcp","role":"agent"}
            },
            "bus":{"head":1,"events":[],"routes":{},"deliveries":{},"devices":{
                "grok-bot:hosted":{"agent":"grok-bot","reported_os":"linux","observed_at":1,"shared_by":["qa"]}
            }}
        })).unwrap();
        let roster: crate::team::roster::Roster = serde_json::from_value(json!({
            "version":1,"observed_at":now(),"state":"ok","source":"accessibility",
            "hierarchy":"unknown","links":[],"members":[{"id":bot,"kind":"agent"}],"truncated":false
        }))
        .unwrap();
        roster.merge(&mut team).unwrap();
        let row = &directory(&team, now())[0];
        assert_eq!(row["shared_by"], json!([bot, "qa"]));
        assert_eq!(row["manual_shared_by"], json!(["qa"]));
        assert!(inventory(&team, now())[0].get("manual_shared_by").is_none());
        team.bus
            .devices
            .get_mut("grok-bot:hosted")
            .unwrap()
            .shared_by
            .clear();
        let updated = &directory(&team, now())[0];
        assert_eq!(updated["shared_by"], json!([bot]));
        assert_eq!(updated["manual_shared_by"], json!([]));
    }
}
