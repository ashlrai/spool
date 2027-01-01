//! The part of a shift that watches the disks of its computers. It frees space
//! when it gets short, and holds new jobs back where that did not help.
use super::{Disk, Look, What, folder::base, name, place, size, tidy};
use crate::{
    Permissions,
    fleet::LOCAL,
    health,
    spec::{Map, Pool, read},
    store::{now, save},
};
use anyhow::Result;
use serde::Serialize;
use serde_json::Value;
use std::{
    cell::Cell,
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    time::{Duration, Instant},
};

const LOOK: Duration = Duration::from_secs(60);
const SWEEP: Duration = Duration::from_secs(300);
/// Wait for the first disk readings before starting jobs.
const FIRST: Duration = Duration::from_secs(15);

/// Check a held disk six times a minute so jobs can resume sooner.
fn look(held: bool) -> Duration {
    let test = std::env::var("SPOOL_TEST_DISK_LOOK").ok();
    let test = test.filter(|_| cfg!(debug_assertions));
    let ms = test.and_then(|ms| ms.parse().ok());
    let interval = ms.map_or(LOOK, Duration::from_millis);
    if held {
        (interval / 6).max(Duration::from_millis(1))
    } else {
        interval
    }
}

#[derive(PartialEq, Serialize)]
struct Hold {
    status: &'static str,
    words: String,
    /// When it began, so that a disk that is full again is news again.
    since: u64,
    /// Which of its disks is full.
    #[serde(skip)]
    what: What,
}

type Holds = Arc<Mutex<Map<Hold>>>;

/// What a watcher waits for between two looks.
enum Event {
    Over,
    Swept(Result<Look>),
}

/// Watches until it is dropped. A sweep that still runs then ends by itself.
#[derive(Default)]
pub(crate) struct Keeper {
    holds: Holds,
    stop: Vec<Sender<Event>>,
}

impl Drop for Keeper {
    fn drop(&mut self) {
        for watcher in &self.stop {
            let _ = watcher.send(Event::Over);
        }
    }
}

impl Keeper {
    pub(crate) fn shift(
        pool: &Pool,
        permissions: &Permissions,
        state: &Path,
        file: PathBuf,
    ) -> Self {
        let mut keeper = Self::default();
        let before: Value = read(&file).unwrap_or_default();
        let _ = save(&file, &Map::<Hold>::new());
        if trial(state) {
            return keeper;
        }
        let hosts = std::iter::once(LOCAL.to_owned()).chain(health::peers(pool, permissions));
        let first = watch_disks(hosts, |host, known| {
            let (tell, events) = mpsc::channel();
            keeper.stop.push(tell.clone());
            let watch = Watch {
                pool: pool.clone(),
                state: state.to_owned(),
                file: file.clone(),
                before: Cell::new(before[&host]["since"].as_u64()),
                host,
                holds: keeper.holds.clone(),
                unsaved: Cell::new(false),
            };
            crate::transport::apart(move || watch.run(&tell, &events, Some(known)));
        });
        let _ = first.recv_timeout(FIRST);
        keeper
    }

    /// Whether room is being made where jobs wait for it.
    pub(crate) fn cleaning(&self) -> bool {
        let holds = self.holds.lock().expect("disk holds");
        holds.values().any(|hold| hold.status == "cleaning")
    }

    /// The computers that get no new job.
    pub(crate) fn full(&self) -> BTreeSet<String> {
        self.holds
            .lock()
            .expect("disk holds")
            .keys()
            .cloned()
            .collect()
    }
}

fn watch_disks(
    hosts: impl IntoIterator<Item = String>,
    mut start: impl FnMut(String, Sender<()>),
) -> Receiver<()> {
    let (known, first) = mpsc::channel();
    for host in hosts {
        start(host, known.clone());
    }
    first
}

/// A factory in a temp folder is a trial. It leaves this computer's caches alone.
/// A Mac has two of them, and a program that hears of neither can lie in both.
pub(crate) fn trial(state: &Path) -> bool {
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_owned());
    let temps = [crate::storage::temp(), base()];
    temps.iter().any(|temp| real(state).starts_with(real(temp)))
}

struct Watch {
    pool: Pool,
    state: PathBuf,
    file: PathBuf,
    host: String,
    holds: Holds,
    // Each watcher retries its own failed write, even if another has since saved.
    unsaved: Cell<bool>,
    /// Since when it was full in the shift before. It still is if the first look says so.
    before: Cell<Option<u64>>,
}

