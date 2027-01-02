//! A shift or a loop that ended without being told to: it is named at once, and
//! whichever of the two still runs starts the other one again. While one runs, a
//! note says how it was started. At its proper end it takes that away. One in a
//! terminal leaves no note: somebody sees its end there, or ended it.
use crate::{
    leftover,
    queue::{Queue, improve},
    service,
    spec::{Map, Pool, read},
    still::{ENDED, Event, KEYS, known},
    store::{now, save},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    env,
    fs::{self, File},
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// The shift. A loop has the name of its folder after `improve-`.
pub(crate) const SHIFT: &str = "queue";
/// Ran longer than this, and the next end is not the fault of the last start.
const LONG: u64 = 600;
/// The longest pause for an update. One that is there already takes a moment.
const PAUSE: u64 = 900;
const MOMENT: u64 = 60;
/// Minutes before each try. A repair that lands meanwhile waits no longer than that.
const PAUSES: [u64; 6] = [0, 1, 2, 4, 8, 10];
/// Each restart that nobody asked for, one in a line.
const RESTARTS: &str = "restarts.jsonl";
const DAY: u64 = 86_400;
/// So many seconds are no sleep and no other clock.
const MOVED: u64 = 5;

/// One restart that nobody asked for.
#[derive(Serialize, Deserialize)]
struct Restart {
    at: u64,
    /// `shift` or `loop`.
    which: String,
}

/// This process and its note.
struct Own {
    note: PathBuf,
    /// Its time is the hours that the computer is awake, and no clock changes them.
    began: Instant,
    seconds: u64,
    most: Option<u64>,
}

static OWN: OnceLock<Own> = OnceLock::new();
/// Set once the note is the next one's.
static LEFT: AtomicBool = AtomicBool::new(false);

fn own() -> Option<&'static Own> {
    OWN.get().filter(|_| !LEFT.load(Ordering::Acquire))
}

/// How one was started. What is missing comes from another version of Spool.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Run {
    program: PathBuf,
    /// What follows the program, without its time.
    args: Vec<String>,
    folder: PathBuf,
    /// Agents are often found only through this.
    path: Option<String>,
    began: u64,
    /// Then its time is up.
    ends: u64,
    /// Then it starts nothing new, if somebody set that apart.
    most: Option<u64>,
    /// It makes a pause for a new version, and is back before this.
    back: u64,
    /// How often somebody had stopped the queue. One more stop is meant for it, too.
    stops: u64,
    /// `spool service` started it.
    kept: bool,
    /// When it ended without being told to, and why, if it could still say so.
    ended: Option<u64>,
    error: Option<String>,
    /// How often it was started again since it last ran for long, and when.
    tries: usize,
    tried: u64,
    /// The variables of the pool that were set where it began. Only their names.
    keys: Vec<String>,
    /// Those of them that are missing since it was started again from somewhere else.
    lost: Vec<String>,
}

/// Set for one that Spool started again by itself.
const AGAIN: &str = "SPOOL_STARTED_AGAIN";

fn folder(state: &Path) -> PathBuf {
    state.join("again")
}

fn note(state: &Path, name: &str) -> PathBuf {
    folder(state).join(format!("{name}.json"))
}

fn runs(state: &Path, name: &str) -> bool {
    match name.strip_prefix("improve-") {
        Some(id) => improve::running(&state.join("improve").join(id)),
        None => Queue::new(state).consumer_active().unwrap_or(false),
    }
}

/// The program of the shift that works now, unless somebody watches it in a terminal.
pub(crate) fn at_work(state: &Path) -> Option<PathBuf> {
    let run = || read::<Run>(&note(state, SHIFT)).ok();
    Some(runs(state, SHIFT).then(run)??.program)
}

/// Whether somebody sees its end, or ends it with Ctrl-C. That reaches all that is in front
/// in the terminal, also when `tee` or a file gets the words.
fn watched() -> bool {
    #[cfg(unix)]
    let front = File::open("/dev/tty").is_ok_and(|terminal| {
        let terminal = std::os::fd::AsRawFd::as_raw_fd(&terminal);
        // SAFETY: both only read which group is in front, and which one is ours.
        unsafe { libc::tcgetpgrp(terminal) == libc::getpgrp() }
    });
    #[cfg(not(unix))]
    let front = io::stdin().is_terminal();
    front || io::stderr().is_terminal()
}

