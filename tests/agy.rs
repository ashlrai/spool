//! Exercise the generated collector, worker and verifier unmodified. The
//! subprocess PATH contains only Python and our synthetic Antigravity CLI.
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    process::Command,
};

const DOUBLE: &str = r#"
import json, signal, sys
from pathlib import Path
signal.alarm(5)
home = Path.home()
if sys.argv[1:] == ["usage", "--json"]:
    assert not sys.stdin.read()
    with (home / "polls").open("a") as log:
        print("usage", file=log)
    buckets = [
        dict(window=k, remaining_fraction=v, reset_time="2099-01-01T00:00:00Z")
        for k,v in json.loads((home / "fractions").read_text()).items()
    ]
    if (home / "disabled").exists():
        short = next(b for b in buckets if b["window"] == "5h")
        short["disabled"] = True
        del short["reset_time"]
    groups = [dict(name="Gemini Models", buckets=buckets)]
    command = dict(name="usage", data=dict(groups=groups))
    print(json.dumps(dict(status="SUCCESS", num_turns=0, command=command)))
    sys.exit(0)

if sys.argv[1:] == ["models"]:  # Costs nothing, like the limits.
    print("gemini-4-neon-high\tNeon (High)\ngemini-4-neon-low\tNeon (Low)")
    sys.exit(0)

if (home / "after").exists():
    (home / "fractions").write_text((home / "after").read_text())
with (home / "calls").open("a") as out:
    print("writer", file=out)
model = sys.argv[sys.argv.index("--model") + 1]
assert model == "gemini-4-neon-high"
assert "--sandbox" in sys.argv and "--no-server" in sys.argv
assert json.loads(sys.argv[sys.argv.index("--settings") + 1])["useG1Credits"] is False
session = "PRIVATE_SYNTHETIC_SESSION"
init = dict(model=model, permission_mode="strict", cwd=str(Path.cwd()))
print(json.dumps(dict(event="init", conversation_id=session, init=init)), flush=True)
user = json.loads(sys.stdin.readline())
assert user["event"] == "user" and "slots.py" in user["message"]["content"]
for kind in ("user_input", "agent_response"):
    step = dict(conversation_id=session, step_type=kind, state="DONE")
    print(json.dumps(dict(event="step_update", step_update=step)))
code = "def free_slots(total, busy):\n    return max(0, total - busy)\n"
if (home / "miss").exists():
    code = code.replace("total - busy", "busy - total")
    (home / "miss").unlink()
reply = json.dumps(dict(brief="fixed", edits={"slots.py":code}))
result = dict(conversation_id=session, status="SUCCESS", num_turns=1, response=reply)
print(json.dumps(dict(event="result", result=result)))
"#;

struct Kit(tempfile::TempDir);

impl Kit {
    fn new(fractions: Value) -> Self {
        let kit = Self(tempfile::tempdir().unwrap());
        let home = kit.0.path();
        let python = Command::new("python3")
            .args(["-I", "-S", "-c", "import sys; print(sys.executable)"])
            .output()
            .unwrap();
        assert!(python.status.success());
        symlink(
            String::from_utf8(python.stdout).unwrap().trim(),
            home.join("python3"),
        )
        .unwrap();
        let stub = home.join("agy");
        fs::write(
            &stub,
            "#!/bin/sh\nexec python3 -I -S \"$HOME/double.py\" \"$@\"\n",
        )
        .unwrap();
        fs::set_permissions(stub, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(home.join("double.py"), DOUBLE).unwrap();
        fs::write(home.join("fractions"), fractions.to_string()).unwrap();
        let init = kit.run(
            &[
                "init",
                "kit",
                "--all-in",
                "--track",
                "agy",
                "--connect",
                "agy",
            ],
            0,
        );
        assert_eq!(init["enabled"], json!(["agy"]));
        assert_eq!(init["contacted"], false);
        let pool: Value =
            serde_json::from_slice(&fs::read(home.join("kit/pool.json")).unwrap()).unwrap();
        assert_eq!(pool["actions"]["agy"]["writer"], "agy");
        assert_eq!(pool["resources"]["agy"]["group"], "agy");
        assert_eq!(pool["groups"]["agy"]["billing"], "subscription");
        assert_eq!(
            pool["groups"]["agy"]["windows"],
            json!(["google-short", "google-week"])
        );
        assert_eq!(
            pool["resources"]["agy"]["command"],
            json!([
                "python3",
                "-I",
                init["worker"],
                "agy",
                "--allow-remote",
                "--model",
                "gemini-neon"
            ])
        );
        kit
    }

    fn retry(after: Value) -> Self {
        let kit = Self::new(json!({"5h":1,"weekly":0.01}));
        let home = kit.0.path();
        let path = home.join("kit/mission.json");
        let mut mission: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        mission["attempts"] = json!(2);
        fs::write(path, mission.to_string()).unwrap();
        fs::write(home.join("miss"), "").unwrap();
        fs::write(home.join("after"), after.to_string()).unwrap();
        kit
    }

    fn polls(&self) -> String {
        fs::read_to_string(self.0.path().join("polls")).unwrap()
    }

    fn run(&self, args: &[&str], expected: i32) -> Value {
        let home = self.0.path();
        let result = Command::new(env!("CARGO_BIN_EXE_spool"))
            .env_clear()
            .env("PATH", home)
            .env("HOME", home)
            .env("TMPDIR", home)
            .current_dir(home.join(if args[0] == "init" { "." } else { "kit" }))
            .args(args)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&result.stdout);
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(!stdout.contains("PRIVATE_") && !stderr.contains("PRIVATE_"));
        assert_eq!(
            result.status.code(),
            Some(expected),
            "{args:?}: {stdout} {stderr}"
        );
        if expected == 2 {
            assert!(stdout.is_empty());
            Value::Null
        } else {
            serde_json::from_str(&stdout).unwrap()
        }
    }
}

