//! A code handoff crosses a file boundary. No worker owns a checkout, no
//! arbitrary command comes back with the edits and no message proves work.
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};

struct Lab {
    temp: tempfile::TempDir,
    scope: String,
}
const OFFER: &[&str] = &["offer", "mission.json", "--id", "sample", "--agent", "peer"];
const READ: &[&str] = &["request", "--id", "sample", "--agent", "peer"];
const SUBMIT: &[&str] = &["submit", "--id", "sample", "--agent", "peer"];
const REVIEW: &[&str] = &["review", "--id", "sample"];

impl Lab {
    fn new() -> Self {
        let mut lab = Self {
            temp: tempfile::tempdir().unwrap(),
            scope: String::new(),
        };
        let pool = json!({"version":1,"default":"one","groups":{"local":{"billing":"local","limit":1,"slots":1}},
            "resources":{"writer":{"group":"local","units":1,"context_bytes":4096,"command":["PRIVATE_WORKER"]}},"actions":{"one":{"writer":"writer"}}});
        lab.write("pool.json", pool.to_string());
        lab.write("hidden.txt", "PRIVATE_CONTEXT");
        lab.write("slot.txt", "CASE_ORIGINAL\n");
        lab.write("expected.txt", "CASE_CORRECT\n");
        lab.write("private-dependency", "PRIVATE_SUITE");
        lab.write(
            "mission.json",
            json!({"version":1,"family":"proposal","goal":"Correct one file.","root":".",
            "files":["slot.txt","expected.txt"],"writable":["slot.txt"],
            "verify":["git","diff","--no-index","--quiet","--","slot.txt","expected.txt"],
            "guards":[{"verify":["git","--version"],"timeout_ms":5000}],
            "verify_files":["private-dependency"],"timeout_ms":5000,"budget":1})
            .to_string(),
        );
        let t = lab.cmd(&["team", "init", "--share-all"], None, 0);
        lab.scope = t["pool_sha256"].as_str().unwrap().to_owned();
        lab.cmd(
            &[
                "team",
                "add-client",
                "--id",
                "peer",
                "--revision",
                &t["revision"].to_string(),
            ],
            None,
            0,
        );
        lab
    }
    fn path(&self, name: &str) -> PathBuf {
        self.temp.path().join(name)
    }
    fn write(&self, name: &str, body: impl AsRef<[u8]>) {
        fs::write(self.path(name), body).unwrap()
    }
    fn cmd(&self, args: &[&str], body: Option<&str>, code: i32) -> Value {
        // A test may put its own tools in bin, ahead of the installed ones.
        let path = std::env::var_os("PATH").unwrap();
        let dirs = std::iter::once(self.path("bin")).chain(std::env::split_paths(&path));
        let mut child = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(self.temp.path())
            .env("PATH", std::env::join_paths(dirs).unwrap())
            .arg("--pool")
            .arg("pool.json")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if let Some(body) = body {
            child
                .stdin
                .take()
                .unwrap()
                .write_all(body.as_bytes())
                .unwrap();
        }
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(code), "{args:?} {out:?}");
        if code == 2 {
            assert!(out.stdout.is_empty());
            let error = String::from_utf8(out.stderr).unwrap();
            assert!(!error.contains("PRIVATE_") && !error.contains("CASE_"));
            Value::String(error)
        } else {
            assert!(out.stderr.is_empty());
            serde_json::from_slice(&out.stdout).unwrap()
        }
    }
    fn proposal(&self, args: &[&str], input: Option<&str>, code: i32) -> Value {
        self.cmd(
            &[
                &["team", "--expect-pool", &self.scope, "proposal"][..],
                args,
            ]
            .concat(),
            input,
            code,
        )
    }
    fn get(&self, args: &[&str]) -> Value {
        self.proposal(args, None, 0)
    }
    fn row(&self) -> Value {
        self.get(&["list"])["proposals"][0].clone()
    }
    fn with_pin(&self, op: &str, pin: &str, code: i32) -> Value {
        self.proposal(&[op, "--id", "sample", "--expect", pin], None, code)
    }
    fn share(&self) -> Value {
        let preview = self.get(OFFER);
        let pin = preview["offer_sha256"].as_str().unwrap();
        let response = self.get(&[OFFER, &["--expect", pin]].concat());
        assert_eq!(response["status"], "offered");
        let request = self.get(READ);
        assert_eq!(request, preview["request"]);
        assert!(!request.to_string().contains("PRIVATE_"));
        assert!(!request.to_string().contains("private-dependency"));
        assert!(!request.to_string().contains("verify"));
        assert_eq!(request["files"].as_object().unwrap().len(), 2);
        request
    }
    fn candidate(&self, value: &str) -> Value {
        let req = self.share();
        json!({"version":1,"request_sha256":req["request_sha256"],"edits":{"slot.txt":value}})
    }
    fn stage(&self, value: &str) -> Value {
        let body = self.candidate(value).to_string();
        let row = self.proposal(SUBMIT, Some(&body), 0);
        assert_eq!(row["source"], "file");
        assert_eq!(row, self.proposal(SUBMIT, Some(&body), 0));
        self.get(REVIEW)
    }
    fn clean(&self) {
        assert_eq!(
            fs::read_to_string(self.path("slot.txt")).unwrap(),
            "CASE_ORIGINAL\n"
        );
        for name in ["capacity.json", "runs", "queue"] {
            assert!(!self.path(".spool").join(name).exists());
        }
    }
}

