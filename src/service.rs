//! Keeps commands going until somebody stops them: after their time is up,
//! after a crash, after a restart of the computer, and with the new program
//! after an update.
//!
//! One supervisor looks after all commands of a pool, because an update needs
//! a moment in which none of them runs. Only a shift may still end its calls
//! then, once it let go of all that an update replaces. The system starts the
//! supervisor when the person signs in. A command finishes what it began once
//! its standard input closes, so none outlives the supervisor for long,
//! whatever happened to that.
mod entry;
pub(crate) mod handover;
mod turns;

use crate::{
    Cli, Command as Typed,
    cloud::Lease,
    models::name,
    queue::{self, Queue},
    remote,
    report::countdown,
    spec::{Map, Pool, identifier, read},
    store::{BUSY, held, now, replace, save, wait},
    transport,
};
use anyhow::{Context, Result, bail, ensure};
use clap::{CommandFactory, parser::ValueSource};
use entry::Entry;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    env,
    ffi::OsString,
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    net::{TcpStream, ToSocketAddrs},
    path::{Component, Path, PathBuf, absolute},
    process::{Child, Command, ExitStatus, Stdio},
    sync::atomic::{AtomicBool, AtomicU8, Ordering},
    sync::mpsc,
    thread,
    time::{Duration, Instant, SystemTime},
};
use turns::{Calls, Lost, Turns};

const RECORD: &str = "service.json";
/// The supervisor has this lock for as long as it lives.
const LIFE: &str = "service.lock";
const LOG: &str = "service.log";
/// Once the log is longer than this, its older half goes.
const LOG_BYTES: u64 = 1 << 20;
/// How long a round takes when no command says.
const ROUND: u64 = 4 * 3600;
/// Who ends sooner than this did little, so the next try can wait.
const SOON: u64 = 60;
const LONGEST_PAUSE: u64 = 600;
/// How often the supervisor and its commands look around. They also end calls in time before the
/// other computer makes them again, so a quicker lease needs quicker looks.
const LOOK: Duration = Duration::from_millis(500);

#[derive(clap::Subcommand)]
pub enum Action {
    /// Keep a command going. The same name again replaces it.
    Start {
        /// What to call it. Otherwise it goes by its first word.
        #[arg(long)]
        name: Option<String>,
        /// What you would type after `spool`. It has to be able to run for long.
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        command: Vec<String>,
    },
    /// See what is kept going and how each last run ended.
    Status,
    /// Finish what runs and start nothing again. Without a name, all of it.
    Stop { name: Option<String> },
    /// What the system starts when you sign in.
    #[command(hide = true)]
    Run {
        /// This is the copy that works for the original on Windows.
        #[arg(long)]
        copied: bool,
    },
}

/// What adds missions at set times: `spool queue schedule`.
const SCHEDULE: &str = "schedule";

/// A command as somebody wants it. What is missing in this record, or new in
/// it, comes from another version of Spool.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Order {
    /// What follows `spool`, without its time.
    args: Vec<String>,
    /// How long it may run at a time. Zero for one that has no end of its own.
    seconds: u64,
    /// File names in the command start here.
    folder: PathBuf,
    /// Two pools can share one folder, and so its supervisor.
    pool: PathBuf,
    /// Agents are often found only through this. It is here and not in what
    /// the system knows, because Windows has no place for it there.
    path: Option<String>,
    /// The other variables of the terminal that Spool or its agents cannot do without: where
    /// settings are, and how this computer reaches the internet.
    settings: Map<String>,
    /// How often the queue had been stopped. One more stop is for good.
    stops: Option<u64>,
    /// Tells it from the one before, which can have been the same.
    turn: u64,
}

/// The words for the parser.
pub fn typed(command: &[String]) -> Vec<OsString> {
    let command = match command.split_first() {
        Some((first, rest)) if first == "spool" && !rest.is_empty() => rest,
        _ => command,
    };
    let words = command.iter().map(String::as_str);
    ["spool"].into_iter().chain(words).map(Into::into).collect()
}

/// The same command, for another time.
pub(crate) fn without_time(command: Vec<String>) -> Vec<String> {
    let mut args = vec![];
    let mut rest = command.into_iter();
    while let Some(arg) = rest.next() {
        if arg == "--" {
            args.push(arg);
            args.extend(rest);
            break;
        }
        if arg == "--for-seconds" {
            rest.next();
        } else if !arg.starts_with("--for-seconds=") {
            args.push(arg);
        }
    }
    args
}

fn with_time(command: &[String], seconds: u64) -> Vec<String> {
    let mut args = command.to_vec();
    if seconds > 0 {
        let at = command
            .iter()
            .position(|arg| arg == "--")
            .unwrap_or(command.len());
        args.insert(at, "--for-seconds".into());
        args.insert(at + 1, seconds.to_string());
    }
    args
}

/// Where settings are and how this computer reaches the internet.
pub(crate) fn settings() -> Map<String> {
    let folders = ["XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME"].map(String::from);
    let names = folders.into_iter().chain(transport::network());
    names
        .filter_map(|name| {
            let value = env::var(&name).ok().filter(|value| !value.is_empty())?;
            Some((name, value))
        })
        .collect()
}

impl Order {
    /// What to keep going, and what it is called if nobody says.
    fn new(command: Vec<String>, state: &Path, pool: &Path) -> Result<(String, Self)> {
        let found = Cli::command().try_get_matches_from(typed(&command))?;
        let (mut leaf, mut words) = (&found, vec![]);
        while let Some((word, below)) = leaf.subcommand() {
            words.push(word);
            leaf = below;
        }
        let line = words.join(" ");
        ensure!(
            leaf.value_source("pool") != Some(ValueSource::CommandLine),
            "name the pool before that: spool --pool POOL service start {line}"
        );
        ensure!(
            !matches!(leaf.try_get_one("plan"), Ok(Some(true))),
            "--plan only shows what would happen, so there is nothing to keep going"
        );
        let number = |id| leaf.try_get_one::<u64>(id).ok().flatten().copied();
        let seconds = match number("for_seconds") {
            Some(0) => ROUND,
            Some(seconds) => seconds,
            None if line == "remote serve" || number("watch").is_some() => 0,
            None => bail!(
                "spool {line} ends by itself, so there is nothing to keep going. Name a command that can run for long, such as queue work, improve run or remote serve"
            ),
        };
        let mut args = without_time(command);
        // Then nobody would know the shift that it begins, or could stop it.
        if matches!(leaf.try_get_one("background"), Ok(Some(true))) {
            args.retain(|arg| !["--background", "--wait"].contains(&arg.as_str()));
        }
        // These end when somebody stops the queue.
        let stops = matches!(words[0], "queue" | "improve");
        let stops = stops.then(|| Queue::new(state).stop_generation());
        let order = Self {
            args,
            seconds,
            folder: env::current_dir()?,
            pool: pool.to_owned(),
            path: env::var_os("PATH").map(|path| path.to_string_lossy().into()),
            settings: settings(),
            stops: stops.transpose()?,
            turn: 0,
        };
        // This is no shift, and most of those who want it also want one.
        let name = match words[..] {
            ["queue", SCHEDULE] => SCHEDULE,
            _ => words[0],
        };
        Ok((name.to_owned(), order))
    }

    /// Whether it does the jobs of this folder, and not only shows them. Two computers with one
    /// queue take turns with that.
    fn works(&self) -> bool {
        self.stops.is_some()
    }
}

/// An order and what came of it so far.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    #[serde(flatten)]
    order: Order,
    /// Nobody wants it any more. It is here until it has finished.
    stopped: bool,
    /// It waits until the one that had its name before has finished.
    after: bool,
    starts: u64,
    /// When the run began that goes on now.
    since: Option<u64>,
    /// The process of that run.
    pid: Option<u32>,
    /// The program was replaced since then, so it runs the one before.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    older: bool,
    ended_at: Option<u64>,
    ended: Option<String>,
    error: Option<String>,
    /// When a run last failed, also if later ones went well.
    failed_at: Option<u64>,
    /// How many of the latest runs failed one after the other.
    failed_in_a_row: u64,
    /// When the first of them did, or the first one after a run that worked for a while.
    failing_since: Option<u64>,
    next_at: Option<u64>,
    /// How long it waited before the last start, or waits now.
    pause: u64,
}

