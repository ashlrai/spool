//! A credit that a person read on a page, through the command line with a made-up worker.
use serde_json::{Value, json};
use std::{
    fs,
    process::Command,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const DAY: u64 = 86_400;
/// What the file `used` says goes where the worker of the API tells its tokens. It gets
/// the job wrong once if there is a file `wrong`.
const WORKER: &str = r#"
import json, sys
from pathlib import Path
root = Path(__file__).parent
role = json.load(sys.stdin)["role"]
if "gone" in sys.argv:
    print(json.dumps(dict(version=1, status="uncertain", stage="transport")))
    sys.exit(70)
if (root / "refuses").exists():
    print(json.dumps(dict(version=1, status="quota_paused")))
    sys.exit(75)
with (root / "calls").open("a") as log:
    print("call", file=log)
print((root / "used").read_text(), file=sys.stderr)
wrong = root / "wrong"
code = "wrong" if wrong.exists() else "fixed"
wrong.unlink(missing_ok=True)
print(json.dumps(dict(brief="done", edits=dict(code=code) if role == "writer" else {})))
"#;

struct Fixture(tempfile::TempDir);

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.unwrap().as_secs()
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let check = "import sys; sys.exit(open('code').read() != 'fixed')";
        let mission = json!({
            "version":1,"root":".","files":["code"],"writable":["code"],"family":"repair","goal":"repair",
            "timeout_ms":10000,"budget":2,"verify":["python3","-I","-S","-c",check]
        });
        let worker = root.join("worker.py");
        let pool = json!({
            "version":1,"default":"api",
            "windows":{"anthropic-grant":{"kind":"observed","limit":10000,"max_age_seconds":300}},
            "groups":{"anthropic":{"billing":"credit","slots":1,"limit":100,"windows":["anthropic-grant"]}},
            "resources":{"api":{"command":["python3","-I","-S",worker,"anthropic","--model","claude-opus-5-6"],
                "group":"anthropic","units":1,"context_bytes":8192}},
            "actions":{"api":{"writer":"api"}}
        });
        for (name, text) in [
            ("worker.py", WORKER.into()),
            ("code", "broken".into()),
            ("mission.json", mission.to_string()),
            ("pool.json", pool.to_string()),
        ] {
            fs::write(root.join(name), text).unwrap();
        }
        let f = Self(dir);
        f.uses(json!([{"model":"claude-opus-5-6","input":1000,"output":500}]));
        f
    }

    fn uses(&self, rows: Value) {
        let text = json!({"used":rows}).to_string();
        fs::write(self.0.path().join("used"), text).unwrap();
    }

    fn cli(&self, args: &[&str]) -> (bool, Value) {
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(self.0.path())
            .args(args)
            .output()
            .unwrap();
        let said = if out.stdout.is_empty() {
            &out.stderr
        } else {
            &out.stdout
        };
        (out.status.success(), serde_json::from_slice(said).unwrap())
    }

    /// The inbox asks for the next credit, with the clock on the wall of that place.
    fn asked(&self, zone: &str) -> Option<Value> {
        let mut inbox = Command::new(env!("CARGO_BIN_EXE_spool"));
        let inbox = inbox.current_dir(self.0.path()).env("TZ", zone);
        let out = inbox.arg("inbox").output().unwrap();
        let all: Value = serde_json::from_slice(&out.stdout).unwrap();
        let mut all = all["entries"].as_array().unwrap().iter();
        all.find(|entry| entry["kind"] == "credit").cloned()
    }

    fn enter(&self, left: &str, ends: u64, more: &[&str]) -> Value {
        let ends = ends.to_string();
        let mut args = vec![
            "credit",
            "anthropic",
            "--left",
            left,
            "--of",
            "200",
            "--ends",
            &ends,
        ];
        args.extend(more);
        let (fine, said) = self.cli(&args);
        assert!(fine, "{said}");
        said
    }

    fn run(&self, id: &str) -> (bool, Value) {
        self.cli(&["run", "mission.json", "--id", id, "--all-in"])
    }

    /// Beside the credit a plan with so many calls, which ends sooner.
    fn plan(&self, calls: u64) {
        let file = self.0.path().join("pool.json");
        let mut pool: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        pool["windows"]["week"] =
            json!({"kind":"expires","limit":calls,"expires_at":now() + 3 * DAY});
        pool["groups"]["plan"] =
            json!({"billing":"subscription","slots":1,"limit":100,"windows":["week"]});
        pool["resources"]["plan"] = pool["resources"]["api"].clone();
        pool["resources"]["plan"]["group"] = json!("plan");
        pool["actions"]["plan"] = json!({"writer":"plan"});
        fs::write(file, pool.to_string()).unwrap();
    }

    fn left(&self) -> u64 {
        let (_, usage) = self.cli(&["usage"]);
        let credit = &usage["windows"]["anthropic-grant"]["credit"];
        credit["left_micro_usd"].as_u64().unwrap()
    }

    /// Changes what the ledger says of the credit.
    fn edit(&self, change: impl FnOnce(&mut Value)) {
        let path = self.0.path().join(".spool/capacity.json");
        let mut ledger: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        change(&mut ledger["usage"]["anthropic-grant"]["credit"]);
        fs::write(&path, ledger.to_string()).unwrap();
    }

    /// Its last day has come.
    fn end(&self) {
        self.edit(|credit| credit["ends_at"] = json!(now() - 60));
    }

    /// What was left of each that ended and what calls used of it, the last one first.
    fn ended(&self) -> (Value, String) {
        let (fine, said) = self.cli(&["credit", "anthropic", "--ended"]);
        assert!(fine, "{said}");
        let rows = said["ended"].as_array().unwrap().iter();
        let rows = rows.map(|row| json!([row["left_micro_usd"], row["used_micro_usd"]]));
        let text = said["summary"].as_str().unwrap().to_owned();
        (rows.collect(), text)
    }

    fn calls(&self) -> usize {
        let log = fs::read_to_string(self.0.path().join("calls"));
        log.unwrap_or_default().lines().count()
    }
}

