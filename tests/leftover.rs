//! What was left of each limit over time, and what will be. All readings are made up.
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;

const DOUBLE: &str = r#"
import json, sys, time
from pathlib import Path
here = Path(__file__).parent
if sys.argv[1] == "read":
    left, end = json.loads((here / "left").read_text())
    week = {"remaining_bps": left, "reset_at": end}
    print(json.dumps({"version": 1, "observed_at": int(time.time()), "windows": {"claude-week": week}}))
elif sys.argv[1] == "work":
    json.load(sys.stdin)
    print(json.dumps({"brief": "fixed", "edits": {"code": "fixed"}}))
elif sys.argv[1] == "beside":
    # How many work at the same time, this one included, and how many had worked before.
    json.load(sys.stdin)
    mine = here / f"at-work-{time.time_ns()}"
    mine.touch()
    # Every other one takes longer, so that they do not all end together.
    long = len(list(here.glob("at-work-*"))) % 2 == 0
    time.sleep(1)
    many = len(list(here.glob("at-work-*")))
    with (here / "beside").open("a") as log: print(many, len(list(here.glob("worked-*"))), file=log)
    time.sleep(2 if long else 0.5)
    mine.rename(here / f"worked-{mine.name}")
    most = here / "most"
    if most.exists() and many > int(most.read_text()):
        print(json.dumps({"version": 1, "status": "quota_paused"}))
        sys.exit(75)
    print(json.dumps({"brief": "fixed", "edits": {"code": "fixed"}}))
elif sys.argv[1] == "pair":
    # Waits until another one works too, and says how many do.
    json.load(sys.stdin)
    (here / f"at-work-{time.time_ns()}").touch()
    end = time.monotonic() + 15
    while len(list(here.glob("at-work-*"))) < 2 and time.monotonic() < end: time.sleep(0.02)
    with (here / "beside").open("a") as log: print(len(list(here.glob("at-work-*"))), file=log)
    print(json.dumps({"brief": "fixed", "edits": {"code": "fixed"}}))
elif sys.argv[1] == "held":
    json.load(sys.stdin)
    (here / "working").touch()
    end = time.monotonic() + 8
    while (here / "hold").exists() and time.monotonic() < end: time.sleep(0.02)
    print(json.dumps({"brief": "fixed", "edits": {"code": "fixed"}}))
elif sys.argv[1] == "slow-check":
    (here / "checking").touch()
    end = time.monotonic() + 20
    while (here / "hold").exists() and time.monotonic() < end: time.sleep(0.02)
    sys.exit(Path("code").read_text() != "fixed")
elif sys.argv[1] == "stop":
    print(json.dumps({"version": 1, "status": "worker_stopped"}))
    sys.exit(68)
else:
    sys.exit(Path("code").read_text() != "fixed")
"#;

struct Plan(tempfile::TempDir);

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    since.as_secs()
}

impl Plan {
    fn new() -> Self {
        let plan = Self(tempfile::tempdir().unwrap());
        let double = |role| json!(["python3", "-I", "-S", plan.0.path().join("double.py"), role]);
        let pool = json!({
            "version":1,"default":"opus",
            "windows":{
                "claude-week":{"kind":"observed","limit":10_000,"max_age_seconds":300},
                "own":{"kind":"periodic","limit":4,"seconds":3,"anchor":0}
            },
            "collectors":{"claude":{"command":double("read"),"windows":["claude-week"]}},
            "groups":{
                "claude":{"billing":"subscription","slots":1,"limit":100,"windows":["claude-week"]},
                "machine":{"billing":"local","slots":1,"limit":100,"windows":["own"]}
            },
            "resources":{
                "opus":{"command":double("work"),"group":"claude","units":1,"context_bytes":8192},
                "local":{"command":double("work"),"group":"machine","units":1,"context_bytes":8192}
            },
            "actions":{"opus":{"writer":"opus"},"local":{"writer":"local"}}
        });
        let mission = json!({"version":1,"family":"fix","goal":"repair","root":".",
            "files":["code"],"writable":["code"],"timeout_ms":10000,"budget":1,"verify":double("check")});
        plan.write("double.py", DOUBLE);
        plan.write("pool.json", &pool.to_string());
        plan.write("mission.json", &mission.to_string());
        plan.write("code", "broken");
        plan
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.0.path().join(name), text).unwrap();
    }

    /// What was read, one line for each time.
    fn history(&self) -> String {
        fs::read_to_string(self.0.path().join(".spool/usage.jsonl")).unwrap_or_default()
    }

    fn text(&self, args: &[&str], zone: &str, ok: bool) -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(self.0.path())
            .env("TZ", zone)
            .env_remove("SPOOL_WORKER")
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(out.status.success(), ok, "{args:?} {out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    fn cli(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.text(args, "UTC0", true)).unwrap()
    }

    /// Lets the pretend account say this, and reads it.
    fn read(&self, left_bps: u64, ends_at: u64, ok: bool) {
        self.write("left", &json!([left_bps, ends_at]).to_string());
        self.text(&["usage", "--refresh"], "UTC0", ok);
    }

    /// A day in which every hour took so much of the week.
    fn day(&self, per_hour: u64, left_bps: u64, ends_at: u64) {
        fs::create_dir(self.0.path().join(".spool")).unwrap();
        let mut file = fs::File::create(self.0.path().join(".spool/usage.jsonl")).unwrap();
        for ago in (1..=24).rev() {
            let level = json!({"window":"claude-week","at":now() - ago * HOUR,
                "left_bps":left_bps + ago * per_hour,"ends_at":ends_at});
            writeln!(file, "{level}").unwrap();
        }
    }
}

#[test]
fn every_reading_is_kept_and_only_a_new_one_writes() {
    let plan = Plan::new();
    let end = now() + 2 * DAY;
    plan.read(4500, end, true);
    let first = plan.history();
    let line: Value = serde_json::from_str(first.trim()).unwrap();
    assert_eq!(line["window"], "claude-week");
    assert_eq!(
        (&line["left_bps"], &line["ends_at"]),
        (&json!(4500), &json!(end))
    );
    plan.cli(&["usage"]);
    plan.cli(&["status"]);
    assert_eq!(plan.history(), first);
}

