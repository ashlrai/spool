//! `spool activity` for a person at a terminal: the factory as a picture of characters
//! that goes on while agents work. It is drawn in `characters`. Here are the facts it
//! shows, the colors, and how little of it is written again.
use crate::{
    Permissions, activity,
    characters::{Account, Cell, End, HALF, Hue, Scene, Thread, draw, moves},
    overview, show,
    spec::{Map, Pool, read},
    terminal::{Filled, size},
    trace::many,
};
use anyhow::Result;
use serde_json::Value;
use std::{
    collections::BTreeSet,
    env,
    fmt::Write as _,
    fs::{self, File},
    io::{IsTerminal, Read, Seek, SeekFrom, Write, stdin, stdout},
    path::Path,
    sync::mpsc::{RecvTimeoutError, Sender, channel},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// Time between two pictures. A thread moves less than a dot in it.
const FRAME: Duration = Duration::from_millis(66);
/// How often a picture that stands still looks whether the window has another size.
const STILL: Duration = Duration::from_millis(250);
/// The picture is this many seconds behind, so that whatever happened is known when
/// its moment comes, and nothing jumps.
const BEHIND: f64 = 6.0;
/// The longest time between two readings. It has to be shorter than that.
const PAUSE: Duration = Duration::from_secs(5);
/// Limits and names change seldom and take longer to read.
const ACCOUNTS: Duration = Duration::from_secs(60);

/// Whether a person looks at this. An agent can have a terminal too, and would wait
/// for the end of a picture that has none.
pub(crate) fn watched() -> bool {
    stdin().is_terminal() && stdout().is_terminal() && person(|name| env::var(name).ok())
}

fn person(get: impl Fn(&str) -> Option<String>) -> bool {
    let agents = [
        "CLAUDECODE",
        "CODEX_SANDBOX",
        "CODEX_THREAD_ID",
        "GEMINI_CLI",
        "CURSOR_AGENT",
        "AI_AGENT",
    ];
    let dumb = get("TERM").map_or(cfg!(unix), |term| term.is_empty() || term == "dumb");
    !dumb && !agents.iter().any(|name| get(name).is_some())
}

/// Whether the terminal is likely to have the signs made of dots.
fn dots(get: impl Fn(&str) -> Option<String>) -> bool {
    let set = |name: &&str| get(name).filter(|value| !value.is_empty());
    let words = ["LC_ALL", "LC_CTYPE", "LANG"].iter().find_map(set);
    let words = words.map(|words| words.to_lowercase().replace('-', ""));
    words.is_none_or(|words| words.contains("utf8")) && get("TERM").as_deref() != Some("linux")
}

/// How many colors the terminal has.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Colors {
    None,
    Few,
    Many,
    All,
}

fn colors(get: impl Fn(&str) -> Option<String>) -> Colors {
    let has = |name: &str, words: &[&str]| {
        let value = get(name).unwrap_or_default();
        words.iter().any(|word| value.contains(word))
    };
    if get("NO_COLOR").is_some_and(|value| !value.is_empty()) {
        Colors::None
    } else if has("COLORTERM", &["truecolor", "24bit"])
        || has("TERM", &["direct"])
        || get("WT_SESSION").is_some()
    {
        Colors::All
    } else if has("TERM", &["256color"]) {
        Colors::Many
    } else {
        Colors::Few
    }
}

type Rgb = [u8; 3];

