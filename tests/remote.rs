//! Phones reach a factory only through a pairing code, a known address and a
//! fixed list of actions. Everything here stays on this computer.
#[path = "support/fenced.rs"]
mod fenced;

#[path = "../src/remote/http.rs"]
mod http;

// The included HTTP parser's own tests use the binary's odd-input helper.
mod odd {
    pub fn each(inputs: Vec<Vec<u8>>, mut check: impl FnMut(&[u8]) -> bool) {
        for input in inputs {
            check(&input);
        }
    }
}

use fenced::{fenced, skipped};
use serde_json::{Value, json};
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
    edits = {"answer.json": json.dumps(dict(answer="Two jobs are ready.", action="queue"))}
else:
    (root / "started").touch()
    deadline = time.monotonic() + 20
    while (root / "hold").exists() and time.monotonic() < deadline:
        time.sleep(0.02)
    edits = {"code": "fixed\n"}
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

    fn serve(&mut self, flags: &[&str]) {
        let mut child = self
            .command(&["remote", "serve", "--port", "0", "--attached"])
            .env("PATH", std::env::var_os("PATH").unwrap())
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
    let (status, said) = act("work", None);
    assert_eq!(status, 409, "{said}");
    assert_eq!(
        said["error"],
        "Unknown action. Choose pause, resume, checkpoint, cancel or retry"
    );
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

/// It writes down which phones it was to wake, and says of all what a file says.
const PUSH: &str = r#"
import json, sys
from pathlib import Path
asked = json.load(sys.stdin)
root = Path(asked["folder"]).parent.parent
assert Path(asked["openssl"]).is_file()
if asked["to"]:
    with (root / "pushed").open("a") as log:
        print(json.dumps(asked["to"]), file=log)
says = root / "says"
said = says.read_text() if says.exists() else "sent"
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
    let told = || factory.get("/api/tell", &token).1;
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
    fs::write(factory.root().join("says"), "gone").unwrap();
    later(3);
    factory.until("push", || pushed() == 4);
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
fn removing_an_unknown_phone_names_the_command_that_lists_them() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    let out = factory
        .command(&["remote", "revoke", "Test phone"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        said.contains("no phone has that ID") && said.contains("spool remote devices"),
        "{said}"
    );
    assert_eq!(factory.get("/api/state", &token).0, 200);
}

#[test]
fn one_command_removes_every_phone_it_names_and_no_other() {
    let factory = Factory::new(&[]);
    factory.join();
    let path = factory.root().join(".spool/remote.json");
    let mut book: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let device = book["devices"][0].clone();
    let devices = (0..11).map(|n| {
        let mut device = device.clone();
        device["id"] = json!(format!("phone-{n}"));
        device
    });
    book["devices"] = devices.collect();
    fs::write(&path, book.to_string()).unwrap();
    let left = || {
        let devices = factory.json(&["remote", "devices"])["devices"].clone();
        devices.as_array().unwrap().clone()
    };

    // One wrong ID removes nobody, and the reply names it.
    let out = factory
        .command(&["remote", "revoke", "phone-0", "phone-99"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        said.contains("no phone has that ID") && said.contains("phone-99"),
        "{said}"
    );
    assert_eq!(left().len(), 11);

    let ids: Vec<_> = (0..10).map(|n| format!("phone-{n}")).collect();
    let mut args = vec!["remote", "revoke"];
    args.extend(ids.iter().map(String::as_str));
    factory.json(&args);
    let left = left();
    let removed = 11 - left.len();
    assert_eq!(removed, 10, "one command removed {removed} phones");
    assert_eq!(left[0]["id"], "phone-10");
}

#[test]
fn pairing_with_every_place_taken_names_the_commands_that_make_room() {
    let factory = Factory::new(&[]);
    factory.join();
    let path = factory.root().join(".spool/remote.json");
    let mut book: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let device = book["devices"][0].clone();
    let devices = (0..16).map(|n| {
        let mut device = device.clone();
        device["id"] = json!(format!("phone-{n}"));
        device
    });
    book["devices"] = devices.collect();
    fs::write(&path, book.to_string()).unwrap();

    let out = factory
        .command(&["remote", "pair", "--url", "https://phone.example.test"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("all 16 places are taken"), "{said}");
    assert!(
        said.contains("spool remote devices") && said.contains("spool remote revoke ID"),
        "{said}"
    );
    // Doing what it says makes room.
    factory.json(&["remote", "revoke", "phone-0"]);
    factory.join();
}

#[test]
fn a_future_phone_activity_time_is_repaired() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    let path = factory.root().join(".spool/remote.json");
    let mut book: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    book["devices"][0]["seen_at"] = json!(u64::MAX);
    fs::write(&path, book.to_string()).unwrap();

    assert_eq!(factory.get("/api/state", &token).0, 200);
    let book: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_ne!(book["devices"][0]["seen_at"], json!(u64::MAX));
}

#[test]
fn a_code_works_once_and_dies_after_five_guesses() {
    let factory = Factory::new(&[]);
    let (status, said) = factory.post("/api/pair", "", json!({"code":"ABCD-EFGH","name":"Phone"}));
    assert_eq!(status, 403);
    assert!(
        said["error"]
            .as_str()
            .unwrap()
            .contains("spool remote pair"),
        "{said}"
    );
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
    assert_eq!(join(&code.replace('-', "\u{a0}\n")), 200);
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
fn a_code_does_not_stay_open_after_the_clock_was_set_back() {
    let factory = Factory::new(&[]);
    let code = factory.pair_code();
    // It was made while the clock ran a day ahead.
    let path = factory.root().join(".spool/remote.json");
    let mut book: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    book["pairing"]["expires_at"] = json!(Chat::now() + 86_400);
    fs::write(&path, book.to_string()).unwrap();

    assert_eq!(
        factory.json(&["remote", "devices"])["pairing_expires_at"],
        Value::Null
    );
    let body = json!({"code":code,"name":"Phone"});
    let (status, said) = factory.post("/api/pair", "", body);
    assert_eq!(status, 403, "{said}");
    // A new code works.
    factory.join();
}

#[test]
fn a_code_is_accepted_with_any_dash_a_phone_puts_in_it() {
    let factory = Factory::new(&[]);
    // A non-breaking hyphen, an en dash and an em dash.
    for dash in ["\u{2011}", "\u{2013}", "\u{2014}"] {
        let code = factory.pair_code().replace('-', dash);
        let body = json!({"code":code,"name":"Phone"});
        let (status, said) = factory.post("/api/pair", "", body);
        assert_eq!(status, 200, "{dash:?}: {said}");
    }
}

#[test]
fn a_guess_without_an_open_code_does_not_write_the_record_again() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    let path = factory.root().join(".spool/remote.json");
    // Any write of the record loses these empty lines.
    let marked = fs::read_to_string(&path).unwrap() + "\n\n\n";
    let mut writes = 0;
    for _ in 0..8 {
        fs::write(&path, &marked).unwrap();
        let guess = json!({"code":"2222-2222","name":"Phone"});
        assert_eq!(factory.post("/api/pair", "", guess).0, 403);
        writes += usize::from(fs::read_to_string(&path).unwrap() != marked);
    }
    assert_eq!(writes, 0, "wrote an unchanged record {writes} times");
    // What does change is still kept.
    let second = factory.join();
    for token in [token, second] {
        assert_eq!(factory.get("/api/state", &token).0, 200);
    }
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
    assert_eq!(state(&named("")), 403);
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
fn a_proxy_that_rewrites_the_host_reaches_nothing_and_uses_up_no_code() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    let code = factory.pair_code();
    let host = format!("127.0.0.1:{}", factory.port);
    for proxy in [
        "Via: 1.1 proxy.example",
        "X-Real-IP: 203.0.113.9",
        "X-Forwarded-Port: 443",
        "X-Forwarded-Server: proxy.example",
        "CF-Connecting-IP: 203.0.113.9",
        "True-Client-IP: 203.0.113.9",
    ] {
        let headers = format!("Host: {host}\r\nOrigin: http://{host}\r\n{proxy}\r\n");
        let (status, said) = factory.send("/api/state", &token, None, &headers);
        assert_eq!(status, 403, "{proxy}: {said}");
        for _ in 0..5 {
            let guess = json!({"code":"2222-2222","name":"Phone"});
            let (status, _) = factory.send("/api/pair", "", Some(guess), &headers);
            assert_eq!(status, 403, "{proxy}");
        }
    }
    // The guesses never reached the open code.
    let body = json!({"code":code,"name":"Phone"});
    assert_eq!(factory.post("/api/pair", "", body).0, 200);
}

#[test]
fn a_query_cannot_hide_a_forwarded_header() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    let pause = json!({"action":"pause","id":null});
    let path = "/api/queue?x=1\nX-Forwarded-For:203.0.113.9";
    assert_eq!(factory.post(path, &token, pause).0, 400);
    assert_eq!(
        factory.get("/api/state", &token).1["queue"]["paused"],
        false
    );
}

#[test]
fn a_header_with_control_characters_is_refused_and_pairs_nobody() {
    let factory = Factory::new(&[]);
    let code = factory.pair_code();
    let pair = |who: &str| {
        let headers = format!(
            "Host: phone.example.test\r\nOrigin: https://phone.example.test\r\n\
             Tailscale-User-Login: {who}\r\n"
        );
        let body = json!({"code":code,"name":"Phone"});
        factory.send("/api/pair", "", Some(body), &headers).0
    };
    for who in ["me\u{1b}[2J", "me\nX-Forwarded-For: 203.0.113.9"] {
        assert_eq!(pair(who), 400, "{who:?}");
    }
    assert_eq!(factory.json(&["remote", "devices"])["devices"], json!([]));
    // The code was not used up.
    assert_eq!(pair("me@example.com"), 200);
}

#[test]
fn a_phone_address_with_a_root_dot_can_pair() {
    let factory = Factory::new(&[]);
    for url in [
        "https://mac.tail1.ts.net.",
        "https://mac.tail1.ts.net.:8443",
    ] {
        let pair = factory.json(&["remote", "pair", "--url", url]);
        assert_eq!(pair["address"], url);
    }
}

#[test]
fn a_phone_address_with_an_invalid_hostname_is_refused() {
    let factory = Factory::new(&[]);
    for host in [
        ".ts.net".to_owned(),
        "mac..ts.net".to_owned(),
        "mac.ts.net..".to_owned(),
        "-mac.ts.net".to_owned(),
        "mac-.ts.net".to_owned(),
        format!("{}.ts.net", "a".repeat(64)),
    ] {
        let url = format!("https://{host}");
        let out = factory
            .command(&["remote", "pair", "--url", &url])
            .output()
            .unwrap();
        assert!(!out.status.success(), "{url}");
    }
    assert_eq!(
        factory.json(&["remote", "devices"])["pairing_expires_at"],
        Value::Null
    );
}

#[test]
fn a_phone_address_with_an_invalid_port_is_refused() {
    let factory = Factory::new(&[]);
    for url in [
        "https://phone.example.test:abc",
        "https://phone.example.test:0",
        "https://phone.example.test:65536",
        "https://phone.example.test:80:90",
        "https://phone.example.test:8443:443",
    ] {
        let out = factory
            .command(&["remote", "pair", "--url", url])
            .output()
            .unwrap();
        assert!(!out.status.success(), "{url}");
    }
    assert_eq!(
        factory.json(&["remote", "devices"])["pairing_expires_at"],
        Value::Null
    );
    let pair = factory.json(&["remote", "pair", "--url", "https://phone.example.test:8443"]);
    assert_eq!(pair["address"], "https://phone.example.test:8443");
}

#[test]
#[cfg(unix)]
fn a_private_address_on_another_port_is_found_where_tailscale_serves_it() {
    use std::os::unix::fs::PermissionsExt;
    let factory = Factory::new(&[]);
    let script = r#"#!/bin/sh
echo '{"Web":{"studio.tail1.ts.net:8443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:8470"}}}}}'
"#;
    let tool = factory.root().join("tailscale");
    fs::write(&tool, script).unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o700)).unwrap();
    for (url, reachable) in [
        ("https://studio.tail1.ts.net:8443", true),
        ("https://studio.tail1.ts.net.:8443", true),
        ("https://studio.tail1.ts.net", false),
    ] {
        let pair = factory.json(&["remote", "pair", "--url", url]);
        assert_eq!(pair["reachable"], reachable, "{url}");
        assert_eq!(pair["connect"].is_null(), reachable, "{url}");
    }
}

