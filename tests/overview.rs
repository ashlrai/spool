//! Exercise the same JSON and exit codes as the desktop, with isolated
//! worker and meter stand-ins. Never contact a provider or an SSH peer.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

const HELPER: &str = r#"
import json, pathlib, subprocess, sys, time
root = pathlib.Path(__file__).parent
name = sys.argv[1]
if name == "meter":
    (root / "meter.ran").touch()
    if (root / "fault").exists():
        print("PRIVATE_COLLECTOR_ERROR")
        sys.exit(1)
    reset = int(pathlib.Path(__file__).stat().st_mtime) + 86400
    bps = int((root / "remaining").read_text())
    ids = (root / "collected").read_text().split() if (root / "collected").exists() else ["week"]
    print(json.dumps({"version":1,"observed_at":int(time.time()),
        "windows":{k:{"remaining_bps":bps,"reset_at":reset} for k in ids}}))
elif name in ("verify","guard"):
    (root / "checked").touch()
    if pathlib.Path("PRIVATE_FILE").read_text() != "PRIVATE_FIXED":
        print(json.dumps({"version":1,"failed":["repair"]}))
        sys.exit(1)
elif "--probe" in sys.argv:
    (root / (name + ".probe")).touch()
    if (root / "probe-width").exists():
        # Each waits for all the others. Rounds of fewer never get there.
        want = int((root / "probe-width").read_text())
        done = root / ("width-" + str(want))
        marker = root / (name + ".wide")
        marker.touch()
        # Before Spool stops a probe, which would leave its marker to the next round.
        end = time.monotonic() + 4
        while not done.exists() and time.monotonic() < end:
            if len(list(root.glob("*.wide"))) >= want:
                done.touch()
            time.sleep(0.01)
        marker.unlink()
    if name == "main" and (root / "probe-cost").exists():
        left = int((root / "remaining").read_text()) - 100
        (root / "remaining").write_text(str(left))
    evidence = "PRIVATE_DIAGNOSTIC" if (root / (name + ".invalid")).exists() else "worker_ready"
    reply = dict(version=1,state="available",evidence=evidence)
    if (root / (name + ".billing")).exists():
        reply["billing_class"] = (root / (name + ".billing")).read_text().strip()
    print(json.dumps(reply))
else:
    req = json.load(sys.stdin)
    with (root / "dispatch").open("a",encoding="utf-8") as out:
        print(name,file=out)
    if (root / "during").exists():
        # Observe the actual reservation during a call, without a timing race.
        exe = (root / "binary").read_text(encoding="utf-8")
        snapshot = subprocess.check_output([exe,"status","--jobs"],cwd=root,timeout=8)
        (root / "inflight.json").write_bytes(snapshot)
    if (root / "lost").exists():
        print('{"version":1,"status":"uncertain","stage":"transport"}')
        sys.exit(70)
    print(json.dumps({"brief":"PRIVATE_REPLY","edits":{"PRIVATE_FILE":"PRIVATE_FIXED"}}))
"#;

struct Fleet {
    dir: tempfile::TempDir,
    pool: Value,
}

impl Fleet {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let script = root.join("helper.py");
        fs::write(&script, HELPER).unwrap();
        fs::write(root.join("remaining"), "100").unwrap();
        fs::write(root.join("binary"), env!("CARGO_BIN_EXE_spool")).unwrap();
        let python = if cfg!(windows) { "python" } else { "python3" };
        let cmd = |name: &str| json!([python, "-I", "-S", script, name, "PRIVATE_ARGUMENT"]);
        let worker = |name: &str, group: &str| {
            json!({"group":group,"command":cmd(name),"units":1,
            "probe":true,"capabilities":["rust"],"context_bytes":8192,"env":["PRIVATE_VARIABLE"]})
        };
        let mut pool = json!({
            "version":1,"default":"cpu",
            "groups":{
                "desktop":{"billing":"local","slots":1,"limit":30},
                "shared":{"billing":"subscription","slots":1,"limit":20,"windows":["week"]},
                "cash":{"billing":"api","slots":1,"limit":3}
            },
            "windows":{"week":{"kind":"observed","limit":100,"max_age_seconds":300}},
            "collectors":{"meter":{"windows":["week"],"command":cmd("meter")}},
            "resources":{
                "cpu":worker("cpu","desktop"),"off":worker("off","desktop"),
                "main":worker("main","shared"),"alias":worker("alias","shared"),
                "api":worker("api","cash")
            },
            "actions":{
                "cpu":{"writer":"cpu"},"off":{"writer":"off"},"api":{"writer":"api"},
                "main":{"writer":"main"},"alias":{"writer":"alias"},
                "team":{"readers":["alias"],"writer":"main"}
            }
        });
        pool["resources"]["off"]["disabled"] = json!(true);
        fs::write(root.join("PRIVATE_FILE"), "PRIVATE_SOURCE").unwrap();
        fs::write(root.join("PRIVATE_CONTEXT"), "PRIVATE_READONLY").unwrap();
        let mission = json!({
            "version":1,"family":"checks","goal":"PRIVATE_GOAL","root":".",
            "files":["PRIVATE_FILE","PRIVATE_CONTEXT"],"writable":["PRIVATE_FILE"],
            "verify":cmd("verify"),"verify_files":["helper.py"],
            "verify_hints":{"repair":"PRIVATE_HINT"},
            "guards":[{"verify":cmd("guard"),"timeout_ms":5000}],
            "budget":2,"attempts":2,"timeout_ms":15000,"allow_resources":["cpu"]
        });
        fs::write(root.join("mission.json"), mission.to_string()).unwrap();
        Self { dir, pool }
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn read(&self, file: &str) -> Value {
        serde_json::from_slice(&fs::read(self.root().join(file)).unwrap()).unwrap()
    }

    fn write(&self, file: &str, body: &str) {
        fs::write(self.root().join(file), body).unwrap();
    }

    fn raw(&self, args: &[&str], code: i32) -> String {
        self.write("pool.json", &self.pool.to_string());
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .args(args)
            .env_remove("SPOOL_WORKER")
            .current_dir(self.root())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{args:?} {out:?}");
        let text = String::from_utf8(out.stdout).unwrap();
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(!err.contains("PRIVATE_"), "{args:?} leaked private stderr");
        if !args.starts_with(&["queue", "describe"]) {
            assert!(!text.contains("PRIVATE_"), "{args:?} leaked private stdout");
        }
        if code == 2 {
            assert!(text.is_empty());
            err
        } else {
            assert!(err.is_empty());
            text
        }
    }

    fn cli(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.raw(args, 0)).unwrap()
    }

    fn add(&self, id: &str, priority: u8) -> Value {
        self.cli(&[
            "queue",
            "add",
            "mission.json",
            "--id",
            id,
            "--priority",
            &priority.to_string(),
        ])
    }

    fn untouched(&self) {
        for name in [
            "checked",
            "dispatch",
            "meter.ran",
            "api.probe",
            "main.probe",
            "cpu.probe",
            "off.probe",
            "alias.probe",
        ] {
            assert!(!self.root().join(name).exists(), "unexpected {name}");
        }
    }
}

