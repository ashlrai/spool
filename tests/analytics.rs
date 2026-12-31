//! Offline receipts exercise historical schema changes and exact attribution.
//! The last test also produces a real record through the local worker protocol.
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const DAY: u64 = 86_400;
const PYTHON: &str = if cfg!(windows) { "python" } else { "python3" };

struct Fleet {
    root: tempfile::TempDir,
    now: u64,
    current: String,
}

impl Fleet {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let command = json!([
            PYTHON,
            "-I",
            "-S",
            "-c",
            "import json,sys; r=json.load(sys.stdin); print(json.dumps({'brief':'PRIVATE_TEXT','edits':{'test.txt':'ok'} if r['role']=='writer' else {}, 'tokens':7}))"
        ]);
        let worker =
            |units| json!({"group":"local","command":command,"units":units,"context_bytes":8192});
        let pool = json!({
            "version":1,"default":"single",
            "groups":{"local":{"billing":"local","slots":4,"limit":100}},
            "resources":{"x":worker(2),"y":worker(3),"a":worker(1),"b":worker(4)},
            "actions":{"single":{"writer":"a"},"team":{"readers":["x","y"],"writer":"a"}}
        });
        fs::write(root.path().join("pool.json"), pool.to_string()).unwrap();
        let mut fleet = Self {
            root,
            now: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs(),
            current: String::new(),
        };
        let empty = fleet.analytics(&[]);
        assert_eq!(empty["days"], 7);
        assert_eq!(empty["workload"]["calls"], 0);
        assert!(empty["workload"]["p50_ms"].is_null());
        assert!(!fleet.root.path().join(".spool").exists());
        fleet.current = empty["pool_sha256"].as_str().unwrap().to_owned();
        fleet
    }

    fn cli(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(self.root.path())
            .args(args)
            .output()
            .unwrap()
    }

    fn analytics(&self, options: &[&str]) -> Value {
        let output = self.cli(&[&["analytics"][..], options].concat());
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty());
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(!text.contains("PRIVATE"));
        serde_json::from_str(&text).unwrap()
    }

    fn save(&self, id: &str, record: &Value) -> PathBuf {
        let path = self.root.path().join(".spool/runs").join(id);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("record.json"), record.to_string()).unwrap();
        path
    }

    fn measured(&self, options: &[&str]) -> (Value, Value) {
        let file = self.root.path().join("io.json");
        let output = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(self.root.path())
            .env("SPOOL_IO_COUNTS_FILE", &file)
            .args([&["analytics"][..], options].concat())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty());
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(!text.contains("PRIVATE"));
        let report = serde_json::from_str(&text).unwrap();
        let counts = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
        (report, counts)
    }
}

fn record(id: &str, revision: &str, at: u64, events: Vec<(&str, Value)>) -> Value {
    let mut timeline = Vec::new();
    let mut units = 0;
    let mut candidate = Value::Null;
    for (name, detail) in [
        (
            "plan",
            json!({"pool_sha256":revision,"all_in":true,"live":true}),
        ),
        (
            "baseline",
            json!({"passed":false,"snapshot_sha256":"1".repeat(64)}),
        ),
    ]
    .into_iter()
    .chain(events)
    {
        if name == "dispatch" {
            units += detail["units"].as_u64().unwrap();
        }
        if name == "check" && detail["passed"] == true {
            candidate = detail["snapshot_sha256"].clone();
        }
        timeline.push(json!({"seq":timeline.len(),"run":id,"event":name,"at":at,"detail":detail}));
    }
    json!({
        "id":id,"live":true,"pool_sha256":revision,
        "status":if candidate.is_null() {"running"}else{"verified"},
        "units":units,"candidate_sha256":candidate,"events":timeline,
        "replies":{"PRIVATE_worker":{"brief":"PRIVATE_response","edits":["PRIVATE_code"]}}
    })
}

fn one(id: &str, revision: &str, at: u64) -> Value {
    record(
        id,
        revision,
        at,
        vec![
            (
                "dispatch",
                json!({"step":1,"role":"writer","workers":["a"],"units":1}),
            ),
            (
                "reply",
                json!({"step":1,"role":"writer","worker":"a","tokens":4,"model":"vendor/a:1"}),
            ),
            ("joined", json!({"step":1,"role":"writer","elapsed_ms":75})),
            (
                "check",
                json!({"step":1,"changed":true,"passed":true,"snapshot_sha256":"2".repeat(64)}),
            ),
        ],
    )
}

#[test]
fn credits_only_the_winning_writer_across_a_quota_handoff() {
    let p = Fleet::new();
    let id = "PRIVATE_run";
    let rec = record(
        id,
        &p.current,
        p.now,
        vec![
            (
                "dispatch",
                json!({"step":1,"role":"reader","workers":["x","y"],"units":5,
            "worker_units":{"x":2,"y":3},"groups":{"x":"local","y":"local"}}),
            ),
            (
                "reply",
                json!({"step":1,"role":"reader","worker":"x","tokens":10,"elapsed_ms":30,"model":"read"}),
            ),
            (
                "reply",
                json!({"step":1,"role":"reader","worker":"y","tokens":5,"elapsed_ms":20,"model":"read"}),
            ),
            ("joined", json!({"step":1,"role":"reader","elapsed_ms":45})),
            (
                "dispatch",
                json!({"step":1,"role":"writer","workers":["a"],"units":1}),
            ),
            (
                "reply",
                json!({"step":1,"role":"writer","worker":"a","tokens":1,"model":"old"}),
            ),
            ("joined", json!({"step":1,"role":"writer","elapsed_ms":10})),
            ("check", json!({"step":1,"changed":false,"passed":false})),
            (
                "dispatch",
                json!({"step":2,"role":"writer","workers":["a"],"units":1}),
            ),
            (
                "quota_paused",
                json!({"step":2,"role":"writer","worker":"a","model":"old"}),
            ),
            ("joined", json!({"step":2,"role":"writer","elapsed_ms":600})),
            (
                "handoff",
                json!({"step":2,"original_writer":"a","writer":"b"}),
            ),
            (
                "dispatch",
                json!({"step":2,"role":"writer","workers":["b"],"units":4}),
            ),
            (
                "reply",
                json!({"step":2,"role":"writer","worker":"b","tokens":8,"elapsed_ms":40,"model":"new"}),
            ),
            ("joined", json!({"step":2,"role":"writer","elapsed_ms":50})),
            (
                "check",
                json!({"step":2,"changed":true,"passed":true,"snapshot_sha256":"2".repeat(64)}),
            ),
        ],
    );
    p.save(id, &rec);
    let r = p.analytics(&[]);
    let t = &r["workload"];
    assert_eq!(*t, r["current"]);
    assert_eq!(*t, r["groups"]["local"]);
    for (k, n) in [
        ("runs", 1),
        ("writer_runs", 1),
        ("reader_runs", 1),
        ("units", 11),
        ("calls", 5),
        ("reader_calls", 2),
        ("writer_calls", 3),
        ("checks", 2),
        ("replies", 4),
        ("quota_pauses", 1),
        ("tokens", 24),
        ("token_samples", 4),
        ("verified", 1),
        ("handoffs", 1),
        ("latency_samples", 4),
        ("p50_ms", 20),
        ("p95_ms", 40),
    ] {
        assert_eq!(t[k], n, "{k}");
    }
    assert_eq!(r["workers"]["a"]["handoffs_out"], 1);
    assert_eq!(r["workers"]["b"]["handoffs_in"], 1);
    assert_eq!(r["workers"]["a"]["writer_runs"], 1);
    assert_eq!(r["workers"]["a"]["verified"], 0);
    assert_eq!(r["workers"]["x"]["verified"], 0);
    assert_eq!(r["workers"]["b"]["verified"], 1);
    assert_eq!(r["models"]["read"]["writer_runs"], 0);
    assert_eq!(r["models"]["read"]["reader_runs"], 1);
    assert_eq!(r["models"]["old"]["handoffs_out"], 1);
    assert_eq!(r["models"]["new"]["verified"], 1);
    assert_eq!(r["coverage"]["unreadable"], 0);
}

#[test]
fn an_answer_that_was_no_use_took_its_tokens_too() {
    let p = Fleet::new();
    let id = "wasted";
    let rec = record(
        id,
        &p.current,
        p.now,
        vec![
            (
                "dispatch",
                json!({"step":1,"role":"writer","workers":["a"],"units":1}),
            ),
            (
                "proposal_rejected",
                json!({"step":1,"role":"writer","worker":"a","used":[{"input":90,"output":10}]}),
            ),
            ("joined", json!({"step":1,"role":"writer","elapsed_ms":10})),
            (
                "dispatch",
                json!({"step":2,"role":"writer","workers":["a"],"units":1}),
            ),
            (
                "reply",
                json!({"step":2,"role":"writer","worker":"a","tokens":60,"used":[{"input":50,"output":10}]}),
            ),
            ("joined", json!({"step":2,"role":"writer","elapsed_ms":10})),
        ],
    );
    p.save(id, &rec);
    let r = p.analytics(&[]);
    for (k, n) in [
        ("replies", 1),
        ("rejected", 1),
        ("tokens", 160),
        ("token_samples", 2),
    ] {
        assert_eq!(r["workers"]["a"][k], n, "{k}");
    }
    assert_eq!(r["spend"]["total"]["tokens"], 160);
}

#[test]
fn historical_revisions_keep_original_attribution_and_window_boundaries() {
    let p = Fleet::new();
    let old = "b".repeat(64);
    let midnight = p.now / DAY * DAY;
    let id = "prior";
    let rec = record(
        id,
        &old,
        midnight - 1,
        vec![
            (
                "dispatch",
                json!({"step":1,"role":"reader","workers":["x","y"],"units":12}),
            ),
            ("reply", json!({"step":1,"role":"reader","worker":"x"})),
            ("reply", json!({"step":1,"role":"reader","worker":"y"})),
            ("joined", json!({"step":1,"role":"reader","elapsed_ms":123})),
            (
                "dispatch",
                json!({"step":1,"role":"writer","workers":["a"],"units":7,
            "groups":{"a":"pre_move"},"worker_units":{"a":7}}),
            ),
            (
                "unknown",
                json!({"step":1,"worker":"a","elapsed_ms":890,"model":"past-v2"}),
            ),
            ("held", json!({"step":1})),
        ],
    );
    p.save(id, &rec);
    p.save("today", &one("today", &p.current, midnight));
    p.save("outside", &one("outside", &p.current, midnight - DAY - 1));
    p.save("clock_skew", &one("clock_skew", &p.current, p.now + DAY));
    let r = p.analytics(&["--days", "2", "--all"]);
    assert_eq!(r["trend"][0]["day_start"], midnight - DAY);
    assert_eq!(r["trend"][0]["calls"], 3);
    assert_eq!(r["trend"][1]["calls"], 1);
    assert_eq!(r["current"]["verified"], 1);
    assert_eq!(r["previous"]["units"], 19);
    assert_eq!(r["previous"]["uncertain"], 1);
    assert_eq!(r["previous"]["latency_samples"], 0);
    assert_eq!(r["workload"]["units"], 20);
    assert_eq!(r["groups"]["local"]["calls"], 1);
    assert_eq!(r["groups"]["pre_move"]["units"], 7);
    assert_eq!(r["groups"]["pre_move"]["previous_calls"], 1);
    assert_eq!(r["workers"]["a"]["units"], 8);
    assert_eq!(r["workers"]["x"]["units"], 0);
    assert_eq!(r["workers"]["y"]["latency_samples"], 0);
    assert_eq!(r["coverage"]["unattributed_units"], 12);
    assert_eq!(r["coverage"]["ungrouped_calls"], 2);
    assert_eq!(r["coverage"]["unmodeled_calls"], 2);
    let today = p.analytics(&["--days", "1"]);
    assert_eq!(today["workload"]["calls"], 1);
    assert_eq!(today["previous"]["calls"], 0);
    assert_eq!(today["workload"]["p50_ms"], 75);
    assert!(today.get("trend").is_none() && today["more"] == "trend with --all");
    assert_eq!(
        p.analytics(&["--days", "365", "--all"])["trend"]
            .as_array()
            .unwrap()
            .len(),
        365
    );
    for bad in ["0", "366", "-1"] {
        assert_eq!(p.cli(&["analytics", "--days", bad]).status.code(), Some(2));
    }
}

