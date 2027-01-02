use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::OnceLock,
};

mod names;
pub(crate) mod written;
use names::no_parent;
pub(crate) use names::{source_path, windows_component};

pub type Map<T> = BTreeMap<String, T>;
pub const MAX: usize = 2 * 1024 * 1024;

pub fn digest(bytes: &[u8]) -> String {
    crate::io_counts::hashed(bytes.len());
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
    let bytes = fs::read(path).with_context(|| format!("read {}", path.display()))?;
    crate::io_counts::read(bytes.len());
    parse(path, &bytes)
}

/// `path` is only for the error.
pub(crate) fn parse<T: DeserializeOwned>(path: &Path, bytes: &[u8]) -> Result<T> {
    unmarked(bytes)
        .and_then(|bytes| serde_json::from_slice(bytes).map_err(foreign))
        .with_context(|| format!("parse {}", path.display()))
}

/// What a person wrote. Windows PowerShell begins a file with a mark that says how its letters are
/// written. It is no part of what the file says.
pub(crate) fn unmarked(bytes: &[u8]) -> Result<&[u8]> {
    ensure!(
        ![[0xff, 0xfe], [0xfe, 0xff]]
            .iter()
            .any(|mark| bytes.starts_with(mark)),
        "it is UTF-16. Save it as UTF-8"
    );
    Ok(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes))
}

/// A word that this Spool does not know is misspelled, or from a newer one. The
/// app makes a button of the command.
fn foreign(error: serde_json::Error) -> anyhow::Error {
    let said = error.to_string();
    let word = ["unknown field `", "unknown variant `"]
        .iter()
        .find_map(|start| said.strip_prefix(start)?.split('`').next());
    match word {
        Some(word) => anyhow::anyhow!(
            "Spool {} does not know `{word}` in line {}. Check the spelling, or bring a newer \
             Spool with `spool upkeep self update`",
            env!("CARGO_PKG_VERSION"),
            error.line()
        ),
        None => error.into(),
    }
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

/// The same for one of many names. An error says which one, and what it is a name of.
pub(crate) fn named(what: impl std::fmt::Display, id: &str) -> Result<()> {
    identifier(id).with_context(|| format!("{what} {id:?}"))
}

/// The same for a variable. Somebody can write its value there too, and no message repeats that.
pub(crate) fn variable(of: impl std::fmt::Display, name: &str) -> Result<()> {
    if let Some((name, _)) = name.split_once('=') {
        bail!("env of {of}: only the name {name:?} belongs there, without its value");
    }
    named(format_args!("env of {of}:"), name)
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
    #[serde(rename = "model_sources", default, skip_serializing)]
    #[serde(deserialize_with = "gone")]
    #[schemars(skip)]
    pub _model_sources: (),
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
    /// Other computers that may run checks of your projects, by their SSH alias.
    // No job depends on it either.
    #[serde(default, skip_serializing)]
    #[schemars(extend("items" = {"type":"string","pattern":"^[A-Za-z0-9._][A-Za-z0-9._-]*$"}))]
    pub checks: Vec<String>,
    /// Agents with a computer of their own, by their name in one word.
    // Spool starts none of them, so the fingerprint leaves them out too.
    #[serde(default, skip_serializing, deserialize_with = "unique_map")]
    #[schemars(extend("propertyNames" = {"pattern":"^[A-Za-z0-9_-]{1,96}$"}))]
    pub teammates: Map<crate::teammates::Teammate>,
}

/// The largest number that older pools can hold stands for no limit.
pub(crate) fn unlimited() -> u64 {
    u32::MAX.into()
}

/// What is left of a limit in units, or none where nobody set one.
pub(crate) fn left_of_limit(units: u64) -> Option<u64> {
    Some(units).filter(|n| *n <= unlimited() / 2)
}

#[derive(schemars::JsonSchema, Clone, Deserialize, Serialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Group {
    /// What people call this account, in place of the name Spool would give it.
    // No job depends on it, so the fingerprint of a pool leaves it out.
    #[serde(default, skip_serializing)]
    #[schemars(length(min = 1, max = 60))]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<String>,
    #[schemars(range(min = 1))]
    pub slots: u32,
    /// How many units it may spend in all. Left out, only the provider sets a limit.
    // Always part of the fingerprint, so jobs that wait stay valid when a pool leaves
    // out what it had as the largest number.
    #[serde(default = "unlimited")]
    pub limit: u64,
    #[schemars(regex(pattern = "^(local|credit|api|subscription)$"))]
    pub billing: String,
    #[serde(default)]
    pub expires_at: Option<u64>,
    /// Models of your own take a job when no plan can. With false they get jobs
    /// like a plan, which suits a computer with GPUs to spare.
    // It decides only who is next. So the fingerprint of a pool leaves it out, and
    // the jobs that wait stay valid when it changes.
    #[serde(default, skip_serializing)]
    pub spare: Option<bool>,
    /// Its maker keeps what goes there and may train on it. So it only gets jobs whose
    /// mission says `public`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub shared: bool,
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
    #[serde(rename = "follow", default, skip_serializing)]
    #[serde(deserialize_with = "gone")]
    #[schemars(skip)]
    pub _follow: (),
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
    /// Apps this worker may use. An absolute path is an installed app, a relative
    /// one is built in the agent's own copy of the project.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 32))]
    #[schemars(extend("items" = {"type":"string","maxLength":1024,"pattern":"[^/]\\.app$"}))]
    pub apps: Vec<String>,
    /// The operator guarantees that appending --probe is a read-only check.
    #[serde(default, skip_serializing_if = "is_false")]
    pub probe: bool,
    /// The model somebody chose for one call. The pool itself never changes with it.
    #[serde(skip)]
    pub pick: Option<crate::models::pick::Pick>,
}

