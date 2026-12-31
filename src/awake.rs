//! Keep computers awake while agents work, and no longer.
//!
//! The operating system drops a sleep lock when the process holding it exits.
//! Here that process waits for a word on its input, and Spool holds the other
//! end. A finished shift sends the word. A crash or a lost SSH connection only
//! closes the input: this computer lets go at once, a peer ten minutes later,
//! so that a short gap in the network cannot put it to sleep in the middle of a
//! job. Screens may still turn off.
use crate::{
    Permissions, health,
    spec::{Map, Pool},
    store::save,
    transport,
};
use std::{
    path::PathBuf,
    process::Child,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const RETRY: Duration = Duration::from_secs(30);
const START: Duration = Duration::from_secs(20);
const MAX_HOSTS: usize = 32;

// Runs under the local shell and, unchanged, as one SSH command. Peers can have
// any login shell, so the script holds no single quotes. Linux may refuse to
// ignore the lid, or to block sleep at all for someone who came in over SSH. A
// Mac on battery with its lid closed still sleeps. No program can prevent that.
// A login banner may end without a newline, so the script starts a new line.
// Each start sets its own tag, so text from anywhere else cannot be an answer.
const HOLD: &str = r#"echo; k="echo spool$tag held; read -r word || sleep ${linger:-0}"; if command -v systemd-inhibit >/dev/null 2>&1; then for w in :handle-lid-switch ""; do systemd-inhibit --what=idle:sleep$w --who=Spool --why=Working --mode=block /bin/sh -c "$k"; s=$?; if [ $s -gt 128 ]; then echo spool$tag killed; exit $s; fi; [ $s -eq 0 ] && exit $s; done; echo spool$tag refused; elif [ -x /usr/bin/caffeinate ]; then exec /usr/bin/caffeinate -i -m -s /bin/sh -c "$k"; else echo spool$tag unsupported; fi"#;

// How long a holder gets to hear the word before Spool kills it.
const GRACE: Duration = Duration::from_secs(1);

static ALLOW_SLEEP: AtomicBool = AtomicBool::new(false);

/// The operator's `--allow-sleep`, for the whole process.
pub(crate) fn allow_sleep(yes: bool) {
    ALLOW_SLEEP.store(yes, Ordering::Relaxed);
}

#[derive(Default, serde::Serialize)]
struct States {
    here: &'static str,
    hosts: Map<&'static str>,
    // What to do about each state above that needs a person.
    #[serde(skip_serializing_if = "Map::is_empty")]
    next: Map<&'static str>,
    #[serde(skip)]
    saved: bool,
}

#[derive(Default)]
struct Report {
    path: Option<PathBuf>,
    states: Mutex<States>,
}

impl Report {
    fn set(&self, host: Option<&str>, state: &'static str) {
        let mut states = self.states.lock().expect("awake states");
        let changed = match host {
            Some(host) => states.hosts.insert(host.into(), state) != Some(state),
            None => std::mem::replace(&mut states.here, state) != state,
        };
        if !changed && states.saved {
            return;
        }
        if let Some(path) = &self.path {
            let all = states.hosts.values().chain([&states.here]);
            let next = all.filter_map(|s| Some(((*s).into(), advice(s)?)));
            states.next = next.collect();
            // Only a status line. Failing to write it cannot stop a shift, and
            // the next report tries again.
            states.saved = save(path, &*states).is_ok();
        }
    }
}

fn advice(state: &str) -> Option<&'static str> {
    match state {
        "refused" | "unsupported" => Some("Turn off automatic sleep on each such computer."),
        "killed" => Some(
            "Check what ended the sleep lock, or turn off automatic sleep on each such computer.",
        ),
        "lost" => Some(
            "Spool keeps trying. Check what ended the sleep lock, or turn off automatic sleep on this computer.",
        ),
        "unreachable" => Some("Spool keeps trying. Check its power and ssh login."),
        _ => None,
    }
}

type Slot = Arc<Mutex<Option<Child>>>;

struct Keeper {
    slot: Slot,
    wake: Sender<()>,
    thread: JoinHandle<()>,
}

/// Holds every lock until dropped.
#[derive(Default)]
pub(crate) struct Awake {
    stop: Arc<AtomicBool>,
    keepers: Vec<Keeper>,
}

impl Awake {
    /// Keep only this computer awake, for a single run.
    pub(crate) fn here() -> Self {
        let mut awake = Self::default();
        if !ALLOW_SLEEP.load(Ordering::Relaxed) {
            awake.keep(None, &Arc::default());
        }
        awake
    }

