use super::{End, Look, Output};
use anyhow::{Context, Result, ensure};
use std::cell::Cell;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Running groups that end with Spool, each with what is said of it below. A signal
/// handler may only read this and kill.
const SLOTS: usize = 512;
/// A check of `spool check`. It is asked to end before it is killed, because what it started
/// in a group of its own, such as a server or a browser, ends only by its hand.
const CHECK: i32 = 1 << 29;
/// It was asked already. To many programs a second time says that they shall not wait.
const ASKED: i32 = 1 << 28;
/// How long a check may take to end what it started.
const GRACE: Duration = Duration::from_secs(3);
static GROUPS: [AtomicI32; SLOTS] = [const { AtomicI32::new(0) }; SLOTS];
/// Commands that will be one of them but have no slot yet.
static STARTING: AtomicUsize = AtomicUsize::new(0);
static SIGNAL: AtomicI32 = AtomicI32::new(0);
static WATCHING: AtomicBool = AtomicBool::new(false);
/// How many have something to take back before a signal ends Spool.
static LINGERS: AtomicUsize = AtomicUsize::new(0);
/// Ctrl-C, a request to end, and a terminal that closes. Then what each did before.
const SIGNALS: [libc::c_int; 3] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP];
static BEFORE: [AtomicUsize; SIGNALS.len()] = [const { AtomicUsize::new(0) }; SIGNALS.len()];

/// Files that Spool may have open at a time. Each agent takes about seven, and a terminal on a
/// Mac gives 256. macOS takes no more than 10240.
const FILES: libc::rlim_t = 10_240;

/// Put right what Spool got from whoever started it. Once, before any other thread starts.
pub(crate) fn begin() {
    // SAFETY: plain numbers, and one struct that lives until both calls return.
    unsafe {
        // A program that ignores the end of its children hands that on. Then nobody hears how a
        // command ended.
        libc::signal(libc::SIGCHLD, libc::SIG_DFL);
        let mut files: libc::rlimit = std::mem::zeroed();
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut files) == 0 {
            let most = files.rlim_max.min(FILES);
            if files.rlim_cur < most {
                files.rlim_cur = most;
                libc::setrlimit(libc::RLIMIT_NOFILE, &files);
            }
        }
    }
}

thread_local! {
    static CHECKS: Cell<bool> = const { Cell::new(false) };
}

/// Held while a command starts that ends with Spool. A signal in between finds no slot
/// to kill, so whoever starts the command ends Spool then.
struct Starting;

impl Starting {
    fn now() -> Self {
        STARTING.fetch_add(1, Ordering::SeqCst);
        if interrupted() {
            // Spool may be gone before this one has a slot, so it must not start.
            STARTING.fetch_sub(1, Ordering::SeqCst);
            leave_if_interrupted();
            // Something is taken back first. This one is stopped as soon as it has a slot.
            STARTING.fetch_add(1, Ordering::SeqCst);
        }
        Self
    }
}

impl Drop for Starting {
    fn drop(&mut self) {
        STARTING.fetch_sub(1, Ordering::SeqCst);
        if interrupted() {
            stop_running(false);
        }
        leave_if_interrupted();
    }
}

fn remember(id: u32, check: bool) {
    let row = id as i32 | if check { CHECK } else { 0 };
    for slot in &GROUPS {
        if slot
            .compare_exchange(0, row, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            return;
        }
    }
}

/// The group in a slot.
fn number(row: i32) -> i32 {
    row & !(CHECK | ASKED)
}

fn forget(id: u32) {
    for slot in &GROUPS {
        let row = slot.load(Ordering::SeqCst);
        if number(row) == id as i32 {
            slot.store(0, Ordering::SeqCst);
        }
    }
}

