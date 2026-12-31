//! Short-lived observations are advisory until rechecked at reservation.
//! Never carry readiness across runs or expose a worker's raw diagnostics.
use crate::{
    Permissions,
    models::name::{self, Listed, Offer},
    rests, sign_ins,
    spec::*,
    store::{Ledger, change, now},
    transport,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::Path,
    sync::{Mutex, PoisonError},
    thread,
    time::{Duration, Instant},
};

const FRESH: Duration = Duration::from_secs(30);
/// A worker on another computer that says nothing for this long is not refused. Its
/// computer sleeps, or the line to it swallows everything.
const SILENCE: Duration = Duration::from_secs(2);

/// Workers whose computer gave no answer, by all that the pool says of them, and when each
/// was last asked.
static SILENT: Mutex<Map<Instant>> = Mutex::new(Map::new());

pub fn authorize(pool: &Pool, permissions: &Permissions, id: &str) -> Result<()> {
    let r = &pool.resources[id];
    let billing = &pool.groups[&r.group].billing;
    ensure!(!r.disabled, "resource disabled: {id}");
    ensure!(
        billing == "local"
            || permissions.allow.contains(billing)
            || (permissions.all_in && matches!(billing.as_str(), "credit" | "subscription")),
        "requires --allow {billing}"
    );
    ensure!(
        r.host.is_none() || permissions.all_in || permissions.allow.iter().any(|x| x == "ssh"),
        "requires --allow ssh"
    );
    ensure!(
        r.target.is_none() || permissions.live,
        "execution target requires --live: {id}"
    );
    Ok(())
}

/// The SSH peers that a shift with these permissions may use.
pub fn peers(pool: &Pool, permissions: &Permissions) -> BTreeSet<String> {
    pool.resources
        .iter()
        .filter(|(id, _)| permissions.live && authorize(pool, permissions, id).is_ok())
        .filter_map(|(_, r)| r.host.clone())
        .collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    version: u8,
    state: String,
    evidence: String,
    billing_class: Option<String>,
    #[serde(default, deserialize_with = "crate::topology::optional_target")]
    target: Option<crate::topology::Target>,
    /// What its tool can use, where the check costs nothing and says so.
    #[serde(default)]
    models: Map<Offer>,
}

#[derive(Clone, Serialize)]
pub struct Observation {
    state: String,
    evidence: String,
    checked_at: u64,
    #[serde(skip)]
    started: Instant,
    #[serde(skip)]
    models: Map<Offer>,
    #[serde(skip)]
    recovery: bool,
    /// The program that is not on this computer, or the variable that has no value here, so
    /// that nobody could be asked.
    #[serde(skip)]
    missing: Option<String>,
    /// The command that opens its sign-in.
    #[serde(skip)]
    sign_in: Option<String>,
    /// The computer it was asked on, if that is another one.
    #[serde(skip)]
    host: Option<String>,
    /// Whether it starts sessions in the cloud of its maker.
    #[serde(skip)]
    away: bool,
}

impl Observation {
    fn unknown(reason: &str) -> Self {
        Self {
            state: "unknown".into(),
            evidence: reason.to_owned(),
            checked_at: now(),
            started: Instant::now(),
            models: Map::new(),
            recovery: false,
            missing: None,
            sign_in: None,
            host: None,
            away: false,
        }
    }