#[test]
fn a_record_last_saved_before_the_window_is_not_read() {
    let p = Fleet::new();
    let midnight = p.now / DAY * DAY;
    let save = |id, record: &Value, at| {
        let path = p.save(id, record).join("record.json");
        let file = fs::File::options().write(true).open(path).unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_secs(at))
            .unwrap();
    };
    // The clock went back half a day after this call.
    let call = one("set_back", &p.current, p.now);
    save("set_back", &call, midnight - DAY / 2);
    save("damaged", &json!("PRIVATE"), midnight - 2 * DAY);
    for (days, unreadable) in [("1", 0), ("2", 1)] {
        let r = p.analytics(&["--days", days]);
        assert_eq!(r["workload"]["calls"], 1);
        assert_eq!(r["coverage"]["records"], 1);
        assert_eq!(r["coverage"]["unreadable"], unreadable, "{days}");
    }
}

#[test]
fn only_a_record_with_a_call_in_the_window_looks_up_its_leader() {
    let p = Fleet::new();
    let midnight = p.now / DAY * DAY;
    // Each lookup of a damaged marker adds one to the unreadable count.
    for i in 0..4 {
        let id = format!("run_{i}");
        let at = if i == 0 { p.now } else { midnight - 1 };
        let path = p.save(&id, &one(&id, &p.current, at));
        fs::create_dir(path.join("lead.json")).unwrap();
    }
    let r = p.analytics(&["--days", "1"]);
    assert_eq!(r["coverage"]["unreadable"], 1);
    assert_eq!(r["coverage"]["records"], 3);
    assert_eq!(r["workload"]["calls"], 0);
}

#[test]
fn an_uncertain_call_keeps_its_joined_wait_in_latency() {
    let p = Fleet::new();
    let id = "uncertain_wait";
    let events = vec![
        (
            "dispatch",
            json!({"step":1,"role":"writer","workers":["a"],"units":1}),
        ),
        ("unknown", json!({"step":1,"worker":"a"})),
        (
            "joined",
            json!({"step":1,"role":"writer","elapsed_ms":2_460_000}),
        ),
    ];
    p.save(id, &record(id, &p.current, p.now, events));
    let r = p.analytics(&[]);
    assert_eq!(r["workload"]["uncertain"], 1);
    assert_eq!(r["workload"]["latency_samples"], 1);
    assert_eq!(r["workload"]["p50_ms"], 2_460_000);
    assert_eq!(r["workers"]["a"]["latency_samples"], 1);
}

#[test]
fn a_model_that_only_its_call_names_counts_with_and_without_the_size_of_its_context() {
    let p = Fleet::new();
    for (id, model) in [
        ("long", "claude-opus-5-6[1m]"),
        ("usual", "claude-opus-5-6"),
    ] {
        let mut run = one(id, &p.current, p.now);
        let events = run["events"].as_array_mut().unwrap();
        let reply = events.iter_mut().find(|e| e["event"] == "reply").unwrap();
        reply["detail"]["model"] = json!(model);
        p.save(id, &run);
    }
    let r = p.analytics(&[]);
    assert_eq!(r["coverage"]["unmodeled_calls"], 0);
    assert_eq!(r["models"]["claude-opus-5-6"]["calls"], 2, "{r}");
    assert_eq!(r["models"].as_object().unwrap().len(), 1);
}

#[test]
fn separates_the_leaders_receipts_from_user_work() {
    let p = Fleet::new();
    let lead = p.save("team", &one("team", &p.current, p.now));
    fs::write(lead.join("lead.json"), "PRIVATE_conversation").unwrap();
    p.save("project", &one("project", &p.current, p.now));
    let r = p.analytics(&[]);
    assert_eq!(r["lead"]["verified"], 1);
    assert_eq!(r["workload"]["verified"], 1);
    assert_eq!(r["models"]["vendor/a:1"]["calls"], 1);
    assert_eq!(r["coverage"]["records"], 2);
    // All of them cost something. The pool says that this account is a computer here.
    let spend = &r["spend"]["models"][0];
    assert_eq!((&spend["calls"], &spend["tokens"]), (&json!(2), &json!(8)));
    assert!(spend["unpriced_calls"].is_null());
}

#[test]
fn an_answer_that_nobody_asked_the_leader_for_is_no_verified_change() {
    let p = Fleet::new();
    let told = || json!({"used":[{"model":"claude-haiku-4-5","input":M}]});
    let sent = |family: &str| json!({"family":family});
    // They have no `lead.json`, also those that an older Spool left here.
    for (id, family) in [
        ("asks-0123456789abcdef01234567", "asks"),
        ("repeats-0123456789abcdef01234567", "repeats"),
        ("q-fix", "fix"),
        // Somebody gave a run of their own such a name.
        ("asks-mine", "docs"),
    ] {
        let run = paid(id, p.now, sent(family), ("reply", told()), Some(true));
        p.save(id, &run);
    }
    let r = p.analytics(&[]);
    for (part, n) in [("workload", 2), ("lead", 2)] {
        for of in ["runs", "calls", "verified"] {
            assert_eq!(r[part][of], n, "{part} {of}");
        }
    }
    assert_eq!(r["workers"]["a"]["verified"], 2);
    // It is paid for all the same, and in no average of what a change costs.
    let spend = &r["spend"];
    assert_eq!(spend["total"]["included_micro_usd"], 4 * M);
    assert_eq!(spend["jobs"]["asks"]["included_micro_usd"], M);
    assert_eq!(spend["total"]["finished"], 2);
    let each = spend["per_finished_change"].as_object().unwrap();
    assert_eq!(each.keys().collect::<Vec<_>>(), ["docs", "fix"]);
}

#[test]
fn ignores_aliased_or_inconsistent_receipts_without_leaking_their_contents() {
    let p = Fleet::new();
    let malformed = p.save("PRIVATE_malformed", &json!({"private":"PRIVATE_contents"}));
    fs::write(malformed.join("record.json"), b"{PRIVATE").unwrap();
    for i in 0..9 {
        let id = format!("bad_{i}");
        let mut rec = one(&id, &p.current, p.now);
        match i {
            0 => rec["events"][4]["seq"] = json!(3),
            1 => rec["events"][3]["detail"]["worker"] = json!("y"),
            2 => rec["events"][2]["detail"]["groups"] = json!({"a":"wrong"}),
            3 => rec["units"] = json!(2),
            4 => rec["candidate_sha256"] = json!("a".repeat(64)),
            5 => rec["events"][2]["detail"]["billing"] = json!({"PRIVATE":"api"}),
            6 => rec["events"][2]["detail"]["family"] = json!("PRIVATE kind"),
            7 => rec["events"][2]["detail"]["billing"] = json!({"a":"api"}),
            _ => rec["events"][4]["event"] = json!("unknown_thing"),
        }
        p.save(&id, &rec);
    }
    let aliased = p.save("alias", &one("alias", &p.current, p.now));
    fs::hard_link(aliased.join("record.json"), aliased.join("other.json")).unwrap();
    p.save("good", &one("good", &p.current, p.now));
    let r = p.analytics(&[]);
    assert_eq!(r["coverage"]["records"], 1);
    assert_eq!(r["coverage"]["unreadable"], 11);
    assert_eq!(r["workload"]["calls"], 1);
    assert_eq!(r["workload"]["verified"], 1);
}

#[test]
fn actual_parallel_workers_emit_consumable_metadata() {
    let p = Fleet::new();
    let mission = json!({
        "version":1,"family":"testing","root":".","goal":"PRIVATE fix",
        "files":["test.txt"],"writable":["test.txt"],
        "budget":6,"attempts":1,"timeout_ms":8000,
        "verify":[PYTHON,"-I","-S","-c","import pathlib,sys; sys.exit(pathlib.Path('test.txt').read_text()!='ok')"]
    });
    fs::write(p.root.path().join("mission.json"), mission.to_string()).unwrap();
    fs::write(p.root.path().join("test.txt"), "not yet").unwrap();
    let out = p.cli(&[
        "run",
        "mission.json",
        "--action",
        "team",
        "--id",
        "end_to_end",
    ]);
    assert!(out.status.success(), "{out:?}");
    let r = p.analytics(&[]);
    assert_eq!(r["coverage"]["unreadable"], 0);
    assert_eq!(r["workload"]["verified"], 1);
    assert_eq!(r["workload"]["units"], 6);
    assert_eq!(r["workload"]["tokens"], 21);
    assert_eq!(r["workload"]["latency_samples"], 3);
    assert_eq!(r["workers"]["x"]["latency_samples"], 1);
    assert_eq!(r["workers"]["a"]["verified"], 1);
    let change = json!({"finished":1,"tokens":21,"added_lines":1,"removed_lines":1});
    assert_eq!(r["spend"]["per_finished_change"], json!({"testing":change}));
    let mut pool: Value =
        serde_json::from_slice(&fs::read(p.root.path().join("pool.json")).unwrap()).unwrap();
    pool["resources"]["x"]["units"] = json!(20);
    fs::write(p.root.path().join("pool.json"), pool.to_string()).unwrap();
    let after = p.analytics(&[]);
    assert_eq!(after["previous"]["verified"], 1);
    assert_eq!(after["workers"]["x"]["units"], 2);
    assert_eq!(after["groups"]["local"]["units"], 6);
    assert_eq!(after["coverage"]["unattributed_units"], 0);
}

#[test]
fn a_job_that_waits_after_its_agent_broke_off_is_counted_and_not_called_unreadable() {
    let p = Fleet::new();
    let stopped = "print('{\"version\":1,\"status\":\"worker_stopped\"}'); raise SystemExit(68)";
    let path = p.root.path().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["resources"]["a"]["command"][4] = json!(stopped);
    fs::write(&path, pool.to_string()).unwrap();
    let mission = json!({
        "version":1,"family":"testing","root":".","goal":"PRIVATE fix",
        "files":["test.txt"],"writable":["test.txt"],
        "budget":6,"attempts":1,"timeout_ms":8000,"verify":[PYTHON,"-I","-S","-c","raise SystemExit(1)"]
    });
    fs::write(p.root.path().join("mission.json"), mission.to_string()).unwrap();
    fs::write(p.root.path().join("test.txt"), "not yet").unwrap();
    let out = p.cli(&["run", "mission.json", "--id", "broke_off"]);
    // The engine itself says how it saves such a job, not this test.
    let out: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!((&out["status"], &out["units"]), (&json!("held"), &json!(1)));

    let r = p.analytics(&[]);
    assert_eq!(r["coverage"]["unreadable"], 0);
    // It can go on, so nobody may be told to move it away.
    assert!(r["says"].is_null(), "{}", r["says"]);
    // No answer came, which is not the same as a change that failed its check.
    for (name, n) in [
        ("writer_runs", 1),
        ("units", 1),
        ("rejected", 1),
        ("checks", 0),
        ("verified", 0),
    ] {
        assert_eq!(r["workload"][name], n, "{name}");
        assert_eq!(r["workers"]["a"][name], n, "{name}");
    }
    assert_eq!(r["spend"]["outcomes"]["no_answer"]["calls"], 1);
}

#[test]
fn handoff_before_original_dispatch_does_not_invent_an_extra_call() {
    let p = Fleet::new();
    let id = "capacity";
    let events = vec![
        (
            "handoff",
            json!({"step":1,"original_writer":"b","writer":"a"}),
        ),
        (
            "dispatch",
            json!({"step":1,"role":"writer","workers":["a"],"units":1}),
        ),
        (
            "edit_rejected",
            json!({"step":1,"role":"writer","worker":"a"}),
        ),
        ("joined", json!({"step":1,"role":"writer","elapsed_ms":40})),
    ];
    p.save(id, &record(id, &p.current, p.now, events));
    let r = p.analytics(&[]);
    assert_eq!(r["workload"]["calls"], 1);
    assert_eq!(r["workload"]["rejected"], 1);
    assert_eq!(r["workers"]["b"]["handoffs_out"], 1);
    assert_eq!(r["workers"]["b"]["runs"], 0);
    assert_eq!(r["workers"]["a"]["handoffs_in"], 1);
    assert_eq!(r["workers"]["a"]["checks"], 0);
}