#[test]
fn a_portable_change_is_verified_once_and_exports_the_exact_diff() {
    let t = Lab::new();
    let body = t.candidate("CASE_CORRECT\n");
    let offered = t.row();
    t.write("return proposal.json", body.to_string());
    let receipt = t.get(&[SUBMIT, &["--file", "return proposal.json"]].concat());
    assert_eq!(receipt["status"], "submitted");
    assert_eq!(receipt, t.proposal(SUBMIT, Some(&body.to_string()), 0));
    t.with_pin("close", offered["close_sha256"].as_str().unwrap(), 2);
    let review = t.get(REVIEW);
    assert_eq!(review["source"], "file");
    assert_eq!(review["verify"][0], "git");
    assert_eq!(review["guards"][0]["verify"][1], "--version");
    assert_eq!(review["verify_files"].as_object().unwrap().len(), 1);
    let pin = review["review_sha256"].as_str().unwrap();
    t.with_pin("verify", &"a".repeat(64), 2);
    t.with_pin("patch", pin, 2);
    assert_eq!(t.row(), receipt);
    assert_eq!(t.with_pin("verify", pin, 0)["status"], "verified");
    let patch = t.with_pin("patch", pin, 0);
    assert_eq!(patch["patch"], review["patch"]);
    assert!(patch["patch"].as_str().unwrap().contains("+CASE_CORRECT"));
    assert_eq!(patch["patch_sha256"], review["patch_sha256"]);
    t.with_pin("verify", pin, 2);
    let verified = t.row();
    t.write("private-dependency", "PRIVATE_CHANGED");
    t.with_pin("patch", pin, 2);
    let closed = t.with_pin("close", verified["close_sha256"].as_str().unwrap(), 0);
    assert_eq!(closed["status"], "closed");
    t.proposal(READ, None, 2);
    t.proposal(OFFER, None, 2);
    let events = t.cmd(&["bus", "status"], None, 0);
    for doc in [
        events.clone(),
        t.get(&["list"]),
        t.cmd(&["team", "status"], None, 0),
    ] {
        assert!(
            !doc.to_string().contains("CASE_") && !doc.to_string().contains("private-dependency")
        );
    }
    let kinds = events["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v["kind"].as_str())
        .filter(|s| s.starts_with("proposal_"))
        .collect::<Vec<_>>();
    assert_eq!(
        kinds,
        [
            "proposal_offered",
            "proposal_submitted",
            "proposal_checking",
            "proposal_verified",
            "proposal_closed"
        ]
    );
    let saved =
        fs::read_to_string(t.path(".spool/team").join(&t.scope).join("state.json")).unwrap();
    assert!(!saved.contains("CASE_") && !saved.contains("mission.json"));
    t.clean();
}

impl Lab {
    /// Another pool from now on, which has no team yet.
    fn edit_pool(&self, change: impl FnOnce(&mut Value)) {
        let pool = fs::read_to_string(self.path("pool.json")).unwrap();
        let mut pool: Value = serde_json::from_str(&pool).unwrap();
        change(&mut pool);
        self.write("pool.json", pool.to_string());
    }
    /// The same command as a person gives it, without the pool that it is for.
    fn own(&self, args: &[&str], code: i32) -> Value {
        self.cmd(&[&["team", "proposal"][..], args].concat(), None, code)
    }
}

/// Somebody can take days for an answer, and a pool changes more often than that.
#[test]
fn a_proposal_goes_on_after_an_edit_of_the_pool() {
    let lab = Lab::new();
    let body = lab.candidate("CASE_CORRECT\n");
    lab.write("return.json", body.to_string());
    lab.edit_pool(|pool| pool["groups"]["local"]["slots"] = json!(2));
    let submit = [SUBMIT, &["--file", "return.json"]].concat();
    assert_eq!(lab.own(&submit, 0)["status"], "submitted");
    let list = || lab.own(&["list"], 0)["proposals"].clone();
    assert_eq!(list()[0]["status"], "submitted");
    // The new team has none of it, and its own proposals have other names.
    let team = lab.cmd(&["team", "init", "--share-all"], None, 0);
    let revision = team["revision"].to_string();
    let peer = [
        "team",
        "add-client",
        "--id",
        "peer",
        "--revision",
        &revision,
    ];
    lab.cmd(&peer, None, 0);
    assert!(lab.own(OFFER, 2).to_string().contains("new proposal ID"));
    let review = lab.own(REVIEW, 0);
    assert_eq!(review["pool_sha256"], team["pool_sha256"]);
    let pin = review["review_sha256"].as_str().unwrap();
    let step = |op: &str, code| lab.own(&[op, "--id", "sample", "--expect", pin], code);
    // The check runs as the pool says now, and never without a sandbox that it got since.
    lab.edit_pool(|pool| pool["check_inside"] = json!(["no-such-sandbox"]));
    step("verify", 2);
    assert_eq!(list()[0]["status"], "submitted");
    lab.edit_pool(|pool| drop(pool.as_object_mut().unwrap().remove("check_inside")));
    assert_eq!(step("verify", 0)["status"], "verified");
    lab.edit_pool(|pool| pool["groups"]["local"]["slots"] = json!(3));
    assert_eq!(step("patch", 0)["patch"], review["patch"]);
    let close = list()[0]["close_sha256"].as_str().unwrap().to_owned();
    lab.own(&["close", "--id", "sample", "--expect", &close], 0);
    lab.own(REVIEW, 2);
}

#[test]
fn sharing_that_ends_also_ends_what_was_offered_before_an_edit_of_the_pool() {
    let lab = Lab::new();
    lab.share();
    lab.edit_pool(|pool| pool["groups"]["local"]["slots"] = json!(2));
    lab.cmd(&["team", "init"], None, 0);
    assert_eq!(lab.own(READ, 0)["id"], "sample");
    lab.cmd(&["team", "sharing", "local", "--revision", "1"], None, 0);
    lab.own(READ, 2);
    assert_eq!(lab.own(&["list"], 0)["proposals"], json!([]));
}

#[test]
fn a_team_of_an_older_spool_goes_on_once_its_pool_is_back() {
    let lab = Lab::new();
    lab.share();
    // That did not keep the pool beside the team.
    let kept = format!(".spool/team/{}/pool.json", lab.scope);
    fs::remove_file(lab.path(&kept)).unwrap();
    let pool = fs::read(lab.path("pool.json")).unwrap();
    lab.edit_pool(|pool| pool["groups"]["local"]["slots"] = json!(2));
    let why = lab.own(READ, 2).to_string();
    assert!(why.contains("once that file is as it was"), "{why}");
    lab.write("pool.json", pool);
    assert_eq!(lab.own(READ, 0)["id"], "sample");
}

/// Git passes over a file that is not named from the top, and says nothing.
#[test]
fn the_patch_for_a_folder_of_a_larger_repository_changes_its_file() {
    let lab = Lab::new();
    let app = lab.path("tools/app");
    fs::create_dir_all(&app).unwrap();
    for name in ["slot.txt", "expected.txt"] {
        fs::rename(lab.path(name), app.join(name)).unwrap();
    }
    let mission = fs::read_to_string(lab.path("mission.json")).unwrap();
    let mut mission: Value = serde_json::from_str(&mission).unwrap();
    mission["root"] = json!("tools/app");
    lab.write("mission.json", mission.to_string());
    let git = |args: &[&str]| {
        let mut git = Command::new("git");
        let out = git.current_dir(&app).args(args).output().unwrap();
        assert!(out.status.success(), "{args:?} {out:?}");
    };
    git(&["init", "-q", "../.."]);
    lab.stage("CASE_CORRECT\n");
    let review = lab.get(REVIEW);
    let pin = review["review_sha256"].as_str().unwrap();
    assert_eq!(lab.with_pin("verify", pin, 0)["status"], "verified");
    let patch = lab.with_pin("patch", pin, 0);
    assert_eq!(patch["patch"], review["patch"]);
    assert_eq!(patch["patch_sha256"], review["patch_sha256"]);
    lab.write("fix.patch", patch["patch"].as_str().unwrap());
    git(&["apply", "../../fix.patch"]);
    let slot = fs::read_to_string(app.join("slot.txt")).unwrap();
    assert_eq!(slot.replace("\r\n", "\n"), "CASE_CORRECT\n");
}

/// A mission with one more file that the teammate may change, and another check.
fn with_old(text: &str, verify: Option<Value>) -> Lab {
    let t = Lab::new();
    t.write("old.txt", text);
    let bytes = fs::read(t.path("mission.json")).unwrap();
    let mut mission: Value = serde_json::from_slice(&bytes).unwrap();
    mission["files"] = json!(["slot.txt", "expected.txt", "old.txt"]);
    mission["writable"] = json!(["slot.txt", "old.txt"]);
    if let Some(verify) = verify {
        mission["verify"] = verify;
    }
    t.write("mission.json", mission.to_string());
    t
}

fn hand_in(t: &Lab, edits: Value, code: i32) -> Value {
    let request = match t.proposal(READ, None, 0) {
        Value::Object(request) => request,
        other => panic!("{other}"),
    };
    let body = json!({"version":1,"request_sha256":request["request_sha256"],"edits":edits});
    t.proposal(SUBMIT, Some(&body.to_string()), code)
}

fn offer(t: &Lab) {
    let pin = t.get(OFFER)["offer_sha256"].as_str().unwrap().to_owned();
    t.get(&[OFFER, &["--expect", &pin]].concat());
}

#[test]
fn an_answer_can_delete_a_file() {
    let t = with_old("CASE_OLD\n", None);
    offer(&t);
    let edits = json!({"slot.txt":"CASE_CORRECT\n","old.txt":null});
    assert_eq!(hand_in(&t, edits, 0)["status"], "submitted");
    let review = t.get(REVIEW);
    let shown = review["patch"].as_str().unwrap();
    assert!(
        shown.contains("deleted file mode") && shown.contains("-CASE_OLD"),
        "{shown}"
    );
    let pin = review["review_sha256"].as_str().unwrap();
    assert_eq!(t.with_pin("verify", pin, 0)["status"], "verified");
    let patch = t.with_pin("patch", pin, 0)["patch"].clone();
    t.write("change.patch", patch.as_str().unwrap());
    // Until somebody takes the patch, all files are where they were.
    assert!(t.path("old.txt").exists());
    t.clean();
    let applied = Command::new("git")
        .current_dir(t.temp.path())
        .args(["apply", "--whitespace=nowarn", "change.patch"])
        .status();
    assert!(applied.unwrap().success());
    assert!(!t.path("old.txt").exists());
}

#[cfg(unix)]
#[test]
fn an_answer_that_only_deletes_is_checked_without_the_file() {
    for (text, shown) in [("CASE_OLD\n", "-CASE_OLD"), ("", "deleted file mode")] {
        let t = with_old(text, Some(json!(["sh", "-c", "! test -e old.txt"])));
        offer(&t);
        hand_in(&t, json!({"old.txt":null}), 0);
        let review = t.get(REVIEW);
        assert!(review["patch"].as_str().unwrap().contains(shown));
        let pin = review["review_sha256"].as_str().unwrap();
        assert_eq!(t.with_pin("verify", pin, 0)["status"], "verified");
        t.clean();
    }
}

#[test]
fn a_writable_file_cannot_be_the_verifier_program() {
    let t = Lab::new();
    t.write("check.sh", "exit 1\n");
    let mut mission: Value =
        serde_json::from_slice(&fs::read(t.path("mission.json")).unwrap()).unwrap();
    mission["files"] = json!(["slot.txt", "expected.txt", "check.sh"]);
    mission["writable"] = json!(["slot.txt", "check.sh"]);
    mission["verify"] = json!(["./check.sh"]);
    t.write("mission.json", mission.to_string());
    let err = t.proposal(OFFER, None, 2);
    let text = err.as_str().unwrap();
    assert!(
        text.contains("a writable file cannot be the verifier program"),
        "{text}"
    );
    assert!(t.get(&["list"])["proposals"].as_array().unwrap().is_empty());
    t.clean();
}

#[test]
fn a_changed_verification_receipt_cannot_label_a_new_review_verified() {
    let t = Lab::new();
    let review = t.stage("CASE_CORRECT\n");
    let pin = review["review_sha256"].as_str().unwrap();
    t.with_pin("verify", pin, 0);
    let state = t.path(".spool/team").join(&t.scope).join("state.json");
    let mut data: Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
    data["proposals"]["sample"]["review_sha256"] = json!("a".repeat(64));
    fs::write(state, data.to_string()).unwrap();
    t.proposal(REVIEW, None, 2);
    t.with_pin("patch", pin, 2);
    let row = t.row();
    t.with_pin("close", row["close_sha256"].as_str().unwrap(), 0);
    t.clean();
}

#[test]
fn an_interrupted_check_says_to_wait_or_close() {
    let t = Lab::new();
    t.stage("CASE_CORRECT\n");
    let state = t.path(".spool/team").join(&t.scope).join("state.json");
    let mut data: Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
    data["proposals"]["sample"]["status"] = json!("checking");
    data["proposals"]["sample"]["review_sha256"] = json!("a".repeat(64));
    fs::write(state, data.to_string()).unwrap();
    let review = t.proposal(REVIEW, None, 2);
    let verify = t.with_pin("verify", &"b".repeat(64), 2);
    let patch = t.with_pin("patch", &"b".repeat(64), 2);
    let assert_next = |err: &Value| {
        let text = err.as_str().unwrap();
        assert!(text.contains("a check is in progress"), "{text}");
        assert!(text.contains("close this proposal if it stopped"), "{text}");
    };
    assert_next(&review);
    assert_next(&verify);
    assert_next(&patch);
    let row = t.row();
    assert_eq!(row["status"], "checking");
    assert_eq!(
        t.with_pin("close", row["close_sha256"].as_str().unwrap(), 0)["status"],
        "closed"
    );
    t.clean();
}

#[test]
fn an_answer_saved_with_a_byte_order_mark_is_accepted() {
    let t = Lab::new();
    let body = t.candidate("CASE_CORRECT\n").to_string();
    t.write("return.json", format!("\u{feff}{body}"));
    let receipt = t.get(&[SUBMIT, &["--file", "return.json"]].concat());
    assert_eq!(receipt["status"], "submitted");
    // The mark is not part of the answer.
    assert_eq!(receipt, t.proposal(SUBMIT, Some(&body), 0));
    t.clean();
}

#[test]
fn a_missing_answer_file_is_named() {
    let t = Lab::new();
    let body = t.candidate("CASE_CORRECT\n").to_string();
    let err = t.proposal(&[SUBMIT, &["--file", "absent.json"]].concat(), None, 2);
    let text = err.as_str().unwrap();
    assert!(
        text.contains("cannot read the answer file absent.json"),
        "{text}"
    );
    // The offer is still open.
    assert_eq!(t.proposal(SUBMIT, Some(&body), 0)["status"], "submitted");
    t.clean();
}

#[test]
fn a_mission_file_that_cannot_be_read_is_named() {
    let t = Lab::new();
    let named = |err: &Value| {
        let text = err.as_str().unwrap();
        assert!(text.contains("cannot read the mission file"), "{text}");
    };
    let err = t.proposal(
        &["offer", "absent.json", "--id", "sample", "--agent", "peer"],
        None,
        2,
    );
    named(&err);
    assert!(t.get(&["list"])["proposals"].as_array().unwrap().is_empty());
    let review = t.stage("CASE_CORRECT\n");
    let pin = review["review_sha256"].as_str().unwrap();
    let mission = fs::read(t.path("mission.json")).unwrap();
    fs::remove_file(t.path("mission.json")).unwrap();
    named(&t.proposal(REVIEW, None, 2));
    named(&t.with_pin("verify", pin, 2));
    // A step that could not read the mission uses up no check.
    fs::write(t.path("mission.json"), mission).unwrap();
    assert_eq!(t.with_pin("verify", pin, 0)["status"], "verified");
    t.clean();
}

#[test]
fn a_refused_answer_says_what_to_correct() {
    let t = Lab::new();
    let answer = t.candidate("CASE_CORRECT\n");
    let sha = answer["request_sha256"].clone();
    let fixed = answer["edits"].clone();
    for (sha, edits, next) in [
        (json!("a".repeat(64)), fixed, "copy request_sha256"),
        (
            sha.clone(),
            json!({"expected.txt":"bad"}),
            "outside writable",
        ),
        (
            sha.clone(),
            json!({"expected.txt":null}),
            "outside writable",
        ),
        (
            sha.clone(),
            json!({"slot.txt":"\u{202e}"}),
            "hidden control characters",
        ),
        (
            sha.clone(),
            json!({"slot.txt":"CASE_ORIGINAL\n"}),
            "change nothing",
        ),
        (sha.clone(), json!({}), "change nothing"),
    ] {
        let body = json!({"version":1,"request_sha256":sha,"edits":edits});
        let err = t.proposal(SUBMIT, Some(&body.to_string()), 2);
        let text = err.as_str().unwrap();
        assert!(text.contains(next), "{text}");
    }
    // A refused answer does not use up the offer.
    let receipt = t.proposal(SUBMIT, Some(&answer.to_string()), 0);
    assert_eq!(receipt["status"], "submitted");
    t.clean();
}

#[test]
fn the_same_answer_can_be_repeated_another_way() {
    let t = Lab::new();
    let answer = t.candidate("CASE_CORRECT\n");
    let body = answer.to_string();
    let mcp = [SUBMIT, &["--mcp"]].concat();
    let first = t.proposal(&mcp, Some(&body), 0);
    assert_eq!(first["replayed"], false);
    let row = t.row();
    assert_eq!(row["source"], "mcp");
    // The reply was lost, so the operator hands in the same answer.
    assert_eq!(row, t.proposal(SUBMIT, Some(&body), 0));
    let again = t.proposal(&mcp, Some(&body), 0);
    assert_eq!(again["replayed"], true);
    assert_eq!(again["submission_sha256"], first["submission_sha256"]);
    let other = json!({"version":1,"request_sha256":answer["request_sha256"],
        "edits":{"slot.txt":"CASE_WRONG\n"}});
    let err = t.proposal(SUBMIT, Some(&other.to_string()), 2);
    let text = err.as_str().unwrap();
    assert!(text.contains("the first answer counts"), "{text}");
    assert!(text.contains("use a new ID"), "{text}");
    assert_eq!(row, t.row());
    let review = t.get(REVIEW);
    let pin = review["review_sha256"].as_str().unwrap();
    assert_eq!(t.with_pin("verify", pin, 0)["status"], "verified");
    let after = t.proposal(&mcp, Some(&body), 0);
    assert_eq!(after["replayed"], true);
    assert_eq!(after["status"], "verified");
    t.clean();
}

#[test]
fn an_answered_request_is_not_handed_out_again() {
    let t = Lab::new();
    let body = t.candidate("CASE_WRONG\n").to_string();
    let receipt = t.proposal(SUBMIT, Some(&body), 0);
    let assert_answered = || {
        let err = t.proposal(READ, None, 2);
        let text = err.as_str().unwrap();
        assert!(text.contains("already has an answer"), "{text}");
    };
    assert_answered();
    // The same answer can still be repeated after a lost reply.
    assert_eq!(receipt, t.proposal(SUBMIT, Some(&body), 0));
    let review = t.get(REVIEW);
    let pin = review["review_sha256"].as_str().unwrap();
    assert_eq!(t.with_pin("verify", pin, 1)["status"], "failed");
    assert_answered();
    t.clean();
}

#[test]
fn a_rejected_candidate_never_creates_a_verified_patch_or_a_second_attempt() {
    let t = Lab::new();
    let review = t.stage("CASE_WRONG\n");
    let pin = review["review_sha256"].as_str().unwrap();
    assert_eq!(t.with_pin("verify", pin, 1)["status"], "failed");
    assert_eq!(t.proposal(REVIEW, None, 1)["status"], "failed");
    t.with_pin("verify", pin, 2);
    t.with_pin("patch", pin, 2);
    let corrected = json!({"version":1,"request_sha256":review["request_sha256"],"edits":{"slot.txt":"CASE_CORRECT\n"}});
    t.proposal(SUBMIT, Some(&corrected.to_string()), 2);
    t.clean();
}

#[test]
fn a_failed_check_says_whether_the_change_or_the_check_is_to_blame() {
    let check = |quiet: bool, other: &str| {
        let mut args = vec!["git", "diff", "--no-index"];
        args.extend(quiet.then_some("--quiet"));
        args.extend(["--", "slot.txt", other]);
        json!(args)
    };
    let tried = |change: &str, verify: Value, guard: Option<Value>| {
        let t = Lab::new();
        let path = t.path("mission.json");
        let mut mission: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        mission["verify"] = verify;
        if let Some(guard) = guard {
            mission["guards"][0]["verify"] = guard;
        }
        t.write("mission.json", mission.to_string());
        let review = t.stage(change);
        let said = t.with_pin("verify", review["review_sha256"].as_str().unwrap(), 1);
        assert_eq!(said["status"], "failed");
        // What the check printed is only for whoever ran it.
        for kept in [t.get(&["list"]), t.cmd(&["bus", "status"], None, 0)] {
            assert!(!kept.to_string().contains("CASE_"), "{kept}");
        }
        t.clean();
        said
    };
    let right = "CASE_CORRECT\n";
    let proves_nothing = tried(right, json!(["git", "--version"]), None);
    assert_eq!(proves_nothing["reason"], "passed_before");
    let why = proves_nothing["why"].as_str().unwrap();
    assert!(why.contains("passes on the old files too"), "{why}");
    assert_eq!(proves_nothing["output"], Value::Null);

    let wrong = format!("{}CASE_WRONG\n", "CASE_LINE\n".repeat(2000));
    let wrong = tried(&wrong, check(false, "expected.txt"), None);
    assert_eq!(wrong["reason"], "check_failed");
    let output = wrong["output"].as_str().unwrap();
    assert!(
        output.starts_with('…') && output.contains("CASE_WRONG"),
        "{output}"
    );
    assert!(output.chars().count() <= 2001, "{}", output.len());

    // A guard is no part of the goal. That it failed is all that is said.
    let guard = check(true, "hidden.txt");
    let guarded = tried(right, check(true, "expected.txt"), Some(guard));
    assert_eq!(guarded["reason"], "guard_failed");
    assert_eq!(guarded["output"], Value::Null);
}

#[test]
fn relabeling_a_message_or_an_agent_cannot_change_the_approved_files() {
    let t = Lab::new();
    let preview = t.get(OFFER);
    let pin = preview["offer_sha256"].as_str().unwrap();
    let commit = [OFFER, &["--expect", pin]].concat();
    t.proposal(READ, None, 2);
    t.write("slot.txt", "CASE_CHANGED\n");
    t.proposal(&commit, None, 2);
    t.write("slot.txt", "CASE_ORIGINAL\n");
    t.write("private-dependency", "PRIVATE_NEW");
    t.proposal(&commit, None, 2);
    assert!(t.get(&["list"])["proposals"].as_array().unwrap().is_empty());
    let candidate = t.candidate("CASE_CORRECT\n");
    let other = &["request", "--id", "sample", "--agent", "writer"];
    t.proposal(other, None, 2);
    let sha = candidate["request_sha256"].as_str().unwrap();
    for invalid in [
        json!({"hidden.txt":"bad"}),
        json!({"expected.txt":"bad"}),
        json!({"../slot.txt":"bad"}),
        json!({"slot.txt":"CASE_ORIGINAL\n"}),
        json!({"slot.txt":"\u{202e}"}),
        json!({}),
    ] {
        let body = json!({"version":1,"request_sha256":sha,"edits":invalid});
        t.proposal(SUBMIT, Some(&body.to_string()), 2);
    }
    let body = candidate.to_string();
    for bad in [
        body.replace("slot.txt\":", "slot.txt\":\"X\",\"slot.txt\":"),
        body.replace("\"version\":1", "\"version\":1,\"version\":1"),
        body.replace("\"version\":1", "\"version\":1,\"verify\":[\"bad\"]"),
        body.replace(sha, &"a".repeat(64)),
        format!("{body}{}", " ".repeat(256 * 1024)),
    ] {
        t.proposal(SUBMIT, Some(&bad), 2);
    }
    assert_eq!(t.row()["status"], "offered");
    t.clean();
}

#[test]
fn a_full_pool_refuses_a_preview_that_could_never_be_shared() {
    let t = Lab::new();
    let preview = |id: &str, code: i32| {
        t.proposal(
            &["offer", "mission.json", "--id", id, "--agent", "peer"],
            None,
            code,
        )
    };
    for n in 0..16 {
        let id = format!("open{n}");
        let offer = preview(&id, 0);
        let pin = offer["offer_sha256"].as_str().unwrap();
        t.get(&[
            "offer",
            "mission.json",
            "--id",
            &id,
            "--agent",
            "peer",
            "--expect",
            pin,
        ]);
    }
    preview("extra", 2);
    let row = t.row();
    let id = row["id"].as_str().unwrap();
    let pin = row["close_sha256"].as_str().unwrap();
    t.get(&["close", "--id", id, "--expect", pin]);
    assert!(preview("extra", 0)["offer_sha256"].is_string());
    t.clean();
}

#[test]
fn changed_inputs_refuse_the_request_and_a_first_answer() {
    let t = Lab::new();
    let body = t.candidate("CASE_CORRECT\n").to_string();
    for (name, original) in [
        ("slot.txt", "CASE_ORIGINAL\n"),
        ("private-dependency", "PRIVATE_SUITE"),
    ] {
        t.write(name, "CASE_CHANGED\n");
        t.proposal(READ, None, 2);
        t.proposal(SUBMIT, Some(&body), 2);
        assert_eq!(t.row()["status"], "offered");
        t.write(name, original);
        t.get(READ);
    }
    let receipt = t.proposal(SUBMIT, Some(&body), 0);
    assert_eq!(receipt["status"], "submitted");
    // Repeating a recorded answer stays safe after the patch is applied.
    t.write("slot.txt", "CASE_CORRECT\n");
    assert_eq!(receipt, t.proposal(SUBMIT, Some(&body), 0));
    t.write("slot.txt", "CASE_ORIGINAL\n");
    t.clean();
}

#[cfg(unix)]
#[test]
fn a_refused_verify_or_patch_never_starts_git() {
    use std::os::unix::fs::PermissionsExt;
    let t = Lab::new();
    // Count each git process, then hand over to the installed git.
    fs::create_dir(t.path("bin")).unwrap();
    t.write(
        "bin/git",
        r#"#!/bin/sh
echo run >> "$0.log"
PATH="${PATH#*:}"
exec git "$@"
"#,
    );
    fs::set_permissions(t.path("bin/git"), fs::Permissions::from_mode(0o755)).unwrap();
    let runs = || {
        fs::read_to_string(t.path("bin/git.log"))
            .unwrap_or_default()
            .lines()
            .count()
    };
    let review = t.stage("CASE_CORRECT\n");
    let pin = review["review_sha256"].as_str().unwrap();
    let reviewed = runs();
    assert!(reviewed > 0);
    t.with_pin("patch", pin, 2);
    assert_eq!(runs(), reviewed);
    assert_eq!(t.with_pin("verify", pin, 0)["status"], "verified");
    let verified = runs();
    assert!(verified > reviewed);
    for _ in 0..3 {
        t.with_pin("verify", pin, 2);
        // A wrong digest is refused from the record, without a new diff.
        t.with_pin("patch", &"b".repeat(64), 2);
    }
    assert_eq!(runs(), verified);
    assert_eq!(t.with_pin("patch", pin, 0)["patch"], review["patch"]);
    t.clean();
}

#[test]
fn a_member_with_an_open_proposal_names_it_before_it_changes() {
    let lab = Lab::new();
    lab.share();
    let member = json!({"version":1,"agents":[{"id":"peer","role":"reviewer","channel":"mcp",
        "provider":"custom","parent":"leader"}]});
    lab.write("members.json", member.to_string());
    let import = ["team", "import", "members.json"];
    let refused = lab.cmd(&import, None, 2);
    let refused = refused.as_str().unwrap();
    assert!(
        refused.contains("peer has the open proposal sample"),
        "{refused}"
    );
    assert!(refused.contains("proposal close --id sample"), "{refused}");
    let digest = lab.row()["close_sha256"].take();
    lab.with_pin("close", digest.as_str().unwrap(), 0);
    let preview = lab.cmd(&import, None, 0)["preview_sha256"].take();
    let expect = ["--expect", preview.as_str().unwrap()];
    let team = lab.cmd(&[&import[..], &expect].concat(), None, 0);
    let mut members = team["agents"].as_array().unwrap().iter();
    let peer = members.find(|a| a["id"] == "peer").unwrap();
    assert_eq!(peer["role"], "reviewer");
}

#[test]
fn disabling_sharing_revokes_pending_packets_even_after_reenable() {
    let t = Lab::new();
    let review = t.stage("CASE_CORRECT\n");
    for mode in ["local", "all"] {
        let rev = t.cmd(&["team", "status"], None, 0)["revision"].to_string();
        t.cmd(&["team", "sharing", mode, "--revision", &rev], None, 0);
        t.proposal(READ, None, 2);
        t.with_pin("verify", review["review_sha256"].as_str().unwrap(), 2);
        assert_eq!(t.row()["status"], "closed");
    }
    t.clean();
}

#[cfg(unix)]
#[test]
fn revoking_a_running_check_stops_the_next_command() {
    let t = Lab::new();
    let mut mission: Value =
        serde_json::from_slice(&fs::read(t.path("mission.json")).unwrap()).unwrap();
    // Pause the candidate's primary check until the coordinator revokes
    // sharing. The guard must never start, even if sharing is restored.
    mission["timeout_ms"] = json!(15000);
    mission["verify"] = json!([
        "sh",
        "-c",
        r#"cmp -s slot.txt expected.txt || exit 1
        touch "$1"
        while [ ! -f "$2" ]; do sleep .05; done"#,
        "test",
        t.path("ready"),
        t.path("resume")
    ]);
    mission["guards"][0]["verify"] = json!(["touch", t.path("guard")]);
    t.write("mission.json", mission.to_string());
    let review = t.stage("CASE_CORRECT\n");
    let pin = review["review_sha256"].as_str().unwrap();
    std::thread::scope(|scope| {
        let check = scope.spawn(|| t.with_pin("verify", pin, 2));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !t.path("ready").exists() {
            assert!(!check.is_finished() && std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        let row = t.row();
        assert_eq!(row["status"], "checking");
        t.with_pin("verify", pin, 2);
        t.with_pin("close", row["close_sha256"].as_str().unwrap(), 2);
        for mode in ["local", "all"] {
            let rev = t.cmd(&["team", "status"], None, 0)["revision"].to_string();
            t.cmd(&["team", "sharing", mode, "--revision", &rev], None, 0);
        }
        t.write("resume", "");
        check.join().unwrap();
    });
    assert!(!t.path("guard").exists());
    assert_eq!(t.row()["status"], "closed");
    t.with_pin("patch", pin, 2);
    t.clean();
}

#[test]
fn local_sharing_refuses_new_proposal_offers() {
    let t = Lab::new();
    let preview = t.get(OFFER);
    let pin = preview["offer_sha256"].as_str().unwrap();
    let rev = t.cmd(&["team", "status"], None, 0)["revision"].to_string();
    t.cmd(&["team", "sharing", "local", "--revision", &rev], None, 0);
    let err = t.proposal(OFFER, None, 2);
    assert!(
        err.as_str().unwrap().contains("enable team sharing"),
        "{err}"
    );
    t.proposal(&[OFFER, &["--expect", pin]].concat(), None, 2);
    assert!(t.get(&["list"])["proposals"].as_array().unwrap().is_empty());
    t.clean();
}

#[test]
fn an_mcp_answer_over_64_kib_is_refused() {
    let t = Lab::new();
    let body = t.candidate("CASE_CORRECT\n").to_string();
    let oversized = format!("{body}{}", " ".repeat(64 * 1024));
    let mcp = [SUBMIT, &["--mcp"]].concat();
    let err = t.proposal(&mcp, Some(&oversized), 2);
    let text = err.as_str().unwrap();
    assert!(text.contains("submission exceeds 64 KiB"), "{text}");
    assert_eq!(t.row()["status"], "offered");
    assert_eq!(
        t.proposal(SUBMIT, Some(&oversized), 0)["status"],
        "submitted"
    );
    t.clean();
}

#[cfg(unix)]
#[test]
fn a_malformed_verify_digest_never_starts_git() {
    use std::os::unix::fs::PermissionsExt;
    let t = Lab::new();
    fs::create_dir(t.path("bin")).unwrap();
    t.write(
        "bin/git",
        r#"#!/bin/sh
echo run >> "$0.log"
PATH="${PATH#*:}"
exec git "$@"
"#,
    );
    fs::set_permissions(t.path("bin/git"), fs::Permissions::from_mode(0o755)).unwrap();
    let runs = || {
        fs::read_to_string(t.path("bin/git.log"))
            .unwrap_or_default()
            .lines()
            .count()
    };
    let review = t.stage("CASE_CORRECT\n");
    let reviewed = runs();
    assert!(reviewed > 0);
    for bad in ["", "REVIEW_SHA256", &"A".repeat(64)] {
        t.with_pin("verify", bad, 2);
    }
    assert_eq!(runs(), reviewed);
    let pin = review["review_sha256"].as_str().unwrap();
    assert_eq!(t.with_pin("verify", pin, 0)["status"], "verified");
    t.clean();
}

#[test]
fn an_open_proposal_does_not_keep_a_second_copy_of_shared_sources() {
    let t = Lab::new();
    t.write("context.txt", "x".repeat(128 * 1024));
    let mut mission: Value =
        serde_json::from_slice(&fs::read(t.path("mission.json")).unwrap()).unwrap();
    mission["files"] = json!(["slot.txt", "expected.txt", "context.txt"]);
    t.write("mission.json", mission.to_string());
    let preview = t.get(OFFER);
    let pin = preview["offer_sha256"].as_str().unwrap();
    let response = t.get(&[OFFER, &["--expect", pin]].concat());
    assert_eq!(response["status"], "offered");
    let request = t.get(READ);
    assert_eq!(request["files"].as_object().unwrap().len(), 3);
    let body = json!({"version":1,"request_sha256":request["request_sha256"],"edits":{"slot.txt":"CASE_CORRECT\n"}});
    let submitted = t.proposal(SUBMIT, Some(&body.to_string()), 0);
    assert_eq!(submitted["status"], "submitted");
    let state = fs::metadata(t.path(".spool/team").join(&t.scope).join("state.json"))
        .unwrap()
        .len();
    assert!(state * 10 < 128 * 1024, "{state}");
    t.clean();
}

#[test]
fn an_unknown_or_closed_proposal_creates_no_lock_file() {
    let t = Lab::new();
    let dir = t.path(".spool/team").join(&t.scope);
    let locks = || {
        fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with("code-"))
            .count()
    };
    let pin = "a".repeat(64);
    t.proposal(&["verify", "--id", "unknown", "--expect", &pin], None, 2);
    t.proposal(&["close", "--id", "unknown", "--expect", &pin], None, 2);
    assert_eq!(locks(), 0);
    t.clean();
}

#[test]
fn a_malformed_close_digest_creates_no_lock_file() {
    let t = Lab::new();
    t.share();
    let dir = t.path(".spool/team").join(&t.scope);
    let locks = || {
        fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with("code-"))
            .count()
    };
    for bad in ["", "CLOSE_SHA256", &"A".repeat(64)] {
        t.with_pin("close", bad, 2);
    }
    assert_eq!(locks(), 0);
    let row = t.row();
    assert_eq!(
        t.with_pin("close", row["close_sha256"].as_str().unwrap(), 0)["status"],
        "closed"
    );
    t.clean();
}

#[test]
fn a_mismatched_close_digest_creates_no_lock_file() {
    let t = Lab::new();
    t.share();
    let dir = t.path(".spool/team").join(&t.scope);
    let locks = || {
        fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with("code-"))
            .count()
    };
    t.with_pin("close", &"a".repeat(64), 2);
    assert_eq!(locks(), 0);
    let row = t.row();
    assert_eq!(
        t.with_pin("close", row["close_sha256"].as_str().unwrap(), 0)["status"],
        "closed"
    );
    t.clean();
}

