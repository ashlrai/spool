//! How much of this computer Spool takes. Work that nobody waits for gives way
//! to what the person does. And of the checks and builds of all Spool programs
//! here, only as many run at once as there is room for.
use crate::{
    spec::read,
    store::{self, cache, held, home, save},
};
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    cell::Cell,
    collections::BTreeMap,
    fs::{self, File},
    io::{IsTerminal, stderr, stdin, stdout},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

/// Tells a program that Spool starts for a check how many cores it may keep busy.
/// A Spool in it uses these, and waits for nobody.
const GIVEN: &str = "SPOOL_CORES";

/// The cores this program has for itself. With 0 it shares them with all other
/// Spool programs here. Unit tests leave those alone.
static OWN: AtomicUsize = AtomicUsize::new(if cfg!(test) { 1 } else { 0 });

thread_local!(static MINE: Cell<usize> = const { Cell::new(0) });

/// Called once and before any other thread starts, because Linux counts the
/// priority for each. A `shift` goes on by itself. For other `work` somebody
/// can wait, and then a terminal shows it. A computer for CI does nothing else.
pub(crate) fn begin(shift: bool, work: bool) {
    let given = std::env::var(GIVEN)
        .ok()
        .and_then(|n| n.trim().parse().ok())
        .filter(|&n| n > 0);
    let terminal = || stdin().is_terminal() || stdout().is_terminal() || stderr().is_terminal();
    let ci = || {
        std::env::var_os("CI").is_some_and(|value| {
            value.to_str().is_none_or(|value| {
                let value = value.trim();
                !value.is_empty() && value != "0" && !value.eq_ignore_ascii_case("false")
            })
        })
    };
    let watched = || terminal() || ci();
    if given.is_none() && (shift || work && !watched()) {
        give_way();
    } else {
        own(given.unwrap_or_else(all));
    }
}

/// Use this many cores and wait for nobody.
pub(crate) fn own(cores: usize) {
    OWN.store(cores, Ordering::Relaxed);
}

/// Let everything else go first. What this program starts inherits it.
fn give_way() {
    // Measured on a full Mac: with 5, what a person does is as fast as with 10,
    // and checks get twice as much done. In the background class of macOS, they
    // can take fifty times as long.
    #[cfg(unix)]
    // SAFETY: both take plain numbers and concern only this program.
    unsafe {
        if libc::getpriority(libc::PRIO_PROCESS, 0) < 5 {
            libc::setpriority(libc::PRIO_PROCESS, 0, 5);
        }
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{
            BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess, GetPriorityClass,
            NORMAL_PRIORITY_CLASS, SetPriorityClass,
        };
        // SAFETY: the handle of this program is always valid and never closed.
        unsafe {
            let me = GetCurrentProcess();
            if GetPriorityClass(me) == NORMAL_PRIORITY_CLASS {
                SetPriorityClass(me, BELOW_NORMAL_PRIORITY_CLASS);
            }
        }
    }
}

pub(crate) fn all() -> usize {
    thread::available_parallelism().map_or(4, |n| n.get())
}

/// Where the person's own number is. Without one, a quarter stays free.
fn setting() -> Result<PathBuf> {
    Ok(home()?.join("cores.json"))
}

fn allowed() -> usize {
    let said = setting().and_then(|file| read(&file)).ok();
    said.unwrap_or(all() - all() / 4).clamp(1, all())
}

/// Zero goes back to the usual share.
pub(crate) fn allow(cores: usize) -> Result<()> {
    let file = setting()?;
    if cores > 0 {
        fs::create_dir_all(file.parent().expect("a file in a folder"))?;
        save(&file, &cores)?;
    } else if file.exists() {
        fs::remove_file(file)?;
    }
    Ok(())
}

/// How many cores this program may keep busy.
pub(crate) fn jobs() -> usize {
    match OWN.load(Ordering::Relaxed) {
        0 => allowed(),
        own => own,
    }
}

