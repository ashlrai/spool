//! The channel server in these tests is an in-memory fixture. Only the
//! public CLI is exercised. No Slack app, mail program or provider runs.
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

struct Workspace(tempfile::TempDir);
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}
fn route() -> Value {
    json!({"transport":"slack","workspace":"T0000000000","target":"C0000000000"})
}
impl Workspace {
    fn new() -> Self {
        let s = Self(tempfile::tempdir().unwrap());
        let pool = json!({"version":1,"groups":{"lab":{"billing":"local","slots":1,"limit":10}},
            "resources":{"worker":{"group":"lab","command":["DO_NOT_RUN"],"units":1,"context_bytes":1000}},
            "actions":{"default":{"writer":"worker"}},"default":"default"});
        fs::write(s.0.path().join("pool.json"), pool.to_string()).unwrap();
        assert_eq!(s.ok("bus status")["enabled"], false);
        assert_eq!(s.ok("bus status")["share_all"], false);
        assert!(!s.0.path().join(".spool").exists());
        s.ok("team init --share-all");
        let packet = json!({"version":1,"agents":[
            {"id":"room","role":"agent","channel":"slack","provider":"slack"},
            {"id":"assistant","role":"agent","channel":"desktop","provider":"example"}
        ]});
        fs::write(s.0.path().join("agents.json"), packet.to_string()).unwrap();
        let preview = s.ok("team import agents.json");
        s.ok(&format!(
            "team import agents.json --expect {}",
            preview["preview_sha256"].as_str().unwrap()
        ));
        s.input("bus bind --agent room", route(), true);
        s
    }
    fn ok(&self, args: &str) -> Value {
        self.input(args, Value::Null, true)
    }
    fn deny(&self, args: &str) {
        self.input(args, Value::Null, false);
    }
    fn input(&self, args: &str, data: Value, success: bool) -> Value {
        let mut c = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(self.0.path())
            .args(args.split_ascii_whitespace())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if !data.is_null() {
            c.stdin
                .take()
                .unwrap()
                .write_all(data.to_string().as_bytes())
                .unwrap()
        }
        let out = c.wait_with_output().unwrap();
        assert_eq!(out.status.success(), success, "{args} {out:?}");
        assert!(!String::from_utf8_lossy(&out.stderr).contains("PRIVATE"));
        if !success {
            assert_eq!(out.status.code(), Some(2));
            assert!(out.stdout.is_empty());
            return Value::Null;
        }
        let raw = String::from_utf8(out.stdout).unwrap();
        if [
            "bus status",
            "bus events",
            "topology",
            "team status",
            "bus deliver",
            "bus receive",
        ]
        .iter()
        .any(|p| args.starts_with(p))
        {
            for private in ["PRIVATE", "T0000000000", "C0000000000", "DO_NOT_RUN"] {
                assert!(!raw.contains(private), "{args}")
            }
        }
        serde_json::from_str(&raw).unwrap()
    }
    fn message(&self, id: &str) -> String {
        self.input(
            &format!("team send --from operator --to room --id {id}"),
            json!({"text":"PRIVATE_HANDOFF"}),
            true,
        );
        let preview = self.ok(&format!("bus preview --id {id}"));
        assert_eq!(preview["text"], "PRIVATE_HANDOFF");
        let args = format!("--id {id} --expect {}", preview["expect"].as_str().unwrap());
        self.deny(&format!("bus claim --id {id} --expect wrong"));
        assert_eq!(self.ok(&format!("bus claim {args}")), preview);
        self.deny(&format!("bus claim {args}"));
        self.deny(&format!("bus preview --id {id}"));
        args
    }

    fn relay_source(&self) -> (String, String) {
        let members = json!({"version":1,"agents":[
            {"id":"qa","role":"reviewer","parent":"leader","channel":"mcp","provider":"custom"},
            {"id":"other","role":"agent","channel":"mcp","provider":"custom"}
        ]});
        fs::write(self.0.path().join("members.json"), members.to_string()).unwrap();
        let preview = self.ok("team import members.json");
        self.ok(&format!(
            "team import members.json --expect {}",
            preview["preview_sha256"].as_str().unwrap()
        ));
        let args = self.message("thread");
        let sent = self.ok("bus pending --id thread")["submitted"].clone();
        let mut packet = route();
        packet["external_id"] = json!(format!("{sent}.123456"));
        packet["text"] = json!("PRIVATE_HANDOFF");
        self.input(&format!("bus deliver {args}"), packet.clone(), true);
        packet["thread"] = packet["external_id"].clone();
        packet["external_id"] = json!(format!("{sent}.123457"));
        packet["text"] = json!("PRIVATE_FROM_SLACK");
        let inbound = self.input(&format!("bus receive {args}"), packet, true);
        (
            preview["pool_sha256"].as_str().unwrap().into(),
            inbound["id"].as_str().unwrap().into(),
        )
    }
}

#[test]
fn relay_needs_a_pinned_shared_team_and_one_reviewed_slack_reply() {
    let s = Workspace::new();
    let (scope, source) = s.relay_source();
    let prefix = format!("bus --expect-pool {scope} relay");
    let args = format!("{prefix} --source {source} --agent qa");
    let prior = s.ok("team status");
    let preview = s.ok(&args);
    let expected = preview["expect"].as_str().unwrap();
    assert_eq!(expected.len(), 64);
    assert_eq!(
        preview,
        json!({"source":source,"root":"thread","agent":"qa","text":"PRIVATE_FROM_SLACK","expect":expected})
    );
    s.deny(&format!("bus relay --source {source} --agent qa"));
    s.deny(&args.replace(&scope, &"f".repeat(64)));
    for actor in [
        "worker",
        "operator",
        "leader",
        "assistant",
        "room",
        "missing",
    ] {
        s.deny(&format!("{prefix} --source {source} --agent {actor}"));
    }
    s.deny(&format!("{args} --expect wrong"));
    s.deny(&format!(
        "{prefix} --source {source} --agent other --expect {expected}"
    ));
    s.deny(&format!("{prefix} --source thread --agent qa"));
    assert_eq!(prior, s.ok("team status"));
    s.input(
        "team send --from room --to operator --id lookalike --reply-to thread",
        json!({"text":"PRIVATE_FROM_SLACK"}),
        true,
    );
    s.deny(&format!("{prefix} --source lookalike --agent qa"));
    let rev = s.ok("team status")["revision"].clone();
    s.ok(&format!("team sharing local --revision {rev}"));
    s.deny(&args);
    s.deny(&format!("{args} --expect {expected}"));
    assert_eq!(s.ok("team status")["messages"].as_array().unwrap().len(), 3);
    let rev = s.ok("team status")["revision"].clone();
    s.ok(&format!("team sharing all --revision {rev}"));
    s.deny(&format!("{args} --expect {expected}"));
    assert_ne!(s.ok(&args)["expect"], expected);
}