    fn observe(pool: &Pool, id: &str) -> Self {
        let r = &pool.resources[id];
        if !r.probe {
            return Self::unknown("probe_unsupported");
        }
        let hosted = crate::topology::Environment::HostedSession;
        let mut result = Self {
            host: r.host.clone(),
            away: r
                .target
                .as_ref()
                .is_some_and(|target| target.kind == hosted),
            ..Self::unknown("probe_failed")
        };
        if let Some(variable) = transport::unnamed_account(&r.env) {
            result.missing = Some(variable.clone());
            result.state = "unavailable".into();
            result.evidence = "settings_missing".into();
            return result;
        }
        // Some workers can't use apps. Better to learn that before a task.
        let hands = crate::hands::offer(pool, id, "probe").unwrap_or_default();
        let Ok(out) = transport::worker(r, None, None, hands) else {
            let here = r.command.first().filter(|_| r.host.is_none());
            result.missing = here
                .filter(|name| transport::program(name).is_none())
                .cloned();
            return result;
        };
        if !out.success {
            return result;
        }
        result.evidence = "invalid_probe".into();
        let Some(reply) = transport::object::<Reply>(&out.stdout) else {
            return result;
        };
        // Accept a closed vocabulary. Neither errors nor traces may include
        // arbitrary stdout, even when it was valid JSON.
        let valid = matches!(
            (reply.state.as_str(), reply.evidence.as_str()),
            (
                "available",
                "worker_ready" | "model_listed" | "cli_present" | "settings_present"
            ) | (
                "unavailable",
                "worker_unavailable"
                    | "model_missing"
                    | "server_unreachable"
                    | "cli_missing"
                    | "signed_out"
                    | "settings_missing"
                    | "workspace_invalid"
                    | "project_invalid"
                    | "sandbox_missing"
                    | "placeholder"
            ) | ("unknown", "inventory_unknown")
        );
        if reply.version != 1 || !valid {
            return result;
        }
        // A local launcher or a model list alone says nothing about a
        // remote environment, its billing scope, or an accelerator allocation.
        if reply.state == "available"
            && (r.target != reply.target
                || (r.target.is_some()
                    && (reply.evidence != "worker_ready" || reply.billing_class.is_none())))
        {
            result.evidence = "target_unconfirmed".into();
            return result;
        }
        if let Some(actual) = reply.billing_class {
            let configured = &pool.groups[&r.group].billing;
            if actual != *configured && !(actual == "api" && configured == "credit") {
                result.evidence = "billing_mismatch".into();
                return result;
            }
        }
        result.state = reply.state;
        result.evidence = reply.evidence;
        if result.evidence == "signed_out" {
            result.sign_in = sign_ins::opened_by(pool, id);
        }
        let plain = |offer: Offer| offer.shown(|text| crate::trace::shown(text, &[]));
        let models = reply.models.into_iter();
        result.models = models.map(|(id, offer)| (id, plain(offer))).collect();
        result
    }

    /// The same, but one whose computer gave no answer a moment ago keeps nobody waiting.
    /// It is asked again beside the work.
    fn soon(pool: &Pool, id: &str) -> Self {
        let Some((host, key)) = pool.resources[id]
            .host
            .clone()
            .zip(hash(&pool.resources[id]).ok())
        else {
            return Self::observe(pool, id);
        };
        let mut silent = SILENT.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(last) = silent.get_mut(&key) else {
            drop(silent);
            return Self::hear(pool, id, key);
        };
        if last.elapsed() >= FRESH {
            *last = Instant::now();
            let (pool, id) = (pool.clone(), id.to_owned());
            let _ = thread::Builder::new().spawn(move || Self::hear(&pool, &id, key));
        }
        Self {
            host: Some(host),
            ..Self::unknown("probe_failed")
        }
    }

    /// Ask it, and remember whether its computer said anything.
    fn hear(pool: &Pool, id: &str, key: String) -> Self {
        let seen = Self::observe(pool, id);
        let mut silent = SILENT.lock().unwrap_or_else(PoisonError::into_inner);
        if seen.evidence == "probe_failed" && seen.started.elapsed() >= SILENCE {
            silent.insert(key, Instant::now());
        } else {
            silent.remove(&key);
        }
        seen
    }

    pub(crate) fn ready(&self) -> bool {
        self.state == "available"
    }

    fn require(&self, id: &str) -> Result<()> {
        ensure!(self.started.elapsed() < FRESH, "stale probe: {id}");
        let step = match self.evidence.as_str() {
            "server_unreachable" => ". Start its server.",
            "model_missing" => ". Load its model, for Ollama with ollama pull.",
            "cli_missing" => ". Install its program, or put it on PATH.",
            "signed_out" if self.sign_in.is_some() => "",
            "signed_out" => ". Sign in to its program.",
            "sandbox_missing" => {
                ". Its sandbox needs bubblewrap and socat. On Debian and Ubuntu: \
                 sudo apt-get install bubblewrap socat"
            }
            "placeholder" => ". Fill in what its command in pool.json leaves open.",
            "workspace_invalid" => ". Its workspace has to be an empty folder.",
            "project_invalid" => {
                ". Its project has to be the top folder of a Git repository with a commit."
            }
            "billing_mismatch" => ". Check its group billing in pool.json.",
            "settings_missing" if self.away => {
                ". This page names its keys and settings: \
                 https://github.com/ashlrai/spool/blob/main/docs/hosted.md"
            }
            "settings_missing" if self.missing.is_some() => "",
            "settings_missing" => {
                ". This page names its keys and settings: \
                 https://github.com/ashlrai/spool/blob/main/docs/providers.md"
            }
            _ => "",
        };
        let there = match (&self.host, self.evidence.as_str()) {
            (Some(host), "probe_failed") => format!(
                ". See whether `ssh {host} true` works without a question, and with \
                 `spool peer --host {host} --check` whether its worker is there."
            ),
            (Some(host), "invalid_probe") => format!(". {}", transport::hidden(host)),
            (_, "signed_out") => match self.sign_in.as_deref() {
                Some(command) => format!(". Sign in with `{command}`."),
                None => String::new(),
            },
            (_, "settings_missing") => match self.missing.as_deref() {
                Some(variable) => format!(". {}", transport::name_account(variable)),
                None => String::new(),
            },
            _ => match self.missing.as_deref() {
                Some(python) if python == transport::PYTHON => {
                    ". It starts with Python 3.9 or newer, which is not on PATH. Install that"
                        .into()
                }
                Some(name) => format!(". `{name}` is not on PATH. Install it"),
                None => String::new(),
            },
        };
        ensure!(
            self.ready(),
            "probe {}: {id} ({}){step}{there}",
            self.state,
            self.evidence
        );
        Ok(())
    }
}

