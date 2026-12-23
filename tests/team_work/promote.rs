use super::*;

const WORK_QUEUE: &[&str] = &["work", "--live", "--all-in", "--learn", "--jobs", "1"];
const CHECK: &str = r#"
import sys
from pathlib import Path
with Path(__file__).with_name("checks").open("a") as out:
    print("checked",file=out)
sys.exit(0 if Path("code").read_bytes()==b"fixed\n" else 1)
"#;

fn fixture() -> Fixture {
    let mut f = Fixture::new();
    f.pool["groups"]["l"] = json!({"billing":"subscription","limit":20,"slots":1});
    f.pool["resources"]["off"]["disabled"] = json!(true);
    f.init();
    f.send("repair", "operator", "a", None);
    f.write("PRIVATE_CHECK.py", CHECK);
    f.write("code", "PRIVATE_BROKEN\n");
    let py = if cfg!(windows) { "python" } else { "python3" };
    let m = json!({
        "version":1,"family":"repair","goal":"PRIVATE_TRUSTED_GOAL","root":".",
        "files":["code"],"writable":["code"],"allow_resources":["a","b"],
        "budget":2,"timeout_ms":20000,"verify_files":["PRIVATE_CHECK.py"],
        "verify":[py,"-B","-I","-S",f.path("PRIVATE_CHECK.py")]
    });
    f.write("m.json", &m.to_string());
    f
}

struct Review {
    scope: String,
    revision: String,
}

impl Review {
    fn new(f: &Fixture) -> Self {
        let team = f.ok(&["status"]);
        Self {
            scope: team["pool_sha256"].as_str().unwrap().into(),
            revision: team["revision"].to_string(),
        }
    }

    fn args<'a>(&'a self, id: &'a str) -> Vec<&'a str> {
        vec![
            "--expect-pool",
            &self.scope,
            "promote",
            "--id",
            id,
            "--revision",
            &self.revision,
            "--mission",
            "m.json",
        ]
    }

    fn submit<'a>(&'a self, preview: &'a Value) -> Vec<&'a str> {
        let mut args = self.args("repair");
        args.extend(["--submit", preview["preview_sha256"].as_str().unwrap()]);
        args
    }

    fn recover<'a>(&'a self, id: &'a str) -> [&'a str; 6] {
        [
            "--expect-pool",
            &self.scope,
            "promote",
            "--id",
            id,
            "--recover",
        ]
    }
}

fn queue(f: &Fixture, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_spool"));
    cmd.current_dir(f.dir.path()).arg("queue").args(args);
    cmd
}

fn invoke(f: &Fixture, args: &[&str]) -> Value {
    Fixture::result(queue(f, args).output().unwrap(), true)
}

