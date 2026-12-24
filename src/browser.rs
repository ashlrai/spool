//! Stage the optional dashboard reader separately from Chrome registration.
//! Only normalized observations can reach a pinned pool. The extension
//! cannot select the executable, pool, account, or destination windows.
use crate::{meter, quota::Window, spec::*};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

pub(crate) mod access;
mod native;

#[cfg(unix)]
const NAME: &str = "ai.ashlr.spool";
const ARTIFACTS: [(&str, &str); 5] = [
    ("offers.py", include_str!("../adapters/offers.py")),
    ("host.py", include_str!("../adapters/browser/host.py")),
    ("dashboard.py", include_str!("../adapters/dashboard.py")),
    (
        "extension/worker.js",
        include_str!("../adapters/browser/worker.js"),
    ),
    (
        "extension/read.js",
        include_str!("../adapters/browser/read.js"),
    ),
];

#[derive(clap::Subcommand)]
pub enum Command {
    /// Check Mac usage reader access without loading any tabs or balances.
    Access(access::Options),
    /// Inspect a private Grok mapping. Refresh a dedicated Chrome window on macOS.
    Grok(native::Options),
    /// Inspect an API grant mapping. Refresh a dedicated Chrome window on macOS.
    Grants {
        #[arg(value_enum)]
        source: native::Grant,
        #[command(flatten)]
        options: native::Options,
    },
    /// Inspect the local Spool native registration and mapped meter activity.
    Status {
        #[arg(long,default_value="chrome",value_parser=["chrome","chromium"])]
        browser: String,
    },
    /// Generate private extension and host files. Leaves Chrome unchanged.
    Prepare {
        profile: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
    /// Register a local native messaging host for one installed extension ID.
    Register(Link),
    /// Remove only the matching local host registration.
    Unregister(Link),
}

#[derive(clap::Args)]
pub struct Link {
    directory: PathBuf,
    #[arg(long)]
    extension_id: String,
    #[arg(long,default_value="chrome",value_parser=["chrome","chromium"])]
    browser: String,
}

#[derive(schemars::JsonSchema, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    #[schemars(range(min = 1, max = 1))]
    version: u8,
    timezone: String,
    /// Refresh interval in minutes.
    #[schemars(range(min = 1, max = 60))]
    interval: u8,
    #[serde(deserialize_with = "unique_map")]
    #[schemars(with = "Map<Source>", extend("minProperties" = 1))]
    #[schemars(extend("propertyNames" = {"enum":["anthropic","claude","grok","openai"]}))]
    sources: Map<Source>,
}

#[derive(schemars::JsonSchema, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Source {
    /// Include expiry labels from the Claude Usage dialog, never chat content.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    offers: bool,
    #[schemars(length(min = 1, max = 128))]
    account: Option<String>,
    #[schemars(length(min = 1, max = 128))]
    grant: Option<String>,
    /// Exact display label to observed window ID.
    #[serde(deserialize_with = "unique_map")]
    #[schemars(with = "Map<String>", extend("minProperties" = 1))]
    #[schemars(extend("additionalProperties" = {"type":"string","pattern":"^[A-Za-z0-9_-]{1,96}$"}))]
    windows: Map<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    pool: PathBuf,
    binary: PathBuf,
    pool_sha256: String,
    python: PathBuf,
    profile: Profile,
}

fn python(zone: &str) -> Result<PathBuf> {
    let output = std::process::Command::new(crate::transport::PYTHON)
        .env_remove("SPOOL_SLACK_TOKEN")
        .args([
            "-I",
            "-S",
            "-c",
            "import sys,zoneinfo;zoneinfo.ZoneInfo(sys.argv[1]);print(sys.executable)",
            zone,
        ])
        .output()?;
    ensure!(
        output.status.success(),
        "need Python 3.9+ with the specified IANA time zone"
    );
    let path = PathBuf::from(std::str::from_utf8(&output.stdout)?.trim());
    ensure!(
        path.is_absolute() && path.is_file(),
        "no absolute Python path"
    );
    Ok(path)
}