/// How many calls of this group are in flight, and how many units it still has.
fn room(ledger: &Ledger, pool: &Pool, group: &str) -> (usize, u64) {
    let busy = ledger.busy(pool, group);
    let spent = ledger.spent.get(group).copied().unwrap_or(0);
    (busy, pool.groups[group].limit.saturating_sub(spent))
}

/// Keep the lists of models that came along, where they are news.
fn keep_lists(pool: &Pool, state: &Path, reports: &Map<Observation>) -> Result<()> {
    let mut news: Vec<_> = reports
        .iter()
        .filter(|(_, seen)| !seen.models.is_empty())
        .filter_map(|(id, seen)| Some((name::list(&pool.resources[id])?, &seen.models)))
        .collect();
    if !news.is_empty() {
        let known = Ledger::load(state)?.listed;
        news.retain(|(tool, models)| known.get(tool).is_none_or(|old| old.models != **models));
    }
    if news.is_empty() {
        return Ok(());
    }
    change(state, |l| {
        for (tool, models) in news {
            let models = models.clone();
            l.listed.insert(tool, Listed { at: now(), models });
        }
        Ok(())
    })
}

/// Only probe eligible resources, once per snapshot, with bounded parallelism.
pub fn inspect<'a>(
    pool: &Pool,
    state: &Path,
    permissions: &Permissions,
    ids: impl Iterator<Item = &'a String>,
) -> Map<Observation> {
    if !permissions.live {
        return Map::new();
    }
    inspect_with(pool, state, permissions, ids, |id| {
        Observation::soon(pool, id)
    })
}

pub(crate) fn inspect_dispatch<'a>(
    pool: &Pool,
    state: &Path,
    permissions: &Permissions,
    ids: impl Iterator<Item = &'a String>,
    ledger: &Ledger,
    checked: &Map<Observation>,
) -> Map<Observation> {
    let needs = |id: &str| rests::needs_probe(pool, ledger, id);
    inspect_with(
        pool,
        state,
        permissions,
        ids.filter(|id| {
            let seen = checked.get(*id);
            if needs(id) {
                seen.is_none_or(|o| !o.recovery || o.started.elapsed() >= FRESH)
            } else {
                permissions.live && seen.is_none()
            }
        }),
        |id| {
            if needs(id) {
                let mut result = recovery_probe(pool, state, id, ledger.first);
                result.recovery = true;
                result
            } else {
                Observation::soon(pool, id)
            }
        },
    )
}

fn recovery_probe(pool: &Pool, state: &Path, id: &String, first: bool) -> Observation {
    let mut lease = None;
    let claimed = change(state, |ledger| {
        let at = now();
        let mut trial = ledger.clone();
        trial.first = first;
        if rests::needs_probe(pool, ledger, id)
            && trial.stage_at(pool, std::slice::from_ref(id), at).is_ok()
        {
            let end = at + 60;
            if rests::claim_probe(ledger, id, at, end) {
                lease = Some(end);
            }
        }
        Ok(())
    });
    let (Ok(()), Some(end)) = (claimed, lease) else {
        return Observation::unknown("recovery_pending");
    };
    let result = Observation::soon(pool, id);
    if change(state, |ledger| {
        rests::finish_probe(ledger, id, end, result.ready(), now());
        Ok(())
    })
    .is_err()
    {
        return Observation::unknown("recovery_pending");
    }
    result
}

