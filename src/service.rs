//! Keeps commands going until somebody stops them: after their time is up,
//! after a crash, after a restart of the computer, and with the new program
//! after an update.
//!
//! One supervisor looks after all commands of a pool, because an update needs
//! a moment in which none of them runs. The system starts it when the person
//! signs in. A command finishes what it began once its standard input closes,
//! so none outlives the supervisor for long, whatever happened to that.
mod entry;

use crate::{
    Cli, Command as Typed,
    queue::{self, Queue},
    remote,
    report::countdown,
    spec::{Map, identifier, read},
    store::{BUSY, held, now, replace, save, wait},
};
use anyhow::{Context, Result, bail, ensure};
use clap::{CommandFactory, parser::ValueSource};
use entry::Entry;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    env,
    ffi::OsString,
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Component, Path, PathBuf, absolute},
    process::{Child, Command, ExitStatus, Stdio},
    sync::atomic::Ordering,
    thread,
    time::{Duration, Instant, SystemTime},
};

const RECORD: &str = "service.json";
/// The supervisor has this lock for as long as it lives.
const LIFE: &str = "service.lock";
const LOG: &str = "service.log";
const UNLOAD: &str = "service.unload";
/// Once the log is longer than this, its older half goes.
const LOG_BYTES: u64 = 1 << 20;
/// How long a round takes when no command says.
const ROUND: u64 = 4 * 3600;
/// Who ends sooner than this did little, so the next try can wait.
const SOON: u64 = 60;
const LONGEST_PAUSE: u64 = 600;
/// How often to ask whether the queue was stopped under a command that runs.
const LOOK: Duration = Duration::from_secs(10);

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
            "--plan only shows what would happen, so there is nothing to keep going. To see the plan, run spool {line} with --plan and your other arguments, without service start"
        );
        let number = |id| leaf.try_get_one::<u64>(id).ok().flatten().copied();
        let seconds = match number("for_seconds") {
            Some(0) => ROUND,
            Some(seconds) => seconds,
            None if line == "remote serve" || number("watch").is_some() => 0,
            None => bail!(
                "spool {line} ends by itself, so there is nothing to keep going. Name a command that can run for long, such as queue work, improve run, remote serve or usage --watch 60"
            ),
        };
        let args = without_time(command);
        // These end when somebody stops the queue.
        let stops = matches!(words[0], "queue" | "improve");
        let stops = stops.then(|| Queue::new(state).stop_generation());
        let order = Self {
            args,
            seconds,
            folder: env::current_dir()?,
            pool: pool.to_owned(),
            path: env::var_os("PATH").map(|path| path.to_string_lossy().into()),
            stops: stops.transpose()?,
            turn: 0,
        };
        Ok((words[0].to_owned(), order))
    }
}

/// An order and what came of it so far.
#[derive(Clone, Default, Serialize, Deserialize)]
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
    ended_at: Option<u64>,
    ended: Option<String>,
    error: Option<String>,
    next_at: Option<u64>,
    /// How long it waited before the last start, or waits now.
    pause: u64,
}

impl Kept {
    fn delay(&self) -> Option<u64> {
        // A clock that was set back must not keep it waiting.
        self.next_at
            .and_then(|at| at.checked_sub(now()))
            .filter(|left| (1..=LONGEST_PAUSE).contains(left))
    }

    fn due(&self) -> bool {
        self.delay().is_none()
    }

    /// Whoever stops the queue, from a phone for example, means it.
    fn halted(&self, stops: u64) -> bool {
        self.order.stops.is_some_and(|before| before < stops)
    }

    /// Another one at work is no failure. It ends at some point.
    fn failure(&self) -> Option<&String> {
        self.error.as_ref().filter(|error| !error.contains(BUSY))
    }

    fn is_queue(&self) -> bool {
        let first = self.order.args.iter().find(|arg| !arg.starts_with('-'));
        first.is_some_and(|word| word == "queue")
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
        let words: Vec<_> = self.order.args.iter().map(|word| quote(word)).collect();
        format!("spool {}", words.join(" "))
    }

