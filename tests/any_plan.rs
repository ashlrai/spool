//! Plans of one maker have different limits: some only one for the week, others one for a few
//! hours, too. One `--track` holds for all of them, because the reading says which there are.
//! Only Codex is made up. The rest is what `spool init` writes.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf, process::Command};

const CODEX: &str = r#"#!/usr/bin/env python3
import json, pathlib, sys, time
home = pathlib.Path.home()
def say(value):
    print(json.dumps(value), flush=True)
if "app-server" in sys.argv:
    now = int(time.time())
    plan = json.loads((home / "plan").read_text())
    limits = {name: dict(row, resetsAt=now + 60 * (row["windowDurationMins"] // 2)) for name, row in plan.items()}
    for line in sys.stdin:
        ask = json.loads(line)
        if "id" in ask:
            read = ask["method"] == "account/rateLimits/read"
            say({"id": ask["id"], "result": {"rateLimits": dict(limits, limitId="codex")} if read else {}})
elif "exec" in sys.argv:
    with (home / "calls").open("a") as calls:
        print("codex", file=calls)
    code = "def free_slots(total, busy):\n    return max(0, total - busy)\n"
    text = json.dumps(dict(brief="Fixed", edits={"slots.py": code}))
    say(dict(type="thread.started", thread_id="one"))
    say(dict(type="turn.started"))
    say(dict(type="item.completed", item=dict(id="0", type="agent_message", text=text)))
    say(dict(type="turn.completed", usage=dict(input_tokens=1, cached_input_tokens=0, output_tokens=1)))
"#;

struct Home(tempfile::TempDir);

impl Home {
    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    /// Whether it worked, and what it said.
    fn spool(&self, folder: &str, words: &str) -> (bool, String) {
        let path = std::env::var("PATH").unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(self.path(folder))
            .args(words.split(' '))
            .env_clear()
            .env("HOME", self.0.path())
            .env("PATH", format!("{}:{path}", self.path("bin").display()))
            .output()
            .unwrap();
        let said = [out.stdout, out.stderr].concat();
        (out.status.success(), String::from_utf8(said).unwrap())
    }

    /// What the plan has now, and what Spool then knows of it.
    fn read(&self, plan: Value) -> (Value, String) {
        fs::write(self.path("plan"), plan.to_string()).unwrap();
        let (done, said) = self.spool("kit", "usage --refresh");
        assert!(done, "{said}");
        let (done, table) = self.spool("kit", "usage --table");
        assert!(done, "{table}");
        (serde_json::from_str(&said).unwrap(), table)
    }

    fn job(&self, id: &str) -> (bool, String) {
        self.spool(
            "kit",
            &format!("run mission.json --live --all-in --id {id}"),
        )
    }
}

#[test]
fn one_choice_fits_a_plan_whatever_limits_it_has() {
    let home = Home(tempfile::tempdir().unwrap());
    fs::create_dir(home.path("bin")).unwrap();
    fs::write(home.path("bin/codex"), CODEX).unwrap();
    fs::set_permissions(home.path("bin/codex"), fs::Permissions::from_mode(0o700)).unwrap();
    let (done, said) = home.spool(".", "init kit --all-in --track codex --connect codex");
    assert!(done, "{said}");
    let limit =
        |used: u64, minutes: u64| json!({"usedPercent": used, "windowDurationMins": minutes});
    let week = limit(31, 10_080);

    // Codex calls the only limit primary, however long it is.
    let (data, table) = home.read(json!({"primary": week}));
    assert_eq!(
        data["windows"]["codex-week"]["observed_remaining_bps"],
        6900
    );
    assert_eq!(data["windows"]["codex-short"]["absent"], true);
    assert!(
        table.contains("codex-week") && !table.contains("codex-short"),
        "{table}"
    );
    assert!(!table.contains("no forecast"), "{table}");
    // Nor does the app show it, or the map.
    for (what, parts) in [
        ("status --all-in", &["windows", "accounts", "workers"][..]),
        ("topology", &["nodes", "edges"]),
    ] {
        let (done, said) = home.spool("kit", what);
        assert!(done, "{what}: {said}");
        let said: Value = serde_json::from_str(&said).unwrap();
        for part in parts {
            let part = said[part].to_string();
            assert!(part.contains("codex-week"), "{what}: {part}");
            assert!(!part.contains("codex-short"), "{what}: {part}");
        }
    }
    let (done, said) = home.job("first");
    assert!(done && said.contains(r#""status":"verified""#), "{said}");

    // One that comes later counts at once.
    let both = |used| json!({"primary": limit(used, 300), "secondary": week});
    let (data, table) = home.read(both(40));
    assert_eq!(
        data["windows"]["codex-short"]["observed_remaining_bps"],
        6000
    );
    assert_eq!(
        data["windows"]["codex-week"]["observed_remaining_bps"],
        6900
    );
    assert!(table.contains("codex-short"), "{table}");
    home.read(both(100));
    let (done, said) = home.job("second");
    assert!(!done && said.contains("codex-short"), "{said}");

    // And one that goes holds nothing back any more.
    home.read(json!({"primary": week}));
    let (done, said) = home.job("third");
    assert!(done && said.contains(r#""status":"verified""#), "{said}");
    assert_eq!(
        fs::read_to_string(home.path("calls")).unwrap(),
        "codex\ncodex\n"
    );
}
