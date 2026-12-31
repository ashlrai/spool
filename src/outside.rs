//! What a person works on outside Spool: the sessions of coding agents on this computer
//! that they started themselves and that are at work or were in the last hour. Only times,
//! names and counts leave this file, never a word of a chat. A transcript can have
//! hundreds of megabytes, so of each only the start and the end are read, and nothing is
//! ever written to one.
mod brief;

use crate::{
    hands, io_counts, show,
    spec::hash,
    store::{home, now, save, saved},
    teammates::seconds,
    transport,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    collections::BTreeSet,
    env,
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

const HOUR: u64 = 3600;
/// A helper that wrote nothing for so long has stopped, whatever it wrote last. A build
/// or a test that it waits for can take minutes.
const QUIET: u64 = 15 * 60;
/// A session without a state of its own is at work if it wrote something this lately.
const LATELY: u64 = 120;
const HEAD: u64 = 16 * 1024;
const TAIL: u64 = 64 * 1024;
/// How far back the last message of a person is looked for. An agent can read a lot after it.
const BACK: u64 = 8 * 1024 * 1024;
/// What a tool notes about one session. Larger ones are not such a file.
const NOTE: u64 = 1024 * 1024;
/// Codex keeps its sessions by the day they began. An older one that goes on is rare.
const DAYS: usize = 60;
const OFF: &str = "outside.json";
const CLOUD_LIVE_FOR: u64 = 120;
const CLOUD_LIMIT: u64 = 16 * 1024;
const CLOUD_DIR: &str = "outside-cloud";
const CLOUD_PROVIDERS: [&str; 2] = ["devin", "codex"];

#[derive(clap::Args)]
pub struct Options {
    /// Stop looking, for every factory of yours. Nothing is read until you turn it on again.
    #[arg(long, conflicts_with = "on")]
    off: bool,
    /// Look again.
    #[arg(long)]
    on: bool,
    /// Let the tool sum up the session with this ID, for whoever goes on with it. That
    /// takes some of its plan. The session itself stays as it is.
    #[arg(long, value_name = "ID", conflicts_with_all = ["on", "off"])]
    brief: Option<String>,
    /// Report the externally started cloud sessions seen by the owner, as JSON on stdin.
    /// This is a display-only assertion that expires after two minutes.
    #[arg(long, value_parser = ["devin", "codex"], conflicts_with_all = ["on", "off", "brief"])]
    report_cloud: Option<String>,
}

#[derive(Serialize, Default, Debug)]
struct Session {
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    tool: &'static str,
    /// Its picture in the catalog of the app. The account it draws from has the same.
    mark: &'static str,
    /// Where the person types: desktop, terminal or editor.
    #[serde(skip_serializing_if = "Option::is_none")]
    app: Option<&'static str>,
    #[serde(flatten)]
    place: Place,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    since: u64,
    /// Its last sign of life.
    seen: u64,
    /// When the person last typed something there, if that is known.
    #[serde(skip_serializing_if = "Option::is_none")]
    asked: Option<u64>,
    /// How many helpers of its own work now.
    agents: usize,
    working: bool,
    /// The one session where the person typed last.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    steered: bool,
}

/// A complete, short-lived observation for one provider, not a job or a provider receipt.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CloudReport {
    observed_at: u64,
    sessions: Vec<CloudSession>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CloudSession {
    /// The lowercase hex digest of the stable external session identity, not its URL or title.
    id: String,
    working: bool,
}

/// Bind the observation to its provider and this owner's canonical settings folder.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CloudReceipt {
    provider: String,
    owner_scope: String,
    report: CloudReport,
}

impl CloudReport {
    fn valid(&self, at: u64) -> bool {
        let mut ids = BTreeSet::new();
        self.observed_at > 0
            && self.observed_at <= at
            && at - self.observed_at < CLOUD_LIVE_FOR
            && self.sessions.len() <= 64
            && self.sessions.iter().all(|s| {
                s.id.len() == 64
                    && s.id
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                    && ids.insert(&s.id)
            })
    }

    fn rows(&self, provider: &str, at: u64) -> Vec<Value> {
        if !self.valid(at) {
            return vec![];
        }
        let tool = match provider {
            "devin" => "Devin",
            "codex" => "Codex",
            _ => return vec![],
        };
        self.sessions
            .iter()
            .map(|s| {
                json!({
                    "id":format!("{provider}:{}",s.id),"tool":tool,"mark":provider,
                    "source":"owner_local","observed_at":self.observed_at,
                    "until":self.observed_at.saturating_add(CLOUD_LIVE_FOR),"working":s.working
                })
            })
            .collect()
    }
}

fn cloud_path(root: &Path, provider: &str) -> PathBuf {
    root.join(CLOUD_DIR).join(format!("{provider}.json"))
}

