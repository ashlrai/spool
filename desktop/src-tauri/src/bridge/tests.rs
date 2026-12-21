use super::*;
use std::fs;

fn request(data: Value) -> Request {
    serde_json::from_value(data).unwrap()
}

#[test]
fn requests_do_not_accept_paths_or_commands() {
    for data in [
        json!({"op":"run","args":["hello"]}),
        json!({"op":"choose","path":"/untrusted"}),
        json!({"op":"submit","id":"abc","priority":1,"draft":"abc","mission":"other"}),
        json!({"op":"control","action":"settle","id":"test"}),
        json!({"op":"settings","access":{"trusted":true,"autoRefresh":true,"allIn":true,"rolling":[],"allow":["api"]}}),
    ] {
        assert!(
            serde_json::from_value::<Request>(data.clone()).is_err(),
            "{data}"
        );
    }
    for bad in ["", "-h", "value/second", "aa,bb", "task\n"] {
        assert!(identifier(bad).is_err());
    }
}

#[test]
fn pool_trust_is_scoped_to_path_and_contents() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("pool.json");
    fs::write(&path, b"{}")?;
    let mut ws = Workspace::open(&path)?;
    assert!(ws.trusted().is_err());
    ws.configure(Access {
        trusted: true,
        auto_refresh: true,
        ..Access::default()
    })?;
    ws.save(root.path())?;
    ws.validate(&ws.token)?;
    assert!(
        ws.configure(Access {
            trusted: false,
            all_in: true,
            ..Access::default()
        })
        .is_err()
    );
    assert!(
        ws.configure(Access {
            trusted: true,
            rolling: vec!["week".into()],
            ..Access::default()
        })
        .is_err()
    );
    let other = root.path().join("other.json");
    fs::write(&other, b"{}")?;
    assert_ne!(Workspace::open(&other)?.token, ws.token);
    fs::write(&path, b"{ }")?;
    assert!(ws.validate(&ws.token).is_err());
    Ok(())
}

fn setup(root: &Path) -> Result<Bridge> {
    let exe = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("binaries")
        .join(format!(
            "spool-{}{}",
            env!("SPOOL_BUILD_TARGET"),
            std::env::consts::EXE_SUFFIX
        ));
    ensure!(exe.is_file(), "Run npm run prepare:engine -- --debug");
    Ok(Bridge::new(
        Engine(exe),
        root.join("app"),
        root.join("pool.json"),
    ))
}

fn local_workspace(root: &Path, app: &Bridge) -> Result<Workspace> {
    let path = root.join("pool.json");
    let pool = json!({
        "version":1,"default":"solo",
        "groups":{"cpu":{"billing":"local","slots":1,"limit":3}},
        "resources":{"local":{"group":"cpu","command":["unused"],"units":1,"context_bytes":8192}},
        "actions":{"solo":{"writer":"local"}}
    });
    fs::write(&path, serde_json::to_vec(&pool)?)?;
    let mut ws = Workspace::open(&path)?;
    ws.access.trusted = true;
    app.select(ws.clone())?;
    Ok(ws)
}

