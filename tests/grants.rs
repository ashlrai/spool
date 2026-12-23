//! Stand-alone CLI and synthetic tables. No provider, API key or worker.
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

struct Fixture {
    temp: tempfile::TempDir,
    at: u64,
    first: u64,
    next: u64,
}

fn evidence(scope: &str, row: &str, depleted: &[&str]) -> Value {
    json!({"scope_sha256":scope.repeat(64),"row_sha256":row.repeat(64),
        "depleted":depleted.iter().map(|v|v.repeat(64)).collect::<Vec<_>>()})
}

impl Fixture {
    fn new(billing: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let pool = json!({
            "version":1, "default":"one",
            "windows":{"credit":{"kind":"observed","limit":100,"max_age_seconds":300}},
            "groups":{"shared":{"billing":billing,"slots":2,"limit":400,"windows":["credit"]}},
            "resources":{"one":{"group":"shared","command":["never-run"],"units":1,"context_bytes":8192}},
            "actions":{"one":{"writer":"one"}}
        });
        fs::write(temp.path().join("pool.json"), pool.to_string()).unwrap();
        Self {
            temp,
            at: now - 12,
            first: now + 1800,
            next: now + 3600,
        }
    }

    fn ledger(&self) -> PathBuf {
        self.temp.path().join(".spool/capacity.json")
    }
    fn update(&self, path: PathBuf, edit: impl FnOnce(&mut Value)) {
        let mut value: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        edit(&mut value);
        fs::write(path, value.to_string()).unwrap();
    }
    fn invoke(&self, args: &[&str], sample: Option<Value>, ok: bool) -> Value {
        let mut child = Command::new(env!("CARGO_BIN_EXE_spool"))
            .args(args)
            .current_dir(self.temp.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if let Some(data) = sample {
            child
                .stdin
                .take()
                .unwrap()
                .write_all(data.to_string().as_bytes())
                .unwrap();
        }
        let out = child.wait_with_output().unwrap();
        assert_eq!(
            out.status.success(),
            ok,
            "stdout {:?} stderr {:?}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        for raw in [&out.stdout, &out.stderr] {
            let text = String::from_utf8_lossy(raw);
            assert!(!text.contains("PRIVATE") && !text.contains(&"a".repeat(64)));
        }
        if ok {
            serde_json::from_slice(&out.stdout).unwrap()
        } else {
            Value::Null
        }
    }
    fn row(&self, at: u64, end: u64, bps: u16, grant: Option<Value>) -> Value {
        let mut value = json!({"remaining_bps":bps,"reset_at":end});
        if let Some(grant) = grant {
            value["grant"] = grant;
        }
        json!({"version":1,"observed_at":at,"windows":{"credit":value}})
    }
    fn observe(&self, at: u64, end: u64, bps: u16, grant: Option<Value>, ok: bool) {
        self.invoke(&["observe"], Some(self.row(at, end, bps, grant)), ok);
    }
    fn usage(&self) -> Value {
        self.invoke(&["usage"], None, true)
    }
    fn begin(&self) {
        self.observe(
            self.at,
            self.first,
            4100,
            Some(evidence("a", "b", &[])),
            true,
        );
    }
}

#[test]
fn explicit_zero_advances_one_distinct_grant_without_refunding_other_caps() {
    let f = Fixture::new("credit");
    f.begin();
    f.update(f.ledger(), |ledger| {
        ledger["spent"]["shared"] = json!(75);
        let counter = &mut ledger["usage"]["credit"];
        counter["used"] = json!(100);
        counter["observation"]["local_units"] = json!(41);
        counter["observation"]["last_charge_at"] = json!(f.at + 1);
    });
    f.observe(
        f.at + 3,
        f.next,
        7345,
        Some(evidence("a", "c", &["b"])),
        true,
    );
    let report = f.usage();
    let current = &report["windows"]["credit"];
    assert_eq!(current["reset_at"], f.next);
    assert_eq!(current["remaining"], 73);
    assert_eq!(current["grant_rollover"]["depleted_reset_at"], f.first);
    assert_eq!(current["grant_rollover"]["observed_at"], f.at + 3);
    assert_eq!(report["spent"]["shared"], 75);
    assert_eq!(report["groups"]["shared"]["remaining"], 325);
    f.observe(
        f.at + 4,
        f.next,
        9999,
        Some(evidence("a", "c", &["b"])),
        true,
    );
    assert_eq!(f.usage()["windows"]["credit"]["remaining"], 73);
    f.observe(
        f.at + 5,
        f.first,
        10000,
        Some(evidence("a", "b", &["c"])),
        false,
    );
    f.observe(
        f.at + 6,
        f.next + 60,
        10000,
        Some(evidence("a", "d", &["b"])),
        false,
    );
    assert_eq!(f.usage()["windows"]["credit"]["remaining"], 73);
}

#[test]
fn no_local_cap_or_blank_or_conflicting_proof_can_unlock_a_later_balance() {
    let f = Fixture::new("credit");
    f.begin();
    f.update(f.ledger(), |l| {
        l["usage"]["credit"]["used"] = json!(100);
        l["usage"]["credit"]["observation"]["local_units"] = json!(41);
        l["usage"]["credit"]["observation"]["last_charge_at"] = json!(f.at + 1);
    });
    let original = fs::read(f.ledger()).unwrap();
    for invalid in [
        None,
        Some(evidence("a", "c", &[])),
        Some(evidence("a", "c", &["d"])),
        Some(evidence("a", "b", &["b"])),
        Some(evidence("a", "c", &["b", "b"])),
        Some(evidence("f", "c", &["b"])),
        Some(evidence("a", "z", &["b"])),
        Some(evidence("a", "c", &["b", "c"])),
        Some(evidence("a", "c", &["b"; 32])),
        Some(json!(["a".repeat(64), "c".repeat(64), ["b".repeat(64)]])),
        Some(json!({"row_sha256":"PRIVATE","scope_sha256":"PRIVATE","depleted":[]})),
    ] {
        f.observe(f.at + 2, f.next, 10000, invalid, false);
        assert_eq!(fs::read(f.ledger()).unwrap(), original);
    }
    let mut positional = f.row(f.at + 2, f.next, 10000, None);
    positional["windows"]["credit"] = json!([10000, f.next, evidence("a", "c", &["b"])]);
    f.invoke(&["observe"], Some(positional), false);
    for (at, end, bps) in [
        (f.at + 1, f.next, 7000),
        (f.at, f.next, 7000),
        (f.at + 2, f.first, 7000),
        (f.at + 2, f.next, 0),
        (f.at + 2, f.first - 1, 7000),
    ] {
        f.observe(at, end, bps, Some(evidence("a", "c", &["b"])), false);
    }
    assert_eq!(fs::read(f.ledger()).unwrap(), original);
}

#[test]
fn unchanged_scope_and_no_unsettled_work_are_required_for_early_rollover() {
    let f = Fixture::new("credit");
    f.begin();
    f.update(f.ledger(), |l| {
        l["pending"]["hold"] =
            json!({"groups":["shared"],"step":1,"role":"writer","total_units":1});
    });
    f.observe(
        f.at + 2,
        f.next,
        8000,
        Some(evidence("a", "c", &["b"])),
        false,
    );
    f.update(f.ledger(), |l| l["pending"] = json!({}));
    f.update(f.temp.path().join("pool.json"), |p| {
        p["groups"]["shared"]["limit"] = json!(401)
    });
    f.observe(
        f.at + 3,
        f.next,
        8000,
        Some(evidence("a", "c", &["b"])),
        false,
    );
    assert_eq!(f.usage()["windows"]["credit"]["remaining"], 41);
}

#[test]
fn full_idle_credit_does_not_inherit_subscription_deadline_sliding() {
    let f = Fixture::new("credit");
    f.observe(f.at, f.first, 10_000, None, true);
    f.observe(f.at + 1, f.next, 10_000, None, false);
    f.observe(
        f.at + 2,
        f.next,
        8500,
        Some(evidence("a", "c", &["b"])),
        false,
    );
    let sub = Fixture::new("subscription");
    sub.observe(sub.at, sub.first, 10_000, None, true);
    sub.observe(sub.at + 1, sub.next, 10_000, None, true);
    sub.observe(
        sub.at + 2,
        sub.next,
        8000,
        Some(evidence("a", "c", &["b"])),
        false,
    );
    let mixed = Fixture::new("credit");
    mixed.update(mixed.temp.path().join("pool.json"), |p| {
        p["groups"]["local"] = json!({"billing":"local","slots":1,"limit":10});
        p["resources"]["reader"] = json!({"group":"local","windows":["credit"],"units":1,
                                          "command":["never-run"],"context_bytes":8192});
    });
    mixed.observe(
        mixed.at,
        mixed.first,
        8000,
        Some(evidence("a", "b", &[])),
        false,
    );
}

#[test]
fn withdrawal_preserves_the_prior_identity_until_a_fresh_complete_table() {
    let f = Fixture::new("credit");
    f.begin();
    let ambiguous = f.row(f.at + 1, f.next, 8000, Some(evidence("a", "c", &[])));
    let report = f.usage();
    f.invoke(
        &[
            "observe",
            "--withdraw-on-conflict",
            "--pool-sha256",
            report["pool_sha256"].as_str().unwrap(),
        ],
        Some(ambiguous),
        false,
    );
    assert_eq!(f.usage()["windows"]["credit"]["remaining"], 0);
    f.observe(
        f.at + 1,
        f.next,
        8000,
        Some(evidence("a", "c", &["b"])),
        false,
    );
    f.observe(
        f.at + 3,
        f.next,
        8000,
        Some(evidence("a", "c", &["b"])),
        true,
    );
    assert_eq!(f.usage()["windows"]["credit"]["remaining"], 80);
}

#[test]
fn a_failed_poll_does_not_block_the_local_cap_that_replaces_its_window() {
    let f = Fixture::new("subscription");
    f.observe(f.at, f.first, 4100, None, true);
    // The state after a first poll that failed: a block and no reading.
    f.update(f.ledger(), |l| {
        l["usage"] = json!({});
        l["unavailable"] = json!(["credit"]);
        l["failures"] = json!({"credit":{"at":f.at,"passive":false}});
    });
    assert_eq!(f.usage()["windows"]["credit"]["remaining"], 0);
    f.update(f.temp.path().join("pool.json"), |p| {
        p["windows"]["credit"] = json!({"kind":"monthly","limit":100});
    });
    assert_eq!(f.usage()["windows"]["credit"]["remaining"], 100);
}

#[test]
fn settle_and_status_say_the_same_about_a_run_that_does_not_exist() {
    let f = Fixture::new("credit");
    f.begin();
    for args in [
        &["status", "nope"][..],
        &["settle", "nope", "--workers-stopped"],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .args(args)
            .current_dir(f.temp.path())
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success());
        assert!(
            text.contains("there is no run called nope"),
            "{args:?} {text}"
        );
    }
}

