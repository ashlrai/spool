//! Phones reach a factory only through a pairing code, a known address and a
//! fixed list of actions. Everything here stays on this computer.
#[path = "support/fenced.rs"]
mod fenced;

use fenced::{fenced, skipped};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const WORKER: &str = r#"
import json, sys, time
from pathlib import Path
root = Path(sys.argv[1])
if "--probe" in sys.argv:
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
    sys.exit(0)
request = json.load(sys.stdin)
with (root / "goals").open("a") as log:
    print(json.dumps([request["goal"], request["files"]]), file=log)
if "answer.json" in request["files"]:
    deadline = time.monotonic() + 20
    while (root / "think").exists() and time.monotonic() < deadline:
        time.sleep(0.02)
    offers = root / "offers.json"
    more = json.loads(offers.read_text()) if offers.exists() else {}
    edits = {"answer.json": json.dumps({"answer": "Two jobs are ready.", "action": "queue", **more})}
else:
    (root / "started").touch()
    deadline = time.monotonic() + 20
    while (root / "hold").exists() and time.monotonic() < deadline:
        time.sleep(0.02)
    wrong = root / "wrong"
    edits = {"code": "wrong\n" if wrong.exists() else "fixed\n"}
    wrong.unlink(missing_ok=True)
    if (root / "asks").exists():
        print(json.dumps(dict(brief="Ask the operator: Which one?", edits={})))
        sys.exit(0)
print(json.dumps(dict(brief="done", edits=edits)))
"#;

struct Factory {
    dir: tempfile::TempDir,
    server: Option<Child>,
    port: u16,
}

impl Drop for Factory {
    fn drop(&mut self) {
        if let Some(server) = &mut self.server {
            let _ = server.kill();
            let _ = server.wait();
        }
    }
}

impl Factory {
    fn new(flags: &[&str]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("worker.py"), WORKER).unwrap();
        fs::write(root.join("code"), "broken\n").unwrap();
        let python = if cfg!(windows) { "python" } else { "python3" };
        let pool = json!({"version":1,"default":"solo",
            "resources":{"solo":{"group":"here","units":1,"context_bytes":32768,"probe":true,
                "command":[python,"-I","-S",root.join("worker.py"),root]}},
            "groups":{"here":{"billing":"local","slots":1,"limit":30}},
            "actions":{"solo":{"writer":"solo"}}});
        fs::write(root.join("pool.json"), pool.to_string()).unwrap();
        let check = "import sys;sys.exit(open('code').read().replace('\\r','')!='fixed\\n')";
        fs::write(
            root.join("m.json"),
            json!({"version":1,"family":"repair","goal":"Fix the code file.","root":".","files":["code"],
                "writable":["code"],"verify":[python,"-c",check],"budget":2,"timeout_ms":30000})
            .to_string(),
        )
        .unwrap();
        let mut factory = Self {
            dir,
            server: None,
            port: 0,
        };
        factory.serve(flags);
        factory
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_spool"));
        command
            .current_dir(self.root())
            .env("PATH", format!("{}:/usr/bin:/bin", self.root().display()))
            .env("XDG_CONFIG_HOME", self.root().join("config"))
            .args(args);
        if cfg!(windows) {
            command.env("PATH", std::env::var_os("PATH").unwrap());
        }
        command
    }

    /// As the app starts it.
    fn serve(&mut self, flags: &[&str]) {
        self.listen(&[&["--attached"], flags].concat());
    }

    /// As in a terminal without a flag of the app.
    fn listen(&mut self, flags: &[&str]) {
        let mut child = self
            .command(&["remote", "serve", "--port", "0"])
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("SPOOL_IO_COUNTS_FILE", self.root().join("io.json"))
            .args(flags)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let hello: Value = serde_json::from_str(&line).unwrap();
        let address = hello["address"].as_str().unwrap();
        self.port = address.rsplit(':').next().unwrap().parse().unwrap();
        self.server = Some(child);
    }

    fn json(&self, args: &[&str]) -> Value {
        let out = self.command(args).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?}: {err}");
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn pair_code(&self) -> String {
        let pair = self.json(&["remote", "pair", "--url", "https://phone.example.test"]);
        pair["code"].as_str().unwrap().into()
    }

    /// Send exactly these bytes and return the status and body.
    fn raw(&self, request: &str) -> (u16, String) {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        let status = reply[9..12].parse().unwrap();
        (status, reply.split_once("\r\n\r\n").unwrap().1.into())
    }

    fn send(&self, path: &str, token: &str, body: Option<Value>, headers: &str) -> (u16, Value) {
        let body = body.map(|b| b.to_string());
        let host = format!("127.0.0.1:{}", self.port);
        let mut head = format!(
            "{} {path} HTTP/1.1\r\n",
            if body.is_some() { "POST" } else { "GET" }
        );
        if !headers.to_ascii_lowercase().contains("host:") {
            head += &format!("Host: {host}\r\nOrigin: http://{host}\r\n");
        }
        if !token.is_empty() {
            head += &format!("Authorization: Bearer {token}\r\n");
        }
        if let Some(body) = &body {
            head += &format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                body.len()
            );
        }
        let (status, text) = self.raw(&format!("{head}{headers}\r\n{}", body.unwrap_or_default()));
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    fn get(&self, path: &str, token: &str) -> (u16, Value) {
        self.send(path, token, None, "")
    }
    fn post(&self, path: &str, token: &str, body: Value) -> (u16, Value) {
        self.send(path, token, Some(body), "")
    }

    fn join(&self) -> String {
        let code = self.pair_code();
        let (status, joined) = self.post("/api/pair", "", json!({"code":code,"name":"Test phone"}));
        assert_eq!(status, 200, "{joined}");
        joined["token"].as_str().unwrap().into()
    }

    fn until(&self, what: &str, done: impl Fn() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(60), "no {what}");
            thread::sleep(Duration::from_millis(30));
        }
    }
}

/// What the leader offers with its next answers.
fn offers(factory: &Factory, steps: &[&str]) {
    let step = |what: &&str| json!({"do":what, "why":"The tests fail."});
    let steps: Vec<_> = steps.iter().map(step).collect();
    let more = json!({"action":"pause", "do":steps});
    fs::write(factory.root().join("offers.json"), more.to_string()).unwrap();
}

#[test]
fn a_phone_does_what_the_leader_offers_and_takes_it_back() {
    let factory = Factory::new(&["--leader", "solo", "--live"]);
    let token = factory.join();
    offers(&factory, &["pause", "again"]);
    let ask = json!({"message":"Stop everything."});
    let (_, asked) = factory.post("/api/leader", &token, ask);
    let steps = || factory.get("/api/leader", &token).1["turns"][0]["steps"].clone();
    let offered = steps();
    let first = &offered[0];
    assert_eq!(
        (&first["says"], &first["state"], &first["away"]),
        (&json!("Pause the queue"), &json!("offered"), &json!(true))
    );
    let press = |step: u8, undo: bool| {
        let body = json!({"turn":asked["id"], "step":step, "undo":undo});
        factory.post("/api/step", &token, body)
    };
    let paused = || factory.get("/api/state", &token).1["queue"]["paused"].clone();
    assert_eq!(paused(), false);
    assert_eq!(press(1, false), (200, json!({"done":true})));
    assert_eq!(paused(), true);
    // A second tap, or one on another phone, does nothing twice.
    assert_eq!(press(1, false).0, 409);
    assert_eq!(
        (&steps()[0]["state"], &steps()[0]["undo"]),
        (&json!("done"), &json!(true))
    );
    assert_eq!(press(1, true).0, 200);
    assert_eq!(paused(), false);
    // Without --start nothing begins work from here, whoever proposes it.
    assert_eq!(offered[1]["away"], false);
    let (status, why) = press(2, false);
    assert_eq!(status, 409, "{why}");
    assert!(why["error"].as_str().unwrap().contains("turned off"));
    assert_eq!(press(3, false).0, 409);
}

#[test]
fn the_answers_of_the_leader_name_no_file_on_a_phone() {
    let factory = Factory::new(&["--leader", "solo", "--live"]);
    let token = factory.join();
    let step = json!({"do":"pause", "why":"See src/pay/keys.py."});
    let says = "The login failed, because /Users/me/client/billing_acme.py is gone. See test_a.py.";
    let more = json!({"answer":says, "action":"pause", "do":[step]});
    fs::write(factory.root().join("offers.json"), more.to_string()).unwrap();
    let ask = "Why did src/login.py fail?";
    let sent = factory.post("/api/leader", &token, json!({"message":ask}));
    assert_eq!(sent.0, 200);
    let turn = factory.get("/api/leader", &token).1["turns"][0].take();
    assert_eq!(turn["message"], ask);
    assert_eq!(
        turn["answer"],
        "The login failed, because a file is gone. See a file."
    );
    assert_eq!(turn["steps"][0]["why"], "See a file.");
    // A follow-up still reaches the leader with the names that the first answer used.
    let sent = factory.post(
        "/api/leader",
        &token,
        json!({"message":"Use the second file."}),
    );
    assert_eq!(sent.0, 200);
    let goals = fs::read_to_string(factory.root().join("goals")).unwrap();
    assert!(goals.contains("test_a.py"), "{goals}");
    let turn = factory.get("/api/leader", &token).1["turns"][0].take();
    assert_eq!(turn["message"], "Use the second file.");
}

#[test]
fn a_phone_whose_pairing_reply_got_lost_asks_once_more() {
    let factory = Factory::new(&[]);
    let code = factory.pair_code();
    // As many letters as the field takes, whatever their size.
    let name = "ü".repeat(40);
    let pair = |attempt: &str| {
        let body = json!({"code":code, "name":name, "attempt":attempt.repeat(32)});
        factory.post("/api/pair", "", body)
    };
    let (status, first) = pair("a");
    assert_eq!(status, 200, "{first}");
    assert_eq!(pair("a"), (200, first.clone()));
    assert_eq!(pair("b").0, 403);
    let devices = factory.json(&["remote", "devices"])["devices"].clone();
    assert_eq!(
        (devices.as_array().unwrap().len(), &devices[0]["name"]),
        (1, &json!(name))
    );

    // A page tells by this whether the same factory still answers at its address.
    let token = first["token"].as_str().unwrap();
    let state = factory.get("/api/state", token).1;
    let (status, refused) = factory.get("/api/state", "another");
    assert_eq!(status, 401);
    for reply in [&state, &refused] {
        assert_eq!(reply["factory"], first["factory"]);
    }
    let other = Factory::new(&[]).get("/api/state", "another").1;
    assert_ne!(other["factory"], first["factory"]);
}

#[test]
fn a_comment_on_a_change_never_reaches_a_phone() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    factory.json(&["queue", "add", "m.json", "--id", "job"]);
    factory.json(&["queue", "work"]);
    let comment = "Keep the newline.";
    factory.json(&["queue", "revise", "job", "--id", "job-2", comment]);
    for path in ["/api/state", "/api/jobs/job-2"] {
        let (status, shown) = factory.get(path, &token);
        assert_eq!(status, 200);
        let shown = shown.to_string();
        assert!(
            shown.contains("job-2") && !shown.contains("newline"),
            "{shown}"
        );
    }
}

/// Another version of the pool, as after any edit of it.
fn edit_pool(factory: &Factory) {
    let path = factory.root().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let limit = &mut pool["groups"]["here"]["limit"];
    *limit = json!(limit.as_u64().unwrap() + 1);
    fs::write(&path, pool.to_string()).unwrap();
}

/// The jobs that a phone lists, with their state. A reading is kept for a second.
fn listed(factory: &Factory, token: &str) -> Vec<(String, String)> {
    thread::sleep(Duration::from_secs(1));
    let (status, state) = factory.get("/api/state", token);
    assert_eq!(status, 200, "{state}");
    let text = |v: &Value| v.as_str().unwrap().to_owned();
    let jobs = state["jobs"].as_array().unwrap().iter();
    jobs.map(|j| (text(&j["id"]), text(&j["status"]))).collect()
}

#[test]
fn a_phone_still_lists_the_jobs_after_an_edit_of_the_pool() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    factory.json(&["queue", "add", "m.json", "--id", "over"]);
    factory.json(&["queue", "work"]);
    factory.json(&["queue", "add", "m.json", "--id", "works"]);
    fs::write(factory.root().join("hold"), "").unwrap();
    fs::remove_file(factory.root().join("started")).unwrap();
    let mut shift = factory
        .command(&["queue", "work"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    factory.until("call", || factory.root().join("started").exists());
    factory.json(&["queue", "add", "m.json", "--id", "waits"]);
    // It was approved for the pool as it was, so nobody takes it along.
    factory.json(&["queue", "add", "m.json", "--id", "pinned"]);
    let receipt = factory.root().join(".spool/queue/jobs/pinned/receipt.json");
    let mut pinned: Value = serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
    pinned["grant_sha256"] = json!("a".repeat(64));
    fs::write(&receipt, pinned.to_string()).unwrap();
    assert_eq!(listed(&factory, &token).len(), 4);

    edit_pool(&factory);
    let jobs = listed(&factory, &token);
    let jobs: Vec<_> = jobs.iter().map(|(id, is)| (&id[..], &is[..])).collect();
    let ended = ("over", "verified");
    assert_eq!(jobs, [("works", "running"), ("waits", "queued"), ended]);
    let tip = factory.get("/api/companion", &token).1["tip"].clone();
    assert_eq!(tip, "Spool: 1 job at work");
    // What was done stays done.
    let queue = factory.get("/api/state", &token).1["queue"].clone();
    let counts = json!({"queued":1,"running":1,"verified":1});
    assert_eq!(queue["counts"], counts, "{queue}");
    fs::remove_file(factory.root().join("hold")).unwrap();
    assert!(shift.wait().unwrap().success());
}

#[test]
fn a_phone_sees_each_try_at_a_job_and_whether_its_check_passed() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    let mission = factory.root().join("m.json");
    let mut twice: Value = serde_json::from_slice(&fs::read(&mission).unwrap()).unwrap();
    twice["attempts"] = json!(2);
    fs::write(&mission, twice.to_string()).unwrap();
    factory.json(&["queue", "add", "m.json", "--id", "job"]);
    let tries = || factory.get("/api/jobs/job", &token).1["tries"].clone();
    assert_eq!(tries(), json!([]));

    fs::write(factory.root().join("wrong"), "").unwrap();
    factory.json(&["queue", "work"]);
    let tries = tries();
    let row = |at: usize| (&tries[at]["worker"], &tries[at]["passed"]);
    assert_eq!(tries.as_array().unwrap().len(), 2, "{tries}");
    assert_eq!(row(0), (&json!("solo"), &json!(false)));
    assert_eq!(row(1), (&json!("solo"), &json!(true)));
    assert!(tries[1]["at"].as_u64().unwrap() >= tries[0]["at"].as_u64().unwrap());
}

#[test]
fn a_job_that_is_stuck_stays_on_the_phone_behind_any_number_of_newer_ones() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    let add = |id: &str| factory.json(&["queue", "add", "m.json", "--id", id]);
    let edit = |id: &str, status: &str, at: u64| {
        let path = factory.root().join(".spool/queue/jobs").join(id);
        let path = path.join("receipt.json");
        let mut row: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        (row["status"], row["updated_at"]) = (json!(status), json!(at));
        fs::write(path, row.to_string()).unwrap();
    };
    let at = Chat::now() - 1000;
    add("stuck");
    edit("stuck", "blocked", at - 500);
    for n in 0..45 {
        add(&format!("waits-{n}"));
        edit(&format!("waits-{n}"), "queued", at - 100 + n);
        add(&format!("over-{n}"));
        edit(&format!("over-{n}"), "verified", at + n);
    }
    let jobs = listed(&factory, &token);
    assert_eq!(jobs[0], ("stuck".into(), "blocked".into()), "{jobs:?}");
    let count = |state: &str| jobs.iter().filter(|(_, is)| is == state).count();
    assert_eq!((count("queued"), count("verified")), (39, 20), "{jobs:?}");
    // The latest results, and those that begin next, in their order.
    let has = |id: &str| jobs.iter().any(|(job, _)| job == id);
    assert!(has("over-44") && has("over-25") && !has("over-24"));
    let waits = jobs[1..40].iter().map(|(job, _)| job.clone());
    let next = (0..39).map(|n| format!("waits-{n}"));
    assert_eq!(Vec::from_iter(waits), Vec::from_iter(next));
}

