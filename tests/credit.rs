//! A credit that a person read on a page, through the command line with a made-up worker.
use serde_json::{Value, json};
use std::{
    fs,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

const DAY: u64 = 86_400;
/// What the file `used` says goes where the worker of the API tells its tokens.
const WORKER: &str = r#"
import json, sys
from pathlib import Path
root = Path(__file__).parent
assert json.load(sys.stdin)["role"] == "writer"
with (root / "calls").open("a") as log:
    print("call", file=log)
print((root / "used").read_text(), file=sys.stderr)
print(json.dumps(dict(brief="done", edits=dict(code="fixed"))))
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

    fn left(&self) -> u64 {
        let (_, usage) = self.cli(&["usage"]);
        let credit = &usage["windows"]["anthropic-grant"]["credit"];
        credit["left_micro_usd"].as_u64().unwrap()
    }

    fn calls(&self) -> usize {
        let log = fs::read_to_string(self.0.path().join("calls"));
        log.unwrap_or_default().lines().count()
    }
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
        text.contains("$0 of $2.00 left. The next one is $4.00 and comes in "),
        "{text}"
    );
    let (fine, said) = f.cli(&["credit", "anthropic", "--left", "1", "--of", "2"]);
    assert!(!fine);
    assert!(said["error"].as_str().unwrap().contains("--ends"), "{said}");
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
    assert_eq!(credit["ends_at"], ended + 30 * DAY);
    // There is something left, so nothing came in its place.
    let (fine, said) = f.cli(&came);
    assert!(!fine);
    assert!(
        said["error"].as_str().unwrap().contains("not used up"),
        "{said}"
    );
}
