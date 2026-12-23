//! Retry evidence must come from completed checks on two distinct jobs.
//! All commands, including readiness probes, are local test doubles.
#[path = "support/worker.rs"]
mod worker;

use serde_json::{Value, json};
use std::{fs, process::Command};

const LEARN: &[&str] = &["--all-in", "--learn", "--live"];
const CHECK: &str = r#"
name=${1:-code}
here=$(cd "${0%/*}" && pwd -P)
[ -z "$2" ] || [ "$2" = "$here/$name" ] || exit 3
read -r body < "$name"
[ "$body" != fixed ] || exit 0
ids=repair
if [ "$body" = PRIVATE_wrong ]; then
    read -r ids < case
    read -r calls < "$here/calls"
    case $calls in *aa) ids=${ids#*/};; *) ids=${ids%/*};; esac
fi
IFS=,
for id in $ids; do
    # Simulate diagnostics arriving in different orders across attempts and files.
    if [ "$name" = bravo ]; then all="\"$id\",$all"; else all="$all\"$id\","; fi
done
echo "{\"version\":1,\"failed\":[${all%,}]}"
exit 1
"#;
const SCRIPT: &str = r#"
import json, sys
from pathlib import Path
root, role = Path(__file__).parent, sys.argv[1]
def selected(case, name, repeated):
    # As the check gives them.
    ids = case.split('/')[-1 if repeated else 0].split(',')
    return ids[::-1] if name == 'bravo' else ids

request = json.load(sys.stdin)
assert request['role'] == 'writer'
name, = request['writable']
with (root/'calls').open('a') as log:
    log.write(role)
if role == 'a':
    edit = 'PRIVATE_wrong'
    if 'self-correct' in request['goal'] and json.loads(request['feedback'])['stage'] == 'retry':
        edit = 'fixed'
else:
    feedback = json.loads(request['feedback'])
    assert feedback['stage'] == 'retry'
    assert feedback['previous_edits'][name] == 'PRIVATE_wrong'
    # Learning may ignore order, but the worker must see the latest wire order.
    ids = selected(request['files']['case'], name, (root/'calls').read_text().endswith('aab'))
    texts = dict(repair='PRIVATE_hint', other='PRIVATE_other', third='PRIVATE_third')
    assert feedback['hints'] == [texts[key] for key in ids]
    edit = 'PRIVATE_worse' if 'counter' in request['goal'] else 'fixed'
print(json.dumps(dict(brief='PRIVATE_brief',edits={name:edit})))
"#;

struct Fixture {
    root: tempfile::TempDir,
    pool: Value,
    mission: Value,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let script = root.path().join("worker.py");
        fs::write(&script, SCRIPT).unwrap();
        fs::write(root.path().join("code"), "PRIVATE_original").unwrap();
        fs::write(root.path().join("case"), "repair").unwrap();
        let check = root.path().join("check.sh");
        fs::write(&check, CHECK).unwrap();
        let worker = |name| {
            json!({"command":worker::command(&script, &[name]),"group":name,
            "units":1,"context_bytes":8192,"probe":true})
        };
        let group = json!({"billing":"local","slots":1,"limit":100});
        let pool = json!({"version":1,"default":"a","groups":{"a":group,"b":group},
            "resources":{"a":worker("a"),"b":worker("b")},
            "actions":{"a":{"writer":"a"},"b":{"writer":"b"}}});
        let mission = json!({"version":1,"root":".","family":"repair","timeout_ms":5000,
            "files":["code","case"],"writable":["code"],"verify":["sh",check],"verify_files":[check],
            "verify_hints":{"repair":"PRIVATE_hint","other":"PRIVATE_other"}});
        Self {
            root,
            pool,
            mission,
        }
    }

    fn output(&self, args: &[&str], code: i32) -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(self.root.path())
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
        serde_json::from_str(&self.output(args, code)).unwrap()
    }

    fn first_check(&self, id: &str) -> Value {
        self.output(&["trace", &format!("q-{id}")], 0)
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .find(|e| e["event"] == "check" && e["detail"]["step"] == 1)
            .unwrap()["detail"]
            .clone()
    }

    fn prepare(&self, goal: &str, attempts: u8) {
        let root = self.root.path();
        let mut mission = self.mission.clone();
        mission["goal"] = json!(format!("PRIVATE_{goal}"));
        mission["attempts"] = json!(attempts);
        mission["budget"] = json!(attempts);
        fs::write(root.join("mission.json"), mission.to_string()).unwrap();
        fs::write(root.join("pool.json"), self.pool.to_string()).unwrap();
        fs::write(root.join("calls"), "").unwrap();
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.root.path().join("calls")).unwrap()
    }

    fn job(&self, id: &str, goal: &str, attempts: u8, flags: &[&str], expected: &str) {
        self.prepare(goal, attempts);
        self.cli(&["queue", "add", "mission.json", "--id", id], 0);
        let mut args = vec!["queue", "work", "--jobs", "1"];
        args.extend_from_slice(flags);
        let result = self.cli(&args, 0);
        assert_eq!(result["finished"], 1, "{id}: {result}");
        let row = self.cli(&["queue", "status", id], 0);
        assert_eq!(self.calls(), expected, "{id}: {row}");
        assert_eq!(row["action"], "a");
        assert_eq!(row["pending"], false);
        assert_eq!(row["units"], expected.len());
        let mixed = expected.contains('b');
        if mixed {
            assert_eq!(
                row["writer"],
                if expected.ends_with('b') { "b" } else { "a" }
            );
            assert_eq!(row["handoffs"], 1);
            assert_eq!(row["evidence_recorded"], false);
            let recorded = flags.contains(&"--learn") && (expected == "aab" || goal == "counter");
            assert_eq!(row["recovery_recorded"] == true, recorded, "{id}: {row}");
        }
        assert_eq!(
            row["status"],
            if (mixed && goal != "counter") || goal == "self-correct" {
                "verified"
            } else {
                "failed"
            }
        );
    }

    fn train(&self) {
        self.job("one", "one", 3, LEARN, "aab");
        self.job("two", "two", 3, LEARN, "aab");
    }

    fn discovery() -> Self {
        let mut f = Self::new();
        let root = f.root.path();
        let files = ["alpha", "bravo", "charlie"];
        for name in files {
            fs::write(root.join(name), format!("PRIVATE_{name}")).unwrap();
        }
        fs::write(root.join("context"), "PRIVATE_context").unwrap();
        f.mission["files"] = json!(["alpha", "bravo", "charlie", "case", "context"]);
        f.mission["writable"] = json!(files);
        f.mission["verify"]
            .as_array_mut()
            .unwrap()
            .extend([json!("{file}"), json!("{original}")]);
        f.prepare("discovery", 3);
        let profile =
            json!({"version":1,"mission":"mission.json","max_jobs":8,"budget":24,"backlog":3});
        fs::write(root.join("profile.json"), profile.to_string()).unwrap();
        f
    }

    fn feed(&self, id: &str) -> Value {
        let mut args = vec![
            "queue",
            "work",
            "--jobs",
            "1",
            "--discover",
            "profile.json",
            "--campaign",
            id,
        ];
        args.extend_from_slice(LEARN);
        self.cli(&args, 0)
    }
}

