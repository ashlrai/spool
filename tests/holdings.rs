//! The accounts of a pool, as an agent, the app and a terminal get to read them.
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

fn spool(root: &Path, args: &[&str], input: &Value) -> Result<Value, String> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(args)
        .current_dir(root)
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // One that refuses the pool ends before it reads.
    let _ = write!(child.stdin.take().unwrap(), "{input}");
    let out = child.wait_with_output().unwrap();
    if out.status.success() {
        Ok(serde_json::from_slice(&out.stdout).unwrap())
    } else {
        Err(String::from_utf8([out.stdout, out.stderr].concat()).unwrap())
    }
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.unwrap().as_secs()
}

fn pool() -> Value {
    let window = json!({"kind":"observed","limit":100,"max_age_seconds":300});
    json!({
        "version":1,"default":"solo",
        "windows":{"claude-week":window,"duet-day":window,"duet-week":window},
        "groups":{"claude":{"billing":"subscription","slots":1,"limit":4294967295u32,"windows":["claude-week"]}},
        "resources":{"writer":{"group":"claude","command":["false"],"units":1,"context_bytes":4096}},
        "actions":{"solo":{"writer":"writer"}}
    })
}

#[test]
fn status_and_usage_name_the_same_accounts_and_a_name_changes_no_fingerprint() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let write = |pool: &Value| fs::write(root.join("pool.json"), pool.to_string()).unwrap();
    let ask = |command| spool(root, &[command], &Value::Null);
    let names = |report: &Value| -> Vec<Value> {
        let rows = report["accounts"].as_array().unwrap().iter();
        rows.map(|row| row["name"].clone()).collect()
    };
    let mut pool = pool();
    write(&pool);
    let before = ask("usage").unwrap();
    assert_eq!(names(&before), ["Claude subscription", "Claude Duet"]);
    let mut status = ask("status").unwrap();
    // Only the status says what each account can be asked for.
    let account = status["accounts"][0].as_object_mut().unwrap();
    let models = account.remove("models").unwrap();
    assert_eq!(models[0]["ways"], json!([{"worker":"writer","usual":true}]));
    assert_eq!(status["accounts"], before["accounts"]);
    let unknown = json!({"says":"What a job takes of Claude's week is not known yet."});
    assert_eq!(status["accounts"][0]["cost"], unknown);
    assert_eq!(status["accounts"][0]["workers"], json!(["writer"]));

    pool["groups"]["claude"]["name"] = json!("Claude at work");
    write(&pool);
    let after = ask("usage").unwrap();
    assert_eq!(names(&after), ["Claude at work", "Claude Duet"]);
    assert_eq!(after["pool_sha256"], before["pool_sha256"]);
    for bad in ["", "  ", "two\nlines", &"x".repeat(61)] {
        pool["groups"]["claude"]["name"] = json!(bad);
        write(&pool);
        assert!(
            ask("usage").unwrap_err().contains("name of group claude"),
            "{bad:?}"
        );
    }
}