impl Resource {
    // Count the serialized request, including JSON escaping and feedback.
    // A local adapter rejection after reservation would be ambiguous.
    pub fn input_limit(&self) -> usize {
        self.context_bytes.min(MAX)
    }

    /// Whether it gets a copy of the project and opens the files of a job there itself.
    pub fn opens_files(&self) -> bool {
        self.tool().is_some() && self.own().iter().any(|a| a == "--project")
    }

    /// How large a request may be in which the files hold this much. Whoever opens them
    /// itself is only told their names.
    pub fn room(&self, text: usize) -> usize {
        let more = if self.opens_files() { text } else { 0 };
        self.input_limit().saturating_add(more).min(MAX)
    }

    /// The computer it works on. None when that is a service in the cloud, or one
    /// that only an `ssh` in its command names.
    pub fn computer(&self) -> Option<&str> {
        let host = self.host.as_deref().unwrap_or(crate::fleet::LOCAL);
        let program = self.command.first().map(Path::new);
        let ssh = program
            .and_then(Path::file_stem)
            .is_some_and(|name| name == "ssh");
        (self.target.is_none() && !ssh).then_some(host)
    }

    /// The worker's own part of its command. All after `--` belongs to another program.
    pub fn own(&self) -> &[String] {
        self.command.split(|a| a == "--").next().unwrap_or_default()
    }

    /// What follows a part of its own command, such as the model it names.
    pub fn argument(&self, after: impl Fn(&str) -> bool) -> Option<&str> {
        let at = self.own().iter().position(|a| after(a))?;
        self.own().get(at + 1).map(String::as_str)
    }

    /// What Spool's own worker runs. Another program's arguments are private, even if
    /// its name ends alike.
    pub fn tool(&self) -> Option<&str> {
        self.argument(|a| a.rsplit(['/', '\\']).next() == Some("worker.py"))
    }

