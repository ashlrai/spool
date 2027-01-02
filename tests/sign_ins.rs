//! What a call and a tool tell about a sign-in, and who gets no more work until
//! somebody has signed in. Every tool here is made up, in a home of its own.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
    process::Command,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const WORKER: &str = r#"
from pathlib import Path
import json, os, sys
root = Path(__file__).parent
tool = sys.argv[1]
if tool == "grok" and "GROK_HOME" in os.environ:
    tool = "second"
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

/// `models` says whether somebody is signed in. A second account has a folder of its own.
const GROK: &str = r#"#!/bin/sh
D=${GROK_HOME:-$HOME}
case "$*" in
  --version) echo 'grok 1.2.3 (0123456789ab)';;
  --help) printf 'Usage: grok\nCommands:\n  models  List\n';;
  "models --help") printf 'List\n\nUsage: grok models [OPTIONS]\n';;
  login) [ -e "$HOME/person" ] && touch "$D/signed-in";;
  "login --device-auth") printf 'Open \033[4mhttps://grok.example/device\033[0m\nThen enter this code: \033[1mAB12-CD34\033[0m\n'
    n=0; while [ ! -e "$HOME/person" ]; do sleep 0.1; n=$((n+1)); [ $n -lt 300 ] || exit 1; done; touch "$D/signed-in";;
  models) if [ -e "$D/signed-in" ]; then echo 'You are logged in with grok.com.'; else echo 'You are not authenticated.'; fi;;
  *) exit 5;;
esac
"#;

/// `says` is what it knows of the sign-in. A person who signs in gets the one of `next`.
const CLAUDE: &str = r#"#!/bin/sh
case "$*" in
  --version) echo '2.0.0 (Claude Code)';;
  --help) printf 'Usage: claude [options]\nCommands:\n  auth  Sign in\n';;
  "auth --help") printf 'Usage: claude auth\nCommands:\n  status  Show it\n';;
  "auth login") cd "${CLAUDE_CONFIG_DIR:-$HOME}" && mv next says;;
  "auth login --console") echo "$CLAUDE_CONFIG_DIR $ANTHROPIC_CONFIG_DIR" > "$HOME/folders";;
  "auth status") cd "$CLAUDE_CONFIG_DIR" 2> /dev/null; [ -e says ] || cd "$HOME"
    cat says && ! grep -q '"loggedIn":false' says;;
  *) exit 5;;
esac
"#;

/// What opens a terminal. The window goes on while whoever opened it does something else.
const OPEN: &str = r#"#!/bin/sh
[ -e "$HOME/no-terminal" ] && exit 1
# It has none of the variables of Spool.
env -u GROK_HOME "$1" > "$HOME/window" 2>&1 < /dev/null &
"#;

/// Another computer. It only keeps what it was asked in a terminal.
const SSH: &str = r#"#!/bin/sh
[ "$1" = -t ] || exit 255
printf '%s\n' "$@" > "$HOME/there"
"#;