/// A hue on a dark and on a light background, and the closest of the sixteen colors
/// that every terminal has. The marks of the makers say which are theirs.
fn hue(hue: Hue) -> (Rgb, Rgb, [&'static str; 2]) {
    match hue {
        Hue::Ink => ([0xf2, 0xf4, 0xfa], [0x17, 0x1a, 0x3d], ["39", "39"]),
        Hue::Soft => ([0x9a, 0xa0, 0xb4], [0x5c, 0x62, 0x7a], ["37", "90"]),
        Hue::Dye => ([0xa2, 0xaf, 0xff], [0x3f, 0x4b, 0xd1], ["94", "34"]),
        Hue::Bad => ([0xf0, 0x7a, 0x6a], [0xc2, 0x3b, 0x2c], ["91", "31"]),
        Hue::Wood => ([0xb9, 0xbd, 0xd6], [0x6b, 0x70, 0x92], ["37", "90"]),
        Hue::Claude => ([0xe8, 0x85, 0x63], [0xc9, 0x5c, 0x38], ["33", "33"]),
        Hue::Anthropic => ([0xc9, 0x93, 0x7b], [0xa0, 0x68, 0x50], ["33", "33"]),
        Hue::Google => ([0x5b, 0x9b, 0xff], [0x2a, 0x72, 0xe0], ["96", "36"]),
        Hue::Codex => ([0x9a, 0x8f, 0xff], [0x6a, 0x5f, 0xe8], ["95", "35"]),
        Hue::OpenAi => ([0x2b, 0xbd, 0x92], [0x0c, 0x8a, 0x68], ["92", "32"]),
        Hue::Devin => ([0x2f, 0xc9, 0xaa], [0x0e, 0x8c, 0x74], ["92", "32"]),
    }
}

/// The color of a thread, from the mark of its account.
fn thread_hue(mark: &str) -> Hue {
    match mark {
        "claude" | "claude-code" | "claude-duet" => Hue::Claude,
        "anthropic" => Hue::Anthropic,
        "gemini" | "antigravity" => Hue::Google,
        "codex" => Hue::Codex,
        "openai" => Hue::OpenAi,
        "devin" => Hue::Devin,
        _ => Hue::Soft,
    }
}

/// What to write before a sign, for every hue and light.
struct Palette(Vec<String>);

impl Palette {
    fn new(colors: Colors, back: Rgb) -> Self {
        let light = back.iter().map(|c| u32::from(*c)).sum::<u32>() > 382;
        let code = |of: Hue, step: u8| {
            let (dark, bright, few) = hue(of);
            // Fainter is closer to the background, but never lost in it.
            let part = 0.2 + 0.1 * f64::from(step);
            let full = if light { bright } else { dark };
            let mix = |i: usize| {
                let back = f64::from(back[i]);
                (back + (f64::from(full[i]) - back) * part).round() as u8
            };
            match colors {
                Colors::None => String::new(),
                Colors::Few => format!(
                    "\x1b[{};{}m",
                    if step < 4 { "2" } else { "22" },
                    few[usize::from(light)]
                ),
                Colors::Many => format!("\x1b[38;5;{}m", nearest([mix(0), mix(1), mix(2)])),
                Colors::All => format!("\x1b[38;2;{};{};{}m", mix(0), mix(1), mix(2)),
            }
        };
        let all = Hue::ALL
            .iter()
            .flat_map(|of| (0..9).map(move |step| (*of, step)));
        Self(all.map(|(of, step)| code(of, step)).collect())
    }

    fn of(&self, cell: Cell) -> &str {
        &self.0[cell.hue as usize * 9 + usize::from(cell.light)]
    }
}

/// The closest of 256 colors: a cube of six steps, and grays.
fn nearest(color: Rgb) -> u8 {
    const STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let far = |a: Rgb| -> u32 {
        a.iter()
            .zip(color)
            .map(|(a, b)| u32::from(a.abs_diff(b)).pow(2))
            .sum()
    };
    let step = |c: u8| (0..6).min_by_key(|i| STEPS[*i].abs_diff(c)).unwrap_or(0);
    let cube = color.map(step);
    let mean = color.iter().map(|c| u32::from(*c)).sum::<u32>() / 3;
    let gray = (mean.saturating_sub(3) / 10).min(23) as u8;
    if far([8 + 10 * gray; 3]) < far(cube.map(|i| STEPS[i])) {
        232 + gray
    } else {
        (16 + 36 * cube[0] + 6 * cube[1] + cube[2]) as u8
    }
}

/// What to write so that a terminal with one picture shows the next: only the signs
/// that are different.
fn changes(before: &[Cell], after: &[Cell], w: usize, palette: &Palette) -> String {
    let (mut out, mut at, mut color) = (String::new(), usize::MAX, "");
    let same = |i: usize| before.get(i) == after.get(i);
    let half = |i: usize| after.get(i).is_some_and(|cell| cell.sign == HALF);
    for (i, cell) in after.iter().enumerate() {
        // The terminal has written it with the letter before.
        if half(i) || same(i) && (same(i + 1) || !half(i + 1)) {
            continue;
        }
        if at != i || i % w == 0 {
            let _ = write!(out, "\x1b[{};{}H", i / w + 1, i % w + 1);
        }
        let own = palette.of(*cell);
        if cell.sign != ' ' && own != color {
            out += own;
            color = own;
        }
        out.push(cell.sign);
        at = i + 1 + usize::from(half(i + 1));
    }
    out
}

/// The letters of a name, and none that steers a terminal.
fn safe(text: &str) -> String {
    let known = |c: char| c < '\u{1100}' || show::places(c) == 2;
    let fits = |c: char| c == ' ' || c.is_ascii_graphic() || known(c) && c.is_alphanumeric();
    text.replace(|c| !fits(c), "?")
}

/// The accounts that work here, and which of them a worker belongs to.
fn accounts(state: &Path, path: &Path) -> Result<(Vec<Account>, Map<usize>)> {
    let pool: Pool = read(path)?;
    pool.validate()?;
    let allowed = Permissions {
        all_in: true,
        ..Permissions::default()
    };
    let now = overview::cached(&pool, state, &allowed)?;
    Ok(rows(&now["accounts"]))
}

fn rows(accounts: &Value) -> (Vec<Account>, Map<usize>) {
    let (mut found, mut homes) = (vec![], Map::new());
    for row in accounts.as_array().into_iter().flatten() {
        let workers: Vec<_> = row["workers"].as_array().into_iter().flatten().collect();
        if workers.is_empty() {
            continue;
        }
        for worker in workers {
            homes.insert(worker.as_str().unwrap_or_default().to_owned(), found.len());
        }
        let limits = row["limits"].as_array().map_or(&[][..], Vec::as_slice);
        let tightest = limits.iter().find(|limit| limit["tightest"] == true);
        // One that was read too long ago does not say what is left now.
        let now = tightest.filter(|limit| limit["state"] != "old");
        let left = now.and_then(|limit| limit["percent_left"].as_f64());
        let (left, says) = match left {
            Some(left) if left > 0.0 => (Some(left / 100.0), format!("{}% left", left.ceil())),
            Some(_) => (Some(0.0), "used up".into()),
            None if limits.is_empty() => (Some(1.0), "no limit".into()),
            None => (None, "not read".into()),
        };
        found.push(Account {
            name: safe(row["name"].as_str().unwrap_or_default()),
            hue: thread_hue(row["mark"].as_str().unwrap_or_default()),
            left,
            says,
        });
    }
    (found, homes)
}

/// When the agent of an open call began its latest steps.
fn steps(run: &Path, worker: &str, start: f64) -> Vec<f64> {
    let find = || -> Option<Vec<f64>> {
        let end = format!("-{worker}.jsonl");
        let calls = fs::read_dir(run.join("steps")).ok()?.flatten();
        // The number of the call comes first.
        let last = calls.filter_map(|file| {
            let name = file.file_name().into_string().ok()?;
            Some((name.strip_suffix(&end)?.parse::<usize>().ok()?, file.path()))
        });
        let mut file = File::open(last.max()?.1).ok()?;
        let long = file.metadata().ok()?.len();
        file.seek(SeekFrom::Start(long.saturating_sub(4096))).ok()?;
        let mut raw = vec![];
        file.take(8192).read_to_end(&mut raw).ok()?;
        let raw = String::from_utf8_lossy(&raw).into_owned();
        let at = |line: &str| serde_json::from_str::<Value>(line).ok()?["at"].as_u64();
        Some(
            raw.lines()
                .filter_map(at)
                .map(|at| start + at as f64 / 1000.0)
                .collect(),
        )
    };
    find().unwrap_or_default()
}

/// A thread for each job, and what the last line says.
fn scene(report: &Value, accounts: &Accounts, state: &Path, minutes: u32) -> Scene {
    let (known, homes) = accounts;
    let mut scene = Scene {
        accounts: known.clone(),
        span: f64::from(minutes) * 60.0,
        ..Scene::default()
    };
    let mut homes = homes.clone();
    let mut tally = Tally {
        more: report["truncated"] == true,
        ..Tally::default()
    };
    let runs = report["runs"].as_array().into_iter().flatten();
    for run in runs {
        let calls: Vec<&Value> = run["calls"].as_array().into_iter().flatten().collect();
        tally.add(run, &calls);
        let Some(last) = calls.last() else { continue };
        let time = |value: &Value| value.as_f64().unwrap_or(0.0);
        let id = run["run"].as_str().unwrap_or_default();
        let open: Vec<&&Value> = calls.iter().filter(|call| call["end"].is_null()).collect();
        let marks = run["marks"].as_array().into_iter().flatten();
        let over = calls.iter().map(|call| time(&call["end"]));
        let over = over
            .chain(marks.map(|mark| time(&mark["at"])))
            .fold(0.0, f64::max);
        let end = match run["status"].as_str() {
            Some("running") => None,
            Some("verified") => Some((over, End::Passed)),
            Some("failed") => Some((over, End::Failed)),
            _ => Some((over, End::Left)),
        };
        let rests = end.is_none() && open.is_empty();
        for call in if open.is_empty() || end.is_some() {
            vec![last]
        } else {
            open
        } {
            let worker = call["worker"].as_str().unwrap_or_default();
            let account = *homes.entry(worker.to_owned()).or_insert_with(|| {
                // The pool does not have it any more.
                scene.accounts.push(Account {
                    name: safe(worker),
                    hue: Hue::Soft,
                    left: None,
                    says: String::new(),
                });
                scene.accounts.len() - 1
            });
            // The same agent goes on after a check.
            let own = calls
                .iter()
                .filter(|other| other["worker"] == call["worker"]);
            let start = own
                .map(|call| time(&call["start"]))
                .fold(f64::MAX, f64::min);
            let steps = if end.is_none() && !rests {
                steps(&state.join("runs").join(id), worker, time(&call["start"]))
            } else {
                vec![]
            };
            scene.threads.push(Thread {
                account,
                name: safe(run["job"].as_str().unwrap_or(id)),
                start,
                end,
                rests,
                steps,
            });
        }
    }
    scene.says = says(&tally, minutes);
    scene
}

/// What the last line of the picture counts. Not every job has a thread: one can have passed
/// just now whose agent ended long before.
#[derive(Default)]
struct Tally {
    agents: BTreeSet<String>,
    calls: u64,
    checks: u64,
    passed: u64,
    failed: u64,
    /// There were more than anybody looked at.
    more: bool,
}

impl Tally {
    fn add(&mut self, run: &Value, calls: &[&Value]) {
        // Whoever asked the leader something gave nobody a job.
        let job = run["lead"] != true;
        let open = calls.iter().filter(|call| call["end"].is_null());
        let some = !calls.is_empty() || run["marks"].as_array().is_some_and(|m| !m.is_empty());
        // Of a job that was split only the whole counts.
        let counts = job && some && run["piece_of"].is_null();
        match run["status"].as_str() {
            Some("running") => {
                let agents = open.filter_map(|call| call["worker"].as_str());
                let before = self.calls;
                for agent in agents {
                    self.calls += 1;
                    self.agents.insert(agent.into());
                }
                self.checks += u64::from(job && before == self.calls && !calls.is_empty());
            }
            Some("verified") => self.passed += u64::from(counts),
            Some("failed") => self.failed += u64::from(counts),
            _ => {}
        }
    }
}

fn says(all: &Tally, minutes: u32) -> String {
    let agents = all.agents.len() as u64;
    let mut out = match agents {
        0 => "No agent at work".into(),
        n => many(n, "agent") + " at work",
    };
    if all.calls > agents {
        _ = write!(out, " on {}", many(all.calls, "call"));
    }
    match all.checks {
        0 => {}
        1 => out += ", 1 job at its checks",
        n => _ = write!(out, ", {n} jobs at their checks"),
    }
    let (passed, failed) = (all.passed, all.failed);
    let least = if all.more { "at least " } else { "" };
    let span = match minutes {
        60 => "hour".into(),
        1440 => "day".into(),
        n if n % 60 == 0 => many((n / 60).into(), "hour"),
        n => many(n.into(), "minute"),
    };
    match (passed, failed) {
        (0, 0) => _ = write!(out, ", nothing came out in the last {span}"),
        (n, 0) => _ = write!(out, ", {least}{} passed in the last {span}", many(n, "job")),
        (0, n) => _ = write!(out, ", {least}{} failed in the last {span}", many(n, "job")),
        (n, m) => {
            _ = write!(
                out,
                ", {least}{} passed and {m} failed in the last {span}",
                many(n, "job")
            )
        }
    }
    out
}

type Accounts = (Vec<Account>, Map<usize>);

enum Event {
    Leave,
    /// The color of the background.
    Back(Rgb),
    Scene(Box<Scene>),
}

/// What came from the keyboard. A terminal answers the question about its background
/// there too, as in `ESC ] 11 ; rgb : 1717 / 1919 / 1e1e`.
fn heard(raw: &[u8]) -> Option<Event> {
    let text = String::from_utf8_lossy(raw);
    if let Some((_, color)) = text.split_once("]11;rgb:") {
        let mut parts = color.split(['/', '\x07', '\x1b']);
        let mut part = || u8::from_str_radix(parts.next()?.get(..2)?, 16).ok();
        return Some(Event::Back([part()?, part()?, part()?]));
    }
    // An arrow or another key with a longer code.
    if text.starts_with('\x1b') && text.len() > 1 {
        return None;
    }
    text.contains(['q', 'Q', '\x03']).then_some(Event::Leave)
}

fn clock() -> f64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.unwrap_or_default().as_secs_f64()
}