    /// Keep this computer and each SSH peer this shift may use awake. A peer
    /// that sleeps between calls would drop out of the fleet. The file tells how it goes.
    pub(crate) fn shift(pool: &Pool, permissions: &Permissions, path: Option<PathBuf>) -> Self {
        let mut awake = Self::default();
        let report = Arc::new(Report {
            path,
            states: Default::default(),
        });
        if ALLOW_SLEEP.load(Ordering::Relaxed) {
            report.set(None, "allowed");
            return awake;
        }
        awake.keep(None, &report);
        for host in health::peers(pool, permissions).into_iter().take(MAX_HOSTS) {
            awake.keep(Some(host), &report);
        }
        awake
    }

    fn keep(&mut self, host: Option<String>, report: &Arc<Report>) {
        report.set(host.as_deref(), "starting");
        let slot = Slot::default();
        let (wake, asleep) = mpsc::channel();
        let (stop, report, held) = (self.stop.clone(), report.clone(), slot.clone());
        let thread =
            crate::transport::apart(move || watch(host.as_deref(), &stop, &held, &report, &asleep));
        self.keepers.push(Keeper { slot, wake, thread });
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        for keeper in &self.keepers {
            if let Some(child) = keeper.slot.lock().expect("awake slot").as_mut() {
                release(child);
            }
        }
        let deadline = Instant::now() + GRACE;
        for keeper in self.keepers.drain(..) {
            // Dropping the sender ends a retry wait at once.
            drop(keeper.wake);
            end(&keeper.slot, deadline);
            let _ = keeper.thread.join();
        }
    }
}

fn end(slot: &Slot, deadline: Instant) -> Option<i32> {
    let mut child = slot.lock().expect("awake slot").take()?;
    release(&mut child);
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return status.code();
        }
        if Instant::now() >= deadline {
            // What it started can hang as well, and would stay behind.
            #[cfg(unix)]
            // SAFETY: nobody has waited for the child yet, so its number is still its own.
            unsafe {
                libc::killpg(child.id() as libc::pid_t, libc::SIGKILL)
            };
            let _ = child.kill();
            return child.wait().ok()?.code();
        }
        thread::sleep(Duration::from_millis(5));
    }
}

/// Say the word and close the input. A holder that is gone cannot hear it.
fn release(child: &mut Child) {
    use std::io::Write;
    if let Some(mut input) = child.stdin.take() {
        let _ = input.write_all(b"done\n");
    }
}

/// Returns only when stopped, or when this computer cannot hold a lock at all.
fn watch(
    host: Option<&str>,
    stop: &AtomicBool,
    slot: &Slot,
    report: &Report,
    asleep: &Receiver<()>,
) {
    #[cfg(windows)]
    if host.is_none() {
        return windows(report, asleep);
    }
    loop {
        let Some((lines, open)) = start(host, stop, slot) else {
            if !stop.load(Ordering::Acquire) {
                report.set(host, "unsupported");
            }
            return;
        };
        let deadline = Instant::now() + START;
        let first = loop {
            let wait = GRACE.min(deadline.saturating_duration_since(Instant::now()));
            let reply = lines.recv_timeout(wait);
            if reply != Err(RecvTimeoutError::Timeout) || Instant::now() >= deadline {
                break reply;
            }
            if !running(slot) {
                break lines.try_recv().map_err(|_| RecvTimeoutError::Disconnected);
            }
        };
        if first.as_deref() == Ok("held") {
            report.set(host, "held");
            // The answer is enough. Later output is not read: a peer can write
            // for the whole shift. A process left behind can keep the pipe
            // open, so the process is what says the lock is still held.
            // Dropping the wake sender ends this wait at once.
            while !stop.load(Ordering::Acquire)
                && asleep.recv_timeout(GRACE) == Err(RecvTimeoutError::Timeout)
                && running(slot)
            {
                // Writes only if the last save failed.
                report.set(host, "held");
            }
        }
        drop(open);
        let code = exit(slot);
        if stop.load(Ordering::Acquire) {
            return;
        }
        // SSH reserves 255 for its own failures and has no code when killed.
        // Those can clear, and so can a lock that was held and then lost. Any
        // other end is an answer.
        let state = match first {
            Ok("held") | Err(RecvTimeoutError::Timeout) if host.is_none() => "lost",
            Ok("held") | Err(RecvTimeoutError::Timeout) => "unreachable",
            Err(_) if host.is_some() && matches!(code, None | Some(255)) => "unreachable",
            Err(_) if host.is_none() => "refused",
            Err(_) => "unsupported",
            Ok(word) => word,
        };
        report.set(host, state);
        if !matches!(state, "unreachable" | "lost") {
            return;
        }
        if asleep.recv_timeout(RETRY) != Err(RecvTimeoutError::Timeout) {
            return;
        }
    }
}

/// An empty slot means Spool ended this holder itself.
fn running(slot: &Slot) -> bool {
    let mut slot = slot.lock().expect("awake slot");
    matches!(slot.as_mut().map(Child::try_wait), Some(Ok(None)))
}

