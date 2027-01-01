//! What a person works on outside Spool, read from made-up session files in a home of
//! its own. No tool runs and no real session is ever opened.
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    path::PathBuf,
    process::Command,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const ID: &str = "11111111-2222-4333-8444-555555555555";
const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;

fn now() -> u64 {
    let time = SystemTime::now().duration_since(UNIX_EPOCH);
    time.unwrap().as_secs()
}

/// A time as the tools write it.
fn stamp(at: u64) -> String {
    // Days since 1970 as a date, after Howard Hinnant.
    let (days, rest) = (at / 86400 + 719_468, at % 86400);
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let part = (5 * day + 2) / 153;
    let month = if part < 10 { part + 3 } else { part - 9 };
    let year = year + era * 400 + u64::from(month <= 2);
    let day = day - (153 * part + 2) / 5 + 1;
    let (hour, minute, second) = (rest / 3600, rest / 60 % 60, rest % 60);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.123Z")
}

struct Home(tempfile::TempDir);

impl Home {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    /// A home whose path Spool will not take for a folder of its own. The cwd of
    /// a workbench is under HOME, and a temp folder named spool-… is left out.
    fn outside_temp() -> Self {
        #[cfg(unix)]
        let dir = tempfile::Builder::new()
            .prefix("outside-")
            .tempdir_in("/tmp")
            .unwrap();
        #[cfg(not(unix))]
        let dir = tempfile::tempdir().unwrap();
        Self(dir)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    /// The lines of a file that was last written so many seconds ago.
    fn put(&self, name: &str, lines: &[Value], ago: u64) {
        let path = self.path(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let text: Vec<_> = lines.iter().map(Value::to_string).collect();
        fs::write(&path, text.join("\n") + "\n").unwrap();
        let file = File::options().write(true).open(&path).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(ago))
            .unwrap();
    }

    /// A session of Claude Code whose process runs: this test.
    fn claude(&self, id: &str, more: Value) {
        let mut about = json!({"pid":std::process::id(),"sessionId":id,"cwd":"/work/shop",
            "startedAt":(now() - 2 * HOUR) * 1000,"kind":"interactive","entrypoint":"cli",
            "updatedAt":(now() - 5 * MINUTE) * 1000,"status":"idle"});
        about
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        self.put(&format!(".claude/sessions/{id}.json"), &[about], 0);
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut spool = Command::new(env!("CARGO_BIN_EXE_spool"));
        for name in [
            "CLAUDE_CONFIG_DIR",
            "CODEX_HOME",
            "GROK_HOME",
            "XDG_DATA_HOME",
        ] {
            spool.env_remove(name);
        }
        for name in ["HOME", "USERPROFILE"] {
            spool.env(name, self.0.path());
        }
        for name in ["XDG_CONFIG_HOME", "APPDATA"] {
            spool.env(name, self.path(".config"));
        }
        spool.arg("outside").args(args).current_dir(self.0.path());
        spool
    }

    fn cli(&self, args: &[&str]) -> Value {
        let out = self.command(args).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn sessions(&self) -> Vec<Value> {
        self.cli(&[])["sessions"].as_array().unwrap().clone()
    }

    fn only(&self) -> Value {
        let all = self.sessions();
        assert_eq!(all.len(), 1, "{all:?}");
        all[0].clone()
    }
}

/// Seconds can pass while a test runs.
fn near(value: &Value, at: u64) {
    let told = value
        .as_u64()
        .unwrap_or_else(|| panic!("no time, but {value}"));
    assert!(told.abs_diff(at) <= 20, "{told} is not about {at}");
}

fn human(at: u64) -> Value {
    json!({"type":"user","origin":{"kind":"human"},"timestamp":stamp(at),
        "message":{"role":"user","content":"PRIVATE words of a person"}})
}

#[test]
fn a_session_in_the_claude_app_is_found_with_its_helpers() {
    let home = Home::new();
    home.claude(
        ID,
        json!({"entrypoint":"claude-desktop","name":"Ship the\nshop","status":"busy",
            "promptedAt":(now() - 2 * MINUTE) * 1000}),
    );
    let own = format!(".claude/projects/-work-shop/{ID}");
    let part = |kind: &str, end: &str| json!({"type":kind,"message":{"stop_reason":end}});
    home.put(&format!("{own}.jsonl"), &[human(now() - HOUR)], 30);
    // Two work: one waits for a tool, one of a workflow reads what a tool said.
    home.put(
        &format!("{own}/subagents/agent-a.jsonl"),
        &[part("assistant", "tool_use")],
        300,
    );
    home.put(
        &format!("{own}/subagents/workflows/w1/agent-b.jsonl"),
        &[part("user", "")],
        5,
    );
    // These do not: an answer, a note after one, and one that broke off long ago.
    home.put(
        &format!("{own}/subagents/agent-c.jsonl"),
        &[part("assistant", "end_turn")],
        5,
    );
    home.put(
        &format!("{own}/subagents/agent-d.jsonl"),
        &[json!({"type":"attachment"})],
        5,
    );
    home.put(
        &format!("{own}/subagents/agent-e.jsonl"),
        &[part("assistant", "tool_use")],
        HOUR,
    );
    let s = home.only();
    assert_eq!(s["tool"], "Claude Code");
    assert_eq!(s["mark"], "claude-code");
    assert_eq!((&s["id"], &s["app"]), (&json!(ID), &json!("desktop")));
    assert_eq!(
        (&s["folder"], &s["title"]),
        (&json!("shop"), &json!("Ship the shop"))
    );
    assert_eq!(
        (&s["agents"], &s["working"], &s["steered"]),
        (&json!(2), &json!(true), &json!(true))
    );
    near(&s["since"], now() - 2 * HOUR);
    near(&s["asked"], now() - 2 * MINUTE);
    near(&s["seen"], now() - 30);
}

#[test]
fn what_spool_and_other_programs_started_is_left_out() {
    let home = Home::new();
    home.claude("a", json!({"entrypoint":"sdk-cli"}));
    home.claude("b", json!({"kind":"background"}));
    home.claude("c", json!({"cwd":"/private/tmp/spool-x1/t"}));
    // Its process has ended, and nothing was typed there lately.
    home.claude("d", json!({"pid":0}));
    // It is open, but nothing has happened there for hours.
    home.claude("e", json!({"updatedAt":(now() - 2 * HOUR) * 1000}));
    let grok = |place: &str, kind: Value| {
        let about = json!({"info":{"id":"g","cwd":"/x"},"session_kind":kind});
        home.put(
            &format!(".grok/sessions/{place}/g/summary.json"),
            &[about],
            5,
        );
    };
    grok("%2Fprivate%2Ftmp%2Fspool-x1%2Ft", json!(null));
    grok("%2Fwork%2Fshop", json!("headless"));
    let codex = json!({"type":"session_meta","payload":{"id":"x","cwd":"/work","source":"exec"}});
    home.put(".codex/sessions/2026/12/01/rollout-x.jsonl", &[codex], 5);
    assert_eq!(home.sessions(), Vec::<Value>::new());
    // A project that is only called so is one.
    home.claude("f", json!({"cwd":"/work/spool-site"}));
    assert_eq!(home.only()["folder"], "spool-site");
}

#[test]
fn a_terminal_session_that_has_ended_is_found_by_what_was_typed() {
    let home = Home::new();
    let row = |id: &str, ago: u64| json!({"display":"PRIVATE","sessionId":id,"project":"/work/shop","timestamp":(now() - ago) * 1000});
    home.put(
        ".claude/history.jsonl",
        &[row("old", 3 * HOUR), row(ID, 10 * MINUTE)],
        0,
    );
    let first = json!({"type":"user","timestamp":stamp(now() - 40 * MINUTE)});
    let last = json!({"type":"assistant","timestamp":stamp(now() - 8 * MINUTE)});
    let path = format!(".claude/projects/-work-shop/{ID}.jsonl");
    home.put(&path, &[first, last], 0);
    let s = home.only();
    assert_eq!(
        (&s["id"], &s["app"], &s["working"]),
        (&json!(ID), &json!("terminal"), &json!(false))
    );
    near(&s["since"], now() - 40 * MINUTE);
    near(&s["asked"], now() - 10 * MINUTE);
    near(&s["seen"], now() - 8 * MINUTE);
}

#[test]
fn a_session_that_the_claude_app_only_opened_again_is_not_at_work() {
    let home = Home::new();
    let app = if cfg!(target_os = "macos") {
        "Library/Application Support"
    } else {
        ".config"
    };
    let put = |id: &str, ago: u64| {
        let about = json!({"cliSessionId":id,"cwd":"/work/shop","title":id,"createdAt":(now() - 9 * HOUR) * 1000});
        home.put(
            &format!("{app}/Claude/claude-code-sessions/a/b/local_{id}.json"),
            &[about],
            0,
        );
        let path = format!(".claude/projects/-work-shop/{id}.jsonl");
        home.put(
            &path,
            &[human(now() - ago), json!({"type":"custom-title"})],
            0,
        );
    };
    put("old", 5 * HOUR);
    put("lately", 10 * MINUTE);
    let s = home.only();
    assert_eq!(
        (&s["title"], &s["app"], &s["working"]),
        (&json!("lately"), &json!("desktop"), &json!(false))
    );
    near(&s["asked"], now() - 10 * MINUTE);
    near(&s["seen"], now() - 10 * MINUTE);
}

#[test]
fn an_agent_in_an_app_for_agents_is_named_by_its_project_and_that_app() {
    let home = Home::outside_temp();
    let list = include_str!("../adapters/workbenches.json");
    let list: Vec<Value> = serde_json::from_str(list).unwrap();
    assert!(!list.is_empty());
    for row in list {
        let folder = row["folder"].as_str().unwrap().replacen('~', "", 1);
        let cwd = format!("{}{folder}/shop/lisbon", home.0.path().display());
        home.claude(ID, json!({"cwd":cwd}));
        let s = home.only();
        assert_eq!(
            (&s["folder"], &s["workbench"]),
            (&json!("shop"), &row["name"])
        );
        // A folder that only begins alike is not one of them.
        let cwd = format!("{}{folder}-old/shop/lisbon", home.0.path().display());
        home.claude(ID, json!({"cwd":cwd}));
        let s = home.only();
        assert_eq!(
            (&s["folder"], &s["workbench"]),
            (&json!("lisbon"), &Value::Null)
        );
    }
}

#[test]
fn a_project_goes_without_the_code_that_its_app_adds_to_the_name() {
    let home = Home::outside_temp();
    for (folder, project) in [
        ("emdash/worktrees/web-shop-0f3a9c1e", "web-shop"),
        // Neither of these ends in such a code.
        ("emdash/worktrees/web-shop", "web-shop"),
        ("emdash/worktrees/web-frontend", "web-frontend"),
        // This app adds none, so it belongs to the name.
        (".t3/worktrees/web-shop-0f3a9c1e", "web-shop-0f3a9c1e"),
    ] {
        let cwd = format!("{}/{folder}/fix-the-cart", home.0.path().display());
        home.claude(ID, json!({"cwd":cwd}));
        assert_eq!(home.only()["folder"], project, "{folder}");
    }
}

#[test]
fn only_a_message_of_a_person_says_who_steers() {
    let home = Home::new();
    let other = "99999999-2222-4333-8444-555555555555";
    let sent = |kind: &str, at: u64| {
        json!({"type":"attachment","timestamp":stamp(at),
            "attachment":{"type":"queued_command","origin":{"kind":kind}}})
    };
    home.claude(ID, json!({}));
    home.claude(other, json!({"cwd":"/work/other"}));
    // Another agent wrote there last, but the person wrote here last.
    home.put(
        &format!(".claude/projects/-work-shop/{ID}.jsonl"),
        &[
            human(now() - 20 * MINUTE),
            sent("human", now() - 9 * MINUTE),
        ],
        60,
    );
    home.put(
        &format!(".claude/projects/-work-other/{other}.jsonl"),
        &[human(now() - 30 * MINUTE), sent("peer", now() - MINUTE)],
        5,
    );
    let all = home.sessions();
    assert_eq!(
        (&all[0]["folder"], &all[1]["folder"]),
        (&json!("other"), &json!("shop"))
    );
    near(&all[0]["asked"], now() - 30 * MINUTE);
    near(&all[1]["asked"], now() - 9 * MINUTE);
    assert_eq!(
        (&all[0]["steered"], &all[1]["steered"]),
        (&Value::Null, &json!(true))
    );
}

#[test]
fn codex_sessions_have_a_name_and_their_helpers() {
    let home = Home::new();
    let day = ".codex/sessions/2026/12/01";
    let begins = |id: &str, source: Value| {
        // The instructions come last and can be longer than what is read.
        let long = "x".repeat(40_000);
        json!({"timestamp":stamp(now() - HOUR),"type":"session_meta","payload":{
            "id":id,"timestamp":stamp(now() - HOUR),"cwd":"/work/shop","originator":"Codex Desktop",
            "source":source,"thread_source":"user","zz":long}})
        .to_string()
        .replace("\"zz\":", "\"base_instructions\":")
    };
    let event = |kind: &str, ago: u64| json!({"timestamp":stamp(now() - ago),"type":"event_msg","payload":{"type":kind}});
    let put = |name: &str, first: String, last: Value, ago: u64| {
        let path = format!("{day}/{name}.jsonl");
        home.put(&path, &[last], ago);
        let rest = fs::read_to_string(home.path(&path)).unwrap();
        fs::write(home.path(&path), format!("{first}\n{rest}")).unwrap();
        let file = File::options().write(true).open(home.path(&path)).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(ago))
            .unwrap();
    };
    put(
        "a",
        begins("a", json!("vscode")),
        event("user_message", 180),
        60,
    );
    let helper = json!({"subagent":{"thread_spawn":{"parent_thread_id":"a"}}});
    put(
        "b",
        begins("b", helper.clone()),
        event("task_started", 60),
        60,
    );
    put("c", begins("c", helper), event("task_complete", 60), 60);
    let named = |name: &str| json!({"id":"a","thread_name":name});
    home.put(
        ".codex/session_index.jsonl",
        &[named("First name"), named("Fix the cart")],
        60,
    );
    let s = home.only();
    assert_eq!(
        (&s["tool"], &s["mark"], &s["app"]),
        (&json!("Codex"), &json!("codex"), &json!("desktop"))
    );
    assert_eq!(
        (&s["title"], &s["folder"]),
        (&json!("Fix the cart"), &json!("shop"))
    );
    assert_eq!((&s["agents"], &s["working"]), (&json!(1), &json!(true)));
    near(&s["since"], now() - HOUR);
    near(&s["asked"], now() - 180);
}

#[test]
fn grok_and_antigravity_are_found_too() {
    let home = Home::new();
    let place = ".grok/sessions/%2Fwork%2Fshop";
    let about = json!({"info":{"id":"g","cwd":"/work/shop"},"created_at":stamp(now() - 700),
        "generated_title":"Try the cart","session_summary":"PRIVATE"});
    home.put(&format!("{place}/g/summary.json"), &[about], 200);
    let typed = json!({"session_id":"g","prompt":"PRIVATE","timestamp":stamp(now() - 240)});
    home.put(&format!("{place}/prompt_history.jsonl"), &[typed], 200);
    let row = |place: &str, ago: u64| json!({"display":"PRIVATE","workspace":place,"timestamp":(now() - ago) * 1000});
    let typed = [
        row("/work/site", 9000),
        row("/work/site", 1800),
        row("/work/site", 600),
        row("/work/old", 7200),
    ];
    home.put(".gemini/antigravity-cli/history.jsonl", &typed, 0);
    let all = home.sessions();
    assert_eq!(all.len(), 2, "{all:?}");
    let (grok, agy) = (&all[0], &all[1]);
    assert_eq!(
        (&grok["tool"], &grok["title"]),
        (&json!("Grok Build"), &json!("Try the cart"))
    );
    assert_eq!(grok["steered"], true);
    near(&grok["since"], now() - 700);
    near(&grok["asked"], now() - 240);
    assert_eq!(
        (&agy["tool"], &agy["folder"], &agy["id"]),
        (&json!("Antigravity"), &json!("site"), &Value::Null)
    );
    // Two hours before that somebody typed there too, but that was another time.
    near(&agy["since"], now() - 1800);
    near(&agy["seen"], now() - 600);
}

#[test]
fn a_long_turn_does_not_hide_when_the_person_typed_last() {
    let home = Home::new();
    // Ten minutes ago in Claude Code, a minute ago in Codex. That has read much since.
    home.claude(ID, json!({"promptedAt":(now() - 10 * MINUTE) * 1000}));
    let event = |kind: &str, at: u64| json!({"timestamp":stamp(at),"type":"event_msg","payload":{"type":kind}});
    let read = |text: &str| {
        json!({"timestamp":stamp(now()),"type":"response_item",
        "payload":{"type":"function_call_output","output":text}})
    };
    let mut lines = vec![
        json!({"type":"session_meta","payload":{"id":"c","timestamp":stamp(now() - HOUR),
            "cwd":"/work/site","originator":"codex_cli_rs","source":"cli"}}),
        event("user_message", now() - 40 * MINUTE),
        event("task_started", now() - MINUTE),
        event("user_message", now() - MINUTE),
    ];
    // What it read can hold these words too, and one line can be longer than one look.
    lines.extend((0..300).map(|_| read(&r#"PRIVATE "type":"user_message" "#.repeat(40))));
    lines.push(read(&"PRIVATE".repeat(300_000)));
    home.put(".codex/sessions/2026/12/01/rollout-c.jsonl", &lines, 0);
    let all = home.sessions();
    let codex = all.iter().find(|s| s["mark"] == "codex").unwrap();
    near(&codex["asked"], now() - MINUTE);
    assert_eq!(codex["steered"], true, "{all:?}");
}

#[test]
fn a_huge_transcript_is_not_read_and_no_word_of_a_chat_comes_out() {
    let home = Home::new();
    home.claude(ID, json!({}));
    let path = format!(".claude/projects/-work-shop/{ID}.jsonl");
    home.put(&path, &[human(now() - HOUR)], 0);
    // Half a gigabyte that takes no room on the disk, then one more message.
    let file = File::options().append(true).open(home.path(&path)).unwrap();
    file.set_len(512 << 20).unwrap();
    let last = format!("\n{}\n", human(now() - MINUTE));
    std::io::Write::write_all(&mut &file, last.as_bytes()).unwrap();
    let counts = home.path("counts.json");
    let out = home
        .command(&[])
        .env("SPOOL_IO_COUNTS_FILE", &counts)
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    let told: Value = serde_json::from_str(&text).unwrap();
    near(&told["sessions"][0]["asked"], now() - MINUTE);
    assert!(
        !text.contains("PRIVATE") && !text.contains("/work"),
        "{text}"
    );
    let counts: Value = serde_json::from_slice(&fs::read(counts).unwrap()).unwrap();
    let read = counts["bytes_read"].as_u64().unwrap();
    assert!((1..256 * 1024).contains(&read), "{read} bytes read");
}

#[test]
fn one_switch_turns_it_off() {
    let home = Home::new();
    home.claude(ID, json!({}));
    assert_eq!(home.cli(&[])["on"], true);
    let off = home.cli(&["--off"]);
    assert_eq!((&off["on"], &off["sessions"]), (&json!(false), &json!([])));
    assert_eq!(home.sessions(), Vec::<Value>::new());
    assert_eq!(home.cli(&["--on"])["on"], true);
    assert_eq!(home.only()["id"], ID);
}

/// The tools are stand-ins that write down how they were called and give an answer.
#[cfg(unix)]
mod brief {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn tool(home: &Home, name: &str, says: &str) {
        let path = home.path(&format!("bin/{name}"));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let root = home.0.path().display();
        let text = format!(
            "#!/bin/sh\nfor part in \"$@\"; do echo \"[$part]\"; done > '{root}/called'\ncat > '{root}/heard'\n{says}\n"
        );
        fs::write(&path, text).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn brief(home: &Home, id: &str) -> (bool, Value) {
        let mut command = home.command(&["--brief", id]);
        let path = format!("{}:/usr/bin:/bin", home.path("bin").display());
        let out = command.env("PATH", path).output().unwrap();
        let said = if out.status.success() {
            &out.stdout
        } else {
            &out.stderr
        };
        (out.status.success(), serde_json::from_slice(said).unwrap())
    }

    fn called(home: &Home) -> Vec<String> {
        let text = fs::read_to_string(home.path("called")).unwrap();
        text.lines().map(str::to_owned).collect()
    }

    /// It is the only tool with a list of sessions of its own, in a database.
    #[test]
    fn a_session_of_devin_is_not_summed_up_by_another_tool() {
        let home = Home::outside_temp();
        home.put("work/shop/a", &[json!("x")], 0);
        let at = home.path(".local/share/devin/cli");
        fs::create_dir_all(&at).unwrap();
        let folder = home.path("work/shop");
        let script = format!(
            "import sqlite3\ndb = sqlite3.connect('sessions.db')\n\
             db.execute('create table sessions(id text, working_directory text, created_at int, last_activity_at int, title text)')\n\
             db.execute('insert into sessions values(?,?,?,?,?)', ('devin-abc-1', {:?}, {}, {}, 'Fix the cart'))\n\
             db.commit()",
            folder.display().to_string(),
            now() - 15 * MINUTE,
            now() - 20,
        );
        let mut python = Command::new("python3");
        assert!(
            python
                .current_dir(&at)
                .args(["-c", &script])
                .status()
                .unwrap()
                .success()
        );
        tool(
            &home,
            "grok",
            r#"printf '%s' '{"text":"We talked about something else."}'"#,
        );
        let (good, said) = brief(&home, "devin-abc-1");
        assert!(!good, "{said}");
        assert!(
            said["error"]
                .as_str()
                .unwrap()
                .contains("Spool cannot ask Devin"),
            "{said}"
        );
        assert!(!home.path("called").exists());
    }

    #[test]
    fn a_copy_of_the_session_sums_it_up_and_the_session_stays_as_it_is() {
        let home = Home::new();
        home.claude(ID, json!({"status":"busy"}));
        let path = format!(".claude/projects/-work-shop/{ID}.jsonl");
        home.put(&path, &[human(now() - MINUTE)], 30);
        let before = (
            fs::read(home.path(&path)).unwrap(),
            fs::metadata(home.path(&path)).unwrap().modified().unwrap(),
        );
        tool(
            &home,
            "claude",
            r#"printf '%s' '{"result":" The cart is **done**.\n","is_error":false}'"#,
        );
        let (good, said) = brief(&home, ID);
        assert!(good, "{said}");
        assert_eq!(
            (&said["brief"], &said["cut"]),
            (&json!("The cart is **done**."), &json!(false))
        );
        assert_eq!(
            (&said["tool"], &said["id"]),
            (&json!("Claude Code"), &json!(ID))
        );
        let called = called(&home);
        let at = called.iter().position(|part| part == "[--resume]").unwrap();
        assert_eq!(called[at + 1], format!("[{ID}]"));
        // Without the first of these it would write into the session that is at work.
        for part in [
            "[--fork-session]",
            "[--no-session-persistence]",
            "[--restricted]",
            "[]",
        ] {
            assert!(called.iter().any(|one| one == part), "{part} in {called:?}");
        }
        assert!(
            fs::read_to_string(home.path("heard"))
                .unwrap()
                .contains("another agent")
        );
        let after = (
            fs::read(home.path(&path)).unwrap(),
            fs::metadata(home.path(&path)).unwrap().modified().unwrap(),
        );
        assert_eq!(before, after);
    }

    #[test]
    fn codex_makes_a_copy_that_it_does_not_keep() {
        let home = Home::new();
        let first =
            json!({"type":"session_meta","payload":{"id":"a1","cwd":"/work/shop","source":"cli"}});
        home.put(".codex/sessions/2026/12/01/rollout-a1.jsonl", &[first], 5);
        // A long answer is cut where a message to the leader ends, between two letters.
        tool(
            &home,
            "codex",
            "while [ \"$1\" != --output-last-message ]; do shift; done\nfor i in 1 2 3 4 5; do printf 'é%.0s' $(seq 1000); done > \"$2\"",
        );
        let (good, said) = brief(&home, "a1");
        assert!(good, "{said}");
        assert_eq!(
            (said["brief"].as_str().unwrap().len(), &said["cut"]),
            (7600, &json!(true))
        );
        let called = called(&home);
        for part in ["[fork]", "[--ephemeral]", "[read-only]", "[a1]"] {
            assert!(called.iter().any(|one| one == part), "{part} in {called:?}");
        }
    }

    #[test]
    fn what_cannot_go_on_here_says_what_works_instead() {
        let home = Home::new();
        home.claude(ID, json!({}));
        tool(
            &home,
            "claude",
            r#"echo '{"result":"You have hit your limit","is_error":true}'"#,
        );
        let (good, said) = brief(&home, ID);
        let words = said["error"].as_str().unwrap();
        assert!(
            !good && words.contains("no summary") && words.contains("Tell the leader"),
            "{said}"
        );
        // Only a session that is shown can be asked, so not one of another program.
        let (good, said) = brief(&home, "22222222-2222-4333-8444-555555555555");
        assert!(
            !good && said["error"].as_str().unwrap().contains("spool outside"),
            "{said}"
        );
    }
}

#[test]
fn a_devin_session_of_the_person_is_found_and_one_of_spool_is_not() {
    let home = Home::outside_temp();
    let shop = home.path("shop");
    fs::create_dir_all(&shop).unwrap();
    fs::write(shop.join("index.html"), "").unwrap();
    // Devin wants a folder that it trusts, so all calls of Spool are in this empty one.
    let place = home.path("place");
    fs::create_dir_all(&place).unwrap();
    let spool = home.path("spool-call");
    fs::create_dir_all(&spool).unwrap();
    let db = home.path(".local/share/devin/cli/sessions.db");
    fs::create_dir_all(db.parent().unwrap()).unwrap();
    let script = r#"
import sqlite3, sys
db = sqlite3.connect(sys.argv[1])
db.execute("CREATE TABLE sessions (id TEXT, working_directory TEXT, created_at INTEGER, last_activity_at INTEGER, title TEXT, hidden INTEGER)")
db.execute("CREATE TABLE message_nodes (session_id TEXT, chat_message TEXT)")
now = int(sys.argv[2])
db.execute("INSERT INTO sessions VALUES (?,?,?,?,?,0)", ("fix-shop", sys.argv[3], now - 60, now - 10, "Fix the shop"))
db.execute("INSERT INTO sessions VALUES (?,?,?,?,?,0)", ("from-spool", sys.argv[4], now - 60, now - 10, "A job of Spool"))
db.execute("INSERT INTO sessions VALUES (?,?,?,?,?,0)", ("also-spool", sys.argv[5], now - 60, now - 10, "A job of Spool"))
db.execute("INSERT INTO message_nodes VALUES (?,?)", ("fix-shop", "PRIVATE words of a person"))
db.commit()
"#;
    let out = Command::new("python3")
        .args([
            "-B",
            "-c",
            script,
            db.to_str().unwrap(),
            &now().to_string(),
            shop.to_str().unwrap(),
            spool.to_str().unwrap(),
            place.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let all = home.sessions();
    assert_eq!(all.len(), 1, "{all:?}");
    let s = &all[0];
    assert_eq!(
        (&s["tool"], &s["id"], &s["title"], &s["folder"]),
        (
            &json!("Devin"),
            &json!("fix-shop"),
            &json!("Fix the shop"),
            &json!("shop")
        )
    );
    let raw = serde_json::to_string(&home.cli(&[])).unwrap();
    assert!(!raw.contains("PRIVATE"), "{raw}");
}