#[test]
fn either_missing_or_empty_gemini_window_blocks_before_dispatch() {
    for (limits, blocked) in [
        (json!({"5h":1}), "google-week"),
        (json!({"weekly":1}), "google-short"),
        (json!({"5h":1,"weekly":0}), "google-week"),
        (json!({"5h":0,"weekly":1}), "google-short"),
    ] {
        let complete = limits.as_object().unwrap().len() == 2;
        let kit = Kit::new(limits);
        kit.run(
            &[
                "run",
                "mission.json",
                "--id",
                "blocked",
                "--all-in",
                "--live",
            ],
            2,
        );
        let usage = kit.run(&["usage"], 0);
        assert_eq!(usage["windows"][blocked]["remaining"], 0);
        for id in ["google-short", "google-week"] {
            let window = &usage["windows"][id];
            if complete {
                assert_eq!(
                    window["observed_remaining_bps"],
                    if id == blocked { 0 } else { 10_000 }
                );
            } else {
                assert_eq!(window["error"], "collector unavailable");
            }
        }
        assert_eq!(usage["spent"], json!({}));
        assert!(!kit.0.path().join("calls").exists());
    }
}

#[test]
fn last_short_term_basis_point_debits_both_windows_and_cannot_be_replayed() {
    let kit = Kit::new(json!({"5h":0.0001,"weekly":0.12349}));
    let result = kit.run(
        &["run", "mission.json", "--id", "first", "--all-in", "--live"],
        0,
    );
    assert_eq!(result["status"], "verified");
    assert_eq!(result["action"], "agy");
    assert_eq!(result["units"], 1);
    // Identical provider percentages cannot refund the earlier reservation.
    kit.run(
        &[
            "run",
            "mission.json",
            "--id",
            "second",
            "--all-in",
            "--live",
        ],
        2,
    );
    let usage = kit.run(&["usage"], 0);
    for (key, bps) in [("google-short", 1), ("google-week", 1234)] {
        let window = &usage["windows"][key];
        assert_eq!(window["observed_remaining_bps"], bps);
        assert_eq!(window["remaining"], bps - 1);
    }
    assert_eq!(usage["spent"], json!({"agy":1}));
    assert_eq!(usage["pending"], json!({}));
    assert_eq!(
        fs::read_to_string(kit.0.path().join("calls")).unwrap(),
        "writer\n"
    );
}

#[test]
fn all_in_rechecks_usage_before_retrying_the_same_mission() {
    let kit = Kit::retry(json!({"5h":0.99,"weekly":0}));
    let home = kit.0.path();
    kit.run(&["queue", "add", "mission.json", "--id", "retry"], 0);
    let work = ["queue", "work", "--all-in", "--live"];
    let outcome = kit.run(&work, 0);
    assert_eq!(outcome["jobs"][0]["status"], "paused");
    assert_eq!(kit.polls(), "usage\nusage\n");
    assert_eq!(kit.run(&work, 0)["jobs"][0]["status"], "paused");
    // Restarting a shift polls once on admission, never again for an old check.
    assert_eq!(kit.polls(), "usage\nusage\nusage\n");
    assert_eq!(fs::read_to_string(home.join("calls")).unwrap(), "writer\n");
    let usage = kit.run(&["usage"], 0);
    assert_eq!(usage["spent"], json!({"agy":1}));
    assert_eq!(usage["pending"], json!({}));
    assert_eq!(usage["windows"]["google-week"]["remaining"], 0);
}