#[test]
#[cfg(unix)]
fn pairing_lists_none_of_the_other_devices_on_the_network() {
    use std::os::unix::fs::PermissionsExt;
    let factory = Factory::new(&[]);
    // Like Tailscale, it lists every other device unless told not to.
    let script = r#"#!/bin/sh
cd "$(dirname "$0")"
case "$*" in
  "serve status --json") echo '{}'; exit;;
  *--peers=false*) ;;
  *) for n in 1 2 3 4 5; do echo "$n" >> listed; done;;
esac
echo '{"Self":{"DNSName":"studio.tail1.ts.net."}}'
"#;
    let tool = factory.root().join("tailscale");
    fs::write(&tool, script).unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o700)).unwrap();
    for _ in 0..3 {
        let pair = factory.json(&["remote", "pair"]);
        assert_eq!(pair["address"], "https://studio.tail1.ts.net");
    }
    let listed = fs::read_to_string(factory.root().join("listed")).unwrap_or_default();
    let listed = listed.lines().count();
    assert_eq!(listed, 0, "3 pairings listed {listed} other devices");
}

#[test]
fn a_port_that_a_browser_would_write_differently_is_refused() {
    let factory = Factory::new(&[]);
    for port in ["08443", "0443"] {
        let url = format!("https://phone.example.test:{port}");
        let out = factory
            .command(&["remote", "pair", "--url", &url])
            .output()
            .unwrap();
        assert!(!out.status.success(), "{url}");
    }
    assert_eq!(
        factory.json(&["remote", "devices"])["pairing_expires_at"],
        Value::Null
    );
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
fn a_header_at_the_limit_can_end_in_separate_reads() {
    let factory = Factory::new(&[]);
    let mut stream = TcpStream::connect(("127.0.0.1", factory.port)).unwrap();
    let head = format!(
        "GET /api/state HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-Pad: ",
        factory.port
    );
    let head = format!("{head}{}", "a".repeat(16 * 1024 - head.len()));
    stream.write_all(head.as_bytes()).unwrap();
    stream.write_all(b"\r").unwrap();
    thread::sleep(Duration::from_millis(100));
    let _ = stream.write_all(b"\n\r\n");
    let mut reply = String::new();
    let _ = stream.read_to_string(&mut reply);
    assert!(reply.starts_with("HTTP/1.1 401 "), "{reply}");
}

#[test]
fn a_fragmented_header_checks_each_position_once() {
    let mut raw = Vec::new();
    let mut checked = 0;
    let mut positions = 0;
    for byte in vec![b'a'; 1020].into_iter().chain(*b"\r\n\r\n") {
        raw.push(byte);
        let before = checked;
        let found = http::head_end(&raw, &mut checked);
        positions += checked - before;
        assert_eq!(found, (raw.len() == 1024).then_some(1020));
    }
    assert_eq!(positions, 1021);
}

#[test]
fn empty_request_bodies_keep_no_header_bytes() {
    let mut kept = 0;
    for _ in 0..32 {
        let mut raw = vec![b'a'; 16 * 1024];
        raw.extend_from_slice(b"\r\n\r\n");
        let start = raw.len();
        let body = http::body(raw, start);
        assert!(body.is_empty());
        kept += body.capacity();
    }
    assert_eq!(kept, 0, "empty bodies kept {kept} bytes");
}

#[test]
fn a_request_body_keeps_the_received_buffer() {
    let mut raw = b"headers\r\n\r\n".to_vec();
    let start = raw.len();
    raw.extend_from_slice(&vec![b'x'; 16 * 1024]);
    let allocation = raw.as_ptr();
    let body = http::body(raw, start);
    assert_eq!(body.as_ptr(), allocation);
    assert_eq!(body, vec![b'x'; 16 * 1024]);
}

#[test]
fn static_replies_do_not_copy_the_asset() {
    let icon: &'static [u8] = include_bytes!("../brand/spool-mark.svg");
    let mut copied = 0;
    for _ in 0..32 {
        let reply = http::Reply {
            status: 200,
            kind: "image/svg+xml",
            body: icon.into(),
        };
        if !std::ptr::eq(reply.body.as_ptr(), icon.as_ptr()) {
            copied += icon.len();
        }
    }
    assert_eq!(copied, 0, "static replies copied {copied} bytes");
}

#[test]
fn a_page_file_is_hashed_once_however_often_it_is_asked_for() {
    let icon: &'static [u8] = include_bytes!("../brand/spool-mark.svg");
    // All are kept until the count, so each one that was made has its own place.
    let tags: Vec<_> = (0..32).map(|_| http::tag(icon)).collect();
    let mut made: Vec<_> = tags.iter().map(|tag| tag.as_ptr()).collect();
    made.sort();
    made.dedup();
    assert_eq!(made.len(), 1, "32 requests made {} tags", made.len());
    // Another file still has another tag.
    assert_ne!(http::tag(b"another file"), tags[0]);
}

#[test]
fn a_page_file_that_a_phone_has_already_is_not_sent_again() {
    let factory = Factory::new(&[]);
    let fetch = |path: &str, extra: &str| {
        let port = factory.port;
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let request = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{extra}\r\n");
        stream.write_all(request.as_bytes()).unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        let (head, body) = reply.split_once("\r\n\r\n").unwrap();
        (head.to_owned(), body.to_owned())
    };
    let mut again = 0;
    for path in ["/", "/app.js", "/app.css", "/brands/claude.svg"] {
        let (head, body) = fetch(path, "");
        let tag = head.lines().find_map(|line| line.strip_prefix("etag: "));
        let tag = tag.unwrap_or("\"none\"");
        again += fetch(path, &format!("If-None-Match: {tag}\r\n")).1.len();
        let (head, cached) = fetch(path, "If-None-Match: *\r\n");
        assert!(head.starts_with("HTTP/1.1 304 "), "{head}");
        assert!(cached.is_empty(), "{path}");
        // A copy from an older Spool is replaced.
        let (head, new) = fetch(path, "If-None-Match: \"old\"\r\n");
        assert!(head.starts_with("HTTP/1.1 200 "), "{head}");
        assert_eq!(new, body);
    }
    assert_eq!(again, 0, "sent {again} bytes that the phone had");
    // What the factory says is never kept.
    let (head, _) = fetch("/api/state", "");
    assert!(head.contains("cache-control: no-store"), "{head}");
}

#[test]
fn a_picture_is_asked_for_once_a_day_however_often_the_page_opens() {
    let factory = Factory::new(&[]);
    // For how many seconds a browser uses its copy without asking.
    let kept = |path: &str| -> u64 {
        let port = factory.port;
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let request = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n");
        stream.write_all(request.as_bytes()).unwrap();
        let mut reply = Vec::new();
        stream.read_to_end(&mut reply).unwrap();
        let reply = String::from_utf8_lossy(&reply);
        let head = reply.split("\r\n\r\n").next().unwrap();
        let age = head.split("max-age=").nth(1);
        age.map_or(0, |age| age.lines().next().unwrap().parse().unwrap())
    };
    let pictures = [
        "/spool.svg",
        "/icon.png",
        "/brands/claude.svg",
        "/brands/codex.svg",
    ];
    let mut asked = 0;
    for path in pictures {
        let mut until = 0;
        // The page opens once an hour.
        for at in (0..20).map(|hour| hour * 3600) {
            if at >= until {
                asked += 1;
                until = at + kept(path);
            }
        }
    }
    assert_eq!(asked, pictures.len(), "20 opens asked {asked} times");
    // What the page does and what a factory says is never used unasked.
    for path in ["/", "/app.js", "/worker.js", "/app.css", "/api/state"] {
        assert_eq!(kept(path), 0, "{path}");
    }
}

#[test]
fn a_request_that_is_too_long_still_gets_its_refusal() {
    let factory = Factory::new(&[]);
    let body = "a".repeat(1 << 20);
    let (status, said) = factory.raw(&format!(
        "POST /api/note HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        factory.port,
        body.len()
    ));
    assert_eq!(status, 413, "{said}");
    assert!(said.contains("Request refused"), "{said}");
}

#[test]
fn a_phone_hears_that_every_connection_is_taken() {
    let factory = Factory::new(&[]);
    let connect = || TcpStream::connect(("127.0.0.1", factory.port)).unwrap();
    let _silent: Vec<_> = (0..32).map(|_| connect()).collect();
    let mut stream = connect();
    stream.write_all(b"GET /api/state HTTP/1.1\r\n").unwrap();
    // The refusal is out before the rest of the request arrives.
    thread::sleep(Duration::from_millis(300));
    let rest = format!("Host: 127.0.0.1:{}\r\n\r\n", factory.port);
    stream.write_all(rest.as_bytes()).unwrap();
    let mut reply = String::new();
    stream.read_to_string(&mut reply).unwrap();
    assert!(reply.starts_with("HTTP/1.1 503 "), "{reply}");
    assert!(reply.contains("Too many connections"), "{reply}");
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
    assert!(words.starts_with("Cost: $2.00 paid with keys."), "{words}");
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
    let record = |there: &str| {
        let delivery = json!({"stage":"checking","at":1,"commit":out,"number":7,"merged":1,"released":out,
            "url":"https://github.com/acme/app/pull/7","why":private,"last":[out,5],"there":there});
        let all = json!({"serial":2,"granted":4,"areas":{},"log":[],"delivery":delivery});
        fs::write(home.join("progress.json"), all.to_string()).unwrap();
    };
    record(main);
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

    let hold = |token: &str, on: bool| factory.post("/api/improve", token, json!({"paused":on}));
    assert_eq!(hold("", true).0, 401);
    assert_eq!(hold(&token, true), (200, json!({"paused":true})));
    assert!(home.join("paused").exists());
    assert_eq!(improve()["paused"], true);
    assert_eq!(hold(&token, false).0, 200);
    assert_eq!(improve()["paused"], false);
    let log = fs::read_to_string(factory.root().join(".spool/remote.log")).unwrap();
    assert!(log.contains("\"improve-pause\"") && log.contains("\"improve-continue\""));

    // A loop that keeps its changes to itself has no news for a phone.
    record("");
    factory.until("silence", || improve().is_null());
}

#[test]
fn a_reply_with_a_choice_and_words_is_refused_without_settling_the_question() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    let ask = ["ask", "Continue?", "--choice", "yes", "--choice", "no"];
    assert!(factory.json(&ask)["answer"].is_null());
    let entry = factory.get("/api/state", &token).1["inbox"]["entries"][0].clone();
    let answer = entry["answers"][0]["id"].clone();
    let both = json!({"id":entry["id"],"answer":answer.clone(),"text":"Only the slow ones."});
    let (status, said) = factory.post("/api/inbox", &token, both);
    assert_eq!(status, 409, "{said}");
    assert_eq!(
        factory.get("/api/state", &token).1["inbox"]["entries"][0]["id"],
        entry["id"]
    );
    let one = json!({"id":entry["id"],"answer":answer});
    assert_eq!(factory.post("/api/inbox", &token, one).0, 200);
    assert_eq!(factory.json(&ask)["answer"], "yes");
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
}

