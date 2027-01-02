//! Offline tests for paid-class routing. Every adapter runs in a tempdir.
#[path = "support/worker.rs"]
mod worker;

use serde_json::{Value, json};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::{fs, process::Command};

const WORKER: &str = r#"
from pathlib import Path
import json, sys
root = Path(__file__).parent
key = sys.argv[1]
data = json.load(sys.stdin)
with (root/'calls').open('a') as out:
    out.write(key + '\n')
with (root/'requests').open('a') as out:
    print(json.dumps(dict(worker=key, feedback=data["feedback"],
                          unfinished=data.get("unfinished"), attempts=data.get("attempts"))), file=out)
if key in ('review', 'long') and not (root/key).exists():
    brief = "PRIVATE_REVIEW" if key == 'review' else 'PRIVATE_LONG' + '"☃' * 300
    if (root/'fresh').exists() and json.loads(data["feedback"])["stage"] == "retry":
        brief = "PRIVATE_RETRY_REVIEW"
        if (root/'competitor.json').exists():
            # Submit the competing job *inside* the wave and wait until
            # the scheduler has considered it. No timing-based ordering.
            import subprocess, time
            state = root/'.spool'
            ledger = (state/'capacity.json').read_bytes()
            (root/'inflight').write_bytes(ledger)
            subprocess.run([(root/'binary').read_text(), 'queue', 'add', 'competitor.json', '--id', 'late'],
                           cwd=root, stdout=subprocess.DEVNULL, timeout=5, check=True)
            receipt = state/'queue/jobs/late/receipt.json'
            deadline = time.monotonic()+8
            while time.monotonic() < deadline:
                status = json.loads(receipt.read_bytes())['status']
                if status != 'queued':
                    (root/'contender').write_text(status)
                    break
                time.sleep(.02)
    print(json.dumps(dict(brief=brief, edits={})))
    sys.exit(0)
mode = (root/key).read_text()
if mode.startswith("once "):
    if key == "review":
        (root/key).unlink()
    else:
        (root/key).write_text("fixed")
    mode = mode[5:]
if mode.startswith('each '):
    # One word for each call of this worker.
    mode = mode.split()[(root/'calls').read_text().split().count(key)]
if key == 'primary' and (root/'drop-review').exists():
    (root/'review.offline').touch()
    (root/'probes').touch()
if key == 'primary' and (root/'takes-an-hour').exists():
    # Every reading is as old when this call ends.
    # Spool reads and writes this file meanwhile, so do it as it does: one at a time and all at once.
    import fcntl
    books = root/'.spool/capacity.json'
    with books.with_suffix('.lock').open('r+') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        ledger = json.loads(books.read_text())
        for limit in ledger['usage'].values():
            if limit.get('observation'):
                limit['observation']['observed_at'] -= 3600
        later = books.with_suffix('.later')
        later.write_text(json.dumps(ledger))
        later.replace(books)
if key == 'primary' and (root/'drop-cash').exists():
    (root/'cash.offline').touch()
if mode == 'wrong-then-stop':
    mode = 'wrong' if json.loads(data["feedback"])["stage"] == "baseline" else "stop"
if mode in ("first-step", "silent", "slow-answer", "slow-start"):
    import time
    if mode == "slow-start":
        time.sleep(2)
    if mode == "silent":
        print("still starting", file=sys.stderr, flush=True)
        time.sleep(60)
    else:
        time.sleep(0.1)
        print('{"n":1,"kind":"thinking","at":100}', file=sys.stderr, flush=True)
        if mode == "slow-answer":
            time.sleep(4)
    mode = "fixed"
if mode.startswith("receipt:"):
    _, code, payload = mode.split(":", 2)
    print(payload)
    sys.exit(int(code))
if mode in ("edit", "forged"):
    print('{"version":1,"status":"edit_rejected"}')
    sys.exit(65 if mode == "edit" else 0)
if mode == "unconfirmed":
    print('{"version":1,"status":"edit_rejected","extra":true}')
    sys.exit(65)
if mode == "stop":
    print('{"version":1,"status":"quota_paused"}')
    sys.exit(75)
if mode == "lost":
    print("PRIVATE_ERROR")
    sys.exit(75)
if mode == "text":
    print('{"version":1,"status":"quota_paused"}')
    sys.exit(0)
if mode in ('repeat', 'progress', 'alternate'):
    feedback = json.loads(data["feedback"])
    assert feedback["hints"] == ["PRIVATE_HINT"]
    previous = feedback.get("previous_edits", {}).get("code")
    edits = {"code":"wrong"}
    if mode == "progress":
        edits["code"] = {None:"[1,2]", "[1,2]":"[1, 2]", "[1, 2]":"fixed"}[previous]
    if mode == "alternate":
        if previous == "wrong":
            edits["code"] = "different"
        if previous == "different":
            edits["spare"] = data["files"]["spare"]
    print(json.dumps(dict(brief=feedback["stage"], edits=edits)))
    sys.exit(0)
feedback = json.loads(data["feedback"])
review = "PRIVATE_RETRY_REVIEW" if (root/'fresh').exists() and feedback["stage"] == "retry" else "PRIVATE_REVIEW"
assert data["briefs"] == ([] if mode == 'solo' else [review])
assert feedback["hints"] == ["PRIVATE_HINT"]
if feedback["stage"] == "retry":
    assert (data.get("attempts") or [feedback["previous_edits"]])[-1]["code"] == "wrong"
    content = "fixed"
else:
    content = 'fixed' if mode == 'solo' else mode
print(json.dumps(dict(brief="proposal", edits=dict(code=content))))
"#;

const CHECK: &str =
    r#"[ "$(cat code)" = fixed ] || { echo '{"version":1,"failed":["repair"]}'; exit 1; }"#;
const REJECT: &str = r#"receipt:66:{"version":1,"status":"proposal_rejected"}"#;
const STOPPED: &str = r#"receipt:68:{"version":1,"status":"worker_stopped"}"#;
const UNKNOWN: &str = r#"receipt:70:{"version":1,"status":"uncertain","stage":"proposal_json"}"#;

/// The short window of these pools starts again with every second.
fn next_second() {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    std::thread::sleep(Duration::from_secs(now.as_secs() + 1) - now);
}

struct Fixture {
    dir: tempfile::TempDir,
    pool: Value,
    mission: Value,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("worker.py"), WORKER).unwrap();
        fs::write(root.join("code"), "broken").unwrap();
        let cmd = |id: &str| worker::command(&root.join("worker.py"), &[id]);
        let resource = |id: &str, group: &str| json!({"group":group,"command":cmd(id),"units":1,"probe":true,"context_bytes":8192});
        let pool = json!({"version":1,"default":"team",
            "groups":{
                "cpu":{"slots":3,"billing":"local","limit":5},
                "first":{"slots":1,"billing":"subscription","limit":20},
                "second":{"slots":1,"billing":"credit","limit":20},
                "other":{"slots":1,"billing":"api","limit":20}
            },
            "resources":{
                "review":resource("review","cpu"),"primary":resource("primary","first"),
                "alias":resource("alias","first"),"backup":resource("backup","second"),
                "cash":resource("cash","other")
            },
            "actions":{
                "team":{"readers":["review"],"writer":"primary"},
                "alias":{"writer":"alias"}, "next":{"writer":"backup"}, "api":{"writer":"cash"}
            }
        });
        let mission = json!({"version":1,"root":".","family":"test","files":["code"],"writable":["code"],
            "budget":6,"attempts":2,"timeout_ms":5000, "goal":"fix the text","verify":["sh","-c",CHECK],
            "verify_hints":{"repair":"PRIVATE_HINT"}});
        fs::write(root.join("primary"), "stop").unwrap();
        fs::write(root.join("backup"), "fixed").unwrap();
        Self { dir, pool, mission }
    }

    fn invoke(&self, args: &[&str], code: i32) -> String {
        let root = self.dir.path();
        fs::write(root.join("pool.json"), self.pool.to_string()).unwrap();
        fs::write(root.join("mission.json"), self.mission.to_string()).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(root)
            .args(args)
            .output()
            .unwrap();
        let stdout = String::from_utf8(out.stdout).unwrap();
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert!(!stdout.contains("PRIVATE_") && !stderr.contains("PRIVATE_"));
        assert_eq!(out.status.code(), Some(code), "{args:?} {stdout} {stderr}");
        stdout
    }
    fn cli(&self, args: &[&str], code: i32) -> Value {
        serde_json::from_str(&self.invoke(args, code)).unwrap()
    }
    fn run(&self, code: i32) -> Value {
        self.cli(
            &["run", "mission.json", "--id", "live", "--live", "--all-in"],
            code,
        )
    }
    fn resume(&self, code: i32) -> Value {
        let args = [
            "resume",
            "mission.json",
            "--id",
            "live",
            "--live",
            "--all-in",
        ];
        self.cli(&args, code)
    }
    fn calls(&self) -> String {
        fs::read_to_string(self.dir.path().join("calls")).unwrap()
    }

    fn add_long_review(&mut self) {
        self.pool["resources"]["long"] = self.pool["resources"]["review"].clone();
        self.pool["resources"]["long"]["command"][4] = json!("long");
        self.pool["actions"]["team"]["readers"] = json!(["long", "review"]);
        self.pool["resources"]["primary"]["context_bytes"] = json!(256);
        self.mission["allow_resources"] = json!(["long", "review", "primary", "backup"]);
    }

    fn mirrored_team() -> Self {
        let mut f = Self::new();
        f.pool["actions"] = json!({
            "team":{"readers":["review"],"writer":"primary"},
            "next":{"readers":["review"],"writer":"backup"}
        });
        f.mission["budget"] = json!(3);
        f.mission["attempts"] = json!(1);
        f
    }

    fn fresh_retry() -> Self {
        let mut f = Self::mirrored_team();
        f.mission["attempts"] = json!(2);
        f.mission["budget"] = json!(4);
        f.pool["groups"]["first"]["limit"] = json!(1);
        fs::write(f.dir.path().join("primary"), "wrong").unwrap();
        fs::write(f.dir.path().join("fresh"), "").unwrap();
        f
    }

    fn interrupted_team(primary_mode: &str) -> Self {
        let mut f = Self::new();
        f.pool["actions"]["solo"] = json!({"writer":"primary"});
        f.pool["windows"] = json!({"short":{"kind":"periodic","limit":1,"seconds":1}});
        f.pool["groups"]["cpu"]["windows"] = json!(["short"]);
        f.pool["resources"]["backup"]["units"] = json!(2);
        f.mission["allow_resources"] = json!(["review", "primary", "backup"]);
        f.mission["budget"] = json!(4);
        fs::write(f.dir.path().join("review"), "stop").unwrap();
        fs::write(f.dir.path().join("primary"), primary_mode).unwrap();
        fs::write(f.dir.path().join("backup"), "solo").unwrap();
        f
    }

    fn repeated_solo() -> Self {
        let mut f = Self::new();
        f.pool["groups"]["first"]["billing"] = json!("local");
        f.pool["groups"]["second"]["billing"] = json!("local");
        f.pool["default"] = json!("solo");
        f.pool["actions"]["solo"] = json!({"writer":"primary"});
        // The same writer behind a different action is not an alternative.
        f.pool["actions"]["duplicate"] = json!({"writer":"primary"});
        f.mission["allow_resources"] = json!(["primary", "backup"]);
        f.mission["attempts"] = json!(3);
        f.mission["budget"] = json!(3);
        fs::write(f.dir.path().join("primary"), "repeat").unwrap();
        fs::write(f.dir.path().join("backup"), "solo").unwrap();
        f
    }
}

#[test]
fn two_identical_failed_edits_prefer_another_solo_writer_for_the_next_attempt() {
    let f = Fixture::repeated_solo();
    let out = f.run(0);
    assert_eq!(out["status"], "verified");
    assert_eq!(out["action"], "solo");
    assert_eq!(out["writer"], "backup");
    assert_eq!(out["handoffs"], 1);
    assert_eq!(out["units"], 3);
    assert_eq!(f.resume(0), out);
    assert_eq!(f.calls(), "primary\nprimary\nbackup\n");
    assert_eq!(f.cli(&["usage"], 0)["spent"], json!({"first":2,"second":1}));
}