#[test]
fn a_blocked_runs_directory_is_named_with_the_next_step() {
    let p = Fleet::new();
    let runs = p.root.path().join(".spool/runs");
    fs::create_dir(p.root.path().join(".spool")).unwrap();
    fs::write(&runs, "PRIVATE").unwrap();
    let out = p.cli(&["analytics"]);
    assert!(!out.status.success());
    let text = format!("{out:?}");
    assert!(text.contains("runs is not a directory. Move it"), "{text}");
    assert!(!text.contains("PRIVATE"));
    fs::rename(&runs, p.root.path().join("moved")).unwrap();
    assert_eq!(p.analytics(&[])["workload"]["calls"], 0);
}

#[cfg(unix)]
#[test]
fn a_symlinked_runs_directory_is_named_as_a_link_with_the_next_step() {
    let p = Fleet::new();
    let target = p.root.path().join("target_runs");
    let runs = p.root.path().join(".spool/runs");
    fs::create_dir(&target).unwrap();
    fs::create_dir(p.root.path().join(".spool")).unwrap();
    std::os::unix::fs::symlink(&target, &runs).unwrap();
    let out = p.cli(&["analytics"]);
    assert!(!out.status.success());
    let text = format!("{out:?}");
    assert!(
        text.contains(
            "runs is a symbolic link, not a directory. Replace it with its target, then retry"
        ),
        "{text}"
    );
    fs::remove_file(&runs).unwrap();
    fs::rename(&target, &runs).unwrap();
    assert_eq!(p.analytics(&[])["workload"]["calls"], 0);
}

#[cfg(unix)]
#[test]
fn an_unreadable_runs_directory_is_named_with_the_next_step() {
    use std::os::unix::fs::PermissionsExt;
    let p = Fleet::new();
    let runs = p.root.path().join(".spool/runs");
    fs::create_dir_all(&runs).unwrap();
    for dir in [".spool/runs", ".spool"] {
        let path = p.root.path().join(dir);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        let readable = fs::read_dir(&path).is_ok();
        let out = p.cli(&["analytics"]);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        // Root can read a directory whatever its mode.
        if readable {
            return;
        }
        assert!(!out.status.success());
        let text = format!("{out:?}");
        assert!(
            text.contains("could not read")
                && text.contains(&format!("{dir}. Check its permissions, then retry")),
            "{text}"
        );
    }
    assert_eq!(p.analytics(&[])["workload"]["calls"], 0);
}

#[test]
fn caps_resource_rows_without_losing_overall_counts() {
    let p = Fleet::new();
    let old = "d".repeat(64);
    let mut events = Vec::new();
    // The first one works again when no other one gets a row anymore.
    for i in (0..1025).chain([0]) {
        let id = format!("w{i}");
        events.push((
            "dispatch",
            json!({"step":1,"role":"writer","workers":[id],"units":1}),
        ));
        events.push((
            "quota_paused",
            json!({"step":1,"role":"writer","worker":id,"model":id}),
        ));
        events.push(("joined", json!({"step":1,"role":"writer","elapsed_ms":5})));
    }
    p.save("many", &record("many", &old, p.now, events));
    let r = p.analytics(&[]);
    assert_eq!(r["coverage"]["truncated"], true);
    assert_eq!(r["workload"]["calls"], 1026);
    assert_eq!(r["workers"]["w0"]["calls"], 2);
    assert_eq!(r["workers"].as_object().unwrap().len(), 1024);
    assert_eq!(r["spend"]["total"]["calls"], 1026);
    assert_eq!(r["spend"]["models"].as_array().unwrap().len(), 1024);
}

#[test]
fn repeated_handoffs_keep_the_original_writers_model_and_group() {
    let p = Fleet::new();
    let id = "repeated_handoff";
    let to_b = |step| {
        json!({"step":step,"role":"writer","workers":["b"],"units":4,
            "groups":{"b":"team_b"}})
    };
    let events = vec![
        (
            "dispatch",
            json!({"step":1,"role":"writer","workers":["a"],"units":1,
            "groups":{"a":"team_a"}}),
        ),
        (
            "quota_paused",
            json!({"step":1,"role":"writer","worker":"a","model":"old"}),
        ),
        ("joined", json!({"step":1,"role":"writer"})),
        (
            "handoff",
            json!({"step":1,"original_writer":"a","writer":"b"}),
        ),
        ("dispatch", to_b(1)),
        ("reply", json!({"step":1,"role":"writer","worker":"b"})),
        ("joined", json!({"step":1,"role":"writer"})),
        ("check", json!({"step":1,"changed":false,"passed":false})),
        // The original writer is still out of quota, so it is not dispatched.
        (
            "handoff",
            json!({"step":2,"original_writer":"a","writer":"b"}),
        ),
        ("dispatch", to_b(2)),
        (
            "quota_paused",
            json!({"step":2,"role":"writer","worker":"b"}),
        ),
        ("joined", json!({"step":2,"role":"writer"})),
    ];
    p.save(id, &record(id, &"b".repeat(64), p.now, events));
    let r = p.analytics(&[]);
    assert_eq!(r["coverage"]["unreadable"], 0);
    assert_eq!(r["workload"]["handoffs_out"], 2);
    assert_eq!(r["workers"]["a"]["handoffs_out"], 2);
    assert_eq!(r["models"]["old"]["handoffs_out"], 2);
    assert_eq!(r["groups"]["team_a"]["handoffs_out"], 2);
}

#[test]
fn handoff_credits_named_original_writer_over_prior_writer() {
    let p = Fleet::new();
    let id = "named_handoff";
    let events = vec![
        (
            "dispatch",
            json!({"step":1,"role":"writer","workers":["a"],"units":1}),
        ),
        ("reply", json!({"step":1,"role":"writer","worker":"a"})),
        ("joined", json!({"step":1,"role":"writer","elapsed_ms":10})),
        ("check", json!({"step":1,"changed":false,"passed":false})),
        (
            "handoff",
            json!({"step":2,"original_writer":"x","writer":"b"}),
        ),
        (
            "dispatch",
            json!({"step":2,"role":"writer","workers":["b"],"units":4}),
        ),
        ("reply", json!({"step":2,"role":"writer","worker":"b"})),
        ("joined", json!({"step":2,"role":"writer","elapsed_ms":20})),
        (
            "check",
            json!({"step":2,"changed":true,"passed":true,"snapshot_sha256":"2".repeat(64)}),
        ),
    ];
    p.save(id, &record(id, &p.current, p.now, events));
    let r = p.analytics(&[]);
    assert_eq!(r["workers"]["a"]["handoffs_out"], 0);
    assert_eq!(r["workers"]["x"]["handoffs_out"], 1);
    assert_eq!(r["workers"]["b"]["handoffs_in"], 1);
}

#[test]
fn does_not_count_a_record_dropped_at_the_call_limit() {
    let p = Fleet::new();
    let old = "d".repeat(64);
    let workers: Vec<String> = (0..16).map(|i| format!("w{i}")).collect();
    let mut events = Vec::with_capacity(1250 * 18 + 3);
    for _ in 0..1250 {
        events.push((
            "dispatch",
            json!({"step":1,"role":"reader","workers":workers,"units":16}),
        ));
        for w in &workers {
            events.push(("quota_paused", json!({"step":1,"role":"reader","worker":w})));
        }
        events.push(("joined", json!({"step":1,"role":"reader"})));
    }
    events.push((
        "dispatch",
        json!({"step":1,"role":"writer","workers":["w0"],"units":1}),
    ));
    events.push((
        "quota_paused",
        json!({"step":1,"role":"writer","worker":"w0"}),
    ));
    events.push(("joined", json!({"step":1,"role":"writer"})));
    for i in 0..6 {
        let id = format!("r{i}");
        p.save(&id, &record(&id, &old, p.now, events.clone()));
    }
    let r = p.analytics(&[]);
    assert_eq!(r["coverage"]["unreadable"], 0);
    assert_eq!(r["coverage"]["truncated"], true);
    assert_eq!(r["workload"]["calls"], 80_004);
    assert_eq!(r["coverage"]["records"], 4);
    // Four fit, the fifth is opened and refused, and the sixth stays closed.
    assert_eq!(r["coverage"]["reads"], 5);
}

/// A change of one call, as an engine that knows prices writes it down.
fn paid(id: &str, at: u64, sent: Value, ended: (&str, Value), check: Option<bool>) -> Value {
    let on = |more: Value| {
        let mut detail = json!({"step":1,"role":"writer","worker":"a"});
        let more = more.as_object().unwrap().clone();
        detail.as_object_mut().unwrap().extend(more);
        detail
    };
    let dispatch = json!({"workers":["a"],"units":1,"groups":{"a":"plan"},
        "billing":{"a":"subscription"},"family":"fix"});
    let mut events = vec![
        ("dispatch", on(dispatch)),
        (ended.0, on(ended.1)),
        ("joined", json!({"step":1,"role":"writer","elapsed_ms":9})),
    ];
    let sent = sent.as_object().unwrap().clone();
    events[0].1.as_object_mut().unwrap().extend(sent);
    events.extend(check.map(|passed| {
        let sha = "2".repeat(64);
        (
            "check",
            json!({"step":1,"changed":true,"passed":passed,"snapshot_sha256":sha,"added":30,"removed":10}),
        )
    }));
    record(id, &"c".repeat(64), at, events)
}

const M: u64 = 1_000_000;

#[test]
fn the_work_of_each_account_model_and_kind_has_its_price() {
    let p = Fleet::new();
    // A model of the past, so its price stays. 1 + 4 * 0.1 + 2 * 1.25 + 0.2 * 5 dollars.
    let haiku = json!({"model":"claude-haiku-4-5","input":M,"cached":4*M,"written":2*M,"output":M/5,"thinking":M/10});
    let usual = json!({"used":[haiku],"tokens":9,"effort":"high"});
    p.save(
        "good",
        &paid("good", p.now, json!({}), ("reply", usual), Some(true)),
    );
    // The helper of a call is another model with an effort of its own, and a longer
    // cache costs more.
    let two = json!({"used":[
        {"model":"claude-haiku-4-5[1m]","input":M,"written":M,"written_long":M},
        {"model":"claude-opus-4-5","input":M},
    ],"effort":"high","model":"claude-haiku-4-5-20251001"});
    p.save(
        "bad",
        &paid("bad", p.now, json!({}), ("reply", two), Some(false)),
    );
    // Here only the call says which model it was.
    let key = json!({"billing":{"a":"api"},"groups":{"a":"key"},"family":"other"});
    let one = json!({"used":[{"cached":0,"output":M/50,"requests":1}],"model":"claude-haiku-4-5"});
    p.save(
        "key",
        &paid("key", p.now - DAY, key, ("worker_stopped", one), None),
    );
    let grant = json!({"billing":{"a":"credit"},"groups":{"a":"grant"},"family":"other"});
    let one = json!({"used":[{"model":"claude-haiku-4-5","input":M/2}]});
    p.save(
        "grant",
        &paid("grant", p.now, grant, ("proposal_rejected", one), None),
    );

    let spend = p.analytics(&["--all"])["spend"].take();
    assert_eq!(
        spend["summary"],
        "Cost: about $12.90 at API prices, included in your plans; about $0.50 from credits; \
         about $0.10 with API keys at API prices. For nothing: about $8.00 at API prices, included in your plans; \
         about $0.50 from credits; about $0.10 with API keys at API prices."
    );
    let plan = &spend["accounts"]["plan"];
    let expected = json!({"calls":2,"tokens":10*M+M/5,"input_tokens":3*M,"cached_tokens":4*M,
        "written_tokens":3*M,"output_tokens":M/5,"thinking_tokens":M/10,"from_cache_bps":4000,
        "included_micro_usd":12_900_000,"finished":1,"added_lines":30,"removed_lines":10,
        "per_finished_micro_usd":12_900_000,"lost_micro_usd":8_000_000,
        "per_finished_added_lines":30,"per_finished_removed_lines":10});
    assert_eq!(*plan, expected);
    assert_eq!(spend["jobs"]["fix"], *plan);
    let same = [
        &spend["total"],
        &spend["models"][0],
        &spend["outcomes"]["passed"],
        &spend["days"][1],
    ];
    assert!(same.iter().all(|row| row["from_cache_bps"].is_u64()));
    let key = json!({"calls":1,"tokens":M/50,"output_tokens":M/50,"cached_tokens":0,
        "paid_micro_usd":100_000,"lost_micro_usd":100_000});
    assert_eq!(spend["accounts"]["key"], key);
    let other = &spend["jobs"]["other"];
    assert_eq!(
        (&other["paid_micro_usd"], &other["credit_micro_usd"]),
        (&json!(100_000), &json!(500_000))
    );
    // Whoever pays, the price is the same, so these two can count all of it.
    let total = &spend["total"];
    assert_eq!(
        (&total["per_finished_micro_usd"], &total["lost_micro_usd"]),
        (&json!(13_500_000), &json!(8_600_000))
    );
    let models = spend["models"].as_array().unwrap();
    let models: Vec<_> = models
        .iter()
        .map(|m| {
            (
                m["name"].as_str().unwrap(),
                &m["model"],
                &m["effort"],
                m["calls"].as_u64(),
                m["included_micro_usd"].as_u64(),
            )
        })
        .collect();
    let (haiku, opus, high) = (
        json!("claude-haiku-4-5"),
        json!("claude-opus-4-5"),
        json!("high"),
    );
    assert_eq!(
        models,
        [
            ("Haiku 4.5 high", &haiku, &high, Some(2), Some(7_900_000)),
            ("Opus 4.5", &opus, &Value::Null, Some(1), Some(5_000_000)),
            ("Haiku 4.5", &haiku, &Value::Null, Some(2), None),
        ]
    );
    assert_eq!(spend["models"][0]["mark"], "claude");
    for (outcome, micros) in [("passed", 4_900_000), ("failed_check", 8_000_000)] {
        assert_eq!(spend["outcomes"][outcome]["included_micro_usd"], micros);
    }
    assert_eq!(spend["outcomes"]["no_answer"]["paid_micro_usd"], 100_000);
    assert_eq!(spend["outcomes"]["bad_answer"]["credit_micro_usd"], 500_000);
    // The change that failed counts for the one that did not.
    let each = &spend["per_finished_change"];
    let expected = json!({"finished":1,"tokens":10*M+M/5,"input_tokens":3*M,"cached_tokens":4*M,
        "written_tokens":3*M,"output_tokens":M/5,"thinking_tokens":M/10,
        "included_micro_usd":12_900_000,"lost_micro_usd":8_000_000,"added_lines":30,"removed_lines":10});
    assert_eq!(*each, json!({"fix":expected}));
    let days = spend["days"].as_array().unwrap();
    assert_eq!(
        (days.len(), &days[0]["day_start"]),
        (2, &json!(p.now / DAY * DAY - DAY))
    );
    assert_eq!(
        (&days[0]["calls"], &days[1]["calls"]),
        (&json!(1), &json!(3))
    );
    assert_eq!(spend["total"]["calls"], 4);
    assert_eq!(spend["unpriced"], json!({}));
    assert!(p.analytics(&[])["spend"]["days"].is_null());
}

