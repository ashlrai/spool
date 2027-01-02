//! Talk to a teammate that has no command line, through its own app window.
//! The worker's app list still decides what may be used. A window that is not
//! the only one stops the talk. The answer is kept as a job, once.
use super::{App, Hands, LONGEST_WAIT, Line, PRESS, Read, Verb, View, app_name};
use crate::{
    spec::{Pool, identifier, read},
    store::{lock, now, save},
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    thread::sleep,
    time::{Duration, Instant},
};

/// So long can a message be, the same as a line to a persistent agent.
const LONG: usize = 4000;
const TICK: Duration = Duration::from_millis(100);
/// An answer that has not changed for so long is whole. Many write it bit by bit.
const WHOLE: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 3000 });
/// So long can an app take to show Send, and to let the words go once that was pressed.
const READY: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 5000 });
const GONE: Duration = Duration::from_millis(if cfg!(test) { 500 } else { 15_000 });
/// Words that a chat has in the name of its field, or of the button that sends.
const WRITES: [&str; 6] = ["message", "ask", "chat", "prompt", "reply", "write"];
const FILE: &str = "hands-talks.json";
const LOCK: &str = "hands-talks.lock";
const UNKNOWN: &str = "Nobody knows whether the message went out. It is not sent again.";

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Job {
    id: String,
    status: String,
    goal: String,
    family: String,
    teammate: String,
    app: String,
    worker: String,
    updated_at: u64,
    /// Whether the message went out. Nothing means that nobody knows.
    #[serde(default)]
    sent: Option<bool>,
    /// What the window said before the message went out, for as long as there is no answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    before: Option<Vec<String>>,
    /// How many buttons stopped something then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stops: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reply: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    why: Option<String>,
}

type Talks = BTreeMap<String, Job>;

impl Job {
    /// The name of the app can be written in other letters, or with its folder.
    fn is(&self, teammate: &str, app: &str, message: &str) -> bool {
        self.teammate == teammate
            && self.goal == message
            && app_name(&self.app).to_lowercase() == app_name(app).to_lowercase()
    }
}

/// Whether this message was sent, if Spool tried. Nothing inside means that nobody knows.
pub(crate) fn went_out(
    state: &Path,
    teammate: &str,
    app: &str,
    message: &str,
) -> Option<Option<bool>> {
    let all = talks(state).ok()?;
    all.values()
        .find(|job| job.is(teammate, app, message))
        .map(|job| job.sent)
}

/// Whoever writes to a teammate keeps what went out, so the same words are a new message.
pub(super) fn forget(state: &Path, teammate: &str, app: &str, message: &str) -> Result<()> {
    fs::create_dir_all(state)?;
    let _lock = lock(&state.join(LOCK))?;
    let mut all = talks(state)?;
    let before = all.len();
    all.retain(|_, job| !job.is(teammate, app, message));
    match all.len() == before {
        true => Ok(()),
        false => save(&state.join(FILE), &all),
    }
}

fn talks(state: &Path) -> Result<Talks> {
    let path = state.join(FILE);
    match path.try_exists()? {
        true => read(&path),
        false => Ok(Talks::new()),
    }
}

fn job_id(teammate: &str, app: &str, message: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(teammate.as_bytes());
    hash.update([0]);
    hash.update(app.as_bytes());
    hash.update([0]);
    hash.update(message.as_bytes());
    format!("talk-{:x}", hash.finalize())[..21].into()
}

/// What is said there. What somebody writes in a field is not said yet.
pub(super) fn texts(view: &View) -> Vec<String> {
    view.lines
        .iter()
        .filter(|l| matches!(l.part.role.as_str(), "StaticText" | "Heading"))
        .map(|l| {
            l.part
                .value
                .clone()
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| l.part.name.clone())
        })
        .filter(|t| !t.is_empty())
        .collect()
}

/// How many words at the end of a line say when something was, as in "Seen 2 minutes ago". All of
/// "12:41" do, and "14" says nothing of that.
pub(crate) fn when(words: &[&str]) -> usize {
    const TIMES: &str = " s sec secs second seconds m min mins minute minutes h hr hrs hour hours \
                         d day days w week weeks ago am pm at now just today yesterday \
                         delivered sent read seen edited ";
    let time = |word: &&&str| {
        let word = word.trim_matches([',', '.', '·', '(', ')']).to_lowercase();
        let name = word.trim_start_matches(|c: char| c.is_ascii_digit());
        word.chars().all(|c| c.is_ascii_digit() || c == ':') || TIMES.contains(&format!(" {name} "))
    };
    let count = words.iter().rev().take_while(time).count();
    let named = |word: &&str| word.contains(|c: char| c.is_alphabetic() || c == ':');
    let whole = count == words.len() && words.iter().any(named);
    match whole || words.last() == Some(&"ago") {
        true => count,
        false => 0,
    }
}

/// Whether a line only says when a message was sent, or how it is. One with a full stop is said
/// by somebody.
fn stamp(line: &str) -> bool {
    const HOW: [&str; 6] = ["delivered", "sent", "read", "seen", "just now", "today"];
    let words: Vec<_> = line.split_whitespace().collect();
    let sure =
        (line.contains(':') || words.last() == Some(&"ago")) && !line.trim_end().ends_with('.');
    HOW.contains(&&*words.join(" ").to_lowercase()) || sure && when(&words) == words.len()
}

/// What is new in the window. Words that stood there before can be an answer again. An app can
/// show each line of the message as a text of its own, and once below them when it was sent and
/// how it is. Another time below that is the answer, if nothing else is new.
fn reply_of(before: &[String], after: &View, message: &str) -> String {
    let own: Vec<_> = message.lines().chain([message]).map(words).collect();
    let mut old = before.to_vec();
    let (mut lines, mut times) = (Vec::new(), Vec::new());
    // What stands below the message so far, as a time and as how it is.
    let mut below = None;
    for text in texts(after) {
        if let Some(at) = old.iter().position(|old| *old == text) {
            old.swap_remove(at);
            continue;
        }
        let mut said = |line: &&str| {
            let empty = line.trim().is_empty();
            if !empty && own.contains(&words(line)) {
                // A list of chats can have shown it before, with its time.
                below = Some([false; 2]);
                times.clear();
                return false;
            }
            if !empty && stamp(line) {
                let how = ["delivered", "sent", "read", "seen"];
                let how = how.iter().any(|how| line.to_lowercase().contains(how));
                if let Some(below) = &mut below
                    && std::mem::replace(&mut below[usize::from(how)], true)
                {
                    times.push(line.trim().to_owned());
                }
                return false;
            }
            true
        };
        let text = text
            .lines()
            .filter(&mut said)
            .collect::<Vec<_>>()
            .join("\n");
        if !text.trim().is_empty() && !lines.contains(&text) {
            lines.push(text);
        }
    }
    if lines.is_empty() {
        lines = times;
    }
    lines.join("\n")
}

