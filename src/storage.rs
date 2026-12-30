//! Keep disks free. Every program gets a temp folder of its own that goes when
//! the program ends. One script, adapters/storage.py, finds what can be made
//! again and takes it away. A shift runs it by itself on each of its computers,
//! and starts no new job on one whose disk stays full.
use crate::{
    compute::{self, Pressure},
    fleet::{self, LOCAL, Scope, Snapshot},
    report::countdown,
    show::size,
    spec::{Map, Pool, hash},
    store::now,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fmt::Write, fs, path::Path};

mod folder;
mod keeper;
mod kept;
mod models;
pub(crate) use folder::{Folder, reopen, wipe};
pub(crate) use keeper::{Keeper, trial};
pub(crate) use models::Shelves;

const SCRIPT: &str = include_str!("../adapters/storage.py");
const GIB: u64 = 1 << 30;
/// What the script knows and what the factory keeps, in the words people read.
const KINDS: [(&str, &str); 5] = [
    ("checks", "builds kept by spool check"),
    ("caches", "folders tagged as a cache"),
    ("work", "work folders of programs"),
    (kept::KEPT, "jobs and runs of this factory"),
    ("leftovers", "what others left in the temp folder"),
];

/// What cleaning may take on one computer beside what is Spool's own.
#[derive(Clone, Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Cleaning {
    /// Folders in which every folder with a CACHEDIR.TAG may go. Each starts with / or ~/.
    #[serde(default)]
    #[schemars(extend("items" = {"type":"string","minLength":2,"maxLength":1024}))]
    pub caches: Vec<String>,
    /// Large and old folders and files that others left in the temp folder may go too.
    #[serde(default)]
    pub leftovers: bool,
}

impl Cleaning {
    pub(crate) fn valid(&self) -> bool {
        self.caches.iter().all(|root| {
            let path = root.replace('\\', "/");
            let drive = |s: &str| {
                s.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
                    && s.get(1..3) == Some(":/")
            };
            let inside = path
                .strip_prefix("~/")
                .or_else(|| path.strip_prefix('/'))
                .or_else(|| path.get(3..).filter(|_| drive(&path)));
            root.len() <= 1024
                && !root.contains(char::is_control)
                && inside.is_some_and(|path| {
                    path.split('/').any(|part| !matches!(part, "" | "."))
                        && path.split('/').all(|part| part != "..")
                })
        })
    }
}

/// What lies on a disk that jobs need. Often all of it is on one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum What {
    Home,
    Factory,
    Temp,
}

impl What {
    /// What a person knows it by, if it is not the one of the home folder.
    fn name(self) -> &'static str {
        match self {
            Self::Home => "disk",
            Self::Factory => "disk with the folder of this factory",
            Self::Temp => "disk for temporary files",
        }
    }
}

/// One reading of a disk. A program can really have `available`: a Mac gives
/// back what deleted files still take in its snapshots, but not in an instant.
#[derive(Clone, Copy)]
pub(crate) struct Disk {
    pub(crate) what: What,
    pub(crate) total: u64,
    pub(crate) free: u64,
    pub(crate) available: u64,
    pub(crate) pressure: Pressure,
}

impl Disk {
    fn read(pool: &Pool, state: &Path, host: &str) -> Option<Self> {
        compute::reading(pool, state, host)?.disk()
    }

    /// The disks of this factory and of the temp folder. They can be the one of the home folder.
    fn others(state: &Path) -> impl Iterator<Item = Self> {
        [
            (What::Factory, state.to_owned()),
            (What::Temp, folder::base()),
        ]
        .into_iter()
        .filter_map(|(what, folder)| Self::under(what, &folder))
    }

    /// The disk under this folder of this computer.
    fn under(what: What, folder: &Path) -> Option<Self> {
        let (total, free) = space(folder).filter(|(total, free)| *total > 0 && free <= total)?;
        Some(Self {
            what,
            total,
            free,
            available: free,
            pressure: Pressure::Unknown,
        })
    }

    /// Most of what jobs write goes to the home folder. The other two hold little, and a
    /// folder in memory can be small and work well when hardly anything is left in it. So
    /// they count as full much later.
    fn least(&self) -> u64 {
        (self.total / 100).min(match self.what {
            What::Home => 2 * GIB,
            What::Factory | What::Temp => GIB / 2,
        })
    }

