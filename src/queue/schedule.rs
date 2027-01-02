//! Adds missions that somebody approved when their time has come. The program
//! decides what is due, runs the precheck and talks to the queue as anybody would.
use super::*;
use crate::{spec, transport};
use std::{
    io::{Read, Seek},
    thread,
    time::{Duration, Instant},
};

const SCRIPT: &str = include_str!("../../adapters/recurring_missions.py");
/// Times are whole minutes.
const PAUSE: Duration = Duration::from_secs(60);
/// A precheck may take an hour, and several can be due at once.
const LONGEST_LOOK_MS: u64 = 4 * 3_600_000;

#[derive(clap::Args)]
pub struct Options {
    /// Your JSON file of schedules, each with its mission, its time and its precheck.
    file: PathBuf,
    /// Look every minute and after edits for this long. Without it, look once.
    #[arg(long, default_value_t = 0, value_parser = clap::value_parser!(u64).range(0..=604800))]
    for_seconds: u64,
}

/// What the program says about one schedule, or about all of them.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Event {
    event: String,
    schedule: String,
    id: Option<String>,
    reason: String,
    code: Option<i64>,
    mission_sha256: Option<String>,
    component: Option<String>,
    action: Option<String>,
}

impl Event {
    /// What a program can go by.
    fn row(&self, why: &str) -> Value {
        let state = if self.reason.is_empty() {
            &self.event
        } else {
            &self.reason
        };
        let mut row = json!({"state":state});
        if let Some(job) = &self.id {
            row["job"] = json!(job);
        }
        if let Some(code) = self.code {
            row["code"] = json!(code);
        }
        if let Some(sha) = &self.mission_sha256 {
            row["mission_sha256"] = json!(sha);
        }
        if !why.is_empty() {
            row["why"] = json!(why);
        }
        row
    }
}

/// The same for a person.
fn sentence(name: &str, row: &Value) -> String {
    let text = |key: &str| row[key].as_str().unwrap_or_default();
    let what = match text("state") {
        "queued" | "duplicate" => format!("its mission is in the queue as {}", text("job")),
        "disabled" => "is off, because `enabled` is not true".into(),
        "missed" => {
            "waits for its next time. The last one is longer ago than `grace_seconds` allows".into()
        }
        "mission_unreadable" => "its mission cannot be read".into(),
        "mission_changed" => format!(
            "its mission is not the one that was approved. If it is right as it is now, set \
             `mission_sha256` to {}",
            text("mission_sha256")
        ),
        "daily_limit" => "has added as many jobs today as `daily_limit` allows".into(),
        "in_flight" => "waits until its last job has ended".into(),
        UNLANDED => format!(
            "added nothing when it was last due, because {0} passed on the same files and its \
             change is not in the project yet. To see it: spool queue patch {0}",
            text("job")
        ),
        "uncertain" => "waits, because the queue does not say what became of its last job".into(),
        "precheck_failed" => format!("its precheck sees nothing to do, exit code {}", row["code"]),
        "precheck_timeout" => "its precheck took too long".into(),
        "precheck_error" => "its precheck could not be started".into(),
        "submission_failed" if !text("why").is_empty() => {
            format!("the queue refuses its mission: {}", text("why"))
        }
        "submission_failed" => "the queue did not take its mission".into(),
        other => other.into(),
    };
    format!("{name}: {what}.")
}

fn text(path: &Path) -> Result<String> {
    let text = path.to_str().context("a path must be UTF-8")?;
    Ok(text.into())
}

/// What the program remembers of these schedules. Two files can have one name.
fn memory(state: &Path, file: &Path) -> Result<PathBuf> {
    let name = &hash(&text(file)?)?[..16];
    Ok(state.join("schedules").join(format!("{name}.json")))
}

/// What a schedule that is kept going could not do. No terminal shows that, so it stays here for
/// the inbox until the schedule works again.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Stuck {
    state: String,
    pub(crate) why: String,
    pub(crate) since: u64,
}

/// These are true for as long as each look says them. The others come once for a due time.
const UNAPPROVED: [&str; 2] = ["mission_unreadable", "mission_changed"];
const REFUSED: [&str; 4] = [
    "submission_failed",
    "precheck_error",
    "precheck_timeout",
    UNLANDED,
];
const UNLANDED: &str = "unlanded";

impl Stuck {
    /// Whether the schedule itself needs somebody. A change that waits is among the jobs.
    pub(crate) fn asks(&self) -> bool {
        self.state != UNLANDED
    }
}