#[test]
fn a_credit_is_not_entered_beside_a_shift_that_could_not_read_it() {
    let f = Fixture::new();
    let queue = f.0.path().join(".spool/queue");
    fs::create_dir_all(&queue).unwrap();
    // Only a shift of 0.1.12 or older says nothing about itself.
    let shift = fs::File::create(queue.join("worker.lock")).unwrap();
    shift.lock().unwrap();
    let ends = (now() + 20 * DAY).to_string();
    let args = [
        "credit",
        "anthropic",
        "--left",
        "$1",
        "--of",
        "200",
        "--ends",
        &ends,
    ];
    let (fine, said) = f.cli(&args);
    assert!(!fine);
    assert!(said.to_string().contains("spool queue stop"), "{said}");
    assert!(!f.0.path().join(".spool/capacity.json").exists());
    fs::write(queue.join("worker.json"), "{}").unwrap();
    assert!(f.cli(&args).0);
    fs::remove_file(queue.join("worker.json")).unwrap();
    assert!(f.cli(&args).0, "it is there already");
}

#[test]
fn a_call_takes_what_it_cost_from_the_credit() {
    let f = Fixture::new();
    let ends = now() + 20 * DAY;
    assert!(!f.run("unread").0, "nobody has said what is left");
    let said = f.enter("$1", ends, &["--monthly"]);
    assert_eq!(said["window"], "anthropic-grant");
    assert_eq!(f.left(), 1_000_000);
    let (fine, result) = f.run("first");
    assert!(fine, "{result}");
    // 1000 tokens at 4 dollars a million and 500 at 20.
    assert_eq!(f.left(), 1_000_000 - 14_000);
    // Nobody knows what this one cost. All that it could cost stays taken: its context and
    // the instructions, 8192 and 16384 tokens, and the longest answer, 4096.
    f.uses(json!([]));
    assert!(f.run("silent").0);
    let most = (8192 + 16_384) * 4 + 4096 * 20;
    assert_eq!(f.left(), 1_000_000 - 14_000 - most);

    let (_, usage) = f.cli(&["usage"]);
    let window = &usage["windows"]["anthropic-grant"];
    assert_eq!(window["reset_at"], ends);
    assert_eq!(window["credit"]["counted"], true);
    // A new look at the page puts it right.
    f.enter("150", ends, &[]);
    assert_eq!(f.left(), 150_000_000);
}