impl Profile {
    // The extension and the native reader must reject the same ambiguous
    // mappings, including a window already claimed by a CLI collector.
    fn checked(&self, pool: &Pool) -> Result<(Vec<String>, Vec<Value>)> {
        let p = self;
        pool.validate()?;
        ensure!(
            p.version == 1 && (1..=60).contains(&p.interval) && !p.sources.is_empty(),
            "expected browser profile v1 with sources and a 1–60 minute interval"
        );
        let mut origins = vec![];
        let mut profiles = vec![];
        let mut assigned = BTreeSet::new();
        for (source, s) in &p.sources {
            let (host, labels): (&str, &[&str]) = match source.as_str() {
                "grok" => ("grok.com", &["weekly"]),
                "claude" => (
                    "claude.ai",
                    &[
                        "This week",
                        "Claude Duet credit",
                        "24-hour limit",
                        "Fable",
                        "Claude Fable",
                    ],
                ),
                "openai" => ("platform.openai.com", &["credit"]),
                "anthropic" => ("platform.claude.com", &["credit"]),
                _ => anyhow::bail!("unsupported dashboard"),
            };
            ensure!(
                s.account.is_some() == (source != "claude")
                    && s.grant.is_some() == (source == "anthropic"),
                "check required account and grant labels for {source}"
            );
            for text in s.account.iter().chain(&s.grant) {
                ensure!(
                    !text.is_empty()
                        && text.chars().count() <= 128
                        && !text.contains(char::is_control)
                        && text.split_whitespace().collect::<Vec<_>>().join(" ") == *text,
                    "invalid display label"
                );
            }
            ensure!(
                !s.windows.is_empty() || s.offers,
                "missing window mappings for {source}"
            );
            ensure!(
                !s.offers
                    || (source == "claude"
                        && pool.windows.contains_key("claude-week")
                        && (meter::collected(pool, "claude-week")
                            || s.windows.get("This week").map(String::as_str)
                                == Some("claude-week"))),
                "offers need a tracked Claude weekly meter"
            );
            for (label, id) in &s.windows {
                ensure!(
                    labels.contains(&label.as_str())
                        && assigned.insert(id)
                        && !meter::collected(pool, id),
                    "unsupported label or duplicate window source"
                );
                ensure!(
                    matches!(pool.windows.get(id), Some(Window::Observed{max_age_seconds,..})
                    if *max_age_seconds > u64::from(p.interval)*60),
                    "set an observed window lifetime longer than the poll interval for {id}"
                );
            }
            let labels: Vec<_> = s.windows.keys().collect();
            origins.push(format!("https://{host}/*"));
            let mut mapped = json!({"source":source,"account":s.account,"labels":labels});
            if s.offers {
                mapped["offers"] = json!(true);
            }
            profiles.push(mapped);
        }
        Ok((origins, profiles))
    }
}

impl Binding {
    fn files(&self, pool: &Pool) -> Result<Map<Vec<u8>>> {
        ensure!(
            hash(pool)? == self.pool_sha256,
            "pool changed, prepare a fresh reader"
        );
        let (origins, profiles) = self.profile.checked(pool)?;
        let manifest = json!({
            "manifest_version":3,"name":"Spool Usage","version":env!("CARGO_PKG_VERSION"),"minimum_chrome_version":"120",
            "description":"Read selected usage dashboards into a local Spool ledger. Click to start or stop.",
            "background":{"service_worker":"worker.js"},"action":{"default_title":"Spool Usage is off"},
            "permissions":["alarms","nativeMessaging","scripting","storage"],"host_permissions":origins,
            "incognito":"not_allowed"
        });
        let js = json!({"interval":self.profile.interval,"profiles":profiles});
        let mut files: Map<Vec<u8>> = ARTIFACTS
            .into_iter()
            .map(|(name, data)| (name.to_string(), data.as_bytes().to_vec()))
            .collect();
        files.insert(
            "extension/manifest.json".into(),
            serde_json::to_vec_pretty(&manifest)?,
        );
        files.insert(
            "extension/config.js".into(),
            format!("const SPOOL = {js};\n").into_bytes(),
        );
        files.insert("binding.json".into(), serde_json::to_vec_pretty(self)?);
        files.insert(".gitignore".into(), b"*\n".to_vec());
        Ok(files)
    }
}

