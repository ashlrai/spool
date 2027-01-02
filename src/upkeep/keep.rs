//! Spool keeps itself at the newest release. `release/install.py` decides what
//! may be replaced, and does it. This starts it when it is due, beside whatever
//! a person asked for, and says in plain words what came of it.
//!
//! An exchange needs a moment in which nobody uses the old program. The service
//! makes one between two rounds. A shift that still ends its calls goes on with a
//! second name of that file, see `older`. A long shift that somebody typed makes
//! such a moment, too.
use super::{
    Policy, hosts,
    self_update::{VERSION, script},
    tools,
};
use crate::{
    awake::Awake,
    docs::number,
    factories, fleet,
    report::countdown,
    spec::{Map, Pool},
    store::{home, now, save, saved},
    team, transport,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant, SystemTime},
};

/// How long a shift works before it makes a pause. A round of the service is as
/// long.
const ROUND: u64 = 4 * 3600;

/// Tests cannot wait that long.
fn patience(seconds: u64) -> u64 {
    let test = env::var("SPOOL_TEST_UPDATES").ok();
    let test = test.filter(|_| cfg!(debug_assertions));
    test.and_then(|test| test.parse().ok()).unwrap_or(seconds)
}

/// Where install.py keeps what it knows. A development build has no such place,
/// so it updates nothing. Its tests name one in a home folder of their own.
pub(super) fn folder() -> Option<PathBuf> {
    if cfg!(debug_assertions) && env::var_os("SPOOL_TEST_UPDATES").is_none() {
        return None;
    }
    Some(env::home_dir()?.join(".local/share/spool/updates"))
}

const VARIABLE: &str = "DISABLE_UPDATES=1 was set";
const PERSON: &str = "You turned that off";
const OWN: &str = "This is a build of your own. It does not update itself.";

/// One `sudo spool` leaves root what Spool keeps here. Then no pass can say so itself.
const NOT_YOURS: &str = "not_yours";

fn denied(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::PermissionDenied
}

fn forbidden() -> bool {
    env::var_os("DISABLE_UPDATES").is_some_and(|v| v == "1")
}

/// What install.py wrote down, as far as this needs it.
#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Record {
    next_at: u64,
    checked_at: u64,
    latest: Option<String>,
    notes: Vec<String>,
    reason: Option<String>,
    places: Map<Place>,
    updated: Value,
}

/// One program of Spool on a computer.
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub(super) struct Place {
    pub kind: String,
    pub version: String,
    /// `current`, `ready`, `waiting`, `failed`, `held`, `manual` or `own`.
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    /// A person said yes to what macOS asks about the next version.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub agreed: bool,
    /// Compared with the release of its version, and the same.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub exact: bool,
}

impl Place {
    /// Whether another try can bring more, before there is a next version.
    pub fn open(&self) -> bool {
        matches!(self.state.as_str(), "ready" | "waiting")
    }
    fn asks(&self) -> bool {
        self.reason.as_deref() == Some("asks_again")
    }
}

impl Record {
    fn load(base: &Path) -> Self {
        // It only times and reports. Another version may have written it.
        match fs::read(base.join("auto.json")) {
            Ok(raw) => serde_json::from_slice(&raw).unwrap_or_default(),
            Err(e) if denied(&e) => Self {
                reason: Some(NOT_YOURS.into()),
                ..Self::default()
            },
            Err(_) => Self::default(),
        }
    }
    /// A clock that was set back must not keep this waiting for long.
    fn due(&self) -> bool {
        let at = now();
        !(at < self.next_at && self.next_at <= at + 12 * 3600)
    }
    /// Whether something is checked and only waits for its moment.
    fn waits(&self) -> bool {
        self.places.values().any(|place| place.state == "ready")
    }
    /// The program that runs here, or the app that it belongs to.
    fn here(&self) -> Option<&Place> {
        self.path().and_then(|path| self.places.get(&path))
    }
    fn path(&self) -> Option<String> {
        let program = program().ok()?.canonicalize().ok()?;
        self.places.iter().find_map(|(name, place)| {
            let path = Path::new(name).canonicalize().ok()?;
            let beside = place.kind == "desktop" && program.parent() == path.parent();
            (program.starts_with(&path) || beside).then(|| name.clone())
        })
    }
    /// Take what somebody did since the last look for done, such as `brew upgrade spool`.
    fn settle(&mut self) {
        // Homebrew has another folder for the next version.
        self.places.retain(|path, _| Path::new(path).exists());
        let Some(place) = self.path().and_then(|path| self.places.get_mut(&path)) else {
            return;
        };
        let reached = |to: &String| number(to).is_some_and(|to| number(VERSION) >= Some(to));
        if place.to.as_ref().is_some_and(reached) {
            *place = Place {
                kind: std::mem::take(&mut place.kind),
                version: VERSION.into(),
                state: "current".into(),
                ..Place::default()
            };
        }
    }
}

/// Keep what others wrote there, and change these.
fn note(base: &Path, change: Value) -> Result<()> {
    fs::create_dir_all(base)?;
    let path = base.join("auto.json");
    let mut data: Value = fs::read(&path)
        .ok()
        .and_then(|raw| transport::object(&raw))
        .unwrap_or_else(|| json!({"version":1}));
    for (key, value) in change.as_object().into_iter().flatten() {
        data[key] = value.clone();
    }
    save(&path, &data)
}

