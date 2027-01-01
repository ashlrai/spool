//! What a session outside Spool has to say to whoever goes on with its work. The tool
//! itself makes a copy of the session, which knows all that the session knows, and the
//! copy sums it up. The session stays as it is, also while it works.
use super::Session;
use crate::{storage::Folder, transport};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{env, fs, time::Instant};

/// A long session takes a while to read again.
const MINUTES: u64 = 8;
/// What a message to the leader holds, with room for the words around it.
const MOST: usize = 7600;
const ASK: &str = "The person goes on with another agent now, which sees nothing of this chat. \
Write down for it what it has to know, in the language of the person and in at most 600 words: \
what the person wants, what they decided and how they like things done, what is finished, what \
runs right now, what is open and what comes next. Name projects, files, branches and requests. \
Leave out keys, passwords and tokens. Answer with this text only and do nothing else. The work \
in this chat goes on without you.";

pub(super) fn run(s: &Session) -> Result<Value> {
    let Some(id) = s.id.as_deref().filter(|_| s.tool != "Antigravity") else {
        bail!(
            "{} does not say which chat that was, so nobody can go on with it here. Tell the \
             leader in a sentence what you work on",
            s.tool
        );
    };
    let room = Folder::new()?;
    let (said, ask) = (room.path().join("said"), room.path().join("ask"));
    fs::write(&ask, ASK)?;
    let argv = command(s.tool, id, &said.to_string_lossy(), &ask.to_string_lossy());
    let argv = argv.with_context(|| {
        format!(
            "Spool cannot ask {} for a summary of a session. Tell the leader in a few sentences \
             what you work on",
            s.tool
        )
    })?;
    let pass = [
        "HOME",
        "USER",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "CLAUDE_CONFIG_DIR",
        "CODEX_HOME",
        "GROK_HOME",
    ];
    let pass = pass.iter().filter(|name| env::var_os(name).is_some());
    let pass: Vec<String> = pass.map(|name| (*name).into()).collect();
    let start = Instant::now();
    let out = transport::invoke(
        &argv,
        room.path(),
        ASK.as_bytes(),
        MINUTES * 60_000,
        4 << 20,
        &pass,
    )
    .with_context(|| format!("{} could not be asked", s.tool))?;
    let told: Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
    let text = match s.tool {
        "Claude Code" if told["is_error"] == true => None,
        "Claude Code" => told["result"].as_str().map(str::to_owned),
        "Codex" => fs::read_to_string(&said).ok(),
        _ => told["text"].as_str().map(str::to_owned),
    };
    let text = text
        .as_deref()
        .map(str::trim)
        .filter(|text| out.success && !text.is_empty());
    let Some(text) = text else {
        bail!(
            "{} gave no summary of this session. Its plan may be used up, or the session is \
             too long. Tell the leader in a few sentences what you work on",
            s.tool
        );
    };
    let whole = |at: &usize| text.is_char_boundary(*at);
    let end = (0..=MOST.min(text.len())).rev().find(whole).unwrap_or(0);
    let took = u64::try_from(start.elapsed().as_millis())?;
    Ok(
        json!({"version":1,"id":id,"tool":s.tool,"brief":&text[..end],"cut":end < text.len(),"took_ms":took}),
    )
}

/// No tools, no settings of the person, nothing kept where the tool allows that. The words
/// for it go through the input or a file, so they do not start with a dash or a slash.
fn command(tool: &str, id: &str, said: &str, ask: &str) -> Option<Vec<String>> {
    let argv: &[&str] = match tool {
        "Claude Code" => &[
            "claude",
            "--print",
            "--resume",
            id,
            "--fork-session",
            "--no-session-persistence",
            "--restricted",
            "--tools",
            "",
            "--strict-mcp-config",
            "--disallowedTools",
            "mcp__*",
            "--disable-slash-commands",
            "--no-chrome",
            "--permission-mode",
            "dontAsk",
            "--output-format",
            "json",
        ],
        "Codex" => &[
            "codex",
            "exec",
            "--sandbox",
            "read-only",
            "fork",
            "--ephemeral",
            "--ignore-user-config",
            "--ignore-rules",
            "--skip-git-repo-check",
            "--output-last-message",
            said,
            id,
            "-",
        ],
        "Grok Build" => &[
            "grok",
            "--no-auto-update",
            "--resume",
            id,
            "--fork-session",
            "--tools=",
            "--no-memory",
            "--disable-web-search",
            "--no-subagents",
            "--max-turns",
            "1",
            "--permission-mode",
            "default",
            "--output-format",
            "json",
            "--prompt-file",
            ask,
        ],
        _ => return None,
    };
    Some(argv.iter().map(|part| (*part).to_owned()).collect())
}

/// The session with this ID, among those that Spool shows.
pub(super) fn find<'a>(all: &'a [Session], id: &str) -> Result<&'a Session> {
    let found = all.iter().find(|s| s.id.as_deref() == Some(id));
    ensure!(
        found.is_some(),
        "this session is not among those of the last hour. See them with spool outside"
    );
    Ok(found.expect("found"))
}
