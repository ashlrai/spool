//! The other computers of a pool follow this one. The operator chose them by
//! putting them into the pool. Only what Spool itself put there is renewed: the
//! worker with its fence, and a Spool that was installed in a documented way.
//!
//! This computer fetches and checks each file, and hands it over by SSH. So
//! the others need no sign of GitHub and no tool of it, only Python. There
//! install.py goes by the same rules as here.
use super::{
    keep::{self, Place},
    self_update::{INSTALL, VERSION, script},
    tools::{self, Report},
};
use crate::{
    fleet::{self, LOCAL, Snapshot},
    peer,
    spec::{Map, Pool},
    store::{Ledger, lock, now, save, saved},
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    time::{Duration, SystemTime},
};

const FILE: &str = "hosts.json";

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct Record {
    /// The Spool that looked last. A newer one looks at once.
    version: String,
    next_at: u64,
    hosts: Map<Host>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
struct Host {
    at: u64,
    /// Why nobody could look or change something there, in one word.
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    /// What `spool peer` would say about the worker, or `off`.
    worker: String,
    /// The Spool that saw it, whose worker that is.
    version: String,
    places: Vec<Place>,
}

/// What install.py finds on another computer.
#[derive(Deserialize)]
struct Look {
    status: String,
    reason: Option<String>,
    target: Option<String>,
    #[serde(default)]
    places: Vec<Found>,
}

#[derive(Deserialize)]
struct Found {
    #[serde(flatten)]
    place: Place,
    /// Older than this Spool, and something may take its place.
    behind: bool,
    /// Whether it needs no proof of what is there now.
    known: bool,
    /// Whether the new one is there already, and checked.
    staged: bool,
    busy: bool,
}

impl Host {
    /// Whether another look can bring more, before there is a next version.
    fn open(&self) -> bool {
        self.reason.is_some() || self.worker == "changed" || self.places.iter().any(Place::open)
    }
    /// Whether agents were in the way. Then it needs the moment in which they rest.
    fn busy(&self) -> bool {
        let of = |place: &Place| place.reason.as_deref() == Some("at_work");
        self.reason.as_deref() == Some("agent_works") || self.places.iter().any(of)
    }
}

impl Record {
    fn load(state: &Path) -> Self {
        fs::read(state.join(FILE))
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default()
    }
    fn due(&self) -> bool {
        let at = now();
        self.version != VERSION || !(at < self.next_at && self.next_at <= at + 12 * 3600)
    }
}

pub(super) fn due(pool: &Path) -> bool {
    Record::load(&pool.with_file_name(".spool")).due()
}

/// Look at every computer if it is time. In a pause of the service, look at
/// those at once that had to wait until their agents were done.
pub(super) fn renew(pool: &Pool, state: &Path, pause: bool) -> Value {
    let renew = || -> Result<Value> {
        let _one = lock(&state.join("hosts.lock"))?;
        let mut record = Record::load(state);
        let due = record.due();
        let busy = |name: &String| pause && record.hosts.get(name).is_some_and(Host::busy);
        let hosts = fleet::hosts(pool).into_iter();
        let hosts: Vec<_> = hosts.filter(|name| due || busy(name)).collect();
        if hosts.is_empty() && !due {
            return Ok(json!({"status":"not_due"}));
        }
        // If this breaks off, the next one comes soon, but not at once.
        record.version = VERSION.into();
        record.next_at = now() + 900;
        save(&state.join(FILE), &record)?;
        if !hosts.is_empty() && !keep::exact() {
            return Ok(json!({"status":"waiting"}));
        }
        let seen = fleet::parallel(&hosts, |host| visit(pool, host, &record.hosts));
        if due {
            record.hosts.clear();
        }
        record.hosts.extend(seen);
        if !record.hosts.values().any(Host::open) {
            record.next_at = now() + 6 * 3600;
        }
        save(&state.join(FILE), &record)?;
        Ok(json!({"status":"complete","hosts":record.hosts}))
    };
    renew().unwrap_or_else(|_| json!({"status":"error"}))
}

fn visit(pool: &Pool, name: &str, known: &Map<Host>) -> Host {
    // What was there stays known while a computer is out of reach.
    let mut host = known.get(name).cloned().unwrap_or_default();
    host.at = now();
    host.reason = look_after(pool, name, &mut host).err();
    host
}

fn look_after(pool: &Pool, name: &str, host: &mut Host) -> Result<(), String> {
    let away = |_| "unreachable".to_owned();
    let args = |action: &str| [action, "--current", VERSION].map(String::from);
    let ask = || fleet::invoke_script(pool, name, INSTALL.as_bytes(), &args("look"), 60_000);
    let look: Look = ask().map_err(away)?;
    if let Some(reason) = look.reason {
        return Err(reason);
    }
    if look.status == "off" {
        // Its owner said no, and that goes for all of Spool there.
        (host.worker, host.places) = ("off".into(), vec![]);
        return Ok(());
    }
    let worker = peer::follow(pool, name).map_err(away)?;
    if worker == "busy" {
        return Err("agent_works".into());
    }
    (host.worker, host.version) = (worker.into(), VERSION.into());
    host.places = look
        .places
        .iter()
        .map(|found| found.place.clone())
        .collect();
    let behind: Vec<_> = look.places.iter().filter(|found| found.behind).collect();
    if behind.is_empty() {
        return Ok(());
    }
    if look.status == "busy" {
        return Err("agent_works".into());
    }
    // One that is in use and has the new version beside it needs nothing more.
    if behind.iter().any(|found| !(found.staged && found.busy)) {
        let target = look.target.unwrap_or_default();
        let parcel = pack(&target, &behind)?;
        let sent: Value = fleet::deliver(
            pool,
            name,
            INSTALL.as_bytes(),
            &parcel,
            &args("receive"),
            1_800_000,
        )
        .map_err(away)?;
        let places: Map<Place> = serde_json::from_value(sent["places"].clone())
            .map_err(|_| sent["reason"].as_str().unwrap_or("interrupted").to_owned())?;
        host.places = places.into_values().collect();
    }
    Ok(())
}

/// Everything that computer needs, checked here: one line that says what
/// follows, then the files.
fn pack(target: &str, behind: &[&Found]) -> Result<Vec<u8>, String> {
    let mut args = vec!["pack".to_owned(), "--target".into(), target.into()];
    for found in behind {
        let kind = &found.place.kind;
        if !found.staged {
            args.extend(["--need".into(), kind.clone()]);
        }
        if !found.known {
            args.extend(["--need".into(), format!("{kind}@{}", found.place.version)]);
        }
    }
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let packed = script(&args, 1_800_000).map_err(|_| "installer_unavailable".to_owned())?;
    if packed["status"] != "packed" {
        return Err(packed["reason"].as_str().unwrap_or("interrupted").into());
    }
    let read = || -> Result<Vec<u8>> {
        let mut files = vec![];
        let mut names = vec![];
        for path in packed["paths"].as_array().context("no files")? {
            let path = Path::new(path.as_str().context("no path")?);
            let data = fs::read(path)?;
            let name = path.file_name().and_then(|name| name.to_str());
            names.push(json!([name.context("no name")?, data.len()]));
            files.push(data);
        }
        let head = json!({"rows":packed["rows"],"notes":packed["notes"],"files":names});
        let mut parcel = serde_json::to_vec(&head)?;
        parcel.push(b'\n');
        parcel.extend(files.concat());
        Ok(parcel)
    };
    read().map_err(|_| "interrupted".into())
}

/// Describe the observed worker independently of a full Spool installation.
fn host_row(name: &str, host: Option<&Host>) -> Value {
    let Some(host) = host else {
        return json!({"id":name,"has":"Not looked at yet","state":"waiting",
            "waits":"No inspection receipt yet"});
    };
    let (worker, unresolved) = match host.worker.as_str() {
        "current" | "upgraded" => (format!("worker {}", host.version), None),
        "unmanaged" => ("a worker that you changed".into(), None),
        "missing" => ("no worker yet".into(), None),
        "off" => ("updates are turned off there".into(), None),
        "custom" => (
            "no enabled standard worker; custom commands not inspected".into(),
            None,
        ),
        "unsafe" => (
            "worker path unsafe".into(),
            Some("Inspect the worker path before updating"),
        ),
        "changed" => (
            "worker update unconfirmed".into(),
            Some("Wait for another inspection to confirm the worker"),
        ),
        _ => (
            "worker status unknown".into(),
            Some("No usable worker inspection receipt yet"),
        ),
    };
    let mut has = vec![worker];
    has.extend(
        host.places
            .iter()
            .map(|place| format!("{} {}", keep::named(&place.kind), place.version)),
    );
    let places: Vec<_> = host.places.iter().collect();
    let mut row = keep::row(name, &has.join(", "), &places, host.reason.as_deref());
    // An unavailable or unsafe worker is not an empty computer, nor a confirmed
    // current one. Keep the place-specific update report as well.
    if let Some(waits) = unresolved {
        row["state"] = json!("waiting");
        if host.reason.is_none() {
            let detail = row["waits"]
                .as_str()
                .map_or_else(|| waits.to_owned(), |place| format!("{place}. {waits}"));
            row["waits"] = json!(detail);
        }
    }
    row["at"] = json!(host.at);
    row
}

fn older(state: &Path, mark: &str, seconds: u64) -> bool {
    let age = saved(&state.join(mark)).and_then(|at| at.elapsed().ok());
    age.is_none_or(|age| age >= Duration::from_secs(seconds))
}

fn mark(state: &Path, mark: &str) -> Result<()> {
    Ok(fs::File::create(state.join(mark))?.set_modified(SystemTime::now())?)
}

/// Apps on other computers that have their update ready. The script there finds
/// out whether this SSH session can see when somebody last typed, and ends the
/// app the normal way. If it cannot, the app stays, and the Spool on that
/// computer has to restart it.
pub(super) fn restart_apps(
    state: &Path,
    pool: &Pool,
    hosts: &[String],
    allowed: &[String],
) -> Result<()> {
    const TRIED: &str = "software-restarted-hosts";
    if allowed.is_empty() || !older(state, TRIED, 300) {
        return Ok(());
    }
    let remote: Vec<_> = hosts
        .iter()
        .filter(|host| host.as_str() != LOCAL)
        .cloned()
        .collect();
    if remote.is_empty() {
        return Ok(());
    }
    mark(state, TRIED)?;
    let _guard = super::using_tools(state)?;
    let hands = pool
        .resources
        .values()
        .any(|worker| !worker.apps.is_empty());
    if hands && !Ledger::load(state)?.pending.is_empty() {
        return Ok(());
    }
    fleet::parallel(&remote, |host| {
        let Ok(Some(report)) = Report::cached(state, pool, host) else {
            return;
        };
        for (tool, row) in report.tools.iter().filter(|(_, row)| row.restarts()) {
            if allowed.iter().any(|id| id == tool)
                && let (Some(from), Some(to)) = (&row.current, &row.available)
            {
                let _ = tools::apply(state, pool, host, tool, [from, to], Some(row), false);
            }
        }
    });
    Ok(())
}

/// One line for each computer.
pub(super) fn rows(pool: &Pool, state: &Path) -> Vec<Value> {
    let record = Record::load(state);
    fleet::hosts(pool)
        .into_iter()
        .map(|name| host_row(&name, record.hosts.get(&name)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn observed(worker: &str) -> Host {
        Host {
            worker: worker.into(),
            version: VERSION.into(),
            at: 42,
            ..Host::default()
        }
    }

    #[test]
    fn a_peer_can_have_only_a_current_worker() {
        let host = observed("current");
        let row = host_row("peer", Some(&host));
        assert_eq!(row["has"], format!("Worker {VERSION}"));
        assert_eq!(row["state"], "current");
        assert_eq!(row["at"], 42);
        assert!(row["waits"].is_null());
        assert!(!host.open());
        assert!(host.places.is_empty());
    }

    #[test]
    fn a_custom_worker_is_not_an_empty_computer_or_an_install_request() {
        let host = observed("custom");
        let row = host_row("peer", Some(&host));
        assert_eq!(
            row["has"],
            "No enabled standard worker; custom commands not inspected"
        );
        assert_eq!(row["state"], "current");
        assert!(!host.open());
    }

    #[test]
    fn an_unknown_unsafe_or_changed_worker_is_never_reported_current() {
        for (worker, has, retry) in [
            ("", "Worker status unknown", false),
            ("unsafe", "Worker path unsafe", false),
            ("changed", "Worker update unconfirmed", true),
            ("future_status", "Worker status unknown", false),
        ] {
            let host = observed(worker);
            let row = host_row("peer", Some(&host));
            assert_eq!(row["has"], has, "{worker}");
            assert_eq!(row["state"], "waiting", "{worker}");
            assert!(row["waits"].is_string(), "{worker}");
            assert_eq!(host.open(), retry, "{worker}");
        }
        let row = host_row("peer", None);
        assert_eq!(row["has"], "Not looked at yet");
        assert_eq!(row["state"], "waiting");
        assert!(row.get("at").is_none());
    }

    #[test]
    fn unconfirmed_worker_preserves_the_app_update_explanations() {
        for (worker, note) in [
            ("unsafe", "Inspect the worker path before updating"),
            (
                "changed",
                "Wait for another inspection to confirm the worker",
            ),
            ("", "No usable worker inspection receipt yet"),
        ] {
            let mut host = observed(worker);
            for (state, reason, explanation) in [
                (
                    "failed",
                    Some("setup_failed"),
                    "0.1.23 could not be installed as the app. 0.1.22 stays until the next version. The setup program did not finish",
                ),
                ("manual", None, "The app needs you for 0.1.23"),
                (
                    "held",
                    None,
                    "You went back from 0.1.23. The app waits for the next version",
                ),
            ] {
                host.places = vec![Place {
                    kind: "desktop".into(),
                    version: "0.1.22".into(),
                    state: state.into(),
                    reason: reason.map(str::to_owned),
                    to: Some("0.1.23".into()),
                    ..Place::default()
                }];
                let row = host_row("peer", Some(&host));
                assert_eq!(row["state"], "waiting", "{worker}: {state}");
                assert_eq!(row["waits"], format!("{explanation}. {note}"));
            }
        }
    }

    #[test]
    fn an_explicit_failure_overrides_the_unknown_worker_explanation() {
        let mut host = observed("changed");
        host.reason = Some("unreachable".into());
        let row = host_row("peer", Some(&host));
        assert_eq!(row["has"], "Worker update unconfirmed");
        assert_eq!(row["waits"], "It does not answer");
        assert_eq!(row["state"], "waiting");
        assert!(host.open());
    }
}