    fn pool_flag(&self) -> String {
        pool_flag(&self.order.pool, Some(&self.order.folder))
    }

    fn row(&self, alive: bool) -> Value {
        json!({
            "status":self.status(alive), "command":self.command(), "starts":self.starts,
            "since":self.since.filter(|_| alive), "ended_at":self.ended_at, "ended":self.ended,
            "error":self.error, "next_at":self.next_at.filter(|_| alive && !self.stopped),
        })
    }

    /// The line that keeps it going as it was, under the same name.
    fn retry(&self, name: &str) -> String {
        let args = with_time(&self.order.args, self.order.seconds);
        let args: Vec<_> = args.iter().map(|arg| quote(arg)).collect();
        format!(
            "spool {}service start --name {} {}",
            self.pool_flag(),
            quote(name),
            args.join(" ")
        )
    }

    /// The same for a person, beside its name.
    fn text(&self, name: &str, wide: usize, alive: bool) -> String {
        let ago = |at: u64| countdown(now().saturating_sub(at).max(1));
        let next = match self.delay() {
            Some(left) => format!("starts again in {}", countdown(left)),
            None => "starts again with the next round".into(),
        };
        let mut lines = vec![match self.status(alive) {
            "off" => "does not run".into(),
            "stopping" => "finishes what it began, then stays off".into(),
            "running" => format!("running for {}", ago(self.since.unwrap_or(0))),
            "failed" => match self.ended_at {
                Some(at) => format!("failed {} ago, {next}", ago(at)),
                None => format!("failed, {next}"),
            },
            _ if self.after => "starts once the one before it has finished".into(),
            _ if self.error.is_some() => format!("waits, because one runs here already, {next}"),
            _ => match self.ended_at {
                Some(at) => format!("ended {} ago, {next}", ago(at)),
                None => "waits for its start".into(),
            },
        }];
        match self.starts {
            0 => {}
            1 => lines[0] += ", started once",
            many => lines[0] += &format!(", started {many} times"),
        }
        lines.push(self.command());
        if let (None, Some(ended)) = (self.since.filter(|_| alive), &self.ended) {
            let ended: String = ended
                .chars()
                .map(|c| if c.is_control() { '�' } else { c })
                .collect();
            lines.push(format!("Last run ended: {ended}"));
        }
        if self.status(alive) == "failed" {
            lines.push(format!("To try now: {}", self.retry(name)));
            if !self.order.folder.as_os_str().is_empty() {
                lines.push(format!(
                    "Run in: {}",
                    quote(&self.order.folder.to_string_lossy())
                ));
            }
        }
        if let Some(error) = self.failure() {
            let before = self
                .since
                .filter(|_| alive)
                .map_or("", |_| "Before that it failed: ");
            let error: String = error
                .chars()
                .map(|c| if c.is_control() { '�' } else { c })
                .collect();
            lines.push(format!("{before}{error}"));
        }
        let gap = format!("\n{:wide$}  ", "");
        format!("{name:wide$}  {}\n", lines.join(&gap))
    }

    fn begin(&mut self, at: u64) {
        self.starts = self.starts.saturating_add(1);
        (self.since, self.next_at, self.after) = (Some(at), None, false);
    }

    /// Writes down how a run ended and when the next one may start.
    fn finish(&mut self, status: Option<String>, error: Option<String>, quick: bool) {
        (self.since, self.ended_at, self.after) = (None, Some(now()), false);
        (self.ended, self.error) = (status, error);
        let busy = self.error.is_some() && self.failure().is_none();
        if !busy {
            self.pause = if quick { pause(self.pause) } else { 0 };
        }
        let wait = if busy { SOON } else { self.pause };
        self.next_at = (wait > 0).then(|| now() + wait);
    }
}

/// All that is kept going for one pool.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Book {
    version: u8,
    /// Runs the commands. An update puts a newer one at the same place.
    program: PathBuf,
    commands: Map<Kept>,
}

impl Book {
    fn wanted(&self) -> impl Iterator<Item = (&String, &Kept)> {
        self.commands.iter().filter(|(_, kept)| !kept.stopped)
    }
}