#[test]
fn discovery_learns_across_files_without_rechecking_or_replaying_finished_jobs() {
    let f = Fixture::discovery();
    // Bravo emits the same two diagnostics in the opposite order.
    fs::write(f.root.path().join("case"), "repair,other").unwrap();
    let result = f.feed("scan");
    assert_eq!(result["counts"], json!({"verified":3}), "{result}");
    assert_eq!(f.calls(), "aabaabab");
    assert_eq!(result["units"], 8);
    let jobs = result["discovery"]["added"].as_array().unwrap();
    assert_eq!(jobs.len(), 3);
    for (n, job) in jobs.iter().enumerate() {
        let id = job.as_str().unwrap();
        let row = f.cli(&["queue", "status", id], 0);
        assert_eq!(row["recovery_recorded"] == true, n < 2);
        let first = f.first_check(id);
        if n < 2 {
            assert!(first.get("retry").is_none());
        } else {
            assert_eq!(first["retry"]["action"], "b");
            assert_eq!(first["retry"]["recoveries"], 2);
        }
    }
    assert_eq!(f.feed("scan")["finished"], 0);
    let history = fs::read_to_string(f.root.path().join(".spool/recovery/outcomes.json")).unwrap();
    for private in ["PRIVATE_", "scan", "charlie", "profile.json"] {
        assert!(!history.contains(private));
    }
}