#[test]
fn looking_at_the_leader_while_it_answers_starts_no_process() {
    let factory = Factory::new(&["--leader", "solo", "--live"]);
    let token = factory.join();
    let ask = |text: &str| factory.post("/api/leader", &token, json!({"message":text}));
    assert_eq!(ask("What is next?").0, 200);
    let goals = factory.root().join("goals");
    fs::remove_file(&goals).unwrap();
    let think = factory.root().join("think");
    fs::write(&think, "").unwrap();
    let path = factory.root().join("pool.json");
    let reviewed = fs::read_to_string(&path).unwrap();
    thread::scope(|scope| {
        let asked = scope.spawn(|| ask("And after that?"));
        factory.until("question", || goals.exists());
        // The server starts no process for a changed pool, so each look that
        // needs one is refused.
        fs::write(&path, reviewed.replace("\"limit\":30", "\"limit\":31")).unwrap();
        let looks: Vec<_> = (0..20)
            .map(|_| factory.get("/api/leader", &token))
            .collect();
        let (status, busy) = ask("And now?");
        fs::write(&path, &reviewed).unwrap();
        fs::remove_file(&think).unwrap();
        assert_eq!(asked.join().unwrap().0, 200);

        let starts = looks.iter().filter(|(status, _)| *status != 200).count();
        assert_eq!(starts, 0, "20 looks needed {starts} processes");
        for (_, leader) in &looks {
            assert_eq!(leader["asking"]["message"], "And after that?");
            assert_eq!(leader["turns"][0]["message"], "What is next?");
        }
        assert_eq!(status, 409, "{busy}");
        assert_eq!(busy["error"], "The leader is still answering");
    });
    // Once it has answered, the next look reads the new turn.
    let (_, leader) = factory.get("/api/leader", &token);
    assert_eq!(leader["asking"], Value::Null);
    assert_eq!(leader["turns"][0]["message"], "And after that?");
    assert_eq!(leader["turns"][1]["message"], "What is next?");

    // Later looks use that reading, even when a changed pool starts nothing.
    fs::write(&path, reviewed.replace("\"limit\":30", "\"limit\":31")).unwrap();
    let looks: Vec<_> = (0..20)
        .map(|_| factory.get("/api/leader", &token))
        .collect();
    let starts = looks.iter().filter(|(status, _)| *status != 200).count();
    assert_eq!(starts, 0, "20 looks needed {starts} processes");
    fs::write(&path, reviewed).unwrap();
}

