//! Whether Spool still understands a tool that updated itself. One made-up job
//! through its worker tells, before real work is lost. `adapters/rehearse.py` says how.
use crate::{
    fleet, models, sign_ins,
    spec::{Map, Pool},
    store::{Ledger, change, save},
    topology,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

const SCRIPT: &str = include_str!("../adapters/rehearse.py");
/// What a change has to repair when an answer is not understood.
const READER: &str = "adapters/worker.py";
const DEFECTS: &str = "defects";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rehearsed {
    version: String,
    /// The workers whose answers cannot be read, and where that got stuck.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    misread: Map<String>,
    /// The version before, for each of them that understands that one.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    fits: Map<String>,
}

/// By computer, then by tool.
pub type AllRehearsed = Map<Map<Rehearsed>>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    version: u8,
    workers: Map<Seen>,
}

#[derive(Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
enum Seen {
    Understood,
    /// The tool wrote the whole answer, and the worker refused it.
    Misread {
        stage: String,
        fits: Option<String>,
        kinds: Vec<String>,
        lines: Vec<String>,
    },
    /// Something else went wrong, which says nothing about the two.
    Unknown,
}

/// The program that a tool starts, for those that can be led to a stand-in.
fn program(tool: &str) -> Option<&str> {
    match tool {
        "claude" | "codex" | "grok" => Some(tool),
        "glm" => Some("claude"),
        _ => None,
    }
}

fn says(tool: &str, version: &str) -> String {
    let name = topology::title(program(tool).unwrap_or(tool));
    format!("{name} {version} answers in a way that this Spool does not understand")
}

/// Why this worker rests, if its tool has outgrown Spool and no earlier version does.
pub(crate) fn outgrown(ledger: &Ledger, pool: &Pool, id: &str) -> Option<String> {
    let (host, tool) = sign_ins::place(pool, id)?;
    let last = ledger.rehearsed.get(host)?.get(tool)?;
    let rests = last.misread.contains_key(id) && !last.fits.contains_key(id);
    rests.then(|| says(tool, &last.version))
}

/// The earlier version of its tool that this worker has to start until a new one fits.
/// What the owner starts stays as it is.
pub(crate) fn fits(ledger: &Ledger, pool: &Pool, id: &str) -> Option<String> {
    let worker = pool.resources.get(id)?;
    let host = worker.host.as_deref().unwrap_or(fleet::LOCAL);
    let tool = match sign_ins::place(pool, id) {
        Some((_, tool)) => tool,
        None => worker.target.as_ref()?.provider.as_str(),
    };
    ledger.rehearsed.get(host)?.get(tool)?.fits.get(id).cloned()
}

/// Whether a worker on this computer waits for a Spool or a tool that fits.
pub(crate) fn waits(ledger: &Ledger, host: &str) -> bool {
    let tools = ledger.rehearsed.get(host);
    tools.is_some_and(|tools| tools.values().any(|last| !last.misread.is_empty()))
}

