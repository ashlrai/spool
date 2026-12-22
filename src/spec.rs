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

/// Where a path someone named really is. An error says which one is missing.
pub fn find(path: &Path) -> Result<PathBuf> {
    path.canonicalize()
        .with_context(|| format!("cannot find {}", path.display()))
}

pub fn read<T: DeserializeOwned>(path: &Path) -> Result<T> {
    serde_json::from_slice(&fs::read(path).with_context(|| format!("read {}", path.display()))?)
        .with_context(|| format!("parse {}", path.display()))
}

// Windows also recognizes reserved basenames with extensions or trailing
// spaces. Verbatim paths and ordinary applications must agree on each file.
pub(crate) fn windows_component(name: &str) -> bool {
    if name.is_empty()
        || name.ends_with([' ', '.'])
        || name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
        || name.chars().any(|c| c < ' ')
    {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap()
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "AUX" | "CON" | "NUL" | "PRN" | "CONIN$" | "CONOUT$"
    ) && !["COM", "LPT"].into_iter().any(|prefix| {
        stem.strip_prefix(prefix)
            .is_some_and(|suffix| suffix.chars().count() == 1 && "123456789¹²³".contains(suffix))
    })
}

pub(crate) fn source_path(name: &str) -> bool {
    #[cfg(windows)]
    if !name.split('/').all(windows_component) {
        return false;
    }
    Path::new(name)
        .components()
        .all(|c| matches!(c, Component::Normal(_)))
        && name
            .split('/')
            .all(|part| !matches!(part, "" | "." | "..") && !part.eq_ignore_ascii_case(".git"))
}

pub fn identifier(id: &str) -> Result<()> {
    #[cfg(windows)]
    ensure!(
        windows_component(id),
        "reserved or invalid Windows identifier"
    );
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

pub(crate) fn ssh_alias(host: &str) -> Result<()> {
    ensure!(
        !host.eq_ignore_ascii_case(crate::fleet::LOCAL),
        "'local' is reserved for the coordinator. Choose a different SSH alias for the peer"
    );
    ensure!(
        !host.starts_with('-')
            && !host.is_empty()
            && host
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)),
        "use an SSH config alias"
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
    #[schemars(extend("propertyNames" = {"pattern":"^[A-Za-z0-9_-]{1,96}$"}))]
    pub windows: Map<crate::quota::Window>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    #[serde(deserialize_with = "unique_map")]
    #[schemars(extend("propertyNames" = {"pattern":"^[A-Za-z0-9_-]{1,96}$"}))]
    pub collectors: Map<crate::meter::Collector>,
    #[serde(
        default,
        skip_serializing_if = "Map::is_empty",
        deserialize_with = "unique_map"
    )]
    #[schemars(extend("propertyNames" = {"pattern":"^[A-Za-z0-9_-]{1,96}$"}))]
    pub model_sources: Map<crate::models::Source>,
    #[serde(deserialize_with = "unique_map")]
    #[schemars(extend("minProperties" = 1))]
    #[schemars(extend("propertyNames" = {"pattern":"^[A-Za-z0-9_-]{1,96}$"}))]
    pub groups: Map<Group>,
    #[serde(deserialize_with = "unique_map")]
    #[schemars(extend("minProperties" = 1))]
    #[schemars(extend("propertyNames" = {"pattern":"^[A-Za-z0-9_-]{1,96}$"}))]
    pub resources: Map<Resource>,
    #[serde(deserialize_with = "unique_map")]
    #[schemars(extend("minProperties" = 1))]
    #[schemars(extend("propertyNames" = {"pattern":"^[A-Za-z0-9_-]{1,96}$"}))]
    pub actions: Map<Action>,
    #[schemars(regex(pattern = "^[A-Za-z0-9_-]{1,96}$"))]
    pub default: String,
    #[serde(default)]
    pub planner: Vec<String>,
    /// Put in front of every check and guard. {dir} is the fresh folder of that
    /// check, {seconds} its time limit. Only the pool can name it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1))]
    pub check_inside: Option<Vec<String>>,
    /// What cleaning may also take on a computer. The key is local or an SSH alias.
    // No job depends on it. So the fingerprint of a pool leaves it out, and the
    // jobs that wait stay valid when it changes.
    #[serde(default, skip_serializing, deserialize_with = "unique_map")]
    #[schemars(extend("propertyNames" = {"pattern":"^[A-Za-z0-9._][A-Za-z0-9._-]*$"}))]
    pub storage: Map<crate::storage::Cleaning>,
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
    /// An external execution environment asserted by a trusted readiness probe.
    #[schemars(with = "Option<crate::topology::Target>")]
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::topology::optional_target"
    )]
    pub target: Option<crate::topology::Target>,
    /// Optional channel in an operator-controlled, read-only model inventory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow: Option<crate::models::Track>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<String>,
    #[schemars(regex(pattern = "^[A-Za-z0-9_-]{1,96}$"))]
    pub group: String,
    #[schemars(length(min = 1))]
    pub command: Vec<String>,
    #[serde(default)]
    #[schemars(extend("items" = {"type":"string","pattern":"^[A-Za-z0-9_-]{1,96}$"}))]
    pub env: Vec<String>,
    #[schemars(range(min = 1))]
    pub units: u32,
    #[schemars(range(min = 1))]
    pub context_bytes: usize,
    #[serde(default)]
    #[schemars(regex(pattern = "^[A-Za-z0-9._][A-Za-z0-9._-]*$"))]
    #[schemars(extend("not" = {"type":"string","pattern":"^[Ll][Oo][Cc][Aa][Ll]$"}))]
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

    /// The computer it works on. None when that is a service in the cloud.
    pub fn computer(&self) -> Option<&str> {
        let host = self.host.as_deref().unwrap_or(crate::fleet::LOCAL);
        self.target.is_none().then_some(host)
    }
}