fn look(state: &Path, accounts: &Accounts, minutes: u32) -> Result<Scene> {
    let options = activity::Options {
        minutes,
        all: true,
        still: false,
    };
    let report = activity::run(state, &options)?;
    let mut scene = scene(&report, accounts, state, minutes);
    scene.dots = dots(|name| env::var(name).ok());
    Ok(scene)
}

/// Reads again and again, but never spends more than a fiftieth of its time on it.
fn follow(state: &Path, path: &Path, minutes: u32, to: &Sender<Event>) {
    let (mut known, mut read): (Accounts, _) = (Default::default(), None::<Instant>);
    loop {
        let began = Instant::now();
        if read.is_none_or(|at| at.elapsed() > ACCOUNTS) {
            // A folder without a factory has runs all the same.
            known = accounts(state, path).unwrap_or(known);
            read = Some(Instant::now());
        }
        if let Ok(scene) = look(state, &known, minutes)
            && to.send(Event::Scene(Box::new(scene))).is_err()
        {
            return;
        }
        thread::sleep((began.elapsed() * 50).clamp(Duration::from_secs(2), PAUSE));
    }
}

/// One picture of right now, for a file or to keep.
pub(crate) fn still(state: &Path, path: &Path, minutes: u32) -> Result<()> {
    let known = accounts(state, path).unwrap_or_default();
    let scene = look(state, &known, minutes)?;
    let (w, h) = size().map_or((120, 36), |(w, h)| (w, h.saturating_sub(2).clamp(14, 60)));
    let depth = if stdout().is_terminal() {
        colors(|name| env::var(name).ok())
    } else {
        Colors::None
    };
    let palette = Palette::new(depth, DARK);
    let mut out = String::new();
    for row in draw(&scene, clock(), w, h).chunks(w) {
        let long = row
            .iter()
            .rposition(|cell| cell.sign != ' ')
            .map_or(0, |at| at + 1);
        let mut color = "";
        for cell in row[..long].iter().filter(|cell| cell.sign != HALF) {
            let own = palette.of(*cell);
            if cell.sign != ' ' && own != color {
                out += own;
                color = own;
            }
            out.push(cell.sign);
        }
        out += if color.is_empty() { "\n" } else { "\x1b[0m\n" };
    }
    stdout().lock().write_all(out.as_bytes())?;
    Ok(())
}