/// A word of a command that somebody pastes into a shell.
pub(crate) fn quote(text: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_./-=:,@+%".contains(c);
    if !text.is_empty() && text.chars().all(plain) {
        text.to_owned()
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

/// What a command in this folder has to say so that it means this pool: nothing for the one that
/// it takes anyway.
pub(crate) fn naming(pool: &Path, folder: &Path) -> String {
    let rel = pool.strip_prefix(folder).unwrap_or(pool);
    match rel == Path::new("pool.json") {
        true => String::new(),
        false => format!("--pool {} ", quote(&rel.to_string_lossy())),
    }
}

impl Kept {
    fn due(&self) -> bool {
        // A clock that was set back must not keep it waiting.
        let left = self.next_at.unwrap_or(0).saturating_sub(now());
        left == 0 || left > LONGEST_PAUSE
    }

    /// Whoever stops the queue, from a phone for example, means it.
    fn halted(&self, stops: u64) -> bool {
        self.order.stops.is_some_and(|before| before < stops)
    }

    /// Another one at work is no failure. It ends at some point.
    fn failure(&self) -> Option<&String> {
        self.error.as_ref().filter(|error| !error.contains(BUSY))
    }

    /// Whether nobody can say yet that it works. It can fail as it did before.
    fn just_began(&self) -> bool {
        self.since.is_none_or(|at| now() < at + SOON)
    }

    fn is_queue(&self) -> bool {
        let args = self.order.args.iter().map(String::as_str);
        let mut words = args.filter(|arg| !arg.starts_with('-'));
        words.next() == Some("queue") && words.next() != Some(SCHEDULE)
    }

    fn status(&self, alive: bool) -> &'static str {
        match self.failure() {
            _ if !alive => "off",
            _ if self.stopped => "stopping",
            _ if self.after => "waiting",
            _ if self.since.is_some() => "running",
            Some(_) => "failed",
            None if self.next_at.is_some() => "waiting",
            None => "starting",
        }
    }

    fn command(&self) -> String {
        let words: Vec<_> = self.order.args.iter().map(|arg| quote(arg)).collect();
        format!("spool {}", words.join(" "))
    }

    fn row(&self, alive: bool) -> Value {
        json!({
            "status":self.status(alive), "command":self.command(), "starts":self.starts,
            "since":self.since.filter(|_| alive), "ended_at":self.ended_at, "ended":self.ended,
            "error":self.error, "failed_at":self.failed_at,
            "failed_in_a_row":self.failed_in_a_row, "next_at":self.next_at.filter(|_| alive),
            "pid":self.pid.filter(|_| alive),
        })
    }

    /// The same for a person, beside its name.
    fn text(&self, name: &str, wide: usize, alive: bool) -> String {
        let ago = |at: Option<u64>| countdown(now().saturating_sub(at.unwrap_or(0)).max(1));
        let next = match self.next_at.filter(|at| *at > now()) {
            Some(at) => format!("starts again in {}", countdown(at - now())),
            None => "starts again with the next round".into(),
        };
        let failed = |at| match self.failed_in_a_row {
            0 | 1 => format!("failed {} ago", ago(at)),
            many => format!("failed {} ago, {many} times in a row", ago(at)),
        };
        let mut lines = vec![match self.status(alive) {
            "off" => "does not run".into(),
            "stopping" if self.since.is_none() && !self.after => "stays off".into(),
            "stopping" => "finishes what it began, then stays off".into(),
            "running" => format!("running for {}", ago(self.since)),
            "failed" => format!("{}, {next}", failed(self.ended_at)),
            _ if self.after => "starts once the one before it has finished".into(),
            _ if self.error.is_some() => format!("waits, because one runs here already, {next}"),
            _ if self.ended_at.is_some() => format!("ended {} ago, {next}", ago(self.ended_at)),
            _ => "waits for its start".into(),
        }];
        match self.starts {
            0 => {}
            1 => lines[0] += ", started once",
            many => lines[0] += &format!(", started {many} times"),
        }
        if self.failed_at.is_some() && self.status(alive) != "failed" {
            lines[0] += &format!(", last {}", failed(self.failed_at));
        }
        lines.push(self.command());
        if self.status(alive) == "failed" {
            lines.push(format!("To try now: {}", self.again(name)));
        }
        if let Some(error) = self.failure() {
            let before = self
                .since
                .filter(|_| alive)
                .map_or("", |_| "Before that it failed: ");
            lines.push(format!("{before}{error}"));
        }
        let gap = format!("\n{:wide$}  ", "");
        format!("{name:wide$}  {}\n", lines.join(&gap))
    }

    /// What gives this command anew, from the folder it belongs to.
    fn again(&self, name: &str) -> String {
        let pool = match self.order.pool.as_os_str().is_empty() {
            true => String::new(),
            false => naming(&self.order.pool, &self.order.folder),
        };
        let args = with_time(&self.order.args, self.order.seconds);
        let args: Vec<_> = args.iter().map(|arg| quote(arg)).collect();
        format!(
            "spool {pool}service start --name {} {}",
            quote(name),
            args.join(" ")
        )
    }

    /// Which of these programs whoever asks finds, and this command would not.
    fn blind(&self, programs: &BTreeSet<String>) -> Vec<String> {
        let Some(path) = &self.order.path else {
            return vec![];
        };
        let there = |name: &String| transport::program_in(path.as_ref(), name).is_some();
        let here = |name: &&String| transport::program(name).is_some();
        let lost = programs.iter().filter(|name| !there(name)).filter(here);
        lost.cloned().collect()
    }

    /// The proxy through which this command reaches the internet, without a password that its
    /// address can have.
    fn proxy(&self) -> Option<(String, u16)> {
        let names = ["https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY"];
        let value = names
            .iter()
            .find_map(|name| self.order.settings.get(*name))?;
        let (scheme, rest) = value.split_once("://").unwrap_or(("http", value));
        let address = rest.split('/').next()?.rsplit('@').next()?;
        let usual = match scheme {
            "http" => 80,
            "https" => 443,
            _ => 1080,
        };
        let named = address
            .rsplit_once(':')
            .and_then(|(host, port)| Some((host, port.parse().ok()?)));
        let (host, port) = named.unwrap_or((address, usual));
        Some((host.trim_matches(['[', ']']).to_owned(), port))
    }

    fn older(&self, alive: bool) -> Option<handover::Older> {
        (alive && self.older)
            .then_some(self.pid)
            .flatten()
            .and_then(handover::older)
    }

    /// Writes down how a run ended and when the next one may start.
    fn finish(&mut self, status: Option<String>, error: Option<String>, quick: bool) {
        let worked = !self.just_began();
        (self.since, self.ended_at, self.after, self.pid) = (None, Some(now()), false, None);
        self.older = false;
        (self.ended, self.error) = (status, error);
        let busy = self.error.is_some() && self.failure().is_none();
        if self.failure().is_some() {
            self.failed_at = self.ended_at;
            if worked || self.failed_in_a_row == 0 {
                self.failing_since = self.ended_at;
            }
            self.failed_in_a_row += 1;
        } else if !busy {
            self.failed_in_a_row = 0;
        }
        if !busy {
            self.pause = if quick { pause(self.pause) } else { 0 };
        }
        let wait = if busy { SOON } else { self.pause };
        self.next_at = (wait > 0).then(|| now() + wait);
    }
}

/// All that is kept going for one pool.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Book {
    version: u8,
    /// Runs the commands. An update puts a newer one at the same place.
    program: PathBuf,
    /// Shifts that only end their calls, since the supervisor became another program. It is
    /// the same process, so only it can clear them away.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    left: Vec<u32>,
    commands: Map<Kept>,
}

impl Book {
    fn wanted(&self) -> impl Iterator<Item = (&String, &Kept)> {
        self.commands.iter().filter(|(_, kept)| !kept.stopped)
    }

    /// What is gone, so that the system starts none of these any more, and one of them.
    fn lost(&self) -> Option<(&Path, &String, &Kept)> {
        let gone = |path: &Path| path.is_absolute() && matches!(path.try_exists(), Ok(false));
        let (name, kept) = self
            .wanted()
            .find(|(_, kept)| !gone(&kept.order.pool))
            .or_else(|| self.wanted().next())?;
        let paths = [&*self.program, &*kept.order.pool];
        let path = paths.into_iter().find(|path| gone(path))?;
        Some((path, name, kept))
    }
}

