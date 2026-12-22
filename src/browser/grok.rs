//! Native Grok usage is a read-only alternative for Macs with an existing
//! Chrome setup. Configuration and eligibility use the browser profile.
//! Only the selected account label reaches Swift. No credential is needed.
use super::*;
use crate::{
    store::{Ledger, lock, now},
    transport, upkeep,
};

const PANEL: &str = include_str!("../../adapters/claude_panel.swift");
const NORMALIZE: &str = r#"
import json,runpy,sys,time
from zoneinfo import ZoneInfo
normal=runpy.run_path('dashboard.py')['normalize']
print(json.dumps(normal('grok',json.load(sys.stdin),ZoneInfo('UTC'),int(time.time()),['weekly='+sys.argv[1]])))
"#;

#[derive(clap::Args, Default)]
pub struct Options {
    /// Defaults to browser.json beside the selected pool.
    #[arg(long)]
    profile: Option<PathBuf>,
    /// Reload the dedicated usage tab and update only its weekly window.
    #[arg(long)]
    refresh: bool,
    /// May create or raise a dedicated usage window for this check.
    #[arg(long, requires = "refresh", conflicts_with = "if_due")]
    open_usage: bool,
    /// Skip a recent read or failed attempt. Never raise a window.
    #[arg(long, requires_all=["refresh","expect"])]
    if_due: bool,
    /// Pin binding_sha256 from a reviewed mapping and pool.
    #[arg(long)]
    expect: Option<String>,
}

struct Mapping {
    pool: Pool,
    pool_sha256: String,
    binding_sha256: String,
    account: String,
    id: String,
    interval: u64,
}

fn profile_bytes(path: &Path) -> Result<Vec<u8>> {
    #[cfg(unix)]
    {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let path = parent
            .canonicalize()?
            .join(path.file_name().context("missing profile")?);
        inspect_file(&path, Some(0o600), 65536)
    }
    #[cfg(not(unix))]
    {
        let metadata = path.symlink_metadata()?;
        ensure!(
            metadata.is_file() && metadata.len() <= 65536,
            "invalid profile"
        );
        Ok(fs::read(path)?)
    }
}

impl Mapping {
    fn load(path: &Path, options: &Options) -> Result<Self> {
        let profile = options
            .profile
            .clone()
            .unwrap_or_else(|| path.with_file_name("browser.json"));
        let bytes = profile_bytes(&profile)
            .map_err(|_| anyhow::anyhow!("Choose a private browser profile (mode 600 on Unix)"))?;
        let profile: Profile = serde_json::from_slice(&bytes)
            .map_err(|_| anyhow::anyhow!("Invalid browser profile"))?;
        let pool: Pool = read(path)?;
        profile
            .checked(&pool)
            .map_err(|_| anyhow::anyhow!("Check browser mappings and collector ownership"))?;
        let source = profile
            .sources
            .get("grok")
            .context("No Grok source in this browser profile")?;
        let account = source
            .account
            .clone()
            .context("Missing Grok account label")?;
        let id = source
            .windows
            .get("weekly")
            .context("Missing Grok weekly window")?
            .clone();
        let pool_sha256 = hash(&pool)?;
        let interval = u64::from(profile.interval) * 60;
        let binding_sha256 = hash(&("grok-usage-v1", &pool_sha256, interval, source))?;
        ensure!(
            options
                .expect
                .as_ref()
                .is_none_or(|pin| pin == &binding_sha256),
            "Grok mapping or pool changed. Review the new binding"
        );
        Ok(Self {
            pool,
            pool_sha256,
            binding_sha256,
            account,
            id,
            interval,
        })
    }

