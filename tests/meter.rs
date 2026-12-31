//! Exercise the CLI and durable ledger with offline collector and worker doubles.
use serde_json::{Value, json};
use std::{
    fs,
    io::{Seek, Write},
    process::Command,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const DOUBLE: &str = r#"
import json, sys, time
from pathlib import Path
root = Path(__file__).parent
role = sys.argv[1]
if role == "verify":
    sys.exit(0 if Path("code").read_text() == "fixed" else 1)
if role == "collect":
    assert not sys.stdin.read() and not Path("code").exists()
    print("PRIVATE_STDERR", file=sys.stderr)
    mode = (root / "mode").read_text()
    with (root / "polls").open("a") as log:
        print(mode, file=log)
    sample = json.loads((root / "sample").read_text())
    sample["observed_at"] = int(time.time())
    readings = sample["windows"]
    if mode == "stale":
        sample["observed_at"] -= 60
    elif mode == "missing":
        del readings["day"]
    elif mode == "extra":
        readings["other"] = readings["day"]
    elif mode == "substitute":
        readings["other"] = readings.pop("day")
    elif mode == "invalid":
        readings["account"]["remaining_bps"] = 0
        readings["day"]["remaining_bps"] = 10001
    elif mode in ("disabled", "slow-disabled"):
        readings["account"]["remaining_bps"] = 0
        del readings["day"]
        sample["disabled_windows"] = ["day"]
    elif mode == "malformed":
        print('{"version":"PRIVATE_PAYLOAD"}')
        sys.exit(0)
    elif mode == "late":
        sys.exit(75)
    elif mode in ("signed-out", "busy"):
        print(json.dumps(dict(version=1, reason="Signed out. Run provider login.")))
        sys.exit(75 if mode == "busy" else 1)
    elif mode in ("slow", "slow-failure"):
        (root / "paused").touch()
        deadline = time.monotonic() + 8
        while not (root / "release").exists() and time.monotonic() < deadline:
            time.sleep(0.01)
        if mode == "slow-failure":
            sys.exit(1)
    print(json.dumps(sample))
    if mode == "slow-disabled":
        time.sleep(2.1)
    sys.exit(1 if mode == "offline" else 0)
assert json.load(sys.stdin)["role"] == "writer"
with (root / "calls").open("a") as log:
    print(role, file=log)
print(json.dumps(dict(brief="reviewed", edits=dict(code="fixed"))))
"#;

struct Fixture {
    dir: tempfile::TempDir,
    pool: Value,
    sample: Value,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("double.py"), DOUBLE).unwrap();
        fs::write(root.join("code"), "broken").unwrap();
        fs::write(root.join("mode"), "ok").unwrap();
        let command = |role: &str| json!(["python3", "-I", "-S", root.join("double.py"), role]);
        let observed = json!({"kind":"observed","limit":11,"max_age_seconds":300});
        let pool = json!({
            "version":1,"default":"local",
            "windows":{"account":observed,"day":observed,"other":observed,"month":{"kind":"monthly","limit":3}},
            "collectors":{"provider":{"command":command("collect"),"windows":["account","day"]}},
            "groups":{
                "machine":{"billing":"local","slots":1,"limit":10},
                "plan":{"billing":"subscription","slots":1,"limit":10,"windows":["account"]}
            },
            "resources":{
                "local":{"command":command("local"),"group":"machine","units":1,"context_bytes":8192},
                "remote":{"command":command("remote"),"group":"plan","units":2,"context_bytes":8192,"windows":["day"]}
            },
            "actions":{"local":{"writer":"local"},"remote":{"writer":"remote"}}
        });
        let mission = json!({
            "version":1,"root":".","files":["code"],"writable":["code"],"family":"repair",
            "goal":"repair","timeout_ms":10000,"budget":2,"verify":command("verify")
        });
        fs::write(root.join("mission.json"), mission.to_string()).unwrap();
        let at = now();
        let sample = json!({"version":1,"observed_at":at,"windows":{
            "account":{"remaining_bps":5000,"reset_at":at + 3600},
            "day":{"remaining_bps":10000,"reset_at":at + 86400}
        }});
        fs::write(root.join("sample"), sample.to_string()).unwrap();
        Self { dir, pool, sample }
    }

    fn mode(&self, mode: &str) {
        fs::write(self.dir.path().join("mode"), mode).unwrap();
    }

    fn cli(&self, args: &[&str], input: &str, expected: i32) -> Value {
        let root = self.dir.path();
        fs::write(root.join("pool.json"), self.pool.to_string()).unwrap();
        // A stale pool pin is rejected before stdin is read. Preload the
        // sample so a fast rejection cannot race the parent's pipe write.
        let mut stdin = tempfile::tempfile().unwrap();
        stdin.write_all(input.as_bytes()).unwrap();
        stdin.rewind().unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(root)
            .args(args)
            .stdin(stdin)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        for text in [&stdout, &stderr] {
            assert!(!text.contains("PRIVATE_"), "leaked collector data");
        }
        assert_eq!(
            out.status.code(),
            Some(expected),
            "{args:?}: {stdout} {stderr}"
        );
        if expected == 2 {
            assert!(stdout.is_empty());
            assert!(serde_json::from_str::<Value>(&stderr).unwrap()["error"].is_string());
            Value::Null
        } else {
            serde_json::from_str(&stdout).unwrap()
        }
    }

    fn usage(&self) -> Value {
        self.cli(&["usage"], "", 0)
    }

    fn fail_during(&self, concurrent: impl FnOnce()) {
        self.reject_during("slow-failure", concurrent);
    }

    fn reject_during(&self, mode: &str, concurrent: impl FnOnce()) {
        self.mode(mode);
        thread::scope(|scope| {
            let slow = scope.spawn(|| self.cli(&["usage", "--refresh"], "", 1));
            let start = Instant::now();
            while !self.dir.path().join("paused").exists() {
                assert!(start.elapsed() < Duration::from_secs(5));
                thread::sleep(Duration::from_millis(10));
            }
            concurrent();
            fs::write(self.dir.path().join("release"), "").unwrap();
            assert_eq!(slow.join().unwrap()["collectors"]["provider"], false);
        });
    }

    fn run(&self, id: &str, refresh: bool) -> Value {
        let mut args = vec!["run", "mission.json", "--id", id, "--allow", "subscription"];
        if refresh {
            args.push("--refresh");
        }
        let result = self.cli(&args, "", 0);
        assert_eq!(result["status"], "verified");
        result["action"].clone()
    }
}

#[test]
fn the_first_refresh_after_an_update_brings_the_new_reader() {
    use sha2::{Digest, Sha256};
    let f = Fixture::new();
    let reader = f.dir.path().join("usage.py");
    let earlier = "raise SystemExit('an earlier version')\n";
    fs::write(&reader, earlier).unwrap();
    let notes = json!({"usage.py":[format!("{:x}", Sha256::digest(earlier))]});
    fs::write(f.dir.path().join(".scripts.json"), notes.to_string()).unwrap();
    // Only looking changes nothing.
    f.usage();
    assert_eq!(fs::read_to_string(&reader).unwrap(), earlier);
    f.cli(&["usage", "--refresh"], "", 0);
    assert_eq!(
        fs::read_to_string(&reader).unwrap(),
        include_str!("../adapters/usage.py")
    );
}