impl Watch {
    fn run(&self, tell: &Sender<Event>, events: &Receiver<Event>, mut known: Option<Sender<()>>) {
        let disk_only = || crate::compute::local_disk(&self.pool);
        let mut first = (self.host == LOCAL).then(disk_only).flatten();
        if first.is_some() {
            self.judge(self.fullest(first).as_ref(), None);
            known.take();
        }
        let measure = || Disk::read(&self.pool, &self.state, &self.host);
        let read = || measure().or_else(|| (self.host == LOCAL).then(disk_only).flatten());
        let mut next = Instant::now();
        // When the sweep that is at work began, and whether that was for a full disk.
        let mut sweep: Option<(Instant, bool)> = None;
        // What a sweep saw that did not help enough, or that it failed.
        let mut found = None;
        // Another sweep was at work, so the next one waits for its time.
        let mut busy = false;
        // What was known before a sweep, if nothing can be read after it.
        let mut before = None;
        loop {
            let first = first.take();
            let disk = first.map_or_else(read, |disk| measure().or(Some(disk)));
            let disk = disk.or(before.take());
            let full = self.judge(self.fullest(disk).as_ref(), found.as_ref());
            if !full {
                found = None;
                busy = false;
            }
            known.take();
            let due = Instant::now() >= next || full && found.is_none() && !busy;
            if due && sweep.is_none() {
                sweep = Some((Instant::now(), full));
                self.sweep(disk, tell.clone());
            }
            let until = Instant::now() + look(full);
            loop {
                let left = until.saturating_duration_since(Instant::now());
                let look = match events.recv_timeout(left) {
                    Ok(Event::Swept(look)) => look,
                    Err(RecvTimeoutError::Timeout) => break,
                    Ok(Event::Over) | Err(RecvTimeoutError::Disconnected) => return,
                };
                let (began, for_full) = sweep.take().expect("a sweep was at work");
                // Reading millions of files must not become the work itself.
                next = Instant::now() + SWEEP.max(began.elapsed() * 10);
                // Settle a hold, and try a missing disk again after the sweep. One that filled
                // up meanwhile gets a sweep that knows of it.
                if full || disk.is_none() {
                    if for_full || !full {
                        busy = look.as_ref().is_ok_and(|look| look.busy);
                        if !busy {
                            found = Some(look.map(|look| look.takes()));
                        }
                    }
                    before = disk.filter(Disk::full);
                    break;
                }
            }
        }
    }

    /// Make room beside the looks, because that can take minutes and a disk fills faster.
    fn sweep(&self, disk: Option<Disk>, tell: Sender<Event>) {
        let (pool, state, host) = (self.pool.clone(), self.state.clone(), self.host.clone());
        crate::transport::apart(move || {
            let _ = tell.send(Event::Swept(tidy(&pool, &state, &host, disk.as_ref())));
        });
    }

    /// The disk that decides, of the home folder and, on this computer, of the factory and
    /// the temp folder. Those can lie on others.
    fn fullest(&self, home: Option<Disk>) -> Option<Disk> {
        if self.host != LOCAL {
            return home;
        }
        let holds = self.holds.lock().expect("disk holds");
        let held = holds.get(&self.host).map(|hold| hold.what);
        drop(holds);
        let all: Vec<_> = home.into_iter().chain(Disk::others(&self.state)).collect();
        pick(&all, held).or(home)
    }

    /// Hold new jobs back from a full disk, and let go when there is room.
    /// Without a reading the hold stays as it is.
    fn judge(&self, disk: Option<&Disk>, takes: Option<&Result<String>>) -> bool {
        let mut holds = self.holds.lock().expect("disk holds");
        let old = holds.get(&self.host);
        let mut full = old.is_some();
        let mut needs_save = self.unsaved.get();
        if let Some(disk) = disk {
            let same = old.is_some_and(|hold| hold.what == disk.what);
            full = disk.full() || same && !disk.roomy();
            let before = self.before.take();
            let since = old.map(|hold| hold.since).or(before).unwrap_or_else(now);
            let new = full.then(|| hold(&self.host, disk, takes, since));
            if new.as_ref() != old {
                match new {
                    Some(hold) => holds.insert(self.host.clone(), hold),
                    None => holds.remove(&self.host),
                };
                needs_save = true;
            }
        }
        // A full disk may have had no room for the file on the first try.
        if needs_save || full && !self.file.exists() {
            self.unsaved.set(save(&self.file, &*holds).is_err());
        }
        full
    }
}

/// The fullest disk of those that have no room, or the one that was full and has not enough yet.
fn pick(all: &[Disk], held: Option<What>) -> Option<Disk> {
    let share = |disk: &&Disk| u128::from(disk.free) * 10_000 / u128::from(disk.total);
    let full = all.iter().filter(|disk| disk.full()).min_by_key(share);
    let short = || all.iter().find(|d| Some(d.what) == held && !d.roomy());
    full.or_else(short).copied()
}

/// Why a disk without room can look as if it had some.
pub(super) const MANY: &str = " If `df` shows room there, it holds as many files as it can. \
                               Then folders with many small files have to go.";

