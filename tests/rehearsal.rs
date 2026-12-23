//! A tool that updated itself does one made-up job, before real work is lost. The tool
//! is made up too, and `adapters/worker.py` reads what it says.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

const TOOL: &str = r#"#!/usr/bin/env python3
import json, os, pathlib, re, sys, urllib.request
here = pathlib.Path(__file__).resolve().parent
version, form = (here / "how").read_text().split()
said = {"--version": f"grok {version} (0123456789ab)", "--help": "Usage: grok\nCommands:\n  models  List\n",
        "models --help": "List\n\nUsage: grok models [OPTIONS]\n", "models": "You are logged in with grok.com."}
if " ".join(sys.argv[1:]) in said:
    print(said[" ".join(sys.argv[1:])])
    sys.exit()
settings = (pathlib.Path(os.environ["HOME"]) / ".grok/config.toml").read_text()
base = re.search('base_url = "([^"]+)"', settings)[1]
asked = urllib.request.Request(base + "/chat/completions", b'{"model":"made-up"}', {"content-type": "application/json"})
events = [json.loads(line[6:]) for line in urllib.request.urlopen(asked).read().decode().splitlines() if line.startswith("data: {")]
text = "".join(event["choices"][0]["delta"].get("content", "") for event in events if event["choices"])
if form == "new":
    print(json.dumps(dict(type="speech", words=text)))
else:
    print(json.dumps(dict(type="result", subtype="success", is_error=False, result=text, usage=dict(input_tokens=1, output_tokens=2))))
"#;

struct Place(tempfile::TempDir);

impl Place {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("bin")).unwrap();
        fs::write(root.join("bin/grok"), TOOL).unwrap();
        fs::set_permissions(root.join("bin/grok"), fs::Permissions::from_mode(0o700)).unwrap();
        let worker = Path::new(env!("CARGO_MANIFEST_DIR")).join("adapters/worker.py");
        let pool = json!({"version":1,"default":"grok",
            "groups":{"grok":{"slots":1,"billing":"subscription","limit":100}},
            "resources":{"grok":{"group":"grok","units":1,"probe":true,"context_bytes":8192,"env":["HOME","PATH"],
                "command":["python3","-I",worker,"grok","--allow-remote"]}},
            "actions":{"grok":{"writer":"grok"}}});
        fs::write(root.join("pool.json"), pool.to_string()).unwrap();
        fs::write(root.join("code"), "broken").unwrap();
        let mission = json!({"version":1,"root":".","family":"test","files":["code"],"writable":["code"],
            "budget":1,"attempts":1,"timeout_ms":5000,"goal":"fix it","verify":["true"]});
        fs::write(root.join("mission.json"), mission.to_string()).unwrap();
        Self(dir)
    }

    fn cli(&self, args: &[&str]) -> Value {
        let root = self.0.path();
        let path = format!("{}/bin:{}", root.display(), std::env::var("PATH").unwrap());
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(root)
            .args(args)
            .env_clear()
            .env("HOME", root)
            .env("PATH", path)
            .output()
            .unwrap();
        let said = [&out.stdout, &out.stderr];
        let said = said.into_iter().find(|text| !text.is_empty());
        serde_json::from_slice(said.unwrap()).unwrap()
    }

    /// The tool has this version now, and Spool asks who is signed in.
    fn update(&self, version: &str, form: &str) -> Value {
        let how = format!("{version} {form}");
        fs::write(self.0.path().join("bin/how"), how).unwrap();
        self.cli(&["access", "--refresh"]);
        let ledger = fs::read(self.0.path().join(".spool/capacity.json")).unwrap();
        let ledger: Value = serde_json::from_slice(&ledger).unwrap();
        ledger["rehearsed"]["local"]["grok"].clone()
    }
}