/// Its first words stay, so that it says who turned it off.
fn never(base: &Path, why: &str) -> Result<()> {
    fs::create_dir_all(base)?;
    if !base.join("off").exists() {
        fs::write(base.join("off"), why)?;
    }
    Ok(())
}

/// Every command passes here. When it is time, a pass starts beside it. For
/// the one who typed the command that costs a look at one small file.
pub fn begin(pool: &Path) {
    // Without PATH, as from another program, a pass finds none of its tools.
    // The app looks by itself, and for a factory only if its user allowed that.
    if env::var_os("PATH").is_some() && env::var_os("SPOOL_FROM_APP").is_none() {
        // Whatever goes wrong, the command itself still works.
        let _ = look(Some(pool));
    }
}

fn look(pool: Option<&Path>) -> Result<()> {
    let Some(base) = folder().filter(|base| !base.join("off").exists()) else {
        return Ok(());
    };
    if forbidden() {
        return never(&base, VARIABLE);
    }
    if !base.join("auto.json").exists() {
        // Whoever just installed it has the newest one, and may only try it out.
        return note(&base, json!({"next_at":now() + 3600}));
    }
    // Only a factory that somebody works with has other computers to look after.
    let pool = pool.and_then(|pool| pool.canonicalize().ok());
    let pool = pool.filter(|pool| pool.with_file_name(".spool").is_dir());
    let others = |pool: &PathBuf| hosts::due(pool) || tools::due(&pool.with_file_name(".spool"));
    if Record::load(&base).due() || pool.as_ref().is_some_and(others) {
        start(&base, pool.as_deref())?;
    }
    Ok(())
}

fn start(base: &Path, pool: Option<&Path>) -> Result<()> {
    // Many commands can find it due in the same moment. And one that cannot
    // write its record, on a full disk, would find it due for ever.
    let begun = base.join("begun");
    let young = |at: SystemTime| at.elapsed().is_ok_and(|age| age < Duration::from_secs(60));
    if saved(&begun).is_some_and(young) {
        return Ok(());
    }
    fs::File::create(&begun)?.set_modified(SystemTime::now())?;
    let mut command = Command::new(program()?);
    if let Some(pool) = pool {
        command.arg("--pool").arg(pool);
    }
    alone(command.args(["upkeep", "keep"]).current_dir(base)).spawn()?;
    Ok(())
}

/// Nobody waits for it, and what ends this program does not end it.
fn alone(command: &mut Command) -> &mut Command {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(command, 0);
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        std::os::windows::process::CommandExt::creation_flags(command, CREATE_NO_WINDOW);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
}

/// Nobody can replace a program on Windows while it runs, so a copy does what
/// belongs to an update. This names the one that it stands for.
#[cfg(windows)]
pub const ORIGINAL: &str = "SPOOL_PROGRAM";

/// Linux adds this to the path of a running program whose file was replaced.
const GONE: &str = " (deleted)";

/// This program, or the newer one that took its place since it started.
pub fn program() -> Result<PathBuf> {
    #[cfg(windows)]
    if let Some(original) = env::var_os(ORIGINAL) {
        return Ok(original.into());
    }
    let this = env::current_exe()?;
    let path = this.to_str().and_then(|p| p.strip_suffix(GONE));
    Ok(path.map(Into::into).unwrap_or(this))
}

/// The path of this program for what outlives it. Homebrew has a folder for each version
/// and deletes the one before. Only its links stay, and Linux follows them at the start.
pub fn lasting(program: PathBuf) -> PathBuf {
    let link = || {
        // PREFIX/Cellar/NAME/VERSION/bin/spool
        let cellar = program.ancestors().nth(4)?;
        let name = program.ancestors().nth(3)?.file_name()?;
        let prefix = cellar.parent().filter(|_| cellar.ends_with("Cellar"))?;
        let file = Path::new("bin").join(program.file_name()?);
        let real = program.canonicalize().ok()?;
        let links = [
            prefix.join(&file),
            prefix.join("opt").join(name).join(&file),
        ];
        let same = |link: &PathBuf| link.canonicalize().is_ok_and(|there| there == real);
        links.into_iter().find(same)
    };
    link().unwrap_or(program)
}

/// How a job, a check or another call of this program names it. The file of a program that
/// runs can be replaced or go away with an update, and all of these have to start after it.
pub fn spool() -> Result<PathBuf> {
    program().map(lasting)
}

/// Whether a command is this program, also if it was written down before an update, or only by
/// its name.
pub fn ours(command: &str) -> bool {
    let command = Path::new(command.strip_suffix(GONE).unwrap_or(command));
    let Ok(program) = program() else {
        return false;
    };
    if command.components().count() == 1 && command.file_stem() == program.file_stem() {
        let paths = env::var_os("PATH").unwrap_or_default();
        let name = program.file_name().unwrap_or_default();
        let first = env::split_paths(&paths).map(|folder| folder.join(name));
        let first = first.into_iter().find(|path| path.is_file());
        let real = |path: &Path| path.canonicalize().ok();
        return first.is_some_and(|first| real(&first).is_some() && real(&first) == real(&program));
    }
    let same = |path: &Path| {
        path == command
            || (command.is_absolute()
                && path
                    .canonicalize()
                    .ok()
                    .zip(command.canonicalize().ok())
                    .is_some_and(|(there, named)| there == named))
    };
    same(&program) || same(&lasting(program))
}

