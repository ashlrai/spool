//! Maintenance is an explicit, pool-bound operator decision. Inspections
//! never turn into installs. Job text, queue inputs, connector metadata
//! and model output cannot extend an update policy.
mod self_update;
pub(crate) mod tools;

use crate::{
    Permissions,
    fleet::{self, LOCAL, Scope},
    integrations, models, news,
    queue::Queue,
    spec::{Pool, digest, hash, read},
    store::{Ledger, lock, now, save, share},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::IsTerminal,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(clap::Subcommand)]
pub enum Action {
    /// Read the last machine observations and the current maintenance policy.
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
    /// Check, stage, install, recover or roll back Spool itself.
    #[command(name = "self")]
    SelfUpdate(self_update::Options),
    /// Complete previously staged paired updates after the desktop exits.
    #[command(hide = true)]
    FinishDesktop,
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
    /// Refresh signed-in model catalogs and advisory public release notes.
    #[arg(long)]
    models: bool,
    /// Allow a verified repair for each new candidate, using ordinary capacity.
    #[arg(long, requires = "models")]
    qualify: bool,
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
    /// Allow new stable releases for a managed Spool CLI.
    #[arg(long)]
    spool_cli: bool,
    /// Allow new stable releases for a managed desktop.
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
            ("--models", self.models),
            ("--qualify", self.qualify),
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
            (self.models, "new models"),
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
                && (!self.qualify || self.models)
                && (!self.models
                    || pool
                        .model_sources
                        .values()
                        .all(|s| s.host.as_ref().is_none_or(|h| self.hosts.contains(h))))
                && (!self.spool_cli || self.hosts.iter().any(|h| h == LOCAL))
                && (self.models
                    || self.integrations
                    || self.cleanup
                    || self.news
                    || self.spool_cli
                    || !self.tools.is_empty()),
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
        Ok(self.last(state)?.map_or(0, |last| {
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
        models: c.models,
        qualify: c.qualify,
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
    lock(&state.join("upkeep.lock")).context("another maintenance operation is running")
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

pub(crate) fn idle(state: &Path) -> Result<File> {
    if let Ok(guard) = lock(&state.join("software.lock"))
        && Ledger::load(state)?.pending.is_empty()
        && at_rest(state)?
    {
        return Ok(guard);
    }
    bail!("updates wait until the queue has stopped and every agent call has ended")
}

fn at_rest(state: &Path) -> Result<bool> {
    let queue = Queue::new(state);
    // A shift may still be there, as long as it holds new jobs back.
    Ok(!queue.consumer_active()? || queue.holding()?)
}

/// A pass waits this long at most for running calls to end.
pub(crate) const UPDATE_WAIT: u64 = 15 * 60;
/// Each request ends this soon, unless the pass is still there to renew it.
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
    fn into_lock(mut self) -> File {
        self.lock.take().expect("software lock")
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
    if let Ok(lock) = idle(state) {
        return Ok(Rest::held(lock, state, false));
    }
    if !Queue::new(state).consumer_active()? {
        bail!("updates wait until the queue has stopped and every agent call has ended");
    }
    loop {
        let until = now().saturating_add(HOLD_AHEAD).min(deadline);
        ask_hold(state, until)?;
        if let Ok(lock) = idle(state) {
            // The update itself can take minutes. Keep the hold until it ends.
            ask_hold(state, deadline)?;
            return Ok(Rest::held(lock, state, true));
        }
        if now() >= deadline {
            clear_hold(state)?;
            bail!("a call was still going after 15 minutes");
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
    let _admin = admin(state)?;
    let Some(policy) = Policy::load(state, pool)? else {
        return Ok(json!({"version":1,"status":"disabled"}));
    };
    if let Some(expected) = expect_policy {
        ensure!(
            expected == hash(&policy)?,
            "maintenance permissions changed, review the policy"
        );
    }
    let next = policy.next(state)?;
    if if_due && now() < next {
        return Ok(json!({"version":1,"status":"not_due","next_at":next}));
    }
    ensure!(
        !policy.qualify || (permissions.live && permissions.all_in),
        "qualification needs --live --all-in"
    );
    // Work may begin again while this looks around. Only what replaces a
    // program needs everybody at rest, and asks for it again.
    let replace = !policy.tools.is_empty() || policy.spool_cli;
    if !replace && idle(state).is_err() {
        return Ok(json!({"version":1,"status":"deferred","reason":"busy"}));
    }
    let mut updates = json!({});
    let mut retry = false;
    let reading = permissions.clone();
    let storage = if policy.cleanup {
        crate::storage::maintain(pool, state, &policy.hosts)
    } else {
        Value::Null
    };
    if !policy.tools.is_empty() {
        let found = fleet::parallel(&policy.hosts, |host| {
            let report = tools::check(state, pool, host, &policy.tools).ok()?;
            let newer = |(id, row): (String, tools::Tool)| {
                (row.state == "available").then_some((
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
                    left("deferred")
                } else {
                    tools::apply(state, pool, host, id, from, to, Some(row))
                        .unwrap_or_else(|_| left("held"))
                };
                let stop = matches!(
                    result["status"].as_str(),
                    Some("held" | "failed" | "unknown")
                );
                actions.push(result);
                if stop {
                    break;
                }
            }
            json!({"status":"checked","actions":actions})
        });
        retry = busy || machines.values().any(|m| m["status"] == "unavailable");
        updates = json!(machines);
    }
    let mut models = Value::Null;
    if policy.models {
        models = models::maintain(pool, state, if_due, policy.qualify, permissions)
            .unwrap_or_else(|_| json!({"status":"unavailable"}));
        retry |= models["status"] == "unavailable";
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
            &reading,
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
        let missing = catalogs
            .values()
            .filter(|row| row["scan_failed"] == true)
            .count();
        let cloud = crate::topology::refresh(pool, state, &policy.hosts);
        let access = crate::sign_ins::ask(pool, state, &policy.hosts)
            .values()
            .filter(|row| row["scan_failed"] == true)
            .count();
        retry |= failed + missing + cloud + access > 0;
        integrations = json!({"machines":policy.hosts.len(),"failed":failed,"catalog_errors":missing,"topology_errors":cloud,"access_errors":access});
    }
    let releases = if policy.spool_cli {
        self_update::maintain(policy.spool_desktop, policy.source, false, || {
            rest_for_update(state).map(Rest::into_lock)
        })
    } else {
        Value::Null
    };
    retry |= releases["cli"]["status"] == "error"
        || releases["desktop"]["status"] == "error"
        || releases["deferred"] == "busy";
    let last = Last {
        at: now(),
        retry,
        updates,
        storage,
        releases,
    };
    save(&policy.receipt(state)?, &last)?;
    Ok(
        json!({"version":1,"status":"complete","last":last,"integrations":integrations,"models":models,"news":changelogs,"next_at":policy.next(state)?}),
    )
}

fn finish(pool: &Pool, state: &Path) -> Result<Value> {
    let _admin = admin(state)?;
    let policy = Policy::load(state, pool)?.context("no maintenance policy")?;
    ensure!(
        policy.spool_cli && policy.spool_desktop,
        "desktop updates disabled"
    );
    let mut result = Value::Null;
    for _ in 0..6 {
        result = self_update::maintain(true, policy.source, true, || idle(state));
        if result["desktop"]["reason"] != "desktop_running" {
            break;
        }
        std::thread::sleep(Duration::from_millis(750));
    }
    if let Some(mut last) = policy.last(state)? {
        last.releases = result.clone();
        save(&policy.receipt(state)?, &last)?;
    }
    Ok(result)
}

pub fn standalone(opts: self_update::Options, path: &Path) -> Result<Value> {
    // Read-only checks can run before the first factory exists. Activation
    // uses the same idle barrier as tools in the selected coordinator.
    let _lease = if opts.activates() {
        let path = path
            .canonicalize()
            .context("select a pool for activation")?;
        ensure!(path.is_file(), "expected a pool file");
        let pool: Pool = read(&path)?;
        pool.validate()?;
        let state = path
            .parent()
            .context("expected a pool directory")?
            .join(".spool");
        Some((admin(&state)?, idle(&state)?))
    } else {
        None
    };
    self_update::run(opts)
}

pub fn run(pool: &Pool, state: &Path, cmd: Action) -> Result<Value> {
    match cmd {
        Action::SelfUpdate(_) => unreachable!(),
        Action::Status(scope) => {
            let hosts = scope.select(pool)?;
            let policy = Policy::load(state, pool)?;
            let machines =
                fleet::parallel(&hosts, |host| tools::inventory(state, pool, host, false));
            let mut out = json!({"version":1,"as_of":now(),"pool_sha256":hash(pool)?,"policy":policy,"machines":machines,
                "tools":tools::TOOLS,"current":self_update::VERSION,"next_at":null,"last":null,"policy_sha256":null,
                "source_supported":cfg!(all(target_os="macos",target_arch="aarch64"))});
            if let Some(p) = &policy {
                if p.spool_cli {
                    out["releases"] = self_update::inspect(false);
                }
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
                    Err(_) => json!({"scan_failed":true}),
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
        } => {
            let _admin = admin(state)?;
            let _guard = idle(state)?;
            tools::apply(
                state,
                pool,
                &host,
                &tool,
                &expect_current,
                &expect_available,
                None,
            )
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
        Action::FinishDesktop => finish(pool, state),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::now;
    #[cfg(unix)]
    use std::thread;

    #[cfg(unix)]
    #[test]
    fn a_slow_call_does_not_keep_the_factory_waiting_past_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        fs::create_dir_all(state.join("queue")).unwrap();
        File::create(state.join("queue/worker.lock")).unwrap();
        File::create(state.join("software.lock")).unwrap();
        let hold = |path: &Path, shared: bool| {
            let path = path.display().to_string();
            let kind = if shared { "LOCK_SH" } else { "LOCK_EX" };
            std::process::Command::new("python3")
                .args([
                    "-c",
                    &format!(
                        "import fcntl,time; f=open({path:?},'r+'); fcntl.flock(f, fcntl.{kind}); time.sleep(8)"
                    ),
                ])
                .spawn()
                .unwrap()
        };
        let mut worker = hold(&state.join("queue/worker.lock"), false);
        let mut tools = hold(&state.join("software.lock"), true);
        thread::sleep(Duration::from_millis(200));
        let began = now();
        let err = match rest_until(state, began + 1) {
            Ok(_) => panic!("the wait ended while a call was still going"),
            Err(err) => err,
        };
        assert!(err.to_string().contains("still going"), "{err}");
        assert!(now() > began);
        assert!(now() < began + 8);
        assert!(Queue::new(state).hold().unwrap().is_none());
        let _ = worker.kill();
        let _ = tools.kill();
        let _ = worker.wait();
        let _ = tools.wait();
    }

    #[test]
    fn a_hold_that_has_ended_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        fs::create_dir_all(state.join("queue")).unwrap();
        save(
            &state.join("queue/hold.json"),
            &json!({"reason":"update","until":1}),
        )
        .unwrap();
        assert!(Queue::new(state).hold().unwrap().is_none());
        save(
            &state.join("queue/hold.json"),
            &json!({"reason":"update","until":now() + 30}),
        )
        .unwrap();
        assert_eq!(
            Queue::new(state).hold().unwrap().unwrap()["reason"],
            "update"
        );
    }
}