pub(crate) fn stuck(state: &Path, file: &Path) -> Map<Stuck> {
    let file = file.canonicalize().ok();
    let place = file.and_then(|file| memory(state, &file).ok());
    place.map_or_else(Map::new, |place| noted(&place))
}

fn noted(memory: &Path) -> Map<Stuck> {
    read(&memory.with_extension("stuck")).unwrap_or_default()
}

/// What is wrong after one more look.
fn note(stuck: &mut Map<Stuck>, rows: &[(String, Value)]) {
    stuck.retain(|name, old| {
        !UNAPPROVED.contains(&&*old.state) || rows.iter().any(|(row, _)| row == name)
    });
    for (name, row) in rows {
        let state = row["state"].as_str().unwrap_or_default();
        if UNAPPROVED.contains(&state) || REFUSED.contains(&state) {
            let why = sentence(name, row);
            if stuck.get(name).is_none_or(|old| old.why != why) {
                let (state, since) = (state.into(), crate::store::now());
                stuck.insert(name.clone(), Stuck { state, why, since });
            }
        } else if state != "missed" {
            // That only says that the last try is over.
            stuck.remove(name);
        }
    }
}

type FileStamp = (SystemTime, u64);

fn stamp(path: &Path) -> Option<FileStamp> {
    let meta = path.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    Some((meta.modified().ok()?, meta.len()))
}

/// Only the adapter decides whether a schedule may run. Keep its inputs here
/// so that waiting on an unchanged file costs only metadata reads.
#[derive(Default)]
struct Inputs {
    schedules: Option<FileStamp>,
    names: Option<BTreeSet<String>>,
    missions: BTreeSet<PathBuf>,
}

impl Inputs {
    fn refresh(&mut self, file: &Path) -> Option<&BTreeSet<String>> {
        let current = stamp(file);
        if self.schedules != current {
            // A broken edit counts as a change too.
            self.schedules = current;
            self.names = None;
            if current?.1 > spec::MAX as u64 {
                return None;
            }
            let folder = file.parent()?;
            let list: Value = read(file).ok()?;
            let mut names = BTreeSet::new();
            let mut missions = BTreeSet::new();
            for item in list["schedules"].as_array()? {
                names.insert(item["name"].as_str()?.to_owned());
                missions.insert(folder.join(item["mission"].as_str()?));
            }
            self.names = Some(names);
            self.missions = missions;
        }
        self.names.as_ref()
    }

    fn stamps(&mut self, file: &Path) -> (Option<FileStamp>, Vec<Option<FileStamp>>) {
        self.refresh(file);
        let missions = self.missions.iter().map(|path| stamp(path)).collect();
        (self.schedules, missions)
    }
}

pub(super) fn run(queue: &Queue, pool: &Path, options: &Options) -> Result<Value> {
    let file = options.file.canonicalize();
    let file = file.with_context(|| format!("cannot open {}", options.file.display()))?;
    let state = memory(queue.state, &file)?;
    fs::create_dir_all(state.parent().context("missing folder")?)?;
    let exe = crate::upkeep::spool()?;
    let mut argv = [
        transport::PYTHON,
        "-I",
        "-S",
        "-B",
        "-X",
        "utf8",
        "-c",
        SCRIPT,
    ]
    .map(String::from)
    .to_vec();
    for (name, path) in [
        ("--spool", &*exe),
        ("--pool", pool),
        ("--schedules", &file),
        ("--state", &state),
    ] {
        argv.extend([name.into(), text(path)?]);
    }
    let begun = queue.stop_generation()?;
    let over = || queue.stop_generation().is_ok_and(|now| now != begun);
    let end = Instant::now() + Duration::from_secs(options.for_seconds);
    let (mut added, mut all) = (vec![], Map::<Value>::new());
    let mut missions = BTreeSet::new();
    let (mut watching, mut failed, mut last) = (false, false, None);
    loop {
        // Read afresh even if the stamp is unchanged. While the file is broken,
        // keep watching the last known missions.
        let mut inputs = Inputs {
            missions,
            ..Inputs::default()
        };
        // A precheck may take long enough for another edit.
        let before = inputs.stamps(&file);
        let edited = last
            .replace(before.clone())
            .is_some_and(|last| last != before);
        let last_look = match look(&argv, &file, &over) {
            Ok(rows) => {
                if crate::service::kept() {
                    let old = noted(&state);
                    // Somebody did something about it, and the next time shows whether it helps.
                    let mut new = if edited { Map::new() } else { old.clone() };
                    note(&mut new, &rows);
                    if let Some(names) = inputs.refresh(&file) {
                        new.retain(|name, _| names.contains(name));
                    }
                    if new != old {
                        save(&state.with_extension("stuck"), &new)?;
                    }
                }
                for (name, row) in rows {
                    if row["state"] == "queued" {
                        added.push(row["job"].clone());
                    }
                    all.insert(name, row);
                }
                // A schedule that is still listed need not have emitted another event.
                if let Some(names) = inputs.refresh(&file) {
                    all.retain(|name, _| names.contains(name));
                }
                watching = true;
                Ok(())
            }
            // Nobody reads what a kept one prints. It ends when a second look fails, as a kept
            // `spool requests` does, so that its status and the inbox say why.
            Err(error) if watching && !(failed && crate::service::kept()) => {
                eprintln!("{error:#}");
                Err(error)
            }
            Err(error) => return Err(error),
        };
        failed = last_look.is_err();
        let next = (Instant::now() + PAUSE).min(end);
        let mut checked = Instant::now();
        let mut pending = None;
        while Instant::now() < next && queue.stop_generation()? == begun {
            if pending.is_some() || checked.elapsed() >= Duration::from_secs(1) {
                let current = inputs.stamps(&file);
                if pending.as_ref() == Some(&current) {
                    break;
                }
                pending = (current != before).then_some(current);
                checked = Instant::now();
            }
            thread::sleep(Duration::from_millis(250));
        }
        if Instant::now() >= end || queue.stop_generation()? != begun {
            last_look?;
            break;
        }
        missions = inputs.missions;
    }
    let mut lines: Vec<_> = all.iter().map(|(name, row)| sentence(name, row)).collect();
    if lines.is_empty() {
        lines.push("Nothing is due.".into());
    }
    Ok(json!({"version":1,"added":added,"schedules":all,"summary":lines.join("\n")}))
}