#[test]
fn cached_status_is_a_non_dispatching_snapshot_without_creating_state() {
    let mut f = Fleet::new();
    f.pool["resources"]["peer"] = json!({"group":"desktop","command":["worker"],
        "host":"mac-mini","units":1,"context_bytes":4096});
    let view = f.cli(&["status"]);
    assert!(!view.to_string().contains("null"), "{view}");
    assert_eq!(view["version"], 1);
    assert_eq!(view["status"], "ok");
    assert_eq!(view["next"], "idle");
    for key in ["all_in", "live", "refreshed", "dispatched"] {
        assert_eq!(view[key], false);
    }
    let workers = &view["workers"];
    assert_eq!(workers["cpu"]["state"], "eligible");
    assert_eq!(workers["cpu"]["context_bytes"], 8192);
    assert_eq!(workers["cpu"]["slot_limit"], 1);
    assert_eq!(workers["cpu"]["capabilities"], json!(["rust"]));
    assert!(workers["cpu"]["observation"].is_null());
    assert_eq!(workers["main"]["blocked"], "requires --allow subscription");
    assert_eq!(workers["api"]["blocked"], "requires --allow api");
    assert_eq!(workers["peer"]["remote"], true);
    assert_eq!(workers["peer"]["peer"], "mac-mini");
    assert_eq!(workers["peer"]["blocked"], "requires --allow ssh");
    assert!(workers.get("off").is_none());
    assert_eq!(view["disabled_workers"]["off"]["group"], "desktop");
    assert_eq!(view["actions"]["team"]["readers"], json!(["alias"]));
    assert_eq!(view["eligible_actions"].as_object().unwrap().len(), 1);
    assert_eq!(view["queue"]["counts"], json!({}));
    assert!(view["queue"].get("jobs").is_none());
    assert_eq!(view["pending_reservations"], 0);
    let granted = f.cli(&["status", "--jobs", "--all-in"]);
    assert_eq!(granted["queue"]["jobs"], json!([]));
    assert_eq!(granted["workers"]["cpu"].get("peer"), Some(&Value::Null));
    assert_eq!(
        granted["workers"]["main"]["blocked"],
        "missing observation for week"
    );
    assert_eq!(granted["workers"]["api"]["state"], "blocked");
    assert_eq!(
        granted["windows"]["week"]["error"],
        "missing observation for week"
    );
    let table = f.raw(&["status", "--table"], 0);
    assert!(table.contains("no probes") && table.contains("missing observation"));
    assert!(!table.contains('%'));
    assert!(!f.root().join(".spool").exists());
    f.untouched();
}

#[test]
fn status_says_how_much_of_the_last_day_places_were_idle_and_why() {
    let f = Fleet::new();
    f.add("one", 0);
    let shows = |line: &str| {
        let table = f.raw(&["status", "--table"], 0);
        assert!(table.lines().any(|l| l == line), "{line}: {table}");
    };
    let nothing = json!({"says":"no record of the last day"});
    assert_eq!(f.cli(&["status"])["idle"], nothing);
    shows("Idle places  no record of the last day");

    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let hour = since.unwrap().as_secs() / 3600;
    let day = |now: Value, old: Value| {
        let mut hours = json!({});
        hours[(hour - 1).to_string()] = now;
        hours[(hour - 30).to_string()] = old;
        f.write(".spool/queue/places.json", &hours.to_string());
    };
    // What is older than a day does not count.
    let old = json!({"desktop":{"off":9_000_000}});
    day(
        json!({"desktop":{"works":2_000_000,"no_job":1_000_000,"limit":200_000},
            "shared":{"limit":800_000,"no_job":500_000}}),
        old.clone(),
    );
    let idle = &f.cli(&["status"])["idle"];
    assert_eq!(idle["ms"], 2_500_000);
    assert_eq!(idle["share_bps"], 5555);
    assert_eq!(idle["most"]["does"], "no_job");
    assert_eq!(idle["most"]["share_bps"], 3333);
    // An older version did not write down how long the queue ran.
    let says =
        "55% of the time that the queue ran in the last day. Most of it, 33%: no job was waiting";
    assert_eq!(idle["says"], says);
    shows(&format!("Idle places  {says}"));

    let ran = |ms: u64| json!({"":{"ran":ms},"desktop":{"works":3 * ms,"off":ms}});
    day(ran(12_000), old.clone());
    shows(
        "Idle places  25% of the 12s that the queue ran in the last day. Most of it, 25%: turned off",
    );
    let mut works = ran(9 * 3_600_000 + 720_000);
    works["desktop"].as_object_mut().unwrap().remove("off");
    day(works, old.clone());
    assert_eq!(f.cli(&["status"])["idle"]["share_bps"], 0);
    shows("Idle places  none in the 9h 12m that the queue ran in the last day");

    // Only older hours, and a file that nobody can read.
    day(json!({}), old);
    assert_eq!(f.cli(&["status"])["idle"], nothing);
    f.write(".spool/queue/places.json", "broken");
    assert_eq!(f.cli(&["status"])["idle"], nothing);
    f.untouched();
}

#[test]
fn status_counts_jobs_that_are_too_large_apart_from_other_blocked_ones() {
    let f = Fleet::new();
    let line = || {
        let table = f.raw(&["status", "--table"], 0);
        let mut lines = table.lines().filter(|line| line.starts_with("Too large"));
        lines.next().map(str::to_owned)
    };
    for id in ["one", "two", "other"] {
        f.add(id, 0);
    }
    assert_eq!(f.cli(&["status"])["queue"]["too_large"], 0);
    assert_eq!(line(), None);
    let large = "Nobody can take this job now.\nInput too large on every considered route: \
        writer minimum request 9000 bytes, largest rejected limit 8192 bytes. \
        Split into smaller jobs with the same checks.\n  cpu: input too large for cpu";
    let blocked = |id: &str, why: &str| {
        let path = format!(".spool/queue/jobs/{id}/receipt.json");
        let mut receipt = f.read(&path);
        receipt["status"] = json!("blocked");
        receipt["reason"] = json!("no_eligible_route");
        receipt["why"] = json!(why);
        f.write(&path, &receipt.to_string());
    };
    blocked("one", large);
    blocked("two", large);
    blocked("other", "Nobody can take this job now.\n  cpu: signed out");
    let q = &f.cli(&["status"])["queue"];
    assert_eq!(q["too_large"], 2, "{q}");
    assert_eq!(q["counts"], json!({"blocked":3}));
    let says = "Too large    2 wait, since no allowed route has room";
    assert_eq!(line().as_deref(), Some(says));
    // It goes on as smaller jobs.
    f.write(".spool/queue/jobs/two/split.json", "{}");
    assert_eq!(f.cli(&["status", "--jobs"])["queue"]["too_large"], 1);
    let says = "Too large    1 waits, since no allowed route has room";
    assert_eq!(line().as_deref(), Some(says));
    f.untouched();
}

