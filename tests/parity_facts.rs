//! The command line, the app, the phone and the phone companion must show the
//! same factory. This names those facts from a made-up factory.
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

const PYTHON: &str = if cfg!(windows) { "python" } else { "python3" };

const WORKER: &str = r#"
import json, sys, time
from pathlib import Path
root = Path(sys.argv[1])
if sys.argv[2] == "meter":
    print(json.dumps({"version":1,"observed_at":int(time.time()),
        "windows":{"week":{"remaining_bps":4200,"reset_at":int(time.time())+86400}}}))
    raise SystemExit(0)
if "--probe" in sys.argv:
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
    raise SystemExit(0)
(root / "started").touch()
deadline = time.monotonic() + 20
while (root / "hold").exists() and time.monotonic() < deadline:
    time.sleep(0.02)
print(json.dumps(dict(brief="done", edits={"code": "fixed\n"})))
"#;

/// Queue, capacity and plan facts in `spool status --json --jobs`.
const STATUS: &[&str] = &[
    "/queue/counts",
    "/queue/units",
    "/queue/paused",
    "/queue/stopping",
    "/queue/consumer_active",
    "/queue/ready_plans",
    "/queue/jobs",
    "/groups/here/slots",
    "/groups/here/places",
    "/groups/here/active",
    "/groups/here/remaining",
    "/groups/here/limit",
    "/groups/plan/slots",
    "/groups/plan/places",
    "/groups/plan/remaining",
    "/workers/solo/state",
    "/workers/solo/slot_limit",
    "/workers/paid/state",
    "/pending_reservations",
    "/windows/week/kind",
    "/windows/week/limit",
    "/windows/week/remaining",
    "/windows/week/observed_remaining_bps",
    "/windows/week/reset_at",
    "/accounts",
];

/// Loop facts live in `spool improve status --json`. Status does not carry them.
const LOOP: &[&str] = &[
    "/paused",
    "/running",
    "/landed",
    "/waiting",
    "/delivery/stage",
];

/// Facts the phone page reads from `/api/state`.
const PHONE: &[&str] = &[
    "/queue/counts",
    "/queue/units",
    "/queue/paused",
    "/queue/stopping",
    "/queue/consumer_active",
    "/jobs",
    "/groups/here/remaining",
    "/groups/here/limit",
    "/groups/plan/remaining",
    "/allowances/week/remaining",
    "/allowances/week/limit",
    "/allowances/week/observed_remaining_bps",
    "/allowances/week/reset_at",
];

/// Facts the phone companion reads from `/api/companion`.
const COMPANION: &[&str] = &["/as_of", "/tip", "/waits", "/running", "/threads"];

struct Factory {
    dir: tempfile::TempDir,
    server: Option<Child>,
    work: Option<Child>,
    port: u16,
}

impl Drop for Factory {
    fn drop(&mut self) {
        if let Some(work) = &mut self.work {
            let _ = work.kill();
            let _ = work.wait();
        }
        if let Some(server) = &mut self.server {
            let _ = server.kill();
            let _ = server.wait();
        }
    }
}