fn prepare(profile: &Path, out: &Path, pool: &Path) -> Result<Value> {
    // Refuse a repeated prepare or unusable output parent before starting Python.
    ensure!(
        out.symlink_metadata().is_err(),
        "choose a new, private output directory"
    );
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = parent.canonicalize()?;
    ensure!(parent.is_dir(), "choose a new, private output directory");
    let out = parent.join(out.file_name().context("expected output directory")?);
    // Only a regular file can be staged. A symlink would copy another file
    // into the reader, and parser errors must not quote its contents.
    let meta = match profile.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            anyhow::bail!("No browser profile at {}", profile.display());
        }
        Err(_) => anyhow::bail!("invalid browser profile"),
    };
    ensure!(meta.is_file(), "invalid browser profile");
    let profile: Profile = read(profile).map_err(|_| anyhow::anyhow!("invalid browser profile"))?;
    let pool = pool.canonicalize()?;
    let selected: Pool = read(&pool)
        .map_err(|_| anyhow::anyhow!("Cannot read a valid pool at {}", pool.display()))?;
    // Refuse a bad mapping before starting Python.
    profile.checked(&selected)?;
    let binding = Binding {
        binary: std::env::current_exe()?,
        pool_sha256: hash(&selected)?,
        python: python(&profile.timezone)?,
        pool,
        profile,
    };
    let files = binding.files(&selected)?;
    fs::create_dir(&out).context("choose a new, private output directory")?;
    fs::create_dir(out.join("extension"))?;
    for (name, data) in files {
        fs::write(out.join(name), data)?;
    }
    Ok(
        json!({"directory":out,"extension":out.join("extension"),"registered":false,
        "enabled":false,"sources":binding.profile.sources.keys().collect::<Vec<_>>(),"pool_sha256":binding.pool_sha256}),
    )
}

#[cfg(unix)]
fn registry(browser: &str) -> Result<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME").context("no home directory")?);
    ensure!(home.is_absolute(), "expected absolute home directory");
    let home = home.canonicalize().unwrap_or(home);
    let base = match (std::env::consts::OS, browser) {
        ("macos", "chrome") => "Library/Application Support/Google/Chrome",
        ("macos", "chromium") => "Library/Application Support/Chromium",
        ("linux", "chrome") => ".config/google-chrome",
        ("linux", "chromium") => ".config/chromium",
        _ => anyhow::bail!("unsupported browser or platform"),
    };
    Ok(home
        .join(base)
        .join("NativeMessagingHosts")
        .join(format!("{NAME}.json")))
}

#[cfg(unix)]
fn word(path: &Path) -> Result<String> {
    let s = path.to_str().context("expected UTF-8 path")?;
    ensure!(!s.contains(char::is_control), "invalid host path");
    Ok(format!("'{}'", s.replace('\'', "'\"'\"'")))
}

#[cfg(unix)]
fn install(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    use std::{io::Write, os::unix::fs::PermissionsExt};
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    tmp.write_all(bytes)?;
    tmp.as_file()
        .set_permissions(fs::Permissions::from_mode(mode))?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path)
        .context("refusing to overwrite existing registration")?;
    Ok(())
}

#[cfg(windows)]
fn link(_: Link, _: bool) -> Result<Value> {
    anyhow::bail!("browser registration currently requires macOS or Linux")
}

#[cfg(unix)]
fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

