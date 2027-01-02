//! Account snapshots and workers are synthetic. No collectors or providers run here.
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

struct Fleet {
    root: tempfile::TempDir,
    at: u64,
    pool: Value,
}

impl Fleet {
    fn new() -> Self {
        let at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let root = tempfile::tempdir().unwrap();
        let log = root.path().join("calls");
        let command =
            r#"echo "$@" >> "$0"; cat >/dev/null; echo '{"brief":"fix","edits":{"code":"fixed"}}'"#;
        let worker = |name| {
            json!({"command":["sh","-c",command,log,name],"group":name,
            "probe":true,"units":1,"context_bytes":8192})
        };
        let observed = json!({"kind":"observed","limit":100,"max_age_seconds":300});
        let pool = json!({
            "version":1,"default":"a",
            "groups":{
                "a":{"billing":"subscription","slots":1,"limit":100,"windows":["short","week"]},
                "b":{"billing":"subscription","slots":1,"limit":100,"windows":["hour"]}
            },
            "windows":{"short":observed,"week":observed,"hour":observed},
            "resources":{"a":worker("a"),"b":worker("b")},
            "actions":{"a":{"writer":"a"},"b":{"writer":"b"}}
        });
        let mission = json!({"version":1,"family":"fix","goal":"repair","root":".",
            "files":["code"],"writable":["code"],"timeout_ms":5000,"budget":1,
            "verify":["sh","-c","grep -qx fixed code"]});
        fs::write(root.path().join("code"), "broken").unwrap();
        fs::write(root.path().join("job.json"), mission.to_string()).unwrap();
        Self { root, at, pool }
    }

    fn tied_deadlines() -> Self {
        let mut f = Self::new();
        let periodic = |limit, seconds| json!({"kind":"periodic","limit":limit,"anchor":f.at,"seconds":seconds});
        f.pool["windows"] = json!({
            "short":periodic(40,300),"week":periodic(2,3500),"hour":periodic(3,3500)
        });
        f
    }

    fn cli(&self, args: &[&str]) -> Value {
        let sample = json!({
            "short":{"remaining_bps":4000,"reset_at":self.at+300},
            "week":{"remaining_bps":100,"reset_at":self.at+604800},
            "hour":{"remaining_bps":8000,"reset_at":self.at+3500}
        });
        serde_json::from_slice(&self.run(args, sample)).unwrap()
    }

    fn observe(&self, windows: Value) {
        self.run(&["observe"], windows);
    }

    fn table(&self) -> String {
        String::from_utf8(self.run(&["usage", "--table"], json!({}))).unwrap()
    }

    fn run(&self, args: &[&str], windows: Value) -> Vec<u8> {
        fs::write(self.root.path().join("pool.json"), self.pool.to_string()).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(self.root.path())
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if args == ["observe"] {
            let sample = json!({"version":1,"observed_at":self.at,"windows":windows});
            write!(child.stdin.take().unwrap(), "{sample}").unwrap();
        }
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{args:?} {out:?}");
        out.stdout
    }
}

#[test]
fn handoff_preview_expires_with_the_first_required_reading() {
    let mut f = Fleet::new();
    // The alternative's worker-specific reading will go stale before
    // either account resets. An alias must not inflate backup coverage.
    f.pool["windows"]["week"]["max_age_seconds"] = json!(120);
    f.pool["groups"]["a"]["windows"] = json!(["short"]);
    f.pool["resources"]["a"]["windows"] = json!(["week"]);
    f.pool["actions"]["alias"] = json!({"writer":"a"});
    f.cli(&["observe"]);
    let root = f.root.path();
    let file = root.join("job.json");
    let mut job: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let ledger = root.join(".spool/capacity.json");
    let snapshot = fs::read(&ledger).unwrap();
    let preview = || f.cli(&["plan", "job.json", "--forecast", "--all-in"]);
    let low = preview();
    assert_eq!(low["action"], "b");
    let handoff = &low["forecast"]["handoff"];
    assert_eq!(handoff["eligible_groups"], json!([]));
    assert_eq!(handoff["recheck_by"], f.at + 300);
    assert_eq!(handoff["alternatives"]["a"]["recheck_by"], f.at + 120);
    assert_eq!(handoff["alternatives"]["a"]["extra_units"], 1);

    job["budget"] = json!(2);
    fs::write(&file, job.to_string()).unwrap();
    let funded = preview();
    let handoff = &funded["forecast"]["handoff"];
    assert_eq!(handoff["eligible_groups"], json!(["a"]));
    assert_eq!(handoff["recheck_by"], f.at + 120);
    assert_eq!(handoff["alternatives"]["a"]["reasons"], json!([]));
    assert_eq!(
        handoff["alternatives"]["alias"],
        handoff["alternatives"]["a"]
    );
    assert_eq!(funded["next_reset"], f.at + 3500);
    assert_eq!(fs::read(ledger).unwrap(), snapshot);
    assert!(!root.join("calls").exists());
}

#[test]
fn handoff_preview_recommends_the_cheapest_included_writer() {
    let mut f = Fleet::new();
    f.pool["windows"]["week"]["max_age_seconds"] = json!(120);
    f.pool["groups"]["a"]["windows"] = json!(["short"]);
    f.pool["resources"]["a"]["windows"] = json!(["week"]);
    f.pool["actions"]["alias"] = json!({"writer":"a"});
    // A worker that bills each call is in the plan, but a subscription that
    // is paid anyway is the one named to take over.
    f.pool["groups"]["api"] = json!({"billing":"api","slots":1,"limit":100});
    f.pool["resources"]["api"] = json!({"command":["sh","-c","true"],
        "group":"api","probe":true,"units":1,"context_bytes":8192});
    f.pool["actions"]["api"] = json!({"writer":"api"});
    f.cli(&["observe"]);
    let file = f.root.path().join("job.json");
    let mut job: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    job["budget"] = json!(5);
    fs::write(&file, job.to_string()).unwrap();
    let preview = |f: &Fleet| f.cli(&["plan", "job.json", "--forecast", "--all-in"]);
    let plan = preview(&f);
    let handoff = &plan["forecast"]["handoff"];
    assert_eq!(handoff["alternatives"]["a"]["reasons"], json!([]));
    assert_eq!(handoff["recommended"], json!("a"));
    assert_ne!(handoff["recommended"], json!("api"));

    // Only the recommended action remains, so nobody can take over.
    f.pool["actions"] = json!({"a":{"writer":"a"}});
    let alone = preview(&f);
    assert_eq!(alone["forecast"]["handoff"]["recommended"], json!(null));
}