/// Why no job starts there. `takes` is known after a sweep, and an error when it failed.
fn hold(host: &str, disk: &Disk, takes: Option<&Result<String>>, since: u64) -> Hold {
    let (left, enough) = disk.short();
    let start = match disk.what {
        What::Home => format!("The disk of {}", name(host)),
        other => format!("The {}", other.name()),
    };
    let start = match left {
        0 => format!("{start} has no room for another file"),
        _ => format!("{start} has {} left", size(left)),
    };
    let what = disk.what;
    let Some(takes) = takes else {
        return Hold {
            status: "cleaning",
            words: format!("{start}. Spool is making room, and new jobs wait for that."),
            since,
            what,
        };
    };
    let result = if takes.is_ok() {
        "did not help enough"
    } else {
        "failed"
    };
    let mut words = format!(
        "{start}, and cleaning {result}. New jobs wait there until it has {}.",
        size(enough)
    );
    match takes {
        // What it found lies mostly on the disk of the home folder.
        _ if what != What::Home => words += " Move or delete files there yourself.",
        Ok(takes) if takes.is_empty() => {
            words += " Spool found nothing large to remove. Move or delete files there yourself.";
        }
        Ok(takes) => {
            words += &format!(
                " What takes the space: {takes}. Run spool storage{} to see what can go.",
                place(host)
            );
        }
        Err(_) => words += " Check the connection and Python there.",
    }
    if left == 0 {
        words += MANY;
    }
    Hold {
        status: "full",
        words,
        since,
        what,
    }
}

#[cfg(test)]
mod tests {
    use super::{super::GIB, *};
    use crate::compute::Pressure;
    use serde_json::json;
    use std::fs;