#[test]
fn what_an_older_spool_kept_tells_what_was_left_at_each_reset() {
    let plan = Plan::new();
    let end = now() + DAY;
    fs::create_dir(plan.0.path().join(".spool")).unwrap();
    let line = |ago: u64, left: u64| {
        let end = end - ago * 7 * DAY;
        let level = json!({"window":"claude-week","at":end - 60,"left_bps":left,"ends_at":end,"ended_at":end});
        format!("{level}\n")
    };
    plan.write(
        ".spool/usage.jsonl",
        &[line(3, 1200), line(2, 800), line(1, 300)].concat(),
    );
    plan.read(9000, end, true);
    let past = plan.cli(&["usage"])["windows"]["claude-week"]["past"].clone();
    let left: Vec<_> = past
        .as_array()
        .unwrap()
        .iter()
        .map(|p| &p["left_bps"])
        .collect();
    assert_eq!(left, [300, 800, 1200], "{past:#}");
    // The table says the same in a line of its own.
    let resets = &plan.cli(&["usage"])["windows"]["claude-week"]["at_resets"];
    assert_eq!(
        (&resets["last_bps"], &resets["average_bps"]),
        (&json!(300), &json!(766))
    );
    let table = plan.text(&["usage", "--table"], "UTC0", true);
    let words = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let line = "claude-week Claude's week had 3% left at its last reset. Over four weeks it was 8% on average, which is not under 5%.";
    assert!(words(&table).ends_with(line), "{table}");
    assert_eq!(plan.history().lines().count(), 4);
}

#[test]
fn an_early_reset_is_known_before_a_second_reading_agrees() {
    let plan = Plan::new();
    plan.read(4500, now() + 2 * DAY, true);
    plan.read(10_000, now() + 7 * DAY, true);
    let week = &plan.cli(&["usage"])["windows"]["claude-week"];
    assert_eq!(
        (&week["doubt"], &week["remaining"]),
        (&json!(true), &json!(4500))
    );
    assert_eq!(week["past"][0]["left_bps"], 4500);
    assert_eq!(week["past"][0]["early"], true);
    let text = week["summary"].as_str().unwrap();
    // The five days before it tell the pace.
    let start = "At this pace 23% of Claude's week is left in 7 days. \
                 One reading says that it started over early, ";
    assert!(text.starts_with(start), "{text}");
    let end = " with 45% left. Spool goes on with the new time once another reading says the same.";
    assert!(text.ends_with(end), "{text}");
    // Until then the jobs go by the one before.
    let table = plan.text(&["usage", "--table"], "UTC0", true);
    let table = table.split_whitespace().collect::<Vec<_>>().join(" ");
    let says = "Early reset reported for claude-week. \
                Until a second reading confirms it, the one that leaves less counts. Run";
    assert!(table.contains(says), "{table}");
}

#[test]
fn a_limit_that_spool_counts_itself_has_a_history_too() {
    let plan = Plan::new();
    let run = plan.cli(&["run", "mission.json", "--id", "one"]);
    assert_eq!(run["action"], "local", "{run}");
    let start = Instant::now();
    let past = loop {
        let past = plan.cli(&["usage"])["windows"]["own"]["past"].clone();
        if past != json!([]) {
            break past;
        }
        assert!(start.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(200));
    };
    assert_eq!(past[0]["left_bps"], 7500);
    assert_eq!(past[0]["early"], false);
}

#[test]
fn people_and_agents_hear_what_a_job_takes() {
    let plan = Plan::new();
    plan.day(60, 5000, now() + 2 * DAY);
    plan.read(5000, now() + 2 * DAY, true);
    // For twenty hours one job after the other, each for nearly half an hour.
    let job = |way: &str, n: u64| {
        let job = json!({"job":format!("{way}-{n}"),"family":"fix","way":way,
            "at":now() - n * HOUR / 2,"ms":29 * 60_000,"passed":true});
        format!("{job}\n")
    };
    let lines: String = (0..40).map(|n| job("opus", n)).collect();
    fs::create_dir_all(plan.0.path().join(".spool/queue")).unwrap();
    plan.write(".spool/queue/results.jsonl", &(lines + &job("local", 1)));
    let share = "A job takes at most about 0.30% of Claude's week, from 40 jobs.";
    let time = "A job keeps the computer busy for about 29 min, from 1 job.";
    for command in ["usage", "status"] {
        let accounts = &plan.cli(&[command])["accounts"];
        assert_eq!(accounts[0]["cost"]["says"], share, "{accounts:#}");
        assert_eq!(accounts[0]["cost"]["percent_per_job"], 0.3);
        assert_eq!(accounts[1]["cost"]["says"], time);
    }
    let table = plan.text(&["usage", "--table"], "UTC0", true);
    let words = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let told = format!("Claude subscription {share} This computer {time}");
    assert!(words(&table).ends_with(&told), "{table}");
}

#[test]
fn people_and_agents_hear_what_would_expire() {
    let plan = Plan::new();
    // Six in the evening in London, and eleven five hours further east.
    let end = (now() / DAY + 3) * DAY + 18 * HOUR;
    plan.day(50, 8500, end);
    plan.read(8500, end, true);
    let usage = plan.cli(&["usage"]);
    let week = &usage["windows"]["claude-week"];
    let left = week["forecast"]["left_bps"].as_u64().unwrap();
    let expected = 8500 - 50 * (end - now()) / HOUR;
    assert!(left.abs_diff(expected) <= 60, "{left} {expected}");
    assert_eq!(week["forecast"]["sure"], true);
    assert_eq!(usage["leftover"]["would_expire"], json!(["claude-week"]));
    // The app reads the same in the overview, and both name it in the list of accounts.
    let status = plan.cli(&["status"]);
    for report in [&usage, &status] {
        let limit = &report["accounts"][0]["limits"][0];
        assert_eq!(limit["id"], "claude-week");
        assert_eq!(limit["lasts_until_reset"], true, "{limit}");
    }
    assert_eq!(status["leftover"]["would_expire"], json!(["claude-week"]));
    assert!(status["windows"]["claude-week"]["forecast"]["left_bps"].is_u64());

    let table = plan.text(&["usage", "--table"], "UTC0", true);
    let (first, rest) = table.split_once("\n\n").unwrap();
    assert!(first.starts_with("At this pace "), "{table}");
    assert!(
        first.contains("% of Claude's week would expire on "),
        "{table}"
    );
    assert!(first.ends_with(" at 6 PM."), "{table}");
    assert!(rest.starts_with("Window "), "{table}");
    assert!(rest.contains("\nclaude-week   At this pace "), "{table}");
    assert!(!rest.contains("not known"), "{table}");
    let table = plan.text(&["usage", "--table"], "EAST-5", true);
    assert!(
        table.lines().next().unwrap().ends_with(" at 11 PM."),
        "{table}"
    );
}