fn read_cloud(root: &Path, provider: &str) -> Option<CloudReport> {
    let path = cloud_path(root, provider);
    // Do not read links, directories, special files or arbitrary report sizes.
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > CLOUD_LIMIT {
        return None;
    }
    let mut file = File::options();
    file.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        file.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = file.open(&path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut raw = Vec::new();
    file.take(CLOUD_LIMIT + 1).read_to_end(&mut raw).ok()?;
    if raw.len() as u64 > CLOUD_LIMIT {
        return None;
    }
    let receipt: CloudReceipt = serde_json::from_slice(&raw).ok()?;
    let scope = hash(&root.canonicalize().ok()?).ok()?;
    (receipt.provider == provider && receipt.owner_scope == scope).then_some(receipt.report)
}

fn cloud_rows(root: &Path, at: u64) -> Vec<Value> {
    // Ordinary empty reads neither create settings nor a lock. A report writer
    // creates the lock before it creates the receipt directory.
    if last_on(root).is_none()
        || !fs::symlink_metadata(root.join(CLOUD_DIR)).is_ok_and(|m| m.is_dir())
        || !fs::symlink_metadata(root.join("outside-switch.lock")).is_ok_and(|m| m.is_file())
    {
        return vec![];
    }
    let Ok(_guard) = observation_lock(root) else {
        return vec![];
    };
    // A change to --off or a new enable between the first check and the lock wins.
    let Some(after) = last_on(root) else {
        return vec![];
    };
    CLOUD_PROVIDERS
        .iter()
        .flat_map(|provider| {
            read_cloud(root, provider)
                .filter(|report| report.observed_at > after)
                .map(|report| report.rows(provider, at))
                .unwrap_or_default()
        })
        .collect()
}

fn observation_lock(root: &Path) -> Result<File> {
    let path = root.join("outside-switch.lock");
    ensure!(
        fs::symlink_metadata(&path).map_or_else(
            |e| e.kind() == std::io::ErrorKind::NotFound,
            |m| m.is_file()
        ),
        "outside observation lock must be a regular file"
    );
    crate::store::lock(&path)
}

/// The last explicit enable time. Older settings had only {"off":false}.
fn report_after(switch: &Path) -> Option<u64> {
    match fs::symlink_metadata(switch) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(0),
        Ok(meta) if meta.is_file() && meta.len() <= NOTE => {
            let setting = note(switch);
            if setting["off"] != false {
                return None;
            }
            match setting.get("enabled_at") {
                None => Some(0),
                Some(at) => at.as_u64().filter(|at| *at > 0),
            }
        }
        _ => None,
    }
}

/// Where somebody can have turned it off. An older Spool did that where XDG_CONFIG_HOME says,
/// and neither the app nor the service gets that from a terminal.
fn switches(root: &Path) -> Vec<PathBuf> {
    // The tests in here have no home of their own.
    let older = (!cfg!(test)).then(|| home().ok()).flatten();
    let older = older.filter(|older| older != root);
    let all = std::iter::once(root.to_owned()).chain(older);
    all.map(|folder| folder.join(OFF)).collect()
}

/// The same for both places. Nothing means that it is off or cannot be read in one of them.
fn last_on(root: &Path) -> Option<u64> {
    let all = switches(root).into_iter();
    let all: Option<Vec<_>> = all.map(|switch| report_after(&switch)).collect();
    all?.into_iter().max()
}

fn write_cloud(root: &Path, provider: &str, report: &CloudReport, at: u64) -> Result<()> {
    ensure!(
        CLOUD_PROVIDERS.contains(&provider),
        "unknown cloud provider"
    );
    ensure!(report.valid(at), "invalid, old or future cloud observation");
    let dir = root.join(CLOUD_DIR);
    fs::create_dir_all(root)?;
    let _guard = observation_lock(root)?;
    ensure!(
        last_on(root).is_some_and(|after| report.observed_at > after),
        "outside observations are off, their setting cannot be read, or a fresh observation is needed"
    );
    match fs::create_dir(&dir) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e.into()),
    }
    ensure!(
        fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()),
        "cloud observation directory must not be a symlink"
    );
    let path = cloud_path(root, provider);
    ensure!(
        fs::symlink_metadata(&path).map_or_else(
            |e| e.kind() == std::io::ErrorKind::NotFound,
            |m| m.is_file()
        ),
        "cloud observation must be a regular file"
    );
    if let Some(prior) = read_cloud(root, provider).filter(|prior| prior.valid(at)) {
        // A late observation must not resurrect one already stopped by a newer report.
        let only_stops = report
            .sessions
            .iter()
            .filter(|s| s.working)
            .all(|s| prior.sessions.iter().any(|p| p.id == s.id && p.working));
        ensure!(
            prior.observed_at < report.observed_at
                || (prior.observed_at == report.observed_at && only_stops),
            "cloud observation is older than the stored one or would revive it"
        );
    }
    let receipt =
        json!({"provider":provider,"owner_scope":hash(&root.canonicalize()?)?,"report":report});
    save(&path, &receipt)
}

pub fn run(options: &Options) -> Result<Value> {
    let root = hands::shared()?;
    let switches = switches(&root);
    if options.off || options.on {
        fs::create_dir_all(&root)?;
        let _guard = observation_lock(&root)?;
        let setting = if options.off {
            json!({"off":true})
        } else {
            json!({"off":false,"enabled_at":now()})
        };
        save(&switches[0], &setting)?;
        for older in &switches[1..] {
            if options.on && older.try_exists()? {
                save(older, &setting)?;
            }
        }
    }
    if let Some(provider) = &options.report_cloud {
        ensure!(
            env::var_os(crate::inbox::WORKER).is_none(),
            "only the owner-local command can report cloud activity"
        );
        ensure!(
            last_on(&root).is_some(),
            "outside observations are off or their setting cannot be read"
        );
        let mut raw = Vec::new();
        std::io::stdin()
            .lock()
            .take(CLOUD_LIMIT + 1)
            .read_to_end(&mut raw)?;
        ensure!(
            raw.len() as u64 <= CLOUD_LIMIT,
            "cloud observation is too large"
        );
        let report: CloudReport = serde_json::from_slice(&raw)?;
        let at = now();
        write_cloud(&root, provider, &report, at)?;
        return Ok(json!({"version":1,"as_of":at,"reported_cloud":report.rows(provider,at)}));
    }
    let at = now();
    let on = switches.iter().all(|switch| note(switch)["off"] != true);
    let sessions = if on { look(at) } else { vec![] };
    if let Some(id) = &options.brief {
        ensure!(
            on,
            "Spool does not look at your own sessions. `spool outside --on` turns that on again"
        );
        return brief::run(brief::find(&sessions, id)?);
    }
    let reported_cloud = if on { cloud_rows(&root, at) } else { vec![] };
    let mut seen =
        json!({"version":1,"as_of":at,"on":on,"sessions":sessions,"reported_cloud":reported_cloud});
    if !on {
        seen["summary"] = json!("Spool does not look. `spool outside --on` turns it on again.");
    } else if sessions.is_empty() {
        seen["summary"] = json!(
            "No local sessions were found in the last hour. Cloud observations are separate."
        );
    }
    Ok(seen)
}

