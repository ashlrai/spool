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
    /// Look every minute for this long. Without it, look once.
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
        let mut row = match &self.id {
            Some(job) => json!({"state":self.event,"job":job}),
            None => json!({"state":self.reason}),
        };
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

pub(super) fn run(queue: &Queue, pool: &Path, options: &Options) -> Result<Value> {
    let file = options.file.canonicalize();
    let file = file.with_context(|| format!("cannot open {}", options.file.display()))?;
    let state = queue.state.join("schedules");
    fs::create_dir_all(&state)?;
    // Two files can have one name.
    let state = state.join(format!("{}.json", &hash(&text(&file)?)?[..16]));
    let exe = std::env::current_exe()?;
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
    let end = Instant::now() + Duration::from_secs(options.for_seconds);
    let (mut added, mut all) = (vec![], Map::<Value>::new());
    loop {
        for (name, row) in look(&argv, &file)? {
            if row["state"] == "queued" {
                added.push(row["job"].clone());
            }
            all.insert(name, row);
        }
        let next = (Instant::now() + PAUSE).min(end);
        while Instant::now() < next && queue.stop_generation()? == begun {
            thread::sleep(Duration::from_millis(250));
        }
        if Instant::now() >= end || queue.stop_generation()? != begun {
            break;
        }
    }
    let mut lines: Vec<_> = all.iter().map(|(name, row)| sentence(name, row)).collect();
    if lines.is_empty() {
        lines.push("Nothing is due.".into());
    }
    Ok(json!({"version":1,"added":added,"schedules":all,"summary":lines.join("\n")}))
}

/// One look at all schedules, with what is new about each.
fn look(argv: &[String], file: &Path) -> Result<Vec<(String, Value)>> {
    let mut log = tempfile::tempfile()?;
    let folder = file.parent().context("missing folder")?;
    let command = transport::command(argv, folder, &["HOME".into()])?;
    let fine = transport::run_logged(command, LONGEST_LOOK_MS, log.try_clone()?)
        .context("Python 3.9 or later is required")?;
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
