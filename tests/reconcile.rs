//! Recover a legacy rolling ceiling only with evidence from a shared history.
//! No real collectors, provider accounts or shell access are needed.
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

const INSPECT: &[&str] = &["queue", "reconcile", "week"];

fn cli(root: &Path, args: &[&str], exit: i32) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(!stdout.contains("PRIVATE") && !stderr.contains("PRIVATE"));
    assert_eq!(out.status.code(), Some(exit), "{args:?} {stdout} {stderr}");
    if exit != 0 {
        assert!(stdout.is_empty());
        return Value::Null;
    }
    serde_json::from_str(&stdout).unwrap()
}

fn read(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn write(path: &Path, v: &Value) {
    fs::write(path, v.to_string()).unwrap();
}

fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let worker = root.join("worker.py");
    fs::write(
        &worker,
        r#"from pathlib import Path
import json, sys
if len(sys.argv)>1:
    raise SystemExit(Path('value').read_text() != 'correct')
with Path(__file__).with_name('calls').open('a') as log:
    print('called', file=log)
goal=json.load(sys.stdin)['goal']
answer='correct' if goal.endswith('good') else 'incorrect'
print(json.dumps(dict(brief='PRIVATE',edits=dict(value=answer))))
"#,
    )
    .unwrap();
    let window = json!({"kind":"observed","limit":100,"max_age_seconds":300});
    let pool = json!({"version":1,"default":"repair",
        "windows":{"week":window},
        "collectors":{"reader":{"command":["false"],"windows":["week"]}},
        "groups":{"account":{"slots":1,"limit":50,"billing":"subscription"},
                  "cpu":{"slots":1,"limit":50,"billing":"local"}},
        "resources":{"writer":{"group":"cpu","command":["python3","-I","-S",worker],
                        "units":4,"context_bytes":8192},
                     "alias":{"group":"account","windows":["week"],
                        "command":["false"],"units":1,"context_bytes":4096}},
        "actions":{"repair":{"writer":"writer"}}});
    write(&root.join("pool.json"), &pool);
    fs::write(root.join("value"), "PRIVATE").unwrap();
    fs::write(root.join("extra"), "PRIVATE").unwrap();
    for id in ["good", "bad"] {
        let mission = json!({"version":1,"family":"repair","root":".","goal":format!("PRIVATE {id}"),
            "files":["value","extra"],"writable":["value"],"budget":4,"attempts":1,"timeout_ms":5000,
            "verify":["python3","-I","-S",worker,"check"],"verify_files":[worker]});
        write(&root.join("task.json"), &mission);
        cli(root, &["queue", "add", "task.json", "--id", id], 0);
    }
    let result = cli(root, &["queue", "work", "--all-in", "--learn"], 0);
    assert_eq!(result["counts"], json!({"verified":1,"failed":1}));
    assert_eq!(result["units"], 8);
    assert!(
        cli(root, &["queue", "status", "--all"], 0)["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["evidence_recorded"] == true)
    );
    // Simulate a pre-upgrade window with some direct and old-pool debits.
    let at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let path = root.join(".spool/capacity.json");
    let mut ledger = read(&path);
    ledger["spent"]["account"] = json!(3);
    ledger["spent"]["unknown"] = json!(2);
    ledger["usage"] = json!({"week":{"window":window,"events":[],"used":100,"last_at":at,
        "observation":{"observed_at":at,"reset_at":at+3600,"revision":12,
        "full_since_reset":false,"remaining_bps":900,"last_charge_at":at-3,
        "recovery":{"state":"confirmed","first_at":at-50,"confirmed_at":at-20,"withheld":10,"restored":2},
        "rolling":{"repeats":1,"insufficient":12,"legacy_bound":12}}}});
    write(&path, &ledger);
    // A stopped or replaced external verifier cannot influence reconciliation.
    fs::remove_file(worker).unwrap();
    dir
}

fn apply(root: &Path, proof: &str, exit: i32) -> Value {
    cli(
        root,
        &[
            "queue",
            "reconcile",
            "week",
            "--apply-shared-history",
            proof,
        ],
        exit,
    )
}

#[test]
fn preview_and_apply_preserve_money_and_never_dispatch() {
    let tmp = fixture();
    let root = tmp.path();
    let ledger = root.join(".spool/capacity.json");
    let before = fs::read(&ledger).unwrap();
    let report = cli(root, INSPECT, 0);
    assert_eq!(report["status"], "preview");
    assert_eq!(report["accepted_jobs"], 2);
    assert_eq!(report["audit"]["previous_bound"], 12);
    assert_eq!(report["audit"]["lifetime_units"], 13);
    assert_eq!(report["audit"]["proven_unrelated_units"], 8);
    assert_eq!(report["audit"]["proposed_bound"], 5);
    apply(root, "wrong", 2);
    assert_eq!(fs::read(&ledger).unwrap(), before);
    let digest = report["preview_sha256"].as_str().unwrap();
    let result = apply(root, digest, 0);
    assert_eq!(result["audit"]["restored_units"], 0);
    assert_eq!(result["status"], "applied");
    let mut expected: Value = serde_json::from_slice(&before).unwrap();
    let obs = &mut expected["usage"]["week"]["observation"];
    obs["rolling"] = json!({"repeats":1,"legacy_bound":5});
    obs["revision"] = json!(13);
    assert_eq!(read(&ledger), expected);
    assert_eq!(cli(root, &["usage"], 0)["windows"]["week"]["remaining"], 0);
    apply(root, digest, 2);
    let stable = cli(root, INSPECT, 0);
    assert_eq!(stable["audit"]["proposed_bound"], 5);
    apply(root, stable["preview_sha256"].as_str().unwrap(), 2);
    assert_eq!(read(&ledger), expected);
    assert_eq!(
        fs::read_to_string(root.join("calls")).unwrap(),
        "called\ncalled\n"
    );
}

#[test]
fn a_stray_file_among_the_jobs_does_not_block_them() {
    let tmp = fixture();
    let root = tmp.path();
    let jobs = root.join(".spool/queue/jobs");
    let full = cli(root, INSPECT, 0);
    assert_eq!(full["accepted_jobs"], 2);
    fs::write(jobs.join(".DS_Store"), "PRIVATE").unwrap();
    assert_eq!(cli(root, INSPECT, 0), full);
    #[cfg(unix)]
    {
        let link = jobs.join("link");
        std::os::unix::fs::symlink(root.join("value"), &link).unwrap();
        cli(root, INSPECT, 2);
        fs::remove_file(&link).unwrap();
        assert_eq!(cli(root, INSPECT, 0), full);
    }
}

#[test]
fn a_stray_folder_among_the_jobs_does_not_block_them() {
    let tmp = fixture();
    let root = tmp.path();
    let jobs = root.join(".spool/queue/jobs");
    let stray = jobs.join("new folder");
    fs::create_dir(&stray).unwrap();
    let report = cli(root, INSPECT, 0);
    assert_eq!(report["accepted_jobs"], 2);
    assert_eq!(report["audit"]["proposed_bound"], 5);
    // With a receipt it claims to be a job, and its name is refused.
    fs::copy(jobs.join("good/receipt.json"), stray.join("receipt.json")).unwrap();
    cli(root, INSPECT, 2);
}

#[test]
fn a_deleted_run_is_not_credited_and_does_not_block_the_others() {
    let tmp = fixture();
    let root = tmp.path();
    let ledger = root.join(".spool/capacity.json");
    let run = root.join(".spool/runs/q-good");
    let before = fs::read(&ledger).unwrap();
    let full = cli(root, INSPECT, 0);
    for whole in [false, true] {
        if whole {
            fs::remove_dir_all(&run).unwrap();
        } else {
            fs::remove_file(run.join("record.json")).unwrap();
        }
        let report = cli(root, INSPECT, 0);
        assert_eq!(report["accepted_jobs"], 1);
        assert_eq!(report["audit"]["proven_unrelated_units"], 4);
        assert_eq!(report["audit"]["proposed_bound"], 9);
        // A preview that still counted the deleted run no longer applies.
        apply(root, full["preview_sha256"].as_str().unwrap(), 2);
        assert_eq!(fs::read(&ledger).unwrap(), before);
    }
}

#[test]
fn deleted_job_inputs_are_not_credited_and_do_not_block_the_others() {
    let tmp = fixture();
    let root = tmp.path();
    let job = root.join(".spool/queue/jobs/good");
    let moved = job.join("moved");
    let full = cli(root, INSPECT, 0);
    for name in ["source", "source/value", "mission.json"] {
        fs::rename(job.join(name), &moved).unwrap();
        let report = cli(root, INSPECT, 0);
        assert_eq!(report["accepted_jobs"], 1, "{name}");
        assert_eq!(report["audit"]["proven_unrelated_units"], 4);
        assert_eq!(report["audit"]["proposed_bound"], 9);
        fs::rename(&moved, job.join(name)).unwrap();
        assert_eq!(cli(root, INSPECT, 0), full);
    }
}

#[test]
fn records_of_jobs_with_deleted_inputs_are_not_read() {
    let tmp = fixture();
    let root = tmp.path();
    let job = root.join(".spool/queue/jobs/good");
    let moved = job.join("moved");
    let record = root.join(".spool/runs/q-good/record.json");
    let before = fs::read(&record).unwrap();
    let mut reads = 0;
    for name in ["source", "mission.json"] {
        fs::rename(job.join(name), &moved).unwrap();
        fs::write(&record, "damaged").unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .args(INSPECT)
            .current_dir(root)
            .output()
            .unwrap();
        reads += usize::from(!out.status.success());
        if out.status.success() {
            let report: Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(report["accepted_jobs"], 1);
            assert_eq!(report["audit"]["proposed_bound"], 9);
        }
        fs::write(&record, before.as_slice()).unwrap();
        fs::rename(&moved, job.join(name)).unwrap();
    }
    assert_eq!(reads, 0);
    assert_eq!(cli(root, INSPECT, 0)["accepted_jobs"], 2);
}

#[test]
fn a_deleted_receipt_is_not_credited_and_does_not_block_the_others() {
    let tmp = fixture();
    let root = tmp.path();
    let ledger = root.join(".spool/capacity.json");
    let receipt = root.join(".spool/queue/jobs/good/receipt.json");
    let before = fs::read(&ledger).unwrap();
    let full = cli(root, INSPECT, 0);
    fs::remove_file(&receipt).unwrap();
    let report = cli(root, INSPECT, 0);
    assert_eq!(report["accepted_jobs"], 1);
    assert_eq!(report["audit"]["proven_unrelated_units"], 4);
    assert_eq!(report["audit"]["proposed_bound"], 9);
    apply(root, full["preview_sha256"].as_str().unwrap(), 2);
    assert_eq!(fs::read(&ledger).unwrap(), before);
}

#[test]
fn an_unfinished_receipt_is_not_credited_and_does_not_block_the_others() {
    let tmp = fixture();
    let root = tmp.path();
    let ledger = root.join(".spool/capacity.json");
    let receipt = root.join(".spool/queue/jobs/good/receipt.json");
    let before = fs::read(&ledger).unwrap();
    let full = cli(root, INSPECT, 0);
    // The receipt was only partly written.
    let raw = fs::read(&receipt).unwrap();
    fs::write(&receipt, &raw[..raw.len() / 2]).unwrap();
    let report = cli(root, INSPECT, 0);
    assert_eq!(report["accepted_jobs"], 1);
    assert_eq!(report["audit"]["proven_unrelated_units"], 4);
    assert_eq!(report["audit"]["proposed_bound"], 9);
    apply(root, full["preview_sha256"].as_str().unwrap(), 2);
    assert_eq!(fs::read(&ledger).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn an_aliased_run_without_a_record_is_refused_and_not_skipped() {
    let tmp = fixture();
    let root = tmp.path();
    let run = root.join(".spool/runs/q-good");
    let moved = root.join("moved");
    fs::rename(&run, &moved).unwrap();
    fs::remove_file(moved.join("record.json")).unwrap();
    std::os::unix::fs::symlink(&moved, &run).unwrap();
    cli(root, INSPECT, 2);
    // The link is still there when the folder it names is gone.
    fs::remove_dir_all(&moved).unwrap();
    cli(root, INSPECT, 2);
    fs::remove_file(&run).unwrap();
    assert_eq!(cli(root, INSPECT, 0)["accepted_jobs"], 1);
}

#[test]
fn an_aliased_job_input_is_refused_even_when_the_other_input_is_gone() {
    let tmp = fixture();
    let root = tmp.path();
    let job = root.join(".spool/queue/jobs/good");
    let mission = job.join("mission.json");
    let source = job.join("source");
    let moved = root.join("moved");
    let link = root.join("mission-alias");
    fs::hard_link(&mission, &link).unwrap();
    fs::rename(&source, &moved).unwrap();
    cli(root, INSPECT, 2);
    fs::remove_file(&link).unwrap();
    assert_eq!(cli(root, INSPECT, 0)["accepted_jobs"], 1);
    fs::rename(&moved, &source).unwrap();
    #[cfg(unix)]
    {
        fs::rename(&source, &moved).unwrap();
        fs::remove_file(&mission).unwrap();
        std::os::unix::fs::symlink(&moved, &source).unwrap();
        cli(root, INSPECT, 2);
        fs::remove_file(&source).unwrap();
        assert_eq!(cli(root, INSPECT, 0)["accepted_jobs"], 1);
    }
}

#[test]
fn a_frozen_source_file_shared_with_another_path_is_refused() {
    let tmp = fixture();
    let root = tmp.path();
    let full = cli(root, INSPECT, 0);
    assert_eq!(full["accepted_jobs"], 2);
    let link = root.join("outside");
    fs::hard_link(root.join(".spool/queue/jobs/good/source/value"), &link).unwrap();
    cli(root, INSPECT, 2);
    fs::remove_file(&link).unwrap();
    assert_eq!(cli(root, INSPECT, 0), full);
}

#[test]
fn an_aliased_frozen_source_file_is_refused_even_when_another_is_gone() {
    let tmp = fixture();
    let root = tmp.path();
    let source = root.join(".spool/queue/jobs/good/source");
    let link = root.join("outside");
    fs::hard_link(source.join("value"), &link).unwrap();
    fs::remove_file(source.join("extra")).unwrap();
    cli(root, INSPECT, 2);
    fs::remove_file(&link).unwrap();
    assert_eq!(cli(root, INSPECT, 0)["accepted_jobs"], 1);
}

#[test]
fn only_records_that_can_be_credited_are_read() {
    let tmp = fixture();
    let root = tmp.path();
    let job = root.join(".spool/queue/jobs/good/receipt.json");
    let mut receipt = read(&job);
    assert!(receipt["binding"].is_string());
    receipt["binding"] = json!("other permissions");
    write(&job, &receipt);
    let report = cli(root, INSPECT, 0);
    assert_eq!(report["accepted_jobs"], 1);
    assert_eq!(report["audit"]["proposed_bound"], 9);
    // A damaged record is refused exactly when somebody reads it.
    let mut reads = 0;
    for id in ["good", "bad"] {
        let record = root.join(format!(".spool/runs/q-{id}/record.json"));
        let before = fs::read(&record).unwrap();
        fs::write(&record, "damaged").unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .args(INSPECT)
            .current_dir(root)
            .output()
            .unwrap();
        reads += usize::from(!out.status.success());
        fs::write(&record, before).unwrap();
    }
    assert_eq!(reads, 1);
    assert_eq!(cli(root, INSPECT, 0), report);
}

#[test]
fn stale_previews_changed_pools_and_ambiguous_histories_never_reduce_reserve() {
    let tmp = fixture();
    let root = tmp.path();
    let ledger = root.join(".spool/capacity.json");
    let pool = root.join("pool.json");
    let job = root.join(".spool/queue/jobs/good/receipt.json");
    let record = root.join(".spool/runs/q-good/record.json");
    let proof = cli(root, INSPECT, 0);
    let digest = proof["preview_sha256"].as_str().unwrap();
    for (file, pointer, data) in [
        (&ledger, "/spent/unknown", json!(3)),
        (&ledger, "/spent/cpu", json!(7)),
        (
            &ledger,
            "/pending",
            json!({"other":{"groups":["cpu"],"step":1,"role":"writer","total_units":1}}),
        ),
        (&ledger, "/usage/week/observation/local_units", json!(3)),
        (&ledger, "/usage/week/observation/observed_at", json!(1)),
        (&ledger, "/usage/week/observation/revision", json!(13)),
        (&pool, "/groups/cpu/limit", json!(51)),
        (&record, "/events/2/detail/units", json!(9)),
        (
            &record,
            "/replies/1-writer-writer/brief",
            json!("PRIVATE rewrite"),
        ),
        (&job, "/run", json!("q-bad")),
        (&job, "/evidence_recorded", json!(false)),
    ] {
        let before = fs::read(file).unwrap();
        let mut changed = read(file);
        if pointer.ends_with("/local_units") {
            changed["usage"]["week"]["observation"]["local_units"] = data;
        } else {
            *changed
                .pointer_mut(pointer)
                .unwrap_or_else(|| panic!("{pointer}")) = data;
        }
        write(file, &changed);
        let prior = fs::read(&ledger).unwrap();
        apply(root, digest, 2);
        assert_eq!(fs::read(&ledger).unwrap(), prior, "{pointer}");
        if file == &pool {
            let preview = cli(root, INSPECT, 0);
            assert_eq!(preview["accepted_jobs"], 0);
            assert_eq!(preview["audit"]["proposed_bound"], 12);
        }
        fs::write(file, before).unwrap();
    }
    let link = root.join("duplicate");
    fs::hard_link(&record, &link).unwrap();
    cli(root, INSPECT, 2);
    fs::remove_file(link).unwrap();
    assert_eq!(cli(root, INSPECT, 0), proof);
}