#[test]
fn what_was_in_the_way_of_duet_is_said_until_its_page_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("pool.json"), pool().to_string()).unwrap();
    let (at, reset) = (now(), now() + 2 * 86400);
    let week = json!({"remaining_bps":5400,"reset_at":reset});
    let reading = json!({"version":1,"observed_at":at,"windows":{"claude-week":week}});
    spool(root, &["observe"], &reading).unwrap();
    let ledger = root.join(".spool/capacity.json");
    let mut kept: Value = serde_json::from_slice(&fs::read(&ledger).unwrap()).unwrap();
    kept["claude_page"] = json!({"at":at,"why":"Google Chrome is closed."});
    fs::write(&ledger, kept.to_string()).unwrap();
    let credit = || {
        let usage = spool(root, &["usage"], &Value::Null).unwrap();
        (
            usage["pool_sha256"].as_str().unwrap().to_owned(),
            usage["accounts"][1]["limits"].clone(),
        )
    };
    let (sha, limits) = credit();
    assert_eq!(limits[1]["name"], "Weekly credit");
    assert_eq!(limits[1]["help"], "Google Chrome is closed.");
    // Elsewhere Chrome's extension reads it.
    let waits = || {
        let entries = spool(root, &["inbox"], &Value::Null).unwrap()["entries"].take();
        let mut entries = entries.as_array().unwrap().clone().into_iter();
        entries.find(|entry| entry["kind"] == "page")
    };
    let mac = cfg!(target_os = "macos");
    let entry = waits();
    assert_eq!(entry.is_some(), mac);
    if let Some(entry) = entry {
        assert_eq!(entry["why"], "Google Chrome is closed.");
        let answers = entry["answers"].as_array().unwrap();
        let labels: Vec<_> = answers.iter().map(|a| a["label"].clone()).collect();
        assert_eq!(
            labels,
            ["Read it now", "See what it needs", "Do without it"]
        );
        let run = json!(["offers", "--refresh", "--open-usage"]);
        assert_eq!(answers[0]["run"], run);
    }

    let page = json!({"version":1,"observed_at":now(),"remaining_bps":5400,"reset_at":reset,
        "boost_until":null,"weekly_expires_at":null,"holiday_weekly":false,"duet":{
            "duet-week":{"remaining_bps":8700,"reset_at":reset},
            "duet-day":{"remaining_bps":10000,"reset_at":now() + 900}}});
    spool(root, &["offers", "--capture", "--pool-sha256", &sha], &page).unwrap();
    let (_, limits) = credit();
    assert_eq!(
        (&limits[1]["percent_left"], &limits[1]["help"]),
        (&json!(87.0), &Value::Null)
    );
    assert_eq!(
        limits[0]["note"],
        "It has not started. Its time begins with the first request."
    );
    let mut kept: Value = serde_json::from_slice(&fs::read(&ledger).unwrap()).unwrap();
    assert!(kept["claude_page"].is_null());

    // A person is asked once a day. Spool reads it once an hour where it may.
    let mut read = |hours: u64| {
        let read = &mut kept["usage"]["duet-week"];
        read["observation"]["observed_at"] = json!(now() - hours * 3600);
        read["last_at"] = read["observation"]["observed_at"].clone();
        fs::write(&ledger, kept.to_string()).unwrap();
    };
    assert!(waits().is_none());
    read(23);
    assert!(waits().is_none());
    read(25);
    assert_eq!(waits().is_some(), mac);
    let book = root.join(".spool/inbox.json");
    fs::write(book, json!({"always":["page"]}).to_string()).unwrap();
    assert!(waits().is_none(), "Spool does it by itself");
    let kinds = spool(root, &["inbox", "always"], &Value::Null).unwrap();
    let kinds = kinds["always"].as_array().unwrap();
    assert_eq!(kinds.iter().any(|kind| kind["kind"] == "page"), mac);
}

#[test]
fn a_plan_without_its_key_says_which_one_until_the_vault_has_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (mut pool, key) = (pool(), "ZAI_CODING_PLAN_KEY");
    pool["windows"]["glm-week"] = pool["windows"]["claude-week"].clone();
    pool["groups"]["glm"] =
        json!({"billing":"subscription","slots":1,"limit":9,"windows":["glm-week"]});
    pool["resources"]["glm"] = json!({"group":"glm","command":["false"],"units":1,
        "context_bytes":4096,"disabled":true,"env":[key]});
    fs::write(root.join("pool.json"), pool.to_string()).unwrap();
    let says = || {
        let usage = spool(root, &["usage"], &Value::Null).unwrap();
        let mut rows = usage["accounts"].as_array().unwrap().iter();
        let row = rows.find(|row| row["name"] == "GLM Lite").unwrap();
        ["state", "needs_key", "fix"].map(|part| row[part].clone())
    };
    assert_eq!(says(), [json!("needs_key"), json!(key), json!("key")]);
    let made_up = json!(1234567890123456u64);
    spool(root, &["vault", "set", key, "--for", "api.z.ai"], &made_up).unwrap();
    assert_eq!(says(), [json!("off"), Value::Null, json!("turn_on")]);
}