#[test]
fn live_status_counts_shared_capacity_once_and_checks_whole_teams() {
    for units in [1, 2] {
        let f = Fleet::new();
        f.write("remaining", &(units * 100).to_string());
        let view = f.cli(&["status", "--live", "--refresh", "--all-in", "--jobs"]);
        assert_eq!(view["collectors"], json!({"meter":true}));
        assert_eq!(view["live"], true);
        assert_eq!(view["refreshed"], true);
        assert_eq!(view["dispatched"], false);
        assert_eq!(
            view["windows"]["week"]["observed_remaining_bps"],
            units * 100
        );
        for id in ["main", "alias", "cpu"] {
            assert!(f.root().join(format!("{id}.probe")).exists());
            assert_eq!(view["workers"][id]["state"], "ready");
            assert_eq!(
                view["workers"][id]["observation"]["evidence"],
                "worker_ready"
            );
            assert!(view["eligible_actions"][id].is_object());
        }
        assert!(!f.root().join("api.probe").exists());
        assert!(!f.root().join("off.probe").exists());
        assert_eq!(view["workers"]["main"]["funding"]["funded"], units);
        assert_eq!(view["workers"]["alias"]["funding"]["funded"], units);
        // Both aliases are eligible individually. The team needs two units
        // but only one slot because the writer follows the reader.
        assert_eq!(view["eligible_actions"]["team"].is_object(), units == 2);
        let calls = &view["mix"]["calls"];
        assert_eq!(
            calls["alias"].as_u64().unwrap() + calls["main"].as_u64().unwrap(),
            1
        );
        assert_eq!(
            view["mix"]["windows"]["week"],
            json!({"budget":1,"planned":1})
        );
        assert_eq!(f.read(".spool/capacity.json")["spent"], json!({}));
        assert!(!f.root().join("dispatch").exists());
        assert!(!f.root().join("checked").exists());
    }
}

#[test]
fn live_probe_costs_are_visible_to_the_same_capacity_snapshot() {
    let f = Fleet::new();
    f.write("probe-cost", "");
    let view = f.cli(&["status", "--live", "--refresh", "--all-in"]);
    assert_eq!(view["windows"]["week"]["observed_remaining_bps"], 0);
    assert_eq!(view["workers"]["main"]["funding"]["funded"], 0);
}

#[test]
fn live_status_never_probes_a_worker_that_is_turned_off() {
    let f = Fleet::new();
    let live = ["status", "--live", "--refresh", "--all-in"];
    let probes = || {
        ["alias", "api", "cpu", "main"]
            .iter()
            .filter(|id| f.root().join(format!("{id}.probe")).exists())
            .count()
    };
    f.cli(&["pool", "--off", "cpu"]);
    assert_eq!(f.cli(&live)["workers"]["cpu"]["state"], "blocked");
    assert_eq!(probes(), 2);
    f.cli(&["pool", "--on", "cpu"]);
    assert_eq!(f.cli(&live)["workers"]["cpu"]["state"], "ready");
    assert_eq!(probes(), 3);
}

#[test]
fn stale_or_withdrawn_usage_never_displays_a_percentage_or_funds_aliases() {
    let f = Fleet::new();
    f.cli(&["status", "--refresh", "--all-in"]);
    let fresh = f.raw(&["status", "--table", "--all-in"], 0);
    assert!(fresh.contains("99.00%") && fresh.contains("1.00%"));
    // Age the persisted sample without waiting for a real provider clock.
    let path = ".spool/capacity.json";
    let mut ledger = f.read(path);
    let observed = &mut ledger["usage"]["week"]["observation"]["observed_at"];
    *observed = json!(observed.as_u64().unwrap() - 600);
    f.write(path, &ledger.to_string());
    let stale = f.cli(&["status", "--all-in"]);
    assert_eq!(
        stale["windows"]["week"]["error"],
        "stale observation for week"
    );
    assert_eq!(stale["workers"]["main"]["state"], "blocked");
    assert_eq!(stale["workers"]["alias"]["funding"]["funded"], 0);
    assert_eq!(stale["mix"]["calls"], json!({}));
    let table = f.raw(&["status", "--table", "--all-in"], 0);
    assert!(table.contains("stale observation") && !table.contains('%'));
    f.write("fault", "");
    let failed: Value =
        serde_json::from_str(&f.raw(&["status", "--all-in", "--refresh"], 1)).unwrap();
    assert_eq!(failed["status"], "blocked");
    assert_eq!(failed["collectors"]["meter"], false);
    assert_eq!(failed["windows"]["week"]["error"], "collector unavailable");
    assert_eq!(failed["next"], "check_capacity");
    assert_eq!(failed["workers"]["cpu"]["state"], "eligible");
    assert_eq!(failed["mix"]["calls"], json!({}));
    let cached = f.raw(&["status", "--table"], 0);
    assert!(cached.contains("unavailable") && !cached.contains('%'));
    assert!(!f.root().join("dispatch").exists());
}

#[test]
fn a_full_capacity_check_never_suggests_running_itself_again() {
    let f = Fleet::new();
    f.write("cpu.invalid", "");
    f.write("remaining", "0");
    let command = "spool status --all-in --refresh";
    let partial = f.cli(&["status", "--live"]);
    assert_eq!(partial["next"], "check_capacity");
    assert!(partial["message"].as_str().unwrap().contains(command));
    let full = f.cli(&["status", "--live", "--all-in", "--refresh"]);
    assert_eq!(full["next"], "check_capacity");
    let message = full["message"].as_str().unwrap();
    assert!(!message.contains(command), "{message}");
    assert!(message.contains("blocked workers"), "{message}");
    // The reasons it points to are in the same view.
    assert!(full["workers"]["cpu"]["blocked"].is_string());
    assert!(full["workers"]["main"]["blocked"].is_string());
}

#[test]
fn bad_probes_remain_metadata_only_and_never_authorize_a_worker() {
    let f = Fleet::new();
    f.write("cpu.invalid", "");
    let view = f.cli(&["status", "--live"]);
    assert_eq!(view["workers"]["cpu"]["state"], "blocked");
    assert_eq!(
        view["workers"]["cpu"]["observation"]["evidence"],
        "invalid_probe"
    );
    assert_eq!(view["eligible_actions"], json!({}));
    assert_eq!(view["next"], "check_capacity");
    assert!(!f.root().join("meter.ran").exists());
    assert!(!f.root().join("dispatch").exists());
    assert!(!f.root().join("main.probe").exists());
}