#[test]
fn new_factory_reports_only_enabled_workers_and_leaves_the_previous_team_untouched() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let original = local_workspace(root.path(), &app)?;
    let contents = fs::read(&original.file)?;
    let team = app.handle(&original.token, Request::TeamInit { share_all: false })?;
    let create = |name: &str, model: &str, track: &[&str], connect: &[&str]| {
        let factory: Factory = serde_json::from_value(json!({
            "name":name,"model":model,"port":null,"peers":[],"allIn":!connect.is_empty(),
            "track":track,"connect":connect,"glmModel":""
        }))?;
        app.create_factory(factory, root.path(), None)
    };
    let empty = create("empty", "", &[], &[])?;
    assert_eq!(empty["enabled"], json!([]));
    assert_eq!(empty["tracking"], false);
    let tracking = create("tracking", "", &["codex"], &[])?;
    assert_eq!(tracking["tracking"], true);
    assert_eq!(tracking["enabled"], json!([]));
    assert_eq!(tracking["workspace"]["access"]["allIn"], false);
    let tracked_pool = root.path().join("tracking/pool.json");
    let tracked_bytes = fs::read(&tracked_pool)?;
    assert!(create("tracking", "", &["codex"], &["codex"]).is_err());
    assert_eq!(tracked_bytes, fs::read(tracked_pool)?);
    let connected = create("connected", "", &["codex"], &["codex"])?;
    assert_eq!(connected["enabled"], json!(["codex"]));
    assert_eq!(connected["workspace"]["access"]["allIn"], true);
    let token = connected["workspace"]["token"].as_str().unwrap();
    let preview = app.handle(token, Request::FirstMission {})?;
    assert_eq!(preview["id"], "first-repair");
    assert_eq!(preview["writable"], json!(["slots.py"]));
    assert_eq!(
        app.handle(token, Request::Snapshot { refresh: false })?["queue"]["jobs"],
        json!([])
    );
    let local = create("offline", "example", &["codex"], &[])?;
    assert!(app.handle(token, Request::FirstMission {}).is_err());
    assert_eq!(local["tracking"], true);
    assert_eq!(local["enabled"], json!(["ollama"]));
    assert_eq!(local["workspace"]["access"]["allIn"], false);
    assert_eq!(contents, fs::read(&original.file)?);
    assert_eq!(
        team,
        app.engine
            .json(Some(&original.file), &["team", "status"], None)?
    );
    Ok(())
}

#[test]
fn dispatch_and_access_changes_are_mutually_exclusive() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    let revoke = || {
        app.handle(
            &ws.token,
            Request::Settings {
                access: Access::default(),
            },
        )
    };
    // Hold the same read guard as a running worker. The selection must
    // fail before creating or running a practice factory.
    let active = app.session.read().unwrap();
    assert!(revoke().is_err());
    assert!(
        app.handle(
            "",
            Request::Practice {
                challenge: "demo".into()
            }
        )
        .is_err()
    );
    assert!(!app.data.join("practice").exists());
    assert!(app.workspace(&ws.token)?.access.trusted);
    drop(active);

    let switching = app.session.write().unwrap();
    assert!(app.handle(&ws.token, Request::History {}).is_err());
    assert!(
        app.handle(&ws.token, Request::Snapshot { refresh: true })
            .is_err()
    );
    assert!(
        app.handle(
            &ws.token,
            Request::Control {
                action: Control::Pause,
                id: None
            }
        )
        .is_err()
    );
    assert_eq!(
        app.handle(&ws.token, Request::Snapshot { refresh: false })?["queue"]["paused"],
        false
    );
    drop(switching);
    assert_eq!(revoke()?["access"]["trusted"], false);
    assert!(
        app.handle(
            &ws.token,
            Request::Work {
                jobs: 1,
                seconds: 0
            }
        )
        .is_err()
    );
    assert!(app.handle(&ws.token, Request::History {}).is_err());
    Ok(())
}

#[test]
fn unsupported_or_repeated_returns_leave_the_saved_grant_unchanged() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let mut ws = local_workspace(root.path(), &app)?;
    let saved = fs::read(app.data.join("workspace.json"))?;
    for ids in [vec!["week"], vec!["week", "week"]] {
        let access = Access {
            trusted: true,
            all_in: true,
            rolling: ids.into_iter().map(str::to_owned).collect(),
            ..Access::default()
        };
        assert!(app.handle(&ws.token, Request::Settings { access }).is_err());
        assert!(!app.workspace(&ws.token)?.access.all_in);
        assert_eq!(fs::read(app.data.join("workspace.json"))?, saved);
    }
    ws.configure(Access {
        trusted: true,
        all_in: true,
        rolling: vec!["week".into()],
        ..Access::default()
    })?;
    ws.validate_rolling(&json!({"recovery_windows":["week", "model"]}))?;
    assert!(
        ws.validate_rolling(&json!({"recovery_windows":["model"]}))
            .is_err()
    );
    assert!(ws.validate_rolling(&json!({})).is_err());
    Ok(())
}