fn look(at: u64) -> Vec<Session> {
    let var = |name| env::var_os(name).map(PathBuf::from);
    let Some(home) = var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }) else {
        return vec![];
    };
    let place = |name, usual| var(name).unwrap_or_else(|| home.join(usual));
    let app = if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else {
        place(
            if cfg!(windows) {
                "APPDATA"
            } else {
                "XDG_CONFIG_HOME"
            },
            ".config",
        )
    };
    let look = Look {
        at,
        home: &home,
        workbenches: serde_json::from_str(WORKBENCHES).unwrap_or_default(),
    };
    let mut all = look.claude(
        &place("CLAUDE_CONFIG_DIR", ".claude"),
        &app.join("Claude/claude-code-sessions"),
    );
    all.extend(look.codex(&place("CODEX_HOME", ".codex")));
    all.extend(look.grok(&place("GROK_HOME", ".grok")));
    all.extend(look.antigravity(&home.join(".gemini/antigravity-cli")));
    all.extend(look.devin());
    all.retain(|s| s.agents > 0 || look.fresh(s.seen, HOUR));
    all.sort_by_key(|s| Reverse(s.seen));
    if let Some(steered) = all.iter_mut().max_by_key(|s| s.asked)
        && steered.asked.is_some()
    {
        steered.steered = true;
    }
    all
}

#[derive(Serialize, Default, Debug)]
struct Place {
    /// The name of the project folder, without the way to it.
    folder: String,
    /// The app that gave the agent a copy of the project, such as Conductor.
    #[serde(skip_serializing_if = "Option::is_none")]
    workbench: Option<String>,
}

/// Apps that run the agents of others, each in a copy of the project below one folder.
const WORKBENCHES: &str = include_str!("../adapters/workbenches.json");
/// Devin keeps every session in one SQLite store. Python's sqlite3 reads it; no new crate.
const DEVIN: &str = include_str!("../adapters/outside_devin.py");

struct Look<'a> {
    at: u64,
    home: &'a Path,
    workbenches: Value,
}

