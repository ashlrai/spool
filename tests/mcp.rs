//! Exercise an installed copy with no source checkout, Python packages,
//! provider credentials, worker tools, network connection or open listener.
mod support;

use serde_json::{Value, json};
use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, Command, Output, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

const BIN: &str = env!("CARGO_BIN_EXE_spool");
const TIMEOUT: Duration = Duration::from_secs(15);
const MODERN: &str = "2026-07-28";

struct Fixture {
    root: tempfile::TempDir,
    exe: PathBuf,
    pool: PathBuf,
    scope: String,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("team π with spaces");
        fs::create_dir(&folder).unwrap();
        let pool = folder.join("pool file.json");
        let worker = |enabled: bool| {
            json!({"command":["PRIVATE_NEVER_RUN"],"group":"test","disabled":!enabled,
            "units":1,"context_bytes":8192,"probe":true})
        };
        let data = json!({"version":1,"default":"demo",
            "groups":{"test":{"billing":"local","limit":5,"slots":1}},
            "resources":{"alice":worker(true),"bob":worker(true),"disabled":worker(false)},
            "actions":{"demo":{"writer":"alice"}}});
        fs::write(&pool, data.to_string()).unwrap();
        Self {
            root,
            exe: PathBuf::from(BIN),
            pool,
            scope: String::new(),
        }
    }
    fn install(&mut self) {
        let dir = self.root.path().join("standalone CLI");
        fs::create_dir(&dir).unwrap();
        self.exe = dir.join(format!("spool fixture{}", env::consts::EXE_SUFFIX));
        support::install_cli(&self.exe);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    }
    fn cli(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(&self.exe);
        cmd.current_dir(self.pool.parent().unwrap())
            .arg("--pool")
            .arg(self.pool.file_name().unwrap())
            .args(args);
        cmd
    }
    fn get(&self, args: &[&str]) -> Value {
        let out = self.cli(args).output().unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    }
    fn input(&self, args: &[&str], packet: Value) -> Value {
        let mut child = self
            .cli(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        serde_json::to_writer(child.stdin.take().unwrap(), &packet).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    }
    fn init(&mut self, shared: bool) {
        let mut args = vec!["team", "init"];
        if shared {
            args.push("--share-all")
        }
        self.scope = self.get(&args)["pool_sha256"].as_str().unwrap().to_owned();
    }
    fn config(&self, extra: &[&str]) -> Value {
        let mut args = vec!["mcp", "--agent", "alice", "--config"];
        args.extend(extra);
        let out = self.cli(&args).env("PATH", "").output().unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        let text = std::str::from_utf8(&out.stdout).unwrap();
        assert!(!text.contains("PRIVATE") && !text.contains("team_mcp.py"));
        let value: Value = serde_json::from_str(text).unwrap();
        let pinned = self.pool.canonicalize().unwrap();
        let mut expected = vec![
            "--pool",
            pinned.to_str().unwrap(),
            "mcp",
            "--agent",
            "alice",
            "--expect-pool",
            &self.scope,
        ];
        expected.extend(extra);
        let name = if extra.contains(&"--proposal") {
            "spool-proposal"
        } else {
            "spool-team"
        };
        assert_eq!(
            value,
            json!({"mcpServers":{(name):{
                "command":self.exe.canonicalize().unwrap(),"args":expected
            }}})
        );
        value
    }
    fn server(&self, extra: &[&str]) -> Server {
        let config = self.config(extra);
        let entry = config["mcpServers"]
            .as_object()
            .unwrap()
            .values()
            .next()
            .unwrap();
        let mut cmd = Command::new(entry["command"].as_str().unwrap());
        cmd.args(
            entry["args"]
                .as_array()
                .unwrap()
                .iter()
                .map(|arg| arg.as_str().unwrap()),
        )
        .current_dir(self.root.path())
        .env("PYTHONPATH", self.root.path())
        .env("PYTHONHOME", self.root.path());
        Server::start(cmd)
    }
    fn refused(&self, args: &[&str]) {
        denied(self.cli(args).output().unwrap())
    }
}

fn denied(out: Output) {
    assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
    let msg = String::from_utf8(out.stderr).unwrap();
    assert!(
        !msg.is_empty() && !msg.contains("PRIVATE") && !msg.contains("Traceback"),
        "{msg}"
    );
}

