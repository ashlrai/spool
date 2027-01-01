//! A worker with apps gets its hands from the engine, and the run keeps what
//! was done with them.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Stdio},
};

// What an agent reads can be tested without an app. These two stand in for what
// the view takes from the rest of Spool.
#[allow(dead_code)]
#[path = "../src/hands/view.rs"]
mod view;

#[derive(Clone, Copy, PartialEq)]
pub enum Read {
    Short,
}

mod team {
    pub mod proposal {
        use std::cell::Cell;

        thread_local! {
            pub static CHECKS: Cell<usize> = const { Cell::new(0) };
        }

        pub fn visible(_: &str) -> bool {
            CHECKS.with(|n| n.set(n.get() + 1));
            true
        }
    }
}

#[allow(dead_code)]
#[derive(Default)]
pub struct Client {
    pub closed: std::sync::atomic::AtomicBool,
    pub cancelled: std::sync::Mutex<std::collections::BTreeSet<String>>,
}

#[allow(dead_code)]
pub struct Hands {
    pub client: Option<std::sync::Arc<Client>>,
    pub request: String,
}

impl Hands {
    pub fn apps(&self) -> anyhow::Result<Vec<String>> {
        Ok(vec!["build/Demo.app".into()])
    }

    pub fn late(&mut self) -> bool {
        false
    }

    pub fn leave(&mut self) {}

    pub fn call(&mut self, _: &Verb) -> anyhow::Result<(String, Option<std::path::PathBuf>)> {
        unreachable!()
    }
}

#[allow(dead_code)]
#[derive(serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(tag = "name", content = "arguments", rename_all = "lowercase")]
pub enum Verb {
    See { app: String },
}

pub fn app_name(listed: &str) -> &str {
    let file = listed.rsplit('/').next().unwrap_or(listed);
    file.strip_suffix(".app").unwrap_or(file)
}

static SCHEMA_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn verb_schema() -> Value {
    let _ = SCHEMA_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    json!(schemars::schema_for!(Verb))
}

#[allow(dead_code)]
#[path = "../src/hands/serve.rs"]
mod serve;

struct Counting;

thread_local! {
    static ALLOCS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

unsafe impl std::alloc::GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        ALLOCS.with(|n| n.set(n.get() + 1));
        unsafe { std::alloc::System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        unsafe { std::alloc::System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

// Stands in for an agent. It talks to the server it was given and keeps the
// answers for the test.
const WORKER: &str = r#"
import json, os, subprocess, sys
json.load(sys.stdin)
apps, said = os.environ.get("SPOOL_APPS"), None
if apps:
    asks = [("initialize", dict(protocolVersion="2025-11-25")), ("tools/list", {}),
            ("tools/call", dict(name="open", arguments=dict(app="Demo")))]
    pipe = dict(stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, bufsize=1)
    with subprocess.Popen([*json.loads(apps), "--in", os.getcwd(), "serve"], **pipe) as server:
        said = []
        for i, (method, params) in enumerate(asks):
            print(json.dumps(dict(jsonrpc="2.0", id=i, method=method, params=params)), file=server.stdin)
            said.append(json.loads(server.stdout.readline())["result"])
with open(sys.argv[1], "w") as out:
    json.dump(said, out)
print(json.dumps(dict(brief="done", edits=dict(code="fixed"))))
"#;

struct Project(tempfile::TempDir);

impl Project {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("worker.py"), WORKER).unwrap();
        fs::write(root.join("code"), "broken").unwrap();
        let mut worker = json!({"group":"g","units":1,"context_bytes":8192,
            "command":["python3","-I","-S",root.join("worker.py"),root.join("said")]});
        let plain = worker.clone();
        worker["apps"] = json!(["build/Demo.app", "/Applications/Notes.app"]);
        let pool = json!({"version":1,"default":"maker",
            "groups":{"g":{"billing":"local","slots":1,"limit":9}},
            "resources":{"maker":worker,"plain":plain},
            "actions":{"maker":{"writer":"maker"},"plain":{"writer":"plain"}}});
        let mission = json!({"version":1,"root":".","files":["code"],"writable":["code"],
            "goal":"Repair","family":"test","budget":1,"timeout_ms":20000,
            "verify":["python3","-c","assert open('code').read() == 'fixed'"]});
        fs::write(root.join("pool.json"), pool.to_string()).unwrap();
        fs::write(root.join("m.json"), mission.to_string()).unwrap();
        Project(dir)
    }

    fn path(&self) -> &Path {
        self.0.path()
    }

    /// Exit code, answer and complaint.
    fn spool(&self, args: &[&str]) -> (i32, String, String) {
        let mut command = Command::new(env!("CARGO_BIN_EXE_spool"));
        let out = command
            .current_dir(self.path())
            .env("HOME", self.path())
            .env("XDG_CONFIG_HOME", self.path().join("config"))
            .env_remove("SPOOL_WORKER")
            .args(args)
            .output()
            .unwrap();
        let text = |bytes| String::from_utf8(bytes).unwrap();
        (
            out.status.code().unwrap(),
            text(out.stdout),
            text(out.stderr),
        )
    }

    fn json(&self, args: &[&str]) -> Value {
        let (code, answer, why) = self.spool(args);
        assert_eq!(code, 0, "{args:?} {answer} {why}");
        serde_json::from_str(&answer).unwrap()
    }

    /// What the agent heard from its server in this run.
    fn run(&self, worker: &str) -> Value {
        let result = self.json(&["run", "m.json", "--id", worker, "--action", worker]);
        assert_eq!(result["status"], "verified");
        serde_json::from_slice(&fs::read(self.path().join("said")).unwrap()).unwrap()
    }
}

#[test]
fn only_a_worker_with_apps_gets_tools_and_the_run_keeps_what_it_did() {
    let project = Project::new();
    let said = project.run("maker");
    let apps = &said[1]["tools"][0]["inputSchema"]["properties"]["app"]["enum"];
    assert_eq!(*apps, json!(["Demo", "Notes"]));
    assert_eq!(said[2]["isError"], true);
    let why = said[2]["content"][0]["text"].as_str().unwrap();
    assert!(why.contains("Build build/Demo.app first"), "{why}");

    let (_, trace, _) = project.spool(&["trace", "maker"]);
    let events: Vec<Value> = trace
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let at = |name: &str| events.iter().position(|e| e["event"] == name).expect(name);
    assert!(at("dispatch") < at("hands") && at("hands") > 0);
    let detail = &events[at("hands")]["detail"];
    assert_eq!(
        *detail,
        json!({"worker":"maker","did":"open","app":"Demo","failed":detail["failed"]})
    );

    assert_eq!(project.run("plain"), Value::Null);
    let (_, trace, _) = project.spool(&["trace", "plain"]);
    assert!(!trace.contains("hands"));
}

#[test]
fn the_operator_sees_who_may_use_what_and_stops_all_of_it() {
    let project = Project::new();
    let status = project.json(&["hands", "status"]);
    assert_eq!(status["stopped"], false);
    assert_eq!(
        status["workers"],
        json!({"maker":["build/Demo.app","/Applications/Notes.app"]})
    );

    // It counts for every project, because all of them use the same screen.
    let (root, other) = (project.path(), project.path().join("other"));
    fs::create_dir(&other).unwrap();
    fs::copy(root.join("pool.json"), other.join("pool.json")).unwrap();
    let other = |args: &[&str]| project.json(&[&["--pool", "other/pool.json"], args].concat());
    assert_eq!(other(&["hands", "stop"])["stopped"], true);
    assert_eq!(project.json(&["hands", "status"])["stopped"], true);
    for stopped in [other(&["activity"]), project.json(&["activity"])] {
        assert_eq!(stopped["hands_stopped"], true);
    }
    let said = project.run("maker");
    let why = said[2]["content"][0]["text"].as_str().unwrap();
    assert!(why.contains("The operator stopped all hands"), "{why}");

    // An agent can stop it too, and only a person allows it again.
    let agent = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(root)
            .env("HOME", root)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("SPOOL_WORKER", "1")
            .args(args)
            .output()
            .unwrap()
    };
    let out = agent(&["hands", "resume"]);
    let why = String::from_utf8(out.stderr).unwrap();
    assert!(!out.status.success());
    assert!(
        why.contains("cannot allow apps again for a person"),
        "{why}"
    );
    assert_eq!(project.json(&["hands", "status"])["stopped"], true);
    assert!(agent(&["hands", "stop"]).status.success());

    assert_eq!(project.json(&["hands", "resume"])["stopped"], false);
    assert_eq!(project.json(&["hands", "resume"])["stopped"], false);
    assert_eq!(other(&["activity"])["hands_stopped"], false);
}

#[test]
fn hands_status_leaves_out_disabled_workers() {
    let project = Project::new();
    let pool = project.path().join("pool.json");
    let mut edited: Value = serde_json::from_slice(&fs::read(&pool).unwrap()).unwrap();
    edited["resources"]["maker"]["disabled"] = json!(true);
    fs::write(&pool, edited.to_string()).unwrap();
    let status = project.json(&["hands", "status"]);
    assert_eq!(status["workers"], json!({}));
}