#[test]
fn a_model_named_as_people_read_it_has_its_price_too() {
    let p = Fleet::new();
    for (id, model) in [
        ("words", "Grok 4.7 Fast"),
        ("id", "grok-4.7-fast"),
        // Somebody's own words are no model, even if they begin like one.
        ("text", "PRIVATE words 4.7"),
        ("vague", "Grok PRIVATE"),
    ] {
        let told =
            json!({"model":model,"effort":"high","fast":true,"used":[{"input":M,"output":M}]});
        p.save(id, &paid(id, p.now, json!({}), ("reply", told), Some(true)));
    }
    let spend = p.analytics(&[])["spend"].take();
    let models = spend["models"].as_array().unwrap();
    assert_eq!(models.len(), 1, "{models:?}");
    let row = ["model", "name", "calls", "included_micro_usd"].map(|key| &models[0][key]);
    let expected = json!(["grok-4.7-fast", "Grok 4.7 high, fast", 2, 32_000_000]);
    assert_eq!(json!(row), expected);
    let why = &spend["unpriced"]["The tool did not say which model."];
    assert_eq!(why["unpriced_calls"], 2);
}

#[test]
fn what_a_waiting_job_took_is_in_the_cost_of_those_that_passed() {
    let p = Fleet::new();
    let told = json!({"used":[{"model":"claude-haiku-4-5","input":M}]});
    let good = paid(
        "good",
        p.now,
        json!({}),
        ("reply", told.clone()),
        Some(true),
    );
    p.save("good", &good);
    let mut held = paid("held", p.now, json!({}), ("worker_stopped", told), None);
    held["status"] = json!("held");
    p.save("held", &held);
    let total = p.analytics(&[])["spend"]["total"].take();
    for (name, n) in [
        ("calls", 2),
        ("finished", 1),
        ("included_micro_usd", 2 * M),
        ("lost_micro_usd", M),
        ("per_finished_micro_usd", 2 * M),
    ] {
        assert_eq!(total[name], n, "{name}");
    }
}

#[test]
fn a_call_that_nobody_ended_is_one_without_a_price_once_its_job_is_over() {
    let p = Fleet::new();
    let sent = paid("one", p.now, json!({}), ("reply", json!({})), None);
    let mut open = sent.clone();
    open["events"].as_array_mut().unwrap().truncate(3);
    let total = |status: &str| {
        let mut run = open.clone();
        run["status"] = json!(status);
        p.save("one", &run);
        p.analytics(&[])["spend"].take()
    };
    // While it works nobody knows yet, and an older Spool gave it up without a word.
    assert!(total("running")["total"]["unpriced_calls"].is_null());
    let spend = total("abandoned");
    assert_eq!(spend["total"]["unpriced_calls"], 1, "{spend}");
    assert_eq!(spend["outcomes"]["no_answer"]["calls"], 1, "{spend}");
    assert_eq!(spend["summary"], "Without a price: 1 of 1 calls.");
}

#[test]
fn a_change_costs_its_tries_from_before_the_report_too() {
    let p = Fleet::new();
    let told = json!({"used":[{"model":"claude-haiku-4-5","input":M}]});
    let good = paid("late", p.now, json!({}), ("reply", told), Some(true));
    let mut late = good.clone();
    let events = late["events"].as_array_mut().unwrap();
    // The same call once more, but two days ago, and its change did not pass.
    let mut first = events[2..].to_vec();
    first[3]["detail"]["passed"] = json!(false);
    first.append(&mut events.split_off(2));
    events.append(&mut first);
    for (seq, event) in events.iter_mut().enumerate() {
        event["seq"] = json!(seq);
        event["at"] = json!(p.now - if seq < 6 { 2 * DAY } else { 0 });
    }
    late["units"] = json!(2);
    p.save("late", &late);
    let spend = |days: &str| p.analytics(&["--days", days])["spend"].take();
    let (today, week) = (spend("1"), spend("7"));
    // What today took is what today took.
    assert_eq!(today["total"]["included_micro_usd"], M);
    assert_eq!(week["total"]["included_micro_usd"], 2 * M);
    // And the change took both calls, whatever days somebody asks for.
    let each = &today["per_finished_change"]["fix"];
    assert_eq!(each["included_micro_usd"], 2 * M, "{today}");
    assert_eq!(*each, week["per_finished_change"]["fix"]);
}

#[test]
fn a_question_to_the_person_is_not_for_nothing() {
    let p = Fleet::new();
    let told = json!({"used":[{"model":"claude-haiku-4-5","input":M}]});
    let mut asked = paid("asks", p.now, json!({}), ("asked", told), None);
    asked["status"] = json!("paused");
    p.save("asks", &asked);
    let spend = p.analytics(&[])["spend"].take();
    assert_eq!(
        spend["outcomes"]["asked"]["included_micro_usd"], M,
        "{spend}"
    );
    assert!(spend["total"]["lost_micro_usd"].is_null(), "{spend}");
    let summary = spend["summary"].as_str().unwrap();
    assert!(!summary.contains("For nothing"), "{summary}");
}

#[test]
fn a_call_that_nobody_took_costs_nothing_and_hides_no_job() {
    let p = Fleet::new();
    let told = json!({"used":[{"model":"claude-haiku-4-5","input":M}]});
    let out = json!({"stage":"signed_out"});
    let refused = [
        ("limit", "quota_paused", json!({})),
        ("declined", "dispatch_declined", json!({})),
        ("signed-out", "worker_stopped", out),
        // Its limit came in the middle of its work.
        ("late", "quota_paused", told.clone()),
    ];
    for (id, how, ended) in refused {
        let mut run = paid(id, p.now, json!({}), ("reply", told.clone()), Some(true));
        let events = run["events"].as_array_mut().unwrap();
        // The same call once before, and that time it went like this.
        let mut first = events[2..5].to_vec();
        first[1]["event"] = json!(how);
        let detail = first[1]["detail"].as_object_mut().unwrap();
        detail.remove("used");
        detail.extend(ended.as_object().unwrap().clone());
        events.splice(2..2, first);
        for (seq, event) in events.iter_mut().enumerate() {
            event["seq"] = json!(seq);
        }
        run["units"] = json!(2);
        p.save(id, &run);
    }
    let spend = p.analytics(&[])["spend"].take();
    assert_eq!(spend["unpriced"], json!({}));
    assert_eq!(spend["total"]["calls"], 8);
    assert!(spend["total"]["unpriced_calls"].is_null(), "{spend}");
    let summary = spend["summary"].as_str().unwrap();
    assert!(!summary.contains("Without a price"), "{summary}");
    // All of them passed, and the four calls that did it and the late one have a price.
    let each = &spend["per_finished_change"]["fix"];
    assert_eq!(each["finished"], 4, "{spend}");
    assert_eq!(each["included_micro_usd"], 5 * M / 4);
}

#[test]
fn a_call_without_a_price_says_why_and_is_in_no_average() {
    let p = Fleet::new();
    let own = json!({"model":"claude-haiku-4-5","input":M});
    let local = json!({"billing":{"a":"local"},"family":"home"});
    for (id, sent, ended, why) in [
        (
            "total",
            json!({}),
            json!({"tokens":7,"model":"claude-haiku-4-5","fast":true}),
            "The tool told only a total.",
        ),
        (
            "nothing",
            json!({}),
            json!({"model":"vendor/model"}),
            "The tool told nothing.",
        ),
        (
            "nameless",
            json!({}),
            json!({"used":[{"input":5}]}),
            "The tool did not say which model.",
        ),
        (
            "helper",
            json!({}),
            json!({"used":[own,{"model":"new-1","input":3},{"model":"new-1","input":1,"fast":true}],
                "model":"claude-haiku-4-5","effort":"PRIVATE effort"}),
            "No price for new-1.",
        ),
        (
            "old",
            json!({"billing":{}}),
            json!({"used":[own],"effort":"PRIVATE effort"}),
            "The record does not say who paid.",
        ),
        ("home", local.clone(), json!({"tokens":7}), ""),
    ] {
        p.save(id, &paid(id, p.now, sent, ("reply", ended), Some(true)));
        let spend = p.analytics(&[])["spend"].take();
        assert_eq!(
            spend["unpriced"].get(why).is_some(),
            !why.is_empty(),
            "{id}"
        );
    }
    // Nobody knows yet what a change costs that still works, and an older record
    // does not say how many lines it has.
    let failed = ("reply", json!({"tokens":50}));
    let mut works = paid("works", p.now, local.clone(), failed, Some(false));
    let mut again = works["events"][2].clone();
    (again["seq"], again["detail"]["step"], works["units"]) = (json!(6), json!(2), json!(2));
    works["events"].as_array_mut().unwrap().push(again);
    p.save("works", &works);
    let mut older = paid(
        "older",
        p.now,
        local.clone(),
        ("reply", json!({})),
        Some(true),
    );
    let check = older["events"][5]["detail"].as_object_mut().unwrap();
    check.retain(|name, _| !["added", "removed"].contains(&name.as_str()));
    p.save("older", &older);
    let bad = ("edit_rejected", json!({}));
    p.save("bad", &paid("bad", p.now, local, bad, None));
    let odd = json!({"tokens":1,"model":"PRIVATE model","effort":"PRIVATE effort"});
    p.save("odd", &paid("odd", p.now, json!({}), ("reply", odd), None));

    let spend = p.analytics(&[])["spend"].take();
    let total = json!({"calls":10,"unpriced_calls":6,"finished":7,"added_lines":180,"removed_lines":60,
        "tokens":2*M+74,"input_tokens":2*M+9,"included_micro_usd":M,
        // Of seven, four have no price, and two ran at home for nothing.
        "per_finished_micro_usd":M/3,
        // And one is older than the counting of lines.
        "per_finished_added_lines":30,"per_finished_removed_lines":10});
    assert_eq!(spend["total"], total);
    assert_eq!(
        spend["summary"],
        "Cost: about $1.00 at API prices, included in your plans. Without a price: 6 of 10 calls."
    );
    let expected = json!({"The tool told only a total.":{"unpriced_calls":2,"tokens":8},
        "The tool told nothing.":{"unpriced_calls":1},
        "The tool did not say which model.":{"unpriced_calls":1,"tokens":5,"input_tokens":5},
        "No price for new-1.":{"unpriced_calls":1,"tokens":3,"input_tokens":3},
        "No price for new-1 in fast mode.":{"unpriced_calls":1,"tokens":1,"input_tokens":1},
        "The record does not say who paid.":{"unpriced_calls":1,"tokens":M,"input_tokens":M}});
    assert_eq!(spend["unpriced"], expected);
    let models = spend["models"].as_array().unwrap();
    let models: Vec<_> = models
        .iter()
        .map(|m| {
            (
                m["model"].as_str().unwrap(),
                m["fast"] == true,
                &m["tokens"],
                &m["unpriced_calls"],
                m["finished"].as_u64(),
            )
        })
        .collect();
    let one = &json!(1);
    assert_eq!(
        models,
        [
            ("claude-haiku-4-5", false, &json!(2 * M), one, Some(2)),
            ("claude-haiku-4-5", true, &json!(7), one, Some(1)),
            // They only helped, so the job is not theirs.
            ("new-1", false, &json!(3), one, None),
            ("new-1", true, one, one, None),
            ("vendor/model", false, &Value::Null, one, Some(1)),
        ]
    );
    for outcome in ["answered", "bad_answer", "failed_check"] {
        assert_eq!(spend["outcomes"][outcome]["calls"], 1, "{outcome}");
    }
    assert!(!spend.to_string().contains("PRIVATE"));
    // A computer of your own takes no money, so this change is known to cost none.
    let home = json!({"finished":1,"tokens":7,"added_lines":30,"removed_lines":10});
    assert_eq!(spend["per_finished_change"], json!({"home":home}));
}