#[test]
fn a_phone_sees_a_turn_recorded_on_the_computer() {
    let factory = Factory::new(&["--leader", "solo", "--live"]);
    let token = factory.join();
    let look = || factory.get("/api/leader", &token).1;
    assert_eq!(look()["turns"], json!([]));

    let mut lead = factory
        .command(&["lead", "--id", "lead-local", "--resource", "solo", "--live"])
        .env("PATH", std::env::var_os("PATH").unwrap())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let input = json!({"version":1,"message":"What is ready?","history":[]});
    write!(lead.stdin.take().unwrap(), "{input}").unwrap();
    assert!(lead.wait().unwrap().success());
    factory.until("turn from the computer", || {
        look()["turns"][0]["message"] == "What is ready?"
    });
}

#[test]
fn a_phone_hears_how_to_enable_remote_shifts() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    let (status, said) = factory.post("/api/start", &token, json!({"hours":0}));
    assert_eq!(status, 409, "{said}");
    assert_eq!(
        said["error"],
        "Starting work from away is turned off on your computer. Restart spool remote serve with --start there"
    );
}

#[test]
fn a_phone_hears_how_to_enable_messages_to_the_leader() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    let ask = factory.post("/api/leader", &token, json!({"message":"hi"}));
    for (status, said) in [factory.get("/api/leader", &token), ask] {
        assert_eq!(status, 409, "{said}");
        assert_eq!(
            said["error"],
            "Messaging the leader from away is turned off on your computer. Restart spool remote serve with --leader WORKER there"
        );
    }
}