#[test]
fn settling_a_copied_run_folder_leaves_the_slot_of_the_original_alone() {
    let f = Fixture::new("credit");
    f.begin();
    f.update(f.ledger(), |l| {
        l["pending"]["original"] =
            json!({"groups":["shared"],"step":1,"role":"writer","total_units":1});
    });
    let dir = f.temp.path().join(".spool/runs/copy");
    fs::create_dir_all(&dir).unwrap();
    let record = json!({"id":"original","input_sha256":"","pool_sha256":"","policy_sha256":"",
        "action":"","status":"running","units":1,"events":[],"candidate_sha256":null,
        "replies":{}})
    .to_string();
    fs::write(dir.join("record.json"), &record).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["settle", "copy", "--workers-stopped"])
        .current_dir(f.temp.path())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(text.contains("belongs to another run"), "{text}");
    let ledger: Value = serde_json::from_slice(&fs::read(f.ledger()).unwrap()).unwrap();
    assert_eq!(ledger["pending"]["original"]["total_units"], 1);
    assert_eq!(fs::read_to_string(dir.join("record.json")).unwrap(), record);
}

#[test]
fn a_record_of_another_run_does_not_free_the_slot_of_a_call() {
    let f = Fixture::new("credit");
    f.begin();
    let dir = f.temp.path().join(".spool/runs/job");
    fs::create_dir_all(&dir).unwrap();
    let record = json!({"id":"other","input_sha256":"","pool_sha256":"","policy_sha256":"",
        "action":"","status":"running","units":1,"events":[],"candidate_sha256":null,
        "replies":{}});
    fs::write(dir.join("record.json"), record.to_string()).unwrap();
    let hold = |until: u64| {
        f.update(f.ledger(), |l| {
            l["pending"]["job"] = json!({"groups":["shared"],"step":1,"role":"writer",
                "total_units":1,"until":until});
        });
        assert_eq!(f.usage()["pending"]["job"]["total_units"], 1);
    };
    // Nobody waits for the call, but its agent may still work.
    hold(f.next);
    // Its time is over, but a Spool still waits for it.
    let lock = fs::File::create(dir.join("lock")).unwrap();
    lock.lock().unwrap();
    hold(1);
}