#[test]
fn a_limit_that_takes_jobs_without_a_reading_says_so() {
    let mut f = Fleet::new();
    f.pool["windows"]["hour"]["estimate"] = json!(true);
    let report = f.cli(&["usage", "--pace"]);
    assert_eq!(report["windows"]["hour"]["goes_on"], 100);
    assert_eq!(report["pace"]["workers"]["b"]["funded"], 100);
    // It has the jobs all the same.
    assert_eq!(
        f.cli(&["plan", "job.json", "--all-in"])["pace"]["funded"],
        100
    );
    // The two others wait for a reading.
    assert!(report["windows"]["week"].get("goes_on").is_none());
    assert_eq!(report["pace"]["workers"]["a"]["funded"], 0);
    let table = f.table();
    let row = |id: &str| {
        let row = table.lines().find(|line| line.starts_with(id)).unwrap();
        row.split_whitespace()
            .take(4)
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert_eq!(row("hour"), ["hour", "-", "-", "100"]);
    assert_eq!(row("week"), ["week", "-", "-", "0"]);
    let says = "Without a reading, hour takes jobs until its provider says that it is used up.";
    let told = table.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(told.contains(says), "{table}");
    assert!(
        told.contains("Windows without a current reading offer no units."),
        "{table}"
    );

    // With only that one, nothing waits.
    f.pool["groups"]["a"]["windows"] = json!(["hour"]);
    f.pool["windows"] = json!({"hour":f.pool["windows"]["hour"]});
    assert!(!f.table().contains("offer no units"));
}

#[test]
fn five_hours_that_nobody_began_do_not_end_in_five_minutes() {
    let mut f = Fleet::new();
    f.pool["groups"]["a"]["windows"] = json!(["claude-short", "claude-week"]);
    let observed = f.pool["windows"]["week"].clone();
    f.pool["windows"] = json!({"claude-short":observed,"claude-week":observed,"hour":observed});
    // What the reader of Claude says of a limit at 0% without a reset.
    f.observe(json!({
        "claude-short":{"remaining_bps":10_000,"reset_at":f.at + 300},
        "claude-week":{"remaining_bps":4000,"reset_at":f.at + 604_800},
        "hour":{"remaining_bps":8000,"reset_at":f.at + 3500}
    }));
    let report = f.cli(&["usage", "--resets", "--pace"]);
    let next = |n: usize| ["id", "resets_at"].map(|key| report["resets"][n][key].clone());
    assert_eq!(next(0), [json!("b"), json!(f.at + 3500)]);
    assert_eq!(next(1), [json!("a"), json!(f.at + 604_800)]);
    let limits = &report["accounts"][0]["limits"];
    let short = limits
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["id"] == "claude-short")
        .unwrap();
    assert_eq!(
        short["note"],
        "It has not started. Its time begins with the first request."
    );
    let row = f.table();
    let row = row
        .lines()
        .find(|line| line.starts_with("claude-short"))
        .unwrap();
    assert_eq!(row.split_whitespace().nth(4), Some("-"), "{row}");
}

#[test]
fn all_in_plan_and_queue_prefer_the_earliest_binding_balance() {
    let f = Fleet::new();
    f.cli(&["observe"]);
    let ordinary = f.cli(&["plan", "job.json", "--allow", "subscription"]);
    assert_eq!(ordinary["action"], "a");
    let plan = f.cli(&["plan", "job.json", "--all-in"]);
    assert_eq!(plan["action"], "b");
    assert_eq!(plan["next_reset"], f.at + 3500);
    let report = f.cli(&["usage", "--pace"]);
    let pace = &report["pace"];
    assert_eq!(plan["pace"], pace["actions"]["b"]);
    assert_eq!(plan["pace"]["funded"], 80);
    assert_eq!(plan["pace"]["next_hour"], 80);
    assert_eq!(pace["workers"]["a"]["funded"], 1);
    assert_eq!(pace["workers"]["a"]["spend_by"], f.at + 604800);
    assert_eq!(pace["workers"]["a"]["limiting_windows"], json!(["week"]));
    assert_eq!(pace["workers"]["a"]["next_hour"], 1);
    assert_eq!(pace["workers"]["a"], pace["actions"]["a"]);
    let resets = f.cli(&["usage", "--resets"])["resets"].clone();
    let next = |n: usize| ["id", "percent_left", "resets_at"].map(|key| resets[n][key].clone());
    assert_eq!(next(0), [json!("a"), json!(40.0), json!(f.at + 300)]);
    assert_eq!(next(1), [json!("b"), json!(80.0), json!(f.at + 3500)]);
    let plain = f.cli(&["usage"]);
    assert!(plain.get("pace").is_none() && plain.get("resets").is_none());
    assert!(!f.root.path().join("calls").exists());

    f.cli(&["queue", "add", "job.json", "--id", "repair"]);
    let work = f.cli(&["queue", "work", "--all-in", "--jobs", "1"]);
    assert_eq!(work["counts"], json!({"verified":1}));
    assert_eq!(work["jobs"][0]["writer"], "b");
    assert_eq!(
        fs::read_to_string(f.root.path().join("calls")).unwrap(),
        "b\n"
    );
    let after = f.cli(&["usage", "--pace"]);
    assert_eq!(after["spent"], json!({"b":1}));
    assert_eq!(after["pace"]["workers"]["b"]["funded"], 79);
    assert_eq!(after["pace"]["actions"]["a"]["funded"], 1);
}

/// Six days of a week are left for what its five hours cannot use now.
#[test]
fn a_week_that_ends_goes_before_five_hours_that_come_back() {
    let mut f = Fleet::new();
    let observed = json!({"kind":"observed","limit":10_000,"max_age_seconds":300});
    f.pool["windows"] = json!({"short":observed,"week":observed,"hour":observed});
    for group in ["a", "b"] {
        f.pool["groups"][group]["limit"] = json!(99_999);
    }
    // In four hours a quarter of the five hours went, and a fortieth of the week. The day before
    // was quiet.
    let mut lines = String::new();
    let (soon, later) = (f.at + 3600, f.at + 6 * 86_400);
    for ago in (1..=24).rev() {
        let at = f.at - ago * 3600;
        let week = 8500 + ago.min(4) * 60;
        lines += &format!(
            "{}\n",
            json!({"window":"week","at":at,"left_bps":week,"ends_at":later})
        );
        if ago <= 4 {
            let short = 6000 + ago * 600;
            lines += &format!(
                "{}\n",
                json!({"window":"short","at":at,"left_bps":short,"ends_at":soon})
            );
        }
    }
    fs::create_dir(f.root.path().join(".spool")).unwrap();
    fs::write(f.root.path().join(".spool/usage.jsonl"), lines).unwrap();
    f.observe(json!({
        "short":{"remaining_bps":6000,"reset_at":soon},
        "week":{"remaining_bps":8500,"reset_at":later},
        "hour":{"remaining_bps":3800,"reset_at":f.at + 30 * 3600}
    }));
    let plan: Value =
        serde_json::from_slice(&f.run(&["plan", "job.json", "--all-in"], json!({}))).unwrap();
    assert_eq!(plan["action"], "b", "{}", plan["why"]);
    let usage: Value = serde_json::from_slice(&f.run(&["usage", "--pace"], json!({}))).unwrap();
    assert_eq!(usage["windows"]["short"]["holds_back"], false);
    assert_eq!(usage["pace"]["workers"]["a"]["spend_by"], later);
}