    /// Started as its own settings have it, so nobody here sees who pays for it.
    pub(crate) fn own_settings(&self) -> bool {
        matches!(self.tool(), Some("acp" | "command"))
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
    #[serde(default = "ten_minutes")]
    #[schemars(range(min = 1, max = 3600000))]
    pub timeout_ms: u64,
    #[serde(default = "once")]
    #[schemars(range(min = 1, max = 8))]
    pub attempts: u8,
    #[serde(default)]
    pub requires: Vec<String>,
    #[serde(default)]
    pub allow_resources: Vec<String>,
    /// Everybody can read this repository on GitHub, so an account that is `shared` may
    /// see its files too.
    #[serde(default, skip_serializing_if = "is_false")]
    pub public: bool,
    /// What an earlier job on the same files cost, for agents to read. Never
    /// part of the mission, its hash or its evidence.
    #[serde(skip)]
    pub last_time: String,
    /// Milliseconds a call of each worker may take, see `outcomes`.
    #[serde(skip)]
    pub limits: Map<u64>,
    /// The job that it is a smaller piece of. What counts is the result of that one.
    #[serde(skip)]
    pub(crate) piece_of: Option<String>,
    /// The files that it began with, if those have changes of other jobs that are not in the
    /// project yet.
    #[serde(skip)]
    pub(crate) began: Option<Map<String>>,
    /// Files of the whole that the smaller jobs before this last one took away.
    #[serde(skip)]
    pub(crate) gone: Vec<String>,
    /// What the operator sent an earlier change back with. Kept out for the same
    /// reason, and because it is private.
    #[serde(skip)]
    pub(crate) revision: Option<crate::queue::revise::Revision>,
    /// Where GitHub is asked whether `public` is still true.
    #[serde(skip)]
    pub(crate) source: Source,
    /// Those of its files that can be started, as they were when the files were read. A
    /// check may start them. No part of the hash, so a job keeps its identity.
    #[serde(skip)]
    pub(crate) programs: OnceLock<BTreeSet<String>>,
}

/// The repository of a public mission, and what GitHub last said about it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Source {
    /// The folder of the project, and the address of its repository.
    pub(crate) at: Option<(PathBuf, String)>,
    /// Asked once, right before an account that is shared may get the job.
    open: OnceLock<bool>,
}

impl Source {
    pub(crate) fn of(dir: &Path) -> Self {
        let at = crate::contribute::origin(dir).map(|origin| (dir.into(), origin));
        let open = OnceLock::new();
        Self { at, open }
    }

    /// Whether GitHub says that everybody can read it. No answer means no.
    pub(crate) fn public(&self) -> bool {
        *self.open.get_or_init(|| self.visible() == Some(true))
    }

    /// The same, with None for no answer. One that is on no server is not public.
    pub(crate) fn visible(&self) -> Option<bool> {
        let Some((dir, origin)) = &self.at else {
            return Some(false);
        };
        crate::contribute::public(dir, origin)
    }

    pub(crate) fn closed(&self) -> bool {
        self.open.get() == Some(&false)
    }

    /// GitHub said so already.
    pub(crate) fn close(&self) {
        let _ = self.open.set(false);
    }
}

impl Mission {
    pub(crate) fn background_answer(&self) -> bool {
        matches!(self.family.as_str(), "review" | "changelog" | "news")
    }

    /// Its word alone does not open files to an account that is shared.
    pub(crate) fn check_public(&self, base: &Path) -> Result<()> {
        if self.public {
            ensure!(
                Source::of(&base.join(&self.root)).public(),
                "GitHub does not say that this repository is public. Leave `public` out of the mission"
            );
            let _ = self.source.open.set(true);
        }
        Ok(())
    }

    /// Whether an account that is shared may see it. What the operator said of an earlier
    /// change is not public, even if the files are.
    pub(crate) fn shareable(&self) -> bool {
        self.public && self.revision.is_none() && !self.source.closed()
    }

    /// The same, but with an answer from GitHub that is not older than this run.
    pub(crate) fn shareable_now(&self) -> bool {
        self.shareable() && self.source.public()
    }