#[test]
#[cfg(unix)]
fn expired_idle_reservations_are_dropped_without_reading_their_records() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    let f = Fixture::new("credit");
    f.begin();
    let dir = f.temp.path().join(".spool/runs/expired");
    fs::create_dir_all(&dir).unwrap();
    let fifo = dir.join("record.json");
    assert!(
        Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    f.update(f.ledger(), |l| {
        l["pending"]["expired"] = json!({"groups":["shared"],"step":1,"role":"writer",
            "total_units":1,"until":1});
    });
    let done = Arc::new(AtomicBool::new(false));
    let reads = Arc::new(AtomicUsize::new(0));
    let (done_w, reads_w, fifo_w) = (Arc::clone(&done), Arc::clone(&reads), fifo.clone());
    let writer = std::thread::spawn(move || {
        loop {
            let mut pipe = fs::File::options().write(true).open(&fifo_w).unwrap();
            if done_w.load(Ordering::SeqCst) {
                break;
            }
            reads_w.fetch_add(1, Ordering::SeqCst);
            let _ = pipe.write_all(b"{}");
        }
    });
    let report = f.usage();
    done.store(true, Ordering::SeqCst);
    let _ = fs::File::open(&fifo);
    writer.join().unwrap();
    assert!(report["pending"]["expired"].is_null());
    assert_eq!(reads.load(Ordering::SeqCst), 0);
}

