//! What the system wrote down when a program of Spool crashed, or one that Spool
//! started. Nobody else reads that, because Spool goes on without it.
use crate::{
    still::{CLOSED, CRASH, Event, known},
    store::now,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    env, fs,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// How long whoever looks still hears of one, in seconds.
const NEWS: u64 = 3600;
const LARGEST: u64 = 4 << 20;
const FRAMES: usize = 8;

/// All since a shift began, each read once.
pub(crate) struct Crashes {
    folder: Option<PathBuf>,
    since: SystemTime,
    seen: BTreeSet<PathBuf>,
    found: Vec<Event>,
}

impl Default for Crashes {
    fn default() -> Self {
        let folder = if cfg!(target_os = "macos") {
            env::var_os("HOME").map(|home| Path::new(&home).join("Library/Logs/DiagnosticReports"))
        } else {
            cfg!(target_os = "linux").then(|| "/var/lib/systemd/coredump".into())
        };
        Self {
            folder,
            since: SystemTime::now(),
            seen: BTreeSet::new(),
            found: vec![],
        }
    }
}

impl Crashes {
    pub(crate) fn look(&mut self) -> Vec<Event> {
        let folder = self.folder.iter().flat_map(fs::read_dir).flatten();
        let files: Vec<_> = folder.flatten().map(|file| file.path()).collect();
        for file in files {
            let Ok(data) = file.metadata() else { continue };
            let at = data.modified().unwrap_or(UNIX_EPOCH);
            if at < self.since || self.seen.contains(&file) {
                continue;
            }
            let found = match file.extension().and_then(|end| end.to_str()) {
                Some("ips") if data.len() <= LARGEST => fs::read_to_string(&file)
                    .ok()
                    .and_then(|text| report(&text)),
                _ => dump(&file),
            };
            if let Some(event) = found {
                let at = at.duration_since(UNIX_EPOCH).unwrap_or_default();
                self.add(event, at.as_secs());
            }
            self.seen.insert(file);
        }
        self.found.retain(|event| event.since + NEWS > now());
        self.found.clone()
    }

    /// The same crash again is one event with a higher number.
    fn add(&mut self, mut event: Event, at: u64) {
        event.since = at;
        let mut times = 1;
        self.found.retain(|old| {
            let same = old.key == event.key && old.said == event.said;
            if same {
                times += old.evidence["times"].as_u64().unwrap_or(1);
            }
            !same
        });
        event.evidence.insert("times".into(), json!(times));
        self.found.push(event);
    }
}

/// macOS asks this program about every new one. While it is away none can start, and
/// after some minutes macOS ends the session of the person.
const GUARD: &str = "syspolicyd";

/// When that program crashed last, and until when nothing new should start here.
fn away() -> Option<(u64, u64)> {
    type Last = Option<(Instant, Option<(u64, u64)>)>;
    static LAST: Mutex<Last> = Mutex::new(None);
    let mut last = LAST.lock().expect("reports of the system");
    if last.is_none_or(|(at, _)| at.elapsed() >= Duration::from_secs(5)) {
        // A test has its own, whatever happens on the computer it runs on.
        let folder = if cfg!(debug_assertions) {
            env::var_os("SPOOL_TEST_REPORTS").map(PathBuf::from)
        } else {
            cfg!(target_os = "macos").then(|| "/Library/Logs/DiagnosticReports".into())
        };
        *last = Some((Instant::now(), folder.and_then(|folder| latest(&folder))));
    }
    last.and_then(|(_, crash)| crash)
        .filter(|(_, until)| *until > now())
}

/// Whether a new program could hang now.
pub(crate) fn closed() -> bool {
    away().is_some()
}

/// The same for whoever shows what stands still.
pub(crate) fn guard() -> Option<Event> {
    let (at, until) = away()?;
    let left = until.saturating_sub(now()).div_ceil(60);
    let does = format!(
        "What runs goes on, and Spool starts nothing new for {}.",
        crate::trace::many(left, "minute")
    );
    Some(Event {
        kind: CLOSED.into(),
        key: "macos".into(),
        since: at,
        evidence: known([("until", json!(until))]),
        ..Event::new(
            "the part of macOS that looks at each of them has crashed",
            &does,
        )
    })
}

fn latest(folder: &Path) -> Option<(u64, u64)> {
    let ours = |name: &str| name.starts_with(GUARD) && name.ends_with(".ips");
    let files = fs::read_dir(folder).ok()?.flatten();
    let files = files.filter(|file| file.file_name().to_str().is_some_and(ours));
    let time = |file: &fs::DirEntry| file.metadata().ok()?.modified().ok();
    let last = files.filter_map(|file| Some((time(&file)?, file.path())));
    let (at, file) = last.max()?;
    let at = at.duration_since(UNIX_EPOCH).ok()?.as_secs();
    if at + NEWS < now() {
        return None;
    }
    let text = fs::read_to_string(file).ok()?;
    let data: Value = serde_json::from_str(text.split_once('\n')?.1).ok()?;
    Some((at, at + absence(&data)))
}

/// After many crashes in a row macOS starts it again only so many seconds after the
/// last start. It also has to work off what waited meanwhile.
fn absence(data: &Value) -> u64 {
    let time = |key: &str| {
        let (day, time) = data[key].as_str()?.split_once(' ')?;
        let mut parts = time.get(..8)?.split(':').map(|part| part.parse::<u64>());
        let mut part = || parts.next()?.ok();
        Some((day.to_owned(), part()? * 3600 + part()? * 60 + part()?))
    };
    let lived = match (time("procLaunch"), time("captureTime")) {
        (Some((day, from)), Some((last, to))) if day == last => to.saturating_sub(from),
        _ => 0,
    };
    let pause = data["throttleTimeout"].as_u64().unwrap_or(0).min(NEWS);
    pause.saturating_sub(lived) + 60
}

/// `spool-7f81e6c4` is Spool as well: a build that has its commit in its name.
fn own(program: &str) -> bool {
    program == "Spool" || program == "spool" || program.starts_with("spool-")
}

/// A report of macOS: a line about the file, then all the rest. Both are JSON.
fn report(text: &str) -> Option<Event> {
    let data: Value = serde_json::from_str(text.split_once('\n')?.1).ok()?;
    let word = |key: &str| data[key].as_str().unwrap_or_default();
    let (program, parent) = (word("procName"), word("parentProc"));
    if !own(program) && !own(parent) {
        return None;
    }
    let thread = data["faultingThread"].as_u64().unwrap_or(0) as usize;
    let frames = data["threads"][thread]["frames"].as_array();
    let frames = frames.into_iter().flatten();
    let frames = frames.filter_map(|frame| frame["symbol"].as_str());
    let notes = data["asi"].as_object().into_iter().flatten();
    let notes = notes.filter_map(|(_, all)| all.as_array()).flatten();
    let why = [
        &data["exception"]["signal"],
        &data["termination"]["indicator"],
    ];
    let why = why.into_iter().chain(notes).filter_map(Value::as_str);
    Some(event(program, why.collect(), frames.collect()))
}

/// A crash of Linux: `core.NAME.USER.BOOT.PROCESS.TIME`. What is in it takes a program
/// to read. The name tells too little to know who started it, so only Spool's own count.
fn dump(file: &Path) -> Option<Event> {
    let mut parts = file.file_name()?.to_str()?.split('.');
    let (Some("core"), Some(program)) = (parts.next(), parts.next()) else {
        return None;
    };
    let id = parts.nth(2)?;
    if !own(program) || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let argv = ["coredumpctl", "--no-pager", "info", id].map(String::from);
    let told = crate::transport::command(&argv, &env::temp_dir(), &[]);
    let told = told.and_then(|command| crate::transport::run(command, &[], 5000, LARGEST as usize));
    let told = told.map(|out| String::from_utf8_lossy(&out.stdout).into_owned());
    Some(told_by_systemd(program, &told.unwrap_or_default()))
}

fn told_by_systemd(program: &str, told: &str) -> Event {
    let lines = || told.lines().map(str::trim);
    let signal = lines().find_map(|line| line.strip_prefix("Signal: "));
    // `#0  0x00007f0c1a2b3c4d raise (libc.so.6 + 0x3c4d)`
    let frames = lines().filter(|line| line.starts_with('#'));
    let frames = frames.filter_map(|line| line.split_whitespace().nth(2));
    event(program, signal.into_iter().collect(), frames.collect())
}

fn event(program: &str, why: Vec<&str>, frames: Vec<&str>) -> Event {
    let frames: Vec<_> = frames.into_iter().map(readable).collect();
    // The place where Spool was tells more than what the system did then.
    let ours = frames.iter().find(|frame| frame.starts_with("spool::"));
    let mut top: Vec<_> = frames.iter().take(FRAMES).collect();
    top.extend(ours.filter(|ours| !top.contains(ours)));
    let part = ours.and_then(|ours| ours.split("::").nth(1));
    let file = match own(program) {
        true => Some(format!("src/{}.rs", part.unwrap_or("main"))),
        // Every worker is one.
        _ if program.to_lowercase().starts_with("python") => Some("adapters/worker.py".into()),
        _ => None,
    };
    // Whoever leads takes evidence for Spool's own words. A program of somebody else
    // can call its functions what it likes, and any can leave a note.
    let known_by = known([
        ("program", json!(name(program))),
        (
            "frames",
            if own(program) {
                json!(top)
            } else {
                Value::Null
            },
        ),
    ]);
    let place = ours.or(frames.first()).map(|place| format!("at {place}"));
    let notes = (why.len() > 1).then(|| format!("({})", why[1..].join(", ")));
    let said = why.first().copied().into_iter();
    let said: Vec<_> = said
        .chain(place.as_deref())
        .chain(notes.as_deref())
        .collect();
    Event {
        kind: CRASH.into(),
        key: if own(program) {
            "spool".into()
        } else {
            name(program)
        },
        file,
        evidence: known_by,
        ..Event::new(
            "the system wrote a report about it",
            "Spool goes on without it.",
        )
        .said("the system", Some(&said.join(" ")))
    }
}

/// The name of a program without what does not belong into one.
fn name(program: &str) -> String {
    let fits = |c: &char| c.is_ascii_alphanumeric() || "._-+".contains(*c);
    program.chars().filter(fits).take(40).collect()
}

/// `_RNvNtCs…_5spool9transport5spawn` and `_ZN5spool9transport5spawn17h…E` are
/// `spool::transport::spawn`. Names of others stay as they are.
fn readable(symbol: &str) -> String {
    let Some(at) = symbol
        .starts_with('_')
        .then(|| symbol.find("5spool"))
        .flatten()
    else {
        return symbol.into();
    };
    let (mut rest, mut parts) = (&symbol[at..], vec![]);
    loop {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let Ok(long) = rest[..digits].parse::<usize>() else {
            break;
        };
        // One comes in between if the name begins with a digit or an underscore.
        let name = rest[digits..].trim_start_matches('_');
        let Some(part) = name.get(..long) else { break };
        // The last part of the older form is a hash.
        if !(long == 17 && part.starts_with('h')) {
            parts.push(part);
        }
        rest = &name[long..];
    }
    parts.join("::")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn macos(program: &str, parent: &str, symbols: &[&str]) -> String {
        let frames: Vec<_> = symbols.iter().map(|s| json!({"symbol":s})).collect();
        let head = json!({"app_name":program, "bug_type":"309"});
        let data = json!({"procName":program, "parentProc":parent,
            "procPath":"/Users/somebody/private/spool", "exception":{"signal":"SIGKILL"},
            "asi":{"libsystem_c.dylib":["crashed on child side of fork pre-exec"]},
            "faultingThread":1, "threads":[{}, {"frames":frames}]});
        format!("{head}\n{data:#}")
    }

    #[test]
    fn a_crash_of_spool_is_an_event_with_the_place_and_without_paths() {
        // It copied itself to start a program, and the copy crashed. That happened 61
        // times in two hours, and Spool went on as if nothing was.
        let spawn = "_RNvNtCscHMvH7jFKnv_5spool9transport5spawn";
        let symbols = [
            "_os_once_gate_wait",
            "_notify_fork_child",
            "fork",
            "a",
            "b",
            "c",
            "d",
            "e",
        ];
        let text = macos(
            "spool-7f81e6c4",
            "spool-7f81e6c4",
            &[&symbols[..], &[spawn]].concat(),
        );
        let event = report(&text).unwrap();
        assert_eq!(event.key, "spool");
        assert_eq!(event.file.as_deref(), Some("src/transport.rs"));
        assert_eq!(
            event.said.unwrap().text,
            "SIGKILL at spool::transport::spawn (crashed on child side of fork pre-exec)"
        );
        let frames = event.evidence["frames"].as_array().unwrap();
        assert_eq!(
            (frames.len(), &frames[8]),
            (9, &json!("spool::transport::spawn"))
        );
        assert!(!json!(event.evidence).to_string().contains("somebody"));
    }

    #[test]
    fn nothing_starts_until_macos_starts_its_guard_again() {
        let told = |from: &str, to: &str, pause: u64| {
            absence(&json!({"procLaunch":from,"captureTime":to,"throttleTimeout":pause}))
        };
        // The last of fifteen crashes, nine seconds after a start.
        let (from, to) = (
            "2026-12-23 02:07:49.9286 -0500",
            "2026-12-23 02:07:58.6373 -0500",
        );
        assert_eq!(told(from, to, 320), 371);
        // The one before had run for hours, so it is back at once.
        assert_eq!(told("2026-12-22 20:52:07.1 -0500", from, 160), 220);
        assert_eq!(
            told("2026-12-22 18:04:57 -0500", "2026-12-22 18:08:37 -0500", 10),
            60
        );
        assert_eq!(absence(&json!({})), 60);
    }

    #[test]
    fn a_crash_of_a_worker_counts_and_that_of_a_stranger_does_not() {
        let worker = report(&macos("Python", "spool", &["_PyEval_EvalFrame"])).unwrap();
        assert_eq!(worker.key, "Python");
        assert_eq!(worker.file.as_deref(), Some("adapters/worker.py"));
        assert!(!worker.evidence.contains_key("frames"));
        assert!(report(&macos("Python", "zsh", &[])).is_none());
        assert!(report(&macos("spooler", "launchd", &[])).is_none());
        assert!(report("{}\nnot JSON").is_none());
    }

    #[test]
    fn only_new_reports_are_read_and_the_same_crash_counts_up() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str| {
            fs::write(dir.path().join(name), macos("spool", "spool", &["fork"])).unwrap();
        };
        write("before.ips");
        let mut crashes = Crashes {
            folder: Some(dir.path().into()),
            since: SystemTime::now() + Duration::from_secs(1),
            ..Crashes::default()
        };
        assert!(crashes.look().is_empty());
        crashes.since = UNIX_EPOCH;
        crashes.seen.insert(dir.path().join("before.ips"));
        write("one.ips");
        assert_eq!(crashes.look()[0].evidence["times"], 1);
        write("two.ips");
        let all = crashes.look();
        assert_eq!((all.len(), &all[0].evidence["times"]), (1, &json!(2)));
        assert_eq!(crashes.look()[0].evidence["times"], 2);
    }

    #[test]
    fn linux_says_the_same_in_another_form() {
        let told = "           PID: 4711 (spool)\n        Signal: 11 (SEGV)\n     \
            Executable: /home/somebody/bin/spool\n                #0  0x000055d0 \
            _ZN5spool5queue4work7consume17h0123456789abcdefE (/home/somebody/bin/spool + 0x1)\n";
        let event = told_by_systemd("spool", told);
        assert_eq!(event.file.as_deref(), Some("src/queue.rs"));
        let said = event.said.unwrap().text;
        assert_eq!(said, "11 (SEGV) at spool::queue::work::consume");
        assert!(dump(Path::new("/var/core.python3.501.b00t.12.34.zst")).is_none());
        assert!(dump(Path::new("/var/core.spool.501.b00t.x.34.zst")).is_none());
    }
}