#[test]
fn discovery_separates_campaigns_permissions_and_read_only_context() {
    let f = Fixture::discovery();
    let root = f.root.path();
    fs::write(root.join("charlie"), "fixed").unwrap();
    assert_eq!(f.feed("scan")["finished"], 2);
    assert_eq!(f.calls(), "aabaab");
    for name in ["alpha", "bravo"] {
        fs::write(root.join(name), "fixed").unwrap();
    }
    // The two campaigns have the very same template and profile digest.
    for (id, revision, expected) in [
        ("other", "foreign", "aab"),
        ("scan", "permission", "aab"),
        ("scan", "context", "aab"),
        ("scan", "matching", "ab"),
    ] {
        f.prepare("discovery", 3);
        fs::write(root.join("charlie"), revision).unwrap();
        fs::write(
            root.join("context"),
            if revision == "context" {
                "new"
            } else {
                "PRIVATE_context"
            },
        )
        .unwrap();
        let mut args = vec!["queue", "work", "--feed"];
        let profile = format!("{id}=profile.json");
        args.push(&profile);
        args.extend_from_slice(LEARN);
        if revision == "permission" {
            args.extend(["--allow", "ssh"]);
        }
        assert_eq!(f.cli(&args, 0)["finished"], 1);
        assert_eq!(f.calls(), expected, "{revision}");
    }
    fs::write(
        root.join("check.sh"),
        format!("{CHECK}\n# checker changed\n"),
    )
    .unwrap();
    f.output(&["queue", "discover", "profile.json", "--id", "scan"], 2);
}

#[test]
fn distinct_whole_templates_with_the_same_hint_cannot_pool_recoveries() {
    let f = Fixture::new();
    f.prepare("same", 3);
    let root = f.root.path();
    let names = ["alpha", "bravo", "charlie"];
    let paths = names.map(|name| {
        fs::write(root.join(name), name).unwrap();
        let mut m: Value =
            serde_json::from_slice(&fs::read(root.join("mission.json")).unwrap()).unwrap();
        m["files"] = json!([name, "case"]);
        m["writable"] = json!([name]);
        m["verify"].as_array_mut().unwrap().push(json!(name));
        let path = format!("{name}.json");
        fs::write(root.join(&path), m.to_string()).unwrap();
        path
    });
    let profile = json!({"version":1,"missions":paths,"max_jobs":3,"budget":9,"backlog":3});
    fs::write(root.join("profile.json"), profile.to_string()).unwrap();
    assert_eq!(f.feed("scan")["counts"], json!({"verified":3}));
    assert_eq!(f.calls(), "aabaabaab");
}