#[test]
fn a_disabled_worker_may_not_use_apps() {
    let project = Project::new();
    let pool = project.path().join("pool.json");
    let mut command = Command::new(env!("CARGO_BIN_EXE_spool"));
    let mut server = command
        .current_dir(project.path())
        .env("HOME", project.path())
        .env("XDG_CONFIG_HOME", project.path().join("config"))
        .args(["hands", "--worker", "maker", "serve"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let initialize = json!({"jsonrpc":"2.0","id":1,"method":"initialize",
        "params":{"protocolVersion":"2026-07-28"}});
    let mut input = server.stdin.take().unwrap();
    writeln!(input, "{initialize}").unwrap();
    let mut output = BufReader::new(server.stdout.take().unwrap());
    let mut first = String::new();
    output.read_line(&mut first).unwrap();
    assert!(serde_json::from_str::<Value>(&first).unwrap()["result"].is_object());

    let mut edited: Value = serde_json::from_slice(&fs::read(&pool).unwrap()).unwrap();
    edited["resources"]["maker"]["disabled"] = json!(true);
    fs::write(&pool, edited.to_string()).unwrap();

    let (code, answer, why) = project.spool(&["hands", "--worker", "maker", "see", "Mail"]);
    assert_eq!((code, answer.as_str()), (2, ""));
    assert_eq!(
        why,
        "worker maker is disabled. Run spool hands status to see who may use apps.\n"
    );

    let list = json!({"jsonrpc":"2.0","id":2,"method":"tools/list"});
    let see = json!({"jsonrpc":"2.0","id":3,"method":"tools/call",
        "params":{"name":"see","arguments":{"app":"Mail"}}});
    writeln!(input, "{list}\n{see}").unwrap();
    let mut listed = String::new();
    output.read_line(&mut listed).unwrap();
    let mut called = String::new();
    output.read_line(&mut called).unwrap();
    drop(input);
    assert!(server.wait().unwrap().success());

    let listed: Value = serde_json::from_str(&listed).unwrap();
    assert_eq!(listed["id"], 2);
    assert_eq!(listed["error"]["code"], -32603);
    assert!(
        listed["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("worker maker is disabled")),
        "{listed}"
    );

    let called: Value = serde_json::from_str(&called).unwrap();
    assert_eq!(called["id"], 3);
    assert_eq!(called["result"]["isError"], true);
    assert!(
        called["result"]["content"][0]["text"]
            .as_str()
            .is_some_and(|m| m.contains("worker maker is disabled")),
        "{called}"
    );
}

#[test]
fn stopping_and_resuming_read_the_pool_zero_times() {
    let project = Project::new();
    fs::write(project.path().join("pool.json"), "{").unwrap();
    let stop = &["hands", "stop"][..];
    let resume = &["hands", "resume"][..];
    for (args, stopped) in [(stop, true), (resume, false)] {
        let answer = project.json(args);
        assert_eq!(answer["stopped"], json!(stopped));
        assert!(answer.get("workers").is_none(), "{answer}");
    }
}

#[test]
fn a_peer_reports_its_own_readiness_and_only_its_enabled_workers() {
    let project = Project::new();
    let root = project.path();
    let file = root.join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let mut peer = pool["resources"]["maker"].clone();
    peer["host"] = json!("desk.invalid");
    peer["apps"] = json!(["/Applications/Preview.app"]);
    pool["resources"]["peer"] = peer.clone();
    peer["disabled"] = json!(true);
    pool["resources"]["off"] = peer.clone();
    peer["host"] = json!("off.invalid");
    pool["resources"]["other"] = peer;
    fs::write(file, pool.to_string()).unwrap();
    let ssh = root.join("ssh");
    fs::write(
        &ssh,
        r#"#!/bin/sh
set -eu
printf '%s\n' "$@" > "$HOME/args"
if read -r input; then exit 2; fi
test -z "${FIXTURE_PRIVATE:-}"
if test -f "$HOME/unavailable"; then exit 255; fi
cat "$HOME/receipt"
"#,
    )
    .unwrap();
    fs::set_permissions(ssh, fs::Permissions::from_mode(0o700)).unwrap();
    let path = env::join_paths(
        [root.to_owned()]
            .into_iter()
            .chain(env::split_paths(&env::var_os("PATH").unwrap_or_default())),
    )
    .unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(root)
            .env("HOME", root)
            .env("XDG_CONFIG_HOME", root.join("local-config"))
            .env("PATH", &path)
            .env("FIXTURE_PRIVATE", "not shared")
            .args(args)
            .output()
            .unwrap()
    };
    let denied = |args: &[&str], message: &str| {
        let out = run(args);
        assert!(!out.status.success());
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(error.contains(message), "{error}");
    };
    for host in ["missing.invalid", "off.invalid"] {
        denied(&["hands", "status", "--host", host], "enabled SSH alias");
    }
    denied(
        &["hands", "status", "--host", "user@desk.invalid"],
        "use an SSH config alias",
    );
    denied(
        &["hands", "resume", "--host", "desk.invalid"],
        "unexpected argument",
    );
    assert!(!root.join("args").exists());
    fs::write(
        root.join("receipt"),
        r#"{"version":1,"stopped":true,"macos":"ready"}"#,
    )
    .unwrap();
    let out = run(&["hands", "status", "--host", "desk.invalid"]);
    assert!(out.status.success(), "{:?}", out);
    let answer: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        answer,
        json!({"version":1,"host":"desk.invalid","stopped":true,"macos":"ready",
            "workers":{"peer":["/Applications/Preview.app"]}})
    );
    // Its shell can greet before that.
    let receipt = fs::read_to_string(root.join("receipt")).unwrap();
    fs::write(root.join("receipt"), format!("Welcome\n{receipt}")).unwrap();
    let greeted = run(&["hands", "status", "--host", "desk.invalid"]);
    assert_eq!(greeted.stdout, out.stdout, "{greeted:?}");
    let args = fs::read_to_string(root.join("args")).unwrap();
    let args: Vec<_> = args.lines().collect();
    for flag in [
        "-oBatchMode=yes",
        "-oStrictHostKeyChecking=yes",
        "-oForwardAgent=no",
        "-oForwardX11=no",
        "-oClearAllForwardings=yes",
        "-oPermitLocalCommand=no",
    ] {
        assert!(args.contains(&flag));
    }
    assert!(args.ends_with(&[
        "--",
        "desk.invalid",
        r#"exec "$HOME/.local/bin/spool" --json hands status --computer-only"#,
    ]));
    assert_eq!(project.json(&["hands", "status"])["stopped"], false);
    fs::write(root.join("receipt"), "").unwrap();
    denied(
        &["hands", "status", "--host", "desk.invalid"],
        "Expected a Hands status from the peer",
    );
    fs::write(
        root.join("receipt"),
        r#"{"version":2,"stopped":true,"macos":"ready"}"#,
    )
    .unwrap();
    denied(
        &["hands", "status", "--host", "desk.invalid"],
        "Invalid Hands status from the peer",
    );
    fs::write(root.join("unavailable"), "").unwrap();
    denied(
        &["hands", "status", "--host", "desk.invalid"],
        "Could not check Hands on desk.invalid",
    );
}

#[test]
fn computer_only_status_needs_no_pool_and_reports_no_workers() {
    let project = Project::new();
    project.json(&["hands", "stop"]);
    let status = project.json(&[
        "--pool",
        "missing.json",
        "hands",
        "status",
        "--computer-only",
    ]);
    assert_eq!(status["version"], 1);
    assert_eq!(status["stopped"], true);
    assert!(status["macos"].as_str().is_some_and(|s| !s.is_empty()));
    assert!(status.get("workers").is_none());
}

#[test]
fn hands_status_with_host_refuses_worker_run_and_folder_options() {
    let project = Project::new();
    for args in [
        &[
            "hands",
            "--worker",
            "maker",
            "status",
            "--host",
            "desk.invalid",
        ][..],
        &["hands", "--run", "r1", "status", "--host", "desk.invalid"][..],
        &["hands", "--in", ".", "status", "--host", "desk.invalid"][..],
        &["hands", "--shared", ".", "status", "--host", "desk.invalid"][..],
        &[
            "hands",
            "--through",
            ".",
            "status",
            "--host",
            "desk.invalid",
        ][..],
    ] {
        let (code, _, why) = project.spool(args);
        assert_ne!(code, 0, "{args:?}");
        assert!(
            why.contains("--host does not take worker, run or folder options"),
            "{args:?}: {why}"
        );
    }
}

#[test]
fn the_operator_can_stop_only_the_named_peer_without_a_peer_pool() {
    let project = Project::new();
    let root = project.path();
    let pool_file = root.join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&pool_file).unwrap()).unwrap();
    let mut peer = pool["resources"]["plain"].clone();
    peer["host"] = json!("desk.invalid");
    pool["resources"]["peer"] = peer.clone();
    peer["host"] = json!("off.invalid");
    peer["disabled"] = json!(true);
    pool["resources"]["off"] = peer;
    fs::write(pool_file, pool.to_string()).unwrap();

    let remote = root.join("remote");
    fs::create_dir_all(remote.join(".local/bin")).unwrap();
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_spool"), remote.join(".local/bin/spool"))
        .unwrap();
    let ssh = root.join("ssh");
    fs::write(
        &ssh,
        r#"#!/bin/sh
set -eu
touch "$HOME/connected"
if read -r input; then exit 2; fi
if test -f "$HOME/unavailable"; then exit 255; fi
if test -f "$HOME/reply"; then exec cat "$HOME/reply"; fi
while test "$1" != --; do shift; done
shift
test "$1" = desk.invalid
shift
test "$#" = 1
case "$1" in
  'exec "$HOME/.local/bin/spool" --json hands stop --computer-only'|\
  'exec "$HOME/.local/bin/spool" --json hands status --computer-only') ;;
  *) exit 2 ;;
esac
cd "$HOME/remote"
exec env -i "HOME=$PWD" "PATH=$PATH" /bin/sh -c "$1"
"#,
    )
    .unwrap();
    fs::set_permissions(ssh, fs::Permissions::from_mode(0o700)).unwrap();
    let path = env::join_paths(
        [root.to_owned()]
            .into_iter()
            .chain(env::split_paths(&env::var_os("PATH").unwrap_or_default())),
    )
    .unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(root)
            .env("HOME", root)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("PATH", &path)
            .args(args)
            .output()
            .unwrap()
    };
    let answer = |args: &[&str]| {
        let out = run(args);
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let denied = |args: &[&str], message: &str| {
        let out = run(args);
        assert!(!out.status.success());
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(error.contains(message), "{error}");
    };
    for host in ["missing.invalid", "off.invalid"] {
        denied(&["hands", "stop", "--host", host], "enabled SSH alias");
    }
    denied(
        &["hands", "stop", "--host", "me@desk.invalid"],
        "use an SSH config alias",
    );
    denied(
        &["hands", "--through", ".", "stop", "--host", "desk.invalid"],
        "--host does not take worker, run or folder options",
    );
    denied(
        &["hands", "resume", "--host", "desk.invalid"],
        "unexpected argument",
    );
    assert!(!root.join("connected").exists());
    let stop = ["hands", "stop", "--host", "desk.invalid"];
    let status = ["hands", "status", "--host", "desk.invalid"];
    let marker = remote.join(".config/spool/hands.stop");
    assert_eq!(answer(&status)["stopped"], false);
    assert_eq!(
        answer(&stop),
        json!({"version":1,"host":"desk.invalid","stopped":true})
    );
    assert!(marker.is_file());
    assert_eq!(answer(&status)["stopped"], true);
    assert_eq!(answer(&["hands", "status"])["stopped"], false);

    fs::write(&marker, "existing marker").unwrap();
    assert_eq!(answer(&stop)["stopped"], true);
    assert_eq!(fs::read_to_string(marker).unwrap(), "existing marker");
    for reply in ["", r#"{"version":1,"stopped":false}"#] {
        fs::write(root.join("reply"), reply).unwrap();
        denied(
            &stop,
            "Could not confirm that Hands stopped on desk.invalid. Check it with spool hands status --host desk.invalid.",
        );
    }
    fs::write(root.join("unavailable"), "").unwrap();
    denied(&stop, "Could not confirm that Hands stopped");
}