#[test]
fn a_landed_change_costs_its_reviews_and_what_did_not_land_too() {
    let p = Fleet::new();
    let mut log = vec![];
    for (n, state, cost, reviews) in [
        (1, "landed", 4, &[1][..]),
        (2, "landed", 2, &[]),
        // One review of this gave no verdict, so there was another.
        (3, "refused", 3, &[2, 1]),
        (4, "broke", 1, &[]),
        // These may still land.
        (5, "writing", 9, &[]),
        (6, "judging", 9, &[9]),
        (7, "landing", 9, &[9]),
        // The review of this one told nothing, and nobody knows of the last one.
        (8, "landed", 9, &[0]),
        (9, "landed", 0, &[]),
    ] {
        let job = format!("improve-{n}");
        let save = |job: &str, kind: &str, n: u64| {
            let used = json!({"used":[{"model":"claude-haiku-4-5","input":n * M}]});
            let ended = ("reply", if n > 0 { used } else { json!({}) });
            let id = format!("q-{job}");
            p.save(
                &id,
                &paid(&id, p.now, json!({"family":kind}), ended, Some(true)),
            );
        };
        if n < 9 {
            save(&job, "improve", cost);
        }
        let mut change = json!({"job":job,"state":state,"why":"PRIVATE",
            "area":"a","angle":"b","at":1});
        for (name, cost) in ["judge", "first_judge"].iter().zip(reviews) {
            let job = format!("{name}-{n}");
            save(&job, "review", *cost);
            change[name] = json!(job);
        }
        log.push(change);
    }
    // The review of the first was about this one too, and cost once.
    log[1]["judge"] = json!("judge-1");
    assert!(p.analytics(&[])["spend"]["per_landed_change"].is_null());
    let dir = p.root.path().join(".spool/improve/main");
    fs::create_dir_all(&dir).unwrap();
    let write = |log: &[Value]| {
        let progress = json!({"serial":9,"granted":0,"areas":{},"log":log});
        fs::write(dir.join("progress.json"), progress.to_string()).unwrap();
        p.analytics(&[])["spend"]["per_landed_change"].take()
    };
    assert!(write(&log[2..4]).is_null());
    // Two landed for 14 dollars, with 30 lines more and 10 lines less each.
    let landed = json!({"landed":2,"tokens":7*M,"input_tokens":7*M,
        "included_micro_usd":7*M,"added_lines":30,"removed_lines":10});
    assert_eq!(write(&log), landed);
}

#[test]
fn pool_changed_keeps_earlier_dispatches_on_their_previous_pool() {
    let p = Fleet::new();
    let old = "b".repeat(64);
    let id = "resumed_pool";
    let mut rec = record(
        id,
        &p.current,
        p.now,
        vec![
            (
                "dispatch",
                json!({"step":1,"role":"writer","workers":["a"],"units":7,
                    "groups":{"a":"pre_move"},"worker_units":{"a":7}}),
            ),
            (
                "quota_paused",
                json!({"step":1,"role":"writer","worker":"a"}),
            ),
            ("joined", json!({"step":1,"role":"writer","elapsed_ms":10})),
            ("pool_changed", json!({"pool_sha256":p.current})),
            (
                "dispatch",
                json!({"step":2,"role":"writer","workers":["a"],"units":1}),
            ),
            (
                "reply",
                json!({"step":2,"role":"writer","worker":"a","tokens":4,"model":"vendor/a:1"}),
            ),
            ("joined", json!({"step":2,"role":"writer","elapsed_ms":20})),
            (
                "check",
                json!({"step":2,"changed":true,"passed":true,"snapshot_sha256":"2".repeat(64)}),
            ),
        ],
    );
    rec["events"][0]["detail"]["pool_sha256"] = json!(old);
    p.save(id, &rec);
    let r = p.analytics(&[]);
    assert_eq!(r["coverage"]["unreadable"], 0);
    assert_eq!(r["workload"]["calls"], 2);
    assert_eq!(r["workload"]["verified"], 1);
    assert_eq!(r["workload"]["units"], 8);
    assert_eq!(r["groups"]["pre_move"]["units"], 7);
    assert_eq!(r["groups"]["local"]["units"], 1);
}

#[test]
fn rejects_malformed_pool_digests_in_plan_and_pool_changed_events() {
    let p = Fleet::new();
    let mut bad_plan = record(
        "bad_plan",
        &p.current,
        p.now,
        vec![
            ("pool_changed", json!({"pool_sha256":p.current})),
            (
                "dispatch",
                json!({"step":1,"role":"writer","workers":["a"],"units":1}),
            ),
            ("reply", json!({"step":1,"role":"writer","worker":"a"})),
            ("joined", json!({"step":1,"role":"writer"})),
        ],
    );
    bad_plan["events"][0]["detail"]["pool_sha256"] = json!("not-a-digest");
    p.save("bad_plan", &bad_plan);

    let bad_change = record(
        "bad_change",
        &p.current,
        p.now,
        vec![
            ("pool_changed", json!({"pool_sha256":"not-a-digest"})),
            ("pool_changed", json!({"pool_sha256":p.current})),
            (
                "dispatch",
                json!({"step":1,"role":"writer","workers":["a"],"units":1}),
            ),
            ("reply", json!({"step":1,"role":"writer","worker":"a"})),
            ("joined", json!({"step":1,"role":"writer"})),
        ],
    );
    p.save("bad_change", &bad_change);

    let r = p.analytics(&[]);
    assert_eq!(r["coverage"]["unreadable"], 2);
    assert_eq!(r["coverage"]["records"], 0);
    assert_eq!(r["workload"]["calls"], 0);
}

#[test]
fn pool_changed_splits_previous_and_current_pool_totals() {
    let p = Fleet::new();
    let old = "b".repeat(64);
    let id = "split_pool";
    let mut rec = record(
        id,
        &p.current,
        p.now,
        vec![
            (
                "dispatch",
                json!({"step":1,"role":"writer","workers":["a"],"units":7,
                    "groups":{"a":"pre_move"},"worker_units":{"a":7}}),
            ),
            (
                "quota_paused",
                json!({"step":1,"role":"writer","worker":"a"}),
            ),
            ("joined", json!({"step":1,"role":"writer","elapsed_ms":10})),
            ("pool_changed", json!({"pool_sha256":p.current})),
            (
                "dispatch",
                json!({"step":2,"role":"writer","workers":["a"],"units":1}),
            ),
            (
                "reply",
                json!({"step":2,"role":"writer","worker":"a","tokens":4,"model":"vendor/a:1"}),
            ),
            ("joined", json!({"step":2,"role":"writer","elapsed_ms":20})),
            (
                "check",
                json!({"step":2,"changed":true,"passed":true,"snapshot_sha256":"2".repeat(64)}),
            ),
        ],
    );
    rec["events"][0]["detail"]["pool_sha256"] = json!(old);
    p.save(id, &rec);
    let r = p.analytics(&[]);
    assert_eq!(r["previous"]["calls"], 1);
    assert_eq!(r["previous"]["units"], 7);
    assert_eq!(r["previous"]["previous_calls"], 1);
    assert_eq!(r["current"]["calls"], 1);
    assert_eq!(r["current"]["units"], 1);
    assert_eq!(r["current"]["previous_calls"], 0);
    assert_eq!(r["groups"]["pre_move"]["previous_calls"], 1);
    assert_eq!(r["groups"]["local"]["previous_calls"], 0);
}

#[test]
fn pool_changed_away_from_current_keeps_earlier_dispatches_current() {
    let p = Fleet::new();
    let old = "b".repeat(64);
    let id = "left_current_pool";
    let mut rec = record(
        id,
        &old,
        p.now,
        vec![
            (
                "dispatch",
                json!({"step":1,"role":"writer","workers":["a"],"units":1}),
            ),
            (
                "quota_paused",
                json!({"step":1,"role":"writer","worker":"a"}),
            ),
            ("joined", json!({"step":1,"role":"writer","elapsed_ms":10})),
            ("pool_changed", json!({"pool_sha256":old})),
            (
                "dispatch",
                json!({"step":2,"role":"writer","workers":["a"],"units":7,
                    "groups":{"a":"after_move"},"worker_units":{"a":7}}),
            ),
            (
                "reply",
                json!({"step":2,"role":"writer","worker":"a","tokens":4,"model":"vendor/a:1"}),
            ),
            ("joined", json!({"step":2,"role":"writer","elapsed_ms":20})),
            (
                "check",
                json!({"step":2,"changed":true,"passed":true,"snapshot_sha256":"2".repeat(64)}),
            ),
        ],
    );
    rec["events"][0]["detail"]["pool_sha256"] = json!(p.current);
    p.save(id, &rec);
    let r = p.analytics(&[]);
    assert_eq!(r["coverage"]["unreadable"], 0);
    assert_eq!(r["current"]["calls"], 1);
    assert_eq!(r["current"]["units"], 1);
    assert_eq!(r["current"]["previous_calls"], 0);
    assert_eq!(r["previous"]["calls"], 1);
    assert_eq!(r["previous"]["units"], 7);
    assert_eq!(r["previous"]["previous_calls"], 1);
    assert_eq!(r["groups"]["local"]["previous_calls"], 0);
    assert_eq!(r["groups"]["after_move"]["previous_calls"], 1);
}

#[test]
fn truncated_report_says_what_happened_and_how_to_narrow_it() {
    let p = Fleet::new();
    let old = "d".repeat(64);
    let mut events = Vec::new();
    for i in 0..1025 {
        let id = format!("w{i}");
        events.push((
            "dispatch",
            json!({"step":1,"role":"writer","workers":[id],"units":1}),
        ));
        events.push((
            "quota_paused",
            json!({"step":1,"role":"writer","worker":id}),
        ));
        events.push(("joined", json!({"step":1,"role":"writer"})));
    }
    p.save("many", &record("many", &old, p.now, events));
    let r = p.analytics(&[]);
    assert_eq!(r["coverage"]["truncated"], true);
    let says = r["says"].as_str().unwrap_or("");
    assert!(
        says.contains("truncated") && says.contains("--days"),
        "{says}"
    );
}