/// What is left of a plan, how much an hour takes, and in how many days it resets.
type Week = (u64, u64, u64);

const LASTS: Week = (5000, 50, 2);
const GONE: Week = (3000, 200, 2);
/// Its week begins with the first request. Until then its page names an end that is near.
const UNTOUCHED: Week = (10_000, 0, 0);

/// Opus with this week and grok, whose week maybe nobody knows.
fn two_plans(claude: Week, grok: Option<Week>) -> Plan {
    let plan = Plan::new();
    let path = plan.0.path().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["collectors"] = json!({});
    pool["groups"]["machine"]["windows"] = json!([]);
    pool["windows"]["grok-week"] = pool["windows"]["claude-week"].clone();
    pool["groups"]["grok"] = json!({"billing":"subscription","slots":1,"limit":100});
    pool["resources"]["grok"] = pool["resources"]["opus"].clone();
    pool["resources"]["grok"]["group"] = json!("grok");
    pool["actions"]["grok"] = json!({"writer":"grok"});
    if grok.is_some() {
        pool["groups"]["grok"]["windows"] = json!(["grok-week"]);
    }
    fs::write(&path, pool.to_string()).unwrap();
    fs::create_dir(plan.0.path().join(".spool")).unwrap();
    let (mut lines, mut windows) = (String::new(), json!({}));
    let grok = grok.map(|grok| ("grok-week", grok));
    for (id, (left, per_hour, days)) in [("claude-week", claude)].into_iter().chain(grok) {
        let end = |at: u64| match days {
            0 => at + 300,
            days => now() + days * DAY,
        };
        for ago in (1..=24).rev() {
            let at = now() - ago * HOUR;
            let level = json!({"window":id,"at":at,
                "left_bps":left + ago * per_hour,"ends_at":end(at)});
            lines += &format!("{level}\n");
        }
        windows[id] = json!({"remaining_bps":left,"reset_at":end(now())});
    }
    plan.write(".spool/usage.jsonl", &lines);
    let sample = json!({"version":1,"observed_at":now(),"windows":windows});
    let mut child = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(plan.0.path())
        .arg("observe")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(sample.to_string().as_bytes()).unwrap();
    drop(input);
    assert!(child.wait().unwrap().success());
    plan
}

#[test]
fn what_would_be_lost_goes_before_what_is_used_up_early_anyway() {
    let first = |claude, grok| {
        let plan = two_plans(claude, grok);
        let choice = plan.cli(&["plan", "mission.json", "--all-in"]);
        let text = |key: &str| choice[key].as_str().unwrap().to_owned();
        // The queue decides the same.
        plan.cli(&["queue", "add", "mission.json", "--id", "one"]);
        let work = plan.cli(&["queue", "work", "--all-in"]);
        assert_eq!(work["jobs"][0]["writer"], choice["action"], "{work}");
        (text("action"), text("why"))
    };
    // Both have something left in the end. The next reset decides.
    assert_eq!(first(LASTS, Some((7000, 10, 4))).0, "opus");
    // One is used up long before its reset, so the other goes first.
    let (action, why) = first(GONE, Some((7000, 10, 4)));
    assert_eq!(action, "grok");
    assert_eq!(
        why,
        "grok goes first because the plan of opus is used up before its reset anyway."
    );
    // Nothing is lost of a week that has not begun, however near its page says that it ends.
    assert_eq!(first(LASTS, Some(UNTOUCHED)).0, "opus");
    assert_eq!(first(GONE, Some(UNTOUCHED)).0, "grok");
    // Nobody has a number for the other one. It still spares what runs out.
    assert_eq!(first(GONE, None).0, "grok");
    assert_eq!(first(LASTS, None).0, "opus");
    // If both are used up, the next reset decides again. This computer comes last.
    assert_eq!(first(GONE, Some((3000, 200, 4))).0, "opus");
}

/// Spool says after the first look which plan runs out and which one keeps something.
#[test]
fn the_first_look_decides_already_who_goes_first() {
    let plan = two_plans((900, 0, 3), Some((6900, 0, 4)));
    let path = plan.0.path().join(".spool/usage.jsonl");
    let kept = fs::read_to_string(&path).unwrap();
    let new = |line: &&str| {
        let line: Value = serde_json::from_str(line).unwrap();
        line["at"].as_u64().unwrap() + HOUR / 2 > now()
    };
    let kept: Vec<_> = kept.lines().filter(new).collect();
    assert_eq!(kept.len(), 2);
    fs::write(&path, kept.join("\n") + "\n").unwrap();
    let usage = plan.cli(&["usage"]);
    let says = usage["windows"]["claude-week"]["summary"].as_str().unwrap();
    assert!(says.contains("is used up"), "{says}");
    let choice = plan.cli(&["plan", "mission.json", "--all-in"]);
    assert_eq!(choice["action"], "grok", "{}", choice["why"]);
    plan.cli(&["queue", "add", "mission.json", "--id", "one"]);
    let work = plan.cli(&["queue", "work", "--all-in"]);
    assert_eq!(work["jobs"][0]["writer"], "grok", "{work}");
}

#[test]
fn a_week_that_has_not_begun_does_not_go_first_because_somebody_looked_twice() {
    let plan = two_plans(LASTS, Some(UNTOUCHED));
    let path = plan.0.path().join(".spool/usage.jsonl");
    let kept = fs::read_to_string(&path).unwrap();
    let mut lines: Vec<_> = kept.lines().filter(|l| !l.contains("grok-week")).collect();
    // A refresh, and then the shift that reads again.
    let looks = [3, 0].map(|ago| {
        let at = now() - ago;
        json!({"window":"grok-week","at":at,"left_bps":10_000,"ends_at":at + 300}).to_string()
    });
    lines.extend(looks.iter().map(String::as_str));
    fs::write(&path, lines.join("\n") + "\n").unwrap();
    let choice = plan.cli(&["plan", "mission.json", "--all-in"]);
    assert_eq!(choice["action"], "opus", "{}", choice["why"]);
    let usage = plan.cli(&["usage"]);
    assert_eq!(usage["windows"]["grok-week"]["forecast"], Value::Null);
    assert!(!usage["leftover"].to_string().contains("grok-week"));
}