/// Cores for one piece of work and all it starts, until this is dropped.
pub(crate) struct Turn {
    before: usize,
    _cores: Vec<File>,
}

impl Drop for Turn {
    fn drop(&mut self) {
        MINE.set(self.before);
    }
}

fn ready(cores: usize, shared: bool) -> Vec<File> {
    // Without a place for the locks, the work still has to be done.
    let turn = shared.then(|| {
        folder()
            .and_then(|dir| wait(&dir, cores, allowed, short))
            .ok()
    });
    while crate::crashes::closed() {
        thread::sleep(Duration::from_secs(1));
    }
    turn.flatten().unwrap_or_default()
}

/// Wait until there is room for work that keeps so many cores busy. A quarter of
/// them is a fair guess for a check that does not say.
pub(crate) fn take(cores: Option<usize>) -> Turn {
    let (before, mut locks) = (MINE.get(), vec![]);
    if before == 0 {
        let own = OWN.load(Ordering::Relaxed);
        let cores = cores.unwrap_or(if own > 0 { own } else { all() / 4 });
        locks = ready(cores, own == 0);
        MINE.set(cores.clamp(1, jobs()));
    }
    Turn {
        before,
        _cores: locks,
    }
}

pub(crate) fn proof_cores(parallel: bool) -> Option<usize> {
    let available = if OWN.load(Ordering::Relaxed) == 0 {
        jobs().div_ceil(2)
    } else {
        jobs()
    };
    (parallel && available >= 2).then_some(2)
}

pub(crate) fn take_proof(parallel: bool) -> Turn {
    take(proof_cores(parallel))
}

/// How many of these can have a turn at the same time.
pub(crate) fn proofs(parallel: bool) -> usize {
    let each = proof_cores(parallel).unwrap_or(all() / 4);
    (all() / each.max(1)).max(4)
}

/// Wait like `take`, for work that another computer may do meanwhile. None when
/// it did.
pub(crate) fn take_unless(cores: usize, gone: impl Fn() -> bool) -> Option<Turn> {
    if MINE.get() > 0 || OWN.load(Ordering::Relaxed) > 0 {
        return Some(take(Some(cores)));
    }
    // Another computer may already have done the work. Then no wait starts.
    if gone() {
        return None;
    }
    // It keeps its place in the line. If it comes for nobody, it is given back at once.
    let (tell, told) = mpsc::channel();
    thread::spawn(move || {
        let _ = tell.send(ready(cores, true));
    });
    let locks = loop {
        match told.recv_timeout(Duration::from_millis(100)) {
            Err(mpsc::RecvTimeoutError::Timeout) if gone() => return None,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            other => break other.unwrap_or_default(),
        }
    };
    MINE.set(cores.clamp(1, jobs()));
    Some(Turn {
        before: 0,
        _cores: locks,
    })
}

/// Whether this computer has no room for more work: some of it waits for cores, or
/// more programs want to run than there are cores. A program with cores of its own
/// does not ask for the others.
pub(crate) fn crowded() -> bool {
    if OWN.load(Ordering::Relaxed) > 0 {
        return false;
    }
    if taken("door") {
        return true;
    }
    #[cfg(unix)]
    {
        let mut load = [0.0];
        // SAFETY: there is room for the one number that is asked for.
        unsafe { libc::getloadavg(load.as_mut_ptr(), 1) == 1 && load[0] > all() as f64 }
    }
    #[cfg(not(unix))]
    false
}

/// What a program hears that starts in a turn, so that it takes no other one.
pub(crate) fn given() -> Option<(&'static str, String)> {
    let mine = MINE.get();
    (mine > 0).then(|| (GIVEN, mine.to_string()))
}

fn folder() -> Result<PathBuf> {
    Ok(cache()?.join("cores"))
}