#[test]
fn a_phone_companion_shows_a_running_job_and_its_end() {
    let factory = Factory::new(&[]);
    assert_eq!(factory.get("/api/companion", "").0, 401);
    let token = factory.join();
    let picture = || factory.get("/api/companion", &token);
    let (status, rest) = picture();
    assert_eq!(status, 200, "{rest}");
    assert_eq!(rest["threads"], json!([]));
    assert_eq!(rest["running"], 0);

    factory.json(&["queue", "add", "m.json", "--id", "job"]);
    fs::write(factory.root().join("hold"), "").unwrap();
    let mut shift = factory
        .command(&["queue", "work"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    factory.until("running", || {
        picture().1["threads"].as_array().is_some_and(|threads| {
            threads
                .iter()
                .any(|thread| thread["id"] == "job" && thread["passed"].is_null())
        })
    });
    let running = picture().1;
    assert_eq!(running["running"], 1);
    let said = shown(&running);
    assert!(
        said.contains("1 job at work") && said.contains("job") && said.contains("at work"),
        "{said}"
    );

    fs::remove_file(factory.root().join("hold")).unwrap();
    assert!(shift.wait().unwrap().success());
    factory.until("end", || {
        picture().1["threads"].as_array().is_some_and(|threads| {
            threads
                .iter()
                .any(|thread| thread["id"] == "job" && thread["passed"] == true)
        })
    });
    let ended = picture().1;
    assert_eq!(ended["running"], 0);
    let said = shown(&ended);
    assert!(
        said.contains("At rest") && said.contains("job") && said.contains("Passed"),
        "{said}"
    );

    factory.json(&["remote", "revoke", "--all"]);
    assert_eq!(factory.get("/api/companion", &token).0, 401);
    assert_eq!(factory.get("/api/companion", "").0, 401);

    let host = format!("Host: 127.0.0.1:{}\r\n", factory.port);
    let (status, page) = factory.raw(&format!("GET /companion HTTP/1.1\r\n{host}\r\n"));
    assert_eq!(status, 200);
    assert!(page.contains("/companion.js") && page.contains("/companion.webmanifest"));
    assert!(page.contains("apple-mobile-web-app-capable"));
    let (_, script) = factory.raw(&format!("GET /companion.js HTTP/1.1\r\n{host}\r\n"));
    assert!(script.contains("/api/companion"));
    assert!(
        !script.contains("https://")
            && !script.contains("http://")
            && !script.contains("innerHTML")
    );
}

/// What the companion page writes for this scene, as a person would read it.
fn shown(scene: &Value) -> String {
    let page = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/remote/page/companion.js");
    let script = r#"
const fs = require('fs');
const scene = JSON.parse(process.argv[1]);
const nodes = {};
function node(id) {
  return nodes[id] ??= { id, textContent: '', hidden: false, children: [], className: '',
    append(...kids) { this.children.push(...kids); },
    replaceChildren(...kids) { this.children = kids; },
    getContext() { return null; } };
}
global.document = { getElementById: node, createElement: () => node('n' + Math.random()) };
global.localStorage = { getItem: () => null };
global.matchMedia = () => ({ matches: true });
global.fetch = async () => ({ ok: true, status: 200, json: async () => scene });
eval(fs.readFileSync(process.argv[2], 'utf8'));
paint(scene);
const walk = n => [n.textContent, ...(n.children || []).map(walk)].filter(Boolean).join(' ');
process.stdout.write([walk(nodes.answer), walk(nodes.threads)].filter(Boolean).join(' '));
"#;
    let out = Command::new("node")
        .args(["-e", script, &scene.to_string(), page.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn a_phone_pairs_once_watches_steers_and_can_be_removed() {
    let factory = Factory::new(&[]);
    assert_eq!(factory.get("/api/state", "").0, 401);
    let token = factory.join();
    factory.json(&["queue", "add", "m.json", "--id", "job"]);

    let (status, state) = factory.get("/api/state", &token);
    assert_eq!(status, 200);
    assert_eq!(state["jobs"][0]["id"], "job");
    assert_eq!(state["can"], json!({"start":null,"leader":false}));
    // Local paths and commands never leave the computer.
    let text = state.to_string();
    assert!(!text.contains("worker.py") && !text.contains(factory.root().to_str().unwrap()));

    let note = json!({"id":"job","text":"Keep the newline."});
    assert_eq!(factory.post("/api/note", &token, note).0, 200);
    let (_, job) = factory.get("/api/jobs/job", &token);
    assert_eq!(job["goal"], "Fix the code file.");
    assert_eq!(job["files"], 1, "a count, without the names");
    assert_eq!(job["notes"]["notes"][0]["text"], "Keep the newline.");
    let act = |action: &str, id: Option<&str>| {
        factory.post("/api/queue", &token, json!({"action":action,"id":id}))
    };
    assert_eq!(act("pause", None).0, 200);
    assert_eq!(factory.get("/api/state", &token).1["queue"]["paused"], true);
    assert_eq!(act("resume", None).0, 200);
    assert_eq!(act("cancel", Some("job")).0, 200);
    assert_eq!(act("cancel", Some("../pool")).0, 409);
    assert_eq!(act("work", None).0, 409);
    // Without the operator's flags, a phone cannot start agents or talk to them.
    assert_eq!(
        factory.post("/api/start", &token, json!({"hours":0})).0,
        409
    );
    let ask = json!({"message":"hi"});
    assert_eq!(factory.post("/api/leader", &token, ask).0, 409);
    assert!(!factory.root().join("goals").exists());

    // The record keeps what was done, but no secrets and no words.
    let log = fs::read_to_string(factory.root().join(".spool/remote.log")).unwrap();
    assert!(log.contains("\"action\":\"note\"") && !log.contains("newline"));
    let book = fs::read_to_string(factory.root().join(".spool/remote.json")).unwrap();
    assert!(!book.contains(&token));

    let devices = factory.json(&["remote", "devices"]);
    assert_eq!(devices["serving"], true);
    assert_eq!(devices["devices"][0]["name"], "Test phone");
    let id = devices["devices"][0]["id"].as_str().unwrap();
    factory.json(&["remote", "revoke", id]);
    assert_eq!(factory.get("/api/state", &token).0, 401);
}

/// What a job was given is no longer what it was, so the next shift holds it.
fn hold(factory: &Factory, id: &str) {
    let given = factory.root().join(".spool/queue/jobs").join(id);
    let mut files = fs::read_dir(given.join("source")).unwrap();
    fs::write(files.next().unwrap().unwrap().path(), "changed\n").unwrap();
    factory.json(&["queue", "work"]);
}

#[test]
fn what_several_phones_do_at_once_is_one_line_each() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    thread::scope(|all| {
        for _ in 0..8 {
            all.spawn(|| {
                for _ in 0..80 {
                    // Nobody needs that job for a line about it.
                    let note = json!({"id":"none","text":"Mind the tests."});
                    factory.post("/api/note", &token, note);
                }
            });
        }
    });
    let log = fs::read_to_string(factory.root().join(".spool/remote.log")).unwrap();
    let rows = log.lines().map(serde_json::from_str::<Value>);
    let notes = rows.map(|row| row.expect("a whole line"));
    assert_eq!(notes.filter(|row| row["action"] == "note").count(), 640);
}

#[test]
fn a_phone_sees_what_waits_and_answers_it() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    let inbox = || factory.get("/api/state", &token).1["inbox"].clone();
    let post = |path: &str, body: Value| factory.post(path, &token, body);
    factory.json(&["queue", "add", "m.json", "--id", "job"]);
    hold(&factory, "job");
    let entry = &inbox()["entries"][0];
    assert_eq!(
        (&entry["id"], &entry["job"]),
        (&json!("changed-job"), &json!("job"))
    );
    assert_eq!(
        entry["answers"],
        json!([{"id":"retry","label":"I put it back","away":true,
                "then":"The next agent with room goes on with it."},
            {"id":"cancel","label":"Cancel it","away":true,
                "then":"Nobody does this work, and nothing of it is used."}])
    );
    assert_eq!(entry["nothing"], "If you do nothing, the work waits.");
    let retry = json!({"id":"changed-job","answer":"retry"});
    assert_eq!(post("/api/inbox", retry.clone()).0, 200);
    let started = &inbox()["entries"][0];
    assert_eq!(started["kind"], "start");
    // Nobody is asked twice, and what needs somebody at the computer stays there.
    let refused = |path: &str, body: Value| {
        let (status, said) = post(path, body);
        assert_eq!(status, 409, "{said}");
        said["error"].as_str().unwrap().to_owned()
    };
    assert_eq!(refused("/api/inbox", retry), "this is settled already");
    let start = |answer| json!({"id":started["id"],"answer":answer});
    assert!(refused("/api/inbox", start("open")).contains("only you can do this"));
    refused("/api/inbox", json!({"id":started["id"]}));
    // What takes longer than a phone waits goes on without it.
    let lock = fs::File::create(factory.root().join(".spool/inbox.lock")).unwrap();
    lock.lock().unwrap();
    let (status, said) = post("/api/inbox", start("go"));
    assert_eq!((status, &said["answered"]), (200, &json!([])));
    drop(lock);
    factory.until("answer", || inbox()["entries"] == json!([]));

    // It leaves a kind to Spool, but no sign-in.
    let always = |kind, on| json!({"kind":kind,"on":on});
    let on = |kind: &str| {
        let inbox = inbox();
        let mut rows = inbox["always"].as_array().unwrap().iter();
        rows.find(|row| row["kind"] == kind).unwrap()["on"].clone()
    };
    assert_eq!(post("/api/always", always("held", true)).0, 200);
    assert_eq!(on("held"), true);
    assert_eq!(post("/api/always", always("held", false)).0, 200);
    assert_eq!(on("held"), false);
    refused("/api/always", always("signin", true));

    // Nothing runs for a pool that nobody reviewed.
    let file = factory.root().join("pool.json");
    let pool = fs::read_to_string(&file).unwrap();
    factory.json(&["ask", "What now?"]);
    fs::write(&file, pool.replace("\"limit\":30", "\"limit\":31")).unwrap();
    assert!(refused("/api/always", always("held", true)).contains("Review it"));
    assert!(refused("/api/inbox", start("go")).contains("Review it"));
    let inbox = inbox();
    let entries = inbox["entries"].as_array().unwrap().iter();
    let kinds: Vec<_> = entries.map(|entry| &entry["kind"]).collect();
    assert_eq!(kinds, ["pool", "question"]);
    let text = inbox.to_string();
    assert!(
        !text.contains("\"away\":true") && !text.contains("\"text\""),
        "{text}"
    );
}

#[test]
fn a_button_that_is_gone_does_nothing_from_a_phone() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    fs::write(factory.root().join("asks"), "").unwrap();
    factory.json(&["queue", "add", "m.json", "--id", "job"]);
    factory.json(&["queue", "work"]);
    let state = factory.get("/api/state", &token).1;
    let entries = state["inbox"]["entries"].as_array().unwrap();
    let entry = entries.iter().find(|e| e["kind"] == "question").unwrap();
    assert_eq!(entry["answers"][0]["id"], "yourself");
    factory.stands("job", "failed");
    for answer in ["yourself", "what is that"] {
        let press = json!({"id":entry["id"],"answer":answer});
        let (status, said) = factory.post("/api/inbox", &token, press);
        assert_eq!(status, 409, "{said}");
        let why = said["error"].as_str().unwrap();
        assert!(why.contains("has changed since"), "{why}");
    }
    let jobs = factory.root().join(".spool/queue/jobs");
    assert!(!jobs.join("job-r2").exists());
}

#[test]
fn a_question_reaches_a_phone_without_the_names_of_files() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    let ask = [
        "ask",
        "May src/parse.rs change too?",
        "--choice",
        "Yes, and src/lib.rs",
        "--choice",
        "No",
    ];
    assert!(factory.json(&ask)["answer"].is_null());
    let state = factory.get("/api/state", &token).1;
    let entry = &state["inbox"]["entries"][0];
    assert_eq!(entry["ask"], "May a file change too?");
    let labels: Vec<_> = entry["answers"].as_array().unwrap().iter().collect();
    assert_eq!(labels[0]["label"], "Yes, and a file");
    assert_eq!(labels[2]["id"], "yourself");
    assert_eq!(entry["text"]["label"], "Say something else");
    let text = state.to_string();
    assert!(!text.contains(".rs") && !text.contains("\"run\""), "{text}");

    // The leader passes such a question on in its own words, and those can name one.
    let file = factory.root().join(".spool/inbox.json");
    let book: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let mut passed = book.clone();
    passed["questions"][entry["id"].as_str().unwrap()]["passed"] = json!({
        "ask":"May the agent change src/parse.rs?",
        "why":"It wrote: “May src/parse.rs change too?”",
        "choices":["Only src/lib.rs"],
    });
    fs::write(&file, passed.to_string()).unwrap();
    let first = || factory.get("/api/state", &token).1["inbox"]["entries"][0].take();
    factory.until("decision", || first()["kind"] == "decision");
    let decision = first();
    assert_eq!(decision["ask"], "May the agent change a file?");
    assert_eq!(decision["answers"][0]["label"], "Only a file");
    assert!(!decision.to_string().contains(".rs"), "{decision}");
    fs::write(&file, book.to_string()).unwrap();

    // The agent gets the whole answer. The record says only that there was one.
    let first = json!({"id":entry["id"],"answer":labels[0]["id"]});
    assert_eq!(factory.post("/api/inbox", &token, first).0, 200);
    assert_eq!(factory.json(&ask)["answer"], "Yes, and src/lib.rs");
    let words = ["ask", "And the tests?"];
    let id = factory.json(&words)["id"].clone();
    let own = json!({"id":id,"text":"Only the slow ones."});
    assert_eq!(factory.post("/api/inbox", &token, own).0, 200);
    assert_eq!(factory.json(&words)["answer"], "Only the slow ones.");
    let log = fs::read_to_string(factory.root().join(".spool/remote.log")).unwrap();
    assert!(log.contains("\"action\":\"answer\"") && !log.contains("slow"));
}

/// Somebody asked for this in a project, and the check of its mission passes already.
fn asked_for(factory: &Factory, words: &str) {
    let requests = factory.root().join(".spool/requests");
    fs::create_dir_all(requests.join("from")).unwrap();
    let mission = fs::read(factory.root().join("m.json")).unwrap();
    let mut mission: Value = serde_json::from_slice(&mission).unwrap();
    let python = if cfg!(windows) { "python" } else { "python3" };
    mission["verify"] = json!([python, "-c", "pass"]);
    mission["root"] = json!(factory.root());
    let from = json!({"by":"@ada","place":"acme/next.js#7","request":words,
        "link":"https://github.com/acme/next.js/issues/7"});
    for (name, what) in [
        ("mention-7-2.json", mission),
        ("from/mention-7-2.json", from),
    ] {
        fs::write(requests.join(name), what.to_string()).unwrap();
    }
}

#[test]
fn what_other_people_wrote_and_where_it_lies_names_no_file_on_a_phone() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    let state = || factory.get("/api/state", &token).1;
    let waits = |kind: &str| {
        let entries = state()["inbox"]["entries"].take();
        let mut entries = entries.as_array().unwrap().clone();
        entries.retain(|entry| entry["kind"] == kind);
        entries.pop().unwrap_or_default()
    };
    asked_for(&factory, "keep the last row in ledger/payroll.py");
    factory.until("request", || !waits("request").is_null());
    let entry = waits("request");
    let ask = "Give “keep the last row in a file” to an agent?";
    // The name of a project is none of a file, however much it looks like one.
    let why = "@ada asked for it in acme/next.js#7.";
    assert_eq!((&entry["ask"], &entry["why"]), (&json!(ask), &json!(why)));

    // Its check passed before anybody began. Before, the phone read where its mission lies.
    factory.json(&["inbox", "answer", "request-mention-7-2", "yes"]);
    factory.json(&["queue", "work", "--allow-sleep"]);
    factory.until("passing", || !waits("passing").is_null());
    let entry = waits("passing");
    let ask = "No agent did “keep the last row in a file”. Try again?";
    let why = "Its check passed before anybody began, so Spool took it as done.";
    assert_eq!((&entry["ask"], &entry["why"]), (&json!(ask), &json!(why)));
    assert_eq!(entry["answers"][0]["away"], true);
    // Whoever is at the computer reads it.
    let here = factory.json(&["inbox"])["entries"].to_string();
    assert!(here.contains("requests/mention-7-2.json"), "{here}");

    // What a maintainer said of a request to their project.
    let asks = json!([{"repo":"acme/next.js","issue":3,"title":"Repair src/parse.rs","account":"solo",
        "agent":"solo","model":"","state":"open","at":1,"url":"https://github.com/acme/next.js/pull/9",
        "waits":{"on":"you","at":1,"key":"k","why":"What @ada asks for in docs/a.md is too large."}}]);
    let contributions = factory.root().join(".spool/contributions.json");
    fs::write(contributions, asks.to_string()).unwrap();
    factory.until("maintainer", || !waits("maintainer").is_null());
    let entry = waits("maintainer");
    let ask = "Go on with “Repair a file”, your request to acme/next.js.";
    let why = "What @ada asks for in a file is too large.";
    assert_eq!((&entry["ask"], &entry["why"]), (&json!(ask), &json!(why)));
    let text = state().to_string();
    for part in ["ledger", ".py", ".rs", "docs/a", ".json", ".spool"] {
        assert!(!text.contains(part), "{part}: {text}");
    }
    let root = factory.root().to_str().unwrap();
    assert!(!text.contains(&root.replace('\\', "\\\\")), "{text}");
}

