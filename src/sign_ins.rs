//! Which sign-ins and keys work no longer. Calls tell it first, and tools say it
//! for free. It is kept with the ledger, so that no more work goes where nobody
//! would answer, and goes on when somebody has signed in again.
use crate::{
    Permissions, access,
    fleet::LOCAL,
    health, integrations, rehearsal,
    spec::{Map, Pool},
    storage::trial,
    store::{Ledger, change, now},
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    path::Path,
    sync::mpsc::{RecvTimeoutError, Sender, channel},
    thread,
    time::Duration,
};

/// Those with a command that says whether somebody is signed in.
const TELL: [&str; 5] = ["codex", "claude", "devin", "grok", "agy"];
const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ended {
    pub since: u64,
    /// No call goes there before this. The next one then finds out by itself.
    pub again: u64,
    /// Its tool says so. Otherwise its provider refused a call.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub told: bool,
}

/// By computer, then by tool or by the provider of a key.
pub type AllEnded = Map<Map<Ended>>;

/// Where a worker signs in.
pub(crate) fn place<'a>(pool: &'a Pool, id: &str) -> Option<(&'a str, &'a str)> {
    let worker = pool.resources.get(id)?;
    let (kind, name) = integrations::adapter(worker, &pool.groups[&worker.group].billing);
    let own = worker.target.is_none() && matches!(kind, "cli" | "api");
    let host = worker.host.as_deref().unwrap_or(LOCAL);
    Some((host, name.filter(|_| own)?))
}

fn ended<'a>(ledger: &'a Ledger, pool: &Pool, id: &str) -> Option<&'a Ended> {
    let (host, tool) = place(pool, id)?;
    ledger.signed_out.get(host)?.get(tool)
}

/// Whether a call of this worker may find out how it is.
pub(crate) fn may(ledger: &Ledger, pool: &Pool, id: &str, at: u64) -> bool {
    ended(ledger, pool, id).is_none_or(|ended| ended.again <= at)
}

/// Workers that need somebody to sign in.
pub(crate) fn needed(pool: &Pool, ledger: &Ledger) -> BTreeSet<String> {
    let sure = |ended: &Ended| ended.told || ended.again > ended.since + MINUTE;
    let out = |id: &&String| ended(ledger, pool, id).is_some_and(sure);
    pool.resources.keys().filter(out).cloned().collect()
}

/// Keep what a call told about the sign-in of its worker. One refusal can pass,
/// because a tool renews what has run out when it starts the next time.
pub(crate) fn heard(ledger: &mut Ledger, pool: &Pool, id: &str, works: bool) {
    let Some((host, tool)) = place(pool, id) else {
        return;
    };
    let at = now();
    let first = Ended {
        since: at,
        again: at,
        told: false,
    };
    let tools = ledger.signed_out.entry(host.into()).or_default();
    if works {
        tools.remove(tool);
    } else {
        let new = !tools.contains_key(tool);
        let ended = tools.entry(tool.into()).or_insert(first);
        // A call that began before the first refusal is no new try.
        if ended.again <= at {
            ended.again = at + if new { MINUTE } else { HOUR };
        }
    }
    ledger.signed_out.retain(|_, tools| !tools.is_empty());
}

/// Write to the ledger only what is new. Whoever asks next says it again.
fn edit(state: &Path, update: impl Fn(&mut AllEnded)) {
    let update = |all: &mut AllEnded| {
        update(all);
        all.retain(|_, tools| !tools.is_empty());
    };
    let Ok(ledger) = Ledger::load(state) else {
        return;
    };
    let mut new = ledger.signed_out.clone();
    update(&mut new);
    if new != ledger.signed_out {
        let _ = change(state, |ledger| {
            update(&mut ledger.signed_out);
            Ok(())
        });
    }
}

/// Keep what a tool says about itself. Where nobody is signed in it still gets the
/// next call, because a tool can be wrong about that. See `look`.
fn told(all: &mut AllEnded, host: &str, tool: &str, works: bool) {
    let tools = all.entry(host.into()).or_default();
    if works {
        tools.retain(|name, ended| name != tool || !ended.told);
    } else {
        let at = now();
        let new = Ended {
            since: at,
            again: at,
            told: true,
        };
        tools.entry(tool.into()).or_insert(new).told = true;
    }
}

