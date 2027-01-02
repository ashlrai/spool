//! Spool keeps itself up to date, and what it put on the other computers of a
//! pool, unless somebody turned that off. It replaces nothing but untouched
//! copies of its own releases, see `keep` and `hosts`.
//!
//! Everything else is an explicit, pool-bound decision of the operator: tools of
//! others, which computers they are on, and all that spends. Inspections never
//! turn into installs. Job text, queue inputs, connector metadata and model
//! output cannot extend an update policy.
mod hosts;
mod keep;
pub(crate) mod older;
mod self_update;
pub(crate) mod tools;
pub(crate) mod vendor;

use crate::{
    Permissions,
    fleet::{self, LOCAL, Scope},
    integrations, news,
    queue::Queue,
    spec::{Pool, digest, hash, read},
    store::{Ledger, lock, now, save, share},
};
use anyhow::{Context, Result, ensure};
#[cfg(windows)]
pub(crate) use keep::ORIGINAL;
pub(crate) use keep::{
    asks, begin, go_on, lasting, off, ours, pause, program, renewed, spool, text,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::IsTerminal,
    path::{Path, PathBuf},
    time::Duration,
};
pub(crate) use tools::{broken, seen, stalled, stuck};

#[derive(clap::Subcommand)]
pub enum Action {
    /// See whether Spool and its computers are up to date, and what waits.
    Status(Scope),
    /// Inspect installed software and check provider releases without installing.
    Check {
        #[command(flatten)]
        scope: Scope,
        /// Restrict the check to these tools. Omit to check all supported software.
        #[arg(long, value_delimiter = ',')]
        tool: Vec<String>,
        /// Also check the public Spool release channel.
        #[arg(long)]
        spool: bool,
    },
    /// Apply a single checked provider update, only while nothing runs.
    Apply {
        #[arg(long, default_value = "local")]
        host: String,
        #[arg(long)]
        tool: String,
        #[arg(long)]
        expect_current: String,
        #[arg(long)]
        expect_available: String,
        /// Restart an app that has its update ready, though it is in use. What works
        /// in it ends. This also tries an update again that broke off or that you took back.
        #[arg(long)]
        now: bool,
    },
    /// Save an exact allowlist for future idle maintenance passes.
    Configure(Configure),
    /// Remove this pool's maintenance authorization.
    Disable,
    /// Apply the policy once. Use --if-due in a running supervisor.
    Maintain {
        #[arg(long)]
        if_due: bool,
        /// Refuse a changed maintenance scope.
        #[arg(long)]
        expect_policy: Option<String>,
        #[command(flatten)]
        permissions: Permissions,
    },
    /// Turn updates of Spool itself on or off, update now, or go back.
    #[command(name = "self")]
    SelfUpdate(self_update::Options),
    /// The pass that any command starts when it is due.
    #[command(hide = true)]
    Keep,
    /// Exchange the app once it has ended.
    #[command(hide = true)]
    FinishDesktop(keep::Finish),
}

impl Action {
    /// These answer with whether everything is up to date.
    pub fn tells(&self) -> bool {
        match self {
            Self::SelfUpdate(opts) => opts.updates(),
            other => matches!(other, Self::Status(_)),
        }
    }
    /// These work before the first factory exists.
    pub fn alone(&self, pool: &Path) -> bool {
        match self {
            Self::SelfUpdate(_) | Self::Keep | Self::FinishDesktop(_) => true,
            Self::Status(_) => none_yet(pool),
            _ => false,
        }
    }
}

/// Whether nobody named a pool and none is here.
fn none_yet(pool: &Path) -> bool {
    pool == Path::new("pool.json") && !pool.exists()
}

#[derive(clap::Args)]
pub struct Configure {
    /// Allow idle updates for these installed tools. Repeat or comma-separate.
    #[arg(long, value_delimiter = ',', conflicts_with = "all_tools")]
    tool: Vec<String>,
    /// Resolve today's complete tool list into the policy.
    #[arg(long)]
    all_tools: bool,
    /// Include enabled SSH machines as well as local. Save exact aliases.
    #[command(flatten)]
    scope: Scope,
    /// Refresh installed connector, plugin, MCP and SDK metadata.
    #[arg(long)]
    integrations: bool,
    /// Remove what nobody needs, and what can be made again when space is short.
    #[arg(long)]
    cleanup: bool,
    /// Follow the official changelogs of the tools your workers use.
    #[arg(long)]
    news: bool,
    /// Let these workers read what is new, preferred first. One call a pass.
    #[arg(long, value_delimiter = ',', requires = "news")]
    news_reader: Vec<String>,
    /// Queue changes that Spool should adopt, one at a time, using this mission.
    #[arg(long, requires_all = ["news_reader", "improve_test"])]
    improve: Option<PathBuf>,
    /// A test file each such change must extend. Repeat for each one.
    #[arg(long, requires = "improve")]
    improve_test: Vec<String>,
    /// Keep the improvement mission from the saved policy.
    #[arg(long, requires = "news_reader", conflicts_with = "improve")]
    keep_improve: bool,
    /// Let releases replace a command line of your own that you registered.
    #[arg(long)]
    spool_cli: bool,
    /// The same for an app of your own.
    #[arg(long, requires = "spool_cli")]
    spool_desktop: bool,
    /// Build the macOS desktop locally from attested source.
    #[arg(long, requires = "spool_desktop")]
    source: bool,
    /// Minimum time between automatic passes.
    #[arg(long,default_value_t=6,value_parser=clap::value_parser!(u16).range(1..=24))]
    interval_hours: u16,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    version: u8,
    pool_sha256: String,
    hosts: Vec<String>,
    tools: Vec<String>,
    // Nothing does these two any more. An approval holds for the digest of all
    // fields, so they stay as an earlier version saved them.
    models: bool,
    qualify: bool,
    integrations: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    cleanup: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    news: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    news_readers: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    improve: Option<Improve>,
    spool_cli: bool,
    spool_desktop: bool,
    source: bool,
    interval_hours: u16,
}