#[test]
fn hard_expiry_clips_the_binding_deadline_but_preserves_raw_next_reset() {
    for grant in [false, true] {
        let mut f = Fleet::new();
        f.pool["groups"]["a"]["expires_at"] = json!(f.at + 1200);
        if grant {
            f.pool["windows"]["grant"] = json!({"kind":"expires","limit":90,"expires_at":f.at+600});
            f.pool["resources"]["a"]["windows"] = json!(["grant"]);
        }
        f.cli(&["observe"]);
        let plan = f.cli(&["plan", "job.json", "--all-in"]);
        assert_eq!(plan["action"], "a");
        assert_eq!(plan["next_reset"], f.at + 300);
        assert_eq!(
            plan["pace"]["spend_by"],
            f.at + if grant { 600 } else { 1200 }
        );
        assert_eq!(plan["pace"]["limiting_windows"], json!(["week"]));
        assert_eq!(plan["pace"]["expiring_windows"], usize::from(grant));
        assert_eq!(plan["pace"]["next_hour"], 1);
        assert!(!f.root.path().join("calls").exists());
    }
}

#[test]
fn aliases_share_group_and_window_costs_without_charging_inherited_windows_twice() {
    let mut f = Fleet::new();
    // Two aliases share 19 group units, 19 short units and 18 weekly units.
    // The writer alone spends scoped units. The second reader uses another group.
    let periodic =
        |limit, seconds| json!({"kind":"periodic","limit":limit,"anchor":f.at,"seconds":seconds});
    f.pool["windows"] = json!({
        "week":periodic(18,604800),"short":periodic(19,300),"scoped":periodic(12,7900)
    });
    f.pool["groups"]["a"]["limit"] = json!(19);
    f.pool["groups"]["b"] = json!({"billing":"local","slots":1,"limit":3});
    f.pool["resources"]["alias"] = f.pool["resources"]["a"].clone();
    f.pool["resources"]["alias"]["units"] = json!(2);
    f.pool["resources"]["alias"]["windows"] = json!(["short"]);
    f.pool["resources"]["a"]["units"] = json!(3);
    f.pool["resources"]["a"]["windows"] = json!(["week", "scoped"]);
    f.pool["resources"]["off"] = f.pool["resources"]["b"].clone();
    f.pool["resources"]["off"]["disabled"] = json!(true);
    f.pool["actions"]["team"] = json!({"readers":["alias","b"],"writer":"a"});
    f.pool["actions"]["disabled"] = json!({"readers":["off"],"writer":"a"});
    let report = f.cli(&["usage", "--pace"]);
    let pace = &report["pace"];
    assert!(pace["workers"].get("off").is_none());
    assert!(pace["actions"].get("disabled").is_none());
    let team = &pace["actions"]["team"];
    assert_eq!(team["funded"], 3);
    assert_eq!(team["limiting_groups"], json!(["a", "b"]));
    assert_eq!(team["limiting_windows"], json!(["short", "week"]));
    assert_eq!(team["spend_by"], f.at + 604800);
    assert_eq!(team["next_hour"], 1);
    let writer = &pace["workers"]["a"];
    assert_eq!(writer["funded"], 4);
    assert_eq!(writer["limiting_groups"], json!([]));
    assert_eq!(writer["limiting_windows"], json!(["scoped"]));
    assert_eq!(writer["spend_by"], f.at + 7900);
    assert_eq!(writer["next_hour"], 2);
    assert_eq!(pace["workers"]["alias"]["funded"], 9);
    let local = &pace["workers"]["b"];
    assert_eq!(local["funded"], 3);
    assert_eq!(local["limiting_groups"], json!(["b"]));
    assert_eq!(local["limiting_windows"], json!([]));
    assert_eq!(local.get("spend_by"), Some(&Value::Null));
    assert_eq!(local.get("next_hour"), Some(&Value::Null));
    assert!(!f.root.path().join("calls").exists());
}