#[test]
fn private_description_checks_frozen_inputs_and_excludes_commands_and_source() {
    let f = Fleet::new();
    f.add("sample", 1);
    f.write("mission.json", "changed");
    f.write("PRIVATE_FILE", "new source");
    let view = f.cli(&["status", "--jobs"]);
    assert_eq!(view["next"], "start_consumer");
    let all = f.cli(&["queue", "status", "--all"]);
    assert_eq!(view["queue"]["jobs"], all["jobs"]);
    let detail = f.cli(&["queue", "describe", "sample"]);
    assert_eq!(
        detail,
        json!({
            "version":1,"id":"sample","family":"checks","goal":"PRIVATE_GOAL",
            "files":["PRIVATE_FILE","PRIVATE_CONTEXT"],"writable":["PRIVATE_FILE"],
            "resources":["cpu"],"attempts":2,"budget":2,"guards":1
        })
    );
    let script = fs::read_to_string(f.root().join("helper.py")).unwrap();
    f.write("helper.py", "changed verifier");
    f.raw(&["queue", "describe", "sample"], 2);
    f.write("helper.py", &script);
    f.write(
        ".spool/queue/jobs/sample/source/PRIVATE_FILE",
        "changed snapshot",
    );
    f.raw(&["queue", "describe", "sample"], 2);
    f.untouched();
}

#[test]
fn an_inflight_snapshot_shows_the_reserved_slot_and_final_verified_receipt() {
    let f = Fleet::new();
    f.write("during", "");
    f.add("watch", 1);
    let done = f.cli(&["queue", "work", "--jobs", "1"]);
    assert_eq!(done["counts"], json!({"verified":1}));
    let live = f.read("inflight.json");
    assert!(!live.to_string().contains("PRIVATE_"));
    assert_eq!(live["queue"]["consumer_active"], true);
    assert_eq!(live["queue"]["jobs"][0]["pending"], true);
    assert_eq!(live["queue"]["jobs"][0]["status"], "running");
    assert_eq!(live["queue"]["counts"], json!({"running":1}));
    assert_eq!(live["queue"]["units"], 1);
    assert_eq!(live["pending_reservations"], 1);
    assert_eq!(live["groups"]["desktop"]["active"], 1);
    assert_eq!(live["groups"]["desktop"]["remaining"], 29);
    assert_eq!(live["workers"]["cpu"]["funding"]["free_slots"], 0);
    assert_eq!(live["workers"]["cpu"]["state"], "blocked");
    assert_eq!(live["next"], "working");
    let after = f.cli(&["status", "--jobs"]);
    assert_eq!(after["queue"]["consumer_active"], false);
    assert_eq!(after["queue"]["counts"], json!({"verified":1}));
    assert_eq!(
        after["queue"]["last_verified_at"],
        after["queue"]["jobs"][0]["updated_at"]
    );
    assert_eq!(after["queue"]["jobs"][0]["writer"], "cpu");
    assert_eq!(after["pending_reservations"], 0);
    assert_eq!(after["groups"]["desktop"]["active"], 0);
    assert_eq!(after["groups"]["desktop"]["used"], 1);
    assert_eq!(after["groups"]["desktop"]["remaining"], 29);
    assert_eq!(after["workers"]["cpu"]["funding"]["free_slots"], 1);
    assert_eq!(after["next"], "idle");
    let run = f.cli(&["status", "q-watch"]);
    assert_eq!(run["status"], "verified");
    assert_eq!(run["pending"], false);
    assert!(run.get("queue").is_none());
    assert_eq!(
        fs::read_to_string(f.root().join("dispatch"))
            .unwrap()
            .lines()
            .count(),
        1
    );
}

#[test]
fn older_receipts_are_visible_without_inflating_the_current_backlog() {
    let mut f = Fleet::new();
    let old = f.add("done", 1);
    f.cli(&["queue", "work"]);
    f.add("waiting", 10);
    let before = f.cli(&["status", "--jobs"]);
    assert_eq!(before["queue"]["counts"], json!({"queued":1,"verified":1}));
    assert_eq!(before["next"], "start_consumer");
    f.pool["groups"]["desktop"]["limit"] = json!(31);
    let switched = f.cli(&["status", "--jobs"]);
    assert_ne!(old["pool_sha256"], switched["pool_sha256"]);
    assert_eq!(switched["next"], "start_consumer");
    assert_eq!(switched["queue"]["all_counts"], before["queue"]["counts"]);
    assert_eq!(switched["queue"]["counts"], json!({"queued":1}));
    assert_eq!(switched["queue"]["units"], 0);
    assert!(switched["queue"]["last_verified_at"].is_null());
    assert_eq!(switched["queue"]["other_pool_pending"], 0);
    assert_eq!(switched["queue"]["jobs"], before["queue"]["jobs"]);
    f.add("new", 200);
    let current = f.cli(&["status", "--jobs"]);
    let q = &current["queue"];
    assert_eq!(q["counts"], json!({"queued":2}));
    assert_eq!(q["all_counts"], json!({"queued":2,"verified":1}));
    assert_eq!(q["jobs"][0]["id"], "new");
    assert_eq!(q["jobs"][0]["pool_sha256"], current["pool_sha256"]);
    assert_eq!(q["jobs"][1]["pool_sha256"], old["pool_sha256"]);
    assert_eq!(q["jobs"], f.cli(&["queue", "status", "--all"])["jobs"]);
    let table = f.raw(&["status", "--table"], 0);
    assert!(table.contains("All revisions") && table.contains("1 verified"));
    f.cli(&["queue", "pause"]);
    assert_eq!(f.cli(&["status"])["next"], "paused");
    f.cli(&["queue", "resume"]);
    assert_eq!(f.cli(&["status"])["next"], "start_consumer");
}

#[test]
fn uncertain_charges_survive_pool_changes_until_explicit_settlement() {
    let mut f = Fleet::new();
    f.write("lost", "");
    f.add("missing", 1);
    f.cli(&["queue", "work"]);
    let view = f.cli(&["status", "--jobs"]);
    let q = &view["queue"];
    assert_eq!(view["next"], "reservations");
    assert_eq!(view["pending_reservations"], 1);
    assert_eq!(q["counts"], json!({"uncertain":1}));
    assert_eq!(q["units"], 1);
    assert_eq!(q["jobs"][0]["reason"], "unconfirmed_dispatch");
    assert_eq!(q["jobs"][0]["stage"], "transport");
    assert_eq!(q["jobs"][0]["pending"], true);
    let run: Value = serde_json::from_str(&f.raw(&["status", "q-missing"], 1)).unwrap();
    // A job goes by its own name too.
    let same: Value = serde_json::from_str(&f.raw(&["status", "missing"], 1)).unwrap();
    assert_eq!((&same["pending"], &same), (&json!(true), &run));
    assert_eq!(run["status"], "uncertain");
    assert_eq!(run["units"], 1);
    f.pool["groups"]["desktop"]["limit"] = json!(32);
    let other = f.cli(&["status", "--jobs"]);
    assert_eq!(other["next"], "reservations");
    assert_eq!(other["pending_reservations"], 1);
    assert_eq!(other["queue"]["counts"], json!({"uncertain":1}));
    assert_eq!(other["queue"]["other_pool_pending"], 0);
    assert_eq!(other["queue"]["jobs"], q["jobs"]);
    // The synthetic process has exited. Settlement keeps its debit.
    f.cli(&["settle", "q-missing", "--workers-stopped"]);
    let settled = f.cli(&["status", "--jobs"]);
    assert_eq!(settled["queue"]["all_counts"], json!({"abandoned":1}));
    assert_eq!(settled["queue"]["other_pool_pending"], 0);
    assert_eq!(settled["pending_reservations"], 0);
    assert_eq!(settled["workers"]["cpu"]["funding"]["funded"], 31);
    assert_eq!(
        fs::read_to_string(f.root().join("dispatch"))
            .unwrap()
            .lines()
            .count(),
        1
    );
}

