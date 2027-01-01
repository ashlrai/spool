//! The same verbs for an agent that takes no MCP server. Its sandbox keeps it
//! from the apps, and rightly so. But it can write in a folder of its own, so a
//! command there leaves each request in it, and Spool answers from outside.
use super::{Client, Hands, LONGEST_WAIT, START, Verb};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    fs::{self, File},
    io::{Read, Write, copy, sink, stdin},
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering::Relaxed},
    thread::{self, sleep},
    time::{Duration, Instant},
};

const TICK: Duration = Duration::from_millis(20);
const LONGEST: u64 = 1 << 20;
/// So long can an answer take from when its turn begins.
const TURN: Duration = Duration::from_millis(match cfg!(test) {
    true => 500,
    false => 1000 * (LONGEST_WAIT + 2 * START.as_secs()),
});
/// So many turns can pass before that, because an agent can ask for more than one thing at once.
const TURNS: u32 = 4;

#[derive(Deserialize)]
struct Asked {
    verb: Verb,
    /// Whoever waits for the answer keeps this file locked.
    locked: bool,
}

#[derive(Serialize, Deserialize)]
struct Told {
    done: bool,
    text: String,
    /// The name of a file beside this one.
    picture: Option<PathBuf>,
}

/// A whole file at once, and never through a link that is there already.
fn put(path: &Path, end: &str, text: &[u8]) -> Result<()> {
    let new = path.with_extension("new");
    File::create_new(&new)?.write_all(text)?;
    Ok(fs::rename(new, path.with_extension(end))?)
}

/// What the command in the agent's folder does.
pub fn ask(folder: &Path, verb: &Verb) -> Result<(String, Option<PathBuf>)> {
    let (mut file, new) = tempfile::Builder::new()
        .prefix("")
        .suffix(".new")
        .tempfile_in(folder)?
        .keep()?;
    let at = |end: &str| new.with_extension(end);
    let locked = file.try_lock().is_ok();
    file.write_all(json!({"verb":verb,"locked":locked}).to_string().as_bytes())?;
    fs::rename(&new, at("ask"))?;
    let last = Instant::now() + TURN * TURNS;
    let mut end = None;
    while !at("answer").exists() {
        // Whoever answers takes the request away first.
        if end.is_none() && !at("ask").exists() {
            end = Some(Instant::now() + TURN);
        }
        if Instant::now() > end.unwrap_or(last) {
            let _ = fs::remove_file(at("ask"));
            bail!("No answer. Finish without using apps.");
        }
        sleep(TICK);
    }
    let told: Told = serde_json::from_slice(&fs::read(at("answer"))?)?;
    fs::remove_file(at("answer"))?;
    ensure!(told.done, "{}", told.text);
    Ok((told.text, told.picture.map(|name| folder.join(name))))
}

/// Answer one request after the other until the standard input ends.
pub fn serve(mut hands: Hands, folder: &Path) -> Result<()> {
    hands.apps()?;
    // The agent can put a link in the place of the folder. This process stays
    // in the folder itself, so it never writes anywhere else.
    std::env::set_current_dir(folder)?;
    let client = Arc::new(Client::default());
    hands.client = Some(client.clone());
    let ends = client.clone();
    thread::spawn(move || {
        let _ = copy(&mut stdin(), &mut sink());
        ends.closed.store(true, Relaxed);
    });
    while !client.closed.load(Relaxed) {
        answer_all(&mut hands, Path::new("."))?;
        sleep(if hands.late() { TICK * 10 } else { TICK });
    }
    hands.leave();
    Ok(())
}

/// Everything that waits in this folder.
pub fn answer_all(hands: &mut Hands, folder: &Path) -> Result<()> {
    let mut waiting = vec![];
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();
        // A pipe would never end, and a link leads out of the folder.
        if path.extension().is_some_and(|e| e == "ask") && entry.file_type()?.is_file() {
            waiting.push((entry.metadata()?.modified()?, path));
        }
    }
    waiting.sort();
    for (_, path) in waiting {
        let Ok(file) = File::open(&path) else {
            continue;
        };
        fs::remove_file(&path)?;
        let told = tell(hands, &file, &path).unwrap_or_else(|error| Told {
            done: false,
            text: format!("{error:#}"),
            picture: None,
        });
        hands.asker = None;
        // What is in the way was put there by the agent. Then it gets no answer.
        let _ = put(&path, "answer", json!(told).to_string().as_bytes());
    }
    Ok(())
}

fn tell(hands: &mut Hands, file: &File, path: &Path) -> Result<Told> {
    let mut text = vec![];
    file.take(LONGEST).read_to_end(&mut text)?;
    let asked: Asked = serde_json::from_slice(&text).context("This is not a request")?;
    if asked.locked {
        hands.asker = Some(file.try_clone()?);
    }
    let (text, picture) = hands.call(&asked.verb)?;
    let picture = match picture {
        Some(from) => {
            put(path, "png", &fs::read(from)?)?;
            path.with_extension("png").file_name().map(Into::into)
        }
        None => None,
    };
    Ok(Told {
        done: true,
        text,
        picture,
    })
}