/// Say that this process has to go on for so many seconds. It has its lock by now.
/// The work matters more than this note, so a failure stops nothing.
pub(crate) fn begin(
    (state, pool): (&Path, &Pool),
    name: &str,
    seconds: u64,
    most: Option<u64>,
    stops: u64,
) {
    belongs(state);
    if seconds == 0 || watched() {
        return;
    }
    let path = note(state, name);
    let last = read::<Run>(&path).unwrap_or_default();
    let run = Run::typed().map(|run| {
        // What a terminal knew is gone with it, so the note remembers what that was.
        let mut lost = match env::var_os(AGAIN) {
            Some(_) => last.keys.clone(),
            None => vec![],
        };
        lost.retain(|name| !crate::vault::has(name));
        let named = pool.resources.values().filter(|worker| !worker.disabled);
        let set = named.flat_map(|worker| &worker.env);
        let set = set.filter(|name| crate::providers::present(name));
        let keys: BTreeSet<_> = set.chain(&lost).cloned().collect();
        if last.kept && run.kept && last.stops == stops && last.program != run.program {
            let ended = last.end(&path);
            let _ = improve::newest::fell(state, name == SHIFT, &last.program, ended);
        }
        Run {
            ends: now() + seconds,
            most: most.map(|most| now() + most),
            stops,
            tries: last.tries,
            tried: last.tried,
            keys: keys.into_iter().collect(),
            lost,
            ..run
        }
    });
    ends_without(state);
    let left = run.and_then(|run| {
        fs::create_dir_all(folder(state))?;
        save(&path, &run)
    });
    if left.is_ok() {
        let _ = OWN.set(Own {
            note: path,
            began: Instant::now(),
            seconds,
            most,
        });
    }
}

fn change(change: impl FnOnce(&mut Run)) {
    let Some(own) = own() else { return };
    if let Ok(mut run) = read::<Run>(&own.note) {
        change(&mut run);
        let _ = save(&own.note, &run);
    }
}

/// It lets go of its lock, and the new version takes it.
pub(crate) fn pause(next: Option<&Path>) {
    let pause = if next.is_some() { MOMENT } else { PAUSE };
    change(|run| {
        if let Some(next) = next {
            run.program = next.to_owned();
        }
        run.back = now() + pause;
    });
}

/// This one still has its lock and ends now, or only makes a pause for another version. Without
/// a word before the lock is free, whoever looks right then takes it for one that fell. That
/// starts a second one, and counts against a new version that has not even begun.
pub(crate) fn lets_go(goes_on: bool) {
    match goes_on {
        true => pause(None),
        false => leave(),
    }
}

/// Another one may begin now, while this one still finishes what it does.
pub(crate) fn leave() {
    if let Some(own) = own() {
        let _ = fs::remove_file(&own.note);
        LEFT.store(true, Ordering::Release);
    }
}

/// Somebody ended what `spool service` kept going, all of it or these commands. One of them
/// can have fallen a moment ago, and the other half would start it again.
pub(crate) fn stopped(state: &Path, commands: Option<&[Vec<String>]>) {
    let files = fs::read_dir(folder(state)).into_iter().flatten().flatten();
    for path in files.map(|file| file.path()) {
        let name = path.file_name().and_then(|name| name.to_str());
        let name = name.and_then(|name| name.strip_suffix(".json"));
        let (Some(name), Ok(mut run)) = (name, read::<Run>(&path)) else {
            continue;
        };
        let one = |args: &Vec<String>| run.args.ends_with(args);
        if !run.kept || !commands.is_none_or(|all| all.iter().any(one)) {
            continue;
        }
        if runs(state, name) {
            // It still finishes what it began, and does not come back.
            run.ends = 0;
            let _ = save(&path, &run);
        } else {
            let _ = fs::remove_file(&path);
        }
    }
}