impl Look<'_> {
    fn fresh(&self, time: u64, within: u64) -> bool {
        time.saturating_add(within) >= self.at
    }

    fn place(&self, cwd: &str) -> Place {
        let path = Path::new(cwd);
        // Such an app names the copy itself, often after a city. The project is the folder above.
        for row in self.workbenches.as_array().into_iter().flatten() {
            let below = row["folder"]
                .as_str()
                .and_then(|dir| dir.strip_prefix("~/"));
            let inside = below.and_then(|dir| path.strip_prefix(self.home.join(dir)).ok());
            if let Some(project) = inside.and_then(|rest| rest.components().next()) {
                let project = project.as_os_str().to_string_lossy();
                // One of them adds a code, so that two projects can have the same name.
                let bare = project.rsplit_once('-').filter(|(name, code)| {
                    row["code"].as_u64() == Some(code.len() as u64)
                        && code.bytes().all(|b| b.is_ascii_hexdigit())
                        && !name.is_empty()
                });
                return Place {
                    folder: words(bare.map_or(&project, |(name, _)| name)),
                    workbench: row["name"].as_str().map(str::to_owned),
                };
            }
        }
        let name = path.file_name().filter(|_| path != self.home);
        let folder = name.map_or_else(
            || "Home folder".into(),
            |name| words(&name.to_string_lossy()),
        );
        Place {
            folder,
            workbench: None,
        }
    }

    /// Claude Code notes each session that runs under the number of its process. One
    /// that has ended is found by what was typed in it, or by the note of the desktop app.
    fn claude(&self, root: &Path, app: &Path) -> Vec<Session> {
        let mut all: Vec<(PathBuf, Session)> = vec![];
        let transcript = |cwd: &str, id: &str| {
            let place = cwd.replace(|c: char| !c.is_ascii_alphanumeric(), "-");
            root.join("projects")
                .join(place)
                .join(format!("{id}.jsonl"))
        };
        for path in files(&root.join("sessions"), "json") {
            let n = note(&path);
            let (Some(id), Some(cwd), Some(since)) = (
                name(&n["sessionId"]),
                n["cwd"].as_str(),
                n["startedAt"].as_u64(),
            ) else {
                continue;
            };
            // Without a person at it, a program started it. Spool starts its own that way.
            let from = n["entrypoint"].as_str().unwrap_or("cli");
            let person = n["kind"].as_str().is_none_or(|kind| kind == "interactive");
            if !person || from.starts_with("sdk") || made_by_spool(cwd) || !runs(&n["pid"]) {
                continue;
            }
            let last = ["updatedAt", "promptedAt", "startedAt"].map(|key| n[key].as_u64());
            all.push((
                transcript(cwd, id),
                Session {
                    id: Some(id.into()),
                    app: match from {
                        "cli" => Some("terminal"),
                        "claude-desktop" => Some("desktop"),
                        _ if from.contains("vscode") || from.contains("jetbrains") => {
                            Some("editor")
                        }
                        _ => None,
                    },
                    place: self.place(cwd),
                    title: title(&n["name"]),
                    since: since / 1000,
                    seen: last.into_iter().flatten().max().unwrap_or(since) / 1000,
                    asked: n["promptedAt"].as_u64().map(|time| time / 1000),
                    working: n["status"] == "busy",
                    ..Session::default()
                },
            ));
        }
        let running = all.len();
        for path in folders(app)
            .iter()
            .flat_map(|dir| folders(dir))
            .flat_map(|dir| files(&dir, "json"))
        {
            if !self.fresh(changed(&path), HOUR) {
                continue;
            }
            let n = note(&path);
            let (Some(id), Some(cwd)) = (name(&n["cliSessionId"]), n["cwd"].as_str()) else {
                continue;
            };
            if n["isArchived"] == true || has(&all, id) {
                continue;
            }
            let path = transcript(cwd, id);
            all.push((
                path,
                Session {
                    id: Some(id.into()),
                    app: Some("desktop"),
                    place: self.place(cwd),
                    title: title(&n["title"]),
                    since: n["createdAt"].as_u64().unwrap_or_default() / 1000,
                    ..Session::default()
                },
            ));
        }
        for line in end(&root.join("history.jsonl"), TAIL).iter().rev() {
            let (Some(id), Some(cwd), Some(asked)) = (
                name(&line["sessionId"]),
                line["project"].as_str(),
                line["timestamp"].as_u64().map(|time| time / 1000),
            ) else {
                continue;
            };
            if !self.fresh(asked, HOUR) {
                break;
            }
            if has(&all, id) || made_by_spool(cwd) {
                continue;
            }
            let path = transcript(cwd, id);
            let since = start(&path)
                .iter()
                .find_map(|line| seconds(&line["timestamp"]));
            all.push((
                path,
                Session {
                    id: Some(id.into()),
                    app: Some("terminal"),
                    place: self.place(cwd),
                    since: since.unwrap_or(asked),
                    seen: asked,
                    asked: Some(asked),
                    ..Session::default()
                },
            ));
        }
        let finish = |(n, (path, mut s)): (usize, (PathBuf, Session))| {
            s.tool = "Claude Code";
            s.mark = "claude-code";
            // The desktop app also touches old transcripts when it starts. So of a session
            // that has ended only what happened in it counts.
            let runs = n < running;
            let lines = if runs && s.asked.is_some() {
                vec![]
            } else {
                end(&path, TAIL)
            };
            let last = if runs {
                Some(changed(&path))
            } else {
                lines
                    .iter()
                    .rev()
                    .find_map(|line| seconds(&line["timestamp"]))
            };
            s.seen = s.seen.max(last.unwrap_or_default());
            s.asked = s.asked.or_else(|| lines.iter().rev().find_map(typed));
            let own = path.with_extension("").join("subagents");
            let flows = folders(&own.join("workflows"));
            s.agents = flows
                .iter()
                .chain([&own])
                .map(|dir| self.helpers(dir))
                .sum();
            s.working |= s.agents > 0;
            s
        };
        all.into_iter().enumerate().map(finish).collect()
    }

    /// Each helper of Claude Code has a transcript of its own. It has ended when the last
    /// thing there is an answer, or what Claude Code notes after one.
    fn helpers(&self, dir: &Path) -> usize {
        let works = |path: &PathBuf| {
            self.fresh(changed(path), QUIET)
                && end(path, HEAD)
                    .last()
                    .is_none_or(|last| match last["type"].as_str() {
                        Some("user") => true,
                        Some("assistant") => last["message"]["stop_reason"] != "end_turn",
                        _ => false,
                    })
        };
        files(dir, "jsonl")
            .iter()
            .filter(|path| works(path))
            .count()
    }

    fn codex(&self, root: &Path) -> Vec<Session> {
        const PERSON: [&str; 2] = ["user_message", "task_started"];
        let newest = |dirs: Vec<PathBuf>| {
            let mut dirs: Vec<_> = dirs.iter().flat_map(|dir| folders(dir)).collect();
            dirs.sort_unstable_by(|a, b| b.cmp(a));
            dirs.truncate(DAYS);
            dirs
        };
        let (mut all, mut helpers) = (vec![], vec![]);
        for path in newest(newest(newest(vec![root.join("sessions")])))
            .iter()
            .flat_map(|day| files(day, "jsonl"))
        {
            let seen = changed(&path);
            if !self.fresh(seen, HOUR) {
                continue;
            }
            let about = codex_start(&path);
            let (Some(id), Some(cwd)) = (name(&about["id"]), about["cwd"].as_str()) else {
                continue;
            };
            let lines = end(&path, TAIL);
            let is = |line: &Value, kinds: &[&str]| {
                let kind = line["payload"]["type"].as_str();
                line["type"] == "event_msg" && kind.is_some_and(|kind| kinds.contains(&kind))
            };
            let event = |kinds: &[&str]| lines.iter().rev().find(|line| is(line, kinds));
            let turn = event(&["task_started", "task_complete", "turn_aborted"]);
            // A turn that began before what was read still goes on.
            let working = self.fresh(seen, QUIET)
                && turn.is_none_or(|line| line["payload"]["type"] == "task_started");
            let from = &about["source"];
            if let Some(helper) = from["subagent"].as_object() {
                if working {
                    let parent = helper.get("thread_spawn").map(|by| &by["parent_thread_id"]);
                    helpers.extend(parent.and_then(name).map(str::to_owned));
                }
                continue;
            }
            let by = about["originator"].as_str().unwrap_or_default();
            let person = matches!(from.as_str(), Some("cli" | "vscode")) && !by.contains("exec");
            if !person || made_by_spool(cwd) {
                continue;
            }
            all.push(Session {
                id: Some(id.into()),
                tool: "Codex",
                mark: "codex",
                app: Some(match from.as_str() {
                    _ if by.contains("Desktop") => "desktop",
                    Some("cli") => "terminal",
                    _ => "editor",
                }),
                place: self.place(cwd),
                since: seconds(&about["timestamp"]).unwrap_or(seen),
                seen,
                // Only a person starts a turn of such a session.
                asked: event(&PERSON)
                    .cloned()
                    .or_else(|| latest(&path, &PERSON, &|line| is(line, &PERSON)))
                    .and_then(|line| seconds(&line["timestamp"])),
                working,
                ..Session::default()
            });
        }
        if all.is_empty() {
            return all;
        }
        let names = end(&root.join("session_index.jsonl"), TAIL);
        for s in &mut all {
            let mine = |id: &Value| id.as_str() == s.id.as_deref();
            let named = names.iter().rev().find(|line| mine(&line["id"]));
            s.title = named.and_then(|line| title(&line["thread_name"]));
            s.agents = helpers
                .iter()
                .filter(|id| Some(*id) == s.id.as_ref())
                .count();
            s.working |= s.agents > 0;
        }
        all
    }

    fn grok(&self, root: &Path) -> Vec<Session> {
        let mut all = vec![];
        for project in folders(&root.join("sessions")) {
            // Its name is the path of the project. Spool leaves hundreds of these.
            let place = project.file_name().unwrap_or_default().to_string_lossy();
            if made_by_spool(
                &place
                    .replace("%2F", "/")
                    .replace("%5C", "\\")
                    .replace("%3A", ":"),
            ) {
                continue;
            }
            let (mut own, mut helpers) = (vec![], 0);
            for dir in folders(&project) {
                let path = dir.join("summary.json");
                let seen = changed(&path).max(changed(&dir.join("events.jsonl")));
                if !self.fresh(seen, HOUR) {
                    continue;
                }
                let n = note(&path);
                match n["session_kind"].as_str() {
                    None | Some("interactive") => own.push((seen, n)),
                    Some("subagent") => helpers += usize::from(self.fresh(seen, LATELY)),
                    // Without a person at it.
                    _ => {}
                }
            }
            if own.is_empty() {
                continue;
            }
            own.sort_by_key(|(seen, _)| Reverse(*seen));
            let typed = end(&project.join("prompt_history.jsonl"), TAIL);
            for (n, (seen, about)) in own.into_iter().enumerate() {
                let (Some(id), Some(cwd)) =
                    (name(&about["info"]["id"]), about["info"]["cwd"].as_str())
                else {
                    continue;
                };
                let mut mine = typed.iter().rev().filter(|line| line["session_id"] == id);
                // Which of them a helper belongs to is not written down.
                let agents = if n == 0 { helpers } else { 0 };
                all.push(Session {
                    id: Some(id.into()),
                    tool: "Grok Build",
                    mark: "grok",
                    app: Some("terminal"),
                    place: self.place(cwd),
                    title: title(&about["generated_title"]),
                    since: seconds(&about["created_at"]).unwrap_or(seen),
                    seen,
                    asked: mine.find_map(|line| seconds(&line["timestamp"])),
                    agents,
                    working: agents > 0 || self.fresh(seen, LATELY),
                    ..Session::default()
                });
            }
        }
        all
    }

    /// Antigravity keeps its chats in databases, those that Spool began too. What a person
    /// typed stands in a list of its own, with the project and the time.
    fn antigravity(&self, root: &Path) -> Vec<Session> {
        let mut all: Vec<(String, Session)> = vec![];
        for line in end(&root.join("history.jsonl"), TAIL).iter().rev() {
            let (Some(cwd), Some(asked)) = (line["workspace"].as_str(), line["timestamp"].as_u64())
            else {
                continue;
            };
            let asked = asked / 1000;
            if made_by_spool(cwd) {
                continue;
            }
            match all.iter_mut().find(|(place, _)| place == cwd) {
                Some((_, s)) if s.since <= asked.saturating_add(HOUR) => s.since = asked,
                Some(_) => {}
                None if self.fresh(asked, HOUR) => all.push((
                    cwd.into(),
                    Session {
                        tool: "Antigravity",
                        mark: "antigravity",
                        app: Some("terminal"),
                        place: self.place(cwd),
                        since: asked,
                        seen: asked,
                        asked: Some(asked),
                        working: self.fresh(asked, LATELY),
                        ..Session::default()
                    },
                )),
                None => {}
            }
        }
        all.into_iter().map(|(_, s)| s).collect()
    }

    /// Devin's command line keeps sessions of the person and of Spool in one database.
    /// A folder that Spool made for a call is left out, as with the other tools.
    fn devin(&self) -> Vec<Session> {
        let Some(mut cmd) = transport::isolated_python(DEVIN) else {
            return vec![];
        };
        for name in ["XDG_DATA_HOME", "APPDATA"] {
            if let Some(value) = env::var_os(name) {
                cmd.env(name, value);
            }
        }
        let Ok(out) = cmd.arg(self.home).output() else {
            return vec![];
        };
        if !out.status.success() {
            return vec![];
        }
        let Ok(rows) = serde_json::from_slice::<Vec<Value>>(&out.stdout) else {
            return vec![];
        };
        let mut all = vec![];
        for row in rows {
            let (Some(id), Some(cwd), Some(seen)) =
                (name(&row["id"]), row["cwd"].as_str(), row["seen"].as_u64())
            else {
                continue;
            };
            // Devin asks whether it may trust a folder, so all calls of Spool are in one that
            // stays empty. A person has a project there.
            let empty = fs::read_dir(cwd).is_ok_and(|mut all| all.next().is_none());
            if empty || made_by_spool(cwd) || !self.fresh(seen, HOUR) {
                continue;
            }
            all.push(Session {
                id: Some(id.into()),
                tool: "Devin",
                mark: "devin",
                app: Some("terminal"),
                place: self.place(cwd),
                title: title(&row["title"]),
                since: row["since"].as_u64().unwrap_or(seen),
                seen,
                working: self.fresh(seen, LATELY),
                ..Session::default()
            });
        }
        all
    }
}