#[test]
fn a_duet_day_reset_before_its_reading_does_not_panic() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("pool.json"), pool().to_string()).unwrap();
    let (at, future) = (now(), now() + 900);
    let day = json!({"remaining_bps":10000,"reset_at":future});
    let reading = json!({"version":1,"observed_at":at,"windows":{"duet-day":day}});
    spool(root, &["observe"], &reading).unwrap();
    let ledger = root.join(".spool/capacity.json");
    let text = fs::read_to_string(&ledger).unwrap();
    let future = future.to_string();
    assert!(text.contains(&future));
    fs::write(&ledger, text.replace(&future, &(at - 60).to_string())).unwrap();
    let usage = spool(root, &["usage"], &Value::Null).unwrap();
    let duet = usage["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "Claude Duet")
        .unwrap();
    let day = duet["limits"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == "duet-day")
        .unwrap();
    assert_eq!(day["state"], "started_over");
}

#[test]
fn control_characters_from_outside_text_stay_out_of_account_rows() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("pool.json"), pool().to_string()).unwrap();
    let (at, reset) = (now(), now() + 2 * 86400);
    let week = json!({"remaining_bps":5400,"reset_at":reset});
    let reading = json!({"version":1,"observed_at":at,"windows":{"claude-week":week}});
    spool(root, &["observe"], &reading).unwrap();
    let ledger = root.join(".spool/capacity.json");
    let mut kept: Value = serde_json::from_slice(&fs::read(&ledger).unwrap()).unwrap();
    kept["claude_page"] = json!({"at":at,"why":"Chrome said so.\n\u{1b}[2J"});
    fs::write(&ledger, kept.to_string()).unwrap();
    let usage = spool(root, &["usage"], &Value::Null).unwrap();
    let duet = usage["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "Claude Duet")
        .unwrap();
    let week = duet["limits"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == "duet-week")
        .unwrap();
    let help = week["help"].as_str().unwrap();
    assert_eq!(help, "Chrome said so.  [2J");
    assert!(!help.chars().any(|c| c.is_control()));
}

#[test]
fn offers_are_named_only_to_those_who_have_an_account_there() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("pool.json"), pool().to_string()).unwrap();
    let more = || spool(root, &["offers"], &Value::Null).unwrap()["more"].clone();
    let before = more();
    let rows = before.as_array().unwrap();
    assert!(!rows.is_empty() && rows.iter().all(|row| row["from"] == "Anthropic"));
    // It is a plan, so nothing is said about paid calls.
    assert!(rows.iter().all(|row| row["part"] != "You pay for an API"));
    // What this computer saw of the first page counts, and only for that one.
    let look = json!({"looked_at":now(),"read_at":now(),"gone":["$100"]});
    let page = rows[0]["page"].as_str().unwrap();
    fs::create_dir_all(root.join(".spool")).unwrap();
    fs::write(
        root.join(".spool/offer-pages.json"),
        json!({page:look}).to_string(),
    )
    .unwrap();
    // `spool init` also writes down accounts that nobody has connected.
    let mut wider = pool();
    let any = wider["resources"].as_object().unwrap().values();
    let mut other = any.clone().next().unwrap().clone();
    other["group"] = json!("codex");
    other["disabled"] = json!(true);
    wider["resources"]["codex"] = other;
    wider["groups"]["codex"] = json!({"billing":"subscription","slots":1});
    fs::write(root.join("pool.json"), wider.to_string()).unwrap();
    let mut after = more();
    assert_eq!(after[0]["gone"], json!(["$100"]));
    assert_eq!(
        (&after[0]["read_at"], &after[0]["old"]),
        (&look["read_at"], &json!(false))
    );
    after[0] = before[0].clone();
    assert_eq!(after, before);
}