/// Two limits of one plan. Nobody has begun the first one, so its reader names an end five
/// minutes ahead.
fn two_limits(factory: &Factory, ago: u64) {
    let file = factory.root().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let limit = json!({"kind":"observed","limit":100,"max_age_seconds":900});
    pool["windows"] = json!({"claude-short":limit,"claude-week":limit});
    pool["groups"]["anthropic"] = json!({"billing":"subscription","slots":1,"limit":400,
        "windows":["claude-short","claude-week"]});
    pool["resources"]["claude"] = pool["resources"]["solo"].clone();
    pool["resources"]["claude"]["group"] = json!("anthropic");
    fs::write(&file, pool.to_string()).unwrap();
    let at = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs() - ago;
    let read = json!({"claude-short":{"remaining_bps":10_000,"reset_at":at + 300},
        "claude-week":{"remaining_bps":6200,"reset_at":at + 3 * 86_400}});
    let mut observe = factory
        .command(&["observe"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let read = json!({"version":1,"observed_at":at,"windows":read});
    write!(observe.stdin.take().unwrap(), "{read}").unwrap();
    assert!(observe.wait().unwrap().success());
}

/// What the page says of one limit: how much of it is left, when it starts over and why
/// there is no newer reading.
fn limit_on_the_page(state: &Value, id: &str) -> Value {
    let page = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/remote/page/app.js");
    let script = r#"
const text = require('fs').readFileSync(process.argv[1], 'utf8').replace(/\r/g, '');
const part = start => { const at = text.indexOf('\n' + start); return text.slice(at, text.indexOf('\n}\n', at) + 3) };
const line = start => { const at = text.indexOf('\n' + start); return text.slice(at, text.indexOf('\n', at + 1)) };
const data = JSON.parse(process.argv[2]), now = () => data.as_of, meter = name => ({ name });
eval([part('function duration('), line('const ago ='), line('const pretty ='), line('const number ='), line('const percent ='),
  part('function left('), part('function reading('),
  'const r = reading(process.argv[3], data.allowances[process.argv[3]])',
  'console.log(JSON.stringify([r.value + (r.rest || ""), r.when || "", r.why || ""]))'].join('\n'));
"#;
    let out = Command::new("node")
        .args(["-e", script, page.to_str().unwrap(), &state.to_string(), id])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn a_limit_that_nobody_began_says_so_on_a_phone_and_in_a_chat() {
    let mut factory = linked();
    two_limits(&factory, 30);
    factory.serve(&["--chat-adapter", "chat.py"]);
    let begins = "Its time begins with the first request.";
    let row = &factory.json(&["usage"])["windows"]["claude-short"];
    let says = format!("Claude's five-hour limit has not started. {begins}");
    assert_eq!(
        (&row["summary"], &row["unbegun"]),
        (&json!(says), &json!(true))
    );

    let said = Chat(&factory).ask("usage");
    assert!(
        said.contains(
            "claude-short: 100% left, has not started. Its time begins with the first request"
        ),
        "{said}"
    );
    assert!(
        said.contains("claude-week: 62% left, resets in 2d 23h"),
        "{said}"
    );

    let token = factory.join();
    let mut state = factory.get("/api/state", &token).1;
    let page = |state: &Value| limit_on_the_page(state, "claude-short");
    assert_eq!(
        page(&state),
        json!(["100% left", "Has not started", begins])
    );
    let week = limit_on_the_page(&state, "claude-week");
    assert_eq!(week, json!(["62% left", "Resets in 2d 23h", ""]));
    // Its made up end has gone by. Nothing started over with it.
    let at = state["allowances"]["claude-short"]["observed_at"]
        .as_u64()
        .unwrap();
    state["as_of"] = json!(at + 600);
    assert_eq!(page(&state), json!(["100% left", "Read 10m ago", begins]));
    // An older engine does not say it, and the page still works.
    state["as_of"] = json!(at + 60);
    let row = state["allowances"]["claude-short"].as_object_mut().unwrap();
    row.remove("unbegun");
    assert_eq!(page(&state), json!(["100% left", "Resets in 4m", ""]));
}

/// What the page does with one look after the other, while nobody types, or somebody does.
fn looks(pages: &Value, typing: bool) -> Value {
    let page = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/remote/page/app.js");
    let script = r#"
const text = require('fs').readFileSync(process.argv[1], 'utf8').replace(/\r/g, '');
const part = start => { const at = text.indexOf('\n' + start); return text.slice(at, text.indexOf('\n}\n', at) + 3) };
const pages = JSON.parse(process.argv[2]), typing = process.argv[3] === 'true', did = [];
const api = async () => ({ page: pages.shift(), as_of: 0, factory: 'x', can: {} });
const document = { querySelector: () => null, activeElement: { matches: () => typing } };
const location = { reload: () => did.push('anew') }, kept = {};
const sessionStorage = { setItem: (key, value) => kept[key] = value }, localStorage = { getItem: () => null };
const draw = () => did.push('drawn'), keep = () => {}, news = () => {}, trouble = e => { throw e };
let data, problem, skew, latest, sending = '', tab = 'jobs', device = 'x';
eval(['(async () => {', 'let made', part('function renew('), part('async function look('),
  'while (pages.length) await look()', 'console.log(JSON.stringify([did, kept]))', '})()'].join('\n'));
"#;
    let out = Command::new("node")
        .args(["-e", script, page.to_str().unwrap(), &pages.to_string()])
        .arg(typing.to_string())
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn a_page_that_is_open_during_an_update_begins_anew() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    let page = factory.get("/api/state", &token).1["page"].take();
    assert_eq!(page.as_str().map(str::len), Some(16), "{page}");
    let other = json!([page, page, "another one"]);
    let kept = json!({"spool.tab":"jobs"});
    assert_eq!(
        looks(&other, false),
        json!([["drawn", "drawn", "anew"], kept])
    );
    // Somebody types, so the page stays. An older Spool does not say which page it has.
    assert_eq!(
        looks(&other, true),
        json!([["drawn", "drawn", "drawn"], {}])
    );
    assert_eq!(
        looks(&json!([page, null]), false)[0],
        json!(["drawn", "anew"])
    );
}

/// It writes down which phones it was to wake, and says of all what a file says.
const PUSH: &str = r#"
import json, sys, time
from pathlib import Path
asked = json.load(sys.stdin)
root = Path(asked["folder"]).parent.parent
assert Path(asked["openssl"]).is_file()
if asked["to"]:
    with (root / "pushed").open("a") as log:
        print(json.dumps(asked["to"]), file=log)
says = root / "says"
said = says.read_text() if says.exists() else "sent"
assert said != "nothing"
while said == "slow" and says.exists(): time.sleep(0.02)
print(json.dumps(dict(key="KEY", to={name: said for name in asked["to"]})))
"#;

/// Let it be a quarter of an hour later for this place, once it knows of so many things.
fn later(factory: &Factory, place: &str, things: usize) {
    let file = factory.root().join(".spool/inbox.json");
    let read = || -> Value {
        let raw = fs::read(&file).unwrap_or_default();
        serde_json::from_slice(&raw).unwrap_or_default()
    };
    let known = |book: Value| {
        let known = &book["tell"]["places"][place]["known"];
        known.as_object().map_or(0, |known| known.len())
    };
    factory.until("new entry", || known(read()) == things);
    // The server changes this file too, and would put back what it read before.
    let lock = fs::File::options()
        .write(true)
        .open(file.with_extension("lock"))
        .unwrap();
    lock.lock().unwrap();
    let mut book = read();
    let place = &mut book["tell"]["places"][place];
    let back = |at: &mut Value| *at = json!(at.as_u64().unwrap().saturating_sub(900));
    back(&mut place["last"]);
    let known = place["known"].as_object_mut().unwrap();
    known.values_mut().for_each(|at| back(&mut at[0]));
    fs::write(file.with_extension("new"), book.to_string()).unwrap();
    fs::rename(file.with_extension("new"), &file).unwrap();
}

/// Quiet at any time but one that is not now, wherever this runs: the hour of a
/// place differs from this one by whole quarters.
fn hush(factory: &Factory) {
    let loud = Chat::now() / 60 + 7;
    let clock = |minute: u64| format!("{:02}:{:02}", minute / 60 % 24, minute % 60);
    let hours = format!("{}-{}", clock(loud + 1), clock(loud));
    factory.json(&["inbox", "tell", "--quiet", &hours]);
}

#[test]
fn a_closed_page_hears_once_that_something_waits_and_only_after_the_person_said_so() {
    let mut factory = Factory::new(&[]);
    factory.server.take().unwrap().kill().unwrap();
    fs::write(factory.root().join("push.py"), PUSH).unwrap();
    factory.serve(&["--push-adapter", "push.py"]);
    let token = factory.join();
    let phone = factory.json(&["remote", "devices"])["devices"][0]["id"].clone();
    let phone = phone.as_str().unwrap();
    let ask = |what: &str| factory.json(&["ask", what, "--choice", "yes", "--choice", "no"]);
    let pushed = || {
        let all = fs::read_to_string(factory.root().join("pushed")).unwrap_or_default();
        all.lines().count()
    };
    let told = || {
        let mut told = factory.get("/api/tell", &token).1;
        // The quiet hours go by this clock.
        let clock = told.as_object_mut().unwrap().remove("clock").unwrap();
        assert_eq!(clock.as_str().unwrap().len(), 5, "{clock}");
        told
    };
    let set = |body: Value| factory.post("/api/tell", &token, body);
    let file = factory.root().join(".spool/inbox.json");
    let known = || -> Value {
        let raw = fs::read(&file).unwrap_or_default();
        let book: Value = serde_json::from_slice(&raw).unwrap_or_default();
        book["tell"]["places"][phone].clone()
    };
    let later = |things: usize| later(&factory, phone, things);

    ask("Is the launch on Monday?");
    let off = json!({"about":"everything","quiet":null,"on":false,"key":"KEY"});
    assert_eq!(told(), off);
    for wrong in ["https://evil.example/x", "http://web.push.apple.com/x"] {
        let (status, said) = set(json!({"endpoint":wrong}));
        assert_eq!(
            (
                status,
                said["error"].as_str().unwrap().contains("push service")
            ),
            (409, true)
        );
    }
    assert_eq!((told(), pushed()), (off, 0), "nothing leaves before that");
    // It is woken at once, so the person sees that it works. What waits then is told.
    let mine = "https://web.push.apple.com/abc";
    assert_eq!(set(json!({"endpoint":mine})).0, 200);
    assert_eq!((told()["on"].clone(), pushed()), (json!(true), 1));
    let log = fs::read_to_string(factory.root().join("pushed")).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&log).unwrap(),
        json!({phone:mine})
    );
    later(1);
    thread::sleep(Duration::from_millis(700));
    assert_eq!(pushed(), 1);

    ask("Is the launch on Tuesday?");
    later(2);
    factory.until("push", || pushed() == 2);
    let (status, notice) = factory.get("/api/notice", &token);
    assert_eq!(
        (status, notice["title"].as_str()),
        (200, Some("2 things need you"))
    );
    assert!(!notice.to_string().contains("launch"), "{notice}");
    // Its button answers both, and then there is nothing to show.
    let answer = json!({"id":notice["ids"],"answer":notice["answer"]["id"]});
    assert_eq!(factory.post("/api/inbox", &token, answer).0, 200);
    let nothing = || factory.get("/api/notice", &token).1["title"] == "Nothing needs you";
    factory.until("answer", nothing);

    // What did not arrive is said again after the pause.
    fs::write(factory.root().join("says"), "failed").unwrap();
    ask("Or on Friday?");
    later(3);
    factory.until("push", || pushed() == 3);
    let again = || {
        known()["known"]
            .as_object()
            .unwrap()
            .values()
            .all(|k| k[1] == false)
    };
    factory.until("failure", again);
    // So is it when what sends it breaks off and says nothing of any phone.
    fs::write(factory.root().join("says"), "nothing").unwrap();
    later(3);
    factory.until("push", || pushed() == 4);
    factory.until("failure", again);
    fs::write(factory.root().join("says"), "gone").unwrap();
    later(3);
    factory.until("push", || pushed() == 5);
    // The page was deleted from the phone.
    factory.until("end", || told()["on"] == false);
    let (status, said) = set(json!({"endpoint":mine}));
    assert_eq!(
        (
            status,
            said["error"].as_str().unwrap().contains("did not take it")
        ),
        (409, true)
    );
    assert_eq!(told()["on"], false);
    // Quiet hours are the same for every place.
    assert_eq!(set(json!({"about":"stops","quiet":"22:00-07:00"})).0, 200);
    let tell = factory.json(&["inbox", "tell"]);
    assert_eq!(
        (&tell["about"], &tell["quiet"]),
        (&json!("stops"), &json!("22:00-07:00"))
    );
    assert_eq!(set(json!({"quiet":"late"})).0, 409);
}

#[test]
fn a_phone_hears_later_if_the_server_ended_while_it_was_woken() {
    let mut factory = Factory::new(&[]);
    factory.end();
    fs::write(factory.root().join("push.py"), PUSH).unwrap();
    factory.serve(&["--push-adapter", "push.py"]);
    let token = factory.join();
    let phone = factory.json(&["remote", "devices"])["devices"][0]["id"].clone();
    let phone = phone.as_str().unwrap().to_owned();
    let mine = json!({"endpoint":"https://web.push.apple.com/abc"});
    assert_eq!(factory.post("/api/tell", &token, mine).0, 200);
    let root = factory.root().to_owned();
    let pushed = || {
        let all = fs::read_to_string(root.join("pushed")).unwrap_or_default();
        all.lines().count()
    };
    assert_eq!(pushed(), 1);
    fs::write(root.join("says"), "slow").unwrap();
    factory.json(&["ask", "Is the launch on Tuesday?"]);
    later(&factory, &phone, 1);
    factory.until("push", || pushed() == 2);
    let mut server = factory.server.take().unwrap();
    server.kill().unwrap();
    server.wait().unwrap();
    fs::remove_file(root.join("says")).unwrap();
    factory.serve(&["--push-adapter", "push.py"]);
    later(&factory, &phone, 1);
    factory.until("push after the end", || pushed() == 3);
    // Now it was heard.
    later(&factory, &phone, 1);
    thread::sleep(Duration::from_millis(700));
    assert_eq!(pushed(), 3);
}

#[test]
fn a_code_works_once_and_dies_after_five_guesses() {
    let factory = Factory::new(&[]);
    let join = |code: &str| {
        factory
            .post("/api/pair", "", json!({"code":code,"name":"Phone"}))
            .0
    };
    assert_eq!(join("ABCD-EFGH"), 403);
    let code = factory.pair_code();
    // Typed on a phone keyboard, it may arrive in any case or spacing.
    assert_eq!(join(&code.to_lowercase().replace('-', " ")), 200);
    assert_eq!(join(&code), 403);

    let code = factory.pair_code();
    for _ in 0..5 {
        assert_eq!(join("2222-2222"), 403);
    }
    assert_eq!(
        factory.json(&["remote", "devices"])["pairing_expires_at"],
        Value::Null
    );
    assert_eq!(join(&code), 403);

    let code = factory.pair_code();
    let path = factory.root().join(".spool/remote.json");
    let mut book: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    book["pairing"]["expires_at"] = json!(1);
    fs::write(&path, book.to_string()).unwrap();
    assert_eq!(join(&code), 403);
}

#[test]
fn other_sites_unknown_hosts_and_public_tunnels_are_refused() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    let port = factory.port;
    let state = |headers: &str| factory.send("/api/state", &token, None, headers).0;
    assert_eq!(state(&format!("Host: localhost:{port}\r\n")), 200);
    assert_eq!(state("Host: phone.example.test\r\n"), 200);
    for refused in [
        "Host: evil.example\r\n".to_owned(),
        format!("Host: 127.0.0.1:{port}\r\nOrigin: https://evil.example\r\n"),
        format!("Host: 127.0.0.1:{port}\r\nX-Forwarded-For: 203.0.113.9\r\n"),
        "Host: phone.example.test\r\nOrigin: http://phone.example.test\r\n".into(),
    ] {
        assert_eq!(state(&refused), 403, "{refused}");
    }
    // A write must say which page it came from.
    let bare = format!("Host: 127.0.0.1:{port}\r\n");
    let pause = json!({"action":"pause","id":null});
    assert_eq!(
        factory.send("/api/queue", &token, Some(pause), &bare).0,
        403
    );

    // A port changes nothing: with no name from Tailscale, it is the internet.
    factory.json(&["remote", "pair", "--url", "https://mac.tail1.ts.net:8443"]);
    let ported = "Host: mac.tail1.ts.net:8443\r\nOrigin: https://mac.tail1.ts.net:8443\r\n";
    assert_eq!(state(ported), 403);
    let by_name = format!("{ported}Tailscale-User-Login: me@example.com\r\n");
    assert_eq!(state(&by_name), 401);

    // Tailscale names people on the private network, and nobody through Funnel.
    factory.json(&["remote", "pair", "--url", "https://mac.tail1.ts.net"]);
    let host = "Host: mac.tail1.ts.net\r\nOrigin: https://mac.tail1.ts.net\r\n";
    let named = |who: &str| format!("{host}Tailscale-User-Login: {who}\r\n");
    assert_eq!(state(host), 403);
    let code =
        factory.json(&["remote", "pair", "--url", "https://mac.tail1.ts.net"])["code"].clone();
    let body = Some(json!({"code":code,"name":"Phone"}));
    let (status, joined) = factory.send("/api/pair", "", body, &named("me@example.com"));
    assert_eq!(status, 200);
    let mine = joined["token"].as_str().unwrap();
    let read = |who: &str| factory.send("/api/state", mine, None, &named(who)).0;
    assert_eq!(read("me@example.com"), 200);
    // A copied token is no use to anyone else on the network.
    assert_eq!(read("other@example.com"), 401);
    assert_eq!(factory.get("/api/state", mine).0, 401);
}