#[test]
fn an_unready_verify_creates_no_lock_file() {
    let t = Lab::new();
    t.share();
    let dir = t.path(".spool/team").join(&t.scope);
    let locks = || {
        fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with("code-"))
            .count()
    };
    t.with_pin("verify", &"a".repeat(64), 2);
    assert_eq!(locks(), 0);
    t.clean();
}

#[test]
fn a_mismatched_verify_digest_creates_no_lock_file() {
    let t = Lab::new();
    let review = t.stage("CASE_CORRECT\n");
    let dir = t.path(".spool/team").join(&t.scope);
    let locks = || {
        fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with("code-"))
            .count()
    };
    t.with_pin("verify", &"a".repeat(64), 2);
    assert_eq!(locks(), 0);
    let pin = review["review_sha256"].as_str().unwrap();
    assert_eq!(t.with_pin("verify", pin, 0)["status"], "verified");
    t.clean();
}

#[test]
fn an_unready_proposal_step_says_what_to_do_next() {
    let pin = "a".repeat(64);
    let t = Lab::new();
    t.share();
    for err in [
        t.proposal(REVIEW, None, 2),
        t.with_pin("verify", &pin, 2),
        t.with_pin("patch", &pin, 2),
    ] {
        let text = err.as_str().unwrap();
        assert!(text.contains("no answer submitted yet"), "{text}");
    }
    t.clean();

    let t = Lab::new();
    let review = t.stage("CASE_CORRECT\n");
    let review_pin = review["review_sha256"].as_str().unwrap();
    let patch_early = t.with_pin("patch", review_pin, 2);
    assert!(
        patch_early
            .as_str()
            .unwrap()
            .contains("not verified yet; review and verify it first"),
        "{patch_early}"
    );
    assert_eq!(t.with_pin("verify", review_pin, 0)["status"], "verified");
    let verify_again = t.with_pin("verify", review_pin, 2);
    assert!(
        verify_again
            .as_str()
            .unwrap()
            .contains("already verified; take the patch with proposal patch"),
        "{verify_again}"
    );
    t.clean();

    let t = Lab::new();
    let review = t.stage("CASE_WRONG\n");
    let review_pin = review["review_sha256"].as_str().unwrap();
    assert_eq!(t.with_pin("verify", review_pin, 1)["status"], "failed");
    for err in [
        t.with_pin("verify", review_pin, 2),
        t.with_pin("patch", review_pin, 2),
    ] {
        let text = err.as_str().unwrap();
        assert!(
            text.contains("already failed; close it and use a new ID"),
            "{text}"
        );
    }
    t.clean();
}