/// This process ends now, as it should or with an error.
pub(crate) fn end<T>(result: &Result<T>) {
    match (result, own()) {
        (Ok(_), Some(own)) => drop(fs::remove_file(&own.note)),
        (Err(error), _) => change(|run| {
            (run.back, run.ended) = (0, Some(now()));
            run.error = Some(format!("{error:#}"));
        }),
        _ => {}
    }
}

/// It still runs. What ended without a word did so soon after this.
pub(crate) fn alive() {
    let Some(own) = own() else { return };
    let awake = own.began.elapsed().as_secs();
    let until = |all: u64| now() + all.saturating_sub(awake);
    // After a sleep, or once somebody put the clock right, its time is up at another hour
    // than the note says. One that was told to end there has none.
    if let Ok(mut run) = read::<Run>(&own.note)
        && run.ends > 0
        && run.ends.abs_diff(until(own.seconds)) > MOVED
    {
        run.ends = until(own.seconds);
        run.most = own.most.map(until);
        run.began = now().saturating_sub(awake);
        let _ = save(&own.note, &run);
    } else if let Ok(note) = File::options().append(true).open(&own.note) {
        let _ = note.set_modified(SystemTime::now());
    }
}

impl Run {
    /// Whatever somebody typed to start this process.
    fn typed() -> Result<Self> {
        let args = env::args_os().skip(1).map(|arg| arg.into_string());
        let args = args.collect::<Result<Vec<_>, _>>();
        let mut args = args.map_err(|_| anyhow::anyhow!("an option is not text"))?;
        let kept = args.iter().any(|arg| arg == "--kept");
        args.retain(|arg| !["--kept", "--background", "--wait"].contains(&arg.as_str()));
        Ok(Self {
            program: crate::upkeep::lasting(crate::upkeep::program()?),
            args: service::without_time(args),
            folder: env::current_dir()?,
            path: env::var("PATH").ok(),
            began: now(),
            kept,
            ..Self::default()
        })
    }

    /// Start where the factory is now. Its folder can have another name since then, or this one is
    /// a copy.
    fn follow(&mut self, state: &Path) {
        const POOL: &str = "--pool";
        let Some(here) = state.parent() else { return };
        // Its value is a word of its own, or stands in the same one.
        let at = self.args.iter().position(|arg| arg.starts_with(POOL));
        let joined = at.is_some_and(|at| self.args[at] != POOL);
        let at = at.map(|at| if joined { at } else { at + 1 });
        let named = at.and_then(|at| self.args.get(at));
        let named = named.map_or("pool.json", |arg| arg.trim_start_matches("--pool="));
        let pool = self.folder.join(named);
        let (Some(home), Some(name)) = (pool.parent(), pool.file_name()) else {
            return;
        };
        let real = |path: &Path| path.canonicalize().ok();
        let was = real(home);
        if was.is_some() && was == real(here) {
            return;
        }
        let pool = here.join(name).to_string_lossy().into_owned();
        if !self.folder.is_dir() || real(&self.folder) == was {
            self.folder = here.to_owned();
        }
        if let Some(arg) = at.and_then(|at| self.args.get_mut(at)) {
            *arg = if joined {
                format!("--pool={pool}")
            } else {
                pool
            };
        }
    }

    /// When it ended, or the last time that it was seen, if it left no word.
    fn end(&self, note: &Path) -> Option<u64> {
        let last = || note.metadata().and_then(|note| note.modified()).ok();
        let last = || Some(last()?.duration_since(UNIX_EPOCH).ok()?.as_secs());
        self.ended.or_else(last)
    }

    /// How often it was started again in vain. One that ran for long has a new start.
    fn vain(&self) -> usize {
        let long = self.ended.is_some_and(|end| end > self.began + LONG);
        if long && self.tried <= self.began {
            0
        } else {
            self.tries
        }
    }

    /// When it can be tried again.
    fn next(&self) -> u64 {
        self.tried + 60 * PAUSES[self.vain().min(PAUSES.len() - 1)]
    }

