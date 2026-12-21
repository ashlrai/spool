//! Inspect rebuildable artifacts. An approval is scoped to one preview on
//! one machine. Paths are never accepted over the inventory protocol.
use crate::{
    fleet::{self, LOCAL, Scope},
    spec::{Map, Pool, hash},
    store::{lock, now},
    transport::{self, PYTHON},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs, path::Path};

const ADAPTER: &[u8] = include_bytes!("../adapters/storage.py");

#[derive(clap::Args)]
pub struct Options {
    /// Remove eligible artifacts on one idle host only if the exact plan still matches.
    #[arg(
        long,
        requires = "expect_plan",
        requires = "host",
        conflicts_with = "fleet"
    )]
    apply: bool,
    /// Use the plan_sha256 from a preview on that host.
    #[arg(long, requires = "apply", value_name = "SHA256")]
    expect_plan: Option<String>,
    #[command(flatten)]
    scope: Scope,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Totals {
    files: u64,
    bytes: u64,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Breakdown {
    inventory: Totals,
    scratch: Totals,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    version: u8,
    observed_at: u64,
    platform: String,
    state: String,
    plan_sha256: String,
    scanned_files: u64,
    eligible_files: u64,
    eligible_bytes: u64,
    reclaimed_files: u64,
    reclaimed_bytes: u64,
    skipped_files: u64,
    truncated: bool,
    categories: Breakdown,
}

fn digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
impl Plan {
    fn valid(&self, expected: Option<&str>) -> bool {
        let cats = &self.categories;
        // Receipts can come from another machine. Cross-check the adapter's
        // bounds and all totals before showing or acting on a preview.
        let counts = |files: u64, bytes: u64| (files == 0) == (bytes == 0) && bytes >= files;
        let approved = expected == Some(self.plan_sha256.as_str());
        let untouched = self.reclaimed_files == 0 && self.reclaimed_bytes == 0;
        let complete = self.reclaimed_files == self.eligible_files
            && self.reclaimed_bytes == self.eligible_bytes;
        self.version == 1
            && self.observed_at.abs_diff(now()) <= 120
            && matches!(self.platform.as_str(), "macos" | "linux" | "windows")
            && digest(&self.plan_sha256)
            && self.scanned_files <= 16_384
            && self.skipped_files.checked_add(self.eligible_files) == Some(self.scanned_files)
            && cats.inventory.files <= 128
            && cats.inventory.bytes <= 32 * 1024 * 1024
            && counts(cats.inventory.files, cats.inventory.bytes)
            && counts(cats.scratch.files, cats.scratch.bytes)
            && cats.inventory.files.checked_add(cats.scratch.files) == Some(self.eligible_files)
            && cats.inventory.bytes.checked_add(cats.scratch.bytes) == Some(self.eligible_bytes)
            && self.eligible_files <= 4096
            && self.eligible_bytes <= 8 * 1024 * 1024 * 1024
            && cats.scratch.bytes >= 8 * cats.scratch.files
            && counts(self.reclaimed_files, self.reclaimed_bytes)
            && self.reclaimed_files <= self.eligible_files
            && self.reclaimed_bytes <= self.eligible_bytes
            && counts(
                self.eligible_files - self.reclaimed_files,
                self.eligible_bytes - self.reclaimed_bytes,
            )
            && (!self.truncated || self.state == "blocked")
            && match self.state.as_str() {
                "applied" => approved && complete,
                "partial" => approved,
                "preview" => expected.is_none() && untouched,
                "changed" => expected.is_some() && untouched,
                "blocked" => untouched,
                _ => false,
            }
    }
}

fn inspect(pool: &Pool, state: &Path, host: &str, expected: Option<&str>) -> Result<Plan> {
    let mut args = Vec::new();
    if let Some(sha) = expected {
        ensure!(digest(sha), "invalid storage plan");
        args.extend(["--apply".to_string(), "--expect-plan".into(), sha.into()]);
    }
    let plan: Plan = if host == LOCAL {
        let mut cmd = vec![
            PYTHON.into(),
            "-I".into(),
            "-S".into(),
            "-".into(),
            "--pool-inventory".into(),
        ];
        cmd.extend(args);
        let result = transport::invoke(
            &cmd,
            state,
            ADAPTER,
            20_000,
            16384,
            &[
                "HOME".into(),
                "USERPROFILE".into(),
                "LOCALAPPDATA".into(),
                "APPDATA".into(),
                "TEMP".into(),
                "TMP".into(),
            ],
        )?;
        ensure!(result.success, "local storage unavailable");
        transport::object(&result.stdout).context("invalid cleanup receipt")?
    } else {
        fleet::invoke_script(pool, host, ADAPTER, &args, 30_000)?
    };
    ensure!(plan.valid(expected), "invalid storage receipt");
    Ok(plan)
}

fn scan(
    pool: &Pool,
    state: &Path,
    hosts: &[String],
    expected: Option<&str>,
    automatic: bool,
) -> Map<Value> {
    fleet::parallel(hosts, |host| {
        let attempt = || -> Result<Plan> {
            let plan = inspect(pool, state, host, expected)?;
            if automatic && plan.state == "preview" && !plan.truncated && plan.eligible_files > 0 {
                return inspect(pool, state, host, Some(&plan.plan_sha256));
            }
            Ok(plan)
        };
        match attempt() {
            Ok(v) => json!(v),
            Err(_) => json!({"scan_failed":true}),
        }
    })
}
pub fn maintain(pool: &Pool, state: &Path, hosts: &[String]) -> Result<Value> {
    let _guard = lock(&state.join("storage.lock"))?;
    Ok(json!(scan(pool, state, hosts, None, true)))
}
pub fn run(pool: &Pool, state: &Path, opts: Options) -> Result<Value> {
    let hosts = opts.scope.select(pool)?;
    ensure!(
        opts.apply == opts.expect_plan.is_some()
            && (!opts.apply || hosts.len() == 1 && opts.expect_plan.as_deref().is_some_and(digest)),
        "expected one host and its exact storage plan"
    );
    fs::create_dir_all(state)?;
    let _idle = opts.apply.then(|| crate::upkeep::idle(state)).transpose()?;
    let _guard = lock(&state.join("storage.lock"))?;
    let machines = scan(pool, state, &hosts, opts.expect_plan.as_deref(), false);
    Ok(json!({"version":1,"as_of":now(),"pool_sha256":hash(pool)?,"machines":machines}))
}