#[test]
fn a_reading_after_the_reset_accepts_a_changed_observed_limit() {
    let mut f = Fleet::new();
    f.pool["windows"] = json!({"short":{"kind":"observed","limit":100,"max_age_seconds":300}});
    f.pool["groups"]["a"]["windows"] = json!(["short"]);
    f.pool["groups"]["b"]["windows"] = json!([]);
    let observe = |f: &Fleet, observed_at: u64, reset_at: u64| {
        let root = f.root.path();
        let sample = json!({"version":1,"observed_at":observed_at,
            "windows":{"short":{"remaining_bps":8000,"reset_at":reset_at}}});
        fs::write(root.join("pool.json"), f.pool.to_string()).unwrap();
        fs::write(root.join("sample.json"), sample.to_string()).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(root)
            .arg("observe")
            .stdin(fs::File::open(root.join("sample.json")).unwrap())
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    observe(&f, f.at, f.at + 5);
    std::thread::sleep(std::time::Duration::from_secs(5));
    f.pool["windows"]["short"]["limit"] = json!(200);
    observe(&f, f.at + 5, f.at + 604800);
    let usage = f.cli(&["usage"]);
    let short = &usage["windows"]["short"];
    assert_eq!(short["error"], Value::Null);
    assert_eq!(short["remaining"], 160);
    assert_eq!(short["reset_at"], f.at + 604800);
}

#[test]
fn a_reset_in_milliseconds_cannot_block_later_readings() {
    let f = Fleet::new();
    let root = f.root.path();
    let sample = json!({"version":1,"observed_at":f.at,"windows":{
        "short":{"remaining_bps":4000,"reset_at":(f.at+300)*1000},
        "week":{"remaining_bps":100,"reset_at":f.at+604800},
        "hour":{"remaining_bps":8000,"reset_at":f.at+3500}
    }});
    fs::write(root.join("pool.json"), f.pool.to_string()).unwrap();
    fs::write(root.join("sample.json"), sample.to_string()).unwrap();
    Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .arg("observe")
        .stdin(fs::File::open(root.join("sample.json")).unwrap())
        .output()
        .unwrap();
    f.cli(&["observe"]);
    let usage = f.cli(&["usage"]);
    let short = &usage["windows"]["short"];
    assert_eq!(short["error"], Value::Null);
    assert_eq!(short["remaining"], 40);
    assert_eq!(short["reset_at"], f.at + 300);
}

#[test]
fn a_changed_schedule_reports_the_recorded_window_to_restore() {
    let mut f = Fleet::new();
    f.cli(&["observe"]);
    f.pool["windows"]["short"]["max_age_seconds"] = json!(600);
    let changed = f.cli(&["usage"]);
    let error = changed["windows"]["short"]["error"].as_str().unwrap();
    let (_, rest) = error.split_once("restore ").unwrap();
    let (recorded, _) = rest.split_once(" in the pool").unwrap();
    f.pool["windows"]["short"] = serde_json::from_str(recorded).unwrap();
    let restored = f.cli(&["usage"]);
    let short = &restored["windows"]["short"];
    assert_eq!(short["error"], Value::Null);
    assert_eq!(short["max_age_seconds"], 300);
    assert_eq!(short["remaining"], 40);
}

#[test]
fn restoring_a_changed_schedule_keeps_the_new_limit() {
    let mut f = Fleet::new();
    f.pool["windows"] = json!({"week":{"kind":"rolling","seconds":604800,"limit":40}});
    for id in ["a", "b"] {
        f.pool["groups"][id]["windows"] = json!(["week"]);
    }
    f.cli(&["run", "job.json", "--id", "one", "--all-in"]);
    assert_eq!(f.cli(&["usage"])["windows"]["week"]["remaining"], 39);

    // The operator lowers the limit and also changes the duration.
    f.pool["windows"]["week"] = json!({"kind":"rolling","seconds":3600,"limit":5});
    let changed = f.cli(&["usage"]);
    let error = changed["windows"]["week"]["error"].as_str().unwrap();
    let (_, rest) = error.split_once("restore ").unwrap();
    let (recorded, _) = rest.split_once(" in the pool").unwrap();
    f.pool["windows"]["week"] = serde_json::from_str(recorded).unwrap();
    let restored = f.cli(&["usage"]);
    let week = &restored["windows"]["week"];
    assert_eq!(week["error"], Value::Null);
    assert_eq!(week["seconds"], 604800);
    assert_eq!(week["limit"], 5);
    assert_eq!(week["remaining"], 4);
}

#[test]
fn a_released_rolling_history_does_not_pin_a_longer_duration() {
    let mut f = Fleet::new();
    f.pool["windows"] = json!({"week":{"kind":"rolling","seconds":1,"limit":2}});
    for id in ["a", "b"] {
        f.pool["groups"][id]["windows"] = json!(["week"]);
    }
    let run = f.cli(&["run", "job.json", "--id", "one", "--all-in"]);
    assert_eq!(run["status"], "verified");
    std::thread::sleep(std::time::Duration::from_secs(2));
    f.pool["windows"]["week"]["seconds"] = json!(604800);
    let usage = f.cli(&["usage"]);
    let week = &usage["windows"]["week"];
    assert_eq!(week["error"], Value::Null);
    assert_eq!(week["seconds"], 604800);
    assert_eq!(week["remaining"], 2);
}

#[test]
fn a_long_rolling_window_shares_history_rows_between_nearby_charges() {
    let mut f = Fleet::new();
    f.pool["windows"] = json!({"week":{"kind":"rolling","seconds":604800,"limit":40}});
    for id in ["a", "b"] {
        f.pool["groups"][id]["windows"] = json!(["week"]);
    }
    let root = f.root.path();
    let job = root.join("job.json");
    let mut mission: Value = serde_json::from_slice(&fs::read(&job).unwrap()).unwrap();
    for id in ["one", "two", "three"] {
        mission["goal"] = json!(format!("repair {id}"));
        fs::write(&job, mission.to_string()).unwrap();
        fs::write(root.join("code"), "broken").unwrap();
        f.cli(&["run", "job.json", "--id", id, "--all-in"]);
        // Each charge lands in a different second.
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    let ledger: Value =
        serde_json::from_slice(&fs::read(root.join(".spool/capacity.json")).unwrap()).unwrap();
    let text = ledger.to_string();
    let (_, rest) = text.split_once("\"events\":[[").unwrap();
    let (rows, _) = rest.split_once("]]").unwrap();
    // Three nearby charges can straddle at most one group boundary.
    assert!(rows.split("],[").count() <= 2, "{rows}");
    let usage = f.cli(&["usage"]);
    let week = &usage["windows"]["week"];
    assert_eq!(week["error"], Value::Null);
    assert_eq!(week["remaining"], 37);
}

#[test]
fn a_changed_window_asks_for_a_reading_once_its_period_ended() {
    let mut f = Fleet::new();
    let root = f.root.path();
    let sample = json!({"version":1,"observed_at":f.at,"windows":{
        "short":{"remaining_bps":4000,"reset_at":f.at+5},
        "week":{"remaining_bps":100,"reset_at":f.at+604800},
        "hour":{"remaining_bps":8000,"reset_at":f.at+3500}
    }});
    fs::write(root.join("pool.json"), f.pool.to_string()).unwrap();
    fs::write(root.join("sample.json"), sample.to_string()).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .arg("observe")
        .stdin(fs::File::open(root.join("sample.json")).unwrap())
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    std::thread::sleep(std::time::Duration::from_secs(5));
    f.pool["windows"]["short"]["limit"] = json!(200);
    let usage = f.cli(&["usage"]);
    let short = &usage["windows"]["short"];
    // Restoring the old limit would keep nothing. Only a reading helps.
    let error = short["error"].as_str().unwrap();
    assert!(error.contains("stale observation for short"), "{error}");
    assert_eq!(short["remaining"], 0);
    assert_eq!(short["expired"], true);
}

#[test]
fn a_spent_account_says_how_to_restore_its_calls() {
    let mut f = Fleet::new();
    f.pool["groups"]["b"]["windows"] = json!([]);
    f.pool["groups"]["b"]["limit"] = json!(1);
    let job = f.root.path().join("job.json");
    let mut mission: Value = serde_json::from_slice(&fs::read(&job).unwrap()).unwrap();
    mission["allow_resources"] = json!(["b"]);
    fs::write(job, mission.to_string()).unwrap();
    let run = f.cli(&["run", "job.json", "--id", "spend", "--all-in"]);
    assert_eq!(run["status"], "verified");

    let spent = f.cli(&["usage", "--pace"]);
    let b = &spent["pace"]["workers"]["b"];
    assert_eq!(b["funded"], 0);
    assert_eq!(b["limiting_groups"], json!(["b"]));
    let note = b["notes"][0].as_str().unwrap_or_default();
    assert!(
        note.contains("group b cannot fund one whole attempt"),
        "{note}"
    );
    assert!(note.contains("raise its limit in the pool"), "{note}");

    f.pool["groups"]["b"]["limit"] = json!(2);
    let renewed = f.cli(&["usage", "--pace"]);
    let b = &renewed["pace"]["workers"]["b"];
    assert_eq!(b["funded"], 1);
    assert!(b.get("notes").is_none());
}

#[test]
fn an_expired_account_says_how_to_restore_its_calls() {
    let mut f = Fleet::new();
    f.pool["groups"]["b"]["windows"] = json!([]);
    f.pool["groups"]["b"]["expires_at"] = json!(f.at);
    let expired = f.cli(&["usage", "--pace"]);
    let b = &expired["pace"]["workers"]["b"];
    assert_eq!(b["funded"], 0);
    let note = b["notes"][0].as_str().unwrap();
    assert!(
        note.contains(&format!("group b expired at {}", f.at)),
        "{note}"
    );
    assert!(
        note.contains("set a later expires_at in the pool"),
        "{note}"
    );
    assert_eq!(&expired["pace"]["actions"]["b"], b);
    assert!(expired["pace"]["workers"]["a"].get("notes").is_none());

    // Following the note restores every call and removes it.
    f.pool["groups"]["b"]["expires_at"] = json!(f.at + 1800);
    let renewed = f.cli(&["usage", "--pace"]);
    let b = &renewed["pace"]["workers"]["b"];
    assert_eq!(b["funded"], 100);
    assert!(b.get("notes").is_none());
    assert!(!f.root.path().join("calls").exists());
}

#[test]
fn a_spent_grant_says_how_to_restore_its_calls() {
    let mut f = Fleet::new();
    f.pool["windows"] = json!({"grant":{"kind":"expires","limit":1,"expires_at":f.at+1800}});
    f.pool["groups"]["a"]["windows"] = json!([]);
    f.pool["groups"]["b"]["windows"] = json!(["grant"]);
    let job = f.root.path().join("job.json");
    let mut mission: Value = serde_json::from_slice(&fs::read(&job).unwrap()).unwrap();
    mission["allow_resources"] = json!(["b"]);
    fs::write(job, mission.to_string()).unwrap();
    let run = f.cli(&["run", "job.json", "--id", "spend", "--all-in"]);
    assert_eq!(run["status"], "verified");

    let spent = f.cli(&["usage", "--pace"]);
    let b = &spent["pace"]["workers"]["b"];
    assert_eq!(b["funded"], 0);
    assert_eq!(b["limiting_windows"], json!(["grant"]));
    let note = b["notes"][0].as_str().unwrap_or_default();
    assert!(
        note.contains("window grant cannot fund one whole attempt"),
        "{note}"
    );
    assert!(note.contains("add a new window in the pool"), "{note}");

    f.pool["windows"]["next"] = json!({"kind":"expires","limit":2,"expires_at":f.at+1800});
    f.pool["groups"]["b"]["windows"] = json!(["next"]);
    let renewed = f.cli(&["usage", "--pace"]);
    let b = &renewed["pace"]["workers"]["b"];
    assert_eq!(b["funded"], 2);
    assert!(b.get("notes").is_none());
}

#[test]
fn an_expired_grant_says_how_to_restore_its_calls() {
    let mut f = Fleet::new();
    f.pool["windows"] = json!({"grant":{"kind":"expires","limit":40,"expires_at":f.at}});
    f.pool["groups"]["a"]["windows"] = json!(["grant"]);
    f.pool["groups"]["b"]["windows"] = json!([]);
    let expired = f.cli(&["usage", "--pace"]);
    let a = &expired["pace"]["workers"]["a"];
    assert_eq!(a["funded"], 0);
    let note = a["notes"][0].as_str().unwrap_or_default();
    assert!(
        note.contains(&format!("window grant expired at {}", f.at)),
        "{note}"
    );
    assert!(note.contains("as a new window"), "{note}");
    assert_eq!(&expired["pace"]["actions"]["a"], a);
    assert!(expired["pace"]["workers"]["b"].get("notes").is_none());

    // Following the note restores the calls and removes it.
    f.pool["windows"]["next"] = json!({"kind":"expires","limit":40,"expires_at":f.at+1800});
    f.pool["groups"]["a"]["windows"] = json!(["next"]);
    let renewed = f.cli(&["usage", "--pace"]);
    let a = &renewed["pace"]["workers"]["a"];
    assert_eq!(a["funded"], 40);
    assert!(a.get("notes").is_none());
    assert!(!f.root.path().join("calls").exists());
}

#[test]
fn missing_observations_have_no_usable_deadline_even_with_a_hard_expiry() {
    let mut f = Fleet::new();
    f.pool["groups"]["a"]["expires_at"] = json!(f.at + 1800);
    let report = f.cli(&["usage", "--pace"]);
    let a = &report["pace"]["actions"]["a"];
    assert_eq!(a["funded"], 0);
    assert_eq!(a["limiting_windows"], json!(["short", "week"]));
    assert_eq!(a.get("spend_by"), Some(&Value::Null));
    assert_eq!(a.get("next_hour"), Some(&Value::Null));
    assert!(!f.root.path().join("calls").exists());
}

#[test]
fn equal_deadlines_favor_more_calls_due_this_hour_and_batch_projects_the_debit() {
    let f = Fleet::tied_deadlines();
    let usage = f.cli(&["usage", "--pace"]);
    let actions = &usage["pace"]["actions"];
    assert_eq!(actions["a"]["spend_by"], f.at + 3500);
    assert_eq!(actions["b"]["spend_by"], f.at + 3500);
    assert_eq!(actions["a"]["next_hour"], 2);
    assert_eq!(actions["b"]["next_hour"], 3);
    assert_eq!(f.cli(&["plan", "job.json", "--all-in"])["action"], "b");

    // With one job per wave, B is free again after its projected debit.
    // At two calls each, the policy falls back to the default A.
    let jobs = json!({"version":1,"jobs":[
        {"id":"first","mission":"job.json"},{"id":"second","mission":"job.json"}
    ]});
    fs::write(f.root.path().join("batch.json"), jobs.to_string()).unwrap();
    let report = f.cli(&[
        "batch",
        "batch.json",
        "--id",
        "check",
        "--plan",
        "--all-in",
        "--jobs",
        "1",
    ]);
    assert_eq!(report["jobs"][0]["action"], "b");
    assert_eq!(report["jobs"][0]["next_reset"], f.at + 3500);
    assert_eq!(report["jobs"][1]["action"], "a");
    assert_eq!(report["jobs"][1]["next_reset"], f.at + 300);
    assert_eq!(report["dispatched"], false);
    assert_eq!(f.cli(&["usage", "--pace"])["pace"], usage["pace"]);
    assert!(!f.root.path().join("calls").exists());
}

#[test]
fn a_stopped_writer_hands_off_to_the_higher_hourly_target() {
    let mut f = Fleet::tied_deadlines();
    f.pool["groups"]["first"] = json!({"billing":"subscription","slots":1,"limit":10,
        "expires_at":f.at+60});
    let command = r#"echo first >> "$0"; cat >/dev/null; echo '{"version":1,"status":"quota_paused"}'; exit 75"#;
    f.pool["resources"]["first"] = json!({"command":["sh","-c",command,f.root.path().join("calls")],
        "group":"first","probe":true,"units":1,"context_bytes":8192});
    f.pool["actions"]["first"] = json!({"writer":"first"});
    let job = f.root.path().join("job.json");
    let mut mission: Value = serde_json::from_slice(&fs::read(&job).unwrap()).unwrap();
    mission["budget"] = json!(2);
    fs::write(job, mission.to_string()).unwrap();
    let run = f.cli(&["run", "job.json", "--id", "takeover", "--all-in"]);
    assert_eq!(run["status"], "verified");
    assert_eq!(run["handoffs"], 1);
    assert_eq!(
        fs::read_to_string(f.root.path().join("calls")).unwrap(),
        "first\nb\n"
    );
    assert_eq!(f.cli(&["usage"])["spent"], json!({"first":1,"b":1}));
}

#[test]
fn at_equal_hourly_targets_an_alias_can_use_a_second_expiring_allowance() {
    let mut f = Fleet::tied_deadlines();
    f.pool["resources"]["b"]["group"] = json!("a");
    f.pool["resources"]["b"]["windows"] = json!(["hour"]);
    let usage = f.cli(&["usage", "--pace"]);
    let actions = &usage["pace"]["actions"];
    for key in ["a", "b"] {
        assert_eq!(actions[key]["next_hour"], 2);
        assert_eq!(actions[key]["spend_by"], f.at + 3500);
    }
    assert_eq!(actions["a"]["expiring_windows"], 1);
    assert_eq!(actions["b"]["expiring_windows"], 2);
    let mix = &usage["pace"]["mix"];
    assert_eq!(mix["calls"], json!({"a":0,"b":2}));
    assert_eq!(mix["groups"]["a"]["planned"], 2);
    assert_eq!(mix["windows"]["week"], json!({"budget":2,"planned":2}));
    assert_eq!(mix["windows"]["hour"], json!({"budget":3,"planned":2}));
    let plan = f.cli(&["plan", "job.json", "--all-in"]);
    assert_eq!(plan["action"], "b");
    assert_eq!(plan["pace"], actions["b"]);
    assert_eq!(
        f.cli(&["plan", "job.json", "--allow", "subscription"])["action"],
        "a"
    );
    assert!(!f.root.path().join("calls").exists());
}

#[test]
fn peer_substitution_replaces_raw_reset_and_pace_in_the_durable_plan() {
    let f = Fleet::tied_deadlines();
    let plan = f.cli(&["plan", "job.json", "--all-in"]);
    assert_eq!(plan["action"], "b");
    assert_eq!(plan["next_reset"], f.at + 3500);
    let before = f.cli(&["usage", "--pace"]);
    let mut narrow: Value =
        serde_json::from_slice(&fs::read(f.root.path().join("job.json")).unwrap()).unwrap();
    narrow["allow_resources"] = json!(["b"]);
    narrow["goal"] = json!("only b");
    fs::write(f.root.path().join("narrow.json"), narrow.to_string()).unwrap();
    f.cli(&["queue", "add", "job.json", "--id", "flex"]);
    f.cli(&["queue", "add", "narrow.json", "--id", "narrow"]);
    let work = f.cli(&["queue", "work", "--all-in", "--jobs", "2"]);
    assert_eq!(work["counts"], json!({"verified":2}));
    assert_eq!(work["jobs"][0]["writer"], "a");
    assert_eq!(work["jobs"][1]["writer"], "b");
    let record: Value = serde_json::from_slice(
        &fs::read(f.root.path().join(".spool/runs/q-flex/record.json")).unwrap(),
    )
    .unwrap();
    let event = &record["events"][0]["detail"];
    assert_eq!(event["action"], "a");
    assert_eq!(event["next_reset"], f.at + 300);
    assert_eq!(event["pace"]["spend_by"], plan["pace"]["spend_by"]);
    assert_eq!(event["pace"], before["pace"]["actions"]["a"]);
}

#[test]
fn mix_uses_every_call_before_the_only_consumers_hard_expiry() {
    for scoped in [false, true] {
        let mut f = Fleet::new();
        // 1% of 10,000 leaves 100 units, resetting a week from now.
        f.pool["windows"]["week"]["limit"] = json!(10000);
        f.pool["groups"]["a"]["windows"] = json!(["week"]);
        f.pool["groups"]["a"]["expires_at"] = json!(f.at + 1800);
        f.pool["resources"]["b"]["disabled"] = json!(true);
        if scoped {
            // An earlier model grant can also shorten an account budget.
            // The disabled alias and its absent grant cannot spend it later.
            f.pool["groups"]["a"]["expires_at"] = json!(f.at + 604800);
            f.pool["windows"]["grant"] =
                json!({"kind":"expires","limit":100,"expires_at":f.at+1800});
            f.pool["resources"]["a"]["windows"] = json!(["grant", "week"]);
            f.pool["resources"]["b"]["group"] = json!("a");
        }
        f.cli(&["observe"]);
        let usage = f.cli(&["usage", "--pace"]);
        assert_eq!(usage["windows"]["week"]["reset_at"], f.at + 604800);
        let pace = &usage["pace"];
        assert_eq!(pace["workers"]["a"]["spend_by"], f.at + 1800);
        assert_eq!(pace["workers"]["a"]["next_hour"], 100);
        let mix = &pace["mix"];
        assert_eq!(mix["calls"], json!({"a":100}));
        let all = json!({"budget":100,"planned":100});
        assert_eq!(mix["groups"]["a"], all);
        assert_eq!(mix["windows"]["week"], all);
        if scoped {
            assert_eq!(mix["windows"]["grant"], all);
        }
        assert_eq!(usage["spent"], json!({}));
        assert!(!f.root.path().join("calls").exists());
    }
}

#[test]
fn mix_does_not_save_a_shared_balance_for_a_spent_consumer() {
    for grant in [false, true] {
        let mut f = Fleet::new();
        f.pool["windows"] = json!({"week":{"kind":"rolling","seconds":604800,"limit":100}});
        for id in ["a", "b"] {
            f.pool["groups"][id]["windows"] = json!(["week"]);
        }
        f.pool["groups"]["a"]["expires_at"] = json!(f.at + 1800);
        if grant {
            f.pool["windows"]["grant"] =
                json!({"kind":"expires","limit":1,"expires_at":f.at+604800});
            f.pool["resources"]["b"]["windows"] = json!(["grant"]);
        } else {
            f.pool["groups"]["b"]["limit"] = json!(1);
        }
        let before = f.cli(&["usage", "--pace"]);
        assert_eq!(before["pace"]["mix"]["windows"]["week"]["budget"], 1);

        // B spends its only call. Nothing can use the week after A expires.
        let job = f.root.path().join("job.json");
        let mut mission: Value = serde_json::from_slice(&fs::read(&job).unwrap()).unwrap();
        mission["allow_resources"] = json!(["b"]);
        fs::write(job, mission.to_string()).unwrap();
        f.cli(&["run", "job.json", "--id", "last", "--all-in"]);
        let after = f.cli(&["usage", "--pace"]);
        assert_eq!(after["spent"], json!({"b":1}));
        let mix = &after["pace"]["mix"];
        assert_eq!(mix["calls"], json!({"a":99}));
        assert_eq!(mix["windows"]["week"], json!({"budget":99,"planned":99}));
    }
}

#[test]
fn mix_does_not_save_a_shared_balance_for_a_team_over_its_slots() {
    let mut f = Fleet::new();
    f.pool["windows"] = json!({"week":{"kind":"rolling","seconds":604800,"limit":100}});
    for id in ["a", "b"] {
        f.pool["groups"][id]["windows"] = json!(["week"]);
    }
    f.pool["groups"]["a"]["expires_at"] = json!(f.at + 1800);
    f.pool["resources"]["c"] = f.pool["resources"]["b"].clone();
    f.pool["resources"]["d"] = f.pool["resources"]["b"].clone();
    f.pool["actions"]["b"] = json!({"readers":["c","d"],"writer":"b"});
    let report = f.cli(&["usage", "--pace"]);
    let mix = &report["pace"]["mix"];
    assert_eq!(mix["windows"]["week"], json!({"budget":100,"planned":100}));
    assert_eq!(mix["calls"], json!({"a":100}));
    assert!(!f.root.path().join("calls").exists());
}

#[test]
fn mix_does_not_save_a_shared_balance_for_a_team_that_loses_a_reader() {
    let mut f = Fleet::new();
    f.pool["windows"] = json!({"week":{"kind":"rolling","seconds":604800,"limit":100}});
    for id in ["a", "b"] {
        f.pool["groups"][id]["windows"] = json!(["week"]);
    }
    // B never expires, but its only action also needs A as a reader.
    f.pool["groups"]["a"]["expires_at"] = json!(f.at + 1800);
    f.pool["actions"]["b"] = json!({"readers":["a"],"writer":"b"});
    let report = f.cli(&["usage", "--pace"]);
    let mix = &report["pace"]["mix"];
    assert_eq!(mix["windows"]["week"], json!({"budget":100,"planned":100}));
    assert_eq!(mix["calls"], json!({"a":100}));
    assert!(!f.root.path().join("calls").exists());
}

#[test]
fn mix_does_not_save_a_shared_balance_for_a_team_over_a_window_limit() {
    let mut f = Fleet::new();
    f.pool["windows"] = json!({
        "week":{"kind":"rolling","seconds":604800,"limit":100},
        "short":{"kind":"rolling","seconds":300,"limit":1}
    });
    f.pool["groups"]["a"]["windows"] = json!(["week"]);
    f.pool["groups"]["a"]["expires_at"] = json!(f.at + 1800);
    // The team needs two short units at once. No reset can provide them.
    f.pool["groups"]["b"]["windows"] = json!(["week", "short"]);
    f.pool["resources"]["c"] = f.pool["resources"]["b"].clone();
    f.pool["actions"]["b"] = json!({"readers":["c"],"writer":"b"});
    let report = f.cli(&["usage", "--pace"]);
    let pace = &report["pace"];
    assert_eq!(pace["actions"]["b"]["funded"], 0);
    let mix = &pace["mix"];
    assert_eq!(mix["windows"]["week"], json!({"budget":100,"planned":100}));
    assert_eq!(mix["calls"], json!({"a":100}));
    assert!(!f.root.path().join("calls").exists());
}

#[test]
fn mix_shares_one_target_through_the_last_consumers_expiry() {
    for (first, last) in [("a", "b"), ("b", "a")] {
        let mut f = Fleet::new();
        f.pool["windows"] = json!({"week":{"kind":"rolling","seconds":604800,"limit":100}});
        for id in [first, last] {
            f.pool["groups"][id]["windows"] = json!(["week"]);
        }
        f.pool["groups"][first]["expires_at"] = json!(f.at + 1800);
        f.pool["groups"][last]["expires_at"] = json!(f.at + 8100);
        f.pool["resources"][first]["units"] = json!(4);
        let report = f.cli(&["usage", "--pace"]);
        let mix = &report["pace"]["mix"];
        // ceil(100 * 3600 / 8100) = 45. Spend 44 on the first writer
        // and the remaining unit on the later one, in either ID order.
        assert_eq!(mix["windows"]["week"], json!({"budget":45,"planned":45}));
        assert_eq!(mix["calls"][first], 11);
        assert_eq!(mix["calls"][last], 1);
        assert_eq!(mix["groups"][first]["planned"], 44);
        assert_eq!(mix["groups"][last]["planned"], 1);

        // An undated consumer keeps the original weekly horizon.
        f.pool["groups"][last]["expires_at"] = Value::Null;
        let report = f.cli(&["usage", "--pace"]);
        let mix = &report["pace"]["mix"];
        assert_eq!(mix["windows"]["week"], json!({"budget":1,"planned":1}));
        assert_eq!(mix["calls"][first], 0);
        assert_eq!(mix["calls"][last], 1);
    }
}

#[test]
fn mix_does_not_treat_a_reset_or_an_alias_grant_as_a_shared_expiry() {
    let mut f = Fleet::new();
    f.pool["windows"] = json!({
        "week":{"kind":"rolling","seconds":604800,"limit":100},
        "grant":{"kind":"expires","expires_at":f.at+1800,"limit":30},
        "short":{"kind":"rolling","seconds":1800,"limit":30}
    });
    f.pool["groups"]["a"]["windows"] = json!(["week"]);
    f.pool["groups"]["b"]["windows"] = json!([]);
    f.pool["resources"]["a"]["windows"] = json!(["grant"]);
    f.pool["resources"]["b"]["group"] = json!("a");
    f.pool["resources"]["b"]["windows"] = json!(["short"]);
    for team_only in [false, true] {
        if team_only {
            // A consumer omitted from the solo mix can still use the
            // balance after the other writer loses its grant.
            f.pool["resources"]["c"] = f.pool["resources"]["a"].clone();
            f.pool["resources"]["c"]["group"] = json!("b");
            f.pool["resources"]["c"]["windows"] = json!([]);
            f.pool["actions"]["b"] = json!({"writer":"c","readers":["b"]});
        }
        let report = f.cli(&["usage", "--pace"]);
        let pace = &report["pace"];
        assert_eq!(pace["workers"]["a"]["next_hour"], 30);
        assert_eq!(pace["workers"]["b"]["next_hour"], 30);
        assert_eq!(
            pace["mix"]["windows"]["week"],
            json!({"budget":1,"planned":1})
        );
        assert_eq!(pace["mix"]["groups"]["a"]["budget"], 100);
        assert_eq!(pace["mix"]["calls"].get("b").is_none(), team_only);
        assert!(!f.root.path().join("calls").exists());
    }
}

#[test]
fn an_observed_reset_cannot_shorten_an_equally_binding_grant() {
    let mut f = Fleet::new();
    // The short reading and the grant each leave 40 calls. The short
    // reset renews only its own window, so the grant keeps its week.
    f.pool["windows"]["week"]["limit"] = json!(10000);
    f.pool["windows"]["grant"] = json!({"kind":"expires","limit":40,"expires_at":f.at+604800});
    f.pool["resources"]["a"]["windows"] = json!(["grant"]);
    f.cli(&["observe"]);
    let report = f.cli(&["usage", "--pace"]);
    let a = &report["pace"]["workers"]["a"];
    assert_eq!(a["funded"], 40);
    assert_eq!(a["limiting_windows"], json!(["grant", "short"]));
    assert_eq!(a["spend_by"], f.at + 604800);
    assert_eq!(a["next_hour"], 1);
    let plan = f.cli(&["plan", "job.json", "--all-in"]);
    assert_eq!(plan["action"], "b");
    assert!(!f.root.path().join("calls").exists());
}

#[test]
fn a_nonbinding_short_reset_cannot_shorten_a_binding_account_cap() {
    let mut f = Fleet::tied_deadlines();
    // One call is left on the account. Both of its windows hold more.
    f.pool["groups"]["a"]["limit"] = json!(1);
    f.pool["windows"]["week"]["limit"] = json!(90);
    f.pool["windows"]["week"]["seconds"] = json!(604800);
    let report = f.cli(&["usage", "--pace"]);
    let a = &report["pace"]["workers"]["a"];
    assert_eq!(a["funded"], 1);
    assert_eq!(a["limiting_groups"], json!(["a"]));
    assert_eq!(a["limiting_windows"], json!([]));
    assert_eq!(a["spend_by"], f.at + 604800);
    assert_eq!(a["next_hour"], 1);
    // B's calls really do expire within the hour.
    let plan = f.cli(&["plan", "job.json", "--all-in"]);
    assert_eq!(plan["action"], "b");
    assert!(!f.root.path().join("calls").exists());
}

#[test]
fn a_nonbinding_short_reset_cannot_shorten_a_binding_expiring_grant() {
    let mut f = Fleet::new();
    f.pool["windows"] = json!({
        "short":{"kind":"rolling","seconds":300,"limit":40},
        "grant":{"kind":"expires","expires_at":f.at+604800,"limit":1},
        "hour":{"kind":"rolling","seconds":3500,"limit":80}
    });
    f.pool["groups"]["a"]["windows"] = json!(["short", "grant"]);
    let report = f.cli(&["usage", "--pace"]);
    let a = &report["pace"]["workers"]["a"];
    assert_eq!(a["funded"], 1);
    assert_eq!(a["limiting_windows"], json!(["grant"]));
    assert_eq!(a["spend_by"], f.at + 604800);
    assert_eq!(a["next_hour"], 1);
    let plan = f.cli(&["plan", "job.json", "--all-in"]);
    assert_eq!(plan["action"], "b");
    assert!(!f.root.path().join("calls").exists());
}

#[test]
fn a_later_charge_forgets_rolling_debits_after_they_expire() {
    let mut f = Fleet::new();
    f.pool["windows"] = json!({
        "burst": {"kind":"rolling","seconds":1,"limit":10},
        "kept": {"kind":"rolling","seconds":604800,"limit":10}
    });
    f.pool["groups"]["a"]["windows"] = json!(["burst"]);
    f.pool["groups"]["b"]["windows"] = json!(["kept"]);
    let job = f.root.path().join("job.json");
    let mut mission: Value = serde_json::from_slice(&fs::read(&job).unwrap()).unwrap();
    let run = |mission: &mut Value, who: &str, id: &str| {
        mission["allow_resources"] = json!([who]);
        mission["goal"] = json!(id);
        fs::write(f.root.path().join("job.json"), mission.to_string()).unwrap();
        fs::write(f.root.path().join("code"), "broken").unwrap();
        let report = f.cli(&["run", "job.json", "--id", id, "--all-in"]);
        assert_eq!(report["status"], "verified");
    };
    for id in ["one", "two", "three"] {
        run(&mut mission, "a", id);
    }
    fn rows(value: &Value, seconds: u64) -> usize {
        if let Some(map) = value.as_object() {
            let mut count = 0;
            if map
                .get("window")
                .and_then(|w| w.get("seconds"))
                .and_then(Value::as_u64)
                == Some(seconds)
            {
                count += map
                    .get("events")
                    .and_then(Value::as_array)
                    .map_or(0, |events| events.len());
            }
            count
                + map
                    .values()
                    .map(|child| rows(child, seconds))
                    .sum::<usize>()
        } else if let Some(items) = value.as_array() {
            items.iter().map(|child| rows(child, seconds)).sum()
        } else {
            0
        }
    }
    let ledger = f.root.path().join(".spool/capacity.json");
    let load = || -> Value { serde_json::from_slice(&fs::read(&ledger).unwrap()).unwrap() };
    // Debits released by the clock stay stored until some later charge.
    let retained = rows(&load(), 1);
    assert!(retained >= 1, "retained {retained}");
    std::thread::sleep(std::time::Duration::from_secs(2));
    assert_eq!(rows(&load(), 1), retained);
    run(&mut mission, "b", "later");
    assert_eq!(rows(&load(), 1), 0);
    assert_eq!(rows(&load(), 604800), 1);
    let usage = f.cli(&["usage"]);
    assert_eq!(usage["windows"]["burst"]["error"], Value::Null);
    assert_eq!(usage["windows"]["burst"]["remaining"], 10);
    assert_eq!(usage["windows"]["kept"]["remaining"], 9);
}