    /// The goal, and what the operator says of an earlier change to it.
    pub(crate) fn asked(&self, patch: bool) -> std::borrow::Cow<'_, str> {
        match &self.revision {
            Some(revision) => (self.goal.clone() + &revision.told(patch)).into(),
            None => (&self.goal).into(),
        }
    }

    /// Whether this worker may write or review it.
    pub(crate) fn permits(&self, id: &str, r: &Resource) -> bool {
        (self.allow_resources.is_empty() || self.allow_resources.iter().any(|x| x == id))
            && self
                .requires
                .iter()
                .all(|need| r.capabilities.contains(need))
    }
}

pub(crate) fn ten_minutes() -> u64 {
    600_000
}

fn once() -> u8 {
    1
}

pub(crate) fn command_ok(cmd: &[String]) -> bool {
    cmd.first().is_some_and(|s| !s.trim().is_empty()) && cmd.iter().all(|s| !s.contains('\0'))
}

fn one_line(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.chars().count() <= max && !s.chars().any(char::is_control)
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
    /// As a file for people, without a number that no person has set.
    pub(crate) fn file(&self) -> Result<serde_json::Value> {
        let mut file = serde_json::to_value(self)?;
        for (id, group) in &self.groups {
            if group.limit == unlimited() {
                file["groups"][id]
                    .as_object_mut()
                    .map(|g| g.remove("limit"));
            }
        }
        Ok(file)
    }

    /// Whether the models of this group are one's own and there for what the
    /// plans leave, if there are any plans. To look for one takes a while with
    /// many accounts, so ask that once.
    pub fn stands_in(&self, group: &str) -> bool {
        let own = |g: &Group| g.billing == "local" && g.spare != Some(false);
        self.groups.get(group).is_some_and(own)
    }

    pub fn plans(&self) -> bool {
        crate::io_counts::walked(self.groups.len());
        let plan = |g: &Group| matches!(&*g.billing, "subscription" | "credit");
        self.groups.values().any(plan)
    }

    /// Whether this worker waits for another spare model on its computer. One that
    /// has other things to do runs one model at a time.
    pub fn waits(&self, key: &str, busy: &Map<u32>) -> bool {
        let own = &self.resources[key];
        let there = |host| self.stands_in(&own.group) && self.at_work(busy).contains(host);
        own.computer().is_some_and(there)
    }

    /// The computers where a spare model works.
    pub fn at_work(&self, busy: &Map<u32>) -> BTreeSet<&str> {
        crate::io_counts::walked(self.resources.len());
        let works = |r: &&Resource| busy.contains_key(&r.group) && self.stands_in(&r.group);
        let working = self.resources.values().filter(works);
        let hosts: BTreeSet<_> = working.filter_map(Resource::computer).collect();
        match hosts.is_empty() || self.plans() {
            true => hosts,
            false => BTreeSet::new(),
        }
    }

    /// Every limit that a call of this worker counts on: those of its account, its
    /// own, and the one of a model that was picked for the call.
    pub fn limits<'a>(&'a self, r: &'a Resource) -> impl Iterator<Item = &'a String> {
        let picked = r.pick.iter().flat_map(|pick| &pick.window);
        let account = &self.groups[&r.group].windows;
        account.iter().chain(&r.windows).chain(picked)
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(self.version == 1, "expected a pool with version 1");
        ensure!(
            self.actions.contains_key(&self.default),
            "default names action {}, which is not in the pool",
            self.default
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
        for host in &self.checks {
            let mut workers = self.resources.values();
            ensure!(
                workers.any(|r| r.host.as_ref() == Some(host)),
                "checks names {host}, but no worker is there"
            );
        }
        for (name, teammate) in &self.teammates {
            teammate.validate(name)?;
            if let Some((app, worker)) = teammate.app() {
                let resource = self.resources.get(worker);
                ensure!(
                    resource.is_some(),
                    "teammate {name} names worker {worker}, which is not in the pool"
                );
                let listed = resource.is_some_and(|r| {
                    r.apps
                        .iter()
                        .any(|listed| crate::hands::app_name(listed).eq_ignore_ascii_case(app))
                });
                ensure!(
                    listed,
                    "teammate {name} names app {app}, which worker {worker} may not use"
                );
            }
        }
        for (name, g) in &self.groups {
            named("group", name)?;
            ensure!(g.slots > 0, "group {name} needs slots above 0");
            ensure!(
                ["local", "subscription", "credit", "api"].contains(&g.billing.as_str()),
                "group {name} has billing {:?}. It can be local, subscription, credit or api",
                g.billing
            );
            ensure!(
                g.spare.is_none() || g.billing == "local",
                "only a local group can say whether it is spare, and {name} is none"
            );
            ensure!(
                g.name.as_deref().is_none_or(|n| one_line(n, 60)),
                "the name of group {name} needs 1 to 60 letters on one line"
            );
        }
        for (name, r) in &self.resources {
            named("worker", name)?;
            ensure!(
                self.groups.contains_key(&r.group),
                "worker {name} names group {}, which is not in the pool",
                r.group
            );
            ensure!(
                r.units > 0 && r.context_bytes > 0 && command_ok(&r.command),
                "worker {name} needs a command, and units and context_bytes above 0"
            );
            if let Some(target) = &r.target {
                target.validate(r, &self.groups[&r.group])?;
            }
            // A gateway can charge for a call even on loopback, with no balance to read.
            if matches!(r.tool(), Some("openrouter" | "litellm")) {
                ensure!(
                    self.groups[&r.group].billing == "api",
                    "{name} uses a model gateway and needs api billing"
                );
            }
            for key in &r.env {
                variable(format_args!("worker {name}"), key)?;
            }
            ensure!(
                crate::hands::valid(&r.apps) && (r.apps.is_empty() || r.host.is_none()),
                "invalid apps for {name}: list paths that end in .app, for a worker on this computer"
            );
            if let Some(host) = &r.host {
                // OpenSSH joins remote argv with spaces. Only fixed shell-safe words can cross.
                ssh_alias(host).with_context(|| format!("host of worker {name}"))?;
                ensure!(
                    r.env.is_empty(),
                    "{name} works on {host}, so its variables are set there. Remove its env"
                );
                for word in &r.command {
                    let plain = |c: &char| c.is_ascii_alphanumeric() || "._/-:=+@".contains(*c);
                    let odd = word.chars().find(|c| !plain(c));
                    ensure!(
                        !word.is_empty() && odd.is_none(),
                        "{name} works on {host}, where a command has only letters, digits and \
                         ._/-:=+@ in its words, not {:?}",
                        odd.map(String::from).unwrap_or_default()
                    );
                }
            }
        }
        crate::quota::validate(self)?;
        crate::meter::validate(self)?;
        for (id, a) in &self.actions {
            ensure!(
                a.max_attempts.is_none_or(|n| (1..=8).contains(&n)),
                "invalid attempt ceiling for {id}"
            );
            named("action", id)?;
            ensure!(
                a.readers.len() <= 16
                    && a.readers.iter().collect::<BTreeSet<_>>().len() == a.readers.len(),
                "invalid readers for {id}"
            );
            for key in a.readers.iter().chain([&a.writer]) {
                ensure!(
                    self.resources.contains_key(key),
                    "action {id} names worker {key}, which is not in the pool"
                );
            }
        }
        Ok(())
    }
}

impl Mission {
    /// Where its project really is.
    pub(crate) fn home(&self, base: &Path) -> Result<PathBuf> {
        find(&base.join(&self.root)).context("root")
    }

    pub fn verifier(&self, base: &Path) -> Result<Map<String>> {
        crate::kit::check_stays(&self.verify)?;
        let mut inputs = Map::new();
        for name in &self.verify_files {
            no_parent("verify_files", name)?;
            let path = find(&base.join(name)).context("verify_files")?;
            let key = path
                .to_str()
                .context("verifier needs UTF-8 paths")?
                .to_owned();
            ensure!(
                path.is_file(),
                "verify_files names {}, which is no file",
                name.display()
            );
            ensure!(
                fs::metadata(&path)?.len() <= MAX as u64,
                "verify_files names {}, which is over 2 MiB",
                name.display()
            );
            inputs.insert(key, digest(&fs::read(&path)?));
        }
        Ok(inputs)
    }

    pub fn snapshot(&self, base: &Path) -> Result<Map<String>> {
        ensure!(self.version == 1, "version of a mission must be 1");
        ensure!(
            !self.goal.trim().is_empty() && self.goal.chars().count() <= 65536,
            "goal must have 1 to 65536 letters"
        );
        ensure!(
            command_ok(&self.verify),
            "verify must begin with a program that checks the result"
        );
        named("family", &self.family)?;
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
                self.verify_hints.len() == 1 && one_line(line, 512),
                "verify_failure_line requires a single hint and a printable line of 1–512 characters"
            );
        }
        for (id, hint) in &self.verify_hints {
            named("verify_hints", id)?;
            ensure!(
                one_line(hint, 448),
                "verify_hints {id:?} must have 1 to 448 letters on one line"
            );
        }
        ensure!(
            (1..=8).contains(&self.attempts),
            "attempts must be from 1 to 8, not {}",
            self.attempts
        );
        ensure!(
            (1..=3_600_000).contains(&self.timeout_ms),
            "timeout_ms must be from 1 to 3600000, which is an hour, not {}",
            self.timeout_ms
        );
        ensure!(self.budget > 0, "budget must be 1 or more");
        ensure!(
            self.files.len() <= 512,
            "files names {} files. A mission takes up to 512",
            self.files.len()
        );
        ensure!(
            !self.writable.is_empty(),
            "writable must select at least one input file"
        );
        // A name reaches requests and messages, where it must stay on one line.
        for name in self.files.iter().chain(&self.writable) {
            ensure!(
                !name.chars().any(char::is_control),
                "file name {name:?} has a control character. Rename the file or remove it"
            );
        }
        for name in &self.writable {
            ensure!(
                self.files.contains(name),
                "writable names {name}, which is not an input file. Add it to files or remove it. \
                 For a new file, make an empty one first and add it to both"
            );
        }
        no_parent("root", &self.root)?;
        let root = self.home(base)?;
        ensure!(root.is_dir(), "root {} is no folder", root.display());
        let mut programs = BTreeSet::new();
        let mut checked = Vec::with_capacity(self.files.len());
        let mut bytes = 0;
        let mut names = BTreeSet::new();
        for name in &self.files {
            ensure!(
                source_path(name) && names.insert(name.to_lowercase()),
                "invalid or duplicate input path {name}"
            );
            let path = root.join(name);
            let real = find(&path).context("for a new file, make an empty one first")?;
            ensure!(
                real == path && path.is_file(),
                "input file {name} must be a regular file without symlinks. Replace it or remove it from files"
            );
            let meta = fs::metadata(&path)?;
            bytes += meta.len();
            ensure!(bytes <= MAX as u64, "mission exceeds 2 MiB");
            if starts(&meta) {
                programs.insert(name.clone());
            }
            checked.push((name, path));
        }
        let mut files = Map::new();
        for (name, path) in checked {
            let body = fs::read_to_string(&path)
                .with_context(|| format!("cannot read {name} as UTF-8 text"))?;
            crate::io_counts::read(body.len());
            files.insert(name.clone(), body);
        }
        // A job that was made from another one has those already.
        let _ = self.programs.set(programs);
        Ok(files)
    }

    /// Put its files in a new folder, where its programs can be started as in the project.
    pub(crate) fn place(&self, dir: &Path, files: &Map<String>) -> Result<()> {
        materialize(dir, files)?;
        #[cfg(unix)]
        for name in self.programs.get().into_iter().flatten() {
            use std::os::unix::fs::PermissionsExt;
            if files.contains_key(name) {
                let path = dir.join(name);
                let mode = fs::metadata(&path)?.permissions().mode();
                // Whoever may read it, as Git does it.
                let mode = fs::Permissions::from_mode(mode | (mode & 0o444) >> 2);
                fs::set_permissions(path, mode)?;
            }
        }
        Ok(())
    }
}