#[test]
fn a_tool_that_spool_no_longer_understands_rests_until_one_of_them_fits() {
    let place = Place::new();
    let state = || place.cli(&["usage"])["accounts"][0]["state"].clone();
    let defects = || {
        let all = fs::read_dir(place.0.path().join(".spool/defects")).unwrap();
        all.map(|file| fs::read_to_string(file.unwrap().path()).unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(place.update("1.2.3", "known"), json!({"version":"1.2.3"}));
    let fine = state();
    assert_ne!(fine, "too_new");

    let new = place.update("1.2.4", "new");
    assert_eq!(new["version"], "1.2.4");
    assert!(!new["misread"]["grok"].as_str().unwrap().is_empty());
    assert_eq!(state(), "too_new");
    let words = "Grok Build 1.2.4 answers in a way that this Spool does not understand";
    let run = place.cli(&["run", "mission.json", "--id", "no", "--live", "--all-in"]);
    assert!(run.to_string().contains(words), "{run}");
    let [defect] = &defects()[..] else {
        panic!("{:?}", defects())
    };
    for part in ["adapters/worker.py", words, "speech", "Two jobs wait."] {
        assert!(defect.contains(part), "{part}: {defect}");
    }

    // The same version again, and now somebody repaired Spool.
    assert_eq!(place.update("1.2.4", "known"), json!({"version":"1.2.4"}));
    assert_eq!((state(), defects().len()), (fine, 0));
}

/// The installer of Claude Code keeps the versions before. This file is each of them.
const CLAUDE: &str = r#"#!/usr/bin/env python3
import json, os, pathlib, sys, urllib.request
version, asked = pathlib.Path(__file__).resolve().name, " ".join(sys.argv[1:])
said = {"--version": f"{version} (Claude Code)", "--help": "Usage: claude\nCommands:\n  auth  Sign in\n",
        "auth --help": "Usage: claude auth\nCommands:\n  status  Show it\n", "auth status": '{"loggedIn": true}'}
if asked in said:
    print(said[asked])
    sys.exit()
where, text = os.environ.get("ANTHROPIC_BASE_URL"), json.dumps(dict(edits=dict(code="fixed\n"), brief="Done"))
if not where:
    (pathlib.Path(os.environ["HOME"]) / "ran").write_text(version)
else:
    task = urllib.request.Request(where + "/v1/messages", b'{"model":"made-up"}', {"content-type": "application/json"})
    lines = urllib.request.urlopen(task).read().decode().splitlines()
    events = [json.loads(line[6:]) for line in lines if line.startswith("data: {")]
    text = "".join(event.get("delta", {}).get("text", "") for event in events)
if version == "2.1.11":
    print(json.dumps(dict(type="speech", words=text)))
else:
    print(json.dumps(dict(type="result", subtype="success", is_error=False, result=text, usage=dict(input_tokens=1, output_tokens=2))))
"#;

#[test]
fn jobs_go_on_with_the_version_before_and_the_owners_own_stays_new() {
    let place = Place::new();
    let root = place.0.path().canonicalize().unwrap();
    let versions = root.join(".local/share/claude/versions");
    fs::create_dir_all(&versions).unwrap();
    for version in ["2.1.9", "2.1.10", "2.1.11"] {
        let path = versions.join(version);
        fs::write(&path, CLAUDE).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let own = root.join("bin/claude");
    std::os::unix::fs::symlink(versions.join("2.1.11"), &own).unwrap();
    let pool = fs::read_to_string(root.join("pool.json")).unwrap();
    fs::write(root.join("pool.json"), pool.replace("grok", "claude")).unwrap();
    let mission = fs::read_to_string(root.join("mission.json")).unwrap();
    let mission = mission.replace(r#"["true"]"#, r#"["grep","-qx","fixed","code"]"#);
    fs::write(root.join("mission.json"), mission).unwrap();

    let refresh = || place.cli(&["access", "--refresh"]);
    let run = |id: &str| {
        let args = ["run", "mission.json", "--id", id, "--live", "--all-in"];
        place.cli(&args).to_string()
    };
    let ran = || fs::read_to_string(root.join("ran")).unwrap();
    refresh();
    let said = run("one");
    assert!(said.contains(r#""status":"verified""#), "{said}");
    assert_eq!(ran(), "2.1.10");
    assert_eq!(fs::read_link(&own).unwrap(), versions.join("2.1.11"));
    assert_eq!(
        fs::read_dir(root.join(".spool/defects")).unwrap().count(),
        1
    );

    // Its installer clears it away. Then the one of today starts, and once Spool has
    // looked again, it rests like every other tool.
    for old in ["2.1.9", "2.1.10"] {
        fs::remove_file(versions.join(old)).unwrap();
    }
    run("two");
    assert_eq!(ran(), "2.1.11");
    refresh();
    let said = run("three");
    assert!(
        said.contains("Claude Code 2.1.11 answers in a way"),
        "{said}"
    );
}