#[test]
fn failed_or_exhausted_meter_hands_the_retry_to_a_funded_writer() {
    for after in [json!({"5h":0,"weekly":0.01}), json!({"weekly":1})] {
        let kit = Kit::retry(after);
        let home = kit.0.path();
        let path = home.join("kit/pool.json");
        let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let backup = r#"import json, sys
if "--probe" in sys.argv:
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
else:
    req = json.load(sys.stdin)
    assert req["feedback"]
    code = req["files"]["slots.py"].replace("total + busy", "total - busy")
    print(json.dumps(dict(brief="fixed", edits={"slots.py":code})))"#;
        pool["resources"]["local"]["disabled"] = json!(false);
        pool["resources"]["local"]["command"] = json!(["python3", "-I", "-S", "-c", backup]);
        pool["windows"]["unrelated"] = pool["windows"]["google-week"].clone();
        pool["collectors"]["unrelated"] = json!({
            "windows":["unrelated"],
            "command":["python3","-I","-S","-c","import sys; open(sys.argv[1], 'w').close()",home.join("unrelated")]
        });
        fs::write(path, pool.to_string()).unwrap();
        kit.run(&["queue", "add", "mission.json", "--id", "retry"], 0);
        kit.run(&["queue", "work", "--all-in", "--live"], 0);
        let job = kit.run(&["queue", "status", "retry"], 0);
        assert_eq!(job["status"], "verified", "{job}");
        assert_eq!(job["action"], "agy");
        assert_eq!(job["writer"], "local");
        assert_eq!(job["handoffs"], 1);
        assert_eq!(kit.polls(), "usage\nusage\n");
        assert!(!home.join("unrelated").exists());
        assert_eq!(fs::read_to_string(home.join("calls")).unwrap(), "writer\n");
        let usage = kit.run(&["usage"], 0);
        assert_eq!(usage["spent"], json!({"agy":1,"here":1}));
        assert_eq!(usage["pending"], json!({}));
    }
}

#[test]
fn refresh_only_on_an_all_in_retry_after_new_spend() {
    for all_in in [false, true] {
        let kit = Kit::retry(json!({"5h":0.99,"weekly":0.009}));
        let mut run = vec![
            "run",
            "mission.json",
            "--id",
            "retry",
            "--live",
            "--refresh",
        ];
        if all_in {
            run.push("--all-in");
        } else {
            run.extend(["--allow", "subscription"]);
        }
        let record = kit.run(&run, 0);
        assert_eq!(record["status"], "verified");
        assert_eq!(record["units"], 2);
        assert_eq!(
            kit.polls(),
            if all_in { "usage\nusage\n" } else { "usage\n" }
        );
    }
}

