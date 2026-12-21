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
    s.deny("bus pending --id work");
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
    s.input(
        "team send --from worker --to room --id uncontrolled",
        json!({"text":"PRIVATE_POST"}),
        true,
    );
    s.deny("bus preview --id uncontrolled");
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
        true,
    );
    s.deny("bus preview --id answer-local");

    msg["thread"] = json!(root_ts);
    msg["external_id"] = json!(format!("{}.000002", root_info["submitted"]));
    msg["text"] = json!("PRIVATE_INBOUND");
    let inbound = s.input(&format!("bus receive {root_args}"), msg.clone(), true);
    let send = format!(
        "team send --from operator --to room --id answer --reply-to {}",
        inbound["id"].as_str().unwrap()
    );
    s.input(&send, json!({"text":"PRIVATE_RESPONSE"}), true);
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
    msg["text"] = json!("PRIVATE_CHANGED");
    s.input(&format!("bus receive {root_args}"), msg.clone(), false);
    s.deny(&format!("bus claim {args}"));
    s.deny("bus thread --id answer");
    s.input(&format!("bus receive {args}"), msg, false);
    assert_eq!(s.ok("team inbox --agent operator")["total"], 2);
}