#[test]
fn identical_source_in_another_checkout_cannot_replace_a_confirmed_preview() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    let mission = json!({
        "version":1,"family":"demo","goal":"small change","root":".",
        "files":["code"],"writable":["code"],"verify":["check","main"],
        "guards":[{"verify":["guard","other"],"timeout_ms":2000}],
        "budget":1,"timeout_ms":1000
    });
    let preview = |folder: &str| -> Result<Value> {
        let checkout = root.path().join(folder);
        fs::create_dir(&checkout)?;
        fs::write(checkout.join("code"), "original")?;
        let path = checkout.join("mission.json");
        fs::write(&path, serde_json::to_vec(&mission)?)?;
        app.draft(&ws, path, "first")
    };
    let first = preview("one")?;
    let second = preview("two")?;
    assert_eq!(first["inputHash"], second["inputHash"]);
    assert_ne!(first["token"], second["token"]);
    assert_eq!(
        first["root"],
        json!(root.path().join("one").canonicalize()?)
    );
    assert_eq!(first["guards"], 1);
    assert_eq!(first["guardCommands"], json!([["guard", "other"]]));
    assert_eq!(first["verifyFiles"], json!([]));
    assert_eq!(first["attempts"], 1);
    let submit = |view: &Value| {
        app.handle(
            &ws.token,
            Request::Submit {
                draft: view["token"].as_str().unwrap().to_owned(),
                id: "first".into(),
                priority: 0,
            },
        )
    };
    assert!(submit(&first).is_err());
    assert_eq!(submit(&second)?["status"], "queued");
    Ok(())
}

#[test]
fn a_cli_leader_turn_requires_explicit_resume_with_matching_grants_after_a_restart() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let script = root.path().join("stand_in.py");
    fs::write(
        &script,
        r#"
import json, pathlib, sys, time
home = pathlib.Path(__file__).parent
name = sys.argv[1]
with (home / "calls").open("a") as out:
    print(name, file=out)
if name == "meter":
    reset = int(pathlib.Path(__file__).stat().st_mtime) + 86400
    print(json.dumps(dict(version=1, observed_at=int(time.time()),
        windows={"week":dict(remaining_bps=8000, reset_at=reset)})))
elif "--probe" in sys.argv:
    if name == "backup" and not (home / "ready").exists():
        print(json.dumps(dict(version=1, state="unavailable", evidence="worker_unavailable")))
    else:
        print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
elif name == "primary":
    sys.stdin.buffer.read()
    print('{"version":1,"status":"quota_paused"}')
    sys.exit(75)
else:
    sys.stdin.buffer.read()
    answer = json.dumps(dict(answer="Back online.", action="usage"))
    print(json.dumps(dict(brief="ok", edits={"answer.json":answer})))
"#,
    )?;
    let py = if cfg!(windows) { "python" } else { "python3" };
    let cmd = |k: &str| json!([py, "-I", "-S", script, k]);
    let resource = |k: &str| {
        json!({
            "group":k, "units":1, "probe":true, "context_bytes":8192, "command":cmd(k)
        })
    };
    let pool = json!({
        "version":1, "default":"first",
        "windows":{"week":{"kind":"observed","limit":100,"max_age_seconds":300}},
        "collectors":{"usage":{"windows":["week"],"command":cmd("meter")}},
        "groups":{
            "primary":{"billing":"subscription","slots":1,"limit":100},
            "backup":{"billing":"subscription","slots":1,"limit":100,"windows":["week"]}
        },
        "resources":{"primary":resource("primary"),"backup":resource("backup")},
        "actions":{"first":{"writer":"primary"},"next":{"writer":"backup"}}
    });
    fs::write(&app.default_pool, serde_json::to_vec(&pool)?)?;
    let first = app.engine.json(
        Some(&app.default_pool),
        &[
            "lead",
            "--id",
            "from-cli",
            "--resource",
            "primary,backup",
            "--live",
            "--all-in",
            "--rolling-return",
            "week",
        ],
        Some(json!({"version":1,"message":"Which allowance is left?"})),
    )?;
    assert_eq!(first["status"], "paused");
    let calls = || fs::read(root.path().join("calls"));
    let baseline = calls()?;
    let ws = app.handle("", Request::Bootstrap {})?;
    let token = ws["token"].as_str().unwrap();
    let access = |all_in: bool| Request::Settings {
        access: Access {
            trusted: true,
            all_in,
            auto_refresh: false,
            monitor_compute: false,
            monitor_offers: false,
            redeem_free: false,
            rolling: if all_in { vec!["week".into()] } else { vec![] },
        },
    };
    let resume = || Request::ResumeLead {
        id: "from-cli".into(),
    };
    app.handle(token, access(false))?;
    assert!(app.handle(token, resume()).is_err());
    let full = app.handle(token, access(true))?;
    assert_eq!(full["access"]["rolling"], json!(["week"]));
    drop(app);

    let reopened = setup(root.path())?;
    assert_eq!(reopened.handle("", Request::Bootstrap {})?, full);
    let history = reopened.handle(token, Request::History {})?;
    assert_eq!(history["turns"][0]["id"], "from-cli");
    assert_eq!(
        history["turns"][0]["resume"],
        json!({"allIn":true,"live":true})
    );
    assert_eq!(calls()?, baseline);
    fs::write(root.path().join("ready"), b"")?;
    let resumed = reopened.handle(token, resume())?;
    assert_eq!(resumed["status"], "verified");
    assert_eq!(resumed["writer"], "backup");
    assert_eq!(resumed["answer"], "Back online.");
    assert_eq!(resumed["units"], 2);
    let history = reopened.handle(token, Request::History {})?;
    assert!(history["turns"][0]["resume"].is_null());
    Ok(())
}