    /// Start it on its own, so whatever happens to this process does not reach it.
    /// Returns once it works or had little to do, and says why if it does not.
    fn start(&self, state: &Path, name: &str, seconds: u64, again: bool) -> Result<Child> {
        ensure!(!runs(state, name), "it is already running");
        fs::create_dir_all(folder(state))?;
        let file = |end: &str| File::create(folder(state).join(name.to_owned() + end));
        let mut command = service::apart(&self.program);
        // The last one of each counts.
        command.args(&self.args);
        if again {
            // Somebody can stop the queue before this one has its lock, and is told that
            // nothing starts any more.
            command.args(["--stops-before", &self.stops.to_string()]);
        }
        command.args(["--for-seconds", &seconds.to_string()]);
        if let Some(most) = self.most {
            let left = most.saturating_sub(now());
            command.args(["--at-most", &left.to_string()]);
        }
        if let Some(path) = &self.path {
            command.env("PATH", path);
        }
        command.current_dir(&self.folder).stdin(Stdio::null());
        command.env_remove("SPOOL_FROM_APP").env_remove(AGAIN);
        command.envs(again.then_some((AGAIN, "1")));
        let mut child = command
            .stdout(file(".out")?)
            .stderr(file(".log")?)
            .spawn()?;
        let began = Instant::now();
        while !runs(state, name) && began.elapsed() < Duration::from_secs(20) {
            if let Some(status) = child.try_wait()? {
                ensure!(status.success(), "{}", last_words(state, name));
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        Ok(child)
    }
}

/// Why it ended.
fn last_words(state: &Path, name: &str) -> String {
    let said = fs::read_to_string(folder(state).join(name.to_owned() + ".log"));
    let said = said.unwrap_or_default();
    let last = said.lines().rfind(|line| !line.trim().is_empty());
    let last = last.unwrap_or("it ended without a word");
    let error = serde_json::from_str::<Value>(last).ok();
    let error = error.as_ref().and_then(|error| error["error"].as_str());
    error.unwrap_or(last).to_owned()
}

/// Start what was typed on its own. Whoever waits for it can end before it does.
pub(crate) fn background(state: &Path, name: &str, seconds: u64, waits: bool) -> Result<Value> {
    let mut child = Run::typed()?.start(state, name, seconds, false)?;
    if waits {
        ensure!(child.wait()?.success(), "{}", last_words(state, name));
        let said = fs::read(folder(state).join(name.to_owned() + ".out"))?;
        return Ok(serde_json::from_slice(&said)?);
    }
    Ok(json!({"version":1, "started":true,
        "summary":"It goes on without this terminal and the program that started it. \
            See it with spool status, and end it with spool queue stop."}))
}

/// What ended without being told to and should still run.
fn gone(state: &Path) -> Map<Run> {
    let stops = Queue::new(state).stop_generation().unwrap_or(0);
    let files = fs::read_dir(folder(state)).into_iter().flatten().flatten();
    let files = files.map(|file| file.path());
    let at = now();
    let gone = files.filter_map(|path| {
        let name = path.file_name()?.to_str()?.strip_suffix(".json")?;
        let mut run: Run = read(&path).ok()?;
        if run.stops != stops || run.ends <= at || run.back > at || runs(state, name) {
            return None;
        }
        run.ended = run.end(&path);
        Some((name.to_owned(), run))
    });
    gone.collect()
}

/// A clock that moved back leaves times in the future.
fn clock(state: &Path) {
    let stops = Queue::new(state).stop_generation().unwrap_or(0);
    let at = now();
    let files = fs::read_dir(folder(state)).into_iter().flatten().flatten();
    for path in files.map(|file| file.path()) {
        if path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".json"))
            .is_none()
        {
            continue;
        }
        let Ok(mut run) = read::<Run>(&path) else {
            continue;
        };
        // Somebody stopped it, or its time is up.
        if run.stops != stops || run.ends <= at {
            continue;
        }
        let mut saved = false;
        // Whatever ended had as much time left when it was seen last.
        let moved = run.end(&path).map_or(0, |seen| seen.saturating_sub(at));
        if moved > MOVED {
            let back = |time: u64| time.saturating_sub(moved);
            (run.began, run.ends) = (back(run.began), back(run.ends));
            (run.most, run.ended) = (run.most.map(back), run.ended.map(back));
            saved = true;
        }
        if run.tried > at {
            run.tried = at;
            saved = true;
        }
        if run.back > at + PAUSE {
            run.back = 0;
            saved = true;
        }
        if saved {
            let _ = save(&path, &run);
        }
    }
}