/// Opens the file a core is locked with. In a test, each opening is counted.
fn lock_file(path: &Path) -> std::io::Result<File> {
    #[cfg(test)]
    OPENED
        .lock()
        .unwrap()
        .entry(path.to_path_buf())
        .and_modify(|n| *n += 1)
        .or_insert(1);
    store::lock_file(path)
}

/// In a test, how often each lock file was opened.
#[cfg(test)]
static OPENED: std::sync::Mutex<BTreeMap<PathBuf, usize>> = std::sync::Mutex::new(BTreeMap::new());

/// Every core has a lock file, and a lock ends with its program. Whoever waits
/// for some of them keeps the door closed, so the next one comes after, and work
/// for many cores is not passed by for ever.
fn wait(
    dir: &Path,
    cores: usize,
    allowed: impl Fn() -> usize,
    short: impl Fn() -> bool,
) -> Result<Vec<File>> {
    fs::create_dir_all(dir)?;
    let _door = store::wait(&dir.join("door"))?;
    // The locks this wait took, and the still open files of the cores that are
    // busy, so the next pass tries their locks again without opening them again.
    let (mut mine, mut open) = (BTreeMap::new(), BTreeMap::new());
    loop {
        let allowed = allowed();
        // One test that hangs must not keep all others from starting.
        let need = cores.clamp(1, allowed.div_ceil(2));
        let want = if short() { allowed } else { need };
        // A limit that shrank lets the files of the cores outside of it go. A
        // lock that is taken stays until the work ends, as it did before.
        open.retain(|n, _| *n < allowed);
        for n in 0..allowed {
            if mine.len() >= want {
                break;
            }
            if mine.contains_key(&n) {
                continue;
            }
            if let std::collections::btree_map::Entry::Vacant(entry) = open.entry(n) {
                entry.insert(lock_file(&dir.join(n.to_string()))?);
            }
            if open[&n].try_lock().is_ok() {
                mine.insert(n, open.remove(&n).expect("opened above"));
            }
        }
        // Whoever has all of them is alone, and waiting would free no memory.
        if mine.len() >= want {
            return Ok(mine.into_values().take(need).collect());
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// How much memory a program may take that is broken on purpose, and so can take all there is.
pub(crate) fn share() -> u64 {
    const MOST: u64 = 4 << 30;
    total().map_or(MOST, |all| (all / 4).min(MOST))
}

/// How much memory this computer has.
#[cfg(target_os = "macos")]
pub(crate) fn total() -> Option<u64> {
    let (mut all, mut size) = (0u64, size_of::<u64>());
    let (name, to) = (c"hw.memsize".as_ptr(), (&raw mut all).cast());
    // SAFETY: the name ends with a zero, and there is room for `size` bytes.
    let told = unsafe { libc::sysctlbyname(name, to, &mut size, std::ptr::null_mut(), 0) };
    (told == 0).then_some(all)
}

#[cfg(target_os = "linux")]
pub(crate) fn total() -> Option<u64> {
    let text = fs::read_to_string("/proc/meminfo").ok()?;
    Some(told(&text, "MemTotal:")? * 1024)
}

#[cfg(windows)]
pub(crate) fn total() -> Option<u64> {
    now().map(|now| now.ullTotalPhys)
}

/// What Linux says of this kind of memory, in kilobytes.
#[cfg(target_os = "linux")]
fn told(text: &str, name: &str) -> Option<u64> {
    let line = text.lines().find_map(|line| line.strip_prefix(name))?;
    line.split_whitespace().next()?.parse().ok()
}

#[cfg(windows)]
fn now() -> Option<windows_sys::Win32::System::SystemInformation::MEMORYSTATUSEX> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut now = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: the struct lives here and says how large it is.
    let told = unsafe { GlobalMemoryStatusEx(&mut now) };
    (told != 0).then_some(now)
}

/// Whether memory is so short that more work would only slow all of it down.
pub(crate) fn short() -> bool {
    memory().unwrap_or(false)
}

/// Whether nearly none is left, so that the system soon ends programs by itself. A Mac warns long
/// before: it packs what nobody uses, and a build that takes half of it goes on without harm.
#[cfg(any(unix, test))]
pub(crate) fn spent() -> bool {
    #[cfg(target_os = "macos")]
    return level().is_some_and(|level| pressed(level).1);
    #[cfg(not(target_os = "macos"))]
    short()
}

/// What this level of macOS says: whether memory is short, and whether nearly none is left. 1 is
/// normal, 2 a warning and 4 critical.
#[cfg(any(target_os = "macos", test))]
fn pressed(level: u32) -> (bool, bool) {
    (level > 1, level > 2)
}

#[cfg(target_os = "macos")]
fn memory() -> Option<bool> {
    level().map(|level| pressed(level).0)
}

#[cfg(target_os = "macos")]
fn level() -> Option<u32> {
    let (mut level, mut size) = (0u32, size_of::<u32>());
    let name = c"kern.memorystatus_vm_pressure_level".as_ptr();
    let to = (&raw mut level).cast();
    // SAFETY: the name ends with a zero, and there is room for `size` bytes.
    let told = unsafe { libc::sysctlbyname(name, to, &mut size, std::ptr::null_mut(), 0) };
    (told == 0).then_some(level)
}

#[cfg(target_os = "linux")]
fn memory() -> Option<bool> {
    let text = fs::read_to_string("/proc/meminfo").ok()?;
    Some(told(&text, "MemAvailable:")? < told(&text, "MemTotal:")? / 10)
}

#[cfg(windows)]
fn memory() -> Option<bool> {
    now().map(|now| now.dwMemoryLoad > 90)
}

fn taken(name: &str) -> bool {
    folder().is_ok_and(|dir| held(&dir.join(name)))
}

fn used() -> usize {
    (0..all()).filter(|n| taken(&n.to_string())).count()
}

/// How many cores the checks and builds of all Spool programs here leave for one more.
pub(crate) fn left() -> usize {
    match OWN.load(Ordering::Relaxed) {
        0 => allowed().saturating_sub(used()),
        own => own,
    }
}

/// What checks and builds of all Spool programs here take now, and what they leave.
pub(crate) fn report() -> Value {
    let allowed = allowed();
    json!({"cores_in_use":used(),"cores_allowed":allowed,"cores_left":all() - allowed,
        "work_waits":waits()})
}

/// Whether a check or a build already waits here because all of them are in use.
pub(crate) fn waits() -> bool {
    taken("door")
}

/// For whoever starts a check that shares the cores, before it can go on.
pub(crate) fn others() -> Option<String> {
    let used = used();
    (OWN.load(Ordering::Relaxed) == 0 && used > 0).then(|| {
        let allowed = allowed();
        format!(
            "Other checks here use {used} of {allowed} cores. These take turns with them. \
             Pass --jobs to skip the wait, or change the limit with `spool compute --cores`."
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn work_waits_for_cores_in_the_order_it_came_and_never_for_all_of_them() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let turn = |cores| wait(dir, cores, || 4, || false).unwrap();
        // Nothing takes more than half of what there is.
        let (mut first, mut second) = (turn(9), turn(2));
        assert_eq!((first.len(), second.len()), (2, 2));
        let (started, starts) = mpsc::channel();
        let nobody = || assert!(starts.recv_timeout(Duration::from_millis(300)).is_err());
        thread::scope(|scope| {
            for cores in [2, 1] {
                let started = started.clone();
                scope.spawn(move || started.send((cores, turn(cores))));
                nobody();
            }
            // One free core is enough for the last, but it is not its turn.
            first.pop();
            nobody();
            second.pop();
            let third = starts.recv().unwrap();
            assert_eq!(third.0, 2);
            nobody();
            drop(third);
            assert_eq!(starts.recv().unwrap().0, 1);
        });
    }

    #[test]
    fn short_memory_lets_nothing_start_beside_other_work() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let short = AtomicBool::new(true);
        let turn = || wait(dir, 1, || 4, || short.load(Ordering::Relaxed)).unwrap();
        // The first one starts all the same. Otherwise nothing ever would.
        let first = turn();
        let (started, starts) = mpsc::channel();
        thread::scope(|scope| {
            scope.spawn(|| started.send(turn().len()));
            assert!(starts.recv_timeout(Duration::from_millis(300)).is_err());
            short.store(false, Ordering::Relaxed);
            assert_eq!(starts.recv(), Ok(1));
        });
        drop(first);
        assert!(memory().is_some());
    }

    #[test]
    fn a_mac_that_only_warns_ends_no_build() {
        // A build took half of the memory of a runner, and ended with the first warning.
        assert_eq!(
            [1, 2, 4].map(pressed),
            [(false, false), (true, false), (true, true)]
        );
        assert!(!spent() || short());
    }

    /// `tests/cores.rs` shows it with whole programs, but needs a Unix shell.
    #[test]
    #[cfg(windows)]
    fn what_gives_way_passes_that_on() {
        give_way();
        let ask = "(Get-Process -Id $PID).PriorityClass";
        let mut shell = std::process::Command::new("powershell");
        let said = shell
            .args(["-NoProfile", "-Command", ask])
            .output()
            .unwrap();
        assert_eq!(said.stdout.trim_ascii(), b"BelowNormal");
    }

    #[test]
    fn a_program_started_in_a_turn_hears_how_many_cores_it_may_use() {
        let told = || {
            let show: &[&str] = if cfg!(windows) {
                &["cmd", "/c", "set"]
            } else {
                &["env"]
            };
            let show: Vec<_> = show.iter().map(|&arg| arg.to_owned()).collect();
            let here = std::env::temp_dir();
            let out = crate::transport::invoke(&show, &here, b"", 9000, 9000, &[]).unwrap();
            let out = String::from_utf8(out.stdout).unwrap();
            let line = out
                .lines()
                .find_map(|line| line.strip_prefix("SPOOL_CORES="));
            line.map(str::to_owned)
        };
        assert_eq!(told(), None);
        // This program has one core, so it can give no more.
        let turn = take(Some(8));
        assert_eq!(told().as_deref(), Some("1"));
        // Work inside other work takes nothing more, and gives nothing back.
        drop(take(None));
        assert_eq!(told().as_deref(), Some("1"));
        drop(turn);
        assert_eq!(told(), None);
    }

    #[test]
    fn waiting_for_cores_reuses_open_lock_files() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        // The only core there is is taken.
        let held = wait(dir, 1, || 1, || false).unwrap();
        let file = dir.join("0");
        let opens = || *OPENED.lock().unwrap().get(&file).unwrap_or(&0);
        let before = opens();
        let (started, starts) = mpsc::channel();
        thread::scope(|scope| {
            scope.spawn(|| started.send(wait(dir, 1, || 1, || false).unwrap().len()));
            // It polls at least three times while the core is taken.
            for _ in 0..1000 {
                if opens() > before {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(opens(), before + 1);
            thread::sleep(Duration::from_millis(350));
            assert!(starts.try_recv().is_err());
            drop(held);
            assert_eq!(starts.recv_timeout(Duration::from_secs(10)), Ok(1));
        });
        // The wait opened the lock file of the busy core exactly once.
        assert_eq!(opens() - before, 1);
    }

    #[test]
    fn wait_only_locks_the_cores_it_needs() {
        let dir = tempfile::tempdir().unwrap();
        let locks = wait(dir.path(), 1, || 32, || false).unwrap();
        assert_eq!(locks.len(), 1);
        let created = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .filter(|name| name != "door")
            .count();
        assert_eq!(created, 1);
    }
}
