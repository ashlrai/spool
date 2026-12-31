//! The part of a shift that watches the disks of its computers. It frees space
//! when it gets short, and holds new jobs back where that did not help.
use super::{Disk, folder::base, name, place, size, tidy};
use crate::{
    Permissions,
    fleet::LOCAL,
    health,
    spec::{Map, Pool},
    store::save,
};
use anyhow::Result;
use serde::Serialize;
use std::{
    cell::Cell,
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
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
}

type Holds = Arc<Mutex<Map<Hold>>>;

/// Watches until it is dropped. A sweep that still runs then ends by itself.
#[derive(Default)]
pub(crate) struct Keeper {
    holds: Holds,
    stop: Vec<Sender<()>>,
}

impl Keeper {
    pub(crate) fn shift(
        pool: &Pool,
        permissions: &Permissions,
        state: &Path,
        file: PathBuf,
    ) -> Self {
        let mut keeper = Self::default();
        let _ = save(&file, &Map::<Hold>::new());
        if trial(state) {
            return keeper;
        }
        let hosts = std::iter::once(LOCAL.to_owned()).chain(health::peers(pool, permissions));
        let first = watch_disks(hosts, |host, known| {
            let (stop, stopped) = mpsc::channel();
            keeper.stop.push(stop);
            let watch = Watch {
                pool: pool.clone(),
                state: state.to_owned(),
                file: file.clone(),
                host,
                holds: keeper.holds.clone(),
                unsaved: Cell::new(false),
            };
            thread::spawn(move || watch.run(&stopped, Some(known)));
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
    let temps = [std::env::temp_dir(), base()];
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
}

impl Watch {
    fn run(&self, stopped: &Receiver<()>, mut known: Option<Sender<()>>) {
        let disk_only = || crate::compute::local_disk(&self.pool);
        let mut first = (self.host == LOCAL).then(disk_only).flatten();
        if let Some(disk) = first.as_ref() {
            self.judge(Some(disk), None);
            known.take();
        }
        let measure = || Disk::read(&self.pool, &self.state, &self.host);
        let read = || measure().or_else(|| (self.host == LOCAL).then(disk_only).flatten());
        let mut next = Instant::now();
        // What a sweep saw that did not help enough, or that it failed.
        let mut found = None;
        // Another sweep was at work, so the next one waits for its time.
        let mut busy = false;
        loop {
            let first = first.take();
            let disk = first.map_or_else(read, |disk| measure().or(Some(disk)));
            let mut full = self.judge(disk.as_ref(), found.as_ref());
            if !full {
                found = None;
                busy = false;
            }
            known.take();
            if Instant::now() >= next || full && found.is_none() && !busy {
                let began = Instant::now();
                let look = tidy(&self.pool, &self.state, &self.host, disk.as_ref());
                // Reading millions of files must not become the work itself.
                next = Instant::now() + SWEEP.max(began.elapsed() * 10);
                // Settle a hold, and try a missing disk again after the sweep.
                if full || disk.is_none() {
                    busy = look.as_ref().is_ok_and(|look| look.busy);
                    if !busy {
                        found = Some(look.map(|look| look.takes()));
                    }
                    let fresh = read();
                    let last = first.filter(Disk::full).and(disk).filter(Disk::full);
                    full = self.judge(fresh.as_ref().or(last.as_ref()), found.as_ref());
                    if !full {
                        found = None;
                        busy = false;
                    }
                }
            }
            if stopped.recv_timeout(look(full)) != Err(RecvTimeoutError::Timeout) {
                return;
            }
        }
    }

    /// Hold new jobs back from a full disk, and let go when there is room.
    /// Without a reading the hold stays as it is.
    fn judge(&self, disk: Option<&Disk>, takes: Option<&Result<String>>) -> bool {
        let mut holds = self.holds.lock().expect("disk holds");
        let old = holds.get(&self.host);
        let mut full = old.is_some();
        let mut needs_save = self.unsaved.get();
        if let Some(disk) = disk {
            full = disk.full() || full && !disk.roomy();
            let new = full.then(|| hold(&self.host, disk, takes));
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

/// Why no job starts there. `takes` is known after a sweep, and an error when it failed.
fn hold(host: &str, disk: &Disk, takes: Option<&Result<String>>) -> Hold {
    let (left, enough) = disk.short();
    let start = format!("The disk of {} has {} left", name(host), size(left));
    let Some(takes) = takes else {
        return Hold {
            status: "cleaning",
            words: format!("{start}. Spool is making room, and new jobs wait for that."),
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
    Hold {
        status: "full",
        words,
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
        }
    }

    #[test]
    fn unchanged_full_disk_hold_is_not_rewritten() {
        let dir = tempfile::tempdir().unwrap();
        let watch = watch(dir.path());
        let disk = Disk {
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
}