/// An empty one if there is none.
fn load(state: &Path) -> Result<Book> {
    let path = state.join(RECORD);
    if !path.try_exists()? {
        return Ok(Book::default());
    }
    let book: Book = read(&path)?;
    ensure!(book.version == 1, "{} has an unknown form", path.display());
    Ok(book)
}

fn load_or_empty(state: &Path) -> Result<(Book, bool)> {
    match load(state) {
        Ok(book) => Ok((book, false)),
        Err(err) if err.root_cause().is::<io::Error>() => Err(err),
        Err(_) => Ok((Book::default(), true)),
    }
}

fn store(state: &Path, book: &mut Book) -> Result<()> {
    book.version = 1;
    save(&state.join(RECORD), book)
}

/// The right to change the record. A terminal can do so while the supervisor
/// does, and neither may miss what the other wrote.
fn hold(state: &Path) -> Result<File> {
    wait(&state.join("service-edit.lock"))
}

/// Whether the supervisor of this pool lives.
pub(crate) fn alive(state: &Path) -> bool {
    held(&state.join(LIFE))
}

/// The book of a live supervisor, or an empty one.
fn live(state: &Path) -> Book {
    alive(state)
        .then(|| load(state).ok())
        .flatten()
        .unwrap_or_default()
}

/// For a queue that starts again after each shift, and with the reason if its
/// last one failed or if another computer works on it now. `stops` says how often
/// somebody has stopped the queue.
pub(crate) fn kept_queue(state: &Path, stops: u64) -> Option<Value> {
    let book = live(state);
    let (_, kept) = book
        .wanted()
        .find(|(_, kept)| kept.is_queue() && !kept.halted(stops))?;
    let mut row = json!({"error":kept.failure()});
    if let Some(turn) = turn(state).filter(|turn| !turn.works) {
        row["waits"] = json!(turn.says);
    }
    Some(row)
}

/// Whose turn it is, if two computers share this queue.
fn turn(state: &Path) -> Option<turns::Kept> {
    Lease::load(state).ok()??;
    let mut turn = turns::Kept::load(state);
    if turn.says.is_empty() {
        turn.says = "It asks the lease whose turn it is.".into();
    }
    Some(turn)
}

/// Whether somebody still has to stop this, also if nothing runs at the moment.
pub(crate) fn knows(state: &Path, name: &str) -> bool {
    load(state).is_ok_and(|book| book.commands.contains_key(name))
}

/// Whether this is started again and again until somebody stops it.
pub(crate) fn keeps(state: &Path, name: &str) -> bool {
    live(state)
        .commands
        .get(name)
        .is_some_and(|kept| !kept.stopped)
}

/// What is started again and again without success: its name, why it failed,
/// whether it is the queue, and since when.
pub(crate) fn failing(state: &Path) -> Vec<(String, String, bool, Option<u64>)> {
    let bad = |(name, kept): (&String, &Kept)| {
        let why = kept.failure().filter(|_| kept.just_began())?;
        let (queue, since) = (kept.is_queue(), kept.failing_since);
        Some((name.clone(), why.clone(), queue, since))
    };
    live(state).wanted().filter_map(bad).collect()
}

/// What is kept going and does not run, also not after the next sign-in, because something is
/// gone: one of its names, whether that is the queue, and what is gone.
pub(crate) fn lost(state: &Path) -> Option<(String, bool, PathBuf)> {
    let book = load(state).ok().filter(|_| !alive(state))?;
    let (path, name, kept) = book.lost()?;
    Some((name.clone(), kept.is_queue(), path.to_owned()))
}

/// Schedules that are kept going and add no job until somebody does something: the command, the
/// schedule and what is wrong.
pub(crate) fn stuck_schedules(state: &Path) -> Vec<(String, String, queue::schedule::Stuck)> {
    let file = |kept: &Kept| {
        let mut words = kept.order.args.iter().filter(|arg| !arg.starts_with('-'));
        let ours = words.next()? == "queue" && words.next()? == SCHEDULE;
        Some(kept.order.folder.join(words.next().filter(|_| ours)?))
    };
    let mut all = vec![];
    for (name, kept) in live(state).wanted() {
        let stuck = file(kept).map(|file| queue::schedule::stuck(state, &file));
        let stuck = stuck.into_iter().flatten();
        all.extend(stuck.map(|(one, stuck)| (name.clone(), one, stuck)));
    }
    all
}

/// What a kept command does not find any more, although whoever asks does: its name, these
/// programs, and what gives it the `PATH` from here. A version manager puts an agent into another
/// folder with every version.
pub(crate) fn blind(state: &Path, pool: &Pool) -> Vec<(String, Vec<String>, String)> {
    let book = live(state);
    if book.wanted().next().is_none() {
        return vec![];
    }
    let here = |r: &&crate::spec::Resource| !r.disabled && r.host.is_none();
    let agents = pool.resources.values().filter(here);
    let agents = agents.flat_map(|r| [name::tool(r), r.command.first().map(String::as_str)]);
    let readers = pool.collectors.values().map(|c| c.program());
    let programs: BTreeSet<_> = agents
        .chain(readers)
        .flatten()
        .filter(|name| !name.contains(['/', '\\']))
        .map(String::from)
        .collect();
    let lost = |(name, kept): (&String, &Kept)| {
        let lost = kept.blind(&programs);
        (!lost.is_empty()).then(|| (name.clone(), lost, kept.again(name)))
    };
    book.wanted().filter_map(lost).collect()
}

/// Whether something takes a connection there. A name that leads nowhere can take long.
fn answers((host, port): (String, u16)) -> bool {
    const PATIENCE: Duration = Duration::from_secs(2);
    let (tell, hear) = mpsc::channel();
    thread::spawn(move || {
        let all = (host.as_str(), port)
            .to_socket_addrs()
            .into_iter()
            .flatten();
        let mut all = all.map(|at| TcpStream::connect_timeout(&at, PATIENCE));
        let _ = tell.send(all.any(|line| line.is_ok()));
    });
    hear.recv_timeout(PATIENCE).unwrap_or(false)
}

/// What a kept command cannot reach, although all its calls go through that: its name, the
/// proxy, and what gives it the way to the internet from here. It has the one of the terminal in
/// which it began, and a laptop goes from place to place.
pub(crate) fn cut_off(state: &Path) -> Vec<(String, String, String)> {
    let gone = |(name, kept): (&String, &Kept)| {
        let (host, port) = kept.proxy()?;
        let proxy = format!("{host}:{port}");
        (!answers((host, port))).then(|| (name.clone(), proxy, kept.again(name)))
    };
    live(state).wanted().filter_map(gone).collect()
}

/// One line for everything that happens.
fn log(state: &Path, mut row: Value) {
    row["at"] = json!(now());
    let path = state.join(LOG);
    if fs::symlink_metadata(&path).is_ok_and(|file| file.file_type().is_symlink()) {
        return;
    }
    let mut options = File::options();
    options.create(true).append(true).read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let Ok(mut file) = options.open(&path) else {
        return;
    };
    let len = file.metadata().map_or(0, |file| file.len());
    if len > LOG_BYTES {
        let mut text = vec![];
        if file
            .seek(SeekFrom::Start(0))
            .and_then(|_| file.read_to_end(&mut text))
            .is_ok()
        {
            let newer = &text[text.len() / 2..];
            let line = newer.iter().position(|byte| *byte == b'\n');
            let half = &newer[line.map_or(newer.len(), |at| at + 1)..];
            let end = half.iter().rposition(|byte| *byte == b'\n');
            let half = &half[..end.map_or(0, |at| at + 1)];
            if let Ok(mut new) = tempfile::NamedTempFile::new_in(state)
                && new.write_all(half).is_ok()
                && writeln!(new, "{row}").is_ok()
                && replace(new, &path).is_ok()
            {
                return;
            }
        }
    }
    let mut last = [0];
    let end = len > 0
        && file
            .seek(SeekFrom::End(-1))
            .and_then(|_| file.read_exact(&mut last))
            .is_ok();
    let prefix = if end && last[0] != b'\n' { "\n" } else { "" };
    // One write, so that whoever reads along never gets half a row.
    let _ = file.write_all(format!("{prefix}{row}\n").as_bytes());
}