const DARK: Rgb = [0x17, 0x19, 0x1e];

/// Shows the picture until somebody presses q. False where the terminal cannot.
pub(crate) fn watch(state: &Path, path: &Path, minutes: u32) -> bool {
    let Some(filled) = Filled::new() else {
        return false;
    };
    let (send, events) = channel();
    let keys = send.clone();
    thread::spawn(move || {
        let mut raw = [0; 256];
        while let Ok(long @ 1..) = stdin().read(&mut raw) {
            if heard(&raw[..long]).is_some_and(|event| keys.send(event).is_err()) {
                return;
            }
        }
    });
    let (from, pool) = (state.to_owned(), path.to_owned());
    thread::spawn(move || follow(&from, &pool, minutes, &send));

    let depth = colors(|name| env::var(name).ok());
    let mut palette = Palette::new(depth, DARK);
    let mut scene: Option<Box<Scene>> = None;
    let (mut before, mut shown, mut new) = (vec![], (0, 0), false);
    let mut next = Instant::now();
    loop {
        match events.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Ok(Event::Leave) => break,
            Ok(Event::Back(back)) => {
                palette = Palette::new(depth, back);
                before.clear();
                new = true;
                continue;
            }
            Ok(Event::Scene(told)) => {
                scene = Some(told);
                new = true;
                continue;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        let now = clock() - BEHIND;
        let moving = scene.as_ref().is_some_and(|scene| moves(scene, now));
        next = Instant::now() + if moving { FRAME } else { STILL };
        let window = size().unwrap_or((100, 30));
        if !moving && !new && window == shown {
            continue;
        }
        let clear = window != shown || before.is_empty();
        if clear {
            before.clear();
            shown = window;
        }
        new = false;
        let mut waits = Scene {
            says: "Reading what the agents do".into(),
            ..Scene::default()
        };
        let scene = scene.as_deref_mut().unwrap_or(&mut waits);
        scene.hint = "q leaves".into();
        let after = draw(scene, now, window.0, window.1);
        let out = changes(&before, &after, window.0, &palette);
        before = after;
        if out.is_empty() {
            continue;
        }
        // A terminal that knows the first and the last shows all of it at once.
        let clear = if clear { "\x1b[0m\x1b[2J" } else { "" };
        let out = format!("\x1b[?2026h{clear}{out}\x1b[?2026l");
        let mut to = stdout().lock();
        if to
            .write_all(out.as_bytes())
            .and_then(|()| to.flush())
            .is_err()
        {
            break;
        }
    }
    drop(filled);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn of<'a>(set: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        |name| {
            let found = set.iter().find(|(key, _)| *key == name)?;
            Some(found.1.into())
        }
    }

    #[test]
    fn a_picture_is_for_a_person() {
        assert!(person(of(&[("TERM", "xterm-256color")])));
        assert!(!person(of(&[("TERM", "dumb")])));
        assert!(!person(of(&[("TERM", "xterm"), ("CLAUDECODE", "1")])));
    }

    #[test]
    fn a_terminal_gets_the_colors_and_signs_it_has() {
        for (set, expected) in [
            (
                &[("TERM", "xterm-256color"), ("COLORTERM", "truecolor")][..],
                Colors::All,
            ),
            (&[("TERM", "xterm-256color")], Colors::Many),
            (&[("TERM", "xterm")], Colors::Few),
            (
                &[("COLORTERM", "truecolor"), ("NO_COLOR", "1")],
                Colors::None,
            ),
            (&[("TERM", "xterm"), ("NO_COLOR", "")], Colors::Few),
        ] {
            assert_eq!(colors(of(set)), expected, "{set:?}");
        }
        assert!(dots(of(&[("LANG", "en_US.UTF-8")])) && dots(of(&[])));
        assert!(!dots(of(&[("LC_ALL", "C"), ("LANG", "en_US.UTF-8")])));
        assert!(!dots(of(&[("TERM", "linux")])));
        assert_eq!(nearest([0xff, 0, 0]), 196);
        assert_eq!(nearest([0x80, 0x80, 0x80]), 244);
        let knot = Cell {
            sign: '@',
            hue: Hue::Dye,
            light: 8,
        };
        assert_eq!(
            Palette::new(Colors::All, DARK).of(knot),
            "\x1b[38;2;162;175;255m"
        );
        assert_eq!(
            Palette::new(Colors::All, [255; 3]).of(knot),
            "\x1b[38;2;63;75;209m"
        );
        assert_eq!(Palette::new(Colors::Few, DARK).of(knot), "\x1b[22;94m");
        assert_eq!(Palette::new(Colors::None, DARK).of(knot), "");
    }

    #[test]
    fn only_what_changed_is_written() {
        let palette = Palette::new(Colors::Few, DARK);
        let cells = |text: &str| -> Vec<Cell> {
            text.chars()
                .map(|sign| Cell {
                    sign,
                    hue: Hue::Ink,
                    light: 8,
                })
                .collect()
        };
        let (before, after) = (cells("abcdef"), cells("abXYeZ"));
        assert_eq!(changes(&before, &before, 3, &palette), "");
        // The third sign ends a row of three.
        assert_eq!(
            changes(&before, &after, 3, &palette),
            "\x1b[1;3H\x1b[22;39mX\x1b[2;1HY\x1b[2;3HZ"
        );
        assert_eq!(
            changes(&[], &after, 6, &palette),
            "\x1b[1;1H\x1b[22;39mabXYeZ"
        );
        // A letter that takes two places is written once, and again if only what stood
        // behind it is new.
        let (wide, over) = (cells("开\0ab"), cells("开xab"));
        let shown = "\x1b[1;1H\x1b[22;39m开";
        assert_eq!(changes(&[], &wide, 4, &palette), format!("{shown}ab"));
        assert_eq!(changes(&over, &wide, 4, &palette), shown);
        assert_eq!(changes(&wide, &wide, 4, &palette), "");
    }

    #[test]
    fn a_key_leaves_and_the_terminal_tells_its_background() {
        assert!(matches!(heard(b"q"), Some(Event::Leave)));
        assert!(heard(b"x").is_none() && heard(b"\x1b[A").is_none());
        let told = heard(b"\x1b]11;rgb:ffff/fefe/0a0a\x1b\\");
        assert!(matches!(told, Some(Event::Back([0xff, 0xfe, 0x0a]))));
        assert!(heard(b"\x1b]11;rgb:zz").is_none());
    }

    #[test]
    fn a_job_is_a_thread_of_its_account() {
        let accounts = rows(&json!([
            {"name":"Claude subscription","mark":"claude-code","workers":["claude","fable"],"limits":[
                {"percent_left":90.0},{"percent_left":8.5,"tightest":true}]},
            {"name":"Codex subscription","mark":"codex","workers":["codex"],"limits":[{"percent_left":0.0,"tightest":true}]},
            {"name":"Workshop\u{1b}[2J","mark":"ollama","workers":["mac"],"limits":[]},
            {"name":"Devin 开发","mark":"devin","workers":["devin"],
                "limits":[{"tightest":true,"percent_left":58.0,"state":"old"}]},
            {"name":"Nobody works here","mark":"openai","workers":[],"limits":[]}
        ]));
        let said: Vec<_> = accounts
            .0
            .iter()
            .map(|a| (a.name.as_str(), a.says.as_str(), a.left))
            .collect();
        assert_eq!(
            said,
            [
                ("Claude subscription", "9% left", Some(0.085)),
                ("Codex subscription", "used up", Some(0.0)),
                ("Workshop?[2J", "no limit", Some(1.0)),
                ("Devin 开发", "not read", None),
            ]
            .map(|(name, says, left)| (name, says, left))
        );

        let dir = tempfile::tempdir().unwrap();
        let kept = dir.path().join("runs/q-a/steps");
        fs::create_dir_all(&kept).unwrap();
        fs::write(kept.join("9-fable.jsonl"), "{\"n\":1,\"at\":1}\n").unwrap();
        fs::write(
            kept.join("12-fable.jsonl"),
            "{\"n\":1,\"at\":2500}\nnothing\n",
        )
        .unwrap();
        let call =
            |worker, start: u64, end: Option<u64>| json!({"worker":worker,"start":start,"end":end});
        let report = json!({"runs":[
            {"run":"q-a","job":"a","status":"running","marks":[],
                "calls":[call("fable",100,Some(200)),call("codex",210,Some(220)),call("fable",300,None)]},
            {"run":"q-b","job":"b","status":"running","marks":[],"calls":[call("mac",100,Some(200))]},
            {"run":"q-c","job":"c","status":"verified","marks":[{"at":260,"kind":"passed"}],"calls":[call("gone",100,Some(200))]},
            {"run":"d","status":"failed","marks":[],"calls":[call("codex",100,Some(200))]},
            {"run":"q-e","job":"e","status":"paused","marks":[],"calls":[call("codex",100,Some(200))]},
            {"run":"q-f","job":"f","status":"running","marks":[],"calls":[]},
            // Its agent ended before that hour, and only now its check passed.
            {"run":"q-g","job":"g","status":"verified","marks":[{"at":260,"kind":"passed"}],"calls":[]},
            // A smaller piece of another job, and a question to the leader.
            {"run":"q-h","job":"h","piece_of":"g","status":"verified","marks":[],"calls":[call("gone",100,Some(200))]},
            {"run":"lead-1","lead":true,"status":"verified","marks":[],"calls":[call("gone",100,Some(200))]}
        ]});
        let scene = scene(&report, &accounts, dir.path(), 60);
        let threads: Vec<_> = scene
            .threads
            .iter()
            .map(|t| (t.name.as_str(), t.account, t.start, t.end, t.rests))
            .collect();
        assert_eq!(
            threads,
            [
                ("a", 0, 100.0, None, false),
                ("b", 2, 100.0, None, true),
                ("c", 4, 100.0, Some((260.0, End::Passed)), false),
                ("d", 1, 100.0, Some((200.0, End::Failed)), false),
                ("e", 1, 100.0, Some((200.0, End::Left)), false),
                ("h", 4, 100.0, Some((200.0, End::Passed)), false),
                ("lead-1", 4, 100.0, Some((200.0, End::Passed)), false),
            ]
        );
        assert_eq!(scene.threads[0].steps, [302.5]);
        assert_eq!(scene.accounts[4].name, "gone");
        assert_eq!(
            scene.says,
            "1 agent at work, 1 job at its checks, 2 jobs passed and 1 failed in the last hour"
        );
        let three = json!({"truncated":true,"runs":[
            {"run":"a","status":"running","calls":[call("fable",100,None),call("fable",100,None)]},
            {"run":"b","status":"running","calls":[call("fable",100,None)]},
            {"run":"c","status":"verified","calls":[call("fable",100,Some(200))]}
        ]});
        assert_eq!(
            super::scene(&three, &accounts, dir.path(), 60).says,
            "1 agent at work on 3 calls, at least 1 job passed in the last hour"
        );
        assert_eq!(
            says(&Tally::default(), 90),
            "No agent at work, nothing came out in the last 90 minutes"
        );
    }
}