#[test]
fn a_damaged_job_needs_a_review_and_an_interrupted_one_goes_on_by_itself() {
    let f = Fleet::new();
    f.add("interrupted", 1);
    let path = ".spool/queue/jobs/interrupted/receipt.json";
    let mut receipt = f.read(path);
    receipt["status"] = json!("running");
    f.write(path, &receipt.to_string());
    assert_eq!(f.cli(&["status"])["next"], "start_consumer");

    f.add("broken", 0);
    f.write(
        ".spool/queue/jobs/broken/receipt.json",
        r#"{"status":"PRIVATE_MALFORMED"}"#,
    );
    let view = f.cli(&["status", "--jobs"]);
    assert_eq!(view["next"], "review");
    assert_eq!(view["queue"]["unreadable"], 1);
    assert_eq!(view["queue"]["counts"], json!({"interrupted":1}));
    assert_eq!(view["queue"]["jobs"].as_array().unwrap().len(), 1);
    assert_eq!(view["queue"]["jobs"][0]["id"], "interrupted");
    assert!(!view.to_string().contains("broken"));
    let table = f.raw(&["status", "--table"], 0);
    assert!(table.contains("1 waiting   1 to inspect"), "{table}");
    f.untouched();
}

#[test]
fn large_snapshots_preserve_order_and_distinguish_settled_from_pending_claims() {
    let f = Fleet::new();
    f.add("seed", 0);
    let seed = f.read(".spool/queue/jobs/seed/receipt.json");
    let binding = "b".repeat(64);
    // Cross the parallel read threshold with equal-priority, equal-age jobs
    // written in reverse order. The only valid tie-breaker is the job ID.
    for i in (0..260).rev() {
        let id = format!("item-{i:03}");
        let run = format!("q-{id}");
        let dir = format!(".spool/queue/jobs/{id}");
        fs::create_dir(f.root().join(&dir)).unwrap();
        let mut row = seed.clone();
        row["id"] = json!(id);
        row["run"] = json!(run);
        if i < 2 {
            row["status"] = json!("running");
            row["action"] = json!("cpu");
            row["binding"] = json!(binding);
            let mut record = json!({"id":run,"action":"cpu","batch_sha256":binding,
                "input_sha256":seed["input_sha256"],"pool_sha256":seed["pool_sha256"],
                "policy_sha256":"p","status":"abandoned","units":2,"events":[],"replies":{}});
            if i == 1 {
                record["status"] = json!("running");
                record["units"] = json!(1);
                record["events"] = json!([{"seq":0,"run":run,"at":1,"event":"dispatch",
                    "detail":{"step":1,"role":"writer","workers":["cpu"],"units":1}}]);
            }
            fs::create_dir_all(f.root().join(format!(".spool/runs/{run}"))).unwrap();
            f.write(
                &format!(".spool/runs/{run}/record.json"),
                &record.to_string(),
            );
        } else if i == 2 {
            row["status"] = json!("held");
            row["pool_sha256"] = json!("old");
        } else if i == 3 || i == 257 {
            row["status"] = json!("PRIVATE_DAMAGED");
        }
        f.write(&format!("{dir}/receipt.json"), &row.to_string());
    }
    f.write(
        ".spool/capacity.json",
        &json!({"spent":{},"pending":{"q-item-001":{
            "groups":["desktop"],"step":1,"role":"writer","total_units":1,"until":4102444800u64}}})
        .to_string(),
    );
    let view = f.cli(&["status", "--jobs"]);
    let q = &view["queue"];
    let details = f.cli(&["queue", "status", "--all"]);
    assert_eq!(
        q["counts"],
        json!({"abandoned":1,"held":1,"uncertain":1,"queued":256})
    );
    assert_eq!(q["units"], 3);
    assert_eq!(q["other_pool_pending"], 0);
    assert_eq!(q["unreadable"], 2);
    assert_eq!(details["unreadable"], json!(["item-003", "item-257"]));
    assert_eq!(q["all_counts"], details["counts"]);
    assert_eq!(q["jobs"], details["jobs"]);
    let jobs = q["jobs"].as_array().unwrap();
    assert!(
        jobs.windows(2)
            .all(|w| w[0]["id"].as_str() < w[1]["id"].as_str())
    );
    assert_eq!(jobs[0]["status"], "abandoned");
    assert_eq!(jobs[1]["pending"], true);
    assert_eq!(jobs[1]["status"], "uncertain");
    f.untouched();
}

#[test]
fn incompatible_status_modes_fail_before_any_collector_or_probe() {
    let f = Fleet::new();
    for args in [
        &["status", "id", "--jobs"][..],
        &["status", "id", "--table"],
        &["status", "id", "--refresh"],
        &["status", "id", "--live"],
        &["status", "id", "--all-in"],
        &["status", "id", "--allow", "api"],
        &["status", "--jobs", "--table"],
    ] {
        f.raw(args, 2);
    }
    assert!(!f.root().join(".spool").exists());
    f.untouched();
}

#[test]
fn each_inherited_scope_is_listed_once_in_declaration_order() {
    let mut f = Fleet::new();
    f.pool["windows"]["short"] = json!({"kind":"rolling","limit":5,"seconds":300});
    f.pool["windows"]["model"] = json!({"kind":"rolling","limit":9,"seconds":300});
    f.pool["groups"]["shared"]["windows"] = json!(["week", "short"]);
    for key in ["main", "off"] {
        f.pool["resources"][key]["group"] = json!("shared");
        f.pool["resources"][key]["windows"] = json!(["short", "model", "week", "model"]);
    }
    let view = f.cli(&["status", "--refresh", "--all-in"]);
    let expected = json!(["week", "short", "model"]);
    assert_eq!(view["workers"]["main"]["windows"], expected);
    assert_eq!(view["disabled_workers"]["off"]["windows"], expected);
    assert_eq!(view["workers"]["main"]["funding"]["funded"], 1);
    assert_eq!(view["mix"]["windows"]["week"]["planned"], 1);
}