#[test]
fn shared_meter_is_rechecked_on_a_join_before_paying_another_writer() {
    for mode in ["reader", "rejected", "crashed", "quota", "unshared", "held"] {
        let kit = Kit::new(json!({"5h":1,"weekly":0.01}));
        let home = kit.0.path();
        let path = home.join("kit/pool.json");
        let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let first = r#"import json, sys
from pathlib import Path
if "--probe" in sys.argv:
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
    sys.exit(0)
mode = sys.argv[1]
req = json.load(sys.stdin)
if mode != "unshared":
    Path(sys.argv[2]).write_text('{"5h":0.99,"weekly":0}')
if mode in ("reader", "unshared"):
    assert req["role"] == "reader"
    print(json.dumps(dict(brief="check the sign", edits={})))
elif mode == "crashed":
    sys.exit(1)
elif mode == "held":
    print(json.dumps(dict(version=1, status="uncertain", stage="transport")))
    sys.exit(70)
else:
    assert req["role"] == "writer"
    status = "quota_paused" if mode == "quota" else "proposal_rejected"
    print(json.dumps(dict(version=1, status=status)))
    sys.exit(75 if mode == "quota" else 66)"#;
        pool["resources"]["local"]["disabled"] = json!(false);
        pool["resources"]["local"]["command"] = json!([
            "python3",
            "-I",
            "-S",
            "-c",
            first,
            mode,
            home.join("fractions")
        ]);
        if mode != "unshared" {
            pool["resources"]["local"]["windows"] = json!(["google-week"]);
        }
        if matches!(mode, "reader" | "unshared") {
            pool["default"] = json!("agy");
            pool["actions"] = json!({"agy":{"readers":["local"],"writer":"agy"}});
        } else {
            // Independent account, identical metered window. Charge the
            // primary first and leave the Google writer as its successor.
            pool["groups"]["here"]["billing"] = json!("subscription");
            pool["groups"]["here"]["expires_at"] = json!(4_000_000_000_u64); // before 2099
            pool["default"] = json!("local");
        }
        fs::write(path, pool.to_string()).unwrap();
        kit.run(&["queue", "add", "mission.json", "--id", "shared"], 0);
        kit.run(&["queue", "work", "--all-in", "--live"], 0);
        let job = kit.run(&["queue", "status", "shared"], 0);
        let expected = match mode {
            "held" => "uncertain",
            "unshared" => "verified",
            // Whoever broke off is asked again in a while. The other one is used up for longer.
            "crashed" => "held",
            _ => "paused",
        };
        assert_eq!(job["status"], expected, "{mode}: {job}");
        assert_eq!(job["pending"], mode == "held");
        assert_eq!(home.join("calls").exists(), mode == "unshared", "{mode}");
        let polls = if matches!(expected, "paused" | "held") {
            "usage\nusage\n"
        } else {
            "usage\n"
        };
        assert_eq!(kit.polls(), polls, "{mode}");
        let spent = kit.run(&["usage"], 0)["spent"].clone();
        assert_eq!(spent["here"], 1);
        assert_eq!(spent["agy"].as_u64(), (mode == "unshared").then_some(1));
    }
}

#[test]
fn queue_rechecks_actual_allowance_before_the_next_job() {
    let kit = Kit::new(json!({"5h":1,"weekly":0.01}));
    let home = kit.0.path();
    fs::write(
        home.join("after"),
        json!({"5h":0.99,"weekly":0}).to_string(),
    )
    .unwrap();
    for id in ["first", "second"] {
        kit.run(&["queue", "add", "mission.json", "--id", id], 0);
    }
    let outcome = kit.run(&["queue", "work", "--live", "--all-in", "--jobs", "1"], 0);
    assert_eq!(outcome["counts"], json!({"verified":1,"blocked":1}));
    assert_eq!(
        fs::read_to_string(home.join("polls")).unwrap(),
        "usage\nusage\n"
    );
    assert_eq!(fs::read_to_string(home.join("calls")).unwrap(), "writer\n");
    assert_eq!(
        kit.run(&["usage"], 0)["windows"]["google-week"]["remaining"],
        0
    );
}

#[test]
fn exhausted_week_is_visible_when_the_cli_withdraws_the_short_reset() {
    let kit = Kit::new(json!({"5h":0.98, "weekly":0}));
    let flag = kit.0.path().join("disabled");
    fs::write(&flag, "").unwrap();
    let report = kit.run(&["usage", "--refresh"], 0);
    assert_eq!(
        report["windows"]["google-week"]["observed_remaining_bps"],
        0
    );
    let short = &report["windows"]["google-short"];
    assert_eq!(short["error"], "disabled by provider");
    assert_eq!(short["remaining"], 0);
    assert!(short["reset_at"].is_null());
    kit.run(
        &[
            "run",
            "mission.json",
            "--id",
            "blocked",
            "--all-in",
            "--live",
        ],
        2,
    );
    assert!(!kit.0.path().join("calls").exists());
    fs::remove_file(flag).unwrap();
    // An inconsistent later snapshot can show credit again for the
    // same period. Show the latest percentage without a second grant.
    fs::write(
        kit.0.path().join("fractions"),
        json!({"5h":0.98,"weekly":0.0094}).to_string(),
    )
    .unwrap();
    let recovered = kit.run(&["usage", "--refresh"], 0);
    assert_eq!(recovered["windows"]["google-short"]["remaining"], 9800);
    assert_eq!(
        recovered["windows"]["google-week"]["observed_remaining_bps"],
        94
    );
    assert_eq!(recovered["windows"]["google-week"]["remaining"], 0);
    kit.run(
        &[
            "run",
            "mission.json",
            "--id",
            "conflict",
            "--all-in",
            "--live",
        ],
        2,
    );
    assert!(!kit.0.path().join("calls").exists());
}