#[test]
fn offline_challenge_and_relaunch_use_the_same_checked_evidence() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    assert!(app.handle("", Request::Bootstrap {})?.is_null());
    let challenges = app.handle("", Request::Catalog {})?;
    let challenge = challenges["challenges"][0]["id"].as_str().unwrap();
    let ws = app.handle(
        "",
        Request::Practice {
            challenge: challenge.into(),
        },
    )?;
    let token = ws["token"].as_str().unwrap();
    let result = app.handle(token, Request::Snapshot { refresh: true })?;
    assert_eq!(result["queue"]["counts"]["verified"], 1);
    let job = &result["queue"]["jobs"][0];
    let id = job["id"].as_str().unwrap().to_owned();
    let trace = app.handle(
        token,
        Request::Trace {
            run: job["run"].as_str().unwrap().to_owned(),
        },
    )?;
    assert!(
        trace
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["event"] == "check")
    );
    let entry = app.handle(token, Request::Export { id: id.clone() })?;
    assert_eq!(entry["challenge"], challenge);
    assert!(
        app.handle(token, Request::Patch { id: id.clone() })?["patch"]
            .as_str()
            .unwrap()
            .contains("diff --git")
    );
    drop(app);
    let reopened = setup(root.path())?;
    assert_eq!(reopened.handle("", Request::Bootstrap {})?, ws);
    assert_eq!(reopened.handle(token, Request::Export { id })?, entry);
    Ok(())
}

#[test]
fn a_changed_preview_cannot_publish_and_an_untrusted_pool_cannot_execute() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let kit = root.path().join("trial");
    let catalog = app.handle("", Request::Catalog {})?;
    let challenge = catalog["challenges"][0]["id"].as_str().unwrap();
    app.engine.json(
        None,
        &[
            "community",
            "prepare",
            challenge,
            path_str(&kit)?,
            "--practice",
        ],
        None,
    )?;
    let view = app.select(Workspace::open(&kit.join("pool.json"))?)?;
    let token = view["token"].as_str().unwrap();
    assert!(
        app.handle(
            token,
            Request::Work {
                jobs: 1,
                seconds: 0
            }
        )
        .is_err()
    );
    assert!(
        app.handle(token, Request::Snapshot { refresh: true })
            .is_err()
    );
    assert!(app.handle(token, Request::FirstMission {}).is_err());
    app.handle(token,request(json!({"op":"settings","access":{"trusted":true,"allIn":false,"autoRefresh":false,"rolling":[]}})))?;
    let draft = app.handle(token, Request::FirstMission {})?;
    let path = kit.join(draft["writable"][0].as_str().unwrap());
    let before = fs::read(&path)?;
    let submit = || {
        app.handle(
            token,
            Request::Submit {
                draft: draft["token"].as_str().unwrap().into(),
                id: "first".into(),
                priority: 0,
            },
        )
    };
    fs::write(&path, b"changed\n")?;
    assert!(submit().is_err());
    assert_eq!(
        app.handle(token, Request::Snapshot { refresh: false })?["queue"]["jobs"],
        json!([])
    );
    fs::write(&path, before)?;
    assert_eq!(submit()?["status"], "queued");
    assert!(submit().is_err());
    assert_eq!(
        app.handle(
            token,
            Request::Work {
                jobs: 1,
                seconds: 0
            }
        )?["counts"]["verified"],
        1
    );
    fs::write(kit.join("pool.json"), "{}")?;
    assert!(
        app.handle(token, Request::Snapshot { refresh: false })
            .is_err()
    );
    Ok(())
}