#[cfg(unix)]
fn manifest(host: &Path, origin: &str) -> Value {
    json!({"name":NAME,"description":"Spool local quota observations",
        "type":"stdio","path":host,"allowed_origins":[origin]})
}

#[cfg(unix)]
fn launcher(binding: &Binding, dir: &Path, origin: &str) -> Result<String> {
    Ok(format!(
        "#!/bin/sh\nexec {} -I -S {} '{origin}' \"$@\"\n",
        word(&binding.python)?,
        word(&dir.join("host.py"))?
    ))
}

#[cfg(unix)]
fn link(opts: Link, register: bool) -> Result<Value> {
    let id = opts.extension_id;
    ensure!(
        valid_id(&id),
        "expected Chrome extension ID from chrome://extensions"
    );
    let dir = match opts.directory.canonicalize() {
        Ok(dir) => dir,
        Err(e) if register && e.kind() == std::io::ErrorKind::NotFound => {
            anyhow::bail!(
                "no prepared reader at {}; run `spool browser prepare` first",
                opts.directory.display()
            );
        }
        Err(e) if !register && e.kind() == std::io::ErrorKind::NotFound => {
            // Allow cleanup if the reader was removed first. The complete
            // manifest, including its exact absolute path, must still match.
            // Registration resolved links, so resolve the deepest existing ancestor.
            let mut dir = std::path::absolute(&opts.directory)?;
            let mut tail = Vec::new();
            while let Some(name) = dir.file_name().map(ToOwned::to_owned) {
                tail.push(name);
                if !dir.pop() {
                    break;
                }
                if let Ok(base) = dir.canonicalize() {
                    dir = base;
                    break;
                }
            }
            for name in tail.into_iter().rev() {
                dir.push(name);
            }
            dir
        }
        Err(e) => return Err(e.into()),
    };
    let host = dir.join(format!("host-{}-{id}", opts.browser));
    let path = registry(&opts.browser)?;
    let origin = format!("chrome-extension://{id}/");
    let expected = manifest(&host, &origin);
    if register {
        if path.symlink_metadata().is_ok() {
            anyhow::bail!(
                "a {} host is already registered; run `spool browser status --browser {}` to inspect or unregister it first",
                opts.browser,
                opts.browser
            );
        }
        let binding = load_binding(&dir)?;
        // A changed pool or reader is refused before starting Python.
        let pool: Pool = read(&binding.pool)
            .map_err(|_| anyhow::anyhow!("pool changed, prepare a fresh reader"))?;
        let files = binding.files(&pool)?;
        verify_reader_files(&dir, files)?;
        ensure!(
            binding.binary == std::env::current_exe()?
                && binding.python.is_absolute()
                && binding.python.is_file(),
            "prepare with the installed Spool and Python executables"
        );
        let script = launcher(&binding, &dir, &origin)?;
        let parent = path.parent().unwrap();
        fs::create_dir_all(parent)?;
        ensure!(
            parent.canonicalize()?.as_os_str() == parent.as_os_str(),
            "browser registration directory must not redirect"
        );
        // An interrupted link can leave this exact launcher without a manifest.
        let kept = inspect_file(&host, Some(0o700), 32 * 1024)
            .is_ok_and(|bytes| bytes == script.as_bytes());
        if !kept {
            install(&host, script.as_bytes(), 0o700)?;
        }
        if let Err(e) = install(&path, &serde_json::to_vec_pretty(&expected)?, 0o600) {
            // Keep a launcher that the existing registration already uses.
            if !read::<Value>(&path).is_ok_and(|entry| entry == expected) {
                let _ = fs::remove_file(&host);
            }
            if path.symlink_metadata().is_ok() {
                anyhow::bail!(
                    "a {} host is already registered; run `spool browser status --browser {}` to inspect or unregister it first",
                    opts.browser,
                    opts.browser
                );
            }
            return Err(e);
        }
    } else {
        let meta = match path.symlink_metadata() {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                anyhow::bail!(
                    "no {} host is registered; run `spool browser status --browser {}` to inspect",
                    opts.browser,
                    opts.browser
                );
            }
            Err(e) => return Err(e.into()),
        };
        let expected_bytes = serde_json::to_vec_pretty(&expected)?;
        ensure!(
            meta.is_file()
                && inspect_file(&path, Some(0o600), 16 * 1024)
                    .is_ok_and(|raw| raw == expected_bytes),
            "registration does not match this directory and extension"
        );
        // Remove the manifest last so an interrupted cleanup can be retried.
        if host.try_exists()? {
            fs::remove_file(&host)
                .context("cannot remove the host launcher, registration kept for a retry")?;
        }
        fs::remove_file(&path)?;
    }
    Ok(json!({"registered":register,"browser":opts.browser,"manifest":path}))
}