#[test]
fn what_a_call_did_not_need_comes_back_also_when_another_one_is_lost() {
    let f = Fixture::new();
    let file = f.0.path().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    pool["groups"]["here"] = json!({"billing":"local","slots":2,"limit":100});
    let worker = f.0.path().join("worker.py");
    for name in ["plain", "gone"] {
        pool["resources"][name] = json!({"command":["python3","-I","-S",worker,name],
            "group":"here","units":1,"context_bytes":8192});
    }
    pool["actions"]["api"] = json!({"writer":"plain","readers":["api","gone"]});
    fs::write(&file, pool.to_string()).unwrap();
    let mission = f.0.path().join("mission.json");
    let mut wants: Value = serde_json::from_slice(&fs::read(&mission).unwrap()).unwrap();
    wants["budget"] = json!(6);
    fs::write(&mission, wants.to_string()).unwrap();

    f.enter("$1", now() + 20 * DAY, &["--monthly"]);
    let (fine, said) = f.run("first");
    assert!(!fine && said.to_string().contains("gone"), "{said}");
    assert_eq!(f.calls(), 1, "{said}");
    assert_eq!(f.left(), 1_000_000 - 14_000);
}

#[test]
fn a_refusal_without_a_time_does_not_put_a_credit_aside_until_it_ends() {
    // The person can fill up one that is nearly used up.
    for left in ["180", "1.50"] {
        let f = Fixture::new();
        f.enter(left, now() + 20 * DAY, &[]);
        fs::write(f.0.path().join("refuses"), "").unwrap();
        assert!(!f.run("refused").0);
        let (_, usage) = f.cli(&["usage"]);
        let until = usage["groups"]["anthropic"]["paused_until"].as_u64();
        let until = until.unwrap_or_else(|| panic!("{usage}"));
        assert!((now()..=now() + 300).contains(&until), "{left}: {until}");
    }
}

#[test]
fn the_pace_counts_the_calls_that_a_credit_covers() {
    let f = Fixture::new();
    let most = (8192 + 16_384) * 4 + 4096 * 20;
    for (left, calls) in [("0.50", 500_000 / most), ("0.10", 0)] {
        // An hour and a half, so that most of it is for the next one.
        f.enter(left, now() + 5400, &[]);
        let (_, usage) = f.cli(&["usage", "--pace"]);
        let worker = &usage["pace"]["workers"]["api"];
        assert_eq!(worker["funded"], calls, "{worker}");
        let next = usage["pace"]["mix"]["calls"]["api"].as_u64().unwrap_or(0);
        assert!(next <= calls, "{next}");
        assert_eq!(next > 0, calls > 0);
    }
}

#[test]
fn nothing_goes_beyond_a_credit() {
    let f = Fixture::new();
    let later = now() + 20 * DAY;
    let blocked = (now() + 9 * DAY).to_string();
    for (left, ends, more) in [
        // One call could cost 18 cents.
        ("0.18", later, &[][..]),
        ("-0.54", later, &[]),
        // It could end after the credit.
        ("150", now() + 3000, &[]),
        (
            "150",
            later,
            &["--blocked-until", &blocked, "--because", "its own limit"],
        ),
    ] {
        f.enter(left, ends, more);
        let (fine, why) = f.run("refused");
        assert!(!fine, "{left} until {ends}: {why}");
        assert_eq!(f.calls(), 0);
    }
    let (fine, said) = f.cli(&["credit", "anthropic", "--left", "0", "--of", "200"]);
    assert!(fine && said["ends_at"].is_null(), "{said}");
    let text = said["summary"].as_str().unwrap();
    assert!(text.ends_with("$0 of $200 left."), "{text}");
    assert!(!f.run("empty").0);
    assert_eq!(
        f.cli(&["usage"]).1["windows"]["anthropic-grant"]["remaining"],
        0
    );
    assert_eq!(f.calls(), 0);
    f.enter("0.19", later, &[]);
    assert!(f.run("last").0);
    assert_eq!(f.calls(), 1);
}