pub fn run(action: Action, state: &Path, pool: &Path, allow_sleep: bool) -> Result<Value> {
    let entry = Entry::new(state)?;
    if !matches!(action, Action::Status) {
        fs::create_dir_all(state)?;
    }
    match action {
        Action::Start { name, mut command } => {
            // Tests work among these too. So no mistake in one of them can add
            // something to the sign-in of this computer.
            let passing = crate::storage::temp().canonicalize();
            ensure!(
                !passing.is_ok_and(|dir| pool.starts_with(dir)),
                "temporary files do not last, so nothing is kept going for {}. Move its folder first, \
                 then run `spool pool --moved` in it",
                pool.display()
            );
            if command.len() > 1 && command[0] == "spool" {
                command.remove(0);
            }
            if allow_sleep {
                command.insert(0, "--allow-sleep".into());
            }
            let (first, order) = Order::new(command, state, pool)?;
            start(&name.unwrap_or(first), order, &entry, state, pool)
        }
        Action::Status => Ok(status(&entry, state, pool)),
        Action::Stop { name } => stop(name.as_deref(), &entry, state),
        Action::Run { copied } => Keeper::new(state, pool).run(&entry, copied),
    }
}

fn start(name: &str, mut order: Order, entry: &Entry, state: &Path, pool: &Path) -> Result<Value> {
    identifier(name)?;
    let life = state.join(LIFE);
    let hold = hold(state)?;
    let alive = held(&life);
    // One that cannot be understood has nothing left to keep.
    let (mut book, _) = load_or_empty(state)?;
    let program = absolute(crate::upkeep::spool()?)?;
    let moved = book.program != program;
    book.program = program;
    let old = book.commands.remove(name);
    order.turn = old.as_ref().map_or(0, |old| old.order.turn);
    let runs = alive
        && old
            .as_ref()
            .is_some_and(|old| old.since.is_some() || old.after);
    let again = matches!(&old, Some(same) if runs && !same.stopped && same.order == order);
    let kept = match old {
        Some(same) if again => same,
        // Whoever asks again does not want to wait either.
        _ => {
            order.turn += 1;
            Kept {
                order,
                after: runs,
                ..Kept::default()
            }
        }
    };
    book.commands.insert(name.into(), kept);
    // A supervisor that comes now waits for the record.
    entry.add(&book.program, pool, alive)?;
    // The same again changes nothing, so nothing is written.
    if !again || moved {
        store(state, &mut book)?;
    }
    // The next `start` has to find this one alive.
    let end = Instant::now() + Duration::from_secs(10);
    while !held(&life) && Instant::now() < end {
        thread::sleep(Duration::from_millis(50));
    }
    drop(hold);
    // Say right away if a file is missing or a port is in use.
    let kept = loop {
        let kept = load(state)?.commands.remove(name);
        let kept = kept.with_context(|| format!("somebody stopped {name} again"))?;
        let settled = kept
            .since
            .map_or(kept.ended_at.is_some(), |at| now() > at + 1);
        if settled || kept.after || Instant::now() > end {
            break kept;
        }
        thread::sleep(Duration::from_millis(100));
    };
    let alive = held(&life);
    let mut row = kept.row(alive);
    let again = match kept.status(alive) {
        "off" => "The system has not started it yet.",
        "failed" => "Spool keeps trying.",
        _ => "It starts again after each shift, after a crash and when you sign in.",
    };
    let linger = if cfg!(target_os = "linux") {
        "\nIt begins when you sign in. To let it run without that: loginctl enable-linger"
    } else {
        ""
    };
    row["version"] = json!(1);
    row["name"] = json!(name);
    row["summary"] = json!(format!(
        "{}\n{again}{linger}\nTo end it: spool service stop {name}",
        kept.text(name, name.len(), alive)
    ));
    Ok(row)
}

fn status(entry: &Entry, state: &Path, pool: &Path) -> Value {
    let (alive, known) = (alive(state), entry.known());
    let (mut book, error) = match load(state) {
        Ok(book) => (book, None),
        Err(err) => (Book::default(), Some(format!("{err:#}"))),
    };
    // Whoever stopped the queue meant these, too. The supervisor looks at one that waits for
    // its next try only when that is due.
    let stops = Queue::new(state).stop_generation().unwrap_or(0);
    for kept in book.commands.values_mut() {
        kept.stopped |= kept.halted(stops);
    }
    let wide = book.commands.keys().map(String::len).max().unwrap_or(0);
    let (mut commands, mut lines) = (Map::new(), String::new());
    for (name, kept) in &book.commands {
        let mut row = kept.row(alive);
        let mut text = kept.text(name, wide, alive);
        if let Some(older) = kept.older(alive) {
            row["waiting_on"] = json!({"pid": older.pid, "version": older.version});
            let gap = format!("\n{:wide$}  ", "");
            text = text.replacen('\n', &format!("{gap}{}\n", older.text()), 1);
        }
        commands.insert(name.clone(), row);
        lines += &text;
    }
    let lost = book.lost();
    let more = if let Some(error) = &error {
        format!(
            "The record cannot be read: {error}\nGive each command to spool service start again."
        )
    } else if let Some((path, name, kept)) = lost
        && known
    {
        let next = match path == book.program {
            true => format!("let this Spool start it: {}", kept.again(name)),
            false => "end it: spool service stop".into(),
        };
        format!(
            "It does not start when you sign in, because {} is gone.\nTo {next}",
            path.display()
        )
    } else {
        match book.wanted().next() {
            None if lines.is_empty() => {
                "Nothing is kept going. To begin: spool service start queue work --all-in --live --learn"
            }
            None => "Nothing starts again.",
            Some(_) if !known => {
                "The system does not know about this. Give a line from above to spool service start."
            }
            Some(_) if !alive => {
                "It starts when you sign in. To start now, give a line from above to spool service start."
            }
            Some(_) => "It also starts when you sign in.",
        }
        .into()
    };
    let pool = read::<Pool>(pool).ok();
    for (name, lost, again) in pool.iter().flat_map(|pool| blind(state, pool)) {
        if let Some(row) = commands.get_mut(&name) {
            row["finds_no"] = json!(lost);
        }
        lines += &format!(
            "\n{name} does not find {}, and this terminal does. To let it look where this one looks:\n{again}\n",
            lost.join(" and ")
        );
    }
    for (name, one, stuck) in stuck_schedules(state) {
        if let Some(row) = commands.get_mut(&name) {
            row["stuck"][&one] = json!(stuck.why);
        }
        lines += &format!("\n{}\n", crate::show::plain(&stuck.why));
    }
    for (name, proxy, again) in cut_off(state) {
        if let Some(row) = commands.get_mut(&name) {
            row["cannot_reach"] = json!(proxy);
        }
        lines += &format!(
            "\n{name} reaches the internet through the proxy {proxy}, and that gives no answer. To let it go the way of this terminal:\n{again}\n"
        );
    }
    let gap = if lines.is_empty() { "" } else { "\n" };
    let mut row = json!({
        "version":1, "running":alive, "starts_at_sign_in":known && lost.is_none(), "commands":commands, "error":error,
    });
    if let Some(turn) = turn(state).filter(|_| alive) {
        row["turn"] = json!({"works":turn.works, "says":turn.says});
        lines += &format!("{gap}{}\n", turn.says);
    }
    row["summary"] = json!(format!("{lines}{gap}{more}"));
    row
}