#[test]
fn changed_grants_and_sources_cannot_spend_or_supply_evidence() {
    let f = Fixture::discovery();
    let root = f.root.path();
    let result = f.cli(&["queue", "discover", "profile.json", "--id", "scan"], 0);
    let jobs = result["added"].as_array().unwrap();
    let dir = |i: usize| {
        root.join(".spool/queue/jobs")
            .join(jobs[i].as_str().unwrap())
    };
    let path = dir(0).join("grant.json");
    let mut grant: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    grant["target"] = json!("0".repeat(64));
    fs::write(path, grant.to_string()).unwrap();
    fs::write(root.join("bravo"), "stale").unwrap();
    // Pre-upgrade receipts have no grant digest and retain their original binding.
    let legacy = dir(2).join("receipt.json");
    let mut receipt: Value = serde_json::from_slice(&fs::read(&legacy).unwrap()).unwrap();
    assert!(
        receipt
            .as_object_mut()
            .unwrap()
            .remove("grant_sha256")
            .is_some()
    );
    fs::write(legacy, receipt.to_string()).unwrap();
    let result = f.cli(
        &[
            "queue", "work", "--jobs", "1", "--live", "--learn", "--all-in",
        ],
        0,
    );
    assert_eq!(result["counts"], json!({"held":2,"verified":1}));
    assert_eq!(f.calls(), "aab");
    f.output(&["queue", "discover", "profile.json", "--id", "scan"], 2);
}

#[test]
fn two_checked_recoveries_save_one_dispatch_on_a_new_job() {
    let f = Fixture::new();
    f.train();
    let history = f.root.path().join(".spool/recovery/outcomes.json");
    let before = fs::read_to_string(&history).unwrap();
    assert!(!before.contains("PRIVATE_"));
    f.job("three", "three", 2, LEARN, "ab");
    let check = f.first_check("three");
    assert_eq!(check["passed"], false);
    let retry = &check["retry"];
    assert_eq!(retry["action"], "b");
    assert_eq!(retry["recoveries"], 2);
    let sha = retry["history_sha256"].as_str().unwrap();
    assert_eq!(sha.len(), 64);
    assert!(sha.bytes().all(|b| b.is_ascii_hexdigit()));
    // An accelerated success is not independent evidence for its own rule.
    assert_eq!(fs::read_to_string(history).unwrap(), before);
    let usage = f.cli(&["usage"], 0);
    assert_eq!(usage["spent"], json!({"a":5,"b":3}));
    assert_eq!(usage["pending"], json!({}));
    let report = f.cli(&["queue", "work", "--all-in", "--learn", "--live"], 0);
    assert_eq!(report["finished"], 0);
    assert_eq!(f.calls(), "ab");
}

#[test]
fn reordered_hint_sets_share_retry_evidence_without_reordering_feedback() {
    let mut f = Fixture::new();
    f.mission["verify_hints"]["third"] = json!("PRIVATE_third");
    let case = f.root.path().join("case");
    fs::write(&case, "repair,other/other,repair").unwrap();
    f.job("one", "one", 3, LEARN, "aab");
    fs::write(&case, "other,repair/repair,other").unwrap();
    f.job("two", "two", 3, LEARN, "aab");

    fs::write(&case, "repair,third").unwrap();
    f.job("different", "different", 2, LEARN, "aa");
    assert!(f.first_check("different").get("retry").is_none());
    fs::write(case, "repair,other").unwrap();
    f.job("three", "three", 2, LEARN, "ab");
    assert_eq!(f.first_check("three")["retry"]["recoveries"], 2);
}

#[test]
fn different_hint_sets_on_the_same_edit_are_not_a_recovery() {
    let mut f = Fixture::new();
    f.mission["verify_hints"]["third"] = json!("PRIVATE_third");
    fs::write(f.root.path().join("case"), "repair,other/repair,third").unwrap();
    f.prepare("changed", 3);
    f.cli(&["queue", "add", "mission.json", "--id", "changed"], 0);
    f.cli(&["queue", "work", "--all-in", "--learn", "--live"], 0);
    let row = f.cli(&["queue", "status", "changed"], 0);
    assert_eq!(f.calls(), "aab");
    assert_eq!(row["status"], "verified");
    assert_ne!(row["recovery_recorded"], true);
    assert!(!f.root.path().join(".spool/recovery/outcomes.json").exists());
}