    fn full(&self) -> bool {
        self.pressure == Pressure::Critical || self.free < self.least()
    }

    /// Room for new jobs again after it was full.
    fn roomy(&self) -> bool {
        let (left, enough) = self.short();
        !self.full() && left >= enough
    }

    /// What is short, and how much of it lets jobs start again.
    fn short(&self) -> (u64, u64) {
        let enough = (self.total / 10).min(10 * GIB);
        if self.what != What::Home {
            (self.free, 2 * self.least())
        } else if self.available < enough {
            (self.available, enough)
        } else {
            (self.free, self.least())
        }
    }

    /// How much a sweep should free. Nothing while there is plenty.
    fn need(&self) -> u64 {
        if !matches!(self.pressure, Pressure::Elevated | Pressure::Critical) {
            return 0;
        }
        let lacks =
            |has: u64, part: u64, most: u64| (self.total / part).min(most).saturating_sub(has);
        lacks(self.available, 5, 40 * GIB).max(lacks(self.free, 50, 4 * GIB))
    }
}

/// How large the disk under a folder is, and what this user can still write there.
#[cfg(target_os = "macos")]
fn space(folder: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let folder = std::ffi::CString::new(folder.as_os_str().as_bytes()).ok()?;
    // SAFETY: all zeros are valid for these numbers, and the path ends with a zero. `statvfs`
    // of a Mac counts blocks in 32 bits, which are too few for a large disk.
    let mut of: libc::statfs = unsafe { std::mem::zeroed() };
    let done = unsafe { libc::statfs(folder.as_ptr(), &mut of) } == 0;
    let bytes = |blocks: u64| blocks.checked_mul(of.f_bsize.into());
    bytes(of.f_blocks).zip(bytes(of.f_bavail)).filter(|_| done)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn space(folder: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let folder = std::ffi::CString::new(folder.as_os_str().as_bytes()).ok()?;
    // SAFETY: all zeros are valid for these numbers, and the path ends with a zero.
    let mut of: libc::statvfs = unsafe { std::mem::zeroed() };
    let done = unsafe { libc::statvfs(folder.as_ptr(), &mut of) } == 0;
    let bytes = |blocks: u64| blocks.checked_mul(of.f_frsize);
    bytes(of.f_blocks).zip(bytes(of.f_bavail)).filter(|_| done)
}

#[cfg(windows)]
fn space(folder: &Path) -> Option<(u64, u64)> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let folder: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
    let (mut free, mut total) = (0, 0);
    // SAFETY: the path ends with a zero, and both numbers outlive the call.
    let done = unsafe {
        GetDiskFreeSpaceExW(folder.as_ptr(), &mut free, &mut total, std::ptr::null_mut())
    };
    (done != 0).then_some((total, free))
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Kind {
    items: u64,
    bytes: u64,
    removable: u64,
    freed: u64,
}

/// What one pass of the script found and took.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Look {
    version: u8,
    observed_at: u64,
    /// It had the time to look at all it knows. What it could not read is in `refused`.
    complete: bool,
    /// Another cleaning was at work, so this one took nothing.
    busy: bool,
    kinds: Map<Kind>,
    /// Folders it did not search, and why.
    refused: Map<String>,
    /// The folders that the pool named for it.
    #[serde(default)]
    roots: Vec<String>,
    /// How much an earlier look found, to tell what grew.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    before: Option<(u64, Map<u64>)>,
    /// They have a file of their own, which every look renews.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    models: Vec<models::Model>,
}

impl Snapshot for Look {
    const NAME: &'static str = "storage";
    fn observed_at(&self) -> u64 {
        self.observed_at
    }
    fn validate(&self) -> Result<()> {
        // A terminal shows what a peer refused, so no control codes may be in it.
        ensure!(
            self.version == 1
                && self.observed_at < 1 << 60
                && self.kinds.iter().all(|(kind, row)| {
                    KINDS.iter().any(|(id, _)| id == kind)
                        && row.freed <= row.bytes
                        && row.bytes.max(row.removable) < 1 << 60
                })
                && self
                    .refused
                    .iter()
                    .all(|(root, why)| !format!("{root}{why}").contains(char::is_control)),
            "invalid storage report"
        );
        Ok(())
    }
}