#[test]
fn a_shift_that_is_too_long_is_refused_with_the_longest_one_allowed() {
    let factory = Factory::new(&["--start", "--max-hours", "2"]);
    let token = factory.join();
    let (status, said) = factory.post("/api/start", &token, json!({"hours":3}));
    assert_eq!(status, 409, "{said}");
    assert_eq!(said["error"], "That shift is too long. Choose at most 2h");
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
    assert!(!factory.root().join("goals").exists());
    // Watching and stopping go on.
    assert_eq!(factory.get("/api/state", &token).0, 200);
    let pause = json!({"action":"pause","id":null});
    assert_eq!(factory.post("/api/queue", &token, pause).0, 200);
    let resume = || factory.post("/api/queue", &token, json!({"action":"resume"}));
    assert_eq!(resume().0, 409);
    assert_eq!(factory.get("/api/state", &token).1["queue"]["paused"], true);
    fs::write(&path, reviewed).unwrap();
    assert_eq!(resume().0, 200);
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
fn a_stranger_who_pairs_hears_no_path_when_the_record_breaks() {
    let factory = Factory::new(&[]);
    let state = factory.root().join(".spool");
    let record = state.join("remote.json");
    for folder in [false, true] {
        // The request finds a good record first, and then waits for its turn.
        let lock = fs::File::create(state.join("remote.lock")).unwrap();
        lock.lock().unwrap();
        let (status, said) = thread::scope(|scope| {
            let guess = json!({"code":"2222-2222","name":"Phone"});
            let asked = scope.spawn(|| factory.post("/api/pair", "", guess));
            thread::sleep(Duration::from_millis(500));
            if folder {
                fs::create_dir(&record).unwrap();
            } else {
                fs::write(&record, "{").unwrap();
            }
            drop(lock);
            asked.join().unwrap()
        });
        if folder {
            fs::remove_dir(&record).unwrap();
        } else {
            fs::remove_file(&record).unwrap();
        }
        assert!(matches!(status, 403 | 503), "{status}: {said}");
        let said = said["error"].as_str().unwrap();
        assert!(!said.contains(['/', '\\']), "{said}");
    }
}

#[test]
fn a_shift_from_a_phone_uses_only_a_pool_that_the_app_allowed() {
    let factory = Factory::new(&["--start", "--allowed-pool", "nobody-allowed-it.json"]);
    let token = factory.join();
    let (status, said) = factory.post("/api/start", &token, json!({"hours":0}));
    assert_eq!(status, 409, "{said}");
    let why = said["error"].as_str().unwrap();
    assert!(why.contains("Allow the new version in the app"), "{said}");
    let log = fs::read_to_string(factory.root().join(".spool/remote.log")).unwrap();
    assert!(!log.contains("\"action\":\"start\""), "{log}");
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

#[cfg(target_os = "linux")]
#[test]
fn disconnecting_needs_a_readable_status_after_the_change() {
    use std::os::unix::fs::PermissionsExt;
    let factory = Factory::new(&[]);
    let script = r#"#!/bin/sh
cd "$(dirname "$0")"
case "$*" in
  "status --json --peers=false") echo '{"Self":{"DNSName":"studio.tail1.ts.net."}}';;
  "serve status --json")
    if [ -e changed ]; then
      echo '{'
    else
      echo '{"Web":{"studio.tail1.ts.net:443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:8470"}}}}}'
    fi;;
  *off) touch changed;;