#[test]
fn settling_a_run_whose_folder_was_deleted_frees_its_slot_without_a_refund() {
    let f = Fixture::new("credit");
    f.begin();
    f.update(f.ledger(), |l| {
        l["spent"]["shared"] = json!(1);
        l["pending"]["gone"] =
            json!({"groups":["shared"],"step":1,"role":"writer","total_units":1});
    });
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["settle", "gone", "--workers-stopped"])
        .current_dir(f.temp.path())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    let ledger: Value = serde_json::from_slice(&fs::read(f.ledger()).unwrap()).unwrap();
    assert!(ledger["pending"]["gone"].is_null(), "{text}");
    assert_eq!(ledger["spent"]["shared"], 1);
}

#[test]
fn settling_a_run_whose_record_was_deleted_frees_its_slot_without_a_refund() {
    let f = Fixture::new("credit");
    f.begin();
    f.update(f.ledger(), |l| {
        l["spent"]["shared"] = json!(1);
        l["pending"]["torn"] =
            json!({"groups":["shared"],"step":1,"role":"writer","total_units":1});
    });
    // The folder is still there, but nothing is left in it.
    fs::create_dir_all(f.temp.path().join(".spool/runs/torn")).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["settle", "torn", "--workers-stopped"])
        .current_dir(f.temp.path())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    let ledger: Value = serde_json::from_slice(&fs::read(f.ledger()).unwrap()).unwrap();
    assert!(ledger["pending"]["torn"].is_null(), "{text}");
    assert_eq!(ledger["spent"]["shared"], 1);
}

#[test]
fn settling_a_run_whose_record_is_damaged_frees_its_slot_without_a_refund() {
    let f = Fixture::new("credit");
    f.begin();
    f.update(f.ledger(), |l| {
        l["spent"]["shared"] = json!(1);
        l["pending"]["damaged"] =
            json!({"groups":["shared"],"step":1,"role":"writer","total_units":1});
    });
    let dir = f.temp.path().join(".spool/runs/damaged");
    fs::create_dir_all(&dir).unwrap();
    let cut = "{\"id\":\"damaged\",";
    fs::write(dir.join("record.json"), cut).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["settle", "damaged", "--workers-stopped"])
        .current_dir(f.temp.path())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    let ledger: Value = serde_json::from_slice(&fs::read(f.ledger()).unwrap()).unwrap();
    assert!(ledger["pending"]["damaged"].is_null(), "{text}");
    assert_eq!(ledger["spent"]["shared"], 1);
    assert_eq!(fs::read_to_string(dir.join("record.json")).unwrap(), cut);
}

#[test]
#[cfg(unix)]
fn a_linked_record_cannot_release_a_reservation() {
    let f = Fixture::new("credit");
    f.begin();
    let dir = f.temp.path().join(".spool/runs/job");
    fs::create_dir_all(&dir).unwrap();
    let elsewhere = f.temp.path().join("elsewhere.json");
    let record = json!({"id":"job","input_sha256":"","pool_sha256":"","policy_sha256":"",
        "action":"","status":"running","units":1,"events":[],"candidate_sha256":null,
        "replies":{}});
    fs::write(&elsewhere, record.to_string()).unwrap();
    std::os::unix::fs::symlink(&elsewhere, dir.join("record.json")).unwrap();
    f.update(f.ledger(), |l| {
        l["pending"]["job"] = json!({"groups":["shared"],"step":1,"role":"writer",
            "total_units":1});
    });
    assert_eq!(f.usage()["pending"]["job"]["total_units"], 1);
}

