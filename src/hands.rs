//! Spool's own hands: an agent uses a desktop app through its accessibility
//! tree. It reads text and acts on references. Nothing here moves the pointer,
//! presses a key or brings a window to the front, so a person can keep working.
//! The pool file says which worker may use which app. See docs/hands.md.
use crate::{
    fleet,
    spec::{Pool, read, ssh_alias},
    store::{home, lock, now, replace, run_dir},
    transport,
};
use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Subcommand};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    fs::{self, File},
    io::{Read as _, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread::sleep,
    time::{Duration, Instant},
};
use view::{Beside, Line, Look, PRESS, Part, View, list, quote, reference};

mod file;
mod folder;
#[cfg(target_os = "macos")]
mod mac;
mod serve;
mod teammates;
#[cfg(all(test, unix))]
mod tests;
mod view;

const TICK: Duration = Duration::from_millis(100);
/// How long an app may do nothing, and how long it may keep changing, before
/// an answer tells what it did.
const QUIET: Duration = Duration::from_secs(1);
const SLOW: Duration = Duration::from_secs(5);
const START: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 15 });
/// So long after that it can still come up.
const LATE: Duration = Duration::from_secs(60);
/// So long an agent that ends waits for a build that did not come up yet. Whoever started it
/// gives it no more time.
const LEAVE: Duration = Duration::from_secs(4);
const LONGEST_WAIT: u64 = 45;
/// While this file exists, no agent uses an app. One person has one screen, so
/// it is in the folder that all projects share, and so are the locks.
const STOP: &str = "hands.stop";
/// A person who touched the computer this recently is still at it.
const PRESENT: f64 = 30.0;

/// Off limits whatever the pool says, because they hold secrets, run commands
/// or change the system. Each is how a bundle ID starts. A build with such an
/// ID counts too, because it opens the same data.
const NEVER: [&str; 43] = [
    "ai.ashlr.spool",
    "co.zeit.hyper",
    "com.1password",
    "com.agilebits",
    "com.apple.activitymonitor",
    "com.apple.automator",
    "com.apple.diskutility",
    "com.apple.dt.xcode",
    "com.apple.keychainaccess",
    "com.apple.migrateassistant",
    "com.apple.passwords",
    "com.apple.scripteditor",
    "com.apple.shortcuts",
    "com.apple.systempreferences",
    "com.apple.terminal",
    "com.bitwarden",
    "com.dashlane",
    "com.exafunction.windsurf",
    "com.github.wez.wezterm",
    "com.google.android.studio",
    "com.googlecode.iterm2",
    "com.hicknhacksoftware.macpass",
    "com.jetbrains",
    "com.keepersecurity",
    "com.lastpass",
    "com.markmcguill.strongbox",
    "com.microsoft.vscode",
    "com.mitchellh.ghostty",
    "com.nordsec.nordpass",
    "com.raphaelamorim.rio",
    "com.sibersystems.roboform",
    "com.termius",
    "com.todesktop.230313mzl4w4u92",
    "com.vscodium",
    "dev.warp",
    "dev.zed",
    "in.sinew.enpass",
    "me.proton.pass",
    "net.kovidgoyal.kitty",
    "org.alacritty",
    "org.keepass",
    "org.tabby",
    "pw.buttercup",
];

#[derive(Args)]
pub struct Options {
    /// Worker whose list of apps applies.
    #[arg(long, global = true)]
    worker: Option<String>,
    /// Keep the record with this run.
    #[arg(long, global = true)]
    run: Option<String>,
    /// The agent's copy of the project, where it builds its apps.
    #[arg(long = "in", value_name = "DIR", global = true)]
    copy: Option<PathBuf>,
    /// The folder that all projects share. A worker does not have to pass on
    /// the variables that say where it is.
    #[arg(long, value_name = "DIR", global = true, hide = true)]
    shared: Option<PathBuf>,
    /// A folder that an agent can write to from inside its sandbox. Each request and
    /// its answer pass through it.
    #[arg(long, value_name = "DIR", global = true, hide = true)]
    through: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    #[command(flatten)]
    Do(Verb),
    /// Check saved control names in a running app without using them.
    CheckPath {
        app: String,
        /// Exact control names in the saved path, not references. Write `--` before
        /// the app if a name starts with a dash.
        #[arg(required = true, num_args = 1..)]
        names: Vec<String>,
    },
    /// Give one agent the same verbs as tools, over MCP stdio.
    Serve,
    /// Stop the hands of every agent on one computer.
    Stop(Scope),
    /// Let agents use their hands again.
    Resume,
    /// Show what macOS allows and which apps each worker may use.
    Status(Scope),
    /// Write to a teammate in an allowed app, read the answer, and keep it as a job.
    Talk {
        /// The teammate in the pool, in one word.
        teammate: String,
        /// The app that worker may use, by the name in its list.
        app: String,
        /// What to write. It is sent once.
        #[arg(allow_hyphen_values = true)]
        message: String,
        /// The name of its chat as it stands there. Nothing is written while another one is open.
        #[arg(long, value_name = "NAME", allow_hyphen_values = true)]
        chat: Option<String>,
    },
}

#[derive(Args)]
struct Scope {
    /// Act on one enabled SSH peer instead of this computer.
    #[arg(long)]
    host: Option<String>,
    #[arg(long, hide = true, conflicts_with = "host")]
    computer_only: bool,
}