#[test]
fn rejects_current_pool_handoff_from_unknown_original_writer() {
    let p = Fleet::new();
    let id = "ghost_handoff";
    let events = vec![
        (
            "handoff",
            json!({"step":1,"original_writer":"ghost","writer":"a"}),
        ),
        (
            "dispatch",
            json!({"step":1,"role":"writer","workers":["a"],"units":1}),
        ),
        ("reply", json!({"step":1,"role":"writer","worker":"a"})),
        ("joined", json!({"step":1,"role":"writer","elapsed_ms":10})),
    ];
    p.save(id, &record(id, &p.current, p.now, events));
    let r = p.analytics(&[]);
    assert_eq!(r["coverage"]["unreadable"], 1);
    assert_eq!(r["coverage"]["records"], 0);
    assert!(r["workers"].get("ghost").is_none());
}

#[test]
fn stops_reading_once_the_call_cap_is_full() {
    let p = Fleet::new();
    let old = "d".repeat(64);
    let midnight = p.now / DAY * DAY;
    let workers: Vec<String> = (0..16).map(|i| format!("w{i}")).collect();
    let mut events = Vec::with_capacity(1250 * 18);
    for _ in 0..1250 {
        events.push((
            "dispatch",
            json!({"step":1,"role":"reader","workers":workers,"units":16}),
        ));
        for w in &workers {
            events.push(("quota_paused", json!({"step":1,"role":"reader","worker":w})));
        }
        events.push(("joined", json!({"step":1,"role":"reader"})));
    }
    let stamp = |path: PathBuf, at: u64| {
        let file = fs::File::options()
            .write(true)
            .open(path.join("record.json"))
            .unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_secs(at))
            .unwrap();
    };
    for i in 0..5 {
        let id = format!("full_{i}");
        let path = p.save(&id, &record(&id, &old, p.now, events.clone()));
        stamp(path, p.now);
    }
    for i in 0..50 {
        let id = format!("older_{i}");
        let path = p.save(&id, &one(&id, &p.current, midnight - 1));
        stamp(path, p.now - 60);
    }
    let r = p.analytics(&["--days", "1"]);
    assert_eq!(r["coverage"]["unreadable"], 0);
    assert_eq!(r["coverage"]["truncated"], true);
    assert_eq!(r["workload"]["calls"], 100_000);
    assert_eq!(r["coverage"]["records"], 5);
    assert_eq!(r["coverage"]["reads"], 5);
}

#[test]
fn unreadable_receipts_are_reported_in_says() {
    let p = Fleet::new();
    let first = p.save("bad_one", &json!({}));
    fs::write(first.join("record.json"), b"{PRIVATE").unwrap();
    let r = p.analytics(&[]);
    assert_eq!(r["coverage"]["unreadable"], 1);
    let says = r["says"].as_str().unwrap_or("");
    assert!(says.contains("1 unreadable receipt was skipped."), "{says}");
    assert!(
        says.contains("Repair each one or move it out of the runs directory, then retry."),
        "{says}"
    );
    let second = p.save("bad_two", &json!({}));
    fs::write(second.join("record.json"), b"{PRIVATE").unwrap();
    let r = p.analytics(&[]);
    assert_eq!(r["coverage"]["unreadable"], 2);
    let says = r["says"].as_str().unwrap_or("");
    assert!(
        says.contains("2 unreadable receipts were skipped."),
        "{says}"
    );
}

#[test]
fn does_not_look_up_leader_for_a_record_dropped_at_the_call_limit() {
    let p = Fleet::new();
    let old = "d".repeat(64);
    let workers: Vec<String> = (0..16).map(|i| format!("w{i}")).collect();
    let mut events = Vec::with_capacity(1250 * 18 + 3);
    for _ in 0..1250 {
        events.push((
            "dispatch",
            json!({"step":1,"role":"reader","workers":workers,"units":16}),
        ));
        for w in &workers {
            events.push(("quota_paused", json!({"step":1,"role":"reader","worker":w})));
        }
        events.push(("joined", json!({"step":1,"role":"reader"})));
    }
    events.push((
        "dispatch",
        json!({"step":1,"role":"writer","workers":["w0"],"units":1}),
    ));
    events.push((
        "quota_paused",
        json!({"step":1,"role":"writer","worker":"w0"}),
    ));
    events.push(("joined", json!({"step":1,"role":"writer"})));
    let stamp = |path: &PathBuf, at: u64| {
        let file = fs::File::options()
            .write(true)
            .open(path.join("record.json"))
            .unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_secs(at))
            .unwrap();
    };
    for i in 0..7 {
        let id = format!("r{i}");
        let path = p.save(&id, &record(&id, &old, p.now, events.clone()));
        stamp(&path, p.now - i);
        if i >= 4 {
            fs::create_dir(path.join("lead.json")).unwrap();
        }
    }
    let r = p.analytics(&[]);
    assert_eq!(r["coverage"]["unreadable"], 0);
    assert_eq!(r["coverage"]["truncated"], true);
    assert_eq!(r["workload"]["calls"], 80_004);
    assert_eq!(r["coverage"]["records"], 4);
    assert_eq!(r["coverage"]["reads"], 5);
}

#[test]
fn truncated_one_day_report_does_not_tell_you_to_narrow_days() {
    let p = Fleet::new();
    let old = "d".repeat(64);
    let mut events = Vec::new();
    for i in 0..1025 {
        let id = format!("w{i}");
        events.push((
            "dispatch",
            json!({"step":1,"role":"writer","workers":[id],"units":1}),
        ));
        events.push((
            "quota_paused",
            json!({"step":1,"role":"writer","worker":id}),
        ));
        events.push(("joined", json!({"step":1,"role":"writer"})));
    }
    p.save("many", &record("many", &old, p.now, events));
    let r = p.analytics(&["--days", "1"]);
    assert_eq!(r["coverage"]["truncated"], true);
    let says = r["says"].as_str().unwrap_or("");
    assert!(
        says.contains("even at --days 1") && !says.contains("narrow --days"),
        "{says}"
    );
}

#[test]
fn skips_opening_empty_or_aliased_receipts_before_reading() {
    let p = Fleet::new();
    for i in 0..20 {
        let path = p.save(&format!("empty_{i}"), &json!({}));
        fs::write(path.join("record.json"), b"").unwrap();
    }
    #[cfg(unix)]
    {
        let aliased = p.save("aliased", &one("aliased", &p.current, p.now));
        fs::hard_link(aliased.join("record.json"), aliased.join("other.json")).unwrap();
    }
    p.save("good", &one("good", &p.current, p.now));
    let r = p.analytics(&[]);
    let expected_unreadable = if cfg!(unix) { 21 } else { 20 };
    assert_eq!(r["coverage"]["unreadable"], expected_unreadable);
    assert_eq!(r["coverage"]["records"], 1);
    assert_eq!(r["coverage"]["reads"], 1);
    assert_eq!(r["workload"]["calls"], 1);
}

#[test]
fn an_empty_receipt_beyond_the_record_limit_is_not_counted() {
    let p = Fleet::new();
    let stamp = |path: PathBuf, at: u64| {
        let file = fs::File::options()
            .write(true)
            .open(path.join("record.json"))
            .unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_secs(at))
            .unwrap();
    };
    let first = p.now - 20_000;
    for i in 0..10_000 {
        let id = format!("limited_{i}");
        let path = p.save(&id, &record(&id, &p.current, p.now, vec![]));
        stamp(path, first + i);
    }
    let empty = p.save("empty", &json!({}));
    fs::write(empty.join("record.json"), b"").unwrap();
    stamp(empty, first - 1);
    let r = p.analytics(&[]);
    assert_eq!(r["coverage"]["unreadable"], 0);
    assert_eq!(r["coverage"]["records"], 10_000);
    assert_eq!(r["coverage"]["reads"], 10_000);
    assert_eq!(r["coverage"]["truncated"], true);
}

#[test]
fn skips_opening_truncated_receipts_shorter_than_a_valid_plan() {
    let p = Fleet::new();
    let minimal = format!(
        "{{\"id\":\"m\",\"pool_sha256\":\"{}\",\"status\":\"failed\",\"units\":0,\"events\":[{{\"seq\":0,\"run\":\"m\",\"at\":1,\"event\":\"plan\",\"detail\":{{\"pool_sha256\":\"{}\"}}}}]}}",
        p.current, p.current
    );
    assert_eq!(minimal.len(), 264);
    let path = p.save("m", &json!({}));
    fs::write(path.join("record.json"), &minimal).unwrap();
    for i in 0..20 {
        let path = p.save(&format!("short_{i}"), &json!({}));
        let body = if i % 2 == 0 { "{}" } else { &minimal[..260] };
        fs::write(path.join("record.json"), body).unwrap();
    }
    p.save("good", &one("good", &p.current, p.now));
    let r = p.analytics(&[]);
    assert_eq!(r["coverage"]["unreadable"], 20);
    assert_eq!(r["coverage"]["records"], 2);
    assert_eq!(r["coverage"]["reads"], 2);
    assert_eq!(r["workload"]["calls"], 1);
}

#[test]
fn an_oversized_receipt_does_not_hide_the_oldest_valid_receipt() {
    let p = Fleet::new();
    let stamp = |path: PathBuf, at: u64| {
        let file = fs::File::options()
            .write(true)
            .open(path.join("record.json"))
            .unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_secs(at))
            .unwrap();
    };
    let first = p.now - 20_000;
    for i in 0..10_000 {
        let id = format!("limited_{i}");
        let path = p.save(&id, &record(&id, &p.current, p.now, vec![]));
        stamp(path, first + i);
    }
    let oversized = p.save("oversized", &json!({}));
    fs::File::create(oversized.join("record.json"))
        .unwrap()
        .set_len(8 * 1024 * 1024 + 1)
        .unwrap();
    stamp(oversized, first + 10_000);
    let r = p.analytics(&[]);
    assert_eq!(r["coverage"]["unreadable"], 1);
    assert_eq!(r["coverage"]["records"], 10_000);
    assert_eq!(r["coverage"]["reads"], 10_000);
}

fn enrollment_status(state: &str, reason: &str) -> Value {
    json!({
        "version": 1, "status": state, "reason": reason,
        "collection_enabled": false, "export_enabled": false
    })
}

#[test]
fn enrollment_check_is_explicit_and_creates_nothing() {
    let fleet = Fleet::new();
    let checked = fleet.analytics(&["--check-run-enrollment"]);
    #[cfg(target_os = "linux")]
    assert_eq!(
        checked,
        enrollment_status("not_configured", "missing_draft")
    );
    #[cfg(not(target_os = "linux"))]
    assert_eq!(
        checked,
        enrollment_status("unavailable", "unsupported_local_permissions")
    );
    assert!(!fleet.root.path().join(".spool").exists());
    for other in ["--days", "--all"] {
        let args = if other == "--days" {
            vec!["analytics", "--check-run-enrollment", "--days", "2"]
        } else {
            vec!["analytics", "--check-run-enrollment", "--all"]
        };
        let out = fleet.cli(&args);
        assert!(!out.status.success());
        assert!(!fleet.root.path().join(".spool").exists());
    }
    let ordinary = fleet.analytics(&[]);
    assert_eq!(ordinary["days"], 7);
    assert!(ordinary.get("collection_enabled").is_none());
    assert!(!fleet.root.path().join(".spool").exists());
}

#[cfg(target_os = "linux")]
fn proposed_enrollment(fleet: &Fleet) -> Value {
    json!({
        "version":1,"state":"review_only","scope":"ashlr_public_build",
        "repository":"ashlrai/spool","consent_epoch":"ashlr-public-build-v1",
        "factory_id":"a".repeat(32),"pool_sha256":fleet.current,
        "not_before_utc":fleet.now + DAY,
        "routes":[{
            "resource":"a","route":"engine_local","provider":"codex",
            "adapter_sha256":"b".repeat(64),"executable_sha256":"c".repeat(64),
            "proof_protocol":1
        }]
    })
}