/// An empty one if there is none.
fn load(state: &Path) -> Result<Book> {
    let path = state.join(RECORD);
    match fs::symlink_metadata(&path) {
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Book::default()),
        Err(err) => return Err(err).with_context(|| format!("cannot check {}", path.display())),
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
/// last one failed. `stops` says how often somebody has stopped the queue.
pub(crate) fn kept_queue(state: &Path, stops: u64) -> Option<Value> {
    let book = live(state);
    let (_, kept) = book
        .wanted()
        .find(|(_, kept)| kept.is_queue() && !kept.halted(stops))?;
    Some(json!({"error":kept.failure()}))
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
/// and whether it is the queue.
pub(crate) fn failing(state: &Path) -> Vec<(String, String, bool)> {
    // One that only just started can fail as it did before.
    let bad = |kept: &Kept| kept.since.is_none_or(|at| now() < at.saturating_add(SOON));
    let bad = |(name, kept): (&String, &Kept)| {
        let why = kept.failure().filter(|_| bad(kept))?;
        Some((name.clone(), why.clone(), kept.is_queue()))
    };
    live(state).wanted().filter_map(bad).collect()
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
    let Ok(metadata) = file.metadata() else {
        return;
    };
    if !entry::own_metadata(&metadata) {
        return;
    }
    let len = metadata.len();
    if len > LOG_BYTES {
        let mut text = vec![];
        if file
            .seek(SeekFrom::Start(0))
            .and_then(|_| file.read_to_end(&mut text))
            .is_ok()
        {
            let newer = &text[(text.len() / 2).saturating_sub(1)..];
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
    let _ = writeln!(file, "{prefix}{row}");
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
            let passing = env::temp_dir().canonicalize();
            ensure!(
                !passing.is_ok_and(|dir| pool.starts_with(dir)),
                "temporary files do not last, so nothing is kept going for {}. Move its folder first",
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
        Action::Stop { name } => stop(name.as_deref(), &entry, state, pool),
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
    let program = absolute(env::current_exe()?)?;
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
            order.turn = order
                .turn
                .checked_add(1)
                .context("service turn is too large")?;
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
    let record = state.join(RECORD);
    let mut marked = stamp(&record);
    let mut reads = 0;
    drop(hold);
    // Say right away if a file is missing or a port is in use.
    let kept = loop {
        let mark = stamp(&record);
        if mark != marked {
            book = load(state)?;
            reads += 1;
            marked = mark;
        }
        let (settled, after) = {
            let kept = book
                .commands
                .get(name)
                .with_context(|| format!("somebody stopped {name} again"))?;
            (
                kept.since
                    .map_or(kept.ended_at.is_some(), |at| now() > at.saturating_add(1)),
                kept.after,
            )
        };
        if settled || after || Instant::now() > end {
            break book.commands.remove(name).unwrap();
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
    row["record_reads"] = json!(reads);
    row["summary"] = json!(format!(
        "{}\n{again}{linger}\nTo end it: spool {}service stop {}",
        kept.text(name, name.len(), alive),
        kept.pool_flag(),
        quote(name)
    ));
    Ok(row)
}

fn status(entry: &Entry, state: &Path, pool: &Path) -> Value {
    let (alive, known) = (alive(state), entry.known());
    let (book, error) = match load(state) {
        Ok(book) => (book, None),
        Err(err) => (Book::default(), Some(format!("{err:#}"))),
    };
    // One long name need not push every command across the screen.
    let wide = book
        .commands
        .keys()
        .map(String::len)
        .max()
        .unwrap_or(0)
        .min(32);
    let (mut commands, mut lines) = (Map::new(), String::new());
    for (name, kept) in &book.commands {
        commands.insert(name.clone(), kept.row(alive));
        let name: String = name
            .chars()
            .map(|c| if c.is_control() { '�' } else { c })
            .collect();
        lines += &kept.text(&name, wide, alive);
    }
    let pool = pool_flag(pool, env::current_dir().ok().as_deref());
    let more = if let Some(error) = &error {
        format!(
            "The record cannot be read: {error}\nGive each command to spool {pool}service start again."
        )
    } else {
        match book.wanted().next() {
            None if lines.is_empty() => format!(
                "Nothing is kept going. To begin: spool {pool}service start queue work --all-in --live --learn"
            ),
            None => "Nothing starts again.".into(),
            Some((name, kept)) if !known || !alive => {
                let lead = if known {
                    "It starts when you sign in. To start now"
                } else {
                    "The system does not know about this. To set it up again"
                };
                let place = if kept.order.folder.as_os_str().is_empty() {
                    String::new()
                } else {
                    format!(" in {}", quote(&kept.order.folder.to_string_lossy()))
                };
                let name: String = name
                    .chars()
                    .map(|c| if c.is_control() { '�' } else { c })
                    .collect();
                format!("{lead}, run{place}: {}", kept.retry(&name))
            }
            Some(_) => "It also starts when you sign in.".into(),
        }
    };
    let gap = if lines.is_empty() { "" } else { "\n" };
    json!({
        "version":1, "running":alive, "starts_at_sign_in":known, "commands":commands,
        "error":error, "summary":format!("{lines}{gap}{more}"),
    })
}

fn stop(name: Option<&str>, entry: &Entry, state: &Path, pool: &Path) -> Result<Value> {
    let _hold = hold(state)?;
    let alive = alive(state);
    let (mut book, unreadable) = load_or_empty(state)?;
    let pool = pool_flag(pool, env::current_dir().ok().as_deref());
    if let Some(name) = name
        && !book.commands.contains_key(name)
    {
        ensure!(
            !unreadable,
            "the record cannot be read, so {name} cannot be stopped by name. To stop all of it: spool {pool}service stop"
        );
        let names: Vec<_> = book.wanted().map(|(id, _)| id.as_str()).collect();
        let names = match names.join(", ") {
            none if none.is_empty() => "Nothing is kept going".into(),
            names => format!("This is: {names}"),
        };
        bail!("{name} is not kept going. {names}. To see their status: spool {pool}service status");
    }
    let (mut stopped, mut finishing, mut already) = (vec![], vec![], vec![]);
    book.commands.retain(|id, kept| {
        if name.is_some_and(|name| name != id) {
            return true;
        }
        if !kept.stopped {
            kept.stopped = true;
            stopped.push(id.clone());
        } else {
            already.push(id.clone());
        }
        if alive && (kept.since.is_some() || kept.after) {
            finishing.push(id.clone());
        }
        alive
    });
    let left = book.wanted().next().is_some();
    let mut removed_record = false;
    if left || alive {
        // The supervisor drops what has finished, and the record at the end.
        if !alive || !stopped.is_empty() || book.version == 0 {
            store(state, &mut book)?;
        }
    } else {
        match fs::remove_file(state.join(RECORD)) {
            Ok(()) => removed_record = true,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(err).context("cannot remove service.json, so nothing was stopped");
            }
        }
    }
    if !left {
        let pending = state.join(UNLOAD);
        let removed = match entry.remove() {
            Ok(removed) => removed,
            Err(err) => {
                let _ = fs::write(&pending, "");
                return Err(err);
            }
        };
        if !alive {
            let needed = fs::remove_file(&pending).is_ok();
            if removed || removed_record || needed {
                entry.unload();
            }
        }
    }
    let said = |what, names: &[String]| {
        (!names.is_empty()).then(|| format!("{what}: {}", names.join(", ")))
    };
    let lines = [
        said("Stopped for good", &stopped),
        said("Already stopped", &already),
        said("Still finishing what it began", &finishing),
    ];
    let mut text = lines.into_iter().flatten().collect::<Vec<_>>().join("\n");
    if text.is_empty() {
        text = if unreadable {
            format!(
                "The record cannot be read, so nothing is kept going. Give each command to spool {pool}service start again."
            )
        } else {
            "Nothing is kept going.".into()
        };
    }
    Ok(
        json!({"version":1, "stopped":stopped, "already":already, "finishing":finishing, "summary":text}),
    )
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

/// Whether the pool is there. A disk can come later than the sign-in, but what
/// is missing in the home folder was deleted.
pub fn await_pool(pool: &Path) -> bool {
    let home = env::home_dir().and_then(|home| home.canonicalize().ok());
    while let Ok(false) = pool.try_exists() {
        let mut target = PathBuf::new();
        follow_links(&mut target, pool, &mut 40);
        if home.as_ref().is_some_and(|home| target.starts_with(home)) {
            return false;
        }
        thread::sleep(Duration::from_secs(5));
    }
    true
}

/// Ends this command, and no other, once the supervisor closes its input or is
/// gone.
pub fn follow(command: &Typed) {
    // These have nothing to finish. Every write of theirs is atomic.
    let endless = matches!(
        command,
        Typed::Usage { .. }
            | Typed::Remote {
                action: remote::Action::Serve(_)
            }
    );
    thread::spawn(move || {
        let _ = io::copy(&mut io::stdin().lock(), &mut io::sink());
        if endless {
            std::process::exit(0);
        }
        queue::ENDED.fetch_add(1, Ordering::AcqRel);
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
    if more.contains(&"--copied") {
        command.env("SPOOL_SERVICE_ORIGINAL", env::current_exe()?);
    }
    command.arg("--pool").arg(pool).args(["service", "run"]);
    command
        .args(more)
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    command.stderr(Stdio::null()).spawn()?;
    Ok(())
}

type Stamp = Option<(u64, SystemTime, u64)>;

/// Tells a file from another one that took its place.
fn stamp(program: &Path) -> Stamp {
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

/// One change to write into the record, unless the command got a new order.
#[derive(Clone)]
enum Note {
    Started {
        name: String,
        order: Order,
        at: u64,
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
    fn apply(self, book: &mut Book) -> bool {
        let (name, order) = match &self {
            Self::Started { name, order, .. } | Self::Ended { name, order, .. } => (name, order),
        };
        let Some(kept) = book
            .commands
            .get_mut(name)
            .filter(|kept| &kept.order == order)
        else {
            return false;
        };
        match self {
            Self::Started { at, .. } => kept.begin(at),
            Self::Ended {
                status,
                error,
                quick,
                ..
            } => kept.finish(status, error, quick),
        }
        true
    }
}

struct Keeper<'a> {
    state: &'a Path,
    pool: &'a Path,
    record: PathBuf,
    this: PathBuf,
    book: Book,
    marked: Stamp,
    reads: u64,
    edit_reads: u64,
    writes: u64,
    stop_checks: u64,
    order_checks: usize,
}

impl<'a> Keeper<'a> {
    fn new(state: &'a Path, pool: &'a Path) -> Self {
        Self {
            state,
            pool,
            record: state.join(RECORD),
            this: PathBuf::new(),
            book: Book::default(),
            marked: None,
            reads: 1,
            edit_reads: 0,
            writes: 0,
            stop_checks: 0,
            order_checks: 0,
        }
    }

    fn program(&self) -> &Path {
        if self.book.program.as_os_str().is_empty() {
            &self.this
        } else {
            &self.book.program
        }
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

    fn edit(&mut self, change: impl FnOnce(&mut Book) -> bool) -> Result<bool> {
        let _hold = hold(self.state)?;
        let mut book = if self.marked.is_some() && stamp(&self.record) == self.marked {
            self.book.clone()
        } else {
            let Some(book) = self.load()? else {
                return Ok(false);
            };
            self.reads += 1;
            self.edit_reads += 1;
            book
        };
        if change(&mut book) {
            store(self.state, &mut book)?;
            self.writes += 1;
        }
        self.book = book;
        self.marked = stamp(&self.record);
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
        self.this = absolute(if copied {
            env::var_os("SPOOL_SERVICE_ORIGINAL")
                .map(PathBuf::from)
                .unwrap_or(env::current_exe()?)
        } else {
            env::current_exe()?
        })?;
        if cfg!(windows) && !copied {
            // A program that runs cannot be replaced there. So a copy does this
            // work, and an update finds the original at rest between two rounds.
            let copy = self.state.join("service.exe");
            let mut tries = 100;
            while let Err(err) = fs::copy(&self.this, &copy) {
                // The copy before this one can take a moment to leave.
                tries -= 1;
                ensure!(tries > 0, "cannot write {}: {err}", copy.display());
                thread::sleep(Duration::from_millis(50));
            }
            drop(life);
            release(&copy, self.pool, &["--copied"])?;
            return Ok(Value::Null);
        }
        let own = stamp(if copied {
            self.program()
        } else {
            self.this.as_path()
        });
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
                    (kept.since, kept.ended_at, kept.error) = (None, None, None);
                }
                true
            })?
        {
            return Ok(Value::Null);
        }
        self.writes = 0;
        self.log(json!({"event":"began", "version":env!("CARGO_PKG_VERSION")}));
        loop {
            if !self.round()? {
                return Ok(Value::Null);
            }
            {
                // A `start` that comes now waits, and then begins anew.
                let _hold = hold(self.state)?;
                if !self.refresh()? {
                    return Ok(Value::Null);
                }
                if self.book.wanted().next().is_none() {
                    let _ = fs::remove_file(&self.record);
                    let error = entry.remove().err().map(|err| format!("{err:#}"));
                    self.log(json!({"event":"finished", "error":error, "record_reads":self.reads, "edit_reads":self.edit_reads, "record_writes":self.writes, "stop_checks":self.stop_checks, "order_checks":self.order_checks}));
                    let _ = fs::remove_file(self.state.join(UNLOAD));
                    drop(life);
                    entry.unload();
                    return Ok(Value::Null);
                }
            }
            self.upkeep()?;
            if !self.refresh()? {
                return Ok(Value::Null);
            }
            let new = stamp(self.program());
            if new.is_none() || new == own {
                continue;
            }
            self.log(json!({"event":"renewed"}));
            #[cfg(unix)]
            {
                // The process stays the same, so the system does not notice.
                let mut next = crate::own_umask(Command::new(self.program()));
                next.arg("--pool").arg(self.pool).args(["service", "run"]);
                let err = std::os::unix::process::CommandExt::exec(&mut next);
                self.log(json!({"event":"renewed", "error":err.to_string()}));
            }
            #[cfg(windows)]
            {
                release(self.program(), self.pool, &[])?;
                return Ok(Value::Null);
            }
        }
    }

    /// Starts all of them and comes back once all have ended.
    fn round(&mut self) -> Result<bool> {
        let mut began: Option<Instant> = None;
        let queue = Queue::new(self.state);
        let mut runs: Map<Run> = Map::new();
        let mut looked: Option<Instant> = None;
        loop {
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
            if !self.refresh()? {
                return Ok(false);
            }
            let mut preview = (!ended.is_empty()).then(|| {
                let mut book = self.book.clone();
                for note in &ended {
                    note.clone().apply(&mut book);
                }
                book.commands
                    .retain(|name, kept| !kept.stopped || runs.contains_key(name));
                book
            });
            let current = preview.as_ref().unwrap_or(&self.book);
            let remaining = |book: &Book| {
                let longest = book
                    .wanted()
                    .filter(|(name, kept)| runs.contains_key(*name) || kept.due())
                    .map(|(_, kept)| kept.order.seconds)
                    .max();
                let length = longest.filter(|own| *own > 0).unwrap_or(ROUND);
                began.map_or(length, |at| length.saturating_sub(at.elapsed().as_secs()))
            };
            // One that may start is asked about at once.
            let late = looked.is_none_or(|at| at.elapsed() >= LOOK);
            let may_start = remaining(current) > 0;
            let checked = if current.wanted().any(|(name, kept)| {
                kept.order.stops.is_some()
                    && if runs.contains_key(name) {
                        late
                    } else {
                        may_start && kept.due()
                    }
            }) {
                looked = Some(Instant::now());
                self.stop_checks += 1;
                queue.stop_generation()
            } else {
                Ok(0)
            };
            // Even if the check failed, write down how the runs ended.
            let stops = checked.as_ref().copied().unwrap_or(0);
            let halted = current.wanted().any(|(_, kept)| kept.halted(stops));
            let gone = current
                .commands
                .iter()
                .any(|(name, kept)| kept.stopped && !runs.contains_key(name));
            if halted || gone {
                let book = preview.get_or_insert_with(|| self.book.clone());
                for kept in book.commands.values_mut() {
                    kept.stopped |= kept.halted(stops);
                }
                book.commands
                    .retain(|name, kept| !kept.stopped || runs.contains_key(name));
            }
            let current = preview.as_ref().unwrap_or(&self.book);
            let left = remaining(current);
            // One without an end of its own goes on until the others are done.
            let last = left == 0 && runs.values().all(|run| run.order.seconds == 0);
            self.order_checks = self.order_checks.max(runs.len());
            for (name, run) in &mut runs {
                let same = current
                    .commands
                    .get(name)
                    .is_some_and(|kept| !kept.stopped && kept.order == run.order);
                if last || !same {
                    run.child.stdin = None;
                }
            }
            let mut start: Vec<_> = if left > 0 && checked.is_ok() {
                current
                    .wanted()
                    .filter(|(name, kept)| !runs.contains_key(*name) && kept.due())
                    .map(|(name, kept)| (name.clone(), kept.order.clone()))
                    .collect()
            } else {
                vec![]
            };
            let mut pending = Map::new();
            if (!ended.is_empty() || halted || gone)
                && !self.edit(|book| {
                    let mut changed = false;
                    for note in ended {
                        changed |= note.apply(book);
                    }
                    for kept in book.commands.values_mut() {
                        if !kept.stopped && kept.halted(stops) {
                            kept.stopped = true;
                            changed = true;
                        }
                    }
                    let before = book.commands.len();
                    book.commands
                        .retain(|name, kept| !kept.stopped || runs.contains_key(name));
                    // Write the end and the next start together, before the
                    // next one can run. Keep what to restore if it cannot start.
                    start.retain(|(name, order)| {
                        let Some(kept) = book.commands.get_mut(name) else {
                            return false;
                        };
                        if kept.stopped || &kept.order != order || !kept.due() {
                            return false;
                        }
                        pending.insert(name.clone(), kept.clone());
                        kept.begin(now());
                        true
                    });
                    changed || book.commands.len() != before || !start.is_empty()
                })?
            {
                return Ok(false);
            }
            checked?;
            if !start.is_empty() && began.is_none() {
                began = Some(Instant::now());
            }
            let mut started = vec![];
            let mut failed = None;
            for (name, order) in start {
                match self.begin(&name, &order, left) {
                    Ok((run, note)) => {
                        if let Some(run) = run {
                            let recorded = pending.remove(&name).is_some();
                            runs.insert(name, run);
                            if recorded {
                                continue;
                            }
                        }
                        started.push(note);
                    }
                    Err(err) => {
                        failed = Some(err);
                        break;
                    }
                }
            }
            if (!pending.is_empty() || !started.is_empty())
                && !self.edit(|book| {
                    let mut changed = false;
                    // Only starts that failed or were never tried remain here.
                    for (name, old) in pending {
                        if let Some(kept) = book.commands.get_mut(&name)
                            && kept.order == old.order
                        {
                            kept.starts = old.starts;
                            kept.since = old.since;
                            kept.next_at = old.next_at;
                            kept.after = old.after;
                            changed = true;
                        }
                    }
                    for note in started {
                        changed |= note.apply(book);
                    }
                    changed
                })?
            {
                return Ok(false);
            }
            if let Some(err) = failed {
                return Err(err);
            }
            if runs.is_empty() && (left == 0 || self.book.wanted().next().is_none()) {
                return Ok(true);
            }
            thread::sleep(Duration::from_millis(500));
        }
    }

    fn begin(&self, name: &str, order: &Order, left: u64) -> Result<(Option<Run>, Note)> {
        let program = self.program();
        let mut command = apart(program);
        command.arg("--pool").arg(&order.pool).arg("--kept");
        let mut seconds = left;
        if order.seconds > 0 {
            seconds = left.min(order.seconds);
            command.args(with_time(&order.args, seconds));
        } else {
            command.args(&order.args);
        }
        let said = tempfile::tempfile()?;
        // To write down that it runs can take longer than a short run.
        let began = Instant::now();
        let child = command
            .current_dir(&order.folder)
            .envs(order.path.as_ref().map(|path| ("PATH", path)))
            .stdin(Stdio::piped())
            .stdout(said.try_clone()?)
            .stderr(said.try_clone()?)
            .spawn();
        let child = match child {
            Ok(child) => child,
            Err(err) => {
                let (program, folder) = (program.display(), order.folder.display());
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
        };
        Ok((
            Some(Run {
                child,
                order: order.clone(),
                began,
                seconds,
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

    /// Nothing runs now, so agents' programs and Spool itself can be replaced.
    /// Before it is time this does nothing, and other programs need permission.
    fn upkeep(&self) -> Result<()> {
        let pool = self
            .book
            .wanted()
            .find(|(_, kept)| kept.order.pool == self.pool)
            .or_else(|| self.book.wanted().next())
            .map(|(_, kept)| kept.order.pool.as_path());
        let Some(pool) = pool else {
            return Ok(());
        };
        let orders = || {
            self.book
                .wanted()
                .map(|(_, kept)| &kept.order)
                .filter(|order| order.pool == pool)
        };
        let mut command = apart(if cfg!(windows) {
            env::current_exe()?
        } else {
            self.program().to_owned()
        });
        #[cfg(windows)]
        command.env(crate::upkeep::ORIGINAL, self.program());
        command.arg("--pool").arg(pool);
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
            .filter(|text| !text.trim().is_empty())
            .or_else(|| {
                (!told.is_object() && !said.is_empty() && status.code().is_some()).then_some(said)
            });
        text.map_or_else(
            || status.to_string(),
            |text| text.chars().take(500).collect(),
        )
    })
}

fn pool_flag(pool: &Path, folder: Option<&Path>) -> String {
    if pool.as_os_str().is_empty() {
        return String::new();
    }
    let pool = match folder.and_then(|folder| pool.strip_prefix(folder).ok()) {
        Some(rel) if rel == Path::new("pool.json") => None,
        rel => Some(rel.unwrap_or(pool)),
    };
    pool.map_or_else(String::new, |path| {
        let path = path.to_string_lossy();
        let gap = if path.starts_with('-') { "=" } else { " " };
        format!("--pool{gap}{} ", quote(&path))
    })
}

fn quote(text: &str) -> String {
    let text: String = text
        .chars()
        .map(|c| if c.is_control() { '�' } else { c })
        .collect();
    let text = text.as_str();
    if !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_./-=".contains(c))
    {
        text.to_owned()
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

/// 10 seconds at first, then twice as long each time.
fn pause(last: u64) -> u64 {
    last.saturating_mul(2).clamp(10, LONGEST_PAUSE)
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
    fn edits_load_without_a_stamp_and_keep_the_cache_after_a_failed_store() {
        let dir = tempfile::tempdir().unwrap();
        let record = dir.path().join(RECORD);
        let mut keeper = Keeper::new(dir.path(), dir.path());
        assert!(keeper.edit(|_| false).unwrap());
        assert_eq!(keeper.edit_reads, 1);

        fs::write(
            &record,
            r#"{"version":1,"commands":{"usage":{"args":["usage"]}}}"#,
        )
        .unwrap();
        keeper.book = keeper.load().unwrap().unwrap();
        fs::remove_file(&record).unwrap();
        fs::create_dir(&record).unwrap();
        keeper.marked = stamp(&record);
        assert!(keeper.marked.is_some());
        assert!(
            keeper
                .edit(|book| {
                    book.commands.clear();
                    true
                })
                .is_err()
        );
        assert!(keeper.book.commands.contains_key("usage"));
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