/// The same command with this program as it is now, for a check of Spool's own that was
/// written down with another path. An update can put the program into another folder and
/// take the old one away, and a loop of an older Spool wrote down one that never starts.
pub fn renewed(command: &[String]) -> Cow<'_, [String]> {
    let (Some(first), Ok(now)) = (command.first(), spool()) else {
        return command.into();
    };
    let own = |word: &String| word.starts_with("check-") || word == "prove";
    let path = Path::new(first);
    let gone = path.is_absolute() && path.file_name() == now.file_name() && !path.exists();
    let gone = gone || first.ends_with(GONE) && ours(first);
    let mut command = Cow::from(command);
    if let Some(now) = now
        .to_str()
        .filter(|_| gone && command.get(1).is_some_and(own))
    {
        command.to_mut()[0] = now.into();
    }
    command
}

/// On Windows, let a copy do this and end. Without one, what this program is
/// cannot be replaced now, and all else goes on.
fn apart(_name: &str) {
    #[cfg(windows)]
    {
        let apart = || -> Result<()> {
            let (Some(base), None) = (folder(), env::var_os(ORIGINAL)) else {
                return Ok(());
            };
            let this = env::current_exe()?;
            let copy = base.join(_name).with_extension("exe");
            fs::create_dir_all(&base)?;
            fs::copy(&this, &copy)?;
            let mut next = Command::new(copy);
            alone(next.args(env::args_os().skip(1)).env(ORIGINAL, this)).spawn()?;
            std::process::exit(0)
        };
        let _ = apart();
    }
}

/// Whether a shift should make a pause now, because something waits until
/// nobody works. It can last for days and longer than the app that started it,
/// so it also looks for new versions.
pub fn pause(began: Instant) -> bool {
    if cfg!(windows) || began.elapsed().as_secs() < patience(ROUND) {
        return false;
    }
    let _ = look(None);
    folder().is_some_and(|base| !base.join("off").exists() && Record::load(&base).waits())
}

/// The shift is at rest and has let go of everything. After the update it goes
/// on as the program that is there then, or as this one. `rest` says how long.
pub fn go_on(pool: &Path, next: Option<PathBuf>, rest: &[String]) -> Result<Value> {
    let program = match next {
        Some(next) => next,
        None => {
            if let Ok((pool, state)) = super::open(pool) {
                pass("pause", Some((&pool, &state)));
            }
            program()?
        }
    };
    let mut next = Command::new(&program);
    next.args(env::args_os().skip(1)).args(rest);
    // On Windows no shift makes a pause.
    #[cfg(unix)]
    let next = std::os::unix::process::CommandExt::exec(&mut crate::own_umask(next));
    anyhow::bail!("cannot go on with {}: {next:?}", program.display())
}

/// Whether somebody wants no new version by itself.
pub fn off() -> bool {
    forbidden() || folder().is_some_and(|base| base.join("off").exists())
}

/// Turn it off for good, or on again.
pub(super) fn turn(on: bool) -> Result<Value> {
    turned(on).map_err(|error| match error.downcast_ref() {
        Some(e) if denied(e) => anyhow::anyhow!(why(NOT_YOURS)),
        _ => error,
    })
}

fn turned(on: bool) -> Result<Value> {
    let base = folder().context("a development build does not update itself")?;
    if on {
        ensure!(
            !forbidden(),
            "DISABLE_UPDATES=1 is set, so Spool does not update itself. Remove it first"
        );
        match fs::remove_file(base.join("off")) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => note(&base, json!({"next_at":0}))?,
        }
    } else {
        never(&base, PERSON)?;
    }
    Ok(json!({"version":1,"status":if on { "on" } else { "off" }}))
}

/// Without Python there is no pass. On a Mac without Apple's developer tools the
/// one of the system opens a window that offers to install them, which nobody
/// asked for here.
fn python() -> bool {
    transport::isolated_python("").is_some_and(|python| {
        !cfg!(target_os = "macos")
            || python.get_program() != "/usr/bin/python3"
            || transport::developer_tools()
    })
}