#[test]
fn the_usage_says_why_a_credit_gives_nothing() {
    let f = Fixture::new();
    let blocked = (now() + 9 * DAY + 60).to_string();
    let more = ["--blocked-until", &blocked, "--because", "its own limit"];
    f.enter("150", now() + 20 * DAY, &more);
    let table = || {
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(f.0.path())
            .args(["usage", "--table"])
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    let text = table();
    assert!(text.contains("blocked for 9d 0h"), "{text}");
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        text.contains("credit is blocked: its own limit. It pays again"),
        "{text}"
    );
    // Nobody has to say why, and one that ends first never pays again.
    f.enter("150", now() + 5 * DAY, &["--blocked-until", &blocked]);
    let text = table().split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(text.contains("credit is blocked."), "{text}");
    assert!(!text.contains("pays again"), "{text}");
    // One that is used up gave no share. It has nothing left.
    f.enter("0", now() + 20 * DAY, &[]);
    let text = table();
    assert!(text.contains("is used up"), "{text}");
    assert!(!text.contains("share for today"), "{text}");
}

#[test]
fn who_has_entered_no_credit_yet_reads_how() {
    let f = Fixture::new();
    let how = "spool credit --left LEFT --of ALL --ends DAY -- anthropic-grant";
    let (_, said) = f.run("first");
    let said = said.to_string();
    assert!(said.contains(how), "{said}");
    assert!(!said.contains("usage --refresh"), "{said}");
    let (_, said) = f.cli(&["doctor", "--all-in"]);
    let why = said["resources"]["api"]["why"].as_str().unwrap();
    assert!(why.contains(how), "{why}");
    let (_, said) = f.cli(&["usage"]);
    assert_eq!(said["windows"]["anthropic-grant"]["enter"], how, "{said}");
    f.enter("150", now() + 20 * DAY, &[]);
    let (_, said) = f.cli(&["usage"]);
    assert!(said["windows"]["anthropic-grant"]["enter"].is_null());
}

#[test]
fn a_window_whose_name_starts_with_a_hyphen_can_still_be_entered() {
    let f = Fixture::new();
    let path = f.0.path().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let window = pool["windows"]["anthropic-grant"].take();
    pool["windows"] = json!({"-grant": window});
    pool["groups"]["anthropic"]["windows"] = json!(["-grant"]);
    fs::write(&path, pool.to_string()).unwrap();
    let how = "spool credit --left LEFT --of ALL --ends DAY -- -grant";
    let (_, said) = f.cli(&["usage"]);
    assert_eq!(said["windows"]["-grant"]["enter"], how, "{said}");
    let ends = (now() + 20 * DAY).to_string();
    let (fine, said) = f.cli(&[
        "credit", "--left", "150", "--of", "200", "--ends", &ends, "--", "-grant",
    ]);
    assert!(fine, "{said}");
}

#[test]
fn what_cannot_be_a_credit_is_refused() {
    let f = Fixture::new();
    let later = (now() + DAY).to_string();
    for (account, left, of, ends, why) in [
        (
            "openai",
            "1",
            "2",
            later.as_str(),
            "choose from anthropic-grant",
        ),
        ("anthropic", "3", "2", &later, "cannot be more"),
        ("anthropic", "0", "0", &later, "cannot be more"),
        ("anthropic", "1", "2", "2020-01-01", "it has ended"),
    ] {
        let (fine, said) = f.cli(&[
            "credit", account, "--left", left, "--of", of, "--ends", ends,
        ]);
        assert!(!fine);
        assert!(said["error"].as_str().unwrap().contains(why), "{said}");
    }
    // The next one comes with the next month, if nothing else is known.
    let empty = [
        "credit",
        "anthropic",
        "--left",
        "0",
        "--of",
        "2",
        "--monthly",
        "--next",
        "4",
    ];
    let (fine, said) = f.cli(&empty);
    let (comes, at) = (said["ends_at"].as_u64().unwrap(), now());
    assert!(
        fine && comes > at && comes <= at + 31 * DAY && comes % DAY == 0,
        "{said}"
    );
    assert_eq!(said["credit"]["next_micro_usd"], 4_000_000);
    let text = said["summary"].as_str().unwrap();
    assert!(
        text.contains("$0 of $2.00 left. The next one is $4.00 and comes on "),
        "{text}"
    );
    let (fine, said) = f.cli(&["credit", "anthropic", "--left", "1", "--of", "2"]);
    assert!(!fine);
    assert!(said["error"].as_str().unwrap().contains("--ends"), "{said}");
    let (fine, said) = f.cli(&["credit", "anthropic", "--left", "0"]);
    assert!(!fine);
    let why = said["error"].as_str().unwrap();
    assert!(why.starts_with("--of is missing"), "{said}");
}

