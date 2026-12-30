//! An account whose limits nobody can read works for as many calls as a person says, and
//! not at all before that. Only the agent is made up. The rest is what `spool init` writes.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf, process::Command};

const CLAUDE: &str = r#"#!/usr/bin/env python3
import json, pathlib, sys
said = {"--version": "2.1.400 (Claude Code)", "--help": "Usage: claude\nCommands:\n  auth  Sign in\n",
        "auth --help": "Usage: claude auth\nCommands:\n  status  Show it\n", "auth status": '{"loggedIn": true}'}
if " ".join(sys.argv[1:]) in said:
    print(said[" ".join(sys.argv[1:])])
    sys.exit()
with (pathlib.Path.home() / "calls").open("a") as calls:
    print(sys.argv[sys.argv.index("--model") + 1], file=calls)
code = "def free_slots(total, busy):\n    return max(0, total - busy)\n"
text = json.dumps(dict(brief="Fixed", edits={"slots.py": code}))
answer = dict(role="assistant", content=[dict(type="text", text=text)])
for event in (
    dict(type="system", subtype="init", tools=[], mcp_servers=[]),
    dict(type="assistant", parent_tool_use_id=None, message=answer),
    dict(type="result", subtype="success", is_error=False, num_turns=1, stop_reason="end_turn", result=text),
):
    print(json.dumps(dict(event, session_id="one")))
"#;

struct Home(tempfile::TempDir);

impl Home {
    fn new() -> Self {
        let home = Self(tempfile::tempdir().unwrap());
        fs::create_dir(home.path("bin")).unwrap();
        fs::write(home.path("bin/claude"), CLAUDE).unwrap();
        fs::set_permissions(home.path("bin/claude"), fs::Permissions::from_mode(0o700)).unwrap();
        home
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    /// Whether it worked, and what it said.
    fn spool(&self, folder: &str, words: &str) -> (bool, String) {
        let path = format!(
            "{}:{}",
            self.path("bin").display(),
            std::env::var("PATH").unwrap()
        );
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(self.path(folder))
            .args(words.split(' '))
            .env_clear()
            .env("HOME", self.0.path())
            .env("PATH", path)
            .output()
            .unwrap();
        let said = [out.stdout, out.stderr].concat();
        (out.status.success(), String::from_utf8(said).unwrap())
    }

    fn init(&self, words: &str) -> Value {
        let (done, said) = self.spool(".", &format!("init kit --all-in {words}"));
        assert!(done, "{words}: {said}");
        serde_json::from_str(&said).unwrap()
    }

    fn pool(&self) -> Value {
        serde_json::from_slice(&fs::read(self.path("kit/pool.json")).unwrap()).unwrap()
    }

    fn job(&self, id: &str, how: &str) -> (bool, String) {
        self.spool("kit", &format!("run mission.json --live --id {id} {how}"))
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.path("calls")).unwrap_or_default()
    }
}