fn stop(name: Option<&str>, entry: &Entry, state: &Path) -> Result<Value> {
    let _hold = hold(state)?;
    let alive = alive(state);
    let (mut book, unreadable) = load_or_empty(state)?;
    if let Some(name) = name
        && !book.commands.contains_key(name)
    {
        ensure!(
            !unreadable,
            "the record cannot be read, so {name} cannot be stopped by name. To stop all of it: spool service stop"
        );
        let names: Vec<_> = book.wanted().map(|(id, _)| id.as_str()).collect();
        let names = match names.join(", ") {
            none if none.is_empty() => "Nothing is".into(),
            names => format!("This is: {names}"),
        };
        bail!("{name} is not kept going. {names}");
    }
    let (mut stopped, mut finishing, mut already) = (vec![], vec![], vec![]);
    let mut commands = vec![];
    for (id, kept) in &mut book.commands {
        if name.is_some_and(|name| name != id) {
            continue;
        }
        commands.push(kept.order.args.clone());
        if !kept.stopped {
            kept.stopped = true;
            stopped.push(id.clone());
        } else {
            already.push(id.clone());
        }
        if kept.stopped && alive && (kept.since.is_some() || kept.after) {
            finishing.push(id.clone());
        }
    }
    if !alive {
        book.commands
            .retain(|id, kept| !kept.stopped || name.is_some_and(|name| name != id));
    }
    crate::again::stopped(state, name.map(|_| &commands[..]));
    let left = book.wanted().next().is_some();
    if left || alive {
        // The supervisor drops what has finished, and the record at the end.
        store(state, &mut book)?;
    } else {
        let _ = fs::remove_file(state.join(RECORD));
    }
    if !left {
        entry.remove()?;
        if !alive {
            entry.unload();
        }
    }
    let said = |what, names: &[String]| {
        let names = (!names.is_empty()).then(|| names.join(", "));
        names.map(|names| format!("{what}: {names}"))
    };
    let lines = [
        said("Stopped for good", &stopped),
        said("Already stopped", &already),
        said("Still finishing what it began", &finishing),
    ];
    let mut text = lines.into_iter().flatten().collect::<Vec<_>>().join("\n");
    if text.is_empty() {
        let empty = if unreadable {
            "The record cannot be read, so nothing is kept going. Give each command to spool service start again."
        } else {
            "Nothing is kept going."
        };
        text = empty.into();
    }
    Ok(
        json!({"version":1, "stopped":stopped, "already":already, "finishing":finishing, "summary":text}),
    )
}

/// This factory was moved, so the system starts nothing at its old place any more.
pub(crate) fn forget(old: &Path, state: &Path) -> Result<()> {
    let entry = Entry::new(old)?;
    if entry.known() {
        entry.remove()?;
        // One that still ends its work came along and goes by itself.
        if !alive(state) {
            entry.unload();
        }
    }
    Ok(())
}

fn follow_links(out: &mut PathBuf, path: &Path, links: &mut u8) {
    for part in path.components() {
        match part {
            Component::Prefix(_) | Component::RootDir => out.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else if !out.has_root() {
                    out.push(part);
                }
            }
            Component::Normal(name) => {
                out.push(name);
                if *links > 0
                    && let Ok(target) = fs::read_link(out.as_path())
                {
                    *links -= 1;
                    if target.is_absolute() {
                        out.clear();
                    } else {
                        out.pop();
                    }
                    follow_links(out, &target, links);
                }
            }
        }
    }
}

fn linked(path: &Path, mut links: u8) -> PathBuf {
    let mut out = PathBuf::new();
    follow_links(&mut out, path, &mut links);
    out
}

/// The pool to begin with, once it is there. A disk can come later than the sign-in, but what
/// is missing in the home folder was deleted. The system knows only the pool of whoever asked
/// last, and what is kept going for another one in that folder goes on without that.
pub fn await_pool(pool: &Path) -> Option<PathBuf> {
    let home = env::home_dir().and_then(|home| home.canonicalize().ok());
    while let Ok(false) = pool.try_exists() {
        let book = load(&pool.with_file_name(".spool")).unwrap_or_default();
        let mut others = book.wanted().map(|(_, kept)| &kept.order.pool);
        if let Some(other) = others.find(|other| other.exists()) {
            return Some(other.clone());
        }
        let target = linked(pool, 40);
        if home.as_ref().is_some_and(|home| target.starts_with(home)) {
            return None;
        }
        thread::sleep(Duration::from_secs(5));
    }
    Some(pool.to_owned())
}

static KEPT: AtomicBool = AtomicBool::new(false);

/// Whether `spool service` started this command.
pub(crate) fn kept() -> bool {
    KEPT.load(Ordering::Acquire)
}

/// Whether this command starts again once its time is up.
pub(crate) fn goes_on() -> bool {
    kept() && queue::ENDED.load(Ordering::Acquire) == 0
}

/// What the other computer that shares this queue leaves to the jobs of this command.
static CALLS: AtomicU8 = AtomicU8::new(Calls::Free as u8);

/// Whether a job may make no further call, because another computer can go on with it by now.
pub(crate) fn last_calls() -> bool {
    CALLS.load(Ordering::Acquire) >= Calls::Last as u8
}

/// Whether that one can make the calls again that still run here.
pub(crate) fn calls_over() -> bool {
    CALLS.load(Ordering::Acquire) >= Calls::Over as u8
}

/// Ends this command, and no other, once the supervisor closes its input or is
/// gone.
pub fn follow(command: &Typed, state: &Path) {
    KEPT.store(true, Ordering::Release);
    // These have nothing to finish. Every write of theirs is atomic.
    let endless = matches!(
        command,
        Typed::Usage { .. }
            | Typed::Remote {
                action: remote::Action::Serve(_)
            }
    );
    let (state, before) = (state.to_owned(), Lost::load(state));
    thread::spawn(move || {
        let _ = io::copy(&mut io::stdin().lock(), &mut io::sink());
        if endless {
            std::process::exit(0);
        }
        // Nothing else tells what it finishes that the turn of this computer is over. That can come
        // later, and from the next supervisor.
        let look = || {
            if let (Some(before), Some(lost)) = (before, Lost::load(&state)) {
                CALLS.fetch_max(lost.since(before) as u8, Ordering::AcqRel);
            }
        };
        look();
        queue::ENDED.fetch_add(1, Ordering::AcqRel);
        loop {
            thread::sleep(LOOK / crate::lease::pace());
            look();
        }
    });
}

/// A program that is not hit by what happens to this one, and that nobody waits for.
pub(crate) fn apart(program: impl AsRef<Path>) -> Command {
    let mut command = Command::new(program.as_ref());
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
        let (input, output, errors) = (io::stdin(), io::stdout(), io::stderr());
        let mine = [
            input.as_raw_handle(),
            output.as_raw_handle(),
            errors.as_raw_handle(),
        ];
        for handle in mine {
            // It would have these too, and whoever reads what this one prints
            // would wait until that one ends.
            // SAFETY: a plain call, which fails without a handle.
            unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
        }
    }
    #[cfg(unix)]
    {
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        command = crate::own_umask(command);
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        std::os::windows::process::CommandExt::creation_flags(&mut command, CREATE_NO_WINDOW);
    }
    command
}

/// Starts a supervisor that nobody waits for. Only Windows needs this.
fn release(program: &Path, pool: &Path, more: &[&str]) -> Result<()> {
    let mut command = apart(program);
    // The app can end, and this goes on.
    command.env_remove("SPOOL_FROM_APP");
    command.arg("--pool").arg(pool).args(["service", "run"]);
    command
        .args(more)
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    command.stderr(Stdio::null()).spawn()?;
    Ok(())
}

pub(crate) type Stamp = Option<(u64, SystemTime, u64)>;

/// Tells a file from another one that took its place.
pub(crate) fn stamp(program: &Path) -> Stamp {
    let file = fs::metadata(program).ok()?;
    #[cfg(unix)]
    let id = std::os::unix::fs::MetadataExt::ino(&file);
    #[cfg(not(unix))]
    let id = 0;
    Some((id, file.modified().ok()?, file.len()))
}

/// A command while it runs.
struct Run {
    child: Child,
    order: Order,
    began: Instant,
    seconds: u64,
    /// The program was replaced after this began, so the next one takes over.
    leaves: bool,
    /// All that it prints. The file has no name, so nobody has to remove it.
    said: File,
}

impl Run {
    fn last_line(&mut self) -> String {
        let mut tail = vec![];
        let long = self.said.metadata().map_or(0, |file| file.len());
        let from = SeekFrom::Start(long.saturating_sub(64 << 10));
        let _ = self
            .said
            .seek(from)
            .and_then(|_| self.said.read_to_end(&mut tail));
        let text = String::from_utf8_lossy(&tail);
        text.trim_end().lines().next_back().unwrap_or("").to_owned()
    }
}

/// Whether this child still lives. One that has ended is cleared away.
fn lives(_child: u32) -> bool {
    #[cfg(unix)]
    let lives = i32::try_from(_child).is_ok_and(|child| {
        let mut status = 0;
        // SAFETY: a plain call. A process that is no child of this one is an error.
        unsafe { libc::waitpid(child, &mut status, libc::WNOHANG) == 0 }
    });
    #[cfg(not(unix))]
    let lives = false;
    lives
}

/// One change to write into the record, unless the command got a new order.
enum Note {
    Started {
        name: String,
        order: Order,
        at: u64,
        pid: u32,
    },
    Ended {
        name: String,
        order: Order,
        status: Option<String>,
        error: Option<String>,
        quick: bool,
    },
}