#[test]
#[cfg(unix)]
fn a_linked_capacity_lock_is_not_followed() {
    let f = Fixture::new("credit");
    f.begin();
    let lock = f.temp.path().join(".spool/capacity.lock");
    let target = f.temp.path().join("outside.lock");
    fs::remove_file(&lock).unwrap();
    std::os::unix::fs::symlink(&target, &lock).unwrap();
    f.observe(
        f.at + 1,
        f.first,
        4000,
        Some(evidence("a", "b", &[])),
        false,
    );
    assert!(!target.exists());
    fs::remove_file(&lock).unwrap();
    assert_eq!(f.usage()["windows"]["credit"]["remaining"], 41);
}

#[test]
#[cfg(unix)]
fn settling_takes_the_lock_before_it_looks_for_the_record() {
    let f = Fixture::new("credit");
    f.begin();
    f.update(f.ledger(), |l| {
        l["pending"]["held"] =
            json!({"groups":["shared"],"step":1,"role":"writer","total_units":1});
    });
    let dir = f.temp.path().join(".spool/runs/held");
    fs::create_dir_all(&dir).unwrap();
    let lock = fs::File::create(dir.join("lock")).unwrap();
    lock.lock().unwrap();
    // A link to itself makes any look at the record fail, so the error tells
    // which came first. What is seen without the lock can be out of date.
    std::os::unix::fs::symlink("record.json", dir.join("record.json")).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["settle", "held", "--workers-stopped"])
        .current_dir(f.temp.path())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        text.contains("another coordinator holds the lock"),
        "{text}"
    );
    let ledger: Value = serde_json::from_slice(&fs::read(f.ledger()).unwrap()).unwrap();
    assert_eq!(ledger["pending"]["held"]["total_units"], 1);
}

#[test]
#[cfg(unix)]
fn official_table_shapes_bind_depletion_to_exact_denomination_and_account() {
    // Exercise the real normalizer in a fresh process without loading a
    // browser, account, URL, or collector from this computer.
    let script = r#"
from datetime import datetime, timezone
import json,runpy,sys
from zoneinfo import ZoneInfo
read=runpy.run_path(sys.argv[1])["normalize"]
source=sys.argv[2]
base=int(sys.argv[3])
year=datetime.fromtimestamp(base,timezone.utc).year
def sample(t,amount,total="$30",org="PRIVATE_ORG"):
    issued=f"Jan 1, {year-1}"
    def row(balance,original,expiry):
        if source=="openai":
            return [issued,"Active",f"{balance} / {original}",expiry]
        return ["PRIVATE_GRANT",f"{balance} of {original}","API",expiry,issued]
    rows=[row("$4","$5",f"Feb 1, {year+1}"),row(amount,total,f"Jan 1, {year+1}")]
    return read(source,rows,ZoneInfo("UTC"),base+t,["credit=credit"],
                "PRIVATE_GRANT" if source=="anthropic" else None,org)
print(json.dumps([sample(0,"$12.35"),sample(1,"$0",org="PRIVATE_OTHER"),
                  sample(2,"$0",total="$90"),sample(3,"$0")]))
"#;
    for source in ["openai", "anthropic"] {
        let f = Fixture::new("credit");
        let adapter =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("adapters/dashboard.py");
        let out = Command::new("python3")
            .args(["-B", "-I", "-S", "-c", script])
            .arg(adapter)
            .arg(source)
            .arg(f.at.to_string())
            .current_dir(f.temp.path())
            .output()
            .unwrap();
        assert!(out.status.success() && out.stderr.is_empty());
        let raw = String::from_utf8(out.stdout).unwrap();
        assert!(!raw.contains("PRIVATE") && !raw.contains('$'));
        let samples: Vec<Value> = serde_json::from_str(&raw).unwrap();
        for (n, sample) in samples.into_iter().enumerate() {
            f.invoke(&["observe"], Some(sample), n == 0 || n == 3);
            assert_eq!(
                f.usage()["windows"]["credit"]["remaining"],
                if n == 3 { 80 } else { 41 }
            );
        }
        let ledger = fs::read_to_string(f.ledger()).unwrap();
        for field in ["PRIVATE", "scope_sha256", "row_sha256", "$12.35"] {
            assert!(!ledger.contains(field));
        }
    }
}