#[test]
fn a_team_mission_uses_the_selected_file_and_pinned_queue_path_only() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    app.handle(&ws.token, Request::TeamInit { share_all: true })?;
    let team = app.handle(
        &ws.token,
        Request::TeamSend {
            id: "request".into(),
            to: "local".into(),
            reply_to: None,
            text: "PRIVATE_EXTERNAL_INPUT".into(),
        },
    )?;
    let pool = team["pool_sha256"].as_str().unwrap();
    let revision = team["revision"].as_u64().unwrap();
    let path = root.path().join("mission.json");
    let code = root.path().join("code");
    fs::write(&code, "original")?;
    fs::write(
        &path,
        serde_json::to_vec(&json!({
            "version":1,"family":"demo","goal":"small change","root":".",
            "files":["code"],"writable":["code"],"allow_resources":["local"],
            "verify":["check","main"],"budget":1,"timeout_ms":1000
        }))?,
    )?;
    let prepare = || mission::review(&app.engine, &ws, path.clone(), pool, revision, "request");
    let preview = app.store_draft(&ws, prepare()?)?;
    let mailbox = root
        .path()
        .join(".spool/team")
        .join(pool)
        .join("state.json");
    let before = fs::read(&mailbox)?;
    assert_eq!(
        preview["handoff"],
        json!({"id":"request","agent":"local","worker":"local","revision":revision})
    );
    assert!(!preview.to_string().contains("PRIVATE_EXTERNAL_INPUT"));
    assert_eq!(preview["goal"], "small change");
    let token = preview["token"].as_str().unwrap();
    let job = preview["id"].as_str().unwrap();
    assert!(job.starts_with("team-"));
    assert!(app.submit(&ws, token, "other", 0).is_err());
    assert!(app.submit(&ws, token, job, 1).is_err());
    fs::write(&code, "changed")?;
    assert!(app.submit(&ws, token, job, 0).is_err());
    fs::write(&code, "original")?;
    assert_eq!(app.submit(&ws, token, job, 0)?["status"], "queued");
    assert!(app.submit(&ws, token, job, 0).is_err());
    assert!(prepare().is_err());
    let linked = app.handle(&ws.token, Request::Team {})?;
    assert_eq!(linked["messages"][0]["job"], job);
    let queue = app.handle(&ws.token, Request::Snapshot { refresh: false })?;
    assert_eq!(queue["queue"]["jobs"][0]["id"], job);
    assert_eq!(queue["queue"]["jobs"][0]["status"], "queued");
    // Recreate a stop between queue publication and the mailbox commit.
    // A new app has neither the old preview nor the original checkout.
    fs::write(&mailbox, before)?;
    fs::remove_file(&path)?;
    fs::remove_file(&code)?;
    drop(app);
    let reopened = setup(root.path())?;
    reopened.handle("", Request::Bootstrap {})?;
    let recovered = reopened.handle(&ws.token, Request::Team {})?;
    assert_eq!(recovered["messages"][0]["job"], job);
    let queue = reopened.handle(&ws.token, Request::Snapshot { refresh: false })?;
    assert_eq!(queue["queue"]["jobs"].as_array().unwrap().len(), 1);
    assert_eq!(queue["queue"]["jobs"][0]["status"], "queued");
    assert!(
        serde_json::from_value::<Request>(json!({
            "op":"chooseTeamMission","poolSha256":pool,"revision":revision,"messageId":"request",
            "path":path
        }))
        .is_err()
    );
    Ok(())
}