impl Note {
    fn apply(self, book: &mut Book) {
        match self {
            Self::Started {
                name,
                order,
                at,
                pid,
            } => {
                if let Some(kept) = book
                    .commands
                    .get_mut(&name)
                    .filter(|kept| kept.order == order)
                {
                    kept.starts += 1;
                    (kept.since, kept.next_at, kept.after, kept.pid) =
                        (Some(at), None, false, Some(pid));
                    kept.older = false;
                }
            }
            Self::Ended {
                name,
                order,
                status,
                error,
                quick,
            } => {
                if let Some(kept) = book
                    .commands
                    .get_mut(&name)
                    .filter(|kept| kept.order == order)
                {
                    kept.finish(status, error, quick);
                }
            }
        }
    }
}

struct Keeper<'a> {
    state: &'a Path,
    pool: &'a Path,
    record: PathBuf,
    book: Book,
    marked: Stamp,
    reads: u64,
    writes: u64,
    stop_checks: u64,
    own: Stamp,
    /// The program that new runs start with.
    program: Stamp,
    turns: Option<Turns>,
    looked: Option<Instant>,
    /// What the jobs here were told last.
    calls: Calls,
}

impl<'a> Keeper<'a> {
    fn new(state: &'a Path, pool: &'a Path) -> Self {
        Self {
            state,
            pool,
            record: state.join(RECORD),
            book: Book::default(),
            marked: None,
            reads: 1,
            writes: 0,
            stop_checks: 0,
            own: None,
            program: None,
            turns: None,
            looked: None,
            calls: Calls::Free,
        }
    }
    /// Begins to share the queue with another computer, or ends that, once somebody said so.
    fn share(&mut self, wanted: bool) {
        if self
            .looked
            .is_some_and(|at| at.elapsed() < Duration::from_secs(5))
        {
            return;
        }
        self.looked = Some(Instant::now());
        let lease = match Lease::load(self.state) {
            Ok(lease) => lease,
            Err(err) => {
                return self.log(json!({"event":"turn", "error":format!("{err:#}")}));
            }
        };
        let same = |turns: &Turns| lease.as_ref().is_some_and(|lease| turns.with(lease));
        if self.turns.as_ref().is_some_and(same) {
            return;
        }
        if let Some(turns) = self.turns.take() {
            turns.end();
        }
        self.turns = lease.map(|lease| Turns::begin(self.state, self.pool, lease, wanted));
    }
    fn log(&self, row: Value) {
        log(self.state, row);
    }

    fn load(&self) -> Result<Option<Book>> {
        match load(self.state) {
            Ok(book) => Ok(Some(book)),
            Err(err) => {
                self.log(json!({"event":"unreadable", "error":format!("{err:#}")}));
                // Such as a folder that macOS keeps closed until the person agrees.
                // The system tries again.
                if err.root_cause().is::<io::Error>() {
                    return Err(err);
                }
                // Trying again would not help, so end as if all was well.
                Ok(None)
            }
        }
    }

    fn edit(&mut self, change: impl FnOnce(&mut Book)) -> Result<bool> {
        let _hold = hold(self.state)?;
        let Some(mut book) = self.load()? else {
            return Ok(false);
        };
        change(&mut book);
        store(self.state, &mut book)?;
        self.book = book;
        self.marked = stamp(&self.record);
        self.writes += 1;
        Ok(true)
    }

    fn refresh(&mut self) -> Result<bool> {
        let mark = stamp(&self.record);
        if mark != self.marked {
            let Some(book) = self.load()? else {
                return Ok(false);
            };
            self.book = book;
            self.reads += 1;
            self.marked = mark;
        }
        Ok(true)
    }

    fn run(mut self, entry: &Entry, copied: bool) -> Result<Value> {
        // Two would do everything twice. Another one waits here, and goes on
        // once this one is gone.
        let life = wait(&self.state.join(LIFE))?;
        {
            let _hold = hold(self.state)?;
            self.marked = stamp(&self.record);
            let Some(book) = self.load()? else {
                return Ok(Value::Null);
            };
            self.book = book;
        }
        let this = absolute(env::current_exe()?)?;
        if cfg!(windows) && !copied {
            // A program that runs cannot be replaced there. So a copy does this
            // work, and an update finds the original at rest between two rounds.
            let copy = self.state.join("service.exe");
            let mut tries = 100;
            while let Err(err) = fs::copy(&this, &copy) {
                // The copy before this one can take a moment to leave.
                tries -= 1;
                ensure!(tries > 0, "cannot write {}: {err}", copy.display());
                thread::sleep(Duration::from_millis(50));
            }
            drop(life);
            release(&copy, self.pool, &["--copied"])?;
            return Ok(Value::Null);
        }
        let own = stamp(if copied { &self.book.program } else { &this });
        (self.own, self.program) = (own, own);
        // Status still calls the last run running until this is written. Do it
        // before `began`, so whoever waits for that sees how those runs ended.
        if self.book.commands.values().any(|kept| kept.since.is_some())
            && !self.edit(|book| {
                // Nobody saw how these ended.
                for kept in book
                    .commands
                    .values_mut()
                    .filter(|kept| kept.since.is_some())
                {
                    kept.ended = Some("cut off".into());
                    (kept.since, kept.ended_at, kept.error, kept.pid) = (None, None, None, None);
                }
            })?
        {
            return Ok(Value::Null);
        }
        self.writes = 0;
        self.log(json!({"event":"began", "version":env!("CARGO_PKG_VERSION")}));
        // Shifts that only end their calls. No round waits for them.
        let mut finishing = vec![];
        loop {
            if !self.round(&mut finishing)? {
                return Ok(Value::Null);
            }
            if let Some(turns) = &self.turns
                && self.book.wanted().next().is_none()
            {
                turns.leave();
                (self.turns, self.looked) = (None, None);
            }
            {
                // A `start` that comes now waits, and then begins anew.
                let _hold = hold(self.state)?;
                if !self.refresh()? {
                    return Ok(Value::Null);
                }
                // The system ends all that is left together with this process.
                let left = !finishing.is_empty() || !self.book.left.is_empty();
                if self.book.wanted().next().is_none() && !left {
                    let _ = fs::remove_file(&self.record);
                    let error = entry.remove().err().map(|err| format!("{err:#}"));
                    self.log(json!({"event":"finished", "error":error, "record_reads":self.reads, "record_writes":self.writes, "stop_checks":self.stop_checks}));
                    drop(life);
                    entry.unload();
                    return Ok(Value::Null);
                }
            }
            self.upkeep()?;
            if !self.refresh()? {
                return Ok(Value::Null);
            }
            let new = stamp(&self.book.program);
            if new.is_none() || new == self.own {
                continue;
            }
            self.log(json!({"event":"renewed"}));
            #[cfg(unix)]
            {
                let more = finishing.iter().map(|(_, run): &(_, Run)| run.child.id());
                let more: Vec<_> = more.collect();
                if !more.is_empty() && !self.edit(|book| book.left.extend(more))? {
                    return Ok(Value::Null);
                }
                // The process stays the same, so the system does not notice.
                let mut next = crate::own_umask(Command::new(&self.book.program));
                next.arg("--pool").arg(self.pool).args(["service", "run"]);
                let err = std::os::unix::process::CommandExt::exec(&mut next);
                self.log(json!({"event":"renewed", "error":err.to_string()}));
            }
            #[cfg(windows)]
            {
                release(&self.book.program, self.pool, &[])?;
                return Ok(Value::Null);
            }
        }
    }