#[test]
fn the_usual_https_port_is_the_same_as_no_port() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    factory.json(&["remote", "pair", "--url", "https://phone.example.test:443"]);
    let host = "Host: phone.example.test\r\n";
    assert_eq!(factory.send("/api/state", &token, None, host).0, 200);
}

#[test]
fn the_page_loads_nothing_from_elsewhere_and_odd_requests_do_no_harm() {
    let factory = Factory::new(&[]);
    let host = format!("Host: 127.0.0.1:{}\r\n", factory.port);
    for path in [
        "/",
        "/app.js",
        "/worker.js",
        "/markdown.mjs",
        "/app.css",
        "/app.webmanifest",
        "/companion",
        "/companion.html",
        "/companion.js",
        "/companion.css",
        "/companion.webmanifest",
        "/spool.svg",
        "/brands/claude.svg",
    ] {
        let (status, body) = factory.raw(&format!("GET {path} HTTP/1.1\r\n{host}\r\n"));
        assert_eq!(status, 200, "{path}");
        assert!(!body.contains("https://") && !body.contains("innerHTML"));
    }
    for path in ["/brands/../../pool.json", "/pool.json", "/api"] {
        let (status, _) = factory.raw(&format!("GET {path} HTTP/1.1\r\n{host}\r\n"));
        assert!(matches!(status, 401 | 404), "{path}: {status}");
    }
    assert_eq!(factory.raw("nonsense\r\n\r\n").0, 400);
    let oversized = format!(
        "GET / HTTP/1.1\r\n{host}X-Pad: {}\r\n\r\n",
        "a".repeat(16 * 1024)
    );
    assert_eq!(factory.raw(&oversized).0, 431);
    let repeated = format!(
        "POST /api/pair HTTP/1.1\r\n{host}Origin: http://127.0.0.1:{}\r\n\
         Content-Type: text/plain\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{{}}",
        factory.port
    );
    assert_eq!(factory.raw(&repeated).0, 400);
    // A client that connects and says nothing must not hold anyone else up.
    let _silent: Vec<_> = (0..8)
        .map(|_| TcpStream::connect(("127.0.0.1", factory.port)).unwrap())
        .collect();
    assert_eq!(factory.get("/api/state", "").0, 401);
}

#[test]
fn a_request_that_stalls_halfway_is_told_so() {
    let factory = Factory::new(&[]);
    // The signal is lost after the first byte of the body.
    let (status, said) = factory.raw(&format!(
        "POST /api/note HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\
         Content-Type: application/json\r\nContent-Length: 12\r\n\r\n{{",
        factory.port
    ));
    assert_eq!(status, 408, "{said}");
    assert!(said.contains("took too long"), "{said}");
}

#[test]
fn a_phone_sees_every_plan_and_computer_and_why_a_reading_is_missing() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    let pool = factory.root().join("pool.json");
    let mut plans: Value = serde_json::from_slice(&fs::read(&pool).unwrap()).unwrap();
    let mut worker = plans["resources"]["solo"].clone();
    for (id, group) in [
        ("codex", "openai"),
        ("claude", "anthropic"),
        ("grok", "xai"),
    ] {
        worker["group"] = json!(group);
        plans["resources"][id] = worker.clone();
        plans["groups"][group] =
            json!({"billing":"subscription","slots":1,"limit":400,"windows":[]});
    }
    plans["resources"]["grok"]["host"] = json!("studio");
    let meter = json!({"kind":"observed","limit":100,"max_age_seconds":5});
    plans["windows"] = json!({"codex-primary":meter,"claude-week":meter});
    plans["groups"]["openai"]["windows"] = json!(["codex-primary"]);
    plans["groups"]["anthropic"]["windows"] = json!(["claude-week"]);
    plans["collectors"] = json!({"codex":{"command":["false"],"windows":["codex-primary"]}});
    fs::write(&pool, plans.to_string()).unwrap();
    // One plan was read a moment too long ago. The other one never was.
    let at = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
    let mut observe = factory
        .command(&["observe"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let read = json!({"claude-week":{"remaining_bps":2800,"reset_at":at + 90_000}});
    let read = json!({"version":1,"observed_at":at,"windows":read});
    write!(observe.stdin.take().unwrap(), "{read}").unwrap();
    assert!(observe.wait().unwrap().success());
    let hash = factory.json(&["status"])["pool_sha256"].clone();
    let sample = json!({"version":1,"platform":"macos","observed_at":at,"sample_ms":250,"cpu_threads":8,
        "cpu_busy_bps":1200,"ram_total_bytes":64,"ram_available_bytes":32,"disk_total_bytes":900,
        "disk_free_bytes":500,"pressure":"normal","memory_pressure":"normal"});
    let samples = json!({"machines":{"local":{"scan_failed":false,"trend":[sample]}}});
    let kept = factory.root().join(".spool/inventory");
    fs::create_dir_all(&kept).unwrap();
    let file = kept.join(format!("compute-{}.json", hash.as_str().unwrap()));
    fs::write(&file, samples.to_string()).unwrap();
    factory.until("old reading", || {
        let row = &factory.get("/api/state", &token).1["allowances"]["claude-week"];
        row["error"].is_string()
    });

    let (_, state) = factory.get("/api/state", &token);
    let old = &state["allowances"]["claude-week"];
    assert_eq!(old["observed_remaining_bps"], 2800);
    assert_eq!(
        (&old["observed_at"], &old["reads"]),
        (&json!(at), &json!(false))
    );
    let never = &state["allowances"]["codex-primary"];
    assert_eq!(
        (&never["observed_at"], &never["reads"]),
        (&Value::Null, &json!(true))
    );
    // A plan nobody can read is there too, with the limit it was given here.
    assert_eq!(state["workers"]["grok"]["group"], "xai");
    assert_eq!(state["workers"]["grok"]["peer"], "studio");
    assert_eq!(state["groups"]["xai"]["remaining"], 400);
    assert_eq!(state["computers"]["local"]["disk_free_bytes"], 500);
    assert_eq!(state["computers"]["studio"], json!({"failed":false}));
    let text = state.to_string();
    assert!(!text.contains("worker.py") && !text.contains(factory.root().to_str().unwrap()));

    // A damaged history of the computers does not take the page down.
    fs::write(&file, "{").unwrap();
    factory.until("page without samples", || {
        let (status, state) = factory.get("/api/state", &token);
        assert_eq!(status, 200);
        state["computers"]["local"] == json!({"failed":false})
    });
}

/// A call that a key paid for, so many hours ago.
fn paid(root: &Path, id: &str, hours: u64) {
    let at = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs() - hours * 3600;
    let (pool, step) = ("0".repeat(64), json!({"step":1,"role":"writer"}));
    let (mut sent, mut reply) = (step.clone(), step.clone());
    sent["workers"] = json!(["solo"]);
    sent["units"] = json!(1);
    sent["billing"] = json!({"solo":"api"});
    reply["worker"] = json!("solo");
    reply["used"] = json!([{"model":"claude-haiku-4-5","input":2_000_000}]);
    let events = [
        ("plan", json!({"pool_sha256":pool})),
        ("dispatch", sent),
        ("reply", reply),
        ("joined", step),
    ];
    let events = events.into_iter().enumerate().map(
        |(seq, (event, detail))| json!({"seq":seq,"run":id,"at":at,"event":event,"detail":detail}),
    );
    let record = json!({"id":id,"live":true,"pool_sha256":pool,"status":"failed","units":1,
        "candidate_sha256":null,"events":events.collect::<Vec<_>>()});
    let run = root.join(".spool/runs").join(id);
    fs::create_dir_all(&run).unwrap();
    fs::write(run.join("record.json"), record.to_string()).unwrap();
}

#[test]
fn a_phone_sees_what_the_last_24_hours_cost() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    let cost = || factory.get("/api/cost", &token);
    assert_eq!(factory.get("/api/cost", "").0, 401);
    assert_eq!(cost(), (200, json!({"words":""})));
    // Mostly this was yesterday by the clock, and that one is too long ago.
    paid(factory.root(), "one", 23);
    paid(factory.root(), "old", 25);
    let (status, told) = cost();
    let words = told["words"].as_str().unwrap();
    assert_eq!(status, 200);
    assert!(
        words.starts_with("Cost: about $2.00 with API keys at API prices."),
        "{words}"
    );
}

#[test]
fn a_phone_hears_which_factory_this_is_and_of_another_one_at_work() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    let root = factory.root();
    let sees = |name: &str, elsewhere: Value| {
        let state = factory.get("/api/state", &token).1;
        state["name"] == name && state["elsewhere"] == elsewhere
    };
    let folder = root.file_name().unwrap().to_str().unwrap();
    factory.until("name", || sees(folder, Value::Null));
    factory.json(&["factories", "--name", "Day shift"]);
    factory.until("new name", || sees("Day shift", Value::Null));

    fs::create_dir(root.join("night")).unwrap();
    for file in ["pool.json", "m.json", "code"] {
        fs::copy(root.join(file), root.join("night").join(file)).unwrap();
    }
    let night = |args: &[&str]| factory.command(&[&["--pool", "night/pool.json"], args].concat());
    let added = night(&["queue", "add", "night/m.json", "--id", "job"]).output();
    assert!(added.unwrap().status.success());
    fs::write(root.join("hold"), "").unwrap();
    let mut shift = night(&["queue", "work"]).stdout(Stdio::null()).spawn();
    let says = json!("The factory in night is working: 1 job running.");
    factory.until("other factory", || sees("Day shift", says.clone()));
    fs::remove_file(root.join("hold")).unwrap();
    assert!(shift.as_mut().unwrap().wait().unwrap().success());
    factory.until("rest", || sees("Day shift", Value::Null));
}