#[test]
fn resubmitting_identical_work_does_not_manufacture_a_second_win() {
    let f = Fixture::new();
    f.job("one", "same", 3, LEARN, "aab");
    f.job("renamed", "same", 3, LEARN, "aab");
    f.job("cold", "cold", 2, LEARN, "aa");
}

#[test]
fn a_checked_loss_by_the_successor_prevents_a_preference() {
    let f = Fixture::new();
    f.job("counter", "counter", 3, LEARN, "aab");
    f.train();
    f.job("contested", "contested", 2, LEARN, "aa");
}

#[test]
fn a_loss_by_another_backup_does_not_block_a_proven_successor() {
    let mut f = Fixture::new();
    let script = f.root.path().join("worker.py");
    let mut backup = f.pool["resources"]["b"].clone();
    backup["command"] = json!(worker::command(&script, &["c"]));
    backup["group"] = json!("c");
    f.pool["resources"]["c"] = backup;
    f.pool["groups"]["c"] = f.pool["groups"]["b"].clone();
    f.pool["actions"]["c"] = json!({"writer":"c"});

    f.mission["allow_resources"] = json!(["a", "c"]);
    f.prepare("counter", 3);
    f.cli(&["queue", "add", "mission.json", "--id", "counter"], 0);
    f.cli(&["queue", "work", "--all-in", "--learn", "--live"], 0);
    let row = f.cli(&["queue", "status", "counter"], 0);
    assert_eq!(f.calls(), "aac");
    assert_eq!(row["status"], "failed");
    assert_eq!(row["recovery_recorded"], true);

    f.mission["allow_resources"] = json!(["a", "b"]);
    f.train();
    f.job("three", "three", 2, LEARN, "ab");
    assert_eq!(f.first_check("three")["retry"]["action"], "b");
}

#[test]
fn a_failed_backup_counts_even_when_the_first_writer_failed_differently() {
    let mut f = Fixture::new();
    f.mission["verify_hints"]["third"] = json!("PRIVATE_third");
    let case = f.root.path().join("case");
    fs::write(&case, "repair,other/repair,third").unwrap();
    f.job("counter", "counter", 3, LEARN, "aab");
    fs::write(case, "repair,other").unwrap();
    f.train();
    f.job("contested", "contested", 2, LEARN, "aa");
    assert!(f.first_check("contested").get("retry").is_none());
}

#[test]
fn losing_an_accelerated_retry_withdraws_the_preference() {
    let f = Fixture::new();
    f.train();
    f.job("loss", "counter", 2, LEARN, "ab");
    assert_eq!(f.first_check("loss")["retry"]["action"], "b");
    f.job("later", "later", 2, LEARN, "aa");
    assert!(f.first_check("later").get("retry").is_none());
}

#[test]
fn returning_to_the_first_writer_does_not_hide_a_failed_accelerated_retry() {
    let f = Fixture::new();
    f.train();
    f.job("three", "counter", 3, LEARN, "aba");
    assert_eq!(f.first_check("three")["retry"]["action"], "b");
    f.job("later", "later", 2, LEARN, "aa");
    assert!(f.first_check("later").get("retry").is_none());
}

#[test]
fn a_self_correction_is_evidence_for_letting_the_original_writer_retry() {
    let mut f = Fixture::new();
    f.train();
    f.mission["allow_resources"] = json!(["a"]);
    f.job("corrected", "self-correct", 2, LEARN, "aa");
    let row = f.cli(&["queue", "status", "corrected"], 0);
    assert_eq!(row["evidence_recorded"], true);
    assert_eq!(row["recovery_recorded"], true);
    f.mission["allow_resources"] = json!([]);
    f.job("later", "later", 2, LEARN, "aa");
    assert!(f.first_check("later").get("retry").is_none());
}

