use crate::engine::{digest, read_limited};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

pub fn identifier(id: &str) -> Result<&str> {
    ensure!(
        !id.is_empty()
            && id.len() <= 96
            && !id.starts_with('-')
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')),
        "Use a name with letters, numbers, underscores or hyphens"
    );
    Ok(id)
}

/// The name of a computer in the SSH configuration. The engine checks that the
/// pool has it.
pub fn alias(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 255
        && !host.starts_with('-')
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// Replace a private file as a whole. A crash never leaves half of one. What it says
/// already needs no room on the disk.
pub fn keep(dir: &Path, name: &str, value: &impl Serialize) -> Result<()> {
    let value = serde_json::to_vec(value)?;
    if read_limited(&dir.join(name)).is_ok_and(|kept| kept == value) {
        return Ok(());
    }
    // Only a mounted disk can really be full.
    #[cfg(test)]
    ensure!(
        !dir.ancestors().take(2).any(|dir| dir.join("full").exists()),
        "No space left on device"
    );
    fs::create_dir_all(dir)?;
    let mut tmp = NamedTempFile::new_in(dir)?;
    tmp.write_all(&value)?;
    tmp.as_file().sync_all()?;
    tmp.persist(dir.join(name))?;
    Ok(())
}

pub fn names(ids: &[String], max: usize) -> Result<String> {
    ensure!(
        !ids.is_empty() && ids.len() <= max,
        "Choose between 1 and {max} workers"
    );
    for (i, name) in ids.iter().enumerate() {
        identifier(name)?;
        ensure!(!ids[..i].contains(name), "Repeated worker");
    }
    Ok(ids.join(","))
}

#[derive(Clone, Debug, Deserialize, Serialize, Default)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Access {
    pub trusted: bool,
    pub all_in: bool,
    pub auto_refresh: bool,
    #[serde(default)]
    pub monitor_compute: bool,
    #[serde(default)]
    pub monitor_offers: bool,
    #[serde(default)]
    pub redeem_free: bool,
    // Up to 0.1.18 a person had to choose which plans may start over early. Their other
    // choices still count.
    #[serde(default, rename = "rolling", skip_serializing)]
    pub _rolling: serde::de::IgnoredAny,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum GrantSource {
    Anthropic,
    OpenAi,
}

type GrantBindings = BTreeMap<GrantSource, String>;

pub const CHANGED: &str = "The pool changed. See what is different before you go on.";

fn read_grants<'de, D: serde::Deserializer<'de>>(d: D) -> Result<GrantBindings, D::Error> {
    let pins = GrantBindings::deserialize(d)?;
    if !pins.values().all(|pin| digest(pin)) {
        return Err(serde::de::Error::custom(
            "Invalid organization grant binding",
        ));
    }
    Ok(pins)
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Workspace {
    pub file: PathBuf,
    pub token: String,
    pub name: String,
    pub access: Access,
    /// Local consent for exactly one policy. An opened pool and the
    /// webview's settings payload cannot supply this value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maintenance: Option<String>,
    /// A reviewed local weekly meter. Generic access changes cannot enable it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grok_binding: Option<String>,
    /// Each digest binds one explicitly reviewed source, profile and pool.
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "read_grants"
    )]
    pub grant_bindings: GrantBindings,
    /// The pool that each of them was reviewed for, so that the window can say
    /// that the setup changed before anybody reads it again.
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "read_grants"
    )]
    pub grant_pools: GrantBindings,
    /// The app opened it by itself. That is no choice, so it may open another
    /// one the next time.
    #[serde(skip)]
    pub found: bool,
}

/// A pool goes by its folder, or by its file if that has a name of its own.
pub fn called(pool: &Path) -> String {
    let name = match pool.file_name() {
        Some(file) if file == "pool.json" => pool.parent().and_then(Path::file_name),
        _ => pool.file_stem(),
    };
    let name = name.and_then(|name| name.to_str());
    name.unwrap_or("Spool").into()
}

impl Workspace {
    pub fn open(path: &Path) -> Result<Self> {
        let file = Self::find(path)?;
        let name = called(&file);
        let token = Self::fingerprint(&file, &read_limited(&file)?);
        Ok(Self {
            file,
            name,
            token,
            access: Access::default(),
            maintenance: None,
            grok_binding: None,
            grant_bindings: GrantBindings::new(),
            grant_pools: GrantBindings::new(),
            found: false,
        })
    }

    fn find(path: &Path) -> Result<PathBuf> {
        path.canonicalize()
            .context("Could not open this pool. Choose its pool.json again.")
    }

    fn fingerprint(file: &Path, contents: &[u8]) -> String {
        let mut hash = Sha256::new();
        hash.update(file.as_os_str().as_encoded_bytes());
        hash.update([0]);
        hash.update(contents);
        format!("{:x}", hash.finalize())
    }