#[test]
fn a_phone_sees_what_the_loop_ships_and_can_pause_it() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    let improve = || factory.get("/api/state", &token).1["improve"].clone();
    assert_eq!(improve(), Value::Null);

    // The loop's own branch: one change went out and the next one waits.
    let home = factory.root().join(".spool/improve/main");
    fs::create_dir_all(home.join("tree")).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(home.join("tree"))
            .args(["-c", "user.name=Op", "-c", "user.email=op@localhost"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    for title in ["Start", "Keep the last line"] {
        git(&["commit", "-q", "--allow-empty", "-m", title]);
    }
    let main = "refs/remotes/origin/main";
    git(&["update-ref", main, "HEAD"]);
    let out = git(&["rev-parse", "HEAD"]);
    git(&["commit", "-q", "--allow-empty", "-m", "Name a lost file"]);
    let private = factory.root().to_str().unwrap();
    let record = |there: &str, more: Value| {
        let mut delivery = json!({"stage":"checking","at":1,"commit":out,"number":7,"merged":1,"released":out,
            "url":"https://github.com/acme/app/pull/7","why":private,"last":[out,5],"there":there});
        for (key, value) in more.as_object().unwrap() {
            delivery[key] = value.clone();
        }
        let all = json!({"serial":2,"granted":4,"areas":{},"log":[],"delivery":delivery});
        fs::write(home.join("progress.json"), all.to_string()).unwrap();
    };
    record(main, json!({"stuck":true}));
    factory.until("shipping", || improve().is_object());
    let seen = improve();
    let last = json!({"titles":["Keep the last line"],"at":5,"released":true});
    assert_eq!(
        (&seen["waits"], &seen["last"]),
        (&json!(["Name a lost file"]), &last)
    );
    assert_eq!(
        (&seen["running"], &seen["trouble"]),
        (&json!(false), &json!(true))
    );
    assert_eq!(
        (&seen["stage"], &seen["number"]),
        (&json!("checking"), &json!(7))
    );
    // The reason can name a private path. It is only told that there is one.
    assert!(!seen.to_string().contains(private));
    // So can the title of a change.
    git(&["commit", "-q", "--allow-empty", "-m", "Repair src/parse.rs"]);
    let titles = json!(["Name a lost file", "Repair a file"]);
    factory.until("title", || improve()["waits"] == titles);
    // To wait for GitHub is no trouble, though the record says that it does.
    let queued = json!({"queued":true,"why":"In GitHub's merge queue"});
    record(main, queued);
    factory.until("queue", || improve()["queued"] == true);
    assert_eq!(improve()["trouble"], false);
    record(main, json!({"fails":true}));
    factory.until("follow-up", || improve()["trouble"] == true);

    let hold = |token: &str, on: bool| factory.post("/api/improve", token, json!({"paused":on}));
    assert_eq!(hold("", true).0, 401);
    assert_eq!(hold(&token, true), (200, json!({"paused":true})));
    assert!(home.join("paused").exists());
    assert_eq!(improve()["paused"], true);
    assert_eq!(hold(&token, false).0, 200);
    assert_eq!(improve()["paused"], false);
    let log = fs::read_to_string(factory.root().join(".spool/remote.log")).unwrap();
    assert!(log.contains("\"improve-pause\"") && log.contains("\"improve-continue\""));

    // A loop that keeps its changes to itself has no news for a phone while it rests.
    // What went wrong while it still sent them is over.
    record("", json!({"stuck":true}));
    factory.until("silence", || improve().is_null());
    // While somebody can pause it, or let it go on, it is there.
    let held = fs::File::create(home.join("lock")).unwrap();
    held.lock().unwrap();
    let own = json!({"landed":0,"paused":false,"running":true,"releasing":false,"trouble":false});
    factory.until("own branch", || improve() == own);
    assert_eq!(hold(&token, true).0, 200);
    drop(held);
    factory.until("paused", || {
        improve()["paused"] == true && improve()["running"] == false
    });
}

#[test]
fn a_phone_hears_why_nobody_works_after_it_started_work() {
    let mut factory = Factory::new(&["--start"]);
    let token = factory.join();
    let start = |factory: &Factory| factory.post("/api/start", &token, json!({"hours":0}));
    let refused = |why: &str| (409, json!({"error":why}));
    let nothing = "Nothing waits for an agent. Add a job on your computer";
    assert_eq!(start(&factory), refused(nothing));
    factory.json(&["queue", "pause"]);
    let paused = "The queue is paused. Resume it, and then start work";
    assert_eq!(start(&factory), refused(paused));
    factory.json(&["queue", "resume"]);

    // The only worker is off, so nobody can take them. A server serves the pool that was
    // there when it began.
    let path = factory.root().join("pool.json");
    let on: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let mut off = on.clone();
    off["resources"]["solo"]["disabled"] = json!(true);
    let again = |factory: &mut Factory, pool: &Value| {
        fs::write(&path, pool.to_string()).unwrap();
        let mut server = factory.server.take().unwrap();
        drop(server.stdin.take());
        server.wait().unwrap();
        factory.serve(&["--start"]);
    };
    again(&mut factory, &off);
    factory.json(&["queue", "add", "m.json", "--id", "one"]);
    let (status, said) = start(&factory);
    let why = said["error"].as_str().unwrap();
    assert_eq!(status, 409, "{said}");
    assert!(
        why.starts_with("Nobody can take the job that waits: "),
        "{why}"
    );
    factory.json(&["queue", "add", "m.json", "--id", "two"]);
    let why = start(&factory).1["error"].clone();
    let why = why.as_str().unwrap();
    assert!(
        why.starts_with("Nobody can take any of the 2 jobs that wait: "),
        "{why}"
    );

    again(&mut factory, &on);
    // An agent that only asks something leaves the job where it was.
    fs::write(factory.root().join("asks"), "").unwrap();
    assert_eq!(start(&factory), (200, json!({"started":true})));
    factory.until("asked", || {
        let jobs = listed(&factory, &token);
        !jobs.is_empty() && jobs.iter().all(|(_, status)| status == "held")
    });
    fs::remove_file(factory.root().join("asks")).unwrap();
    for id in ["one", "two"] {
        factory.json(&["queue", "retry", id]);
    }
    // Work that is over in a moment was started all the same.
    assert_eq!(start(&factory), (200, json!({"started":true})));
    factory.until("done", || {
        let jobs = listed(&factory, &token);
        !jobs.is_empty() && jobs.iter().all(|(_, status)| status == "verified")
    });
}

#[test]
fn a_phone_starts_work_with_the_operators_permissions_and_talks_to_the_leader() {
    let factory = Factory::new(&["--start", "--max-hours", "2", "--leader", "solo", "--live"]);
    let token = factory.join();
    factory.json(&["queue", "add", "m.json", "--id", "job"]);
    fs::write(factory.root().join("hold"), "").unwrap();
    let start = |hours: u8| factory.post("/api/start", &token, json!({"hours":hours}));
    assert_eq!(start(3).0, 409);
    assert_eq!(start(0), (200, json!({"started":true})));
    factory.until("call", || factory.root().join("started").exists());
    // Without hours it ends with the queue, and no later than the operator said.
    if fenced() {
        skipped("a sandbox hides the other processes");
    } else if cfg!(unix) {
        let folder = factory.root().file_name().unwrap().to_str().unwrap();
        let limited = format!("{folder}/pool.json queue work .*--at-most 7200 ");
        let found = Command::new("pgrep").args(["-f", &limited]).output();
        assert!(found.unwrap().status.success());
    }
    let (_, state) = factory.get("/api/state", &token);
    assert_eq!(state["queue"]["consumer_active"], true);
    assert_eq!(state["runs"][0]["calls"][0]["outcome"], "working");
    assert!(start(0).1["error"].as_str().unwrap().contains("already"));
    fs::remove_file(factory.root().join("hold")).unwrap();
    factory.until("verified job", || {
        factory.get("/api/state", &token).1["jobs"][0]["status"] == "verified"
    });

    let ask = |text: &str| factory.post("/api/leader", &token, json!({"message":text}));
    let (status, asked) = ask("What is next?");
    assert_eq!(status, 200, "{asked}");
    assert_eq!(ask("And after that?").0, 200);
    let (_, leader) = factory.get("/api/leader", &token);
    assert_eq!(leader["asking"], Value::Null);
    assert_eq!(leader["turns"][0]["message"], "And after that?");
    assert_eq!(leader["turns"][1]["id"], asked["id"]);
    assert_eq!(leader["turns"][1]["answer"], "Two jobs are ready.");

    // A turn has a name as the project writes it. The phone knows only what it sent.
    factory.json(&["words", "add", "Postgres", "--heard", "post gress"]);
    let sent = "Is post gress next?";
    let (_, asked) = ask(sent);
    let (_, leader) = factory.get("/api/leader", &token);
    assert_eq!(leader["turns"][0]["message"], "Is Postgres next?");
    assert_eq!(leader["turns"][0]["id"], asked["id"]);
    assert_eq!(leader["asked"]["message"], sent);
    assert_eq!(leader["asked"]["id"], asked["id"]);
}

#[test]
fn a_phone_starts_nothing_from_a_pool_that_changed_since_it_was_reviewed() {
    let factory = Factory::new(&["--start", "--leader", "solo"]);
    let token = factory.join();
    factory.json(&["queue", "add", "m.json", "--id", "job"]);
    let path = factory.root().join("pool.json");
    let reviewed = fs::read_to_string(&path).unwrap();
    fs::write(&path, reviewed.replace("\"limit\":30", "\"limit\":31")).unwrap();
    let start = || factory.post("/api/start", &token, json!({"hours":0}));
    let ask = factory.post("/api/leader", &token, json!({"message":"hi"}));
    for (status, said) in [start(), ask] {
        assert_eq!(status, 409, "{said}");
        let why = "The pool changed. Review it in Spool on your computer";
        assert_eq!(said["error"], why);
    }
    let leader = factory.get("/api/leader", &token).1;
    assert_eq!(leader["asked"], Value::Null, "that one never arrived");
    assert!(!factory.root().join("goals").exists());
    // Watching and stopping go on.
    assert_eq!(factory.get("/api/state", &token).0, 200);
    let pause = json!({"action":"pause","id":null});
    assert_eq!(factory.post("/api/queue", &token, pause).0, 200);
    fs::write(&path, reviewed).unwrap();
    let resume = json!({"action":"resume","id":null});
    assert_eq!(factory.post("/api/queue", &token, resume).0, 200);
    assert_eq!(start().0, 200);
}

#[test]
fn a_problem_on_the_computer_names_no_path_to_a_phone() {
    let factory = Factory::new(&["--start"]);
    let token = factory.join();
    fs::write(factory.root().join("pool.json"), "{").unwrap();
    for (status, said) in [
        factory.get("/api/state", &token),
        factory.post("/api/start", &token, json!({"hours":1})),
    ] {
        assert!(matches!(status, 409 | 503), "{said}");
        let said = said["error"].as_str().unwrap();
        assert!(!said.contains(['/', '\\', '{']), "{said}");
    }
}

#[test]
fn a_server_that_starts_before_the_yes_in_the_app_acts_only_after_it() {
    // The leader was chosen in a version that had this worker.
    let flags = [
        "--start",
        "--leader",
        "gone",
        "--allowed-pool",
        "allowed.json",
    ];
    let factory = Factory::new(&flags);
    let token = factory.join();
    let (status, state) = factory.get("/api/state", &token);
    assert_eq!(status, 200, "{state}");
    for action in ["pause", "resume"] {
        let action = json!({"action":action,"id":null});
        assert_eq!(factory.post("/api/queue", &token, action).0, 200);
    }
    let start = || factory.post("/api/start", &token, json!({"hours":0}));
    let (status, said) = start();
    assert_eq!(
        (status, &said["error"]),
        (
            409,
            &json!("The pool changed. Allow the new version in the app")
        )
    );

    let place = factory.root().join("pool.json").canonicalize().unwrap();
    let version = [
        place.as_os_str().as_encoded_bytes(),
        &[0],
        &fs::read(&place).unwrap(),
    ]
    .concat();
    let yes = json!({"workspace":{"token":format!("{:x}", Sha256::digest(version)),"access":{"trusted":true}}});
    fs::write(factory.root().join("allowed.json"), yes.to_string()).unwrap();
    let (status, said) = start();
    let nothing = "Nothing waits for an agent. Add a job on your computer";
    assert_eq!((status, &said["error"]), (409, &json!(nothing)));
    factory.json(&["queue", "add", "m.json", "--id", "job"]);
    let (status, said) = start();
    assert_eq!(status, 200, "{said}");
}

#[test]
fn a_shift_from_a_phone_uses_only_a_pool_that_the_app_allowed() {
    let factory = Factory::new(&["--start", "--allowed-pool", "nobody-allowed-it.json"]);
    let token = factory.join();
    let (status, said) = factory.post("/api/start", &token, json!({"hours":0}));
    assert_eq!(status, 409, "{said}");
    let why = said["error"].as_str().unwrap();
    assert!(why.contains("Allow the new version in the app"), "{said}");
}

#[test]
fn an_unknown_leader_is_refused_with_the_workers_there_are() {
    let factory = Factory::new(&[]);
    let refused = |workers: &str| {
        let out = factory
            .command(&["remote", "serve", "--port", "0", "--leader", "codex"])
            .output()
            .unwrap();
        assert!(!out.status.success());
        let said = String::from_utf8_lossy(&out.stderr);
        let why = "--leader names codex, which is not a worker in this pool.";
        assert!(said.contains(&format!("{why} {workers}")), "{said}");
    };
    refused("Its only worker is solo");

    let path = factory.root().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for id in ["ann", "bob"] {
        pool["resources"][id] = pool["resources"]["solo"].clone();
    }
    fs::write(&path, pool.to_string()).unwrap();
    refused("Its workers are ann, bob and solo");
}

#[test]
fn a_port_in_use_is_refused_with_the_way_around_it() {
    let first = Factory::new(&[]);
    let mut second = Factory::new(&[]);
    let mut server = second.server.take().unwrap();
    drop(server.stdin.take());
    server.wait().unwrap();
    let port = first.port.to_string();
    let out = second
        .command(&["remote", "serve", "--port", &port])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let said = String::from_utf8_lossy(&out.stderr);
    let why = format!("port {port} is in use. Pass another --port");
    assert!(
        said.contains(&why) && said.contains("pair and connect"),
        "{said}"
    );
}

#[test]
fn a_port_that_is_not_allowed_is_not_called_in_use() {
    // Root may open every port, and then there is nothing to refuse.
    let denied = |port: &u16| {
        std::net::TcpListener::bind(("127.0.0.1", *port))
            .is_err_and(|err| err.kind() == std::io::ErrorKind::PermissionDenied)
    };
    let Some(port) = (1..1024).find(denied) else {
        return;
    };
    let mut factory = Factory::new(&[]);
    let mut server = factory.server.take().unwrap();
    drop(server.stdin.take());
    server.wait().unwrap();
    let out = factory
        .command(&["remote", "serve", "--port", &port.to_string()])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let said = String::from_utf8_lossy(&out.stderr);
    let why = format!("port {port} could not be opened. Pass another --port");
    assert!(said.contains(&why) && !said.contains("in use"), "{said}");
}

#[test]
fn the_server_ends_with_its_parent_and_there_is_only_one() {
    let mut factory = Factory::new(&[]);
    let second = factory
        .command(&["remote", "serve", "--port", "0"])
        .output()
        .unwrap();
    assert!(!second.status.success());
    let mut server = factory.server.take().unwrap();
    drop(server.stdin.take());
    assert!(server.wait().unwrap().success());
    assert_eq!(factory.json(&["remote", "devices"])["serving"], false);
}

#[cfg(unix)]
#[test]
fn connecting_uses_the_private_network_and_never_replaces_anything() {
    use std::os::unix::fs::PermissionsExt;
    let factory = Factory::new(&[]);
    // Stands in for Tailscale, with its config in a file beside it.
    let script = r#"#!/bin/sh
cd "$(dirname "$0")"
case "$*" in
  "status --json") echo '{"BackendState":"Running","Self":{"DNSName":"Studio.tail1.ts.net."}}';;
  "serve status --json") cat serve.json;;
  *) echo "$*" >> asked
     if [ -e unapproved ]; then
       printf '\nServe is not enabled on your tailnet.\nTo enable, visit:\n\n         https://login.tailscale.com/f/serve?node=n1\n\n'
       exec sleep 30
     fi
     case "$*" in *off) echo '{}';; *) cat next.json;; esac > serve.json;;
esac
"#;
    let root = factory.root();
    let tool = root.join("tailscale");
    fs::write(&tool, script).unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o700)).unwrap();
    let web = |proxy: &str, funnel: bool| {
        json!({"Web":{"studio.tail1.ts.net:443":{"Handlers":{"/":{"Proxy":proxy}}}},
            "AllowFunnel":{"studio.tail1.ts.net:443":funnel}})
        .to_string()
    };
    let ours = web("http://127.0.0.1:8470", false);
    let set = |text: &str| fs::write(root.join("serve.json"), text).unwrap();
    let asked = || fs::read_to_string(root.join("asked")).unwrap_or_default();
    fs::write(root.join("next.json"), &ours).unwrap();
    set("{}");

    let pair = factory.json(&["remote", "pair"]);
    assert_eq!(pair["address"], "https://studio.tail1.ts.net");
    assert_eq!(pair["reachable"], false);
    assert_eq!(pair["connect"], "spool remote connect");
    assert_eq!(pair["serving"], true);
    let rows = pair["qr"].as_array().unwrap();
    assert!(rows.len() > 20 && rows.iter().all(|r| r.as_str().unwrap().len() == rows.len()));
    // Pairing only looks. Changing the network takes its own command.
    assert_eq!(asked(), "");

    let refuse = |config: &str, why: &str| {
        set(config);
        let out = factory.command(&["remote", "connect"]).output().unwrap();
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains(why));
        assert_eq!(asked(), "");
    };
    refuse(&web("http://127.0.0.1:3000", false), "something else");
    refuse(&web("http://127.0.0.1:8470", true), "Funnel");
    // Turning it off leaves someone else's page alone.
    set(&web("http://127.0.0.1:3000", false));
    let off = factory.json(&["remote", "connect", "--off"]);
    assert_eq!((&off["connected"], asked().as_str()), (&json!(false), ""));

    set("{}");
    fs::write(root.join("unapproved"), "").unwrap();
    let start = Instant::now();
    let waiting = factory.json(&["remote", "connect"]);
    assert!(start.elapsed() < Duration::from_secs(10));
    assert_eq!(waiting["connected"], false);
    let visit = "https://login.tailscale.com/f/serve?node=n1";
    assert_eq!(waiting["approve"], visit);
    fs::remove_file(root.join("unapproved")).unwrap();
    let on = factory.json(&["remote", "connect"]);
    assert_eq!(
        (&on["connected"], &on["approve"]),
        (&json!(true), &Value::Null)
    );
    let pair = factory.json(&["remote", "pair"]);
    assert_eq!(
        (&pair["reachable"], &pair["connect"]),
        (&json!(true), &Value::Null)
    );
    let off = factory.json(&["remote", "connect", "--off"]);
    assert_eq!(off["connected"], false);
    assert_eq!(
        asked(),
        "serve --bg 8470\nserve --bg 8470\nserve --https=443 --set-path=/ off\n"
    );
}

/// A chat service in two files: messages go in one, replies come out of the
/// other. It speaks exactly what the real adapter speaks.
const CHAT: &str = r#"
import json, sys, threading, time
from pathlib import Path
setup = json.loads(sys.stdin.readline())
def say(**row): print(json.dumps(row), flush=True)
root = Path(setup["secret"])
with (root / "setups").open("a") as log: print(json.dumps(setup), file=log)
if setup["service"] == "slack":
    say(event="trouble", state="bad_secret"); sys.exit()
say(event="ready", name="my_bot", link="https://t.me/my_bot", chat=None)
if not setup["check"]:
    def replies():
        for line in sys.stdin:
            row = json.loads(line)
            if row.get("typing"):
                continue
            if "ack" in row:
                with (root / "acks").open("a") as log: log.write(str(row["ack"]) + "\n")
                continue
            with (root / "out").open("a") as log: log.write(line)
            # A test sets this clock of the service. Without one it speaks as an older adapter.
            at = root / "clock"
            when = dict(at=int(at.read_text())) if at.exists() else {}
            if "notice" in row and not (root / "silent").exists(): say(event="arrived", notice=row["notice"], **when)
        (root / "gone").touch()
        import os; os._exit(0)
    threading.Thread(target=replies, daemon=True).start()
    seen = int(setup["cursor"] or 0)
    while True:
        rows = (root / "in").read_text().splitlines() if (root / "in").exists() else []
        for n, row in enumerate(rows[seen:], seen + 1):
            say(event="message", cursor=str(n), **json.loads(row))
        seen = max(seen, len(rows))
        time.sleep(0.02)
"#;

struct Chat<'a>(&'a Factory);

