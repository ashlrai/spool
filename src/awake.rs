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
    collections::BTreeSet,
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
const HOLD: &str = r#"k="echo held; read -r word || sleep ${linger:-0}"; if command -v systemd-inhibit >/dev/null 2>&1; then for w in :handle-lid-switch ""; do systemd-inhibit --what=idle:sleep$w --who=Spool --why=Working --mode=block /bin/sh -c "$k" && exit; done; echo refused; elif [ -x /usr/bin/caffeinate ]; then exec /usr/bin/caffeinate -i -m -s /bin/sh -c "$k"; else echo unsupported; fi"#;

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
}

#[derive(Default)]
struct Report {
    path: Option<PathBuf>,
    states: Mutex<States>,
}

impl Report {
    fn set(&self, host: Option<&str>, state: &'static str) {
        let mut states = self.states.lock().expect("awake states");
        match host {
            Some(host) => {
                states.hosts.insert(host.into(), state);
            }
            None => states.here = state,
        }
        if let Some(path) = &self.path {
            // Only a status line. Failing to write it cannot stop a shift.
            let _ = save(path, &*states);
        }
    }
}

type Slot = Arc<Mutex<Option<Child>>>;

struct Keeper {
    slot: Slot,
    wake: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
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
    /// that sleeps between calls would drop out of the fleet.
    pub(crate) fn shift(pool: &Pool, permissions: &Permissions, path: PathBuf) -> Self {
        let mut awake = Self::default();
        let report = Arc::new(Report {
            path: Some(path),
            states: Default::default(),
        });
        if ALLOW_SLEEP.load(Ordering::Relaxed) {
            report.set(None, "allowed");
            return awake;
        }
        awake.keep(None, &report);
        if permissions.live {
            let hosts: BTreeSet<_> = pool
                .resources
                .iter()
                .filter(|(id, _)| health::authorize(pool, permissions, id).is_ok())
                .filter_map(|(_, resource)| resource.host.as_ref())
                .collect();
            for host in hosts.into_iter().take(MAX_HOSTS) {
                awake.keep(Some(host.clone()), &report);
            }
        }
        awake
    }

    fn keep(&mut self, host: Option<String>, report: &Arc<Report>) {
        report.set(host.as_deref(), "starting");
        let slot = Slot::default();
        let (wake, asleep) = mpsc::channel();
        let (stop, report, held) = (self.stop.clone(), report.clone(), slot.clone());
        let thread = thread::spawn(move || watch(host.as_deref(), &stop, &held, &report, &asleep));
        self.keepers.push(Keeper {
            slot,
            wake: Some(wake),
            thread: Some(thread),
        });
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        for keeper in &mut self.keepers {
            // Dropping the sender ends a retry wait at once.
            keeper.wake.take();
            if let Some(child) = keeper.slot.lock().expect("awake slot").as_mut() {
                release(child);
            }
        }
        let deadline = Instant::now() + GRACE;
        for keeper in &mut self.keepers {
            end(&keeper.slot, deadline);
            if let Some(thread) = keeper.thread.take() {
                let _ = thread.join();
            }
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
        let Some(lines) = start(host, stop, slot) else {
            if !stop.load(Ordering::Acquire) {
                report.set(host, "unsupported");
            }
            return;
        };
        let first = lines.recv_timeout(START);
        if first.as_deref() == Ok("held") {
            report.set(host, "held");
            // Blocks until the holder exits, because it prints nothing else.
            while lines.recv().is_ok() {}
        }
        let code = exit(slot);
        if stop.load(Ordering::Acquire) {
            return;
        }
        // SSH reserves 255 for its own failures. Those can clear, and so can
        // a lock that was held and then lost. Any other end is an answer.
        let state = match first {
            Ok("held") | Err(RecvTimeoutError::Timeout) => "unreachable",
            Err(_) if host.is_some() && code == Some(255) => "unreachable",
            Err(_) if host.is_none() => "refused",
            Err(_) => "unsupported",
            Ok(word) => word,
        };
        report.set(host, state);
        if state != "unreachable" {
            return;
        }
        if asleep.recv_timeout(RETRY) != Err(RecvTimeoutError::Timeout) {
            return;
        }
    }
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

fn start(host: Option<&str>, stop: &AtomicBool, slot: &Slot) -> Option<Receiver<&'static str>> {
    use std::io::{BufRead, BufReader, Read};
    let mut command = match host {
        Some(alias) => {
            let mut argv = transport::ssh(alias);
            // Notice a peer that lost power within about a minute.
            let options = ["-oServerAliveInterval=15", "-oServerAliveCountMax=4"];
            argv.splice(1..1, options.map(String::from));
            argv.push(format!("/bin/sh -c 'linger=600; {HOLD}'"));
            transport::holder(&argv, &transport::SSH_ENV.map(String::from)).ok()?
        }
        None => transport::holder(&["/bin/sh".into(), "-c".into(), HOLD.into()], &[]).ok()?,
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
    thread::spawn(move || {
        // A login banner can come first. Read a bounded amount of it.
        let mut said = BufReader::new(stdout.take(64 * 1024));
        let mut lines = said.by_ref().split(b'\n').map_while(Result::ok);
        let word = lines.find_map(|line| match line.trim_ascii() {
            b"held" => Some("held"),
            b"refused" => Some("refused"),
            b"unsupported" => Some("unsupported"),
            _ => None,
        });
        if word.is_some_and(|word| send.send(word).is_ok()) {
            // From here on only its end matters, and that has no limit.
            let mut rest = said.into_inner().into_inner();
            let _ = std::io::copy(&mut rest, &mut std::io::sink());
        }
    });
    Some(lines)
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
    fn a_command_never_waits_for_the_holder_that_starts_beside_it() {
        let (done, all) = mpsc::channel();
        for _ in 0..8 {
            let done = done.clone();
            thread::spawn(move || {
                let echo = ["sh".into(), "-c".into(), "cat".into()];
                for _ in 0..40 {
                    let _awake = Awake::here();
                    let out = transport::invoke(&echo, "/".as_ref(), b"heard", 5000, 16, &[]);
                    assert_eq!(out.unwrap().stdout, b"heard");
                }
                done.send(()).unwrap();
            });
        }
        for _ in 0..8 {
            assert_eq!(all.recv_timeout(Duration::from_secs(20)), Ok(()));
        }
    }
}