fn has(all: &[(PathBuf, Session)], id: &str) -> bool {
    all.iter().any(|(_, s)| s.id.as_deref() == Some(id))
}

/// The first line of a session of Codex says what it is. The instructions in it can be
/// long, and what matters stands before them.
fn codex_start(path: &Path) -> Value {
    let raw = part(path, HEAD, false);
    let line = raw.split(|b| *b == b'\n').next().unwrap_or_default();
    let mut whole = serde_json::from_slice::<Value>(line).unwrap_or_else(|_| {
        let text = String::from_utf8_lossy(line);
        let before = text
            .split_once(",\"base_instructions\"")
            .map(|(before, _)| before);
        before
            .and_then(|before| serde_json::from_str(&format!("{before}}}}}")).ok())
            .unwrap_or_default()
    });
    whole["payload"].take()
}

/// When a person typed this. Claude Code marks what a program or another agent sent.
fn typed(line: &Value) -> Option<u64> {
    let by = match line["type"].as_str()? {
        "user" => &line["origin"],
        "attachment" => &line["attachment"]["origin"],
        _ => return None,
    };
    (by["kind"] == "human").then(|| seconds(&line["timestamp"]))?
}

/// Spool gives each call a folder of its own for the time it takes.
fn made_by_spool(cwd: &str) -> bool {
    let temp = [
        "/tmp/",
        "/private/tmp/",
        "/var/folders/",
        "/private/var/folders/",
    ];
    let path = Path::new(cwd);
    (temp.iter().any(|dir| cwd.starts_with(dir)) || path.starts_with(env::temp_dir()))
        && path
            .iter()
            .any(|part| part.to_string_lossy().starts_with("spool-"))
}