    /// Starts all of them and comes back once all have ended. Only a shift can still end its
    /// calls then, if it let go of all that the next one and an update need.
    fn round(&mut self, finishing: &mut Vec<(String, Run)>) -> Result<bool> {
        let mut began: Option<Instant> = None;
        let queue = Queue::new(self.state);
        let mut runs: Map<Run> = Map::new();
        loop {
            if self.book.left.iter().any(|child| !lives(*child)) {
                // A look clears each of them away, so a second one finds none of them.
                if !self.edit(|book| book.left.retain(|child| lives(*child)))? {
                    return Ok(false);
                }
            }
            let over = |(name, run): (&String, &mut Run)| {
                let status = run.child.try_wait().ok()??;
                Some((name.clone(), status))
            };
            let mut ended = vec![];
            for (name, status) in runs.iter_mut().filter_map(over).collect::<Vec<_>>() {
                if let Some(run) = runs.remove(&name) {
                    ended.push(self.finish(&name, run, status));
                }
            }
            for at in (0..finishing.len()).rev() {
                if let Ok(Some(status)) = finishing[at].1.child.try_wait() {
                    let (name, run) = finishing.remove(at);
                    let note = self.finish(&name, run, status);
                    if !runs.contains_key(&name) {
                        ended.push(note);
                    }
                }
            }
            // At the end of its round a shift goes aside by itself, and the next one may begin.
            for (name, run) in runs.iter_mut().filter(|(_, run)| !run.leaves) {
                let kept = self.book.commands.get(name);
                if kept.is_some_and(Kept::is_queue) && queue.finishes(run.child.id()) {
                    (run.leaves, run.child.stdin) = (true, None);
                    let (name, order) = (name.clone(), run.order.clone());
                    let status = Some("ends its calls".into());
                    ended.push(Note::Ended {
                        name,
                        order,
                        status,
                        error: None,
                        quick: false,
                    });
                }
            }
            let goes = |finishing: &[(String, Run)], name: &String| {
                finishing.iter().any(|(other, _)| other == name)
            };
            if !ended.is_empty()
                && !self.edit(|book| {
                    for note in ended {
                        note.apply(book);
                    }
                    book.commands.retain(|name, kept| {
                        !kept.stopped || runs.contains_key(name) || goes(finishing, name)
                    });
                })?
            {
                return Ok(false);
            }
            if !self.refresh()? {
                return Ok(false);
            }
            let changed = stamp(&self.book.program);
            if changed.is_some() && changed != self.program {
                // Each of them ends by itself, also a shift. One that somebody
                // else started goes on.
                self.program = changed;
                for run in runs.values_mut() {
                    (run.leaves, run.child.stdin) = (true, None);
                }
                self.log(json!({"event":"handover"}));
                if !self.edit(|book| {
                    for (name, run) in &runs {
                        let kept = book.commands.get_mut(name);
                        if let Some(kept) = kept.filter(|kept| kept.order == run.order) {
                            kept.older = true;
                        }
                    }
                })? {
                    return Ok(false);
                }
            }
            if runs.values().any(|run| run.leaves) {
                // A shift that let go of the queue finishes its jobs beside the next one.
                let held = queue.consumer_active().unwrap_or(true);
                let let_go = |name: &String| {
                    let kept = self.book.commands.get(name);
                    !held && kept.is_some_and(Kept::is_queue)
                };
                let (handed, others): (Map<_>, _) = std::mem::take(&mut runs)
                    .into_iter()
                    .partition(|(name, run)| run.leaves && let_go(name));
                runs = others;
                finishing.extend(handed);
            }
            let stops = if self
                .book
                .wanted()
                .any(|(_, kept)| kept.order.stops.is_some() && kept.due())
            {
                self.stop_checks += 1;
                queue.stop_generation()?
            } else {
                0
            };
            let gone = |name: &String, kept: &Kept| {
                kept.stopped && !runs.contains_key(name) && !goes(finishing, name)
            };
            if (self.book.wanted().any(|(_, kept)| kept.halted(stops))
                || self
                    .book
                    .commands
                    .iter()
                    .any(|(name, kept)| gone(name, kept)))
                && !self.edit(|book| {
                    for kept in book.commands.values_mut() {
                        kept.stopped |= kept.halted(stops);
                    }
                    book.commands.retain(|name, kept| !gone(name, kept));
                })?
            {
                return Ok(false);
            }
            let wanted = self.book.wanted().any(|(_, kept)| kept.order.works());
            self.share(wanted);
            let busy = || {
                let mut all = runs.values().chain(finishing.iter().map(|(_, run)| run));
                all.any(|run| run.order.works())
                    || !self.book.left.is_empty()
                    || queue.consumer_active().unwrap_or(true)
            };
            let mine = self
                .turns
                .as_ref()
                .is_none_or(|turns| turns.mine(wanted, busy));
            let calls = self.turns.as_ref().map_or(Calls::Free, Turns::calls);
            if calls > self.calls {
                // Whoever finishes its jobs without a supervisor or beside a newer shift reads it too.
                let error = Lost::say(self.state, calls).err();
                let error = error.map(|err| format!("{err:#}"));
                let over = calls == Calls::Over;
                self.log(json!({"event":"turn_lost", "calls_ended":over, "error":error}));
            }
            self.calls = calls;
            if !mine {
                for run in runs.values_mut().filter(|run| run.order.works()) {
                    run.child.stdin = None;
                }
                // Programs are renewed between two rounds, so also this one has an end.
                began.get_or_insert_with(Instant::now);
            }
            let longest = self
                .book
                .wanted()
                .filter(|(name, kept)| runs.contains_key(*name) || kept.due())
                .map(|(_, kept)| kept.order.seconds)
                .max();
            let length = longest.filter(|own| *own > 0).unwrap_or(ROUND);
            let left = began.map_or(length, |at| length.saturating_sub(at.elapsed().as_secs()));
            // One without an end of its own goes on until the others are done.
            // Windows replaces nothing that runs, so there the round waits for all of it.
            let waits = cfg!(windows) && !finishing.is_empty();
            let last = left == 0 && !waits && runs.values().all(|run| run.order.seconds == 0);
            for (name, run) in &mut runs {
                let same = |(id, kept): (&String, &Kept)| id == name && kept.order == run.order;
                let leaves = !self.book.wanted().any(same);
                if last || leaves {
                    run.child.stdin = None;
                }
                // Its last jobs keep nothing from the one that takes its place.
                run.leaves |= leaves;
            }
            let start: Vec<_> = if left > 0 {
                self.book
                    .wanted()
                    .filter(|(name, kept)| !runs.contains_key(*name) && kept.due())
                    .filter(|(_, kept)| mine || !kept.order.works())
                    .map(|(name, kept)| (name.clone(), kept.order.clone()))
                    .collect()
            } else {
                vec![]
            };
            if !start.is_empty() && began.is_none() {
                began = Some(Instant::now());
            }
            let mut started = vec![];
            let mut failed = None;
            for (name, order) in start {
                match self.begin(&name, &order, left) {
                    Ok((run, note)) => {
                        started.push(note);
                        if let Some(run) = run {
                            runs.insert(name, run);
                        }
                    }
                    Err(err) => {
                        failed = Some(err);
                        break;
                    }
                }
            }
            if failed.is_some() {
                runs.clear();
            }
            if !started.is_empty()
                && !self.edit(|book| {
                    for note in started {
                        note.apply(book);
                    }
                })?
            {
                return Ok(false);
            }
            if let Some(err) = failed {
                return Err(err);
            }
            let over = match self.book.wanted().next() {
                Some(_) => left == 0 && !waits,
                None => finishing.is_empty() && self.book.left.is_empty(),
            };
            if runs.is_empty() && over {
                return Ok(true);
            }
            thread::sleep(LOOK / crate::lease::pace());
        }
    }

    fn begin(&self, name: &str, order: &Order, left: u64) -> Result<(Option<Run>, Note)> {
        let home = |pool: &Path| {
            let pool = pool.canonicalize().unwrap_or_else(|_| pool.to_owned());
            pool.parent().map(Path::to_owned)
        };
        // The record came along when the folder of a factory was copied, or it has another name.
        if home(&order.pool) != home(self.pool) {
            let own = order.args.first().is_some_and(|word| word == name);
            let named = ["--name", name].into_iter().filter(|_| !own);
            let words = named.chain(order.args.iter().map(String::as_str));
            let words: Vec<_> = words.map(quote).collect();
            let error = format!(
                "it is of the factory in {}. To keep it going in this one too: spool service start {}",
                order.pool.parent().unwrap_or(&order.pool).display(),
                words.join(" ")
            );
            let note = self.ended(name, order.clone(), None, Some(error), true);
            return Ok((None, note));
        }
        let mut command = apart(&self.book.program);
        command.arg("--pool").arg(&order.pool).arg("--kept");
        let mut seconds = left;
        if order.seconds > 0 {
            seconds = left.min(order.seconds);
            command.args(with_time(&order.args, seconds));
        } else {
            command.args(&order.args);
        }
        let said = tempfile::tempfile_in(crate::storage::temp())?;
        // To write down that it runs can take longer than a short run.
        let began = Instant::now();
        let child = command
            .current_dir(&order.folder)
            .envs(order.path.as_ref().map(|path| ("PATH", path)))
            .envs(&order.settings)
            .stdin(Stdio::piped())
            .stdout(said.try_clone()?)
            .stderr(said.try_clone()?)
            .spawn();
        let child = match child {
            Ok(child) => child,
            Err(err) => {
                let (program, folder) = (self.book.program.display(), order.folder.display());
                let error = format!("cannot start {program} in {folder}: {err}");
                let note = self.ended(name, order.clone(), None, Some(error), true);
                return Ok((None, note));
            }
        };
        self.log(json!({"event":"started", "name":name, "seconds":seconds, "pid":child.id()}));
        let note = Note::Started {
            name: name.to_owned(),
            order: order.clone(),
            at: now(),
            pid: child.id(),
        };
        Ok((
            Some(Run {
                child,
                order: order.clone(),
                began,
                seconds,
                leaves: false,
                said,
            }),
            note,
        ))
    }