impl Look {
    fn freed(&self) -> u64 {
        self.kinds.values().map(|row| row.freed).sum()
    }

    fn left(&self) -> Map<u64> {
        let left = |(kind, row): (&String, &Kind)| (kind.clone(), row.bytes - row.freed);
        self.kinds.iter().map(left).collect()
    }

    /// A shift looks every few minutes, and what grew in so short a time tells
    /// nothing. So an earlier look stays the one to compare with, for a day.
    fn compare(&mut self, old: Self) {
        // What lies in a folder that was not searched before did not grow.
        if old.roots != self.roots || !old.refused.keys().eq(self.refused.keys()) {
            return;
        }
        let observed = self.observed_at;
        let Some(since) = observed.checked_sub(old.observed_at) else {
            return;
        };
        let keep = |at| observed.checked_sub(at).is_some_and(|span| span < 86_400);
        self.before = match old.before {
            Some(before) if since < 3600 && keep(before.0) => Some(before),
            _ => Some((old.observed_at, old.left())),
        };
    }

    /// Bytes by kind since the earlier look.
    fn grew(&self) -> Map<i64> {
        let before = self.before.as_ref().map(|(_, kinds)| kinds);
        let grew = |(kind, left): (String, u64)| {
            let old = *before?.get(&kind)?;
            Some((kind, left as i64 - old as i64))
        };
        self.left().into_iter().filter_map(grew).collect()
    }

    /// The largest first, for a sentence.
    fn takes(&self) -> String {
        let left = self.left();
        let mut rows: Vec<_> = KINDS
            .iter()
            .filter_map(|(id, name)| Some((*left.get(*id)?, name)))
            .filter(|(bytes, _)| *bytes > GIB / 10)
            .collect();
        rows.sort_by_key(|(bytes, _)| std::cmp::Reverse(*bytes));
        let rows: Vec<_> = rows
            .iter()
            .map(|(bytes, name)| format!("{name} {}", size(*bytes)))
            .collect();
        rows.join(", ")
    }
}

/// Run the script on one computer. Without `free` it only looks. A number is
/// how much it should free, and `all` takes everything that can be made again.
fn pass(pool: &Pool, state: &Path, host: &str, free: Option<&str>, seconds: u64) -> Result<Look> {
    let allowed = pool.storage.get(host).cloned().unwrap_or_default();
    // Text and lists look the same in JSON and in Python.
    let ollama = models::places(pool, host);
    let mut script = format!(
        "CACHES = {}\nOLLAMA = {}\n",
        json!(allowed.caches),
        json!(ollama)
    );
    if host == LOCAL {
        for (name, path) in [("WORK", folder::base()), ("TEMP", std::env::temp_dir())] {
            writeln!(script, "{name} = {}", json!(path.to_string_lossy()))?;
        }
    }
    script += SCRIPT;
    let mut args = vec!["--seconds".to_owned(), seconds.to_string()];
    if let Some(free) = free {
        args.extend(["--free".to_owned(), free.to_owned()]);
        if allowed.leftovers {
            args.push("--leftovers".into());
        }
    }
    // It has six parts at most, and each stops after `seconds`. Local models take none.
    let limit = (6 * seconds + 60) * 1000;
    let mut look: Look = fleet::invoke_script(pool, host, script.as_bytes(), &args, limit)?;
    look.validate()?;
    look.roots = allowed.caches;
    // Only a look that was saved here tells what grew, never the computer itself.
    look.before = None;
    // Nothing of it goes. A sweep while there is room tells nobody what takes the space.
    look.kinds.remove(kept::KEPT);
    if host == LOCAL && free != Some("0") {
        look.kinds.insert(kept::KEPT.into(), kept::measure(state));
    }
    let models = std::mem::take(&mut look.models);
    let models = models::remember(pool, state, host, look.observed_at, models)?;
    if look.complete && !look.busy {
        if let Ok(Some(old)) = Look::cached(state, pool, host) {
            look.compare(old);
        }
        let _ = look.store(state, pool, host);
    }
    look.models = models;
    Ok(look)
}