#[test]
fn relay_keeps_provenance_once_without_acknowledging_or_dispatching_the_source() {
    let s = Workspace::new();
    let (scope, source) = s.relay_source();
    let args = format!("bus --expect-pool {scope} relay --source {source} --agent qa");
    let thread_before = s.ok("bus thread --id thread");
    let original = s.ok("team inbox --agent operator")["messages"].clone();
    let preview = s.ok(&args);
    let confirm = format!("{args} --expect {}", preview["expect"].as_str().unwrap());
    let receipt = s.ok(&confirm);
    let id = receipt["id"].as_str().unwrap();
    assert!(id.starts_with("relay-") && id.len() == 54);
    assert_eq!(
        receipt,
        json!({"source":source,"root":"thread","agent":"qa","id":id,"state":"queued"})
    );
    let relay = json!({"source":source,"root":"thread","transport":"slack","untrusted":true});
    let inbox = s.ok("team inbox --agent qa");
    assert_eq!(inbox["total"], 1);
    let copy = &inbox["messages"][0];
    assert_eq!(copy["relay"], relay);
    assert_eq!(copy["text"], "PRIVATE_FROM_SLACK");
    assert_eq!(copy["from"], "operator");
    assert!(copy.get("reply_to").is_none() && copy.get("receipt").is_none());
    let status = s.ok("team status");
    let meta = status["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == id)
        .unwrap();
    assert_eq!(meta["relay"], relay);
    let outbound: Vec<_> = status["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["outbound"] == true)
        .map(|row| row["id"].as_str().unwrap())
        .collect();
    assert_eq!(outbound, ["thread"]);
    assert_eq!(
        s.ok(&format!("team read --kind message --id {id}"))["relay"],
        relay
    );
    assert!(
        s.ok("team read --kind message --id thread")
            .get("relay")
            .is_none()
    );
    assert_eq!(s.ok("team inbox --agent operator")["messages"], original);
    assert_eq!(s.ok("team inbox --agent leader")["total"], 0);
    assert_eq!(s.ok("team inbox --agent other")["total"], 0);
    assert_eq!(s.ok("bus thread --id thread"), thread_before);

    // A later route binding must not let this copy become an external draft.
    let mut second = route();
    second["target"] = json!("C1111111111");
    s.input("bus bind --agent qa", second, true);
    assert_eq!(s.ok("bus status")["outbox"], json!([]));
    s.deny(&format!("bus preview --id {id}"));
    s.deny(&format!(
        "bus claim --id {id} --expect {}",
        preview["expect"].as_str().unwrap()
    ));
    s.deny(&format!("team respond --id {id} --live"));
    s.deny(&format!("team work --agent worker --message {id} --live"));
    assert_eq!(s.ok("team recover")["restored"], 0);
    assert!(!s.0.path().join(".spool/capacity.json").exists());
    assert!(!s.0.path().join(".spool/runs").exists());
    s.ok(&format!("team ack --agent qa --id {id}"));
    let acked = s.ok("team status");
    let mut again = receipt.clone();
    again["state"] = json!("existing");
    assert_eq!(s.ok(&confirm), again);
    assert_eq!(s.ok(&args), preview);
    assert_eq!(s.ok("team status"), acked);
    assert_eq!(s.ok("team inbox --agent qa")["total"], 0);
    assert_eq!(s.ok("team inbox --agent operator")["messages"], original);
    s.ok(&format!("team ack --agent operator --id {source}"));
    let revised = json!({"version":1,"agents":[
        {"id":"qa","role":"observer","parent":"leader","channel":"mcp","provider":"custom"}
    ]});
    fs::write(s.0.path().join("role.json"), revised.to_string()).unwrap();
    let update = s.ok("team import role.json");
    s.ok(&format!(
        "team import role.json --expect {}",
        update["preview_sha256"].as_str().unwrap()
    ));
    assert_eq!(s.ok(&confirm), again);
    let other = args.replace("--agent qa", "--agent other");
    let reviewed = s.ok(&other);
    let second = s.ok(&format!(
        "{other} --expect {}",
        reviewed["expect"].as_str().unwrap()
    ));
    assert_ne!(second["id"], id);
    assert_eq!(s.ok("team inbox --agent other")["total"], 1);
}

#[test]
fn relay_survives_a_clock_that_steps_back_after_the_reply_arrived() {
    let s = Workspace::new();
    let (scope, source) = s.relay_source();
    let state =
        s.0.path()
            .join(".spool/team")
            .join(&scope)
            .join("state.json");
    let mut saved: Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
    let received = now() + 3600;
    saved["messages"][&source]["at"] = json!(received);
    fs::write(&state, saved.to_string()).unwrap();
    let args = format!("bus --expect-pool {scope} relay --source {source} --agent qa");
    let preview = s.ok(&args);
    let confirm = format!("{args} --expect {}", preview["expect"].as_str().unwrap());
    assert_eq!(s.ok(&confirm)["state"], "queued");
    let inbox = s.ok("team inbox --agent qa");
    assert_eq!(inbox["total"], 1);
    assert_eq!(inbox["messages"][0]["text"], "PRIVATE_FROM_SLACK");
    let kept: Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
    let id = inbox["messages"][0]["id"].as_str().unwrap();
    assert!(kept["messages"][id]["at"].as_u64().unwrap() >= received);
    assert_eq!(s.ok(&confirm)["state"], "existing");
    assert_eq!(s.ok("team inbox --agent qa")["total"], 1);
}

#[test]
fn a_read_position_survives_a_clock_that_steps_back_after_delivery() {
    let s = Workspace::new();
    let (scope, _) = s.relay_source();
    let state =
        s.0.path()
            .join(".spool/team")
            .join(&scope)
            .join("state.json");
    let mut saved: Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
    let sent = saved["bus"]["deliveries"]["thread"]["delivered"]
        .as_u64()
        .unwrap();
    saved["bus"]["deliveries"]["thread"]["scan"] =
        json!({"after":null,"more":false,"checked_at":sent - 10});
    fs::write(&state, saved.to_string()).unwrap();
    s.ok("team status");
    // A check long before the root existed is still damaged state.
    saved["bus"]["deliveries"]["thread"]["scan"]["checked_at"] = json!(0);
    fs::write(&state, saved.to_string()).unwrap();
    s.deny("team status");
}

#[test]
fn a_read_position_survives_a_clock_that_steps_back_after_a_reply() {
    let s = Workspace::new();
    let args = s.message("work");
    let sent = s.ok("bus pending --id work")["submitted"].as_u64().unwrap();
    let mut packet = route();
    packet["external_id"] = json!(format!("{sent}.123456"));
    packet["text"] = json!("PRIVATE_HANDOFF");
    s.input(&format!("bus deliver {args}"), packet.clone(), true);
    let reply = format!("{}.000001", sent + 20);
    packet["thread"] = packet["external_id"].clone();
    packet["external_id"] = json!(reply);
    packet["text"] = json!("PRIVATE_FROM_SLACK");
    s.input(&format!("bus receive {args}"), packet, true);
    let status = s.ok("bus status");
    let state =
        s.0.path()
            .join(".spool/team")
            .join(status["pool_sha256"].as_str().unwrap())
            .join("state.json");
    let mut saved: Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
    saved["bus"]["deliveries"]["work"]["scan"] =
        json!({"after":reply,"more":false,"checked_at":sent - 15});
    fs::write(&state, saved.to_string()).unwrap();
    s.ok("team status");
    // A position without a saved reply is still damaged state.
    saved["bus"]["deliveries"]["work"]["scan"]["after"] = json!(format!("{}.000002", sent + 20));
    fs::write(&state, saved.to_string()).unwrap();
    s.deny("team status");
}

#[test]
fn a_receipt_survives_a_clock_that_steps_back_after_the_claim() {
    let s = Workspace::new();
    let args = s.message("work");
    let status = s.ok("bus status");
    let state =
        s.0.path()
            .join(".spool/team")
            .join(status["pool_sha256"].as_str().unwrap())
            .join("state.json");
    let mut saved: Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
    let submitted = now() + 20;
    saved["bus"]["deliveries"]["work"]["submitted"] = json!(submitted);
    fs::write(&state, saved.to_string()).unwrap();
    let mut receipt = route();
    receipt["external_id"] = json!(format!("{submitted}.123456"));
    receipt["text"] = json!("PRIVATE_HANDOFF");
    for _ in 0..2 {
        s.input(&format!("bus deliver {args}"), receipt.clone(), true);
    }
    let row = s.ok("bus status")["deliveries"][0].clone();
    assert_eq!(row["state"], "delivered");
    assert!(row["at"].as_u64().unwrap() >= submitted);
    s.deny(&format!("bus claim {args}"));
}

#[test]
fn saved_receipts_and_replies_replay_after_the_clock_steps_back() {
    let s = Workspace::new();
    let args = s.message("work");
    let sent = s.ok("bus pending --id work")["submitted"].as_u64().unwrap();
    let mut packet = route();
    packet["external_id"] = json!(format!("{sent}.000001"));
    packet["text"] = json!("PRIVATE_HANDOFF");
    s.input(&format!("bus deliver {args}"), packet.clone(), true);
    packet["thread"] = packet["external_id"].clone();
    packet["external_id"] = json!(format!("{sent}.000002"));
    packet["text"] = json!("PRIVATE_INBOUND");
    let inbound = s.input(&format!("bus receive {args}"), packet, true);
    let local = inbound["id"].as_str().unwrap().to_owned();
    let status = s.ok("bus status");
    let state =
        s.0.path()
            .join(".spool/team")
            .join(status["pool_sha256"].as_str().unwrap())
            .join("state.json");
    let mut saved: Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
    let future = now() + 3600;
    let root_ts = format!("{future}.000001");
    let reply_ts = format!("{future}.000002");
    let delivery = &mut saved["bus"]["deliveries"]["work"];
    delivery["submitted"] = json!(future);
    delivery["delivered"] = json!(future);
    delivery["external_id"] = json!(root_ts);
    delivery["received"] = json!({reply_ts.clone(): local});
    fs::write(&state, saved.to_string()).unwrap();
    let mut receipt = route();
    receipt["external_id"] = json!(root_ts);
    receipt["text"] = json!("PRIVATE_HANDOFF");
    let delivered = s.input(&format!("bus deliver {args}"), receipt.clone(), true);
    assert_eq!(delivered["state"], "delivered");
    receipt["thread"] = json!(root_ts);
    receipt["external_id"] = json!(reply_ts);
    receipt["text"] = json!("PRIVATE_INBOUND");
    assert_eq!(
        s.input(&format!("bus receive {args}"), receipt.clone(), true),
        inbound
    );
    // A new, unrecorded reply from far in the future is still rejected.
    receipt["external_id"] = json!(format!("{future}.000003"));
    s.input(&format!("bus receive {args}"), receipt, false);
}

#[test]
fn a_claim_survives_a_clock_that_steps_back_after_sending() {
    let s = Workspace::new();
    s.input(
        "team send --from operator --to room --id work",
        json!({"text":"PRIVATE_HANDOFF"}),
        true,
    );
    let status = s.ok("bus status");
    let state =
        s.0.path()
            .join(".spool/team")
            .join(status["pool_sha256"].as_str().unwrap())
            .join("state.json");
    let mut saved: Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
    let sent = now() + 20;
    saved["messages"]["work"]["at"] = json!(sent);
    fs::write(&state, saved.to_string()).unwrap();
    let preview = s.ok("bus preview --id work");
    let args = format!("--id work --expect {}", preview["expect"].as_str().unwrap());
    assert_eq!(s.ok(&format!("bus claim {args}")), preview);
    let pending = s.ok("bus pending --id work");
    assert!(pending["submitted"].as_u64().unwrap() >= sent);
    let row = s.ok("bus status")["deliveries"][0].clone();
    assert_eq!(row["state"], "submitted");
    assert!(row["at"].as_u64().unwrap() >= sent);
}

#[test]
fn relay_says_when_an_outdated_approval_was_already_relayed() {
    let s = Workspace::new();
    let (scope, source) = s.relay_source();
    let args = format!("bus --expect-pool {scope} relay --source {source} --agent qa");
    let old = s.ok(&args)["expect"].as_str().unwrap().to_owned();
    s.input(
        "team send --from operator --to other --id unrelated",
        json!({"text":"PRIVATE_ORDINARY"}),
        true,
    );
    let new = s.ok(&args)["expect"].as_str().unwrap().to_owned();
    assert_ne!(old, new);
    assert_eq!(s.ok(&format!("{args} --expect {new}"))["state"], "queued");
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(s.0.path())
        .args(format!("{args} --expect {old}").split_ascii_whitespace())
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("already relayed"), "{stderr}");
    assert_eq!(s.ok("team inbox --agent qa")["total"], 1);
}

#[test]
fn relay_names_the_existing_copy_when_an_outdated_approval_fails() {
    let s = Workspace::new();
    let (scope, source) = s.relay_source();
    let args = format!("bus --expect-pool {scope} relay --source {source} --agent qa");
    let old = s.ok(&args)["expect"].as_str().unwrap().to_owned();
    s.input(
        "team send --from operator --to other --id unrelated",
        json!({"text":"PRIVATE_ORDINARY"}),
        true,
    );
    let new = s.ok(&args)["expect"].as_str().unwrap().to_owned();
    let receipt = s.ok(&format!("{args} --expect {new}"));
    let id = receipt["id"].as_str().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(s.0.path())
        .args(format!("{args} --expect {old}").split_ascii_whitespace())
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&out.stderr);
    let message = format!(
        "this Slack reply was already relayed to qa as {id} under another approval, see team read --kind message --id {id}"
    );
    assert!(stderr.contains(&message), "{stderr}");
    assert_eq!(
        s.ok(&format!("team read --kind message --id {id}"))["text"],
        "PRIVATE_FROM_SLACK"
    );
}