/// The holder has closed its output. Give it a moment to leave its exit code.
fn exit(slot: &Slot) -> Option<i32> {
    for _ in 0..20 {
        // An empty slot means Spool ended this holder itself.
        let status = slot.lock().expect("awake slot").as_mut()?.try_wait();
        if let Ok(Some(status)) = status {
            return status.code();
        }
        thread::sleep(Duration::from_millis(10));
    }
    end(slot, Instant::now())
}

fn start(
    host: Option<&str>,
    stop: &AtomicBool,
    slot: &Slot,
) -> Option<(Receiver<&'static str>, Sender<()>)> {
    use std::hash::{BuildHasher, RandomState};
    use std::io::{BufRead, BufReader, Read};
    let tag = format!("-{:016x}", RandomState::new().hash_one(()));
    let hold = format!("tag={tag}; {HOLD}");
    let mut command = match host {
        Some(alias) => {
            let mut argv = transport::ssh(alias);
            // Notice a peer that lost power within about a minute.
            // It lasts all shift, so it lends the peer no key, display or port.
            let options = [
                "-oServerAliveInterval=15",
                "-oServerAliveCountMax=4",
                "-oForwardAgent=no",
                "-oForwardX11=no",
                "-oClearAllForwardings=yes",
            ];
            argv.splice(1..1, options.map(String::from));
            argv.push(format!("/bin/sh -c 'linger=600; {hold}'"));
            transport::holder(&argv, &transport::SSH_ENV.map(String::from)).ok()?
        }
        None => {
            let argv = ["/bin/sh".into(), "-c".into(), hold];
            #[allow(unused_mut, reason = "only Unix has groups")]
            let mut command = transport::holder(&argv, &[]).ok()?;
            #[cfg(unix)]
            std::os::unix::process::CommandExt::process_group(&mut command, 0);
            command
        }
    };
    let stdout = {
        // Drop sets the flag before it takes this lock, so a child is either
        // never started or always ended.
        let mut slot = slot.lock().expect("awake slot");
        if stop.load(Ordering::Acquire) {
            return None;
        }
        let mut child = transport::spawn(&mut command).ok()?;
        let stdout = child.stdout.take()?;
        *slot = Some(child);
        stdout
    };
    let (send, lines) = mpsc::channel();
    // Dropping `open` lets the reader close the pipe.
    let (open, shut) = mpsc::channel();
    crate::transport::apart(move || {
        // A login banner can come first. Read a bounded amount of it, and never
        // take a line without this holder's tag for the answer.
        let own = format!("spool{tag} ");
        let words = ["held", "killed", "refused", "unsupported"];
        let max = words.into_iter().map(str::len).max().unwrap_or(0);
        let mut said = BufReader::new(stdout.take((64 * 1024 + own.len() + max + 1) as u64));
        let mut lines = said.by_ref().split(b'\n').map_while(Result::ok);
        let word = lines.find_map(|line| {
            let answer = line.trim_ascii().strip_prefix(own.as_bytes())?;
            words.into_iter().find(|word| word.as_bytes() == answer)
        });
        if word.is_some_and(|word| send.send(word).is_ok()) {
            // Keep the pipe open so a later write is not a signal, and do not
            // read it. Anything after the answer can write for the whole shift.
            let _pipe = said.into_inner();
            let _ = shut.recv();
        }
    });
    Some((lines, open))
}

#[cfg(windows)]
fn windows(report: &Report, asleep: &Receiver<()>) {
    use windows_sys::Win32::System::Power::{
        ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
    };
    // SAFETY: both calls take flags by value. The request belongs to this
    // thread, so Windows also clears it if the process ends early.
    unsafe {
        let held = SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) != 0;
        report.set(None, if held { "held" } else { "refused" });
        let _ = asleep.recv();
        SetThreadExecutionState(ES_CONTINUOUS);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A holder outlives every command. One that starts while a command starts
    /// must not get that command's pipes, or Spool waits for it forever.
    #[test]
    fn a_command_and_a_holder_never_start_at_the_same_moment() {
        let turn = transport::turn();
        let awake = Awake::here();
        let (done, all) = mpsc::channel();
        thread::spawn(move || {
            let cat = ["cat".into()];
            done.send(transport::invoke(
                &cat,
                "/".as_ref(),
                b"heard",
                20_000,
                16,
                &[],
            ))
        });
        assert!(all.recv_timeout(Duration::from_millis(100)).is_err());
        let holder = awake.keepers[0].slot.try_lock();
        assert!(!holder.is_ok_and(|child| child.is_some()));
        drop(turn);
        assert_eq!(all.recv().unwrap().unwrap().stdout, b"heard");
    }
}