#[test]
fn an_account_whose_reading_got_too_old_during_an_attempt_is_read_for_the_next_one() {
    // Nothing else waits, so nobody but the job itself has that account read again. One
    // reading that still counts is enough, and a source that just failed is left alone.
    for (long, works, polls) in [(true, true, 2), (false, true, 1), (false, false, 1)] {
        let mut f = Fixture::repeated_solo();
        let log = f.dir.path().join("polls");
        // What ends sooner goes first.
        f.pool["windows"] = json!({
            "grant":{"kind":"observed","limit":10,"max_age_seconds":300},
            "sooner":{"kind":"expires","limit":10,"expires_at":4_102_444_000_u64},
        });
        f.pool["groups"]["first"]["windows"] = json!(["sooner"]);
        f.pool["groups"]["second"]["windows"] = json!(["grant"]);
        f.pool["collectors"] = json!({"page":{"windows":["grant"],
            "command":["python3","-I","-S","-c",r#"import json, sys, time
with open(sys.argv[1], "a") as log:
    print("poll", file=log)
if sys.argv[2] == "false": sys.exit(1)
print(json.dumps(dict(version=1,observed_at=int(time.time()),windows=dict(grant=dict(remaining_bps=10000,reset_at=4102444800)))))
"#,log,works.to_string()]}});
        if long {
            fs::write(f.dir.path().join("takes-an-hour"), "").unwrap();
        }
        f.cli(&["queue", "add", "mission.json", "--id", "again"], 0);
        f.cli(&["queue", "work", "--all-in", "--live", "--learn"], 0);
        let calls = f.calls();
        let calls: Vec<_> = calls.lines().take(2).collect();
        let second = if works { "backup" } else { "primary" };
        assert_eq!(calls, ["primary", second], "{long}");
        let read = fs::read_to_string(&log).unwrap().lines().count();
        assert_eq!(read, polls, "{long} {works}");
    }
}

#[test]
fn an_attempt_without_an_answer_does_not_hide_a_repeated_edit() {
    let mut f = Fixture::repeated_solo();
    f.mission["attempts"] = json!(4);
    f.mission["budget"] = json!(6);
    let root = f.dir.path();
    // Nobody has a usable answer in the third attempt.
    fs::write(root.join("primary"), "each repeat repeat edit repeat").unwrap();
    fs::write(root.join("backup"), "each edit solo").unwrap();
    let out = f.run(0);
    assert_eq!(out["status"], "verified");
    assert_eq!(out["writer"], "backup");
    assert_eq!(out["units"], 5);
    assert_eq!(f.resume(0), out);
    assert_eq!(f.calls(), "primary\nprimary\nbackup\nprimary\nbackup\n");
}

#[test]
fn an_attempt_without_an_answer_does_not_hide_a_consecutive_repeat() {
    let mut f = Fixture::repeated_solo();
    f.mission["attempts"] = json!(7);
    f.mission["budget"] = json!(8);
    let root = f.dir.path();
    // Step 5 has no usable answer between two identical failures by primary.
    fs::write(
        root.join("primary"),
        "each repeat repeat repeat edit repeat repeat",
    )
    .unwrap();
    fs::write(root.join("backup"), "each repeat edit solo").unwrap();
    let out = f.run(0);
    assert_eq!(out["status"], "verified");
    assert_eq!(out["writer"], "backup");
    assert_eq!(out["units"], 8);
    assert_eq!(f.resume(0), out);
    assert_eq!(
        f.calls(),
        "primary\nprimary\nbackup\nprimary\nprimary\nbackup\nprimary\nbackup\n"
    );
}

#[test]
fn a_repeat_with_no_fresh_writer_falls_back_to_the_original_route() {
    let mut f = Fixture::repeated_solo();
    f.mission["attempts"] = json!(4);
    f.mission["budget"] = json!(4);
    fs::write(f.dir.path().join("backup"), "repeat").unwrap();
    let out = f.run(1);
    assert_eq!(out["status"], "failed");
    assert_eq!(out["handoffs"], 1);
    assert_eq!(out["units"], 4);
    assert_eq!(f.calls(), "primary\nprimary\nbackup\nprimary\n");
}

#[test]
fn a_costlier_third_writer_does_not_displace_the_consecutive_repeat_fallback() {
    let mut f = Fixture::repeated_solo();
    f.mission["allow_resources"] = json!(["primary", "alias", "backup"]);
    f.mission["attempts"] = json!(6);
    f.mission["budget"] = json!(7);
    f.pool["resources"]["backup"]["units"] = json!(2);
    fs::write(f.dir.path().join("alias"), "repeat").unwrap();
    let out = f.run(1);
    assert_eq!(out["units"], 6);
    assert_eq!(out["handoffs"], 2);
    assert_eq!(
        f.calls(),
        "primary\nprimary\nalias\nprimary\nprimary\nalias\n"
    );
}

#[test]
fn nonconsecutive_repeated_snapshots_count_even_with_a_different_edit_map() {
    let mut f = Fixture::repeated_solo();
    f.mission["attempts"] = json!(4);
    f.mission["budget"] = json!(4);
    f.mission["files"] = json!(["code", "spare"]);
    f.mission["writable"] = f.mission["files"].clone();
    fs::write(f.dir.path().join("spare"), "unchanged").unwrap();
    // The third edit writes an extra unchanged file. Its checked snapshot
    // is byte-for-byte identical to the first, despite different replies.
    fs::write(f.dir.path().join("primary"), "alternate").unwrap();
    let out = f.run(0);
    assert_eq!(out["status"], "verified");
    assert_eq!(out["units"], 4);
    assert_eq!(f.calls(), "primary\nprimary\nprimary\nbackup\n");
}

#[test]
fn only_the_latest_failed_snapshot_can_promote_a_fresh_third_writer() {
    for (mode, fresh) in [
        ("repeat", true),
        (
            r#"receipt:0:{"brief":"new","edits":{"code":"different"}}"#,
            false,
        ),
    ] {
        let mut f = Fixture::repeated_solo();
        f.mission["allow_resources"] = json!(["primary", "alias", "backup"]);
        f.mission["attempts"] = json!(4);
        f.mission["budget"] = json!(4);
        fs::write(f.dir.path().join("alias"), mode).unwrap();
        let code = if fresh { 0 } else { 1 };
        let out = f.run(code);
        assert_eq!(out["action"], "solo");
        assert_eq!(out["units"], 4);
        assert_eq!(out["handoffs"], if fresh { 2 } else { 1 });
        assert_eq!(f.resume(code), out);
        let last = if fresh { "backup" } else { "primary" };
        assert_eq!(f.calls(), format!("primary\nprimary\nalias\n{last}\n"));
    }
}

#[test]
fn repeated_edits_never_expand_authority_or_require_an_alternative() {
    for case in [
        "pin",
        "cost",
        "cap",
        "context",
        "offline",
        "allowlist",
        "review",
    ] {
        let mut f = Fixture::repeated_solo();
        match case {
            "pin" => {}
            "cost" => {
                f.pool["resources"]["backup"]["units"] = json!(2);
                f.mission["budget"] = json!(4);
            }
            "cap" => f.pool["actions"]["next"]["max_attempts"] = json!(2),
            "context" => f.pool["resources"]["backup"]["context_bytes"] = json!(140),
            "offline" => fs::write(f.dir.path().join("backup.offline"), "").unwrap(),
            "allowlist" => f.mission["allow_resources"] = json!(["primary"]),
            "review" => {
                f.mission["allow_resources"] = json!(["primary", "backup", "review"]);
                f.pool["actions"]["next"]["readers"] = json!(["review"]);
            }
            _ => unreachable!(),
        }
        let out = if case == "pin" {
            f.cli(
                &["run", "mission.json", "--id", "live", "--action", "solo"],
                1,
            )
        } else {
            f.run(1)
        };
        assert_eq!(out["status"], "failed", "{case}");
        assert_eq!(out["units"], 3, "{case}");
        assert_eq!(out["handoffs"], 0, "{case}");
        assert_eq!(f.calls(), "primary\nprimary\nprimary\n", "{case}");
    }
}

#[test]
fn distinct_failed_edits_or_a_required_team_keep_the_original_route() {
    let f = Fixture::repeated_solo();
    fs::write(f.dir.path().join("primary"), "progress").unwrap();
    assert_eq!(f.run(0)["status"], "verified");
    assert_eq!(f.calls(), "primary\nprimary\nprimary\n");

    let mut f = Fixture::repeated_solo();
    f.pool["default"] = json!("team");
    f.mission["allow_resources"] = json!(["review", "primary", "backup"]);
    f.mission["budget"] = json!(6);
    assert_eq!(f.run(1)["units"], 6);
    assert_eq!(
        f.calls(),
        "review\nprimary\nreview\nprimary\nreview\nprimary\n"
    );
}

#[test]
fn rejected_solo_writer_cannot_keep_its_incomplete_team_paused() {
    for mode in ["edit", REJECT, STOPPED] {
        let mut f = Fixture::interrupted_team(mode);
        f.mission["allow_resources"] = json!(["review", "primary"]);
        f.mission["attempts"] = json!(1);
        let out = f.run(1);
        let (status, end) = if mode == STOPPED {
            ("held", "held")
        } else {
            ("failed", "no_valid_edit")
        };
        assert_eq!(out["status"], status);
        assert_eq!(out["units"], 2);
        assert!(f.invoke(&["trace", "live", "--json"], 0).contains(end));
        assert_eq!(f.resume(1), out);
        assert_eq!(f.calls(), "review\nprimary\n");
    }
}

#[test]
fn a_different_writer_rejecting_in_the_same_group_preserves_the_team() {
    let mut f = Fixture::interrupted_team("fixed");
    f.pool["actions"].as_object_mut().unwrap().remove("solo");
    f.mission["allow_resources"] = json!(["review", "primary", "alias"]);
    f.mission["attempts"] = json!(1);
    fs::write(f.dir.path().join("alias"), REJECT).unwrap();
    assert_eq!(f.run(1)["status"], "paused");
    assert_eq!(f.calls(), "review\nalias\n");

    fs::remove_file(f.dir.path().join("review")).unwrap();
    next_second();
    let done = f.resume(0);
    assert_eq!(done["status"], "verified");
    assert_eq!(done["units"], 4);
    assert_eq!(f.calls(), "review\nalias\nreview\nprimary\n");
}

#[test]
fn resuming_after_a_solo_rejection_leaves_the_budget_for_a_viable_backup() {
    for mode in ["edit", REJECT, STOPPED] {
        let mut f = Fixture::interrupted_team(mode);
        f.mission["attempts"] = json!(1);
        let offline = f.dir.path().join("backup.offline");
        fs::write(&offline, "").unwrap();
        f.cli(&["queue", "add", "mission.json", "--id", "repair"], 0);
        let shift = ["queue", "work", "--live", "--all-in"];
        f.cli(&shift, 0);
        let paused = f.cli(&["queue", "status", "repair"], 0);
        assert_eq!(paused["status"], "paused");
        assert_eq!(paused["units"], 2);
        // A declined health probe is not a transfer.
        assert_eq!(paused["handoffs"], 1);
        assert_eq!(f.calls(), "review\nprimary\n");

        // Both the reader and backup recover. Another review would leave
        // only one unit for the two-unit backup, the sole viable writer.
        fs::remove_file(offline).unwrap();
        fs::remove_file(f.dir.path().join("review")).unwrap();
        next_second();
        f.cli(&shift, 0);
        let done = f.cli(&["queue", "status", "repair"], 0);
        assert_eq!(done["status"], "verified");
        assert_eq!(done["writer"], "backup");
        assert_eq!(done["units"], 4);
        assert_eq!(done["handoffs"], 2);
        assert_eq!(f.calls(), "review\nprimary\nbackup\n");
        let usage = f.cli(&["usage"], 0);
        assert_eq!(usage["spent"], json!({"cpu":1,"first":1,"second":2}));
        assert_eq!(usage["pending"], json!({}));
    }
}

#[test]
fn solo_successor_can_keep_a_later_whole_review_and_the_approved_hint() {
    let mut f = Fixture::new();
    f.add_long_review();
    // The first review fits as plain UTF-8 but exceeds the wire limit once
    // quotes are escaped. The second fits intact, including the hint.
    f.pool["resources"]["backup"]["context_bytes"] = json!(1500);
    let out = f.run(0);
    assert_eq!(out["status"], "verified");
    assert_eq!(out["writer"], "backup");
    assert_eq!(out["units"], 3);
    let trace = f.invoke(&["trace", "live"], 0);
    let handoff = trace
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|e| e["event"] == "handoff")
        .unwrap();
    assert_eq!(handoff["detail"]["completed_readers"], 2);
    assert_eq!(handoff["detail"]["forwarded_readers"], 1);
    assert!(!f.calls().contains("primary"));
}

#[test]
fn only_an_explicit_solo_action_can_drop_the_last_review() {
    for same_writer in [true, false] {
        let mut f = Fixture::new();
        let successor = if same_writer { "primary" } else { "backup" };
        f.mission["allow_resources"] = json!(["review", "primary", "backup"]);
        f.pool["actions"]["next"]["writer"] = json!(successor);
        // The approved hint fits, but another complete review does not.
        f.pool["resources"][successor]["context_bytes"] = json!(218);
        fs::write(f.dir.path().join(successor), "solo").unwrap();
        let out = f.run(0);
        assert_eq!(out["status"], "verified");
        assert_eq!(out["writer"], successor);
        assert_eq!(out["handoffs"], 1);
        assert_eq!(out["units"], if same_writer { 2 } else { 3 });
        assert_eq!(f.calls().lines().filter(|&id| id == successor).count(), 1);
    }
}

#[test]
fn a_lost_parallel_reader_holds_the_job_in_either_reader_order() {
    for readers in [["review", "long"], ["long", "review"]] {
        let mut f = Fixture::new();
        f.add_long_review();
        f.pool["resources"]["primary"]["context_bytes"] = json!(8192);
        f.pool["actions"]["team"]["readers"] = json!(readers);
        f.mission["allow_resources"] = json!(["review", "long", "primary"]);
        fs::write(f.dir.path().join("review"), STOPPED).unwrap();
        let held = f.run(1);
        assert_eq!(held["status"], "held", "{readers:?}");
        assert_eq!(held["units"], 2);
        assert_eq!(f.resume(1), held);
        assert_eq!(f.calls().lines().count(), 2);
    }
}

#[test]
fn mandatory_review_overflow_ends_the_job_without_replay_even_after_a_partial_join() {
    for partial in [false, true] {
        let mut f = Fixture::new();
        f.add_long_review();
        f.mission["allow_resources"] = json!(["long", "review", "primary"]);
        if partial {
            f.pool["resources"]["review"]["command"][4] = json!("stopped");
            fs::write(f.dir.path().join("stopped"), "stop").unwrap();
        }
        let out = f.run(1);
        assert_eq!(out["status"], "failed");
        assert_eq!(out["units"], 2);
        assert!(
            f.invoke(&["trace", "live"], 0)
                .contains("context_exhausted")
        );
        assert_eq!(f.resume(1), out);
        assert_eq!(f.calls().lines().count(), 2);
        assert!(!f.calls().contains("primary"));
        assert_eq!(f.cli(&["usage"], 0)["pending"], json!({}));
    }
}

#[test]
fn oversized_feedback_skips_unusable_team_before_spending_or_waiting() {
    for (narrow, backup) in [("review", true), ("primary", true), ("primary", false)] {
        let mut f = Fixture::new();
        // Initial empty-feedback planning fits. The approved hint does not.
        f.pool["resources"][narrow]["context_bytes"] = json!(158);
        f.mission["allow_resources"] = json!(["review", "primary", "backup"]);
        if backup {
            fs::write(f.dir.path().join("backup"), "solo").unwrap();
            let out = f.run(0);
            assert_eq!(out["action"], "team");
            assert_eq!(out["status"], "verified");
            assert_eq!(f.calls(), "backup\n");
        } else {
            f.pool["resources"]["backup"]["context_bytes"] = json!(158);
            let out = f.run(1);
            assert_eq!(out["status"], "failed");
            assert_eq!(out["units"], 0);
            assert!(
                f.invoke(&["trace", "live"], 0)
                    .contains("context_exhausted")
            );
            assert!(!f.dir.path().join("calls").exists());
        }
    }
}

#[test]
fn a_job_that_fits_no_agent_says_what_to_change() {
    let mut f = Fixture::new();
    f.mission["allow_resources"] = json!(["review", "primary", "backup"]);
    // The plan fits. The approved hint does not.
    for writer in ["primary", "backup"] {
        f.pool["resources"][writer]["context_bytes"] = json!(158);
    }
    assert_eq!(f.run(1)["status"], "failed");
    let detail = event(&f, "live", "context_exhausted");
    let why = detail["why"].as_str().unwrap();
    for part in ["no agent left has room", "context_bytes", "new job"] {
        assert!(why.contains(part), "{why}");
    }

    // Doing what it says is enough.
    f.pool["resources"]["backup"]["context_bytes"] = json!(8192);
    fs::write(f.dir.path().join("backup"), "solo").unwrap();
    let args = ["run", "mission.json", "--id", "new", "--live", "--all-in"];
    assert_eq!(f.cli(&args, 0)["status"], "verified");
    assert_eq!(f.calls(), "backup\n");
}

#[test]
fn a_context_compatible_writer_on_cooldown_still_allows_resume() {
    let mut f = Fixture::new();
    f.add_long_review();
    fs::write(f.dir.path().join("backup"), "stop").unwrap();
    let out = f.run(1);
    assert_eq!(out["status"], "paused");
    assert_eq!(out["units"], 3);
    assert_eq!(f.resume(1), out);
    assert_eq!(f.calls().lines().count(), 3);
}

#[test]
fn confirmed_pause_keeps_reviews_charges_and_feedback_between_writers() {
    let f = Fixture::new();
    fs::write(f.dir.path().join("backup"), "wrong").unwrap();
    let out = f.run(0);
    assert_eq!(out["status"], "verified");
    assert_eq!(out["action"], "team");
    assert_eq!(out["writer"], "backup");
    assert_eq!(out["handoffs"], 2);
    assert_eq!(out["units"], 4);
    assert_eq!(f.calls(), "review\nprimary\nbackup\nbackup\n");
    let usage = f.cli(&["usage"], 0);
    assert_eq!(usage["spent"], json!({"cpu":1,"first":1,"second":2}));
    assert!(
        usage["groups"]["first"]["paused_until"].as_u64().unwrap()
            > usage["as_of"].as_u64().unwrap()
    );
    assert_eq!(usage["pending"], json!({}));
    assert!(f.invoke(&["trace", "live"], 0).contains("handoff"));
    assert!(
        f.invoke(&["patch", "mission.json", "--id", "live"], 0)
            .contains("+fixed")
    );
    f.cli(
        &[
            "resume",
            "mission.json",
            "--id",
            "live",
            "--all-in",
            "--live",
        ],
        0,
    );
    assert_eq!(f.calls(), "review\nprimary\nbackup\nbackup\n");
}

#[test]
fn ineligible_successors_and_uncapped_api_are_never_implicit() {
    let mut f = Fixture::new();
    f.mission["allow_resources"] = json!(["review", "primary", "cash"]);
    let out = f.run(1);
    assert_eq!(out["status"], "paused");
    assert_eq!(out["units"], 2);
    f.invoke(&["resume", "mission.json", "--id", "live", "--live"], 2);
    f.cli(
        &[
            "resume",
            "mission.json",
            "--id",
            "live",
            "--all-in",
            "--live",
        ],
        1,
    );
    assert_eq!(f.calls(), "review\nprimary\n");
    assert_eq!(f.cli(&["usage"], 0)["pending"], json!({}));
}

#[test]
fn second_writer_with_lost_receipt_cannot_steal_the_first_join() {
    let f = Fixture::new();
    fs::write(f.dir.path().join("backup"), UNKNOWN).unwrap();
    f.invoke(&["run", "mission.json", "--id", "live", "--all-in"], 2);
    let status = f.cli(&["status", "live"], 1);
    assert_eq!(status["status"], "uncertain");
    assert_eq!(status["pending"], true);
    assert_eq!(status["units"], 3);
    f.invoke(&["resume", "mission.json", "--id", "live", "--all-in"], 2);
    assert_eq!(f.calls(), "review\nprimary\nbackup\n");
}

#[test]
fn model_text_and_unstructured_exit_are_never_receipts() {
    for mode in [
        "text",
        "lost",
        "forged",
        "unconfirmed",
        r#"receipt:0:{"version":1,"status":"proposal_rejected"}"#,
        r#"receipt:65:{"version":1,"status":"proposal_rejected"}"#,
        r#"receipt:68:{"version":1,"status":"proposal_rejected"}"#,
        r#"receipt:1:{"version":1,"status":"worker_stopped"}"#,
        r#"receipt:66:{"version":1,"status":"edit_rejected"}"#,
        r#"receipt:66:{"version":1,"status":"proposal_rejected","extra":"PRIVATE_ERROR"}"#,
        r#"receipt:66:{"version":1,"status":"proposal_rejected","status":"proposal_rejected"}"#,
        r#"receipt:66:[1,"proposal_rejected"]"#,
        r#"receipt:0:{"version":1,"status":"uncertain","stage":"deadline"}"#,
    ] {
        // It pauses no account and takes no stage from what the worker says.
        // The call ended without a usable answer, and Spool says why.
        let mut f = Fixture::new();
        f.mission["allow_resources"] = json!(["review", "primary"]);
        f.mission["attempts"] = json!(1);
        fs::write(f.dir.path().join("primary"), mode).unwrap();
        let out = f.run(1);
        let (kind, why) = match mode.split(':').nth(1).unwrap_or(mode) {
            "0" | "text" | "forged" => (
                "proposal_rejected",
                "The answer is not in the format of a reply.",
            ),
            "lost" => ("worker_stopped", "exit code 75"),
            "unconfirmed" => ("worker_stopped", "exit code 65"),
            code => ("worker_stopped", &*format!("exit code {code}")),
        };
        let status = if kind == "worker_stopped" {
            "held"
        } else {
            "failed"
        };
        assert_eq!((&out["status"], &out["units"]), (&json!(status), &json!(2)));
        let detail = event(&f, "live", kind);
        assert_eq!(detail["why"], why);
        assert!(detail.get("stage").is_none());
        let usage = f.cli(&["usage"], 0);
        assert_eq!(usage["pending"], json!({}));
        assert!(usage["groups"]["first"]["paused_until"].is_null());
        assert_eq!(f.calls(), "review\nprimary\n");
    }
}

#[test]
fn an_uncertain_receipt_with_unknown_words_is_uncertain_without_them() {
    for body in [
        "",
        r#"{"version":1,"status":"uncertain","stage":"PRIVATE_ERROR"}"#,
        r#"{"version":1,"status":"uncertain","stage":"deadline","extra":"PRIVATE_ERROR"}"#,
    ] {
        let f = Fixture::new();
        fs::write(f.dir.path().join("primary"), format!("receipt:70:{body}")).unwrap();
        f.invoke(&["run", "mission.json", "--id", "live", "--all-in"], 2);
        let status = f.cli(&["status", "live"], 1);
        assert_eq!(status["status"], "uncertain");
        assert!(status.get("stage").is_none());
        let detail = unknown(&f, "live");
        assert!(detail.get("stage").is_none());
        assert!(detail["elapsed_ms"].is_u64());
        assert_eq!(f.calls(), "review\nprimary\n");
    }
}

fn event(f: &Fixture, id: &str, kind: &str) -> Value {
    f.invoke(&["trace", id, "--json"], 0)
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|e| e["event"] == kind)
        .unwrap()["detail"]
        .clone()
}

fn unknown(f: &Fixture, id: &str) -> Value {
    event(f, id, "unknown")
}

#[test]
fn a_reader_without_a_usable_answer_is_asked_again_and_holds_nothing() {
    for mode in ["edit", REJECT, STOPPED, "lost", "forged"] {
        let mut f = Fixture::new();
        f.mission["allow_resources"] = json!(["review", "primary"]);
        fs::write(f.dir.path().join("primary"), "fixed").unwrap();
        fs::write(f.dir.path().join("review"), format!("once {mode}")).unwrap();
        let lost = matches!(mode, STOPPED | "lost");
        let out = f.run(i32::from(lost));
        let (status, units) = if lost { ("held", 1) } else { ("verified", 3) };
        assert_eq!(
            (&out["status"], &out["units"]),
            (&json!(status), &json!(units))
        );
        let first = if lost {
            "review\n"
        } else {
            "review\nreview\nprimary\n"
        };
        assert_eq!(f.calls(), first);
        assert_eq!(f.cli(&["usage"], 0)["pending"], json!({}));

        // Nobody can do without the review, so this was the only attempt.
        f.mission["attempts"] = json!(1);
        fs::write(f.dir.path().join("review"), format!("once {mode}")).unwrap();
        let args = ["run", "mission.json", "--id", "one", "--live", "--all-in"];
        assert_eq!(
            f.cli(&args, 1)["status"],
            if lost { "held" } else { "failed" }
        );
        assert_eq!(f.calls(), format!("{first}review\n"));
    }
}

#[test]
fn a_lost_reader_is_asked_again_once_and_after_everybody_else() {
    let mut f = Fixture::new();
    f.mission["attempts"] = json!(1);
    f.mission["allow_resources"] = json!(["review", "primary", "backup"]);
    fs::write(f.dir.path().join("review"), UNKNOWN).unwrap();
    fs::write(f.dir.path().join("backup"), "solo").unwrap();
    let run = |f: &Fixture, op: &str, id: &str, code| {
        let args = [op, "mission.json", "--id", id, "--live", "--all-in"];
        let out = f.invoke(&args, code);
        // Its agent has surely ended when the job goes on.
        let path = f.dir.path().join(".spool/capacity.json");
        let mut ledger: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        for call in ledger["pending"].as_object_mut().unwrap().values_mut() {
            call["until"] = json!(1);
        }
        fs::write(path, ledger.to_string()).unwrap();
        out
    };
    run(&f, "run", "live", 2);
    let out: Value = serde_json::from_str(&run(&f, "resume", "live", 0)).unwrap();
    assert_eq!(
        (&out["writer"], &out["units"]),
        (&json!("backup"), &json!(2))
    );
    assert_eq!(f.calls(), "review\nbackup\n");

    // Without anybody else it has a second turn, then waits for a worker.
    f.mission["allow_resources"] = json!(["review", "primary"]);
    run(&f, "run", "alone", 2);
    run(&f, "resume", "alone", 2);
    let out: Value = serde_json::from_str(&run(&f, "resume", "alone", 1)).unwrap();
    assert_eq!((&out["status"], &out["units"]), (&json!("held"), &json!(2)));
    assert_eq!(f.calls(), "review\nbackup\nreview\nreview\n");
}

#[test]
fn a_failed_call_waits_for_a_busy_worker_but_not_for_one_that_is_away() {
    // Another job has the only place of the backup.
    let mut f = Fixture::new();
    f.mission["allow_resources"] = json!(["review", "primary", "backup"]);
    fs::write(f.dir.path().join("primary"), "edit").unwrap();
    let ledger = f.dir.path().join(".spool/capacity.json");
    fs::create_dir_all(ledger.parent().unwrap()).unwrap();
    let busy = json!({"spent":{},"pending":{"other":{"groups":["second"],"step":1,
        "role":"writer","total_units":1,"until":4102444800u64}}});
    fs::write(&ledger, busy.to_string()).unwrap();
    assert_eq!(f.run(1)["status"], "paused");
    assert_eq!(f.resume(1)["units"], 2);
    let mut free: Value = serde_json::from_slice(&fs::read(&ledger).unwrap()).unwrap();
    free["pending"] = json!({});
    fs::write(&ledger, free.to_string()).unwrap();
    assert_eq!(f.resume(0)["writer"], "backup");
    assert_eq!(f.calls(), "review\nprimary\nbackup\n");

    for away in ["offline", "off", "resting", "too dear", "used up"] {
        let mut f = Fixture::new();
        f.mission["allow_resources"] = json!(["review", "primary", "backup"]);
        let root = f.dir.path().to_owned();
        fs::write(root.join("primary"), "once edit").unwrap();
        let ledger = root.join(".spool/capacity.json");
        fs::create_dir_all(ledger.parent().unwrap()).unwrap();
        let mut start = json!({"spent":{},"pending":{}});
        match away {
            "offline" => fs::write(root.join("backup.offline"), "").unwrap(),
            "off" => start["off"] = json!(["backup"]),
            "resting" => start["cooldowns"] = json!({"second":4102444800u64}),
            "too dear" => f.pool["resources"]["backup"]["units"] = json!(10),
            _ => f.pool["groups"]["second"]["limit"] = json!(0),
        }
        fs::write(&ledger, start.to_string()).unwrap();
        let out = f.run(0);
        assert_eq!(
            (&out["writer"], &out["units"]),
            (&json!("primary"), &json!(4))
        );
        assert_eq!(f.calls(), "review\nprimary\nreview\nprimary\n", "{away}");

        // The last attempt waits for whoever can still come.
        fs::write(root.join("primary"), "edit").unwrap();
        let args = ["run", "mission.json", "--id", "last", "--live", "--all-in"];
        let comes = matches!(away, "offline" | "off" | "resting");
        let end = if comes { "paused" } else { "failed" };
        assert_eq!(f.cli(&args, 1)["status"], end, "{away}");
        assert_eq!(f.calls().lines().count(), 8, "{away}");
    }
}

#[test]
fn a_rejected_answer_leads_to_the_next_attempt() {
    for mode in ["edit", REJECT, "forged"] {
        let mut f = Fixture::new();
        f.mission["allow_resources"] = json!(["review", "primary"]);
        fs::write(f.dir.path().join("primary"), format!("once {mode}")).unwrap();
        let out = f.run(0);
        assert_eq!(
            (&out["status"], &out["units"]),
            (&json!("verified"), &json!(4))
        );
        assert_eq!(f.calls(), "review\nprimary\nreview\nprimary\n");
        assert_eq!(f.resume(0), out);
    }
    // Not beyond what the mission may spend.
    let mut f = Fixture::new();
    f.mission["allow_resources"] = json!(["review", "primary"]);
    f.mission["budget"] = json!(3);
    fs::write(f.dir.path().join("primary"), "once edit").unwrap();
    assert_eq!(f.run(1)["status"], "failed");
    assert_eq!(f.calls(), "review\nprimary\n");
}

#[test]
fn diagnostic_after_a_rejected_proposal_holds_the_second_dispatch_without_replay() {
    let mut f = Fixture::new();
    f.mission["allow_resources"] = json!(["review", "primary", "backup"]);
    fs::write(f.dir.path().join("primary"), REJECT).unwrap();
    fs::write(f.dir.path().join("backup"), UNKNOWN).unwrap();
    f.cli(&["queue", "add", "mission.json", "--id", "test"], 0);
    let shift = ["queue", "work", "--all-in"];
    f.cli(&shift, 0);
    let entry = f.cli(&["queue", "status", "test"], 0);
    let run = f.cli(&["status", "q-test"], 1);
    assert_eq!(entry["reason"], "unconfirmed_dispatch");
    for item in [&entry, &run] {
        assert_eq!(item["status"], "uncertain");
        assert_eq!(item["stage"], "proposal_json");
        assert_eq!(item["handoffs"], 1);
        assert!(item["writer"].is_null());
        assert_eq!(item["pending"], true);
        assert_eq!(item["units"], 3);
    }
    let detail = unknown(&f, "q-test");
    assert_eq!(detail["worker"], "backup");
    assert_eq!(detail["step"], 1);
    assert_eq!(detail["stage"], "proposal_json");
    assert_eq!(detail["role"], "writer");
    assert!(detail["elapsed_ms"].is_u64());
    assert_eq!(detail.as_object().unwrap().len(), 5);
    f.invoke(&["queue", "retry", "test"], 2);
    f.cli(&shift, 0);
    assert_eq!(f.calls(), "review\nprimary\nbackup\n");
    assert_eq!(
        f.cli(&["usage"], 0)["spent"],
        json!({"cpu":1,"first":1,"second":1})
    );
    f.cli(&["settle", "q-test", "--workers-stopped"], 0);
    for row in [
        f.cli(&["queue", "status", "test"], 0),
        f.cli(&["status", "q-test"], 1),
    ] {
        assert_eq!(row["status"], "abandoned");
        assert_eq!(row["handoffs"], 1);
        assert!(row["writer"].is_null());
        assert!(row.get("stage").is_none());
    }
}

#[test]
fn a_displaced_checkpoint_cannot_supply_a_writer_stage_or_handoff() {
    let f = Fixture::repeated_solo();
    fs::write(f.dir.path().join("backup"), UNKNOWN).unwrap();
    f.cli(&["queue", "add", "mission.json", "--id", "test"], 0);
    let shift = ["queue", "work", "--all-in"];
    f.cli(&shift, 0);
    let path = f.dir.path().join(".spool/runs/q-test/record.json");
    let original: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for field in ["batch_sha256", "input_sha256", "pool_sha256", "action"] {
        let mut replaced = original.clone();
        replaced[field] = json!("unrelated");
        replaced["events"]
            .as_array_mut()
            .unwrap()
            .insert(0, json!({"event":"handoff"}));
        for event in replaced["events"].as_array_mut().unwrap() {
            if event["event"] == "reply" {
                event["detail"]["worker"] = json!("wrong");
            }
        }
        fs::write(&path, replaced.to_string()).unwrap();
        let row = f.cli(&["queue", "status", "test"], 0);
        assert_eq!(row["status"], "uncertain");
        assert_eq!(row["pending"], true);
        assert_eq!(row["units"], 3);
        assert_eq!(row["handoffs"], 1);
        assert_eq!(row["writer"], "primary");
        assert!(row.get("stage").is_none());
    }
    assert_eq!(f.cli(&shift, 0)["finished"], 0);
    assert_eq!(f.calls(), "primary\nprimary\nbackup\n");
}

#[test]
fn hard_mission_budget_and_pins_still_apply() {
    let mut f = Fixture::new();
    // A provider that only refuses takes nothing of it.
    fs::write(f.dir.path().join("primary"), REJECT).unwrap();
    f.mission["budget"] = json!(2);
    f.invoke(
        &[
            "run",
            "mission.json",
            "--id",
            "live",
            "--all-in",
            "--action",
            "team",
        ],
        2,
    );
    assert_eq!(f.run(1)["status"], "failed");
    assert_eq!(f.calls(), "review\nprimary\n");
}

#[test]
fn all_in_starter_can_allocate_the_last_basis_point_without_enabling_other_accounts() {
    let f = Fixture::new();
    f.invoke(
        &[
            "init",
            "invalid",
            "--all-in",
            "--track",
            "claude",
            "--connect",
            "grok",
        ],
        2,
    );
    assert!(!f.dir.path().join("invalid").exists());
    let kit = f.cli(
        &[
            "init",
            "kit",
            "--all-in",
            "--track",
            "codex,grok",
            "--connect",
            "grok",
        ],
        0,
    );
    assert_eq!(kit["enabled"], json!(["grok"]));
    assert_eq!(kit["contacted"], false);
    let root = f.dir.path().join("kit");
    let mut pool: Value =
        serde_json::from_slice(&fs::read(root.join("pool.json")).unwrap()).unwrap();
    assert_eq!(pool["windows"]["grok-week"]["limit"], 10000);
    assert!(pool["groups"]["grok"]["limit"].is_null());
    assert_eq!(pool["groups"]["devin"]["limit"], 5);
    let at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    pool["collectors"] = json!({});
    fs::write(root.join("pool.json"), pool.to_string()).unwrap();
    use std::{io::Write, process::Stdio};
    let mut child = Command::new(env!("CARGO_BIN_EXE_spool"))
        .arg("observe")
        .current_dir(&root)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    write!(
        child.stdin.take().unwrap(),
        "{}",
        json!({"version":1,"observed_at":at,
        "windows":{"grok-week":{"reset_at":at+600,"remaining_bps":1}}})
    )
    .unwrap();
    assert!(child.wait().unwrap().success());
    let out = f.cli(
        &[
            "plan",
            "kit/mission.json",
            "--all-in",
            "--pool",
            "kit/pool.json",
        ],
        0,
    );
    assert_eq!(out["action"], "grok");
    assert_eq!(out["dispatched"], false);
}

#[test]
fn terminal_rejections_use_a_different_writer_without_pausing_the_account() {
    for (mode, kind) in [
        ("edit", "edit_rejected"),
        (REJECT, "proposal_rejected"),
        (STOPPED, "worker_stopped"),
    ] {
        let mut f = Fixture::new();
        f.mission["allow_resources"] = json!(["review", "primary", "backup"]);
        f.mission["attempts"] = json!(1);
        fs::write(f.dir.path().join("primary"), mode).unwrap();
        let out = f.run(0);
        assert_eq!(out["writer"], "backup");
        assert_eq!(out["handoffs"], 1);
        assert_eq!(out["units"], 3);
        assert_eq!(f.calls(), "review\nprimary\nbackup\n");
        let usage = f.cli(&["usage"], 0);
        assert_eq!(usage["pending"], json!({}));
        assert!(usage["groups"]["first"]["paused_until"].is_null());
        assert!(f.invoke(&["trace", "live"], 0).contains(kind));
        if kind == "proposal_rejected" {
            let why = event(&f, "live", kind)["why"].as_str().unwrap().to_owned();
            assert_eq!(why, "The worker did not return a usable proposal.");
            let requests = fs::read_to_string(f.dir.path().join("requests")).unwrap();
            let next: Value = serde_json::from_str(requests.lines().last().unwrap()).unwrap();
            assert_eq!(next["worker"], "backup");
            let feedback: Value = serde_json::from_str(next["feedback"].as_str().unwrap()).unwrap();
            assert_eq!(feedback["proposal_rejections"], json!([why]));
        }
        assert_eq!(f.resume(0)["units"], 3);
        assert_eq!(f.calls(), "review\nprimary\nbackup\n");
    }
}

fn learn_first_step(f: &Fixture) {
    fs::write(f.dir.path().join("primary"), "first-step").unwrap();
    for id in ["learn-1", "learn-2", "learn-3"] {
        let out = f.cli(
            &["run", "mission.json", "--id", id, "--live", "--all-in"],
            0,
        );
        assert_eq!(out["writer"], "primary");
    }
}

#[test]
fn a_silent_worker_with_fast_first_steps_hands_off_before_the_deadline() {
    let mut f = Fixture::new();
    f.mission["allow_resources"] = json!(["review", "primary", "backup"]);
    f.mission["attempts"] = json!(1);
    f.mission["timeout_ms"] = json!(15_000);
    learn_first_step(&f);
    fs::write(f.dir.path().join("primary"), "silent").unwrap();
    let started = Instant::now();
    let out = f.run(0);
    assert_eq!(out["writer"], "backup");
    assert_eq!(out["units"], 3);
    assert!(started.elapsed() < Duration::from_secs(12));
    let trace = f.invoke(&["trace", "live"], 0);
    assert!(
        trace.lines().any(|line| {
            let event: Value = serde_json::from_str(line).unwrap();
            event["event"] == "worker_stopped"
                && event["detail"]["worker"] == "primary"
                && event["detail"]["stage"] == "silent"
        }),
        "{trace}"
    );
}

#[test]
fn the_first_step_leaves_the_worker_its_normal_deadline() {
    let mut f = Fixture::new();
    f.mission["allow_resources"] = json!(["review", "primary", "backup"]);
    f.mission["timeout_ms"] = json!(15_000);
    learn_first_step(&f);
    fs::write(f.dir.path().join("primary"), "slow-answer").unwrap();
    let out = f.run(0);
    assert_eq!(out["writer"], "primary");
    assert_eq!(out["units"], 2);
}

#[test]
fn a_worker_that_usually_begins_at_once_may_begin_late_once() {
    let mut f = Fixture::new();
    f.mission["allow_resources"] = json!(["review", "primary", "backup"]);
    f.mission["timeout_ms"] = json!(15_000);
    learn_first_step(&f);
    fs::write(f.dir.path().join("primary"), "slow-start").unwrap();
    let out = f.run(0);
    assert_eq!(out["writer"], "primary");
    assert_eq!(out["units"], 2);
}

#[test]
fn silence_without_first_step_history_uses_the_normal_deadline() {
    let mut f = Fixture::new();
    f.mission["allow_resources"] = json!(["review", "primary", "backup"]);
    f.mission["timeout_ms"] = json!(3000);
    fs::write(f.dir.path().join("primary"), "silent").unwrap();
    let started = Instant::now();
    let out = f.run(0);
    assert_eq!(out["writer"], "backup");
    assert!(started.elapsed() >= Duration::from_secs(3));
    let trace = f.invoke(&["trace", "live"], 0);
    assert!(trace.contains("command timed out"), "{trace}");
}

#[test]
fn lost_calls_hold_the_job_without_an_ask_until_a_worker_answers() {
    let mut f = Fixture::repeated_solo();
    f.mission["allow_resources"] = json!(["primary", "alias", "backup"]);
    f.mission["attempts"] = json!(1);
    f.mission["budget"] = json!(4);
    for (worker, stage) in [
        ("primary", "deadline"),
        ("alias", "setup"),
        ("backup", "transport"),
    ] {
        let payload = json!({"version":1,"status":"worker_stopped","stage":stage});
        fs::write(f.dir.path().join(worker), format!("receipt:68:{payload}")).unwrap();
    }
    let shift = ["queue", "work", "--all-in"];
    let job = || ["queue", "status", "repair"];
    f.cli(&["queue", "add", "mission.json", "--id", "repair"], 0);
    f.cli(&shift, 0);
    let held = f.cli(&job(), 0);
    assert_eq!(held["status"], "held");
    assert_eq!(held["reason"], "lost_calls");
    assert_eq!(held["units"], 3);
    let calls = f.calls();
    assert_eq!(
        calls
            .lines()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        3
    );
    // It goes on by itself, so a person is only asked for a shift, as `spool status` does.
    let inbox = f.cli(&["inbox"], 0);
    assert_eq!(inbox["entries"].as_array().unwrap().len(), 1, "{inbox}");
    assert_eq!(inbox["entries"][0]["kind"], "start");
    assert_eq!(f.cli(&["status"], 0)["next"], "start_consumer");
    let table = f.invoke(&["status", "--table"], 0);
    assert!(table.contains("1 waiting   0 to inspect"), "{table}");

    fs::write(f.dir.path().join("primary"), "solo").unwrap();
    f.cli(&shift, 0);
    assert_eq!(f.cli(&job(), 0)["status"], "held");
    assert_eq!(f.calls(), calls);

    f.pool["groups"]["first"]["slots"] = json!(2);
    f.cli(&shift, 0);
    assert_eq!(f.cli(&job(), 0)["status"], "held");
    assert_eq!(f.calls(), calls);
    let trace = f.invoke(&["trace", "q-repair"], 0);
    assert!(
        trace.lines().any(|line| {
            serde_json::from_str::<Value>(line).unwrap()["event"] == "pool_changed"
        })
    );

    f.mission["allow_resources"] = json!(["primary"]);
    f.cli(&["queue", "add", "mission.json", "--id", "recovery"], 0);
    f.cli(&shift, 0);
    assert_eq!(
        f.cli(&["queue", "status", "recovery"], 0)["status"],
        "verified"
    );
    let repaired = f.cli(&job(), 0);
    assert_eq!(repaired["status"], "verified");
    assert_eq!(repaired["units"], 4);
    assert_eq!(event(&f, "q-repair", "check")["step"], 1);
    assert_eq!(f.calls(), format!("{calls}primary\nprimary\n"));
}

#[test]
fn a_job_whose_only_agent_broke_off_goes_on_when_asked_and_after_a_while() {
    let mut f = Fixture::repeated_solo();
    f.mission["allow_resources"] = json!(["primary"]);
    f.mission["attempts"] = json!(1);
    f.mission["budget"] = json!(8);
    let agent = f.dir.path().join("primary");
    fs::write(&agent, STOPPED).unwrap();
    let shift = ["queue", "work", "--all-in"];
    let calls = |f: &Fixture| f.calls().lines().count();
    let job = |f: &Fixture, id: &str| f.cli(&["queue", "status", id], 0);
    // How long it waits, in minutes.
    let waits = |job: &Value| {
        assert_eq!(
            (&job["status"], &job["reason"]),
            (&json!("held"), &json!("lost_calls"))
        );
        (job["until"].as_u64().unwrap() - job["updated_at"].as_u64().unwrap()).div_ceil(60)
    };
    for id in ["one", "two"] {
        f.cli(&["queue", "add", "mission.json", "--id", id], 0);
    }
    f.cli(&shift, 0);
    assert_eq!(calls(&f), 2);
    assert_eq!((waits(&job(&f, "one")), waits(&job(&f, "two"))), (10, 10));
    let listed = f.cli(&["queue", "status"], 0);
    assert_eq!(listed["jobs"][0]["until"], job(&f, "one")["until"]);
    assert_eq!(
        f.cli(&["status", "q-one"], 1)["until"],
        job(&f, "one")["until"]
    );
    f.cli(&shift, 0);
    assert_eq!(calls(&f), 2);

    // A person can have it tried at once.
    f.cli(&["queue", "retry", "one"], 0);
    f.cli(&shift, 0);
    assert_eq!(calls(&f), 3);
    assert_eq!(waits(&job(&f, "one")), 20);

    // Later it tries by itself, one job for all that wait.
    let change = |path: &str, change: &dyn Fn(&mut Value)| {
        let path = f.dir.path().join(".spool").join(path);
        let mut value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        change(&mut value);
        fs::write(path, value.to_string()).unwrap();
    };
    for id in ["one", "two"] {
        change(&format!("runs/q-{id}/record.json"), &|record| {
            for event in record["events"].as_array_mut().unwrap() {
                event["at"] = json!(event["at"].as_u64().unwrap() - 1200);
            }
        });
    }
    // The agent itself rests as long after three calls.
    change("capacity.json", &|ledger| ledger["rests"] = json!({}));
    f.cli(&shift, 0);
    assert_eq!(calls(&f), 4);

    // The answer to one brings back the other.
    fs::write(&agent, "solo").unwrap();
    f.cli(&shift, 0);
    for id in ["one", "two"] {
        assert_eq!(job(&f, id)["status"], "verified", "{id}");
        assert_eq!(job(&f, id)["until"], Value::Null);
    }
    assert_eq!(calls(&f), 6);
    let trace = f.invoke(&["trace", "q-one", "--json"], 0);
    assert!(trace.contains("retry"), "{trace}");
}

/// The clock was a month ahead when the call broke off. Nobody waits for that day.
#[test]
fn a_job_that_was_held_by_another_clock_goes_on_with_the_next_shift() {
    let mut f = Fixture::repeated_solo();
    f.mission["allow_resources"] = json!(["primary"]);
    f.mission["attempts"] = json!(1);
    f.mission["budget"] = json!(8);
    let agent = f.dir.path().join("primary");
    fs::write(&agent, STOPPED).unwrap();
    f.cli(&["queue", "add", "mission.json", "--id", "one"], 0);
    f.cli(&["queue", "work", "--all-in"], 0);
    assert_eq!(f.cli(&["queue", "status", "one"], 0)["status"], "held");
    let path = f.dir.path().join(".spool/runs/q-one/record.json");
    let mut record: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for event in record["events"].as_array_mut().unwrap() {
        event["at"] = json!(event["at"].as_u64().unwrap() + 30 * 86_400);
    }
    fs::write(path, record.to_string()).unwrap();
    fs::write(&agent, "solo").unwrap();
    f.cli(&["queue", "work", "--all-in"], 0);
    assert_eq!(f.cli(&["queue", "status", "one"], 0)["status"], "verified");
}

/// Ends the wait of a job after its calls broke off, as if an hour had gone by.
fn an_hour_later(f: &Fixture, run: &str) {
    let path = f.dir.path().join(format!(".spool/runs/{run}/record.json"));
    let mut record: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for event in record["events"].as_array_mut().unwrap() {
        event["at"] = json!(event["at"].as_u64().unwrap() - 3600);
    }
    fs::write(path, record.to_string()).unwrap();
}

/// Changes what is saved about the accounts.
fn ledger(f: &Fixture, changes: Value) {
    let path = f.dir.path().join(".spool/capacity.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let saved = fs::read(&path).map(|saved| serde_json::from_slice(&saved).unwrap());
    let mut ledger: Value = saved.unwrap_or_else(|_| json!({"spent":{},"pending":{}}));
    for (key, value) in changes.as_object().unwrap() {
        ledger[key] = value.clone();
    }
    fs::write(path, ledger.to_string()).unwrap();
}

const FAR: u64 = 4102444800;

#[test]
fn a_call_that_broke_off_is_not_kept_waiting_by_who_else_may_do_it() {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let soon = now.as_secs() + 240;
    for why in ["used up", "off", "away", "used up for minutes"] {
        let mut f = Fixture::repeated_solo();
        f.mission["attempts"] = json!(1);
        let root = f.dir.path().to_owned();
        fs::write(root.join("primary"), STOPPED).unwrap();
        match why {
            "used up" => ledger(&f, json!({"cooldowns":{"second":FAR}})),
            "off" => ledger(&f, json!({"off":["backup"]})),
            "away" => fs::write(root.join("backup.offline"), "").unwrap(),
            _ => ledger(&f, json!({"cooldowns":{"second":soon}})),
        }
        let shift = ["queue", "work", "--all-in", "--live"];
        f.cli(&["queue", "add", "mission.json", "--id", "repair"], 0);
        f.cli(&shift, 0);
        let waits = f.cli(&["queue", "status", "repair"], 0);
        let listed = f.cli(&["queue", "status"], 0)["jobs"][0].clone();
        assert_eq!(waits["units"], 1, "{why}");
        // It has begun, so why it began there says nothing about the wait.
        assert!(waits.get("why").is_none(), "{waits}");
        // Whoever cannot be back before is not waited for.
        let held = why == "used up";
        let (state, reason) = match held {
            true => ("held", "lost_calls"),
            false => ("paused", "waiting_for_capacity"),
        };
        for row in [&waits, &listed] {
            assert_eq!(
                (&row["status"], &row["reason"]),
                (&json!(state), &json!(reason))
            );
            let who = json!([["backup"], ["primary"]]);
            assert_eq!(row["waiting_for"], if held { NULL } else { who }, "{why}");
            let until = row["until"].as_u64().unwrap();
            match why {
                "used up for minutes" => assert_eq!(until, soon),
                _ => assert_eq!(
                    (until - row["updated_at"].as_u64().unwrap()).div_ceil(60),
                    10
                ),
            }
        }

        // Ten minutes later it goes on, whatever became of the other one.
        fs::write(root.join("primary"), "solo").unwrap();
        an_hour_later(&f, "q-repair");
        f.cli(&shift, 0);
        let done = f.cli(&["queue", "status", "repair"], 0);
        assert_eq!(
            (&done["status"], &done["units"]),
            (&json!("verified"), &json!(2)),
            "{why}"
        );
        assert_eq!(f.calls(), "primary\nprimary\n", "{why}");
        assert_eq!((&done["waiting_for"], &done["until"]), (&NULL, &NULL));
    }
}

#[test]
fn whoever_is_back_first_goes_on_after_a_call_that_broke_off() {
    let mut f = Fixture::repeated_solo();
    f.mission["attempts"] = json!(1);
    fs::write(f.dir.path().join("primary"), STOPPED).unwrap();
    let offline = f.dir.path().join("backup.offline");
    fs::write(&offline, "").unwrap();
    assert_eq!(f.run(1)["status"], "paused");
    assert_eq!(f.resume(1)["status"], "paused");
    fs::remove_file(offline).unwrap();
    assert_eq!(f.resume(0)["writer"], "backup");
    assert_eq!(f.calls(), "primary\nbackup\n");
}

const NULL: Value = Value::Null;

#[test]
fn an_answer_of_no_use_does_not_hide_a_call_that_broke_off() {
    // The last attempt has no other one after it, so it waits.
    for order in [["primary", "alias"], ["alias", "primary"]] {
        let mut f = Fixture::repeated_solo();
        f.pool["default"] = json!("one");
        f.pool["actions"] = json!({"one":{"writer":order[0]},"other":{"writer":order[1]},
            "next":{"writer":"backup"}});
        f.mission["allow_resources"] = json!(["primary", "alias", "backup"]);
        f.mission["attempts"] = json!(1);
        f.mission["budget"] = json!(6);
        fs::write(f.dir.path().join("primary"), STOPPED).unwrap();
        fs::write(f.dir.path().join("alias"), "edit").unwrap();
        ledger(&f, json!({"cooldowns":{"second":FAR}}));
        assert_eq!(f.run(1)["status"], "held");
        assert_eq!(f.calls().lines().count(), 2);
        fs::write(f.dir.path().join("primary"), "solo").unwrap();
        an_hour_later(&f, "live");
        assert_eq!(f.resume(0)["writer"], "primary", "{order:?}");
        assert_eq!(f.calls().lines().count(), 3);
    }
}

#[test]
fn who_is_only_busy_is_waited_for_after_a_call_that_broke_off_but_not_for_long() {
    for ends in ["with room", "used up", "never"] {
        let f = Fixture::repeated_solo();
        fs::write(f.dir.path().join("primary"), STOPPED).unwrap();
        let busy = json!({"other":{"groups":["second"],"step":1,"role":"writer",
            "total_units":1,"until":FAR}});
        ledger(&f, json!({"pending":busy}));
        assert_eq!(f.run(1)["status"], "paused");
        let waits = event(&f, "live", "paused");
        assert_eq!(waits["waiting_for"], json!([["backup"], ["primary"]]));
        fs::write(f.dir.path().join("primary"), "solo").unwrap();
        match ends {
            "with room" => ledger(&f, json!({"pending":{}})),
            "used up" => ledger(&f, json!({"pending":{},"cooldowns":{"second":FAR}})),
            _ => {}
        }
        let next = if ends == "with room" {
            f.resume(0)
        } else {
            let status = if ends == "never" { "paused" } else { "held" };
            assert_eq!(f.resume(1)["status"], status);
            assert_eq!(f.calls(), "primary\n");
            an_hour_later(&f, "live");
            f.resume(0)
        };
        let writer = if ends == "with room" {
            "backup"
        } else {
            "primary"
        };
        assert_eq!(next["writer"], writer, "{ends}");
    }
}

#[test]
fn the_last_call_a_job_can_pay_for_is_not_for_an_agent_that_broke_off_twice() {
    let f = Fixture::repeated_solo();
    fs::write(f.dir.path().join("primary"), STOPPED).unwrap();
    ledger(&f, json!({"cooldowns":{"second":FAR}}));
    assert_eq!(f.run(1)["status"], "held");
    an_hour_later(&f, "live");
    // Its budget pays for three calls, and two of them broke off.
    assert_eq!(f.resume(1)["status"], "paused");
    assert_eq!(event(&f, "live", "paused")["until"], FAR);
    an_hour_later(&f, "live");
    assert_eq!(f.resume(1)["status"], "paused");
    ledger(&f, json!({"cooldowns":{}}));
    assert_eq!(f.resume(0)["writer"], "backup");
    assert_eq!(f.calls(), "primary\nprimary\nbackup\n");
}

/// Lets these workers look like Spool's own, which work in a copy of the project.
fn in_a_copy(f: &mut Fixture, workers: &[&str]) {
    for worker in workers {
        let command = f.pool["resources"][worker]["command"].as_array_mut();
        command.unwrap().extend([json!("--project"), json!(".")]);
    }
}

/// What each writer was told of the work that others did not finish.
fn told_of_unfinished(f: &Fixture) -> Vec<(String, Value)> {
    let requests = fs::read_to_string(f.dir.path().join("requests")).unwrap();
    let all = requests
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap());
    let of = |told: Value| {
        (
            told["worker"].as_str().unwrap().to_owned(),
            told["unfinished"].clone(),
        )
    };
    all.map(of).filter(|(who, _)| who != "review").collect()
}

#[test]
fn what_a_writer_had_done_when_its_plan_or_time_ran_out_goes_to_the_next_one() {
    let half = json!({"code":"PRIVATE_HALF"});
    for (code, status) in [(75, "quota_paused"), (68, "worker_stopped")] {
        for own in [true, false] {
            let mut f = Fixture::new();
            f.mission["allow_resources"] = json!(["review", "primary", "backup"]);
            in_a_copy(
                &mut f,
                if own {
                    &["primary", "backup"]
                } else {
                    &["primary"]
                },
            );
            let receipt = json!({"version":1,"status":status,"unfinished":half});
            fs::write(
                f.dir.path().join("primary"),
                format!("receipt:{code}:{receipt}"),
            )
            .unwrap();
            fs::write(f.dir.path().join("backup"), "wrong").unwrap();
            assert_eq!(f.run(0)["status"], "verified");
            // Its account rests only when the plan ran out.
            let again = code == 68;
            let second = if again { "review\nprimary\n" } else { "" };
            assert_eq!(
                f.calls(),
                format!("review\nprimary\nbackup\n{second}backup\n")
            );
            // No check ran on it. Once somebody finished the work, it is of no use any more.
            let told = |who: &str, what: Value| (who.to_owned(), what);
            let of = |work: Value| if own { work } else { Value::Null };
            let mut all = vec![
                told("primary", json!([])),
                told("backup", of(json!([half]))),
            ];
            if again {
                all.push(told("primary", json!([])));
            }
            let left = if again { json!([half]) } else { json!([]) };
            all.push(told("backup", of(left)));
            assert_eq!(told_of_unfinished(&f), all);
        }
    }
}

#[test]
fn unfinished_work_waits_with_its_job_and_what_is_wrong_with_it_only_loses_it() {
    let large = "x".repeat(3 << 19);
    let cases = [
        (json!({"code":"half"}), json!([{"code":"half"}])),
        (json!({"code":null}), json!([{"code":null}])),
        (json!({"code":"half","other":"x"}), json!([])),
        (json!({"spare":large}), json!([])),
        (json!({}), json!([])),
    ];
    let waits = |(left, next): (Value, Value)| {
        let mut f = Fixture::new();
        in_a_copy(&mut f, &["primary"]);
        f.pool["actions"] = json!({"team":{"writer":"primary"}});
        f.mission["files"] = json!(["code", "spare", "large"]);
        f.mission["writable"] = json!(["code", "spare"]);
        fs::write(f.dir.path().join("spare"), "").unwrap();
        fs::write(f.dir.path().join("large"), "x".repeat(1 << 20)).unwrap();
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let later = now.as_secs() + 3600;
        let receipt =
            json!({"version":1,"status":"quota_paused","resets_at":later,"unfinished":left});
        fs::write(
            f.dir.path().join("primary"),
            format!("each receipt:75:{receipt} solo"),
        )
        .unwrap();
        assert_eq!(f.run(1)["status"], "paused");
        // That hour is over, however long the calls took on a busy computer.
        ledger(&f, json!({"cooldowns":{}}));
        assert_eq!(f.resume(0)["status"], "verified");
        let told = told_of_unfinished(&f);
        assert_eq!(told.len(), 2);
        assert_eq!(told[1].1, next);
    };
    std::thread::scope(|scope| {
        for case in cases {
            scope.spawn(|| waits(case));
        }
    });
}

#[test]
fn rejected_writers_are_not_replayed_on_a_later_resume() {
    for mode in ["edit", REJECT, STOPPED] {
        let mut f = Fixture::new();
        f.mission["allow_resources"] = json!(["review", "primary", "backup"]);
        f.mission["attempts"] = json!(1);
        fs::write(f.dir.path().join("primary"), mode).unwrap();
        fs::write(f.dir.path().join("backup"), "stop").unwrap();
        assert_eq!(f.run(1)["status"], "paused");
        assert_eq!(f.resume(1)["status"], "paused");
        assert_eq!(f.calls(), "review\nprimary\nbackup\n");
        let mut g = Fixture::new();
        g.mission["allow_resources"] = json!(["review", "primary"]);
        g.mission["attempts"] = json!(1);
        fs::write(g.dir.path().join("primary"), mode).unwrap();
        let status = if mode == STOPPED { "held" } else { "failed" };
        assert_eq!(g.run(1)["status"], status);
        assert_eq!(g.resume(1)["status"], status);
        assert_eq!(g.calls(), "review\nprimary\n");
        let end = if mode == STOPPED {
            "held"
        } else {
            "no_valid_edit"
        };
        assert!(g.invoke(&["trace", "live", "--json"], 0).contains(end));
    }
}

#[test]
fn an_exhausted_account_or_one_time_grant_cannot_be_restored_by_a_reset() {
    for grant in [false, true] {
        let mut f = Fixture::new();
        f.mission["allow_resources"] = json!(["review", "primary"]);
        f.pool["windows"] = json!({"fast":{"kind":"periodic","seconds":1,"limit":1}});
        f.pool["groups"]["first"]["windows"] = json!(["fast"]);
        if grant {
            f.pool["windows"]["grant"] =
                json!({"kind":"expires","expires_at":4102444800u64,"limit":1});
            f.pool["resources"]["primary"]["windows"] = json!(["grant"]);
        } else {
            f.pool["groups"]["first"]["limit"] = json!(1);
        }
        let out = f.run(1);
        assert_eq!(out["status"], "failed");
        assert_eq!(out["units"], 2);
        assert!(
            f.invoke(&["trace", "live"], 0)
                .contains("capacity_exhausted")
        );
        assert_eq!(f.resume(1), out);
        assert_eq!(f.calls(), "review\nprimary\n");
    }
}

#[test]
fn an_exhausted_account_still_waits_for_a_recoverable_backup() {
    let mut f = Fixture::new();
    f.pool["groups"]["first"]["limit"] = json!(1);
    f.mission["allow_resources"] = json!(["review", "primary", "backup"]);
    let offline = f.dir.path().join("backup.offline");
    fs::write(&offline, "").unwrap();
    assert_eq!(f.run(1)["status"], "paused");
    fs::remove_file(offline).unwrap();
    assert_eq!(f.resume(0)["writer"], "backup");
    assert_eq!(f.calls(), "review\nprimary\nbackup\n");
}

#[test]
fn a_paused_handoff_says_who_can_still_complete_it() {
    let mut f = Fixture::new();
    f.mission["allow_resources"] = json!(["review", "primary", "backup"]);
    f.mission["attempts"] = json!(1);
    fs::write(f.dir.path().join("primary"), REJECT).unwrap();
    let offline = f.dir.path().join("backup.offline");
    fs::write(&offline, "").unwrap();
    let paused = f.run(1);
    assert_eq!(paused["status"], "paused");
    assert_eq!(
        event(&f, "live", "paused")["waiting_for"],
        json!([["backup"]])
    );
    fs::remove_file(offline).unwrap();
    assert_eq!(f.resume(0)["writer"], "backup");
}

#[test]
fn an_incomplete_team_must_still_afford_all_unfinished_work_on_a_shared_account() {
    let mut f = Fixture::new();
    f.pool["resources"]["review"]["group"] = json!("first");
    f.pool["groups"]["first"]["limit"] = json!(2);
    f.mission["allow_resources"] = json!(["review", "primary"]);
    fs::write(f.dir.path().join("review"), "stop").unwrap();
    let out = f.run(1);
    assert_eq!(out["status"], "failed");
    assert!(
        f.invoke(&["trace", "live"], 0)
            .contains("capacity_exhausted")
    );
    assert_eq!(f.calls(), "review\n");
}

#[test]
fn queue_hands_off_only_the_writer_with_the_same_required_review() {
    let f = Fixture::mirrored_team();
    f.cli(&["queue", "add", "mission.json", "--id", "team"], 0);
    let work = ["queue", "work", "--all-in", "--live"];
    let report = f.cli(&work, 0);
    assert_eq!(report["counts"], json!({"verified":1}));
    let job = f.cli(&["queue", "status", "team"], 0);
    assert_eq!(job["action"], "team");
    assert_eq!(job["writer"], "backup");
    assert_eq!(job["units"], 3);
    assert_eq!(job["handoffs"], 1);
    let handoff = f
        .invoke(&["trace", "q-team"], 0)
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|e| e["event"] == "handoff")
        .unwrap();
    assert_eq!(handoff["detail"]["step"], 1);
    assert_eq!(handoff["detail"]["action"], "next");
    assert_eq!(handoff["detail"]["completed_readers"], 1);
    assert_eq!(handoff["detail"]["forwarded_readers"], 1);
    assert!(f.invoke(&["queue", "patch", "team"], 0).contains("+fixed"));
    assert_eq!(f.cli(&work, 0)["finished"], 0);
    assert_eq!(f.calls(), "review\nprimary\nbackup\n");
    let usage = f.cli(&["usage"], 0);
    assert_eq!(usage["spent"], json!({"cpu":1,"first":1,"second":1}));
    assert_eq!(usage["pending"], json!({}));
    assert!(
        usage["groups"]["first"]["paused_until"].as_u64().unwrap()
            > usage["as_of"].as_u64().unwrap()
    );
}

#[test]
fn a_result_counts_for_the_agent_that_answered_after_a_way_back() {
    let mut f = Fixture::new();
    f.pool["default"] = json!("solo");
    f.pool["actions"] = json!({"solo":{"writer":"primary"},"next":{"writer":"backup"}});
    f.mission["attempts"] = json!(1);
    // Both plans are used up. The first one has room again before the other.
    fs::write(f.dir.path().join("primary"), "each stop solo").unwrap();
    fs::write(f.dir.path().join("backup"), "stop").unwrap();
    f.cli(&["queue", "add", "mission.json", "--id", "back"], 0);
    let work = ["queue", "work", "--all-in", "--live", "--learn"];
    assert_eq!(f.cli(&work, 0)["counts"], json!({"paused":1}));
    let books = f.dir.path().join(".spool/capacity.json");
    let mut ledger: Value = serde_json::from_slice(&fs::read(&books).unwrap()).unwrap();
    assert!(
        ledger["cooldowns"]
            .as_object_mut()
            .unwrap()
            .remove("first")
            .is_some()
    );
    fs::write(&books, ledger.to_string()).unwrap();
    assert_eq!(f.cli(&work, 0)["counts"], json!({"verified":1}));
    assert_eq!(f.calls(), "primary\nbackup\nprimary\n");
    let results = f.dir.path().join(".spool/queue/results.jsonl");
    let known = fs::read_to_string(results).unwrap();
    let known: Vec<Value> = known
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(known.len(), 1, "{known:?}");
    assert_eq!(
        (&known[0]["way"], &known[0]["passed"]),
        (&json!("primary"), &json!(true))
    );
}

#[test]
fn queue_refreshes_the_successor_meter_after_a_team_pause() {
    let mut f = Fixture::mirrored_team();
    let ready = f.dir.path().join("ready");
    f.pool["windows"] = json!({"grant":{"kind":"observed","limit":3,"max_age_seconds":60}});
    f.pool["groups"]["second"]["windows"] = json!(["grant"]);
    f.pool["collectors"] = json!({"later":{"windows":["grant"],
        "command":["python3","-I","-S","-c",r#"import json, sys, time
from pathlib import Path
if not Path(sys.argv[1]).exists(): sys.exit(1)
print(json.dumps(dict(version=1,observed_at=int(time.time()),windows=dict(grant=dict(remaining_bps=10000,reset_at=4102444800)))))
"#,ready]}});
    f.cli(&["queue", "add", "mission.json", "--id", "team"], 0);
    let work = ["queue", "work", "--all-in", "--live"];
    assert_eq!(f.cli(&work, 0)["counts"]["paused"], 1);
    assert_eq!(f.calls(), "review\nprimary\n");
    fs::write(ready, "").unwrap();
    assert_eq!(f.cli(&work, 0)["counts"]["verified"], 1);
    assert_eq!(f.calls(), "review\nprimary\nbackup\n");
}

#[test]
fn team_handoff_refuses_reordered_or_oversized_mandatory_briefs() {
    for reordered in [true, false] {
        let mut f = Fixture::mirrored_team();
        f.add_long_review();
        f.mission["budget"] = json!(4);
        f.pool["resources"]["primary"]["context_bytes"] = json!(8192);
        if reordered {
            f.pool["actions"]["next"]["readers"] = json!(["review", "long"]);
        } else {
            f.pool["actions"]["next"]["readers"] = json!(["long", "review"]);
            // A standalone action could fit the shorter review by itself.
            f.pool["resources"]["backup"]["context_bytes"] = json!(1500);
        }
        let out = f.run(1);
        assert_eq!(out["status"], "paused");
        assert_eq!(out["units"], 3);
        assert_eq!(f.resume(1), out);
        assert_eq!(f.calls().lines().count(), 3);
        assert!(f.calls().ends_with("primary\n"));
    }
}

#[test]
fn team_handoff_honors_attempt_cap_and_new_review_on_retry() {
    for cap in [1, 2] {
        let mut f = Fixture::mirrored_team();
        f.mission["attempts"] = json!(2);
        f.mission["budget"] = json!(5);
        f.pool["actions"]["next"]["max_attempts"] = json!(cap);
        fs::write(f.dir.path().join("primary"), "wrong-then-stop").unwrap();
        if cap == 1 {
            let out = f.run(1);
            assert_eq!(out["status"], "paused");
            assert_eq!(out["units"], 4);
            assert_eq!(f.calls(), "review\nprimary\nreview\nprimary\n");
        } else {
            let out = f.run(0);
            assert_eq!(out["status"], "verified");
            assert_eq!(out["units"], 5);
            assert_eq!(f.calls(), "review\nprimary\nreview\nprimary\nbackup\n");
        }
    }
}

#[test]
fn team_handoff_needs_a_completed_review_and_confirmed_writer_outcome() {
    let f = Fixture::mirrored_team();
    fs::write(f.dir.path().join("review"), "stop").unwrap();
    assert_eq!(f.run(1)["status"], "paused");
    assert_eq!(f.resume(1)["status"], "paused");
    assert_eq!(f.calls(), "review\n");

    let f = Fixture::mirrored_team();
    fs::write(f.dir.path().join("primary"), UNKNOWN).unwrap();
    f.invoke(&["run", "mission.json", "--id", "live", "--all-in"], 2);
    assert_eq!(f.cli(&["status", "live"], 1)["pending"], true);
    f.invoke(&["resume", "mission.json", "--id", "live", "--all-in"], 2);
    assert_eq!(f.calls(), "review\nprimary\n");

    let f = Fixture::mirrored_team();
    fs::write(f.dir.path().join("primary"), "lost").unwrap();
    assert_eq!(f.run(0)["writer"], "backup");
    assert_eq!(f.calls(), "review\nprimary\nbackup\n");
}

#[test]
fn previous_review_cannot_replace_a_missing_review_on_a_tight_budget() {
    let mut f = Fixture::mirrored_team();
    f.mission["attempts"] = json!(2);
    fs::write(f.dir.path().join("primary"), "wrong").unwrap();
    // One unit remains. A standalone successor could use the earlier review,
    // but neither team can pay for a fresh review and a writer.
    let out = f.run(1);
    assert_eq!(out["status"], "failed");
    assert_eq!(out["units"], 2);
    assert_eq!(f.calls(), "review\nprimary\n");
}

#[test]
fn team_handoff_rechecks_a_shared_allowance_exhausted_by_the_primary() {
    let mut f = Fixture::mirrored_team();
    f.pool["windows"] = json!({"shared":{"kind":"observed","limit":10,"max_age_seconds":60}});
    for group in ["first", "second"] {
        f.pool["groups"][group]["windows"] = json!(["shared"]);
    }
    f.pool["collectors"] = json!({"both":{"windows":["shared"],
        "command":["python3","-I","-S","-c",r#"import json, sys, time
from pathlib import Path
calls = Path(sys.argv[1])
used = calls.exists() and 'primary' in calls.read_text()
shared = dict(remaining_bps=0 if used else 10000, reset_at=4102444800)
print(json.dumps(dict(version=1,observed_at=int(time.time()),windows=dict(shared=shared))))
"#,f.dir.path().join("calls")]}});
    f.cli(&["queue", "add", "mission.json", "--id", "team"], 0);
    let report = f.cli(&["queue", "work", "--all-in", "--live"], 0);
    assert_eq!(report["counts"]["paused"], 1);
    assert_eq!(f.cli(&["usage"], 0)["windows"]["shared"]["remaining"], 0);
    assert_eq!(f.calls(), "review\nprimary\n");
}

#[test]
fn team_handoff_keeps_worker_grants_and_group_cooldowns() {
    for blocked in ["allowlist", "api", "cooldown"] {
        let mut f = Fixture::mirrored_team();
        match blocked {
            "allowlist" => f.mission["allow_resources"] = json!(["review", "primary"]),
            "api" => f.pool["resources"]["backup"]["group"] = json!("other"),
            _ => f.pool["resources"]["backup"]["group"] = json!("first"),
        }
        let out = f.run(1);
        assert_eq!(out["status"], "paused", "{blocked}");
        assert_eq!(out["units"], 2);
        assert_eq!(f.calls(), "review\nprimary\n");
    }
}

fn handoff_forecast(f: &Fixture) -> Value {
    let plan = f.cli(
        &["plan", "mission.json", "--all-in", "--forecast", "--live"],
        0,
    );
    assert_eq!(plan["dispatched"], false);
    assert_eq!(plan["action"], "team");
    assert!(plan["forecast"]["actions"].is_object());
    assert!(!f.dir.path().join("calls").exists());
    plan["forecast"]["handoff"].clone()
}

#[test]
fn forecast_charges_the_stopped_writer_and_reuses_the_review_once() {
    let mut f = Fixture::mirrored_team();
    f.mission["goal"] = json!("PRIVATE_GOAL");
    fs::write(f.dir.path().join("code"), "PRIVATE_SOURCE").unwrap();
    let plain = f.cli(&["plan", "mission.json", "--all-in"], 0);
    assert!(plain.get("forecast").is_none());
    let ordinary = f.cli(
        &[
            "plan",
            "mission.json",
            "--forecast",
            "--allow",
            "subscription,credit",
        ],
        0,
    );
    assert!(ordinary["forecast"]["actions"].is_object());
    assert!(ordinary["forecast"].get("handoff").is_none());

    let preview = handoff_forecast(&f);
    assert_eq!(preview["writer"], "primary");
    assert_eq!(preview["group"], "first");
    assert_eq!(preview["reviews"], 1);
    assert_eq!(preview["first_units"], 2);
    assert_eq!(preview["budget"], 3);
    assert_eq!(preview["eligible_groups"], json!(["second"]));
    assert_eq!(preview.get("recheck_by"), Some(&Value::Null));
    let next = &preview["alternatives"]["next"];
    assert_eq!(next["writer"], "backup");
    assert_eq!(next["group"], "second");
    assert_eq!(next["units"], 3);
    assert_eq!(next["extra_units"], 0);
    assert_eq!(next["shares"], json!([]));
    assert_eq!(next["reasons"], json!([]));
    assert_eq!(next.get("recheck_by"), Some(&Value::Null));
    assert!(!f.dir.path().join(".spool/capacity.json").exists());

    let actual = f.run(0);
    assert_eq!(actual["status"], "verified");
    assert_eq!(actual["writer"], next["writer"]);
    assert_eq!(actual["units"], next["units"]);
    assert_eq!(actual["handoffs"], 1);
    assert_eq!(f.calls(), "review\nprimary\nbackup\n");
    assert_eq!(
        f.cli(&["usage"], 0)["spent"],
        json!({"cpu":1,"first":1,"second":1})
    );
}

#[test]
fn forecast_distinguishes_an_alias_from_an_independent_account() {
    let mut f = Fixture::new();
    f.pool["actions"]["same"] = json!({"writer":"primary"});
    f.pool["actions"]["other_route"] = json!({"writer":"backup","readers":["review"]});
    let preview = handoff_forecast(&f);
    let alternatives = &preview["alternatives"];
    assert_eq!(alternatives.as_object().unwrap().len(), 3);
    assert!(alternatives.get("same").is_none());
    assert!(alternatives.get("api").is_none());
    assert_eq!(alternatives["alias"]["reasons"], json!(["same_account"]));
    for name in ["next", "other_route"] {
        assert_eq!(alternatives[name]["reasons"], json!([]));
    }
    assert_eq!(preview["eligible_groups"], json!(["second"]));

    fs::write(f.dir.path().join("backup.offline"), "").unwrap();
    let offline = handoff_forecast(&f);
    assert_eq!(offline["alternatives"].as_object().unwrap().len(), 1);
    assert_eq!(offline["eligible_groups"], json!([]));
    f.mission["allow_resources"] = json!(["review", "primary"]);
    assert_eq!(handoff_forecast(&f)["alternatives"], json!({}));
}

#[test]
fn forecast_rejects_reordered_mandatory_reviews() {
    let mut f = Fixture::mirrored_team();
    f.add_long_review();
    f.pool["resources"]["primary"]["context_bytes"] = json!(8192);
    f.pool["actions"]["next"]["readers"] = json!(["review", "long"]);
    f.mission["budget"] = json!(4);
    let preview = handoff_forecast(&f);
    assert_eq!(preview["reviews"], 2);
    assert_eq!(preview["eligible_groups"], json!([]));
    assert_eq!(
        preview["alternatives"]["next"]["reasons"],
        json!(["required_reviews"])
    );
}

#[test]
fn forecast_reports_the_missing_budget_in_units() {
    let mut f = Fixture::mirrored_team();
    f.pool["resources"]["review"]["units"] = json!(2);
    f.pool["resources"]["primary"]["units"] = json!(3);
    f.pool["resources"]["backup"]["units"] = json!(4);
    // Both teams fit in isolation. A useless answer of the primary consumes five units.
    fs::write(f.dir.path().join("primary"), REJECT).unwrap();
    f.mission["budget"] = json!(6);
    let preview = handoff_forecast(&f);
    assert_eq!(preview["first_units"], 5);
    assert_eq!(preview["eligible_groups"], json!([]));
    let next = &preview["alternatives"]["next"];
    assert_eq!(next["units"], 9);
    assert_eq!(next["extra_units"], 3);
    assert_eq!(next["reasons"], json!(["mission_budget"]));
    let actual = f.run(1);
    assert_eq!(actual["status"], "failed");
    assert_eq!(actual["units"], 5);
    assert_eq!(f.calls(), "review\nprimary\n");
}

#[test]
fn forecast_separates_shared_windows_from_post_stop_exhaustion() {
    for units in [1, 2] {
        let mut f = Fixture::mirrored_team();
        let grant = json!({"kind":"expires","limit":units,"expires_at":4102444800_u64});
        f.pool["windows"] = json!({"z":grant,"a":grant});
        f.pool["groups"]["first"]["windows"] = json!(["z", "a"]);
        f.pool["resources"]["primary"]["windows"] = json!(["a"]);
        f.pool["groups"]["second"]["windows"] = json!(["a"]);
        f.pool["resources"]["backup"]["windows"] = json!(["z"]);
        let preview = handoff_forecast(&f);
        assert_eq!(preview["eligible_groups"], json!([]));
        let next = &preview["alternatives"]["next"];
        assert_eq!(next["shares"], json!(["a", "z"]));
        let reasons = next["reasons"].as_array().unwrap();
        assert!(reasons.contains(&json!("shared_window")));
        assert_eq!(reasons.contains(&json!("capacity")), units == 1);
        // A shared grant is never an independent fallback. A second
        // funded call may still succeed after actual dispatch rechecks.
        let actual = f.run(if units == 1 { 1 } else { 0 });
        assert_eq!(actual["units"], units + 1);
        assert_eq!(actual["handoffs"], units - 1);
    }
}

#[test]
fn forecast_counts_the_readers_debit_against_a_standalone_successor() {
    let mut f = Fixture::new();
    f.pool["windows"] = json!({"grant":{"kind":"expires","limit":1,"expires_at":4102444800_u64}});
    f.pool["groups"]["cpu"]["windows"] = json!(["grant"]);
    f.pool["groups"]["second"]["windows"] = json!(["grant"]);
    let preview = handoff_forecast(&f);
    let next = &preview["alternatives"]["next"];
    // Both actions fit before the review. Only the reader and backup
    // share this grant, so the writer-to-writer intersection is empty.
    assert_eq!(next["shares"], json!([]));
    assert_eq!(next["reasons"], json!(["capacity"]));
    assert_eq!(preview["eligible_groups"], json!([]));
    let actual = f.run(1);
    assert_eq!(actual["units"], 2);
    assert_eq!(f.calls(), "review\nprimary\n");
}

#[test]
fn forecast_rechecks_reader_expiry_and_backup_meter_freshness_without_polling() {
    let mut f = Fixture::mirrored_team();
    let at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    f.pool["groups"]["cpu"]["expires_at"] = json!(at + 600);
    f.pool["groups"]["first"]["expires_at"] = json!(at + 1200);
    f.pool["windows"] = json!({"meter":{"kind":"observed","limit":10,"max_age_seconds":120}});
    f.pool["groups"]["second"]["windows"] = json!(["meter"]);
    let polls = f.dir.path().join("polls");
    // Only a reading from after the start of its collector counts.
    let poll = format!(
        r#"echo poll >> "$0"; echo '{{"version":1,"observed_at":'$(date +%s)',"windows":{{"meter":{{"remaining_bps":10000,"reset_at":{}}}}}}}'"#,
        at + 3600
    );
    f.pool["collectors"] = json!({"sample":{"windows":["meter"],
        "command":["sh","-c",poll,polls]}});
    let usage = f.cli(&["usage", "--refresh"], 0);
    let read = usage["windows"]["meter"]["observed_at"].as_u64().unwrap();
    let path = f.dir.path().join(".spool/capacity.json");
    let ledger = fs::read(&path).unwrap();
    let preview = handoff_forecast(&f);
    assert_eq!(preview["recheck_by"], read + 120);
    assert_eq!(preview["alternatives"]["next"]["recheck_by"], read + 120);
    // A backup that cannot be funded still reports its own horizon,
    // but the earliest applicable change is now the reader's expiry.
    f.mission["budget"] = json!(2);
    let limited = handoff_forecast(&f);
    assert_eq!(limited["eligible_groups"], json!([]));
    assert_eq!(limited["recheck_by"], at + 600);
    assert_eq!(limited["alternatives"]["next"]["recheck_by"], read + 120);
    assert_eq!(fs::read(path).unwrap(), ledger);
    assert_eq!(fs::read_to_string(polls).unwrap(), "poll\n");
}

#[test]
fn queue_allows_a_fresh_review_for_the_backup_after_primary_exhaustion() {
    for stopped in [false, true] {
        let mut f = Fixture::fresh_retry();
        if stopped {
            f.pool["groups"]["first"]["limit"] = json!(20);
            f.mission["budget"] = json!(5);
            fs::write(f.dir.path().join("primary"), "stop").unwrap();
            fs::write(f.dir.path().join("backup"), "wrong").unwrap();
        }
        f.cli(&["queue", "add", "mission.json", "--id", "retry"], 0);
        let work = ["queue", "work", "--all-in", "--live"];
        f.cli(&work, 0);
        let job = f.cli(&["queue", "status", "retry"], 0);
        assert_eq!(job["status"], "verified", "{job}");
        assert_eq!(job["action"], "team");
        assert_eq!(job["writer"], "backup");
        assert_eq!(job["handoffs"], if stopped { 2 } else { 1 });
        assert_eq!(job["units"], f.mission["budget"]);
        assert!(f.invoke(&["queue", "patch", "retry"], 0).contains("+fixed"));
        assert_eq!(f.cli(&work, 0)["finished"], 0);
        assert_eq!(
            f.calls(),
            if stopped {
                "review\nprimary\nbackup\nreview\nbackup\n"
            } else {
                "review\nprimary\nreview\nbackup\n"
            }
        );
        let usage = f.cli(&["usage"], 0);
        assert_eq!(
            usage["spent"],
            json!({"cpu":2,"first":1,"second":if stopped {2} else {1}})
        );
        assert_eq!(usage["pending"], json!({}));
    }
}

#[test]
fn in_flight_retry_projects_the_backup_without_charging_it() {
    let mut f = Fixture::fresh_retry();
    f.pool["groups"]["second"]["limit"] = json!(1);
    f.mission["timeout_ms"] = json!(20000);
    let root = f.dir.path();
    let mut other = f.mission.clone();
    other["allow_resources"] = json!(["review", "backup"]);
    other["goal"] = json!("other repair");
    fs::write(root.join("competitor.json"), other.to_string()).unwrap();
    fs::write(root.join("binary"), env!("CARGO_BIN_EXE_spool")).unwrap();
    f.cli(&["queue", "add", "mission.json", "--id", "first"], 0);
    let work = f.cli(&["queue", "work", "--all-in", "--live", "--jobs", "2"], 0);
    assert_eq!(
        fs::read_to_string(root.join("contender")).unwrap(),
        "blocked"
    );
    let ledger: Value = serde_json::from_slice(&fs::read(root.join("inflight")).unwrap()).unwrap();
    assert_eq!(ledger["pending"]["q-first"]["role"], "reader");
    assert_eq!(ledger["spent"], json!({"cpu":2,"first":1}));
    assert_eq!(work["counts"], json!({"verified":1,"blocked":1}), "{work}");
    assert_eq!(f.cli(&["queue", "status", "first"], 0)["writer"], "backup");
    assert_eq!(f.calls(), "review\nprimary\nreview\nbackup\n");
    assert_eq!(f.cli(&["usage"], 0)["spent"]["second"], 1);
}

#[test]
fn an_offline_shared_reader_is_probed_just_once_for_multiple_successors() {
    let mut f = Fixture::fresh_retry();
    f.pool["resources"]["third"] = f.pool["resources"]["backup"].clone();
    f.pool["resources"]["third"]["command"][4] = json!("third");
    f.pool["actions"]["z"] = json!({"writer":"third","readers":["review"]});
    let root = f.dir.path();
    fs::write(root.join("drop-review"), "").unwrap();
    let got = f.run(1);
    assert_eq!(got["status"], "paused");
    assert_eq!(f.calls(), "review\nprimary\n");
    let log = fs::read_to_string(root.join("probes")).unwrap();
    assert_eq!(log.lines().filter(|v| *v == "review").count(), 1);
    assert!(!log.lines().any(|v| matches!(v, "primary" | "third")));
    fs::remove_file(root.join("review.offline")).unwrap();
    assert_eq!(f.resume(0)["status"], "verified");
}

#[test]
fn an_offline_writer_of_a_team_and_a_solo_action_is_probed_just_once() {
    let mut f = Fixture::fresh_retry();
    f.pool["resources"]["cash"]["group"] = json!("second");
    f.pool["actions"]["next"]["writer"] = json!("cash");
    f.pool["actions"]["solo"] = json!({"writer":"cash"});
    let root = f.dir.path();
    fs::write(root.join("cash"), "fixed").unwrap();
    // It is there for the plan and gone when the second attempt needs it.
    fs::write(root.join("drop-cash"), "").unwrap();
    assert_eq!(f.run(1)["status"], "paused");
    fs::write(root.join("probes"), "").unwrap();
    assert_eq!(f.resume(1)["status"], "paused");
    let log = fs::read_to_string(root.join("probes")).unwrap();
    assert_eq!(log.lines().filter(|v| *v == "cash").count(), 1);
    assert_eq!(f.calls(), "review\nprimary\n");
    fs::remove_file(root.join("cash.offline")).unwrap();
    let done = f.resume(0);
    assert_eq!(done["status"], "verified");
    assert_eq!(done["units"], 4);
    assert_eq!(f.calls(), "review\nprimary\nreview\ncash\n");
}

#[test]
fn fresh_review_waits_for_a_live_backup_that_can_cover_the_remaining_budget() {
    let mut f = Fixture::fresh_retry();
    f.pool["resources"]["primary"]["units"] = json!(2);
    f.pool["groups"]["first"]["limit"] = json!(2);
    f.mission["budget"] = json!(5);
    let offline = f.dir.path().join("backup.offline");
    fs::write(&offline, "").unwrap();
    let paused = f.run(1);
    assert_eq!(paused["status"], "paused");
    assert_eq!(paused["units"], 3);
    assert_eq!(paused["handoffs"], 0);
    assert_eq!(f.calls(), "review\nprimary\n");
    fs::remove_file(offline).unwrap();
    let done = f.resume(0);
    assert_eq!(done["status"], "verified");
    assert_eq!(done["units"], 5);
    assert_eq!(f.resume(0), done);
    assert_eq!(f.calls(), "review\nprimary\nreview\nbackup\n");
}

#[test]
fn a_missing_api_grant_on_resume_cannot_retire_an_unfinished_review() {
    let mut f = Fixture::mirrored_team();
    f.mission["allow_resources"] = json!(["review", "primary"]);
    f.pool["groups"]["first"]["billing"] = json!("api");
    f.pool["windows"] = json!({"short":{"kind":"periodic","limit":1,"seconds":1}});
    f.pool["groups"]["cpu"]["windows"] = json!(["short"]);
    fs::write(f.dir.path().join("review"), "stop").unwrap();
    fs::write(f.dir.path().join("primary"), "fixed").unwrap();
    let granted = |op, code| {
        f.cli(
            &[
                op,
                "mission.json",
                "--id",
                "live",
                "--live",
                "--all-in",
                "--allow",
                "api",
            ],
            code,
        )
    };
    let paused = granted("run", 1);
    assert_eq!(paused["status"], "paused");
    assert_eq!(paused["units"], 1);
    fs::remove_file(f.dir.path().join("review")).unwrap();
    next_second();
    // The reader recovered, but paying it still requires a permitted writer.
    assert_eq!(f.resume(1), paused);
    assert_eq!(f.calls(), "review\n");
    let done = granted("resume", 0);
    assert_eq!(done["status"], "verified");
    assert_eq!(done["units"], 3);
    assert_eq!(f.calls(), "review\nreview\nprimary\n");
}

#[test]
fn a_missing_api_grant_on_resume_cannot_retire_a_planned_backup() {
    let mut f = Fixture::new();
    f.mission["allow_resources"] = json!(["review", "primary", "cash"]);
    f.mission["attempts"] = json!(1);
    let root = f.dir.path();
    fs::write(root.join("primary"), REJECT).unwrap();
    fs::write(root.join("cash"), "fixed").unwrap();
    // The backup is there for the plan and gone at the handoff.
    fs::write(root.join("drop-cash"), "").unwrap();
    let granted = |op, code| {
        f.cli(
            &[
                op,
                "mission.json",
                "--id",
                "live",
                "--live",
                "--all-in",
                "--allow",
                "api",
            ],
            code,
        )
    };
    let paused = granted("run", 1);
    assert_eq!(paused["status"], "paused");
    assert_eq!(paused["units"], 2);
    fs::remove_file(root.join("cash.offline")).unwrap();
    // Without the grant nothing is sent, but the job can still go on.
    assert_eq!(f.resume(1), paused);
    assert_eq!(f.calls(), "review\nprimary\n");
    let done = granted("resume", 0);
    assert_eq!(done["status"], "verified");
    assert_eq!(done["writer"], "cash");
    assert_eq!(done["units"], 3);
    assert_eq!(f.calls(), "review\nprimary\ncash\n");
}

#[test]
fn a_live_backup_without_probe_support_cannot_keep_an_exhausted_route_paused() {
    for fresh in [false, true] {
        let mut f = if fresh {
            Fixture::fresh_retry()
        } else {
            Fixture::mirrored_team()
        };
        f.pool["groups"]["first"]["limit"] = json!(1);
        f.pool["resources"]["backup"]["probe"] = json!(false);
        let out = f.run(1);
        assert_eq!(out["status"], "failed", "fresh review needed: {fresh}");
        assert_eq!(out["units"], 2);
        assert!(
            f.invoke(&["trace", "live"], 0)
                .contains("capacity_exhausted")
        );
        assert_eq!(f.resume(1), out);
        assert_eq!(f.calls(), "review\nprimary\n");
    }
    // Offline mode can still use a worker that has no probe protocol.
    let mut f = Fixture::fresh_retry();
    f.pool["resources"]["backup"]["probe"] = json!(false);
    let out = f.cli(&["run", "mission.json", "--id", "test", "--all-in"], 0);
    assert_eq!(out["status"], "verified");
    assert_eq!(f.calls(), "review\nprimary\nreview\nbackup\n");
}

#[test]
fn fresh_review_cannot_be_funded_by_an_ineligible_backup() {
    for case in ["identity", "budget", "cap", "shared", "scope"] {
        let mut f = Fixture::fresh_retry();
        match case {
            "identity" => {
                f.pool["resources"]["other-review"] = f.pool["resources"]["review"].clone();
                f.pool["actions"]["next"]["readers"] = json!(["other-review"]);
            }
            "budget" => f.pool["resources"]["backup"]["units"] = json!(2),
            "cap" => f.pool["actions"]["next"]["max_attempts"] = json!(1),
            "shared" => {
                // The reviewer alone fits, but the complete pair cannot fit.
                f.pool["resources"]["backup"]["group"] = json!("cpu");
                f.pool["groups"]["cpu"]["limit"] = json!(2);
            }
            _ => f.mission["allow_resources"] = json!(["review", "primary"]),
        }
        let out = f.run(1);
        assert_eq!(out["status"], "failed", "{case}");
        assert_eq!(out["units"], 2, "{case}");
        assert_eq!(f.resume(1), out);
        assert_eq!(f.calls(), "review\nprimary\n", "{case}");
    }
}

#[test]
fn an_unaffordable_incomplete_team_reports_budget_exhausted_after_solo_rejection() {
    let mut f = Fixture::interrupted_team("edit");
    f.pool["resources"]["primary"]["units"] = json!(2);
    f.pool["resources"]["backup"]["units"] = json!(1);
    f.mission["budget"] = json!(3);
    f.mission["attempts"] = json!(1);
    f.pool["actions"].as_object_mut().unwrap().remove("solo");
    fs::write(f.dir.path().join("backup"), "edit").unwrap();
    let out = f.run(1);
    assert_eq!(out["status"], "failed");
    assert_eq!(out["units"], 2);
    assert!(f.invoke(&["trace", "live"], 0).contains("budget_exhausted"));
    assert_eq!(f.resume(1), out);
    assert_eq!(f.calls(), "review\nbackup\n");
}

#[test]
fn an_unaffordable_backup_reports_budget_exhausted_after_solo_rejection() {
    let mut f = Fixture::repeated_solo();
    f.pool["resources"]["backup"]["units"] = json!(2);
    f.mission["attempts"] = json!(1);
    f.mission["budget"] = json!(2);
    fs::write(f.dir.path().join("primary"), "edit").unwrap();
    let out = f.run(1);
    assert_eq!(out["status"], "failed");
    assert_eq!(out["units"], 1);
    assert!(f.invoke(&["trace", "live"], 0).contains("budget_exhausted"));
    assert_eq!(f.resume(1), out);
    assert_eq!(f.calls(), "primary\n");
}

#[test]
fn a_missing_api_grant_on_a_reader_cannot_abort_resume() {
    let mut f = Fixture::mirrored_team();
    f.mission["allow_resources"] = json!(["review", "primary"]);
    f.pool["resources"]["review"]["group"] = json!("other");
    f.pool["windows"] = json!({"short":{"kind":"periodic","limit":1,"seconds":1}});
    f.pool["groups"]["other"]["windows"] = json!(["short"]);
    fs::write(f.dir.path().join("review"), "stop").unwrap();
    fs::write(f.dir.path().join("primary"), "fixed").unwrap();
    let granted = |op, code| {
        f.cli(
            &[
                op,
                "mission.json",
                "--id",
                "live",
                "--live",
                "--all-in",
                "--allow",
                "api",
            ],
            code,
        )
    };
    let paused = granted("run", 1);
    assert_eq!(paused["status"], "paused");
    assert_eq!(paused["units"], 1);
    fs::remove_file(f.dir.path().join("review")).unwrap();
    next_second();
    assert_eq!(f.resume(1), paused);
    assert_eq!(f.calls(), "review\n");
    let done = granted("resume", 0);
    assert_eq!(done["status"], "verified");
    assert_eq!(done["units"], 3);
    assert_eq!(f.calls(), "review\nreview\nprimary\n");
}