/// Whether a process with this number runs. After a crash its note stays, and another
/// process can have the number by then. So the last sign of life counts too.
fn runs(pid: &Value) -> bool {
    let Some(pid) = pid
        .as_i64()
        .and_then(|pid| i32::try_from(pid).ok())
        .filter(|pid| *pid > 0)
    else {
        return false;
    };
    #[cfg(unix)]
    {
        // SAFETY: signal 0 only asks whether the process is there.
        let told = unsafe { libc::kill(pid, 0) };
        told == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(not(unix))]
    {
        pid > 0
    }
}

/// An ID that is safe as the name of a file.
fn name(id: &Value) -> Option<&str> {
    let fits = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_');
    id.as_str()
        .filter(|id| !id.is_empty() && id.len() <= 128 && id.bytes().all(fits))
}

fn title(value: &Value) -> Option<String> {
    value.as_str().map(words).filter(|title| !title.is_empty())
}

/// One short line of what somebody named.
fn words(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    show::plain(&line).chars().take(120).collect()
}

fn changed(path: &Path) -> u64 {
    let time = saved(path).and_then(|time| time.duration_since(UNIX_EPOCH).ok());
    time.unwrap_or_default().as_secs()
}

fn entries(dir: &Path) -> impl Iterator<Item = fs::DirEntry> {
    fs::read_dir(dir).into_iter().flatten().flatten()
}

fn folders(dir: &Path) -> Vec<PathBuf> {
    let is = |entry: &fs::DirEntry| entry.file_type().is_ok_and(|kind| kind.is_dir());
    entries(dir).filter(is).map(|entry| entry.path()).collect()
}

fn files(dir: &Path, kind: &str) -> Vec<PathBuf> {
    let paths = entries(dir).map(|entry| entry.path());
    paths
        .filter(|path| path.extension().is_some_and(|end| end == kind))
        .collect()
}

/// The first or the last bytes of a file. One that is not there is empty.
fn part(path: &Path, most: u64, last: bool) -> Vec<u8> {
    let read = || -> std::io::Result<Vec<u8>> {
        let mut file = File::open(path)?;
        if last {
            let size = file.metadata()?.len();
            file.seek(SeekFrom::Start(size.saturating_sub(most)))?;
        }
        let mut raw = vec![];
        file.take(most).read_to_end(&mut raw)?;
        io_counts::read(raw.len());
        Ok(raw)
    };
    read().unwrap_or_default()
}