// One definition for the command line, the tools an agent sees and what they
// accept. The comments are what a person and an agent read about each verb. A
// list of commands has room for the first line only.
#[derive(Subcommand, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "name",
    content = "arguments",
    rename_all = "lowercase",
    deny_unknown_fields
)]
enum Verb {
    /// Read an app's windows as text.
    ///
    /// What you can use ends with a reference, such as @k3f9a.
    See {
        app: String,
        /// Show only what contains this text and what is beside it, in full. This also finds
        /// menu items.
        #[arg(allow_hyphen_values = true)]
        find: Option<String>,
    },
    /// Press a button, link, tab, checkbox, row or menu item.
    ///
    /// Tells what changed.
    Press {
        app: String,
        /// Reference of the control, or its exact name when only one has it.
        #[arg(allow_hyphen_values = true)]
        target: String,
        /// What to choose from a popup, or from the context menu of another control.
        #[arg(allow_hyphen_values = true)]
        item: Option<String>,
    },
    /// Replace the text of a field, or set a slider to a number.
    ///
    /// Tells what changed.
    Type {
        app: String,
        /// Reference of the field, or its exact name when only one has it.
        #[arg(allow_hyphen_values = true)]
        target: String,
        #[arg(allow_hyphen_values = true)]
        text: String,
    },
    /// Start an app out of sight and read it.
    ///
    /// An app you built starts afresh each time.
    Open {
        app: String,
        /// Show its window behind the others. A picture needs that.
        #[arg(long)]
        #[serde(default)]
        shown: bool,
    },
    /// Wait until a text appears in an app.
    Wait {
        app: String,
        #[arg(allow_hyphen_values = true)]
        text: String,
        /// Wait until the text is gone instead.
        #[arg(long)]
        #[serde(default)]
        gone: bool,
        #[arg(long, default_value_t = ten(), value_parser = clap::value_parser!(u64).range(1..=LONGEST_WAIT))]
        #[serde(default = "ten")]
        #[schemars(range(min = 1, max = LONGEST_WAIT))]
        seconds: u64,
    },
    /// Take a picture of an app's window.
    ///
    /// Only for what text can't tell.
    Picture { app: String },
    /// Quit an app you built.
    Close { app: String },
}

fn ten() -> u64 {
    10
}

fn verb_schema() -> Value {
    json!(schemars::schema_for!(Verb))
}

impl Verb {
    fn parts(&self) -> (&'static str, &str) {
        match self {
            Verb::See { app, .. } => ("see", app),
            Verb::Press { app, .. } => ("press", app),
            Verb::Type { app, .. } => ("type", app),
            Verb::Open { app, .. } => ("open", app),
            Verb::Wait { app, .. } => ("wait", app),
            Verb::Picture { app } => ("picture", app),
            Verb::Close { app } => ("close", app),
        }
    }
}

