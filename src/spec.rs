use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Component, Path, PathBuf},
};

pub type Map<T> = BTreeMap<String, T>;
pub const MAX: usize = 2 * 1024 * 1024;

pub fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn hash<T: Serialize>(data: &T) -> Result<String> {
    Ok(digest(&serde_json::to_vec(data)?))
}

pub fn read<T: DeserializeOwned>(path: &Path) -> Result<T> {
    serde_json::from_slice(&fs::read(path).with_context(|| format!("read {}", path.display()))?)
        .with_context(|| format!("parse {}", path.display()))
}

pub fn identifier(id: &str) -> Result<()> {
    ensure!(
        !id.is_empty()
            && id.len() <= 96
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
        "expected an identifier of 1–96 letters, digits, underscores or hyphens"
    );
    Ok(())
}

#[derive(schemars::JsonSchema, Clone, Deserialize, Serialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Pool {
    #[schemars(range(min = 1, max = 1))]
    pub version: u8,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    #[serde(deserialize_with = "unique_map")]
    pub windows: Map<crate::quota::Window>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    #[serde(deserialize_with = "unique_map")]
    pub collectors: Map<crate::meter::Collector>,
    #[serde(deserialize_with = "unique_map")]
    pub groups: Map<Group>,
    #[serde(deserialize_with = "unique_map")]
    pub resources: Map<Resource>,
    #[serde(deserialize_with = "unique_map")]
    pub actions: Map<Action>,
    pub default: String,
    #[serde(default)]
    pub planner: Vec<String>,
}

#[derive(schemars::JsonSchema, Clone, Deserialize, Serialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Group {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<String>,
    #[schemars(range(min = 1))]
    pub slots: u32,
    pub limit: u64,
    #[schemars(regex(pattern = "^(local|credit|api|subscription)$"))]
    pub billing: String,
    #[serde(default)]
    pub expires_at: Option<u64>,
}

#[derive(schemars::JsonSchema, Clone, Deserialize, Serialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Resource {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<String>,
    pub group: String,
    #[schemars(length(min = 1))]
    pub command: Vec<String>,
    #[serde(default)]
    pub env: Vec<String>,
    #[schemars(range(min = 1))]
    pub units: u32,
    #[schemars(range(min = 1))]
    pub context_bytes: usize,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub disabled: bool,
    /// The operator guarantees that appending --probe is a read-only check.
    #[serde(default, skip_serializing_if = "is_false")]
    pub probe: bool,
}

impl Resource {
    // Count the serialized request, including JSON escaping and feedback.
    // A local adapter rejection after reservation would be ambiguous.
    pub fn input_limit(&self) -> usize {
        self.context_bytes.min(MAX)
    }
}

// Keep pre-probe pool revisions valid for policies and recovery.
fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(schemars::JsonSchema, Clone, Deserialize, Serialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Action {
    #[serde(default)]
    #[schemars(length(max = 16))]
    #[schemars(extend("uniqueItems" = true))]
    pub readers: Vec<String>,
    pub writer: String,
    /// Optional ceiling, always further limited by the mission and its budget.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 8))]
    pub max_attempts: Option<u8>,
}

#[derive(schemars::JsonSchema, Clone, Deserialize, Serialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    #[schemars(range(min = 1, max = 1))]
    pub version: u8,
    pub pool_sha256: String,
    #[serde(deserialize_with = "unique_map")]
    pub routes: Map<String>,
}

/// A passing check that each subsequent edit must preserve.
#[derive(schemars::JsonSchema, Clone, Deserialize, Serialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Guard {
    #[schemars(length(min = 1))]
    pub verify: Vec<String>,
    #[schemars(range(min = 1, max = 3600000))]
    pub timeout_ms: u64,
}