/// Try the tools of a computer whose version is new, and again those that were not
/// understood. `row` is what `access` found there.
pub(crate) fn run(pool: &Pool, state: &Path, host: &str, row: &Value) -> Result<()> {
    let ledger = Ledger::load(state)?;
    let before = |tool: &str| ledger.rehearsed.get(host).and_then(|all| all.get(tool));
    let mut versions = Map::new();
    let mut commands = Map::new();
    for (id, worker) in pool.resources.iter().filter(|(_, worker)| !worker.disabled) {
        let Some((_, tool)) = sign_ins::place(pool, id).filter(|(at, _)| *at == host) else {
            continue;
        };
        let version = program(tool).and_then(|name| row["providers"][name]["version"].as_str());
        let done = |version: &str| {
            before(tool).is_some_and(|last| last.version == version && last.misread.is_empty())
        };
        if let Some(version) = version.filter(|version| !done(version)) {
            versions.insert(tool.to_owned(), version.to_owned());
            commands.insert(id.clone(), models::command(worker));
        }
    }
    if commands.is_empty() {
        return Ok(());
    }
    // A list of words in JSON is also one in Python.
    let script = format!("COMMANDS = {}\n{SCRIPT}", json!(commands));
    let reply: Reply = fleet::invoke_script(pool, host, script.as_bytes(), &[], 100_000)?;
    ensure!(
        reply.version == 1 && reply.workers.keys().eq(commands.keys()),
        "invalid rehearsal"
    );
    let mut new = Map::new();
    for (tool, version) in versions {
        let of = |id: &String| sign_ins::place(pool, id) == Some((host, &tool));
        let seen: Vec<_> = reply.workers.iter().filter(|(id, _)| of(id)).collect();
        let (mut misread, mut fits) = (Map::new(), Map::new());
        for (id, seen) in &seen {
            if let Seen::Misread {
                stage,
                fits: old,
                kinds,
                lines,
            } = seen
            {
                if misread.is_empty() && before(&tool).is_none_or(|last| last.version != version) {
                    note(state, &tool, &version, &commands[*id], stage, kinds, lines)?;
                }
                misread.insert((*id).clone(), stage.clone());
                fits.extend(old.iter().map(|old| ((*id).clone(), old.clone())));
            }
        }
        if misread.is_empty() && before(&tool).is_some_and(|last| last.version == version) {
            // Somebody else repaired it.
            let _ = fs::remove_file(path(state, &defect(&tool, &version)));
        }
        // It is tried again next time where nothing is certain.
        if !misread.is_empty() || !seen.iter().any(|(_, seen)| matches!(seen, Seen::Unknown)) {
            let last = Rehearsed {
                version,
                misread,
                fits,
            };
            new.insert(tool, last);
        }
    }
    if new
        .iter()
        .all(|(tool, last)| before(tool).is_some_and(|before| before == last))
    {
        return Ok(());
    }
    change(state, |ledger| {
        let tools = ledger.rehearsed.entry(host.into()).or_default();
        tools.append(&mut new);
        Ok(())
    })
}

/// Leave the defect to a loop that improves Spool itself, if one runs here. The tool answered a made-up job, so its lines hold nobody's work.
fn note(
    state: &Path,
    tool: &str,
    version: &str,
    command: &[String],
    stage: &str,
    kinds: &[String],
    lines: &[String],
) -> Result<()> {
    let flags: Vec<_> = command
        .iter()
        .filter(|word| word.starts_with("--"))
        .collect();
    let text = format!(
        "{}. In a made-up job with {tool} and {flags:?} it ended well and wrote the whole \
         answer, but the worker refused it at the stage {stage:?}. Read such an answer and keep \
         refusing what is refused today. Test it with these kinds of lines, in this order: {}. \
         They begin like this: {}",
        says(tool, version),
        kinds.join(", "),
        lines.join(" ")
    );
    leave(state, &defect(tool, version), READER, &text)
}

fn defect(tool: &str, version: &str) -> String {
    format!("{tool}-{version}")
}

fn path(state: &Path, name: &str) -> PathBuf {
    state.join(DEFECTS).join(format!("{name}.json"))
}

/// Leave a defect of Spool to a loop that improves Spool itself, with the file that a
/// change has to repair. One of the same name that still waits gives way to it.
pub(crate) fn leave(state: &Path, name: &str, file: &str, text: &str) -> Result<()> {
    fs::create_dir_all(state.join(DEFECTS))?;
    save(&path(state, name), &(file, text))
}

/// Hand over the defects that Spool found in itself, each with the file that a change
/// has to repair. `to` says whether it keeps one, and then nobody else gets it.
pub(crate) fn hand_over(
    state: &Path,
    mut to: impl FnMut(&str, &str) -> Result<bool>,
) -> Result<()> {
    let dir = state.join(DEFECTS);
    if dir.try_exists()? {
        for item in fs::read_dir(dir)? {
            let path = item?.path();
            // One that nobody can read helps nobody.
            let read: Option<(String, String)> = crate::spec::read(&path).ok();
            if read.map_or(Ok(true), |(file, text)| to(&file, &text))? {
                fs::remove_file(path)?;
            }
        }
    }
    Ok(())
}