/// One look at all schedules, with what is new about each. A precheck can take an hour. It ends
/// with Spool, and once somebody stops the queue, so that it adds nothing after that.
fn look(argv: &[String], file: &Path, over: &dyn Fn() -> bool) -> Result<Vec<(String, Value)>> {
    let mut log = tempfile::tempfile()?;
    let folder = file.parent().context("missing folder")?;
    // What the queue and the precheck need to reach the internet, as in a terminal.
    let ways = crate::service::settings().into_keys();
    let env: Vec<_> = ways.chain(["HOME".into()]).collect();
    let command = transport::command(argv, folder, &env)?;
    let fine = match transport::run_wanted(command, LONGEST_LOOK_MS, log.try_clone()?, over) {
        Err(_) if over() => true,
        ran => ran.context("Python 3.9 or later is required")?,
    };
    log.rewind()?;
    let mut said = String::new();
    log.take(spec::MAX as u64).read_to_string(&mut said)?;
    let (mut rows, mut why) = (vec![], String::new());
    for line in said.lines() {
        // Whatever is wrong comes in plain words, just before the event about it.
        let Ok(event) = serde_json::from_str::<Event>(line) else {
            why = line.into();
            continue;
        };
        if event.event == "refused" {
            if why.is_empty() {
                let about = event.component.as_deref().unwrap_or("this");
                let todo = event.action.as_deref().unwrap_or("look at the file");
                why = format!("{about} is {}. To go on, {todo}", event.reason);
            }
            bail!("{}: {why}", file.display());
        }
        rows.push((event.schedule.clone(), event.row(&why)));
        why.clear();
    }
    ensure!(fine, "{}: the schedules could not be read", file.display());
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_wrong_with_a_schedule_stays_until_it_works() {
        let mut stuck = Map::new();
        let mut after = |rows: &[(&str, &str)]| {
            let rows: Vec<_> = rows
                .iter()
                .map(|(name, state)| ((*name).to_owned(), json!({"state":state,"why":"no"})))
                .collect();
            note(&mut stuck, &rows);
            stuck.keys().cloned().collect::<Vec<_>>()
        };
        let both = [("a", "mission_changed"), ("b", "submission_failed")];
        assert_eq!(after(&both), ["a", "b"]);
        // Each look would say that the first one is still so. The second one is not due again yet.
        assert_eq!(after(&[("b", "missed")]), ["b"]);
        assert_eq!(after(&[("c", "precheck_failed")]), ["b"]);
        assert!(after(&[("b", "queued")]).is_empty());
        // A change that waits is among the jobs, so this asks nobody.
        assert_eq!(after(&[("b", UNLANDED)]), ["b"]);
        assert!(!stuck["b"].asks());
    }
}
