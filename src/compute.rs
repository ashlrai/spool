//! Live host pressure is a short-lived routing hint, never budget authority.
//! Cached status is offline and never starts an SSH connection.
use crate::{
    cores,
    fleet::{self, Scope},
    report::countdown,
    show::size,
    spec::{Map, Pool, hash, read, unique_map},
    storage::Disk,
    store::{lock, now, save},
    transport,
};
use anyhow::{Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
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
            && self
                .spool
                .as_deref()
                .is_none_or(|v| v.len() <= 32 && v.bytes().all(|b| b.is_ascii_digit() || b == b'.'))
            && self.model_servers.len() <= 16
            && self.model_servers.iter().all(|s| s.name.len() <= 64)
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
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Machine {
    scan_failed: bool,
    trend: Vec<Sample>,
}
impl Machine {
    fn current(&self, at: u64) -> Option<&Sample> {
        self.trend
            .last()
            .filter(|s| !self.scan_failed && s.fresh(at))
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
                    let used = server.cpu_ms.checked_sub(s.cpu_ms);
                    used.is_some_and(|ms| ms <= 1000 + seconds * 10)
                });
                server.idle_since = idle.map(|s| s.idle_since.unwrap_or(prev.observed_at));
            }
            if seconds == 0 {
                self.trend.pop();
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
        if seconds < 240 {
            return None;
        }
        let hourly = (before - left) * 3600 / seconds;
        let full_at = (hourly > 0)
            .then(|| left * 3600 / hourly)
            .filter(|ahead| *ahead < 7 * 86_400)
            .map(|ahead| last.observed_at + ahead as u64);
        Some(json!({"bytes_per_hour":i64::try_from(hourly).ok()?,"full_at":full_at}))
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
        if !file.try_exists()? {
            return Ok(Self::default());
        }
        ensure!(
            fs::metadata(file)?.len() <= 4 * 1024 * 1024,
            "invalid machine history"
        );
        // The parser quotes what it rejects, and that may be private.
        let data: Self = read(file)
            .map_err(|_| anyhow!("invalid machine history: unreadable or duplicate entries"))?;
        ensure!(
            data.machines.len() <= 65
                && data
                    .machines
                    .values()
                    .all(|m| m.trend.len() <= HISTORY && m.trend.iter().all(Sample::valid)),
            "invalid machine history"
        );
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
        if !state.join("inventory").is_dir() {
            return None;
        }
        Self::load(&Self::path(state, pool).ok()?).ok()
    }
    /// Whether a computer had no room for a model a moment ago: it was busy, short
    /// of memory or on its battery. A shift takes a sample every minute.
    pub(crate) fn crowded(&self, host: &str, at: u64) -> bool {
        let last = self.machines.get(host).and_then(|m| m.trend.last());
        let last = last.filter(|s| at.saturating_sub(s.observed_at) <= 120);
        last.is_some_and(|s| {
            s.cpu_busy_bps.is_some_and(|busy| busy >= 9000)
                || matches!(s.memory_pressure, Pressure::Elevated | Pressure::Critical)
                || s.on_battery == Some(true)
        })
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
    fn metric(&self, host: &str, at: u64) -> Option<(Pressure, u16)> {
        let s = self.machines.get(host)?.current(at)?;
        let cpu = s.cpu_busy_bps?;
        if s.pressure == Pressure::Unknown || s.memory_pressure == Pressure::Unknown {
            return None;
        }
        let disk = s
            .disk_pressure
            .filter(|p| *p != Pressure::Unknown)
            .unwrap_or(Pressure::Normal);
        Some((s.pressure.max(s.memory_pressure).max(disk), cpu))
    }
    // Require a material difference before moving an otherwise equivalent
    // action away from its default. No speculative moves to unknown hosts.
    pub fn prefer<'a>(
        &self,
        default: &'a String,
        peers: impl Iterator<Item = &'a String>,
        pool: &Pool,
        at: u64,
    ) -> Option<(&'a String, Value)> {
        let host = |id: &String| pool.resources[&pool.actions[id].writer].computer();
        let from = host(default)?;
        let first = self.metric(from, at)?;
        let (score, id) = peers
            .filter_map(|id| Some((self.metric(host(id)?, at)?, id)))
            .min()?;
        if score.0 >= first.0 && (score.0 != first.0 || first.1.saturating_sub(score.1) < 1500) {
            return None;
        }
        let to = host(id)?;
        Some((
            id,
            json!({"default_action":default,"preferred":id,"from":from,"to":to,
            "from_pressure":first.0,"to_pressure":score.0,"from_cpu_bps":first.1,"to_cpu_bps":score.1,
            "from_at":self.machines[from].current(at)?.observed_at,"to_at":self.machines[to].current(at)?.observed_at}),
        ))
    }
}