// Only macOS has a desk so far.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
enum Act<'a> {
    Do(&'a str),
    Select,
    Text(&'a str),
    Number(f64),
}

/// How much of an app to read.
#[derive(Clone, Copy, PartialEq)]
enum Read {
    /// Its windows, but only the start of each long list.
    Short,
    /// Its windows.
    Full,
    /// Its windows and all its menus.
    Menus,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl Read {
    /// How many children to read. An answer has room for what comes after a
    /// long list. An open menu is there to choose from.
    fn most(self, role: &str) -> usize {
        match (self, role) {
            (Read::Full | Read::Menus, _) | (_, "Menu") => usize::MAX,
            (_, "List" | "Outline" | "Table") => 50,
            _ => 200,
        }
    }
}

/// How it went with a menu.
enum Menu {
    Chosen,
    /// Closed again, and what it held.
    Closed(String),
    Missing,
}

/// The apps of one computer. Tests bring their own.
trait Desk {
    /// What the app calls itself.
    fn id(&self, app: &Path) -> Result<String>;
    /// Turn to this app. False when it is not running. A build has to be one:
    /// an agent can put anything in its place.
    fn attach(&mut self, app: &Path, built: bool) -> Result<bool>;
    fn look(&mut self, read: Read) -> Result<Look>;
    /// Act on a part of the last look.
    fn act(&mut self, at: usize, act: &Act) -> Result<()>;
    /// Seconds since somebody used the mouse or the keyboard.
    fn idle(&self) -> f64;
    fn start(&mut self, app: &Path, afresh: bool, shown: bool) -> Result<()>;
    fn quit(&mut self) -> Result<()>;
    /// Quit the app when this process ends, however it ends.
    fn leash(&self) -> Result<()>;
    fn picture(&self, window: u32, to: &Path) -> Result<()>;
}

/// A desk that is a file, for tests. Nobody sits behind its apps.
fn on_paper() -> Option<std::ffi::OsString> {
    std::env::var_os("SPOOL_HANDS_DESK")
}

/// Why nothing happens in an app on any other computer.
pub(crate) const NO_MAC: &str = "Hands need macOS. They do not work on this system yet.";

fn desk() -> Result<Box<dyn Desk>> {
    if let Some(path) = on_paper() {
        return Ok(Box::new(file::FileDesk::open(path)?));
    }
    real_desk()
}

#[cfg(target_os = "macos")]
fn real_desk() -> Result<Box<dyn Desk>> {
    Ok(Box::new(mac::Mac::new()?))
}

#[cfg(not(target_os = "macos"))]
fn real_desk() -> Result<Box<dyn Desk>> {
    bail!(NO_MAC)
}

/// What a person would call an app in the pool's list.
pub(crate) fn app_name(listed: &str) -> &str {
    let file = listed.rsplit('/').next().unwrap_or(listed);
    file.strip_suffix(".app").unwrap_or(file)
}

/// Absolute paths are installed apps. The others are built by an agent and
/// stay inside its copy of the project.
pub fn valid(apps: &[String]) -> bool {
    let mut names = BTreeSet::new();
    apps.len() <= 32
        && apps.iter().all(|app| {
            let mut folders = app.strip_prefix('/').unwrap_or(app).split('/');
            app.len() <= 1024
                && app.ends_with(".app")
                && !app.contains(char::is_control)
                && folders.all(|f| !["", ".", "..", ".app"].contains(&f))
                && names.insert(app_name(app).to_lowercase())
        })
}

struct App {
    name: String,
    path: PathBuf,
    /// Built in the agent's copy, so it may be started and quit at will.
    built: bool,
}

/// What the client said while a call was running or waiting for its turn.
#[derive(Default)]
struct Client {
    closed: AtomicBool,
    cancelled: Mutex<BTreeSet<String>>,
}

struct Hands {
    desk: Option<Box<dyn Desk>>,
    pool: PathBuf,
    shared: PathBuf,
    /// Where each action is written down.
    record: PathBuf,
    worker: String,
    copy: Option<PathBuf>,
    /// Installed apps this agent acted on, until it is done.
    held: HashMap<PathBuf, File>,
    /// The last picture that this agent took. Another one of the same run has its own.
    picture: Option<tempfile::TempPath>,
    /// Set while an agent is connected.
    client: Option<Arc<Client>>,
    /// The request of the client that is being answered.
    request: String,
    /// The request that came through a folder. Whoever waits for it has it locked.
    asker: Option<File>,
    /// A build that took too long to start, and until when it can still come up.
    slow: Option<(PathBuf, Instant)>,
    /// What stood around each reference that this agent read.
    given: HashMap<String, Beside>,
    /// Whether the last call did something in the app, also if nobody could see what came of it.
    done: bool,
    /// The app and the one chat of it that may be read and used. A person can open another one
    /// at any time.
    chat: Option<(String, String)>,
}

/// Text, and a picture when one was asked for.
type Answer = (String, Option<PathBuf>);

impl Hands {
    fn new(options: &Options, pool: &Path, state: &Path) -> Result<Self> {
        let worker = options
            .worker
            .clone()
            .context("say whose apps with --worker")?;
        ensure!(
            !worker.chars().any(char::is_control),
            "worker names with control characters are not allowed"
        );
        fs::create_dir_all(state)?;
        let folder = match &options.run {
            Some(run) => {
                ensure!(
                    !matches!(run.as_str(), "" | "." | "..")
                        && !run.contains('/')
                        && !run.chars().any(char::is_control),
                    "run names must be single folder names, without separators or control characters"
                );
                run_dir(state, run)?
            }
            None => state.into(),
        };
        Ok(Hands {
            desk: None,
            pool: pool.into(),
            shared: options.shared.clone().map_or_else(shared, Ok)?,
            record: folder.join("hands.jsonl"),
            worker,
            copy: options
                .copy
                .as_ref()
                .map(|c| -> Result<PathBuf> {
                    let unusable = || {
                        format!(
                            "--in {} cannot be used. Pass an existing folder where the agent \
                             builds its apps.",
                            c.display()
                        )
                    };
                    let path = c.canonicalize().with_context(unusable)?;
                    ensure!(path.is_dir(), "{}", unusable());
                    Ok(path)
                })
                .transpose()?,
            held: HashMap::new(),
            picture: None,
            client: None,
            request: String::new(),
            asker: None,
            slow: None,
            given: HashMap::new(),
            done: false,
            chat: None,
        })
    }

    fn desk(&mut self) -> Result<&mut dyn Desk> {
        if self.desk.is_none() {
            self.desk = Some(desk()?);
        }
        Ok(self.desk.as_mut().expect("just set").as_mut())
    }

    /// The operator's list as it is now, so that a change counts at once.
    fn apps(&self) -> Result<Vec<String>> {
        let pool: Pool = read(&self.pool)?;
        let worker = pool.resources.get(&self.worker).with_context(|| {
            format!(
                "unknown worker {}. Run spool hands status to see who may use apps.",
                self.worker
            )
        })?;
        ensure!(
            !worker.disabled,
            "worker {} is disabled. Run spool hands status to see who may use apps.",
            self.worker
        );
        let apps = &worker.apps;
        ensure!(valid(apps), "invalid apps for {}", self.worker);
        ensure!(
            !apps.is_empty(),
            "This worker may not use any app. The operator lists them as apps in the pool file."
        );
        Ok(apps.clone())
    }

    fn app(&mut self, asked: &str) -> Result<App> {
        let apps = self.apps()?;
        let names: Vec<_> = apps.iter().map(|a| app_name(a)).collect();
        let lower = asked.to_lowercase();
        let at = names.iter().position(|n| n.to_lowercase() == lower);
        let at = at.with_context(|| {
            // Only a client of the tools has a request, and the apps tool.
            let known = if serve::fits(&names) {
                format!(": {}", names.join(", "))
            } else if self.request.is_empty() {
                ". Run spool hands status to see them.".into()
            } else {
                ". The apps tool names them.".into()
            };
            format!("{} is not one of your apps{known}", quote(asked, 80))
        })?;
        let (listed, name) = (Path::new(&apps[at]), names[at].to_owned());
        let built = !apps[at].starts_with('/');
        let path = if built {
            let copy = self.copy.as_ref();
            let copy = copy.context("say with --in where the agent builds its apps")?;
            let path = copy.join(listed).canonicalize();
            let path = path.with_context(|| format!("Build {} first", apps[at]))?;
            ensure!(path.starts_with(copy), "{name} leads out of the copy");
            path
        } else {
            let path = listed.canonicalize();
            path.with_context(|| format!("{name} is not installed here"))?
        };
        let id = self.desk()?.id(&path)?.to_lowercase();
        ensure!(
            !NEVER.iter().any(|n| id.starts_with(n)) && !path.starts_with("/System/Library"),
            "{name} is off limits for every agent, because it holds secrets, runs commands \
             or changes the system."
        );
        Ok(App { name, path, built })
    }

    fn running(&self) -> Result<()> {
        ensure!(
            !stopped(&self.shared)?,
            "The operator stopped all hands. Finish without using apps."
        );
        let left = self.asker.as_ref().is_some_and(|f| f.try_lock().is_ok());
        let over = self.client.as_ref().is_some_and(|client| {
            let cancelled = client.cancelled.lock().expect("nobody panics with it");
            client.closed.load(Relaxed) || cancelled.contains(&self.request)
        });
        ensure!(!left && !over, "Nobody waits for this any more.");
        Ok(())
    }

    /// Whether to go on, and no person is using the app, which was in front or
    /// not a moment ago. Asked again before each step, because reading an app
    /// takes time.
    fn free(&mut self, front: bool, app: &App) -> Result<()> {
        self.running()?;
        ensure!(
            !front || self.desk()?.idle() > PRESENT,
            "A person is using {} right now. Try again later.",
            app.name
        );
        Ok(())
    }

    /// Whether a build is still to come up. Once it does, it ends with the agent like all others.
    fn late(&mut self) -> bool {
        let Some((app, until)) = self.slow.take() else {
            return false;
        };
        let here = self.desk().and_then(|desk| {
            let here = desk.attach(&app, true)?;
            here.then(|| desk.leash()).transpose()?;
            Ok(here)
        });
        // One that was refused has quit.
        let waits = matches!(here, Ok(false)) && Instant::now() < until;
        self.slow = waits.then_some((app, until));
        self.slow.is_some()
    }

    /// The agent is gone. What it built must not come up after that.
    fn leave(&mut self) {
        let end = Instant::now() + LEAVE;
        while self.late() && Instant::now() < end {
            sleep(TICK);
        }
    }

    /// A person can be trying what an agent built. An app that does not even say whether it is in
    /// front hangs, and quits.
    fn quit(&mut self, app: &App) -> Result<()> {
        let front = self.desk()?.look(Read::Short).is_ok_and(|look| look.front);
        self.free(front, app)?;
        self.desk()?.quit()
    }

    /// Two agents in one app would undo each other's work.
    fn hold(&mut self, app: &App) -> Result<()> {
        if !app.built && !self.held.contains_key(&app.path) {
            let name = &reference(&app.path.to_string_lossy())[1..];
            fs::create_dir_all(&self.shared)?;
            let file = lock(&self.shared.join(format!("hands-{name}.lock")));
            let file = file.ok().with_context(|| {
                format!("Another agent is using {}. Try again later.", app.name)
            })?;
            self.held.insert(app.path.clone(), file);
        }
        Ok(())
    }

    /// Written before anything happens, so nothing can happen without it. Never
    /// what was typed or read, only what was used.
    fn note(&self, what: &str, app: &str, more: &[(&str, String)]) -> Result<()> {
        let mut detail = json!({"worker":self.worker,"did":what,"app":app});
        for (key, text) in more {
            detail[*key] = json!(text);
        }
        self.write_note("hands", detail)
    }

    fn write_note(&self, event: &str, detail: Value) -> Result<()> {
        let line = json!({"at":now(),"event":event,"detail":detail});
        let mut file = File::options()
            .read(true)
            .append(true)
            .create(true)
            .open(&self.record)?;
        // An interrupted write leaves half a line. This one must not become part of it.
        let mut last = *b"\n";
        if file.seek(SeekFrom::End(-1)).is_ok() {
            file.read_exact(&mut last)?;
        }
        let start = if last == *b"\n" { "" } else { "torn\n" };
        Ok(file.write_all(format!("{start}{line}\n").as_bytes())?)
    }

    /// All an agent can do passes through here.
    fn call(&mut self, verb: &Verb) -> Result<Answer> {
        self.done = false;
        let answer = self.perform(verb).and_then(|(text, picture)| {
            if let Err(error) = self.running() {
                self.picture = None;
                return Err(error);
            }
            if let Some(file) = &picture {
                let last = self.last_picture();
                let folder = last.parent().context("folder")?;
                let new = tempfile::NamedTempFile::new_in(folder)?;
                fs::copy(file, &new)?;
                replace(new, &last)?;
            }
            Ok((text, picture))
        });
        if let Err(error) = &answer {
            let (what, app) = verb.parts();
            let reason = error.to_string();
            let reason = reason.lines().next().unwrap_or_default();
            let clean = |text: &str, limit: usize| -> String {
                text.chars()
                    .filter(|c| !c.is_control())
                    .take(limit)
                    .collect()
            };
            self.note(what, &clean(app, 80), &[("failed", clean(reason, 200))])?;
        }
        answer
    }

    /// It stays with the run, whoever of its agents took it.
    fn last_picture(&self) -> PathBuf {
        self.record.with_file_name("hands.png")
    }

    fn check_path(&mut self, app: &str, names: &[String]) -> Result<Value> {
        ensure!(!names.is_empty(), "Give at least one control name.");
        for (i, name) in names.iter().enumerate() {
            ensure!(
                !name.trim().is_empty() && !name.starts_with('@'),
                "Step {} needs an exact control name, not a reference.",
                i + 1
            );
        }
        self.running()?;
        let app = self.app(app)?;
        ensure!(
            self.desk()?.attach(&app.path, app.built)?,
            "{} is not running. Open it first.",
            app.name
        );
        self.running()?;
        self.note("check-path", &app.name, &[])?;
        let view = self.look(Read::Menus, 200)?;
        for (i, name) in names.iter().enumerate() {
            ensure!(
                matches!(view.target(name), Ok(Some(_))),
                "Step {} does not name a unique, usable control in the current view.",
                i + 1
            );
        }
        self.running()?;
        Ok(json!({"checked": names.len()}))
    }

    fn perform(&mut self, verb: &Verb) -> Result<Answer> {
        self.running()?;
        let (what, asked) = verb.parts();
        let app = self.app(asked)?;
        let open = self.desk()?.attach(&app.path, app.built)?;
        let starts = matches!(verb, Verb::Open { .. } | Verb::Close { .. });
        ensure!(
            open || starts,
            "{} is not running. Open it first.",
            app.name
        );
        if let Verb::Press { target, .. } | Verb::Type { target, .. } = verb {
            self.hold(&app)?;
            // Only one may have a name, also at the end of a long list.
            let named = !target.starts_with('@');
            let first = if named { Read::Full } else { Read::Short };
            let mut before = self.look(first, 200)?;
            if before.target(target)?.is_none() {
                before = self.look(Read::Menus, 200)?;
            }
            self.free(before.front, &app)?;
            let Some(line) = before.target(target)? else {
                let here = self.look(Read::Short, 200)?;
                let here = self.show(&here, None);
                let name = quote(target, 80);
                bail!("{name} is not here, or not for agents. This is:\n{here}");
            };
            // The same button can stand on another page, below another question.
            let beside = self.given.get(target);
            if beside.is_some_and(|beside| !before.still(before.at(line), beside)) {
                let here = self.look(Read::Short, 200)?;
                let here = self.show(&here, None);
                bail!(
                    "What stood around {target} when you read it is gone, so nothing was done. \
                     This is here now:\n{here}"
                );
            }
            let mut used = vec![("control", line.part.label(80))];
            if let Verb::Press {
                item: Some(item), ..
            } = verb
            {
                used.push(("item", quote(item, 80)));
            }
            self.note(what, &app.name, &used)?;
            let (answer, changed) = match verb {
                Verb::Type { text, .. } => {
                    let (answer, changed) = self.fill(&before, line, text)?;
                    (answer, Some(changed))
                }
                Verb::Press { item, .. } => self.press(&before, line, item.as_deref(), &app)?,
                _ => unreachable!(),
            };
            if let Some(changed) = changed {
                self.write_note(
                    "hands_result",
                    json!({"worker":self.worker,"did":what,"app":app.name,"changed":changed}),
                )?;
            }
            return Ok((answer, None));
        }
        self.note(what, &app.name, &[])?;
        let answer = match verb {
            Verb::See { find, .. } => {
                let (read, longest) = match find {
                    Some(_) => (Read::Menus, 4000),
                    None => (Read::Short, 200),
                };
                let mut view = self.look(read, longest)?;
                if view.loading() {
                    self.settle(None, SLOW)?;
                    view = self.look(read, longest)?;
                }
                self.show(&view, find.as_deref())
            }
            Verb::Wait {
                text,
                gone,
                seconds,
                ..
            } => self.wait(text, *gone, *seconds)?,
            Verb::Open { shown, .. } => {
                self.hold(&app)?;
                if open && app.built {
                    self.quit(&app)?;
                }
                if !open || app.built {
                    self.running()?;
                    self.desk()?.start(&app.path, app.built, *shown)?;
                    let end = Instant::now() + START;
                    while !self.desk()?.attach(&app.path, app.built)? {
                        if Instant::now() >= end {
                            let leashed = app.built && self.client.is_some();
                            self.slow = leashed.then(|| (app.path, Instant::now() + LATE));
                            bail!("{} did not start, or quit at once.", app.name);
                        }
                        sleep(TICK);
                    }
                }
                if app.built && self.client.is_some() {
                    self.desk()?.leash()?;
                }
                let view = self.settle(None, START)?;
                self.show(&view, None)
            }
            Verb::Close { .. } => {
                ensure!(
                    app.built,
                    "{} is not yours to close. Leave it open.",
                    app.name
                );
                if open {
                    self.quit(&app)?;
                }
                "The app has quit.\n".into()
            }
            Verb::Picture { .. } => {
                let window = self.window(&app)?;
                let file = tempfile::Builder::new()
                    .prefix("hands-")
                    .suffix(".png")
                    .tempfile()?
                    .into_temp_path();
                self.desk()?.picture(window.window, &file)?;
                // A panel can have opened while it was taken.
                self.window(&app)?;
                let path = file.to_path_buf();
                self.picture = Some(file);
                return Ok((format!("{}\n", window.label(80)), Some(path)));
            }
            Verb::Press { .. } | Verb::Type { .. } => unreachable!(),
        };
        Ok((answer, None))
    }

    /// The view for the agent, which can point at what is in it from now on.
    fn show(&mut self, view: &View, find: Option<&str>) -> String {
        let answer = view.show(find);
        view.give(&answer, None, &mut self.given);
        answer
    }

    /// What a press or a text changed.
    fn changes(&mut self, before: &View, after: &View) -> String {
        let answer = before.changes(after);
        after.give(&answer, Some(before), &mut self.given);
        answer
    }

    /// Read the app. A busy one gets some time to answer.
    fn look(&mut self, read: Read, longest: usize) -> Result<View> {
        // The row of a chat can be the last one of a long list.
        let read = match self.chat {
            Some(_) if read == Read::Short => Read::Full,
            _ => read,
        };
        let end = Instant::now() + SLOW;
        let look = loop {
            self.running()?;
            let look = self.desk()?.look(read);
            self.running()?;
            match look {
                Err(_) if Instant::now() < end => sleep(TICK),
                look => break look?,
            }
        };
        let mut view = View::new(look, longest);
        if read != Read::Short {
            view.again = Read::Full;
        }
        if let Some((app, chat)) = &self.chat {
            let open = view.windows() == 0 || view.in_chat(chat, app_name(app));
            ensure!(open, "Open the chat {chat} in {app}.");
            view.chat = true;
        }
        Ok(view)
    }

    /// The window for a picture.
    fn window(&mut self, app: &App) -> Result<Part> {
        let view = self.look(Read::Short, 200)?;
        let window = view.window();
        let (window, panel) = window.context("This app has no window to take a picture of")?;
        ensure!(
            !panel,
            "Another process shows something in this window, such as a file panel of macOS. It \
             would be in the picture, and it is not for agents."
        );
        ensure!(
            !view.hidden,
            "{} is out of sight. {}",
            app.name,
            if app.built {
                "Open it with shown first."
            } else {
                "Only a person can show it."
            }
        );
        Ok(window.clone())
    }

    /// Read until the app has done something and is quiet again. Without a view
    /// from before, until there is something to read.
    fn settle(&mut self, before: Option<&View>, longest: Duration) -> Result<View> {
        let start = Instant::now();
        let read = before.map_or(Read::Short, |b| b.again);
        let mut last: Option<View> = None;
        loop {
            sleep(TICK);
            let look = self.look(read, 200);
            self.running()?;
            let view = match look {
                Ok(view) => view,
                // An app that is busy with the last action can't answer.
                Err(_) if start.elapsed() <= longest => continue,
                Err(error) if before.is_none() => return Err(error),
                Err(error) => bail!("This was done, but what changed is not known. {error}"),
            };
            // A menu is on its way out after a choice, or it stays open.
            let quiet = last.is_some_and(|l| l.same(&view))
                && (!view.has("Menu") || start.elapsed() > QUIET);
            let done = match before {
                Some(before) => !view.same(before) || start.elapsed() > QUIET,
                None => !view.loading() && (!view.bare() || start.elapsed() > SLOW),
            };
            if view.quit || quiet && done || start.elapsed() > longest {
                return Ok(view);
            }
            last = Some(view);
        }
    }

    fn act(&mut self, at: usize, act: &Act) -> Result<()> {
        self.desk()?.act(at, act)?;
        self.done = true;
        Ok(())
    }

    fn press(
        &mut self,
        before: &View,
        line: &Line,
        item: Option<&str>,
        app: &App,
    ) -> Result<(String, Option<bool>)> {
        let part = &line.part;
        let (mut answer, mut missing) = (String::new(), false);
        if part.popup() || item.is_some() {
            match self.choose(before, line, item, app)? {
                Menu::Chosen => (),
                Menu::Missing => missing = true,
                Menu::Closed(choices) => match item {
                    None => return Ok((choices, None)),
                    Some(item) => bail!("{} is not in this menu.\n{choices}", quote(item, 80)),
                },
            }
        } else {
            let act = match PRESS.iter().find(|a| part.can(a)) {
                Some(action) => Act::Do(action),
                None if part.selectable => Act::Select,
                None => bail!("This control can't be pressed."),
            };
            self.act(part.at, &act)?;
        }
        let mut after = self.settle(Some(before), SLOW)?;
        let menus = after.lines.iter().map(|l| &l.part);
        let menus = menus.filter(|p| p.role == "Menu" && !before.open.contains(&p.key));
        let menus: Vec<_> = menus.filter(|p| p.can("Cancel")).map(|p| p.at).collect();
        if missing && !menus.is_empty() {
            // Nobody else would close it, and it lies above everything on the screen.
            for menu in menus {
                self.act(menu, &Act::Do("Cancel"))?;
            }
            after = self.settle(Some(before), SLOW)?;
            answer += "The menu opened too late, so it was closed again. Try once more.\n";
        } else if missing && item.is_some() {
            answer += "No menu opened in time, so nothing was chosen.\n";
        }
        Ok((
            answer + &self.changes(before, &after),
            Some(after.quit || !before.same(&after)),
        ))
    }

    /// Select a row and look again. The menu of a list is about every row that
    /// is selected, so no other one may be.
    fn select(&mut self, before: &View, line: &Line) -> Result<View> {
        self.act(line.part.at, &Act::Select)?;
        let end = Instant::now() + QUIET;
        loop {
            let view = self.look(before.again, 200)?;
            if view.alone(&line.reference).is_some() {
                return Ok(view);
            }
            ensure!(
                Instant::now() < end,
                "This row did not become the only one that is selected, so its menu stayed closed."
            );
            sleep(TICK);
        }
    }

    /// Open a menu, choose and close it in one go, because an open menu keeps
    /// its app busy. Without a match, close it and tell what it holds.
    fn choose(
        &mut self,
        before: &View,
        line: &Line,
        item: Option<&str>,
        app: &App,
    ) -> Result<Menu> {
        let (mut view, mut part) = (before, &line.part);
        ensure!(
            part.popup() || part.menu.is_some(),
            "This control has no menu."
        );
        let selected;
        if part.selectable {
            selected = self.select(before, line)?;
            self.free(selected.front, app)?;
            view = &selected;
            part = view.alone(&line.reference).expect("just found");
        }
        let (at, opens) = match part.menu {
            Some(at) if !part.popup() => (at, "ShowMenu"),
            _ => (part.at, "Press"),
        };
        self.act(at, &Act::Do(opens))?;
        let end = Instant::now() + QUIET;
        // A page can have menus that are always there. Those are not it.
        let new = |menu: &&Part| !view.open.contains(&menu.key);
        let look = loop {
            let look = self.desk()?.look(before.again).unwrap_or_default();
            if look.open().iter().any(new) {
                break look;
            }
            if Instant::now() > end {
                return Ok(Menu::Missing);
            }
            sleep(TICK / 2);
        };
        let menus: Vec<_> = look.open().into_iter().filter(new).collect();
        let choices = menus.iter().flat_map(|m| &m.kids);
        let choices = choices.filter(|k| k.choice() && !k.disabled && k.kids.is_empty());
        let named = choices.clone();
        let named: Vec<_> = named.filter(|c| Some(c.name.as_str()) == item).collect();
        let free = self.free(look.front, app);
        if let ([choice], Ok(())) = (&named[..], &free) {
            self.act(choice.at, &Act::Do("Press"))?;
            return Ok(Menu::Chosen);
        }
        let closes = menus.iter().filter(|m| m.can("Cancel"));
        for menu in closes.clone() {
            self.act(menu.at, &Act::Do("Cancel"))?;
        }
        free?;
        ensure!(
            named.len() < 2,
            "{} stands more than once in this menu, so nothing was chosen.",
            quote(item.unwrap_or_default(), 80)
        );
        if closes.count() == 0 {
            // A web page drew this one. It can stay open without harm.
            return Ok(Menu::Missing);
        }
        let names: Vec<_> = choices.map(|c| quote(&c.name, 200)).collect();
        if names.is_empty() {
            return Ok(Menu::Closed("It has no choices for agents.\n".into()));
        }
        let names: Vec<_> = names.iter().map(String::as_str).collect();
        Ok(Menu::Closed(format!(
            "choices:\n{}",
            list(&names, "  ", "")
        )))
    }

    fn fill(&mut self, before: &View, line: &Line, text: &str) -> Result<(String, bool)> {
        let part = &line.part;
        let act = if part.takes_number() {
            // "nan" and "inf" are numbers for a program, but no place on a slider.
            let number = text.trim().parse().ok().filter(|n: &f64| n.is_finite());
            Act::Number(number.context("A slider takes a number")?)
        } else {
            ensure!(part.takes_text(), "This control takes no text.");
            Act::Text(text)
        };
        self.act(part.at, &act)?;
        let after = self.settle(Some(before), SLOW)?;
        let mut answer = self.changes(before, &after);
        // Some apps say yes and then ignore or rewrite what they were given.
        if matches!(act, Act::Text(_)) && part.value.as_deref() != Some(text) {
            let mut same = after.lines.iter().filter(|l| l.reference == line.reference);
            ensure!(
                !same.any(|l| l.part.value == part.value),
                "The field did not take the text."
            );
            let here = after.lines.iter().filter(|l| l.place == line.place);
            let here: Vec<_> = here.map(|l| l.part.value.as_deref()).collect();
            if !here.is_empty() && !here.contains(&Some(text)) {
                answer += "The field holds something else than what you typed.\n";
            }
        }
        Ok((answer, after.quit || !before.same(&after)))
    }

    fn wait(&mut self, text: &str, gone: bool, seconds: u64) -> Result<String> {
        let end = Instant::now() + Duration::from_secs(seconds.min(LONGEST_WAIT));
        let mut first = None;
        loop {
            self.running()?;
            let look = self.desk()?.look(Read::Full);
            self.running()?;
            match look.map(|l| View::new(l, 200)) {
                Ok(view) => {
                    let before = first.as_ref().unwrap_or(&view);
                    if view.matching(text).is_empty() == gone {
                        let mut answer = view.show(Some(text));
                        if !before.same(&view) {
                            answer += &before.changes(&view);
                        }
                        view.give(&answer, None, &mut self.given);
                        return Ok(answer);
                    }
                    ensure!(!view.quit, "The app has quit.");
                    ensure!(
                        Instant::now() < end,
                        "The text did not {} within {seconds} seconds.\n{}",
                        if gone { "go away" } else { "appear" },
                        before.changes(&view)
                    );
                    first = first.or(Some(view));
                }
                // The end of what keeps it busy may be what the agent waits for.
                Err(error) => ensure!(Instant::now() < end, error),
            }
            sleep(TICK * 2);
        }
    }
}

static POOL: OnceLock<PathBuf> = OnceLock::new();

/// Workers started from here on can be given hands.
pub fn ready(pool: &Path) {
    let _ = POOL.set(pool.into());
}

/// The pool file of this command, if it has one.
pub(crate) fn pool() -> Option<&'static Path> {
    POOL.get().map(PathBuf::as_path)
}

/// The same, and where it usually is before that is known. It can have any name.
pub(crate) fn pool_file(state: &Path) -> PathBuf {
    let beside = || state.parent().unwrap_or(state).join("pool.json");
    POOL.get().cloned().unwrap_or_else(beside)
}

/// The command that gives a worker its hands in one run, as JSON. The worker
/// adds `--in DIR serve`.
pub fn offer(pool: &Pool, worker: &str, run: &str) -> Result<Option<String>> {
    let Some(path) = POOL
        .get()
        .filter(|_| !pool.resources[worker].disabled && !pool.resources[worker].apps.is_empty())
    else {
        return Ok(None);
    };
    let (spool, shared) = (crate::upkeep::spool()?, shared()?);
    let (spool, path, shared) = (
        spool.to_string_lossy(),
        path.to_string_lossy(),
        shared.to_string_lossy(),
    );
    let words = [
        &*spool, "--pool", &path, "hands", "--shared", &shared, "--worker", worker, "--run", run,
    ];
    Ok(Some(json!(words).to_string()))
}

/// What this Mac does not let agents do yet. Only a person can change that.
pub fn refused() -> Option<String> {
    let desk = cfg!(target_os = "macos").then(desk)?;
    desk.err().map(|why| why.to_string())
}

/// Where the stop and the locks of the apps are, in one place for every program of this person.
/// The service of the system and the app do not get the XDG_CONFIG_HOME of a terminal.
pub(crate) fn shared() -> Result<PathBuf> {
    let own = std::env::var_os("HOME").filter(|home| !home.is_empty() && !cfg!(windows));
    own.map_or_else(home, |own| Ok(Path::new(&own).join(".config/spool")))
}

/// Where a stop can stand. An older Spool left it where XDG_CONFIG_HOME says.
fn stops(shared: &Path) -> Vec<PathBuf> {
    // The tests in here have no home of their own.
    let older = (!cfg!(test)).then(|| home().ok()).flatten();
    let all = std::iter::once(shared.to_owned()).chain(older);
    all.map(|folder| folder.join(STOP)).collect()
}

/// What a stop says that stands there only for an older Spool. A program that does not know
/// XDG_CONFIG_HOME cannot take it back, so it means nothing without the one in `shared`.
const COPY: &str = "For an older Spool. The stop itself is in ~/.config/spool.\n";

/// Whether the operator stopped the hands of every agent, in every project.
pub fn stopped(shared: &Path) -> Result<bool> {
    for stop in stops(shared) {
        if stop.try_exists()? && !fs::read(&stop).is_ok_and(|text| text == COPY.as_bytes()) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The same for what Spool itself does in a window of the person, such as in their browser or
/// in Messages.
pub(crate) fn may_use_apps() -> Result<()> {
    // The tests in here have no home of their own.
    ensure!(
        cfg!(test) || !stopped(&shared()?)?,
        "You stopped all use of apps, so Spool did nothing there. \
         `spool hands resume` allows it again."
    );
    Ok(())
}

/// What agents did with apps in one run, oldest first.
pub fn record(run: &Path) -> Vec<Value> {
    playback(run, false)
}

pub fn playback(run: &Path, outcomes: bool) -> Vec<Value> {
    let text = fs::read(run.join("hands.jsonl")).unwrap_or_default();
    // Half a character in a torn line must not hide the other lines.
    let text = String::from_utf8_lossy(&text);
    text.split_inclusive('\n')
        .filter(|l| l.ends_with('\n'))
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|event| outcomes || event["event"] != "hands_result")
        .collect()
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Readiness {
    version: u32,
    stopped: bool,
    macos: String,
}

fn readiness(shared: &Path) -> Result<Readiness> {
    Ok(Readiness {
        version: 1,
        stopped: stopped(shared)?,
        macos: match desk() {
            Ok(_) => "ready".into(),
            Err(why) => why.to_string(),
        },
    })
}

impl Options {
    fn scope(&self) -> Option<&Scope> {
        match &self.command {
            Command::Stop(scope) | Command::Status(scope) => Some(scope),
            _ => None,
        }
    }

    /// Whoever stops this computer may be anywhere on it, and needs no pool for that.
    pub fn anywhere(&self) -> bool {
        match &self.command {
            Command::Stop(scope) => scope.host.as_deref().is_none_or(|h| h == fleet::LOCAL),
            Command::Resume => true,
            _ => false,
        }
    }

    pub fn computer_only(&self) -> Result<bool> {
        let only = self.scope().is_some_and(|s| s.computer_only);
        if only {
            self.computer_scope("--computer-only")?;
        }
        Ok(only)
    }

    fn computer_scope(&self, flag: &str) -> Result<()> {
        ensure!(
            self.through.is_none()
                && self.worker.is_none()
                && self.run.is_none()
                && self.copy.is_none()
                && self.shared.is_none(),
            "{flag} does not take worker, run or folder options"
        );
        Ok(())
    }

    pub fn run_computer(&self) -> Result<Value> {
        let shared = shared()?;
        if matches!(self.command, Command::Stop(_)) {
            stop_on(&shared)?;
            Ok(json!(StopReceipt {
                version: 1,
                stopped: stopped(&shared)?,
            }))
        } else {
            Ok(json!(readiness(&shared)?))
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StopReceipt {
    version: u32,
    stopped: bool,
}

fn stop_on(shared: &Path) -> Result<()> {
    let mut all = stops(shared).into_iter();
    let own = all.next().context("no folder for the stop")?;
    mark(&own, "")?;
    // An older Spool may still run, or somebody goes back to it, and it looks only there.
    let older = all.filter(|stop| *stop != own);
    older.for_each(|stop| _ = mark(&stop, COPY));
    Ok(())
}

fn mark(stop: &Path, text: &str) -> Result<()> {
    fs::create_dir_all(stop.parent().context("no folder for the stop")?)?;
    match File::options().write(true).create_new(true).open(stop) {
        Ok(mut file) => file.write_all(text.as_bytes())?,
        Err(why) if why.kind() == std::io::ErrorKind::AlreadyExists => {
            ensure!(stop.try_exists()?, "Could not set the Hands stop marker");
        }
        Err(why) => return Err(why.into()),
    }
    Ok(())
}

fn peer_call(pool: &Pool, host: &str, action: &str, failure: &str) -> Result<Vec<u8>> {
    ssh_alias(host)?;
    fleet::allowed(pool, host)?;
    let mut argv = transport::ssh(host);
    argv.splice(
        1..1,
        [
            "-oForwardX11=no",
            "-oClearAllForwardings=yes",
            "-oPermitLocalCommand=no",
        ]
        .map(String::from),
    );
    argv.push(format!(
        r#"exec "$HOME/.local/bin/spool" --json hands {action} --computer-only"#
    ));
    let out = transport::invoke(
        &argv,
        &std::env::temp_dir(),
        b"",
        15_000,
        4096,
        &transport::SSH_ENV.map(String::from),
    )
    .with_context(|| failure.to_owned())?;
    ensure!(
        out.success,
        "{failure}. Check SSH and install the current Spool CLI there."
    );
    Ok(transport::after_greeting(out.stdout))
}

fn peer_status(pool: &Path, host: &str) -> Result<Value> {
    let pool: Pool = read(pool)?;
    let reply = peer_call(
        &pool,
        host,
        "status",
        &format!("Could not check Hands on {host}"),
    )?;
    let status: Readiness =
        transport::object(&reply).context("Expected a Hands status from the peer")?;
    ensure!(
        status.version == 1
            && !status.macos.is_empty()
            && !status.macos.chars().any(char::is_control),
        "Invalid Hands status from the peer"
    );
    let mut report = json!(status);
    report["host"] = json!(host);
    report["workers"] = workers(pool, Some(host));
    Ok(report)
}

fn peer_stop(pool: &Path, host: &str) -> Result<Value> {
    let failure = format!("Could not confirm that Hands stopped on {host}");
    let reply = peer_call(&read(pool)?, host, "stop", &failure)?;
    let unconfirmed = format!("{failure}. Check it with spool hands status --host {host}.");
    let receipt: StopReceipt = transport::object(&reply).with_context(|| unconfirmed.clone())?;
    ensure!(receipt.version == 1 && receipt.stopped, "{unconfirmed}");
    Ok(json!({"version":receipt.version,"host":host,"stopped":receipt.stopped}))
}

fn workers(pool: Pool, host: Option<&str>) -> Value {
    pool.resources
        .into_iter()
        .filter(|(_, r)| {
            !r.disabled && !r.apps.is_empty() && host.is_none_or(|h| r.host.as_deref() == Some(h))
        })
        .map(|(id, r)| (id, json!(r.apps)))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

pub fn run(options: Options, pool: &Path, state: &Path) -> Result<Value> {
    if let Some(host) = options.scope().and_then(|s| s.host.as_deref()) {
        options.computer_scope("--host")?;
        if host != fleet::LOCAL {
            return match &options.command {
                Command::Stop(_) => peer_stop(pool, host),
                _ => peer_status(pool, host),
            };
        }
    }
    let shared = options.shared.clone().map_or_else(shared, Ok)?;
    match (&options.command, &options.through) {
        (Command::Do(verb), through) => {
            let (text, picture) = match through {
                Some(folder) => folder::ask(folder, verb)?,
                None => {
                    let mut hands = Hands::new(&options, pool, state)?;
                    let (text, picture) = hands.call(verb)?;
                    // Its own one is gone when this command ends.
                    (text, picture.map(|_| hands.last_picture()))
                }
            };
            let file = picture.map(|file| format!("{}\n", file.display()));
            crate::show::print(&(text + &file.unwrap_or_default()))?;
            Ok(Value::Null)
        }
        (Command::Serve, through) => {
            let hands = Hands::new(&options, pool, state)?;
            match through {
                Some(folder) => folder::serve(hands, folder)?,
                None => serve::serve(hands)?,
            }
            Ok(Value::Null)
        }
        (_, Some(_)) => bail!("An agent can only see, press, type, open, wait, picture and close."),
        (Command::CheckPath { app, names }, None) => {
            Hands::new(&options, pool, state)?.check_path(app, names)
        }
        (
            Command::Talk {
                teammate,
                app,
                message,
                chat,
            },
            None,
        ) => {
            let mut hands = Hands::new(&options, pool, state)?;
            hands.chat = chat.clone().map(|chat| (app.clone(), chat));
            teammates::talk(&mut hands, pool, state, teammate, app, message)
        }
        (Command::Stop(_), None) => {
            stop_on(&shared)?;
            Ok(json!(readiness(&shared)?))
        }
        (Command::Resume, None) => {
            crate::inbox::by_a_person("allow apps again")?;
            for stop in stops(&shared) {
                if stop.try_exists()? {
                    fs::remove_file(stop)?;
                }
            }
            Ok(json!(readiness(&shared)?))
        }
        (Command::Status(_), None) => {
            let mut report = json!(readiness(&shared)?);
            report["workers"] = workers(read(pool)?, None);
            Ok(report)
        }
    }
}

fn for_worker(worker: &str) -> Options {
    Options {
        worker: Some(worker.into()),
        run: None,
        copy: None,
        shared: None,
        through: None,
        command: Command::Resume,
    }
}

/// Write to a teammate in its chat, as `spool hands talk` does, also what it heard before.
pub fn talk_to(
    pool: &Path,
    state: &Path,
    worker: &str,
    teammate: &str,
    (app, chat): (&str, &str),
    message: &str,
) -> Result<Value> {
    let mut hands = Hands::new(&for_worker(worker), pool, state)?;
    hands.chat = Some((app.into(), chat.into()));
    teammates::forget(state, teammate, app, message)?;
    teammates::talk(&mut hands, pool, state, teammate, app, message)
}

pub(crate) use teammates::{went_out, when};

/// What stands in this chat of an app that runs, but for what somebody writes there. An app
/// or a window that the person closed stays closed, and what another chat says is not read.
pub fn read_app(pool: &Path, state: &Path, worker: &str, app: &str, chat: &str) -> Result<String> {
    let mut hands = Hands::new(&for_worker(worker), pool, state)?;
    hands.chat = Some((app.into(), chat.into()));
    let listed = hands.app(app)?;
    hands.running()?;
    let open = hands.desk()?.attach(&listed.path, listed.built)?;
    ensure!(open, "{} is not open", listed.name);
    let view = hands.look(Read::Full, 200)?;
    // Another window can show another chat.
    teammates::one_window(&view)?;
    Ok(teammates::texts(&view).join("\n"))
}