/// The field for a message. Once the words are `on` their way, it can be off for a while, and
/// the button beside it gone.
fn field(view: &View, on: bool) -> Result<&Line> {
    let fields: Vec<_> = view
        .lines
        .iter()
        .filter(|l| {
            l.part.takes_text()
                && !l.part.secret()
                && l.part.kind != "SearchField"
                && (on || !l.part.disabled)
                && !l.part.foreign
        })
        .collect();
    let called = |fits: &dyn Fn(&str) -> bool| -> Vec<&Line> {
        let fits = |l: &&Line| fits(&l.part.name.to_lowercase());
        fields.iter().copied().filter(fits).collect()
    };
    let (only, named) = (called(&|name| WRITES.contains(&name)), called(&writes));
    match (&fields[..], &only[..], &named[..]) {
        (_, [one], _) | (_, _, [one]) => Ok(*one),
        // Where the chat of the pool is open, somebody is signed in.
        ([one], ..) if on || view.chat || !send_buttons(view).is_empty() => Ok(*one),
        ([one], ..) if !signs_in(view, one) => Ok(*one),
        ([one], ..) => bail!(
            "This app shows no field for a message, only {}. Nobody seems to be signed in there.",
            one.part.label(80)
        ),
        ([], ..) => bail!("This app has no field to write in."),
        _ => bail!("This app has more than one field to write in. The talk stopped."),
    }
}

/// Whether the only field of a window looks like one where somebody signs in.
fn signs_in(view: &View, field: &Line) -> bool {
    const WHO: [&str; 6] = ["mail", "user", "phone", "telefon", "passw", "login"];
    const GO_ON: [&str; 5] = ["continue", "log in", "login", "sign in", "sign up"];
    let name = field.part.name.to_lowercase();
    let code = || {
        name.split(|c: char| !c.is_alphanumeric())
            .any(|w| w == "code")
    };
    let goes_on = |l: &Line| {
        let name = l.part.name.to_lowercase();
        l.part.role == "Button" && GO_ON.iter().any(|go| name.starts_with(go))
    };
    WHO.iter().any(|who| name.contains(who)) || code() || view.lines.iter().any(goes_on)
}

fn target(line: &Line) -> String {
    match line.reference.is_empty() {
        true => line.part.name.clone(),
        false => line.reference.clone(),
    }
}

/// What a person left in a field. Some fields show their own name while they are empty, and
/// some hold a letter that nobody sees.
fn draft(line: &Line) -> String {
    let unseen = |c: char| matches!(c, '\u{200b}'..='\u{200d}' | '\u{feff}');
    let text = line.part.value.as_deref().unwrap_or_default();
    let text = words(&text.replace(unseen, ""));
    match text == words(&line.part.name) {
        true => String::new(),
        false => text,
    }
}