/// The folder of the factory for which this process works, and which one that is.
#[cfg(unix)]
static FOLDER: OnceLock<(PathBuf, (u64, u64))> = OnceLock::new();

#[cfg(unix)]
fn inode(path: &Path) -> std::io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(path).map(|now| (now.dev(), now.ino()))
}

/// From now on `ends_without` counts here.
pub(crate) fn belongs(state: &Path) {
    #[cfg(unix)]
    if let Ok(now) = inode(state) {
        let _ = FOLDER.set((state.to_owned(), now));
    }
    #[cfg(not(unix))]
    let _ = state;
}

/// End once the folder of this factory has another name or is gone. What is written after that
/// would begin a new one under the old name, and nobody would find it.
pub(crate) fn ends_without(state: &Path) {
    #[cfg(unix)]
    {
        let Some((_, was)) = FOLDER.get().filter(|(folder, _)| folder == state) else {
            return;
        };
        let gone = match inode(state) {
            Ok(now) => now != *was,
            // Without rights or with a disk that does not answer nobody can tell.
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        };
        if gone {
            eprintln!(
                "{} is gone, so this ended and its calls with it. If the folder has another name \
                 now, start it there with spool queue again",
                state.display()
            );
            crate::transport::leave();
        }
    }
    #[cfg(not(unix))]
    let _ = state;
}

/// Every ten seconds, in a shift and in a loop.
pub(crate) fn look(state: &Path) {
    ends_without(state);
    alive();
    clock(state);
    for (name, run) in gone(state) {
        if !kept(state, &run) && run.next() <= now() {
            let state = state.to_owned();
            // It takes a moment, and this one has work to do.
            crate::transport::apart(move || {
                keep(&state, &name);
                again(&state, &name, run)?
                    .wait()
                    .map_err(anyhow::Error::from)
            });
        }
    }
}

fn kept(state: &Path, run: &Run) -> bool {
    run.kept && service::alive(state)
}

fn again(state: &Path, name: &str, mut run: Run) -> Result<Child> {
    let fell = improve::newest::fell(state, name == SHIFT, &run.program, run.ended);
    if let Some(program) = fell {
        run.program = program;
    }
    // An update can have taken the folder of that version away.
    if !run.program.exists() {
        run.program = crate::upkeep::lasting(crate::upkeep::program()?);
    }
    run.follow(state);
    run.tries = run.vain() + 1;
    run.tried = now();
    let seconds = run.ends.saturating_sub(now()).max(1);
    save(&note(state, name), &run)?;
    let started = run.start(state, name, seconds, true);
    if let Err(error) = &started
        && !runs(state, name)
    {
        run.error = Some(format!("{error:#}"));
        save(&note(state, name), &run)?;
    }
    started
}

/// Keep a restart that nobody asked for, with its time and which of the two ended.
fn keep(state: &Path, name: &str) {
    let which = if name == SHIFT { "shift" } else { "loop" };
    let Ok(line) = serde_json::to_string(&Restart {
        at: now(),
        which: which.into(),
    }) else {
        return;
    };
    let path = folder(state).join(RESTARTS);
    let kept = fs::create_dir_all(folder(state)).and_then(|()| {
        let mut file = File::options().create(true).append(true).open(&path)?;
        writeln!(file, "{line}")
    });
    let _ = kept;
}

/// How often the shift or the loop had to be started again today, by the clock on the wall.
pub(crate) fn today(state: &Path) -> u64 {
    let raw = fs::read(folder(state).join(RESTARTS)).unwrap_or_default();
    since_midnight(&raw, now(), leftover::wall)
}

fn since_midnight(raw: &[u8], at: u64, wall: fn(u64) -> u64) -> u64 {
    let today = raw.split(|byte| *byte == b'\n').filter(|line| {
        serde_json::from_slice::<Restart>(line).is_ok_and(|restart| {
            wall(restart.at) / DAY >= wall(at) / DAY
                && ["shift", "loop"].contains(&restart.which.as_str())
        })
    });
    today.count() as u64
}

/// Start all of it now, because somebody asked for that.
/// Whether nothing ended without being told to.
pub(crate) fn none(state: &Path) -> bool {
    gone(state).is_empty()
}