#[test]
fn a_credit_gives_its_share_of_a_day_and_a_plan_with_more_time_goes_first() {
    let f = Fixture::new();
    f.plan(2);
    // Of two dollars for 20 days, ten cents go on a day. This call costs 20.
    f.enter("2", now() + 20 * DAY, &[]);
    f.uses(json!([{"model":"claude-opus-5-6","input":1000,"output":10_000}]));
    let who = |id: &str| {
        let (fine, said) = f.run(id);
        (fine, said["action"].clone())
    };
    // The plan has less time, so it goes first until it is used up.
    assert_eq!(who("first"), (true, json!("plan")));
    assert_eq!(who("second"), (true, json!("plan")));
    assert_eq!(f.left(), 2_000_000);
    assert_eq!(who("third"), (true, json!("api")));
    let left = f.left();
    let (fine, why) = f.run("fourth");
    assert!(
        !fine && why.to_string().contains("gave its share for today"),
        "{why}"
    );
    assert_eq!((f.left(), f.calls()), (left, 3));
    let (_, usage) = f.cli(&["usage"]);
    let window = &usage["windows"]["anthropic-grant"];
    assert_eq!(window["gave_share"], true);
    assert!(
        window["summary"]
            .as_str()
            .unwrap()
            .contains("its share for today")
    );
    // Whoever does not ask for all plans to be used up decides alone.
    assert!(
        f.cli(&["run", "mission.json", "--id", "fifth", "--allow", "credit"])
            .0
    );
    assert_eq!(f.calls(), 4);
}

#[test]
fn a_credit_that_gave_its_share_and_then_ended_has_no_share_for_today() {
    let f = Fixture::new();
    f.enter("0.5", now() + 2 * DAY, &[]);
    // Most of what was there went yesterday.
    let seen = |ends: u64| {
        let line = |hours: u64, left: u64| {
            let at = now() - hours * 3600;
            json!({"window":"anthropic-grant","at":at,"left_bps":left,"ends_at":ends}).to_string()
        };
        let lines = [line(23, 100), line(20, 25)].join("\n") + "\n";
        fs::write(f.0.path().join(".spool/usage.jsonl"), lines).unwrap();
    };
    seen(now() + 2 * DAY);
    let (fine, why) = f.run("first");
    let why = why.to_string();
    assert!(!fine && why.contains("its share for today"), "{why}");
    seen(now() - 60);
    f.end();
    let (fine, why) = f.run("second");
    let why = why.to_string();
    assert!(!fine && why.contains("expired window"), "{why}");
    assert!(!why.contains("today"), "{why}");
    let (_, usage) = f.cli(&["usage"]);
    let window = &usage["windows"]["anthropic-grant"];
    assert_eq!(window["gave_share"], false, "{window}");
    // Nobody can use what was left.
    let limit = &usage["accounts"][0]["limits"][0];
    assert_eq!(limit["dollars_left"], 0.0, "{limit}");
}

#[test]
fn a_correction_of_how_much_there_was_uses_nothing_up() {
    let f = Fixture::new();
    let ends = now() + 28 * DAY;
    let enter = |of: &[&str]| {
        let ends = ends.to_string();
        let args = ["credit", "anthropic", "--left", "180", "--ends", &ends];
        let (fine, said) = f.cli(&[&args[..], of].concat());
        assert!(fine, "{said}");
    };
    // A tenth of it was gone before, which the first entry did not say.
    enter(&[]);
    std::thread::sleep(Duration::from_millis(1100));
    enter(&["--of", "200"]);
    let window = |name: &str| {
        let (_, usage) = f.cli(&["usage"]);
        usage["windows"]["anthropic-grant"][name].clone()
    };
    assert_ne!(window("gave_share"), true, "{}", window("summary"));
    assert!(f.run("first").0);
    // It was not that much either. Nothing came back, so no new time began.
    std::thread::sleep(Duration::from_millis(1100));
    enter(&["--of", "190"]);
    let kept = fs::read_to_string(f.0.path().join(".spool/usage.jsonl")).unwrap();
    assert!(!kept.contains("ended_at"), "{kept}");
}

