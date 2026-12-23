//! What a call and a tool tell about a sign-in, and who gets no more work until
//! somebody has signed in. Every tool here is made up, in a home of its own.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

const WORKER: &str = r#"
from pathlib import Path
import json, sys
root = Path(__file__).parent
tool = sys.argv[1]
if "--probe" in sys.argv:
    print('{"version":1,"state":"available","evidence":"cli_present"}')
    sys.exit()
if json.load(sys.stdin)["goal"] == "fix it":  # And not only tried by Spool itself.
    with (root/"calls").open("a") as out:
        out.write(tool + "\n")
code, said = (root/tool).read_text().split(" ", 1)
print(said)
sys.exit(int(code))
"#;

/// `models` says whether somebody is signed in.
const GROK: &str = r#"#!/bin/sh
case "$*" in
  --version) echo 'grok 1.2.3 (0123456789ab)';;
  --help) printf 'Usage: grok\nCommands:\n  models  List\n';;
  "models --help") printf 'List\n\nUsage: grok models [OPTIONS]\n';;
  models) if [ -e "$HOME/signed-in" ]; then echo 'You are logged in with grok.com.'; else echo 'You are not authenticated.'; fi;;
  *) exit 5;;
esac
"#;

const STOPPED: &str = r#"68 {"version":1,"status":"worker_stopped","stage":"transport"}"#;
const REFUSED: &str = r#"68 {"version":1,"status":"worker_stopped","stage":"signed_out"}"#;
const ANSWER: &str = r#"0 {"brief":"done","edits":{"code":"fixed"}}"#;

struct Place {
    dir: tempfile::TempDir,
    pool: Value,
    runs: u32,
}

