//! What was left of each limit over time, and what will be. All readings are made up.
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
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
fn an_early_reset_is_known_even_while_the_ledger_refuses_it() {
    let plan = Plan::new();
    plan.read(4500, now() + 2 * DAY, true);
    plan.read(10_000, now() + 7 * DAY, false);
    let week = &plan.cli(&["usage"])["windows"]["claude-week"];
    assert_eq!(week["error"], "collector unavailable");
    assert_eq!(week["past"][0]["left_bps"], 4500);
    assert_eq!(week["past"][0]["early"], true);
    let text = week["summary"].as_str().unwrap();
    // The five days before it tell the pace.
    let start = "At this pace 23% of Claude's week is left in 7 days. It started over early, ";
    assert!(text.starts_with(start), "{text}");
    assert!(
        text.contains(" with 45% left. Until its old end, on "),
        "{text}"
    );
    assert!(text.ends_with(", it gives no work."), "{text}");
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
    let table = plan.text(&["usage", "--table"], "EAST-5", true);
    assert!(
        table.lines().next().unwrap().ends_with(" at 11 PM."),
        "{table}"
    );
}