    #[test]
    fn the_first_disk_reading_barrier_waits_for_peers_too() {
        let mut pending = Map::new();
        let first = watch_disks(
            [LOCAL.into(), "studio".into(), "lab".into()],
            |host, ready| {
                pending.insert(host, ready);
            },
        );
        for host in [LOCAL, "studio"] {
            drop(pending.remove(host).unwrap());
            assert_eq!(first.try_recv(), Err(mpsc::TryRecvError::Empty));
        }
        drop(pending.remove("lab").unwrap());
        assert_eq!(first.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }

    fn watch(dir: &Path) -> Watch {
        let pool = json!({"version":1,"default":"","groups":{},"resources":{},"actions":{}});
        Watch {
            pool: serde_json::from_value(pool).unwrap(),
            state: dir.into(),
            file: dir.join("storage.json"),
            host: "studio".into(),
            holds: Holds::default(),
            unsaved: Cell::new(false),
            before: Cell::default(),
        }
    }

    #[test]
    fn unchanged_full_disk_hold_is_not_rewritten() {
        let dir = tempfile::tempdir().unwrap();
        let watch = watch(dir.path());
        let disk = Disk {
            what: What::Home,
            total: 1000 * GIB,
            free: GIB,
            available: GIB,
            pressure: Pressure::Critical,
        };
        let swept = Ok(String::new());
        let judge = || watch.judge(Some(&disk), Some(&swept));
        assert!(judge());
        let original = fs::read_to_string(&watch.file).unwrap();
        fs::write(&watch.file, "marker").unwrap();
        assert!(judge());
        assert_eq!(fs::read_to_string(&watch.file).unwrap(), "marker");

        fs::remove_file(&watch.file).unwrap();
        assert!(judge());
        assert_eq!(fs::read_to_string(&watch.file).unwrap(), original);
    }

    #[test]
    fn a_failed_disk_status_save_is_retried() {
        let dir = tempfile::tempdir().unwrap();
        let watch = watch(dir.path());
        let saved = dir.path().join("old.json");
        let status = || fs::read_to_string(&watch.file).unwrap();
        let judge = |free, pressure| {
            let disk = Disk {
                what: What::Home,
                total: 1000 * GIB,
                free,
                available: free,
                pressure,
            };
            watch.judge(Some(&disk), None)
        };
        assert!(judge(GIB, Pressure::Critical));
        let holds: serde_json::Value = serde_json::from_str(&status()).unwrap();
        assert_eq!(holds[&watch.host]["status"], "cleaning");

        // A nonempty directory cannot be replaced by the new status file.
        fs::rename(&watch.file, &saved).unwrap();
        fs::create_dir(&watch.file).unwrap();
        fs::write(watch.file.join("block"), "").unwrap();
        assert!(!judge(11 * GIB, Pressure::Normal));
        assert!(watch.holds.lock().unwrap().is_empty());

        fs::remove_dir_all(&watch.file).unwrap();
        fs::rename(&saved, &watch.file).unwrap();
        assert!(!watch.judge(None, None));
        assert_eq!(status(), "{}");

        fs::write(&watch.file, "marker").unwrap();
        assert!(!judge(11 * GIB, Pressure::Normal));
        assert_eq!(status(), "marker");
    }

    #[test]
    fn a_full_disk_lets_go_when_there_is_room_to_spare_and_not_for_want_of_a_reading() {
        let dir = tempfile::tempdir().unwrap();
        let watch = watch(dir.path());
        let swept = Ok(String::new());
        let judge = |available: u64, pressure, takes| {
            let (total, free) = (1000 * GIB, available * GIB);
            let disk = Disk {
                what: What::Home,
                total,
                free,
                available: free,
                pressure,
            };
            watch.judge(Some(&disk), takes)
        };
        let told = || fs::read_to_string(&watch.file).unwrap_or_default();
        assert!(!watch.judge(None, None));
        // Short of room, but not full.
        assert!(!judge(8, Pressure::Elevated, None));
        assert_eq!(told(), "");
        assert!(judge(4, Pressure::Critical, None));
        assert!(told().contains("cleaning") && told().contains("The disk of studio has 4.3 GB"));
        assert!(watch.judge(None, None) && judge(8, Pressure::Elevated, Some(&swept)));
        assert!(told().contains("until it has 10.7 GB. Spool found nothing"));
        assert!(!judge(11, Pressure::Elevated, None));
        assert_eq!(told(), "{}");
        assert!(!watch.judge(None, None));
    }

    #[test]
    fn a_disk_that_is_full_again_says_since_when() {
        let dir = tempfile::tempdir().unwrap();
        let mut watch = watch(dir.path());
        let judge = |watch: &Watch, left: u64| {
            let disk = Disk {
                what: What::Home,
                total: 1000 * GIB,
                free: left * GIB,
                available: left * GIB,
                pressure: Pressure::Unknown,
            };
            watch.judge(Some(&disk), None);
            let holds = watch.holds.lock().unwrap();
            holds.get("studio").map(|hold| hold.since)
        };
        // It was full when the shift before this one ended, and still is.
        watch.before = Cell::new(Some(5));
        assert_eq!(judge(&watch, 1), Some(5));
        assert_eq!(judge(&watch, 1), Some(5));
        assert_eq!(judge(&watch, 20), None);
        let began = now();
        assert!(judge(&watch, 1).unwrap() >= began);
        // Somebody made room between the two shifts.
        watch.holds = Holds::default();
        watch.before = Cell::new(Some(5));
        assert_eq!(judge(&watch, 20), None);
        assert!(judge(&watch, 1).unwrap() >= began);
    }

    #[test]
    fn the_disk_of_the_factory_or_for_temporary_files_holds_jobs_too() {
        const MIB: u64 = 1 << 20;
        let dir = tempfile::tempdir().unwrap();
        let mut watch = watch(dir.path());
        watch.host = LOCAL.into();
        let disk = |what, total: u64, free: u64| {
            let pressure = match what {
                What::Home => Pressure::Elevated,
                _ => Pressure::Unknown,
            };
            Disk {
                what,
                total,
                free,
                available: free,
                pressure,
            }
        };
        let swept = Ok("much".to_owned());
        let judge = |home: u64, factory: u64, temp: u64| {
            let all = [
                disk(What::Home, 1000 * GIB, home * GIB),
                disk(What::Factory, 100 * GIB, factory * MIB),
                // In memory.
                disk(What::Temp, 4 * GIB, temp * MIB),
            ];
            let held = watch.holds.lock().unwrap().get(LOCAL).map(|hold| hold.what);
            watch.judge(pick(&all, held).or(Some(all[0])).as_ref(), Some(&swept))
        };
        let told = || fs::read_to_string(&watch.file).unwrap_or_default();
        // A small folder in memory works well with little left, and so does a disk that only
        // holds the factory.
        assert!(!judge(8, 600, 50));
        assert!(judge(8, 400, 50));
        assert!(told().contains("The disk with the folder of this factory has 419.4 MB left"));
        assert!(told().contains("until it has 1.1 GB. Move or delete files there yourself."));
        // It needs some more before it lets go. The home folder has not to be roomy for that.
        assert!(judge(8, 900, 50));
        assert!(!judge(8, 1100, 50));
        assert_eq!(told(), "{}");
        // The fullest one is named.
        assert!(judge(1, 1100, 10));
        assert!(
            told().contains("The disk of this computer has 1.1 GB left"),
            "{}",
            told()
        );
        assert!(judge(8, 1100, 10));
        assert!(told().contains("The disk for temporary files has 10.5 MB left"));
        assert!(!judge(8, 1100, 90));
    }

    #[test]
    fn a_disk_is_measured_by_the_folder_on_it() {
        let dir = tempfile::tempdir().unwrap();
        let disk = Disk::under(What::Factory, dir.path()).unwrap();
        assert!(disk.total > disk.free && disk.free > 0);
        assert!(Disk::under(What::Factory, &dir.path().join("none")).is_none());
    }
}
