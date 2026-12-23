//! Spool keeps itself at the newest release. `release/install.py` decides what
//! may be replaced, and does it. This starts it when it is due, beside whatever
//! a person asked for, and says in plain words what came of it.
//!
//! An exchange needs a moment in which nobody works. The service makes one
//! between two rounds, and a long shift that somebody typed makes the same.
use super::{
    Policy, hosts,
    self_update::{VERSION, script},
};
use crate::{
    awake::Awake,
    factories, fleet,
    report::countdown,
    spec::{Map, Pool},
    store::{now, save, saved},
    team, transport,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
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
    /// Compared with the release of its version, and the same.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub exact: bool,
}

impl Record {
    fn load(base: &Path) -> Self {
        // It only times and reports. Another version may have written it.
        fs::read(base.join("auto.json"))
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default()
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
        let program = program().ok()?.canonicalize().ok()?;
        self.places.iter().find_map(|(path, place)| {
            let path = Path::new(path).canonicalize().ok()?;
            let beside = place.kind == "desktop" && program.parent() == path.parent();
            (program.starts_with(&path) || beside).then_some(place)
        })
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
    let begin = || -> Result<()> {
        let Some(base) = folder() else { return Ok(()) };
        // Without PATH, as from another program, a pass finds none of its tools.
        // The app looks by itself, and for a factory only if its user allowed that.
        let elsewhere = env::var_os("PATH").is_none() || env::var_os("SPOOL_APP").is_some();
        if elsewhere || base.join("off").exists() {
            return Ok(());
        }
        if forbidden() {
            return never(&base, VARIABLE);
        }
        if !base.join("auto.json").exists() {
            // Whoever just installed it has the newest one, and may only try it out.
            return note(&base, json!({"next_at":now() + 3600}));
        }
        // Only a factory that somebody works with has other computers to look after.
        let pool = pool.canonicalize().ok();
        let pool = pool.filter(|pool| pool.with_file_name(".spool").is_dir());
        if Record::load(&base).due() || pool.as_ref().is_some_and(|pool| hosts::due(pool)) {
            start(&base, pool.as_deref())?;
        }
        Ok(())
    };
    // Whatever went wrong, the command itself still works.
    let _ = begin();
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

/// This program, or the newer one that took its place since it started.
pub fn program() -> Result<PathBuf> {
    #[cfg(windows)]
    if let Some(original) = env::var_os(ORIGINAL) {
        return Ok(original.into());
    }
    let this = env::current_exe()?;
    // Linux says so when the file of a running program was replaced.
    let path = this.to_str().and_then(|p| p.strip_suffix(" (deleted)"));
    Ok(path.map(Into::into).unwrap_or(this))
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
/// nobody works. A shift can last for days, so it also looks for new versions.
pub fn pause(pool: &Path, began: Instant) -> bool {
    if cfg!(windows) || began.elapsed().as_secs() < patience(ROUND) {
        return false;
    }
    begin(pool);
    folder().is_some_and(|base| !base.join("off").exists() && Record::load(&base).waits())
}

/// The shift is at rest and has let go of everything. After the update it goes
/// on as the program that is there then. `rest` says how long.
pub fn go_on(pool: &Path, rest: &[String]) -> Result<Value> {
    let program = program()?;
    if let Ok((pool, state)) = super::open(pool) {
        pass("pause", Some((&pool, &state)));
    }
    let mut next = Command::new(&program);
    next.args(env::args_os().skip(1)).args(rest);
    #[cfg(unix)]
    let error = std::os::unix::process::CommandExt::exec(&mut crate::own_umask(next));
    #[cfg(windows)]
    let error = match next.status() {
        Ok(_) => return Ok(Value::Null),
        Err(error) => error,
    };
    Err(error).with_context(|| format!("cannot go on with {}", program.display()))
}

/// Turn it off for good, or on again.
pub(super) fn turn(on: bool) -> Result<Value> {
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
        never(&base, "you turned that off")?;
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
        let _ = note(
            &base,
            json!({"reason":done["reason"],"next_at":now() + 900}),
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
}

/// The app is about to end. Exchange it and, if asked, open it again, whichever
/// version is there then.
pub(super) fn finish(app: &Finish, known: Option<(&Pool, &Path)>) -> Result<Value> {
    apart("finish");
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
        // This stops if the app still runs and only takes its time.
        let program = program()?;
        let back = ["rollback", "--kind", "desktop", "--running-cli"];
        let back = script(
            &[&back[..], &[utf8(&program)?, "--failed"]].concat(),
            420_000,
        )?;
        if back["status"] == "rolled_back" {
            reopen(app)?;
        }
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

/// What a person can do about it, or what it waits for.
pub(super) fn why(reason: &str) -> String {
    match reason {
        "in_use" => "it starts once nobody uses the old one",
        "at_work" => "it starts once the agents make a pause",
        "with_app" => "it comes together with the app",
        "gh_required" => {
            "GitHub's command line proves where a release comes from, and it is missing. Get gh from cli.github.com, no sign-in needed"
        }
        "gh_upgrade_required" => {
            "GitHub's command line proves where a release comes from, and this one is too old. Update gh to 2.88.1 or newer"
        }
        "python_required" => {
            "that needs Python 3.9 or newer, and there is none. On a Mac, xcode-select --install brings it"
        }
        "installer_unavailable" => {
            "its installer did not run. It needs Python 3.9 or newer and some room on the disk"
        }
        "unsupported_platform" => "there is no release for this system",
        "disk_full" => "the disk has too little room",
        "network_error" => "GitHub cannot be reached",
        "rate_limited" => "GitHub asks to wait",
        "update_busy" => "another update is at work",
        "interrupted" => "the last try broke off",
        "destination_busy" => "another program holds the file",
        "not_writable" => "its folder belongs to somebody else",
        "package" => "installing it needs your password",
        "os_not_approved" => "Apple has not approved the new app, as it has the one that is there",
        "swap_failed" => "the new one could not take its place",
        "setup_failed" => "the setup program did not finish",
        "attestation_failed" | "subject_mismatch" | "digest_mismatch" => {
            "the download does not carry the proof of Spool's own release"
        }
        "unreachable" => "it does not answer",
        "agent_works" => "an agent works there",
        "local_first" => "this computer comes first",
        other => return format!("the installer stopped with {other}"),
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
    let because = |reason: Option<&str>| reason.map_or(String::new(), |r| format!(": {}", why(r)));
    Some(match place.state.as_str() {
        "ready" => format!("{to} is ready for the {name}{}", because(reason)),
        "waiting" if place.to.is_some() => {
            format!("the {name} waits for {to}{}", because(reason))
        }
        "failed" => format!(
            "{to} did not start as the {name}, so {} stays until the next version{}",
            place.version,
            because(reason)
        ),
        "held" if reason == Some("did_not_open") => {
            format!(
                "{to} did not open, so {} is back until the next version",
                place.version
            )
        }
        "held" => format!("you went back from {to}, so the {name} waits for the next version"),
        "manual" => match (&place.package, reason) {
            (Some(package), _) => {
                format!("{to} is checked. Install it with: sudo apt install {package}")
            }
            (_, reason) => format!("the {name} needs you for {to}{}", because(reason)),
        },
        "own" => format!("the {name} is a build of your own, so nothing replaces it"),
        _ => return None,
    })
}

/// The page Updates and `spool upkeep status` begin with this.
pub(super) fn report(pool: Option<(&Pool, &Path)>) -> Value {
    let base = folder();
    let on = base.as_ref().map(|base| !base.join("off").exists());
    let record = base.as_deref().map(Record::load).unwrap_or_default();
    let mut computers = vec![computer("local", &record.places, on)];
    if let Some((pool, state)) = pool {
        computers.extend(hosts::rows(pool, state));
        computers.extend(team::computers(pool, state).iter().filter_map(said));
    }
    let answer = answer(on, &record, &computers);
    let here = record.here().filter(|_| on == Some(true));
    let ready = here.filter(|p| p.state == "ready");
    let ready = ready.and_then(|p| p.to.clone());
    // This can change at any moment, so the record does not say it.
    let works = || {
        factories::known(None)
            .iter()
            .any(|one| super::works(&one.state()))
    };
    json!({"answer":answer,"on":on,"version":VERSION,"latest":record.latest,"notes":record.notes,
        "checked_at":record.checked_at,"next_at":record.next_at,"updated":record.updated,
        "works":ready.is_some() && works(),"ready":ready,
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
    let waits: Vec<_> = rows.iter().filter_map(|place| told(place)).collect();
    let state = if on != Some(true) || waits.is_empty() {
        "current"
    } else {
        "waiting"
    };
    json!({"id":id,"has":first_upper(&names.join(", ")),"state":state,
        "waits":(state == "waiting").then(|| first_upper(&waits.join(". ")))})
}

fn answer(on: Option<bool>, record: &Record, computers: &[Value]) -> String {
    let own = record.here().is_some_and(|place| place.state == "own");
    match on {
        None => return "This is a build of your own. It does not update itself.".into(),
        Some(false) => {
            let why = folder().and_then(|base| fs::read_to_string(base.join("off")).ok());
            let why = why.filter(|why| why == VARIABLE);
            let why = why.as_deref().unwrap_or("you turned that off");
            return format!("Spool does not update itself, because {why}.");
        }
        _ => (),
    }
    // Then what is known about the rest is old, so this is all there is to say.
    match record.reason.as_deref() {
        Some(
            reason @ ("gh_required"
            | "gh_upgrade_required"
            | "python_required"
            | "unsupported_platform"),
        ) => return format!("Spool cannot update itself: {}.", why(reason)),
        Some(reason) => {
            let why = why(reason);
            return format!("The last look for a new version stopped: {why}. It tries again soon.");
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
            Some(id) => format!("{id}: "),
        };
        let more = match waiting.len() - 1 {
            0 => String::new(),
            1 => " One more computer waits.".into(),
            n => format!(" {n} more computers wait."),
        };
        return format!("{who}{}.{more}", first["waits"].as_str().unwrap_or("waits"));
    }
    if own {
        return "This is a build of your own. It does not update itself.".into();
    }
    match record.checked_at {
        0 => format!("Spool {VERSION} updates itself. It has not looked for a new version yet."),
        at => format!("Everything is current. Checked {} ago.", ago(at)),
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
        rest.len() > 1
    });
    if !more {
        return out.trim_end().into();
    }
    format!("{}\n\n{}", out.trim_end(), crate::show::text(&rest))
}