esac
"#;
    let tool = factory.root().join("tailscale");
    fs::write(&tool, script).unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o700)).unwrap();
    let out = factory
        .command(&["remote", "connect", "--off"])
        .output()
        .unwrap();
    assert!(factory.root().join("changed").exists());
    assert!(!out.status.success());
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        said.contains("Could not check whether Tailscale kept the change"),
        "{said}"
    );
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
  "status --json --peers=false") echo '{"BackendState":"Running","Self":{"DNSName":"Studio.tail1.ts.net."}}';;
  "serve status --json") echo status >> statuses; cat serve.json;;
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
    refuse(
        &web("http://127.0.0.1:3000", false),
        "run tailscale serve --https=443 --set-path=/ off, then connect again",
    );
    refuse(&web("http://127.0.0.1:8470", true), "Funnel");
    // The same holds for what somebody runs in a terminal, without --bg.
    let session = |config: &str| format!("{{\"Foreground\":{{\"n1\":{config}}}}}");
    refuse(
        &session(&web("http://127.0.0.1:3000", false)),
        "already serves something else",
    );
    refuse(&session(&web("http://127.0.0.1:8470", true)), "Funnel");
    // Turning it off leaves someone else's page alone and reads the status once.
    set(&web("http://127.0.0.1:3000", false));
    fs::write(root.join("statuses"), "").unwrap();
    let off = factory.json(&["remote", "connect", "--off"]);
    assert_eq!((&off["connected"], asked().as_str()), (&json!(false), ""));
    assert_eq!(
        fs::read_to_string(root.join("statuses"))
            .unwrap()
            .lines()
            .count(),
        1
    );

    set("{}");
    fs::write(root.join("unapproved"), "").unwrap();
    fs::write(root.join("statuses"), "").unwrap();
    let start = Instant::now();
    let waiting = factory.json(&["remote", "connect"]);
    assert!(start.elapsed() < Duration::from_secs(10));
    assert_eq!(waiting["connected"], false);
    let visit = "https://login.tailscale.com/f/serve?node=n1";
    assert_eq!(waiting["approve"], visit);
    let statuses = fs::read_to_string(root.join("statuses")).unwrap();
    assert_eq!(statuses.lines().count(), 1, "still waiting for approval");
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

    // Funnel came on between the first reading and the change.
    fs::write(root.join("next.json"), web("http://127.0.0.1:8470", true)).unwrap();
    let out = factory.command(&["remote", "connect"]).output().unwrap();
    assert!(!out.status.success());
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("Funnel"), "{said}");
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
        let secret = self.0.root().to_str().unwrap();
        writeln!(child.stdin.take().unwrap(), "{secret}").unwrap();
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
    /// Send as the owner and wait for the one reply it causes.
    fn ask(&self, text: &str) -> String {
        let before = self.replies().len();
        self.write("7", Self::now(), text);
        self.0.until(text, || self.replies().len() > before);
        self.replies()[before].1.clone()
    }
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
    let said = chat.ask("pause\n\nSent from my phone");
    assert!(said.contains("Paused"), "{said}");
    assert!(chat.ask("status").contains("is paused"));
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
    assert!(chat.ask("1").contains("leader"));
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
    assert!(chat.ask("2").contains("leader"), "there is no second one");
    assert_eq!(chat.ask("1."), "Done\n\nNothing needs you");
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
    assert_eq!(chat.ask("You decide"), "Done\n\nNothing needs you");
    assert!(chat.ask("mute").contains("Muted"));
    ask("Or never?");
    let before = chat.replies().len();
    thread::sleep(Duration::from_millis(700));
    assert_eq!(chat.replies().len(), before);
    let said = chat.ask("inbox");
    assert!(said.starts_with("Claude Code asks something"), "{said}");
    let all: String = chat.replies().into_iter().map(|(_, text)| text).collect();
    assert!(!all.contains("launch") && !all.contains("never?"), "{all}");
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
    assert!(usage.contains("Last 24 hours\nCost: $2.00 paid"), "{usage}");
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
    assert_eq!(chat.ask("resume"), "Resumed");
    assert!(chat.ask("cancel ../pool").len() < 300);

    // Written while this computer was off: it must not act now.
    let before = chat.replies().len();
    chat.write("7", Chat::now() - 3600, "run");
    factory.until("late reply", || chat.replies().len() > before);
    assert!(chat.replies()[before].1.contains("nothing was done"));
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
        news.1.contains("Work has stopped. 1 verified change"),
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
  "status --json --peers=false") echo '{"BackendState":"Running","Self":{"DNSName":"studio.tail1.ts.net."}}';;
  "serve status --json") echo '{}';;