#[test]
fn closing_proposals_removes_their_lock_files() {
    let t = Lab::new();
    let dir = t.path(".spool/team").join(&t.scope);
    let locks = || {
        fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with("code-"))
            .count()
    };
    for n in 0..10 {
        let id = format!("closed{n}");
        let offer = t.get(&["offer", "mission.json", "--id", &id, "--agent", "peer"]);
        let pin = offer["offer_sha256"].as_str().unwrap();
        let row = t.get(&[
            "offer",
            "mission.json",
            "--id",
            &id,
            "--agent",
            "peer",
            "--expect",
            pin,
        ]);
        let close = row["close_sha256"].as_str().unwrap();
        assert_eq!(
            t.get(&["close", "--id", &id, "--expect", close])["status"],
            "closed"
        );
    }
    assert_eq!(locks(), 0);
    t.clean();
}

#[test]
fn a_mismatched_review_digest_says_to_run_proposal_review() {
    let t = Lab::new();
    let review = t.stage("CASE_CORRECT\n");
    let pin = review["review_sha256"].as_str().unwrap();
    let wrong = "a".repeat(64);
    for bad in ["REVIEW_SHA256", wrong.as_str()] {
        let err = t.with_pin("verify", bad, 2);
        let text = err.as_str().unwrap();
        assert!(text.contains("review_sha256 does not match"), "{text}");
        assert!(text.contains("run proposal review"), "{text}");
    }
    assert_eq!(t.with_pin("verify", pin, 0)["status"], "verified");
    for bad in ["REVIEW_SHA256", wrong.as_str()] {
        let err = t.with_pin("patch", bad, 2);
        let text = err.as_str().unwrap();
        assert!(text.contains("review_sha256 does not match"), "{text}");
        assert!(text.contains("run proposal review"), "{text}");
    }
    assert_eq!(t.with_pin("patch", pin, 0)["patch"], review["patch"]);
    t.clean();
}