#[test]
fn relay_says_how_to_review_again_after_the_team_changed() {
    let s = Workspace::new();
    let (scope, source) = s.relay_source();
    let args = format!("bus --expect-pool {scope} relay --source {source} --agent qa");
    let old = s.ok(&args)["expect"].as_str().unwrap().to_owned();
    s.input(
        "team send --from operator --to other --id unrelated",
        json!({"text":"PRIVATE_ORDINARY"}),
        true,
    );
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(s.0.path())
        .args(format!("{args} --expect {old}").split_ascii_whitespace())
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("review this Slack reply again by running this without --expect"),
        "{stderr}"
    );
    assert_eq!(s.ok("team inbox --agent qa")["total"], 0);
    // Following the message gives an approval that works.
    let new = s.ok(&args)["expect"].as_str().unwrap().to_owned();
    assert_eq!(s.ok(&format!("{args} --expect {new}"))["state"], "queued");
    assert_eq!(s.ok("team inbox --agent qa")["total"], 1);
}

#[test]
fn relay_names_a_member_that_cannot_take_it_and_says_what_to_pick() {
    let s = Workspace::new();
    let (scope, source) = s.relay_source();
    for agent in ["leader", "assistant"] {
        let args = format!("bus --expect-pool {scope} relay --source {source} --agent {agent}");
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(s.0.path())
            .args(args.split_ascii_whitespace())
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&out.stderr);
        let message = format!(
            "{agent} cannot take relays, pick or import another mcp member without a worker"
        );
        assert!(stderr.contains(&message), "{stderr}");
    }
}

#[test]
fn relay_names_a_source_that_is_not_a_slack_reply_and_says_where_to_look() {
    let s = Workspace::new();
    let (scope, _) = s.relay_source();
    for source in ["thread", "missing"] {
        let args = format!("bus --expect-pool {scope} relay --source {source} --agent qa");
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(s.0.path())
            .args(args.split_ascii_whitespace())
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&out.stderr);
        let message =
            format!("{source} is not a confirmed Slack reply, see team inbox --agent operator");
        assert!(stderr.contains(&message), "{stderr}");
    }
    assert_eq!(s.ok("team inbox --agent qa")["total"], 0);
}

#[test]
fn relay_names_an_unknown_member_and_says_where_to_look() {
    let s = Workspace::new();
    let (scope, source) = s.relay_source();
    let args = format!("bus --expect-pool {scope} relay --source {source} --agent qz");
    for args in [args.clone(), format!("{args} --expect old")] {
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(s.0.path())
            .args(args.split_ascii_whitespace())
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("qz is not a team member, see team status"),
            "{stderr}"
        );
    }
    assert_eq!(s.ok("team inbox --agent qa")["total"], 0);
}

#[test]
fn relay_rejects_reserved_names_and_damaged_source_or_copy() {
    let s = Workspace::new();
    let (scope, source) = s.relay_source();
    let args = format!("bus --expect-pool {scope} relay --source {source} --agent qa");
    let forged = format!("relay-{}", "a".repeat(48));
    s.input(
        &format!("team send --from operator --to qa --id {forged}"),
        json!({"text":"PRIVATE_FALSE"}),
        false,
    );
    s.input(
        "team send --from operator --to qa --id relay-notes",
        json!({"text":"PRIVATE_ORDINARY"}),
        true,
    );
    let preview = s.ok(&args);
    let confirm = format!("{args} --expect {}", preview["expect"].as_str().unwrap());
    let copy = s.ok(&confirm);
    let id = copy["id"].as_str().unwrap();
    s.input(
        &format!("team send --from operator --to qa --id {id}"),
        json!({"text":"PRIVATE_FROM_SLACK"}),
        false,
    );
    let state =
        s.0.path()
            .join(".spool/team")
            .join(&scope)
            .join("state.json");
    let saved: Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
    for (field, bad) in [
        ("relay", Value::Null),
        ("text", json!("PRIVATE_ALTERED")),
        ("to", json!("other")),
        (
            "relay",
            json!({"source":source,"root":"wrong","reviewed_revision":1}),
        ),
    ] {
        let mut v = saved.clone();
        v["messages"][id][field] = bad;
        fs::write(&state, v.to_string()).unwrap();
        s.deny("team inbox --agent qa");
        s.deny(&confirm);
    }
    let mut altered = saved.clone();
    altered["messages"][&source]["text"] = json!("PRIVATE_CHANGED");
    fs::write(&state, altered.to_string()).unwrap();
    s.deny("team status");
    altered["messages"][id]["text"] = json!("PRIVATE_CHANGED");
    fs::write(&state, altered.to_string()).unwrap();
    s.deny("team status");
    let mut moved = saved;
    moved["bus"]["deliveries"]["thread"]["external_id"] = json!("1000000000.100001");
    fs::write(&state, moved.to_string()).unwrap();
    s.deny("team status");
}