fn note(path: &Path) -> Value {
    serde_json::from_slice(&part(path, NOTE, false)).unwrap_or_default()
}

fn lines(raw: &[u8]) -> Vec<Value> {
    let lines = raw.split(|b| *b == b'\n');
    lines
        .filter_map(|line| serde_json::from_slice(line).ok())
        .collect()
}

fn start(path: &Path) -> Vec<Value> {
    lines(&part(path, HEAD, false))
}

fn end(path: &Path, most: u64) -> Vec<Value> {
    lines(&part(path, most, true))
}

/// The latest line that fits, for one from before the end of the file. Only lines with one of
/// these words are looked at.
fn latest(path: &Path, words: &[&str], fits: &dyn Fn(&Value) -> bool) -> Option<Value> {
    const STEP: u64 = 512 * 1024;
    let mut file = File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    // What was read last can begin within a line. The step before it has the rest.
    let (mut from, mut cut) = (size, vec![]);
    while from > 0 && size - from < BACK {
        let end = from;
        from = end.saturating_sub(STEP);
        file.seek(SeekFrom::Start(from)).ok()?;
        let mut raw = vec![];
        file.by_ref().take(end - from).read_to_end(&mut raw).ok()?;
        io_counts::read(raw.len());
        raw.append(&mut cut);
        let first = match from {
            0 => 0,
            _ => raw.iter().position(|b| *b == b'\n').unwrap_or(raw.len()),
        };
        cut = raw[..first].to_vec();
        for line in raw[first..].split(|b| *b == b'\n').rev() {
            if str::from_utf8(line).is_ok_and(|line| words.iter().any(|word| line.contains(word)))
                && let Ok(line) = serde_json::from_slice(line)
                && fits(&line)
            {
                return Some(line);
            }
        }
    }
    None
}

#[cfg(test)]
mod cloud_reports {
    use super::*;

    fn report(at: u64, active: bool) -> CloudReport {
        CloudReport {
            observed_at: at,
            sessions: vec![CloudSession {
                id: "a".repeat(64),
                working: active,
            }],
        }
    }

    #[test]
    fn bounded_owner_cloud_observations_are_separate_and_expire() {
        let r = report(1000, true);
        let rows = r.rows("devin", 1119);
        assert_eq!(
            rows,
            vec![json!({"id":format!("devin:{}", "a".repeat(64)),
            "tool":"Devin","mark":"devin","source":"owner_local","observed_at":1000,
            "until":1120,"working":true})]
        );
        assert!(r.rows("devin", 1120).is_empty());
        assert!(r.rows("devin", 999).is_empty());
        assert!(r.rows("../other", 1000).is_empty());
        assert_eq!(report(1000, false).rows("codex", 1000)[0]["working"], false);
        let mut malformed = report(1000, true);
        malformed.sessions.push(CloudSession {
            id: "a".repeat(64),
            working: false,
        });
        assert!(!malformed.valid(1000));
        malformed.sessions.pop();
        malformed.sessions[0].id = "../secret".into();
        assert!(!malformed.valid(1000));
        assert!(serde_json::from_value::<CloudReport>(json!({
            "observed_at":1000,"sessions":[{"id":"a".repeat(64),"working":true,"title":"private"}]
        })).is_err());
        assert!(
            serde_json::from_value::<CloudReport>(json!({
                "observed_at":1000,"sessions":[{"id":"a".repeat(64),"working":"busy"}]
            }))
            .is_err()
        );
    }

    #[test]
    fn cloud_snapshot_replaces_atomically_and_old_work_cannot_return() {
        let root = tempfile::tempdir().unwrap();
        let p = root.path();
        write_cloud(p, "devin", &report(1000, true), 1000).unwrap();
        write_cloud(p, "codex", &report(1000, true), 1000).unwrap();
        assert_eq!(cloud_rows(p, 1000).len(), 2);
        // Same-second stops can be recorded; same-second resurrection cannot.
        write_cloud(p, "devin", &report(1000, false), 1000).unwrap();
        assert!(write_cloud(p, "devin", &report(1000, true), 1000).is_err());
        assert_eq!(cloud_rows(p, 1000)[0]["working"], false);
        let empty = CloudReport {
            observed_at: 1001,
            sessions: vec![],
        };
        write_cloud(p, "devin", &empty, 1001).unwrap();
        assert!(write_cloud(p, "devin", &report(1000, true), 1001).is_err());
        assert_eq!(cloud_rows(p, 1001).len(), 1);
        assert!(cloud_rows(p, 1121).is_empty());
        assert!(write_cloud(p, "devin", &report(1122, true), 1121).is_err());
        assert!(last_on(p).is_some());
        save(&p.join(OFF), &json!({"off":true})).unwrap();
        assert!(last_on(p).is_none());
        fs::write(p.join(OFF), "{").unwrap();
        assert!(last_on(p).is_none());
    }