/// The service of the system does not know what a terminal has as its XDG_CONFIG_HOME.
#[test]
fn a_stop_holds_for_every_program_of_the_person_and_needs_no_factory() {
    let project = Project::new();
    let elsewhere = tempfile::tempdir().unwrap();
    let spool = |config: Option<&str>, factory: bool, args: &[&str]| {
        let mut spool = Command::new(env!("CARGO_BIN_EXE_spool"));
        spool.env("HOME", project.path()).args(args);
        spool.env_remove("SPOOL_WORKER");
        match config {
            Some(name) => spool.env("XDG_CONFIG_HOME", project.path().join(name)),
            None => spool.env_remove("XDG_CONFIG_HOME"),
        };
        spool.current_dir(if factory {
            project.path()
        } else {
            elsewhere.path()
        });
        let out = spool.output().unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let places = [None, Some("mine")];
    let stopped = || {
        places.map(|config| {
            let own = spool(config, true, &["hands", "status"])["stopped"] == true;
            let shown = spool(config, true, &["activity"])["hands_stopped"] == true;
            assert_eq!(own, shown);
            own
        })
    };
    assert_eq!(stopped(), [false, false]);
    for from in places {
        for back in places {
            assert_eq!(spool(from, false, &["hands", "stop"])["stopped"], true);
            assert_eq!(stopped(), [true, true], "from {from:?}");
            assert_eq!(spool(back, false, &["hands", "resume"])["stopped"], false);
            assert_eq!(stopped(), [false, false], "from {from:?} back {back:?}");
        }
    }

    // An older Spool left its stop where this terminal keeps its settings.
    let old = project.path().join("mine/spool/hands.stop");
    let mine = places[1];
    // One that still runs, or that somebody went back to, looks only there.
    spool(mine, false, &["hands", "stop"]);
    assert!(old.is_file());
    spool(mine, false, &["hands", "resume"]);
    assert!(!old.exists());
    fs::create_dir_all(old.parent().unwrap()).unwrap();
    fs::write(&old, "").unwrap();
    assert_eq!(stopped(), [false, true]);
    assert_eq!(spool(mine, false, &["hands", "resume"])["stopped"], false);
    assert!(!old.exists());
}

/// The same for the sessions outside Spool, which a person can turn off in a terminal.
#[test]
fn outside_is_off_for_every_program_of_the_person() {
    let home = tempfile::tempdir().unwrap();
    let on = |config: bool, args: &[&str]| {
        let mut spool = Command::new(env!("CARGO_BIN_EXE_spool"));
        spool.current_dir(home.path()).env_clear();
        spool.env("HOME", home.path()).arg("outside").args(args);
        if config {
            spool.env("XDG_CONFIG_HOME", home.path().join("mine"));
        }
        let out = spool.output().unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        let said: Value = serde_json::from_slice(&out.stdout).unwrap();
        said["on"] == true
    };
    for (from, back) in [(true, false), (false, true), (true, true)] {
        assert!(!on(from, &["--off"]));
        assert_eq!([on(true, &[]), on(false, &[])], [false, false]);
        assert!(on(back, &["--on"]));
        assert_eq!([on(true, &[]), on(false, &[])], [true, true]);
    }

    // An older Spool left it where this terminal keeps its settings.
    let old = home.path().join("mine/spool");
    fs::create_dir_all(&old).unwrap();
    fs::write(old.join("outside.json"), r#"{"off":true}"#).unwrap();
    assert!(!on(true, &[]));
    assert!(on(true, &["--on"]));
    assert!(on(true, &[]));
}

/// Spool reads pages in the browser of the person by itself, and the names in an app.
#[test]
fn a_stop_also_holds_for_what_spool_reads_there_itself() {
    let project = Project::new();
    let reads = [
        &["browser", "grok", "--refresh"][..],
        &["browser", "grants", "openai", "--refresh"],
        &["offers", "--refresh"],
        &["team", "sync", "--grok-bot"],
    ];
    project.spool(&["team", "init"]);
    project.json(&["hands", "stop"]);
    for args in reads {
        let (code, answer, why) = project.spool(args);
        assert_ne!(code, 0, "{args:?} {answer}");
        assert!(why.contains("spool hands resume"), "{args:?} {why}");
    }
}

#[test]
fn a_request_that_is_too_long_gets_one_answer() {
    let project = Project::new();
    let mut command = Command::new(env!("CARGO_BIN_EXE_spool"));
    let mut server = command
        .current_dir(project.path())
        .env("HOME", project.path())
        .env("XDG_CONFIG_HOME", project.path().join("config"))
        .args(["hands", "--worker", "maker", "serve"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let long = "x".repeat(5 << 19);
    let long = json!({"jsonrpc":"2.0","id":1,"method":"ping","params":long});
    let short = json!({"jsonrpc":"2.0","id":2,"method":"ping"});
    let mut input = server.stdin.take().unwrap();
    input
        .write_all(format!("{long}\n{short}\n").as_bytes())
        .unwrap();
    drop(input);
    let out = server.wait_with_output().unwrap();
    assert!(out.status.success());
    let said = String::from_utf8(out.stdout).unwrap();
    let said: Vec<Value> = said
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(said.len(), 2, "{said:?}");
    assert_eq!(said[0]["error"]["code"], -32700);
    assert_eq!(said[1], json!({"jsonrpc":"2.0","id":2,"result":{}}));
}

#[test]
fn tools_list_reports_a_pool_that_became_unreadable() {
    let project = Project::new();
    let mut command = Command::new(env!("CARGO_BIN_EXE_spool"));
    let mut server = command
        .current_dir(project.path())
        .env("HOME", project.path())
        .env("XDG_CONFIG_HOME", project.path().join("config"))
        .args(["hands", "--worker", "maker", "serve"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let initialize = json!({"jsonrpc":"2.0","id":1,"method":"initialize",
        "params":{"protocolVersion":"2026-07-28"}});
    let list = json!({"jsonrpc":"2.0","id":2,"method":"tools/list"});
    let mut input = server.stdin.take().unwrap();
    writeln!(input, "{initialize}").unwrap();
    let mut output = BufReader::new(server.stdout.take().unwrap());
    let mut first = String::new();
    output.read_line(&mut first).unwrap();
    assert!(serde_json::from_str::<Value>(&first).unwrap()["result"].is_object());

    fs::write(project.path().join("pool.json"), "{").unwrap();
    writeln!(input, "{list}").unwrap();
    drop(input);
    let mut second = String::new();
    output.read_line(&mut second).unwrap();
    assert!(server.wait().unwrap().success());
    let answer: Value = serde_json::from_str(&second).unwrap();
    assert_eq!(answer["id"], 2);
    assert_eq!(answer["error"]["code"], -32603);
    assert!(
        answer["error"]["message"]
            .as_str()
            .is_some_and(|m| !m.is_empty()),
        "{answer}"
    );
}

#[test]
fn the_newest_supported_protocol_version_is_accepted() {
    let project = Project::new();
    let mut command = Command::new(env!("CARGO_BIN_EXE_spool"));
    let mut server = command
        .current_dir(project.path())
        .env("HOME", project.path())
        .env("XDG_CONFIG_HOME", project.path().join("config"))
        .args(["hands", "--worker", "maker", "serve"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let initialize = json!({"jsonrpc":"2.0","id":1,"method":"initialize",
        "params":{"protocolVersion":"2026-07-28"}});
    let mut input = server.stdin.take().unwrap();
    writeln!(input, "{initialize}").unwrap();
    drop(input);
    let out = server.wait_with_output().unwrap();
    assert!(out.status.success());
    let said = String::from_utf8(out.stdout).unwrap();
    let said: Value = serde_json::from_str(&said).unwrap();
    assert_eq!(said["result"]["protocolVersion"], "2026-07-28");
}

#[test]
fn an_older_protocol_version_that_was_negotiated_is_accepted() {
    let project = Project::new();
    let mut command = Command::new(env!("CARGO_BIN_EXE_spool"));
    let mut server = command
        .current_dir(project.path())
        .env("HOME", project.path())
        .env("XDG_CONFIG_HOME", project.path().join("config"))
        .args(["hands", "--worker", "maker", "serve"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let initialize = json!({"jsonrpc":"2.0","id":1,"method":"initialize",
        "params":{"protocolVersion":"2025-11-25"}});
    let ping = json!({"jsonrpc":"2.0","id":2,"method":"ping",
        "params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2025-11-25"}}});
    let mut input = server.stdin.take().unwrap();
    writeln!(input, "{initialize}\n{ping}").unwrap();
    drop(input);
    let out = server.wait_with_output().unwrap();
    assert!(out.status.success());
    let said = String::from_utf8(out.stdout).unwrap();
    let said: Vec<Value> = said
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(said.len(), 2, "{said:?}");
    assert_eq!(said[0]["result"]["protocolVersion"], "2025-11-25");
    assert_eq!(said[1]["error"], Value::Null);
    assert!(said[1]["result"].is_object());
}

#[test]
fn twelve_tool_listings_build_the_schema_once() {
    use std::sync::atomic::Ordering::Relaxed;

    SCHEMA_CALLS.store(0, Relaxed);
    for _ in 0..12 {
        assert_eq!(serve::tools(&["Demo"])[0]["name"], "see");
    }
    assert_eq!(SCHEMA_CALLS.load(Relaxed), 1);
}

#[test]
fn long_app_lists_are_named_on_demand_not_repeated_in_every_schema() {
    let project = Project::new();
    let names: Vec<String> = (0..32)
        .map(|i| format!("{i:02}-{}", "x".repeat(900)))
        .collect();
    let apps: Vec<_> = names
        .iter()
        .map(|name| format!("build/{name}.app"))
        .collect();
    let pool = project.path().join("pool.json");
    let mut edited: Value = serde_json::from_slice(&fs::read(&pool).unwrap()).unwrap();
    edited["resources"]["maker"]["apps"] = json!(apps);
    fs::write(&pool, edited.to_string()).unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_spool"));
    let mut server = command
        .current_dir(project.path())
        .env("HOME", project.path())
        .env("XDG_CONFIG_HOME", project.path().join("config"))
        .args(["hands", "--worker", "maker", "serve"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let initialize = json!({"jsonrpc":"2.0","id":1,"method":"initialize",
        "params":{"protocolVersion":"2026-07-28"}});
    let list = json!({"jsonrpc":"2.0","id":2,"method":"tools/list"});
    let ask = json!({"jsonrpc":"2.0","id":3,"method":"tools/call",
        "params":{"name":"apps","arguments":{}}});
    let mut input = server.stdin.take().unwrap();
    writeln!(input, "{initialize}\n{list}\n{ask}").unwrap();
    drop(input);
    let out = server.wait_with_output().unwrap();
    assert!(out.status.success());
    let said = String::from_utf8(out.stdout).unwrap();
    let said: Vec<Value> = said
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(said.len(), 3, "{said:?}");
    let offered = said[1]["result"]["tools"].as_array().unwrap();
    assert!(offered.iter().any(|tool| tool["name"] == "apps"));
    let tools = serde_json::to_string(offered).unwrap();
    assert!(tools.len() < 20_000, "{} bytes", tools.len());
    assert!(!tools.contains(&"x".repeat(900)), "{tools}");
    let answered = said[2]["result"]["content"][0]["text"].as_str().unwrap();
    assert_eq!(answered, json!(names).to_string());
}

#[test]
fn a_mistyped_app_does_not_repeat_a_long_list() {
    let project = Project::new();
    let apps: Vec<_> = (0..32)
        .map(|i| format!("build/{i:02}-{}.app", "x".repeat(900)))
        .collect();
    let pool = project.path().join("pool.json");
    let mut edited: Value = serde_json::from_slice(&fs::read(&pool).unwrap()).unwrap();
    edited["resources"]["maker"]["apps"] = json!(apps);
    fs::write(&pool, edited.to_string()).unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_spool"));
    let mut server = command
        .current_dir(project.path())
        .env("HOME", project.path())
        .env("XDG_CONFIG_HOME", project.path().join("config"))
        .args(["hands", "--worker", "maker", "serve"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let see = json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
        "params":{"name":"see","arguments":{"app":"Mail"}}});
    let mut input = server.stdin.take().unwrap();
    writeln!(input, "{see}").unwrap();
    // Closing the input would end the call, so read its answer first.
    let mut output = BufReader::new(server.stdout.take().unwrap());
    let mut said = String::new();
    output.read_line(&mut said).unwrap();
    drop(input);
    assert!(server.wait().unwrap().success());
    let said: Value = serde_json::from_str(&said).unwrap();
    let why = said["result"]["content"][0]["text"].as_str().unwrap();
    assert!(why.len() < 100, "{} bytes", why.len());
    assert_eq!(
        why,
        "\"Mail\" is not one of your apps. The apps tool names them."
    );

    let see = ["hands", "--worker", "maker", "see", "Mail"];
    let (code, answer, why) = project.spool(&see);
    assert_eq!((code, answer.as_str()), (2, ""));
    assert!(why.len() < 100, "{} bytes", why.len());
    assert!(!why.contains(&"x".repeat(900)), "{why}");
    assert_eq!(
        why,
        "\"Mail\" is not one of your apps. Run spool hands status to see them.\n"
    );
}

#[test]
fn a_request_that_was_cancelled_before_its_turn_costs_nothing() {
    let project = Project::new();
    let mut command = Command::new(env!("CARGO_BIN_EXE_spool"));
    let mut server = command
        .current_dir(project.path())
        .env("HOME", project.path())
        .env("XDG_CONFIG_HOME", project.path().join("config"))
        .args(["hands", "--worker", "maker", "serve"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = server.stdin.take().unwrap();
    // The server hears of each cancellation before the turn of its request.
    for id in 1..10 {
        let cancel = json!({"jsonrpc":"2.0","method":"notifications/cancelled",
            "params":{"requestId":id}});
        let see = json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
            "params":{"name":"see","arguments":{"app":"Demo"}}});
        writeln!(input, "{cancel}\n{see}").unwrap();
    }
    let ping = json!({"jsonrpc":"2.0","id":10,"method":"ping"});
    writeln!(input, "{ping}").unwrap();
    drop(input);
    let out = server.wait_with_output().unwrap();
    assert!(out.status.success());
    let said = String::from_utf8(out.stdout).unwrap();
    assert_eq!(said.lines().count(), 1, "{said}");
    let said: Value = serde_json::from_str(&said).unwrap();
    assert_eq!(said, json!({"jsonrpc":"2.0","id":10,"result":{}}));
    let mut find = Command::new("find");
    let found = find
        .arg(project.path())
        .args(["-name", "hands.jsonl"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(found.stdout).unwrap(), "");
}

#[test]
fn an_interrupted_write_hides_no_other_action() {
    let project = Project::new();
    project.run("maker");
    let mut find = Command::new("find");
    let found = find
        .arg(project.path())
        .args(["-name", "hands.jsonl"])
        .output()
        .unwrap();
    let found = String::from_utf8(found.stdout).unwrap();
    let mut record = fs::File::options().append(true).open(found.trim()).unwrap();
    // It ends in the middle of a character.
    record
        .write_all(b"{\"at\":1,\"event\":\"hands\",\"detail\":{\"app\":\"Caf\xc3")
        .unwrap();
    drop(record);
    let see = [
        "hands", "--worker", "maker", "--run", "maker", "see", "Mail",
    ];
    let (_, _, why) = project.spool(&see);
    assert!(why.contains("is not one of your apps"), "{why}");

    let (_, trace, _) = project.spool(&["trace", "maker"]);
    let events = trace
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap());
    let did: Vec<_> = events
        .filter(|e| e["event"] == "hands")
        .map(|e| e["detail"]["did"].clone())
        .collect();
    assert_eq!(did, ["open", "see"], "{trace}");
}

#[test]
fn an_interrupted_write_never_becomes_an_action_that_happened() {
    let project = Project::new();
    project.run("maker");
    let record = project.path().join(".spool/runs/maker/hands.jsonl");
    let fake = json!({"at":1,"event":"hands",
        "detail":{"worker":"maker","did":"press","app":"Demo"}});
    let mut log = fs::File::options().append(true).open(&record).unwrap();
    log.write_all(fake.to_string().as_bytes()).unwrap();
    drop(log);

    let did = || {
        let (_, trace, _) = project.spool(&["trace", "maker"]);
        trace
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .filter(|e| e["event"] == "hands")
            .map(|e| e["detail"]["did"].clone())
            .collect::<Vec<_>>()
    };
    let before = did();
    assert_eq!(before, ["open"], "{before:?}");
    let see = [
        "hands", "--worker", "maker", "--run", "maker", "see", "Mail",
    ];
    let (_, _, why) = project.spool(&see);
    assert!(why.contains("is not one of your apps"), "{why}");
    let after = did();
    assert_eq!(after, ["open", "see"], "{after:?}");
}

#[test]
fn a_run_name_cannot_send_the_record_outside_the_runs_folder() {
    let project = Project::new();
    for run in ["..", "../shared", "../../escape"] {
        let see = ["hands", "--worker", "maker", "--run", run, "see", "Mail"];
        let (code, _, why) = project.spool(&see);
        assert_eq!(code, 2, "{run}: {why}");
        assert!(
            why.contains("run names must be single folder names"),
            "{run}: {why}"
        );
    }
    assert!(!project.path().join(".spool/runs/hands.jsonl").exists());
    assert!(!project.path().join(".spool/hands.jsonl").exists());
    assert!(!project.path().join(".spool/shared/hands.jsonl").exists());
    assert!(!project.path().join("escape/hands.jsonl").exists());
}

#[test]
fn a_refusal_on_the_command_line_is_plain_text() {
    let project = Project::new();
    let see = |worker: &str| project.spool(&["hands", "--worker", worker, "see", "Mail"]);
    let (code, answer, why) = see("maker");
    assert_eq!((code, answer.as_str()), (2, ""));
    assert_eq!(why, "\"Mail\" is not one of your apps: Demo, Notes\n");
    assert!(
        see("plain")
            .2
            .starts_with("This worker may not use any app.")
    );
    // A mistyped name leads to the list of those that work.
    assert_eq!(
        see("nobody").2,
        "unknown worker nobody. Run spool hands status to see who may use apps.\n"
    );
}

#[test]
fn an_unusable_copy_folder_names_the_option_and_the_fix() {
    let project = Project::new();
    let open = [
        "hands", "--worker", "maker", "--in", "missing", "open", "Demo",
    ];
    let (code, answer, why) = project.spool(&open);
    assert_eq!((code, answer.as_str()), (2, ""));
    assert!(
        why.starts_with(
            "--in missing cannot be used. Pass an existing folder where the agent builds its apps."
        ),
        "{why}"
    );
}

#[test]
fn a_file_passed_to_in_is_refused_as_an_unusable_copy_folder() {
    let project = Project::new();
    for command in [
        &[
            "hands",
            "--worker",
            "maker",
            "--in",
            "pool.json",
            "open",
            "Demo",
        ][..],
        &["hands", "--worker", "maker", "--in", "pool.json", "serve"][..],
    ] {
        let (code, answer, why) = project.spool(command);
        assert_eq!((code, answer.as_str()), (2, ""), "{command:?}: {why}");
        assert_eq!(
            why,
            "--in pool.json cannot be used. Pass an existing folder where the agent builds its apps.\n",
            "{command:?}"
        );
    }
    assert!(!project.path().join(".spool/hands.jsonl").exists());
}

#[test]
fn checking_a_saved_path_requires_names_and_keeps_the_existing_app_scope() {
    let project = Project::new();
    let (code, _, why) = project.spool(&["hands", "--worker", "maker", "check-path", "Demo"]);
    assert_ne!(code, 0);
    assert!(why.contains("<NAMES>"), "{why}");

    let (code, answer, why) =
        project.spool(&["hands", "--worker", "maker", "check-path", "Mail", "Add"]);
    assert_eq!((code, answer.as_str()), (2, ""));
    assert!(why.contains("is not one of your apps"), "{why}");

    let (code, answer, why) = project.spool(&[
        "hands",
        "--worker",
        "maker",
        "--through",
        ".",
        "check-path",
        "Demo",
        "Add",
    ]);
    assert_eq!((code, answer.as_str()), (2, ""));
    assert!(why.contains("An agent can only see, press"), "{why}");
}

#[test]
fn control_names_to_check_can_start_with_a_dash_on_the_command_line() {
    let project = Project::new();
    for name in ["-5 %", "--total"] {
        let (_, _, why) = project.spool(&[
            "hands",
            "--worker",
            "maker",
            "check-path",
            "--",
            "Demo",
            name,
        ]);
        assert!(
            why.contains("say with --in where the agent builds its apps"),
            "{name}: {why}"
        );
    }
}

#[test]
fn only_requested_playback_includes_hands_outcomes() {
    let project = Project::new();
    project.run("maker");
    let outcomes = ["trace", "maker", "--hands-outcomes"];
    let (code, trace, why) = project.spool(&outcomes);
    assert_eq!(code, 0, "{why}");
    assert!(!trace.contains("hands_result"));
    let result = json!({"at":1,"event":"hands_result",
        "detail":{"worker":"maker","app":"Demo","did":"press","changed":false}});
    let mut log = fs::File::options()
        .append(true)
        .open(project.path().join(".spool/runs/maker/hands.jsonl"))
        .unwrap();
    writeln!(log, "{result}").unwrap();
    let (code, trace, why) = project.spool(&outcomes);
    assert_eq!(code, 0, "{why}");
    assert!(
        trace
            .lines()
            .any(|l| serde_json::from_str::<Value>(l).unwrap() == result)
    );
    let (code, trace, why) = project.spool(&["trace", "maker"]);
    assert_eq!(code, 0, "{why}");
    assert!(!trace.contains("hands_result"));
    let (code, _, why) = project.spool(&["trace", "--hands-outcomes"]);
    assert_ne!(code, 0);
    assert!(why.contains("<ID>"), "{why}");
}

#[test]
fn text_to_find_can_start_with_a_dash_on_the_command_line() {
    let project = Project::new();
    for text in ["-5 %", "--total"] {
        let (_, _, why) = project.spool(&["hands", "--worker", "maker", "see", "Mail", text]);
        assert_eq!(why, "\"Mail\" is not one of your apps: Demo, Notes\n");
    }
}

#[test]
fn app_names_match_case_insensitively_beyond_ascii() {
    let project = Project::new();
    let pool = project.path().join("pool.json");
    let text = fs::read_to_string(&pool).unwrap();
    fs::write(&pool, text.replace("build/Demo.app", "build/Caf\u{e9}.app")).unwrap();
    let (_, _, why) = project.spool(&[
        "hands",
        "--worker",
        "maker",
        "--in",
        ".",
        "open",
        "CAF\u{c9}",
    ]);
    assert!(why.contains("Build build/Caf\u{e9}.app first"), "{why}");
}

#[test]
fn failed_hands_logs_strip_control_characters_from_app_names() {
    let project = Project::new();
    let bad = "Mail\x1b[31m\r\nfake";
    let (code, _, why) = project.spool(&["hands", "--worker", "maker", "see", bad]);
    assert_eq!(code, 2);
    assert!(why.contains("is not one of your apps"), "{why}");

    let record = fs::read_to_string(project.path().join(".spool/hands.jsonl")).unwrap();
    let event: Value = serde_json::from_str(record.trim()).unwrap();
    let app = event["detail"]["app"].as_str().unwrap();
    let failed = event["detail"]["failed"].as_str().unwrap();
    assert_eq!(app, "Mail[31mfake");
    assert!(!app.chars().any(char::is_control), "{app:?}");
    assert!(!failed.chars().any(char::is_control), "{failed:?}");
}

#[test]
fn a_worker_name_with_control_characters_is_refused_before_logging() {
    let project = Project::new();
    let bad = "worker\u{1b}[31m\r\nfake";
    let (code, _, why) = project.spool(&["hands", "--worker", bad, "see", "Mail"]);
    assert_eq!(code, 2);
    assert!(
        why.contains("worker names with control characters are not allowed"),
        "{why}"
    );
    let without_end = why.strip_suffix('\n').unwrap_or(why.as_str());
    assert!(!without_end.chars().any(char::is_control), "{why:?}");
    assert!(!project.path().join(".spool/hands.jsonl").exists());
}

#[test]
fn text_is_found_as_it_is_on_screen_and_not_as_it_is_printed() {
    let part = |role: &str, value: &str| view::Part {
        role: role.into(),
        value: Some(value.into()),
        ..Default::default()
    };
    let long = "x".repeat(300) + " the end";
    let window = view::Part {
        role: "Window".into(),
        name: "Shop".into(),
        kids: vec![
            part("StaticText", "Say \"hi\""),
            part("PopUpButton", "27\" wide"),
            part("TextArea", &long),
        ],
        ..Default::default()
    };
    let look = view::Look {
        windows: vec![window],
        ..Default::default()
    };
    let view = view::View::new(look, 200);
    for text in ["say \"hi\"", "27\" wide", "the end"] {
        assert!(!view.matching(text).is_empty(), "{text}");
    }
    assert!(view.matching("Absent").is_empty());
}

#[test]
fn a_text_to_find_does_not_match_inside_a_reference() {
    let button = view::Part {
        role: "Button".into(),
        name: "Add".into(),
        does: vec!["Press".into()],
        ..Default::default()
    };
    let window = view::Part {
        role: "Window".into(),
        name: "Shop".into(),
        kids: vec![button],
        ..Default::default()
    };
    let look = view::Look {
        windows: vec![window],
        ..Default::default()
    };
    let view = view::View::new(look, 200);
    let line = view.target("Add").unwrap().expect("button");
    let code = line.reference.strip_prefix('@').expect("reference");
    assert!(view.matching(code).is_empty(), "{code}");
    assert_eq!(view.matching(&line.reference).len(), 2);
    assert_eq!(view.matching("add").len(), 2);
}

#[test]
fn matching_only_quotes_a_value_that_matches() {
    let field = |name: &str, value: &str| view::Part {
        role: "TextArea".into(),
        name: name.into(),
        value: Some(value.into()),
        ..Default::default()
    };
    let window = view::Part {
        role: "Window".into(),
        name: "Shop".into(),
        kids: (0..20)
            .map(|i| field(&format!("Note {i}"), "nothing here"))
            .collect(),
        ..Default::default()
    };
    let look = view::Look {
        windows: vec![window],
        ..Default::default()
    };
    let view = view::View::new(look, 200);
    team::proposal::CHECKS.with(|n| n.set(0));
    assert!(view.matching("Absent").is_empty());
    assert_eq!(team::proposal::CHECKS.with(|n| n.get()), 0);
}

#[test]
fn a_list_that_can_be_pressed_keeps_each_of_its_texts() {
    let text = |value: &str| view::Part {
        role: "StaticText".into(),
        value: Some(value.into()),
        ..Default::default()
    };
    for role in ["Grid", "OpaqueProviderGroup"] {
        let entries = view::Part {
            role: role.into(),
            does: vec!["Press".into()],
            kids: vec![text("Small"), text("Large")],
            ..Default::default()
        };
        let window = view::Part {
            role: "Window".into(),
            name: "Shop".into(),
            kids: vec![entries],
            ..Default::default()
        };
        let look = view::Look {
            windows: vec![window],
            ..Default::default()
        };
        let shown = view::View::new(look, 200).show(None);
        for line in ["text \"Small\"\n", "text \"Large\"\n"] {
            assert!(shown.contains(line), "{role}: {shown}");
        }
    }
}

#[test]
fn foreign_static_text_is_not_copied_into_an_unnamed_parent() {
    let foreign_text = view::Part {
        role: "StaticText".into(),
        value: Some("secret.txt".into()),
        foreign: true,
        ..Default::default()
    };
    let row = view::Part {
        role: "Row".into(),
        kids: vec![foreign_text],
        ..Default::default()
    };
    let window = view::Part {
        role: "Window".into(),
        name: "Shop".into(),
        kids: vec![row],
        ..Default::default()
    };
    let look = view::Look {
        windows: vec![window],
        ..Default::default()
    };
    let shown = view::View::new(look, 200).show(None);
    assert!(!shown.contains("secret.txt"), "{shown}");
    assert!(shown.contains("a panel of macOS"), "{shown}");
}

#[test]
fn a_foreign_cancel_button_shows_no_text_from_the_panel() {
    let secret = view::Part {
        role: "StaticText".into(),
        value: Some("secret.txt".into()),
        ..Default::default()
    };
    let cancel = view::Part {
        role: "Button".into(),
        name: "Cancel".into(),
        value: Some("vault.key".into()),
        id: "CancelButton".into(),
        does: vec!["Press".into()],
        kids: vec![secret],
        ..Default::default()
    };
    let panel = view::Part {
        role: "Sheet".into(),
        foreign: true,
        kids: vec![cancel],
        ..Default::default()
    };
    let window = view::Part {
        role: "Window".into(),
        name: "Shop".into(),
        kids: vec![panel],
        ..Default::default()
    };
    let look = view::Look {
        windows: vec![window],
        ..Default::default()
    };
    let shown = view::View::new(look, 200).show(None);
    assert!(!shown.contains("secret.txt"), "{shown}");
    assert!(!shown.contains("vault.key"), "{shown}");
    assert!(shown.contains("button \"Cancel\" @"), "{shown}");
}

#[test]
fn a_row_in_a_group_keeps_its_lists_context_menu() {
    let row = view::Part {
        at: 4,
        role: "Row".into(),
        name: "Item 1".into(),
        ..Default::default()
    };
    let group = view::Part {
        at: 3,
        role: "Group".into(),
        kids: vec![row],
        ..Default::default()
    };
    let table = view::Part {
        at: 2,
        role: "Table".into(),
        does: vec!["ShowMenu".into()],
        kids: vec![group],
        ..Default::default()
    };
    let window = view::Part {
        at: 1,
        role: "Window".into(),
        name: "Shop".into(),
        kids: vec![table],
        ..Default::default()
    };
    let look = view::Look {
        windows: vec![window],
        ..Default::default()
    };
    let view = view::View::new(look, 200);
    let row = view
        .lines
        .iter()
        .find(|l| l.part.role == "Row")
        .expect("row");
    assert_eq!(row.part.menu, Some(2));
}

#[test]
fn the_marks_and_line_ends_count_toward_the_limit_of_an_answer() {
    let line = "x".repeat(9_998);
    let text = view::list(&[line.as_str(), line.as_str()], "+ ", "");
    assert_eq!(text, format!("+ {line}\n1 more lines.\n"));
}

#[test]
fn a_foreign_menu_hides_its_items() {
    let item = view::Part {
        role: "MenuItem".into(),
        name: "Secret".into(),
        does: vec!["Press".into()],
        ..Default::default()
    };
    let menu = view::Part {
        role: "Menu".into(),
        foreign: true,
        kids: vec![item],
        ..Default::default()
    };
    let bar = view::Part {
        role: "MenuBarItem".into(),
        name: "File".into(),
        kids: vec![menu],
        ..Default::default()
    };
    let look = view::Look {
        menus: vec![bar],
        ..Default::default()
    };
    let view = view::View::new(look, 200);
    assert!(view.matching("Secret").is_empty());
    assert!(view.target("Secret").unwrap().is_none());
}

#[test]
fn a_foreign_menu_title_is_not_shown() {
    let foreign = view::Part {
        role: "MenuBarItem".into(),
        name: "Secret".into(),
        foreign: true,
        ..Default::default()
    };
    let own = view::Part {
        role: "MenuBarItem".into(),
        name: "File".into(),
        ..Default::default()
    };
    let look = view::Look {
        menus: vec![foreign, own],
        ..Default::default()
    };
    let shown = view::View::new(look, 200).show(None);
    assert!(!shown.contains("Secret"), "{shown}");
    assert!(shown.contains("menus: \"File\"\n"), "{shown}");
}

#[test]
fn plain_ascii_is_quoted_without_checking_each_character() {
    team::proposal::CHECKS.with(|n| n.set(0));
    assert_eq!(view::quote("plain ASCII text", 80), "\"plain ASCII text\"");
    assert_eq!(team::proposal::CHECKS.with(|n| n.get()), 0);
}

#[test]
fn repeated_unicode_letters_are_checked_once_when_text_is_quoted() {
    team::proposal::CHECKS.with(|n| n.set(0));
    assert_eq!(view::quote("ééé café", 80), "\"ééé café\"");
    assert_eq!(team::proposal::CHECKS.with(|n| n.get()), 1);
}

#[test]
fn unicode_letters_are_checked_once_across_a_view() {
    let field = |i: usize| view::Part {
        role: "TextArea".into(),
        name: format!("Café {i}"),
        value: Some(format!("{} end {i}", "é".repeat(250))),
        ..Default::default()
    };
    let window = view::Part {
        role: "Window".into(),
        name: "Café".into(),
        kids: (0..25).map(field).collect(),
        ..Default::default()
    };
    let menus = (0..10)
        .map(|i| view::Part {
            role: "MenuBarItem".into(),
            name: format!("Café {i}"),
            ..Default::default()
        })
        .collect();
    let look = view::Look {
        windows: vec![window],
        menus,
        ..Default::default()
    };
    team::proposal::CHECKS.with(|n| n.set(0));
    let view = view::View::new(look, 200);
    let shown = view.show(None);
    assert!(shown.contains("menus: \"Café 0\""), "{shown}");
    assert!(!view.matching("end 24").is_empty());
    assert_eq!(team::proposal::CHECKS.with(|n| n.get()), 1);
}

#[test]
fn menu_titles_are_quoted_only_when_shown() {
    let menu = view::Part {
        role: "MenuBarItem".into(),
        name: "Café".into(),
        ..Default::default()
    };
    let look = view::Look {
        menus: vec![menu],
        ..Default::default()
    };
    team::proposal::CHECKS.with(|n| n.set(0));
    let view = view::View::new(look, 200);
    assert_eq!(team::proposal::CHECKS.with(|n| n.get()), 0);
    assert!(view.show(None).contains("menus: \"Café\"\n"));
    assert_eq!(team::proposal::CHECKS.with(|n| n.get()), 1);
}

#[test]
fn target_only_quotes_the_name_on_error() {
    let button = view::Part {
        role: "Button".into(),
        name: "Add".into(),
        does: vec!["Press".into()],
        ..Default::default()
    };
    let window = view::Part {
        role: "Window".into(),
        name: "Shop".into(),
        kids: vec![button],
        ..Default::default()
    };
    let look = view::Look {
        windows: vec![window],
        ..Default::default()
    };
    let view = view::View::new(look, 200);
    team::proposal::CHECKS.with(|n| n.set(0));
    assert!(view.target("Add").unwrap().is_some());
    assert!(view.target("Missing").unwrap().is_none());
    assert_eq!(team::proposal::CHECKS.with(|n| n.get()), 0);
}

#[test]
fn a_name_that_a_disabled_control_has_too_needs_a_reference() {
    let button = |disabled: bool| view::Part {
        role: "Button".into(),
        name: "Add".into(),
        disabled,
        does: vec!["Press".into()],
        ..Default::default()
    };
    let window = view::Part {
        role: "Window".into(),
        name: "Shop".into(),
        kids: vec![button(true), button(false)],
        ..Default::default()
    };
    let look = view::Look {
        windows: vec![window],
        ..Default::default()
    };
    let view = view::View::new(look, 200);
    // The one that is off can be the one that is meant.
    let error = view.target("Add").err().unwrap().to_string();
    let why = "\"Add\" fits 2 controls, and 1 of them can't be used right now. Use a reference";
    assert!(error.contains(why), "{error}");
    let refers = error.split_whitespace().last().unwrap();
    let line = view.target(refers).unwrap().expect("the enabled Add");
    assert!(!line.part.disabled);
}

#[test]
fn ambiguous_targets_only_list_usable_controls_for_references() {
    let button = |disabled: bool| view::Part {
        role: "Button".into(),
        name: "Add".into(),
        disabled,
        does: vec!["Press".into()],
        ..Default::default()
    };
    let view_of = |kids| {
        let window = view::Part {
            role: "Window".into(),
            name: "Shop".into(),
            kids,
            ..Default::default()
        };
        view::View::new(
            view::Look {
                windows: vec![window],
                ..Default::default()
            },
            200,
        )
    };

    let mut kids: Vec<_> = (0..10).map(|_| button(true)).collect();
    kids.extend([button(false), button(false)]);
    let error = view_of(kids).target("Add").err().unwrap().to_string();
    assert!(
        error.contains("\"Add\" fits 12 controls, and 10 of them can't be used right now. "),
        "{error}"
    );
    assert!(!error.contains("disabled"), "{error}");
    assert_eq!(error.matches("button \"Add\" @").count(), 2, "{error}");

    let error = view_of(vec![button(true), button(true)])
        .target("Add")
        .err()
        .unwrap()
        .to_string();
    assert!(
        error.contains("\"Add\" fits 2 controls. None can be used right now:\n"),
        "{error}"
    );
    assert!(!error.contains("Use a reference"), "{error}");
}

#[test]
fn matching_stays_within_the_window_of_each_match() {
    let text = |value: &str| view::Part {
        role: "StaticText".into(),
        value: Some(value.into()),
        ..Default::default()
    };
    let window = |name: &str, prefix: &str, count: usize| view::Part {
        role: "Window".into(),
        name: name.into(),
        kids: (0..count).map(|i| text(&format!("{prefix} {i}"))).collect(),
        ..Default::default()
    };
    let look = view::Look {
        windows: vec![
            window("Empty", "", 0),
            window("First", "Alpha", 12),
            window("Second", "Beta", 12),
        ],
        ..Default::default()
    };
    let view = view::View::new(look, 200);
    assert_eq!(view.matching("Empty"), ["window \"Empty\""]);
    assert_eq!(
        view.matching("Alpha 11"),
        [
            "window \"First\"",
            "  text \"Alpha 9\"",
            "  text \"Alpha 10\"",
            "  text \"Alpha 11\"",
        ]
    );
    assert_eq!(
        view.matching("Beta 0"),
        [
            "window \"Second\"",
            "  text \"Beta 0\"",
            "  text \"Beta 1\"",
            "  text \"Beta 2\"",
        ]
    );
}

#[test]
fn an_empty_target_does_not_match_an_unnamed_control() {
    let close = view::Part {
        role: "Button".into(),
        kind: "CloseButton".into(),
        does: vec!["Press".into()],
        ..Default::default()
    };
    let window = view::Part {
        role: "Window".into(),
        name: "Shop".into(),
        kids: vec![close],
        ..Default::default()
    };
    let look = view::Look {
        windows: vec![window],
        ..Default::default()
    };
    let view = view::View::new(look, 200);
    assert!(view.target("").unwrap().is_none());
}

#[test]
fn a_numbered_row_whose_text_is_only_a_name_gets_a_new_reference() {
    let row = |number: usize| view::Part {
        role: "Row".into(),
        selectable: true,
        kids: vec![view::Part {
            role: "StaticText".into(),
            name: format!("Room {number}"),
            ..Default::default()
        }],
        ..Default::default()
    };
    let view_for = |number: usize| {
        let list = view::Part {
            role: "List".into(),
            kids: vec![row(number)],
            ..Default::default()
        };
        let window = view::Part {
            role: "Window".into(),
            name: "Shop".into(),
            kids: vec![list],
            ..Default::default()
        };
        view::View::new(
            view::Look {
                windows: vec![window],
                ..Default::default()
            },
            200,
        )
    };
    let reference = |view: &view::View| {
        view.lines
            .iter()
            .find(|line| line.part.role == "Row")
            .unwrap()
            .reference
            .clone()
    };
    let first = reference(&view_for(1));
    let second = reference(&view_for(2));
    assert!(first.starts_with('@'));
    assert_ne!(first, second);
}

#[test]
fn a_pressable_static_text_is_not_swallowed_or_hidden_by_its_parent() {
    let row = view::Part {
        role: "Row".into(),
        selectable: true,
        kids: vec![
            view::Part {
                role: "StaticText".into(),
                value: Some("Item 1".into()),
                ..Default::default()
            },
            view::Part {
                role: "StaticText".into(),
                value: Some("Edit".into()),
                does: vec!["Press".into()],
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let group = view::Part {
        role: "Group".into(),
        name: "Details".into(),
        kids: vec![view::Part {
            role: "StaticText".into(),
            value: Some("Details".into()),
            does: vec!["Press".into()],
            ..Default::default()
        }],
        ..Default::default()
    };
    let window = view::Part {
        role: "Window".into(),
        name: "Shop".into(),
        kids: vec![row, group],
        ..Default::default()
    };
    let look = view::Look {
        windows: vec![window],
        ..Default::default()
    };
    let view = view::View::new(look, 200);
    let shown = view.show(None);
    assert!(shown.contains("row \"Item 1\" @"), "{shown}");
    assert!(!shown.contains("row \"Item 1, Edit\""), "{shown}");
    assert!(shown.contains("text \"Edit\" @"), "{shown}");
    assert!(shown.contains("text \"Details\" @"), "{shown}");
    assert!(view.target("Edit").unwrap().is_some());
    assert!(view.target("Details").unwrap().is_some());
}

#[test]
fn static_text_with_an_empty_value_falls_back_to_its_name() {
    let text = |name: &str| view::Part {
        role: "StaticText".into(),
        name: name.into(),
        value: Some(String::new()),
        ..Default::default()
    };
    let row = |number: usize| view::Part {
        role: "Row".into(),
        selectable: true,
        kids: vec![text(&format!("Room {number}"))],
        ..Default::default()
    };
    let view_for = |number: usize| {
        let list = view::Part {
            role: "List".into(),
            kids: vec![row(number)],
            ..Default::default()
        };
        let window = view::Part {
            role: "Window".into(),
            name: "Shop".into(),
            kids: vec![text("Total"), list],
            ..Default::default()
        };
        view::View::new(
            view::Look {
                windows: vec![window],
                ..Default::default()
            },
            200,
        )
    };
    let first = view_for(1);
    let shown = first.show(None);
    assert!(shown.contains("text \"Total\"\n"), "{shown}");
    assert!(shown.contains("row \"Room 1\" @"), "{shown}");
    let second = view_for(2);
    let reference = |view: &view::View| {
        view.lines
            .iter()
            .find(|line| line.part.role == "Row")
            .unwrap()
            .reference
            .clone()
    };
    assert_ne!(reference(&first), reference(&second));
}

#[test]
fn a_text_with_only_a_context_menu_can_be_used() {
    let text = view::Part {
        at: 4,
        role: "StaticText".into(),
        value: Some("Item".into()),
        does: vec!["ShowMenu".into()],
        ..Default::default()
    };
    let window = view::Part {
        role: "Window".into(),
        name: "Shop".into(),
        kids: vec![text],
        ..Default::default()
    };
    let look = view::Look {
        windows: vec![window],
        ..Default::default()
    };
    let view = view::View::new(look, 200);
    let shown = view.show(None);
    assert!(shown.contains("text \"Item\" @"), "{shown}");
    let line = view.target("Item").unwrap().expect("context menu text");
    assert_eq!(line.part.menu, Some(4));
}

#[test]
fn a_password_field_does_not_lend_its_context_menu_to_a_row() {
    let password = view::Part {
        at: 4,
        role: "TextField".into(),
        kind: "SecureTextField".into(),
        name: "Password".into(),
        value: Some("hunter2".into()),
        does: vec!["ShowMenu".into()],
        ..Default::default()
    };
    let row = view::Part {
        at: 3,
        role: "Row".into(),
        name: "Account".into(),
        selectable: true,
        kids: vec![password],
        ..Default::default()
    };
    let table = view::Part {
        at: 2,
        role: "Table".into(),
        kids: vec![row],
        ..Default::default()
    };
    let window = view::Part {
        at: 1,
        role: "Window".into(),
        name: "Shop".into(),
        kids: vec![table],
        ..Default::default()
    };
    let look = view::Look {
        windows: vec![window],
        ..Default::default()
    };
    let view = view::View::new(look, 200);
    let row = view
        .lines
        .iter()
        .find(|l| l.part.role == "Row")
        .expect("row");
    let password = view
        .lines
        .iter()
        .find(|l| l.part.secret())
        .expect("password");
    assert_eq!(row.part.menu, None);
    assert_eq!(password.part.menu, None);
    assert!(password.part.does.is_empty());
}

#[test]
fn a_fields_reference_does_not_depend_on_what_it_holds() {
    let field = |value: &str| view::Part {
        role: "TextField".into(),
        name: "Name".into(),
        value: Some(value.into()),
        ..Default::default()
    };
    let view_for = |second: &str| {
        let window = view::Part {
            role: "Window".into(),
            name: "Shop".into(),
            kids: vec![field("Ada"), field(second)],
            ..Default::default()
        };
        view::View::new(
            view::Look {
                windows: vec![window],
                ..Default::default()
            },
            200,
        )
    };
    let references = |view: &view::View| {
        view.lines
            .iter()
            .filter(|line| line.part.role == "TextField")
            .map(|line| line.reference.clone())
            .collect::<Vec<_>>()
    };
    let before = references(&view_for("Lee"));
    let after = references(&view_for("Morgan"));
    assert_ne!(before[0], before[1]);
    assert_eq!(before, after);
}

#[test]
fn a_top_level_foreign_window_blocks_pictures_of_the_app() {
    let window = view::Part {
        role: "Window".into(),
        name: "Shop".into(),
        window: 7,
        ..Default::default()
    };
    let panel = view::Part {
        role: "Window".into(),
        foreign: true,
        ..Default::default()
    };
    for windows in [
        vec![panel.clone(), window.clone()],
        vec![window.clone(), panel],
    ] {
        let look = view::Look {
            windows,
            ..Default::default()
        };
        let view = view::View::new(look, 200);
        let (found, blocked) = view.window().expect("app window");
        assert_eq!(found.window, 7);
        assert!(blocked);
    }
    let clean = view::View::new(
        view::Look {
            windows: vec![window],
            ..Default::default()
        },
        200,
    );
    let (found, blocked) = clean.window().expect("app window");
    assert_eq!(found.window, 7);
    assert!(!blocked);
}

#[test]
fn comparing_views_does_not_rebuild_line_lists() {
    let text = |value: &str| view::Part {
        role: "StaticText".into(),
        value: Some(value.into()),
        ..Default::default()
    };
    let view_of = |items: &[String]| {
        let window = view::Part {
            role: "Window".into(),
            name: "Shop".into(),
            kids: items.iter().map(|s| text(s)).collect(),
            ..Default::default()
        };
        view::View::new(
            view::Look {
                windows: vec![window],
                ..Default::default()
            },
            200,
        )
    };
    let mut before_items: Vec<_> = (0..200).map(|i| format!("Item {i}")).collect();
    before_items.push("Old".into());
    let mut after_items: Vec<_> = (0..200).map(|i| format!("Item {i}")).collect();
    after_items.push("New".into());
    let before = view_of(&before_items);
    let same = view_of(&before_items);
    let after = view_of(&after_items);

    ALLOCS.with(|n| n.set(0));
    assert!(before.same(&same));
    assert_eq!(ALLOCS.with(|n| n.get()), 0);

    ALLOCS.with(|n| n.set(0));
    assert_eq!(before.changes(&same), "Nothing changed in its windows.\n");
    assert_eq!(ALLOCS.with(|n| n.get()), 1);

    ALLOCS.with(|n| n.set(0));
    assert_eq!(
        before.changes(&after),
        "-   text \"Old\"\n+   text \"New\"\n"
    );
    let allocs = ALLOCS.with(|n| n.get());
    assert!(allocs <= 12, "{allocs} allocations");

    let dup_before = view_of(&["A".into(), "B".into(), "A".into()]);
    let dup_after = view_of(&["A".into(), "C".into()]);
    assert_eq!(
        dup_before.changes(&dup_after),
        "-   text \"B\"\n-   text \"A\"\n+   text \"C\"\n"
    );
    let order_before = view_of(&["A".into(), "B".into()]);
    let order_after = view_of(&["B".into(), "A".into()]);
    assert_eq!(
        order_before.changes(&order_after),
        "Some lines are in another order now. Use see to read them.\n"
    );
}

/// A shop with a field, a password, a popup, a button, a text, a page, a list
/// that is longer than what one look reads, and a second window.
#[cfg(target_os = "macos")]
const APP: &str = r#"
import WebKit

private let sampleType = NSPasteboard.PasteboardType("org.example.shop.sample-parcel")
private let sampleParcel = "Sample parcel"

final class SampleDragSource: NSTextField, NSDraggingSource {
    override func mouseDown(with event: NSEvent) {}

    override func mouseDragged(with event: NSEvent) {
        let data = NSPasteboardItem()
        data.setString(sampleParcel, forType: sampleType)
        let item = NSDraggingItem(pasteboardWriter: data)
        item.setDraggingFrame(bounds, contents: NSImage(named: NSImage.actionTemplateName))
        beginDraggingSession(with: [item], event: event, source: self)
    }

    func draggingSession(_ session: NSDraggingSession,
                         sourceOperationMaskFor context: NSDraggingContext) -> NSDragOperation {
        context == .withinApplication ? .copy : []
    }
}

final class SampleDropTarget: NSTextField {
    var onDrop: (() -> Void)?

    override func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation {
        sender.draggingSource is SampleDragSource ? .copy : []
    }

    override func performDragOperation(_ sender: NSDraggingInfo) -> Bool {
        guard sender.draggingSource is SampleDragSource else { return false }
        return receive(sender.draggingPasteboard.string(forType: sampleType))
    }

    func receive(_ value: String?) -> Bool {
        guard value == sampleParcel else { return false }
        onDrop?()
        return true
    }
}

final class Shop: NSObject, NSApplicationDelegate, NSTableViewDataSource, NSTableViewDelegate {
    let name = NSTextField(), secret = NSSecureTextField(), size = NSPopUpButton()
    let count = NSTextField(labelWithString: "Empty"), window = NSWindow(), page = WKWebView()
    let items = NSTableView(), menu = NSMenu()
    let details = NSTextField(labelWithString: "Details: Empty")
    let detailWindow = NSWindow(
        contentRect: NSRect(x: 0, y: 0, width: 240, height: 100),
        styleMask: [.titled, .closable], backing: .buffered, defer: false)
    func applicationDidFinishLaunching(_: Notification) {
        name.placeholderString = "Name"
        secret.placeholderString = "Password"
        secret.stringValue = "hunter2"
        size.addItems(withTitles: ["Small", "Large"])
        size.setAccessibilityLabel("Size")
        let add = NSButton(title: "Add", target: self, action: #selector(sum))
        let show = NSButton(title: "Show details", target: self, action: #selector(showDetails))
        let review = NSButton(title: "Review", target: self, action: #selector(reviewOrder))
        let load = NSButton(title: "Load preview", target: self, action: #selector(loadPreview(_:)))
        page.loadHTMLString("<button>Order</button>", baseURL: nil)
        page.heightAnchor.constraint(equalToConstant: 99).isActive = true
        menu.addItem(withTitle: "Drop", action: #selector(drop), keyEquivalent: "").target = self
        items.addTableColumn(NSTableColumn())
        (items.dataSource, items.delegate, items.menu) = (self, self, menu)
        window.styleMask = [.titled, .closable]
        let source = SampleDragSource(labelWithString: sampleParcel)
        let target = SampleDropTarget(labelWithString: "Drop here")
        target.registerForDraggedTypes([sampleType])
        target.onDrop = { [weak self] in self?.status("Sample parcel dropped") }
        let drag = NSStackView(views: [source, target])
        window.contentView = NSStackView(views: [name, secret, size, add, count, show, review, load, page, drag, items])
        window.title = "Shop"
        detailWindow.title = "Order details"
        detailWindow.isReleasedWhenClosed = false
        detailWindow.contentView = NSStackView(views: [details])
        window.orderBack(nil)
    }
    func status(_ value: String) {
        count.stringValue = value
        details.stringValue = "Details: \(value)"
    }
    @objc func sum() { status("\(size.titleOfSelectedItem!) for \(name.stringValue)") }
    @objc func showDetails() { detailWindow.orderBack(nil) }
    @objc func reviewOrder() {
        guard window.attachedSheet == nil else { return }
        let alert = NSAlert()
        alert.messageText = "Review summary"
        alert.addButton(withTitle: "Confirm")
        alert.addButton(withTitle: "Cancel")
        alert.beginSheetModal(for: window) { response in
            if response == .alertFirstButtonReturn { self.sum() }
        }
    }
    @objc func loadPreview(_ sender: NSButton) {
        sender.isEnabled = false
        DispatchQueue.main.asyncAfter(deadline: .now() + 2) {
            self.page.loadHTMLString("<button>Order</button><button>Preview ready</button>", baseURL: nil)
        }
    }
    func numberOfRows(in _: NSTableView) -> Int { 60 }
    func tableView(_: NSTableView, viewFor _: NSTableColumn?, row: Int) -> NSView? {
        NSTextField(labelWithString: "Item \(row)")
    }
    @objc func drop() { status("Dropped \(items.selectedRow)") }
}
NSApplication.shared.setActivationPolicy(.accessory)
if CommandLine.arguments.dropFirst().contains("--check-drop") {
    let target = SampleDropTarget(labelWithString: "Drop here")
    var drops = 0
    target.onDrop = { drops += 1 }
    precondition(!target.receive(nil))
    precondition(!target.receive("Other parcel"))
    precondition(drops == 0)
    precondition(target.receive(sampleParcel))
    precondition(drops == 1)
} else {
    let shop = Shop()
    NSApp.delegate = shop
    NSApp.run()
}
"#;

/// Leaves no app behind, also when a test fails halfway.
#[cfg(target_os = "macos")]
impl Drop for Project {
    fn drop(&mut self) {
        if self.path().join("build").exists() {
            self.spool(&["hands", "--worker", "maker", "--in", ".", "close", "Demo"]);
        }
    }
}

/// The only test that uses a real app. It builds one of its own and never shows
/// it. Run it with `cargo test --locked --test hands -- --ignored`.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "needs swiftc and the permission that docs/hands.md describes"]
fn a_real_app_is_read_and_used_out_of_sight() {
    let project = Project::new();
    let app = project.path().join("build/Demo.app/Contents");
    fs::create_dir_all(app.join("MacOS")).unwrap();
    fs::write(project.path().join("demo.swift"), APP).unwrap();
    // With a page an app writes into the home folder. This gives it another one.
    let home = json!({"CFFIXED_USER_HOME":project.path()});
    let info = json!({"CFBundleExecutable":"Demo","CFBundleIdentifier":"org.example.demo","LSUIElement":true,"LSEnvironment":home});
    fs::write(app.join("Info.plist"), info.to_string()).unwrap();
    let mut plist = Command::new("/usr/bin/plutil");
    assert!(
        plist
            .args(["-convert", "xml1"])
            .arg(app.join("Info.plist"))
            .status()
            .unwrap()
            .success()
    );
    let mut swift = Command::new("swiftc");
    swift.arg("-target").arg(format!(
        "{}-apple-macosx14.0",
        std::env::consts::ARCH.replace("aarch64", "arm64")
    ));
    swift
        .arg("-o")
        .arg(app.join("MacOS/Demo"))
        .arg(project.path().join("demo.swift"));
    assert!(swift.status().unwrap().success());
    assert!(
        Command::new(app.join("MacOS/Demo"))
            .arg("--check-drop")
            .current_dir(project.path())
            .env("HOME", project.path())
            .env("CFFIXED_USER_HOME", project.path())
            .status()
            .unwrap()
            .success()
    );

    let hands = |args: &[&str]| {
        let all = [&["hands", "--worker", "maker", "--in", "."], args].concat();
        project.spool(&all)
    };
    let done = |args: &[&str]| {
        let (code, answer, why) = hands(args);
        assert_eq!(code, 0, "{args:?} {why}");
        answer
    };
    let view = done(&["open", "Demo"]);
    assert!(
        view.contains("window \"Shop\"") && view.contains("text \"Empty\""),
        "{view}"
    );
    assert!(
        view.contains("password field \"Password\"\n") && !view.contains("hunter2"),
        "{view}"
    );
    assert!(!view.contains("row \"Item 59\""), "{view}");
    let source = done(&["see", "Demo", "Sample parcel"]);
    assert!(source.contains("text \"Sample parcel\""), "{source}");
    let target = done(&["see", "Demo", "Drop here"]);
    assert!(target.contains("text \"Drop here\""), "{target}");
    assert!(done(&["see", "Demo", "Item 59"]).contains("row \"Item 59\""));
    // Another process draws the page, but it belongs to the app.
    assert!(done(&["wait", "Demo", "Order"]).contains("button \"Order\" @"));
    let (code, _, why) = hands(&["wait", "Demo", "Preview ready", "--seconds", "1"]);
    assert_ne!(code, 0);
    assert!(
        why.contains("The text did not appear within 1 seconds."),
        "{why}"
    );
    let loading = done(&["press", "Demo", "Load preview"]);
    assert!(
        loading.contains("button \"Load preview\" disabled"),
        "{loading}"
    );
    let preview = done(&["wait", "Demo", "Preview ready"]);
    assert!(preview.contains("button \"Preview ready\" @"), "{preview}");
    assert!(done(&["type", "Demo", "Name", "Ada"]).contains("= \"Ada\""));
    assert_eq!(
        done(&["press", "Demo", "Size"]),
        "choices:\n  \"Small\"\n  \"Large\"\n"
    );
    assert!(done(&["press", "Demo", "Size", "Large"]).contains("= \"Large\""));
    let pressed = done(&["press", "Demo", "Add"]);
    assert_eq!(pressed, "-   text \"Empty\"\n+   text \"Large for Ada\"\n");
    assert!(done(&["type", "Demo", "Name", "Lee"]).contains("= \"Lee\""));
    assert!(done(&["press", "Demo", "Size", "Small"]).contains("= \"Small\""));
    let pressed = done(&["press", "Demo", "Add"]);
    assert_eq!(
        pressed,
        "-   text \"Large for Ada\"\n+   text \"Small for Lee\"\n"
    );
    // The menu of a list comes after all its rows, and is about the selected one.
    let row = view.lines().find(|l| l.contains("row \"Item 7\"")).unwrap();
    let row = row.rsplit(' ').next().unwrap();
    assert!(done(&["press", "Demo", row, "Drop"]).contains("text \"Dropped 7\""));
    assert!(!view.contains("window \"Order details\""), "{view}");
    done(&["press", "Demo", "Show details"]);
    let details = done(&["wait", "Demo", "Details: Dropped 7"]);
    assert!(
        details.contains("window \"Order details\"")
            && details.contains("text \"Details: Dropped 7\""),
        "{details}"
    );
    done(&["press", "Demo", "Add"]);
    let details = done(&["wait", "Demo", "Details: Small for Lee"]);
    assert!(
        details.contains("window \"Order details\"")
            && details.contains("text \"Details: Small for Lee\""),
        "{details}"
    );
    assert!(
        hands(&["type", "Demo", "Password", "x"])
            .2
            .contains("Only a person")
    );
    assert!(hands(&["picture", "Demo"]).2.contains("out of sight"));

    assert!(done(&["type", "Demo", "Name", "Ada"]).contains("= \"Ada\""));
    assert!(!done(&["see", "Demo"]).contains("button \"Confirm\""));
    done(&["press", "Demo", "Review"]);
    let sheet = done(&["wait", "Demo", "Confirm"]);
    assert!(sheet.contains("button \"Confirm\" @"), "{sheet}");
    done(&["press", "Demo", "Cancel"]);
    done(&["wait", "Demo", "Confirm", "--gone"]);
    assert!(done(&["see", "Demo", "Small for Lee"]).contains("text \"Small for Lee\""));

    done(&["press", "Demo", "Review"]);
    done(&["wait", "Demo", "Confirm"]);
    done(&["press", "Demo", "Confirm"]);
    done(&["wait", "Demo", "Confirm", "--gone"]);
    assert!(done(&["wait", "Demo", "Small for Ada"]).contains("text \"Small for Ada\""));
    assert!(done(&["see", "Demo", "Item 8"]).contains("row \"Item 8\""));
    assert!(done(&["press", "Demo", "Item 8", "Drop"]).contains("text \"Dropped 8\""));

    assert_eq!(done(&["close", "Demo"]), "The app has quit.\n");
    assert!(hands(&["see", "Demo"]).2.contains("Open it first"));
}

#[test]
fn talking_to_a_teammate_never_writes_to_an_app_the_pool_has_not_allowed() {
    let project = Project::new();
    let pool_path = project.path().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&pool_path).unwrap()).unwrap();
    pool["teammates"] = json!({"duet":{"kind":"claude-duet","project":"OWNER/REPO"}});
    fs::write(&pool_path, pool.to_string()).unwrap();

    let (code, answer, why) = project.spool(&[
        "hands", "--worker", "maker", "talk", "duet", "Mail", "Hello",
    ]);
    assert_eq!((code, answer.as_str()), (2, ""));
    assert!(why.contains("is not one of your apps"), "{why}");
    assert!(!project.path().join(".spool/hands-talks.json").exists());

    let (code, answer, why) = project.spool(&[
        "hands", "--worker", "maker", "talk", "nobody", "Notes", "Hello",
    ]);
    assert_eq!((code, answer.as_str()), (2, ""));
    assert!(why.contains("no teammate nobody"), "{why}");
    assert!(!project.path().join(".spool/hands-talks.json").exists());
}