/// A field can change the spaces and lines of what is typed.
fn words(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The same for its signs, such as quotes. What counts is that no word is missing or new.
fn letters(text: &str) -> String {
    let text = text.chars().filter(|c| c.is_alphanumeric());
    text.collect::<String>().to_lowercase()
}

/// How many buttons stop something. A chat has one more while the answer is written.
fn stops(view: &View) -> usize {
    let stop = |l: &&Line| {
        let name = l.part.name.to_lowercase();
        l.part.role == "Button"
            && !l.part.disabled
            && name.split_whitespace().next() == Some("stop")
    };
    view.lines.iter().filter(stop).count()
}

/// Whether one of the words of a chat stands in this name.
fn writes(name: &str) -> bool {
    let name = name.to_lowercase();
    let mut words = name.split(|c: char| !c.is_alphanumeric());
    words.any(|word| WRITES.contains(&word))
}

/// The buttons that send a message, such as "Send" or "Send message". What else can be sent
/// there, as a gift, is not meant.
fn send_buttons(view: &View) -> Vec<&Line> {
    let sends = |only: bool| -> Vec<&Line> {
        let send = |l: &&Line| {
            let (first, rest) = l.part.name.split_at_checked(4).unwrap_or_default();
            // The keys that do the same can stand behind it.
            let rest = rest.split('(').next().unwrap_or_default();
            let whole = !rest.starts_with(char::is_alphanumeric);
            let bare = !rest.contains(char::is_alphanumeric);
            let named = first.eq_ignore_ascii_case("Send") && whole;
            let fits = named && (bare || !only && writes(rest));
            l.part.role == "Button" && !l.part.foreign && fits
        };
        view.lines.iter().filter(send).collect()
    };
    match sends(true) {
        none if none.is_empty() => sends(false),
        sends => sends,
    }
}

/// What sends the words that stand in the field, and the window at that moment. An app can show
/// its button only once it has seen them.
fn sender(hands: &mut Hands) -> Result<(String, View)> {
    let end = Instant::now() + READY;
    loop {
        let view = look(hands)?;
        one_window(&view)?;
        let sends = send_buttons(&view);
        let on: Vec<_> = sends.iter().filter(|l| !l.part.disabled).collect();
        match on.as_slice() {
            [one] => return Ok((target(one), view)),
            [] if Instant::now() < end => sleep(TICK),
            [] => {
                // To press a field is like Return, but not on a web page.
                let line = field(&view, false)?;
                let enters = PRESS.iter().any(|a| line.part.can(a)) && !view.in_page(line);
                ensure!(
                    sends.is_empty() && enters,
                    "This app shows no Send button that can be pressed, so nothing was sent. \
                     See there whether a limit is reached."
                );
                return Ok((target(line), view));
            }
            _ => bail!("This app has more than one Send button. The talk stopped."),
        }
    }
}

/// Empty the field if nothing but words of this message is in it, which Spool has just written.
fn take_back(hands: &mut Hands, app: &App, message: &str) -> Result<bool> {
    let view = look(hands)?;
    let line = field(&view, true)?;
    let held = letters(&draft(line));
    if held.is_empty() || !letters(message).contains(&held) {
        return Ok(false);
    }
    hands.free(view.front, app)?;
    hands.note("type", &app.name, &[("control", line.part.label(80))])?;
    hands.fill(&view, line, "")?;
    Ok(draft(field(&look(hands)?, true)?).is_empty())
}

/// Whether the message is out. If Send was pressed, that is once its field is empty again.
/// Nothing means that nobody knows.
fn went(hands: &mut Hands, app: &App, message: &str) -> Option<bool> {
    let pressed = hands.done;
    let end = Instant::now() + if pressed { GONE } else { Duration::ZERO };
    let held = loop {
        let held = look(hands).and_then(|view| Ok(draft(field(&view, true)?)));
        if held.as_deref().is_ok_and(str::is_empty) || Instant::now() >= end {
            break held.ok()?;
        }
        sleep(TICK);
    };
    match held {
        held if held.is_empty() => pressed.then_some(true),
        held if letters(&held) == letters(message) => {
            let back = take_back(hands, app, message).unwrap_or(false);
            (back || !pressed).then_some(false)
        }
        _ => None,
    }
}

pub(super) fn one_window(view: &View) -> Result<()> {
    match view.windows() {
        1 => Ok(()),
        0 => bail!("This app has no window to talk in."),
        n => bail!("This app has {n} windows. The talk stopped."),
    }
}

fn look(hands: &mut Hands) -> Result<View> {
    hands.look(Read::Full, 200)
}

/// Attach, or start the app out of sight, until it has a window to talk in.
fn ready(hands: &mut Hands, app: &str) -> Result<View> {
    let listed = hands.app(app)?;
    if !hands.desk()?.attach(&listed.path, listed.built)? {
        hands.call(&Verb::Open {
            app: app.into(),
            shown: false,
        })?;
    }
    let mut view = look(hands)?;
    if view.windows() == 0 {
        // A running app with no window still has to be opened in the background.
        hands.desk()?.start(&listed.path, listed.built, false)?;
        let end = Instant::now() + Duration::from_secs(super::START.as_secs());
        loop {
            let over = Instant::now() >= end;
            match look(hands) {
                Ok(new) if new.windows() > 0 || over => {
                    view = new;
                    break;
                }
                // Its chat can come a moment after the window.
                Err(why) if over => return Err(why),
                _ => sleep(TICK),
            }
        }
    }
    one_window(&view)?;
    Ok(view)
}

/// Write once, read the answer once, and keep both as a job.
pub(super) fn talk(
    hands: &mut Hands,
    pool: &Path,
    state: &Path,
    teammate: &str,
    app: &str,
    message: &str,
) -> Result<Value> {
    identifier(teammate)?;
    let pool_file: Pool = read(pool)?;
    ensure!(
        pool_file.teammates.contains_key(teammate),
        "no teammate {teammate}"
    );
    ensure!(
        !message.is_empty()
            && message.len() <= LONG
            && !message
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\t')),
        "a message is at most {LONG} letters"
    );
    fs::create_dir_all(state)?;
    let _lock = lock(&state.join(LOCK))?;
    let mut all = talks(state)?;
    let known = all.values().find(|job| job.is(teammate, app, message));
    if let Some(job) = known
        && job.status == "verified"
        && job.reply.is_some()
    {
        return Ok(json!(job));
    }
    let known = known.map(|job| job.id.clone());

    // The allow list is read before anything is written to an app.
    let view = ready(hands, app)?;
    let listed = hands.app(app)?;
    let id = known.unwrap_or_else(|| job_id(teammate, &listed.name, message));

    let mut job = all.remove(&id).unwrap_or(Job {
        id: id.clone(),
        status: "running".into(),
        goal: message.into(),
        family: "teammate".into(),
        teammate: teammate.into(),
        app: listed.name.clone(),
        worker: hands.worker.clone(),
        updated_at: now(),
        sent: Some(false),
        before: None,
        stops: None,
        reply: None,
        why: None,
    });

    if job.sent != Some(true) {
        ensure!(job.sent.is_some(), UNKNOWN);
        let field_now = field(&view, false)?;
        let left = draft(field_now);
        // What Spool wrote there and could not send is nobody's.
        let own = |job: &Job| job.sent != Some(true) && words(&job.goal) == left;
        ensure!(
            left.is_empty() || left == words(message) || all.values().any(own),
            "{} has a message that somebody began to write. Spool leaves it alone. Send or \
             delete it, then Spool can write there.",
            listed.name
        );
        let field_now = target(field_now);
        all.insert(id.clone(), job.clone());
        save(&state.join(FILE), &all)?;
        let typed = hands.call(&Verb::Type {
            app: app.into(),
            target: field_now,
            text: message.into(),
        });
        let written = hands.done;
        // Whatever can still refuse comes before that, or it could never be sent again.
        let ready = typed.and_then(|_| {
            let (send, view) = sender(hands)?;
            // It can take only so many letters, and "do not merge" would become "do".
            let held = field(&view, false)?
                .part
                .value
                .as_deref()
                .unwrap_or_default();
            ensure!(
                letters(held) == letters(message),
                "The field of {} holds something else than the message, so it was not sent. The \
                 message can be too long for it.",
                listed.name
            );
            hands.free(view.front, &listed)?;
            Ok((send, view))
        });
        let (target, typed) = match ready {
            Ok(ready) => ready,
            Err(why) => {
                if written {
                    let _ = take_back(hands, &listed, message);
                }
                return Err(why);
            }
        };
        job.before = Some(texts(&typed));
        job.stops = Some(stops(&typed));
        job.sent = None;
        job.updated_at = now();
        all.insert(id.clone(), job.clone());
        save(&state.join(FILE), &all)?;
        let pressed = hands.call(&Verb::Press {
            app: app.into(),
            target,
            item: None,
        });
        let refused = pressed.err().filter(|_| !hands.done);
        job.sent = went(hands, &listed, message);
        if job.sent == Some(false) {
            (job.before, job.stops) = (None, None);
        }
        job.updated_at = now();
        all.insert(id.clone(), job.clone());
        save(&state.join(FILE), &all)?;
        match (job.sent, refused) {
            (Some(true), _) => (),
            (Some(false), Some(why)) => return Err(why),
            (Some(false), None) => bail!(
                "{} did not take the message, so it was not sent. See there whether a limit is \
                 reached.",
                listed.name
            ),
            (None, _) => bail!(UNKNOWN),
        }
    }

    let before = job.before.clone().unwrap_or_else(|| texts(&view));
    let nobody = cfg!(test) || super::on_paper().is_some();
    let end = Instant::now() + Duration::from_secs(if nobody { 1 } else { LONGEST_WAIT });
    let (mut reply, mut since) = (String::new(), Instant::now());
    let quiet = job.stops.unwrap_or_else(|| stops(&view));
    let whole = loop {
        hands.running()?;
        let view = look(hands)?;
        one_window(&view)?;
        let new = reply_of(&before, &view, message);
        if new != reply {
            (reply, since) = (new, Instant::now());
        }
        // Until its answer is there, one can show "Thinking…" for longer than any pause.
        let last = reply.trim_end();
        let more = last.ends_with('…') || last.ends_with("...") || stops(&view) > quiet;
        let over = Instant::now() >= end;
        if !reply.is_empty() && (over || !more && since.elapsed() >= WHOLE) {
            break !more;
        }
        if over {
            job.status = "held".into();
            job.why = Some("The teammate did not answer.".into());
            job.updated_at = now();
            all.insert(id.clone(), job.clone());
            save(&state.join(FILE), &all)?;
            bail!("The teammate did not answer.");
        }
        sleep(TICK * 2);
    };

    job.reply = Some(reply);
    if whole {
        job.status = "verified".into();
        (job.before, job.stops, job.why) = (None, None, None);
    } else {
        job.status = "held".into();
        job.why =
            Some("The teammate is still at its answer. The same command reads the rest.".into());
    }
    job.updated_at = now();
    all.insert(id, job.clone());
    save(&state.join(FILE), &all)?;
    Ok(json!(job))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use anyhow::bail;
    use std::{
        path::PathBuf,
        sync::{Arc, Mutex},
    };

    use super::super::{Act, Command, Desk, Hands, Look, Options, Part};

    struct Fake {
        windows: Vec<Part>,
        running: bool,
        idle: f64,
        id: String,
        log: Vec<String>,
        seen: Vec<Part>,
        keys: usize,
        reply: String,
        twice: bool,
        /// What the last text becomes, one with each look.
        later: Vec<&'static str>,
        /// Whether it has a button that stops the answer.
        stop: bool,
        /// It does nothing with a message, because a limit is reached.
        deaf: bool,
        /// It shows each line of a message by itself, and more below.
        parts: bool,
        /// How many letters its field takes.
        room: usize,
        /// It answers nothing for so long after Send.
        busy: Duration,
        until: Option<Instant>,
    }

    #[derive(Clone)]
    struct FakeDesk(Arc<Mutex<Fake>>);

    fn number(part: &mut Part, seen: &mut Vec<Part>) {
        let mut kids = std::mem::take(&mut part.kids);
        part.at = seen.len();
        seen.push(part.clone());
        kids.iter_mut().for_each(|k| number(k, seen));
        part.kids = kids;
    }

    fn give_keys(parts: &mut [Part], keys: &mut usize) {
        for part in parts {
            if part.key == 0 {
                *keys += 1;
                part.key = *keys;
            }
            give_keys(&mut part.kids, keys);
        }
    }

    fn find<'a>(parts: &'a mut [Part], name: &str) -> Option<&'a mut Part> {
        for part in parts {
            if part.name == name {
                return Some(part);
            }
            if let Some(found) = find(&mut part.kids, name) {
                return Some(found);
            }
        }
        None
    }

    impl Desk for FakeDesk {
        fn id(&self, _: &Path) -> Result<String> {
            Ok(self.0.lock().unwrap().id.clone())
        }
        fn attach(&mut self, _: &Path, _: bool) -> Result<bool> {
            Ok(self.0.lock().unwrap().running)
        }
        fn look(&mut self, _: Read) -> Result<Look> {
            let app = &mut *self.0.lock().unwrap();
            if app.until.is_some_and(|until| Instant::now() < until) {
                bail!("The app does not answer right now.");
            }
            if app.log.iter().any(|did| did == "Press Send") && !app.later.is_empty() {
                let text = app.later.remove(0);
                let mut last = app.windows[0].kids.iter_mut();
                last.rfind(|p| p.role == "StaticText").unwrap().value = Some(text.into());
            }
            if let Some(window) = app.windows.first_mut() {
                let sent = app.log.iter().any(|did| did == "Press Send");
                window.kids.retain(|p| p.name != "Stop response");
                if sent && app.stop {
                    let stop = part("Button", "Stop response", &["Press"]);
                    window.kids.push(stop);
                }
            }
            give_keys(&mut app.windows, &mut app.keys);
            let mut look = Look {
                windows: app.windows.clone(),
                menus: vec![],
                front: false,
                hidden: false,
                cut: false,
                quit: !app.running,
            };
            app.seen.clear();
            look.windows
                .iter_mut()
                .for_each(|p| number(p, &mut app.seen));
            Ok(look)
        }
        fn act(&mut self, at: usize, act: &Act) -> Result<()> {
            let app = &mut *self.0.lock().unwrap();
            let used = app.seen[at].clone();
            app.log.push(match act {
                Act::Do(action) => format!("{action} {}", used.name),
                Act::Select => format!("Select {}", used.name),
                Act::Text(text) => format!("Text {}: {text}", used.name),
                Act::Number(number) => format!("Number {}: {number}", used.name),
            });
            match act {
                Act::Text(text) => {
                    if let Some(field) = find(&mut app.windows, &used.name) {
                        field.value = Some(text.chars().take(app.room).collect());
                    }
                }
                Act::Do(_) if app.deaf => (),
                Act::Do(_) if used.name.starts_with("Send") || used.takes_text() => {
                    app.until = Some(Instant::now() + app.busy);
                    let said = find(&mut app.windows, "Message")
                        .and_then(|f| f.value.clone())
                        .unwrap_or_default();
                    if let Some(field) = find(&mut app.windows, "Message") {
                        field.value = Some(String::new());
                    }
                    if let Some(window) = app.windows.first_mut() {
                        let shown = match app.parts {
                            true => said.lines().chain(["12:41", "Delivered"]).collect(),
                            false => vec![&*said],
                        };
                        window.kids.extend(shown.iter().map(|said| Part {
                            value: Some((*said).into()),
                            ..part("StaticText", "", &[])
                        }));
                        if !app.reply.is_empty() {
                            window.kids.push(Part {
                                value: Some(app.reply.clone()),
                                ..part("StaticText", "", &[])
                            });
                        }
                        if app.twice {
                            window.kids.push(Part {
                                value: Some(app.reply.clone()),
                                ..part("StaticText", "", &[])
                            });
                        }
                    }
                }
                _ => {}
            }
            Ok(())
        }
        fn idle(&self) -> f64 {
            self.0.lock().unwrap().idle
        }
        fn start(&mut self, _: &Path, _: bool, shown: bool) -> Result<()> {
            let app = &mut *self.0.lock().unwrap();
            app.running = true;
            app.log.push(if shown {
                "Start shown".into()
            } else {
                "Start hidden".into()
            });
            if app.windows.is_empty() {
                app.windows = Room::chat();
            }
            Ok(())
        }
        fn quit(&mut self) -> Result<()> {
            self.0.lock().unwrap().running = false;
            Ok(())
        }
        fn leash(&self) -> Result<()> {
            Ok(())
        }
        fn picture(&self, _: u32, _: &Path) -> Result<()> {
            bail!("no picture")
        }
    }

    fn part(role: &str, name: &str, does: &[&str]) -> Part {
        Part {
            role: role.into(),
            name: name.into(),
            does: does.iter().map(|d| (*d).into()).collect(),
            ..Part::default()
        }
    }

    fn field(name: &str, value: &str) -> Part {
        Part {
            value: Some(value.into()),
            ..part("TextField", name, &["Confirm"])
        }
    }

    struct Room {
        folder: tempfile::TempDir,
        app: FakeDesk,
        hands: Hands,
        pool: PathBuf,
        state: PathBuf,
    }

    impl Room {
        fn new(windows: Vec<Part>) -> Self {
            let folder = tempfile::tempdir().unwrap();
            let root = folder.path().canonicalize().unwrap();
            fs::create_dir_all(root.join("Apps/Chat.app")).unwrap();
            fs::create_dir_all(root.join("Apps/Other.app")).unwrap();
            let chat = root.join("Apps/Chat.app");
            let worker = json!({
                "group":"g","command":["x"],"units":1,"context_bytes":8192,
                "apps":[chat]
            });
            let pool = json!({
                "version":1,"default":"a",
                "groups":{"g":{"slots":1,"limit":9,"billing":"local"}},
                "resources":{"w":worker},
                "actions":{"a":{"writer":"w"}},
                "teammates":{"duet":{"kind":"claude-duet","project":"OWNER/REPO"}}
            });
            fs::write(root.join("pool.json"), pool.to_string()).unwrap();
            fs::create_dir_all(root.join(".spool")).unwrap();
            fs::create_dir_all(root.join("shared")).unwrap();
            let app = FakeDesk(Arc::new(Mutex::new(Fake {
                windows,
                running: true,
                idle: 999.0,
                id: "org.example.chat".into(),
                log: vec![],
                seen: vec![],
                keys: 0,
                reply: "On it.".into(),
                twice: false,
                later: vec![],
                stop: false,
                deaf: false,
                room: usize::MAX,
                parts: false,
                busy: Duration::ZERO,
                until: None,
            })));
            let options = Options {
                worker: Some("w".into()),
                run: None,
                copy: None,
                shared: Some(root.join("shared")),
                through: None,
                command: Command::Serve,
            };
            let mut hands =
                Hands::new(&options, &root.join("pool.json"), &root.join(".spool")).unwrap();
            hands.desk = Some(Box::new(app.clone()));
            Room {
                pool: root.join("pool.json"),
                state: root.join(".spool"),
                folder,
                app,
                hands,
            }
        }

        fn chat() -> Vec<Part> {
            vec![Part {
                window: 1,
                kids: vec![
                    field("Message", ""),
                    part("Button", "Send", &["Press"]),
                    Part {
                        value: Some("Ready.".into()),
                        ..part("StaticText", "", &[])
                    },
                ],
                ..part("Window", "Chat", &["Raise"])
            }]
        }

        fn talk(&mut self, app: &str, message: &str) -> Result<Value> {
            talk(
                &mut self.hands,
                &self.pool,
                &self.state,
                "duet",
                app,
                message,
            )
        }

        fn log(&self) -> Vec<String> {
            self.app.0.lock().unwrap().log.clone()
        }

        fn change(&self, change: impl FnOnce(&mut Fake)) {
            change(&mut self.app.0.lock().unwrap());
        }

        fn holds(&self) -> String {
            let app = &mut *self.app.0.lock().unwrap();
            let field = find(&mut app.windows, "Message").unwrap();
            field.value.clone().unwrap()
        }

        fn went(&self, message: &str) -> Option<Option<bool>> {
            went_out(&self.state, "duet", "Chat", message)
        }
    }

    #[test]
    fn a_talk_sends_one_message_and_keeps_the_reply_as_a_job() {
        let mut room = Room::new(Room::chat());
        let job = room.talk("Chat", "Please look at the check.").unwrap();
        assert_eq!(job["status"], "verified");
        assert_eq!(job["family"], "teammate");
        assert_eq!(job["reply"], "On it.");
        assert_eq!(job["goal"], "Please look at the check.");
        assert_eq!(
            room.log(),
            ["Text Message: Please look at the check.", "Press Send"]
        );
        let again = room.talk("Chat", "Please look at the check.").unwrap();
        assert_eq!(again["id"], job["id"]);
        assert_eq!(again["reply"], "On it.");
        assert_eq!(
            room.log(),
            ["Text Message: Please look at the check.", "Press Send"]
        );
        let stored: Talks = read(&room.state.join(FILE)).unwrap();
        assert_eq!(stored.len(), 1);
        let _ = &room.folder;
    }

    #[test]
    fn a_message_without_an_answer_went_out_all_the_same() {
        let mut room = Room::new(Room::chat());
        room.app.0.lock().unwrap().reply = String::new();
        let message = "Please look at the check.";
        let went = |room: &Room, app| went_out(&room.state, "duet", app, message);
        assert_eq!(went(&room, "Chat"), None);
        let error = room.talk("Chat", message).unwrap_err();
        assert_eq!(error.to_string(), "The teammate did not answer.");
        assert_eq!(went(&room, "Chat"), Some(Some(true)));
        assert_eq!(went(&room, "Other"), None);
        assert_eq!(room.log().len(), 2);
    }

    /// A person has other chats in the same app.
    #[test]
    fn a_talk_with_a_named_chat_writes_and_reads_only_while_that_is_open() {
        let mut room = Room::new(Room::chat());
        room.hands.chat = Some(("Chat".into(), "Claude Duet".into()));
        let title = |room: &Room, parts: Vec<Part>| {
            let window = &mut room.app.0.lock().unwrap().windows[0];
            window.kids.truncate(3);
            window.kids.extend(parts);
        };
        let says = |text: &str| Part {
            value: Some(text.into()),
            ..part("StaticText", "", &[])
        };
        let row = |name: &str, last: &str, selected| Part {
            selected,
            selectable: true,
            kids: vec![says(name), says(last)],
            ..part("Row", "", &[])
        };
        for other in [
            vec![part("Heading", "Family", &[]), says("Claude Duet")],
            vec![
                row("Claude Duet", "On it.", false),
                row("Family", "Claude Duet", true),
            ],
            vec![row("Claude Duet, Ada", "On it.", true)],
        ] {
            title(&room, other);
            let why = room.talk("Chat", "Hello.").unwrap_err().to_string();
            assert_eq!(why, "Open the chat Claude Duet in Chat.");
        }
        assert_eq!(room.log(), [""; 0]);
        assert!(!room.state.join(FILE).exists());

        for (message, own) in [
            ("One.", part("Heading", "claude duet (3)", &[])),
            ("Two.", row("Claude Duet", "Ready.", true)),
        ] {
            title(&room, vec![own]);
            assert_eq!(room.talk("Chat", message).unwrap()["reply"], "On it.");
        }

        // Its own message is out when the person goes to another chat.
        room.app.0.lock().unwrap().reply = String::new();
        room.talk("Chat", "Three.").unwrap_err();
        title(
            &room,
            vec![part("Heading", "Doctor", &[]), says("Call me.")],
        );
        let why = room.talk("Chat", "Three.").unwrap_err().to_string();
        assert_eq!(why, "Open the chat Claude Duet in Chat.");
        let kept = fs::read_to_string(room.state.join(FILE)).unwrap();
        assert!(!kept.contains("Call me"), "{kept}");
        let went = went_out(&room.state, "duet", "Chat", "Three.");
        assert_eq!(went, Some(Some(true)));
    }

    /// Only a count of what is new can stand beside its name.
    #[test]
    fn a_number_in_the_name_of_a_chat_tells_it_from_the_others() {
        for (chat, title, open) in [
            ("Agent 2", "Agent 3", false),
            ("Agent 2", "Agent", false),
            ("Agent", "Agent 2", false),
            ("+1 555 0100", "+1 555 0101", false),
            ("+1 555 0100", "+1 555 0100", true),
            ("Agent 2", "agent  2", true),
            ("Agent 2", "(3) Agent 2", true),
            ("Agent 2", "Agent 2 [99+]", true),
        ] {
            let mut room = Room::new(Room::chat());
            room.hands.chat = Some(("Chat".into(), chat.into()));
            let heading = part("Heading", title, &[]);
            room.change(|app| app.windows[0].kids.push(heading));
            let seen = room.hands.look(Read::Full, 200);
            assert_eq!(seen.is_ok(), open, "{chat}, while {title} is open");
        }
    }

    /// Each window of some apps is called like the app, whatever chat is open.
    #[test]
    fn the_name_of_the_app_is_not_the_name_of_a_chat() {
        let mut room = Room::new(Room::chat());
        room.hands.chat = Some(("Chat".into(), "Chat".into()));
        let why = room.talk("Chat", "One.").unwrap_err().to_string();
        assert_eq!(why, "Open the chat Chat in Chat.");
        let heading = part("Heading", "Chat", &[]);
        room.change(|app| app.windows[0].kids.push(heading));
        assert_eq!(room.talk("Chat", "One.").unwrap()["reply"], "On it.");
    }

    /// Send was pressed, and the words still stand in their field.
    #[test]
    fn what_the_app_did_not_take_was_not_sent() {
        let mut room = Room::new(Room::chat());
        room.change(|app| app.deaf = true);
        let why = room.talk("Chat", "One.").unwrap_err().to_string();
        assert!(why.contains("Chat did not take the message"), "{why}");
        assert_eq!(room.went("One."), Some(Some(false)));
        // Nothing of it is in the way of the person or of the next message.
        assert_eq!(room.holds(), "");
        assert_eq!(
            room.log(),
            ["Text Message: One.", "Press Send", "Text Message: "]
        );
        room.change(|app| app.deaf = false);
        assert_eq!(room.talk("Chat", "Two.").unwrap()["reply"], "On it.");
        assert_eq!(room.talk("Chat", "One.").unwrap()["reply"], "On it.");
    }

    /// It takes the message and answers nothing for longer than a press waits.
    #[test]
    fn an_app_that_is_busy_after_send_still_took_the_message() {
        let mut room = Room::new(Room::chat());
        room.change(|app| app.busy = super::super::SLOW + Duration::from_millis(1500));
        assert_eq!(room.talk("Chat", "One.").unwrap()["reply"], "On it.");
        assert_eq!(room.went("One."), Some(Some(true)));
        assert_eq!(room.log(), ["Text Message: One.", "Press Send"]);
    }

    #[test]
    fn a_message_that_the_field_cuts_is_not_sent() {
        let mut room = Room::new(Room::chat());
        room.change(|app| app.room = 36);
        let message = "Look at the check, but do not merge or release anything.";
        let why = room.talk("Chat", message).unwrap_err().to_string();
        assert!(why.contains("holds something else"), "{why}");
        assert_eq!(room.went(message), Some(Some(false)));
        assert_eq!(room.holds(), "");
        let sent = room.log().iter().any(|did| did == "Press Send");
        assert!(!sent, "{:?}", room.log());
    }

    #[test]
    fn a_message_goes_into_no_field_of_a_sign_in() {
        let mut page = Room::chat();
        page[0].kids = vec![field("Email", ""), part("Button", "Continue", &["Press"])];
        let mut room = Room::new(page);
        let why = room.talk("Chat", "One.").unwrap_err().to_string();
        assert!(why.contains("Nobody seems to be signed in"), "{why}");
        assert!(why.contains("Email"), "{why}");
        assert_eq!(room.log(), [""; 0]);
        assert_eq!(room.went("One."), None);
        // The field of a chat says what it is for, or a button beside it does.
        for (name, send) in [("Write a message…", false), ("How can I help?", true)] {
            let mut chat = Room::chat();
            chat[0].kids[0].name = name.into();
            if !send {
                chat[0].kids.remove(1);
            }
            let view = View::new(
                Look {
                    windows: chat,
                    ..Look::default()
                },
                200,
            );
            assert_eq!(super::field(&view, false).unwrap().part.name, name);
        }
    }

    /// An app speaks any language, and some fields have no name.
    #[test]
    fn the_only_field_is_one_of_a_sign_in_only_if_it_looks_like_that() {
        let page = |name: &str, button: &str| {
            let mut page = Room::chat();
            page[0].kids = vec![field(name, "")];
            if !button.is_empty() {
                page[0].kids.push(part("Button", button, &["Press"]));
            }
            page
        };
        for (name, button, takes) in [
            ("Nachricht", "", true),
            ("iMessage", "Senden", true),
            ("", "", true),
            ("", "Sign in", false),
            ("", "Continue with Google", false),
            ("E-mail address", "", false),
            ("Phone number", "", false),
            ("Telefonnummer", "", false),
            ("Username", "", false),
            ("Code", "", false),
            ("Codex", "", true),
        ] {
            let mut room = Room::new(page(name, button));
            let view = room.hands.look(Read::Full, 200).unwrap();
            let found = super::field(&view, false);
            assert_eq!(found.is_ok(), takes, "{name:?} beside {button:?}");
        }
        // In the chat that the pool names, somebody is signed in.
        let mut room = Room::new(page("Code", "Continue"));
        room.hands.chat = Some(("Chat".into(), "Agent".into()));
        let heading = part("Heading", "Agent", &[]);
        room.change(|app| app.windows[0].kids.push(heading));
        let view = room.hands.look(Read::Full, 200).unwrap();
        assert!(super::field(&view, false).is_ok());
    }

    #[test]
    fn only_a_button_that_sends_a_message_is_pressed() {
        let send = |room: &Room, name: &str, disabled| {
            let send = Part {
                disabled,
                ..part("Button", name, &["Press"])
            };
            room.change(|app| app.windows[0].kids[1] = send);
        };
        let mut room = Room::new(Room::chat());
        for (name, does) in [
            ("Send message", "Press Send message"),
            ("Send (Enter)", "Press Send (Enter)"),
            ("Send a gift", "Confirm Message"),
        ] {
            send(&room, name, false);
            assert_eq!(room.talk("Chat", name).unwrap()["reply"], "On it.");
            assert_eq!(room.log().last().unwrap(), does);
        }

        // Return is of no use on a page, in a field that only takes text, or while Send is off.
        let mut page = Room::chat();
        page[0].kids = vec![Part {
            kids: std::mem::take(&mut page[0].kids),
            ..part("WebArea", "Chat", &[])
        }];
        page[0].kids[0].kids.remove(1);
        let mut mute = Room::chat();
        mute[0].kids.remove(1);
        mute[0].kids[0].does.clear();
        let mut off = Room::chat();
        off[0].kids[1].disabled = true;
        for windows in [page, mute, off] {
            let mut room = Room::new(windows);
            let why = room.talk("Chat", "One.").unwrap_err().to_string();
            assert!(why.contains("no Send button that can be pressed"), "{why}");
            assert_eq!(room.went("One."), Some(Some(false)));
            assert_eq!(room.log(), ["Text Message: One.", "Text Message: "]);
        }
    }

    /// A chat shows each paragraph by itself, and below them when it was sent.
    #[test]
    fn what_spool_wrote_and_when_is_no_answer() {
        let mut room = Room::new(Room::chat());
        room.change(|app| app.parts = true);
        let message = "This is Spool.\n\nPlease take issue 12.\nhttps://example.com/12";
        room.change(|app| app.reply = String::new());
        let why = room.talk("Chat", message).unwrap_err().to_string();
        assert_eq!(why, "The teammate did not answer.");
        let answer = |text: &str| Part {
            value: Some(text.into()),
            ..part("StaticText", "", &[])
        };
        room.change(|app| app.windows[0].kids.push(answer("Taken.\n\n14")));
        assert_eq!(room.talk("Chat", message).unwrap()["reply"], "Taken.\n\n14");

        for line in ["12:41", "Read 12:41 PM", "Sent", "5m ago", "Just now"] {
            assert!(stamp(line), "{line}");
        }
        for line in ["14", "2 days", "Sent.", "It is 12:41", "Not delivered"] {
            assert!(!stamp(line), "{line}");
        }
    }

    /// An app says once below a message when it was sent and how it is.
    #[test]
    fn a_time_can_be_the_whole_answer() {
        for (parts, reply) in [
            (true, "14:30"),
            (true, "Today"),
            (true, "Sent"),
            (false, "At 14:30."),
        ] {
            let mut room = Room::new(Room::chat());
            room.change(|app| (app.parts, app.reply) = (parts, reply.into()));
            let job = room.talk("Chat", "When does it go out?").unwrap();
            assert_eq!(job["reply"], reply);
        }
        for (lines, reply) in [
            (&["One.", "12:41", "Delivered"][..], ""),
            (&["Today 12:41", "One.", "Read 12:42 PM"], ""),
            (&["One.", "12:41", "Today 12:41", "One.", "Sent"], ""),
            (&["One.", "12:41", "It is out.", "12:42"], "It is out."),
        ] {
            let text = |line: &&str| Part {
                value: Some((*line).into()),
                ..part("StaticText", "", &[])
            };
            let look = Look {
                windows: vec![Part {
                    kids: lines.iter().map(text).collect(),
                    ..part("Window", "Chat", &[])
                }],
                ..Look::default()
            };
            assert_eq!(reply_of(&[], &View::new(look, 200), "One."), reply);
        }
    }

    #[test]
    fn a_reply_that_appears_twice_is_kept_once() {
        let mut room = Room::new(Room::chat());
        room.app.0.lock().unwrap().twice = true;
        let job = room.talk("Chat", "Hello.").unwrap();
        assert_eq!(job["reply"], "On it.");
    }

    #[test]
    fn an_answer_in_words_that_stood_there_before_is_heard() {
        let mut room = Room::new(Room::chat());
        assert_eq!(room.talk("Chat", "One.").unwrap()["reply"], "On it.");
        assert_eq!(room.talk("Chat", "Two.").unwrap()["reply"], "On it.");
    }

    #[test]
    fn an_answer_that_came_too_late_is_read_the_next_time() {
        let mut room = Room::new(Room::chat());
        room.app.0.lock().unwrap().reply = String::new();
        let error = room.talk("Chat", "One.").unwrap_err();
        assert_eq!(error.to_string(), "The teammate did not answer.");
        let answer = Part {
            value: Some("Done.".into()),
            ..part("StaticText", "", &[])
        };
        room.app.0.lock().unwrap().windows[0].kids.push(answer);
        assert_eq!(room.talk("Chat", "One.").unwrap()["reply"], "Done.");
        assert_eq!(room.log(), ["Text Message: One.", "Press Send"]);
    }

    #[test]
    fn an_answer_that_is_still_written_is_read_to_its_end() {
        let mut room = Room::new(Room::chat());
        room.app.0.lock().unwrap().later = vec!["Thinking…", "Thinking…", "The", "The check."];
        assert_eq!(room.talk("Chat", "Why?").unwrap()["reply"], "The check.");
    }

    /// It writes for longer than anybody waits here.
    #[test]
    fn what_a_teammate_shows_while_it_works_is_no_answer() {
        for (shows, stop) in [("Working on it…", false), ("I look at the check.", true)] {
            let mut room = Room::new(Room::chat());
            room.app.0.lock().unwrap().reply = shows.into();
            room.app.0.lock().unwrap().stop = stop;
            let job = room.talk("Chat", "Why?").unwrap();
            assert_eq!(job["status"], "held", "{job}");
            assert_eq!(job["reply"], shows);
            assert!(job["why"].as_str().unwrap().contains("still at its answer"));

            {
                let app = &mut *room.app.0.lock().unwrap();
                app.stop = false;
                let mut said = app.windows[0].kids.iter_mut();
                let last = said.rfind(|p| p.role == "StaticText").unwrap();
                last.value = Some("It fails in line 12.".into());
            }
            let job = room.talk("Chat", "Why?").unwrap();
            assert_eq!(job["status"], "verified", "{job}");
            assert_eq!(job["reply"], "It fails in line 12.");
            assert_eq!(room.log(), ["Text Message: Why?", "Press Send"]);
        }
    }

    #[test]
    fn a_message_that_a_person_began_to_write_is_left_alone() {
        let mut room = Room::new(Room::chat());
        let write = |room: &Room, text: &str| {
            room.app.0.lock().unwrap().windows[0].kids[0].value = Some(text.into());
        };
        write(&room, "A long letter that nobody sent");
        let error = room.talk("Chat", "Hello.").unwrap_err().to_string();
        assert!(error.contains("somebody began to write"), "{error}");
        assert!(room.log().is_empty(), "{:?}", room.log());
        let went = went_out(&room.state, "duet", "Chat", "Hello.");
        assert_ne!(went, Some(Some(true)));

        // An empty field can show its name, or hold what nobody sees.
        for empty in ["Message", "\u{feff}\n"] {
            write(&room, empty);
            assert_eq!(room.talk("Chat", empty).unwrap()["reply"], "On it.");
        }

        // What Spool could not send stands there too, and it is Spool's own.
        let send = part("Button", "Send", &["Press"]);
        room.app.0.lock().unwrap().windows[0].kids.push(send);
        room.talk("Chat", "One\nmore.").unwrap_err();
        room.app.0.lock().unwrap().windows[0].kids.pop();
        write(&room, "One more.");
        assert_eq!(room.talk("Chat", "Hello.").unwrap()["reply"], "On it.");
    }

    #[test]
    fn the_name_of_an_app_in_other_letters_is_no_other_message() {
        let mut room = Room::new(Room::chat());
        let first = room.talk("Chat", "Hello.").unwrap();
        assert_eq!(room.talk("chat", "Hello.").unwrap()["id"], first["id"]);
        assert_eq!(room.log().len(), 2, "{:?}", room.log());
        let went = |app| went_out(&room.state, "duet", app, "Hello.");
        assert_eq!(went("CHAT"), Some(Some(true)));
        forget(&room.state, "duet", "chat", "Hello.").unwrap();
        assert_eq!(went("Chat"), None);
    }

    #[test]
    fn a_message_that_was_not_sent_can_be_sent_later() {
        let mut windows = Room::chat();
        let send = part("Button", "Send", &["Press"]);
        windows[0].kids.push(send);
        let mut room = Room::new(windows);
        let error = room.talk("Chat", "Hello.").unwrap_err().to_string();
        assert!(error.contains("more than one Send button"), "{error}");
        room.app.0.lock().unwrap().windows[0].kids.pop();
        assert_eq!(room.talk("Chat", "Hello.").unwrap()["reply"], "On it.");
    }

    #[test]
    fn two_windows_stop_the_talk_before_anything_is_written() {
        let mut windows = Room::chat();
        windows.push(Part {
            window: 2,
            kids: vec![field("Message", "")],
            ..part("Window", "Other", &["Raise"])
        });
        let mut room = Room::new(windows);
        let why = room.talk("Chat", "Hello.").unwrap_err().to_string();
        assert!(why.contains("2 windows"), "{why}");
        assert!(room.log().is_empty(), "{:?}", room.log());
        assert!(!room.state.join(FILE).exists());
    }

    #[test]
    fn an_app_the_pool_has_not_allowed_is_never_written() {
        let mut room = Room::new(Room::chat());
        let why = room.talk("Other", "Hello.").unwrap_err().to_string();
        assert!(why.contains("not one of your apps"), "{why}");
        assert!(room.log().is_empty(), "{:?}", room.log());
    }

    #[test]
    fn a_talk_opens_the_app_in_the_background_when_it_has_no_window() {
        let mut room = Room::new(vec![]);
        let job = room.talk("Chat", "Please look at the check.").unwrap();
        assert_eq!(job["status"], "verified");
        assert_eq!(job["reply"], "On it.");
        assert_eq!(
            room.log(),
            [
                "Start hidden",
                "Text Message: Please look at the check.",
                "Press Send"
            ]
        );
    }

    #[test]
    fn a_talk_starts_a_closed_app_in_the_background() {
        let mut room = Room::new(vec![]);
        room.app.0.lock().unwrap().running = false;
        let job = room.talk("Chat", "Hello.").unwrap();
        assert_eq!(job["status"], "verified");
        assert!(
            room.log().iter().any(|line| line == "Start hidden"),
            "{:?}",
            room.log()
        );
        assert!(
            room.log().iter().all(|line| line != "Start shown"),
            "{:?}",
            room.log()
        );
    }
}