// Use a persistent client with bounded reads. A startup banner, duplicate
// reply, reply to a notification or final CLI JSON would fail these checks.
struct Server {
    child: Child,
    frames: Receiver<String>,
    reader: Option<thread::JoinHandle<()>>,
}
impl Server {
    fn start(mut cmd: Command) -> Self {
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let (send, frames) = mpsc::channel();
        let output = child.stdout.take().unwrap();
        let reader = thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                if send.send(line.unwrap()).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            frames,
            reader: Some(reader),
        }
    }
    fn write(&mut self, packet: Value) {
        let input = self.child.stdin.as_mut().unwrap();
        writeln!(input, "{packet}").unwrap();
        input.flush().unwrap();
    }
    fn request(&mut self, id: u64, method: &str, params: Value) -> Value {
        self.write(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}));
        let raw = self
            .frames
            .recv_timeout(TIMEOUT)
            .expect("missing stdio response");
        let value: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(value["id"], id, "{value}");
        assert_eq!(value["jsonrpc"], "2.0");
        value
    }
    fn modern(&mut self, id: u64, method: &str, mut params: Value) -> Value {
        params["_meta"] = json!({"io.modelcontextprotocol/protocolVersion":MODERN,
            "io.modelcontextprotocol/clientCapabilities":{}});
        self.request(id, method, params)
    }
    fn call(&mut self, id: u64, op: &str, args: Value) -> Value {
        self.modern(
            id,
            "tools/call",
            json!({"name":format!("spool_team_{op}"),"arguments":args}),
        )
    }
    fn proposal(&mut self, id: u64, op: &str, args: Value) -> Value {
        self.modern(
            id,
            "tools/call",
            json!({"name":format!("spool_proposal_{op}"),"arguments":args}),
        )
    }
    fn finish(mut self) {
        drop(self.child.stdin.take());
        let start = Instant::now();
        while self.child.try_wait().unwrap().is_none() {
            assert!(start.elapsed() < TIMEOUT, "server did not close after EOF");
            thread::sleep(Duration::from_millis(10));
        }
        assert!(self.child.wait().unwrap().success());
        self.reader.take().unwrap().join().unwrap();
        assert!(
            self.frames.try_recv().is_err(),
            "unexpected trailing stdout"
        );
        assert!(
            std::io::read_to_string(self.child.stderr.take().unwrap())
                .unwrap()
                .is_empty()
        );
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn standalone_client_config_starts_a_read_only_server_and_preserves_legacy_framing() {
    let mut f = Fixture::new();
    f.install();
    f.init(true);
    // These modules must never be imported through cwd or a caller's Python environment.
    for filename in ["sitecustomize.py", "json.py", "team_mcp.py"] {
        fs::write(
            f.root.path().join(filename),
            "raise RuntimeError('PRIVATE_IMPORT')",
        )
        .unwrap();
    }
    let mut s = f.server(&[]);
    let hello = s.request(
        1,
        "initialize",
        json!({"protocolVersion":"2025-11-25",
        "capabilities":{},"clientInfo":{"name":"test","version":"1"}}),
    );
    assert_eq!(hello["result"]["protocolVersion"], "2025-11-25");
    s.write(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
    let listing = s.request(2, "tools/list", json!({}));
    let names = listing["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        names,
        [
            "spool_team_brief",
            "spool_team_inbox",
            "spool_docs",
            "spool_changelog"
        ]
    );
    let response = s.request(
        3,
        "tools/call",
        json!({"name":"spool_team_brief","arguments":{}}),
    );
    assert_eq!(response["result"]["isError"], false);
    assert!(response["result"].get("structuredContent").is_none());
    let text = response["result"]["content"][0]["text"].as_str().unwrap();
    assert!(!text.contains("PRIVATE") && !text.contains(&f.scope));
    assert_eq!(
        serde_json::from_str::<Value>(text).unwrap()["agent"],
        "alice"
    );
    let forbidden = s.request(
        4,
        "tools/call",
        json!({"name":"spool_team_send",
        "arguments":{"to":"bob","id":"bad","text":"PRIVATE_INPUT"}}),
    );
    assert_eq!(forbidden["error"]["code"], -32602);
    assert!(!forbidden.to_string().contains("PRIVATE"));
    s.finish();
    assert_eq!(f.get(&["team", "status"])["revision"], 1);
}

#[test]
fn modern_contributions_use_bound_sender_and_survive_only_while_the_team_is_shared() {
    let mut f = Fixture::new();
    f.init(true);
    let mut s = f.server(&["--contribute", "--structured"]);
    let discovery = s.modern(1, "server/discover", json!({}));
    assert_eq!(discovery["result"]["supportedVersions"][0], MODERN);
    assert_eq!(discovery["result"]["cacheScope"], "private");
    assert_eq!(
        s.modern(2, "tools/list", json!({}))["result"]["tools"]
            .as_array()
            .unwrap()
            .len(),
        7
    );
    let note = s.call(
        3,
        "remember",
        json!({"id":"note","text":"Rehearse café\nSecond line."}),
    );
    assert_eq!(
        note["result"]["structuredContent"],
        json!({"ok":true,"revision":2})
    );
    let send = s.call(
        4,
        "send",
        json!({"id":"local","to":"bob","text":"Review the note."}),
    );
    assert_eq!(
        send["result"]["structuredContent"],
        json!({"ok":true,"revision":3})
    );
    let view = f.get(&["team", "inbox", "--agent", "bob"]);
    assert_eq!(view["messages"][0]["from"], "alice");
    let bad = s.call(
        5,
        "send",
        json!({"from":"operator","id":"spoof","to":"bob","text":"PRIVATE_INPUT"}),
    );
    assert_eq!(bad["result"]["isError"], true);
    assert!(!bad.to_string().contains("PRIVATE"));
    for (n, op) in ["work", "respond", "recover", "import", "read"]
        .iter()
        .enumerate()
    {
        assert_eq!(s.call(n as u64 + 6, op, json!({}))["error"]["code"], -32602)
    }
    f.get(&["team", "sharing", "local", "--revision", "3"]);
    let refused = s.call(12, "brief", json!({}));
    assert_eq!(refused["result"]["isError"], true);
    assert!(refused["result"].get("structuredContent").is_none());
    assert_eq!(
        s.call(13, "ack", json!({"id":"local"}))["result"]["isError"],
        true
    );
    s.finish();
    assert_eq!(f.get(&["team", "status"])["revision"], 4);
    assert!(
        !f.pool
            .parent()
            .unwrap()
            .join(".spool/capacity.json")
            .exists()
    );
}

#[test]
fn persistent_actor_only_receives_the_reviewed_slack_copy_and_replies_locally() {
    let mut f = Fixture::new();
    f.init(true);
    let path = f.pool.parent().unwrap();
    let contacts = json!({"version":1,"agents":[
        {"id":"room","role":"agent","provider":"slack","channel":"slack"},
        {"id":"qa","role":"agent","provider":"custom","channel":"mcp"}
    ]});
    fs::write(path.join("members.json"), contacts.to_string()).unwrap();
    let preview = f.get(&["team", "import", "members.json"]);
    f.get(&[
        "team",
        "import",
        "members.json",
        "--expect",
        preview["preview_sha256"].as_str().unwrap(),
    ]);
    let mut agent = Server::start(f.cli(&[
        "mcp",
        "--agent",
        "qa",
        "--expect-pool",
        &f.scope,
        "--contribute",
        "--structured",
    ]));
    let mut receipt = json!({"transport":"slack","workspace":"T0000000000","target":"C0000000000"});
    f.input(&["bus", "bind", "--agent", "room"], receipt.clone());
    f.input(
        &[
            "team", "send", "--from", "operator", "--to", "room", "--id", "root",
        ],
        json!({"text":"PRIVATE_ROOT"}),
    );
    let handoff = f.get(&["bus", "preview", "--id", "root"]);
    let digest = handoff["expect"].as_str().unwrap();
    f.get(&["bus", "claim", "--id", "root", "--expect", digest]);
    let sent = f.get(&["bus", "pending", "--id", "root"])["submitted"].clone();
    receipt["external_id"] = json!(format!("{sent}.100000"));
    receipt["text"] = json!("PRIVATE_ROOT");
    f.input(
        &["bus", "deliver", "--id", "root", "--expect", digest],
        receipt.clone(),
    );
    receipt["thread"] = receipt["external_id"].clone();
    let receive = |mut packet: Value, suffix: &str, text: &str| {
        packet["external_id"] = json!(format!("{sent}.{suffix}"));
        packet["text"] = json!(text);
        f.input(
            &["bus", "receive", "--id", "root", "--expect", digest],
            packet,
        )
    };
    receive(receipt.clone(), "100001", "PRIVATE_SIBLING");
    let approved = receive(receipt, "100002", "Please review this issue.");
    let source = approved["id"].as_str().unwrap();
    let mut relay = vec![
        "bus",
        "--expect-pool",
        &f.scope,
        "relay",
        "--source",
        source,
        "--agent",
        "qa",
    ];
    let review = f.get(&relay);
    assert_eq!(
        agent.call(1, "inbox", json!({}))["result"]["structuredContent"]["total"],
        0
    );
    relay.extend(["--expect", review["expect"].as_str().unwrap()]);
    let queued = f.get(&relay);
    let id = queued["id"].as_str().unwrap();
    let page = agent.call(2, "inbox", json!({}));
    for hidden in [
        "PRIVATE",
        "C0000000000",
        "T0000000000",
        ".100000",
        ".100002",
        digest,
        &f.scope,
    ] {
        assert!(!page.to_string().contains(hidden));
    }
    let mail = &page["result"]["structuredContent"];
    assert_eq!(mail["total"], 1);
    assert_eq!(
        mail["messages"][0]["relay"],
        json!({"transport":"slack","source":source,"root":"root","untrusted":true})
    );
    assert_eq!(mail["messages"][0]["text"], review["text"]);
    assert_eq!(mail["messages"][0]["id"], id);
    assert_eq!(
        agent.call(3, "relay", json!({"source":source,"agent":"bob"}))["error"]["code"],
        -32602
    );
    assert_eq!(
        agent.call(
            4,
            "send",
            json!({"id":"answer","reply_to":id,"to":"operator","text":"Reviewed locally."})
        )["result"]["isError"],
        false
    );
    assert_eq!(
        agent.call(5, "ack", json!({"id":id}))["result"]["isError"],
        false
    );
    assert_eq!(f.get(&relay)["state"], "existing");
    assert_eq!(
        agent.call(6, "inbox", json!({}))["result"]["structuredContent"]["total"],
        0
    );
    let operator = f.get(&["team", "inbox", "--agent", "operator"]);
    assert_eq!(operator["total"], 3);
    let reply = operator["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == "answer")
        .unwrap();
    assert_eq!(reply["from"], "qa");
    assert_eq!(reply["reply_to"], id);
    assert!(reply.get("relay").is_none());
    f.refused(&["bus", "preview", "--id", "answer"]);
    assert_eq!(
        f.get(&["bus", "status"])["deliveries"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    f.get(&[
        "team",
        "sharing",
        "local",
        "--revision",
        &operator["revision"].to_string(),
    ]);
    f.refused(&relay);
    assert_eq!(agent.call(7, "inbox", json!({}))["result"]["isError"], true);
    agent.finish();
    assert!(!path.join(".spool/capacity.json").exists());
}

#[test]
fn a_read_only_member_can_finish_a_busy_inbox_without_acknowledging_messages() {
    let mut f = Fixture::new();
    f.install();
    f.init(true);
    for n in 0..18 {
        let mut cmd = f.cli(&[
            "team",
            "send",
            "--from",
            "operator",
            "--to",
            "alice",
            "--id",
            &format!("sample-{n:02}"),
        ]);
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(br#"{"text":"One private local handoff."}"#)
            .unwrap();
        assert!(child.wait().unwrap().success());
    }
    let mut server = f.server(&["--structured"]);
    let first = server.call(1, "inbox", json!({}))["result"]["structuredContent"].clone();
    assert_eq!(first["total"], 18);
    assert_eq!(first["messages"].as_array().unwrap().len(), 16);
    assert_eq!(first["next_offset"], 16);
    let params = json!({"offset":first["next_offset"],"revision":first["revision"]});
    let second = server.call(2, "inbox", params.clone())["result"]["structuredContent"].clone();
    assert_eq!(second["messages"].as_array().unwrap().len(), 2);
    assert_eq!(second["next_offset"], Value::Null);
    assert_eq!(second["revision"], first["revision"]);
    // Some clients store every JSON number as floating point.
    let revision = first["revision"].as_f64().unwrap();
    let float = server.call(7, "inbox", json!({"offset":16.0,"revision":revision}));
    assert_eq!(float["result"]["structuredContent"], second, "{float}");
    let fraction = server.call(8, "inbox", json!({"offset":16.5,"revision":revision}));
    assert_eq!(fraction["result"]["isError"], true, "{fraction}");
    let ids = [&first, &second]
        .into_iter()
        .flat_map(|p| p["messages"].as_array().unwrap())
        .map(|m| m["id"].as_str().unwrap())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(ids.len(), 18);
    assert_eq!(f.get(&["team", "status"])["revision"], first["revision"]);
    f.get(&["team", "ack", "--agent", "alice", "--id", "sample-00"]);
    let stale = server.call(3, "inbox", params);
    assert_eq!(stale["result"]["isError"], true);
    assert!(stale["result"].get("structuredContent").is_none());
    // The refusal names the retry that works, which the next call follows.
    let advice = stale["result"]["content"][0]["text"].as_str().unwrap();
    assert!(advice.contains("without offset or revision"), "{advice}");
    assert_eq!(
        server.call(4, "inbox", json!({}))["result"]["structuredContent"]["total"],
        17
    );
    // An unpinned later page would skip the handoff that moved to the first page.
    let unpinned = server.call(5, "inbox", json!({"offset":16}));
    assert_eq!(unpinned["result"]["isError"], true, "{unpinned}");
    let advice = unpinned["result"]["content"][0]["text"].as_str().unwrap();
    assert!(advice.contains("Invalid arguments"), "{advice}");
    assert_eq!(
        server.call(6, "inbox", json!({"offset":0}))["result"]["isError"],
        false
    );
    server.finish();
}

#[test]
fn paging_through_project_notes_sends_each_team_member_only_once() {
    let mut f = Fixture::new();
    f.init(true);
    let mut s = f.server(&["--contribute", "--structured"]);
    for n in 0..13 {
        let note = json!({"id":format!("note-{n:02}"),"text":format!("Project note {n}.")});
        let saved = s.call(n, "remember", note);
        assert_eq!(saved["result"]["isError"], false, "{saved}");
    }
    let first = s.call(13, "brief", json!({}))["result"]["structuredContent"].clone();
    assert_eq!(first["memories"].as_array().unwrap().len(), 12);
    assert_eq!(first["next_offset"], 12);
    let params = json!({"offset":first["next_offset"]});
    let second = s.call(14, "brief", params)["result"]["structuredContent"].clone();
    assert_eq!(second["memories"].as_array().unwrap().len(), 1);
    assert_eq!(second["next_offset"], Value::Null);
    // Count the member entries an agent receives while reading every note.
    let sent = [&first, &second]
        .into_iter()
        .filter_map(|p| p["agents"].as_array())
        .flatten()
        .map(|a| a["id"].as_str().unwrap())
        .collect::<Vec<_>>();
    let members = sent
        .iter()
        .copied()
        .collect::<std::collections::BTreeSet<_>>();
    assert!(members.contains("alice") && members.contains("bob"));
    assert_eq!(sent.len(), members.len(), "{sent:?}");
    s.finish();
}

#[test]
fn serving_requires_a_live_sharing_decision_a_real_member_and_an_exact_pool_pin() {
    let mut f = Fixture::new();
    f.refused(&["mcp", "--agent", "alice", "--config"]);
    assert!(!f.pool.parent().unwrap().join(".spool").exists());
    f.init(false);
    for mode in [vec!["--config"], vec!["--expect-pool", &f.scope]] {
        f.refused(&[&["mcp", "--agent", "alice"][..], &mode].concat());
    }
    f.get(&["team", "sharing", "all", "--revision", "1"]);
    f.refused(&["mcp", "--agent", "alice"]);
    let old = "a".repeat(64);
    let out = f
        .cli(&["mcp", "--agent", "alice", "--expect-pool", &old])
        .output()
        .unwrap();
    let advice = String::from_utf8(out.stderr.clone()).unwrap();
    denied(out);
    // The refusal names the command that works, which the next call follows.
    assert!(
        advice.contains("with --config and without --expect-pool"),
        "{advice}"
    );
    assert!(f.get(&["mcp", "--agent", "alice", "--config"])["mcpServers"].is_object());
    f.refused(&[
        "mcp",
        "--agent",
        "alice",
        "--expect-pool",
        "bad",
        "--config",
    ]);
    for actor in ["operator", "unknown", "disabled", "../alice", ""] {
        f.refused(&["mcp", "--agent", actor, "--config"]);
        f.refused(&["mcp", "--agent", actor, "--expect-pool", &f.scope]);
    }
    for flag in ["--listen", "--spool", "--allow", "--live", "--actor"] {
        f.refused(&["mcp", "--agent", "alice", flag]);
    }
    denied(
        f.cli(&["mcp", "--agent", "alice", "--expect-pool", &f.scope])
            .env("PATH", ".")
            .output()
            .unwrap(),
    );
    assert!(f.get(&["mcp", "--agent", "leader", "--config"])["mcpServers"].is_object());
}

#[test]
fn malformed_frames_are_bounded_and_the_next_ping_is_still_delivered() {
    let mut f = Fixture::new();
    f.init(true);
    let mut s = f.server(&[]);
    for frame in [
        vec![b' '; 65537],
        br#"{"id":1,"id":2,"method":"ping","jsonrpc":"2.0"}"#.to_vec(),
    ] {
        let input = s.child.stdin.as_mut().unwrap();
        input.write_all(&frame).unwrap();
        input.write_all(b"\n").unwrap();
        input.flush().unwrap();
        let raw = s.frames.recv_timeout(TIMEOUT).unwrap();
        let response: Value = serde_json::from_str(&raw).unwrap();
        assert!(response["id"].is_null());
        assert_eq!(response["error"]["code"], -32700);
    }
    // A readable ID lets the client settle its refused request without waiting.
    for (frame, id) in [
        (
            json!({"jsonrpc":"2.0","id":43,"method":"ping","trace":true}),
            json!(43),
        ),
        (json!({"jsonrpc":"2.0","id":43,"result":{}}), Value::Null),
    ] {
        s.write(frame);
        let raw = s.frames.recv_timeout(TIMEOUT).unwrap();
        let response: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(response["id"], id);
        assert_eq!(response["error"]["code"], -32600);
    }
    assert_eq!(s.request(44, "ping", json!({}))["result"], json!({}));
    s.finish();
}

#[cfg(unix)]
#[test]
fn canonical_paths_survive_alias_changes_and_updates_but_not_a_file_that_cannot_start() {
    use std::os::unix::fs::symlink;
    let mut f = Fixture::new();
    f.install();
    f.init(true);
    let exe = f.exe.clone();
    let alias = f.root.path().join("pool-link.json");
    symlink(&f.pool, &alias).unwrap();
    f.pool = alias;
    f.exe = f.root.path().join("spool-link");
    symlink(&exe, &f.exe).unwrap();
    let mut s = f.server(&["--contribute"]);
    fs::remove_file(&f.pool).unwrap();
    fs::remove_file(&f.exe).unwrap();
    assert_eq!(s.call(1, "brief", json!({}))["result"]["isError"], false);
    // An update puts the next version there while the client stays connected.
    fs::rename(&exe, exe.with_extension("previous")).unwrap();
    fs::copy(BIN, &exe).unwrap();
    assert_eq!(s.call(2, "brief", json!({}))["result"]["isError"], false);
    fs::remove_file(&exe).unwrap();
    fs::write(&exe, "no program").unwrap();
    let refused = s.call(3, "remember", json!({"id":"denied","text":"PRIVATE_INPUT"}));
    assert_eq!(refused["result"]["isError"], true);
    assert!(!refused.to_string().contains("PRIVATE"));
    s.finish();
}

#[test]
fn a_running_server_and_a_previous_config_cannot_follow_a_replaced_pool() {
    let mut f = Fixture::new();
    f.init(true);
    let mut s = f.server(&["--structured"]);
    assert_eq!(
        s.call(1, "inbox", json!({}))["result"]["structuredContent"]["total"],
        0
    );
    let mut changed: Value = serde_json::from_slice(&fs::read(&f.pool).unwrap()).unwrap();
    changed["groups"]["test"]["limit"] = json!(9);
    fs::write(&f.pool, changed.to_string()).unwrap();
    let denied = s.call(2, "brief", json!({}));
    assert_eq!(denied["result"]["isError"], true);
    assert!(!denied.to_string().contains(&f.scope));
    s.finish();
    f.refused(&["mcp", "--agent", "alice", "--expect-pool", &f.scope]);
}

#[test]
fn add_client_is_revision_bound_and_grants_neither_a_worker_nor_team_sharing() {
    let mut fx = Fixture::new();
    fx.init(false);
    let baseline = fx.get(&["team", "status"]);
    let revision = baseline["revision"].to_string();
    let add = |id, provider| {
        [
            "team",
            "--expect-pool",
            &fx.scope,
            "add-client",
            "--id",
            id,
            "--provider",
            provider,
            "--revision",
            &revision,
        ]
    };
    for name in ["operator", "leader", "alice", "gb-user", "invalid.name"] {
        fx.refused(&add(name, "custom"));
    }
    fx.refused(&add("peer", "invalid provider"));
    assert_eq!(fx.get(&["team", "status"]), baseline);
    let result = fx.get(&add("peer", "openai"));
    assert_eq!(result["share_all"], false);
    let agent = result["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == "peer")
        .unwrap();
    assert_eq!(agent["channel"], "mcp");
    assert!(agent["worker"].is_null());
    assert_eq!(agent["parent"], "leader");
    assert_eq!(agent["provider"], "openai");
    fx.refused(&add("other", "openai"));
    let config = [
        "mcp",
        "--agent",
        "peer",
        "--config",
        "--expect-pool",
        &fx.scope,
    ];
    fx.refused(&config);
    fx.get(&[
        "team",
        "sharing",
        "all",
        "--revision",
        &result["revision"].to_string(),
    ]);
    let client = fx.get(&config);
    let args = &client["mcpServers"]["spool-team"]["args"];
    assert_eq!(args[4], "peer");
    assert_eq!(args[6], fx.scope);
    assert_eq!(args.as_array().unwrap().len(), 7);
    assert!(
        fx.get(&["team", "status"])["messages"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn installed_proposal_client_is_bound_to_one_reviewed_writer_request() {
    let mut f = Fixture::new();
    f.install();
    f.init(true);
    let folder = f.pool.parent().unwrap();
    let source = folder.join("input");
    fs::create_dir_all(source.join("src")).unwrap();
    fs::write(source.join("src/value.txt"), "old\n").unwrap();
    fs::write(source.join("guide.txt"), "Only edit value.txt.").unwrap();
    fs::write(source.join("hidden"), "PRIVATE_UNLISTED").unwrap();
    let mission = json!({
        "version":1,"family":"example","goal":"Return the new value.","root":"input",
        "files":["src/value.txt","guide.txt"],"writable":["src/value.txt"],
        "verify":["PRIVATE_VERIFIER_NEVER_RUN"],"budget":1,"timeout_ms":2000
    });
    fs::write(folder.join("task.json"), mission.to_string()).unwrap();
    f.input(
        &[
            "team", "send", "--from", "operator", "--to", "alice", "--id", "private",
        ],
        json!({"text":"PRIVATE_MAIL"}),
    );

    let mut offer = vec![
        "team",
        "--expect-pool",
        &f.scope,
        "proposal",
        "offer",
        "task.json",
        "--agent",
        "alice",
        "--id",
        "repair",
    ];
    let preview = f.get(&offer);
    let config = |agent, id| ["mcp", "--config", "--agent", agent, "--proposal", id];
    f.refused(&config("alice", "repair"));
    offer.extend(["--expect", preview["offer_sha256"].as_str().unwrap()]);
    f.get(&offer);
    for (agent, id) in [
        ("alice", "other"),
        ("bob", "repair"),
        ("operator", "repair"),
        ("leader", "repair"),
        ("alice", "../repair"),
        ("alice", ""),
    ] {
        f.refused(&config(agent, id));
    }
    f.refused(&[
        "mcp",
        "--agent",
        "alice",
        "--proposal",
        "repair",
        "--expect-pool",
        &"0".repeat(64),
    ]);
    let mut team = f.server(&["--contribute"]);
    assert_eq!(
        team.proposal(1, "request", json!({}))["error"]["code"],
        -32602
    );
    team.finish();

    let mut read = f.server(&["--proposal", "repair", "--structured"]);
    let list = read.modern(1, "tools/list", json!({}));
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "spool_proposal_request");
    assert_eq!(
        read.proposal(2, "submit", json!({}))["error"]["code"],
        -32602
    );
    assert_eq!(read.call(3, "inbox", json!({}))["error"]["code"], -32602);
    assert_eq!(
        read.proposal(4, "request", json!({"id":"other"}))["result"]["isError"],
        true
    );
    let answer = read.proposal(5, "request", json!({}));
    assert!(!answer.to_string().contains("PRIVATE"));
    assert!(!answer.to_string().contains(&f.scope));
    let packet = &answer["result"]["structuredContent"];
    let digest = packet["request_sha256"].as_str().unwrap();
    assert_eq!(digest.len(), 64);
    assert_eq!(
        packet,
        &json!({
            "version":1,"agent":"alice","id":"repair","request_sha256":digest,"role":"writer",
            "goal":mission["goal"],"writable":mission["writable"],
            "files":{"src/value.txt":"old\n","guide.txt":"Only edit value.txt."}
        })
    );
    assert_eq!(
        serde_json::from_str::<Value>(answer["result"]["content"][0]["text"].as_str().unwrap())
            .unwrap(),
        *packet
    );
    read.finish();

    let mut writer = f.server(&["--proposal", "repair", "--contribute", "--structured"]);
    let listed = writer.modern(1, "tools/list", json!({}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 2);
    assert_eq!(tools[1]["name"], "spool_proposal_submit");
    assert_eq!(
        writer.call(
            2,
            "send",
            json!({"to":"bob","id":"unwanted","text":"PRIVATE"})
        )["error"]["code"],
        -32602
    );
    assert_eq!(
        writer.proposal(3, "request", json!({}))["result"]["structuredContent"],
        *packet
    );
    let edits = json!({"src/value.txt":"new π\n"});
    for (n, bad) in [
        json!({"request_sha256":"0".repeat(64),"edits":edits}),
        json!({"request_sha256":digest,"edits":{"hidden":"PRIVATE"}}),
        json!({"request_sha256":digest,"edits":{"guide.txt":"PRIVATE"}}),
        json!({"request_sha256":digest,"edits":edits,"id":"other"}),
    ]
    .into_iter()
    .enumerate()
    {
        let result = writer.proposal(n as u64 + 4, "submit", bad);
        assert_eq!(result["result"]["isError"], true);
        assert!(!result.to_string().contains("PRIVATE"));
    }
    let submit = json!({"request_sha256":digest,"edits":edits});
    let result = writer.proposal(8, "submit", submit.clone());
    let mut receipt = result["result"]["structuredContent"].clone();
    assert_eq!(receipt["status"], "submitted");
    assert_eq!(receipt["replayed"], false);
    assert_eq!(receipt["request_sha256"], digest);
    assert_eq!(receipt["submission_sha256"].as_str().unwrap().len(), 64);
    assert!(!result.to_string().contains("new π"));
    receipt["replayed"] = json!(true);
    assert_eq!(
        writer.proposal(9, "submit", submit.clone())["result"]["structuredContent"],
        receipt
    );
    let changed = json!({"request_sha256":digest,"edits":{"src/value.txt":"different"}});
    assert_eq!(
        writer.proposal(10, "submit", changed)["result"]["isError"],
        true
    );
    let revision = f.get(&["team", "status"])["revision"].to_string();
    f.get(&["team", "sharing", "local", "--revision", &revision]);
    f.refused(&config("alice", "repair"));
    assert_eq!(
        writer.proposal(11, "request", json!({}))["result"]["isError"],
        true
    );
    assert_eq!(
        writer.proposal(12, "submit", submit)["result"]["isError"],
        true
    );
    writer.finish();
    assert_eq!(
        fs::read_to_string(source.join("src/value.txt")).unwrap(),
        "old\n"
    );
    assert!(!folder.join(".spool/capacity.json").exists());
    assert!(!folder.join(".spool/queue").exists());
}

#[test]
fn team_mcp_rejects_bidi_controls_and_bare_carriage_returns_in_text() {
    let mut f = Fixture::new();
    f.init(true);
    let mut s = f.server(&["--contribute", "--structured"]);
    for (id, text) in [(1, "safe\u{202e}spoof"), (2, "safe\rspoof")] {
        let note = s.call(
            id,
            "remember",
            json!({"id":format!("bad-{id}"),"text":text}),
        );
        assert_eq!(note["result"]["isError"], true, "{note}");
        let advice = note["result"]["content"][0]["text"].as_str().unwrap();
        assert!(advice.contains("Invalid arguments"), "{advice}");
        let sent = s.call(
            id + 10,
            "send",
            json!({"id":format!("msg-{id}"),"to":"bob","text":text}),
        );
        assert_eq!(sent["result"]["isError"], true, "{sent}");
        let advice = sent["result"]["content"][0]["text"].as_str().unwrap();
        assert!(advice.contains("Invalid arguments"), "{advice}");
    }
    s.finish();
    assert_eq!(f.get(&["team", "status"])["revision"], 1);
}

#[test]
fn unknown_changelog_version_tells_client_to_omit_version() {
    let mut f = Fixture::new();
    f.init(true);
    let mut s = f.server(&[]);
    let missing = s.modern(
        1,
        "tools/call",
        json!({"name":"spool_changelog","arguments":{"version":"9999.0.0"}}),
    );
    assert_eq!(missing["result"]["isError"], true, "{missing}");
    let advice = missing["result"]["content"][0]["text"].as_str().unwrap();
    assert!(advice.contains("Leave out `version`"), "{advice}");
    let all = s.modern(
        2,
        "tools/call",
        json!({"name":"spool_changelog","arguments":{}}),
    );
    assert_eq!(all["result"]["isError"], false, "{all}");
    s.finish();
}

#[test]
fn docs_with_both_find_and_page_tells_client_not_to_combine_them() {
    let mut f = Fixture::new();
    f.init(true);
    let mut s = f.server(&[]);
    let both = s.modern(
        1,
        "tools/call",
        json!({"name":"spool_docs","arguments":{"find":"queue","page":"queue"}}),
    );
    assert_eq!(both["result"]["isError"], true, "{both}");
    let advice = both["result"]["content"][0]["text"].as_str().unwrap();
    assert!(advice.contains("not both"), "{advice}");
    let list = s.modern(2, "tools/call", json!({"name":"spool_docs","arguments":{}}));
    assert_eq!(list["result"]["isError"], false, "{list}");
    s.finish();
}

#[cfg(unix)]
#[test]
fn repeated_public_mcp_calls_reuse_cached_output_until_the_binary_changes() {
    use std::os::unix::fs::PermissionsExt;
    let mut f = Fixture::new();
    f.install();
    f.init(true);
    let mut s = f.server(&[]);
    let real = f.exe.with_extension("real");
    fs::rename(&f.exe, &real).unwrap();
    let log = f.root.path().join("calls.log");
    let write_wrapper = || {
        let script = format!(
            "#!/bin/sh\necho call >> '{}'\nexec '{}' \"$@\"\n",
            log.display(),
            real.display()
        );
        let tmp = f.exe.with_extension("next");
        fs::write(&tmp, script).unwrap();
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755)).unwrap();
        fs::rename(&tmp, &f.exe).unwrap();
    };
    write_wrapper();
    let mut first_text = String::new();
    for id in 1..=4 {
        let res = s.modern(
            id,
            "tools/call",
            json!({"name":"spool_changelog","arguments":{}}),
        );
        assert_eq!(res["result"]["isError"], false, "{res}");
        let text = res["result"]["content"][0]["text"].as_str().unwrap();
        if id == 1 {
            first_text = text.to_owned();
        } else {
            assert_eq!(text, first_text);
        }
    }
    assert_eq!(fs::read_to_string(&log).unwrap().lines().count(), 1);
    write_wrapper();
    let refreshed = s.modern(
        5,
        "tools/call",
        json!({"name":"spool_changelog","arguments":{}}),
    );
    assert_eq!(refreshed["result"]["isError"], false, "{refreshed}");
    assert_eq!(fs::read_to_string(&log).unwrap().lines().count(), 2);
    s.finish();
}

#[test]
fn proposal_mcp_rejects_spool_state_paths_before_calling_cli() {
    let mut f = Fixture::new();
    f.init(true);
    let folder = f.pool.parent().unwrap();
    let source = folder.join("input");
    fs::create_dir_all(source.join("src")).unwrap();
    fs::write(source.join("src/value.txt"), "old\n").unwrap();
    let mission = json!({
        "version":1,"family":"example","goal":"Return the new value.","root":"input",
        "files":["src/value.txt"],"writable":["src/value.txt"],
        "verify":["PRIVATE_VERIFIER_NEVER_RUN"],"budget":1,"timeout_ms":2000
    });
    fs::write(folder.join("task.json"), mission.to_string()).unwrap();
    let mut offer = vec![
        "team",
        "--expect-pool",
        &f.scope,
        "proposal",
        "offer",
        "task.json",
        "--agent",
        "alice",
        "--id",
        "repair",
    ];
    let preview = f.get(&offer);
    offer.extend(["--expect", preview["offer_sha256"].as_str().unwrap()]);
    f.get(&offer);
    let mut writer = f.server(&["--proposal", "repair", "--contribute", "--structured"]);
    let packet = writer.proposal(1, "request", json!({}))["result"]["structuredContent"].clone();
    let digest = packet["request_sha256"].as_str().unwrap();
    for (id, path) in [(2, ".spool/team.json"), (3, "sub/.SPOOL/state")] {
        let result = writer.proposal(
            id,
            "submit",
            json!({"request_sha256":digest,"edits":{(path):"bad"}}),
        );
        assert_eq!(result["result"]["isError"], true, "{result}");
        let advice = result["result"]["content"][0]["text"].as_str().unwrap();
        assert!(advice.contains("Invalid arguments"), "{advice}");
    }
    writer.finish();
}

#[cfg(unix)]
#[test]
fn proposal_mcp_rejects_mismatched_digest_or_read_only_edits_before_calling_cli() {
    use std::os::unix::fs::PermissionsExt;
    let mut f = Fixture::new();
    f.install();
    f.init(true);
    let folder = f.pool.parent().unwrap();
    let source = folder.join("input");
    fs::create_dir_all(source.join("src")).unwrap();
    fs::write(source.join("src/value.txt"), "old\n").unwrap();
    fs::write(source.join("guide.txt"), "Only edit value.txt.").unwrap();
    let mission = json!({
        "version":1,"family":"example","goal":"Return the new value.","root":"input",
        "files":["src/value.txt","guide.txt"],"writable":["src/value.txt"],
        "verify":["PRIVATE_VERIFIER_NEVER_RUN"],"budget":1,"timeout_ms":2000
    });
    fs::write(folder.join("task.json"), mission.to_string()).unwrap();
    let mut offer = vec![
        "team",
        "--expect-pool",
        &f.scope,
        "proposal",
        "offer",
        "task.json",
        "--agent",
        "alice",
        "--id",
        "repair",
    ];
    let preview = f.get(&offer);
    offer.extend(["--expect", preview["offer_sha256"].as_str().unwrap()]);
    f.get(&offer);
    let mut writer = f.server(&["--proposal", "repair", "--contribute", "--structured"]);
    let real = f.exe.with_extension("real");
    fs::rename(&f.exe, &real).unwrap();
    let log = f.root.path().join("calls.log");
    let script = format!(
        "#!/bin/sh\necho call >> '{}'\nexec '{}' \"$@\"\n",
        log.display(),
        real.display()
    );
    let tmp = f.exe.with_extension("next");
    fs::write(&tmp, script).unwrap();
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755)).unwrap();
    fs::rename(&tmp, &f.exe).unwrap();
    let packet = writer.proposal(1, "request", json!({}))["result"]["structuredContent"].clone();
    let digest = packet["request_sha256"].as_str().unwrap();
    assert_eq!(fs::read_to_string(&log).unwrap().lines().count(), 1);
    for n in 0..5 {
        let wrong_digest = writer.proposal(
            n * 2 + 2,
            "submit",
            json!({"request_sha256":"0".repeat(64),"edits":{"src/value.txt":"new\n"}}),
        );
        assert_eq!(wrong_digest["result"]["isError"], true, "{wrong_digest}");
        let advice = wrong_digest["result"]["content"][0]["text"]
            .as_str()
            .unwrap();
        assert!(advice.contains("Invalid arguments"), "{advice}");
        let read_only = writer.proposal(
            n * 2 + 3,
            "submit",
            json!({"request_sha256":digest,"edits":{"guide.txt":"bad"}}),
        );
        assert_eq!(read_only["result"]["isError"], true, "{read_only}");
        let advice = read_only["result"]["content"][0]["text"].as_str().unwrap();
        assert!(advice.contains("Invalid arguments"), "{advice}");
    }
    assert_eq!(fs::read_to_string(&log).unwrap().lines().count(), 1);
    writer.finish();
}