/// Whether its owner can start this file as a program.
#[cfg(unix)]
pub(crate) fn starts(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o100 != 0
}

/// Windows goes by the name alone, and that is kept anyway.
#[cfg(not(unix))]
pub(crate) fn starts(_: &fs::Metadata) -> bool {
    false
}

#[derive(schemars::JsonSchema, Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub brief: String,
    /// What each of these files holds now. One with `null` is gone.
    #[serde(deserialize_with = "unique_map")]
    pub edits: Map<Option<String>>,
    #[serde(default)]
    pub tokens: Option<u64>,
}

/// The files with what an answer changed in them.
pub(crate) fn with_edits(files: &Map<String>, edits: &Map<Option<String>>) -> Map<String> {
    let mut files = files.clone();
    for (name, text) in edits {
        match text {
            Some(text) => files.insert(name.clone(), text.clone()),
            None => files.remove(name),
        };
    }
    files
}

/// What makes the second of these out of the first.
pub(crate) fn edits_between(before: &Map<String>, after: &Map<String>) -> Map<Option<String>> {
    let names = before.keys().chain(after.keys());
    let changed = names.filter(|name| before.get(*name) != after.get(*name));
    changed
        .map(|name| (name.clone(), after.get(name).cloned()))
        .collect()
}

impl Reply {
    /// Take the keys that Spool gave this worker out of its words, because they can go to GitHub
    /// with nobody in between. Says which key a file has that was not there before, and in which.
    pub(crate) fn keep_keys(
        &mut self,
        r: &Resource,
        had: impl Fn(&str, &str) -> bool,
    ) -> Option<(String, String)> {
        let keys = crate::trace::keys(r);
        for (name, value) in &keys {
            self.brief = self.brief.replace(value, &format!("[{name}]"));
        }
        self.edits.iter().find_map(|(path, text)| {
            let text = text.as_deref()?;
            let new = |value: &str| text.contains(value) && !had(path, value);
            let (name, _) = keys.iter().find(|(_, value)| new(value))?;
            Some((name.clone(), path.clone()))
        })
    }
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
        crate::io_counts::written(body.len());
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
    #[serde(serialize_with = "writable_once")]
    pub writable: &'a [String],
    pub briefs: &'a [String],
    pub feedback: &'a str,
    /// The files of each proposal that the checks turned down, the last one at the end, and
    /// null for a file that it deleted. Only Spool's own worker with `--project` gets this.
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    pub attempts: &'a [Map<Option<String>>],
    /// The files as they were each time that a worker on this task had to stop before it was
    /// finished, the last one at the end. No check saw them. Whoever gets this, even if it is
    /// empty, may send its own with `quota_paused` or `worker_stopped`. It also goes only to
    /// Spool's own worker with `--project`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unfinished: Option<&'a [Map<Option<String>>]>,
    /// Spool ends the call then. A worker that stops earlier can still say how
    /// it went.
    #[schemars(range(min = 1, max = 3600000))]
    pub timeout_ms: u64,
}