    fn finish(&self, name: &str, mut run: Run, status: ExitStatus) -> Note {
        let line = run.last_line();
        let told = told(&status, line.as_bytes());
        let error = cause(&status, &told, &line);
        // One that was asked to end, or had less time than that, was not quick.
        let quick =
            run.child.stdin.is_some() && run.began.elapsed().as_secs() < run.seconds.min(SOON);
        self.ended(name, run.order, reported(&told), error, quick)
    }

    /// Logs how a run ended and returns the change for the record.
    fn ended(
        &self,
        name: &str,
        order: Order,
        status: Option<String>,
        error: Option<String>,
        quick: bool,
    ) -> Note {
        self.log(json!({"event":"ended", "name":name, "status":status, "error":error}));
        Note::Ended {
            name: name.to_owned(),
            order,
            status,
            error,
            quick,
        }
    }

    /// Nothing runs now, so agents' programs and Spool itself can be replaced. While a shift
    /// still ends its calls that is only Spool itself.
    /// Before it is time this does nothing, and other programs need permission.
    fn upkeep(&self) -> Result<()> {
        let orders = || {
            self.book
                .wanted()
                .map(|(_, kept)| &kept.order)
                .filter(|order| order.pool == self.pool)
        };
        let mut command = apart(if cfg!(windows) {
            env::current_exe()?
        } else {
            self.book.program.clone()
        });
        #[cfg(windows)]
        command.env(crate::upkeep::ORIGINAL, &self.book.program);
        command.arg("--pool").arg(self.pool);
        command.args(["upkeep", "maintain", "--if-due"]);
        // It may use what the commands of this pool may use.
        for flag in ["--all-in", "--live"] {
            if orders().any(|order| {
                order
                    .args
                    .iter()
                    .take_while(|arg| *arg != "--")
                    .any(|arg| arg == flag)
            }) {
                command.arg(flag);
            }
        }
        let path = orders().find_map(|order| order.path.as_ref());
        command.envs(path.map(|path| ("PATH", path)));
        command.envs(orders().flat_map(|order| &order.settings));
        let (done, error) = match command.stdin(Stdio::null()).output() {
            Ok(out) => {
                let done = told(&out.status, &out.stdout);
                let err = String::from_utf8_lossy(&out.stderr);
                let error = if err.trim().is_empty() {
                    let std = String::from_utf8_lossy(&out.stdout);
                    cause(&out.status, &done, std.trim())
                } else {
                    let stderr = told(&out.status, &out.stderr);
                    cause(&out.status, &stderr, err.trim())
                };
                (done, error)
            }
            Err(err) => (Value::Null, Some(err.to_string())),
        };
        self.log(json!({"event":"upkeep", "status":reported(&done), "error":error}));
        Ok(())
    }
}

/// What a command printed as JSON, unless a signal ended it.
fn told(status: &ExitStatus, raw: &[u8]) -> Value {
    status
        .code()
        .and_then(|_| serde_json::from_slice(raw).ok())
        .unwrap_or_default()
}

/// What a command reported as its status, in at most 500 letters.
fn reported(told: &Value) -> Option<String> {
    told["status"]
        .as_str()
        .map(|text| text.chars().take(500).collect())
}

/// Why a command that failed ended, in at most 500 letters.
fn cause(status: &ExitStatus, told: &Value, said: &str) -> Option<String> {
    (!status.success()).then(|| {
        let text = told["error"]
            .as_str()
            .or_else(|| (!said.is_empty() && status.code().is_some()).then_some(said));
        text.map_or_else(
            || status.to_string(),
            |text| text.chars().take(500).collect(),
        )
    })
}

/// 10 seconds at first, then twice as long each time.
fn pause(last: u64) -> u64 {
    (last * 2).clamp(10, LONGEST_PAUSE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_wait_is_twice_as_long_up_to_ten_minutes() {
        let waits = std::iter::successors(Some(pause(0)), |last| Some(pause(*last)));
        let waits: Vec<_> = waits.take(8).collect();
        assert_eq!(waits, [10, 20, 40, 80, 160, 320, 600, 600]);
    }

    #[test]
    fn only_a_run_that_went_well_ends_the_failures_in_a_row() {
        let mut kept = Kept::default();
        let told = |kept: &Kept| {
            let row = kept.row(true);
            let text = kept.text("queue", 5, true);
            let line = text.lines().next().unwrap().to_owned();
            (
                row["failed_at"].clone(),
                row["failed_in_a_row"].clone(),
                line,
            )
        };
        kept.finish(None, None, false);
        let (at, times, line) = told(&kept);
        assert_eq!((at, times), (json!(null), json!(0)));
        assert!(!line.contains("failed"), "{line}");

        for _ in 0..3 {
            kept.finish(None, Some("broken".into()), true);
        }
        let failed_at = json!(kept.ended_at);
        // Another one at work is no failure, and does not say that all is well.
        kept.finish(None, Some(format!("the queue {BUSY}")), true);
        kept.ended_at = Some(now() + 5);
        assert_eq!(told(&kept).0, failed_at);
        kept.since = Some(now());
        let (_, times, line) = told(&kept);
        assert_eq!(times, 3);
        assert!(
            line.contains(", last failed ") && line.contains(" ago, 3 times in a row"),
            "{line}"
        );

        kept.finish(Some("verified".into()), None, false);
        let (at, times, line) = told(&kept);
        assert_eq!((at, times), (failed_at, json!(0)));
        assert!(
            line.contains(", last failed ") && line.ends_with(" ago"),
            "{line}"
        );
    }

    #[test]
    fn a_run_that_worked_for_a_while_begins_the_failures_anew() {
        let mut kept = Kept::default();
        let mut fail = |after: u64| {
            kept.since = Some(now() - after);
            kept.finish(None, Some("broken".into()), true);
            kept.failing_since.replace(7)
        };
        let began = now();
        assert!(fail(0) >= Some(began));
        assert_eq!(fail(1), Some(7));
        // For as long nobody was told of it.
        assert!(fail(SOON) >= Some(began));
        assert_eq!(fail(1), Some(7));
    }

    #[test]
    fn a_clock_that_was_set_back_keeps_nothing_waiting() {
        let due = |next_at| {
            let kept = Kept {
                next_at,
                ..Kept::default()
            };
            kept.due()
        };
        assert!(due(None) && due(Some(now())) && !due(Some(now() + 60)));
        assert!(due(Some(now() + 86400)));
    }

    #[test]
    fn a_record_of_another_version_can_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let old = r#"{"version":1,"new":1,"commands":{"queue":{"args":["queue","work"],"new":1}}}"#;
        fs::write(dir.path().join(RECORD), old).unwrap();
        let book = load(dir.path()).unwrap();
        assert_eq!(book.commands["queue"].command(), "spool queue work");
        assert!(!keeps(dir.path(), "queue"));
    }

    #[test]
    fn the_log_keeps_its_newer_half() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LOG);
        let row = format!("{}\n", json!({"old":" ".repeat(90)}));
        fs::write(&path, row.repeat(LOG_BYTES as usize / row.len() + 1)).unwrap();
        log(dir.path(), json!({"event":"new"}));
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.len() < LOG_BYTES as usize * 6 / 10);
        let all = |line| serde_json::from_str::<Value>(line).is_ok();
        assert!(text.lines().all(all) && text.lines().last().unwrap().contains("new"));
    }
}