esac
"#;
    let tool = root.join("tailscale");
    fs::write(&tool, script).unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o700)).unwrap();
    let id = root.join("id");
    fs::write(
        &id,
        "#!/bin/sh\ncd \"$(dirname \"$0\")\"\necho call >> ids\nexec /usr/bin/id \"$@\"\n",
    )
    .unwrap();
    fs::set_permissions(&id, fs::Permissions::from_mode(0o700)).unwrap();

    let fake_home = root.join("fake-home");
    fs::create_dir(&fake_home).unwrap();
    let out = factory
        .command(&["remote", "pair"])
        .env("HOME", &fake_home)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");

    let lookups = fs::read_to_string(root.join("ids")).unwrap();
    assert_eq!(
        lookups.lines().count(),
        1,
        "account home was looked up again"
    );
    let homes = fs::read_to_string(root.join("homes")).unwrap();
    let seen: Vec<_> = homes.lines().collect();
    assert!(!seen.is_empty());
    let fake = fake_home.to_str().unwrap();
    for home in &seen {
        assert_ne!(*home, fake, "tailscale got overridden HOME: {seen:?}");
        assert!(Path::new(home).is_absolute(), "not absolute: {home}");
    }
}

#[cfg(unix)]
#[test]
fn an_account_name_with_shell_syntax_runs_nothing_in_the_home_lookup() {
    use std::os::unix::fs::PermissionsExt;
    let factory = Factory::new(&[]);
    let root = factory.root();
    let script = r#"#!/bin/sh
case "$*" in
  "status --json --peers=false") echo '{"BackendState":"Running","Self":{"DNSName":"studio.tail1.ts.net."}}';;
  "serve status --json") echo '{}';;