    /// The pool file, if it is still the one that was opened.
    pub fn contents(&self) -> Result<Vec<u8>> {
        let file = Self::find(&self.file)?;
        let contents = read_limited(&self.file)?;
        ensure!(
            file == self.file && Self::fingerprint(&file, &contents) == self.token,
            CHANGED
        );
        Ok(contents)
    }

    pub fn validate(&self, token: &str) -> Result<()> {
        ensure!(token == self.token, CHANGED);
        self.contents().map(drop)
    }

    pub fn trusted(&self) -> Result<()> {
        ensure!(
            self.access.trusted,
            "Review this pool in Settings before running its commands"
        );
        Ok(())
    }

    pub fn flags(&self, args: &mut Vec<&str>) {
        if self.access.all_in {
            args.push("--all-in");
        }
    }

    /// Who gave all-in lets the leader act, too.
    pub fn leads(&self, args: &mut Vec<&str>) {
        self.flags(args);
        if self.access.all_in {
            args.push("--act");
        }
    }

    pub fn configure(&mut self, access: Access) -> Result<()> {
        ensure!(
            access.trusted
                || (!access.auto_refresh
                    && !access.monitor_compute
                    && !access.monitor_offers
                    && !access.redeem_free
                    && !access.all_in),
            "Trust the pool before enabling workers or polling"
        );
        ensure!(
            !access.redeem_free || access.monitor_offers && access.all_in,
            "Free resets require offer monitoring and all-in access"
        );
        ensure!(
            !access.monitor_offers || cfg!(target_os = "macos"),
            "Use the browser reader for offers on this platform"
        );
        if !access.trusted || (self.access.all_in && !access.all_in) {
            self.maintenance = None;
        }
        if !access.trusted {
            self.grok_binding = None;
            self.grant_bindings.clear();
            self.grant_pools.clear();
        }
        self.access = access;
        Ok(())
    }

    /// What this person says about its access. That makes it their choice.
    pub fn answer(&mut self, access: Access) -> Result<()> {
        self.found = false;
        self.configure(access)
    }

    /// Take over what was allowed for this file. The upkeep is for one version of it.
    /// The regular checks of a usage page stay: each names the pool that it was reviewed
    /// for. If that is another one now, the engine reads nothing and the window says that
    /// the setup changed, instead of that nobody ever wanted them.
    pub fn inherit(&mut self, prior: Self) -> Result<()> {
        let same = prior.token == self.token;
        self.configure(prior.access)?;
        if self.access.trusted {
            self.maintenance = prior.maintenance.filter(|pin| same && digest(pin));
            self.grok_binding = prior.grok_binding.filter(|pin| digest(pin));
            self.grant_bindings = prior.grant_bindings;
            self.grant_pools = prior.grant_pools;
        }
        Ok(())
    }
}

// A draft only authorizes publication of the exact snapshot inspected by the
// engine. Both the native file choice and all three digests stay on this side.
pub struct Draft {
    pub path: PathBuf,
    pub identity: Value,
    pub token: String,
    pub preview: Value,
    pub handoff: Option<Handoff>,
}

pub struct Handoff {
    pub message: String,
    pub revision: u64,
    pub job: String,
    pub proof: String,
}

impl Draft {
    pub fn from(path: PathBuf, raw: &[u8], identity: Value, suggested: &str) -> Result<Self> {
        let mission: Value = serde_json::from_slice(raw)?;
        ensure!(
            read_limited(&path)? == raw,
            "Mission changed while inspecting it"
        );
        let input = identity["input_sha256"]
            .as_str()
            .context("Missing input fingerprint")?;
        // The input digest normalizes the root to 'source'. Two checkouts
        // with identical files may still be different choices in the picker.
        let mut hash = Sha256::new();
        hash.update(path.as_os_str().as_encoded_bytes());
        hash.update([0]);
        hash.update(serde_json::to_vec(&identity)?);
        let token = format!("{:x}", hash.finalize());
        let root = path
            .parent()
            .context("Missing mission directory")?
            .join(mission["root"].as_str().context("Missing mission root")?)
            .canonicalize()?;
        let guards = mission["guards"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let commands: Vec<_> = guards.iter().map(|guard| &guard["verify"]).collect();
        let preview = json!({
            "token":token, "inputHash":input, "root":root, "id":suggested, "file":path, "family":mission["family"],
            "goal":mission["goal"], "budget":mission["budget"], "attempts":mission["attempts"].as_u64().unwrap_or(1),
            "files":mission["files"], "writable":mission["writable"], "resources":mission["allow_resources"],
            "verify":mission["verify"], "guards":guards.len(), "guardCommands":commands,
            "verifyFiles":mission["verify_files"].as_array().map(Vec::as_slice).unwrap_or_default(),
            "poolHash":identity["pool_sha256"]
        });
        Ok(Self {
            path,
            identity,
            token,
            preview,
            handoff: None,
        })
    }
}