/// Remove what can never be used again, and unused caches too when space is short.
fn tidy(pool: &Pool, state: &Path, host: &str, disk: Option<&Disk>) -> Result<Look> {
    let need = disk.map_or(0, Disk::need).to_string();
    pass(pool, state, host, Some(&need), 120)
}

/// The same for an idle factory, by its maintenance policy.
pub fn maintain(pool: &Pool, state: &Path, hosts: &[String]) -> Value {
    json!(fleet::parallel(hosts, |host| {
        let disk = Disk::read(pool, state, host);
        maintenance_receipt(tidy(pool, state, host, disk.as_ref()))
    }))
}

// A completed maintenance command is not proof of a complete storage scan.
// Keep the bytes actually freed, and report completeness separately from the
// busy lock and from roots refused. Only report the count here, not paths.
fn maintenance_receipt(result: Result<Look>) -> Value {
    match result {
        Ok(look) => json!({
            "freed_bytes":look.freed(),
            "busy":look.busy,
            "complete":look.complete,
            "observed_at":look.observed_at,
            "refused_count":look.refused.len(),
        }),
        Err(_) => json!({"scan_failed":true}),
    }
}

/// Leave the address of a repository with its cache, so that the cache can go
/// when the repository is gone.
pub(crate) fn belongs(cache: &Path, repository: &Path) -> Result<()> {
    let file = cache.join("repository");
    if let Some(text) = repository.to_str()
        && fs::read(&file).ok().as_deref() != Some(text.as_bytes())
    {
        fs::create_dir_all(cache)?;
        fs::write(file, text)?;
    }
    Ok(())
}

#[derive(clap::Args)]
pub struct Options {
    /// Remove now what can be made again. Without this nothing is removed.
    #[arg(long)]
    free: bool,
    #[command(flatten)]
    scope: Scope,
}

pub fn run(pool: &Pool, state: &Path, opts: Options) -> Result<Value> {
    let hosts = opts.scope.select(pool)?;
    let looks = fleet::parallel(&hosts, |host| {
        if opts.free {
            pass(pool, state, host, Some("all"), 900)
        } else {
            pass(pool, state, host, None, 300)
        }
    });
    // The looks took long. A sample that fails now must not lose them.
    let (computers, refresh_failed) = match compute::report(pool, state, hosts.clone(), true) {
        Ok(report) => (report, false),
        Err(_) => (compute::report(pool, state, hosts, false)?, true),
    };
    let (mut machines, mut pages) = (Map::new(), Vec::new());
    for (host, look) in looks {
        let look = look.ok();
        let row = &computers["machines"][&host];
        let mut out = json!({
            "disk": disk_receipt(row, refresh_failed),
            "forecast":row["disk_forecast"],
            "leftovers":pool.storage.get(&host).is_some_and(|c| c.leftovers),
            "look":look,
        });
        if host == LOCAL {
            let home = &out["disk"]["total_bytes"];
            let own = Disk::others(state).filter(|disk| *home != disk.total);
            let row = |disk: Disk| json!({"what":disk.what.name(),"total_bytes":disk.total,"available_bytes":disk.free});
            out["others"] = own.map(row).collect();
        }
        let mut words = String::new();
        if let Some(look) = &look {
            out["grew"] = json!(look.grew());
            out["since"] = json!(look.before.as_ref().map(|(at, _)| at));
            let kept = out["look"].as_object_mut().unwrap();
            kept.retain(|key, _| !matches!(key.as_str(), "before" | "models"));
            (out["models"], words) = models::told(pool, &host, &look.models);
        }
        pages.push(page(&host, &out, look.as_ref(), opts.free)? + &words);
        machines.insert(host, out);
    }
    Ok(
        json!({"version":1,"as_of":now(),"pool_sha256":hash(pool)?,"machines":machines,
        "summary":pages.join("\n\n")}),
    )
}

/// A machine reading and the separate storage look have different ages.
fn disk_receipt(row: &Value, refresh_failed: bool) -> Value {
    let sample = &row["sample"];
    let fresh = !refresh_failed
        && row["fresh"] == true
        && row["scan_failed"] == false
        && sample["disk_total_bytes"].is_u64()
        && sample["disk_free_bytes"].is_u64()
        && sample["observed_at"].is_u64();
    json!({
        "total_bytes":sample["disk_total_bytes"],"free_bytes":sample["disk_free_bytes"],
        "available_bytes":sample["disk_available_bytes"],"pressure":sample["disk_pressure"],
        "observed_at":sample["observed_at"],"fresh":fresh,
        "scan_failed":row["scan_failed"],"refresh_failed":refresh_failed
    })
}