#[test]
fn a_credit_that_gave_its_share_gets_no_job_of_a_queue_and_no_second_try() {
    let f = Fixture::new();
    f.plan(1);
    f.enter("2", now() + 20 * DAY, &[]);
    f.uses(json!([{"model":"claude-opus-5-6","input":1000,"output":10_000}]));
    // Somebody took the share of this day by hand.
    let by_hand = ["run", "mission.json", "--id", "hand", "--action", "api"];
    assert!(f.cli(&[&by_hand[..], &["--allow", "credit"]].concat()).0);
    let left = f.left();
    let file = f.0.path().join("mission.json");
    let mut mission: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    mission["attempts"] = json!(2);
    fs::write(&file, mission.to_string()).unwrap();
    // The plan has one call and gets it wrong. Only the credit could try again.
    fs::write(f.0.path().join("wrong"), "").unwrap();
    let (fine, said) = f.run("twice");
    assert!(!fine || said["status"] != "verified", "{said}");
    assert_eq!((f.left(), f.calls()), (left, 2));
    assert!(f.cli(&["queue", "add", "mission.json", "--id", "later"]).0);
    f.cli(&["queue", "work", "--all-in"]);
    assert_eq!((f.left(), f.calls()), (left, 2));
}

#[test]
fn a_job_that_began_with_a_credit_ends_with_it() {
    let f = Fixture::new();
    f.enter("2", now() + 20 * DAY, &[]);
    f.uses(json!([{"model":"claude-opus-5-6","input":1000,"output":10_000}]));
    let file = f.0.path().join("mission.json");
    let mut mission: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    mission["attempts"] = json!(2);
    fs::write(&file, mission.to_string()).unwrap();
    // The first try takes the share of the day and is wrong.
    fs::write(f.0.path().join("wrong"), "").unwrap();
    let (fine, said) = f.run("twice");
    assert!(fine && said["status"] == "verified", "{said}");
    assert_eq!(f.calls(), 2);
}

