//! What a person works on outside Spool: the sessions of coding agents on this computer
//! that they started themselves and that are at work or were in the last hour. Only times,
//! names and counts leave this file, never a word of a chat. A transcript can have
//! hundreds of megabytes, so of each only the start and the end are read, and nothing is
//! ever written to one.
mod brief;

use crate::{
    io_counts, show,
    store::{home as settings, now, save, saved},
    teammates::seconds,
};
use anyhow::Result;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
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
/// What a tool notes about one session. Larger ones are not such a file.
const NOTE: u64 = 1024 * 1024;
/// Codex keeps its sessions by the day they began. An older one that goes on is rare.
const DAYS: usize = 60;
const OFF: &str = "outside.json";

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

pub fn run(options: &Options) -> Result<Value> {
    let switch = settings()?.join(OFF);
    if options.off || options.on {
        fs::create_dir_all(settings()?)?;
        save(&switch, &json!({"off":options.off}))?;
    }
    let at = now();
    let on = note(&switch)["off"] != true;
    let sessions = if on { look(at) } else { vec![] };
    if let Some(id) = &options.brief {
        return brief::run(brief::find(&sessions, id)?);
    }
    let mut seen = json!({"version":1,"as_of":at,"on":on,"sessions":sessions});
    if !on {
        seen["summary"] = json!("Spool does not look. `spool outside --on` turns it on again.");
    } else if sessions.is_empty() {
        seen["summary"] =
            json!("You have no session outside Spool, and had none in the last hour.");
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
                return Place {
                    folder: words(&project.as_os_str().to_string_lossy()),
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
            let event = |kinds: &[&str]| {
                let is = |line: &&Value| {
                    line["type"] == "event_msg"
                        && line["payload"]["type"]
                            .as_str()
                            .is_some_and(|kind| kinds.contains(&kind))
                };
                lines.iter().rev().find(is)
            };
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
                asked: event(&["user_message", "task_started"])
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