pub fn run(pool: &Pool, state: &Path, opts: Options) -> Result<Value> {
    if let Some(cores) = opts.cores {
        cores::allow(cores)?;
    }
    let mut report = report(pool, state, opts.scope.select(pool)?, opts.refresh)?;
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
    let (at, env) = (std::env::temp_dir(), ["HOME".to_owned()]);
    let out = transport::invoke(&argv, &at, &script, 12_000, 1 << 19, &env).ok()?;
    transport::object::<Sample>(&out.stdout).filter(Sample::valid)
}

/// A new sample of each computer, with the time when it arrived.
type Readings = Map<(Option<Sample>, u64)>;
fn measure(pool: &Pool, hosts: &[String]) -> Readings {
    fleet::parallel(hosts, |host| {
        let s = fleet::invoke_script::<Sample>(pool, host, SAMPLE, &[], 12_000).ok();
        // `spool upkeep` knows more about these, and an older Spool could not
        // read it back.
        (s.map(|s| Sample { spool: None, ..s }), now())
    })
}
// The lock is held only here. A shift, the app and a person sample side by side.
fn keep(file: &Path, readings: Readings) -> (History, Option<String>) {
    let locked = fs::create_dir_all(file.parent().unwrap())
        .map_err(anyhow::Error::from)
        .and_then(|()| lock(&file.with_extension("lock")));
    let mut h = History::load(file).unwrap_or_default();
    let before = serde_json::to_vec(&h).ok();
    h.receive(readings);
    let saved = locked.and_then(|_guard| {
        ensure!(h.machines.len() <= 65, "too many hosts for one report");
        // A computer that stays away changes nothing after its first failure.
        if serde_json::to_vec(&h).ok() != before {
            save(file, &h)?;
        }
        Ok(())
    });
    (h, saved.err().map(|e| format!("{e:#}")))
}
/// One new sample. It counts also when a full disk has no room to keep it.
pub(crate) fn reading(pool: &Pool, state: &Path, host: &str) -> Option<Sample> {
    let readings = measure(pool, &[host.to_owned()]);
    let (sample, at) = readings.get(host).cloned()?;
    let _ = History::path(state, pool).map(|file| keep(&file, readings));
    sample.filter(|s| s.current(at))
}
pub fn report(pool: &Pool, state: &Path, hosts: Vec<String>, refresh: bool) -> Result<Value> {
    let file = History::path(state, pool)?;
    let (mut history, unsaved) = if refresh {
        // A full disk has no room to keep them, but they are still true.
        keep(&file, measure(pool, &hosts))
    } else {
        let h = History::load(&file)
            .map_err(|error| anyhow!("{error:#}; run compute --refresh to start a new history"))?;
        (h, None)
    };
    let at = now();
    let mut machines = Map::new();
    for host in hosts {
        let m = history.machines.remove(&host).unwrap_or_default();
        let workers: Vec<_> = pool
            .resources
            .iter()
            .filter(|(_, r)| !r.disabled && r.computer() == Some(&host))
            .map(|(id, _)| id)
            .collect();
        machines.insert(host,json!({"sample":m.trend.last(),"trend":m.trend,"fresh":m.current(at).is_some(),"workers":workers,
            "scan_failed":m.scan_failed,"disk_forecast":m.forecast(),"idle_models":m.idle_models()}));
    }
    let mut view = json!({"version":1,"as_of":at,"pool_sha256":hash(pool)?,"machines":machines,
        "spool":cores::report()});
    if let Some(error) = unsaved {
        view["history_error"] = json!(error);
    }
    Ok(view)
}

#[cfg(test)]
mod tests;
