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
    io::Write,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

const NAME: &str = "ai.ashlr.spool";
const ARTIFACTS: [(&str, &str); 4] = [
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
    sources: Map<Source>,
}

#[derive(schemars::JsonSchema, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Source {
    account: Option<String>,
    grant: Option<String>,
    /// Exact display label to observed window ID.
    #[serde(deserialize_with = "unique_map")]
    #[schemars(with = "Map<String>", extend("minProperties" = 1))]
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
    let output = std::process::Command::new("python3")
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

impl Binding {
    fn files(&self) -> Result<Map<Vec<u8>>> {
        let p = &self.profile;
        let pool: Pool = read(&self.pool)?;
        pool.validate()?;
        ensure!(
            hash(&pool)? == self.pool_sha256,
            "pool changed, prepare a fresh reader"
        );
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
                        && text.len() <= 128
                        && !text.contains(char::is_control)
                        && text.split_whitespace().collect::<Vec<_>>().join(" ") == *text,
                    "invalid display label"
                );
            }
            ensure!(
                !s.windows.is_empty(),
                "missing window mappings for {source}"
            );
            for (label, id) in &s.windows {
                ensure!(
                    labels.contains(&label.as_str())
                        && assigned.insert(id)
                        && !meter::collected(&pool, id),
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
            profiles.push(json!({"source":source,"account":s.account,"labels":labels}));
        }
        let manifest = json!({
            "manifest_version":3,"name":"Spool Usage","version":"0.1.0","minimum_chrome_version":"120",
            "description":"Read selected usage dashboards into a local Spool ledger. Click to start or stop.",
            "background":{"service_worker":"worker.js"},"action":{"default_title":"Spool Usage is off"},
            "permissions":["alarms","nativeMessaging","scripting","storage"],"host_permissions":origins,
            "incognito":"not_allowed"
        });
        let js = json!({"interval":p.interval,"profiles":profiles});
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
    let profile: Profile = read(profile)?;
    let pool = pool.canonicalize()?;
    let binding = Binding {
        binary: std::env::current_exe()?,
        pool_sha256: hash(&read::<Pool>(&pool)?)?,
        python: python(&profile.timezone)?,
        pool,
        profile,
    };
    let files = binding.files()?;
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let out = parent
        .canonicalize()?
        .join(out.file_name().context("expected output directory")?);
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

fn registry(browser: &str) -> Result<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME").context("no home directory")?);
    ensure!(home.is_absolute(), "expected absolute home directory");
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

fn word(path: &Path) -> Result<String> {
    let s = path.to_str().context("expected UTF-8 path")?;
    ensure!(!s.contains(char::is_control), "invalid host path");
    Ok(format!("'{}'", s.replace('\'', "'\"'\"'")))
}

fn install(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    tmp.write_all(bytes)?;
    tmp.as_file()
        .set_permissions(fs::Permissions::from_mode(mode))?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path)
        .context("refusing to overwrite existing registration")?;
    Ok(())
}

fn link(opts: Link, register: bool) -> Result<Value> {
    let id = opts.extension_id;
    ensure!(
        id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b)),
        "expected Chrome extension ID from chrome://extensions"
    );
    let dir = match opts.directory.canonicalize() {
        Ok(dir) => dir,
        Err(e) if !register && e.kind() == std::io::ErrorKind::NotFound => {
            // Allow cleanup if the reader was removed first. The complete
            // manifest, including its exact absolute path, must still match.
            std::path::absolute(&opts.directory)?
        }
        Err(e) => return Err(e.into()),
    };
    let host = dir.join(format!("host-{}-{id}", opts.browser));
    let path = registry(&opts.browser)?;
    let origin = format!("chrome-extension://{id}/");
    let expected = json!({"name":NAME,"description":"Spool local quota observations",
        "type":"stdio","path":host,"allowed_origins":[origin]});
    if register {
        let binding: Binding = read(&dir.join("binding.json"))?;
        ensure!(
            binding.binary == std::env::current_exe()?
                && binding.python == python(&binding.profile.timezone)?,
            "prepare with the installed Spool and Python executables"
        );
        let files = binding.files()?;
        for (name, data) in &files {
            let p = dir.join(name);
            ensure!(
                p.symlink_metadata()?.is_file() && fs::read(p)? == *data,
                "reader changed, prepare again"
            );
        }
        let extension = dir.join("extension");
        ensure!(
            extension.symlink_metadata()?.is_dir() && fs::read_dir(&extension)?.count() == 4,
            "unexpected extension files"
        );
        let script = format!(
            "#!/bin/sh\nexec {} -I -S {} '{origin}' \"$@\"\n",
            word(&binding.python)?,
            word(&dir.join("host.py"))?
        );
        fs::create_dir_all(path.parent().unwrap())?;
        install(&host, script.as_bytes(), 0o700)?;
        if let Err(e) = install(&path, &serde_json::to_vec_pretty(&expected)?, 0o600) {
            let _ = fs::remove_file(&host);
            return Err(e);
        }
    } else {
        ensure!(
            path.symlink_metadata()?.is_file() && read::<Value>(&path)? == expected,
            "registration does not match this directory and extension"
        );
        fs::remove_file(&path)?;
        if host.try_exists()? {
            fs::remove_file(&host)?;
        }
    }
    Ok(json!({"registered":register,"browser":opts.browser,"manifest":path}))
}

pub fn run(cmd: Command, pool: &Path) -> Result<Value> {
    match cmd {
        Command::Prepare { profile, out } => prepare(&profile, &out, pool),
        Command::Register(opts) => link(opts, true),
        Command::Unregister(opts) => link(opts, false),
    }
}