#[test]
fn a_sign_in_without_limits_works_for_as_many_calls_as_a_person_says() {
    let home = Home::new();
    let (done, said) = home.spool(".", "init kit --all-in --connect claude");
    assert!(
        !done && said.contains("--limit <ACCOUNT=CALLS/TIME>"),
        "{said}"
    );
    assert!(!home.path("kit").exists());

    // Its reader finds no limits. That is no choice either, so it gets no work.
    home.init("--track claude-cli --connect claude");
    let mut pool = home.pool();
    let refusal = r#"print('{"version":1,"reason":"It names no limits."}'); raise SystemExit(1)"#;
    pool["collectors"]["claude"]["command"] = json!(["python3", "-c", refusal]);
    fs::write(home.path("kit/pool.json"), pool.to_string()).unwrap();
    let (done, said) = home.job("unread", "--all-in");
    assert!(!done && said.contains("could not be read"), "{said}");
    assert_eq!(home.calls(), "");

    fs::remove_dir_all(home.path("kit")).unwrap();
    let kit = home.init("--connect claude --limit claude=2/5h");
    assert_eq!(kit["enabled"], json!(["claude"]));
    assert_eq!(kit["contacted"], false);
    let pool = home.pool();
    let window = json!({"kind":"rolling","limit":2,"seconds":5 * 3600});
    assert_eq!(pool["windows"], json!({"claude-your-limit": window}));
    // Only that ends its work, not the five calls in all of an account without a limit.
    assert!(pool["groups"]["claude"]["limit"].is_null());
    for id in ["first", "second"] {
        let (done, said) = home.job(id, "--all-in");
        assert!(done && said.contains(r#""status":"verified""#), "{said}");
    }
    let (done, said) = home.job("third", "--all-in");
    assert!(
        !done && said.contains("quota exhausted in window claude-your-limit"),
        "{said}"
    );
    assert_eq!(home.calls(), "sonnet\nsonnet\n");
}

#[test]
fn all_workers_of_an_account_share_its_limit() {
    let home = Home::new();
    let kit = home.init("--connect claude,opus,fable --limit claude=2/5h");
    assert_eq!(kit["enabled"], json!(["claude", "fable", "opus"]));
    for (worker, may) in [("opus", true), ("fable", true), ("claude", false)] {
        let how = format!("--allow subscription --action {worker}");
        let (done, said) = home.job(worker, &how);
        assert_eq!(done, may, "{worker}: {said}");
    }
    assert_eq!(home.calls(), "opus\nfable\n");
}

#[test]
fn what_spool_reads_still_counts_beside_it() {
    let home = Home::new();
    home.init("--connect claude,codex,fable --track codex,fable --limit claude=2/5h");
    let pool = home.pool();
    let (groups, fable) = (&pool["groups"], &pool["resources"]["fable"]);
    assert_eq!(groups["claude"]["windows"], json!(["claude-your-limit"]));
    assert_eq!(
        groups["codex"]["windows"],
        json!(["codex-short", "codex-week"])
    );
    assert_eq!(fable["windows"], json!(["fable"]));
}

#[test]
fn a_limit_is_one_choice_for_the_account_of_a_plan() {
    let home = Home::new();
    let offer =
        "If its sign-in shows no limits, name --limit claude=CALLS/TIME in place of --track.";
    let one = "choose one --track or one --limit for claude";
    let nobody = "--limit claude needs --connect claude";
    let console = "--connect claude-console --anthropic-model claude-sonnet-5-6";
    let console = format!("--all-in {console} --limit claude=2/5h");
    for (words, why) in [
        ("--connect claude", offer),
        ("--connect opus", offer),
        (
            "--connect claude --limit claude=2/5h",
            "not provided: --all-in",
        ),
        ("--all-in --connect fable --track claude-cli", offer),
        (
            "--all-in --connect claude --track claude-cli --limit claude=2/5h",
            one,
        ),
        (
            "--all-in --connect claude --limit claude=2/5h,claude=9/1w",
            one,
        ),
        ("--all-in --connect opus --limit opus=2/5h", "not for opus"),
        (
            "--all-in --connect claude --limit openai=2/5h",
            "not for openai",
        ),
        (
            "--all-in --connect claude --limit claude=2",
            "such as claude=12/5h",
        ),
        ("--all-in --connect claude --limit claude=2/5", "such as 6h"),
        (
            "--all-in --connect claude --limit claude=0/5h",
            "invalid limit",
        ),
        ("--all-in --limit claude=2/5h", nobody),
        (
            "--all-in --connect codex --track codex --limit claude=2/5h",
            nobody,
        ),
        (&console, nobody),
    ] {
        let (done, said) = home.spool(".", &format!("init kit {words}"));
        assert!(!done && said.contains(why), "{words}: {said}");
        assert!(!home.path("kit").exists(), "{words}");
    }
    // Credit is money, which no number of calls can limit.
    let (_, said) = home.spool(".", "init kit --connect openai --openai-model gpt-5.6-sol");
    assert!(
        said.contains("requires --track openai and --all-in") && !said.contains("--limit"),
        "{said}"
    );
}