fn inspect_with<'a>(
    pool: &Pool,
    state: &Path,
    permissions: &Permissions,
    ids: impl Iterator<Item = &'a String>,
    observe: impl Fn(&String) -> Observation + Sync,
) -> Map<Observation> {
    let mut reports = Map::new();
    let ids: Vec<_> = ids
        .filter(|key| authorize(pool, permissions, key).is_ok())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    for batch in ids.chunks(40) {
        thread::scope(|scope| {
            let observe = &observe;
            let jobs: Vec<_> = batch
                .iter()
                .map(|&id| (id, scope.spawn(move || observe(id))))
                .collect();
            for (id, job) in jobs {
                reports.insert(
                    id.clone(),
                    job.join()
                        .unwrap_or_else(|_| Observation::unknown("probe_failed")),
                );
            }
        });
    }
    let out = reports
        .iter()
        .filter(|(_, seen)| seen.evidence == "signed_out");
    sign_ins::none_for(pool, state, out.map(|(id, _)| id));
    // One that cannot be kept now comes along with the next check.
    let _ = keep_lists(pool, state, &reports);
    reports
}

pub fn require<'a>(
    reports: &Map<Observation>,
    permissions: &Permissions,
    ids: impl Iterator<Item = &'a String>,
) -> Result<()> {
    if permissions.live {
        for id in ids {
            reports.get(id).context("missing live probe")?.require(id)?;
        }
    }
    Ok(())
}

/// Whether one of those that could not be used before is seen ready now.
pub(crate) fn back(away: &BTreeSet<String>, reports: &Map<Observation>) -> bool {
    away.iter()
        .filter_map(|id| Some((id, reports.get(id)?)))
        .any(|(id, seen)| seen.require(id).is_ok())
}

pub(crate) fn require_recovery<'a>(
    pool: &Pool,
    reports: &Map<Observation>,
    ledger: &Ledger,
    ids: impl Iterator<Item = &'a String>,
) -> Result<()> {
    for id in ids.filter(|id| rests::needs_probe(pool, ledger, id)) {
        reports
            .get(id)
            .context("missing recovery probe")?
            .require(id)?;
    }
    Ok(())
}

pub fn doctor(pool: &Pool, state: &Path, permissions: &Permissions) -> Result<Value> {
    // A damaged ledger must fail before any probe is spent. Load it again
    // afterwards to include reservations made while the probes ran.
    let ledger = Ledger::load(state)?;
    // No answer can unblock a worker that is turned off, or whose group has no free slots, has
    // expired, or has too few units left. Never hand its secrets to a command after that.
    let at = now();
    let windows = json!(ledger.balances(pool, at));
    let ids = pool.resources.keys().filter(|&id| {
        let r = &pool.resources[id];
        let g = &pool.groups[&r.group];
        let (busy, remaining) = room(&ledger, pool, &r.group);
        let off = ledger
            .clone()
            .stage_at(pool, std::slice::from_ref(id), at)
            .is_err_and(|e| e.to_string() == format!("{id} is turned off"));
        !off && busy < crate::extra::places(&ledger, pool, &r.group, at) as usize
            && remaining as u128 >= r.units as u128
            && g.expires_at.is_none_or(|t| t > at)
            && g.windows.iter().chain(&r.windows).all(|w| {
                // A missing or stale reading proves nothing about what is left.
                let left = windows[w]["remaining"].as_u64();
                !windows[w]["error"].is_null() || left.is_none_or(|n| n as u128 >= r.units as u128)
            })
    });
    let reports = inspect(pool, state, permissions, ids);
    let mut ledger = Ledger::load(state)?;
    if permissions.all_in {
        // A shift with these permissions keeps back what an account gave for today.
        ledger.given = crate::leftover::standing(pool, state, &ledger, now()).given;
    }
    let mut report = diagnose(pool, permissions, &reports, &ledger, now())?;
    let sessions = sign_ins::sessions(pool, &ledger, now());
    if !sessions.is_empty() {
        let row = |(id, why): (String, Option<String>)| {
            // One that was asked can lack something else.
            let asked = || Some(reports.get(&id)?.require(&id).err()?.to_string());
            let why = why.or_else(asked);
            let target = pool.resources[&id].target.as_ref();
            let row =
                json!({"provider":target.map(|t| &t.provider),"can_start":why.is_none(),"why":why});
            (id, row)
        };
        report["sessions"] = sessions.into_iter().map(row).collect();
    }
    if let Some(slow) = crate::meter::slow_sources(pool) {
        report["slow_sources"] = json!(slow);
    }
    report["checks"] = json!({
        "sandboxed":pool.check_inside.is_some(),
        "blocked":crate::sandbox::prove(pool).err().map(|e| e.to_string()),
    });
    if pool.check_inside.is_none() {
        report["checks"]["note"] =
            json!("Checks run with all your rights. Name a sandbox in check_inside to limit them.");
    }
    let open = crate::sandbox::in_reach(pool);
    if !open.is_empty() {
        let words = open.iter().map(|at| format!("\"--tmpfs\", {at:?}"));
        let words: Vec<_> = words.collect();
        report["checks"]["note"] = json!(format!(
            "This sandbox leaves folders open where keys lie or a program listens. Add {} \
             before \"--chdir\" in check_inside, as docs/sandbox.md says.",
            words.join(", ")
        ));
    }
    Ok(report)
}