    #[test]
    fn reads_respect_the_strict_switch_without_creating_settings() {
        let root = tempfile::tempdir().unwrap();
        let p = root.path();
        assert!(cloud_rows(p, 1000).is_empty());
        assert!(fs::read_dir(p).unwrap().next().is_none());
        fs::create_dir(p.join(CLOUD_DIR)).unwrap();
        assert!(cloud_rows(p, 1000).is_empty());
        assert!(!p.join("outside-switch.lock").exists());
        write_cloud(p, "devin", &report(1000, true), 1000).unwrap();
        assert_eq!(cloud_rows(p, 1000).len(), 1);
        let guard = observation_lock(p).unwrap();
        // Unlike the old read, a reader cannot pass a concurrent switch holder.
        assert!(cloud_rows(p, 1000).is_empty());
        save(&p.join(OFF), &json!({"off":true})).unwrap();
        drop(guard);
        assert!(cloud_rows(p, 1000).is_empty());
        fs::write(p.join(OFF), "{").unwrap();
        assert!(cloud_rows(p, 1000).is_empty());
        save(&p.join(OFF), &json!({"off":false})).unwrap();
        assert_eq!(cloud_rows(p, 1000).len(), 1);
    }

    #[test]
    fn reenable_requires_a_new_observation_even_before_the_old_one_expires() {
        let root = tempfile::tempdir().unwrap();
        let p = root.path();
        save(&p.join(OFF), &json!({"off":false})).unwrap();
        write_cloud(p, "devin", &report(1000, true), 1000).unwrap();
        assert_eq!(cloud_rows(p, 1000).len(), 1);
        let bytes = fs::read(cloud_path(p, "devin")).unwrap();
        save(&p.join(OFF), &json!({"off":true})).unwrap();
        assert!(cloud_rows(p, 1001).is_empty());
        save(&p.join(OFF), &json!({"off":false,"enabled_at":1001})).unwrap();
        assert!(cloud_rows(p, 1001).is_empty());
        assert!(write_cloud(p, "devin", &report(1000, true), 1001).is_err());
        assert!(write_cloud(p, "devin", &report(1001, true), 1001).is_err());
        assert_eq!(fs::read(cloud_path(p, "devin")).unwrap(), bytes);
        write_cloud(p, "devin", &report(1002, true), 1002).unwrap();
        assert_eq!(cloud_rows(p, 1002).len(), 1);
        save(&p.join(OFF), &json!({"off":false,"enabled_at":"invalid"})).unwrap();
        assert!(cloud_rows(p, 1002).is_empty());
    }

    #[test]
    fn a_pending_observation_cannot_write_through_the_off_switch() {
        let root = tempfile::tempdir().unwrap();
        let p = root.path();
        write_cloud(p, "devin", &report(1000, true), 1000).unwrap();
        // A report has read the enabled setting, then waits to complete its input.
        assert!(last_on(p).is_some());
        let bytes = fs::read(cloud_path(p, "devin")).unwrap();
        // The setting changer holds the same lock used for the actual receipt.
        let guard = observation_lock(p).unwrap();
        assert!(write_cloud(p, "devin", &report(1001, false), 1001).is_err());
        save(&p.join(OFF), &json!({"off":true})).unwrap();
        drop(guard);
        // The already-read input cannot be persisted once the setting is off.
        assert!(write_cloud(p, "devin", &report(1001, false), 1001).is_err());
        assert_eq!(fs::read(cloud_path(p, "devin")).unwrap(), bytes);
    }

    #[test]
    fn same_second_concurrent_reports_cannot_revive_a_stopped_session() {
        let root = tempfile::tempdir().unwrap();
        let p = root.path();
        write_cloud(p, "devin", &report(1000, true), 1000).unwrap();
        let both = std::sync::Barrier::new(2);
        // On a busy computer the other report can have the lock for longer than this one waits.
        let write = |working| loop {
            match write_cloud(p, "devin", &report(1000, working), 1000) {
                Err(e) if e.to_string() == crate::store::BUSY => std::thread::yield_now(),
                done => break done,
            }
        };
        std::thread::scope(|scope| {
            let resume = scope.spawn(|| {
                both.wait();
                write(true)
            });
            both.wait();
            write(false).unwrap();
            // A same-second active report before the stop is allowed; after it is rejected.
            let _ = resume.join().unwrap();
        });
        assert!(!read_cloud(p, "devin").unwrap().sessions[0].working);
    }

    #[test]
    fn copied_cloud_observation_is_not_a_different_provider_or_owner() {
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let p = root.path();
        write_cloud(p, "devin", &report(1000, true), 1000).unwrap();
        fs::copy(cloud_path(p, "devin"), cloud_path(p, "codex")).unwrap();
        assert!(read_cloud(p, "codex").is_none());
        fs::create_dir(other.path().join(CLOUD_DIR)).unwrap();
        fs::copy(cloud_path(p, "devin"), cloud_path(other.path(), "devin")).unwrap();
        assert!(read_cloud(other.path(), "devin").is_none());
        assert_eq!(cloud_rows(p, 1000).len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn cloud_observation_never_follows_receipt_or_directory_symlinks() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let p = root.path();
        write_cloud(other.path(), "devin", &report(1000, true), 1000).unwrap();
        symlink(other.path().join(CLOUD_DIR), p.join(CLOUD_DIR)).unwrap();
        assert!(cloud_rows(p, 1000).is_empty());
        assert!(write_cloud(p, "devin", &report(1000, false), 1000).is_err());
        fs::remove_file(p.join(CLOUD_DIR)).unwrap();
        fs::create_dir(p.join(CLOUD_DIR)).unwrap();
        symlink(cloud_path(other.path(), "devin"), cloud_path(p, "devin")).unwrap();
        assert!(cloud_rows(p, 1000).is_empty());
        assert!(write_cloud(p, "devin", &report(1000, false), 1000).is_err());
        assert!(read_cloud(other.path(), "devin").unwrap().sessions[0].working);
    }
}