// Keep pre-probe pool revisions valid for policies and recovery.
pub(crate) fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(schemars::JsonSchema, Clone, Deserialize, Serialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Action {
    #[serde(default)]
    #[schemars(length(max = 16))]
    #[schemars(extend("uniqueItems" = true))]
    #[schemars(extend("items" = {"type":"string","pattern":"^[A-Za-z0-9_-]{1,96}$"}))]
    pub readers: Vec<String>,
    #[schemars(regex(pattern = "^[A-Za-z0-9_-]{1,96}$"))]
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
    #[schemars(regex(pattern = "^[0-9a-f]{64}$"))]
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
    #[schemars(regex(pattern = "^[A-Za-z0-9_-]{1,96}$"))]
    pub family: String,
    #[schemars(length(min = 1, max = 65536))]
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
    #[schemars(extend("propertyNames" = {"pattern":"^[A-Za-z0-9_-]{1,96}$"}))]
    #[schemars(extend("additionalProperties" = {"type":"string","minLength":1,"maxLength":448}))]
    pub verify_hints: Map<String>,
    /// On exit 1, require this exact stdout line to select a single fixed hint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 512))]
    pub verify_failure_line: Option<String>,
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
    /// What an earlier job on the same files cost, for agents to read. Never
    /// part of the mission, its hash or its evidence.
    #[serde(skip)]
    pub last_time: String,
    /// What the operator sent an earlier change back with. Kept out for the same
    /// reason, and because it is private.
    #[serde(skip)]
    pub(crate) revision: Option<crate::queue::revise::Revision>,
}

impl Mission {
    /// The goal, and what the operator says of an earlier change to it.
    pub(crate) fn asked(&self, patch: bool) -> std::borrow::Cow<'_, str> {
        match &self.revision {
            Some(revision) => (self.goal.clone() + &revision.told(patch)).into(),
            None => (&self.goal).into(),
        }
    }
}

fn once() -> u8 {
    1
}