    fn report(&self, ledger: &Ledger, status: &str) -> Value {
        let at = now();
        let row = &ledger.balances(&self.pool, at)[&self.id];
        let available = row["error"].is_null() && row["observed_at"].is_u64();
        let last = ledger
            .usage
            .observed_at(&self.id)
            .into_iter()
            .chain(ledger.failures.get(&self.id).map(|f| f.at))
            .max();
        let mut next = last.map(|t| t.saturating_add(self.interval)).unwrap_or(0);
        if available && let Some(end) = row["valid_until"].as_u64() {
            next = next.min(end);
        }
        json!({"version":1,"source":"grok","pool_sha256":self.pool_sha256,
        "binding_sha256":self.binding_sha256,"window":self.id,"native":cfg!(target_os="macos"),
        "status":status,"interval_seconds":self.interval,"as_of":at,"next_at":next,
        "observed_at":row["observed_at"],"available":available,
        "remaining_bps":available.then(|| &row["observed_remaining_bps"]),
        "reset_at":available.then(|| &row["reset_at"])})
    }
}

fn normalize(dir: &Path, id: &str, rows: &[u8]) -> Result<Vec<u8>> {
    fs::write(
        dir.join("dashboard.py"),
        include_str!("../../adapters/dashboard.py"),
    )?;
    let result = transport::invoke(
        &[
            transport::PYTHON.into(),
            "-I".into(),
            "-S".into(),
            "-c".into(),
            NORMALIZE.into(),
            id.into(),
        ],
        dir,
        rows,
        5000,
        4096,
        &[],
    )?;
    ensure!(result.success, "Invalid Grok weekly meter");
    Ok(result.stdout)
}

fn capture(mapping: &Mapping, open: bool) -> Result<Vec<u8>> {
    let dir = tempfile::tempdir()?;
    // Use a private fixed script file. The only JSON on stdin is the
    // expected label, never the profile, grant labels or pool.
    fs::write(dir.path().join("usage.swift"), PANEL)?;
    let mut args = vec![
        "/usr/bin/swift".to_string(),
        "usage.swift".into(),
        "--grok".into(),
    ];
    if open {
        args.push("--open".into());
    }
    args.push("--reload".into());
    let result = transport::invoke(
        &args,
        dir.path(),
        &serde_json::to_vec(&json!({"account":mapping.account}))?,
        35_000,
        4096,
        &["HOME".into(), "TMPDIR".into(), "DEVELOPER_DIR".into()],
    )?;
    ensure!(result.success, "No fresh Grok weekly meter");
    normalize(dir.path(), &mapping.id, &result.stdout)
}

pub(super) fn run(options: Options, path: &Path) -> Result<Value> {
    ensure!(
        !options.refresh || cfg!(target_os = "macos"),
        "Use the Chrome extension on this platform"
    );
    check(options, path, capture)
}

fn check(
    options: Options,
    path: &Path,
    read: impl FnOnce(&Mapping, bool) -> Result<Vec<u8>>,
) -> Result<Value> {
    let path = path.canonicalize()?;
    let mapping = Mapping::load(&path, &options)?;
    let state = path.with_file_name(".spool");
    if !options.refresh {
        return Ok(mapping.report(&Ledger::load(&state)?, "ready"));
    }
    let _lease = upkeep::using_tools(&state)?;
    let _poll = lock(&state.join("grok-usage.lock"))?;
    let before = Ledger::load(&state)?;
    if options.if_due {
        let row = mapping.report(&before, "not_due");
        if row["next_at"].as_u64().is_some_and(|t| t > now()) {
            return Ok(row);
        }
    }
    let start = now();
    let bytes = read(&mapping, options.open_usage).ok();
    // Never write a sample or a withdrawal against a replacement mapping.
    let current = Mapping::load(&path, &options)?;
    ensure!(
        current.binding_sha256 == mapping.binding_sha256,
        "Grok mapping or pool changed during capture"
    );
    let ok = meter::dashboard(
        &mapping.pool,
        &state,
        &mapping.id,
        &before,
        start,
        bytes.as_deref(),
    )?;
    Ok(mapping.report(
        &Ledger::load(&state)?,
        if ok { "observed" } else { "unavailable" },
    ))
}

#[cfg(test)]
mod tests;