// A repeated path grants nothing more. Keep the frozen mission intact and
// use the same first occurrences when sizing and sending the request.
fn writable_once<S: serde::Serializer>(paths: &[String], out: S) -> Result<S::Ok, S::Error> {
    if paths.len() < 2 {
        return paths.serialize(out);
    }
    let mut seen = BTreeSet::new();
    out.collect_seq(paths.iter().filter(|path| seen.insert(*path)))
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
            attempts: &[],
            unfinished: None,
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
    /// What the contents of the files take up of each.
    pub text: usize,
}

impl InputSizes {
    /// What the contents of the files take up in a request.
    pub fn text(files: &Map<String>) -> usize {
        let held = |text| serde_json::to_vec(text).map_or(0, |encoded| encoded.len() - 2);
        files.values().map(held).sum()
    }

    pub fn minimum(m: &Mission, files: &Map<String>) -> Result<Self> {
        let goal = m.asked(false);
        let size = |role| {
            serde_json::to_vec(&Request::new(m, &goal, files, role, &[], ""))
                .map(|encoded| encoded.len())
        };
        Ok(Self {
            reader: size("reader")?,
            writer: size("writer")?,
            text: Self::text(files),
        })
    }

    /// How much of a request of this size counts for a worker, and how much of it may.
    pub fn told(self, r: &Resource, request: usize) -> (usize, usize) {
        let known = if r.opens_files() { self.text } else { 0 };
        (request - known, r.room(self.text).saturating_sub(known))
    }

