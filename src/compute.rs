//! Live host pressure is a short-lived routing hint, never budget authority.
//! Cached status is offline and never starts an SSH connection.
use crate::{
    checks::There,
    cores,
    fleet::{self, Scope},
    report::countdown,
    show::size,
    spec::{Map, Pool, hash, read, unique_map},
    storage::{Disk, What},
    store::{lock, now, save},
    trace::many,
    transport,
};
use anyhow::{Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

const SAMPLE: &[u8] = include_bytes!("../adapters/compute.py");
const HISTORY: usize = 30;
const FRESH: u64 = 45;
/// Disk that work for another computer leaves free.
const SPARE: u64 = 5 << 30;

#[derive(clap::Args)]
pub struct Options {
    /// Take a new bounded machine sample. Without this flag the report is offline.
    #[arg(long)]
    refresh: bool,
    /// Include the samples before the last one.
    #[arg(long)]
    all: bool,
    /// Let checks and builds of Spool keep so many cores of this computer busy, all
    /// together. auto leaves a quarter of them free.
    #[arg(long, value_name = "N", value_parser = number)]
    cores: Option<usize>,
    #[command(flatten)]
    scope: Scope,
}

/// Zero stands for auto, and more than there are for all of them.
fn number(text: &str) -> Result<usize, String> {
    match text {
        "auto" => Ok(0),
        _ => match text.parse() {
            Ok(n) if n > 0 => Ok(n),
            _ => Err("use auto or a number of cores".into()),
        },
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Pressure {
    Normal,
    Elevated,
    Critical,
    Unknown,
}

fn plain_label(value: Option<&str>) -> bool {
    value.is_none_or(|text| {
        let lower = text.to_ascii_lowercase();
        !text.trim().is_empty()
            && text.len() <= 80
            && text.chars().all(|c| !c.is_control())
            && !lower.contains("serial")
            && !lower.contains("uuid")
            && !lower.contains("username")
    })
}

/// A program that keeps models in memory for others.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Server {
    name: String,
    memory_bytes: u64,
    cpu_ms: u64,
    /// Since when nobody asked it for anything, as far as the samples tell.
    #[serde(default)]
    idle_since: Option<u64>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Sample {
    version: u8,
    pub(crate) platform: String,
    pub(crate) observed_at: u64,
    sample_ms: u32,
    pub(crate) cpu_threads: u32,
    cpu_busy_bps: Option<u16>,
    load_1m: Option<f64>,
    pub(crate) ram_total_bytes: u64,
    ram_available_bytes: Option<u64>,
    swap_total_bytes: Option<u64>,
    swap_used_bytes: Option<u64>,
    compressed_bytes: Option<u64>,
    commit_limit_bytes: Option<u64>,
    commit_used_bytes: Option<u64>,
    swap_in_bytes_per_sec: Option<u64>,
    swap_out_bytes_per_sec: Option<u64>,
    pressure: Pressure,
    memory_pressure: Pressure,
    disk_total_bytes: Option<u64>,
    pub(crate) disk_free_bytes: Option<u64>,
    /// With what the system would give back when it is needed.
    disk_available_bytes: Option<u64>,
    disk_pressure: Option<Pressure>,
    /// The version of Spool there. Only a hosted computer says it this way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) spool: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    model_servers: Vec<Server>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    on_battery: Option<bool>,
    /// Since when nobody used the keyboard or the mouse, where the system tells.
    // Only true at that moment, so no history keeps it.
    #[serde(default, skip_serializing)]
    idle_seconds: Option<u64>,
    /// The model a person knows, such as "MacBook Pro, M5 Max". Never a serial.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) model: Option<String>,
    /// The processor, as the system names it. Never a serial or a user name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) processor: Option<String>,
}
impl Sample {
    /// Disk that work for another computer may fill.
    pub(crate) fn room(&self) -> u64 {
        let free = self.disk_available_bytes.or(self.disk_free_bytes);
        free.unwrap_or_default().saturating_sub(SPARE)
    }

    /// Why this computer does nothing for another one now. What has begun ends only
    /// for a person, or before memory or disk run out.
    pub(crate) fn refuses(&self, begun: bool) -> Option<&'static str> {
        let quiet = if begun { 60 } else { 300 };
        let short = |p: Pressure| p == Pressure::Critical || !begun && p == Pressure::Elevated;
        if self.idle_seconds.is_some_and(|idle| idle < quiet) {
            Some("somebody is using it")
        } else if self.on_battery == Some(true) {
            Some("it runs on its battery")
        } else if short(self.memory_pressure) {
            Some("its memory is short")
        } else if self.room() == 0 {
            Some("its disk has no room")
        } else {
            let busy = self.cpu_busy_bps.is_some_and(|busy| busy > 5000);
            (busy && !begun).then_some("it is busy")
        }
    }
    pub(crate) fn valid(&self) -> bool {
        let pair = |used: Option<u64>, total: Option<u64>| {
            used.is_none_or(|n| total.is_some_and(|t| n <= t))
        };
        let mut servers = BTreeSet::new();
        self.version == 1
            && matches!(self.platform.as_str(), "macos" | "linux" | "windows")
            && self.observed_at > 0
            && (1..=30_000).contains(&self.sample_ms)
            && (1..=1_048_576).contains(&self.cpu_threads)
            && self.cpu_busy_bps.is_none_or(|n| n <= 10_000)
            && self
                .load_1m
                .is_none_or(|n| n.is_finite() && (0.0..=1e9).contains(&n))
            && self.ram_total_bytes > 0
            && pair(self.ram_available_bytes, Some(self.ram_total_bytes))
            && pair(self.disk_free_bytes, self.disk_total_bytes)
            && pair(self.disk_available_bytes, self.disk_total_bytes)
            && self.disk_total_bytes != Some(0)
            && self.disk_free_bytes.is_some() == self.disk_total_bytes.is_some()
            && pair(self.swap_used_bytes, self.swap_total_bytes)
            && pair(self.commit_used_bytes, self.commit_limit_bytes)
            && self.spool.as_deref().is_none_or(|v| {
                v.len() <= 32
                    && v.split('.')
                        .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
            })
            && self.model_servers.len() <= 16
            && self.model_servers.iter().all(|s| {
                s.name.len() <= 64
                    && plain_label(Some(s.name.as_str()))
                    && servers.insert(s.name.as_str())
                    && s.idle_since
                        .is_none_or(|since| (1..=self.observed_at).contains(&since))
            })
            && plain_label(self.model.as_deref())
            && plain_label(self.processor.as_deref())
    }
    pub(crate) fn live_metrics(&self, at: u64) -> Option<serde_json::Map<String, Value>> {
        if !self.fresh(at) {
            return None;
        }
        let mut v = json!({"cpu_busy_bps":self.cpu_busy_bps,"ram_available_bytes":self.ram_available_bytes,
            "memory_pressure":self.memory_pressure,"swap_total_bytes":self.swap_total_bytes,"swap_used_bytes":self.swap_used_bytes});
        let values = v.as_object_mut()?;
        values.retain(|_, x| !x.is_null());
        Some(std::mem::take(values))
    }
    pub(crate) fn disk(&self) -> Option<Disk> {
        Some(Disk {
            what: What::Home,
            total: self.disk_total_bytes?,
            free: self.disk_free_bytes?,
            available: self.disk_available_bytes.or(self.disk_free_bytes)?,
            pressure: self.disk_pressure?,
        })
    }
    /// Whether it belongs to a clock near this one.
    fn current(&self, at: u64) -> bool {
        self.valid() && self.observed_at.abs_diff(at) <= 15
    }
    pub(crate) fn fresh(&self, at: u64) -> bool {
        at.checked_sub(self.observed_at)
            .is_some_and(|age| age <= FRESH)
    }

    fn recent(&self, at: u64) -> bool {
        at.checked_sub(self.observed_at)
            .is_some_and(|age| age <= 120)
    }

    /// Quiet enough that a shift would still give it work.
    fn idle(&self) -> bool {
        self.cpu_busy_bps.is_some_and(|busy| busy <= 5000) && self.overloaded().is_none()
    }

    /// Why a shift gives its work to other computers first.
    fn overloaded(&self) -> Option<&'static str> {
        let waits = |load| load > f64::from(self.cpu_threads);
        let short = [Pressure::Elevated, Pressure::Critical].contains(&self.memory_pressure);
        if self.on_battery == Some(true) {
            Some("it runs on its battery")
        } else if short {
            Some("its memory is short")
        } else {
            let busy = self.cpu_busy_bps.is_some_and(|busy| busy >= 9000);
            (busy || self.load_1m.is_some_and(waits)).then_some("it is busy")
        }
    }

    fn crowded(&self, at: u64) -> bool {
        self.recent(at) && self.overloaded().is_some()
    }
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Machine {
    scan_failed: bool,
    trend: Vec<Sample>,
    /// It has a file of its own, see `days`. An older Spool refuses what it does not know in
    /// this one, and with it all that shows a computer.
    #[serde(default, skip_serializing)]
    today: Option<Today>,
}

/// Where the days of the computers stand that `file` has the samples of.
fn days(file: &Path) -> PathBuf {
    file.with_extension("days.json")
}

/// The samples of a whole day are too many to keep, so this adds them up.
#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Today {
    /// Since 1970, on the clock on the wall.
    day: u64,
    idle_seconds: u64,
    /// How long somebody looked. For the rest of the day nobody can tell.
    seconds: u64,
}
impl Today {
    /// The day on which summer time ends has 25 hours.
    const LONGEST: u64 = 25 * 3600;
}
impl Machine {
    fn current(&self, at: u64) -> Option<&Sample> {
        self.trend
            .last()
            .filter(|s| !self.scan_failed && s.fresh(at))
    }
    /// Not older than two rounds of a shift, which takes a sample every minute.
    fn recent(&self, at: u64) -> Option<&Sample> {
        self.trend
            .last()
            .filter(|s| !self.scan_failed && s.recent(at))
    }
    fn receive(&mut self, reading: Option<Sample>, at: u64) {
        self.scan_failed = true;
        let Some(mut sample) = reading.filter(|s| s.current(at)) else {
            return;
        };
        sample.observed_at = sample.observed_at.min(at);
        self.scan_failed = false;
        if self.trend.last().is_some_and(|prev| {
            prev.platform != sample.platform || prev.observed_at > at || at - prev.observed_at > 900
        }) {
            self.trend.clear()
        }
        if let Some(prev) = self.trend.last() {
            let Some(seconds) = sample.observed_at.checked_sub(prev.observed_at) else {
                // Somebody else read it a moment later.
                return;
            };
            for server in &mut sample.model_servers {
                let before = prev.model_servers.iter().find(|s| s.name == server.name);
                // One that waits takes half a hundredth of a core. An answer takes seconds.
                let idle = before.filter(|s| {
                    server
                        .cpu_ms
                        .checked_sub(s.cpu_ms)
                        .is_some_and(|ms| ms <= 1000 + seconds * 10)
                });
                server.idle_since = idle.map(|s| s.idle_since.unwrap_or(prev.observed_at));
            }
            if seconds == 0 {
                self.trend.pop();
            }
            self.count(&sample, seconds);
        } else {
            for server in &mut sample.model_servers {
                server.idle_since = None;
            }
        }
        self.trend.push(sample);
        if self.trend.len() > HISTORY {
            self.trend.remove(0);
        }
    }
    /// Model servers that hold much memory for nobody, and how to get it back.
    fn idle_models(&self) -> Vec<String> {
        let Some(last) = self.trend.last() else {
            return vec![];
        };
        let idle = last.model_servers.iter().filter_map(|s| {
            let past = last.observed_at.checked_sub(s.idle_since?)?;
            let how = match &*s.name {
                "Ollama" => "Run ollama ps to see its models and ollama stop to unload one",
                "LM Studio" => "Run lms unload --all to unload its models",
                "oMLX" => "With an Idle Timeout in its settings it gives that back by itself",
                _ => "Quit it to get that back",
            };
            (past >= 2 * 3600 && s.memory_bytes >= 2 << 30).then(|| {
                let (memory, past) = (size(s.memory_bytes), countdown(past));
                format!(
                    "{} holds {memory} of memory and has not worked for {past}. {how}.",
                    s.name
                )
            })
        });
        idle.collect()
    }
    /// The time since the sample before was as this one is.
    fn count(&mut self, sample: &Sample, seconds: u64) {
        let wall = crate::leftover::wall(sample.observed_at);
        let (day, since_midnight) = (wall / 86_400, wall % 86_400);
        let before = self.today.filter(|today| today.day == day);
        let mut today = before.unwrap_or(Today {
            day,
            ..Today::default()
        });
        // A clock that was set back must not make the day longer than one can be.
        let left = Today::LONGEST.saturating_sub(today.seconds);
        let seconds = seconds.min(since_midnight).min(left);
        today.seconds += seconds;
        if sample.idle() {
            today.idle_seconds += seconds;
        }
        self.today = Some(today);
    }

    /// How much of today this computer was idle while it could have taken work, as far as
    /// Spool saw it. Without a time from today that is unknown, not zero.
    fn idle_today(&self, at: u64) -> Value {
        let day = crate::leftover::wall(at) / 86_400;
        let today = self.today.filter(|t| t.day == day && t.seconds > 0);
        let Some(Today {
            idle_seconds,
            seconds,
            ..
        }) = today
        else {
            return json!({"says": "unknown"});
        };
        let share = idle_seconds * 10_000 / seconds;
        let seen = crate::report::countdown(seconds);
        json!({"share_bps": share, "idle_seconds": idle_seconds, "seconds": seconds,
            "says": format!("{}% of the {seen} that Spool saw today", share / 100)})
    }

    /// How fast the disk fills and when it would be full, from the oldest to
    /// the newest sample. They have to be a few minutes apart, and what is more
    /// than a week away nobody can tell from them.
    fn forecast(&self) -> Option<Value> {
        let (first, last) = (self.trend.first()?, self.trend.last()?);
        // Free and available bytes differ by what the system can give back.
        let (before, left) = first
            .disk_available_bytes
            .zip(last.disk_available_bytes)
            .or(first.disk_free_bytes.zip(last.disk_free_bytes))?;
        let (before, left) = (i128::from(before), i128::from(left));
        let seconds = i128::from(last.observed_at.checked_sub(first.observed_at)?);
        if seconds < 240 || left == 0 {
            return None;
        }
        let hourly = (before - left) * 3600 / seconds;
        let full_at = (hourly > 0)
            .then(|| left * 3600 / hourly)
            .filter(|ahead| *ahead < 7 * 86_400)
            .and_then(|ahead| last.observed_at.checked_add(ahead as u64));
        Some(json!({"bytes_per_hour":i64::try_from(hourly).ok()?,"full_at":full_at}))
    }
}

fn owned(path: &Path, dir: bool, label: &str) -> Result<Option<fs::Metadata>> {
    owned_with(path, dir, label, |path| fs::symlink_metadata(path))
}

fn owned_with(
    path: &Path,
    dir: bool,
    label: &str,
    mut metadata: impl FnMut(&Path) -> std::io::Result<fs::Metadata>,
) -> Result<Option<fs::Metadata>> {
    match metadata(path).or_else(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            Err(error)
        } else {
            metadata(path)
        }
    }) {
        Ok(meta) => {
            let ok = if dir { meta.is_dir() } else { meta.is_file() };
            if ok {
                return Ok(Some(meta));
            }
            let kind = if meta.file_type().is_symlink() {
                "a symlink"
            } else if meta.is_dir() {
                "a directory"
            } else if meta.is_file() {
                "a regular file"
            } else {
                "not a regular file or directory"
            };
            let want = if dir { "a directory" } else { "a regular file" };
            let name = path.file_name().map(Path::new).unwrap_or(path).display();
            Err(anyhow!(
                "{label}: {name} is {kind}, expected {want}; remove or replace it"
            ))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn owned_dir(file: &Path, label: &str) -> Result<bool> {
    let Some(dir) = file.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return Ok(true);
    };
    if let Some(parent) = dir.parent().filter(|p| !p.as_os_str().is_empty()) {
        let Some(_) = owned(parent, true, label)? else {
            return Ok(false);
        };
    }
    Ok(owned(dir, true, label)?.is_some())
}

fn load_cache<T: Default + serde::de::DeserializeOwned>(
    file: &Path,
    limit: u64,
    label: &str,
    parse: &str,
) -> Result<T> {
    if !owned_dir(file, label)? {
        return Ok(T::default());
    }
    let Some(meta) = owned(file, false, label)? else {
        return Ok(T::default());
    };
    ensure!(meta.len() <= limit, "{label}");
    // The parser quotes what it rejects, and that may be private.
    read(file).map_err(|_| anyhow!("{parse}"))
}

/// Only what routing needs for a crowded computer, without the full sample.
// Legacy routing caches stored full samples; ignore their extra fields when reading.
#[derive(Deserialize, Serialize)]
struct Hint {
    observed_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cpu_busy_bps: Option<u16>,
}
impl Hint {
    fn valid(&self) -> bool {
        self.observed_at > 0 && self.cpu_busy_bps.is_none_or(|n| n <= 10_000)
    }
    fn recent(&self, at: u64) -> bool {
        at.checked_sub(self.observed_at)
            .is_some_and(|age| age <= 120)
    }
}

/// The newest crowded hint of each computer, so routing skips quiet hosts and full samples.
#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Routing {
    #[serde(deserialize_with = "unique_map")]
    machines: Map<Hint>,
}
impl Routing {
    fn file_for(history: &Path) -> Option<PathBuf> {
        let name = history.file_name()?.to_str()?;
        let hash = name.strip_prefix("compute-")?.strip_suffix(".json")?;
        Some(history.with_file_name(format!("routing-{hash}.json")))
    }
    fn path(state: &Path, pool: &Pool) -> Result<PathBuf> {
        let history = History::path(state, pool)?;
        Self::file_for(&history).ok_or_else(|| anyhow!("invalid machine history path"))
    }
    fn load(file: &Path) -> Result<Self> {
        let label = "invalid routing cache";
        let data: Self = load_cache(file, 256 * 1024, label, label)?;
        ensure!(
            data.machines.len() <= 65 && data.machines.values().all(Hint::valid),
            "{label}"
        );
        Ok(data)
    }
    fn save(file: &Path, history: &History, at: u64) -> Result<()> {
        let machines = history
            .machines
            .iter()
            .filter_map(|(host, machine)| {
                machine
                    .trend
                    .last()
                    .filter(|sample| sample.crowded(at))
                    .map(|sample| {
                        (
                            host.clone(),
                            Hint {
                                observed_at: sample.observed_at,
                                cpu_busy_bps: sample.cpu_busy_bps,
                            },
                        )
                    })
            })
            .collect();
        let routing = Self { machines };
        let current = owned(file, false, "invalid routing cache")?
            .and_then(|_| Self::load(file).ok())
            .and_then(|saved| serde_json::to_vec(&saved).ok());
        if Some(serde_json::to_vec(&routing)?) != current {
            save(file, &routing)?;
        }
        Ok(())
    }
    fn crowded(&self, host: &str, at: u64) -> bool {
        self.machines.get(host).is_some_and(|hint| hint.recent(at))
    }
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct History {
    #[serde(deserialize_with = "unique_map")]
    machines: Map<Machine>,
}
impl History {
    fn path(state: &Path, pool: &Pool) -> Result<PathBuf> {
        Ok(state
            .join("inventory")
            .join(format!("compute-{}.json", hash(pool)?)))
    }
    fn load(file: &Path) -> Result<Self> {
        let label = "invalid machine history";
        let parse = "invalid machine history: unreadable or duplicate entries";
        let mut data: Self = load_cache(file, 4 * 1024 * 1024, label, parse)?;
        // Nothing but a number on a page depends on it.
        let days: Map<Today> = load_cache(&days(file), 1 << 16, label, parse).unwrap_or_default();
        for (host, today) in days {
            if let Some(machine) = data.machines.get_mut(&host) {
                machine.today = Some(today);
            }
        }
        ensure!(
            data.machines.len() <= 65
                && data.machines.values().all(|m| {
                    m.trend.len() <= HISTORY
                        && m.today.is_none_or(|t| {
                            t.idle_seconds <= t.seconds && t.seconds <= Today::LONGEST
                        })
                        && m.trend.iter().all(Sample::valid)
                        && m.trend
                            .windows(2)
                            .all(|two| two[0].observed_at <= two[1].observed_at)
                }),
            "{label}"
        );
        for machine in data.machines.values_mut() {
            for sample in &mut machine.trend {
                sample.idle_seconds = None;
            }
        }
        Ok(data)
    }
    fn receive(&mut self, readings: Readings) {
        for (host, (sample, at)) in readings {
            self.machines.entry(host).or_default().receive(sample, at);
        }
    }
    /// Resolve the history once for the decision. Sampling can never block
    /// dispatch or run inside the queue's planning lock.
    pub fn for_route(state: &Path, pool: &Pool) -> Option<Self> {
        if !fs::symlink_metadata(state).is_ok_and(|meta| meta.is_dir())
            || !fs::symlink_metadata(state.join("inventory")).is_ok_and(|meta| meta.is_dir())
        {
            return None;
        }
        Self::load(&Self::path(state, pool).ok()?).ok()
    }
    /// The computers that had no room for more work a moment ago.
    pub(crate) fn all_crowded(state: &Path, pool: &Pool, at: u64) -> BTreeSet<String> {
        if !fs::symlink_metadata(state).is_ok_and(|meta| meta.is_dir()) {
            return BTreeSet::new();
        }
        let routing = Routing::path(state, pool).ok().and_then(|file| {
            fs::symlink_metadata(&file)
                .ok()
                .filter(|meta| meta.is_file())
                .and_then(|_| Routing::load(&file).ok())
        });
        if let Some(seen) = routing {
            let hosts = seen.machines.keys().filter(|host| seen.crowded(host, at));
            return hosts.cloned().collect();
        }
        let seen = Self::for_route(state, pool).unwrap_or_default();
        let hosts = seen.machines.keys().filter(|host| seen.crowded(host, at));
        hosts.cloned().collect()
    }
    /// Whether a computer had no room for more work a moment ago: it was busy, had more
    /// to run than cores, was short of memory or on its battery. A shift takes a sample
    /// every minute.
    fn crowded(&self, host: &str, at: u64) -> bool {
        let last = self.machines.get(host).and_then(|m| m.trend.last());
        last.is_some_and(|s| s.crowded(at))
    }
    /// The most that the only model server of a computer lately held in memory. With
    /// several, nobody can tell which one has the model.
    pub(crate) fn held(&self, host: &str) -> Option<u64> {
        let samples = self.machines.get(host)?.trend.iter();
        let servers: Vec<_> = samples.flat_map(|s| &s.model_servers).collect();
        let one = servers.windows(2).all(|two| two[0].name == two[1].name);
        let most = servers.iter().map(|server| server.memory_bytes).max();
        most.filter(|_| one)
    }
}

pub fn run(pool: &Pool, state: &Path, opts: Options) -> Result<Value> {
    let hosts = opts.scope.select(pool)?;
    if let Some(cores) = opts.cores {
        ensure!(
            hosts.len() == 1 && hosts[0] == fleet::LOCAL,
            "--cores only sets this computer; run compute --cores without --host or --fleet"
        );
        cores::allow(cores)?;
    }
    let mut report = report(pool, state, hosts, opts.refresh)?;
    if !opts.all {
        for (_, machine) in report["machines"].as_object_mut().into_iter().flatten() {
            machine.as_object_mut().map(|row| row.remove("trend"));
        }
        report["more"] = json!("trend with --all");
    }
    Ok(report)
}
/// This computer at this moment, for a Spool without a pool.
pub(crate) fn here() -> Option<Sample> {
    let argv = [transport::PYTHON, "-I", "-S", "-"].map(str::to_owned);
    let script = transport::with_runtime_bytes(SAMPLE);
    let (at, env) = (crate::storage::temp(), ["HOME".to_owned()]);
    let out = transport::invoke(&argv, &at, &script, 12_000, 1 << 19, &env).ok()?;
    transport::object::<Sample>(&out.stdout).filter(Sample::valid)
}

/// A new sample of each computer, with the time when it arrived.
type Readings = Map<(Option<Sample>, u64)>;
fn sample_hosts(pool: &Pool, hosts: &[String]) -> (Readings, Map<String>) {
    let raw = fleet::parallel(hosts, |host| {
        let s = fleet::invoke_script::<Sample>(pool, host, SAMPLE, &[], 12_000);
        // `spool upkeep` knows more about these, and an older Spool could not
        // read it back.
        (s.map(|s| Sample { spool: None, ..s }), now())
    });
    let mut readings = Map::new();
    let mut errors = Map::new();
    for (host, (result, at)) in raw {
        let sample = match result {
            Ok(sample) if sample.current(at) => Some(sample),
            Ok(sample) => {
                let reason = if sample.valid() {
                    "machine clock is out of range"
                } else {
                    "invalid machine sample"
                };
                errors.insert(host.clone(), reason.to_owned());
                None
            }
            Err(error) => {
                errors.insert(host.clone(), format!("{error:#}"));
                None
            }
        };
        readings.insert(host, (sample, at));
    }
    (readings, errors)
}
// The lock is held only here. A shift, the app and a person sample side by side.
fn keep(file: &Path, readings: Readings) -> (History, Option<String>) {
    let locked = owned_dir(file, "invalid machine history").and_then(|exists| {
        if !exists {
            fs::create_dir_all(file.parent().unwrap())?;
        }
        let guard = file.with_extension("lock");
        owned(&guard, false, "invalid machine history")?;
        lock(&guard)
    });
    let mut h = History::load(file).unwrap_or_default();
    let before = serde_json::to_vec(&h).ok();
    let at = readings
        .values()
        .map(|(_, at)| *at)
        .max()
        .unwrap_or_else(now);
    h.receive(readings);
    let saved = locked.and_then(|_guard| {
        owned(file, false, "invalid machine history")?;
        ensure!(h.machines.len() <= 65, "too many hosts for one report");
        // A computer that stays away changes nothing after its first failure.
        if serde_json::to_vec(&h).ok() != before {
            save(file, &h)?;
            let machines = h.machines.iter();
            let seen: Map<Today> = machines
                .filter_map(|(host, machine)| Some((host.clone(), machine.today?)))
                .collect();
            let file = days(file);
            owned(&file, false, "invalid machine history")?;
            save(&file, &seen)?;
        }
        if let Some(routing) = Routing::file_for(file) {
            let _ = Routing::save(&routing, &h, at);
        }
        Ok(())
    });
    (h, saved.err().map(|e| format!("{e:#}")))
}
/// One new sample. It counts also when a full disk has no room to keep it.
pub(crate) fn reading(pool: &Pool, state: &Path, host: &str) -> Option<Sample> {
    let readings = sample_hosts(pool, &[host.to_owned()]).0;
    let sample = readings.get(host).cloned()?.0;
    let _ = History::path(state, pool).map(|file| keep(&file, readings));
    sample
}

pub(crate) fn local_disk(pool: &Pool) -> Option<Disk> {
    #[derive(Deserialize)]
    struct Reading {
        disk_total_bytes: u64,
        disk_free_bytes: u64,
        disk_available_bytes: u64,
        disk_pressure: Pressure,
    }
    let reading: Reading =
        fleet::invoke_script(pool, fleet::LOCAL, SAMPLE, &["--disk-only".into()], 12_000).ok()?;
    let Reading {
        disk_total_bytes: total,
        disk_free_bytes: free,
        disk_available_bytes: available,
        disk_pressure: pressure,
    } = reading;
    (total > 0 && free <= available && available <= total && pressure != Pressure::Unknown)
        .then_some(Disk {
            what: What::Home,
            total,
            free,
            available,
            pressure,
        })
}

/// What Spool does on this computer, and what it could still take after `last`.
fn own(last: Option<&Sample>) -> Value {
    let spool = cores::report();
    let number = |key: &str| spool[key].as_u64().unwrap_or(0);
    let used = number("cores_in_use");
    let does = match used {
        0 => "nothing".to_owned(),
        n => format!("checks and builds on {}", many(n, "core")),
    };
    let left = number("cores_allowed").saturating_sub(used);
    // Then a shift gives its work to others, whatever Spool itself uses.
    let could_take = match last.and_then(Sample::overloaded) {
        Some(why) => format!("nothing, {why}"),
        None => takes(left, "all it may use are busy"),
    };
    json!({"does":does,"could_take":could_take})
}

fn takes(cores: u64, or: &str) -> String {
    match cores {
        0 => format!("nothing, {or}"),
        n => many(n, "core"),
    }
}

/// The same for another computer, as far as it is known here, and what moved there in
/// the last hour. Nobody asks that computer for it.
fn lent(there: &There, named: bool, last: Option<&Sample>) -> Value {
    let does = match there.runs as u64 {
        0 => "nothing from here".to_owned(),
        n => format!("{} from here", many(n, "run")),
    };
    // The Spool there keeps a quarter free, if nobody said otherwise.
    let left = |s: &Sample| {
        let (all, busy) = (u64::from(s.cpu_threads), s.cpu_busy_bps.map(u64::from)?);
        Some((all - all / 4).saturating_sub((all * busy).div_ceil(10_000)))
    };
    let could_take = if !named {
        Some("nothing, `checks` in the pool does not name it".to_owned())
    } else if there.rests {
        Some("nothing, it had no room or did not answer".to_owned())
    } else if let Some(why) = last.and_then(|s| s.refuses(false)) {
        Some(format!("nothing, {why}"))
    } else {
        last.and_then(left).map(|n| takes(n, "it is busy"))
    };
    let part = |count: usize, what| (count > 0).then(|| many(count as u64, what));
    let parts = [part(there.checks, "check"), part(there.proofs, "proof")];
    let parts: Vec<_> = parts.into_iter().flatten().collect();
    let took = countdown(there.seconds.ceil().max(1.0) as u64);
    let last_hour = match parts.is_empty() {
        true => "nothing".to_owned(),
        false => format!("{} in {took}", parts.join(" and ")),
    };
    json!({"does":does,"could_take":could_take,"last_hour":last_hour})
}

fn refresh_hint(host: &str) -> String {
    match host {
        fleet::LOCAL => "run compute --refresh".to_owned(),
        _ => format!("run compute --host {host} --refresh"),
    }
}

pub fn report(pool: &Pool, state: &Path, hosts: Vec<String>, refresh: bool) -> Result<Value> {
    let file = History::path(state, pool)?;
    let (mut history, unsaved, errors) = if refresh {
        // A full disk has no room to keep them, but they are still true.
        let (readings, errors) = sample_hosts(pool, &hosts);
        let (history, unsaved) = keep(&file, readings);
        (history, unsaved, errors)
    } else {
        let h = History::load(&file)
            .map_err(|error| anyhow!("{error:#}; run compute --refresh to start a new history"))?;
        (h, None, Map::new())
    };
    let at = now();
    let helpers = fleet::checkers(pool);
    let mut machines = Map::new();
    for host in hosts {
        let m = history.machines.remove(&host).unwrap_or_default();
        let workers: Vec<_> = pool
            .resources
            .iter()
            .filter(|(_, r)| !r.disabled && r.computer() == Some(&host))
            .map(|(id, _)| id)
            .collect();
        let mut share = match &*host {
            fleet::LOCAL => own(m.recent(at)),
            _ => lent(
                &crate::checks::there(&host),
                helpers.contains(&host),
                m.recent(at),
            ),
        };
        share["cpu_busy_bps"] = json!(m.recent(at).and_then(|s| s.cpu_busy_bps));
        let mut row = json!({"sample":m.trend.last(),"trend":m.trend,"fresh":m.current(at).is_some(),"workers":workers,
            "scan_failed":m.scan_failed,"disk_forecast":m.forecast(),"idle_models":m.idle_models(),
            "idle_today":m.idle_today(at)});
        if m.scan_failed {
            let next = refresh_hint(&host);
            let reason = match errors.get(&host) {
                Some(reason) => format!("machine scan failed: {reason}; {next}"),
                None => format!("last machine scan did not finish; {next}"),
            };
            row["scan_error"] = json!(reason);
        }
        if let Some((row, share)) = row.as_object_mut().zip(share.as_object_mut()) {
            row.append(share);
        }
        machines.insert(host, row);
    }
    let mut view = json!({"version":1,"as_of":at,"pool_sha256":hash(pool)?,"machines":machines,
        "spool":cores::report()});
    if let Some(error) = unsaved {
        view["history_error"] = json!(format!(
            "machine history could not be saved: {error}; refresh results were not kept; after the cause is fixed, run the same command again"
        ));
    }
    Ok(view)
}

#[cfg(test)]
mod tests;