impl Chat<'_> {
    fn add(&self, service: &str) -> std::process::Output {
        self.add_with(service, &format!("{}\n", self.0.root().display()))
    }
    fn add_with(&self, service: &str, secret: &str) -> std::process::Output {
        let mut child = self
            .0
            .command(&[
                "remote",
                "chat",
                "add",
                service,
                "--chat-adapter",
                "chat.py",
            ])
            .args(["--person", "U00000001"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        input.write_all(secret.as_bytes()).unwrap();
        drop(input);
        child.wait_with_output().unwrap()
    }
    fn now() -> u64 {
        std::time::UNIX_EPOCH.elapsed().unwrap().as_secs()
    }
    fn write(&self, sender: &str, at: u64, text: &str) {
        self.write_id(&Self::next_id(), sender, at, text);
    }
    fn write_id(&self, id: &str, sender: &str, at: u64, text: &str) {
        let mut log = fs::File::options()
            .create(true)
            .append(true)
            .open(self.0.root().join("in"))
            .unwrap();
        let row = json!({"id":id,"sender":sender,"chat":format!("c{sender}"),"at":at,"text":text});
        writeln!(log, "{row}").unwrap();
    }
    fn next_id() -> String {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        NEXT.fetch_add(1, Ordering::Relaxed).to_string()
    }
    fn replies(&self) -> Vec<(String, String)> {
        fs::read_to_string(self.0.root().join("out"))
            .unwrap_or_default()
            .lines()
            .map(|line| {
                let row: Value = serde_json::from_str(line).unwrap();
                let part = |k: &str| row[k].as_str().unwrap().to_owned();
                (part("chat"), part("text"))
            })
            .collect()
    }
    /// The same for an answer out of a list. Whoever reads that needs a second, and the
    /// services count in seconds.
    fn pick(&self, text: &str) -> String {
        thread::sleep(Duration::from_millis(1100));
        self.ask(text)
    }
    /// Send as the owner and wait for the one reply it causes.
    fn ask(&self, text: &str) -> String {
        let before = self.replies().len();
        self.write("7", Self::now(), text);
        self.0.until(text, || self.replies().len() > before);
        self.replies()[before].1.clone()
    }
}

/// Telegram over the files of `CHAT`, for the adapter that Spool ships.
const TELEGRAM: &str = r#"
assert sys.stdin.errors == "replace"

def call(_host, _method, path, _headers, body=None, timeout=20):
    from pathlib import Path
    root, what = Path("ROOT"), path.rsplit("/", 1)[1]
    if (root / "away").exists():
        if what == "sendMessage": (root / "lost").touch()
        raise Trouble("offline", 0.02)
    result = dict(username="my_bot")
    if what == "getUpdates":
        rows = [json.loads(row) for row in (root / "in").read_text().splitlines()] if (root / "in").exists() else []
        result = [dict(update_id=n, message={"from": dict(id=int(row["sender"])), "date": row["at"], "text": row["text"],
                  "chat": dict(id=int(row["sender"]), type="private")}) for n, row in enumerate(rows) if n >= body["offset"]]
        time.sleep(0.02)
    elif what == "sendMessage":
        with (root / "out").open("a") as log: print(json.dumps(dict(chat=str(body["chat_id"]), text=body["text"])), file=log)
    return 200, dict(ok=True, result=result)

if __name__ == "__main__":"#;

/// A factory whose chat is linked through the adapter that Spool ships, and its token.
fn shipped() -> (Factory, String) {
    let mut factory = Factory::new(&[]);
    factory.end();
    let root = factory.root().to_str().unwrap().replace('\\', "/");
    let shipped = include_str!("../adapters/chat.py");
    let adapter = shipped.replace(
        "if __name__ == \"__main__\":",
        &TELEGRAM.replace("ROOT", &root),
    );
    assert_ne!(adapter, shipped);
    fs::write(factory.root().join("chat.py"), adapter).unwrap();
    let token = format!("123456:{}\n", "a".repeat(35));
    let added = Chat(&factory).add_with("telegram", &token);
    assert!(
        added.status.success(),
        "{}",
        String::from_utf8_lossy(&added.stderr)
    );
    let added: Value = serde_json::from_slice(&added.stdout).unwrap();
    factory.serve(&["--chat-adapter", "chat.py"]);
    let chat = Chat(&factory);
    assert!(
        chat.ask(added["code"].as_str().unwrap())
            .contains("linked to")
    );
    (factory, token)
}

#[test]
fn a_word_that_never_arrived_is_said_again_and_its_numbers_do_not_count() {
    let (factory, _) = shipped();
    let chat = Chat(&factory);
    let device = factory.json(&["remote", "devices"])["devices"][0]["id"].take();
    let device = device.as_str().unwrap();
    let ask = |what: &str| factory.json(&["ask", what, "--choice", "yes", "--from", "claude"]);
    let place = || -> Value {
        let book = fs::read(factory.root().join(".spool/inbox.json")).unwrap_or_default();
        let mut book: Value = serde_json::from_slice(&book).unwrap_or_default();
        book["tell"]["places"][device].take()
    };
    let told = || {
        let known = place()["known"].as_object().cloned().unwrap_or_default();
        known.values().filter(|row| row[1] == true).count()
    };
    let first = chat.replies().len();
    ask("Is it Monday?");
    later(&factory, device, 1);
    factory.until("the first word", || {
        chat.replies().len() > first && told() == 1
    });
    assert!(chat.replies()[first].1.contains("A question."));

    // The second one gets lost, so a number still means the first.
    fs::write(factory.root().join("away"), "").unwrap();
    ask("May I delete all of it?");
    later(&factory, device, 2);
    factory.until("the second word", || {
        place()["last"].as_u64().unwrap_or(0) + 60 > Chat::now()
    });
    // Only then it cannot arrive after all once the way is back.
    factory.until("its loss", || factory.root().join("lost").exists());
    let chats = factory.json(&["remote", "chat", "list"]);
    assert_eq!(chats["services"][0]["state"], "offline");
    fs::remove_file(factory.root().join("away")).unwrap();
    assert_eq!((told(), chat.replies().len()), (1, first + 1));
    // Nobody can know whether it came after all, and a number would be for both of them then.
    let said = chat.pick("1");
    assert!(said.contains("nothing was done"), "{said}");
    assert!(said.contains("1: You decide, all 2"), "{said}");
    let left = factory.json(&["inbox"])["entries"].take();
    assert_eq!(left.as_array().unwrap().len(), 2, "{left}");
    let first = left.as_array().unwrap().iter();
    let mut first = first.filter(|e| e["ask"] == "Is it Monday?");
    let id = first.next().unwrap()["id"].as_str().unwrap();
    factory.json(&["inbox", "answer", id, "yes"]);
    let left = factory.json(&["inbox"])["entries"].take();
    assert_eq!(left.as_array().unwrap().len(), 1, "{left}");
    assert_eq!(left[0]["ask"], "May I delete all of it?");

    let before = chat.replies().len();
    later(&factory, device, 2);
    factory.until("the second word again", || {
        chat.replies().len() > before && told() == 2
    });
}

#[test]
fn the_adapter_that_spool_ships_starts_links_and_answers() {
    let (mut factory, token) = shipped();
    assert!(Chat(&factory).ask("pause").contains("Paused"));

    // One that ends without a word is not "starting" for good.
    fs::write(factory.root().join("chat.py"), "").unwrap();
    let failed = Chat(&factory).add_with("telegram", &token);
    let said = String::from_utf8_lossy(&failed.stderr).into_owned();
    assert!(said.contains("The adapter stopped"), "{said}");
    let mut server = factory.server.take().unwrap();
    drop(server.stdin.take());
    server.wait().unwrap();
    factory.serve(&["--chat-adapter", "chat.py"]);
    factory.until("problem", || {
        let listed = factory.json(&["remote", "chat", "list"]);
        let row = &listed["services"][0];
        (row["state"].as_str(), row["problem"].as_str())
            == (Some("stopped"), Some("The adapter stopped"))
    });
}

#[test]
fn a_chat_message_is_read_again_when_its_place_could_not_be_saved() {
    let mut factory = Factory::new(&[]);
    let mut server = factory.server.take().unwrap();
    drop(server.stdin.take());
    server.wait().unwrap();
    fs::write(factory.root().join("chat.py"), CHAT).unwrap();
    let added = Chat(&factory).add("telegram");
    assert!(added.status.success());
    let added: Value = serde_json::from_slice(&added.stdout).unwrap();
    let code = added["code"].as_str().unwrap();

    // A folder in its place makes every write of the cursor fail.
    let cursor = factory.root().join(".spool/chat/telegram.cursor");
    fs::create_dir(&cursor).unwrap();
    factory.serve(&["--chat-adapter", "chat.py"]);
    let chat = Chat(&factory);
    chat.write("7", Chat::now(), code);
    factory.until("problem", || {
        let listed = factory.json(&["remote", "chat", "list"]);
        let problem = listed["services"][0]["problem"].as_str();
        problem.is_some_and(|p| p.contains("could not save"))
    });
    assert!(chat.replies().is_empty());

    // Nobody sends it again. It is answered once its place can be kept.
    fs::remove_dir(&cursor).unwrap();
    factory.until("link", || !chat.replies().is_empty());
    assert!(chat.replies()[0].1.contains("linked to"));
}

#[test]
fn a_stranger_who_keeps_writing_is_recorded_once() {
    let mut factory = Factory::new(&[]);
    let mut server = factory.server.take().unwrap();
    drop(server.stdin.take());
    server.wait().unwrap();
    fs::write(factory.root().join("chat.py"), CHAT).unwrap();
    let added = Chat(&factory).add("telegram");
    assert!(added.status.success());
    let added: Value = serde_json::from_slice(&added.stdout).unwrap();
    let code = added["code"].as_str().unwrap();
    factory.serve(&["--chat-adapter", "chat.py"]);
    let chat = Chat(&factory);
    for _ in 0..20 {
        chat.write("666", Chat::now(), "status");
    }
    factory.until("hint", || !chat.replies().is_empty());

    // Messages are handled in order, so this comes after all of those.
    assert!(chat.ask(code).contains("linked to"));
    assert_eq!(chat.replies().len(), 2);
    let seen = fs::read(factory.root().join(".spool/chat/telegram.seen")).unwrap();
    let seen: Vec<String> = serde_json::from_slice(&seen).unwrap();
    assert_eq!(seen.len(), 2, "the hint and the link: {seen:?}");
}

#[test]
fn a_chat_hears_when_its_message_could_not_be_recorded() {
    let mut factory = Factory::new(&[]);
    let mut server = factory.server.take().unwrap();
    drop(server.stdin.take());
    server.wait().unwrap();
    fs::write(factory.root().join("chat.py"), CHAT).unwrap();
    let added = Chat(&factory).add("telegram");
    assert!(added.status.success());
    let added: Value = serde_json::from_slice(&added.stdout).unwrap();
    let code = added["code"].as_str().unwrap();
    factory.serve(&["--chat-adapter", "chat.py"]);
    let chat = Chat(&factory);
    assert!(chat.ask(code).contains("linked to"));

    // A folder in its place makes every write of the record fail.
    let seen = factory.root().join(".spool/chat/telegram.seen");
    fs::remove_file(&seen).unwrap();
    fs::create_dir(&seen).unwrap();
    let said = chat.ask("pause");
    assert!(said.contains("nothing was done"), "{said}");

    // It did not act, and sending it again works once the disk does.
    fs::remove_dir(&seen).unwrap();
    assert!(!chat.ask("status").contains("is paused"));
    assert!(chat.ask("pause").contains("Paused"));
}

#[test]
fn a_chat_says_who_may_not_work_and_that_no_news_was_read() {
    let mut factory = Factory::new(&[]);
    let mut server = factory.server.take().unwrap();
    drop(server.stdin.take());
    server.wait().unwrap();
    let path = factory.root().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["groups"]["here"]["billing"] = json!("subscription");
    fs::write(&path, pool.to_string()).unwrap();
    fs::write(factory.root().join("chat.py"), CHAT).unwrap();
    let added = Chat(&factory).add("telegram");
    let added: Value = serde_json::from_slice(&added.stdout).unwrap();
    let code = added["code"].as_str().unwrap();
    let flags = ["--start", "--leader", "solo", "--chat-adapter", "chat.py"];
    factory.listen(&flags);
    let chat = Chat(&factory);
    assert!(chat.ask(code).contains("linked to"));

    // Before, both answers were those of a factory in which everybody works.
    factory.json(&["queue", "add", "m.json", "--id", "job"]);
    for what in ["Which jobs need attention?", "run"] {
        let said = chat.ask(what);
        assert!(
            said.contains("Without solo") && said.contains("--all-in --live"),
            "{said}"
        );
    }

    let said = chat.ask("news");
    assert!(said.contains("no page was read"), "{said}");
    let news = |unread: Option<&str>| {
        let entry = json!({"source":"codex","title":"1.2","at":null,"url":"https://example.test",
            "text":unread,"found_at":1});
        let feed = json!({"url":"https://example.test","read_at":1,"failing":false});
        let news = json!({"version":1,"checked_at":1,"sources":{"codex":feed},
            "entries":{"codex-1":entry},"findings":[]});
        fs::write(factory.root().join(".spool/news.json"), news.to_string()).unwrap();
        chat.ask("news")
    };
    assert!(news(Some("Fixes.")).contains("no agent read them yet"));
    assert_eq!(news(None), "Nothing upstream needs you.");
}

#[test]
fn a_chat_of_the_app_hears_which_switch_of_the_app_lets_an_agent_work() {
    let mut factory = linked();
    let path = factory.root().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["groups"]["here"]["billing"] = json!("subscription");
    fs::write(&path, pool.to_string()).unwrap();
    factory.serve(&[
        "--start",
        "--live",
        "--leader",
        "solo",
        "--chat-adapter",
        "chat.py",
    ]);
    factory.json(&["queue", "add", "m.json", "--id", "job"]);
    // The command that it named before says only that this factory is served already. The app calls
    // its switch and that page so.
    for what in ["Which jobs need attention?", "run"] {
        let said = Chat(&factory).ask(what);
        let how = "Without solo. For that, turn on All-in mode in Factory settings of Spool on \
                   your computer.";
        assert!(
            said.contains(how) && !said.contains("remote serve"),
            "{said}"
        );
    }
}

#[test]
fn a_chat_command_that_goes_on_below_is_a_question_and_does_not_act() {
    let mut factory = Factory::new(&[]);
    let mut server = factory.server.take().unwrap();
    drop(server.stdin.take());
    server.wait().unwrap();
    fs::write(factory.root().join("chat.py"), CHAT).unwrap();
    let added = Chat(&factory).add("telegram");
    assert!(added.status.success());
    let added: Value = serde_json::from_slice(&added.stdout).unwrap();
    let code = added["code"].as_str().unwrap();
    factory.serve(&["--chat-adapter", "chat.py"]);
    let chat = Chat(&factory);
    assert!(chat.ask(code).contains("linked to"));

    let said = chat.ask("pause\nonly the auth job, or everything?");
    assert!(said.contains("leader is turned off"), "{said}");
    assert!(!chat.ask("status").contains("is paused"));

    // A mail signature below an empty line changes nothing.
    // A mail in which nothing stands but what it quotes.
    let said = chat.ask("");
    assert!(said.starts_with("There are no words of yours"), "{said}");
    let said = chat.ask("pause\n\nSent from my phone");
    assert!(said.contains("Paused"), "{said}");
    assert!(chat.ask("status").contains("is paused"));
}

#[test]
fn a_number_means_what_stood_beside_it_when_it_was_written() {
    let mut factory = linked();
    factory.json(&["queue", "add", "m.json", "--id", "job"]);
    let steps = json!([{"do":"pause","why":"The tests fail."},
        {"do":"note","to":"job","text":"Mind the tests.","why":"So it knows."},
        {"do":"resume","why":"It can go on."}]);
    let more = json!({"action":"pause", "do":steps});
    fs::write(factory.root().join("offers.json"), more.to_string()).unwrap();
    factory.serve(&["--leader", "solo", "--live", "--chat-adapter", "chat.py"]);
    let chat = Chat(&factory);
    let now = Chat::now();
    // They send this at that second, and what comes back is in the chat at the other one.
    let sent = |text: &str, at: u64, back: u64| {
        fs::write(factory.root().join("clock"), (now + back).to_string()).unwrap();
        let before = chat.replies().len();
        chat.write("7", now + at, text);
        factory.until(text, || chat.replies().len() > before);
        chat.replies()[before].1.clone()
    };
    let paused = || factory.json(&["queue", "status"])["paused"] == true;
    let notes = || {
        let notes = factory.json(&["queue", "notes", "job"])["notes"].take();
        notes.as_array().unwrap().len()
    };
    let said = sent("What now?", 0, 10);
    assert!(
        said.contains("1: Pause the queue\n2: Tell job. “Mind the tests.”"),
        "{said}"
    );
    let said = sent("1", 15, 20);
    assert!(said.starts_with("Done\n\n1: Tell job"), "{said}");
    assert!(said.contains("\n2: Allow new jobs again\n"), "{said}");
    assert!(paused());
    // They sent both in a row, so the second number is from the first list as well.
    let said = sent("2", 16, 30);
    let only = "1: Allow new jobs again\n\nSend a number to do that";
    assert_eq!(said, format!("Done\n\n{only}"));
    assert_eq!((paused(), notes()), (true, 1));
    // In the second in which a list comes, nobody knows which one they had read.
    let said = sent("1", 30, 40);
    assert!(said.contains("nothing was done"), "{said}");
    assert!(said.ends_with(&format!("\n\n{only}")), "{said}");
    assert_eq!((paused(), notes()), (true, 1));
    assert_eq!(sent("1", 41, 50), "Done");
    assert!(!paused());
}

#[test]
fn a_number_after_an_answer_that_got_lost_does_nothing_else() {
    let mut factory = linked();
    fs::write(factory.root().join("asks"), "").unwrap();
    for job in ["one", "two"] {
        factory.json(&["queue", "add", "m.json", "--id", job]);
    }
    factory.json(&["queue", "work"]);
    factory.serve(&["--chat-adapter", "chat.py"]);
    let chat = Chat(&factory);
    let open = || {
        let all = factory.json(&["inbox"])["entries"].take();
        let all = all.as_array().unwrap().iter();
        all.filter(|e| e["kind"] == "question").count()
    };
    assert!(chat.ask("inbox").contains("1: You decide, all 2"));
    // A third one comes before they answer, and the word about that never arrives.
    fs::write(factory.root().join("silent"), "").unwrap();
    factory.json(&["ask", "May I delete the old exports?", "--from", "claude"]);
    assert!(chat.ask("inbox").contains("1: You decide, all 3"));
    fs::remove_file(factory.root().join("silent")).unwrap();
    let said = chat.pick("1");
    assert!(said.contains("nothing was done"), "{said}");
    assert!(said.contains("1: You decide, all 3"), "{said}");
    assert_eq!(open(), 3);
}

#[test]
fn a_chat_hears_what_came_of_an_answer_that_took_long() {
    let mut factory = linked();
    factory.serve(&["--chat-adapter", "chat.py"]);
    let chat = Chat(&factory);
    factory.json(&["ask", "Is it Monday?", "--from", "claude"]);
    assert!(chat.ask("inbox").contains("1: You decide"));
    // What the answer does stands still for longer than a chat waits.
    let turn = fs::File::create(factory.root().join(".spool/turns.lock")).unwrap();
    turn.lock().unwrap();
    let said = chat.pick("1");
    assert!(said.starts_with("It has begun."), "{said}");
    // Somebody else settled it, so this one fails in the end.
    let file = factory.root().join(".spool/inbox.json");
    let mut book: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    for question in book["questions"].as_object_mut().unwrap().values_mut() {
        question["answer"] = json!([Chat::now(), "no"]);
    }
    fs::write(&file, book.to_string()).unwrap();
    let before = chat.replies().len();
    drop(turn);
    factory.until("the end", || chat.replies().len() > before);
    assert_eq!(chat.replies()[before].1, "this is settled already");
}

#[test]
fn a_chat_hears_how_much_waits_but_never_what_and_a_number_answers_it() {
    let mut factory = Factory::new(&[]);
    let mut server = factory.server.take().unwrap();
    drop(server.stdin.take());
    server.wait().unwrap();
    fs::write(factory.root().join("chat.py"), CHAT).unwrap();
    let added = Chat(&factory).add("telegram");
    let added: Value = serde_json::from_slice(&added.stdout).unwrap();
    factory.serve(&["--chat-adapter", "chat.py"]);
    let chat = Chat(&factory);
    assert!(
        chat.ask(added["code"].as_str().unwrap())
            .contains("linked to")
    );
    let device = factory.json(&["remote", "devices"])["devices"][0]["id"].clone();
    let device = device.as_str().unwrap();
    let ask = |what: &str| {
        let choices = ["--choice", "yes", "--choice", "no"];
        factory.json(&[&["ask", what, "--from", "claude"], &choices[..]].concat());
    };
    let hears = |things: usize| {
        let before = chat.replies().len();
        later(&factory, device, things);
        factory.until("news", || chat.replies().len() > before);
        chat.replies()[before].clone()
    };

    // Before anything was offered, a number is a question like any other.
    assert!(chat.pick("1").contains("leader"));
    assert_eq!(chat.ask("inbox"), "Nothing needs you");
    ask("Is the launch on Monday?");
    let (to, said) = hears(1);
    assert_eq!(to, "c7");
    let how = "in Spool, on your computer or its phone page";
    assert_eq!(
        said,
        format!(
            "Claude Code asks something\nA question.\n\n1: You decide\n\nSend a number, or read and answer it {how}"
        )
    );
    assert_eq!(chat.ask("inbox"), said);
    assert!(chat.pick("2").contains("leader"), "there is no second one");
    // What stands below it can change what they mean. A name below a mail does not.
    assert!(chat.pick("1\nor is that wrong?").contains("leader"));
    let signed = chat.pick("1.\n\nSam");
    assert_eq!(signed, "Done\n\nNothing needs you");
    assert_eq!(factory.json(&["inbox"])["entries"], json!([]));

    // In quiet hours nothing comes, and afterwards both at once.
    hush(&factory);
    ask("Is the launch on Tuesday?");
    ask("Is it later?");
    let before = chat.replies().len();
    later(&factory, device, 3);
    thread::sleep(Duration::from_millis(700));
    assert_eq!(chat.replies().len(), before);
    factory.json(&["inbox", "tell", "--quiet", "none"]);
    factory.until("news", || chat.replies().len() > before);
    let said = &chat.replies()[before].1;
    assert!(
        said.starts_with("2 things need you\n2 questions."),
        "{said}"
    );
    assert!(said.contains("1: You decide, all 2"), "{said}");
    // Its words do the same. A muted chat gets answers only.
    assert_eq!(chat.pick("You decide"), "Done\n\nNothing needs you");
    assert!(chat.ask("mute").contains("Muted"));
    ask("Or never?");
    let before = chat.replies().len();
    thread::sleep(Duration::from_millis(700));
    assert_eq!(chat.replies().len(), before);
    let said = chat.ask("inbox");
    assert!(said.starts_with("Claude Code asks something"), "{said}");
    let all: String = chat.replies().into_iter().map(|(_, text)| text).collect();
    assert!(!all.contains("launch") && !all.contains("never?"), "{all}");

    // An update starts Spool again, and the message is still the last one in the chat.
    let mut server = factory.server.take().unwrap();
    drop(server.stdin.take());
    server.wait().unwrap();
    factory.serve(&["--chat-adapter", "chat.py"]);
    assert_eq!(Chat(&factory).pick("1"), "Done\n\nNothing needs you");
    let kept = fs::read_to_string(factory.root().join(".spool/chat/numbers.json")).unwrap();
    assert!(!kept.contains("never?"), "{kept}");
}

#[test]
fn a_chat_that_is_connected_again_does_nothing_twice() {
    let mut factory = linked();
    factory.serve(&["--chat-adapter", "chat.py"]);
    let chat = Chat(&factory);
    assert!(chat.ask("pause").contains("Paused"));
    factory.json(&["queue", "resume"]);
    let before = chat.replies().len();
    let lines = || {
        let setups = fs::read_to_string(factory.root().join("setups")).unwrap();
        setups.matches("\"check\": false").count()
    };
    let old = lines();
    // Its place is gone, so this reads all from the beginning.
    assert!(chat.add("telegram").status.success());
    factory.until("new line", || lines() > old);
    assert!(chat.ask("status").contains("Nothing is running"));
    assert_eq!(chat.replies().len(), before + 1, "{:?}", chat.replies());
    assert_eq!(factory.json(&["queue", "status"])["paused"], false);
    // What another bot hears has numbers of its own.
    let seen = factory.root().join(".spool/chat/telegram.seen");
    assert!(seen.exists());
    factory.end();
    let other = format!("{}/.\n", factory.root().display());
    let added = Chat(&factory).add_with("telegram", &other);
    assert!(added.status.success());
    assert!(!seen.exists());
}

/// A factory with a linked chat, and the server ended.
fn linked() -> Factory {
    let mut factory = Factory::new(&[]);
    factory.end();
    fs::write(factory.root().join("chat.py"), CHAT).unwrap();
    let added = Chat(&factory).add("telegram");
    let added: Value = serde_json::from_slice(&added.stdout).unwrap();
    factory.serve(&["--chat-adapter", "chat.py"]);
    let said = Chat(&factory).ask(added["code"].as_str().unwrap());
    assert!(said.contains("linked to"), "{said}");
    factory.end();
    // It may have looked how the work stands, or not. Each test begins with what it finds.
    let _ = fs::remove_file(factory.root().join(".spool/chat/told.json"));
    factory
}

impl Factory {
    /// End the server as the app does, and say what it read and wrote.
    fn end(&mut self) -> Value {
        let mut server = self.server.take().unwrap();
        drop(server.stdin.take());
        server.wait().unwrap();
        serde_json::from_slice(&fs::read(self.root().join("io.json")).unwrap()).unwrap()
    }

    /// Say in the receipt of a job how it stands, as a shift does that ends before anybody
    /// looks.
    fn stands(&self, id: &str, status: &str) {
        let path = self.root().join(".spool/queue/jobs").join(id);
        let path = path.join("receipt.json");
        let mut row: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        row["status"] = json!(status);
        fs::write(path.with_extension("new"), row.to_string()).unwrap();
        fs::rename(path.with_extension("new"), path).unwrap();
    }
}

// What makes a file another one is not known elsewhere, so it is read there each time.
#[cfg(unix)]
#[test]
fn a_linked_chat_reads_no_job_again_while_nothing_happens() {
    let mut factory = linked();
    factory.json(&["queue", "add", "m.json", "--id", "over"]);
    factory.json(&["queue", "work"]);
    factory.json(&["queue", "pause"]);
    for n in 0..40 {
        factory.json(&["queue", "add", "m.json", "--id", &format!("waits-{n}")]);
    }
    // What was saved just now is read again until it is two seconds old. A muted chat is
    // told nothing, so all that is left is the look whether a shift has ended.
    thread::sleep(Duration::from_millis(2500));
    factory.serve(&["--chat-adapter", "chat.py"]);
    assert!(Chat(&factory).ask("mute").contains("Muted"));
    factory.end();
    let mut read = |seconds: u64| {
        factory.serve(&["--chat-adapter", "chat.py"]);
        let began = Instant::now();
        thread::sleep(Duration::from_secs(seconds));
        let counts = factory.end();
        println!("{seconds} seconds: {counts}");
        let bytes = counts["bytes_read"].as_u64().unwrap();
        (bytes, began.elapsed())
    };
    let ((short, _), (long, took)) = (read(1), read(7));
    // Every two seconds it looks. With the receipts of those that wait that was 60 kB.
    let looks = took.as_secs() / 2 + 1;
    let each = long.saturating_sub(short) / looks;
    assert!(each < 15_000, "{each} bytes for each of {looks} looks");
}

#[test]
fn what_a_phone_and_a_chat_are_told_of_takes_no_look_at_the_runs() {
    let mut factory = Factory::new(&[]);
    factory.json(&["queue", "add", "m.json", "--id", "over"]);
    factory.json(&["queue", "work"]);
    factory.json(&["ask", "Is it Monday?", "--from", "claude"]);
    let token = factory.join();
    let shown = factory.get("/api/notice", &token);
    assert_eq!((shown.0, &shown.1["count"]), (200, &json!(1)), "{shown:?}");
    // A computer that nobody looks at asks for this day and night.
    let counts = factory.end();
    assert_eq!(counts["run_dir_entries_read"], 0, "{counts}");
}

#[test]
fn a_chat_hears_of_a_job_that_stopped_again_after_somebody_let_it_go_on() {
    let mut factory = linked();
    factory.json(&["inbox", "tell", "--quiet", "none"]);
    // A shift that is over makes the index, and nobody works after it.
    factory.json(&["queue", "add", "m.json", "--id", "over"]);
    factory.json(&["queue", "work"]);
    factory.json(&["queue", "pause"]);
    factory.json(&["queue", "add", "m.json", "--id", "job"]);
    factory.serve(&["--chat-adapter", "chat.py"]);
    let chat = Chat(&factory);
    let news = || {
        let all = chat.replies().into_iter().map(|(_, text)| text);
        let news: Vec<_> = all.filter(|t| t.contains("Work has stopped")).collect();
        news
    };
    for times in 1..=2 {
        // The look before it stopped is what the next one is compared with.
        factory.until("news", || {
            factory.stands("job", "queued");
            thread::sleep(Duration::from_millis(3000));
            factory.stands("job", "held");
            thread::sleep(Duration::from_millis(3000));
            news().len() >= times
        });
        let said = "Work has stopped. 0 verified jobs, 1 need a look";
        assert_eq!(news()[times - 1], said);
    }
    // A shift that is over before anybody saw it at work is told as well.
    let before = news().len();
    factory.json(&["queue", "cancel", "job"]);
    factory.json(&["queue", "resume"]);
    thread::sleep(Duration::from_millis(3000));
    factory.json(&["queue", "add", "m.json", "--id", "short"]);
    factory.json(&["queue", "work"]);
    factory.until("news", || news().len() > before);
    assert_eq!(news()[before], "Work has stopped. 1 verified job");
}

#[test]
fn a_chat_hears_that_work_stopped_although_the_first_word_got_lost() {
    let mut factory = linked();
    factory.json(&["inbox", "tell", "--quiet", "none"]);
    factory.json(&["queue", "add", "m.json", "--id", "before"]);
    factory.json(&["queue", "work"]);
    factory.serve(&["--chat-adapter", "chat.py"]);
    let root = factory.root().to_owned();
    let told = || -> Value {
        let raw = fs::read(root.join(".spool/chat/told.json")).unwrap_or_default();
        let all: Value = serde_json::from_slice(&raw).unwrap_or_default();
        let mut all = all.as_object().cloned().unwrap_or_default().into_iter();
        all.next().map_or(Value::Null, |(_, one)| one)
    };
    let news = || -> Vec<String> {
        let out = fs::read_to_string(root.join("out")).unwrap();
        let all = out
            .lines()
            .map(|row| serde_json::from_str::<Value>(row).unwrap());
        let all = all.map(|row| row["text"].as_str().unwrap().to_owned());
        all.filter(|text| text.contains("Work has stopped"))
            .collect()
    };
    // What was over when the chat was linked is none.
    factory.until("first look", || told()["verified"] == 1);
    assert_eq!(news(), [""; 0]);
    // The service takes this one, and nobody hears whether it is there.
    fs::write(root.join("silent"), "").unwrap();
    factory.json(&["queue", "add", "m.json", "--id", "one"]);
    factory.json(&["queue", "work"]);
    factory.until("a word", || news().len() == 1);
    assert_eq!(told()["verified"], 1);
    fs::remove_file(root.join("silent")).unwrap();
    factory.end();
    // Another one ends while nobody serves.
    factory.json(&["queue", "add", "m.json", "--id", "two"]);
    factory.json(&["queue", "work"]);
    factory.serve(&["--chat-adapter", "chat.py"]);
    factory.until("the word again", || news().len() == 2);
    assert_eq!(news()[1], "Work has stopped. 2 verified jobs");
    factory.until("its arrival", || told()["verified"] == 3);
    factory.end();
    factory.serve(&["--chat-adapter", "chat.py"]);
    thread::sleep(Duration::from_millis(700));
    assert_eq!(news().len(), 2);
}

#[test]
fn a_chat_hears_what_was_done_when_the_pool_was_edited_meanwhile() {
    let mut factory = Factory::new(&[]);
    let mut server = factory.server.take().unwrap();
    drop(server.stdin.take());
    server.wait().unwrap();
    fs::write(factory.root().join("chat.py"), CHAT).unwrap();
    factory.json(&["inbox", "tell", "--quiet", "none"]);
    factory.json(&["queue", "add", "m.json", "--id", "before"]);
    factory.json(&["queue", "work"]);
    let added = Chat(&factory).add("telegram");
    let added: Value = serde_json::from_slice(&added.stdout).unwrap();
    factory.serve(&["--chat-adapter", "chat.py"]);
    let chat = Chat(&factory);
    let linked = chat.ask(added["code"].as_str().unwrap());
    assert!(linked.contains("linked to"), "{linked}");
    assert_eq!(chat.ask("jobs"), "before: verified");

    fs::write(factory.root().join("hold"), "").unwrap();
    fs::remove_file(factory.root().join("started")).unwrap();
    for id in ["one", "two"] {
        factory.json(&["queue", "add", "m.json", "--id", id]);
    }
    let mut shift = factory
        .command(&["queue", "work"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    factory.until("call", || factory.root().join("started").exists());
    // Let the server see that work goes on.
    factory.until("work", || chat.ask("status").contains("1 agent working"));
    thread::sleep(Duration::from_secs(2));
    edit_pool(&factory);
    thread::sleep(Duration::from_secs(1));
    let jobs = chat.ask("jobs");
    assert!(jobs.contains("one: ") && jobs.contains("two: "), "{jobs}");

    let before = chat.replies().len();
    fs::remove_file(factory.root().join("hold")).unwrap();
    assert!(shift.wait().unwrap().success());
    factory.until("news", || chat.replies().len() > before);
    let news = &chat.replies()[before].1;
    assert_eq!(news, "Work has stopped. 2 verified jobs");
    edit_pool(&factory);
    thread::sleep(Duration::from_secs(1));
    let jobs = chat.ask("jobs");
    let mut jobs: Vec<_> = jobs.lines().collect();
    jobs.sort_unstable();
    assert_eq!(jobs, ["before: verified", "one: verified", "two: verified"]);
    let status = chat.ask("status");
    assert!(status.ends_with("\n\n3 verified jobs"), "{status}");
}

#[test]
fn a_chat_unlinked_while_the_leader_thinks_never_gets_the_answer() {
    let mut factory = Factory::new(&[]);
    let mut server = factory.server.take().unwrap();
    drop(server.stdin.take());
    server.wait().unwrap();
    fs::write(factory.root().join("chat.py"), CHAT).unwrap();
    let added = Chat(&factory).add("telegram");
    assert!(added.status.success());
    let added: Value = serde_json::from_slice(&added.stdout).unwrap();
    let code = added["code"].as_str().unwrap();
    factory.serve(&["--leader", "solo", "--live", "--chat-adapter", "chat.py"]);
    let chat = Chat(&factory);
    assert!(chat.ask(code).contains("linked to"));
    let token = factory.join();

    let think = factory.root().join("think");
    fs::write(&think, "").unwrap();
    chat.write("7", Chat::now(), "What is next?");
    factory.until("question", || factory.root().join("goals").exists());
    assert!(chat.ask("unlink").contains("no longer linked"));
    fs::remove_file(&think).unwrap();
    factory.until("answer", || {
        let (status, leader) = factory.get("/api/leader", &token);
        status == 200 && leader["asking"].is_null()
    });

    // A whole second answer takes longer than sending the first one would.
    let ask = json!({"message":"And after that?"});
    assert_eq!(factory.post("/api/leader", &token, ask).0, 200);
    let replies = chat.replies();
    assert_eq!(replies.len(), 2, "the link and the unlink: {replies:?}");
}

#[test]
fn a_linked_chat_steers_asks_and_hears_back_and_strangers_do_nothing() {
    let mut factory = Factory::new(&[]);
    // Start again with the stand-in service and the operator's permissions.
    let mut server = factory.server.take().unwrap();
    drop(server.stdin.take());
    server.wait().unwrap();
    fs::write(factory.root().join("chat.py"), CHAT).unwrap();
    let chat = Chat(&factory);

    // A refused token is never kept.
    let refused = chat.add("slack");
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("not accepted"));
    assert!(!factory.root().join(".spool/chat/slack.json").exists());

    let added = chat.add("telegram");
    let error = String::from_utf8_lossy(&added.stderr).into_owned();
    assert!(added.status.success(), "{error}");
    let added: Value = serde_json::from_slice(&added.stdout).unwrap();
    let code = added["code"].as_str().unwrap().replace('-', "");
    assert_eq!(added["link"], format!("https://t.me/my_bot?start={code}"));
    let secret = factory.root().to_str().unwrap().to_owned();
    assert!(!added.to_string().contains(&secret));
    let file = factory.root().join(".spool/chat/telegram.json");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }
    // A project of your own may not ignore Spool's folder. Git leaves the
    // token out all the same.
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(factory.root())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("XDG_CONFIG_HOME", factory.root().join("config"))
            .output();
        out.unwrap().status.success()
    };
    assert!(git(&["init", "--quiet"]));
    assert!(git(&[
        "check-ignore",
        "--quiet",
        ".spool/chat/telegram.json"
    ]));

    let adapter = factory.root().join("chat.py");
    let adapter = adapter.to_str().unwrap().to_owned();
    let flags = ["--start", "--max-hours", "2", "--leader", "solo", "--live"];
    factory.serve(&[&flags[..], &["--chat-adapter", &adapter]].concat());
    let chat = Chat(&factory);

    // A stranger gets one hint, whatever they send, and a code dies the same
    // way it does for a phone.
    for text in ["status", "run", "pause"] {
        chat.write("666", Chat::now(), text);
    }
    factory.until("hint", || !chat.replies().is_empty());
    let hello = chat.ask(&format!("/start {code}"));
    assert!(
        hello.contains("linked to") && hello.contains("run 4h"),
        "{hello}"
    );
    assert!(
        hello.ends_with("No thread below a message is read."),
        "{hello}"
    );
    let replies = chat.replies();
    assert_eq!(replies.len(), 2, "{replies:?}");
    assert_eq!(replies[0].0, "c666");
    assert!(replies[0].1.contains("private"));
    chat.write("666", Chat::now(), &code);
    factory.until("refusal", || chat.replies().len() == 3);
    assert!(chat.replies()[2].1.contains("no longer valid"));

    // A linked chat that opens a new link uses the code up and asks no agent.
    let again = factory.json(&["remote", "chat", "link", "telegram"]);
    let again = again["code"].as_str().unwrap();
    let said = chat.ask(&format!("/start {again}"));
    assert!(said.contains("already linked"), "{said}");
    // Opening the same link once more, with its code spent, asks none either.
    let said = chat.ask(&format!("/start {again}"));
    assert!(
        said.contains("already linked") && said.contains("Send “help”"),
        "{said}"
    );
    let devices = factory.json(&["remote", "devices"]);
    assert_eq!(devices["pairing_expires_at"], Value::Null);
    assert_eq!(devices["devices"].as_array().unwrap().len(), 1);
    assert!(!factory.root().join("goals").exists());

    hush(&factory);
    factory.json(&["queue", "add", "m.json", "--id", "fix-auth"]);
    assert!(chat.ask("status").contains("1 waiting"));
    assert!(!chat.ask("usage").contains("24 hours"));
    paid(factory.root(), "paid", 1);
    let usage = chat.ask("usage");
    assert!(
        usage.contains("Last 24 hours\nCost: about $2.00 with API keys at API prices."),
        "{usage}"
    );
    // A phone's dictation splits names. The job is still found, and the agent
    // reads the name this project uses.
    factory.json(&["words", "add", "GitHub", "--heard", "get up"]);
    let noted = chat.ask("Note fix auth Keep the newline on get up");
    assert!(noted.contains("Noted. The next agent call on fix-auth"));
    let notes = factory.json(&["queue", "notes", "fix-auth"]);
    assert_eq!(notes["notes"][0]["text"], "Keep the newline on GitHub");
    // A note may start on the line below the job. It asks no agent.
    let noted = chat.ask("note fix-auth\nLeave the tests alone");
    assert!(noted.contains("Noted. The next agent call on fix-auth"));
    let notes = factory.json(&["queue", "notes", "fix-auth"]);
    assert!(notes.to_string().contains("Leave the tests alone"));
    assert!(!factory.root().join("goals").exists());
    assert!(chat.ask("pause").contains("Paused"));
    assert!(chat.ask("status").contains("is paused"));
    assert_eq!(
        chat.ask("run"),
        "The queue is paused, so nothing starts. Send “resume” first"
    );
    assert_eq!(
        chat.ask("resume"),
        "Resumed. Nobody works now. Send “run” to start work"
    );
    assert!(chat.ask("stop").starts_with("Nothing is running."));
    assert!(chat.ask("cancel ../pool").len() < 300);

    // Written while this computer was off: it must not act now.
    let before = chat.replies().len();
    chat.write("7", Chat::now() - 3600, "run");
    factory.until("late reply", || chat.replies().len() > before);
    let late = "This came too late, so nothing was done. Send it again if you still want it.";
    assert_eq!(chat.replies()[before].1, late);
    assert!(!factory.root().join("started").exists());

    // Longer than the operator allows, and then a real shift with its news.
    assert!(chat.ask("run 5h").contains("too long"));
    fs::write(factory.root().join("hold"), "").unwrap();
    assert!(chat.ask("run").contains("Working"));
    factory.until("call", || factory.root().join("started").exists());
    let working = chat.ask("status");
    assert!(
        working.contains("1 agent working") && working.contains("solo on fix-auth"),
        "{working}"
    );
    // A disk that is full is named while that lasts.
    let full = factory.root().join(".spool/queue/storage.json");
    let words = "The disk of studio has 1.1 GB left.";
    let holds = json!({"studio":{"status":"full","words":words}});
    fs::write(&full, holds.to_string()).unwrap();
    assert!(chat.ask("status").contains(words));
    // A standstill is told once it is a long one, without the words of a check, which can
    // name private files. An agent that rests holds up nobody.
    let before = chat.replies().len();
    factory.json(&["inbox", "tell", "--quiet", "none"]);
    let event = |kind: &str, key: &str, minutes: u64| {
        json!({"id":format!("{kind}-{key}"), "kind":kind, "key":key, "places":1,
            "since":Chat::now() - minutes * 60, "why":"a change failed a check with the others",
            "does":"It is out.", "said":{"by":"a check","text":"see private/plans.txt"}})
    };
    let still = json!({"as_of":Chat::now(), "began":0, "events":[event("landing", "main", 40),
        event("landing", "docs", 20), event("worker", "solo", 40)]});
    factory.until("standstill", || {
        // The shift looks too, and finds nothing.
        fs::write(factory.root().join(".spool/still.json"), still.to_string()).unwrap();
        chat.replies().len() > before
    });
    let says = "Nothing landed for 40 minutes: a change failed a check with the others. It is out.";
    assert_eq!(chat.replies()[before].1, says);
    // The shift ends in quiet hours. That is told after them.
    hush(&factory);
    let before = chat.replies().len();
    fs::remove_file(factory.root().join("hold")).unwrap();
    let status = || factory.json(&["queue", "status"]);
    factory.until("end", || status()["consumer_active"] == false);
    thread::sleep(Duration::from_millis(700));
    assert_eq!(chat.replies().len(), before);
    factory.json(&["inbox", "tell", "--quiet", "none"]);
    factory.until("news", || chat.replies().len() > before);
    let news = &chat.replies()[before];
    assert_eq!(news.0, "c7");
    assert!(
        news.1.contains("Work has stopped. 1 verified job"),
        "{news:?}"
    );

    // Anything that is not exactly a command goes to the leader, whose
    // suggestion still needs the person's own word.
    let answer = chat.ask("Should we run the rest on get up now?");
    assert!(answer.starts_with("Two jobs are ready."), "{answer}");
    assert!(answer.ends_with("Send “run” to do that."), "{answer}");
    let turn = factory.json(&["activity"])["runs"][0]["run"].clone();
    let turn = factory
        .root()
        .join(".spool/runs")
        .join(turn.as_str().unwrap());
    let asked = fs::read_to_string(turn.join("lead.json")).unwrap();
    assert!(asked.contains("the rest on GitHub now?"), "{asked}");
    // What it offers has a number, and its words do the same.
    offers(&factory, &["pause", "resume"]);
    let answer = chat.ask("And now?");
    let list = "1: Pause the queue\n2: Allow new jobs again\n\nSend a number to do that";
    assert_eq!(answer, format!("Two jobs are ready.\n\n{list}"));
    let left = "Done\n\n1: Allow new jobs again\n\nSend a number to do that";
    assert_eq!(chat.pick("1"), left);
    assert!(chat.ask("status").contains("is paused"));
    assert_eq!(chat.pick("Allow new jobs again"), "Done");
    assert!(!chat.ask("status").contains("is paused"));

    // The same id must not act twice, and the engine confirms what it stored.
    // Messages are handled in order, so the last answer comes after any other.
    let before = chat.replies().len();
    let at = Chat::now();
    chat.write_id("same-message", "7", at, "status");
    chat.write_id("same-message", "7", at, "pause");
    chat.write("7", at, "help");
    let extra = || -> Vec<_> {
        let new = chat.replies().split_off(before);
        new.into_iter().map(|(_, text)| text).collect()
    };
    factory.until("once", || extra().iter().any(|t| t.contains("steer a job")));
    let extra = extra();
    assert_eq!(extra.len(), 2, "{extra:?}");
    assert!(!extra[0].contains("Paused"), "{extra:?}");
    let seen = fs::read_to_string(factory.root().join(".spool/chat/telegram.seen")).unwrap();
    assert!(seen.contains("same-message"), "{seen}");
    factory.until("ack", || {
        let cursor = fs::read_to_string(factory.root().join(".spool/chat/telegram.cursor"));
        let acks = fs::read_to_string(factory.root().join("acks")).unwrap();
        cursor.is_ok_and(|cursor| acks.lines().any(|line| line == cursor))
    });

    let listed = factory.json(&["remote", "chat", "list"]);
    assert!(!listed.to_string().contains(&secret));
    assert_eq!(listed["services"][0]["state"], "ready");
    assert_eq!(listed["services"][0]["linked"].as_array().unwrap().len(), 1);
    let log = fs::read_to_string(factory.root().join(".spool/remote.log")).unwrap();
    assert!(!log.contains("Should we") && !log.contains("newline"));

    // Removing the service forgets the token and unlinks its chats at once.
    let left = factory.json(&["remote", "chat", "remove", "telegram"]);
    assert_eq!(left["services"], json!([]));
    assert_eq!(left["more"], "spool remote chat add telegram");
    assert!(!file.exists());
    assert_eq!(factory.json(&["remote", "devices"])["devices"], json!([]));
    let before = chat.replies().len();
    chat.write("7", Chat::now(), "status");
    factory.until("end", || factory.root().join("gone").exists());
    assert_eq!(chat.replies().len(), before);
}