/// One pass over all that this person installed on this computer. The policy of
/// a pool can add builds of one's own that somebody registered.
pub(super) fn pass(when: &str, known: Option<(&Pool, &Path)>) -> Value {
    let pass = || -> Result<Value> {
        let Some(base) = folder() else {
            return Ok(json!({"version":1,"status":"own"}));
        };
        if forbidden() {
            never(&base, VARIABLE)?;
        }
        if base.join("off").exists() {
            return Ok(json!({"version":1,"status":"off"}));
        }
        let record = Record::load(&base);
        let needed = match when {
            "due" => record.due(),
            "pause" => record.due() || record.waits(),
            "finish" => record.waits(),
            _ => true,
        };
        if !needed {
            return Ok(json!({"version":1,"status":"not_due"}));
        }
        if !python() {
            return Ok(json!({"version":1,"status":"error","reason":"python_required"}));
        }
        // The shift kept this computer awake, and goes on in a moment.
        let _awake = (when == "pause").then(Awake::here);
        let program = program()?;
        let mut args = vec!["keep", "--when", when, "--running-cli", utf8(&program)?];
        if let Some((pool, state)) = known {
            args.extend(["--state", utf8(state)?]);
            if !fleet::hosts(pool).is_empty() {
                args.push("--peers");
            }
            if let Ok(Some(policy)) = Policy::load(state, pool) {
                for (registered, kind) in
                    [(policy.spool_cli, "cli"), (policy.spool_desktop, "desktop")]
                {
                    if registered {
                        args.extend(["--registered", kind]);
                    }
                }
                if policy.source {
                    args.push("--source");
                }
            }
        }
        script(&args, 3_600_000)
    };
    let done = pass()
        .unwrap_or_else(|_| json!({"version":1,"status":"error","reason":"installer_unavailable"}));
    // Say why, and do not try again with every command. Another pass that is at
    // work says itself what came of it.
    if done["status"] == "error"
        && done["reason"] != "update_busy"
        && let Some(base) = folder()
    {
        // A link stays one until somebody changes it.
        let wait = [900, 6 * 3600][usize::from(done["reason"] == "unsafe_directory")];
        let _ = note(
            &base,
            json!({"reason":done["reason"],"next_at":now() + wait}),
        );
    }
    done
}

fn utf8(path: &Path) -> Result<&str> {
    path.to_str().context("spool needs a UTF-8 path")
}

#[derive(clap::Args)]
pub struct Finish {
    /// Open this app again afterwards, behind whatever is in front.
    #[arg(long, requires = "saved")]
    reopen: Option<PathBuf>,
    /// What the app wrote down before it ended. Whoever takes it removes it.
    #[arg(long, requires = "reopen")]
    saved: Option<PathBuf>,
    /// This version is new and never showed its page, so the last one comes back.
    #[arg(long, requires = "saved")]
    failed: bool,
}