#[test]
fn exhaustion_and_returned_percentages_remain_distinct_from_dispatch_units() {
    let f = Fleet::new();
    let poll = ["status", "--refresh", "--all-in"];
    f.write("remaining", "0");
    let empty = f.cli(&poll);
    assert_eq!(empty["windows"]["week"]["observed_remaining_bps"], 0);
    assert_eq!(empty["windows"]["week"]["remaining"], 0);
    let text = f.raw(&["status", "--table"], 0);
    assert!(text.contains("100.00%"));
    f.write("remaining", "6250");
    let pending = f.cli(&poll);
    let w = &pending["windows"]["week"];
    assert_eq!(w["observed_remaining_bps"], 6250);
    assert_eq!(w["remaining"], 0);
    assert_eq!(w["doubt"], true);
    assert_eq!(pending["workers"]["main"]["state"], "blocked");
    let text = f.raw(&["status", "--table"], 0);
    assert!(
        text.contains("37.50%") && text.contains("62.50%") && text.contains("reading it once more")
    );
    // Make the previous poll old enough for confirmation in this isolated
    // ledger, keeping the advertised reset, pool and revision unchanged.
    let path = ".spool/capacity.json";
    let mut ledger = f.read(path);
    let first = &mut ledger["usage"]["week"]["observation"];
    first["observed_at"] = json!(first["observed_at"].as_u64().unwrap() - 35);
    first["doubt"]["at"] = json!(first["doubt"]["at"].as_u64().unwrap() - 35);
    f.write(path, &ledger.to_string());
    f.write("remaining", "6100");
    let restored = f.cli(&poll);
    let confirmed = &restored["windows"]["week"];
    assert!(confirmed["doubt"].is_null());
    assert_eq!(confirmed["remaining"], 61);
    assert_eq!(restored["workers"]["alias"]["state"], "eligible");
    assert_eq!(restored["pending_reservations"], 0);
    assert!(!f.root().join("dispatch").exists());
}

#[test]
fn live_status_never_probes_workers_whose_window_reading_is_unconfirmed() {
    let f = Fleet::new();
    let poll = ["status", "--refresh", "--all-in"];
    f.write("remaining", "0");
    f.cli(&poll);
    f.write("remaining", "6250");
    let pending = f.cli(&poll);
    assert_eq!(pending["windows"]["week"]["doubt"], true);

    let live = f.cli(&["status", "--live", "--all-in"]);
    assert!(f.root().join("cpu.probe").exists());
    for id in ["main", "alias"] {
        assert!(!f.root().join(format!("{id}.probe")).exists());
        assert_eq!(live["workers"][id]["state"], "blocked");
    }
}

#[test]
fn nested_program_arguments_remain_outside_worker_metadata() {
    let mut f = Fleet::new();
    let command = |tail: &[&str]| json!([&["python3", "-I", "kit/worker.py"], tail].concat());
    f.pool["resources"]["main"]["command"] = command(&[
        "acp",
        "--model",
        "adapter-model",
        "--",
        "cursor-agent",
        "--model",
        "PRIVATE_NESTED_MODEL",
    ]);
    let main = &f.cli(&["status"])["workers"]["main"];
    assert_eq!(main["tool"], json!("acp"));
    assert_eq!(main["model"], json!("adapter-model"));
    f.pool["resources"]["main"]["command"] = command(&[
        "acp",
        "--",
        "cursor-agent",
        "--model",
        "PRIVATE_NESTED_MODEL",
    ]);
    let main = &f.cli(&["status"])["workers"]["main"];
    assert_eq!(main["tool"], json!("acp"));
    assert_eq!(main["model"], json!(null));
    f.untouched();
}

#[test]
fn arguments_of_a_similarly_named_program_are_never_shown_as_its_tool() {
    let mut f = Fleet::new();
    for id in ["main", "off"] {
        f.pool["resources"][id]["command"] =
            json!(["python3", "-I", "kit/my-worker.py", "secret-token"]);
    }
    let view = f.cli(&["status", "--jobs"]);
    assert_eq!(view["workers"]["main"]["tool"], json!(null));
    assert_eq!(view["disabled_workers"]["off"]["tool"], json!(null));
    f.untouched();
}

#[test]
fn a_worker_is_described_by_its_tool_and_model() {
    let mut f = Fleet::new();
    let command = |tail: &[&str]| json!([&["python3", "-I", "kit/worker.py"], tail].concat());
    f.pool["resources"]["main"]["command"] = command(&["agy", "--model", "gemini-4-neon-low"]);
    f.pool["resources"]["alias"]["command"] = command(&["grok", "--replace"]);
    f.write("pool.json", &f.pool.to_string());
    let workers = &f.cli(&["status"])["workers"];
    let said = |id: &str| (workers[id]["tool"].clone(), workers[id]["model"].clone());
    assert_eq!(said("main"), (json!("agy"), json!("gemini-4-neon-low")));
    assert_eq!(said("alias"), (json!("grok"), json!(null)));
    assert_eq!(said("api"), (json!(null), json!(null)));
    // What it is comes from its adapter, and a name proves nothing.
    let is = |id: &str| (workers[id]["kind"].clone(), workers[id]["provider"].clone());
    assert_eq!(is("main"), (json!("cli"), json!("agy")));
    assert_eq!(is("alias"), (json!("cli"), json!("grok")));
    assert_eq!(is("api"), (json!("api"), json!(null)));
    assert_eq!(is("cpu"), (json!("worker"), json!(null)));
    // Without an adapter of its own, the program after `--` says it, if Spool knows that one.
    for (program, known) in [
        ("/opt/bin/cursor-agent", json!("cursor")),
        ("goose", json!("goose")),
        ("PRIVATE_PROGRAM", json!(null)),
    ] {
        let words = ["acp", "--project", "/code", "--", program, "acp"];
        f.pool["resources"]["main"]["command"] = command(&words);
        f.write("pool.json", &f.pool.to_string());
        let main = &f.cli(&["status"])["workers"]["main"];
        assert_eq!((&main["kind"], &main["provider"]), (&json!("cli"), &known));
    }
}

#[test]
fn a_worker_can_be_turned_off_without_changing_the_pool() {
    let f = Fleet::new();
    let before = f.cli(&["status"]);
    assert_eq!(before["workers"]["cpu"]["off"], false);
    f.cli(&["pool", "--off", "cpu"]);
    let after = f.cli(&["status"]);
    assert_eq!(after["pool_sha256"], before["pool_sha256"]);
    let cpu = &after["workers"]["cpu"];
    assert_eq!(cpu["off"], true);
    assert_eq!(cpu["state"], "blocked");
    assert_eq!(cpu["blocked"], "cpu is turned off");
    assert_eq!(after["workers"]["main"]["off"], false);
    assert!(after["eligible_actions"].get("cpu").is_none());
    f.cli(&["pool", "--on", "cpu"]);
    assert_eq!(f.cli(&["status"])["workers"]["cpu"]["state"], "eligible");
    assert!(
        f.raw(&["pool", "--off", "nobody"], 2)
            .contains("unknown worker")
    );
    let error = f.raw(&["pool", "--on", "off"], 2);
    assert!(error.contains("disabled in the pool file"));
    f.untouched();
}

#[test]
fn doctor_reports_a_damaged_ledger_before_probing_any_worker() {
    let f = Fleet::new();
    let path = ".spool/capacity.json";
    fs::create_dir(f.root().join(".spool")).unwrap();
    f.write(path, "{\"spent\":");
    f.raw(&["doctor", "--live"], 2);
    f.untouched();
    // The same command probes once the ledger is readable again.
    fs::remove_file(f.root().join(path)).unwrap();
    let report = f.cli(&["doctor", "--live"]);
    assert_eq!(
        report["resources"]["cpu"]["observation"]["state"],
        "available"
    );
    assert!(f.root().join("cpu.probe").exists());
}