impl Factory {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("worker.py"), WORKER).unwrap();
        fs::write(root.join("code"), "broken\n").unwrap();
        fs::write(root.join("hold"), "").unwrap();
        let worker = root.join("worker.py");
        let pool = json!({
            "version":1, "default":"solo",
            "windows":{"week":{"kind":"observed","limit":100,"max_age_seconds":300}},
            "collectors":{"meter":{"windows":["week"],"command":[PYTHON,"-I","-S", worker, root, "meter"]}},
            "groups":{
                "here":{"billing":"local","slots":2,"limit":30},
                "plan":{"billing":"subscription","slots":1,"limit":20,"windows":["week"]}
            },
            "resources":{
                "solo":{"group":"here","units":1,"context_bytes":8192,"probe":true,
                    "command":[PYTHON,"-I","-S", worker, root, "solo"]},
                "paid":{"group":"plan","units":1,"context_bytes":8192,"probe":true,
                    "command":[PYTHON,"-I","-S", worker, root, "paid"]}
            },
            "actions":{"solo":{"writer":"solo"},"paid":{"writer":"paid"}}
        });
        fs::write(root.join("pool.json"), pool.to_string()).unwrap();
        let check = "import sys;sys.exit(open('code').read().replace('\\r','')!='fixed\\n')";
        fs::write(
            root.join("m.json"),
            json!({
                "version":1,"family":"repair","goal":"Fix the code file.","root":".",
                "files":["code"],"writable":["code"],"verify":[PYTHON,"-c",check],
                "budget":2,"timeout_ms":30000,"allow_resources":["solo"]
            })
            .to_string(),
        )
        .unwrap();
        Self {
            dir,
            server: None,
            work: None,
            port: 0,
        }
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_spool"));
        command.current_dir(self.root()).args(args);
        command
    }

    fn json(&self, args: &[&str]) -> Value {
        let out = self.command(args).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?}: {err}");
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn serve(&mut self) {
        let mut child = self
            .command(&["remote", "serve", "--port", "0", "--attached"])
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

    fn pair(&self) -> String {
        let pair = self.json(&["remote", "pair", "--url", "https://phone.example.test"]);
        let code = pair["code"].as_str().unwrap();
        let (status, joined) = self.post("/api/pair", "", json!({"code":code,"name":"Test phone"}));
        assert_eq!(status, 200, "{joined}");
        joined["token"].as_str().unwrap().into()
    }

    fn raw(&self, request: &str) -> (u16, String) {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        let status = reply[9..12].parse().unwrap();
        (status, reply.split_once("\r\n\r\n").unwrap().1.into())
    }

    fn send(&self, path: &str, token: &str, body: Option<Value>) -> (u16, Value) {
        let body = body.map(|b| b.to_string());
        let host = format!("127.0.0.1:{}", self.port);
        let mut head = format!(
            "{} {path} HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\n",
            if body.is_some() { "POST" } else { "GET" }
        );
        if !token.is_empty() {
            head += &format!("Authorization: Bearer {token}\r\n");
        }
        if let Some(body) = &body {
            head += &format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                body.len()
            );
        }
        let (status, text) = self.raw(&format!("{head}\r\n{}", body.unwrap_or_default()));
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    fn get(&self, path: &str, token: &str) -> (u16, Value) {
        self.send(path, token, None)
    }

    fn post(&self, path: &str, token: &str, body: Value) -> (u16, Value) {
        self.send(path, token, Some(body))
    }

    fn until(&self, what: &str, done: impl Fn() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(30), "no {what}");
            thread::sleep(Duration::from_millis(30));
        }
    }
}

fn missing<'a>(view: &Value, facts: &'a [&str]) -> Vec<&'a str> {
    facts
        .iter()
        .copied()
        .filter(|path| view.pointer(path).is_none())
        .collect()
}

fn without(view: &Value, path: &str) -> Value {
    let mut copy = view.clone();
    let (parent, key) = path.rsplit_once('/').expect(path);
    let node = copy.pointer_mut(parent).expect(path);
    node.as_object_mut().expect(path).remove(key);
    copy
}

fn present(view: &Value, facts: &[&str]) {
    let gone = missing(view, facts);
    assert!(gone.is_empty(), "missing {gone:?} in {view}");
    for path in facts {
        let broken = without(view, path);
        assert_eq!(missing(&broken, facts), vec![*path], "{path}");
    }
}

fn job<'a>(jobs: &'a Value, id: &str) -> &'a Value {
    jobs.as_array()
        .unwrap()
        .iter()
        .find(|job| job["id"] == id)
        .unwrap_or_else(|| panic!("{id} in {jobs}"))
}