fn name(host: &str) -> &str {
    if host == LOCAL { "this computer" } else { host }
}

/// What `spool storage` needs to look at this computer.
fn place(host: &str) -> String {
    if host == LOCAL {
        String::new()
    } else {
        format!(" --host {host}")
    }
}

/// One computer for a person at a terminal.
fn page(host: &str, row: &Value, look: Option<&Look>, free: bool) -> Result<String> {
    let mut text = if host == LOCAL {
        "This computer".into()
    } else {
        host.to_owned()
    };
    let disk = &row["disk"];
    let bytes = |key: &str| disk[key].as_u64();
    let fresh = disk["fresh"] == true;
    match (bytes("total_bytes"), bytes("free_bytes")) {
        (Some(total), Some(now_free)) => {
            let available = bytes("available_bytes").unwrap_or(now_free);
            if fresh {
                write!(text, "\n  {} of {} available", size(available), size(total))?;
                if available > now_free {
                    write!(
                        text,
                        ". {} at once, the system clears the rest when it is needed",
                        size(now_free)
                    )?;
                }
            } else {
                write!(
                    text,
                    "\n  Last disk reading (not current): {} of {} available then",
                    size(available),
                    size(total)
                )?;
                if available > now_free {
                    write!(text, ". {} was free at once", size(now_free))?;
                }
                if let Some(at) = bytes("observed_at") {
                    match now().checked_sub(at) {
                        Some(0) => text += ". Observed just now",
                        Some(age) => write!(text, ". Observed {} ago", countdown(age))?,
                        None => text += ". Observation time is ahead of this clock",
                    }
                }
                if disk["refresh_failed"] == true {
                    text += ". The latest report failed";
                } else if disk["scan_failed"] == true {
                    text += ". The latest machine sample failed";
                }
            }
        }
        _ => text += "\n  Its disk could not be read",
    }
    for other in row["others"].as_array().into_iter().flatten() {
        let bytes = |key: &str| size(other[key].as_u64().unwrap_or(0));
        let (left, total) = (bytes("available_bytes"), bytes("total_bytes"));
        let what = other["what"].as_str().unwrap_or_default();
        write!(text, "\n  {left} of {total} available on the {what}")?;
    }
    let ahead = &row["forecast"];
    if let (Some(hourly), Some(at)) = (ahead["bytes_per_hour"].as_i64(), ahead["full_at"].as_u64())
    {
        if fresh {
            let (hourly, left) = (
                size(hourly.unsigned_abs()),
                countdown(at.saturating_sub(now())),
            );
            write!(
                text,
                "\n  It fills by {hourly} an hour, and is full in {left} if that goes on"
            )?;
        } else {
            text += "\n  Last disk forecast is not current; a new reading is needed";
        }
    }
    let Some(look) = look else {
        text += "\n  What takes the space could not be read. Check the connection and Python there";
        return Ok(text);
    };
    let since = row["since"]
        .as_u64()
        .map(|at| format!("  since {} ago", countdown(now().saturating_sub(at))));
    let freed = if free { "freed" } else { "can go" };
    write!(
        text,
        "\n\n  {:<36}{:>10}{freed:>10}{}",
        "",
        "size",
        since.unwrap_or_default()
    )?;
    for (id, label) in KINDS {
        let Some(kind) = look.kinds.get(id).filter(|kind| kind.bytes >= 1_000_000) else {
            continue;
        };
        let label = label[..1].to_uppercase() + &label[1..];
        let goes = size(if free { kind.freed } else { kind.removable });
        let grew = row["grew"][id].as_i64().filter(|n| *n != 0).map(|n| {
            format!(
                "  {}{}",
                if n < 0 { '-' } else { '+' },
                size(n.unsigned_abs())
            )
        });
        write!(
            text,
            "\n  {label:<36}{:>10}{goes:>10}{}",
            size(kind.bytes),
            grew.unwrap_or_default()
        )?;
    }
    text += "\n";
    for (root, why) in &look.refused {
        write!(text, "\n  Not searched: {root} {why}")?;
    }
    if look.busy {
        let again = if free { " --free" } else { "" };
        write!(
            text,
            "\n  Another cleaning is at work, so this one removed nothing. Wait, then run spool storage{again}{} again",
            place(host)
        )?;
    } else if !look.complete {
        text += "\n  There was not enough time to look at everything";
    }
    let place = place(host);
    let can = |id: &str| look.kinds.get(id).map_or(0, |kind| kind.removable);
    // These go only where the pool says so.
    let others = if row["leftovers"] == true {
        can("leftovers")
    } else {
        0
    };
    if !free && !look.busy && can("checks") + can("caches") + can("work") + others > 0 {
        write!(text, "\n  Free it now: spool storage --free{place}")?;
    }
    if let Some(kept) = look.kinds.get(kept::KEPT).filter(|k| k.bytes >= 1_000_000) {
        write!(
            text,
            "\n  Spool keeps the {} jobs and runs of this factory in .spool on purpose, and nothing removes them",
            kept.items
        )?;
    }
    // Something is there, and none of it goes.
    let caches = look.kinds.get("caches").filter(|k| k.bytes >= 1_000_000);
    if caches.is_some_and(|k| k.removable + k.freed == 0) {
        text += "\n  A tagged cache can go 3 hours after the last use that was noted";
    }
    let left = look.kinds.get("leftovers").map_or(0, |kind| kind.bytes);
    if left > 0 && row["leftovers"] == false {
        write!(
            text,
            "\n  What others left in the temp folder stays. To let it go, add to the pool file:\n  \"storage\": {{\"{host}\": {{\"leftovers\": true}}}}"
        )?;
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maintenance_keeps_incomplete_busy_and_refused_receipts_distinct() {
        let receipt = |complete: bool, busy: bool, refused: Value| {
            let look: Look = serde_json::from_value(json!({
                "version":1,"observed_at":123,"complete":complete,
                "busy":busy,"refused":refused,"kinds":{}
            }))
            .unwrap();
            look.validate().unwrap();
            maintenance_receipt(Ok(look))
        };
        assert_eq!(
            receipt(true, false, json!({})),
            json!({
                "freed_bytes":0,"busy":false,"complete":true,"observed_at":123,"refused_count":0
            })
        );
        assert_eq!(
            receipt(false, false, json!({})),
            json!({
                "freed_bytes":0,"busy":false,"complete":false,"observed_at":123,"refused_count":0
            })
        );
        assert_eq!(
            receipt(false, true, json!({})),
            json!({
                "freed_bytes":0,"busy":true,"complete":false,"observed_at":123,"refused_count":0
            })
        );
        assert_eq!(
            receipt(true, false, json!({"synthetic": "not searched"})),
            json!({
                "freed_bytes":0,"busy":false,"complete":true,"observed_at":123,"refused_count":1
            })
        );
        assert_eq!(
            maintenance_receipt(Err(anyhow::anyhow!("fixture read failed"))),
            json!({"scan_failed":true})
        );
    }

    #[test]
    fn disk_receipt_distinguishes_fresh_failed_and_cached_readings() {
        let at = now();
        let stale = at.saturating_sub(120);
        let sample = json!({
            "disk_total_bytes":128 * GIB,"disk_free_bytes":9 * GIB,
            "disk_available_bytes":29 * GIB,"disk_pressure":"normal","observed_at":at
        });
        let report = |fresh: bool, failed: bool| {
            let mut sample = sample.clone();
            if !fresh {
                sample["observed_at"] = json!(stale);
            }
            json!({"sample":sample,"fresh":fresh,"scan_failed":failed})
        };
        let view = |disk: Value| {
            json!({
                "disk":disk,"forecast":{"bytes_per_hour":GIB,"full_at":now() + 3600}
            })
        };
        let current = disk_receipt(&report(true, false), false);
        assert_eq!(current["observed_at"], at);
        assert_eq!(current["fresh"], true);
        let text = page(LOCAL, &view(current), None, false).unwrap();
        let available = format!("{} of {} available", size(29 * GIB), size(128 * GIB));
        assert!(text.contains(available.as_str()));
        assert!(text.contains("It fills by"));
        assert!(!text.contains("Last disk reading"));

        for (row, fallback, reason) in [
            (report(false, false), false, ""),
            (report(false, true), false, "latest machine sample failed"),
            (report(true, false), true, "latest report failed"),
        ] {
            let disk = disk_receipt(&row, fallback);
            let observed = if fallback { at } else { stale };
            assert_eq!(disk["observed_at"], observed);
            assert_eq!(disk["fresh"], false);
            let text = page(LOCAL, &view(disk), None, false).unwrap();
            assert!(text.contains("Last disk reading (not current)"));
            assert!(text.contains("Observed "));
            if reason.is_empty() {
                assert!(!text.contains("failed"));
            } else {
                assert!(text.contains(reason));
            }
            assert!(text.contains("Last disk forecast is not current"));
            assert!(!text.contains("It fills by"));
        }

        let disk = disk_receipt(
            &json!({"sample":null,"fresh":false,"scan_failed":true}),
            false,
        );
        assert_eq!(disk["fresh"], false);
        assert!(
            page(LOCAL, &view(disk), None, false)
                .unwrap()
                .contains("Its disk could not be read")
        );
    }

    #[test]
    fn a_sweep_frees_what_is_missing_and_nothing_while_there_is_plenty() {
        let need = |available: u64, free: u64, pressure| {
            let (total, free, available) = (1000 * GIB, free * GIB, available * GIB);
            let disk = Disk {
                what: What::Home,
                total,
                free,
                available,
                pressure,
            };
            (disk.need() / GIB, disk.short().1 / GIB)
        };
        assert_eq!(need(30, 1, Pressure::Normal).0, 0);
        assert_eq!(need(15, 15, Pressure::Elevated), (25, 2));
        assert_eq!(need(4, 4, Pressure::Critical), (36, 10));
        // Much would come back, but next to nothing is free at once.
        assert_eq!(need(300, 1, Pressure::Critical), (3, 2));
        assert_eq!(need(4, 4, Pressure::Unknown).0, 0);
    }

    #[test]
    fn what_grew_is_told_since_an_earlier_look_of_the_last_day() {
        let look = |minute: u64, bytes: u64| -> Look {
            let kind = json!({"items":1,"bytes":bytes,"removable":9,"freed":1});
            serde_json::from_value(
                json!({"version":1,"observed_at":minute * 60,"complete":true,
                "busy":false,"refused":{},"kinds":{"checks":kind}}),
            )
            .unwrap()
        };
        let mut last = look(0, 100);
        assert!(last.grew().is_empty());
        for (minute, bytes, since, grew) in [
            (5, 111, 0, 11),
            (50, 151, 0, 51),
            // Nobody looked for hours.
            (500, 141, 50, -10),
            (501, 142, 50, -9),
        ] {
            let mut next = look(minute, bytes);
            next.compare(last);
            assert_eq!(next.before.as_ref().unwrap().0, since * 60);
            assert_eq!(next.grew()["checks"], grew);
            last = next;
        }
        // A shift that never ends must not compare with last week.
        for minute in (510..3000).step_by(30) {
            let mut next = look(minute, 100);
            next.compare(last);
            assert!(next.before.as_ref().unwrap().0 + 86_400 + 1800 > minute * 60);
            last = next;
        }
        // What could not be read before did not grow.
        let mut wider = look(3010, 500);
        wider.compare(serde_json::from_value(json!({"version":1,"observed_at":3000 * 60,
            "complete":true,"busy":false,"refused":{"/tmp/old":"was not measured in full"},"kinds":{}}))
        .unwrap());
        assert!(wider.before.is_none());
        // A clock that stepped back does not compare with a later look.
        let mut earlier = look(100, 100);
        earlier.compare(last);
        assert!(earlier.before.is_none());
        let mut high = look(0, 100);
        high.observed_at = u64::MAX;
        assert!(high.validate().is_err());
        let mut same = look(0, 100);
        same.observed_at = u64::MAX;
        high.compare(same);
        let mut again = look(0, 100);
        again.observed_at = u64::MAX;
        again.compare(high);
        assert_eq!(again.before.as_ref().unwrap().0, u64::MAX);
    }
}