#[cfg(unix)]
fn inspect_file(path: &Path, mode: Option<u32>, limit: u64) -> Result<Vec<u8>> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let parent = path.parent().context("missing parent")?;
    ensure!(parent.canonicalize()?.as_os_str() == parent.as_os_str());
    let file = fs::File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let m = file.metadata()?;
    ensure!(m.is_file() && m.nlink() == 1 && m.len() <= limit);
    if let Some(mode) = mode {
        // SAFETY: geteuid has no arguments or preconditions.
        ensure!(m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o7777 == mode);
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 == m.len());
    Ok(bytes)
}

#[cfg(unix)]
fn load_binding(dir: &Path) -> Result<Binding> {
    use std::os::unix::fs::MetadataExt;
    for folder in [dir, &dir.join("extension")] {
        let m = folder.symlink_metadata()?;
        // SAFETY: geteuid has no arguments or preconditions.
        ensure!(
            m.is_dir() && m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o777 == 0o700,
            "reader directory must be private (mode 700)"
        );
    }
    serde_json::from_slice(
        &inspect_file(&dir.join("binding.json"), Some(0o600), 64 * 1024)
            .context("reader changed, prepare again")?,
    )
    .map_err(|_| anyhow::anyhow!("reader changed, prepare again"))
}

#[cfg(unix)]
fn verify_reader_files(dir: &Path, files: Map<Vec<u8>>) -> Result<()> {
    for (name, data) in files {
        ensure!(
            inspect_file(&dir.join(name), Some(0o600), MAX as u64).is_ok_and(|bytes| bytes == data),
            "reader changed, prepare again"
        );
    }
    ensure!(
        fs::read_dir(dir.join("extension"))?.take(5).count() == 4,
        "unexpected extension files"
    );
    Ok(())
}

#[cfg(unix)]
fn activity(binding: &Binding, pool: &Pool) -> Result<Value> {
    use crate::store::{Ledger, now};
    let path = binding.pool.with_file_name(".spool").join("capacity.json");
    let ledger: Ledger = if path.try_exists()? {
        serde_json::from_slice(&inspect_file(&path, Some(0o600), MAX as u64)?)?
    } else {
        Ledger::default()
    };
    let at = now();
    let balances = ledger.balances(pool, at);
    let mut activity = Map::new();
    for (source, profile) in &binding.profile.sources {
        let windows = profile.windows.values();
        let latest = windows
            .clone()
            .filter_map(|id| ledger.usage.observed_at(id))
            .max();
        let failed = windows
            .clone()
            .filter_map(|id| ledger.failures.get(id).map(|f| f.at))
            .max();
        let fresh = windows
            .clone()
            .filter(|id| {
                let row = &balances[*id];
                row["error"].is_null()
                    && row["observed_at"].as_u64().is_some_and(|t| t <= at)
                    && row["valid_until"].as_u64().is_some_and(|t| t > at)
            })
            .count();
        // Another authorized collector can observe these same meters.
        // Never convert freshness into an extension-installed or enabled flag.
        activity.insert(
            source.clone(),
            json!({"mapped": windows.len(), "fresh":fresh,
            "last_observed_at":latest, "unavailable_at":failed, "offers":profile.offers}),
        );
    }
    Ok(json!(activity))
}