#[test]
fn an_organization_is_no_computer_without_a_bill() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut pool = pool();
    let asked = root.join("asked");
    let keep = "import sys; open(sys.argv[1], 'w').write(sys.stdin.read())";
    for (id, billing) in [("openai", "credit"), ("anthropic", "api")] {
        pool["groups"][id] = json!({"billing":billing,"slots":1,"limit":9});
        pool["resources"][id] = json!({"group":id,"units":1,"context_bytes":32768,
            "command":["python3","-I","-S","-c",keep,asked]});
        pool["actions"][id] = json!({"writer":id});
    }
    fs::write(root.join("pool.json"), pool.to_string()).unwrap();
    let turn = ["lead", "--id", "one", "--resource", "openai"];
    let turn = [&turn[..], &["--allow", "credit"]].concat();
    // It gives no answer. What it was told is what counts here.
    let _ = spool(
        root,
        &turn,
        &json!({"version":1,"message":"Who should do this?"}),
    );
    let request: Value = serde_json::from_slice(&fs::read(asked).unwrap()).unwrap();
    let fleet = request["files"]["fleet.json"].as_str().unwrap();
    let fleet: Value = serde_json::from_str(fleet).unwrap();
    let accounts = fleet["accounts"].as_array().unwrap();
    for (id, paid) in [
        ("openai", "money paid in advance, which each call spends"),
        ("anthropic", "money for each call"),
    ] {
        let account = accounts.iter().find(|a| a["id"] == id).unwrap();
        assert_eq!(account["kind"], "Organization");
        assert_eq!(account["paid"], paid);
        assert_eq!(account["cost"], "What a job costs is not known yet.");
    }
}

/// Two plans of one maker can have other models.
#[cfg(unix)]
#[test]
fn each_plan_offers_the_models_that_its_own_tool_listed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = "import json, os, sys, time\n\
        own = os.environ.get('CODEX_HOME', '')\n\
        models = ['gpt-7-codex'] if own == '/second' else ['gpt-6-codex']\n\
        offer = lambda id: dict(model=id, effort='low', efforts=['low'])\n\
        listed = dict({id: offer(id) for id in models}, default=offer(models[0]))\n\
        window = dict(remaining_bps=9000, reset_at=int(time.time()) + 9999)\n\
        print(json.dumps(dict(version=1, observed_at=int(time.time()), windows={sys.argv[1]: window},\n\
                              models=dict(codex=listed))))\n";
    let file = root.join("source.py");
    fs::write(&file, source).unwrap();
    let file = file.to_str().unwrap();
    let of = |words: &[&str]| words.iter().map(|word| json!(word)).collect::<Vec<_>>();
    let mut pool = pool();
    pool["windows"]["codex-week"] = json!({"kind":"observed","limit":100,"max_age_seconds":300});
    pool["windows"]["codex-2-week"] = json!({"kind":"observed","limit":100,"max_age_seconds":300});
    pool["groups"]["codex"] =
        json!({"billing":"subscription","slots":1,"limit":100,"windows":["codex-week"]});
    pool["groups"]["codex-2"] =
        json!({"billing":"subscription","slots":1,"limit":100,"windows":["codex-2-week"]});
    for (name, week, folder) in [
        ("codex", "codex-week", None),
        ("codex-2", "codex-2-week", Some("CODEX_HOME=/second")),
    ] {
        let mut command = of(&["python3", "-I", "-S", "worker.py", "codex"]);
        if let Some(folder) = folder {
            command.splice(0..0, of(&["env", folder]));
        }
        pool["resources"][name] =
            json!({"command":command,"group":name,"units":1,"context_bytes":8192});
        pool["actions"][name] = json!({"writer":name});
        let mut collector = of(&["python3", "-I", "-S", file, week]);
        if let Some(folder) = folder {
            collector.splice(0..0, of(&["env", folder]));
        }
        pool["collectors"][name] = json!({"command":collector,"windows":[week]});
    }
    fs::write(root.join("pool.json"), pool.to_string()).unwrap();
    fs::write(root.join("worker.py"), "print('{}')\n").unwrap();
    for last in ["codex", "codex-2"] {
        for name in ["codex", "codex-2", last] {
            spool(
                root,
                &["usage", "--refresh", "--collector", name],
                &Value::Null,
            )
            .unwrap();
        }
        let said = spool(root, &["models"], &Value::Null).unwrap();
        let rows = said["offered"].as_array().unwrap().iter();
        let mut rows: Vec<_> = rows
            .filter(|row| row["account"] != "claude")
            .map(|row| (row["account"].clone(), row["model"].clone()))
            .collect();
        rows.sort_by_key(|row| row.0.to_string());
        assert_eq!(
            rows,
            [
                (json!("codex"), json!("GPT-6-Codex")),
                (json!("codex-2"), json!("GPT-7-Codex"))
            ],
            "{said}"
        );
    }
}