/// Ask a check to end, once.
fn ask(slot: &AtomicI32, row: i32) {
    let asked = row | ASKED;
    if asked != row
        && slot
            .compare_exchange(row, asked, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    {
        // SAFETY: as below.
        unsafe { libc::killpg(number(row), libc::SIGTERM) };
    }
}

/// End every command that ends with Spool. No command can ignore this signal. Where
/// somebody stays to do that later, a check is only asked for now.
fn stop_running(now: bool) {
    for slot in &GROUPS {
        let row = slot.load(Ordering::SeqCst);
        if !now && row & CHECK != 0 {
            ask(slot, row);
        } else if number(row) > 1 {
            // SAFETY: the group was started with process_group(0), and its
            // leader is not forgotten until after wait.
            unsafe { libc::killpg(number(row), libc::SIGKILL) };
        }
    }
}

/// Wait until nothing in these groups works any more, but not for long.
fn give_time(groups: impl Fn() -> Vec<i32>) {
    let end = Instant::now() + GRACE;
    while groups().into_iter().any(works) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Whether a program of this group still works. One that has ended is there until whoever
/// started it takes note.
fn works(group: i32) -> bool {
    // SAFETY: signal 0 only asks whether the group is there. A Mac does not count those
    // that have ended.
    let there = unsafe { libc::killpg(group, 0) } == 0;
    there && !(cfg!(target_os = "linux") && only_ended(group).unwrap_or(false))
}

pub(super) fn interrupted() -> bool {
    SIGNAL.load(Ordering::SeqCst) != 0
}

/// Whether a signal came and what runs now still takes something back.
pub(super) fn lingers() -> bool {
    interrupted() && LINGERS.load(Ordering::SeqCst) > 0
}

/// `spool check` leaves with the code that a shell expects, everything else by the signal.
pub(super) fn leave_if_interrupted() {
    let signal = SIGNAL.load(Ordering::SeqCst);
    if signal == 0 || lingers() {
        return;
    }
    while STARTING.load(Ordering::SeqCst) > 0 {
        std::thread::sleep(Duration::from_millis(1));
    }
    stop_running(false);
    give_time(|| {
        let rows = GROUPS.iter().map(|slot| slot.load(Ordering::SeqCst));
        rows.filter(|row| row & CHECK != 0).map(number).collect()
    });
    stop_running(true);
    if WATCHING.load(Ordering::SeqCst) {
        std::process::exit(128 + signal);
    }
    end_by(signal)
}

/// End Spool as this signal would have without a check. Safe in a signal handler.
fn end_by(signal: libc::c_int) -> ! {
    let at = SIGNALS.iter().position(|known| *known == signal);
    let before = at.map_or(libc::SIG_DFL, |at| BEFORE[at].load(Ordering::SeqCst));
    // SAFETY: each call is async-signal-safe, and the set is a live value.
    unsafe {
        libc::signal(signal, before);
        let mut only: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut only);
        libc::sigaddset(&mut only, signal);
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &only, std::ptr::null_mut());
        libc::raise(signal);
        // No signal ends the first program of a container that way.
        libc::_exit(128 + signal)
    }
}

extern "C" fn on_signal(signal: libc::c_int) {
    let again = SIGNAL.swap(signal, Ordering::SeqCst) != 0;
    // Asked before the slots are read, or one that gets its slot meanwhile is missed.
    let starting = STARTING.load(Ordering::SeqCst) > 0;
    let stays = WATCHING.load(Ordering::SeqCst) || LINGERS.load(Ordering::SeqCst) > 0;
    // A terminal that closes can send two at once, so the second one kills too.
    stop_running(again || !stays);
    if again {
        // SAFETY: async-signal-safe, as everything here.
        unsafe { libc::_exit(128 + signal) };
    }
    if LINGERS.load(Ordering::SeqCst) > 0 {
        // Long enough for an agent to end and for GitHub to hear of it.
        // SAFETY: async-signal-safe, and no other alarm is set.
        unsafe { libc::alarm(60) };
        return;
    }
    if starting || WATCHING.load(Ordering::SeqCst) {
        // Another thread leaves in a moment. If that one hangs, this ends Spool.
        // SAFETY: async-signal-safe, and no other alarm is set.
        unsafe { libc::alarm(5) };
        return;
    }
    end_by(signal)
}

fn handler() -> libc::sighandler_t {
    on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t
}

fn handled_by(signal: libc::c_int) -> libc::sighandler_t {
    // SAFETY: plain data, which the call only fills.
    unsafe {
        let mut now: libc::sigaction = std::mem::zeroed();
        libc::sigaction(signal, std::ptr::null(), &mut now);
        now.sa_sigaction
    }
}