    /// When every allowed route is too small, name the job, the largest allowed
    /// route and whether more than one file could be split. A job that fits
    /// says nothing. This raises no limit and drops no file.
    pub fn too_large(
        pool: &Pool,
        mission: &Mission,
        files: &Map<String>,
    ) -> Result<Option<String>> {
        let sizes = Self::minimum(mission, files)?;
        let mut largest: Option<(&str, RouteRoom)> = None;
        for (name, action) in &pool.actions {
            let Some(room) = route_room(pool, mission, action, sizes) else {
                continue;
            };
            if room.fits {
                return Ok(None);
            }
            if largest.as_ref().is_none_or(|(_, r)| room.limit > r.limit) {
                largest = Some((name, room));
            }
        }
        let files = if mission.files.len() > 1 {
            "more than one file"
        } else {
            "one file"
        };
        Ok(Some(match largest {
            Some((route, RouteRoom { needed, limit, .. })) => format!(
                "This job needs {needed} bytes. The largest allowed route {route} holds {limit} bytes. It has {files}."
            ),
            None => format!(
                "This job needs {} bytes. No allowed route can take it. It has {files}.",
                sizes.writer.max(sizes.reader)
            ),
        }))
    }
}

struct RouteRoom {
    fits: bool,
    needed: usize,
    limit: usize,
}