#[test]
fn a_reply_cannot_hide_bidirectional_controls_in_operator_output() {
    let s = Workspace::new();
    let args = s.message("work");
    let sent = s.ok("bus pending --id work")["submitted"].clone();
    let mut packet = route();
    packet["external_id"] = json!(format!("{sent}.000001"));
    packet["text"] = json!("PRIVATE_HANDOFF");
    s.input(&format!("bus deliver {args}"), packet.clone(), true);
    packet["thread"] = packet["external_id"].clone();
    packet["external_id"] = json!(format!("{sent}.000002"));
    packet["text"] = json!("PRIVATE_\u{202e}INBOUND");
    s.input(&format!("bus receive {args}"), packet.clone(), false);
    assert_eq!(s.ok("team inbox --agent operator")["total"], 0);
    packet["text"] = json!("PRIVATE_INBOUND");
    let inbound = s.input(&format!("bus receive {args}"), packet, true);
    assert_eq!(inbound["state"], "received");
    assert_eq!(s.ok("team inbox --agent operator")["total"], 1);
}

#[test]
fn service_receipt_thread_and_local_ack_are_independent_idempotent_events() {
    let s = Workspace::new();
    let args = s.message("work");
    let pending = s.ok("bus pending --id work");
    let stamp = format!("{}.123456", pending["submitted"]);
    let state = || s.ok("bus status")["deliveries"][0]["state"].clone();
    assert_eq!(s.ok("bus status")["share_all"], true);
    assert_eq!(s.ok("bus status")["deliveries"][0]["replies"], 0);
    assert_eq!(state(), "submitted");
    let mut observed = route();
    observed["external_id"] = json!(stamp);
    observed["text"] = json!("PRIVATE_HANDOFF");
    for (key, wrong) in [
        ("workspace", "T1111111111"),
        ("target", "C2222222222"),
        ("external_id", "1000000000.000000"),
        ("text", "PRIVATE_CHANGED"),
    ] {
        let mut bad = observed.clone();
        bad[key] = json!(wrong);
        s.input(&format!("bus deliver {args}"), bad, false);
        assert_eq!(state(), "submitted");
    }
    s.input(&format!("bus receive {args}"), observed.clone(), false);
    s.deny("bus thread --id work");
    for _ in 0..2 {
        s.input(&format!("bus deliver {args}"), observed.clone(), true);
    }
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(s.0.path())
        .args(["bus", "pending", "--id", "work"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&out.stderr);
    let message = "delivery already confirmed, read its thread with bus thread --id work";
    assert!(stderr.contains(message), "{stderr}");
    assert_eq!(state(), "delivered");
    assert_eq!(s.ok("bus thread --id work")["external_id"], stamp);
    observed["external_id"] = json!(format!("{}.654321", pending["submitted"]));
    observed["text"] = json!("PRIVATE_INBOUND");
    observed["thread"] = json!("1000000000.000001");
    s.input(&format!("bus receive {args}"), observed.clone(), false);
    observed["thread"] = json!(stamp);
    for wrong in [
        format!("{}.123455", pending["submitted"]),
        format!("{}.000000", now() + 3600),
    ] {
        let mut invalid = observed.clone();
        invalid["external_id"] = json!(wrong);
        s.input(&format!("bus receive {args}"), invalid, false);
    }
    let first = s.input(&format!("bus receive {args}"), observed.clone(), true);
    assert_eq!(
        first,
        s.input(&format!("bus receive {args}"), observed.clone(), true)
    );
    observed["text"] = json!("PRIVATE_CHANGED");
    s.input(&format!("bus receive {args}"), observed, false);
    let mail = s.ok("team inbox --agent operator");
    assert_eq!(s.ok("bus status")["deliveries"][0]["replies"], 1);
    assert_eq!(mail["total"], 1);
    assert_eq!(mail["messages"][0]["text"], "PRIVATE_INBOUND");
    assert_eq!(state(), "delivered");
    s.ok("team ack --agent room --id work");
    assert_eq!(state(), "acknowledged");
    let stream = s.ok("bus events");
    assert_eq!(
        stream["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "route_bound")
            .count(),
        1,
        "a receipt refresh must not create a second connection"
    );
    for kind in [
        "queued",
        "submitted",
        "delivered",
        "received",
        "acknowledged",
    ] {
        assert_eq!(
            stream["events"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["kind"] == kind)
                .count(),
            1
        );
    }
    assert!(!s.0.path().join(".spool/capacity.json").exists());
}

#[test]
fn a_binding_cannot_be_reassigned_and_a_second_bridge_cannot_replay_a_claim() {
    let s = Workspace::new();
    let head = s.ok("bus status")["head"].clone();
    s.input("bus bind --agent room", route(), true);
    assert_eq!(s.ok("bus status")["head"], head);
    let mut other = route();
    other["target"] = json!("C1111111111");
    s.input("bus bind --agent room", other, false);
    for id in ["operator", "leader", "worker"] {
        s.input(&format!("bus bind --agent {id}"), route(), false);
    }
    // Nobody reads the mailbox of a channel, so what could never be posted there is not taken.
    s.input(
        "team send --from worker --to room --id uncontrolled",
        json!({"text":"PRIVATE_POST"}),
        false,
    );
    assert_eq!(s.ok("team inbox --agent room")["total"], 0);
    s.input(
        "team send --from operator --to room --id inbound-forged",
        json!({"text":"PRIVATE_POST"}),
        false,
    );
    let args = s.message("one");
    s.deny(&format!("bus claim {args}"));
    let rev = s.ok("team status")["revision"].clone();
    s.ok(&format!("team sharing local --revision {rev}"));
    s.deny("bus pending --id one");
    s.deny("bus --expect-pool wrong status");
}

#[test]
fn events_report_a_missing_network_state_file_clearly() {
    let s = Workspace::new();
    let scope = s.ok("bus status")["pool_sha256"]
        .as_str()
        .unwrap()
        .to_owned();
    let state =
        s.0.path()
            .join(".spool/team")
            .join(&scope)
            .join("state.json");
    fs::remove_file(&state).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(s.0.path())
        .args(["bus", "events"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("network state file is missing"), "{stderr}");
}

#[test]
fn network_pages_are_contiguous_and_do_not_implicitly_acknowledge_mail() {
    let s = Workspace::new();
    s.message("activity");
    let all = s.ok("bus events");
    let mut after = 0;
    let mut events = vec![];
    loop {
        let args = format!("bus events --after {after} --limit 2");
        let page = s.ok(&args);
        assert_eq!(s.ok(&args), page);
        for item in page["events"].as_array().unwrap() {
            events.push(item.clone());
        }
        after = page["next"].as_u64().unwrap();
        if page["more"] == false {
            break;
        }
    }
    assert_eq!(all["events"], json!(events));
    assert_eq!(all["head"], after);
    assert_eq!(s.ok("team inbox --agent room")["total"], 1);
    assert!(
        s.ok(&format!("bus events --after {after}"))["events"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    s.deny("bus events --after 999999999");
    s.deny("bus events --limit 513");
}

#[test]
fn hosted_compute_requires_a_fresh_bounded_observation_and_is_never_a_new_worker() {
    let s = Workspace::new();
    s.ok("bus device --agent assistant --host local");
    let row = s.ok("bus device --agent assistant --hosted linux");
    assert_eq!(row["devices"].as_array().unwrap().len(), 2);
    assert!(
        row["devices"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["state"] == "reported")
    );
    let sample = json!({"version":1,"platform":"linux","observed_at":now(),"sample_ms":100,"cpu_threads":8,
        "cpu_busy_bps":1,"ram_total_bytes":8192,"pressure":"normal","memory_pressure":"normal",
        "disk_free_bytes":128,"disk_total_bytes":256});
    let args = "bus device --agent assistant --measurement";
    for (field, n) in [
        ("observed_at", 1),
        ("ram_total_bytes", 0),
        ("cpu_busy_bps", 10001),
        ("disk_free_bytes", 512),
    ] {
        let mut bad = sample.clone();
        bad[field] = json!(n);
        s.input(args, bad, false);
    }
    let measured = s.input(args, sample, true);
    assert!(
        measured["devices"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["state"] == "observed" && d["cpu_threads"] == 8)
    );
    let map = s.ok("topology");
    assert_eq!(
        map["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|n| n["kind"] == "worker")
            .count(),
        1
    );
    s.deny("bus device --agent assistant --host unapproved");
}

#[test]
fn a_fresh_measurement_taken_before_the_link_replaces_the_report() {
    let s = Workspace::new();
    let at = now();
    s.ok("bus device --agent assistant --hosted linux");
    let mut sample = json!({"version":1,"platform":"linux","observed_at":at - 5,"sample_ms":100,"cpu_threads":8,
        "cpu_busy_bps":1,"ram_total_bytes":8192,"pressure":"normal","memory_pressure":"normal",
        "disk_free_bytes":128,"disk_total_bytes":256});
    let args = "bus device --agent assistant --measurement";
    let measured = s.input(args, sample.clone(), true);
    assert_eq!(measured["devices"].as_array().unwrap().len(), 1);
    assert_eq!(measured["devices"][0]["state"], "observed");
    assert_eq!(measured["devices"][0]["observed_at"], at - 5);
    // An older sample still cannot replace a newer one.
    sample["observed_at"] = json!(at - 6);
    s.input(args, sample, false);
    assert_eq!(s.ok("bus status")["devices"][0]["observed_at"], at - 5);
}

#[test]
fn a_fresh_measurement_replaces_one_from_a_clock_that_ran_ahead() {
    let s = Workspace::new();
    let at = now();
    let mut sample = json!({"version":1,"platform":"linux","observed_at":at - 5,"sample_ms":100,"cpu_threads":8,
        "cpu_busy_bps":1,"ram_total_bytes":8192,"pressure":"normal","memory_pressure":"normal",
        "disk_free_bytes":128,"disk_total_bytes":256});
    let args = "bus device --agent assistant --measurement";
    let status = s.input(args, sample.clone(), true);
    let state =
        s.0.path()
            .join(".spool/team")
            .join(status["pool_sha256"].as_str().unwrap())
            .join("state.json");
    let mut saved: Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
    let device = &mut saved["bus"]["devices"]["assistant:hosted"];
    device["observed_at"] = json!(at + 3600);
    device["sample"]["observed_at"] = json!(at + 3600);
    fs::write(&state, saved.to_string()).unwrap();
    let measured = s.input(args, sample.clone(), true);
    assert_eq!(measured["devices"].as_array().unwrap().len(), 1);
    assert_eq!(measured["devices"][0]["state"], "observed");
    assert_eq!(measured["devices"][0]["observed_at"], at - 5);
    // An older sample still cannot replace a fresh one.
    sample["observed_at"] = json!(at - 6);
    s.input(args, sample, false);
}

#[test]
fn a_refused_measurement_says_how_to_get_a_usable_one() {
    let s = Workspace::new();
    let sample = json!({"version":1,"platform":"linux","observed_at":now(),"sample_ms":100,"cpu_threads":8,
        "cpu_busy_bps":1,"ram_total_bytes":8192,"pressure":"normal","memory_pressure":"normal",
        "disk_free_bytes":128,"disk_total_bytes":256});
    let file = s.0.path().join("sample.json");
    for (field, n, message) in [
        (
            "observed_at",
            now() - 3600,
            "stale computer receipt, run adapters/compute.py there again",
        ),
        (
            "cpu_busy_bps",
            10001,
            "invalid computer receipt, pass on what adapters/compute.py prints",
        ),
    ] {
        let mut bad = sample.clone();
        bad[field] = json!(n);
        fs::write(&file, bad.to_string()).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(s.0.path())
            .args(["bus", "device", "--agent", "assistant", "--measurement"])
            .stdin(fs::File::open(&file).unwrap())
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains(message), "{stderr}");
    }
    assert_eq!(s.ok("bus status")["devices"], json!([]));
}

#[test]
fn a_later_operating_system_report_keeps_the_hardware_sample() {
    let s = Workspace::new();
    s.ok("bus device --agent assistant --hosted linux");
    let sample = json!({"version":1,"platform":"linux","observed_at":now(),"sample_ms":100,"cpu_threads":8,
        "cpu_busy_bps":1,"ram_total_bytes":8192,"pressure":"normal","memory_pressure":"normal",
        "disk_free_bytes":128,"disk_total_bytes":256});
    let args = "bus device --agent assistant --measurement";
    let mut sample = sample;
    sample["spool"] = json!("0.2.0 or so");
    s.input(args, sample.clone(), false);
    sample["spool"] = json!("0.2.0");
    let measured = s.input(args, sample, true);
    assert_eq!(measured["devices"][0]["state"], "observed");
    // It keeps itself current, so all there is to see is what it said.
    let computers = s.ok("upkeep status")["spool"]["computers"].take();
    assert_eq!(computers[1]["id"], "assistant · hosted");
    assert!(
        computers[1]["has"]
            .as_str()
            .unwrap()
            .starts_with("Spool 0.2.0, as it said ")
    );
    let again = s.ok("bus device --agent assistant --hosted macos");
    assert_eq!(again["head"], measured["head"]);
    assert_eq!(again["devices"].as_array().unwrap().len(), 1);
    assert_eq!(again["devices"][0]["state"], "observed");
    assert_eq!(again["devices"][0]["platform"], "linux");
    assert_eq!(again["devices"][0]["cpu_threads"], 8);
    assert_eq!(again["devices"][0]["ram_total_bytes"], 8192);
    assert_eq!(
        again["devices"][0]["observed_at"],
        measured["devices"][0]["observed_at"]
    );
}

#[test]
fn a_later_report_replaces_a_sample_from_long_ago_of_another_system() {
    let s = Workspace::new();
    let sample = json!({"version":1,"platform":"linux","observed_at":now(),"sample_ms":100,"cpu_threads":8,
        "cpu_busy_bps":1,"ram_total_bytes":8192,"pressure":"normal","memory_pressure":"normal",
        "disk_free_bytes":128,"disk_total_bytes":256});
    let status = s.input("bus device --agent assistant --measurement", sample, true);
    s.ok("bus share --owner assistant --agent room");
    let state = s.0.path().join(".spool/team");
    let state = state.join(status["pool_sha256"].as_str().unwrap());
    let state = state.join("state.json");
    let mut saved: Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
    let device = &mut saved["bus"]["devices"]["assistant:hosted"];
    let old = now() - 30 * 86_400;
    (device["observed_at"], device["sample"]["observed_at"]) = (json!(old), json!(old));
    fs::write(&state, saved.to_string()).unwrap();
    let same = s.ok("bus device --agent assistant --hosted linux")["devices"][0].take();
    assert_eq!(
        (&same["state"], &same["cpu_threads"]),
        (&json!("stale"), &json!(8))
    );
    let other = s.ok("bus device --agent assistant --hosted windows")["devices"][0].take();
    let seen = [&other["state"], &other["platform"], &other["cpu_threads"]];
    assert_eq!(seen, [&json!("reported"), &json!("windows"), &Value::Null]);
    assert_eq!(other["shared_by"], json!(["room"]));
}

#[test]
fn a_computer_that_was_recorded_by_mistake_can_be_removed() {
    let s = Workspace::new();
    s.ok("bus device --agent assistant,room --host local");
    let head = s.ok("bus device --agent assistant --hosted linux")["head"].take();
    let left = s.ok("bus device --agent assistant,room --host local --remove");
    let rows = left["devices"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{left}");
    assert_eq!(rows[0]["kind"], "hosted");
    // Somebody who looked before that has to look again.
    s.deny(&format!(
        "bus device --expect-head {head} --agent assistant --remove"
    ));
    s.deny("bus device --agent room --remove");
    s.deny("bus device --agent assistant --hosted linux --remove");
    let left = s.ok("bus device --agent assistant --remove");
    assert_eq!(left["devices"], json!([]));
}

#[test]
fn reviewed_links_cannot_overwrite_new_device_or_team_activity() {
    let s = Workspace::new();
    let initial = s.ok("bus status");
    let scope = initial["pool_sha256"].as_str().unwrap();
    let head = &initial["head"];
    let link = format!("bus --expect-pool {scope} device --expect-head {head}");
    let linked = s.ok(&format!("{link} --agent assistant --hosted linux"));
    s.deny(&format!("{link} --agent worker --host local"));
    let share = format!(
        "bus --expect-pool {scope} share --owner assistant --expect-head {}",
        linked["head"]
    );
    let changed = s.ok(&format!("{share} --agent worker"));
    s.deny(&format!("{share} --agent room"));
    s.deny(&format!("{share} --clear"));
    let status = s.ok("bus status");
    assert_eq!(status["head"], changed["head"]);
    assert_eq!(status["devices"].as_array().unwrap().len(), 1);
    assert_eq!(status["devices"][0]["shared_by"], json!(["worker"]));

    let clear = format!(
        "bus share --owner assistant --clear --expect-head {}",
        status["head"]
    );
    s.input(
        "team send --from operator --to worker --id pending",
        json!({"text":"test"}),
        true,
    );
    s.deny(&clear);
    let latest = s.ok("bus status");
    let done = s.ok(&format!(
        "bus share --owner assistant --clear --expect-head {}",
        latest["head"]
    ));
    assert!(done["devices"][0].get("shared_by").is_none());
}

#[test]
fn sharing_computers_counts_physical_hosts_once_and_preserves_readings() {
    let s = Workspace::new();
    s.deny("bus share --owner assistant --agent room");
    s.ok("bus device --agent assistant,room --host local");
    s.ok("bus device --agent assistant --hosted linux");
    let v = s.ok("bus share --owner assistant --agent worker,room");
    assert_eq!(v["devices"].as_array().unwrap().len(), 2);
    let surface = |v: &Value, kind: &str| {
        v["devices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["kind"] == kind)
            .unwrap()
            .clone()
    };
    assert_eq!(
        surface(&v, "hosted")["shared_by"],
        json!(["room", "worker"])
    );
    assert_eq!(surface(&v, "connected")["shared_by"], json!(["room"]));
    assert_eq!(
        s.ok("bus share --owner assistant --agent room,worker")["head"],
        v["head"]
    );
    s.deny("bus share --owner assistant --agent assistant");
    s.deny("bus share --owner assistant --agent room,room");
    s.deny("bus share --owner assistant --agent stranger");
    let measured=s.input("bus device --agent assistant --measurement",json!({"version":1,"platform":"linux",
        "observed_at":now(),"sample_ms":100,"cpu_threads":8,"cpu_busy_bps":2753,"ram_total_bytes":8192,
        "ram_available_bytes":4100,"pressure":"normal","memory_pressure":"normal",
        "swap_used_bytes":8,"swap_total_bytes":128,"disk_free_bytes":128,"disk_total_bytes":256}),true);
    let device = surface(&measured, "hosted");
    assert_eq!(device["state"], "observed");
    assert_eq!(device["shared_by"], json!(["room", "worker"]));
    assert_eq!(device["cpu_busy_bps"], 2753);
    assert_eq!(device["swap_used_bytes"], 8);
    assert_eq!(device["ram_available_bytes"], 4100);
    let topology = s.ok("topology --focus computer:agent:assistant");
    let edges = topology["edges"].as_array().unwrap();
    assert_eq!(
        edges
            .iter()
            .filter(|e| e["relation"] == "shares_computer")
            .count(),
        2
    );
    let after = s.ok("bus share --owner assistant --clear");
    assert!(surface(&after, "hosted").get("shared_by").is_none());
    assert_eq!(surface(&after, "hosted")["cpu_threads"], 8);
    assert_eq!(surface(&after, "connected")["shared_by"], json!(["room"]));
    assert!(!s.0.path().join(".spool/capacity.json").exists());
}

#[test]
fn a_thread_answer_requires_an_inbound_receipt_separate_approval_and_exact_readback() {
    let s = Workspace::new();
    let root_args = s.message("root");
    let root_info = s.ok("bus pending --id root");
    let mut msg = route();
    let root_ts = format!("{}.000001", root_info["submitted"]);
    msg["external_id"] = json!(root_ts);
    msg["text"] = json!("PRIVATE_HANDOFF");
    s.input(&format!("bus deliver {root_args}"), msg.clone(), true);
    // A local participant cannot make a routable response by claiming to be the room.
    s.input(
        "team send --from room --to operator --id local --reply-to root",
        json!({"text":"PRIVATE_LOCAL"}),
        true,
    );
    s.input(
        "team send --from operator --to room --id answer-local --reply-to local",
        json!({"text":"PRIVATE_RESPONSE"}),
        false,
    );
    assert_eq!(s.ok("bus status")["outbox"], json!([]));

    msg["thread"] = json!(root_ts);
    msg["external_id"] = json!(format!("{}.000002", root_info["submitted"]));
    msg["text"] = json!("PRIVATE_INBOUND");
    let inbound = s.input(&format!("bus receive {root_args}"), msg.clone(), true);
    let send = format!(
        "team send --from operator --to room --id answer --reply-to {}",
        inbound["id"].as_str().unwrap()
    );
    s.input(&send, json!({"text":"PRIVATE_RESPONSE"}), true);
    let status = s.ok("bus status");
    assert_eq!(status["routes"][0]["awaiting_review"], 1);
    assert_eq!(
        status["outbox"],
        json!([{"id":"answer","agent":"room","transport":"slack",
        "at":status["outbox"][0]["at"],"state":"awaiting_review","thread_root":"root"}])
    );
    assert!(status["outbox"][0]["at"].is_u64());
    let preview = s.ok("bus preview --id answer");
    assert_eq!(preview["thread"], root_ts);
    assert_eq!(preview["thread_root"], "root");
    s.deny(&format!(
        "bus claim --id answer --expect {}",
        root_info["expect"].as_str().unwrap()
    ));
    let args = format!(
        "--id answer --expect {}",
        preview["expect"].as_str().unwrap()
    );
    assert_eq!(s.ok(&format!("bus claim {args}")), preview);
    let pending = s.ok("bus pending --id answer");
    let submitted = s.ok("bus status");
    assert_eq!(submitted["routes"][0]["awaiting_review"], 0);
    assert_eq!(submitted["outbox"], json!([]));
    assert_eq!(pending["thread"], root_ts);
    msg["external_id"] = json!(format!("{}.000003", pending["submitted"]));
    msg["text"] = json!("PRIVATE_RESPONSE");
    for wrong in [Value::Null, json!("1711111111.001122")] {
        let mut other = msg.clone();
        other["thread"] = wrong;
        s.input(&format!("bus deliver {args}"), other, false);
    }
    // A read after a lost response cannot steal the reply's service id.
    s.input(&format!("bus receive {root_args}"), msg.clone(), false);
    let response = s.input(&format!("bus deliver {args}"), msg.clone(), true);
    let before = s.ok("bus status");
    let own = before["deliveries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["id"] == "answer")
        .unwrap();
    assert_eq!(own["thread_root"], "root");
    assert!(!before.to_string().contains(&root_ts));
    assert_eq!(
        s.input(&format!("bus receive {root_args}"), msg.clone(), true),
        response
    );
    assert_eq!(s.ok("bus status")["head"], before["head"]);
    // Its time says which one it is. Slack writes some signs in another way.
    msg["text"] = json!("PRIVATE_CHANGED");
    assert_eq!(
        s.input(&format!("bus receive {root_args}"), msg.clone(), true),
        response
    );
    s.deny(&format!("bus claim {args}"));
    s.deny("bus thread --id answer");
    s.input(&format!("bus receive {args}"), msg, false);
    assert_eq!(s.ok("team inbox --agent operator")["total"], 2);
}

/// An agent behind a bridge of its own waited for good for the answer to what it asked.
#[test]
fn an_answer_goes_out_through_every_bridge_in_the_thread_of_its_question() {
    let s = Workspace::new();
    let own = json!({"transport":"dot","workspace":"acme","target":"helper-room"});
    let with = |more: Value| {
        let mut row = own.clone();
        row.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        row
    };
    s.input("bus bind --agent assistant", own.clone(), true);
    let write = |id: &str, more: &str, text: &str| {
        let send = format!("team send --from operator --to assistant --id {id}{more}");
        s.input(&send, json!({"text":text}), true);
        let preview = s.ok(&format!("bus preview --id {id}"));
        let args = format!("--id {id} --expect {}", preview["expect"].as_str().unwrap());
        assert_eq!(s.ok(&format!("bus claim {args}")), preview);
        (preview, args)
    };
    let (root, root_args) = write("job", "", "Look at the export.");
    assert!(root.get("thread").is_none());
    let sent = with(json!({"external_id":"m1","text":"Look at the export."}));
    s.input(&format!("bus deliver {root_args}"), sent, true);
    let asks = with(json!({"external_id":"m2","thread":"m1","text":"May I delete the old ones?"}));
    let asked = s.input(&format!("bus receive {root_args}"), asks, true);
    let source = asked["id"].as_str().unwrap();
    // Only what stands in Slack can be passed on as such.
    s.deny(&format!("bus relay --source {source} --agent assistant"));

    let (preview, args) = write("answer", &format!(" --reply-to {source}"), "Keep them.");
    assert_eq!(preview["thread"], "m1");
    assert_eq!(preview["thread_root"], "job");
    assert_eq!(s.ok("bus pending --id answer")["thread"], "m1");
    let mut said = with(json!({"external_id":"m3","text":"Keep them."}));
    s.input(&format!("bus deliver {args}"), said.clone(), false);
    said["thread"] = json!("m1");
    let done = s.input(&format!("bus deliver {args}"), said.clone(), true);
    assert_eq!(done["state"], "delivered");
    // Who reads the thread again finds the own answer in it, and it is no new message.
    assert_eq!(
        s.input(&format!("bus receive {root_args}"), said, true),
        done
    );
    assert_eq!(s.ok("team inbox --agent operator")["total"], 1);
}

#[test]
fn an_answer_older_than_an_unconfirmed_post_does_not_stop_the_reading() {
    let s = Workspace::new();
    let root_args = s.message("root");
    let root = s.ok("bus pending --id root")["submitted"].clone();
    let mut msg = route();
    msg["external_id"] = json!(format!("{root}.000001"));
    msg["text"] = json!("PRIVATE_HANDOFF");
    s.input(&format!("bus deliver {root_args}"), msg.clone(), true);
    msg["thread"] = msg["external_id"].clone();
    msg["external_id"] = json!(format!("{root}.000002"));
    msg["text"] = json!("PRIVATE_INBOUND");
    let inbound = s.input(&format!("bus receive {root_args}"), msg.clone(), true);
    s.input(
        &format!(
            "team send --from operator --to room --id answer --reply-to {}",
            inbound["id"].as_str().unwrap()
        ),
        json!({"text":"PRIVATE_RESPONSE at 10:30 \u{2705} \u{1f44d}\u{1f3fd} 1\u{fe0f}\u{20e3}"}),
        true,
    );
    let preview = s.ok("bus preview --id answer");
    let scope = preview["pool_sha256"].as_str().unwrap();
    let args = format!(
        "--id answer --expect {}",
        preview["expect"].as_str().unwrap()
    );
    let sender = "a".repeat(64);
    let service = now() + 3;
    s.ok(&format!(
        "bus --expect-pool {scope} claim {args} --sender-sha256 {sender} --service-time {service}"
    ));
    // Slack gives an emoji back as its name.
    let seen = "PRIVATE_RESPONSE at 10:30 :white_check_mark: :+1::skin-tone-4: :one:";
    // The same words from before the claim cannot be the pending post.
    msg["external_id"] = json!(format!("{root}.000003"));
    msg["text"] = json!(seen);
    for _ in 0..2 {
        let older = s.input(&format!("bus receive {root_args}"), msg.clone(), true);
        assert_eq!(older["state"], "received");
    }
    assert_eq!(s.ok("team inbox --agent operator")["total"], 2);
    // A later one still can be, and waits for its receipt.
    msg["external_id"] = json!(format!("{service}.000001"));
    s.input(&format!("bus receive {root_args}"), msg.clone(), false);
    msg["sender_sha256"] = json!(sender);
    let mut own = msg.clone();
    own["text"] = preview["text"].clone();
    let done = s.input(&format!("bus deliver {args}"), own, true);
    assert_eq!(
        s.input(&format!("bus receive {root_args}"), msg, true),
        done
    );
    assert_eq!(s.ok("team inbox --agent operator")["total"], 2);
}

#[test]
fn an_unconfirmed_echo_stops_reading_with_reconcile_required() {
    let s = Workspace::new();
    let root_args = s.message("root");
    let root = s.ok("bus pending --id root")["submitted"].clone();
    let mut msg = route();
    msg["external_id"] = json!(format!("{root}.000001"));
    msg["text"] = json!("PRIVATE_HANDOFF");
    s.input(&format!("bus deliver {root_args}"), msg.clone(), true);
    msg["thread"] = msg["external_id"].clone();
    msg["external_id"] = json!(format!("{root}.000002"));
    msg["text"] = json!("PRIVATE_INBOUND");
    let inbound = s.input(&format!("bus receive {root_args}"), msg.clone(), true);
    s.input(
        &format!(
            "team send --from operator --to room --id answer --reply-to {}",
            inbound["id"].as_str().unwrap()
        ),
        json!({"text":"PRIVATE_RESPONSE"}),
        true,
    );
    let preview = s.ok("bus preview --id answer");
    s.ok(&format!(
        "bus claim --id answer --expect {}",
        preview["expect"].as_str().unwrap()
    ));
    let submitted = s.ok("bus pending --id answer")["submitted"].clone();
    msg["external_id"] = json!(format!("{submitted}.000003"));
    msg["text"] = json!("PRIVATE_RESPONSE");
    let file = s.0.path().join("echo.json");
    fs::write(&file, msg.to_string()).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(s.0.path())
        .args(format!("bus receive {root_args}").split_ascii_whitespace())
        .stdin(fs::File::open(&file).unwrap())
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("reconcile_required"), "{stderr}");
    assert!(stderr.contains("answer"), "{stderr}");
    assert_eq!(s.ok("team inbox --agent operator")["total"], 1);
}

#[test]
fn answers_from_outside_cannot_fill_the_mailbox_for_everybody() {
    let s = Workspace::new();
    let args = s.message("work");
    let sent = s.ok("bus pending --id work")["submitted"].clone();
    let mut packet = route();
    packet["external_id"] = json!(format!("{sent}.000001"));
    packet["text"] = json!("PRIVATE_HANDOFF");
    s.input(&format!("bus deliver {args}"), packet.clone(), true);
    s.input(
        "team send --from operator --to assistant --id local",
        json!({"text":"PRIVATE_ORDINARY"}),
        true,
    );
    let status = s.ok("bus status");
    let limit = status["mailbox"]["limit"].as_u64().unwrap() as usize;
    let state =
        s.0.path()
            .join(".spool/team")
            .join(status["pool_sha256"].as_str().unwrap())
            .join("state.json");
    let mut saved: Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
    let message = saved["messages"]["local"].clone();
    let messages = saved["messages"].as_object_mut().unwrap();
    for n in messages.len()..limit - limit / 8 - 1 {
        messages.insert(format!("fill-{n}"), message.clone());
    }
    fs::write(&state, saved.to_string()).unwrap();
    packet["thread"] = packet["external_id"].clone();
    packet["external_id"] = json!(format!("{sent}.000002"));
    packet["text"] = json!("PRIVATE_INBOUND");
    let receive = format!("bus receive {args}");
    let first = s.input(&receive, packet.clone(), true);
    let mut next = packet.clone();
    next["external_id"] = json!(format!("{sent}.000003"));
    s.input(&receive, next, false);
    // A saved answer can still be read again, and local work goes on.
    assert_eq!(s.input(&receive, packet, true), first);
    s.input(
        "team send --from operator --to assistant --id later",
        json!({"text":"PRIVATE_ORDINARY"}),
        true,
    );
}

#[test]
fn done_answers_of_a_thread_make_room_and_are_never_read_twice() {
    let s = Workspace::new();
    let (pool, relayed) = s.relay_source();
    let relay = format!("bus --expect-pool {pool} relay --source {relayed} --agent qa");
    let expect = s.ok(&relay)["expect"].take();
    s.ok(&format!("{relay} --expect {}", expect.as_str().unwrap()));
    let thread = s.ok("bus thread --id thread");
    let receive = format!(
        "bus receive --id thread --expect {}",
        thread["expect"].as_str().unwrap()
    );
    let (second, _) = thread["external_id"]
        .as_str()
        .unwrap()
        .split_once('.')
        .unwrap();
    let answer = |n: u32| {
        let mut packet = route();
        packet["thread"] = thread["external_id"].clone();
        packet["external_id"] = json!(format!("{second}.{n}"));
        packet["text"] = json!(format!("PRIVATE_ANSWER_{n}"));
        s.input(&receive, packet, true)["id"].take()
    };
    let done = answer(200_000);
    let ids = format!("{relayed},{}", done.as_str().unwrap());
    s.ok(&format!("team ack --agent operator --id {ids}"));
    std::thread::sleep(std::time::Duration::from_millis(1100));
    // The copy that nobody has read yet needs the first one, and the thread hangs on its root.
    let shown = s.ok("team prune --days 0");
    assert_eq!(shown["ids"], json!([done]));
    let gone = s.ok(&format!(
        "team prune --days 0 --revision {}",
        shown["revision"]
    ));
    assert_eq!(
        (&gone["removed"], &gone["messages"]),
        (&json!(1), &json!(3))
    );
    assert_eq!(answer(200_000), done);
    let status = s.ok("bus status");
    assert_eq!(status["mailbox"]["messages"], 3);
    assert_eq!(status["deliveries"][0]["replies"], 2);
    let next = answer(300_000);
    let inbox = s.ok("team inbox --agent operator");
    assert_eq!(inbox["messages"][0]["id"], next);
    assert_eq!(inbox["total"], 1);
}

#[test]
fn the_outbox_recomputes_reviewable_drafts_on_each_load_without_claims() {
    let s = Workspace::new();
    let paired = json!({"transport":"grok-bot","workspace":"shared","target":"agent"});
    s.input("bus bind --agent assistant", paired, true);
    for (agent, id) in [
        ("assistant", "other"),
        ("room", "first"),
        ("room", "second"),
    ] {
        s.input(
            &format!("team send --from operator --to {agent} --id {id}"),
            json!({"text":"PRIVATE_MESSAGE"}),
            true,
        );
    }
    let first = s.ok("bus status");
    assert_eq!(first["outbox"].as_array().unwrap().len(), 3);
    assert_eq!(first["routes"][0]["awaiting_review"], 1);
    assert_eq!(first["routes"][1]["awaiting_review"], 2);
    assert_eq!(first["outbox"], s.ok("bus status")["outbox"]);
    assert!(!first["outbox"].to_string().contains("expect"));
    let rev = s.ok("team status")["revision"].clone();
    s.ok(&format!("team sharing local --revision {rev}"));
    let hidden = s.ok("bus status");
    assert_eq!(hidden["outbox"], json!([]));
    assert!(
        hidden["routes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["awaiting_review"] == 0)
    );
    let rev = s.ok("team status")["revision"].clone();
    s.ok(&format!("team sharing all --revision {rev}"));
    s.ok("team ack --agent room --id first");
    let state = s.ok("bus status");
    assert_eq!(state["outbox"].as_array().unwrap().len(), 2);
    assert_eq!(state["routes"][1]["awaiting_review"], 1);
    assert_eq!(state["deliveries"], json!([]));
    assert!(!s.0.path().join(".spool/capacity.json").exists());
}

#[test]
fn preview_says_when_team_sharing_is_local_and_how_to_enable_it() {
    let s = Workspace::new();
    s.input(
        "team send --from operator --to room --id work",
        json!({"text":"PRIVATE_HANDOFF"}),
        true,
    );
    let rev = s.ok("team status")["revision"].clone();
    s.ok(&format!("team sharing local --revision {rev}"));
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(s.0.path())
        .args(["bus", "preview", "--id", "work"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("team sharing is local, enable it with team sharing all"),
        "{stderr}"
    );
    let rev = s.ok("team status")["revision"].clone();
    s.ok(&format!("team sharing all --revision {rev}"));
    assert_eq!(s.ok("bus preview --id work")["text"], "PRIVATE_HANDOFF");
}

#[test]
fn routine_measurement_refreshes_do_not_flood_bus_events() {
    let s = Workspace::new();
    let at = now();
    let args = "bus device --agent assistant --measurement";
    let mut sample = json!({"version":1,"platform":"linux","observed_at":at - 20,"sample_ms":100,"cpu_threads":8,
        "cpu_busy_bps":1,"ram_total_bytes":8192,"pressure":"normal","memory_pressure":"normal",
        "disk_free_bytes":128,"disk_total_bytes":256,"spool":"0.2.0"});
    let first = s.input(args, sample.clone(), true);
    let head_after_first = first["head"].as_u64().unwrap();
    for step in 1..20u64 {
        sample["observed_at"] = json!(at - 20 + step);
        sample["cpu_busy_bps"] = json!(step * 100);
        let latest = s.input(args, sample.clone(), true);
        assert_eq!(latest["devices"][0]["observed_at"], at - 20 + step);
        assert_eq!(latest["devices"][0]["cpu_busy_bps"], step * 100);
    }
    let events = s.ok("bus events");
    let observed = events["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "device_observed")
        .count();
    assert_eq!(observed, 1);
    assert_eq!(events["head"], head_after_first);

    // A Spool version change still records a new observation.
    sample["observed_at"] = json!(at);
    sample["spool"] = json!("0.2.1");
    let upgraded = s.input(args, sample.clone(), true);
    assert_eq!(upgraded["head"].as_u64().unwrap(), head_after_first + 1);
    assert_eq!(upgraded["devices"][0]["spool"], "0.2.1");

    // Recovering from a stale reading also records a new observation.
    let state =
        s.0.path()
            .join(".spool/team")
            .join(upgraded["pool_sha256"].as_str().unwrap())
            .join("state.json");
    let mut saved: Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
    let device = &mut saved["bus"]["devices"]["assistant:hosted"];
    device["observed_at"] = json!(at - 3600);
    device["sample"]["observed_at"] = json!(at - 3600);
    fs::write(&state, saved.to_string()).unwrap();
    let recovered = s.input(args, sample, true);
    assert_eq!(recovered["head"].as_u64().unwrap(), head_after_first + 2);
}

#[test]
fn submitted_delivery_keeps_its_submission_time_after_local_ack() {
    let s = Workspace::new();
    let args = s.message("work");
    let submitted = s.ok("bus pending --id work")["submitted"].as_u64().unwrap();
    s.ok("team ack --agent room --id work");
    let status = s.ok("bus status");
    let state =
        s.0.path()
            .join(".spool/team")
            .join(status["pool_sha256"].as_str().unwrap())
            .join("state.json");
    let mut saved: Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
    saved["messages"]["work"]["acknowledged_at"] = json!(submitted + 20);
    fs::write(&state, saved.to_string()).unwrap();
    let row = s.ok("bus status")["deliveries"][0].clone();
    assert_eq!(row["state"], "submitted");
    assert_eq!(row["at"], submitted);
    let mut receipt = route();
    receipt["external_id"] = json!(format!("{submitted}.123456"));
    receipt["text"] = json!("PRIVATE_HANDOFF");
    s.input(&format!("bus deliver {args}"), receipt, true);
    let done = s.ok("bus status")["deliveries"][0].clone();
    assert_eq!(done["state"], "acknowledged");
    assert!(done["at"].as_u64().unwrap() >= submitted + 20);
}

#[test]
fn pending_says_when_team_sharing_is_local_and_how_to_enable_it() {
    let s = Workspace::new();
    s.message("work");
    let rev = s.ok("team status")["revision"].clone();
    s.ok(&format!("team sharing local --revision {rev}"));
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(s.0.path())
        .args(["bus", "pending", "--id", "work"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("team sharing is local, enable it with team sharing all"),
        "{stderr}"
    );
    let rev = s.ok("team status")["revision"].clone();
    s.ok(&format!("team sharing all --revision {rev}"));
    assert_eq!(s.ok("bus pending --id work")["id"], "work");
}

#[test]
fn an_answer_before_a_manual_claim_does_not_stop_the_reading() {
    let s = Workspace::new();
    let root_args = s.message("root");
    let root = s.ok("bus pending --id root")["submitted"].as_u64().unwrap();
    let mut msg = route();
    msg["external_id"] = json!(format!("{root}.000001"));
    msg["text"] = json!("PRIVATE_HANDOFF");
    s.input(&format!("bus deliver {root_args}"), msg.clone(), true);
    msg["thread"] = msg["external_id"].clone();
    msg["external_id"] = json!(format!("{root}.000002"));
    msg["text"] = json!("PRIVATE_INBOUND");
    let inbound = s.input(&format!("bus receive {root_args}"), msg.clone(), true);
    s.input(
        &format!(
            "team send --from operator --to room --id answer --reply-to {}",
            inbound["id"].as_str().unwrap()
        ),
        json!({"text":"PRIVATE_RESPONSE"}),
        true,
    );
    let preview = s.ok("bus preview --id answer");
    let args = format!(
        "--id answer --expect {}",
        preview["expect"].as_str().unwrap()
    );
    s.ok(&format!("bus claim {args}"));
    let status = s.ok("bus status");
    let state =
        s.0.path()
            .join(".spool/team")
            .join(status["pool_sha256"].as_str().unwrap())
            .join("state.json");
    let mut saved: Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
    let submitted = root + 10;
    saved["bus"]["deliveries"]["answer"]["submitted"] = json!(submitted);
    fs::write(&state, saved.to_string()).unwrap();
    // The same words from before the claim cannot be the pending post.
    msg["external_id"] = json!(format!("{root}.000003"));
    msg["text"] = json!("PRIVATE_RESPONSE");
    let older = s.input(&format!("bus receive {root_args}"), msg.clone(), true);
    assert_eq!(older["state"], "received");
    assert_eq!(s.ok("team inbox --agent operator")["total"], 2);
    // A later one still can be, and waits for its receipt.
    msg["external_id"] = json!(format!("{submitted}.000001"));
    s.input(&format!("bus receive {root_args}"), msg.clone(), false);
    s.input(&format!("bus deliver {args}"), msg, true);
    assert_eq!(s.ok("team inbox --agent operator")["total"], 2);
}