fn listen() {
    let check = WATCHING.load(Ordering::SeqCst);
    for (signal, before) in SIGNALS.into_iter().zip(&BEFORE) {
        let now = handled_by(signal);
        // Whoever started Spool with nohup, or behind a script, wants it to go on.
        // But `spool check` ends with Ctrl-C there too.
        let ignored = now == libc::SIG_IGN && (!check || signal == libc::SIGHUP);
        if now != handler() && !ignored {
            before.store(now, Ordering::SeqCst);
            // SAFETY: the handler only uses async-signal-safe calls.
            unsafe { libc::signal(signal, handler()) };
        }
    }
}

pub(super) fn ends_with_spool<T>(run: impl FnOnce() -> T) -> T {
    // Without a check, a signal finds nothing to kill and does what it did before. So
    // this stays, however many jobs share this process.
    listen();
    let before = CHECKS.replace(true);
    let out = run();
    CHECKS.set(before);
    out
}

pub(super) fn takes_back<T>(run: impl FnOnce() -> T) -> T {
    LINGERS.fetch_add(1, Ordering::SeqCst);
    listen();
    let out = run();
    LINGERS.fetch_sub(1, Ordering::SeqCst);
    leave_if_interrupted();
    out
}

pub(super) fn watch() {
    SIGNAL.store(0, Ordering::SeqCst);
    WATCHING.store(true, Ordering::SeqCst);
    listen();
    std::thread::spawn(|| {
        while WATCHING.load(Ordering::SeqCst) {
            leave_if_interrupted();
            std::thread::sleep(Duration::from_millis(10));
        }
    });
}

pub(super) fn unwatch() {
    WATCHING.store(false, Ordering::SeqCst);
    SIGNAL.store(0, Ordering::SeqCst);
    for (signal, before) in SIGNALS.into_iter().zip(&BEFORE) {
        if handled_by(signal) == handler() {
            // SAFETY: this restores the handler from before.
            unsafe { libc::signal(signal, before.load(Ordering::SeqCst)) };
        }
    }
}

struct Group {
    child: Child,
    check: bool,
    stopped: bool,
}

impl Group {
    fn exited(&self) -> io::Result<bool> {
        // Observe without reaping. The leader's PID must remain reserved until
        // the last group signal, even if a background process holds stdout.
        // SAFETY: waitid gets writable, zeroed storage for one siginfo_t.
        // With WNOHANG, si_pid remains zero when there is no status to read.
        unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            if libc::waitid(
                libc::P_PID,
                self.child.id() as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            ) < 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(info.si_pid() != 0)
        }
    }

    /// End what is left of it. `done` says that its first program ended by itself.
    fn stop(&mut self, done: bool) {
        if self.stopped {
            return;
        }
        let id = self.child.id() as i32;
        if self.check && (!done || interrupted()) {
            for slot in &GROUPS {
                let row = slot.load(Ordering::SeqCst);
                if number(row) == id {
                    ask(slot, row);
                }
            }
            give_time(|| vec![id]);
        }
        // SAFETY: process_group(0) created this dedicated group at spawn.
        // The child has not been reaped, so the ID cannot be reused yet.
        unsafe { libc::killpg(id, libc::SIGKILL) };
        self.stopped = true;
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        self.stop(false);
        let _ = self.child.wait();
        forget(self.child.id());
    }
}

/// What a group is known by later: its number, and when the program that leads it began.
/// The numbers begin again when a computer or a container starts.
pub(super) fn mark(id: u32) -> String {
    let began = began(id as i32).map(|at| format!(" {at}"));
    format!("{id}{}", began.unwrap_or_default())
}

/// The number that was noted there, and whether the program that leads this group is still
/// the one from then. Nobody knows once that one is gone.
fn noted(note: &Path) -> Option<(i32, Option<bool>)> {
    let text = std::fs::read_to_string(note).ok()?;
    let (id, at) = text.split_once(' ').unwrap_or((&text, ""));
    let id = id.parse().ok().filter(|id| *id > 1)?;
    let same = began(id).filter(|_| !at.is_empty());
    Some((id, same.map(|began| began.to_string() == at)))
}

/// Whether the group that was noted there has ended. Its number can belong to
/// another program by now.
pub(crate) fn ended(note: &Path) -> bool {
    ended_by(note, |group| only_ended(group).unwrap_or(false))
}