#[test]
fn corrupt_recovery_history_cannot_authorize_an_accelerated_retry() {
    let f = Fixture::new();
    f.train();
    let path = f.root.path().join(".spool/recovery/outcomes.json");
    let mut snapshot: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    // Keep valid rows and a well-formed but incorrect snapshot digest.
    snapshot["digest"] = json!("0".repeat(64));
    let damaged = snapshot.to_string();
    fs::write(&path, &damaged).unwrap();
    f.job("later", "later", 2, LEARN, "aa");
    assert!(f.first_check("later").get("retry").is_none());
    assert_eq!(fs::read_to_string(path).unwrap(), damaged);
}

#[test]
fn damaged_history_is_set_aside_so_new_recoveries_can_be_learned() {
    let f = Fixture::new();
    f.train();
    let dir = f.root.path().join(".spool/recovery");
    let path = dir.join("outcomes.json");
    let mut damaged = fs::read(&path).unwrap();
    damaged.truncate(damaged.len() / 2);
    fs::write(&path, &damaged).unwrap();
    f.job("three", "three", 3, LEARN, "aab");
    assert_eq!(fs::read(dir.join("damaged.json")).unwrap(), damaged);
    // The damaged rows no longer count, so a second new recovery is needed.
    f.job("four", "four", 3, LEARN, "aab");
    f.job("five", "five", 2, LEARN, "ab");
    assert_eq!(f.first_check("five")["retry"]["recoveries"], 2);
}

#[test]
fn damaging_history_again_keeps_the_copy_already_set_aside() {
    let f = Fixture::new();
    f.job("one", "one", 3, LEARN, "aab");
    let dir = f.root.path().join(".spool/recovery");
    let path = dir.join("outcomes.json");
    fs::write(&path, "first").unwrap();
    f.job("two", "two", 3, LEARN, "aab");
    fs::write(&path, "second").unwrap();
    f.job("three", "three", 3, LEARN, "aab");
    let kept = |name: &str| fs::read_to_string(dir.join(name)).unwrap();
    assert_eq!(kept("damaged.json"), "first");
    assert_eq!(kept("damaged-2.json"), "second");
}

#[test]
fn a_linked_history_folder_is_neither_read_nor_written() {
    let f = Fixture::new();
    f.train();
    let dir = f.root.path().join(".spool/recovery");
    let elsewhere = f.root.path().join("elsewhere");
    fs::rename(&dir, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &dir).unwrap();
    let history = elsewhere.join("outcomes.json");
    let before = fs::read_to_string(&history).unwrap();
    f.job("later", "later", 2, LEARN, "aa");
    assert!(f.first_check("later").get("retry").is_none());

    f.prepare("linked", 3);
    f.cli(&["queue", "add", "mission.json", "--id", "linked"], 0);
    f.cli(&["queue", "work", "--all-in", "--learn", "--live"], 0);
    let row = f.cli(&["queue", "status", "linked"], 0);
    assert_eq!(f.calls(), "aab");
    assert_eq!(row["status"], "verified");
    assert_ne!(row["recovery_recorded"], true);
    assert_eq!(fs::read_to_string(history).unwrap(), before);
}