#[cfg(target_os = "linux")]
fn enrollment_draft(fleet: &Fleet) -> PathBuf {
    use std::os::unix::fs::DirBuilderExt;
    let state = fleet.root.path().join(".spool");
    fs::DirBuilder::new().mode(0o700).create(&state).unwrap();
    state.join("run-enrollment.draft.json")
}

#[cfg(target_os = "linux")]
fn write_private_draft(path: &std::path::Path, bytes: &[u8]) {
    use std::os::unix::fs::PermissionsExt;
    fs::write(path, bytes).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn enrollment_draft_is_review_only_and_does_not_read_runs() {
    let fleet = Fleet::new();
    let path = enrollment_draft(&fleet);
    let state = path.parent().unwrap();
    assert_eq!(
        fleet.analytics(&["--check-run-enrollment"]),
        enrollment_status("not_configured", "missing_draft")
    );
    let raw = proposed_enrollment(&fleet).to_string().into_bytes();
    write_private_draft(&path, &raw);
    // An ordinary analytics scan would reject this not-a-directory. The draft
    // check must never read it or any of the private history.
    fs::write(state.join("runs"), b"PRIVATE_history_sentinel").unwrap();
    assert_eq!(
        fleet.analytics(&["--check-run-enrollment"]),
        enrollment_status("draft_valid_no_collection", "review_only")
    );
    assert_eq!(fs::read(&path).unwrap(), raw);
    assert_eq!(
        fs::read(state.join("runs")).unwrap(),
        b"PRIVATE_history_sentinel"
    );
    assert_eq!(fs::read_dir(state).unwrap().count(), 2);
    fs::remove_file(state.join("runs")).unwrap();
    let ordinary = fleet.analytics(&[]);
    assert_eq!(ordinary["days"], 7);
    assert!(ordinary.get("collection_enabled").is_none());
    assert_eq!(fs::read(&path).unwrap(), raw);
    assert_eq!(fs::read_dir(state).unwrap().count(), 1);
}

#[cfg(target_os = "linux")]
#[test]
fn invalid_enrollment_drafts_never_expose_data_or_enable_collection() {
    let fleet = Fleet::new();
    let path = enrollment_draft(&fleet);
    let valid = proposed_enrollment(&fleet);
    let mut invalid = Vec::new();
    for (key, value) in [
        ("version", json!(2)),
        ("state", json!("active")),
        ("scope", json!("PRIVATE_client")),
        ("repository", json!("ashlrai/other")),
        ("consent_epoch", json!("other")),
        ("factory_id", json!("PRIVATE_factory")),
        ("pool_sha256", json!("PRIVATE_pool")),
        ("not_before_utc", json!(0)),
        ("not_before_utc", json!(253_402_300_800_u64)),
        ("routes", json!([])),
        ("routes", Value::Null),
        ("unknown", json!("PRIVATE_extra")),
    ] {
        let mut draft = valid.clone();
        draft[key] = value;
        invalid.push(draft);
    }
    for (key, value) in [
        ("resource", json!("PRIVATE_missing")),
        ("route", json!("hosted")),
        ("provider", json!("other")),
        ("adapter_sha256", json!("A".repeat(64))),
        ("executable_sha256", json!("PRIVATE_pin")),
        ("proof_protocol", json!(2)),
        ("proof_protocol", json!(true)),
        ("extra", json!("PRIVATE_route")),
    ] {
        let mut draft = valid.clone();
        draft["routes"][0][key] = value;
        invalid.push(draft);
    }
    let mut duplicate = valid.clone();
    duplicate["routes"]
        .as_array_mut()
        .unwrap()
        .push(valid["routes"][0].clone());
    invalid.push(duplicate);
    for draft in invalid {
        write_private_draft(&path, draft.to_string().as_bytes());
        assert_eq!(
            fleet.analytics(&["--check-run-enrollment"]),
            enrollment_status("unavailable", "invalid_draft")
        );
    }
    for raw in [
        b"{not json: PRIVATE_secret}".to_vec(),
        br#"{"version":1,"version":1}"#.to_vec(),
        format!("{{\"version\":1,{}", &valid.to_string()[1..]).into_bytes(),
    ] {
        write_private_draft(&path, &raw);
        assert_eq!(
            fleet.analytics(&["--check-run-enrollment"]),
            enrollment_status("unavailable", "invalid_draft")
        );
    }
    let mut changed = valid.clone();
    changed["pool_sha256"] = json!("d".repeat(64));
    write_private_draft(&path, changed.to_string().as_bytes());
    assert_eq!(
        fleet.analytics(&["--check-run-enrollment"]),
        enrollment_status("unavailable", "pool_changed")
    );
    let mut passed = valid;
    passed["not_before_utc"] = json!(fleet.now - 1);
    write_private_draft(&path, passed.to_string().as_bytes());
    assert_eq!(
        fleet.analytics(&["--check-run-enrollment"]),
        enrollment_status("unavailable", "boundary_passed")
    );
}

#[cfg(target_os = "linux")]
#[test]
fn enrollment_check_refuses_unsafe_or_aliased_draft_files() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let fleet = Fleet::new();
    let path = enrollment_draft(&fleet);
    let state = path.parent().unwrap();
    let raw = proposed_enrollment(&fleet).to_string().into_bytes();
    write_private_draft(&path, &raw);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    let unavailable = enrollment_status("unavailable", "unsafe_or_unreadable");
    assert_eq!(fleet.analytics(&["--check-run-enrollment"]), unavailable);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    fs::set_permissions(state, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(fleet.analytics(&["--check-run-enrollment"]), unavailable);
    fs::set_permissions(state, fs::Permissions::from_mode(0o700)).unwrap();
    let alias = fleet.root.path().join("alias");
    fs::hard_link(&path, &alias).unwrap();
    assert_eq!(fleet.analytics(&["--check-run-enrollment"]), unavailable);
    fs::remove_file(&alias).unwrap();
    fs::rename(&path, &alias).unwrap();
    symlink(&alias, &path).unwrap();
    assert_eq!(fleet.analytics(&["--check-run-enrollment"]), unavailable);
    assert_eq!(fs::read(&alias).unwrap(), raw);
    fs::remove_file(&path).unwrap();
    write_private_draft(&path, &vec![b'x'; 32 * 1024 + 1]);
    assert_eq!(fleet.analytics(&["--check-run-enrollment"]), unavailable);
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert_eq!(fleet.analytics(&["--check-run-enrollment"]), unavailable);
    fs::remove_dir(&path).unwrap();
    let redirected = fleet.root.path().join("redirected");
    fs::rename(state, &redirected).unwrap();
    symlink(&redirected, state).unwrap();
    assert_eq!(fleet.analytics(&["--check-run-enrollment"]), unavailable);
    assert!(fs::read_dir(&redirected).unwrap().next().is_none());
}

#[cfg(target_os = "linux")]
#[test]
fn enrollment_check_takes_a_pool_that_begins_with_a_byte_order_mark() {
    let fleet = Fleet::new();
    let missing = fleet.analytics(&["--check-run-enrollment"]);
    let pool = fleet.root.path().join("pool.json");
    let text = fs::read_to_string(&pool).unwrap();
    fs::write(&pool, format!("\u{feff}{text}")).unwrap();
    assert_eq!(fleet.analytics(&["--check-run-enrollment"]), missing);
}

#[cfg(target_os = "linux")]
#[test]
fn enrollment_check_sanitizes_selected_pool_errors() {
    let fleet = Fleet::new();
    let pool = fleet.root.path().join("pool.json");
    fs::write(&pool, b"PRIVATE_invalid_pool_value").unwrap();
    assert_eq!(
        fleet.analytics(&["--check-run-enrollment"]),
        enrollment_status("unavailable", "invalid_pool")
    );
    assert!(!fleet.root.path().join(".spool").exists());
    fs::remove_file(pool).unwrap();
    assert_eq!(
        fleet.analytics(&["--check-run-enrollment"]),
        enrollment_status("unavailable", "unsafe_or_unreadable")
    );
    assert!(!fleet.root.path().join(".spool").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn enrollment_check_skips_pre_app_upkeep_but_ordinary_analytics_does_not() {
    // Deliberately do not use Fleet::new: the first command must have a
    // synthetic home, including if these tests run a release binary.
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    fs::create_dir(&home).unwrap();
    let updates = home.join(".local/share/spool/updates");
    let pool = json!({
        "version":1,"default":"single",
        "groups":{"local":{"billing":"local","slots":1,"limit":100}},
        "resources":{"a":{"group":"local","command":["synthetic-never-started"],
            "units":1,"context_bytes":8192}},
        "actions":{"single":{"writer":"a"}}
    });
    fs::write(root.path().join("pool.json"), pool.to_string()).unwrap();

    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(root.path())
            .env("HOME", &home)
            .env("SPOOL_TEST_UPDATES", "1")
            .env("PATH", home.join("no-tools"))
            .env_remove("SPOOL_FROM_APP")
            .env_remove("DISABLE_UPDATES")
            .env_remove("SPOOL_IO_COUNTS_FILE")
            .args(args)
            .output()
            .unwrap()
    };
    let checked = run(&["analytics", "--check-run-enrollment"]);
    assert!(checked.status.success());
    assert!(checked.stderr.is_empty());
    assert_eq!(
        serde_json::from_slice::<Value>(&checked.stdout).unwrap(),
        enrollment_status("not_configured", "missing_draft")
    );
    assert!(!updates.exists());
    assert!(!root.path().join(".spool").exists());

    // Grounded positive control: upkeep::keep::look finds no auto.json and
    // only creates its initial note. No GitHub request or updater subprocess
    // is possible on this first synthetic call even if the regression returns.
    let ordinary = run(&["analytics"]);
    assert!(ordinary.status.success());
    assert!(ordinary.stderr.is_empty());
    let report: Value = serde_json::from_slice(&ordinary.stdout).unwrap();
    assert_eq!(report["days"], 7);
    assert!(report.get("collection_enabled").is_none());
    let note: Value =
        serde_json::from_slice(&fs::read(updates.join("auto.json")).unwrap()).unwrap();
    assert_eq!(note["version"], 1);
    assert!(note["next_at"].as_u64().is_some());
    assert!(!updates.join("begun").exists());
    assert!(!root.path().join(".spool").exists());
}

#[test]
fn later_reports_read_a_bounded_summary_as_jobs_grow() {
    let mut bound = None;
    for total in [40, 160, 640] {
        let p = Fleet::new();
        for i in 0..total {
            let id = format!("job{i:04}");
            p.save(&id, &one(&id, &p.current, p.now));
        }
        let (first, cold) = p.measured(&[]);
        assert_eq!(first["workload"]["calls"], total);
        assert_eq!(first["coverage"]["records"], total);
        assert_eq!(first["coverage"]["reads"], total);
        assert_eq!(cold["files_read"], total as u64 + 1, "{cold}");
        assert_eq!(cold["locks_taken"], 0, "{cold}");
        let (second, warm) = p.measured(&[]);
        assert_eq!(second["workload"]["calls"], total);
        assert_eq!(second["coverage"]["records"], total);
        assert_eq!(second["coverage"]["reads"], total);
        assert_eq!(warm["files_read"], 2, "{warm}");
        assert_eq!(warm["files_written"], 0, "{warm}");
        assert_eq!(warm["locks_taken"], 0, "{warm}");
        let seen = (
            warm["files_read"].clone(),
            warm["files_written"].clone(),
            warm["locks_taken"].clone(),
        );
        assert_eq!(*bound.get_or_insert(seen.clone()), seen, "{warm}");
        assert!(
            warm["files_read"].as_u64().unwrap() < cold["files_read"].as_u64().unwrap(),
            "{warm} {cold}"
        );
    }
}

/// The same record, saved so long ago.
fn aged(p: &Fleet, id: &str, days: u64) {
    let at = p.now - days * DAY;
    let path = p.save(id, &one(id, &p.current, at)).join("record.json");
    let file = fs::File::options().write(true).open(path).unwrap();
    let saved = UNIX_EPOCH + Duration::from_secs(at);
    file.set_modified(saved).unwrap();
}

#[test]
fn a_report_while_a_factory_works_does_not_write_all_that_it_knows_again() {
    let p = Fleet::new();
    let add = |ids: std::ops::Range<u64>| {
        for i in ids {
            let id = format!("job{i:04}");
            p.save(&id, &one(&id, &p.current, p.now));
        }
    };
    add(0..300);
    let (_, first) = p.measured(&[]);
    let whole = first["bytes_written"].as_u64().unwrap();
    assert!(whole > 100_000, "{first}");
    // One run ends between two looks, as in a shift, and one that goes on is saved again.
    for total in 301..=305 {
        add(total - 1..total);
        p.save("job0000", &one("job0000", &p.current, p.now - total));
        let (r, counts) = p.measured(&[]);
        assert_eq!(r["workload"]["calls"], total);
        assert_eq!(r["workload"]["verified"], total);
        assert_eq!(r["coverage"]["records"], total);
        assert_eq!(counts["bytes_written"], 0, "{counts}");
        assert_eq!(counts["files_read"], total - 300 + 3, "{counts}");
    }
    // Once many are new, all of them are kept with one write.
    add(305..600);
    let (r, counts) = p.measured(&[]);
    assert_eq!(r["workload"]["calls"], 600);
    assert_eq!(counts["files_written"], 1, "{counts}");
    let (r, counts) = p.measured(&[]);
    assert_eq!(r["workload"]["calls"], 600);
    assert_eq!(counts["files_read"], 2, "{counts}");
    assert_eq!(counts["files_written"], 0, "{counts}");
}

#[test]
fn a_look_at_one_day_keeps_what_a_look_at_a_month_found() {
    // A day is a day of the calendar in UTC. What is saved here as of today must still be of
    // today at the last look, so this does not begin just before midnight, or just after it.
    let clock = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            % DAY
    };
    while !(10..DAY - 120).contains(&clock()) {
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    let p = Fleet::new();
    for i in 0..300 {
        aged(&p, &format!("old{i:04}"), 5 + i % 20);
    }
    let month = ["--days", "30"];
    assert_eq!(p.analytics(&month)["workload"]["calls"], 300);
    // It does not read for one day what is kept for the others either.
    p.save("new0000", &one("new0000", &p.current, p.now));
    let (r, counts) = p.measured(&["--days", "1"]);
    assert_eq!(r["workload"]["calls"], 1);
    assert_eq!(counts["files_written"], 0, "{counts}");
    assert!(counts["bytes_read"].as_u64().unwrap() < 20_000, "{counts}");
    // So many new ones that the short look writes.
    for i in 0..300 {
        let id = format!("new{i:04}");
        p.save(&id, &one(&id, &p.current, p.now));
    }
    let (r, counts) = p.measured(&["--days", "1"]);
    assert_eq!(r["workload"]["calls"], 300);
    assert_eq!(counts["files_written"], 1, "{counts}");
    let (r, counts) = p.measured(&month);
    assert_eq!(r["workload"]["calls"], 600);
    assert_eq!(counts["files_read"], 2, "{counts}");
    // A run that is gone, and one that no report can ask for any more, are not kept for ever.
    let runs = p.root.path().join(".spool/runs");
    for i in 0..100 {
        fs::remove_dir_all(runs.join(format!("old{i:04}"))).unwrap();
    }
    let kept = || {
        let heads = p.root.path().join(".spool/analytics-heads.json");
        let heads: Value = serde_json::from_slice(&fs::read(heads).unwrap()).unwrap();
        heads["runs"].as_object().unwrap().len()
    };
    let heads = p.root.path().join(".spool/analytics-heads.json");
    let mut ancient: Value = serde_json::from_slice(&fs::read(&heads).unwrap()).unwrap();
    ancient["runs"]["old0100"]["saved"] = json!(p.now - 400 * DAY);
    fs::write(&heads, ancient.to_string()).unwrap();
    assert_eq!(kept(), 600);
    for i in 0..300 {
        let id = format!("new{i:04}");
        p.save(&id, &one(&id, &p.current, p.now - 9));
    }
    assert_eq!(p.analytics(&["--days", "1"])["workload"]["calls"], 300);
    assert_eq!(kept(), 499);
}

#[test]
fn what_is_kept_of_runs_has_an_end() {
    let p = Fleet::new();
    aged(&p, "old00000", 9);
    p.analytics(&["--days", "30"]);
    let path = p.root.path().join(".spool/analytics-heads.json");
    let mut heads: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let old = heads["runs"]["old00000"].clone();
    for i in 1..9_900_u64 {
        let id = format!("old{i:05}");
        fs::create_dir(p.root.path().join(".spool/runs").join(&id)).unwrap();
        heads["runs"][&id] = old.clone();
        heads["runs"][&id]["saved"] = json!(old["saved"].as_u64().unwrap() + i);
    }
    fs::write(&path, heads.to_string()).unwrap();
    for i in 0..300 {
        let id = format!("new{i:04}");
        p.save(&id, &one(&id, &p.current, p.now));
    }
    assert_eq!(p.analytics(&["--days", "1"])["workload"]["calls"], 300);
    let heads: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let kept = heads["runs"].as_object().unwrap();
    // No look reads more runs than that, and it takes the latest.
    assert_eq!(kept.len(), 10_000);
    assert!(kept.contains_key("new0299") && kept.contains_key("old00200"));
    assert!(!kept.contains_key("old00199"));
}

#[test]
fn reports_that_come_at_once_all_say_what_the_records_say() {
    let p = Fleet::new();
    for i in 0..300 {
        aged(&p, &format!("old{i:04}"), 3);
    }
    p.analytics(&[]);
    for i in 0..300 {
        let id = format!("new{i:04}");
        p.save(&id, &one(&id, &p.current, p.now));
    }
    std::thread::scope(|all| {
        for (days, calls) in [("1", 300), ("7", 600), ("1", 300), ("30", 600)] {
            let p = &p;
            all.spawn(move || {
                for _ in 0..3 {
                    let r = p.analytics(&["--days", days]);
                    assert_eq!(r["workload"]["calls"], calls);
                    assert_eq!(r["coverage"]["unreadable"], 0);
                }
            });
        }
    });
    let (r, counts) = p.measured(&[]);
    assert_eq!(r["workload"]["calls"], 600);
    assert_eq!(counts["files_read"], 2, "{counts}");
}

#[test]
fn a_kept_summary_that_makes_no_sense_is_read_from_the_record() {
    let p = Fleet::new();
    for id in ["one", "two"] {
        p.save(id, &one(id, &p.current, p.now));
    }
    let first = p.analytics(&[]);
    let path = p.root.path().join(".spool/analytics-heads.json");
    let kept = fs::read_to_string(&path).unwrap();
    for (from, to) in [
        (
            "\"receipt\":{\"id\":\"one\"",
            "\"receipt\":{\"id\":\"other\"",
        ),
        ("\"receipt\":{\"id\":\"one\"", "\"receipt\":{\"id\":"),
        ("\"receipt\":{\"id\":\"two\"", "\"receipt\":{\"id\":5"),
        ("\n\"", "\n\"\n"),
    ] {
        assert!(kept.contains(from));
        fs::write(&path, kept.replace(from, to)).unwrap();
        let again = p.analytics(&[]);
        assert_eq!(again["workload"], first["workload"], "{to}");
        assert_eq!(again["coverage"], first["coverage"], "{to}");
    }
}

#[test]
fn a_summary_that_an_older_version_kept_is_taken_over() {
    let p = Fleet::new();
    for i in 0..5 {
        aged(&p, &format!("run{i}"), i);
    }
    let first = p.analytics(&[]);
    let path = p.root.path().join(".spool/analytics-heads.json");
    // Any version reads it as one object, and an older one writes it like this.
    let kept: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(kept["version"], 2);
    assert_eq!(kept["runs"].as_object().unwrap().len(), 5);
    fs::write(&path, serde_json::to_vec_pretty(&kept).unwrap()).unwrap();
    let (r, counts) = p.measured(&["--days", "1"]);
    assert_eq!(r["workload"]["calls"], 1);
    assert_eq!(counts["files_read"], 2, "{counts}");
    assert_eq!(counts["files_written"], 1, "{counts}");
    let (r, counts) = p.measured(&[]);
    assert_eq!(r["workload"], first["workload"]);
    assert_eq!(counts["files_read"], 2, "{counts}");
    assert_eq!(counts["files_written"], 0, "{counts}");
}

#[test]
fn existing_records_still_load_without_a_summary() {
    let p = Fleet::new();
    p.save("kept", &one("kept", &p.current, p.now));
    let heads = p.root.path().join(".spool/analytics-heads.json");
    assert!(!heads.exists());
    let r = p.analytics(&[]);
    assert_eq!(r["workload"]["calls"], 1);
    assert_eq!(r["coverage"]["reads"], 1);
    assert!(heads.is_file());
    fs::remove_file(&heads).unwrap();
    let again = p.analytics(&[]);
    assert_eq!(again["workload"], r["workload"]);
    assert_eq!(again["coverage"]["reads"], 1);
}

#[test]
fn a_changed_record_updates_the_summary_totals() {
    let p = Fleet::new();
    p.save("kept", &one("kept", &p.current, p.now));
    assert_eq!(p.analytics(&[])["workload"]["calls"], 1);
    p.save(
        "kept",
        &record(
            "kept",
            &p.current,
            p.now,
            vec![
                (
                    "dispatch",
                    json!({"step":1,"role":"writer","workers":["a"],"units":1}),
                ),
                (
                    "reply",
                    json!({"step":1,"role":"writer","worker":"a","tokens":4,"model":"vendor/a:1"}),
                ),
                ("joined", json!({"step":1,"role":"writer","elapsed_ms":75})),
                ("check", json!({"step":1,"changed":false,"passed":false})),
                (
                    "dispatch",
                    json!({"step":2,"role":"writer","workers":["a"],"units":1}),
                ),
                (
                    "reply",
                    json!({"step":2,"role":"writer","worker":"a","tokens":4,"model":"vendor/a:1"}),
                ),
                ("joined", json!({"step":2,"role":"writer","elapsed_ms":75})),
                (
                    "check",
                    json!({"step":2,"changed":true,"passed":true,"snapshot_sha256":"2".repeat(64)}),
                ),
            ],
        ),
    );
    let (r, counts) = p.measured(&[]);
    assert_eq!(r["workload"]["calls"], 2);
    assert_eq!(r["coverage"]["reads"], 1);
    assert_eq!(counts["files_read"], 3, "{counts}");
}

#[test]
fn an_interrupted_summary_does_not_change_totals() {
    let p = Fleet::new();
    p.save("kept", &one("kept", &p.current, p.now));
    let first = p.analytics(&[]);
    assert_eq!(first["workload"]["calls"], 1);
    let heads = p.root.path().join(".spool/analytics-heads.json");
    fs::write(&heads, b"{\"version\":1,\"runs\":{").unwrap();
    let (again, counts) = p.measured(&[]);
    assert_eq!(again["workload"], first["workload"]);
    assert_eq!(again["coverage"]["reads"], 1);
    assert_eq!(counts["files_read"], 3, "{counts}");
    let restored: Value = serde_json::from_slice(&fs::read(&heads).unwrap()).unwrap();
    assert_eq!(restored["version"], 2);
    assert_eq!(p.analytics(&[])["workload"]["calls"], 1);
}

#[test]
fn a_hundred_thousand_run_directories_still_find_the_newest_record() {
    let p = Fleet::new();
    let runs = p.root.path().join(".spool/runs");
    fs::create_dir_all(&runs).unwrap();
    let old = UNIX_EPOCH + Duration::from_secs(p.now.saturating_sub(10 * DAY));
    for i in 0..100_000 {
        let dir = runs.join(format!("old{i:06}"));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("record.json");
        fs::write(&path, b"").unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(old)
            .unwrap();
    }
    p.save("newest", &one("newest", &p.current, p.now));
    let r = p.analytics(&[]);
    assert_eq!(r["workload"]["calls"], 1);
    assert_eq!(r["coverage"]["records"], 1);
    assert_eq!(r["coverage"]["reads"], 1);
    assert_eq!(r["coverage"]["unreadable"], 0);
    assert_eq!(r["coverage"]["truncated"], false);
    let (again, counts) = p.measured(&[]);
    assert_eq!(again["workload"]["calls"], 1);
    assert_eq!(again["coverage"]["reads"], 1);
    assert_eq!(counts["files_read"], 2, "{counts}");
    assert_eq!(counts["locks_taken"], 0, "{counts}");
}