fn ended_by(note: &Path, mut only_ended: impl FnMut(i32) -> bool) -> bool {
    let Some((id, own)) = noted(note) else {
        return false;
    };
    // None while the group is there.
    let gone = || {
        // SAFETY: signal 0 only asks whether the group is there.
        let there = unsafe { libc::killpg(id, 0) } == 0;
        (!there).then(|| io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH))
    };
    if let Some(gone) = gone() {
        return gone;
    }
    if own == Some(false) {
        return true;
    }
    // Whoever started another one and ended during the first look is seen in the second. If
    // somebody took note of the last one right before a look, nothing is seen in it.
    cfg!(target_os = "linux") && ((0..2).all(|_| only_ended(id)) || gone() == Some(true))
}

/// When a program began, in a number that stays the same when somebody sets the clock.
/// Linux counts from its own start.
#[cfg(target_os = "linux")]
fn began(id: i32) -> Option<u64> {
    let stat = std::fs::read(format!("/proc/{id}/stat")).ok()?;
    let stat = String::from_utf8_lossy(&stat);
    fields(&stat).get(20)?.parse().ok()
}

/// A Mac keeps the time that its clock showed then.
#[cfg(target_os = "macos")]
fn began(id: i32) -> Option<u64> {
    // SAFETY: a plain record of numbers, for which zeros are fine.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = size_of_val(&info) as i32;
    let to = (&raw mut info).cast();
    // SAFETY: fills a record of the given size.
    let used = unsafe { libc::proc_pidinfo(id, libc::PROC_PIDTBSDINFO, 0, to, size) };
    (used == size).then_some(info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn began(_: i32) -> Option<u64> {
    None
}

/// How often to look at how much memory a command takes. In this time it can take another gigabyte.
const WEIGH: Duration = Duration::from_millis(200);

/// Whether this group takes more memory than it may: than `most`, or than `half` of all there is
/// once that is `short`.
pub(super) fn greedy(group: i32, most: Option<u64>, short: impl Fn() -> bool, half: u64) -> bool {
    let most = most.or_else(|| short().then_some(half));
    most.is_some_and(|most| memory(group) > most)
}

/// How many bytes of memory the programs in this group take.
#[cfg(target_os = "linux")]
fn memory(group: i32) -> u64 {
    let group = group.to_string();
    // SAFETY: it only reads a number.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as u64;
    let of = |entry: io::Result<std::fs::DirEntry>| {
        let stat = std::fs::read(entry.ok()?.path().join("stat")).ok()?;
        let stat = String::from_utf8_lossy(&stat);
        let fields = fields(&stat);
        let own = fields.get(3) == Some(&group.as_str());
        fields.get(22)?.parse::<u64>().ok().filter(|_| own)
    };
    let all = std::fs::read_dir("/proc").into_iter().flatten();
    all.filter_map(of).sum::<u64>() * page
}

#[cfg(target_os = "macos")]
fn memory(group: i32) -> u64 {
    let mut ids = [0i32; 1024];
    let size = size_of_val(&ids) as i32;
    // SAFETY: fills at most the given size with numbers.
    let count = unsafe { libc::proc_listpgrppids(group, ids.as_mut_ptr().cast(), size) };
    let of = |id: &i32| {
        // SAFETY: a plain record of numbers, for which zeros are fine.
        let mut info: libc::rusage_info_v0 = unsafe { std::mem::zeroed() };
        let to = (&raw mut info).cast();
        // SAFETY: fills the record that this version of it names.
        let told = unsafe { libc::proc_pid_rusage(*id, libc::RUSAGE_INFO_V0, to) };
        // Also what the system has compressed, and so soon has no place any more.
        (told == 0).then_some(info.ri_phys_footprint)
    };
    let ids = &ids[..(count.max(0) as usize).min(ids.len())];
    ids.iter().filter_map(of).sum()
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn memory(_: i32) -> u64 {
    0
}

/// What Linux says of a program after its name, which stands in brackets and can hold
/// anything: its state, who started it, its group and so on.
fn fields(stat: &str) -> Vec<&str> {
    stat.rsplit(')').next().unwrap_or("").split(' ').collect()
}

/// Whether nothing in this group works any more. A program that has ended stays in the
/// group until whoever started it takes note, and in a container nobody may ever do so.
fn only_ended(group: i32) -> io::Result<bool> {
    let group = group.to_string();
    let mut seen = false;
    for entry in std::fs::read_dir("/proc")? {
        let entry = entry?;
        if !entry.file_name().as_encoded_bytes()[0].is_ascii_digit() {
            continue;
        }
        let stat = match std::fs::read(entry.path().join("stat")) {
            Ok(stat) => stat,
            // It is gone since.
            Err(err) if matches!(err.raw_os_error(), Some(libc::ENOENT | libc::ESRCH)) => continue,
            Err(err) => return Err(err),
        };
        // Much later comes how many threads it has.
        let stat = String::from_utf8_lossy(&stat);
        let fields = fields(&stat);
        if fields.get(3) != Some(&group.as_str()) {
            continue;
        }
        // The first thread can end before the others do.
        if !matches!(fields[1], "Z" | "X") || fields.get(18) != Some(&"1") {
            return Ok(false);
        }
        seen = true;
    }
    Ok(seen)
}

/// End the group that was noted there, if it still runs and is certainly that one. Says
/// whether it has ended.
pub(crate) fn end(note: &Path) -> bool {
    if ended(note) {
        return true;
    }
    let Some((id, Some(true))) = noted(note) else {
        return false;
    };
    // SAFETY: the note is the group this Spool started for that call.
    unsafe { libc::killpg(id, libc::SIGKILL) };
    // That takes a moment. On a full computer the next look finds it.
    (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(10));
        ended(note)
    })
}

/// End what goes on beyond its time. Says whether its place is free then, which it also is if
/// nobody can tell whose group that is.
pub(crate) fn overdue(note: &Path) -> bool {
    !matches!(noted(note), Some((_, Some(true)))) || end(note)
}

fn nonblocking(pipe: &impl AsRawFd) -> io::Result<()> {
    let fd = pipe.as_raw_fd();
    // SAFETY: the borrowed pipe keeps its descriptor live for both calls.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags < 0 || libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

pub(super) fn run(
    mut command: Command,
    mut input: &[u8],
    timeout_ms: u64,
    limit: usize,
    started: impl FnOnce(u32),
    end: Option<End>,
    look: Option<Look>,
) -> Result<Output> {
    command.process_group(0);
    let start = Instant::now();
    let timeout = Duration::from_millis(timeout_ms);
    let check = matches!(look, Some(Look::Log(_)));
    let ends = CHECKS.get() || WATCHING.load(Ordering::SeqCst);
    let starting = ends.then(Starting::now);
    let mut group = Group {
        child: super::spawn(&mut command).map_err(|e| {
            let program = Path::new(command.get_program());
            let gone = command
                .get_current_dir()
                .filter(|cwd| e.kind() == io::ErrorKind::NotFound && !cwd.exists());
            let what = if let Some(cwd) = gone {
                format!(
                    "could not start command {}: the folder {} is gone",
                    program.display(),
                    cwd.display()
                )
            } else {
                let hint = if e.kind() == io::ErrorKind::NotFound
                    && !(program.is_absolute() && program.exists())
                {
                    ". Check that it is installed and on PATH"
                } else {
                    ""
                };
                format!("could not start command {}{hint}", program.display())
            };
            anyhow::Error::new(e).context(super::NotStarted(what))
        })?,
        check,
        stopped: false,
    };
    if ends {
        remember(group.child.id(), check);
    }
    drop(starting);
    started(group.child.id());
    let mut stdin = group.child.stdin.take();
    // None when it goes to a file.
    let mut stdout = group.child.stdout.take();
    if let Some(reader) = &stdout {
        nonblocking(reader).context("configure stdout")?;
    }
    if let Some(writer) = &stdin {
        nonblocking(writer).context("configure stdin")?;
    }
    let mut output = Vec::new();
    let mut buffer = [0; 16384];
    let mut idle = 1;
    let (mut looked, mut asked, mut weighed) = (start, None, start);
    loop {
        let exited = match group.exited() {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => result.context("observe command status")?,
        };
        // Spool itself may have been paused past the limit. A command that
        // finished meanwhile has a result, so only a running one is too late.
        ensure!(exited || start.elapsed() < timeout, "command timed out");
        if !exited && looked.elapsed() >= End::EVERY {
            looked = Instant::now();
            if asked.is_none() && end.as_ref().is_some_and(End::wanted) {
                // Without the connection a worker elsewhere ends by itself. One here
                // takes this signal for its deadline, and says that it has ended.
                ensure!(end.as_ref().is_some_and(|end| end.here), End::TOLD);
                // SAFETY: the child is not reaped yet, so the ID is still its own.
                unsafe { libc::kill(group.child.id() as i32, libc::SIGALRM) };
                asked = Some(looked);
            }
            ensure!(
                asked.is_none_or(|at| at.elapsed() < End::PATIENCE),
                End::TOLD
            );
        }
        ensure!(!super::stopped(), "stopped");
        if !exited && end.is_none() && weighed.elapsed() >= WEIGH {
            let most = match look {
                Some(Look::Memory(most)) => Some(most),
                _ => None,
            };
            let half = crate::cores::total().map_or(u64::MAX, |all| all / 2);
            let id = group.child.id() as i32;
            ensure!(!greedy(id, most, crate::cores::short, half), super::HUGE);
            weighed = Instant::now();
        }
        if !exited && let Some(look) = &look {
            look.check(start.elapsed(), end.as_ref())?;
        }
        if exited {
            group.stop(true);
        }
        // Interleave both pipe directions so a worker can start emitting
        // output before it finishes reading a large request.
        let mut progress = false;
        if input.is_empty() || exited {
            stdin = None;
        }
        if let Some(writer) = &mut stdin {
            match writer.write(input) {
                Ok(0) => stdin = None,
                Ok(n) => {
                    input = &input[n..];
                    progress = true;
                }
                Err(e) if e.kind() == io::ErrorKind::BrokenPipe => stdin = None,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e).context("write command input"),
            }
        }
        if let Some(reader) = &mut stdout {
            match reader.read(&mut buffer) {
                // It closes this as it leaves, so look again right away.
                Ok(0) => (stdout, idle) = (None, 1),
                Ok(n) => {
                    ensure!(n <= limit - output.len(), "command output exceeds limit");
                    output.extend_from_slice(&buffer[..n]);
                    idle = 1;
                    continue;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e).context("read command output"),
            }
        }
        if ends {
            // Killed by that signal, it has no result.
            leave_if_interrupted();
            // One that was only asked can take its time.
            ensure!(exited || !check || !interrupted(), "stopped");
        }
        if exited {
            break;
        }
        if progress {
            idle = 1;
        } else {
            // Poll in short intervals to observe leader exit even if a
            // descendant inherits a pipe and keeps it open indefinitely. A
            // quick command is noticed at once. An agent that thinks for an
            // hour costs almost nothing.
            let mut fds = [
                libc::pollfd {
                    fd: stdin.as_ref().map_or(-1, AsRawFd::as_raw_fd),
                    events: libc::POLLOUT,
                    revents: 0,
                },
                libc::pollfd {
                    fd: stdout.as_ref().map_or(-1, AsRawFd::as_raw_fd),
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            let ms = timeout
                .saturating_sub(start.elapsed())
                .as_millis()
                .min(idle) as i32;
            idle = (idle * 2).min(100);
            // SAFETY: both entries in fds remain live throughout poll.
            if unsafe { libc::poll(fds.as_mut_ptr(), 2, ms) } < 0 {
                let e = io::Error::last_os_error();
                if e.kind() != io::ErrorKind::Interrupted {
                    return Err(e).context("poll command pipes");
                }
            }
        }
    }

    let status = group.child.wait().context("reap command")?;
    Ok(Output {
        success: status.success(),
        code: status.code(),
        signal: std::os::unix::process::ExitStatusExt::signal(&status),
        stdout: output,
    })
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    /// Spool asks for the group first and looks for its programs after that.
    #[test]
    fn a_group_whose_end_is_noted_in_between_has_ended() {
        let mut child = Command::new("true").process_group(0).spawn().unwrap();
        let group = child.id() as i32;
        let end = Instant::now() + Duration::from_secs(20);
        while !only_ended(group).unwrap() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        let note = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(note.path(), mark(child.id())).unwrap();
        assert!(ended_by(note.path(), |group| {
            child.wait().unwrap();
            only_ended(group).unwrap()
        }));
        // One that works has not.
        let mut child = Command::new("sleep")
            .arg("60")
            .process_group(0)
            .spawn()
            .unwrap();
        std::fs::write(note.path(), mark(child.id())).unwrap();
        let works = !ended(note.path());
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(works && ended(note.path()));
    }
}