#[test]
fn doctor_leaves_out_who_is_not_switched_on() {
    let report = Fleet::new().cli(&["doctor"]);
    assert!(report["resources"]["cpu"].is_object(), "{report}");
    assert!(report["resources"]["off"].is_null(), "{report}");
}

#[test]
fn doctor_never_probes_workers_whose_group_has_spent_its_limit() {
    let mut f = Fleet::new();
    f.pool["groups"]["shared"]["billing"] = json!("local");
    fs::create_dir(f.root().join(".spool")).unwrap();
    let spend = |units: u64| {
        let ledger = json!({"spent":{"shared":units},"pending":{}});
        f.write(".spool/capacity.json", &ledger.to_string());
    };
    let probes = || {
        ["alias", "api", "cpu", "main"]
            .iter()
            .filter(|id| f.root().join(format!("{id}.probe")).exists())
            .count()
    };
    spend(20);
    let report = f.cli(&["doctor", "--live"]);
    assert_eq!(probes(), 1);
    assert!(f.root().join("cpu.probe").exists());
    for id in ["main", "alias"] {
        let worker = &report["resources"][id];
        assert_eq!(worker["remaining_units"], 0);
        assert!(worker["blocked"].is_string());
        assert!(worker["observation"].is_null());
    }
    // One unit left is enough to make the answer useful again.
    spend(19);
    f.cli(&["doctor", "--live"]);
    assert_eq!(probes(), 3);
}

#[test]
fn doctor_never_probes_workers_whose_group_has_expired() {
    let mut f = Fleet::new();
    f.pool["groups"]["cash"]["billing"] = json!("credit");
    f.pool["groups"]["cash"]["expires_at"] = json!(1);
    let live = ["doctor", "--live", "--allow", "credit"];
    let report = f.cli(&live);
    assert!(f.root().join("cpu.probe").exists());
    assert!(!f.root().join("api.probe").exists());
    let worker = &report["resources"]["api"];
    assert!(worker["blocked"].is_string());
    assert!(worker["observation"].is_null());
    // The same worker is probed while its group is still valid.
    f.pool["groups"]["cash"]["expires_at"] = json!(4102444800u64);
    f.cli(&live);
    assert!(f.root().join("api.probe").exists());
}

#[test]
fn doctor_never_probes_workers_that_cost_more_than_their_group_has_left() {
    let mut f = Fleet::new();
    f.pool["groups"]["cash"]["billing"] = json!("local");
    f.pool["resources"]["api"]["units"] = json!(2);
    fs::create_dir(f.root().join(".spool")).unwrap();
    let spend = |units: u64| {
        let ledger = json!({"spent":{"cash":units},"pending":{}});
        f.write(".spool/capacity.json", &ledger.to_string());
    };
    spend(2);
    let report = f.cli(&["doctor", "--live"]);
    assert!(f.root().join("cpu.probe").exists());
    assert!(!f.root().join("api.probe").exists());
    let worker = &report["resources"]["api"];
    assert_eq!(worker["remaining_units"], 1);
    assert!(worker["blocked"].is_string());
    assert!(worker["observation"].is_null());
    // Exactly enough units for one call make the answer useful again.
    spend(1);
    f.cli(&["doctor", "--live"]);
    assert!(f.root().join("api.probe").exists());
}