/// The app is about to end. Exchange it and, if asked, open it again, whichever
/// version is there then.
pub(super) fn finish(app: &Finish, known: Option<(&Pool, &Path)>) -> Result<Value> {
    apart("finish");
    if let (Some(app), true) = (&app.reopen, app.failed) {
        // It asks for this while it ends.
        for _ in 0..60 {
            let done = back(app)?;
            if done["reason"] != "desktop_running" {
                return Ok(done);
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    let done = pass("finish", known);
    let (Some(app), Some(saved)) = (&app.reopen, &app.saved) else {
        return Ok(done);
    };
    reopen(app)?;
    let there = || {
        let record = folder().map(|base| Record::load(&base));
        record.and_then(|record| record.here().map(|place| place.version.clone()))
    };
    // The page removes it once it stands where it was. One that crashes as it
    // starts never does, and then nobody has an app any more.
    let mut left = patience(90);
    while saved.exists() && left > 0 {
        std::thread::sleep(Duration::from_secs(1));
        left -= 1;
    }
    if left == 0 && there().is_some_and(|now| now != VERSION) {
        back(app)?;
    }
    Ok(done)
}

/// The new app did not open, so the last one comes back. This stops while it
/// runs, as it may only take its time. Agents can be at work again by now, but
/// nobody has an app, so it does not wait for them.
fn back(app: &Path) -> Result<Value> {
    let program = program()?;
    let args = ["rollback", "--kind", "desktop", "--failed", "--running-cli"];
    let done = script(&[&args[..], &[utf8(&program)?]].concat(), 420_000)?;
    if done["status"] == "rolled_back" {
        reopen(app)?;
    }
    Ok(done)
}

fn reopen(app: &Path) -> Result<()> {
    if !cfg!(target_os = "macos") {
        alone(&mut Command::new(app)).spawn()?;
        return Ok(());
    }
    // Just after an app has ended, the system can still take it for running.
    for _ in 0..5 {
        let mut open = Command::new("open");
        if alone(open.arg("-g").arg(app)).status()?.success() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    anyhow::bail!("cannot open the app again")
}

/// The pass that `begin` started: this computer first, then the others.
pub(super) fn keep(known: Option<(&Pool, &Path)>) -> Value {
    apart("keep");
    let own = pass("due", known);
    let others = known.map(|(pool, state)| hosts::renew(pool, state, false));
    // Whoever cannot be asked keeps what was known, with its time.
    let _ = known.map(|(pool, state)| tools::look(pool, state));
    json!({"version":1,"status":own["status"],"spool":own,"computers":others})
}

/// Whether this very program is an untouched copy of the newest release. Only
/// such a one hands anything to other computers by itself.
pub(super) fn exact() -> bool {
    let Some(base) = folder().filter(|base| !base.join("off").exists()) else {
        return false;
    };
    let record = Record::load(&base);
    record.latest.as_deref() == Some(VERSION)
        && record
            .here()
            .is_some_and(|place| place.exact && place.version == VERSION)
}

/// The first of these folders that is a link. install.py follows none of them.
fn linked(folders: impl IntoIterator<Item = PathBuf>) -> Option<String> {
    let found = folders.into_iter().find(|path| path.is_symlink())?;
    let home = env::home_dir().and_then(|home| {
        let rest = found.strip_prefix(home).ok()?;
        Some(format!("~/{}", rest.display()))
    });
    Some(home.unwrap_or_else(|| found.display().to_string()))
}

/// Whether the locks that say who works in this factory cannot be looked at.
fn closed(state: &Path) -> bool {
    let shut = |name| match crate::store::lock_file(&state.join(name)) {
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
        Ok(_) => false,
    };
    ["software.lock", "queue/worker.lock"].into_iter().any(shut)
}

/// What a person can do about it, or what it waits for.
pub(super) fn why(reason: &str) -> String {
    const INSTEAD: &str = "Put a folder there, or run the install line for each new version";
    match reason {
        "in_use" => "It starts once nobody uses the old one",
        "at_work" => "It starts once the agents make a pause",
        "end_work" => {
            "Agents work. In the folder of their factory, end that first with spool queue stop, or with spool service stop if it is kept going"
        }
        "with_app" => "It comes together with the app",
        "homebrew" => "Homebrew brought it, so run brew upgrade spool",
        "asks_again" => {
            "macOS asks once more what Spool may read, so install it when you can answer"
        }
        "other_chip" => {
            "The one you have is made for another chip, so run the install line from spoolsf.com again"
        }
        "gh_required" => {
            "GitHub's command line proves where a release comes from, and it is missing. Get gh from cli.github.com, no sign-in needed"
        }
        "gh_upgrade_required" => {
            "GitHub's command line proves where a release comes from, and this one is too old. Update gh to 2.88.1 or newer"
        }
        "python_required" => {
            "That needs Python 3.9 or newer, and there is none. On a Mac, xcode-select --install brings it"
        }
        "installer_unavailable" => {
            "Its installer did not run. It needs Python 3.9 or newer and some room on the disk"
        }
        "unsupported_platform" => "There is no release for this system",
        "not_yours" => {
            "What it keeps in ~/.local/share/spool belongs to somebody else, as after one sudo spool. sudo chown -R $USER ~/.local/share/spool gives it back"
        }
        "unsafe_directory" => {
            // ~/.local, then share, spool and updates in it.
            let way = folder().map(|base| base.ancestors().take(4).map(PathBuf::from).collect());
            let way: Vec<_> = way.unwrap_or_default();
            let link = linked(way.into_iter().rev());
            let link = link.unwrap_or_else(|| "A folder that it needs, such as ~/.local/share,".into());
            return format!("{link} is a link, and Spool updates itself only through folders. {INSTEAD}");
        }
        "unsafe_settings" => {
            let settings = home().map(|home| vec![home.clone(), home.join("factories")]);
            let link = linked(settings.unwrap_or_default());
            let link = link.unwrap_or_else(|| "The folder with its settings".into());
            return format!("{link} is a link, so Spool cannot see whether agents work. {INSTEAD}");
        }
        "factory_closed" => {
            let mut all = factories::registered().into_iter().map(|one| one.state());
            let folder = all.find(|state| closed(state));
            let folder = folder.map(|folder| folder.display().to_string());
            let it = folder.as_deref().unwrap_or("The folder of a factory");
            let give = folder.as_deref().map_or("FOLDER".into(), crate::service::quote);
            return format!(
                "{it} cannot be opened, so Spool cannot see whether agents work there. If it belongs to somebody else, sudo chown -R $USER {give} gives it back"
            );
        }
        "factory_registry_unreadable" => {
            "The list of factories cannot be read, so nobody knows whether agents work"
        }
        "unsafe_file" => {
            "A file that it needs is a link, or somebody else may change it. For a build of your own, run chmod go-w on it first"
        }
        "disk_full" => "The disk has too little room",
        "network_error" => "GitHub cannot be reached",
        "download_incomplete" => "The line broke off before the whole file was there",
        "asset_missing" | "digest_missing" => "The release lacks a file for this system",
        "not_stable" => "That release was withdrawn or is not public yet",
        "invalid_metadata" | "unexpected_repository" | "unexpected_redirect" => {
            "GitHub gave an answer that Spool does not understand"
        }
        "rate_limited" => "GitHub asks to wait",
        "update_busy" => "Another update is at work",
        "interrupted" => "The last try broke off",
        "tag_mismatch" => "Another version is the newest by now",
        "destination_busy" => "Another program holds the file",
        "desktop_running" => "The app is open. Quit it first",
        "destination_changed" => "Somebody replaced or changed the one that is there",
        "executable_check_failed" | "version_mismatch" => "It does not start here",
        "invalid_executable" | "invalid_app" | "invalid_deb" | "download_limit" => {
            "The file is not a Spool for this system"
        }
        "invalid_os_signature" | "signature_check_failed" => {
            "The system does not accept its signature"
        }
        "processes_unknown" => "The system does not say which programs run",
        "invalid_state" | "other_computer" => {
            "What Spool noted about this program does not fit this computer"
        }
        "recovery_conflict" => {
            "An update broke off, and somebody replaced the program since. Nothing was changed"
        }
        "recovery_required" => "An update broke off. Run spool upkeep self recover first",
        "missing_local_cache" => "The copy to go back to is gone",
        "no_previous" => "There is no earlier version to go back to",
        "not_staged" | "state_changed" => {
            "That version is not ready. Run spool upkeep self stage first"
        }
        "update_staged" => "A release that is as new is ready already",
        "version_not_newer" => "It is not newer than the one that is there",
        "already_managed" => "Spool keeps one there already",
        "not_adopted" => "The one that is there is not a build of your own",
        "identity_mismatch" | "missing_executable_identity" | "use_running_spool" => {
            "Spool cannot tell that this is the program you run"
        }
        "tag_required" | "invalid_version" => "Name the version, such as --tag v1.2.3",
        "source_mode_mismatch" => "Use --source for an app that was built from source, and only then",
        "invalid_arguments" => "These options do not go together",
        "invalid_source"
        | "dependency_digest_mismatch"
        | "unsafe_dependency_cache"
        | "unsupported_lockfile"
        | "source_build_failed"
        | "source_build_timeout" => {
            "The app could not be built from its source. Build it from a checkout once before"
        }
        "package" => "The system asks for your password",
        "off" => "Updates are turned off",
        "not_sent" => "The other computer did not send it",
        "invalid_or_unavailable" => "Something happened that it does not know",
        "not_writable" => "Its folder belongs to somebody else",
        "os_not_approved" => "Apple has not approved the new app, as it has the one that is there",
        "swap_failed" => "The new one could not take its place",
        "setup_failed" => "The setup program did not finish",
        "attestation_failed" | "subject_mismatch" | "digest_mismatch" => {
            "The download does not carry the proof of Spool's own release"
        }
        "proof_unreachable" => {
            "Its proof cannot be checked, because tuf-repo-cdn.sigstore.dev or tuf-repo.github.com cannot be reached"
        }
        "unreachable" => "It does not answer",
        "agent_works" => "An agent works there",
        "local_first" => "This computer comes first",
        other => return format!("The installer stopped with {other}"),
    }
    .into()
}

pub(super) fn first_upper(text: &str) -> String {
    let mut letters = text.chars();
    let first = letters.next().map(|c| c.to_uppercase().collect::<String>());
    first.unwrap_or_default() + letters.as_str()
}

pub(super) fn named(kind: &str) -> &'static str {
    if kind == "desktop" {
        "app"
    } else {
        "command line"
    }
}

/// What one place says about itself, or nothing if all is well.
pub(super) fn told(place: &Place) -> Option<String> {
    let name = named(&place.kind);
    let to = place.to.as_deref().unwrap_or("a new version");
    let reason = place.reason.as_deref();
    let because = |reason: Option<&str>| reason.map_or(String::new(), |r| format!(". {}", why(r)));
    Some(match place.state.as_str() {
        "ready" => format!("{to} is ready for the {name}{}", because(reason)),
        "waiting" if place.to.is_some() => {
            format!("The {name} waits for {to}{}", because(reason))
        }
        "failed" => format!(
            "{to} could not be installed as the {name}. {} stays until the next version{}",
            place.version,
            because(reason)
        ),
        "held" if reason == Some("did_not_open") => {
            format!(
                "{to} did not open. {} is back until the next version",
                place.version
            )
        }
        "held" => format!("You went back from {to}. The {name} waits for the next version"),
        "manual" => match (&place.package, reason) {
            (Some(package), _) => {
                format!(
                    "The app needs your password for {to}. Install it with: sudo apt install {}",
                    crate::service::quote(package)
                )
            }
            (_, reason) => format!("The {name} needs you for {to}{}", because(reason)),
        },
        "own" => format!("The {name} is a build of your own. Nothing replaces it"),
        _ => return None,
    })
}

/// The version for which macOS will ask what it may read. Until somebody
/// answers, a new app only hangs, so it comes while a person is here.
pub fn asks() -> Option<String> {
    let base = folder().filter(|base| !base.join("off").exists())?;
    let mut places = Record::load(&base).places.into_values();
    places.find(Place::asks)?.to
}

/// The page Updates and `spool upkeep status` begin with this.
pub(super) fn report(pool: Option<(&Pool, &Path)>) -> Value {
    let base = folder();
    let on = base.as_ref().map(|base| !base.join("off").exists());
    let mut record = base.as_deref().map(Record::load).unwrap_or_default();
    record.settle();
    // This can change at any moment, so the record does not say it.
    let works = record.waits()
        && factories::registered()
            .iter()
            .any(|one| super::works(&one.state()));
    for place in record.places.values_mut() {
        if works && place.reason.as_deref() == Some("in_use") {
            place.reason = Some("at_work".into());
        }
    }
    let mut computers = vec![computer("local", &record.places, on)];
    if let Some((pool, state)) = pool {
        computers.extend(hosts::rows(pool, state));
        computers.extend(team::computers(pool, state).iter().filter_map(said));
        computers[1..].sort_by_key(|one| one["state"] == "current");
    }
    let answer = answer(on, &record, &computers);
    let here = record.here().filter(|_| on == Some(true));
    let ready = here.filter(|p| p.state == "ready");
    let agreed = ready.is_some_and(|p| p.agreed);
    let ready = ready.and_then(|p| p.to.clone());
    json!({"answer":answer,"on":on,"version":VERSION,"latest":record.latest,"notes":record.notes,
        "checked_at":record.checked_at,"next_at":record.next_at,"updated":record.updated,
        "works":works,"ready":ready,
        "agreed":agreed,"asks":asks().is_some(),
        "failed":here.filter(|p| p.state == "failed" || p.reason.as_deref() == Some("did_not_open")).and_then(told),
        "registered":record.places.values().any(|p| p.state == "own"),
        "computers":computers})
}

/// A computer in the cloud keeps itself current, and may say what it has.
fn said(row: &Value) -> Option<Value> {
    let (version, agent) = (row["spool"].as_str()?, row["agent"].as_str()?);
    let at = row["observed_at"].as_u64()?;
    Some(
        json!({"id":format!("{agent} · hosted"),"at":at,"state":"current","waits":null,
        "has":format!("Spool {version}, as it said {} ago", ago(at))}),
    )
}

fn ago(at: u64) -> String {
    countdown(now().saturating_sub(at).max(1))
}

fn computer(id: &str, places: &Map<Place>, on: Option<bool>) -> Value {
    let mut rows: Vec<&Place> = places.values().collect();
    rows.sort_by_key(|place| (place.kind != "desktop", place.version.clone()));
    let mut names: Vec<String> = rows
        .iter()
        .map(|place| format!("{} {}", named(&place.kind), place.version))
        .collect();
    names.dedup();
    if names.is_empty() {
        names.push(format!("Spool {VERSION}"));
    }
    if on != Some(true) {
        rows.clear();
    }
    row(id, &names.join(", "), &rows, None)
}

/// One computer, and what its places say. A build of one's own stays as it is,
/// so nothing waits there.
pub(super) fn row(id: &str, has: &str, places: &[&Place], reason: Option<&str>) -> Value {
    let mut waits: Vec<_> = places.iter().filter_map(|place| told(place)).collect();
    if let Some(reason) = reason {
        waits = vec![why(reason)];
    }
    let still = |place: &&Place| matches!(place.state.as_str(), "current" | "own");
    let state = ["waiting", "current"][usize::from(reason.is_none() && places.iter().all(still))];
    json!({"id":id,"has":first_upper(has),"state":state,
        "waits":(!waits.is_empty()).then(|| waits.join(". "))})
}

/// The first sentence is the head of the page. The rest says why.
fn answer(on: Option<bool>, record: &Record, computers: &[Value]) -> String {
    if on == Some(false) {
        let why = folder().and_then(|base| fs::read_to_string(base.join("off")).ok());
        let why = why.filter(|why| why == VARIABLE);
        let why = why.as_deref().unwrap_or(PERSON);
        return format!("Spool does not update itself. {why}.");
    }
    if on.is_none() {
        return OWN.into();
    }
    // Then what is known about the rest is old, so this is all there is to say.
    match record.reason.as_deref() {
        Some(
            reason @ ("gh_required"
            | "gh_upgrade_required"
            | "python_required"
            | "not_yours"
            | "unsafe_directory"
            | "unsupported_platform"),
        ) => return format!("Spool cannot update itself. {}.", why(reason)),
        Some(reason) => {
            let (why, again) = (why(reason), again(record.next_at));
            return format!("The last look for a new version failed. {why}. {again}");
        }
        None => (),
    }
    let waiting: Vec<&Value> = computers
        .iter()
        .filter(|c| c["state"] != "current")
        .collect();
    if let Some(first) = waiting.first() {
        let who = match first["id"].as_str() {
            Some("local") | None => String::new(),
            Some(id) => format!("{id} waits. "),
        };
        let more = match waiting.len() - 1 {
            0 => String::new(),
            1 => " One more computer waits.".into(),
            n => format!(" {n} more computers wait."),
        };
        let looks = who.is_empty() && record.places.values().any(|p| p.state == "waiting");
        let again = looks.then(|| format!(" {}", again(record.next_at)));
        return format!(
            "{who}{}.{}{more}",
            first["waits"].as_str().unwrap_or("waits"),
            again.unwrap_or_default()
        );
    }
    if record.here().is_some_and(|place| place.state == "own") {
        return OWN.into();
    }
    let this = record.here().map_or(VERSION, |place| &place.version);
    let newer = |latest: &&String| number(latest) > number(this);
    match (record.checked_at, record.latest.as_ref().filter(newer)) {
        (0, _) => {
            format!("Spool {VERSION} updates itself. It has not looked for a new version yet.")
        }
        // No pass has seen this program, or it would say what it waits for.
        (_, Some(latest)) => {
            format!("Spool {latest} is out, and this is {this}. Run spool upkeep self update.")
        }
        (at, None) => format!("Everything is current. Checked {} ago.", ago(at)),
    }
}

/// It looks beside a command or while the app is open, so this is the earliest moment.
fn again(at: u64) -> String {
    match at.saturating_sub(now()) {
        0 => "It looks again soon.".into(),
        left => format!("It looks again in {}.", countdown(left)),
    }
}

/// The same for a terminal, before what else `upkeep status` knows.
pub(crate) fn text(result: &Value) -> String {
    let spool = &result["spool"];
    let answer = spool["answer"].as_str().unwrap_or_default();
    let mut out = format!("{answer}\n");
    let rows = spool["computers"].as_array().into_iter().flatten();
    let name = |row: &Value| match row["id"].as_str() {
        Some("local") | None => "this computer".to_owned(),
        Some(id) => id.to_owned(),
    };
    let wide = rows.clone().map(|row| name(row).chars().count()).max();
    for row in rows {
        let text = |key: &str| row[key].as_str().unwrap_or_default().to_owned();
        out += &format!("\n{:1$}  {2}", name(row), wide.unwrap_or(0), text("has"));
        // The answer has said it for the first one that waits.
        if row["waits"].is_string() && !answer.contains(&text("waits")) {
            out += &format!(". {}", text("waits"));
        }
    }
    let out = crate::show::wrap(&out);
    let mut rest = result.clone();
    let more = rest.as_object_mut().is_some_and(|rest| {
        rest.remove("spool");
        // The answer has said why.
        let told = rest.get("reason").and_then(Value::as_str);
        if told.is_some_and(|why| answer.contains(why)) {
            rest.remove("status");
            rest.remove("reason");
        }
        rest.len() > 1
    });
    if !more {
        return out.trim_end().into();
    }
    format!("{}\n\n{}", out.trim_end(), crate::show::text(&rest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn a_check_of_spool_starts_wherever_an_update_put_it() {
        let words = |words: &[&str]| words.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>();
        let here = spool().unwrap();
        let (here, name) = (here.to_str().unwrap(), here.file_name().unwrap());
        let folder = std::env::temp_dir().join("a-folder-that-is-gone");
        let gone = folder.join(name).to_str().unwrap().to_owned();
        let replaced = format!("{here}{GONE}");
        assert!(ours(here) && ours(&replaced) && !ours(&gone));
        // A Mac also reaches `/tmp` as `/private/tmp`, and `/var` as `/private/var`.
        #[cfg(unix)]
        {
            let dir = tempfile::tempdir().unwrap();
            let link = dir.path().join("bin");
            std::os::unix::fs::symlink(std::path::Path::new(here).parent().unwrap(), &link)
                .unwrap();
            let through = link.join(name);
            assert!(
                ours(through.to_str().unwrap()),
                "{} is this program",
                through.display()
            );
        }
        // A relative name is looked up from the folder of the command that
        // starts it, which is not always this process's folder.
        let cwd = std::env::current_dir().unwrap();
        if let Ok(relative) = std::path::Path::new(here).strip_prefix(&cwd)
            && relative.components().count() > 1
        {
            assert!(
                !ours(relative.to_str().unwrap()),
                "{} is a relative name",
                relative.display()
            );
        }
        for old in [&gone, &replaced] {
            for rest in [&["check-lead"][..], &["prove", "--original", "a"]] {
                let new = renewed(&words(&[&[old.as_str()], rest].concat())).into_owned();
                assert_eq!(new, words(&[&[here], rest].concat()));
            }
        }
        // A check of the project is none of ours, whatever is missing.
        for other in [
            words(&[&gone, "check"]),
            words(&["/gone/tests", "prove"]),
            words(&["spool", "prove"]),
            words(&[]),
        ] {
            assert_eq!(*renewed(&other), other);
        }
    }

    #[test]
    fn every_reason_of_the_installer_has_words() {
        // Each word that install.py stops with or writes down.
        const REASONS: &str = r#"
import ast, sys

def words(node):
    if isinstance(node, ast.IfExp):
        return words(node.body) + words(node.orelse)
    return [node.value] if isinstance(node, ast.Constant) and isinstance(node.value, str) else []

for node in ast.walk(ast.parse(sys.stdin.buffer.read())):
    said = []
    if isinstance(node, ast.Call):
        at = {"Stop": 0, "SourceError": 0, "require": 1, "execute": 1}.get(getattr(node.func, "id", None), 9)
        said = node.args[at:at + 1] + [word.value for word in node.keywords if word.arg == "reason"]
    elif isinstance(node, ast.Dict):
        said = [v for k, v in zip(node.keys, node.values) if isinstance(k, ast.Constant) and k.value == "reason"]
    elif isinstance(node, ast.Assign) and getattr(node.targets[0], "id", None) == "reason":
        said = [node.value]
    elif isinstance(node, ast.FunctionDef) and node.name in ("because", "denied"):
        said = [part.value for part in ast.walk(node) if isinstance(part, ast.Return)]
    for word in sum(map(words, said), []):
        print(word)
"#;
        let mut python = Command::new(transport::PYTHON)
            .args(["-I", "-S", "-c", REASONS])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut source = python.stdin.take().unwrap();
        source
            .write_all(super::super::self_update::INSTALL.as_bytes())
            .unwrap();
        drop(source);
        let out = python.wait_with_output().unwrap();
        assert!(out.status.success());
        let reasons = String::from_utf8(out.stdout).unwrap();
        let bare: Vec<_> = reasons
            .lines()
            .filter(|reason| why(reason) == why("") + reason)
            .collect();
        assert!(bare.is_empty(), "why() lacks words for {bare:?}");
        assert!(reasons.lines().count() > 50, "{reasons}");
    }
}