#[test]
fn one_subscription_reading_does_not_fill_the_other_account() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut pool = pool();
    for (id, title, window) in [
        ("grok", "Grok Personal", "grok-week"),
        ("grok-team", "Grok Team", "grok-team-week"),
    ] {
        pool["windows"][window] = json!({"kind":"observed","limit":100,"max_age_seconds":300});
        pool["groups"][id] =
            json!({"name":title,"billing":"subscription","slots":1,"limit":100,"windows":[window]});
        pool["resources"][id] =
            json!({"group":id,"command":["false"],"units":1,"context_bytes":4096});
    }
    fs::write(root.join("pool.json"), pool.to_string()).unwrap();
    let at = now();
    let reset = at + 2 * 86400;
    let other_reset = at + 5 * 86400;
    let read = |body: Value| spool(root, &["observe"], &body).unwrap();
    let accounts = |report: &Value, name: &str, id: &str, window: &str| {
        let matches: Vec<_> = report["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["id"] == id)
            .collect();
        assert_eq!(matches.len(), 1, "{report}");
        let row = matches[0];
        assert_eq!(row["name"], name);
        assert_eq!(row["groups"], json!([id]));
        let limits = row["limits"].as_array().unwrap();
        let limit = limits
            .iter()
            .find(|reading| reading["id"] == window)
            .unwrap();
        assert!(
            limits
                .iter()
                .all(|reading| reading["id"] == window || reading["id"] == "own")
        );
        limit.clone()
    };
    read(json!({"version":1,"observed_at":at,"windows":{
        "grok-week":{"remaining_bps":0,"reset_at":reset}
    }}));
    let before = spool(root, &["usage"], &Value::Null).unwrap();
    let personal = accounts(&before, "Grok Personal", "grok", "grok-week");
    let team = accounts(&before, "Grok Team", "grok-team", "grok-team-week");
    assert_eq!(personal["state"], "used_up");
    assert_eq!(personal["percent_left"].as_f64(), Some(0.0));
    assert_eq!(personal["resets_at"], reset);
    assert_eq!(team["state"], "unread");
    assert!(team["percent_left"].is_null());
    assert!(team["resets_at"].is_null());

    read(json!({"version":1,"observed_at":at,"windows":{
        "grok-team-week":{"remaining_bps":8800,"reset_at":other_reset}
    }}));
    for command in ["usage", "status"] {
        let after = spool(root, &[command], &Value::Null).unwrap();
        let personal = accounts(&after, "Grok Personal", "grok", "grok-week");
        let team = accounts(&after, "Grok Team", "grok-team", "grok-team-week");
        assert_eq!(personal["state"], "used_up");
        assert_eq!(personal["percent_left"].as_f64(), Some(0.0));
        assert_eq!(personal["resets_at"], reset);
        assert_eq!(team["state"], "current");
        assert_eq!(team["percent_left"].as_f64(), Some(88.0));
        assert_eq!(team["resets_at"], other_reset);
    }
}