/// Two hours from now the clocks go forward, or back, in a place that is made up.
#[cfg(unix)]
#[test]
fn a_time_of_day_is_right_in_the_night_when_the_clocks_change() {
    let plan = two_plans(LASTS, None);
    let now = now();
    // The day of the year, from 0 on, and the time.
    let moment = |at: u64| {
        let (time, mut there) = (at as libc::time_t, unsafe {
            std::mem::zeroed::<libc::tm>()
        });
        assert!(unsafe { !libc::gmtime_r(&time, &mut there).is_null() });
        format!(
            "{}/{}:{}:{}",
            there.tm_yday, there.tm_hour, there.tm_min, there.tm_sec
        )
    };
    let (soon, other) = (now + 2 * HOUR, now + 100 * 24 * HOUR);
    let forward = format!("AAA0BBB-1,{},{}", moment(soon), moment(other));
    let back = format!("AAA0BBB-1,{},{}", moment(other), moment(soon + HOUR));
    // What the clock shows five hours from now.
    for (zone, ahead) in [("UTC0", 0), (&forward, HOUR), (&back, 0)] {
        let there = now + 5 * HOUR + ahead;
        let clock = format!("{:02}:{:02}", there / HOUR % 24, there / 60 % 60);
        plan.text(
            &["pool", "--use", "leftover", "--until", &clock],
            zone,
            true,
        );
        let ledger = fs::read(plan.0.path().join(".spool/capacity.json")).unwrap();
        let ledger: Value = serde_json::from_slice(&ledger).unwrap();
        let until = ledger["uses"][""]["until"].as_u64().unwrap();
        assert_eq!(until, (now + 5 * HOUR) / 60 * 60, "{clock} in {zone}");
    }
}

#[test]
fn a_person_says_how_much_of_each_plan_is_used() {
    // Opus would keep a quarter of its week, and grok is used up early.
    let plan = two_plans(LASTS, Some(GONE));
    let mut n = 0;
    let mut takes = || {
        let writer = plan.cli(&["plan", "mission.json", "--all-in"])["action"].clone();
        // A queue keeps to the same.
        n += 1;
        let id = format!("job-{n}");
        plan.cli(&["queue", "add", "mission.json", "--id", &id]);
        let work = plan.cli(&["queue", "work", "--all-in"]);
        let jobs = work["jobs"].as_array().unwrap();
        let job = jobs.iter().find(|job| job["id"] == *id).unwrap();
        assert_eq!(job["writer"], writer, "{work}");
        plan.write("code", "broken");
        writer
    };
    assert_eq!(takes(), "opus");
    let told = plan.cli(&["pool", "--use", "leftover", "--until", "6h"]);
    assert_eq!(told["may_use"]["how"], "leftover");
    assert!(told["may_use"]["until"].as_u64().unwrap() > now() + 5 * HOUR);
    assert!(told["accounts"]["claude"]["lost_until"].is_u64(), "{told}");
    assert!(told["accounts"]["grok"]["lost_until"].is_null(), "{told}");
    assert!(
        told["accounts"]["machine"].is_null(),
        "a model of one's own"
    );
    let line = told["accounts"]["grok"]["says"].as_str().unwrap();
    assert!(
        line.starts_with("Only what would be lost, nothing now, until "),
        "{line}"
    );
    assert_eq!(takes(), "opus");
    // Half of the week is gone, so a share of less than that gives nothing.
    plan.cli(&["pool", "--use", "claude=40"]);
    assert_eq!(takes(), "local");
    plan.cli(&["pool", "--use", "claude=60%,grok=90"]);
    assert_eq!(takes(), "opus");
    let table = plan.text(&["usage", "--table"], "UTC0", true);
    for line in ["Up to 60%.", "Up to 90%."] {
        assert!(table.contains(&format!("Spool may use: {line}")), "{table}");
    }
    plan.cli(&["pool", "--use", "claude=40"]);
    assert_eq!(takes(), "grok");
    plan.cli(&["pool", "--use", "all,claude=pool,grok=pool"]);
    let table = plan.text(&["usage", "--table"], "UTC0", true);
    assert!(!table.contains("Spool may use"), "{table}");
    assert_eq!(takes(), "opus");

    // An account that nobody connected is not listed, unless somebody names it.
    let path = plan.0.path().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["resources"]["grok"]["disabled"] = json!(true);
    fs::write(path, pool.to_string()).unwrap();
    let told = plan.cli(&["pool", "--use", "80%"]);
    assert_eq!(told["accounts"]["grok"]["percent"], 80);
    let says = told["summary"].as_str().unwrap();
    assert_eq!(
        says.lines().skip(1).collect::<Vec<_>>(),
        ["claude  Up to 80%"]
    );
    let table = plan.text(&["usage", "--table"], "UTC0", true);
    assert_eq!(table.matches("Spool may use").count(), 1, "{table}");
    let told = plan.cli(&["pool", "--use", "grok=50%"]);
    let says = told["summary"].as_str().unwrap();
    assert!(
        says.ends_with("\nclaude  Up to 80%\ngrok    Up to 50%"),
        "{says}"
    );
}