impl Place {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("worker.py"), WORKER).unwrap();
        fs::write(root.join("code"), "broken").unwrap();
        fs::create_dir(root.join("bin")).unwrap();
        fs::write(root.join("bin/grok"), GROK).unwrap();
        fs::set_permissions(root.join("bin/grok"), fs::Permissions::from_mode(0o700)).unwrap();
        let worker = |tool: &str| {
            let command = json!(["python3", "-I", "-S", root.join("worker.py"), tool]);
            json!({"group":tool,"command":command,"units":1,"probe":true,"context_bytes":8192})
        };
        let group = json!({"slots":1,"billing":"subscription","limit":100});
        let pool = json!({"version":1,"default":"grok",
            "groups":{"grok":group,"openai":group,"spare":group},
            "resources":{"grok":worker("grok"),"openai":worker("openai"),"spare":worker("spare")},
            "actions":{"grok":{"writer":"grok"},"openai":{"writer":"openai"},"spare":{"writer":"spare"}}});
        let place = Self { dir, pool, runs: 0 };
        for tool in ["grok", "openai", "spare"] {
            place.says(tool, ANSWER);
        }
        place
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn says(&self, tool: &str, what: &str) {
        fs::write(self.root().join(tool), what).unwrap();
    }

    fn calls(&self) -> usize {
        fs::read_to_string(self.root().join("calls")).map_or(0, |text| text.lines().count())
    }

    /// The report of the last time that Spool asked the tools. Each one is a new file,
    /// and a tool cannot count by itself, because it may write nothing then.
    fn asked(&self) -> Option<u64> {
        let all = fs::read_dir(self.root().join(".spool/inventory")).ok()?;
        let name = |file: &fs::DirEntry| file.file_name().into_string().unwrap();
        let mut all = all.map(Result::unwrap);
        let report =
            all.find(|file| name(file).starts_with("access-") && name(file).ends_with(".json"));
        Some(report?.metadata().unwrap().ino())
    }

    fn cli(&self, args: &[&str]) -> Value {
        let root = self.root();
        fs::write(root.join("pool.json"), self.pool.to_string()).unwrap();
        let path = format!("{}/bin:/usr/bin:/bin", root.display());
        // Python comes from where the tests found theirs.
        let path = path + ":" + &std::env::var("PATH").unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(root)
            .args(args)
            .env_clear()
            .env("HOME", root)
            .env("PATH", path)
            .output()
            .unwrap();
        let said = [&out.stdout, &out.stderr]
            .into_iter()
            .find(|text| !text.is_empty());
        serde_json::from_slice(said.unwrap()).unwrap()
    }

    /// One job for one worker. The answer is what became of it.
    fn run(&mut self, worker: &str) -> Value {
        self.runs += 1;
        let mission = json!({"version":1,"root":".","family":"test","files":["code"],"writable":["code"],
            "budget":1,"attempts":1,"timeout_ms":5000,"goal":"fix it","allow_resources":[worker],
            "verify":["grep","-qx","fixed","code"]});
        fs::write(self.root().join("mission.json"), mission.to_string()).unwrap();
        let id = format!("run-{}", self.runs);
        self.cli(&["run", "mission.json", "--id", &id, "--live", "--all-in"])
    }

    fn ledger(&self) -> Value {
        serde_json::from_slice(&fs::read(self.root().join(".spool/capacity.json")).unwrap())
            .unwrap()
    }

    /// Let the time pass until the next call may go there.
    fn later(&self) {
        let mut ledger = self.ledger();
        for tools in ledger["signed_out"].as_object_mut().unwrap().values_mut() {
            for ended in tools.as_object_mut().unwrap().values_mut() {
                ended["again"] = json!(now() - 1);
            }
        }
        fs::write(self.root().join(".spool/capacity.json"), ledger.to_string()).unwrap();
    }

    fn state(&self, worker: &str) -> Value {
        let accounts = self.cli(&["usage"])["accounts"].clone();
        let of = |a: &&Value| a["groups"] == json!([worker]);
        accounts.as_array().unwrap().iter().find(of).unwrap()["state"].clone()
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

#[test]
fn a_call_that_ended_without_a_cause_asks_the_tool_and_waits_for_the_sign_in() {
    let mut place = Place::new();
    place.says("grok", STOPPED);
    place.run("grok");
    assert_eq!(place.calls(), 1);
    let ended = &place.ledger()["signed_out"]["local"]["grok"];
    assert_eq!(ended["told"], true);
    assert!(ended["again"].as_u64().unwrap() > now() + 3000);
    assert_eq!(place.state("grok"), "signed_out");

    // No more calls that nobody would answer, and nothing else is held up.
    assert!(
        place
            .run("grok")
            .to_string()
            .contains("nobody is signed in for grok")
    );
    assert_eq!(place.run("spare")["status"], "verified");
    assert_eq!(place.calls(), 2);

    // A person signed in and says so.
    fs::write(place.root().join("signed-in"), "").unwrap();
    place.says("grok", ANSWER);
    place.cli(&["access", "--refresh"]);
    assert!(place.ledger().get("signed_out").is_none());
    assert_eq!(place.run("grok")["status"], "verified");
}

#[test]
fn a_call_that_ended_for_another_reason_changes_nothing() {
    let mut place = Place::new();
    fs::write(place.root().join("signed-in"), "").unwrap();
    place.says("grok", STOPPED);
    place.run("grok");
    let asked = place.asked();
    assert!(asked.is_some());
    assert!(place.ledger().get("signed_out").is_none());
    // The next one stops within the same minute, so nobody asks again.
    place.run("grok");
    assert_eq!((place.calls(), place.asked()), (2, asked));
}

#[test]
fn a_refused_key_gets_one_more_call_before_a_person_is_needed() {
    let mut place = Place::new();
    place.says("openai", REFUSED);
    place.run("openai");
    assert_ne!(place.state("openai"), "signed_out");
    // Not at once, because what renews itself needs a moment.
    place.run("openai");
    assert_eq!(place.calls(), 1);
    place.later();
    place.run("openai");
    assert_eq!(place.calls(), 2);
    assert_eq!(place.state("openai"), "signed_out");
    // One that is answered says that it works.
    place.later();
    place.says("openai", ANSWER);
    assert_eq!(place.run("openai")["status"], "verified");
    assert!(place.ledger().get("signed_out").is_none());
    // Its provider knows best. Nothing on this computer was asked for a key.
    assert_eq!(place.asked(), None);
}

#[test]
fn a_limit_rests_until_the_time_that_its_provider_named() {
    for (named, rests) in [(7200, 7200), (40 * 24 * 3600, 300), (0, 300)] {
        let mut place = Place::new();
        let until = now() + named;
        place.says(
            "openai",
            &format!(r#"75 {{"version":1,"status":"quota_paused","resets_at":{until}}}"#),
        );
        place.run("openai");
        let paused = place.ledger()["cooldowns"]["openai"].as_u64().unwrap();
        assert!(paused.abs_diff(now() + rests) < 30, "{named}: {paused}");
    }
}

#[test]
fn a_waiting_job_says_that_somebody_has_to_sign_in() {
    let mut place = Place::new();
    place.says("grok", STOPPED);
    place.run("grok");
    let queue = |place: &Place, args: &[&str]| place.cli(&[&["queue"], args].concat());
    queue(&place, &["add", "mission.json", "--id", "waits"]);
    let work = ["work", "--live", "--all-in"];
    queue(&place, &work);
    let job = |place: &Place| {
        let all = queue(place, &["status"]);
        let jobs = all["jobs"].as_array().unwrap().clone();
        let job = jobs.into_iter().find(|job| job["id"] == "waits").unwrap();
        (job["status"].clone(), job["reason"].clone())
    };
    assert_eq!(job(&place), (json!("blocked"), json!("signed_out")));
    fs::write(place.root().join("signed-in"), "").unwrap();
    place.says("grok", ANSWER);
    place.cli(&["access", "--refresh"]);
    queue(&place, &work);
    assert_eq!(job(&place).0, "verified");
}