#[cfg(unix)]
fn inspect(browser: &str, pool: &Path, report: &mut Value) -> Result<()> {
    let path = registry(browser)?;
    match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            report["state"] = json!("not_registered");
            report["registered"] = json!(false);
            return Ok(());
        }
        result => ensure!(result?.is_file()),
    }
    // Only accept a byte-for-byte Spool registration. Duplicate JSON keys,
    // extra origins and arbitrary host names must not redirect this check.
    let raw = inspect_file(&path, Some(0o600), 16 * 1024)?;
    let value: Value = serde_json::from_slice(&raw)?;
    let origin = value["allowed_origins"][0]
        .as_str()
        .context("missing origin")?;
    let id = origin
        .strip_prefix("chrome-extension://")
        .and_then(|s| s.strip_suffix('/'))
        .filter(|id| valid_id(id))
        .context("invalid origin")?;
    let host = Path::new(value["path"].as_str().context("missing host")?);
    let dir = host.parent().context("missing directory")?;
    ensure!(
        host.is_absolute()
            && dir.join(format!("host-{browser}-{id}")).as_os_str() == host.as_os_str()
    );
    ensure!(raw == serde_json::to_vec_pretty(&manifest(host, origin))?);
    report["registered"] = json!(true);
    report["state"] = json!("invalid_reader");
    let binding = load_binding(dir)?;
    ensure!(binding.python.is_absolute() && binding.binary == std::env::current_exe()?);
    ensure!(
        inspect_file(host, Some(0o700), 32 * 1024)? == launcher(&binding, dir, origin)?.as_bytes()
    );

    // Read only the operator-selected pool, never a location from the binding.
    report["state"] = json!("pool_unavailable");
    let selected = pool.canonicalize()?;
    let selected_pool: Pool = serde_json::from_slice(&inspect_file(&selected, None, MAX as u64)?)?;
    if selected != binding.pool || hash(&selected_pool)? != binding.pool_sha256 {
        report["state"] = json!("pool_mismatch");
        report["pool_matches"] = json!(false);
        return Ok(());
    }
    report["pool_matches"] = json!(true);
    report["state"] = json!("invalid_reader");
    verify_reader_files(dir, binding.files(&selected_pool)?)?;
    report["state"] = json!("registered");
    report["sources"] = json!(binding.profile.sources.keys().collect::<Vec<_>>());
    report["activity"] = activity(&binding, &selected_pool).unwrap_or(Value::Null);
    Ok(())
}

fn status(browser: &str, pool: &Path) -> Value {
    let report = json!({"version":1,"browser":browser,"state":"unsupported",
        "registered":null,"extension_installed":null,"enabled":null,
        "pool_matches":null,"sources":[],"activity":null});
    #[cfg(unix)]
    let mut report = report;
    #[cfg(unix)]
    if cfg!(any(target_os = "linux", target_os = "macos")) {
        report["state"] = json!("invalid_registration");
        // Host errors may contain private paths, display names or file data.
        let _ = inspect(browser, pool, &mut report);
    }
    #[cfg(windows)]
    let _ = pool;
    report
}

pub fn run(cmd: Command, pool: &Path) -> Result<Value> {
    match cmd {
        Command::Access(opts) => access::run(opts, pool),
        Command::Grok(opts) => native::run(opts, pool),
        Command::Grants {
            source,
            mut options,
        } => {
            options.grant = Some(source);
            native::run(options, pool)
        }
        Command::Status { browser } => Ok(status(&browser, pool)),
        Command::Prepare { profile, out } => prepare(&profile, &out, pool),
        Command::Register(opts) => link(opts, true),
        Command::Unregister(opts) => link(opts, false),
    }
}