pub(crate) fn diagnose(
    pool: &Pool,
    permissions: &Permissions,
    reports: &Map<Observation>,
    ledger: &Ledger,
    at: u64,
) -> Result<Value> {
    let mut resources = Map::new();
    let out = sign_ins::needed(pool, ledger);
    // A starter kit holds a template of everything. Nobody asks about those.
    for (id, r) in pool.resources.iter().filter(|(_, r)| !r.disabled) {
        let g = &pool.groups[&r.group];
        let (busy, remaining) = room(ledger, pool, &r.group);
        let why = |first| {
            let mut ledger = ledger.clone();
            ledger.first = first;
            authorize(pool, permissions, id)
                .and_then(|_| ledger.stage_at(pool, std::slice::from_ref(id), at))
                // Nobody probes one that is off or full. The leader does before it asks.
                .and_then(|_| match first && !reports.contains_key(id) {
                    true => Ok(()),
                    false => require(reports, permissions, std::iter::once(id)),
                })
                .err()
                .map(|e| e.to_string())
        };
        // The next call may try whether the tool is right. Until then nobody counts on it.
        let out = || out.contains(id).then(|| sign_ins::missing(pool, id));
        let how = |why: String| match why == format!("nobody is signed in for {id}") {
            true => sign_ins::missing(pool, id),
            false => why,
        };
        let blocked = why(false).map(how).or_else(out);
        let leads = blocked.as_ref().and_then(|_| why(true).or_else(out));
        let said = blocked
            .as_ref()
            .map(|why| crate::meter::plain(pool, ledger, why));
        resources.insert(
            id.clone(),
            json!({
                "group":r.group, "billing":g.billing, "host":r.host,
                "probe":r.probe, "blocked":blocked, "why":said, "leader_blocked":leads,
                "observation":reports.get(id), "free_slots":(crate::extra::places(ledger,pool,&r.group,at) as usize).saturating_sub(busy),
                "remaining_units":remaining,"expires_at":g.expires_at,
                "funding":crate::pace::writer(pool,ledger,at,id),
                "authentication":"unknown","provider_quota":"unknown","credit_balance":"unknown",
            }),
        );
    }
    Ok(
        json!({"version":1,"live":permissions.live,"pool_sha256":hash(pool)?,"as_of":at,
        "resources":resources,"windows":ledger.balances(pool,at),"dispatched":false}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_evidence_is_never_authority_to_run() {
        let mut report = Observation::unknown("worker_ready");
        report.state = "available".into();
        report.require("writer").unwrap();
        report.started -= FRESH;
        assert!(report.require("writer").is_err());
    }

    #[test]
    fn a_worker_whose_program_is_not_here_names_it() {
        let pool = |program: &str| -> Pool {
            serde_json::from_value(serde_json::json!({
                "version":1, "default":"a", "actions":{"a":{"writer":"a"}},
                "groups":{"a":{"slots":1,"limit":1,"billing":"local"}},
                "resources":{"a":{"group":"a","command":[program],"units":1,"probe":true,"context_bytes":4096}},
            }))
            .unwrap()
        };
        let why = |program| {
            let seen = Observation::observe(&pool(program), "a");
            seen.require("a").unwrap_err().to_string()
        };
        let why = why("spool-has-no-such-program");
        assert!(
            why.contains("`spool-has-no-such-program` is not on PATH"),
            "{why}"
        );
    }

    #[test]
    fn another_computer_that_gave_no_answer_has_a_next_step() {
        let mut report = Observation::unknown("probe_failed");
        let here = report.require("writer").unwrap_err().to_string();
        assert!(!here.contains("ssh"), "{here}");
        report.host = Some("mini".into());
        let there = report.require("writer").unwrap_err().to_string();
        for step in ["`ssh mini true`", "`spool peer --host mini --check`"] {
            assert!(there.contains(step), "{there}");
        }
    }
}