#[cfg(unix)]
#[test]
fn tailscale_gets_the_accounts_real_home_when_home_is_overridden() {
    use std::os::unix::fs::PermissionsExt;
    let factory = Factory::new(&[]);
    let root = factory.root();
    let script = r#"#!/bin/sh
cd "$(dirname "$0")"
printf '%s\n' "$HOME" >> homes
case "$*" in
  "status --json") echo '{"BackendState":"Running","Self":{"DNSName":"studio.tail1.ts.net."}}';;
  "serve status --json") echo '{}';;
esac
"#;
    let tool = root.join("tailscale");
    fs::write(&tool, script).unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o700)).unwrap();

    let fake_home = root.join("fake-home");
    fs::create_dir(&fake_home).unwrap();
    let out = factory
        .command(&["remote", "pair"])
        .env("HOME", &fake_home)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");

    let homes = fs::read_to_string(root.join("homes")).unwrap();
    let seen: Vec<_> = homes.lines().collect();
    assert!(!seen.is_empty());
    let fake = fake_home.to_str().unwrap();
    for home in &seen {
        assert_ne!(*home, fake, "tailscale got overridden HOME: {seen:?}");
        assert!(Path::new(home).is_absolute(), "not absolute: {home}");
    }
}

#[test]
fn a_queue_action_without_a_job_never_logs_an_unvalidated_id() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    let pause = json!({"action":"pause","id":"../secret-note"});
    assert_eq!(factory.post("/api/queue", &token, pause).0, 200);
    let log = fs::read_to_string(factory.root().join(".spool/remote.log")).unwrap();
    assert!(
        log.contains("\"action\":\"pause\"") && !log.contains("secret-note"),
        "{log}"
    );
}