const STOPPED: &str = r#"68 {"version":1,"status":"worker_stopped","stage":"transport"}"#;
const REFUSED: &str = r#"68 {"version":1,"status":"worker_stopped","stage":"signed_out"}"#;
const NO_MODEL: &str = r#"68 {"version":1,"status":"worker_stopped","stage":"no_model"}"#;
const NO_CONNECTION: &str = r#"68 {"version":1,"status":"worker_stopped","stage":"no_connection"}"#;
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
        for (tool, script) in [
            ("grok", GROK),
            ("claude", CLAUDE),
            ("open", OPEN),
            ("xdg-terminal-exec", OPEN),
            ("ssh", SSH),
        ] {
            let tool = root.join("bin").join(tool);
            fs::write(&tool, script).unwrap();
            fs::set_permissions(tool, fs::Permissions::from_mode(0o700)).unwrap();
        }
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
        let second = root.join("its home");
        let second = second.exists().then_some(("GROK_HOME", second));
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(root)
            .args(args)
            .env_clear()
            .env("HOME", root)
            .env("PATH", path)
            .envs(second)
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
fn idle_sign_in_checks_skip_a_shift_and_retry_failed_scans_only_after_an_hour() {
    let mut place = Place::new();
    place.pool["resources"]["grok"]["host"] = json!("peer");
    let root = place.root();
    fs::write(
        root.join("bin/ssh"),
        r#"#!/bin/sh
[ "$1" = -T ] || exit 5
echo scan >> "$HOME/scans"
[ -f "$HOME/report" ] || exit 5
cat "$HOME/report"
"#,
    )
    .unwrap();
    let counts = || {
        fs::read_to_string(root.join("scans"))
            .unwrap_or_default()
            .lines()
            .count()
    };
    let check = || place.cli(&["access", "--if-idle", "--host", "peer"])["checked"].clone();
    let lock = |name: &str| {
        let path = root.join(".spool").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let file = fs::File::create(path).unwrap();
        file.lock().unwrap();
        file
    };
    let shift = lock("queue/worker.lock");
    assert_eq!(check(), json!([]));
    assert_eq!(counts(), 0);
    drop(shift);

    let checking = lock("sign-ins.lock");
    assert_eq!(check(), json!([]));
    assert_eq!(counts(), 0);
    drop(checking);

    assert_eq!(place.cli(&["access", "--if-idle"])["checked"], json!([]));
    assert_eq!(counts(), 0);
    assert_eq!(check(), json!(["peer"]));
    assert_eq!(check(), json!([]));
    assert_eq!(counts(), 1);
    assert_eq!(
        place.cli(&["access", "--host", "peer"])["machines"]["peer"]["scan_failed"],
        true
    );

    let marker = fs::read_dir(root.join(".spool/inventory"))
        .unwrap()
        .map(|file| file.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "failed"))
        .unwrap();
    fs::File::open(marker)
        .unwrap()
        .set_modified(UNIX_EPOCH + std::time::Duration::from_secs(now() - 3601))
        .unwrap();
    fs::write(
        root.join("report"),
        json!({"version":1,"observed_at":now(),"platform":"linux",
        "providers":{"grok":{"state":"signed_out","evidence":"status"}}})
        .to_string(),
    )
    .unwrap();
    assert_eq!(check(), json!(["peer"]));
    assert_eq!(check(), json!([]));
    assert_eq!(counts(), 2);
    assert_eq!(place.ledger()["signed_out"]["peer"]["grok"]["told"], true);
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
fn whoever_is_signed_out_reads_that_and_not_that_its_limits_are_unread() {
    let mut place = Place::new();
    place.pool["windows"]["week"] = json!({"kind":"observed","limit":100,"max_age_seconds":300});
    place.pool["groups"]["grok"]["windows"] = json!(["week"]);
    let why = |place: &mut Place| place.run("grok").to_string();
    let before = why(&mut place);
    assert!(before.contains("how much is left of week"), "{before}");
    place.cli(&["access", "--refresh"]);
    assert_eq!(place.ledger()["signed_out"]["local"]["grok"]["told"], true);
    let after = why(&mut place);
    assert!(after.contains("nobody is signed in for grok"), "{after}");
    assert!(!after.contains("left of week"), "{after}");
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
fn a_refused_key_says_nothing_about_another_key_of_the_same_provider() {
    let mut place = Place::new();
    let mut second = place.pool["resources"]["openai"].clone();
    let own = [json!("--key"), json!("SECOND_PROJECT")];
    second["command"].as_array_mut().unwrap().extend(own);
    place.pool["resources"]["second"] = second;
    place.pool["actions"]["second"] = json!({"writer":"second"});
    let refused = |place: &mut Place, worker: &str| {
        place.says("openai", REFUSED);
        place.run(worker);
        place.later();
        place.run(worker);
        place.says("openai", ANSWER);
    };
    let asks = |place: &Place| -> Vec<String> {
        let entries = place.cli(&["inbox"])["entries"].take();
        let ours = entries.as_array().unwrap().iter();
        let ours = ours.filter(|entry| entry["kind"] == "signin");
        ours.map(|entry| entry["ask"].as_str().unwrap().to_owned())
            .collect()
    };
    refused(&mut place, "openai");
    assert_eq!(
        asks(&place),
        ["Replace the key of OpenAI on this computer."]
    );
    assert_eq!(place.run("second")["status"], "verified");
    assert_eq!(asks(&place).len(), 1);
    // And the other way round.
    place.later();
    assert_eq!(place.run("openai")["status"], "verified");
    refused(&mut place, "second");
    assert_eq!(
        asks(&place),
        ["Replace the key of OpenAI (SECOND_PROJECT) on this computer."]
    );
    assert_eq!(place.run("openai")["status"], "verified");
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
fn a_limit_of_one_model_pauses_its_worker_and_not_its_account() {
    let mut place = Place::new();
    let until = now() + 7200;
    let said =
        format!(r#"75 {{"version":1,"status":"quota_paused","resets_at":{until},"of":"model"}}"#);
    place.says("openai", &said);
    place.run("openai");
    let ledger = place.ledger();
    assert_eq!(ledger["rests"]["openai"]["until"], until);
    assert_eq!(ledger["cooldowns"], Value::Null, "{ledger}");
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

#[test]
fn a_model_that_its_maker_does_not_offer_costs_the_job_nothing() {
    let mut place = Place::new();
    // It writes the mission. The job may make one call and has one attempt.
    place.run("grok");
    place.says("grok", NO_MODEL);
    let (calls, asked) = (place.calls(), place.asked());
    place.cli(&["queue", "add", "mission.json", "--id", "waits"]);
    let status = || {
        place.cli(&["queue", "work", "--live", "--all-in"]);
        let job = place.cli(&["queue", "status", "waits"]);
        (job["status"].clone(), job["reason"].clone())
    };
    assert_eq!(status(), (json!("held"), json!("lost_calls")));
    // Its tool said why, so nobody has to look at its sign-in.
    assert_eq!((place.calls() - calls, place.asked()), (1, asked));
    // The pool names another model now.
    place.says("grok", ANSWER);
    place.cli(&["queue", "retry", "waits"]);
    assert_eq!(status().0, "verified");
}

#[test]
fn a_call_that_never_got_out_costs_neither_the_job_nor_its_account_anything() {
    let mut place = Place::new();
    place.pool["windows"] = json!({"hour":{"kind":"rolling","limit":3,"seconds":3600}});
    place.pool["groups"]["openai"]["windows"] = json!(["hour"]);
    // It writes the mission. The job may make one call.
    place.run("openai");
    let used = || {
        let ledger = place.ledger();
        let window = ledger["usage"]["hour"]["used"].clone();
        (ledger["spent"]["openai"].clone(), window)
    };
    let before = used();
    assert_eq!(before, (json!(1), json!(1)));
    place.says("openai", NO_CONNECTION);
    place.cli(&["queue", "add", "mission.json", "--id", "waits"]);
    let calls = place.calls();
    for n in 1..3 {
        place.cli(&["queue", "work", "--live", "--all-in"]);
        let job = place.cli(&["queue", "status", "waits"]);
        // It waits for a while, and each time for longer.
        assert_eq!((&job["status"], place.calls() - calls), (&json!("held"), n));
        place.cli(&["queue", "work", "--live", "--all-in"]);
        assert_eq!(place.calls() - calls, n);
        let why = job["why"].as_str().unwrap();
        assert!(why.starts_with("openai got no connection"), "{why}");
        assert_eq!(used(), before);
        place.cli(&["queue", "retry", "waits"]);
    }
    place.says("openai", ANSWER);
    place.cli(&["queue", "work", "--live", "--all-in"]);
    assert_eq!(
        place.cli(&["queue", "status", "waits"])["status"],
        "verified"
    );
    assert_eq!(used(), (json!(2), json!(2)));
}

/// The program of `spare` is none that Spool knows by name.
#[test]
fn a_sign_in_that_ends_in_a_call_costs_the_job_nothing() {
    for worker in ["openai", "spare"] {
        let mut place = Place::new();
        // Nobody is asked about the other tools.
        fs::write(place.root().join("signed-in"), "").unwrap();
        // It writes the mission. The job may make one call and has one attempt.
        place.run(worker);
        place.says(worker, REFUSED);
        let queue = |args: &[&str]| place.cli(&[&["queue"], args].concat());
        queue(&["add", "mission.json", "--id", "waits"]);
        let work = || {
            queue(&["work", "--live", "--all-in"]);
            let job = queue(&["status", "waits"]);
            (job["status"].clone(), job["reason"].clone())
        };
        let asks = || {
            let entries = place.cli(&["inbox"])["entries"].take();
            let entries = entries.as_array().unwrap().clone();
            let ours = entries.into_iter().filter(|e| e["kind"] == "signin");
            ours.collect::<Vec<_>>()
        };
        let waits = (json!("paused"), json!("signed_out"));
        let before = place.calls();
        assert_eq!(work(), waits, "{worker}");
        // It can pass, so nobody is asked yet. And nobody else tries it at once.
        assert_eq!(work(), waits);
        assert_eq!((place.calls() - before, asks().len()), (1, 0));
        // Later it finds out by itself, and then a person hears of it once.
        for calls in 2..5 {
            place.later();
            assert_eq!(work(), waits);
            assert_eq!(work(), waits);
            assert_eq!((place.calls() - before, asks().len()), (calls, 1));
        }
        let ask = asks().remove(0);
        assert_eq!(ask["waiting"], 1, "{ask}");
        // Somebody signs in and says so.
        place.says(worker, ANSWER);
        let id = ask["id"].as_str().unwrap();
        place.cli(&["inbox", "answer", id, "done"]);
        assert_eq!(work().0, "verified");
        assert_eq!((place.calls() - before, asks().len()), (5, 0));
    }
}

#[test]
fn a_shift_goes_on_as_soon_as_somebody_has_signed_in() {
    for worker in ["openai", "spare"] {
        let mut place = Place::new();
        place.run(worker);
        place.says(worker, REFUSED);
        let before = place.calls();
        place.cli(&["queue", "add", "mission.json", "--id", "waits"]);
        let shift = ["queue", "work", "--live", "--all-in", "--background"];
        place.cli(&[&shift[..], &["--for-seconds", "120"]].concat());
        let until = |status: &str| {
            let end = Instant::now() + Duration::from_secs(20);
            while place.cli(&["queue", "status", "waits"])["status"] != status {
                assert!(Instant::now() < end, "never {status}");
                thread::sleep(Duration::from_millis(50));
            }
        };
        until("paused");
        // A shift looks at its jobs all the time, and asks nobody again for that.
        thread::sleep(Duration::from_secs(2));
        assert_eq!(place.calls() - before, 1, "{worker}");
        place.says(worker, ANSWER);
        place.cli(&["access", "--refresh"]);
        until("verified");
        place.cli(&["queue", "stop"]);
        assert_eq!(place.calls() - before, 2);
    }
}

#[test]
fn the_job_that_finds_nobody_signed_in_goes_on_after_the_sign_in() {
    let mut place = Place::new();
    // Its mission has one unit. The refused call takes none of it.
    place.run("grok");
    place.says("grok", REFUSED);
    let work = ["queue", "work", "--live", "--all-in"];
    place.cli(&["queue", "add", "mission.json", "--id", "first"]);
    place.cli(&work);
    let job = |place: &Place| {
        let job = place.cli(&["queue", "status", "first"]);
        (job["status"].clone(), job["reason"].clone())
    };
    assert_eq!(job(&place), (json!("paused"), json!("signed_out")));

    // The tool says so too. One more call may find out whether it is right, but the doctor
    // counts on nobody who is not signed in.
    place.later();
    place.cli(&["access", "--refresh"]);
    let doctor = |place: &Place| {
        let seen = place.cli(&["doctor", "--live", "--all-in"]);
        seen["resources"]["grok"]["blocked"].clone()
    };
    let said = doctor(&place);
    let said = said.as_str().unwrap();
    assert!(said.contains("`spool access --sign-in grok`"), "{said}");

    fs::write(place.root().join("signed-in"), "").unwrap();
    place.says("grok", ANSWER);
    place.cli(&["access", "--refresh"]);
    assert_eq!(doctor(&place), Value::Null);
    place.cli(&work);
    assert_eq!(job(&place).0, "verified");
}

#[test]
fn one_press_opens_the_sign_in_and_the_entry_goes_when_it_works() {
    let mut place = Place::new();
    place.says("grok", STOPPED);
    place.run("grok");
    let press = |place: &Place| place.cli(&["inbox", "answer", "signin-grok-local", "signin"]);
    let why = |said: Value| said["error"].as_str().unwrap().to_owned();
    let ended = |place: &Place| place.ledger().get("signed_out").is_some();

    // Where no terminal opens, a person still learns what to do.
    fs::write(place.root().join("no-terminal"), "").unwrap();
    assert!(why(press(&place)).ends_with("Run this in one: grok login"));
    fs::remove_file(place.root().join("no-terminal")).unwrap();

    assert!(why(press(&place)).contains("the sign-in was not finished"));
    assert!(ended(&place));
    fs::write(place.root().join("person"), "").unwrap();
    assert_eq!(press(&place)["version"], 1);
    assert!(!ended(&place));
    let window = fs::read_to_string(place.root().join("window")).unwrap();
    assert!(
        window.contains("Sign in to Grok Build on this computer."),
        "{window}"
    );
}

/// The pool names a folder of its own for the second worker, and only that is signed out.
#[test]
fn a_second_account_of_a_tool_has_a_sign_in_of_its_own() {
    let mut place = Place::new();
    let root = place.root().to_owned();
    fs::create_dir(root.join("its home")).unwrap();
    let mut worker = place.pool["resources"]["grok"].clone();
    (worker["group"], worker["env"]) = (json!("spare"), json!(["HOME", "PATH", "GROK_HOME"]));
    place.pool["resources"]["spare"] = worker;
    fs::write(root.join("signed-in"), "").unwrap();
    place.says("second", REFUSED);
    place.run("spare");
    place.later();
    place.run("spare");
    let out = |place: &Place| place.ledger()["signed_out"]["local"].clone();
    assert!(out(&place)["grok:spare"].is_object(), "{}", out(&place));
    assert_eq!(place.run("grok")["status"], "verified");
    assert_eq!(place.state("spare"), "signed_out");
    assert_ne!(place.state("grok"), "signed_out");

    // Each account is asked by itself, and the first one says nothing about the second.
    let tools = place.cli(&["access", "--refresh"])["machines"]["local"]["providers"].clone();
    for (name, state, worker) in [
        ("grok", "signed_in", "grok"),
        ("grok:spare", "signed_out", "spare"),
    ] {
        assert_eq!(tools[name]["state"], state, "{tools}");
        assert_eq!(tools[name]["workers"], json!([worker]), "{tools}");
    }
    // So the app can say how to sign in to this one, and not to the first one again.
    let workers = place.cli(&["status"])["workers"].clone();
    for (name, sign_in) in [
        ("grok", Value::Null),
        ("spare", json!("spare")),
        ("openai", Value::Null),
    ] {
        assert!(workers[name].is_object(), "{workers}");
        assert_eq!(workers[name]["sign_in"], sign_in, "{name}");
    }
    let entries = place.cli(&["inbox"])["entries"].clone();
    let asks = entries.as_array().unwrap().iter();
    let asks = asks.filter(|entry| entry["kind"] == "signin");
    let asks: Vec<_> = asks.map(|entry| (&entry["id"], &entry["ask"])).collect();
    let id = "signin-grok-spare-local";
    let ask = "Sign in to Grok Build (spare) on this computer.";
    assert_eq!(asks, [(&json!(id), &json!(ask))]);

    // The press signs in the account that is out.
    fs::write(root.join("person"), "").unwrap();
    let said = place.cli(&["inbox", "answer", id, "signin"]);
    assert_eq!(said["version"], 1, "{said}");
    assert!(root.join("its home/signed-in").exists());
    assert_eq!(out(&place), Value::Null);
    place.says("second", ANSWER);
    assert_eq!(place.run("spare")["status"], "verified");
}

/// What a shift found just before, and what nobody could ask, says nothing about the
/// person who has signed in since.
#[test]
fn a_report_from_before_the_sign_in_does_not_count() {
    let mut place = Place::new();
    let root = place.root().to_owned();
    fs::write(root.join("person"), "").unwrap();
    let state =
        |said: &Value, host: &str| said["machines"][host]["providers"]["grok"]["state"].clone();
    let before = place.cli(&["access", "--refresh"]);
    assert_eq!(state(&before, "local"), "signed_out");
    let scan = fs::read_dir(root.join(".spool/inventory"))
        .unwrap()
        .map(|file| file.unwrap().path())
        .find(|path| path.to_string_lossy().ends_with(".scan.lock"))
        .unwrap();
    // As the shift does every ten minutes.
    let scan = fs::File::open(scan).unwrap();
    scan.lock().unwrap();
    std::thread::scope(|scope| {
        let press = scope.spawn(|| place.cli(&["access", "--sign-in", "grok"]));
        while !root.join("signed-in").exists() {
            assert!(!press.is_finished(), "{}", press.join().unwrap());
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
        scan.unlock().unwrap();
        let said = press.join().unwrap();
        assert_eq!(said["state"], "signed_in", "{said}");
    });

    // The other computer answers once and never again.
    place.pool["resources"]["grok"]["host"] = json!("peer");
    let ssh = "#!/bin/sh\n[ \"$1\" = -t ] || { cat \"$HOME/report\" && rm \"$HOME/report\"; }\n";
    fs::write(root.join("bin/ssh"), ssh).unwrap();
    let report = json!({"version":1,"observed_at":now(),"platform":"linux",
        "providers":{"grok":{"state":"signed_out","evidence":"status"}}});
    fs::write(root.join("report"), report.to_string()).unwrap();
    let before = place.cli(&["access", "--refresh", "--host", "peer"]);
    assert_eq!(state(&before, "peer"), "signed_out");
    let said = place.cli(&["access", "--sign-in", "grok", "--host", "peer"]);
    assert_eq!(said["state"], "unknown", "{said}");
}

#[test]
fn a_sign_in_with_a_code_shows_it_until_somebody_entered_it() {
    let mut place = Place::new();
    place.says("grok", STOPPED);
    place.run("grok");
    // As if a phone gave the answer. Its name can also carry the day on which it ends.
    let book = place.root().join(".spool/inbox.json");
    let runs = json!({"signin-grok-local":["doing","Asking for a code…",now()],
        "signin-grok-local-2":["doing","other",now()],"signin-grok-localhost":["doing","other",now()]});
    fs::write(&book, json!({"runs":runs}).to_string()).unwrap();
    let says = |id: &str| {
        let book: Value = serde_json::from_slice(&fs::read(&book).unwrap()).unwrap();
        book["runs"][id][1].as_str().unwrap().to_owned()
    };
    let what =
        "Enter AB12-CD34 on https://grok.example/device and Spool goes on when you are done.";
    std::thread::scope(|scope| {
        let press = scope.spawn(|| place.cli(&["access", "--sign-in", "grok", "--code"]));
        for _ in 0..200 {
            if says("signin-grok-local") == what {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        fs::write(place.root().join("person"), "").unwrap();
        let said = press.join().unwrap();
        assert_eq!(said["tool"], "grok", "{said}");
    });
    assert_eq!(says("signin-grok-local"), what);
    assert_eq!(says("signin-grok-local-2"), what);
    assert_eq!(says("signin-grok-localhost"), "other");
    assert!(place.ledger().get("signed_out").is_none());

    let said = place.cli(&["access", "--sign-in", "claude", "--code"]);
    let why = said["error"].as_str().unwrap();
    assert!(why.contains("sign in at your computer"), "{why}");
}

#[test]
fn a_console_sign_in_can_use_a_factory_path_with_spaces_and_apostrophes() {
    let mut place = Place::new();
    let folder = place.root().join("person's factory").join("console");
    let worker = place.pool["resources"]["openai"]["command"][3].clone();
    place.pool["resources"]["openai"]["command"] =
        json!(["python3", "-I", "-S", worker, "claude", "--console", folder]);
    fs::write(place.root().join("says"), r#"{"loggedIn":true}"#).unwrap();
    let said = place.cli(&["access", "--sign-in", "claude-console"]);
    assert_eq!(said["tool"], "claude-console", "{said}");
    let folders = fs::read_to_string(place.root().join("folders")).unwrap();
    let folder = folder.display();
    assert_eq!(folders.trim(), format!("{folder} {folder}"));
}

#[test]
fn a_sign_in_elsewhere_and_one_of_an_organization_open_with_their_own_command() {
    let mut place = Place::new();
    let worker = place.pool["resources"]["openai"]["command"][3].clone();
    let console = json!([
        "python3",
        "-I",
        "-S",
        worker,
        "claude",
        "--console",
        "~/organization"
    ]);
    place.pool["resources"]["openai"]["command"] = console;
    place.pool["resources"]["spare"]["host"] = json!("other");
    place.pool["resources"]["spare"]["command"][4] = json!("codex");

    place.says("claude", REFUSED);
    place.run("openai");
    place.later();
    place.run("openai");
    fs::write(place.root().join("says"), r#"{"loggedIn":true}"#).unwrap();
    let said = place.cli(&["inbox", "answer", "signin-claude-console-local", "signin"]);
    assert_eq!(said["version"], 1, "{said}");
    // Nobody is signed in to the other tool, and that one was not asked for.
    let ended = place.ledger()["signed_out"]["local"].clone();
    assert_eq!(Vec::from_iter(ended.as_object().unwrap().keys()), ["grok"]);
    let folder = place.root().join("organization").display().to_string();
    let folders = fs::read_to_string(place.root().join("folders")).unwrap();
    assert_eq!(folders.trim(), format!("{folder} {folder}"));

    let said = place.cli(&["access", "--sign-in", "codex", "--host", "other"]);
    assert_eq!(said["host"], "other", "{said}");
    let there = fs::read_to_string(place.root().join("there")).unwrap();
    assert_eq!(
        there,
        "-t\n-oForwardAgent=no\n--\nother\nexec \"$SHELL\" -lic \"codex login --device-auth\"\n"
    );
}

#[test]
fn a_sign_in_that_ends_soon_is_an_entry_once() {
    let mut place = Place::new();
    place.pool["resources"]["grok"]["command"][4] = json!("claude");
    let says = |file: &str, day: &str| {
        let said = json!({"loggedIn":true,"loginExpiresAt":format!("{day}T00:00:00.000Z")});
        fs::write(place.root().join(file), said.to_string()).unwrap();
    };
    let entries = || {
        let all = place.cli(&["inbox"])["entries"].clone();
        let all = all.as_array().unwrap().clone();
        let ours = all.into_iter().filter(|entry| entry["kind"] == "signin");
        ours.collect::<Vec<_>>()
    };
    says("says", "2099-01-01");
    place.cli(&["access", "--refresh"]);
    assert_eq!(entries(), Vec::<Value>::new());

    says("says", "2020-01-04");
    place.cli(&["access", "--refresh"]);
    let entry = entries().remove(0);
    let id = entry["id"].as_str().unwrap();
    assert_eq!(id, "signin-claude-local-1577836800");
    assert_eq!(
        entry["ask"],
        "Sign in to Claude Code on this computer again."
    );
    assert_eq!(entry["due"], 1_577_836_800);
    // Once it is new, or a person said that this can wait, it does not come back.
    says("next", "2099-01-01");
    let said = place.cli(&["inbox", "answer", id, "signin"]);
    assert_eq!(said["version"], 1, "{said}");
    assert_eq!(entries(), Vec::<Value>::new());
    says("says", "2020-01-05");
    place.cli(&["access", "--refresh"]);
    let id = entries()[0]["id"].as_str().unwrap().to_owned();
    place.cli(&["inbox", "answer", &id, "go"]);
    assert_eq!(entries(), Vec::<Value>::new());
}

#[test]
fn the_doctor_says_why_a_worker_in_the_cloud_can_start_no_session() {
    let mut place = Place::new();
    let route = |group: &str, env: Value| {
        json!({"group":group,"command":["python3", "-I", "-S", "worker.py", "grok"],"units":1,"probe":true,
            "context_bytes":8192,"env":env,"target":{"kind":"hosted_session","provider":"claude"}})
    };
    let plan = json!({"slots":1,"billing":"subscription","limit":100});
    place.pool["groups"]["cloud"] = plan;
    place.pool["groups"]["paid"] = json!({"slots":1,"billing":"credit"});
    place.pool["resources"]["ready"] = route("cloud", json!(["HOME"]));
    place.pool["resources"]["keyless"] = route("cloud", json!(["HOME", "MADE_UP_TOKEN"]));
    place.pool["resources"]["dear"] = route("paid", json!(["HOME"]));
    let said = place.cli(&["doctor", "--json"]);
    let sessions = &said["sessions"];
    let token = "`MADE_UP_TOKEN` is not set here, and not in Spool's vault either.";
    let limit = "It is paid for each use, so its group needs a `limit` in the pool.";
    let row = |why: Value| json!({"provider":"claude","can_start":why.is_null(),"why":why});
    assert_eq!(
        *sessions,
        json!({"ready":row(json!(null)),"keyless":row(json!(token)),"dear":row(json!(limit))})
    );
    assert_eq!(place.calls(), 0, "nobody was asked");
    // A value that is there is never said.
    let home = place.root().display().to_string();
    assert!(!sessions.to_string().contains(&home), "{sessions}");
}

/// Two plans of one maker, the second with its settings in a folder of its own.
fn two_plans() -> Place {
    let mut place = Place::new();
    let own = place.root().join("second");
    fs::create_dir(&own).unwrap();
    let mut second = place.pool["resources"]["grok"].clone();
    second["command"][4] = json!("claude");
    place.pool["resources"]["grok"] = second.clone();
    let folder = format!("CLAUDE_CONFIG_DIR={}", own.display());
    let words = second["command"].as_array_mut().unwrap();
    words.splice(0..0, [json!("env"), json!(folder)]);
    second["group"] = json!("spare");
    place.pool["resources"]["second"] = second;
    place.pool["actions"]["second"] = json!({"writer":"second"});
    place.says("claude", ANSWER);
    place.says("says", r#"{"loggedIn":true}"#);
    place.says("second/says", r#"{"loggedIn":false}"#);
    place.says("second/next", r#"{"loggedIn":true}"#);
    place
}

#[test]
fn the_ended_sign_in_of_one_plan_stops_no_other_plan_of_its_maker() {
    let mut place = two_plans();
    let said = place.cli(&["access", "--refresh"]);
    let here = &said["machines"]["local"];
    let first = &here["providers"]["claude"];
    assert_eq!(
        (&first["state"], &first["workers"]),
        (&json!("signed_in"), &json!(["grok"])),
        "{here}"
    );
    let second = &here["providers"]["claude:second"];
    assert_eq!(
        (&second["state"], &second["workers"]),
        (&json!("signed_out"), &json!(["second"])),
        "{here}"
    );
    place.says("claude", STOPPED);
    place.run("second");
    place.says("claude", ANSWER);
    let why = place.run("second").to_string();
    assert!(why.contains("nobody is signed in for second"), "{why}");
    let why = place
        .cli(&["doctor", "--json", "--live", "--all-in"])
        .to_string();
    let how = "nobody is signed in for second. `spool access --sign-in second` opens the sign-in";
    assert!(why.contains(how), "{why}");
    assert_eq!(place.calls(), 1);
    assert_eq!(place.run("grok")["status"], "verified");

    let entries = place.cli(&["inbox"])["entries"].take();
    let entries = entries.as_array().unwrap().iter();
    let asks: Vec<_> = entries.filter(|entry| entry["kind"] == "signin").collect();
    assert_eq!(asks.len(), 1, "{asks:?}");
    let ask = "Sign in to Claude Code (second) on this computer.";
    assert_eq!(asks[0]["ask"], ask);
    let id = asks[0]["id"].as_str().unwrap();
    let said = place.cli(&["inbox", "answer", id, "signin"]);
    assert_eq!(said["version"], 1, "{said}");
    assert!(!place.root().join("second/next").exists());
    assert_eq!(place.run("second")["status"], "verified");
}

#[test]
fn a_plan_whose_folder_nobody_names_here_is_not_the_first_one() {
    let mut place = two_plans();
    let mut second = place.pool["resources"]["grok"].clone();
    second["env"] = json!(["HOME", "CLAUDE_CONFIG_DIR"]);
    place.pool["resources"]["second"] = second;
    let why = place.run("second").to_string();
    assert!(
        why.contains("`CLAUDE_CONFIG_DIR` is not set where Spool runs"),
        "{why}"
    );
    assert_eq!(place.calls(), 0);
}

#[test]
fn a_later_folder_assignment_is_the_one_the_sign_in_opens() {
    let mut place = two_plans();
    let first = place.root().join("first-again");
    fs::create_dir(&first).unwrap();
    let words = place.pool["resources"]["second"]["command"]
        .as_array_mut()
        .unwrap();
    let earlier = format!("CLAUDE_CONFIG_DIR={}", first.display());
    words.insert(1, json!(earlier));
    fs::write(place.root().join("person"), "").unwrap();
    let said = place.cli(&["access", "--sign-in", "second"]);
    assert_eq!(said["state"], "signed_in", "{said}");
    assert!(!place.root().join("second/next").exists());
    assert!(!first.join("says").exists());
}

#[test]
fn a_sign_in_keeps_the_folder_the_command_already_names() {
    let mut place = two_plans();
    place.pool["resources"]["second"]["env"] = json!(["HOME", "CLAUDE_CONFIG_DIR"]);
    let said = place.cli(&["access", "--sign-in", "second"]);
    assert_eq!(said["tool"], "second", "{said}");
    assert!(!place.root().join("second/next").exists());
}

#[test]
fn a_worker_named_like_its_tool_still_signs_in_to_its_own_folder() {
    let mut place = Place::new();
    let root = place.root().to_owned();
    fs::create_dir(root.join("its home")).unwrap();
    place.pool["resources"]["grok"]["env"] = json!(["HOME", "PATH", "GROK_HOME"]);
    fs::write(root.join("signed-in"), "").unwrap();
    fs::write(root.join("person"), "").unwrap();
    let said = place.cli(&["access", "--sign-in", "grok"]);
    assert_eq!(said["tool"], "grok", "{said}");
    assert!(root.join("its home/signed-in").exists());
}

/// As `spool init` names them, a worker here is called like its tool.
#[test]
fn the_name_of_a_tool_means_the_first_account_of_the_computer_that_was_named() {
    let mut place = Place::new();
    place.pool["resources"]["spare"]["command"][4] = json!("grok");
    place.pool["resources"]["spare"]["host"] = json!("other");
    place.pool["resources"]["openai"]["host"] = json!("third");
    let said = place.cli(&["access", "--sign-in", "grok", "--host", "other"]);
    assert_eq!(said["host"], "other", "{said}");
    let there = fs::read_to_string(place.root().join("there")).unwrap();
    assert!(there.contains("grok login --device-auth"), "{there}");

    // Where nobody uses the tool, a person hears where its worker is.
    let said = place.cli(&["access", "--sign-in", "grok", "--host", "third"]);
    let why = "grok works on local. Add --host local";
    assert_eq!(said["error"], why, "{said}");

    // Here two accounts, and the one that is not the first has the worker called like the tool.
    let root = place.root().to_owned();
    fs::create_dir(root.join("its home")).unwrap();
    fs::write(root.join("person"), "").unwrap();
    let resources = place.pool["resources"].as_object_mut().unwrap();
    resources["spare"].as_object_mut().unwrap().remove("host");
    resources["grok"]["env"] = json!(["HOME", "PATH", "GROK_HOME"]);
    place.cli(&["access", "--refresh"]);
    let in_at = |folder: &str| root.join(folder).join("signed-in").exists();
    let said = place.cli(&["inbox", "answer", "signin-grok-local", "signin"]);
    assert_eq!(said["version"], 1, "{said}");
    assert!(in_at("") && !in_at("its home"));

    let doctor = place.cli(&["doctor", "--json", "--live", "--all-in"]);
    let how = "`spool access --sign-in grok:grok` opens the sign-in";
    assert!(doctor.to_string().contains(how), "{doctor}");
    let said = place.cli(&["inbox", "answer", "signin-grok-grok-local", "signin"]);
    assert_eq!(said["version"], 1, "{said}");
    assert!(in_at("its home"));
}

#[test]
fn each_organization_has_a_sign_in_of_its_own() {
    let mut place = Place::new();
    let worker = place.root().join("worker.py");
    for (id, name) in [("openai", "acme"), ("spare", "claude-console")] {
        let folder = place.root().join(name);
        fs::create_dir(&folder).unwrap();
        let said = r#"{"loggedIn":true,"authMethod":"claude.ai"}"#;
        fs::write(folder.join("says"), said).unwrap();
        let command = json!(["python3", "-I", "-S", worker, "claude", "--console", folder]);
        let mut resource = place.pool["resources"][id].clone();
        resource["command"] = command;
        place.pool["resources"][name] = resource;
        place.pool["actions"][name] = json!({"writer":name});
    }
    place.says("acme/says", r#"{"loggedIn":true,"authMethod":"console"}"#);
    let said = place.cli(&["access", "--refresh"]);
    let providers = &said["machines"]["local"]["providers"];
    let state = |name: &str| providers[format!("claude-console:{name}")]["state"].clone();
    assert_eq!(state("acme"), "signed_in", "{said}");
    assert_eq!(state("claude-console"), "signed_out", "{said}");

    let folders = |place: &Place| fs::read_to_string(place.root().join("folders")).unwrap();
    for name in ["claude-console", "acme"] {
        place.cli(&["access", "--sign-in", name]);
        let folder = place.root().join(name).display().to_string();
        assert_eq!(folders(&place).trim(), format!("{folder} {folder}"));
    }
    let resources = place.pool["resources"].as_object_mut().unwrap();
    let own = resources.remove("claude-console").unwrap();
    resources.insert("own".into(), own);
    let actions = place.pool["actions"].as_object_mut().unwrap();
    actions.remove("claude-console");
    let said = place.cli(&["access", "--sign-in", "claude-console"]);
    let each = "Say which one: --sign-in acme or --sign-in own";
    assert!(said["error"].as_str().unwrap().contains(each), "{said}");
}