#[test]
fn a_scoped_refresh_checks_every_selector_before_starting_any_collector() {
    let mut t = Fixture::new();
    t.pool["collectors"]["second"] = json!({
        "command":["git","--version"],"windows":["other"]
    });
    let one = ["usage", "--refresh", "--collector", "provider"];
    for name in ["unknown", "provider"] {
        t.cli(&[&one[..], &["--collector", name]].concat(), "", 2);
    }
    assert!(!t.dir.path().join("polls").exists());
    let good = t.cli(&one, "", 0);
    assert_eq!(good["collectors"], json!({"provider":true}));
    let failed = t.cli(&["usage", "--refresh", "--collector", "second"], "", 1);
    assert_eq!(failed["collectors"], json!({"second":false}));
    for id in ["account", "day"] {
        assert_eq!(
            good["windows"][id]["observed_at"],
            failed["windows"][id]["observed_at"]
        );
        assert_eq!(failed["windows"][id]["error"], Value::Null);
    }
    assert_eq!(
        fs::read_to_string(t.dir.path().join("polls"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    let both = t.cli(&[&one[..], &["--collector", "second"]].concat(), "", 1);
    assert_eq!(both["collectors"], json!({"provider":true,"second":false}));
}

#[test]
fn an_unknown_collector_error_names_it_and_the_available_ones() {
    let f = Fixture::new();
    f.usage(); // Writes pool.json.
    let output = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(f.dir.path())
        .args(["usage", "--refresh", "--collector", "misspelled"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    for text in ["misspelled", "[provider]", "pool.json"] {
        assert!(stderr.contains(text), "{stderr}");
    }
    assert!(!f.dir.path().join("polls").exists());
}

/// The first odd reading happened so many seconds earlier.
fn age(f: &Fixture, seconds: u64) {
    let file = f.dir.path().join(".spool/capacity.json");
    let mut ledger: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let first = &mut ledger["usage"]["account"]["observation"]["doubt"]["at"];
    *first = json!(first.as_u64().unwrap() - seconds);
    fs::write(file, ledger.to_string()).unwrap();
}

#[test]
fn an_early_reset_counts_once_two_readings_agree() {
    let mut f = Fixture::new();
    let root = f.dir.path().to_owned();
    let read = |f: &Fixture, bps: u64, end: u64| {
        let mut sample = f.sample.clone();
        sample["observed_at"] = json!(now());
        sample["windows"]["account"] = json!({"remaining_bps":bps,"reset_at":end});
        fs::write(root.join("sample"), sample.to_string()).unwrap();
        let usage = f.cli(&["usage", "--refresh"], "", 0);
        let row = &usage["windows"]["account"];
        (row["remaining"].clone(), row["doubt"] == true)
    };
    let (old, new) = (now() + 3600, now() + 5 * 86_400);
    assert_eq!(read(&f, 0, old), (json!(0), false));
    // One odd reading changes nothing, and neither do two of the same moment.
    assert_eq!(read(&f, 10_000, new), (json!(0), true));
    assert_eq!(read(&f, 10_000, new), (json!(0), true));
    // One with the old end takes it back.
    assert_eq!(read(&f, 0, old), (json!(0), false));
    assert_eq!(read(&f, 10_000, new), (json!(0), true));

    // Until then nobody gets work there.
    let file = root.join("mission.json");
    let mut mission: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    mission["allow_resources"] = json!(["remote"]);
    fs::write(&file, mission.to_string()).unwrap();
    f.cli(&["queue", "add", "mission.json", "--id", "early"], "", 0);
    let work = f.cli(&["queue", "work", "--all-in"], "", 0);
    assert_eq!(work["counts"], json!({"blocked":1}));
    assert!(!root.join("calls").exists());

    age(&f, 35);
    let work = f.cli(&["queue", "work", "--all-in", "--refresh"], "", 0);
    assert_eq!(work["counts"], json!({"verified":1}), "{work}");
    let row = &f.usage()["windows"]["account"];
    assert_eq!(row["reset_at"], new);
    assert_eq!(row["doubt"], Value::Null);

    assert!(!read(&f, 9000, new).1);
    // An account that can cost money still refuses a new end, however often it comes.
    for billing in ["credit", "api"] {
        f.pool["groups"]["plan"]["billing"] = json!(billing);
        let mut sample = f.sample.clone();
        sample["windows"]["account"]["reset_at"] = json!(new + 86_400);
        sample["observed_at"] = json!(now());
        fs::write(root.join("sample"), sample.to_string()).unwrap();
        for _ in 0..2 {
            let usage = f.cli(&["usage", "--refresh"], "", 1);
            assert_eq!(usage["windows"]["account"]["reset_at"], new);
            assert!(usage["windows"]["account"]["error"].is_string());
        }
    }
}

#[test]
fn a_pause_until_the_old_end_goes_with_it() {
    let f = Fixture::new();
    let root = f.dir.path();
    let (old, new) = (now() + 3600, now() + 5 * 86_400);
    let read = |bps: u64, end: u64| {
        let mut sample = f.sample.clone();
        sample["observed_at"] = json!(now());
        sample["windows"]["account"] = json!({"remaining_bps":bps,"reset_at":end});
        fs::write(root.join("sample"), sample.to_string()).unwrap();
        f.cli(&["usage", "--refresh"], "", 0)["groups"]["plan"]["paused_until"].clone()
    };
    read(1000, old);
    let file = root.join(".spool/capacity.json");
    let mut ledger: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    ledger["cooldowns"] = json!({"plan":old, "machine":old});
    fs::write(&file, ledger.to_string()).unwrap();
    assert_eq!(read(10_000, new), old);
    age(&f, 35);
    assert_eq!(read(10_000, new), Value::Null);
    let machine = &f.usage()["groups"]["machine"]["paused_until"];
    assert_eq!(machine, &json!(old), "another account");
}

#[test]
fn observation_import_preserves_charges_and_still_requires_a_grant() {
    let f = Fixture::new();
    let plan = ["plan", "mission.json", "--allow", "subscription"];
    assert_eq!(f.cli(&plan, "", 0)["action"], "local");
    let initial = f.usage();
    assert_eq!(initial["windows"]["account"]["remaining"], 0);
    let sample = f.sample.to_string();
    let accepted = f.cli(&["observe"], &sample, 0);
    assert_eq!(accepted["accepted"], json!(["account", "day"]));
    let balance = &f.usage()["windows"]["account"];
    assert_eq!(balance["remaining"], 5);
    assert_eq!(balance["observed_at"], f.sample["observed_at"]);
    assert_eq!(
        balance["reset_at"],
        f.sample["windows"]["account"]["reset_at"]
    );
    assert_eq!(f.cli(&["plan", "mission.json"], "", 0)["action"], "local");
    assert_eq!(f.cli(&plan, "", 0)["action"], "remote");
    assert_eq!(f.run("one", false), "remote");
    f.cli(&["observe"], &sample, 0);
    let mut higher = f.sample.clone();
    higher["windows"]["account"]["remaining_bps"] = json!(10000);
    f.cli(&["observe"], &higher.to_string(), 0);
    let report = f.usage();
    assert_eq!(report["spent"], json!({"plan":2}));
    assert_eq!(report["windows"]["account"]["remaining"], 3);
    assert_eq!(report["windows"]["day"]["remaining"], 9);
    assert!(!f.dir.path().join("polls").exists());
}

#[test]
fn missing_or_invalid_imports_do_not_partially_seed_the_ledger() {
    let f = Fixture::new();
    let before = f.usage()["windows"].clone();
    for bad in [
        "",
        r#"{"version":"PRIVATE_PAYLOAD"}"#,
        r#"{"version":1,"observed_at":0,"windows":{}}"#,
    ] {
        f.cli(&["observe"], bad, 2);
    }
    for bad_id in ["unknown", "month", "day"] {
        let mut invalid = f.sample.clone();
        invalid["windows"][bad_id] = f.sample["windows"]["day"].clone();
        if bad_id == "day" {
            invalid["windows"]["day"]
                .as_object_mut()
                .unwrap()
                .remove("reset_at");
        }
        f.cli(&["observe"], &invalid.to_string(), 2);
    }
    assert_eq!(before, f.usage()["windows"]);
    f.cli(
        &[
            "run",
            "mission.json",
            "--id",
            "blocked",
            "--allow",
            "subscription",
            "--action",
            "remote",
        ],
        "",
        2,
    );
    assert!(!f.dir.path().join("calls").exists());
    assert_eq!(f.usage()["spent"], json!({}));
}

#[test]
fn failed_refresh_blocks_cached_capacity_until_recovery_and_allows_local_fallback() {
    let f = Fixture::new();
    let refreshed = f.cli(&["usage", "--refresh"], "", 0);
    assert_eq!(refreshed["collectors"], json!({"provider":true}));
    assert_eq!(refreshed["windows"]["account"]["remaining"], 5);
    f.mode("offline"); // Even valid stdout from a failed command must be ignored.
    assert_eq!(f.run("fallback", true), "local");
    let cached = f.usage();
    for id in ["account", "day"] {
        assert_eq!(cached["windows"][id]["remaining"], 0);
        assert_eq!(cached["windows"][id]["error"], "collector unavailable");
    }
    assert_eq!(cached["spent"], json!({"machine":1}));
    f.mode("ok");
    assert_eq!(f.run("cached", false), "local");
    assert_eq!(f.run("recovered", true), "remote");
    assert_eq!(f.usage()["windows"]["account"]["remaining"], 3);
    assert_eq!(
        fs::read_to_string(f.dir.path().join("calls")).unwrap(),
        "local\nlocal\nremote\n"
    );
    assert_eq!(
        fs::read_to_string(f.dir.path().join("polls")).unwrap(),
        "ok\noffline\nok\n"
    );
}

#[test]
fn a_late_source_changes_nothing_until_its_last_reading_is_too_old() {
    let f = Fixture::new();
    f.cli(&["usage", "--refresh"], "", 0);
    f.mode("late");
    let late = f.cli(&["usage", "--refresh"], "", 1);
    assert_eq!(late["collectors"], json!({"provider":false}));
    assert_eq!(late["windows"]["account"]["remaining"], 5);
    assert_eq!(late["windows"]["account"]["error"], Value::Null);
    assert_eq!(f.run("goes-on", true), "remote");

    let path = f.dir.path().join(".spool/capacity.json");
    let mut ledger: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for id in ["account", "day"] {
        let at = &mut ledger["usage"][id]["observation"]["observed_at"];
        *at = json!(at.as_u64().unwrap() - 600);
    }
    fs::write(path, ledger.to_string()).unwrap();
    let old = f.cli(&["usage", "--refresh"], "", 1);
    assert_eq!(old["windows"]["account"]["error"], "collector unavailable");
    assert_eq!(f.run("elsewhere", true), "local");
}

#[test]
fn a_slow_source_is_asked_once_in_a_while_and_work_goes_on_without_it() {
    let mut f = Fixture::new();
    f.pool["collectors"]["provider"]["every_seconds"] = json!(600);
    for id in ["account", "day"] {
        f.pool["windows"][id]["estimate"] = json!(true);
    }
    f.mode("busy");
    // A reading that never came. Asking again soon says the same without a new try, and how
    // to have one.
    for again in ["", " (Its last answer. --collector provider asks again.)"] {
        let failed = f.cli(&["usage", "--refresh"], "", 1);
        assert_eq!(
            failed["failed"]["provider"],
            format!("Signed out. Run provider login.{again}")
        );
        assert_eq!(
            failed["windows"]["account"]["error"],
            "missing observation for account"
        );
    }
    let polls = || fs::read_to_string(f.dir.path().join("polls")).unwrap();
    assert_eq!(polls(), "busy\n");
    assert_eq!(f.run("without", true), "remote");

    // Ten minutes later.
    let path = f.dir.path().join(".spool/capacity.json");
    let mut ledger: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let at = &mut ledger["asked"]["provider"][0];
    *at = json!(at.as_u64().unwrap() - 600);
    fs::write(&path, ledger.to_string()).unwrap();
    f.mode("ok");
    for _ in 0..2 {
        let read = f.cli(&["usage", "--refresh"], "", 0);
        assert_eq!(read["windows"]["account"]["error"], Value::Null);
    }
    assert_eq!(polls(), "busy\nok\n");
}

#[test]
fn the_doctor_gives_the_reason_of_a_source_that_was_not_read() {
    let f = Fixture::new();
    f.mode("signed-out");
    f.cli(&["usage", "--refresh"], "", 1);
    let why = "how much is left of account could not be read. Signed out. Run provider login.";
    let seen = f.cli(&["doctor", "--all-in"], "", 0);
    assert_eq!(seen["resources"]["remote"]["why"], why, "{seen}");
    // Once it was read, that is no reason any more.
    f.mode("ok");
    f.cli(&["usage", "--refresh"], "", 0);
    let seen = f.cli(&["doctor", "--all-in"], "", 0);
    assert_eq!(seen["resources"]["remote"]["why"], Value::Null, "{seen}");
}

#[test]
fn a_slow_source_that_failed_is_asked_again_at_once_by_its_name() {
    let mut f = Fixture::new();
    f.pool["collectors"]["provider"]["every_seconds"] = json!(600);
    let named = ["usage", "--refresh", "--collector", "provider"];
    f.mode("signed-out");
    f.cli(&["usage", "--refresh"], "", 1);
    let failed = f.cli(&named, "", 1);
    assert_eq!(
        failed["failed"]["provider"],
        "Signed out. Run provider login."
    );
    // They sign in, as it says.
    f.mode("ok");
    for _ in 0..2 {
        let read = f.cli(&named, "", 0);
        assert_eq!(read["windows"]["account"]["error"], Value::Null);
        assert_eq!(read["windows"]["account"]["remaining"], 5);
    }
    // A reading does for its ten minutes, also by name. It takes such a source long to give one.
    let polls = fs::read_to_string(f.dir.path().join("polls")).unwrap();
    assert_eq!(polls, "signed-out\nsigned-out\nok\n");
}

#[test]
fn a_source_that_is_asked_less_often_than_its_readings_count_is_named() {
    let mut f = Fixture::new();
    f.pool["collectors"]["provider"]["every_seconds"] = json!(300);
    f.pool["windows"]["day"]["max_age_seconds"] = json!(900);
    let says = "Source provider is asked every 300 seconds, but its readings of account count for 300. \
                Then its account gets no work until the next one. In the pool file, write \
                \"every_seconds\": 150 for provider, or give it a new window with \"max_age_seconds\": 900.";
    // It works as before, and says so where a person looks.
    let read = f.cli(&["usage", "--refresh"], "", 0);
    assert_eq!(read["windows"]["account"]["remaining"], 5);
    assert_eq!(read["slow_sources"], json!([says]));
    assert_eq!(f.cli(&["doctor"], "", 0)["slow_sources"], json!([says]));
    let table = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(f.dir.path())
        .args(["usage", "--table"])
        .output()
        .unwrap();
    let table = String::from_utf8(table.stdout).unwrap();
    assert!(table.contains(&format!("\n{says}\n")), "{table}");

    // What it says to write helps. So does a limit with which work goes on meanwhile.
    f.pool["collectors"]["provider"]["every_seconds"] = json!(150);
    assert_eq!(f.usage()["slow_sources"], Value::Null);
    f.pool["collectors"]["provider"]["every_seconds"] = json!(600);
    assert!(f.usage()["slow_sources"].is_array());
    f.pool["windows"]["account"]["estimate"] = json!(true);
    assert_eq!(f.usage()["slow_sources"], Value::Null);
}

/// The page says how to read a plan on its own screen, with the source and its window.
#[test]
fn the_screen_in_the_docs_is_read_before_its_last_reading_is_too_old() {
    let page = include_str!("../docs/usage.md");
    let part = page.split("\n## Grok and Devin Max\n").nth(1).unwrap();
    let part = part.split("\n## ").next().unwrap();
    let example = part.split("```json\n").nth(1).expect("an example");
    let example: Value = serde_json::from_str(example.split("```").next().unwrap()).unwrap();

    let mut f = Fixture::new();
    f.pool["groups"]["grok"] =
        json!({"billing":"subscription","slots":1,"limit":10,"windows":["grok-week"]});
    f.pool["resources"]["grok"] = f.pool["resources"]["local"].clone();
    f.pool["resources"]["grok"]["group"] = json!("grok");
    for part in ["windows", "collectors"] {
        let more = example[part].as_object().unwrap().clone();
        f.pool[part].as_object_mut().unwrap().extend(more);
    }
    f.pool["groups"]["grok"]["windows"] = example["groups"]["grok"]["windows"].clone();
    let read = f.usage();
    assert_eq!(read["slow_sources"], Value::Null, "{read}");
    let id = example["groups"]["grok"]["windows"][0].as_str().unwrap();
    assert_eq!(read["windows"][id]["reads"], true, "{read}");
    assert!(example["collectors"]["grok"]["every_seconds"].is_u64());
}

/// A clock can be wrong for a moment, for example until a computer that has just started
/// hears the right time.
#[test]
fn a_failure_that_was_noted_for_tomorrow_closes_nothing_today() {
    let mut f = Fixture::new();
    f.pool["collectors"]["provider"]["every_seconds"] = json!(600);
    let path = f.dir.path().join(".spool/capacity.json");
    let tomorrow = || {
        let mut ledger: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        for id in ["account", "day"] {
            let at = &mut ledger["failures"][id]["at"];
            *at = json!(at.as_u64().unwrap() + 86400);
        }
        let at = &mut ledger["asked"]["provider"][0];
        *at = json!(at.as_u64().unwrap() + 86400);
        fs::write(&path, ledger.to_string()).unwrap();
    };
    let open = |usage: Value| {
        for id in ["account", "day"] {
            assert_eq!(usage["windows"][id]["error"], Value::Null, "{usage}");
        }
    };
    // The source is asked again, and its answer counts.
    f.mode("offline");
    f.cli(&["usage", "--refresh"], "", 1);
    tomorrow();
    f.mode("ok");
    open(f.cli(&["usage", "--refresh"], "", 0));

    // The same for a reading that somebody brings.
    let failed = json!({"version":1,"observed_at":now(),"windows":["account","day"]});
    f.cli(UNAVAILABLE, &failed.to_string(), 0);
    tomorrow();
    f.sample["observed_at"] = json!(now());
    f.cli(&["observe"], &f.sample.to_string(), 0);
    open(f.usage());
}

#[test]
fn a_reading_with_a_number_in_another_form_names_it() {
    let f = Fixture::new();
    f.usage(); // Writes pool.json.
    for (field, value, why) in [
        ("remaining_bps", json!(50.5), "remaining_bps must be"),
        ("remaining_bps", json!("PRIVATE_"), "remaining_bps must be"),
        ("remaining_bps", json!(70_000), "remaining_bps must be"),
        ("reset_at", json!("PRIVATE_"), "reset_at and observed_at"),
    ] {
        let mut sample = f.sample.clone();
        sample["windows"]["day"][field] = value;
        fs::write(f.dir.path().join("sample"), sample.to_string()).unwrap();
        let said = f.cli(&["usage", "--refresh"], "", 1);
        let said = said["failed"]["provider"].as_str().unwrap();
        assert!(said.starts_with("invalid observation: "), "{said}");
        assert!(said.contains(why), "{said}");
    }
}

#[test]
fn a_call_that_began_after_a_reading_does_not_close_its_account() {
    let mut f = Fixture::new();
    f.sample["observed_at"] = json!(now() - 5);
    f.cli(&["observe"], &f.sample.to_string(), 0);
    f.reject_during("slow", || {
        // The ledger counts whole seconds.
        thread::sleep(Duration::from_millis(1100));
        assert_eq!(f.run("charged", false), "remote");
    });
    let account = &f.usage()["windows"]["account"];
    assert_eq!(account["error"], Value::Null);
    assert_eq!(account["remaining"], 3);
}

#[test]
fn a_call_during_a_poll_does_not_excuse_an_impossible_reading() {
    let mut f = Fixture::new();
    f.sample["observed_at"] = json!(now() - 5);
    f.cli(&["observe"], &f.sample.to_string(), 0);
    let mut invalid = f.sample.clone();
    invalid["windows"]["day"]["remaining_bps"] = json!(10001);
    fs::write(f.dir.path().join("sample"), invalid.to_string()).unwrap();
    f.reject_during("slow", || {
        // The ledger counts whole seconds.
        thread::sleep(Duration::from_millis(1100));
        assert_eq!(f.run("charged", false), "remote");
    });
    let usage = f.usage();
    for id in ["account", "day"] {
        assert_eq!(usage["windows"][id]["error"], "collector unavailable");
        assert_eq!(usage["windows"][id]["remaining"], 0);
    }
    assert_eq!(usage["spent"], json!({"plan":2}));
}

#[test]
fn report_unit_tests_stay_in_their_own_file_and_run_once() {
    let output = Command::new(std::env::current_exe().unwrap())
        .arg("--list")
        .output()
        .unwrap();
    assert!(output.status.success());
    let listed = String::from_utf8_lossy(&output.stdout);
    assert!(!listed.contains("report::"), "{listed}");
    assert!(
        include_str!("../src/report.rs")
            .contains("fn usage_table_escapes_control_characters_in_names_and_errors()")
    );
}

#[test]
fn usage_table_names_a_failed_collector() {
    let f = Fixture::new();
    f.usage(); // Writes pool.json.
    for (mode, code) in [("offline", 1), ("ok", 0)] {
        f.mode(mode);
        let output = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(f.dir.path())
            .args(["usage", "--refresh", "--table"])
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(code), "{stdout} {stderr}");
        assert_eq!(
            stdout.contains("Collector provider failed. No new readings from it."),
            code == 1,
            "{stdout}"
        );
        assert!(!stdout.contains("PRIVATE_"), "leaked collector data");
    }
}

#[test]
fn a_failed_source_says_why_and_nothing_else_it_writes_is_shown() {
    let mut f = Fixture::new();
    f.pool["collectors"]["second"] = json!({"command":["no-such-reader"],"windows":["other"]});
    let table = |f: &Fixture| {
        let output = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(f.dir.path())
            .args(["usage", "--refresh", "--table"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    for mode in ["signed-out", "busy"] {
        f.mode(mode);
        let failed = f.cli(&["usage", "--refresh"], "", 1);
        let why = &failed["failed"];
        assert_eq!(why["provider"], "Signed out. Run provider login.");
        let second = why["second"].as_str().unwrap();
        assert!(second.starts_with("could not start command"), "{second}");
        let shown = table(&f);
        assert!(!shown.contains("PRIVATE_"), "leaked collector data");
        for line in ["  provider: Signed out. Run provider login.", second] {
            assert!(shown.contains(line), "{shown}");
        }
    }
    let status = f.cli(&["status", "--refresh", "--all-in"], "", 1);
    assert_eq!(
        status["failed"]["provider"],
        "Signed out. Run provider login."
    );
    // Whatever else it prints stays between Spool and the source.
    for (mode, said) in [
        ("offline", "It did not say why."),
        ("malformed", "invalid observation"),
        ("missing", "docs/usage.md#your-own-source"),
    ] {
        f.mode(mode);
        let failed = f.cli(&["usage", "--refresh"], "", 1);
        let why = failed["failed"]["provider"].as_str().unwrap();
        assert!(why.contains(said), "{mode}: {why}");
    }
    f.pool["collectors"]
        .as_object_mut()
        .unwrap()
        .remove("second");
    f.mode("ok");
    let good = f.cli(&["usage", "--refresh"], "", 0);
    assert_eq!(good["failed"], Value::Null);
}

/// `pool.json` has the whole path of each script, and the folder can get another name.
#[test]
fn a_script_that_is_gone_is_named() {
    let mut f = Fixture::new();
    f.mode("ok");
    let before = f.dir.path().join("before");
    let [reader, worker] = ["usage.py", "worker.py"].map(|name| before.join(name));
    f.pool["collectors"]["second"] =
        json!({"command":["python3",&reader,"codex"],"windows":["other"]});
    let failed = f.cli(&["usage", "--refresh"], "", 1);
    let why = failed["failed"]["second"].as_str().unwrap();
    let says =
        |file: &std::path::Path| format!("pool.json names {}, which is not there.", file.display());
    assert!(why.starts_with(&says(&reader)), "{why}");

    f.pool["collectors"]
        .as_object_mut()
        .unwrap()
        .remove("second");
    let (name, mut one) = {
        let all = f.pool["resources"].as_object().unwrap();
        let (name, one) = all.iter().next().unwrap();
        (name.clone(), one.clone())
    };
    one["command"] = json!(["python3", &worker, "claude"]);
    one["probe"] = json!(true);
    f.pool["resources"][&name] = one;
    f.usage();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(f.dir.path())
        .args(["doctor", "--all-in", "--live"])
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
    assert!(said.contains(&says(&worker)), "{said}");
}

#[test]
fn usage_table_says_how_to_restore_missing_readings() {
    let f = Fixture::new();
    f.usage(); // Writes pool.json.
    f.mode("offline");
    for (args, code) in [
        (&["usage", "--refresh", "--table"][..], 1),
        (&["usage", "--table"][..], 0),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(f.dir.path())
            .args(args)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(code), "{stdout} {stderr}");
        assert_eq!(
            stdout.contains("Run spool usage --refresh"),
            code == 0,
            "{stdout}"
        );
    }
}

#[test]
fn usage_table_says_how_to_restore_readings_a_good_refresh_left_out() {
    let mut f = Fixture::new();
    f.pool["collectors"]["second"] = json!({
        "command":["git","--version"],"windows":["other"]
    });
    f.cli(&["usage", "--refresh"], "", 1);
    let output = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(f.dir.path())
        .args(["usage", "--refresh", "--collector", "provider", "--table"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stdout} {stderr}");
    assert!(stdout.contains("Run spool usage --refresh"), "{stdout}");
}

#[test]
fn usage_table_asks_for_no_other_refresh_if_no_collector_reads_a_window() {
    let f = Fixture::new();
    f.usage(); // Writes pool.json.
    let output = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(f.dir.path())
        .args(["usage", "--refresh", "--table"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "{stdout}");
    assert!(stdout.contains("No collector reads other."), "{stdout}");
    assert!(stdout.contains("docs/usage.md#where-the-numbers-come-from"));
    assert!(!stdout.contains("spool usage --refresh"), "{stdout}");
}

#[test]
fn usage_table_says_how_to_restore_uncollected_readings_after_a_failed_refresh() {
    let f = Fixture::new();
    let mut sample = f.sample.clone();
    sample["windows"] = json!({"other":f.sample["windows"]["day"]});
    f.cli(&["observe"], &sample.to_string(), 0);
    f.mode("offline");
    let path = f.dir.path().join(".spool/capacity.json");
    for age in [0, 600] {
        let mut ledger: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let at = &mut ledger["usage"]["other"]["observation"]["observed_at"];
        *at = json!(at.as_u64().unwrap() - age);
        fs::write(&path, ledger.to_string()).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(f.dir.path())
            .args(["usage", "--refresh", "--table"])
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{stdout} {stderr}");
        assert!(stdout.contains("Collector provider failed."), "{stdout}");
        assert_eq!(stdout.contains("Use spool observe"), age > 0, "{stdout}");
    }
}

#[test]
fn usage_table_says_how_to_restore_readings_a_failed_scoped_refresh_left_out() {
    let mut f = Fixture::new();
    f.pool["collectors"]["second"] = json!({
        "command":["git","--version"],"windows":["other"]
    });
    f.cli(&["observe"], &f.sample.to_string(), 0);
    let path = f.dir.path().join(".spool/capacity.json");
    let mut ledger: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for id in ["account", "day"] {
        let at = &mut ledger["usage"][id]["observation"]["observed_at"];
        *at = json!(at.as_u64().unwrap() - 600);
    }
    fs::write(&path, ledger.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(f.dir.path())
        .args(["usage", "--refresh", "--collector", "second", "--table"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stdout} {stderr}");
    assert!(stdout.contains("Collector second failed."), "{stdout}");
    assert!(stdout.contains("Run spool usage --refresh"), "{stdout}");
}

#[test]
fn usage_table_explains_several_failed_collectors_once() {
    let mut f = Fixture::new();
    f.pool["collectors"]["second"] = json!({
        "command":["git","--version"],"windows":["other"]
    });
    f.usage(); // Writes pool.json.
    f.mode("offline");
    let output = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(f.dir.path())
        .args(["usage", "--refresh", "--table"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stdout} {stderr}");
    assert_eq!(
        stdout.matches("No new readings from").count(),
        1,
        "{stdout}"
    );
    assert!(
        stdout.contains("Collectors provider, second failed."),
        "{stdout}"
    );
}

#[test]
fn usage_table_formats_older_reading_ages_in_minutes() {
    let f = Fixture::new();
    let mut sample = f.sample.clone();
    sample["observed_at"] = json!(now() - 125);
    f.cli(&["observe"], &sample.to_string(), 0);
    let output = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(f.dir.path())
        .args(["usage", "--table"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stdout} {stderr}");
    let row = stdout
        .lines()
        .find(|line| line.starts_with("account"))
        .unwrap();
    assert!(row.contains("2m ") && row.ends_with("s ago"), "{row}");
}

#[test]
fn collector_must_return_exactly_its_own_fresh_valid_readings() {
    let f = Fixture::new();
    // The stale sample is younger than max_age_seconds but predates this poll.
    for mode in [
        "stale",
        "missing",
        "extra",
        "substitute",
        "malformed",
        "invalid",
    ] {
        f.mode(mode);
        let result = f.cli(&["usage", "--refresh"], "", 1);
        assert_eq!(result["status"], "blocked", "{mode}");
        assert_eq!(result["collectors"], json!({"provider":false}));
        for id in ["account", "day", "other"] {
            assert!(result["windows"][id]["observed_at"].is_null(), "{mode}");
            assert_eq!(result["windows"][id]["remaining"], 0);
        }
        assert_eq!(result["windows"]["month"]["remaining"], 3);
    }
    f.mode("ok");
    assert_eq!(
        f.cli(&["usage", "--refresh"], "", 0)["windows"]["account"]["remaining"],
        5
    );
}

#[test]
fn collector_bindings_must_be_nonempty_exclusive_observed_windows() {
    let mut f = Fixture::new();
    for invalid in [
        json!([]),
        json!(["unknown"]),
        json!(["month"]),
        json!(["day", "day"]),
    ] {
        f.pool["collectors"]["provider"]["windows"] = invalid;
        f.cli(&["usage", "--refresh"], "", 2);
    }
    f.pool["collectors"]["provider"]["windows"] = json!(["day"]);
    f.pool["collectors"]["duplicate"] = f.pool["collectors"]["provider"].clone();
    f.cli(&["usage", "--refresh"], "", 2);
    assert!(!f.dir.path().join("polls").exists());
}

const UNAVAILABLE: &[&str] = &["observe", "--unavailable"];

#[test]
fn pinned_source_cannot_import_or_block_windows_after_a_pool_change() {
    let mut f = Fixture::new();
    let pool_sha = f.usage()["pool_sha256"].as_str().unwrap().to_owned();
    let sample = f.sample.to_string();
    let failure = json!({"version":1,"observed_at":now(),"windows":["account"]}).to_string();
    let args = ["observe", "--pool-sha256", &pool_sha];
    f.cli(&args, &sample, 0);
    f.pool["groups"]["plan"]["limit"] = json!(11);
    let path = f.dir.path().join(".spool/capacity.json");
    let before = fs::read(&path).unwrap();
    f.cli(&args, &sample, 2);
    f.cli(
        &["observe", "--pool-sha256", &pool_sha, "--unavailable"],
        &failure,
        2,
    );
    assert_eq!(before, fs::read(path).unwrap());
}

#[test]
fn passive_failure_blocks_only_named_windows_until_a_strictly_newer_reading() {
    let f = Fixture::new();
    let mut sample = f.sample.clone();
    let failed = now() - 5;
    sample["observed_at"] = json!(failed - 1);
    f.cli(&["observe"], &sample.to_string(), 0);
    assert_eq!(f.run("charged", false), "remote");
    let report = json!({"version":1,"observed_at":failed,"windows":["account","other"]});
    let receipt = f.cli(UNAVAILABLE, &report.to_string(), 0);
    assert_eq!(receipt["unavailable"], report["windows"]);
    let usage = f.usage();
    for name in ["account", "other"] {
        assert_eq!(usage["windows"][name]["remaining"], 0);
        assert_eq!(usage["windows"][name]["unavailable_at"], failed);
    }
    assert_eq!(usage["windows"]["day"]["remaining"], 9);
    assert_eq!(
        f.cli(&["plan", "mission.json", "--allow", "subscription"], "", 0)["action"],
        "local"
    );
    let file = f.dir.path().join(".spool/capacity.json");
    let before = fs::read(&file).unwrap();
    f.cli(UNAVAILABLE, &report.to_string(), 2);
    for time in [failed - 1, failed] {
        sample["observed_at"] = json!(time);
        f.cli(&["observe"], &sample.to_string(), 2);
    }
    assert_eq!(before, fs::read(file).unwrap());
    sample["observed_at"] = json!(now());
    sample["windows"]["account"]["remaining_bps"] = json!(10000);
    f.cli(&["observe"], &sample.to_string(), 0);
    let restored = f.usage();
    assert_eq!(restored["windows"]["account"]["remaining"], 3);
    assert!(restored["windows"]["account"]["unavailable_at"].is_null());
    assert_eq!(restored["windows"]["other"]["unavailable_at"], failed);
    assert_eq!(restored["spent"], json!({"plan":2}));
}

#[test]
fn invalid_unavailable_reports_are_bounded_and_atomic() {
    let f = Fixture::new();
    let t = now();
    let report = json!({"version":1,"observed_at":t,"windows":["account"]});
    let text = report.to_string();
    for bad in [
        format!("{text}{}", " ".repeat(65_537 - text.len())),
        format!(r#"[1,{t},["account"]]"#),
        format!(r#"{{"version":1,"version":1,"observed_at":{t},"windows":["account"]}}"#),
        json!({"version":1,"observed_at":t,"windows":["account"],"extra":"PRIVATE_PAYLOAD"})
            .to_string(),
    ] {
        f.cli(UNAVAILABLE, &bad, 2);
    }
    assert!(!f.dir.path().join(".spool").exists());
    let mut sample = f.sample.clone();
    sample["observed_at"] = json!(t);
    f.cli(&["observe"], &sample.to_string(), 0);
    let file = f.dir.path().join(".spool/capacity.json");
    let before = fs::read(&file).unwrap();
    for bad in [
        json!({"version":2,"observed_at":t,"windows":["account"]}),
        json!({"version":1,"observed_at":t-31,"windows":["other"]}),
        json!({"version":1,"observed_at":t+3600,"windows":["account"]}),
        json!({"version":1,"observed_at":t-1,"windows":["other","account"]}),
        json!({"version":1,"observed_at":t,"windows":[]}),
        json!({"version":1,"observed_at":t,"windows":["account","account"]}),
        json!({"version":1,"observed_at":t,"windows":["account","month"]}),
        json!({"version":1,"observed_at":t,"windows":["account","unknown"]}),
    ] {
        f.cli(UNAVAILABLE, &bad.to_string(), 2);
        assert_eq!(before, fs::read(&file).unwrap());
    }
}

#[test]
fn slow_failed_poll_preserves_a_concurrent_passive_reading_only_for_its_window() {
    let f = Fixture::new();
    f.cli(&["observe"], &f.sample.to_string(), 0);
    f.fail_during(|| {
        let mut fresh = f.sample.clone();
        fresh["observed_at"] = json!(now());
        fresh["windows"].as_object_mut().unwrap().remove("day");
        f.cli(&["observe"], &fresh.to_string(), 0);
    });
    let usage = f.usage();
    assert_eq!(usage["windows"]["account"]["remaining"], 5);
    assert_eq!(usage["windows"]["day"]["error"], "collector unavailable");
}

#[test]
fn slow_failed_poll_preserves_a_newer_successful_refresh() {
    let f = Fixture::new();
    f.fail_during(|| {
        f.mode("ok");
        f.cli(&["usage", "--refresh"], "", 0);
    });
    let usage = f.usage();
    assert_eq!(usage["windows"]["account"]["remaining"], 5);
    assert_eq!(usage["windows"]["day"]["remaining"], 11);
}

#[test]
fn a_charge_is_not_a_new_observation_during_a_failed_poll() {
    let f = Fixture::new();
    f.cli(&["observe"], &f.sample.to_string(), 0);
    f.fail_during(|| assert_eq!(f.run("charged", false), "remote"));
    let usage = f.usage();
    assert_eq!(
        usage["windows"]["account"]["error"],
        "collector unavailable"
    );
    assert_eq!(usage["spent"], json!({"plan":2}));
    f.mode("ok");
    let restored = f.cli(&["usage", "--refresh"], "", 0);
    assert_eq!(restored["windows"]["account"]["remaining"], 3);
}

#[test]
fn completed_polls_commit_while_a_peer_is_still_running() {
    let mut f = Fixture::new();
    for name in ["fast", "extra", "late"] {
        f.pool["windows"][name] = f.pool["windows"]["other"].clone();
    }
    let failed = |id: &str| {
        json!({
            "command":["python3","-I","-S","-c","raise SystemExit(1)"],
            "windows":[id]
        })
    };
    let success = r#"
import json, time
at = int(time.time())
print(json.dumps(dict(version=1, observed_at=at,
    windows=dict(fast=dict(remaining_bps=5000,reset_at=at+3600)))))
"#;
    // The existing 'provider' is the first collector in sorted order. Keep it
    // paused while both failing and successful peers update the shared ledger.
    f.pool["collectors"]["quick-a"] = failed("other");
    f.pool["collectors"]["quick-b"] = json!({
        "command":["python3","-I","-S","-c",success],"windows":["fast"]
    });
    f.pool["collectors"]["quick-c"] = failed("extra");
    f.pool["collectors"]["zz-last"] = failed("late");
    let seed = |name: &str| {
        let at = now();
        let value = json!({"version":1,"observed_at":at,
            "windows":{(name):{"remaining_bps":10000,"reset_at":at+3600}}});
        f.cli(&["observe"], &value.to_string(), 0);
    };
    seed("other");
    f.fail_during(|| {
        let start = Instant::now();
        loop {
            let usage = f.usage();
            if usage["windows"]["other"]["error"] == "collector unavailable"
                && usage["windows"]["fast"]["remaining"] == 5
            {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(4),
                "waiting on slow peer"
            );
            thread::sleep(Duration::from_millis(25));
        }
        // This successful update precedes the fifth collector's launch.
        // Its later failure must invalidate the new balance.
        seed("late");
        assert_eq!(f.usage()["windows"]["late"]["remaining"], 11);
    });
    let usage = f.usage();
    assert_eq!(usage["windows"]["late"]["error"], "collector unavailable");
    assert_eq!(usage["windows"]["fast"]["remaining"], 5);
}

#[test]
fn disabled_collector_window_supersedes_an_older_passive_failure() {
    let f = Fixture::new();
    let failure = json!({"version":1,"observed_at":now() - 5,"windows":["day"]});
    f.cli(UNAVAILABLE, &failure.to_string(), 0);
    f.mode("disabled");
    let refreshed = f.cli(&["usage", "--refresh"], "", 0);
    assert_eq!(refreshed["status"], "ok");
    assert_eq!(refreshed["collectors"], json!({"provider":true}));
    assert!(refreshed["windows"]["account"]["observed_at"].is_u64());
    assert_eq!(refreshed["windows"]["account"]["error"], Value::Null);
    assert_eq!(refreshed["windows"]["account"]["remaining"], 0);
    assert_eq!(refreshed["windows"]["day"]["remaining"], 0);
}

#[test]
fn a_reading_newer_than_a_slow_disabled_snapshot_restores_its_window() {
    let f = Fixture::new();
    f.mode("slow-disabled");
    let refreshed = f.cli(&["usage", "--refresh"], "", 0);
    assert_eq!(refreshed["windows"]["day"]["remaining"], 0);
    let observed = refreshed["windows"]["account"]["observed_at"]
        .as_u64()
        .unwrap();
    let mut sample = f.sample.clone();
    sample["windows"].as_object_mut().unwrap().remove("account");
    // The snapshot itself still outranks a reading from the same second.
    sample["observed_at"] = json!(observed);
    f.cli(&["observe"], &sample.to_string(), 2);
    sample["observed_at"] = json!(observed + 1);
    f.cli(&["observe"], &sample.to_string(), 0);
    let usage = f.usage();
    assert_eq!(usage["windows"]["day"]["remaining"], 11);
    assert_eq!(usage["windows"]["account"]["remaining"], 0);
}

#[test]
fn a_late_source_keeps_the_date_of_a_disabled_window() {
    let f = Fixture::new();
    f.mode("disabled");
    let refreshed = f.cli(&["usage", "--refresh"], "", 0);
    let observed = refreshed["windows"]["account"]["observed_at"]
        .as_u64()
        .unwrap();
    // The ledger counts whole seconds. Leave one between the two polls.
    thread::sleep(Duration::from_millis(2100));
    f.mode("late");
    let late = f.cli(&["usage", "--refresh"], "", 1);
    assert_eq!(late["windows"]["day"]["remaining"], 0);
    let mut sample = f.sample.clone();
    sample["windows"].as_object_mut().unwrap().remove("account");
    sample["observed_at"] = json!(observed + 1);
    f.cli(&["observe"], &sample.to_string(), 0);
    assert_eq!(f.usage()["windows"]["day"]["remaining"], 11);
}

#[test]
fn an_observation_without_a_reading_says_what_happened() {
    let f = Fixture::new();
    f.usage(); // Writes pool.json.
    let sample = f.sample.to_string();
    let cut = &sample[..sample.len() - 1];
    // A reader in a pipe says it to Spool, not to the person.
    let told = r#"{"version": 1, "reason": "Signed out. Run provider login."}"#;
    for (input, reason) in [
        ("", "no input"),
        (cut, "input ended early"),
        (told, "Signed out. Run provider login."),
    ] {
        let mut stdin = tempfile::tempfile().unwrap();
        stdin.write_all(input.as_bytes()).unwrap();
        stdin.rewind().unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(f.dir.path())
            .arg("observe")
            .stdin(stdin)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{stderr}");
        assert!(stderr.contains(reason), "{stderr}");
    }
    assert!(!f.dir.path().join(".spool").exists());
}

#[test]
fn invalid_observe_windows_fail_before_creating_state() {
    let f = Fixture::new();
    for bad_id in ["unknown", "month"] {
        let mut invalid = f.sample.clone();
        invalid["windows"][bad_id] = f.sample["windows"]["day"].clone();
        f.cli(&["observe"], &invalid.to_string(), 2);
    }
    assert!(!f.dir.path().join(".spool").exists());
}

#[test]
fn a_reading_that_cannot_be_withdrawn_fails_before_creating_state() {
    let f = Fixture::new();
    let pool_sha = f.usage()["pool_sha256"].as_str().unwrap().to_owned();
    let args = [
        "observe",
        "--pool-sha256",
        &pool_sha,
        "--withdraw-on-conflict",
    ];
    let mut collected = f.sample.clone();
    collected["windows"]["day"]["remaining_bps"] = json!(10001);
    let mut future = f.sample.clone();
    future["windows"] = json!({"other":f.sample["windows"]["day"]});
    future["observed_at"] = json!(now() + 3600);
    let mut stale = future.clone();
    stale["windows"]["other"]["remaining_bps"] = json!(10001);
    stale["observed_at"] = json!(now() - 60);
    for invalid in [future, stale, collected] {
        f.cli(&args, &invalid.to_string(), 2);
        assert!(!f.dir.path().join(".spool").exists(), "{invalid}");
    }
}

#[test]
fn a_shift_does_not_poll_for_a_worker_whose_own_limit_is_used_up() {
    let mut f = Fixture::new();
    let root = f.dir.path().to_owned();
    f.pool["resources"]["remote"]["windows"] = json!(["day", "month"]);
    let mut mission: Value =
        serde_json::from_slice(&fs::read(root.join("mission.json")).unwrap()).unwrap();
    mission["allow_resources"] = json!(["remote"]);
    fs::write(root.join("mission.json"), mission.to_string()).unwrap();
    f.cli(&["observe"], &f.sample.to_string(), 0);
    // One call takes two of the three units of the month.
    assert_eq!(f.run("one", false), "remote");
    assert_eq!(f.usage()["windows"]["month"]["remaining"], 1);
    f.cli(&["queue", "add", "mission.json", "--id", "two"], "", 0);
    f.cli(&["queue", "work", "--all-in"], "", 0);
    let polls = fs::read_to_string(root.join("polls")).unwrap_or_default();
    assert_eq!(polls.lines().count(), 0, "{polls}");
    assert_eq!(fs::read_to_string(root.join("calls")).unwrap(), "remote\n");
}

#[test]
fn invalid_observe_readings_fail_before_creating_state() {
    let f = Fixture::new();
    let mut bad_bps = f.sample.clone();
    bad_bps["windows"]["day"]["remaining_bps"] = json!(10001);
    let mut future = f.sample.clone();
    future["observed_at"] = json!(now() + 3600);
    for invalid in [bad_bps, future] {
        f.cli(&["observe"], &invalid.to_string(), 2);
    }
    assert!(!f.dir.path().join(".spool").exists());
}

#[test]
fn usage_table_escapes_without_allocating_per_character() {
    let f = Fixture::new();
    let mut sample = f.sample.clone();
    sample["windows"] = json!({"account": f.sample["windows"]["account"]});
    f.cli(&["observe"], &sample.to_string(), 0);
    let output = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(f.dir.path())
        .args(["usage", "--table"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let source = include_str!("../src/report.rs");
    let escape_fn = source
        .split("fn escape(")
        .nth(1)
        .unwrap()
        .split("\n}\n")
        .next()
        .unwrap();
    assert_eq!(escape_fn.matches(".to_string()").count(), 0, "{escape_fn}");
}

#[test]
fn usage_table_escapes_bidi_and_line_separators_in_collector_reasons() {
    let mut f = Fixture::new();
    let script = r#"
import json, sys
print(json.dumps({"version": 1, "reason": "bad\u202ereason\u2028forged"}))
sys.exit(1)
"#;
    f.pool["collectors"]["provider"]["command"] = json!(["python3", "-I", "-S", "-c", script]);
    f.usage(); // Writes pool.json.
    let output = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(f.dir.path())
        .args(["usage", "--refresh", "--table"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stdout} {stderr}");
    assert!(!stdout.contains('\u{202e}'), "{stdout:?}");
    assert!(!stdout.contains('\u{2028}'), "{stdout:?}");
    assert!(
        stdout.contains(r"bad\u{202e}reason\u{2028}forged"),
        "{stdout:?}"
    );
}

#[test]
fn usage_table_escapes_literal_backslashes_in_collector_reasons() {
    let mut f = Fixture::new();
    let script = r#"
import json, sys
print(json.dumps({"version": 1, "reason": "literal\\n"}))
sys.exit(1)
"#;
    f.pool["collectors"]["provider"]["command"] = json!(["python3", "-I", "-S", "-c", script]);
    f.usage(); // Writes pool.json.
    let output = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(f.dir.path())
        .args(["usage", "--refresh", "--table"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stdout} {stderr}");
    assert!(stdout.contains(r"literal\\n"), "{stdout:?}");
}

#[test]
fn usage_snapshot_builds_collected_window_set_once() {
    let f = Fixture::new();
    let usage = f.usage();
    assert_eq!(usage["windows"]["account"]["reads"], true);
    assert_eq!(usage["windows"]["day"]["reads"], true);
    assert_eq!(usage["windows"]["other"]["reads"], false);
    assert_eq!(usage["windows"]["month"]["reads"], false);
    let source = include_str!("../src/meter.rs");
    let snapshot_fn = source
        .split("pub(crate) fn snapshot(")
        .nth(1)
        .unwrap()
        .split("\n}\n")
        .next()
        .unwrap();
    assert_eq!(
        snapshot_fn.matches("collected(pool,").count(),
        0,
        "{snapshot_fn}"
    );
}

#[test]
fn usage_table_scans_the_account_list_once() {
    let source = include_str!("../src/report.rs");
    assert_eq!(source.matches(r#"report["accounts"]"#).count(), 1);
}

#[test]
fn usage_table_explains_an_early_reset_in_doubt_and_how_to_confirm_it() {
    let f = Fixture::new();
    let root = f.dir.path();
    let (old, new) = (now() + 3600, now() + 5 * 86_400);
    let write_sample = |bps: u64, end: u64| {
        let mut sample = f.sample.clone();
        sample["observed_at"] = json!(now());
        sample["windows"]["account"] = json!({"remaining_bps": bps, "reset_at": end});
        fs::write(root.join("sample"), sample.to_string()).unwrap();
    };
    let table = || {
        let output = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(root)
            .args(["usage", "--refresh", "--table"])
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(0), "{stdout} {stderr}");
        stdout
    };
    write_sample(0, old);
    f.cli(&["usage", "--refresh"], "", 0);
    write_sample(10_000, new);
    let doubted = table();
    assert!(
        doubted.contains("Early reset reported for account."),
        "{doubted}"
    );
    assert!(
        doubted.contains("Run spool usage --refresh in a minute."),
        "{doubted}"
    );
    age(&f, 35);
    let confirmed = table();
    assert!(!confirmed.contains("Early reset reported"), "{confirmed}");
}

#[test]
fn usage_table_joins_refresh_and_observe_for_mixed_doubted_windows() {
    let f = Fixture::new();
    let root = f.dir.path();
    let (old, new) = (now() + 3600, now() + 5 * 86_400);
    let write_sample = |bps: u64, end: u64| {
        let mut sample = f.sample.clone();
        sample["observed_at"] = json!(now());
        sample["windows"]["account"] = json!({"remaining_bps": bps, "reset_at": end});
        fs::write(root.join("sample"), sample.to_string()).unwrap();
    };
    write_sample(0, old);
    f.cli(&["usage", "--refresh"], "", 0);
    write_sample(10_000, new);
    f.cli(&["usage", "--refresh"], "", 0);
    let file = root.join(".spool/capacity.json");
    let mut ledger: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let doubt = ledger["usage"]["account"].clone();
    ledger["usage"]["other"] = doubt;
    fs::write(&file, ledger.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args(["usage", "--table"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stdout} {stderr}");
    assert!(stdout.contains("Early reset reported for"), "{stdout}");
    assert!(
        stdout.contains("Run spool usage --refresh and spool observe in a minute."),
        "{stdout}"
    );
}

#[test]
fn usage_table_labels_unbound_observed_window_as_observed_only() {
    let mut f = Fixture::new();
    let root = f.dir.path();
    let end = now() + 5 * 86_400;
    let mut sample = f.sample.clone();
    sample["observed_at"] = json!(now());
    sample["windows"]["account"] = json!({"remaining_bps": 8_000, "reset_at": end});
    fs::write(root.join("sample"), sample.to_string()).unwrap();
    f.cli(&["usage", "--refresh"], "", 0);

    // Simulate historical local exhaustion on the window (limit = 11), then unbind it from its group.
    let file = root.join(".spool/capacity.json");
    let mut ledger: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    ledger["usage"]["account"]["used"] = json!(11);
    fs::write(&file, ledger.to_string()).unwrap();
    f.pool["groups"]["plan"]["windows"] = json!([]);

    // Read-only JSON CLI preserves effective used/remaining and marks display_only.
    let json_report = f.usage();
    let row = &json_report["windows"]["account"];
    assert_eq!(row["display_only"], true);
    assert_eq!(row["used"], 11);
    assert_eq!(row["remaining"], 0);
    assert_eq!(row["observed_remaining_bps"], 8_000);

    // Read-only table CLI renders observed-only status and "-" units instead of "no units until reset".
    let output = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args(["usage", "--table"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stdout} {stderr}");
    let line = stdout
        .lines()
        .find(|line| line.starts_with("account "))
        .expect("account row");
    assert!(line.contains("20.00%"), "{line}");
    assert!(line.contains("80.00%"), "{line}");
    assert!(line.contains("observed only,"), "{line}");
    assert!(!line.contains("no units until reset"), "{line}");
}
