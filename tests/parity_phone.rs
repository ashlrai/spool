//! The phone page must show the same factory as `spool status --json`.
//! `tests/parity_facts.rs` names the shared facts. This compares every fact
//! the page renders, and fails when one is missing or one number differs.
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    path::Path,
    process::{Child, Command, Stdio},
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
print(json.dumps(dict(brief="done", edits={"code": "fixed\n"})))
"#;

/// Facts the phone page renders, and the words `app.js` uses to read each one.
const FACTS: &[(&str, &str)] = &[
    ("/as_of", "data.as_of"),
    ("/name", "data?.name"),
    ("/factory", "data.factory"),
    ("/elsewhere", "data.elsewhere"),
    ("/still", "data.still"),
    ("/can", "data.can"),
    ("/can/start", "data.can.start"),
    ("/can/leader", "data.can.leader"),
    ("/queue", "data.queue"),
    ("/queue/counts", "q.counts"),
    ("/queue/counts/queued", "q.counts"),
    ("/queue/paused", "q.paused"),
    ("/queue/stopping", "q.stopping"),
    ("/queue/consumer_active", "consumer_active"),
    ("/jobs", "data.jobs"),
    ("/inbox", "data.inbox"),
    ("/inbox/entries", "data.inbox.entries"),
    ("/inbox/done", "done.map"),
    ("/inbox/always", "always.filter"),
    ("/allowances", "data.allowances"),
    ("/allowances/week/kind", "w.kind"),
    ("/allowances/week/limit", "w.limit"),
    ("/allowances/week/used", "w.used"),
    (
        "/allowances/week/observed_remaining_bps",
        "w.observed_remaining_bps",
    ),
    ("/allowances/week/observed_at", "w.observed_at"),
    ("/allowances/week/reset_at", "w.reset_at"),
    ("/allowances/week/reads", "w.reads"),
    ("/groups", "data.groups"),
    ("/groups/here/remaining", "g.remaining"),
    ("/groups/here/limit", "g.limit"),
    ("/groups/plan/remaining", "g.remaining"),
    ("/groups/plan/limit", "g.limit"),
    ("/workers", "data.workers"),
    ("/workers/solo/group", "a.group"),
    ("/workers/solo/billing", "user.billing"),
    ("/workers/solo/windows", "a.windows"),
    ("/workers/solo/signed_out", "u.signed_out"),
    ("/workers/paid/windows", "a.windows"),
    ("/computers", "data.computers"),
    ("/computers/local/failed", "c.failed"),
    ("/runs", "data.runs"),
    ("/teammates", "data.teammates"),
    ("/improve", "data.improve"),
    ("/improve/paused", "paused"),
    ("/improve/running", "loop.running"),
    ("/improve/stage", "loop.stage"),
    ("/improve/waits", "waits.length"),
    ("/improve/last", "last.titles"),
];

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
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("worker.py"), WORKER).unwrap();
        fs::write(root.join("code"), "broken\n").unwrap();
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

    fn page(&self) -> String {
        let host = format!("Host: 127.0.0.1:{}\r\n", self.port);
        let (status, html) = self.raw(&format!("GET / HTTP/1.1\r\n{host}\r\n"));
        assert_eq!(status, 200);
        assert!(html.contains("/app.js"), "{html}");
        let (status, script) = self.raw(&format!("GET /app.js HTTP/1.1\r\n{host}\r\n"));
        assert_eq!(status, 200);
        script
    }
}