/// Keep that the tools of these workers say nobody is signed in.
pub(crate) fn none_for<'a>(pool: &Pool, state: &Path, ids: impl Iterator<Item = &'a String>) {
    let places: Vec<_> = ids.filter_map(|id| place(pool, id)).collect();
    if !places.is_empty() {
        edit(state, |all| {
            for (host, tool) in &places {
                told(all, host, tool, false);
            }
        });
    }
}

/// Keep what the tools of these computers said, and try those with a new version.
fn keep<'a>(
    pool: &Pool,
    state: &Path,
    machines: impl Iterator<Item = (&'a String, &'a Value)> + Clone,
) {
    let machines = machines.filter(|(_, row)| row["scan_failed"] == false);
    edit(state, |all| {
        for (host, row) in machines.clone() {
            for tool in TELL {
                let said = &row["providers"][tool];
                let used = said["workers"]
                    .as_array()
                    .is_some_and(|ids| !ids.is_empty());
                if used && said["state"] != "unknown" {
                    told(all, host, tool, said["state"] != "signed_out");
                }
            }
        }
    });
    for (host, row) in machines {
        // Whoever asks next tries it again.
        let _ = rehearsal::run(pool, state, host, row);
    }
}

/// Ask the tools of these computers, and keep what they say.
pub(crate) fn ask(pool: &Pool, state: &Path, hosts: &[String]) -> Map<Value> {
    let machines = access::scan(pool, state, hosts, true);
    keep(pool, state, machines.iter());
    machines
}

/// What `spool access` answers.
pub fn run(pool: &Pool, state: &Path, opts: access::Options) -> Result<Value> {
    let refresh = opts.refresh;
    if refresh {
        // A person asks after signing in, so what a provider refused may work now.
        edit(state, |all| {
            for tools in all.values_mut() {
                tools.retain(|_, ended| ended.told);
            }
        });
    }
    let report = access::run(pool, state, opts)?;
    if refresh && let Some(machines) = report["machines"].as_object() {
        keep(pool, state, machines.iter());
    }
    Ok(report)
}

/// Calls of these workers ended without a cause. Their tools say for free whether
/// somebody is signed in. If nobody is, the next call has to wait.
pub(crate) fn look<'a>(pool: &Pool, state: &Path, ids: impl Iterator<Item = &'a String>) {
    let places = ids.filter_map(|id| place(pool, id));
    for (host, tool) in places.filter(|(_, tool)| TELL.contains(tool)) {
        if access::asked(pool, state, host).is_none_or(|at| at + MINUTE <= now()) {
            ask(pool, state, &[host.to_owned()]);
        }
        edit(state, |all| {
            let ended = all.get_mut(host).and_then(|tools| tools.get_mut(tool));
            if let Some(ended) = ended.filter(|ended| ended.told) {
                ended.again = now() + HOUR;
            }
        });
    }
}

/// Whether to ask again. One that is signed out or not understood is asked often, so
/// that its work goes on soon after somebody signed in or updated it.
fn due(pool: &Pool, state: &Path, ledger: &Ledger, host: &str) -> bool {
    let tools = ledger.signed_out.get(host);
    let out = tools.is_some_and(|tools| tools.values().any(|ended| ended.told));
    let out = out || rehearsal::waits(ledger, host);
    let pause = if out { 10 * MINUTE } else { HOUR };
    access::asked(pool, state, host).is_none_or(|at| at + pause <= now())
}

/// Ask the tools of every computer in use now and then, until the answer of this
/// is dropped. Work that runs tells more, so nothing waits for it.
pub(crate) fn follow(pool: &Pool, permissions: &Permissions, state: &Path) -> Sender<()> {
    let (stop, stopped) = channel();
    let mut hosts = health::peers(pool, permissions);
    hosts.insert(LOCAL.into());
    hosts.retain(|host| {
        let on = pool.resources.iter().filter(|(_, worker)| !worker.disabled);
        let mut places = on.filter_map(|(id, _)| place(pool, id));
        places.any(|(at, tool)| at == host && TELL.contains(&tool))
    });
    if hosts.is_empty() || trial(state) {
        return stop;
    }
    let (pool, state) = (pool.clone(), state.to_owned());
    thread::spawn(move || {
        while stopped.recv_timeout(Duration::from_secs(MINUTE)) == Err(RecvTimeoutError::Timeout) {
            let ledger = Ledger::load(&state).unwrap_or_default();
            let due = hosts
                .iter()
                .filter(|host| due(&pool, &state, &ledger, host));
            let due: Vec<_> = due.cloned().collect();
            if !due.is_empty() {
                ask(&pool, &state, &due);
            }
        }
    });
    stop
}