pub(crate) fn command_ok(cmd: &[String]) -> bool {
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
        ensure!(
            self.check_inside.as_deref().is_none_or(command_ok),
            "invalid check_inside command"
        );
        for (host, cleaning) in &self.storage {
            ensure!(
                host == crate::fleet::LOCAL
                    || self
                        .resources
                        .values()
                        .any(|r| r.host.as_ref() == Some(host)),
                "storage names {host}, but no worker is there"
            );
            ensure!(
                cleaning.valid(),
                "a cache folder for {host} has to start with / or ~/ and name a folder below it"
            );
        }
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
            if let Some(target) = &r.target {
                target.validate(r, &self.groups[&r.group])?;
            }
            for key in &r.env {
                identifier(key)?;
            }
            if let Some(host) = &r.host {
                // OpenSSH joins remote argv with spaces. Only fixed shell-safe words can cross.
                ssh_alias(host)?;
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
        crate::models::validate(self)?;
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
                && self.goal.chars().count() <= 65536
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
        if let Some(line) = &self.verify_failure_line {
            ensure!(
                self.verify_hints.len() == 1
                    && !line.trim().is_empty()
                    && line.chars().count() <= 512
                    && !line.chars().any(char::is_control),
                "verify_failure_line requires a single hint and a printable line of 1–512 characters"
            );
        }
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
                source_path(name) && names.insert(name.to_lowercase()),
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
        ensure!(source_path(name), "invalid relative source path");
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
    /// Spool ends the call then. A worker that stops earlier can still say how
    /// it went.
    #[schemars(range(min = 1, max = 3600000))]
    pub timeout_ms: u64,
}

impl<'a> Request<'a> {
    pub fn new(
        m: &'a Mission,
        goal: &'a str,
        files: &'a Map<String>,
        role: &'a str,
        briefs: &'a [String],
        feedback: &'a str,
    ) -> Self {
        Self {
            version: 1,
            role,
            goal,
            files,
            writable: if role == "writer" { &m.writable } else { &[] },
            briefs,
            feedback,
            timeout_ms: m.timeout_ms,
        }
    }
}

/// The minimum wire sizes depend only on the snapshot. Calculate them once
/// per placement. A real handoff still checks the full request with feedback.
#[derive(Clone, Copy)]
pub(crate) struct InputSizes {
    pub reader: usize,
    pub writer: usize,
}

impl InputSizes {
    pub fn minimum(m: &Mission, files: &Map<String>) -> Result<Self> {
        let goal = m.asked(false);
        let size = |role| {
            serde_json::to_vec(&Request::new(m, &goal, files, role, &[], ""))
                .map(|encoded| encoded.len())
        };
        Ok(Self {
            reader: size("reader")?,
            writer: size("writer")?,
        })
    }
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

#[cfg(test)]
mod path_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn consistent_snapshot_and_export_paths() {
        for path in [
            "",
            "/root",
            "./name",
            "x//y",
            "x/",
            "a/../b",
            "a/./b",
            "a/.GIT/data",
        ] {
            assert!(!source_path(path), "{path}");
        }
        assert!(source_path("a directory/日本語.rs"));
    }

    #[test]
    fn odd_names_stay_inside_their_folder() {
        let names = ["src/a b/日本語.rs", ".github/x", "a.b-c_d"].map(String::from);
        crate::odd::each(names.to_vec(), |raw| {
            let name = String::from_utf8_lossy(raw);
            let long = name.repeat(1 + 5000 / (1 + name.len()));
            let short = compact(long.clone());
            assert!(short.len() <= 4096 && long.starts_with(&short));
            if ssh_alias(&name).is_ok() {
                assert!(!name.starts_with('-') && !name.contains([' ', '/', '\n', '$', '\'']));
            }
            if !source_path(&name) {
                assert!(identifier(&name).is_err());
                return false;
            }
            assert!(!name.starts_with('/') && !name.ends_with('/'));
            let odd = |part: &str| ["", ".", "..", ".git"].contains(&part);
            assert!(!name.to_ascii_lowercase().split('/').any(odd));
            true
        });
    }

    #[test]
    fn odd_pools_are_refused_or_can_be_used() {
        let pool = json!({
            "version":1,"default":"solo","planner":["plan"],"check_inside":["box","{dir}"],
            "windows":{
                "week":{"kind":"periodic","limit":9,"seconds":604_800,"anchor":3},
                "month":{"kind":"monthly","limit":9},
                "roll":{"kind":"rolling","limit":9,"seconds":18_000},
                "seen":{"kind":"observed","limit":9,"max_age_seconds":600},
                "gift":{"kind":"expires","limit":9,"expires_at":2_000_000_000}
            },
            "collectors":{"meter":{"command":["read"],"windows":["seen"]}},
            "groups":{
                "here":{"slots":2,"limit":90,"billing":"local","windows":["week","month"]},
                "far":{"slots":1,"limit":9,"billing":"credit","windows":["roll","gift"],
                    "expires_at":2_000_000_000}
            },
            "resources":{
                "near":{"group":"here","command":["work","--model","a"],"env":["HOME"],
                    "units":1,"context_bytes":4096,"probe":true},
                "away":{"group":"far","command":["work"],"host":"peer","units":2,
                    "context_bytes":4096,"capabilities":["gpu"]}
            },
            "actions":{
                "solo":{"writer":"near"},
                "pair":{"readers":["near"],"writer":"away","max_attempts":2}
            }
        });
        crate::odd::each(vec![pool.to_string()], |raw| {
            let Ok(pool) = serde_json::from_slice::<Pool>(raw) else {
                return false;
            };
            if pool.validate().is_err() {
                return false;
            }
            let saved = serde_json::to_vec(&pool).unwrap();
            let again: Pool = serde_json::from_slice(&saved).unwrap();
            assert_eq!(hash(&again).unwrap(), digest(&saved));
            // Every limit and time in it goes into a sum.
            let at = 1_700_000_000;
            let mut ledger = crate::store::Ledger::default();
            for action in pool.actions.values() {
                let keys: Vec<_> = action
                    .readers
                    .iter()
                    .chain([&action.writer])
                    .cloned()
                    .collect();
                assert!(action.units(&pool) >= keys.len() as u64);
                for _ in 0..2 {
                    let _ = ledger.stage_at(&pool, &keys, at);
                }
                ledger.pause_group(&pool, &action.writer, at);
                ledger.usage.priority(&pool, &action.writer, at);
            }
            ledger.balances(&pool, at + 1_000_000);
            true
        });
    }

    #[test]
    fn odd_missions_are_refused_or_name_files_that_are_there() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("src/a b")).unwrap();
        for name in ["src/a b/c.rs", "src/d.rs", "check"] {
            fs::write(dir.path().join(name), "text").unwrap();
        }
        let base = dir.path().canonicalize().unwrap();
        let mission = json!({
            "version":1,"family":"fix","goal":"Fix it.","root":"src",
            "files":["a b/c.rs","d.rs"],"writable":["d.rs"],
            "verify":["test","-f","d.rs"],"verify_files":["check"],
            "guards":[{"verify":["true"],"timeout_ms":1000}],
            "verify_hints":{"near":"Look closer."},"verify_failure_line":"no",
            "budget":2,"timeout_ms":1000,"attempts":2,"requires":["gpu"],"allow_resources":["near"]
        });
        crate::odd::each(vec![mission.to_string()], move |raw| {
            let _keep = &dir;
            let Ok(mission) = serde_json::from_slice::<Mission>(raw) else {
                return false;
            };
            let Ok(files) = mission.snapshot(&base) else {
                return false;
            };
            assert!(mission.writable.iter().all(|name| files.contains_key(name)));
            assert!(
                files
                    .iter()
                    .all(|(name, text)| source_path(name) && text == "text")
            );
            let _ = mission.verifier(&base);
            InputSizes::minimum(&mission, &files).unwrap();
            true
        });
    }

    #[test]
    fn no_windows_devices_streams_or_ambiguous_names() {
        for name in [
            "aux",
            "CON.txt",
            "NuL .file",
            "COM1",
            "lpt¹.txt",
            "PRN",
            "COM3.",
            "CONOUT$",
            "file:alt",
            "a\\..\\b",
            "name ",
            "name.",
            "quote\"",
            "a\tb",
        ] {
            assert!(!windows_component(name), "{name}");
        }
        for name in [".gitignore", "COM10.rs", "side-by-side", "nulled", "z ü.rs"] {
            assert!(windows_component(name), "{name}");
        }
    }
}