fn git(root: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(root)
        .args(["-c", "user.name=Op", "-c", "user.email=op@localhost"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// One change went out and the next one waits, so the page can show the loop.
fn ship(root: &Path) {
    let home = root.join(".spool/improve/main");
    fs::create_dir_all(home.join("tree")).unwrap();
    let tree = home.join("tree");
    git(&tree, &["init", "-q"]);
    for title in ["Start", "Keep the last line"] {
        git(&tree, &["commit", "-q", "--allow-empty", "-m", title]);
    }
    let main = "refs/remotes/origin/main";
    git(&tree, &["update-ref", main, "HEAD"]);
    let out = git(&tree, &["rev-parse", "HEAD"]);
    git(
        &tree,
        &["commit", "-q", "--allow-empty", "-m", "Name a lost file"],
    );
    let delivery = json!({
        "stage":"checking","at":1,"commit":out,"number":7,"merged":1,"released":out,
        "url":"https://github.com/acme/app/pull/7","last":[out,5],"there":main
    });
    let all = json!({"serial":2,"granted":4,"areas":{},"log":[],"delivery":delivery});
    fs::write(home.join("progress.json"), all.to_string()).unwrap();
}

fn missing<'a>(view: &Value, script: &str) -> Vec<&'a str> {
    FACTS
        .iter()
        .filter(|(path, read)| view.pointer(path).is_none() || !script.contains(read))
        .map(|(path, _)| *path)
        .collect()
}

fn without(view: &Value, path: &str) -> Value {
    let mut copy = view.clone();
    let (parent, key) = path.rsplit_once('/').expect(path);
    let node = if parent.is_empty() {
        &mut copy
    } else {
        copy.pointer_mut(parent).expect(path)
    };
    node.as_object_mut().expect(path).remove(key);
    copy
}

fn job<'a>(jobs: &'a Value, id: &str) -> &'a Value {
    jobs.as_array()
        .unwrap()
        .iter()
        .find(|job| job["id"] == id)
        .unwrap_or_else(|| panic!("{id} in {jobs}"))
}

fn same(into: &mut Vec<String>, name: &str, left: &Value, right: &Value) {
    if left != right {
        into.push(format!("{name}: {left} != {right}"));
    }
}

fn field<'a>(row: &'a Value, key: &str) -> &'a Value {
    row.get(key).unwrap_or(&Value::Null)
}