fn allowed_worker<'a>(pool: &'a Pool, mission: &Mission, id: &str) -> Option<&'a Resource> {
    let resource = pool.resources.get(id)?;
    (!resource.disabled && mission.permits(id, resource)).then_some(resource)
}

fn route_room(
    pool: &Pool,
    mission: &Mission,
    action: &Action,
    sizes: InputSizes,
) -> Option<RouteRoom> {
    let writer = allowed_worker(pool, mission, &action.writer)?;
    let (needed, limit) = sizes.told(writer, sizes.writer);
    let mut room = RouteRoom {
        fits: needed <= limit,
        needed,
        limit,
    };
    for id in &action.readers {
        let (needed, limit) = sizes.told(allowed_worker(pool, mission, id)?, sizes.reader);
        room.fits &= needed <= limit;
        room.needed = room.needed.max(needed);
        room.limit = room.limit.min(limit);
    }
    Some(room)
}

// Keep duplicate labels from silently replacing stricter limits or source bindings.
/// Two fields that a pool of an earlier version can still have.
fn gone<'de, D: serde::Deserializer<'de>>(_: D) -> std::result::Result<(), D::Error> {
    Err(serde::de::Error::custom(
        "Spool finds new models by itself now. Take out model_sources and every follow",
    ))
}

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
mod tests;