/// The approved mission is pinned. Editing it needs a new approval.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Improve {
    sha256: String,
    with: news::Template,
}
impl Improve {
    fn approve(mission: &Path, test_file: Vec<String>) -> Result<Self> {
        let mission = mission.canonicalize().context("mission not found")?;
        Ok(Self {
            sha256: digest(&fs::read(&mission)?),
            with: news::Template { mission, test_file },
        })
    }
    fn unchanged(&self) -> bool {
        fs::read(&self.with.mission).is_ok_and(|raw| digest(&raw) == self.sha256)
    }
}

impl Policy {
    fn path(state: &Path, pool: &Pool) -> Result<PathBuf> {
        Ok(state.join(format!("upkeep-policy-{}.json", hash(pool)?)))
    }
    fn empty(&self) -> bool {
        !(self.integrations || self.cleanup || self.news || self.spool_cli) && self.tools.is_empty()
    }
    /// The files of every version of the pool, the newest last.
    fn all(state: &Path) -> Vec<PathBuf> {
        let files = fs::read_dir(state).into_iter().flatten().flatten();
        let policy = |file: &fs::DirEntry| {
            let name = file.file_name();
            name.to_string_lossy().starts_with("upkeep-policy-")
        };
        let written = |file: &fs::DirEntry| file.metadata().and_then(|m| m.modified()).ok();
        let mut files: Vec<_> = files.filter(policy).collect();
        files.sort_by_key(written);
        files.iter().map(fs::DirEntry::path).collect()
    }
    /// The command that approves the same again.
    fn command(&self) -> Vec<String> {
        let mut out = vec!["upkeep".to_owned(), "configure".into()];
        match &self.hosts[..] {
            [host] => out.extend(["--host".into(), host.clone()]),
            _ => out.push("--fleet".into()),
        }
        for (flag, names) in [
            ("--tool", &self.tools),
            ("--news-reader", &self.news_readers),
        ] {
            if !names.is_empty() {
                out.extend([flag.into(), names.join(",")]);
            }
        }
        if let Some(improve) = &self.improve {
            let mission = improve.with.mission.to_string_lossy();
            out.extend(["--improve".into(), mission.into()]);
            for file in &improve.with.test_file {
                out.extend(["--improve-test".into(), file.clone()]);
            }
        }
        for (flag, on) in [
            ("--integrations", self.integrations),
            ("--cleanup", self.cleanup),
            ("--news", self.news),
            ("--spool-cli", self.spool_cli),
            ("--spool-desktop", self.spool_desktop),
            ("--source", self.source),
        ] {
            if on {
                out.push(flag.into());
            }
        }
        out.extend(["--interval-hours".into(), self.interval_hours.to_string()]);
        out
    }
    /// What it does, in words for people.
    fn words(&self) -> String {
        let parts = [
            (!self.tools.is_empty(), "tool updates"),
            (self.integrations, "connections"),
            (self.cleanup, "cleaning up"),
            (self.news, "news"),
            (self.spool_cli, "updates of Spool"),
        ];
        let parts = parts.iter().filter(|(on, _)| *on).map(|(_, name)| *name);
        parts.collect::<Vec<_>>().join(", ")
    }
    fn validate(&self, pool: &Pool) -> Result<()> {
        ensure!(
            self.version == 1
                && self.pool_sha256 == hash(pool)?
                && (1..=24).contains(&self.interval_hours)
                && !self.hosts.is_empty()
                && self.hosts.len() <= 65
                && (!self.spool_desktop || self.spool_cli)
                && (!self.source
                    || (self.spool_desktop
                        && cfg!(all(target_os = "macos", target_arch = "aarch64"))))
                && (!self.spool_cli || self.hosts.iter().any(|h| h == LOCAL))
                && !self.empty(),
            "invalid or empty maintenance scope"
        );
        ensure!(
            (self.news || self.news_readers.is_empty())
                && (self.improve.is_none() || !self.news_readers.is_empty())
                && self
                    .news_readers
                    .iter()
                    .all(|id| pool.resources.get(id).is_some_and(|r| !r.disabled)),
            "choose enabled workers to read changelogs"
        );
        let mut seen = std::collections::BTreeSet::new();
        for h in &self.hosts {
            fleet::allowed(pool, h)?;
            ensure!(seen.insert(h), "duplicate machine");
        }
        tools::names(&self.tools)
    }
    fn load(state: &Path, pool: &Pool) -> Result<Option<Self>> {
        let path = Self::path(state, pool)?;
        if !path.try_exists()? {
            return Ok(None);
        }
        let v: Self = read(&path)?;
        if v.empty() {
            return Ok(None);
        }
        v.validate(pool)?;
        Ok(Some(v))
    }
    fn receipt(&self, state: &Path) -> Result<PathBuf> {
        Ok(state.join(format!("upkeep-receipt-{}.json", hash(self)?)))
    }
    fn last(&self, state: &Path) -> Result<Option<Last>> {
        let path = self.receipt(state)?;
        if !path.try_exists()? {
            return Ok(None);
        }
        // It only times and reports passes. A damaged receipt, or one from a
        // newer Spool, must not stop the pass that would replace it.
        Ok(read(&path).ok())
    }
    fn next(&self, state: &Path) -> Result<u64> {
        // One from a clock that was ahead says nothing about the next.
        Ok(self
            .last(state)?
            .filter(|last| last.at <= now())
            .map_or(0, |last| {
                last.at.saturating_add(if last.retry {
                    900
                } else {
                    u64::from(self.interval_hours) * 3600
                })
            }))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Last {
    at: u64,
    retry: bool,
    updates: Value,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    storage: Value,
    /// Older versions had Spool itself in the policy.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    releases: Value,
}

/// Something that a person approved and that does not count any more.
pub(crate) struct Lapsed {
    /// The same until it is approved again.
    pub(crate) key: String,
    pub(crate) ask: &'static str,
    pub(crate) why: String,
    /// The command that approves it again. Empty if a person has to look first.
    pub(crate) again: Vec<String>,
}

/// What keeps the tools from their updates that somebody asked Spool to keep up to date.
pub(crate) fn hindered(state: &Path, pool: &Pool, seen: &tools::Seen) -> Vec<tools::Hindered> {
    let Ok(Some(policy)) = Policy::load(state, pool) else {
        return vec![];
    };
    tools::hindered(seen)
        .filter(|row| policy.hosts.contains(&row.host) && policy.tools.contains(&row.tool))
        .collect()
}

pub(crate) fn lapsed(state: &Path, pool: &Pool) -> Result<Option<Lapsed>> {
    if let Some(policy) = Policy::load(state, pool)? {
        let changed = policy.improve.filter(|improve| !improve.unchanged());
        return Ok(changed.map(|improve| Lapsed {
            key: digest(&fs::read(improve.with.mission).unwrap_or_default())[..12].into(),
            ask: "Look at the mission for what is new again.",
            why: "It changed after you approved it, so Spool adds no jobs from it.".into(),
            again: vec![],
        }));
    }
    let Some(path) = Policy::all(state).pop() else {
        return Ok(None);
    };
    let mut policy: Policy = read(&path)?;
    if policy.empty() {
        return Ok(None);
    }
    let key = policy.pool_sha256[..12].into();
    policy.pool_sha256 = hash(pool)?;
    let same = policy.validate(pool).is_ok() && policy.improve.iter().all(Improve::unchanged);
    let again = if same { policy.command() } else { vec![] };
    Ok(Some(Lapsed {
        key,
        ask: "Approve the maintenance again?",
        why: format!(
            "You approved it for an earlier version of the pool: {}.",
            policy.words()
        ),
        again,
    }))
}

fn configure(pool: &Pool, state: &Path, c: Configure) -> Result<Value> {
    let keep = c
        .keep_improve
        .then(|| Policy::load(state, pool))
        .transpose()?
        .flatten()
        .and_then(|p| p.improve);
    let policy = Policy {
        version: 1,
        pool_sha256: hash(pool)?,
        hosts: c.scope.select(pool)?,
        tools: if c.all_tools {
            tools::TOOLS.iter().copied().map(String::from).collect()
        } else {
            c.tool
        },
        models: false,
        qualify: false,
        integrations: c.integrations,
        cleanup: c.cleanup,
        news: c.news,
        news_readers: c.news_reader,
        improve: c
            .improve
            .map(|mission| Improve::approve(&mission, c.improve_test))
            .transpose()?
            .or(keep),
        spool_cli: c.spool_cli,
        spool_desktop: c.spool_desktop,
        source: c.source,
        interval_hours: c.interval_hours,
    };
    policy.validate(pool)?;
    let _guard = admin(state)?;
    save(&Policy::path(state, pool)?, &policy)?;
    Ok(json!({"version":1,"status":"configured","policy":policy,"policy_sha256":hash(&policy)?}))
}

fn admin(state: &Path) -> Result<File> {
    fs::create_dir_all(state)?;
    let lock =
        lock(&state.join("upkeep.lock")).context("another maintenance operation is running")?;
    // Whoever asked for one is gone. With this lock it would count again.
    clear_hold(state)?;
    Ok(lock)
}

// Workers and collectors take a shared lease, so that nobody replaces their
// programs meanwhile. Never hold a ledger lock across a command, a network
// request, an update or a local source build.
fn lease(f: File) -> Result<File> {
    if share(&f).is_err() {
        // Putting an update in place takes minutes at most, so wait for it.
        if std::io::stderr().is_terminal() {
            eprintln!("An update is being put in place. This goes on when it is done.");
        }
        f.lock_shared()?;
    }
    Ok(f)
}

pub fn existing_lease(state: &Path) -> Result<Option<File>> {
    match File::open(state.join("software.lock")) {
        Ok(f) => lease(f).map(Some),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub fn using_tools(state: &Path) -> Result<File> {
    crate::again::ends_without(state);
    fs::create_dir_all(state)?;
    lease(
        File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(state.join("software.lock"))?,
    )
}

/// Probe the same locks as install.py without waiting. Only a missing lock
/// can be skipped. A status reader must not look like the queue consumer.
pub(crate) fn factory_locks(state: &Path, removing: bool) -> Result<Vec<File>> {
    let mut held = Vec::new();
    for (name, exclusive) in [("software.lock", true), ("queue/worker.lock", removing)] {
        let path = state.join(name);
        match path.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            info => ensure!(info?.is_file(), "invalid factory lock"),
        }
        let file = crate::store::lock_file(&path)?;
        if exclusive {
            file.try_lock()?;
        } else {
            file.try_lock_shared()?;
        }
        held.push(file);
    }
    Ok(held)
}

fn works(state: &Path) -> bool {
    factory_locks(state, false).is_err()
}

pub(crate) fn idle(state: &Path) -> Result<File> {
    let guard = lock(&state.join("software.lock"))
        .context("updates wait until exclusive software access is confirmed")?;
    ensure!(
        Ledger::load(state)
            .context("updates could not confirm the call reservations")?
            .pending
            .is_empty(),
        "updates wait until pending call reservations have ended"
    );
    ensure!(
        at_rest(state).context("updates could not confirm the queue is at rest")?,
        "updates wait until the queue has stopped or holds new work"
    );
    // It let go of that lock for another version of Spool, and for nothing else.
    ensure!(
        Queue::new(state).finishing().is_empty(),
        "updates wait until an older shift has ended its jobs"
    );
    Ok(guard)
}

/// Whether a pass that somebody allowed is due. It wants a moment in which nobody works.
pub(crate) fn due(state: &Path, pool: &Pool) -> bool {
    match Policy::load(state, pool) {
        Ok(None) => false,
        Ok(Some(policy)) => policy.next(state).map_or(true, |at| now() >= at),
        Err(_) => true,
    }
}

fn at_rest(state: &Path) -> Result<bool> {
    let queue = Queue::new(state);
    // A shift may still be there, as long as it holds new jobs back.
    Ok(!queue.consumer_active()? || queue.holding()?)
}

/// A pass waits this long at most for running calls to end.
pub(crate) const UPDATE_WAIT: u64 = 15 * 60;
/// Each request ends this soon, unless the pass is still there to renew it. A shift of an older
/// Spool goes by this alone.
const HOLD_AHEAD: u64 = 20;

fn hold_path(state: &Path) -> PathBuf {
    state.join("queue").join("hold.json")
}

fn ask_hold(state: &Path, until: u64) -> Result<()> {
    fs::create_dir_all(state.join("queue"))?;
    save(&hold_path(state), &json!({"reason":"update","until":until}))
}

fn clear_hold(state: &Path) -> Result<()> {
    let path = hold_path(state);
    if path.try_exists()? {
        fs::remove_file(&path)?;
        crate::store::sync_directory(path.parent().unwrap())?;
    }
    Ok(())
}

/// The exclusive software lock, and a hold that ends even if this pass dies.
struct Rest {
    lock: Option<File>,
    state: PathBuf,
    asked: bool,
}

impl Rest {
    fn held(lock: File, state: &Path, asked: bool) -> Self {
        Self {
            lock: Some(lock),
            state: state.to_owned(),
            asked,
        }
    }
}

impl Drop for Rest {
    fn drop(&mut self) {
        self.lock.take();
        if self.asked {
            let _ = clear_hold(&self.state);
        }
    }
}

fn rest_for_update(state: &Path) -> Result<Rest> {
    rest_until(state, now().saturating_add(UPDATE_WAIT))
}

fn rest_until(state: &Path, deadline: u64) -> Result<Rest> {
    let refusal = match idle(state) {
        Ok(lock) => return Ok(Rest::held(lock, state, false)),
        Err(refusal) => refusal,
    };
    if !Queue::new(state).consumer_active()? {
        return Err(refusal);
    }
    loop {
        let until = now().saturating_add(HOLD_AHEAD).min(deadline);
        ask_hold(state, until)?;
        let refusal = match idle(state) {
            Ok(lock) => {
                // The update itself can take minutes. Keep the hold until it ends.
                ask_hold(state, deadline)?;
                return Ok(Rest::held(lock, state, true));
            }
            Err(refusal) => refusal,
        };
        if now() >= deadline {
            clear_hold(state)?;
            let message =
                format!("updates could not confirm readiness within 15 minutes: {refusal}");
            return Err(refusal.context(message));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn maintain(
    pool: &Pool,
    state: &Path,
    if_due: bool,
    permissions: Permissions,
    expect_policy: Option<String>,
) -> Result<Value> {
    let policy = Policy::load(state, pool)?;
    // In a pause of the service nothing stands in the way of what waited. The app
    // has none. It looks after Spool each minute, and after other computers only
    // with all-in access.
    let spool = std::env::var_os("SPOOL_FROM_APP").is_none().then(|| {
        let own = keep::pass("pause", Some((pool, state)));
        json!({"status":own["status"],"reason":own["reason"],
            "computers":hosts::renew(pool, state, true)["status"]})
    });
    let _admin = admin(state)?;
    let Some(policy) = policy else {
        return Ok(json!({"version":1,"status":"disabled","spool":spool}));
    };
    if let Some(expected) = expect_policy {
        ensure!(
            expected == hash(&policy)?,
            "maintenance permissions changed, review the policy"
        );
    }
    // A good moment for that comes more often than a pass.
    if policy.hosts.iter().any(|host| host == "local") {
        let _ = tools::restart(state, pool, &policy.tools);
    }
    let _ = hosts::restart_apps(state, pool, &policy.hosts, &policy.tools);
    let next = policy.next(state)?;
    if if_due && now() < next {
        return Ok(json!({"version":1,"status":"not_due","next_at":next,"spool":spool}));
    }
    // Work may begin again while this looks around. A tool update waits for
    // the queue. Spool itself is updated in a pause.
    if policy.tools.is_empty() && idle(state).is_err() {
        return Ok(json!({"version":1,"status":"deferred","reason":"busy","spool":spool}));
    }
    let mut updates = json!({});
    let mut retry = false;
    let storage = if policy.cleanup {
        crate::storage::maintain(pool, state, &policy.hosts)
    } else {
        Value::Null
    };
    if !policy.tools.is_empty() {
        let found = fleet::parallel(&policy.hosts, |host| {
            let report = tools::check(state, pool, host, &policy.tools).ok()?;
            let newer = |(id, row): (String, tools::Tool)| {
                (row.state == "available" && !row.restarts()).then_some((
                    id,
                    row.current.clone()?,
                    row.available.clone()?,
                    row,
                ))
            };
            Some(
                report
                    .tools
                    .into_iter()
                    .filter_map(newer)
                    .collect::<Vec<_>>(),
            )
        });
        let rest = found
            .values()
            .flatten()
            .any(|rows| !rows.is_empty())
            .then(|| rest_for_update(state));
        let busy = matches!(rest, Some(Err(_)));
        let _lock = rest
            .as_ref()
            .and_then(|held| held.as_ref().ok())
            .and_then(|held| held.lock.as_ref());
        let machines = fleet::parallel(&policy.hosts, |host| {
            let Some(rows) = &found[host] else {
                return json!({"status":"unavailable"});
            };
            let mut actions = Vec::new();
            for (id, from, to, row) in rows {
                let left = |status: &str| json!({"status":status,"tool":id,"host":host});
                let result = if busy {
                    Ok(left("deferred"))
                } else {
                    tools::apply(state, pool, host, id, [from, to], Some(row), false)
                };
                // What went wrong just now can go wrong for the next one too. One that is held
                // since an earlier pass was not touched, and would stop the others for good.
                let stop = result.as_ref().map_or(true, |done| {
                    matches!(done["status"].as_str(), Some("failed" | "unknown"))
                });
                actions.push(result.unwrap_or_else(|_| left("held")));
                if stop {
                    break;
                }
            }
            json!({"status":"checked","actions":actions})
        });
        retry = busy || machines.values().any(|m| m["status"] == "unavailable");
        updates = json!(machines);
    }
    let mut changelogs = Value::Null;
    if policy.news {
        // An edited mission is not the one that was approved. Keep reading, and
        // queue nothing until the operator looks again.
        let approved = policy.improve.as_ref().filter(|i| i.unchanged());
        changelogs = news::maintain(
            pool,
            state,
            &policy.news_readers,
            approved.map(|i| &i.with),
            &permissions,
        )
        .unwrap_or_else(|_| json!({"status":"unavailable"}));
        if policy.improve.is_some() && approved.is_none() {
            changelogs["improve"] = json!("mission_changed");
        }
        retry |= changelogs["status"] == "unavailable";
    }
    let mut integrations = Value::Null;
    if policy.integrations {
        let v = integrations::observe(pool, state, &policy.hosts, true)?;
        let failed = policy
            .hosts
            .iter()
            .filter(|host| v["machines"][host]["scan_failed"] == true)
            .count();
        let catalogs = crate::providers::scan(pool, state, &policy.hosts, true, false);
        // One that was read and not kept is not there for the next job either.
        let missing = catalogs
            .values()
            .filter(|row| row["scan_failed"] == true || !row["cache_error"].is_null())
            .count();
        let cloud = crate::topology::refresh(pool, state, &policy.hosts);
        let access = crate::sign_ins::ask(pool, state, &policy.hosts)
            .values()
            .filter(|row| row["scan_failed"] == true)
            .count();
        retry |= failed + missing + cloud + access > 0;
        integrations = json!({"machines":policy.hosts.len(),"failed":failed,"catalog_errors":missing,"topology_errors":cloud,"access_errors":access});
    }
    let last = Last {
        at: now(),
        retry,
        updates,
        storage,
        releases: Value::Null,
    };
    save(&policy.receipt(state)?, &last)?;
    Ok(
        json!({"version":1,"status":"complete","last":last,"integrations":integrations,"news":changelogs,"next_at":policy.next(state)?,"spool":spool}),
    )
}

/// The pool that a path names, and where its state is.
fn open(path: &Path) -> Result<(Pool, PathBuf)> {
    let path = path
        .canonicalize()
        .context("select a pool for activation")?;
    ensure!(path.is_file(), "expected a pool file");
    let pool: Pool = read(&path)?;
    pool.validate()?;
    Ok((pool, path.with_file_name(".spool")))
}

/// What goes without a pool. One that is there adds its policy.
pub fn standalone(action: Action, path: &Path) -> Result<Value> {
    let factory = open(path);
    let known = factory.as_ref().ok().map(|(pool, state)| (pool, &**state));
    let done = match action {
        Action::Keep => return Ok(keep::keep(known)),
        Action::FinishDesktop(app) => return keep::finish(&app, known),
        Action::Status(_) => Value::Null,
        Action::SelfUpdate(opts) if opts.updates() => keep::pass(opts.when(), known),
        Action::SelfUpdate(opts) => {
            // A step by hand uses the same idle barrier as tools in the selected
            // coordinator. Whoever has only the command line has nothing to wait for.
            let state = match opts.activates() && !none_yet(path) {
                true => Some(factory?.1),
                false => None,
            };
            let _rest = match &state {
                Some(state) if !opts.returns() => Some((admin(state)?, idle(state)?)),
                _ => None,
            };
            return self_update::run(opts, state.as_deref());
        }
        _ => unreachable!(),
    };
    let mut out = json!({"version":1,"spool":keep::report(known)});
    // One that could not look has ended as it should, but whoever asked has no answer.
    let blind = done["status"] == "complete" && done["reason"].is_string();
    if blind || done["status"] == "error" {
        out["status"] = json!("error");
        out["reason"] = json!(keep::why(done["reason"].as_str().unwrap_or("nothing said")));
    }
    Ok(out)
}

pub fn run(pool: &Pool, state: &Path, cmd: Action) -> Result<Value> {
    match cmd {
        Action::SelfUpdate(_) | Action::Keep | Action::FinishDesktop(_) => unreachable!(),
        Action::Status(scope) => {
            let hosts = scope.select(pool)?;
            let policy = Policy::load(state, pool)?;
            let machines =
                fleet::parallel(&hosts, |host| tools::inventory(state, pool, host, false));
            let vendor_handoffs = vendor::status(state, &machines);
            let mut out = json!({"version":1,"spool":keep::report(Some((pool, state))),
                "as_of":now(),"pool_sha256":hash(pool)?,"policy":policy,"machines":machines,
                "vendor_handoffs":vendor_handoffs,
                "tools":tools::TOOLS,"current":self_update::VERSION,"next_at":null,"last":null,"policy_sha256":null,
                "source_supported":cfg!(all(target_os="macos",target_arch="aarch64"))});
            if let Some(p) = &policy {
                out["policy_sha256"] = json!(hash(p)?);
                out["last"] = json!(p.last(state)?);
                out["next_at"] = json!(p.next(state)?);
            }
            Ok(out)
        }
        Action::Check { scope, tool, spool } => {
            tools::names(&tool)?;
            let hosts = scope.select(pool)?;
            let _admin = admin(state)?;
            let _guard = using_tools(state)?;
            let machines = fleet::parallel(&hosts, |host| {
                match tools::check(state, pool, host, &tool) {
                    Ok(v) => json!(v),
                    Err(e) => json!({"scan_failed":true,"detail":e.to_string()}),
                }
            });
            let releases = if spool {
                self_update::inspect(true)
            } else {
                Value::Null
            };
            Ok(
                json!({"version":1,"pool_sha256":hash(pool)?,"as_of":now(),"machines":machines,"releases":releases}),
            )
        }
        Action::Apply {
            host,
            tool,
            expect_current,
            expect_available,
            now,
        } => {
            let _admin = admin(state)?;
            // The queue need not rest while an app restarts.
            let _guard = if now {
                using_tools(state)?
            } else {
                idle(state)?
            };
            let versions = [&*expect_current, &*expect_available];
            tools::apply(state, pool, &host, &tool, versions, None, now)
        }
        Action::Configure(policy) => configure(pool, state, policy),
        Action::Disable => {
            let _admin = admin(state)?;
            // One of an earlier pool would only ask to be approved again.
            for path in Policy::all(state) {
                fs::remove_file(path)?;
            }
            crate::store::sync_directory(state)?;
            Ok(json!({"version":1,"status":"disabled"}))
        }
        Action::Maintain {
            if_due,
            permissions,
            expect_policy,
        } => maintain(pool, state, if_due, permissions, expect_policy),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fleet::Snapshot;
    use crate::store::now;

    #[test]
    fn status_explains_why_known_vendor_updates_stay_manual() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let state = dir.path();
        let pool: Pool = serde_json::from_value(json!({
            "version":1, "default":"solo",
            "groups":{"account":{"billing":"local","slots":1}},
            "resources":{"worker":{"group":"account","units":1,"context_bytes":100,"command":["unused"]}},
            "actions":{"solo":{"writer":"worker"}}
        }))?;
        pool.validate()?;
        let status = || run(&pool, state, Action::Status(Scope::default()));
        assert_eq!(status()?["vendor_handoffs"], json!({}));

        let at = now();
        let row = |detail, available: Value, observed_at| json!({"state":"manual","detail":detail,"manager":"app","current":"1.0","available":available,"observed_at":observed_at});
        let report: tools::Report = serde_json::from_value(json!({
            "version":1, "observed_at":at, "platform":"macos",
            "tools":{
                "devin-desktop":row("use_app_updater",Value::Null,at),
                "grok-bot":row("use_app_updater",json!("1.0"),at),
                "ollama":row("use_vendor_updater",json!("2.0"),at.saturating_sub(3600)),
                "cursor":row("use_app_updater",json!("2.0"),at),
                "chrome":row("use_app_updater",Value::Null,0),
                "lm-studio":row("unsupported_platform",json!("2.0"),at)
            }
        }))?;
        report.store(state, &pool, LOCAL)?;
        let got = status()?;
        assert_eq!(got["machines"][LOCAL]["tools"]["ollama"]["state"], "manual");
        assert_eq!(
            got["vendor_handoffs"],
            json!({"local":[
                {"tool":"ollama","detail":"use_vendor_updater",
                    "current":"1.0","available":"2.0","status":"unknown","blocker":"stale_inventory"},
                {"tool":"devin-desktop","detail":"use_app_updater",
                    "current":"1.0","available":null,"status":"blocked","blocker":"missing_exact_version"},
                {"tool":"grok-bot","detail":"use_app_updater",
                    "current":"1.0","available":"1.0","status":"blocked","blocker":"not_newer_version"},
                {"tool":"chrome","detail":"use_app_updater",
                    "current":"1.0","available":null,"status":"unknown","blocker":"stale_inventory"},
                {"tool":"cursor","detail":"use_app_updater",
                    "current":"1.0","available":"2.0","status":"unknown","blocker":"authorization_unverified"}
            ]})
        );
        let expect_blocked = |reason: &str| -> Result<()> {
            let got = status()?;
            let rows = &got["vendor_handoffs"][LOCAL];
            assert_eq!(rows[0]["blocker"], "stale_inventory");
            assert_eq!(rows[4]["tool"], "cursor");
            assert_eq!(rows[4]["status"], "blocked");
            assert_eq!(rows[4]["blocker"], reason);
            Ok(())
        };
        let lease = using_tools(state)?;
        expect_blocked("active_jobs_or_session")?;
        let machines = [("peer".into(), got["machines"][LOCAL].clone())].into();
        let remote = vendor::status(state, &machines);
        assert_eq!(json!(remote["peer"]), got["vendor_handoffs"][LOCAL]);
        drop(lease);

        let path = state.join("capacity.json");
        let mut ledger = Ledger::default();
        ledger.pending.insert(
            "synthetic".into(),
            serde_json::from_value(json!({"groups":[],"step":0,"role":"writer","total_units":1}))?,
        );
        save(&path, &ledger)?;
        expect_blocked("active_jobs_or_session")?;
        ledger.pending.clear();
        ledger
            .sessions
            .insert("synthetic".into(), ("account".into(), now() + 60));
        save(&path, &ledger)?;
        expect_blocked("active_jobs_or_session")?;
        save(&path, &json!("not a ledger"))?;
        expect_blocked("activity_unavailable")?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn update_refusals_name_the_observed_barrier() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let state = dir.path();
        let refusal = || idle(state).expect_err("update refused").to_string();
        assert!(idle(state).is_ok());
        let software = state.join("software.lock");
        let tool = File::open(&software)?;
        tool.lock_shared()?;
        assert_eq!(
            refusal(),
            "updates wait until exclusive software access is confirmed"
        );
        assert_eq!(
            rest_until(state, now()).err().unwrap().to_string(),
            refusal()
        );
        drop(tool);
        assert!(idle(state).is_ok());
        fs::remove_file(&software)?;
        fs::create_dir(&software)?;
        assert_eq!(
            refusal(),
            "updates wait until exclusive software access is confirmed"
        );
        fs::remove_dir(&software)?;

        let capacity = state.join("capacity.json");
        let mut ledger = Ledger::default();
        ledger.pending.insert(
            "synthetic".into(),
            serde_json::from_value(json!({"groups":[],"step":0,"role":"writer","total_units":1}))?,
        );
        save(&capacity, &ledger)?;
        assert_eq!(
            refusal(),
            "updates wait until pending call reservations have ended"
        );
        assert_eq!(
            rest_until(state, now()).err().unwrap().to_string(),
            refusal()
        );
        ledger.pending.clear();
        save(&capacity, &ledger)?;
        assert!(idle(state).is_ok());
        save(&capacity, &json!("not a ledger"))?;
        assert_eq!(refusal(), "updates could not confirm the call reservations");
        save(&capacity, &ledger)?;
        fs::create_dir_all(state.join("queue"))?;
        let worker = File::create(state.join("queue/worker.lock"))?;
        worker.lock()?;
        assert_eq!(
            refusal(),
            "updates wait until the queue has stopped or holds new work"
        );
        let pass = admin(state)?;
        ask_hold(state, now() + 60)?;
        assert!(idle(state).is_ok());
        clear_hold(state)?;
        drop(pass);
        drop(worker);
        assert!(idle(state).is_ok());
        let folder = state.join("queue/finishing");
        fs::create_dir_all(&folder)?;
        save(&folder.join("1-2.json"), &["job"])?;
        let older = lock(&folder.join("1-2.lock"))?;
        assert_eq!(
            refusal(),
            "updates wait until an older shift has ended its jobs"
        );
        drop(older);
        assert!(crate::store::soon(|| idle(state).is_ok()));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_slow_call_does_not_keep_the_factory_waiting_past_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        fs::create_dir_all(state.join("queue")).unwrap();
        File::create(state.join("queue/worker.lock")).unwrap();
        File::create(state.join("software.lock")).unwrap();
        // Other handles of the same files, as another process has them.
        let worker = File::open(state.join("queue/worker.lock")).unwrap();
        worker.lock().unwrap();
        let tools = File::open(state.join("software.lock")).unwrap();
        tools.lock_shared().unwrap();
        let began = now();
        let err = match rest_until(state, began + 1) {
            Ok(_) => panic!("the wait ended while a call was still going"),
            Err(err) => err,
        };
        assert_eq!(
            err.to_string(),
            "updates could not confirm readiness within 15 minutes: updates wait until exclusive software access is confirmed"
        );
        assert!(err.chain().any(|cause| cause.to_string()
            == "updates wait until exclusive software access is confirmed"));
        assert!(now() > began);
        assert!(now() < began + 8);
        assert!(Queue::new(state).hold().unwrap().is_none());
    }

    #[test]
    fn only_a_pass_that_somebody_allowed_can_be_due() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let state = dir.path();
        let mut pool: Pool = serde_json::from_value(json!({
            "version":1, "default":"solo",
            "groups":{"account":{"billing":"local","slots":1}},
            "resources":{"worker":{"group":"account","units":1,"context_bytes":100,"command":["unused"]}},
            "actions":{"solo":{"writer":"worker"}}
        }))?;
        assert!(!due(state, &pool));
        let policy: Policy = serde_json::from_value(json!({
            "version":1, "pool_sha256":hash(&pool)?, "hosts":[LOCAL], "tools":[], "models":false,
            "qualify":false, "integrations":true, "spool_cli":false, "spool_desktop":false,
            "source":false, "interval_hours":6
        }))?;
        save(&Policy::path(state, &pool)?, &policy)?;
        assert!(due(state, &pool), "it never went");
        let last = |at, retry| Last {
            at,
            retry,
            updates: Value::Null,
            storage: Value::Null,
            releases: Value::Null,
        };
        save(&policy.receipt(state)?, &last(now() - 1000, false))?;
        assert!(!due(state, &pool));
        save(&policy.receipt(state)?, &last(now() - 1000, true))?;
        assert!(
            due(state, &pool),
            "something was missing, so it goes again soon"
        );
        // One for another version of the pool does nothing.
        pool.resources.get_mut("worker").unwrap().units = 2;
        assert!(!due(state, &pool));
        Ok(())
    }

    #[test]
    fn a_hold_ends_with_its_time_and_with_its_pass() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let state = dir.path();
        let pass = admin(state)?;
        ask_hold(state, 1)?;
        assert!(Queue::new(state).hold()?.is_none());
        // The clock was days ahead when this was written.
        ask_hold(state, now() + 3 * 86400)?;
        assert_eq!(Queue::new(state).hold()?.unwrap()["reason"], "update");
        drop(pass);
        assert!(crate::store::soon(|| Queue::new(state)
            .hold()
            .unwrap()
            .is_none()));
        // The next pass does not take it for its own.
        let _next = admin(state)?;
        assert!(Queue::new(state).hold()?.is_none());
        Ok(())
    }
}