#[test]
fn work_that_nobody_waits_for_saves_a_quick_plan_that_runs_out() {
    // Opus is quick, grok is slow, and devin is slow and mostly fails.
    let job = |claude, grok, family: &str, priority: &str, good: usize, mode: &str| {
        let plan = two_plans(claude, grok);
        let edit = |name: &str, changes: &[(&str, &str)]| {
            let path = plan.0.path().join(name);
            let text = fs::read_to_string(&path).unwrap();
            let edited = changes
                .iter()
                .fold(text, |t, (old, new)| t.replace(old, new));
            fs::write(path, edited).unwrap();
        };
        let third = (r#""billing":"local""#, r#""billing":"subscription""#);
        edit("pool.json", &[third, (r#""local""#, r#""devin""#)]);
        let of_family = format!(r#""family":"{family}""#);
        edit("mission.json", &[(r#""family":"fix""#, &of_family)]);
        let mut lines = String::new();
        for (way, seconds, good) in [("opus", 10, 6), ("grok", 600, good), ("devin", 700, 1)] {
            for n in 0..6 {
                let line = json!({"job":format!("{way}-{n}"),"family":family,"way":way,
                    "at":now(),"ms":seconds * 1000,"passed":n < good});
                lines += &format!("{line}\n");
            }
        }
        fs::create_dir_all(plan.0.path().join(".spool/queue")).unwrap();
        plan.write(".spool/queue/results.jsonl", &lines);
        let add = ["queue", "add", "mission.json", "--id", "one", "--priority"];
        plan.cli(&[&add[..], &[priority]].concat());
        plan.cli(&["queue", "work", "--learn", "--allow", "subscription", mode]);
        plan.cli(&["queue", "status", "one"])
    };
    let writer = |claude, grok, family, priority, good, mode| {
        let job = job(claude, grok, family, priority, good, mode);
        job["writer"].as_str().unwrap().to_owned()
    };
    let later = Some((7000, 10, 4));
    let saved = job(GONE, later, "improve-rs", "0", 6, "--all-in");
    assert_eq!(saved["writer"], "grok");
    let why = "grok goes first because the plan of opus is used up before its reset anyway.";
    assert_eq!(saved["why"], why);
    // Nobody has a number for grok or devin. Who mostly fails does not save anything.
    assert_eq!(writer(GONE, None, "improve-rs", "0", 3, "--all-in"), "grok");
    assert_eq!(writer(GONE, None, "improve-rs", "0", 2, "--all-in"), "opus");
    // The quick one has something left as well, so it stays with it.
    let sooner = Some((7000, 10, 1));
    assert_eq!(
        writer(LASTS, sooner, "improve-rs", "0", 6, "--all-in"),
        "opus"
    );
    let gone_too = Some((3000, 200, 1));
    assert_eq!(
        writer(GONE, gone_too, "improve-rs", "0", 6, "--all-in"),
        "opus"
    );
    // Somebody waits for these.
    assert_eq!(writer(GONE, later, "fix", "0", 6, "--all-in"), "opus");
    assert_eq!(
        writer(GONE, later, "improve-rs", "1", 6, "--all-in"),
        "opus"
    );
    // Without all-in nobody asked to use every plan up.
    assert_eq!(
        writer(GONE, later, "improve-rs", "0", 6, "--refresh"),
        "opus"
    );
}

#[test]
fn a_job_moves_on_to_a_plan_that_would_have_something_left() {
    let plan = two_plans(GONE, Some((7000, 10, 4)));
    let edit = |name: &str, change: &dyn Fn(&mut Value)| {
        let path = plan.0.path().join(name);
        let mut value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        change(&mut value);
        fs::write(path, value.to_string()).unwrap();
    };
    edit("pool.json", &|pool| {
        pool["groups"]["machine"]["billing"] = json!("subscription");
        pool["resources"]["grok"]["command"][4] = json!("stop");
    });
    edit("mission.json", &|mission| mission["budget"] = json!(2));
    // Grok stops without an answer. Opus resets first, but it is used up before that.
    let run = plan.cli(&["run", "mission.json", "--id", "one", "--all-in"]);
    assert_eq!(
        (&run["action"], &run["handoffs"]),
        (&json!("grok"), &json!(1))
    );
    assert_eq!(
        (&run["status"], &run["writer"]),
        (&json!("verified"), &json!("local"))
    );
}

/// What each call of a shift with six jobs saw: how many worked at once, and how many had
/// worked before. And what is known of the account then.
fn beside(per_hour: u64, left_bps: u64, most: Option<u64>) -> (Vec<(u64, u64)>, Value) {
    let plan = Plan::new();
    let end = now() + DAY;
    plan.day(per_hour, left_bps, end);
    plan.read(left_bps, end, true);
    if let Some(most) = most {
        plan.write("most", &most.to_string());
    }
    let mut pool: Value =
        serde_json::from_slice(&fs::read(plan.0.path().join("pool.json")).unwrap()).unwrap();
    pool["resources"].as_object_mut().unwrap().remove("local");
    pool["actions"].as_object_mut().unwrap().remove("local");
    pool["resources"]["opus"]["command"][4] = json!("beside");
    plan.write("pool.json", &pool.to_string());
    for n in 0..6 {
        plan.cli(&["queue", "add", "mission.json", "--id", &format!("job-{n}")]);
    }
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(plan.0.path())
        // It does not ask how busy the computer of this test is.
        .env("SPOOL_CORES", "2")
        .args(["queue", "work", "--all-in"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let seen = fs::read_to_string(plan.0.path().join("beside"));
    let seen = seen.unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&out.stdout)));
    let two = |line: &str| {
        let (many, worked) = line.split_once(' ').unwrap();
        (many.parse().unwrap(), worked.parse().unwrap())
    };
    let seen = seen.lines().map(two).collect();
    let usage = plan.cli(&["usage"]);
    (seen, usage["groups"]["claude"].clone())
}

fn most(seen: &[(u64, u64)]) -> u64 {
    seen.iter().map(|&(many, _)| many).max().unwrap()
}

#[test]
fn a_plan_that_would_lose_something_gets_one_place_more() {
    let (seen, account) = beside(50, 7000, None);
    // The next one comes once it shows what that one takes, and not in the same minute.
    assert_eq!(most(&seen), 2, "{seen:?}");
    assert_eq!(account["slots"], 1);
    assert_eq!(account["places"], 2, "{account}");
    let why = account["places_why"].as_str().unwrap();
    assert!(
        why.contains(
            " at once instead of 1, because a shift saw that some of its plan would expire "
        ),
        "{why}"
    );
}

/// The call that runs can take longer than what is left of the week.
#[test]
fn another_place_opens_while_all_of_them_work() {
    let plan = Plan::new();
    let end = now() + DAY;
    plan.day(50, 7000, end);
    plan.read(7000, end, true);
    let path = plan.0.path().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    pool["resources"].as_object_mut().unwrap().remove("local");
    pool["actions"].as_object_mut().unwrap().remove("local");
    pool["groups"].as_object_mut().unwrap().remove("machine");
    pool["resources"]["opus"]["command"][4] = json!("pair");
    plan.write("pool.json", &pool.to_string());
    // Nobody knows yet what a call takes of the part that Spool may use, so there is one place.
    plan.cli(&["pool", "--use", "80%"]);
    for id in ["one", "two"] {
        plan.cli(&["queue", "add", "mission.json", "--id", id]);
    }
    let shift = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(plan.0.path())
        .env("SPOOL_CORES", "2")
        .args(["queue", "work", "--all-in"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let at_work = || {
        let files = fs::read_dir(plan.0.path()).unwrap();
        let names = files.map(|file| file.unwrap().file_name().into_string().unwrap());
        names.filter(|name| name.starts_with("at-work-")).count()
    };
    let until = Instant::now() + Duration::from_secs(20);
    while at_work() == 0 && Instant::now() < until {
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(at_work(), 1);
    // Now it may use all of it, and some of that would be lost.
    plan.cli(&["pool", "--use", "all"]);
    let out = shift.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let beside = fs::read_to_string(plan.0.path().join("beside")).unwrap();
    assert_eq!(beside, "2\n2\n");
}

/// What is left of a plan tells whether another place would help.
#[test]
fn a_shift_reads_its_plans_while_all_of_its_places_are_at_work() {
    let plan = Plan::new();
    let path = plan.0.path().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    pool["resources"].as_object_mut().unwrap().remove("local");
    pool["actions"].as_object_mut().unwrap().remove("local");
    pool["groups"].as_object_mut().unwrap().remove("machine");
    pool["resources"]["opus"]["command"][4] = json!("held");
    plan.write("pool.json", &pool.to_string());
    for id in ["one", "two"] {
        plan.cli(&["queue", "add", "mission.json", "--id", id]);
    }
    plan.write("hold", "");
    let reset = now() + 3;
    plan.write("left", &json!([5000, reset]).to_string());
    let shift = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(plan.0.path())
        .args(["queue", "work", "--all-in", "--for-seconds", "20"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let wait = |done: &dyn Fn() -> bool| {
        let until = Instant::now() + Duration::from_secs(4);
        while !done() && Instant::now() < until {
            thread::sleep(Duration::from_millis(20));
        }
    };
    wait(&|| plan.0.path().join("working").exists());
    plan.write("left", &json!([9000, now() + 7 * DAY]).to_string());
    wait(&|| now() > reset);
    // It looks at once if something changed, and once a minute otherwise.
    plan.cli(&["pool", "--use", "90%"]);
    wait(&|| plan.history().contains("9000"));
    let seen = plan.history();
    plan.cli(&["queue", "stop"]);
    fs::remove_file(plan.0.path().join("hold")).unwrap();
    let out = shift.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(seen.contains("9000"), "{seen}");
}

#[test]
fn a_plan_that_runs_out_anyway_keeps_its_places() {
    let (seen, account) = beside(400, 3000, None);
    assert_eq!((most(&seen), &account["places"]), (1, &json!(1)));
    assert!(account["places_why"].is_null());
}

#[test]
fn an_account_that_refuses_more_calls_gets_no_more() {
    let (seen, account) = beside(50, 7000, Some(1));
    assert_eq!((most(&seen), &account["places"]), (2, &json!(1)));
}

#[test]
fn the_last_tenth_of_a_plan_that_runs_out_is_for_judges_and_what_a_person_puts_first() {
    let plan = Plan::new();
    let end = now() + DAY;
    plan.day(200, 900, end);
    plan.read(900, end, true);
    let path = plan.0.path().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    pool["resources"]["local"]["disabled"] = json!(true);
    plan.write("pool.json", &pool.to_string());
    plan.cli(&["queue", "add", "mission.json", "--id", "any"]);
    let first = [
        "queue",
        "add",
        "mission.json",
        "--id",
        "first",
        "--priority",
        "1",
    ];
    plan.cli(&first);
    plan.cli(&["queue", "work", "--all-in"]);
    let job = |id| plan.cli(&["queue", "status", id]);
    assert_eq!(job("first")["status"], "verified");
    let any = job("any");
    assert_eq!(any["status"], "blocked", "{any}");
    let why = any["why"].as_str().unwrap();
    assert!(
        why.contains("the last tenth of the plan of claude is for judges and second tries"),
        "{why}"
    );
    // While it waits, its place says the same, and not that a quicker agent is busy.
    plan.cli(&["queue", "work", "--all-in", "--for-seconds", "2"]);
    let idle = fs::read(plan.0.path().join(".spool/queue/places.json")).unwrap();
    let idle: Value = serde_json::from_slice(&idle).unwrap();
    let kept = |hour: &Value| hour["claude"]["kept"].as_u64();
    let kept: u64 = idle.as_object().unwrap().values().filter_map(kept).sum();
    assert!(kept > 500, "{idle}");
    // Another plan takes it at once.
    pool["resources"]["local"]["disabled"] = json!(false);
    plan.write("pool.json", &pool.to_string());
    plan.cli(&["queue", "add", "mission.json", "--id", "other"]);
    plan.cli(&["queue", "work", "--all-in"]);
    assert_eq!(job("other")["writer"], "local");
}

#[test]
fn what_a_person_keeps_is_the_reason_why_a_place_stands_idle() {
    for (way, why) in [
        ("80%", "opus: 20% of Claude's week stays for you."),
        (
            "leftover",
            "opus: claude gives only what would be lost, and now nothing would.",
        ),
    ] {
        let plan = Plan::new();
        let end = now() + DAY;
        plan.day(200, 2000, end);
        plan.read(2000, end, true);
        let path = plan.0.path().join("pool.json");
        let mut pool: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        pool["resources"]["local"]["command"][4] = json!("held");
        plan.write("pool.json", &pool.to_string());
        plan.cli(&["pool", "--use", &format!("claude={way}")]);
        for id in ["one", "two"] {
            plan.cli(&["queue", "add", "mission.json", "--id", id]);
        }
        plan.write("hold", "");
        let shift = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(plan.0.path())
            .args(["queue", "work", "--all-in"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        // The model of one's own works, and the plan has a place and nothing to give.
        let until = Instant::now() + Duration::from_secs(8);
        let mut two = Value::Null;
        let works = plan.0.path().join("working");
        while (two["why"].is_null() || !works.exists()) && Instant::now() < until {
            thread::sleep(Duration::from_millis(50));
            two = plan.cli(&["queue", "status", "two"]);
        }
        let busy = format!("{why} Everyone else who may do it is busy.");
        assert_eq!(two["why"], busy, "{two}");
        let status = plan.cli(&["status", "--all-in"]);
        assert_eq!(status["idle_why"]["opus"], "yours", "{status}");
        fs::remove_file(plan.0.path().join("hold")).unwrap();
        let out = shift.wait_with_output().unwrap();
        assert!(out.status.success(), "{out:?}");
    }
}

/// Who works in the evening loses what is left at night.
#[test]
fn the_last_tenth_is_not_kept_for_hours_in_which_no_shift_works() {
    let plan = Plan::new();
    let end = now() + 10 * HOUR;
    fs::create_dir_all(plan.0.path().join(".spool/queue")).unwrap();
    // Three hours of a shift took three percent each, and it works for some seconds more.
    let (mut readings, mut hours) = (String::new(), json!({}));
    for ago in (0..=3).rev() {
        let level = json!({"window":"claude-week","at":now() - ago * HOUR,
            "left_bps":800 + ago * 300,"ends_at":end});
        readings += &format!("{level}\n");
        hours[(now() / HOUR - ago).to_string()] = json!({"":{"ran":3_600_000}});
    }
    plan.write(".spool/usage.jsonl", &readings);
    plan.write(".spool/queue/places.json", &hours.to_string());
    plan.read(800, end, true);
    let path = plan.0.path().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    pool["resources"]["local"]["disabled"] = json!(true);
    plan.write("pool.json", &pool.to_string());
    plan.cli(&["queue", "add", "mission.json", "--id", "any"]);
    plan.cli(&["queue", "work", "--all-in", "--for-seconds", "5"]);
    let any = plan.cli(&["queue", "status", "any"]);
    assert_eq!(any["status"], "verified", "{any}");
}

#[test]
fn a_job_that_only_waits_for_time_says_so_and_until_when() {
    let day = |at: u64| {
        let days = [
            "Thursday",
            "Friday",
            "Saturday",
            "Sunday",
            "Monday",
            "Tuesday",
            "Wednesday",
        ];
        format!("on {} at", days[(at / DAY % 7) as usize])
    };
    let end = (now() / HOUR + 2) * HOUR + 2 * DAY;
    // What is left of the week, how much Spool may use, and what the job says.
    for (left, uses, why) in [
        (0, None, "quota exhausted in window claude-week"),
        (
            900,
            None,
            "the last tenth of the plan of claude is for judges",
        ),
        (2000, Some("80%"), "20% of Claude's week stays for you"),
        (
            5000,
            Some("leftover"),
            "claude gives only what would be lost, and now nothing would",
        ),
    ] {
        let plan = Plan::new();
        let path = plan.0.path().join("pool.json");
        let mut pool: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        pool["resources"]["local"]["disabled"] = json!(true);
        plan.write("pool.json", &pool.to_string());
        plan.day(200, left, end);
        plan.read(left, end, true);
        if let Some(uses) = uses {
            plan.cli(&["pool", "--use", uses]);
        }
        plan.cli(&["queue", "add", "mission.json", "--id", "one"]);
        plan.cli(&["queue", "work", "--all-in"]);
        let job = plan.cli(&["queue", "status", "one"]);
        let said = job["why"].as_str().unwrap();
        assert_eq!(job["reason"], "waiting_for_capacity", "{job}");
        assert!(said.contains(why), "{said}");
        // Only a forecast tells when something would be lost.
        assert_eq!(said.contains(&day(end)), uses != Some("leftover"), "{said}");
    }
}

#[test]
fn a_plan_names_who_gets_the_job_in_a_queue() {
    let edited = |edit: fn(&mut Value)| {
        let plan = Plan::new();
        let path = plan.0.path().join("pool.json");
        let mut pool: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        edit(&mut pool);
        plan.write("pool.json", &pool.to_string());
        plan
    };
    let who = |plan: &Plan| {
        let ask = ["plan", "mission.json", "--all-in"];
        let mut said = plan.cli(&ask);
        let forecast = plan.cli(&[&ask[..], &["--forecast"]].concat());
        assert_eq!(said["action"], forecast["action"]);
        assert_eq!(said["why"], forecast["why"]);
        plan.cli(&["queue", "add", "mission.json", "--id", "one"]);
        plan.cli(&["queue", "work", "--all-in"]);
        let job = plan.cli(&["queue", "status", "one"]);
        (
            said["action"].take(),
            job["action"].clone(),
            said["why"].take(),
        )
    };
    let end = now() + 2 * DAY;
    // It is used up before its reset anyway, so another plan goes first that ends later.
    let plan = edited(|pool| {
        pool["windows"]["own"] =
            json!({"kind":"periodic","limit":100,"seconds":5 * DAY,"anchor":now()});
        pool["groups"]["machine"]["billing"] = json!("subscription");
    });
    plan.day(200, 3000, end);
    plan.read(3000, end, true);
    let (said, got, _) = who(&plan);
    assert_eq!((said, got), (json!("local"), json!("local")));

    // The last tenth of it is kept, so a model of one's own gets the job.
    let plan = edited(|_| {});
    plan.day(200, 900, end);
    plan.read(900, end, true);
    let (said, got, _) = who(&plan);
    assert_eq!((said, got), (json!("local"), json!("local")));

    // Nobody else is there. Outside a queue it may still be used.
    let plan = edited(|pool| pool["resources"]["local"]["disabled"] = json!(true));
    plan.day(200, 900, end);
    plan.read(900, end, true);
    let (said, got, why) = who(&plan);
    assert_eq!((said, got), (json!("opus"), Value::Null));
    let why = why.as_str().unwrap();
    assert!(
        why.contains("In a queue only a job with a `--priority` gets it now"),
        "{why}"
    );
}

#[test]
fn a_plan_with_nothing_left_keeps_no_tenth_for_judges() {
    let plan = Plan::new();
    let end = now() + DAY;
    plan.day(200, 0, end);
    plan.read(0, end, true);
    let path = plan.0.path().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    pool["resources"]["local"]["disabled"] = json!(true);
    plan.write("pool.json", &pool.to_string());
    plan.cli(&["queue", "add", "mission.json", "--id", "any"]);
    plan.cli(&["queue", "work", "--all-in"]);
    let any = plan.cli(&["queue", "status", "any"]);
    let why = any["why"].as_str().unwrap();
    assert!(why.contains("quota exhausted in window"), "{any}");
    assert!(!why.contains("last tenth"), "{any}");
}

/// Its agent can be gone again before it asks for the first time.
#[test]
fn a_job_that_changes_its_agent_at_the_start_leaves_that_tenth_too() {
    let plan = Plan::new();
    let end = now() + DAY;
    plan.day(200, 900, end);
    plan.read(900, end, true);
    let at = |name: &str| plan.0.path().join(name);
    let mut mission: Value =
        serde_json::from_slice(&fs::read(at("mission.json")).unwrap()).unwrap();
    mission["verify"][4] = json!("slow-check");
    plan.write("mission.json", &mission.to_string());
    plan.write("hold", "");
    let work = |id: &str| {
        let work = ["queue", "work", "--all-in"];
        thread::scope(|scope| {
            let work = scope.spawn(|| plan.cli(&work));
            let start = Instant::now();
            while !at("checking").exists() && start.elapsed() < Duration::from_secs(10) {
                thread::sleep(Duration::from_millis(20));
            }
            // It has its agent, and looks at what is there before it asks.
            plan.cli(&["pool", "--off", "local"]);
            let _ = fs::remove_file(at("hold"));
            work.join().unwrap();
        });
        plan.cli(&["queue", "status", id])
    };
    plan.cli(&["queue", "add", "mission.json", "--id", "any"]);
    let any = work("any");
    assert_eq!(
        (&any["status"], &any["units"]),
        (&json!("paused"), &json!(0)),
        "{any}"
    );
    // It goes on as soon as somebody else can take it.
    plan.cli(&["pool", "--on", "local"]);
    plan.cli(&["queue", "work", "--all-in"]);
    let any = plan.cli(&["queue", "status", "any"]);
    assert_eq!(
        (&any["status"], &any["writer"]),
        (&json!("verified"), &json!("local")),
        "{any}"
    );

    // What a person puts first takes what there is.
    for name in ["hold", "checking"] {
        let _ = fs::remove_file(at(name));
    }
    plan.write("hold", "");
    let first = [
        "queue",
        "add",
        "mission.json",
        "--id",
        "first",
        "--priority",
        "1",
    ];
    plan.cli(&first);
    let first = work("first");
    assert_eq!(
        (&first["status"], &first["writer"]),
        (&json!("verified"), &json!("opus")),
        "{first}"
    );
}

#[test]
fn a_plan_says_what_is_likely_left_and_how_many_usual_jobs_that_is() {
    // What an hour took of the week, or none for a week that has only just begun.
    let ask = |per_hour: Option<u64>, older: bool| {
        let plan = Plan::new();
        let end = now() + 2 * DAY;
        if let Some(per_hour) = per_hour {
            plan.day(per_hour, 5000, end);
            plan.read(5000, end, true);
            // For twenty hours one job after the other, each for nearly half an hour. All of
            // their checks end only now, or an older Spool wrote down no other time.
            let job = |n: u64| {
                let mut job = json!({"job":format!("job-{n}"),"family":"fix","way":"opus",
                    "at":now(),"ended":now() - n * HOUR / 2,"ms":29 * 60_000,"passed":true});
                if older {
                    job["at"] = job.as_object_mut().unwrap().remove("ended").unwrap();
                }
                format!("{job}\n")
            };
            fs::create_dir_all(plan.0.path().join(".spool/queue")).unwrap();
            let jobs: String = (0..40).map(job).collect();
            plan.write(".spool/queue/results.jsonl", &jobs);
        } else {
            plan.read(9990, now() + 7 * DAY - 600, true);
        }
        let ledger = plan.0.path().join(".spool/capacity.json");
        let before = (fs::read(&ledger).unwrap(), plan.history());
        let preview = plan.cli(&["plan", "mission.json", "--forecast"]);
        assert_eq!(
            preview["action"],
            plan.cli(&["plan", "mission.json"])["action"]
        );
        assert_eq!((fs::read(&ledger).unwrap(), plan.history()), before);
        let plans = preview["forecast"]["plans"].clone();
        // A computer of one's own is no plan.
        assert_eq!(plans.as_object().unwrap().len(), 1, "{plans}");
        plans["claude-week"].clone()
    };
    let number = |row: &Value, key: &str| row[key].as_u64().unwrap_or_else(|| panic!("{row}"));

    // 90 an hour takes 4320 of the 5000 in the two days, and a job about 45.
    let fast = ask(Some(90), false);
    assert!((670..=690).contains(&number(&fast, "left_bps")), "{fast}");
    assert!((44..=46).contains(&number(&fast, "bps_per_job")), "{fast}");
    assert!((14..=16).contains(&number(&fast, "jobs_left")), "{fast}");

    // 20 an hour takes 960, and a job about 10.
    let slow = ask(Some(20), true);
    assert!((4030..=4050).contains(&number(&slow, "left_bps")), "{slow}");
    assert!((9..=11).contains(&number(&slow, "bps_per_job")), "{slow}");
    assert!((380..=440).contains(&number(&slow, "jobs_left")), "{slow}");

    let unknown = ask(None, false);
    for key in ["left_bps", "sure", "bps_per_job", "jobs_left"] {
        assert!(unknown[key].is_null(), "{key}: {unknown}");
    }
    assert!(unknown["reset_at"].is_u64(), "{unknown}");
}

#[cfg(unix)]
#[test]
fn a_job_that_waits_says_on_which_day_its_account_goes_on() {
    // The first day of 1970 was a Thursday. This place is five hours ahead of UTC.
    let week = ["Thurs", "Fri", "Satur", "Sun", "Mon", "Tues", "Wednes"];
    for hours in [23, 47] {
        let plan = Plan::new();
        let path = plan.0.path().join("mission.json");
        let mut mission: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        mission["allow_resources"] = json!(["opus"]);
        fs::write(&path, mission.to_string()).unwrap();
        let until = (now() + hours * HOUR) / HOUR * HOUR;
        fs::create_dir(plan.0.path().join(".spool")).unwrap();
        let ledger = json!({"spent":{},"pending":{},"cooldowns":{"claude":until}});
        plan.write(".spool/capacity.json", &ledger.to_string());
        plan.cli(&["queue", "add", "mission.json", "--id", "one"]);
        plan.text(&["queue", "work", "--all-in"], "EAST-5", true);
        let job = plan.cli(&["queue", "status", "one"]);
        let there = until + 5 * HOUR;
        let time = match there / HOUR % 24 {
            0 => "12 AM".into(),
            12 => "noon".into(),
            hour @ ..12 => format!("{hour} AM"),
            hour => format!("{} PM", hour - 12),
        };
        let day = week[(there / DAY % 7) as usize];
        let said = format!("group claude paused until {day}day at {time}");
        let why = job["why"].as_str().unwrap();
        assert!(
            why.lines().any(|line| line.ends_with(&said)),
            "{said}: {why}"
        );
    }
}