esac
"#;
    let tool = root.join("tailscale");
    fs::write(&tool, script).unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o700)).unwrap();
    let id = root.join("id");
    fs::write(
        &id,
        "#!/bin/sh\necho 'root;echo controlled > controlled;#'\n",
    )
    .unwrap();
    fs::set_permissions(&id, fs::Permissions::from_mode(0o700)).unwrap();

    let out = factory.command(&["remote", "pair"]).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(!root.join("controlled").exists());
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
fn an_action_that_was_refused_is_not_recorded_as_done() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    factory.json(&["queue", "add", "m.json", "--id", "job"]);
    let note = |id: &str| {
        let body = json!({"id":id,"text":"Keep the newline."});
        factory.post("/api/note", &token, body).0
    };
    let retry = json!({"action":"retry","id":"missing"});
    assert_eq!(factory.post("/api/queue", &token, retry).0, 409);
    assert_eq!(note("missing"), 409);
    assert_eq!(note("job"), 200);
    let log = fs::read_to_string(factory.root().join(".spool/remote.log")).unwrap();
    let rows = log.lines().map(|row| {
        let row: Value = serde_json::from_str(row).unwrap();
        json!([row["action"], row["job"]])
    });
    let rows: Vec<_> = rows.collect();
    assert_eq!(rows, [json!(["paired", null]), json!(["note", "job"])]);
}

#[test]
fn a_phone_that_removes_itself_is_recorded() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    let id = factory.json(&["remote", "devices"])["devices"][0]["id"].clone();
    let left = factory.post("/api/leave", &token, json!({}));
    assert_eq!(left, (200, json!({"left":true})));
    assert_eq!(factory.get("/api/state", &token).0, 401);
    let log = fs::read_to_string(factory.root().join(".spool/remote.log")).unwrap();
    let row: Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
    assert_eq!(
        (&row["action"], &row["device"]),
        (&json!("leave"), &id),
        "{log}"
    );
}

#[test]
fn a_record_cut_short_does_not_spoil_the_next_one() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    let path = factory.root().join(".spool/remote.log");
    let torn = "{\"at\":1,\"dev";
    let mut log = fs::File::options().append(true).open(&path).unwrap();
    log.write_all(torn.as_bytes()).unwrap();
    drop(log);
    for action in ["pause", "resume"] {
        let body = json!({"action":action,"id":null});
        assert_eq!(factory.post("/api/queue", &token, body).0, 200);
    }
    let log = fs::read_to_string(&path).unwrap();
    let rows: Vec<_> = log.lines().collect();
    assert_eq!(rows.len(), 4, "{log}");
    assert_eq!(rows[1], torn);
    for (row, action) in [(0, "paired"), (2, "pause"), (3, "resume")] {
        let row: Value = serde_json::from_str(rows[row]).unwrap();
        assert_eq!(row["action"], action);
    }
}

#[cfg(unix)]
#[test]
fn a_write_only_log_still_records_a_phone_action() {
    use std::os::unix::fs::PermissionsExt;
    let factory = Factory::new(&[]);
    let token = factory.join();
    let path = factory.root().join(".spool/remote.log");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o200)).unwrap();
    if fs::File::open(&path).is_ok() {
        // A privileged test process can read despite the file mode.
        return;
    }
    let body = json!({"action":"pause","id":null}).to_string();
    let host = format!("127.0.0.1:{}", factory.port);
    let mut stream = TcpStream::connect(("127.0.0.1", factory.port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    write!(stream, "POST /api/queue HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    let mut reply = String::new();
    stream.read_to_string(&mut reply).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(reply.starts_with("HTTP/1.1 200 "), "{reply}");
    let log = fs::read_to_string(&path).unwrap();
    assert!(log.contains("\"action\":\"pause\""), "{log}");
}

#[test]
fn words_in_place_of_an_inbox_id_or_kind_are_never_logged() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    let answer = json!({"id":"my secret words","answer":"retry"});
    assert_eq!(factory.post("/api/inbox", &token, answer).0, 409);
    let always = |kind: &str| {
        let body = json!({"kind":kind,"on":true});
        factory.post("/api/always", &token, body).0
    };
    assert_eq!(always("more secret words"), 409);
    assert_eq!(always("held"), 200);
    let log = fs::read_to_string(factory.root().join(".spool/remote.log")).unwrap();
    assert!(
        log.contains("\"action\":\"always\"") && !log.contains("secret words"),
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
fn a_phone_does_not_retry_a_job_after_the_pool_changed() {
    let factory = Factory::new(&[]);
    let token = factory.join();
    factory.json(&["queue", "add", "m.json", "--id", "job"]);
    hold(&factory, "job");
    let status = || factory.get("/api/state", &token).1["jobs"][0]["status"].clone();
    let held = status();
    let retry = || factory.post("/api/queue", &token, json!({"action":"retry","id":"job"}));

    let path = factory.root().join("pool.json");
    let reviewed = fs::read_to_string(&path).unwrap();
    fs::write(&path, reviewed.replace("\"limit\":30", "\"limit\":31")).unwrap();
    let (code, said) = retry();
    assert_eq!(code, 409, "{said}");
    assert_eq!(
        said["error"],
        "The pool changed. Review it in Spool on your computer"
    );

    fs::write(&path, reviewed).unwrap();
    assert_eq!(status(), held);
    assert_eq!(retry().0, 200);
    assert_ne!(status(), held);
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