#[test]
fn named_facts_are_on_the_made_up_factory_and_fail_when_one_is_missing() {
    let mut factory = Factory::new();
    factory.json(&["queue", "add", "m.json", "--id", "job"]);
    factory.json(&["improve", "pause"]);

    let status = factory.json(&["status", "--json", "--jobs", "--all-in", "--refresh"]);
    present(&status, STATUS);
    assert_eq!(status["queue"]["counts"]["queued"], 1);
    assert_eq!(status["queue"]["units"], 0);
    assert_eq!(status["queue"]["paused"], false);
    assert_eq!(status["queue"]["consumer_active"], false);
    assert_eq!(job(&status["queue"]["jobs"], "job")["status"], "queued");
    assert_eq!(status["groups"]["here"]["slots"], 2);
    assert_eq!(status["groups"]["here"]["places"], 2);
    assert_eq!(status["groups"]["here"]["active"], 0);
    assert_eq!(status["groups"]["plan"]["slots"], 1);
    assert_eq!(status["workers"]["solo"]["slot_limit"], 2);
    assert_eq!(status["windows"]["week"]["kind"], "observed");
    assert_eq!(status["windows"]["week"]["limit"], 100);
    assert_eq!(status["windows"]["week"]["remaining"], 42);
    assert_eq!(status["windows"]["week"]["observed_remaining_bps"], 4200);
    let plan = status["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|account| account["id"] == "plan")
        .unwrap();
    assert_eq!(plan["limits"][0]["id"], "week");
    assert_eq!(plan["limits"][0]["percent_left"], 42.0);

    let looped = factory.json(&["improve", "status", "--json"]);
    present(&looped, LOOP);
    assert_eq!(looped["paused"], true);
    assert_eq!(looped["running"], false);
    assert_eq!(looped["landed"], 0);
    assert_eq!(looped["waiting"], 0);
    assert_eq!(looped["delivery"]["stage"], "idle");

    factory.serve();
    assert_eq!(factory.get("/api/companion", "").0, 401);
    let token = factory.pair();
    let host = format!("Host: 127.0.0.1:{}\r\n", factory.port);
    let (page_status, page) = factory.raw(&format!("GET /companion HTTP/1.1\r\n{host}\r\n"));
    assert_eq!(page_status, 200);
    assert!(page.contains("/companion.js"));
    let (_, script) = factory.raw(&format!("GET /companion.js HTTP/1.1\r\n{host}\r\n"));
    assert!(script.contains("/api/companion"));

    factory.work = Some(
        factory
            .command(&["queue", "work"])
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    factory.until("running", || {
        let status = factory.json(&["status", "--json", "--jobs"]);
        status["queue"]["counts"]["running"] == 1 && status["groups"]["here"]["active"] == 1
    });

    let status = factory.json(&["status", "--json", "--jobs", "--all-in"]);
    present(&status, STATUS);
    assert_eq!(status["queue"]["counts"]["running"], 1);
    assert_eq!(status["queue"]["consumer_active"], true);
    assert_eq!(job(&status["queue"]["jobs"], "job")["status"], "running");
    assert_eq!(status["groups"]["here"]["active"], 1);

    let (state_status, phone) = factory.get("/api/state", &token);
    assert_eq!(state_status, 200, "{phone}");
    present(&phone, PHONE);
    assert_eq!(phone["queue"]["counts"], status["queue"]["counts"]);
    assert_eq!(phone["queue"]["units"], status["queue"]["units"]);
    assert_eq!(phone["queue"]["paused"], status["queue"]["paused"]);
    assert_eq!(
        phone["queue"]["consumer_active"],
        status["queue"]["consumer_active"]
    );
    assert_eq!(job(&phone["jobs"], "job")["status"], "running");
    assert_eq!(
        phone["groups"]["here"]["remaining"],
        status["groups"]["here"]["remaining"]
    );
    assert_eq!(
        phone["allowances"]["week"]["remaining"],
        status["windows"]["week"]["remaining"]
    );
    assert_eq!(
        phone["allowances"]["week"]["observed_remaining_bps"],
        status["windows"]["week"]["observed_remaining_bps"]
    );

    let (companion_status, companion) = factory.get("/api/companion", &token);
    assert_eq!(companion_status, 200, "{companion}");
    present(&companion, COMPANION);
    assert_eq!(companion["running"], status["queue"]["counts"]["running"]);
    assert_eq!(companion["running"], 1);
    let thread = job(&companion["threads"], "job");
    assert_eq!(thread["passed"], Value::Null);
    assert_eq!(thread["id"], "job");
    let writer = job(&phone["jobs"], "job")["writer"].as_str().unwrap_or("");
    assert_eq!(thread["agent"], writer);
    assert_eq!(thread["name"], "job");
    assert_eq!(companion["tip"], "Spool: 1 job at work");
    let waits = status["inbox"]["entries"]
        .as_array()
        .is_some_and(|entries| !entries.is_empty());
    assert_eq!(companion["waits"], waits);

    fs::remove_file(factory.root().join("hold")).unwrap();
    factory.until("verified", || {
        factory.json(&["status", "--json", "--jobs"])["queue"]["counts"]["verified"] == 1
    });
    if let Some(work) = &mut factory.work {
        assert!(work.wait().unwrap().success());
        factory.work = None;
    }

    let status = factory.json(&["status", "--json", "--jobs"]);
    assert_eq!(status["queue"]["counts"]["verified"], 1);
    assert_eq!(job(&status["queue"]["jobs"], "job")["status"], "verified");
    factory.until("phone verified", || {
        factory.get("/api/state", &token).1["jobs"]
            .as_array()
            .is_some_and(|jobs| {
                jobs.iter()
                    .any(|job| job["id"] == "job" && job["status"] == "verified")
            })
    });
    let (_, phone) = factory.get("/api/state", &token);
    present(&phone, PHONE);
    assert_eq!(phone["queue"]["counts"], status["queue"]["counts"]);
    assert_eq!(job(&phone["jobs"], "job")["status"], "verified");
    factory.until("companion passed", || {
        factory.get("/api/companion", &token).1["threads"]
            .as_array()
            .is_some_and(|threads| {
                threads
                    .iter()
                    .any(|thread| thread["id"] == "job" && thread["passed"] == true)
            })
    });
    let (_, companion) = factory.get("/api/companion", &token);
    present(&companion, COMPANION);
    assert_eq!(companion["running"], 0);
    assert_eq!(job(&companion["threads"], "job")["passed"], true);
}