/// Shared facts that disagree. Empty when the phone page and status match.
fn mismatches(phone: &Value, status: &Value, looped: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for key in ["counts", "paused", "stopping", "consumer_active"] {
        same(
            &mut out,
            &format!("queue.{key}"),
            field(&phone["queue"], key),
            field(&status["queue"], key),
        );
    }
    let jobs = phone["jobs"].as_array().cloned().unwrap_or_default();
    let listed = status["queue"]["jobs"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    same(
        &mut out,
        "jobs.len",
        &json!(jobs.len()),
        &json!(listed.len()),
    );
    for row in &jobs {
        let id = row["id"].as_str().unwrap_or("");
        let other = job(&status["queue"]["jobs"], id);
        for key in ["status", "units", "updated_at", "writer", "notes"] {
            same(
                &mut out,
                &format!("job.{id}.{key}"),
                field(row, key),
                field(other, key),
            );
        }
    }
    for group in ["here", "plan"] {
        for key in ["remaining", "limit"] {
            same(
                &mut out,
                &format!("groups.{group}.{key}"),
                field(&phone["groups"][group], key),
                field(&status["groups"][group], key),
            );
        }
    }
    for key in [
        "kind",
        "limit",
        "used",
        "observed_remaining_bps",
        "observed_at",
        "reset_at",
        "reads",
    ] {
        same(
            &mut out,
            &format!("week.{key}"),
            field(&phone["allowances"]["week"], key),
            field(&status["windows"]["week"], key),
        );
    }
    for worker in ["solo", "paid"] {
        for key in ["group", "billing", "windows", "signed_out"] {
            same(
                &mut out,
                &format!("workers.{worker}.{key}"),
                field(&phone["workers"][worker], key),
                field(&status["workers"][worker], key),
            );
        }
    }
    let phone_inbox = phone["inbox"]["entries"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let status_inbox = status["inbox"]["entries"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    same(
        &mut out,
        "inbox.len",
        &json!(phone_inbox.len()),
        &json!(status_inbox.len()),
    );
    for (left, right) in phone_inbox.iter().zip(&status_inbox) {
        for key in ["kind", "ask", "waiting"] {
            same(
                &mut out,
                &format!("inbox.{key}"),
                field(left, key),
                field(right, key),
            );
        }
    }
    same(
        &mut out,
        "inbox.always",
        &phone["inbox"]["always"],
        &status["inbox"]["always"],
    );
    same(
        &mut out,
        "teammates",
        &phone["teammates"],
        &status["teammates"],
    );
    let still = status.get("still").cloned().unwrap_or(json!([]));
    same(&mut out, "still", &phone["still"], &still);

    let improve = &phone["improve"];
    same(
        &mut out,
        "improve.paused",
        &improve["paused"],
        &looped["paused"],
    );
    same(
        &mut out,
        "improve.running",
        &improve["running"],
        &looped["running"],
    );
    same(
        &mut out,
        "improve.stage",
        &improve["stage"],
        &looped["delivery"]["stage"],
    );
    let waits = &looped["delivery"]["waits"];
    let want = if waits.is_array() {
        waits.clone()
    } else {
        json!(waits.as_u64().unwrap_or(0))
    };
    let got = if improve["waits"].is_array() && !waits.is_array() {
        json!(improve["waits"].as_array().unwrap().len())
    } else {
        improve["waits"].clone()
    };
    same(&mut out, "improve.waits", &got, &want);
    if looped["delivery"]["last"].is_object() {
        same(
            &mut out,
            "improve.last",
            &improve["last"],
            &looped["delivery"]["last"],
        );
    }
    out
}

#[test]
fn phone_page_facts_agree_with_status_and_fail_when_one_differs() {
    let mut factory = Factory::new();
    factory.json(&["queue", "add", "m.json", "--id", "job"]);
    factory.json(&["improve", "pause"]);
    factory.json(&["status", "--json", "--jobs", "--all-in", "--refresh"]);
    ship(factory.root());

    factory.serve();
    assert_eq!(factory.get("/api/state", "").0, 401);
    let token = factory.pair();
    let script = factory.page();

    let status = factory.json(&["status", "--json", "--jobs", "--all-in"]);
    let looped = factory.json(&["improve", "status", "--json", "--all"]);
    let (state_status, phone) = factory.get("/api/state", &token);
    assert_eq!(state_status, 200, "{phone}");

    let gone = missing(&phone, &script);
    assert!(gone.is_empty(), "missing {gone:?} in {phone}");
    for (path, _) in FACTS {
        let broken = without(&phone, path);
        let gone = missing(&broken, &script);
        assert!(
            gone.contains(path),
            "{path} still present after removal: {gone:?}"
        );
    }
    let unread = script.replace("q.counts", "q.other");
    assert!(
        missing(&phone, &unread).contains(&"/queue/counts"),
        "the page must still read each named fact"
    );

    let differ = mismatches(&phone, &status, &looped);
    assert!(differ.is_empty(), "{differ:?}");
    assert_eq!(phone["queue"]["counts"]["queued"], 1);
    assert_eq!(job(&phone["jobs"], "job")["status"], "queued");
    assert_eq!(phone["groups"]["here"]["remaining"], 30);
    assert_eq!(phone["allowances"]["week"]["observed_remaining_bps"], 4200);
    assert_eq!(phone["improve"]["paused"], true);
    assert_eq!(phone["improve"]["waits"], json!(["Name a lost file"]));

    let mut wrong = phone.clone();
    wrong["queue"]["counts"]["queued"] = json!(99);
    assert!(
        !mismatches(&wrong, &status, &looped).is_empty(),
        "a different queue count must fail"
    );
    wrong = phone.clone();
    wrong["groups"]["here"]["remaining"] = json!(1);
    assert!(
        !mismatches(&wrong, &status, &looped).is_empty(),
        "a different remaining count must fail"
    );
    wrong = phone.clone();
    wrong["allowances"]["week"]["observed_remaining_bps"] = json!(1);
    assert!(
        !mismatches(&wrong, &status, &looped).is_empty(),
        "a different plan reading must fail"
    );
    wrong = phone;
    wrong["improve"]["paused"] = json!(false);
    assert!(
        !mismatches(&wrong, &status, &looped).is_empty(),
        "a different loop pause must fail"
    );
}