pub(crate) fn all(state: &Path) -> Result<Value> {
    let gone = gone(state);
    for (name, run) in &gone {
        // Each of the two looks after the other one as soon as it works, so it can be faster.
        if !runs(state, name)
            && let Err(error) = again(state, name, run.clone())
            && !runs(state, name)
        {
            let what = if name == SHIFT { "shift" } else { "loop" };
            return Err(error.context(format!("the {what} could not start")));
        }
    }
    let names: Vec<_> = gone.keys().collect();
    let summary = match names.len() {
        0 => "Nothing ended without being told to, so there is nothing to start again",
        _ => "It goes on with the options and the time it had",
    };
    Ok(json!({"version":1, "started":names, "summary":summary}))
}

pub(crate) fn events(state: &Path) -> Vec<Event> {
    let gone = gone(state);
    let left = |name: &str| name != SHIFT && runs(state, SHIFT) || improve::still::any(state);
    let event = |(name, run): (&String, &Run)| {
        let does = match (kept(state, run), left(name), run.vain()) {
            (true, ..) => "spool service starts it again.",
            (_, true, 0) => "Spool starts it again.",
            (_, true, _) => "Spool tries it again every few minutes.",
            _ => "Nothing runs that could start it again. spool queue again does.",
        };
        let ended = run.ended.unwrap_or_else(now);
        let why = match run.error {
            Some(_) => "an error ended it",
            None => "nobody told it to, and it left no word",
        };
        Event {
            kind: ENDED.into(),
            key: name.clone(),
            since: ended,
            file: Some(match name == SHIFT {
                true => "src/queue/work.rs".into(),
                false => "src/queue/improve.rs".into(),
            }),
            evidence: known([
                ("tries", json!(run.vain())),
                ("ran_seconds", json!(ended.saturating_sub(run.began))),
            ]),
            ..Event::new(why, does)
        }
        .said("Spool", run.error.as_deref())
    };
    let gone = gone.iter().map(event);
    gone.chain(without(state)).collect()
}

/// What goes on without a key that was set only where it began. One that the vault has by now
/// reaches the next call.
fn without(state: &Path) -> Vec<Event> {
    let files = fs::read_dir(folder(state)).into_iter().flatten().flatten();
    let notes = files.filter_map(|file| {
        let path = file.path();
        let name = path.file_name()?.to_str()?.strip_suffix(".json")?;
        let mut run: Run = read(&path).ok()?;
        run.lost
            .retain(|name| !crate::vault::names().contains(name));
        (!run.lost.is_empty() && runs(state, name)).then(|| (name == SHIFT, run))
    });
    let events = notes.flat_map(|(shift, run)| {
        let which = if shift { "shift" } else { "loop" };
        run.lost.into_iter().map(move |key| Event {
            kind: KEYS.into(),
            key: key.clone(),
            since: run.began,
            evidence: known([("which", json!(which))]),
            ..Event::new(
                "it was set only where it first began, and agents that need it fail",
                &format!("Keep it with spool vault set {key}, or start it again where it is set."),
            )
        })
    });
    events.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_restart_counts_on_its_day_by_the_clock_on_the_wall() {
        const HOUR: u64 = 3600;
        // Midnight in UTC is 7 PM five hours west of it, and 2 AM two hours east.
        let midnight = 20_000 * DAY;
        let west: fn(u64) -> u64 = |at| at - 5 * HOUR;
        let east: fn(u64) -> u64 = |at| at + 2 * HOUR;
        let count = |restart: u64, at, wall| {
            let line = format!("{{\"at\":{restart},\"which\":\"shift\"}}\n");
            since_midnight(line.as_bytes(), at, wall)
        };
        assert_eq!(
            count(midnight - 600, midnight + 600, west),
            1,
            "one evening"
        );
        assert_eq!(count(midnight - 600, midnight + 6 * HOUR, west), 0);
        assert_eq!(
            count(midnight - 3 * HOUR, midnight - HOUR, east),
            0,
            "it was 11 PM"
        );
        assert_eq!(count(midnight - HOUR, midnight + HOUR, east), 1);
    }
}