#[test]
fn trusted_snapshot_survives_a_quota_stop_and_exports_only_the_verified_patch() {
    let f = fixture();
    let review = Review::new(&f);
    let before = f.ok(&["status"]);
    let preview = f.ok(&review.args("repair"));
    let job = preview["job"].as_str().unwrap();
    let identity = invoke(&f, &["inspect", "m.json"]);
    for key in ["input_sha256", "definition_sha256", "pool_sha256"] {
        assert_eq!(preview[key], identity[key]);
    }
    assert_eq!(preview["resources"], json!(["a", "b"]));
    assert_eq!(preview["budget"], 2);
    assert_eq!(f.ok(&["status"]), before);
    assert!(!f.path(".spool/queue").exists());
    let submit = review.submit(&preview);
    let queued = f.ok(&submit);
    assert_eq!(queued["status"], "queued");
    assert_eq!(queued["accepted"], true);
    assert_eq!(queued["duplicate"], false);
    assert_eq!(f.ok(&submit)["duplicate"], true);
    let status = f.ok(&["status"]);
    let message = &status["messages"][0];
    assert_eq!(message["job"], job);
    assert!(message["acknowledged_at"].is_u64() && message.get("receipt").is_none());
    assert_eq!(f.ok(WORK)["eligible"], 0);
    assert!(f.events("calls").is_empty() && f.events("probes").is_empty());
    assert!(!f.path("checks").exists());
    f.write("code", "changed in checkout");
    f.write("a.paused", "");
    f.write("b.offline", "");
    invoke(&f, WORK_QUEUE);
    assert_eq!(invoke(&f, &["status", job])["status"], "paused");
    assert_eq!(f.events("calls"), ["a"]);
    fs::remove_file(f.path("b.offline")).unwrap();
    invoke(&f, WORK_QUEUE);
    let done = invoke(&f, &["status", job]);
    assert_eq!(done["status"], "verified", "{done}");
    assert_eq!(done["writer"], "b");
    assert_eq!(done["units"], 2);
    assert_eq!(done["handoffs"], 1);
    assert_eq!(f.events("calls"), ["a", "b"]);
    assert_eq!(
        fs::read(f.path("a.input")).unwrap(),
        fs::read(f.path("b.input")).unwrap()
    );
    assert_eq!(
        fs::read_to_string(f.path("checks"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    assert_eq!(
        fs::read_to_string(f.path("code")).unwrap(),
        "changed in checkout"
    );
    let patch = ["patch", job, "--json"];
    assert_eq!(invoke(&f, &patch)["edits"], json!({"code":"fixed\n"}));
    // The team reviewed the mission, not what the operator says of the change.
    let again = invoke(&f, &["revise", job, "--id", "again", "Say more."]);
    assert!(again["revises"] == job && again["team_revision"].is_null());
    f.write(&format!(".spool/runs/q-{job}/candidate/code"), "wrong");
    for args in [&patch[..], &["revise", job, "--id", "next", "Say more."]] {
        Fixture::result(queue(&f, args).output().unwrap(), false);
    }
}

#[test]
fn every_review_pin_and_an_explicit_funded_recipient_are_required() {
    let f = fixture();
    let review = Review::new(&f);
    let args = review.args("repair");
    let preview = f.ok(&args);
    let submit = review.submit(&preview);
    f.error(&args[2..]);
    let mut wrong = args.clone();
    wrong[1] = "wrong";
    f.error(&wrong);
    let original = fs::read(f.path("m.json")).unwrap();
    let mut m: Value = serde_json::from_slice(&original).unwrap();
    for resources in [
        json!([]),
        json!(["b"]),
        json!(["a", "a"]),
        json!(["a", "absent"]),
        json!(["a", "off"]),
    ] {
        m["allow_resources"] = resources;
        f.write("m.json", &m.to_string());
        f.error(&args);
    }
    m["allow_resources"] = json!(["a"]);
    f.write("m.json", &m.to_string());
    f.error(&submit);
    fs::write(f.path("m.json"), original).unwrap();
    f.write("code", "changed");
    f.error(&submit);
    f.write("code", "PRIVATE_BROKEN\n");
    f.write("PRIVATE_CHECK.py", "changed");
    f.error(&submit);
    f.write("PRIVATE_CHECK.py", CHECK);
    f.send("note", "b", "operator", None);
    f.error(&submit);
    f.send("followup", "operator", "b", Some("note"));
    f.send("agent", "b", "a", None);
    f.send("leader", "operator", "leader", None);
    f.ok(&["ack", "--agent", "a", "--id", "repair"]);
    let current = Review::new(&f);
    for message in ["repair", "note", "followup", "agent", "leader", "absent"] {
        f.error(&current.args(message));
    }
    assert!(f.events("calls").is_empty() && f.events("probes").is_empty());
    assert!(!f.path("checks").exists() && !f.path(".spool/queue").exists());
}

#[test]
fn interrupted_mailbox_update_reuses_the_published_job_even_after_it_finishes() {
    let f = fixture();
    let review = Review::new(&f);
    let preview = f.ok(&review.args("repair"));
    let submit = review.submit(&preview);
    let job = preview["job"].as_str().unwrap();
    let path = f.state();
    let before = fs::read(&path).unwrap();
    f.ok(&submit);
    // Simulate a crash immediately after the queue directory rename.
    fs::write(&path, before).unwrap();
    f.write("a.wait", "");
    let mut consumer = queue(&f, WORK_QUEUE);
    let child = consumer
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    f.wait_for("a.started");
    f.error(&["respond", "--id", "repair", "--live", "--all-in"]);
    assert_eq!(
        f.ok(&["work", "--agent", "a", "--live", "--all-in"])["verified"],
        0
    );
    f.write("release", "");
    Fixture::result(child.wait_with_output().unwrap(), true);
    fs::remove_file(f.path("m.json")).unwrap();
    fs::remove_file(f.path("PRIVATE_CHECK.py")).unwrap();
    let checked = fs::read(f.path("checks")).unwrap();
    let ledger = fs::read(f.path(".spool/capacity.json")).unwrap();
    f.send("new", "operator", "b", None);
    let recovered = f.ok(&submit);
    assert_eq!(recovered["duplicate"], true);
    assert_eq!(recovered["status"], "duplicate");
    assert_eq!(recovered["job_status"], "verified");
    assert_eq!(recovered["job"], job);
    let status = f.ok(&["status"]);
    assert!(
        status["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["id"] == "repair" && m["job"] == job)
    );
    Fixture::result(queue(&f, &["describe", job]).output().unwrap(), false);
    Fixture::result(
        queue(&f, &["patch", job, "--json"]).output().unwrap(),
        false,
    );
    f.write("PRIVATE_CHECK.py", "raise RuntimeError()");
    assert_eq!(f.ok(&submit), recovered);
    assert_eq!(f.ok(&review.recover("repair")), recovered);
    Fixture::result(queue(&f, &["describe", job]).output().unwrap(), false);
    Fixture::result(
        queue(&f, &["patch", job, "--json"]).output().unwrap(),
        false,
    );
    assert_eq!(f.ok(&["status"]), status);
    invoke(&f, WORK_QUEUE);
    assert_eq!(f.events("calls"), ["a"]);
    assert_eq!(fs::read(f.path("checks")).unwrap(), checked);
    assert_eq!(fs::read(f.path(".spool/capacity.json")).unwrap(), ledger);
}

#[test]
fn local_only_recovery_cannot_grant_access_or_authorize_another_job() {
    let f = fixture();
    f.send("unrelated", "operator", "a", None);
    let review = Review::new(&f);
    let preview = f.ok(&review.args("repair"));
    let submit = review.submit(&preview);
    let path = f.state();
    let before = fs::read(&path).unwrap();
    f.ok(&submit);
    invoke(&f, WORK_QUEUE);
    let ledger = fs::read(f.path(".spool/capacity.json")).unwrap();
    fs::write(&path, before).unwrap();
    f.ok(&["sharing", "local", "--revision", &review.revision]);
    let private = Review::new(&f);
    let unlinked = f.ok(&["status"]);
    f.error(&private.args("unrelated"));
    f.error(&private.submit(&preview));
    let mut wrong = submit.clone();
    *wrong.last_mut().unwrap() = "0000000000000000000000000000000000000000000000000000000000000000";
    f.error(&wrong);
    assert_eq!(f.ok(&["status"]), unlinked);
    f.error(&private.recover("unrelated"));
    let receipt = f.ok(&private.recover("repair"));
    assert_eq!(receipt["revision"], preview["revision"]);
    assert_eq!(receipt["preview_sha256"], preview["preview_sha256"]);
    assert_eq!(receipt["status"], "duplicate");
    assert_eq!(receipt["job_status"], "verified");
    let restored = f.ok(&["status"]);
    assert_eq!(restored["share_all"], false);
    for m in restored["messages"].as_array().unwrap() {
        if m["id"] == "repair" {
            assert_eq!(m["job"], preview["job"]);
            assert!(m["acknowledged_at"].is_u64());
        } else {
            assert!(m.get("job").is_none() && m.get("acknowledged_at").is_none());
        }
    }
    f.error(&["inbox", "--agent", "a"]);
    f.error(&["respond", "--id", "unrelated", "--live", "--all-in"]);
    f.error(&Review::new(&f).args("unrelated"));
    assert_eq!(f.ok(&submit), receipt);
    assert_eq!(f.ok(&["status"]), restored);
    assert_eq!(f.events("calls"), ["a"]);
    assert_eq!(fs::read(f.path(".spool/capacity.json")).unwrap(), ledger);
}

#[test]
fn recovery_requires_an_existing_receipt_and_reports_an_interrupted_consumer() {
    let f = fixture();
    let review = Review::new(&f);
    let recover = review.recover("repair");
    f.error(&recover);
    f.error(&recover[2..]);
    for flag in ["--mission", "--revision", "--submit"] {
        f.error(&[&recover[..], &[flag, "1"]].concat());
    }
    assert!(!f.path(".spool/queue").exists());
    let preview = f.ok(&review.args("repair"));
    let submit = review.submit(&preview);
    let job = preview["job"].as_str().unwrap();
    f.ok(&submit);
    let base = f.path(".spool/queue/jobs").join(job);
    let path = base.join("receipt.json");
    let mut row: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(row["team_revision"], preview["revision"]);
    row["status"] = json!("running");
    fs::write(&path, row.to_string()).unwrap();
    let status = invoke(&f, &["status", job]);
    assert_eq!(status["status"], "interrupted");
    assert_eq!(f.ok(&recover)["job_status"], status["status"]);
    assert_eq!(f.ok(&submit)["job_status"], status["status"]);
    fs::rename(&base, f.path("unavailable")).unwrap();
    f.error(&recover);
    f.error(&submit);
    assert!(!base.exists());
    assert!(f.events("calls").is_empty() && f.events("probes").is_empty());
}

#[test]
fn recovery_checks_stored_inputs_and_pins_but_never_waives_a_worker_check() {
    let f = fixture();
    let review = Review::new(&f);
    let preview = f.ok(&review.args("repair"));
    let submit = review.submit(&preview);
    let job = preview["job"].as_str().unwrap();
    let path = f.state();
    let before = fs::read(&path).unwrap();
    f.ok(&submit);
    fs::write(&path, &before).unwrap();
    let base = f.path(".spool/queue/jobs").join(job);
    fs::remove_file(f.path("PRIVATE_CHECK.py")).unwrap();
    let recover = review.recover("repair");
    let mut changed: Value = serde_json::from_slice(&before).unwrap();
    changed["messages"]["repair"]["text"] = json!("changed");
    fs::write(&path, changed.to_string()).unwrap();
    f.error(&recover);
    fs::write(&path, &before).unwrap();
    for (name, key) in [
        ("mission.json", "verify_files"),
        ("receipt.json", "definition_sha256"),
        ("receipt.json", "input_sha256"),
        ("receipt.json", "team_sha256"),
        ("receipt.json", "team_revision"),
    ] {
        let file = base.join(name);
        let original = fs::read(&file).unwrap();
        let mut changed: Value = serde_json::from_slice(&original).unwrap();
        changed[key] = match key {
            "verify_files" => json!([]),
            "team_revision" => json!(41),
            _ => json!("changed"),
        };
        fs::write(&file, changed.to_string()).unwrap();
        f.error(&submit);
        f.error(&recover);
        fs::write(file, original).unwrap();
    }
    let code = base.join("source/code");
    fs::write(&code, "changed").unwrap();
    f.error(&submit);
    f.error(&recover);
    fs::write(code, "PRIVATE_BROKEN\n").unwrap();
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(f.ok(&recover)["status"], "duplicate");
    invoke(&f, WORK_QUEUE);
    let held = invoke(&f, &["status", job]);
    assert_eq!(held["status"], "held");
    assert_eq!(held["reason"], "input_changed");
    assert!(f.events("calls").is_empty() && f.events("probes").is_empty());
    assert!(!f.path("checks").exists());
}

#[test]
fn an_unrelated_queue_entry_and_a_claimed_reply_cannot_be_adopted() {
    let f = fixture();
    let review = Review::new(&f);
    let preview = f.ok(&review.args("repair"));
    let job = preview["job"].as_str().unwrap();
    invoke(&f, &["add", "m.json", "--id", job]);
    f.error(&review.submit(&preview));
    f.error(&review.recover("repair"));
    assert!(f.ok(&["status"])["messages"][0].get("job").is_none());
    let f = fixture();
    let review = Review::new(&f);
    let preview = f.ok(&review.args("repair"));
    f.write("a.wait", "");
    let pass = f.child(&["respond", "--id", "repair", "--all-in", "--live"], None);
    f.wait_for("a.started");
    f.error(&review.submit(&preview));
    f.write("release", "");
    Fixture::result(pass.wait_with_output().unwrap(), true);
    f.error(&review.submit(&preview));
    assert!(!f.path(".spool/queue").exists());
    assert_eq!(f.events("calls"), ["a"]);
}

#[test]
fn lost_or_incorrect_proposals_never_produce_an_exportable_change() {
    for (marker, expected) in [("a.lost", "uncertain"), ("a.bad", "failed")] {
        let f = fixture();
        let review = Review::new(&f);
        let preview = f.ok(&review.args("repair"));
        let submit = review.submit(&preview);
        let job = preview["job"].as_str().unwrap();
        f.ok(&submit);
        f.write(marker, "");
        invoke(&f, WORK_QUEUE);
        assert_eq!(f.ok(&submit)["job_status"], expected);
        invoke(&f, WORK_QUEUE);
        Fixture::result(
            queue(&f, &["patch", job, "--json"]).output().unwrap(),
            false,
        );
        assert_eq!(f.events("calls"), ["a"]);
        assert_eq!(f.ok(&["recover"])["restored"], 0);
    }
}

#[test]
fn an_interrupted_queue_receipt_does_not_consume_a_reply_slot() {
    let f = fixture();
    let review = Review::new(&f);
    let preview = f.ok(&review.args("repair"));
    let before = fs::read(f.state()).unwrap();
    f.ok(&review.submit(&preview));
    fs::write(f.state(), before).unwrap();
    f.send("separate", "operator", "b", None);
    let pass = f.ok(&[
        "work", "--live", "--all-in", "--agent", "a,b", "--limit", "1",
    ]);
    assert_eq!(pass["attempted"], 1, "{pass}");
    assert_eq!(pass["verified"], 1, "{pass}");
    assert!(
        pass["results"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["message_id"] == "repair" && r["reason"] == "queue_receipt")
    );
    assert_eq!(f.events("calls"), ["b"]);
    assert!(!f.path("checks").exists());
    fs::remove_file(f.path("m.json")).unwrap();
    fs::remove_file(f.path("PRIVATE_CHECK.py")).unwrap();
    let restored = f.ok(&["recover"]);
    assert_eq!(restored["linked"], 1);
    assert_eq!(restored["restored"], 0);
    assert_eq!(restored["dispatched"], false);
    assert_eq!(f.ok(&["recover"])["linked"], 0);
    let status = f.ok(&["status"]);
    let m = status["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == "repair")
        .unwrap();
    assert_eq!(m["job"], preview["job"]);
    assert!(m["acknowledged_at"].is_number());
    assert_eq!(f.events("calls"), ["b"]);
    assert!(!f.path("checks").exists());
}