#[derive(schemars::JsonSchema, Clone, Deserialize, Serialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Mission {
    #[schemars(range(min = 1, max = 1))]
    pub version: u8,
    pub family: String,
    pub goal: String,
    pub root: PathBuf,
    #[schemars(length(min = 1, max = 512))]
    #[schemars(extend("uniqueItems" = true))]
    pub files: Vec<String>,
    #[schemars(length(min = 1))]
    pub writable: Vec<String>,
    #[schemars(length(min = 1))]
    pub verify: Vec<String>,
    #[serde(default)]
    pub verify_files: Vec<PathBuf>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 32))]
    pub guards: Vec<Guard>,
    /// Only these operator-approved explanations may leave the verifier.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    #[serde(deserialize_with = "unique_map")]
    #[schemars(extend("maxProperties" = 32))]
    pub verify_hints: Map<String>,
    #[schemars(range(min = 1))]
    pub budget: u32,
    #[schemars(range(min = 1, max = 3600000))]
    pub timeout_ms: u64,
    #[serde(default = "once")]
    #[schemars(range(min = 1, max = 8))]
    pub attempts: u8,
    #[serde(default)]
    pub requires: Vec<String>,
    #[serde(default)]
    pub allow_resources: Vec<String>,
}
fn once() -> u8 {
    1
}

fn command_ok(cmd: &[String]) -> bool {
    cmd.first().is_some_and(|s| !s.trim().is_empty()) && cmd.iter().all(|s| !s.contains('\0'))
}

impl Action {
    /// A successor can require the original reviews in the original order,
    /// or none. Dispatch must still check for this attempt's complete replies.
    pub(crate) fn accepts_reviews_from(&self, initial: &Action) -> bool {
        self.readers.is_empty() || self.readers == initial.readers
    }

    pub fn attempts(&self, mission: &Mission) -> u8 {
        self.max_attempts
            .unwrap_or(mission.attempts)
            .min(mission.attempts)
    }

    pub fn units(&self, pool: &Pool) -> u64 {
        self.readers
            .iter()
            .chain([&self.writer])
            .map(|k| u64::from(pool.resources[k].units))
            .sum()
    }

    /// Upper bound before shared capacity, health, or an early success.
    pub fn funded_attempts(&self, pool: &Pool, mission: &Mission) -> u64 {
        u64::from(self.attempts(mission)).min(u64::from(mission.budget) / self.units(pool))
    }
}

impl Pool {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.version == 1 && self.actions.contains_key(&self.default),
            "expected pool v1 with a default action"
        );
        ensure!(
            self.planner.is_empty() || command_ok(&self.planner),
            "invalid planner command"
        );
        for (name, g) in &self.groups {
            identifier(name)?;
            ensure!(
                g.slots > 0
                    && matches!(
                        g.billing.as_str(),
                        "local" | "subscription" | "credit" | "api"
                    ),
                "invalid slots or billing for group {name}"
            );
        }
        for (name, r) in &self.resources {
            identifier(name)?;
            ensure!(
                self.groups.contains_key(&r.group)
                    && r.units > 0
                    && r.context_bytes > 0
                    && command_ok(&r.command),
                "invalid resource {name}"
            );
            for key in &r.env {
                identifier(key)?;
            }
            if let Some(host) = &r.host {
                // OpenSSH joins remote argv with spaces. Only fixed shell-safe words can cross.
                ensure!(
                    !host.starts_with('-')
                        && !host.is_empty()
                        && host
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)),
                    "use an SSH config alias"
                );
                ensure!(
                    r.env.is_empty()
                        && r.command.iter().all(|s| !s.is_empty()
                            && s.bytes()
                                .all(|c| c.is_ascii_alphanumeric() || b"._/-:=+".contains(&c))),
                    "remote commands need simple words and host-local environment"
                );
            }
        }
        crate::quota::validate(self)?;
        crate::meter::validate(self)?;
        for (id, a) in &self.actions {
            ensure!(
                a.max_attempts.is_none_or(|n| (1..=8).contains(&n)),
                "invalid attempt ceiling for {id}"
            );
            identifier(id)?;
            ensure!(
                a.readers.len() <= 16
                    && a.readers.iter().collect::<BTreeSet<_>>().len() == a.readers.len(),
                "invalid readers for {id}"
            );
            for key in a.readers.iter().chain([&a.writer]) {
                ensure!(self.resources.contains_key(key), "unknown resource {key}");
            }
        }
        Ok(())
    }
}

impl Mission {
    pub fn verifier(&self, base: &Path) -> Result<Map<String>> {
        let mut inputs = Map::new();
        for name in &self.verify_files {
            let path = base.join(name).canonicalize()?;
            let key = path
                .to_str()
                .context("verifier needs UTF-8 paths")?
                .to_owned();
            ensure!(
                path.is_file() && fs::metadata(&path)?.len() <= MAX as u64,
                "invalid verifier input"
            );
            inputs.insert(key, digest(&fs::read(&path)?));
        }
        Ok(inputs)
    }