#[test]
fn linking_an_unconnected_chat_service_names_the_add_command() {
    let factory = Factory::new(&[]);
    let out = factory
        .command(&["remote", "chat", "link", "telegram"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        said.contains("Telegram is not connected yet.")
            && said.contains("spool remote chat add telegram"),
        "{said}"
    );
}

#[test]
fn a_phone_does_not_resume_the_loop_after_the_pool_changed() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    let paused = factory.root().join(".spool/improve/main/paused");
    let hold = |on: bool| factory.post("/api/improve", &token, json!({"paused":on}));
    assert_eq!(hold(true).0, 200);
    assert!(paused.exists());

    let path = factory.root().join("pool.json");
    let reviewed = fs::read_to_string(&path).unwrap();
    fs::write(&path, reviewed.replace("\"limit\":30", "\"limit\":31")).unwrap();
    let (status, said) = hold(false);
    assert_eq!(status, 409, "{said}");
    assert_eq!(
        said["error"],
        "The pool changed. Review it in Spool on your computer"
    );
    assert!(paused.exists());
    assert_eq!(hold(true).0, 200);

    fs::write(&path, reviewed).unwrap();
    assert_eq!(hold(false).0, 200);
    assert!(!paused.exists());
}

#[test]
fn a_json_post_with_uppercase_or_spaced_content_type_is_accepted() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    let host = format!("127.0.0.1:{}", factory.port);
    let body = json!({"action":"pause","id":null}).to_string();
    for kind in ["Application/JSON", "application/json ; charset=utf-8"] {
        let request = format!(
            "POST /api/queue HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\n\
             Authorization: Bearer {token}\r\nContent-Type: {kind}\r\n\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let (status, said) = factory.raw(&request);
        assert_eq!(status, 200, "{kind}: {said}");
    }
}

/// A Mac can have Tailscale outside the search path, so only Linux is sure to have none.
#[cfg(target_os = "linux")]
#[test]
fn whoever_has_no_tailscale_hears_where_it_is_and_what_else_works() {
    let factory = Factory::new(&[]);
    for args in [&["remote", "connect"][..], &["remote", "pair"]] {
        let out = factory.command(args).output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(!out.status.success());
        assert!(said.contains("https://tailscale.com/download"), "{said}");
        assert_eq!(said.contains("--url"), args[1] == "pair", "{said}");
    }
    // One that is there and does not answer has to be started.
    let tool = factory.root().join("tailscale");
    fs::write(&tool, "#!/bin/sh\nexit 1\n").unwrap();
    fs::set_permissions(&tool, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let out = factory.command(&["remote", "connect"]).output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(said.contains("Start Tailscale and sign in first"), "{said}");
    assert_eq!(
        factory.json(&["remote", "devices"])["more"],
        "spool remote pair"
    );
}