#[test]
fn doctor_never_probes_workers_whose_group_has_no_free_slots() {
    let f = Fleet::new();
    fs::create_dir(f.root().join(".spool")).unwrap();
    f.write(
        ".spool/capacity.json",
        &json!({"spent":{},"pending":{"q-busy":{
            "groups":["desktop"],"step":1,"role":"writer","total_units":1,"until":4102444800u64}}})
        .to_string(),
    );
    let report = f.cli(&["doctor", "--live"]);
    assert!(!f.root().join("cpu.probe").exists());
    let worker = &report["resources"]["cpu"];
    assert_eq!(worker["free_slots"], 0);
    assert!(worker["blocked"].is_string());
    assert!(worker["observation"].is_null());
    // Clearing the reservation frees the slot so the probe is useful again.
    f.write(".spool/capacity.json", r#"{"spent":{},"pending":{}}"#);
    let report = f.cli(&["doctor", "--live"]);
    assert!(f.root().join("cpu.probe").exists());
    assert_eq!(report["resources"]["cpu"]["free_slots"], 1);
    assert!(report["resources"]["cpu"]["blocked"].is_null());
}

#[test]
fn doctor_never_probes_workers_whose_saved_window_is_exhausted() {
    // One unit left is enough to make the answer useful.
    for (remaining, useful) in [("0", false), ("100", true)] {
        let f = Fleet::new();
        f.write("remaining", remaining);
        f.cli(&["status", "--refresh", "--all-in"]);
        let report = f.cli(&["doctor", "--live", "--allow", "subscription"]);
        assert!(f.root().join("cpu.probe").exists());
        for id in ["main", "alias"] {
            assert_eq!(f.root().join(format!("{id}.probe")).exists(), useful);
            let worker = &report["resources"][id];
            assert_eq!(worker["blocked"].is_null(), useful);
            assert_eq!(worker["observation"].is_object(), useful);
        }
    }
}

#[test]
fn doctor_never_probes_a_worker_that_is_turned_off() {
    let f = Fleet::new();
    f.cli(&["pool", "--off", "cpu"]);
    let report = f.cli(&["doctor", "--live"]);
    assert!(!f.root().join("cpu.probe").exists());
    let worker = &report["resources"]["cpu"];
    assert_eq!(worker["blocked"], "cpu is turned off");
    assert!(worker["observation"].is_null());
    // Turning the worker back on makes the probe useful again.
    f.cli(&["pool", "--on", "cpu"]);
    let report = f.cli(&["doctor", "--live"]);
    assert!(f.root().join("cpu.probe").exists());
    assert!(report["resources"]["cpu"]["blocked"].is_null());
    assert!(report["resources"]["cpu"]["observation"].is_object());
}

#[test]
fn live_status_never_probes_workers_whose_group_has_spent_its_limit() {
    let mut f = Fleet::new();
    f.pool["groups"]["shared"]["billing"] = json!("local");
    fs::create_dir(f.root().join(".spool")).unwrap();
    let spend = |units: u64| {
        let ledger = json!({"spent":{"shared":units},"pending":{}});
        f.write(".spool/capacity.json", &ledger.to_string());
    };
    let probed = |id: &str| f.root().join(format!("{id}.probe")).exists();
    spend(20);
    let view = f.cli(&["status", "--live"]);
    assert!(probed("cpu"));
    assert_eq!(view["workers"]["cpu"]["state"], "ready");
    for id in ["main", "alias"] {
        assert!(!probed(id), "{id} was probed without any units left");
        assert_eq!(view["workers"][id]["state"], "blocked");
    }
    // One unit left is enough to make the answer useful again.
    spend(19);
    f.cli(&["status", "--live"]);
    assert!(probed("main") && probed("alias"));
}

#[test]
fn live_status_never_probes_workers_that_cost_more_than_their_group_has_left() {
    let mut f = Fleet::new();
    f.pool["groups"]["cash"]["billing"] = json!("local");
    f.pool["resources"]["api"]["units"] = json!(2);
    fs::create_dir(f.root().join(".spool")).unwrap();
    let spend = |units: u64| {
        let ledger = json!({"spent":{"cash":units},"pending":{}});
        f.write(".spool/capacity.json", &ledger.to_string());
    };
    spend(2);
    let view = f.cli(&["status", "--live"]);
    assert!(f.root().join("cpu.probe").exists());
    assert!(!f.root().join("api.probe").exists());
    assert_eq!(view["workers"]["api"]["state"], "blocked");
    assert!(view["workers"]["api"]["observation"].is_null());
    // Exactly enough units for one call make the answer useful again.
    spend(1);
    let view = f.cli(&["status", "--live"]);
    assert!(f.root().join("api.probe").exists());
    assert_eq!(view["workers"]["api"]["state"], "ready");
}

#[test]
fn live_status_never_probes_workers_whose_group_has_no_free_slots() {
    let mut f = Fleet::new();
    f.pool["groups"]["cash"]["billing"] = json!("local");
    fs::create_dir(f.root().join(".spool")).unwrap();
    f.write(
        ".spool/capacity.json",
        &json!({"spent":{},"pending":{"q-busy":{
            "groups":["desktop"],"step":1,"role":"writer","total_units":1,"until":4102444800u64}}})
        .to_string(),
    );
    let view = f.cli(&["status", "--live"]);
    assert!(f.root().join("api.probe").exists());
    assert!(!f.root().join("cpu.probe").exists());
    let worker = &view["workers"]["cpu"];
    assert_eq!(worker["funding"]["free_slots"], 0);
    assert_eq!(worker["state"], "blocked");
    assert!(worker["observation"].is_null());
    // Clearing the reservation frees the slot so the probe is useful again.
    f.write(".spool/capacity.json", r#"{"spent":{},"pending":{}}"#);
    let view = f.cli(&["status", "--live"]);
    assert!(f.root().join("cpu.probe").exists());
    assert_eq!(view["workers"]["cpu"]["funding"]["free_slots"], 1);
    assert_eq!(view["workers"]["cpu"]["state"], "ready");
}

#[test]
fn live_status_never_probes_workers_whose_saved_window_is_exhausted() {
    let f = Fleet::new();
    let probes = || {
        ["alias", "api", "cpu", "main"]
            .iter()
            .filter(|id| f.root().join(format!("{id}.probe")).exists())
            .count()
    };
    f.write("remaining", "0");
    f.cli(&["status", "--refresh", "--all-in"]);
    assert_eq!(probes(), 0);
    let view = f.cli(&["status", "--live", "--all-in"]);
    assert_eq!(probes(), 1);
    assert_eq!(view["workers"]["cpu"]["state"], "ready");
    for id in ["main", "alias"] {
        assert_eq!(view["workers"][id]["state"], "blocked");
    }
    // A new reading may return capacity, so the probes are useful again.
    f.cli(&["status", "--live", "--refresh", "--all-in"]);
    assert_eq!(probes(), 3);
}

#[test]
fn a_paused_queue_does_not_hide_an_outstanding_reservation() {
    let mut f = Fleet::new();
    f.write("lost", "");
    f.add("missing", 1);
    f.cli(&["queue", "work"]);
    f.pool["groups"]["desktop"]["limit"] = json!(32);
    f.cli(&["queue", "pause"]);
    let view = f.cli(&["status"]);
    assert_eq!(view["queue"]["paused"], true);
    assert_eq!(view["pending_reservations"], 1);
    assert_eq!(view["next"], "reservations");
    // Once nothing is reserved, the pause is what remains to report.
    f.cli(&["settle", "q-missing", "--workers-stopped"]);
    let settled = f.cli(&["status"]);
    assert_eq!(settled["pending_reservations"], 0);
    assert_eq!(settled["next"], "paused");
}

#[test]
fn a_call_that_broke_off_waits_for_its_agent_and_then_for_the_queue() {
    let f = Fleet::new();
    f.write("lost", "");
    f.add("missing", 1);
    f.cli(&["queue", "work"]);
    let view = f.cli(&["status"]);
    assert_eq!(view["next"], "reservations");
    let mut ledger = f.read(".spool/capacity.json");
    ledger["pending"]["q-missing"]["until"] = json!(1);
    f.write(".spool/capacity.json", &ledger.to_string());
    let view = f.cli(&["status"]);
    assert_eq!(view["next"], "start_consumer");
    assert_eq!(view["queue"]["counts"], json!({"uncertain":1}));
}

#[test]
fn live_status_overlaps_forty_probes_in_one_round() {
    let mut f = Fleet::new();
    let template = f.pool["resources"]["cpu"].clone();
    let mut resources = json!({});
    let mut actions = json!({});
    for i in 0..40 {
        let id = format!("w{i:02}");
        let mut worker = template.clone();
        let mut command = worker["command"].as_array().unwrap().clone();
        command[4] = json!(id.clone());
        worker["command"] = json!(command);
        resources[id.as_str()] = worker;
        actions[id.as_str()] = json!({"writer":id.clone()});
    }
    f.pool["default"] = json!("w00");
    f.pool["resources"] = resources;
    f.pool["actions"] = actions;
    f.write("probe-width", "40");
    // A loaded Windows runner can take longer than one probe's budget to start
    // forty interpreters. A passing attempt still overlaps all forty in one round.
    for attempt in 1.. {
        // A stopped probe leaves its marker behind.
        for entry in fs::read_dir(f.root()).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy();
            if name.ends_with(".wide") || name == "width-40" {
                fs::remove_file(&path).unwrap();
            }
        }
        let view = f.cli(&["status", "--live"]);
        assert_eq!(view["workers"].as_object().unwrap().len(), 40);
        if view["workers"]["w39"]["state"] == "ready" && f.root().join("width-40").exists() {
            break;
        }
        assert!(attempt < 3, "forty probes never overlapped: {view}");
    }
}

#[test]
fn status_does_not_print_widen() {
    let f = Fleet::new();
    let view = f.cli(&["status"]);
    assert!(view["queue"].get("widen").is_none(), "{}", view["queue"]);
}

#[test]
fn billing_mismatch_probe_tells_the_operator_to_check_pool_json() {
    let f = Fleet::new();
    f.write("cpu.billing", "api");
    let view = f.cli(&["status", "--live"]);
    let cpu = &view["workers"]["cpu"];
    assert_eq!(cpu["state"], "blocked");
    assert_eq!(cpu["observation"]["evidence"], "billing_mismatch");
    assert_eq!(
        cpu["blocked"],
        "probe unknown: cpu (billing_mismatch). Check its group billing in pool.json."
    );
}
