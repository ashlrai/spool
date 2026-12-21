//! Exercise the CLI and durable ledger with offline collector and worker doubles.
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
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
    elif mode == "malformed":
        print('{"version":"PRIVATE_PAYLOAD"}')
        sys.exit(0)
    print(json.dumps(sample))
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
        let at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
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
        let mut child = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(root)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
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