#[test]
fn the_next_monthly_credit_is_asked_for_once_it_should_be_there() {
    let f = Fixture::new();
    let came = ["credit", "anthropic", "--came"];
    assert!(!f.cli(&came).0);
    let entry = || {
        let all = f.cli(&["inbox"]).1["entries"].clone();
        let mut all = all.as_array().unwrap().clone().into_iter();
        all.find(|entry| entry["kind"] == "credit")
    };
    let enter = [
        "credit",
        "anthropic",
        "--left",
        "0",
        "--of",
        "2",
        "--monthly",
    ];
    assert!(f.cli(&[&enter[..], &["--next", "4"]].concat()).0);
    assert_eq!(entry(), None);

    // The day has come.
    let ended = now() - 60;
    let path = f.0.path().join(".spool/capacity.json");
    let mut ledger: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    ledger["usage"]["anthropic-grant"]["credit"]["ends_at"] = json!(ended);
    fs::write(&path, ledger.to_string()).unwrap();
    // Once a day, and a day ends at midnight here. It is another day in one of these.
    let zones = [("WEST12", -12), ("EAST-14", 14)];
    // Windows has its own way to say where it is.
    for (zone, hours) in zones.into_iter().filter(|_| cfg!(unix)) {
        let day = now().saturating_add_signed(hours * 3600) / DAY;
        let id = f.asked(zone).unwrap()["id"].clone();
        assert!(
            id.as_str().unwrap().ends_with(&format!("-{day}")),
            "{id} {day}"
        );
    }
    let asks = entry().unwrap();
    assert_eq!(asks["ask"], "Is Anthropic's credit there again?");
    assert_eq!(asks["answers"][0]["label"], "Yes, $4.00");
    let id = asks["id"].as_str().unwrap();
    let (fine, said) = f.cli(&["inbox", "answer", id, "came"]);
    assert!(fine, "{said}");
    assert_eq!(entry(), None);
    let ledger: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let credit = &ledger["usage"]["anthropic-grant"]["credit"];
    assert_eq!(
        (&credit["left"], &credit["of"]),
        (&json!(4_000_000), &json!(4_000_000))
    );
    let later = |credit: &Value| (credit["ends_at"].as_u64().unwrap() - ended) / DAY;
    assert!((28..=31).contains(&later(credit)), "{credit}");
    assert_eq!(f.ended().0, json!([[0, 0]]), "others used up the last one");
    // Nobody said anything for three months. It came each month, and the last one is there.
    let mut ledger = ledger;
    let ended = now() - 95 * DAY;
    ledger["usage"]["anthropic-grant"]["credit"]["ends_at"] = json!(ended);
    fs::write(&path, ledger.to_string()).unwrap();
    let id = entry().unwrap()["id"].as_str().unwrap().to_owned();
    let (fine, said) = f.cli(&["inbox", "answer", &id, "came"]);
    assert!(fine, "{said}");
    assert_eq!(entry(), None);
    let ledger: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let credit = &ledger["usage"]["anthropic-grant"]["credit"];
    let later = (credit["ends_at"].as_u64().unwrap() - ended) / DAY;
    assert!((120..=123).contains(&later), "{credit}");
    // There is something left, so nothing came in its place.
    let (fine, said) = f.cli(&came);
    assert!(!fine);
    assert!(
        said["error"].as_str().unwrap().contains("not used up"),
        "{said}"
    );
}

#[test]
fn a_credit_that_ended_keeps_what_was_left_and_what_calls_used() {
    let f = Fixture::new();
    let later = now() + 20 * DAY;
    let call = |id: &str| f.cli(&["run", "mission.json", "--id", id, "--allow", "credit"]);
    // Nobody has said what is left.
    let (rows, text) = f.ended();
    assert_eq!(rows, json!([]));
    assert!(text.ends_with("is unknown."), "{text}");

    f.enter("200", later, &[]);
    let (rows, text) = f.ended();
    assert_eq!(rows, json!([]));
    assert!(text.ends_with("has ended yet."), "{text}");
    f.end();
    let unused = json!([200_000_000, 0]);
    let (rows, text) = f.ended();
    assert_eq!(rows, json!([unused]));
    assert!(
        text.contains("$200 of $200 was left when it ended"),
        "{text}"
    );
    assert!(
        text.ends_with("Spool's own calls used of it is $0."),
        "{text}"
    );

    // Others use this one too, which only the page shows.
    f.enter("1", later, &[]);
    assert!(call("some").0);
    f.enter("0.9", later, &[]);
    assert_eq!(f.ended().0, json!([unused]));
    f.end();
    let partly = json!([900_000, 14_000]);
    assert_eq!(f.ended().0, json!([partly, unused]));

    // 2500 tokens at 4 dollars a million and 9000 at 20.
    f.enter("0.19", later, &[]);
    f.uses(json!([{"model":"claude-opus-5-6","input":2500,"output":9000}]));
    assert!(call("all").0);
    assert_eq!(f.left(), 0);
    // The next one is there before the last day of this one.
    f.enter("150", later + 30 * DAY, &[]);
    let fully = json!([0, 190_000]);
    assert_eq!(f.ended().0, json!([fully, partly, unused]));
}

#[test]
fn what_calls_used_of_a_credit_from_an_older_spool_is_unknown() {
    let f = Fixture::new();
    f.enter("1", now() + 20 * DAY, &[]);
    f.edit(|credit| {
        let old = credit.as_object_mut().unwrap();
        assert!(old.remove("used").is_some());
    });
    assert!(f.run("one").0);
    f.end();
    let (rows, text) = f.ended();
    assert_eq!(rows, json!([[986_000, null]]));
    assert!(
        text.ends_with("Spool's own calls used of it is unknown."),
        "{text}"
    );
}