#[test]
fn a_rejected_recovery_window_is_named_on_the_command_line() {
    let mut f = Fixture::new();
    f.prepare("window", 1);
    let text = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(f.root.path())
            .args(args)
            .output()
            .unwrap();
        String::from_utf8([out.stdout, out.stderr].concat()).unwrap()
    };
    let help = text(&["queue", "work", "--help"]);
    let named = help
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .filter(|word| word.starts_with("--"))
        .filter(|flag| {
            ["recover", "return", "rolling"]
                .iter()
                .any(|s| flag.contains(s))
        })
        .find(|&flag| {
            text(&["queue", "work", "--all-in", "--live", flag, "wek"])
                .contains("not wek; this pool has none that can recover")
        });
    let flag = named.unwrap_or_else(|| panic!("{help}"));
    // A subscription shares its window with a local account.
    f.pool["windows"] = json!({"week":{"kind":"observed","limit":100,"max_age_seconds":90}});
    f.pool["collectors"] = json!({"reader":{"command":["usage"],"windows":["week"]}});
    f.pool["groups"]["a"]["billing"] = json!("subscription");
    for name in ["a", "b"] {
        f.pool["resources"][name]["windows"] = json!(["week"]);
    }
    f.prepare("window", 1);
    let shared = text(&["queue", "work", "--all-in", "--live", flag, "week"]);
    assert!(
        shared.contains("account b is not a subscription"),
        "{shared}"
    );
    // A valid window requested twice is named too.
    f.pool["resources"]["b"]["windows"] = json!([]);
    f.prepare("window", 1);
    let mut args = vec!["queue", "work", "--all-in", "--live"];
    args.extend([flag, "week", flag, "week"]);
    let twice = text(&args);
    assert!(twice.contains("duplicate recovery window week"), "{twice}");
    // An unattached collected window is named too.
    f.pool["resources"]["a"]["windows"] = json!([]);
    f.prepare("window", 1);
    let unattached = text(&["queue", "work", "--all-in", "--live", flag, "week"]);
    assert!(unattached.contains("window week has none"), "{unattached}");
    assert_eq!(f.calls(), "");
}

#[test]
fn recovery_requires_opt_in_during_training_and_retry() {
    let f = Fixture::new();
    f.job("unlearned", "unlearned", 3, &["--all-in", "--live"], "aab");
    f.job("one", "one", 3, LEARN, "aab");
    f.job("cold", "cold", 2, LEARN, "aa");
    f.job("two", "two", 3, LEARN, "aab");
    f.job("off", "off", 2, &["--all-in", "--live"], "aa");
    f.job("ordinary", "ordinary", 2, &["--learn", "--live"], "aa");
    f.job(
        "other-mode",
        "other-mode",
        2,
        &["--learn", "--all-in"],
        "aa",
    );
    f.prepare("direct", 2);
    let run = f.cli(
        &[
            "run",
            "mission.json",
            "--id",
            "direct",
            "--all-in",
            "--live",
        ],
        1,
    );
    assert_eq!(run["status"], "failed");
    assert_eq!(f.calls(), "aa");
}

#[test]
fn a_recovery_cannot_expand_authority_or_skip_a_failed_probe() {
    let mut f = Fixture::new();
    f.train();
    f.mission["allow_resources"] = json!(["a"]);
    f.job("restricted", "restricted", 2, LEARN, "aa");
    f.mission["allow_resources"] = json!([]);
    fs::write(f.root.path().join("b.offline"), "").unwrap();
    f.job("offline", "offline", 2, LEARN, "aa");
}

#[test]
fn another_family_hint_or_verifier_cannot_borrow_a_recovery() {
    let mut f = Fixture::new();
    f.train();
    f.mission["family"] = json!("other");
    f.job("family", "family", 2, LEARN, "aa");
    f.mission["family"] = json!("repair");
    // Keep the baseline and A's edit identical. Only the verifier's selected
    // failure ID changes when it checks that edit.
    fs::write(f.root.path().join("case"), "other").unwrap();
    f.job("branch", "branch", 2, LEARN, "aa");
    fs::write(f.root.path().join("case"), "repair").unwrap();
    f.pool["groups"]["a"]["limit"] = json!(101);
    f.job("pool", "pool", 2, LEARN, "aa");
    f.pool["groups"]["a"]["limit"] = json!(100);
    fs::write(
        f.root.path().join("check.sh"),
        format!("{CHECK}\n# another trusted revision\n"),
    )
    .unwrap();
    f.job("verifier", "verifier", 2, LEARN, "aa");
}