    pub fn snapshot(&self, base: &Path) -> Result<Map<String>> {
        ensure!(
            self.version == 1
                && !self.goal.trim().is_empty()
                && self.goal.len() <= 65536
                && command_ok(&self.verify),
            "expected mission v1 with a goal and verifier command"
        );
        identifier(&self.family)?;
        ensure!(
            self.guards.len() <= 32
                && self
                    .guards
                    .iter()
                    .all(|g| command_ok(&g.verify) && (1..=3_600_000).contains(&g.timeout_ms)),
            "invalid regression guards"
        );
        ensure!(self.verify_hints.len() <= 32, "too many verifier hints");
        for (id, hint) in &self.verify_hints {
            identifier(id)?;
            ensure!(
                !hint.trim().is_empty() && hint.len() <= 448 && !hint.chars().any(char::is_control),
                "invalid verifier hint"
            );
        }
        ensure!(
            (1..=8).contains(&self.attempts)
                && (1..=3_600_000).contains(&self.timeout_ms)
                && self.budget > 0,
            "invalid attempts, timeout or budget"
        );
        ensure!(
            !self.writable.is_empty()
                && self.writable.iter().all(|p| self.files.contains(p))
                && self.files.len() <= 512,
            "writable must select at least one input file"
        );
        let root = base.join(&self.root).canonicalize()?;
        let mut files = Map::new();
        let mut bytes = 0;
        let mut names = BTreeSet::new();
        for name in &self.files {
            let rel = Path::new(name);
            ensure!(
                !name.is_empty()
                    && rel.components().all(|c| matches!(c, Component::Normal(_)))
                    && name
                        .split('/')
                        .all(|n| !n.is_empty() && n != "." && !n.eq_ignore_ascii_case(".git"))
                    && names.insert(name.to_lowercase()),
                "invalid or duplicate input path {name}"
            );
            let path = root.join(rel);
            ensure!(
                path.canonicalize()? == path && path.is_file(),
                "input must be a regular file without symlinks"
            );
            bytes += fs::metadata(&path)?.len();
            ensure!(bytes <= MAX as u64, "mission exceeds 2 MiB");
            files.insert(name.clone(), fs::read_to_string(&path)?);
        }
        Ok(files)
    }
}

#[derive(schemars::JsonSchema, Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub brief: String,
    #[serde(deserialize_with = "unique_map")]
    pub edits: Map<String>,
    #[serde(default)]
    pub tokens: Option<u64>,
}

pub fn compact(mut brief: String) -> String {
    let mut end = brief.len().min(4096);
    while !brief.is_char_boundary(end) {
        end -= 1;
    }
    brief.truncate(end);
    brief
}

pub fn materialize(dir: &Path, files: &Map<String>) -> Result<()> {
    for (name, body) in files {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        // Never overwrite a local path, including a case-insensitive alias.
        use std::io::Write;
        fs::File::create_new(path)?.write_all(body.as_bytes())?;
    }
    Ok(())
}

#[derive(schemars::JsonSchema, Serialize)]
pub struct Request<'a> {
    #[schemars(range(min = 1, max = 1))]
    pub version: u8,
    #[schemars(regex(pattern = "^(reader|writer)$"))]
    pub role: &'a str,
    pub goal: &'a str,
    pub files: &'a Map<String>,
    pub writable: &'a [String],
    pub briefs: &'a [String],
    pub feedback: &'a str,
}

// Keep duplicate labels from silently replacing stricter limits or source bindings.
pub fn unique_map<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> std::result::Result<Map<T>, D::Error> {
    struct Unique<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Unique<T> {
        type Value = Map<T>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a map with distinct keys")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut access: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            let mut values = Map::new();
            while let Some((key, value)) = access.next_entry()? {
                if values.insert(key, value).is_some() {
                    return Err(serde::de::Error::custom("duplicate key"));
                }
            }
            Ok(values)
        }
    }
    d.deserialize_map(Unique(std::marker::PhantomData))
}
