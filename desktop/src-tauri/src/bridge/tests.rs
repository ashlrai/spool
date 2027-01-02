use super::*;
use crate::{requests::CaseFormat, session::keep};
use sha2::{Digest, Sha256};
use std::fs;

fn request(data: Value) -> Request {
    serde_json::from_value(data).unwrap()
}

#[test]
fn queue_parallelism_is_automatic_only_when_no_limit_is_given() {
    assert!(matches!(
        request(json!({"op":"work","seconds":15})),
        Request::Work { jobs: None, .. }
    ));
    assert!(matches!(
        request(json!({"op":"work","seconds":15,"jobs":3})),
        Request::Work { jobs: Some(3), .. }
    ));
    assert_eq!(
        queue_work_args(None, "15", "allowed.json"),
        [
            "queue",
            "work",
            "--for-seconds",
            "15",
            "--live",
            "--learn",
            "--allowed-pool",
            "allowed.json"
        ]
    );
    assert_eq!(
        queue_work_args(Some("3"), "15", "allowed.json"),
        [
            "queue",
            "work",
            "--jobs",
            "3",
            "--for-seconds",
            "15",
            "--live",
            "--learn",
            "--allowed-pool",
            "allowed.json"
        ]
    );
}

#[test]
fn requests_do_not_accept_paths_or_commands() {
    for data in [
        json!({"op":"run","args":["hello"]}),
        json!({"op":"choose","path":"/untrusted"}),
        json!({"op":"checkCase","path":"untrusted.json"}),
        json!({"op":"saveCheckedCase","caseSha256":"a".repeat(64),"format":"json","path":"out.json"}),
        json!({"op":"saveCheckedCase","caseSha256":"a".repeat(64),"format":"json","values":[1,2,3,4]}),
        json!({"op":"saveCheckedCase","caseSha256":"a".repeat(64),"format":"--out"}),
        json!({"op":"submit","id":"abc","priority":1,"draft":"abc","mission":"other"}),
        json!({"op":"control","action":"settle","id":"test"}),
        json!({"op":"keyImport","clean":true,"file":"/untrusted/.env"}),
        json!({"op":"accountAdd","name":"work","owners":["acme"],"email":"","sshKey":"/untrusted"}),
        json!({"op":"settings","access":{"trusted":true,"autoRefresh":true,"allIn":true,"allow":["api"]}}),
        json!({"op":"allow","access":{"trusted":true,"autoRefresh":true,"allIn":true}}),
        json!({"op":"openFactory","id":"a","pool":"/untrusted/pool.json"}),
        json!({"op":"improveDraft","aim":"","project":"/untrusted"}),
        json!({"op":"improveStart","seconds":60,"program":"/untrusted/improve.json"}),
        json!({"op":"nameFactory","id":"a","name":"b","pool":"/untrusted/pool.json"}),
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
    keep(root.path(), "workspace.json", &ws)?;
    ws.validate(&ws.token)?;
    assert!(
        ws.configure(Access {
            trusted: false,
            all_in: true,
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

/// Run a script before every command of the real engine, in the folder of the pool.
#[cfg(unix)]
fn wrap(root: &Path, app: &mut Bridge, script: &str) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let engine = std::mem::replace(&mut app.engine.0, root.join("wrapped"));
    let (root, engine) = (root.display(), engine.display());
    fs::write(
        &app.engine.0,
        format!("#!/bin/sh\ncd '{root}'\n{script}\nexec '{engine}' \"$@\"\n"),
    )?;
    fs::set_permissions(&app.engine.0, fs::Permissions::from_mode(0o700))?;
    Ok(())
}
#[cfg(unix)]
fn until(done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(30));
        thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(unix)]
#[test]
fn console_setup_requires_review_before_opening_the_local_sign_in() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut app = setup(root.path())?;
    let original = local_workspace(root.path(), &app)?;
    let worker = root.path().join("worker.py");
    rewrite(&original.file, |pool| {
        pool["resources"]["local"]["command"] = json!(["python3", "-I", worker, "unused"]);
    })?;
    let mut ws = Workspace::open(&original.file)?;
    app.select(ws.clone())?;
    wrap(
        root.path(),
        &mut app,
        r#"
if [ "$3" = access ]; then
    [ "$#" = 7 ] && [ "$4 $5 $6 $7" = "--sign-in claude-console --host local" ] || exit 2
    touch signed-in
    printf '{"state":"ok"}\n'
    exit 0
fi
"#,
    )?;
    let prepare = |model: &str| Request::PrepareConsole {
        model: model.into(),
    };
    let sign_in = || Request::SignInConsole {};
    let folder = root.path().join(".spool/claude-console");
    assert!(app.handle(&ws.token, prepare("claude-sonnet-5-6")).is_err());
    assert!(app.handle(&ws.token, sign_in()).is_err());
    assert!(!folder.exists());
    ws.configure(all_in())?;
    app.select(ws.clone())?;
    assert!(app.handle(&ws.token, prepare("--help")).is_err());
    assert!(!folder.exists());
    let receipt = app.handle(&ws.token, prepare("claude-sonnet-5-6"))?;
    assert_eq!(receipt["connected"], json!(["claude-console"]));
    assert!(folder.is_dir());
    assert!(app.handle(&ws.token, sign_in()).is_err());
    let changed = app.handle("", Request::Bootstrap {})?;
    let token = changed["token"].as_str().unwrap();
    assert_ne!(token, ws.token);
    assert_eq!(changed["access"]["trusted"], false);
    assert!(app.handle(token, sign_in()).is_err());
    assert!(!root.path().join("signed-in").exists());
    app.handle(token, Request::Allow {})?;
    assert_eq!(app.handle(token, sign_in())?["state"], "ok");
    assert!(root.path().join("signed-in").is_file());
    Ok(())
}

#[cfg(unix)]
#[test]
fn sign_in_monitor_respects_trust_readings_and_all_in() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut app = setup(root.path())?;
    let mut ws = local_workspace(root.path(), &app)?;
    wrap(
        root.path(),
        &mut app,
        r#"if [ "$3" = access ]; then
    printf '%s\n' "$@" > sign-ins
    printf '{}\n'
    exit 0
fi"#,
    )?;
    let calls = root.path().join("sign-ins");
    assert!(app.check_sign_ins(&ws.token)?.is_null());
    assert!(!calls.exists());

    ws.access.trusted = false;
    app.select(ws.clone())?;
    assert!(app.check_sign_ins(&ws.token).is_err());
    assert!(!calls.exists());

    ws.access.trusted = true;
    ws.access.auto_refresh = true;
    app.select(ws.clone())?;
    app.check_sign_ins(&ws.token)?;
    assert!(fs::read_to_string(&calls)?.ends_with("access\n--if-idle\n"));

    ws.access.all_in = true;
    app.select(ws.clone())?;
    app.check_sign_ins(&ws.token)?;
    assert!(fs::read_to_string(&calls)?.ends_with("access\n--if-idle\n--fleet\n"));
    Ok(())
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
        app.handle(
            token,
            Request::Snapshot {
                refresh: false,
                since: 0
            }
        )?["queue"]["jobs"],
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
fn a_key_goes_in_and_no_operation_brings_it_back() -> Result<()> {
    const VALUE: &str = "sk-made-up-0123456789";
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    let ask = |data: Value| match app.handle(&ws.token, request(data)) {
        Ok(reply) => reply.to_string(),
        Err(error) => format!("refused: {error:#}"),
    };
    let add = |name: &str, hosts: &[&str], open: bool| {
        ask(json!({"op":"keyAdd","name":name,"hosts":hosts,"open":open,"secret":VALUE}))
    };
    let account = |name: &str, owner: &str, email: &str| {
        ask(json!({"op":"accountAdd","name":name,"owners":[owner],"email":email,"sshKey":null}))
    };
    let mut good = vec![
        add("MY_KEY", &["a.dev", "b.dev"], false),
        add("work/OPEN_KEY", &[], true),
        account("work", "acme", "a@acme.dev"),
    ];
    // Without a window nobody can choose a file, so nothing changes.
    if !cfg!(feature = "window") {
        good.extend([
            ask(json!({"op":"keyImport","clean":true})),
            ask(json!({"op":"accountAdd","name":"work","owners":["b"],"email":"","sshKey":true})),
        ]);
    }
    good.push(ask(json!({"op":"keys"})));
    assert!(good.iter().all(|r| !r.starts_with("refused")), "{good:?}");
    let all: Value = serde_json::from_str(&good[good.len() - 1])?;
    assert_eq!(all["keys"][0]["hosts"], json!(["a.dev", "b.dev"]));
    assert_eq!(all["keys"][1]["given"], "itself");
    assert_eq!(all["accounts"][0]["owners"], json!(["acme"]));
    // What looks like an option stays a name, and no name begins like one.
    let spaced = format!("{VALUE} b");
    let bad = [
        add("MY_KEY", &["no host"], false),
        add("--open", &["a.dev"], false),
        add("MY_KEY", &["a.dev"], true),
        ask(json!({"op":"keyAdd","name":"MY_KEY","hosts":["a.dev"],"open":false,"secret":spaced})),
        account("--help", "acme", ""),
        account("work", "--email=x", ""),
        ask(json!({"op":"keyForget","name":"NO_KEY"})),
    ];
    assert!(bad.iter().all(|r| r.starts_with("refused")), "{bad:?}");
    let gone = [
        ask(json!({"op":"keyForget","name":"MY_KEY"})),
        ask(json!({"op":"accountForget","name":"work"})),
        ask(json!({"op":"keys"})),
    ];
    assert!(!gone[2].contains("MY_KEY") && !gone[2].contains("acme"));
    let said = [&good[..], &bad, &gone].concat().join("\n");
    assert!(!said.contains(VALUE), "{said}");
    // These are all operations about keys, and every one was asked above.
    let named = |line: &&str| {
        line.starts_with(|c: char| c.is_ascii_uppercase())
            && ["Key", "Secret", "Vault"]
                .iter()
                .any(|word| line.contains(word))
    };
    let lines = include_str!("../requests.rs").lines();
    let all: Vec<_> = lines
        .filter_map(|l| l.strip_prefix("    "))
        .filter(named)
        .collect();
    assert_eq!(all, ["Keys {},", "KeyAdd {", "KeyImport {", "KeyForget {"]);
    Ok(())
}

#[test]
fn keys_and_accounts_stay_closed_until_the_pool_is_reviewed() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let mut ws = local_workspace(root.path(), &app)?;
    ws.access.trusted = false;
    app.select(ws.clone())?;
    for data in [
        json!({"op":"keys"}),
        json!({"op":"keyAdd","name":"MY_KEY","hosts":["a.dev"],"open":false,"secret":"made-up-value"}),
        json!({"op":"keyImport","clean":false}),
        json!({"op":"keyForget","name":"MY_KEY"}),
        json!({"op":"accountAdd","name":"work","owners":["acme"],"email":"","sshKey":null}),
        json!({"op":"accountForget","name":"work"}),
    ] {
        let refused = app.handle(&ws.token, request(data.clone())).unwrap_err();
        assert!(refused.to_string().contains("Review this pool"), "{data}");
    }
    // This person's folder knows where the factory is and which Spool ran, and nothing else.
    let kept = fs::read_dir(root.path().join("config/spool"))?;
    let mut kept = kept
        .map(|file| Ok(file?.file_name()))
        .collect::<Result<Vec<_>>>()?;
    kept.sort();
    assert_eq!(kept, ["factories", "version.json"]);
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
    // Hold the same guards as a running worker. The selection must
    // fail before creating or running a practice factory.
    let active = (app.session.read().unwrap(), app.worker.lock().unwrap());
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
        app.handle(
            &ws.token,
            Request::Snapshot {
                refresh: true,
                since: 0
            }
        )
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
        app.handle(
            &ws.token,
            Request::Snapshot {
                refresh: false,
                since: 0
            }
        )?["queue"]["paused"],
        false
    );
    drop(switching);
    // Without work, a slow read of a computer that is off only delays a change.
    let session = &app.session;
    std::thread::scope(|scope| {
        let (started, reading) = std::sync::mpsc::channel();
        scope.spawn(move || {
            let _read = session.read().unwrap();
            started.send(()).unwrap();
            thread::sleep(Duration::from_secs(2));
        });
        reading.recv()?;
        assert_eq!(revoke()?["access"]["trusted"], false);
        anyhow::Ok(())
    })?;
    assert!(
        app.handle(
            &ws.token,
            Request::Work {
                jobs: Some(1),
                seconds: 0,
                keep: false
            }
        )
        .is_err()
    );
    assert!(app.handle(&ws.token, Request::History {}).is_err());
    Ok(())
}

#[test]
fn a_pool_that_moved_while_it_was_open_asks_for_its_file_again() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    fs::rename(&ws.file, root.path().join("moved.json"))?;
    for op in [
        Request::Snapshot {
            refresh: false,
            since: 0,
        },
        Request::Bootstrap {},
    ] {
        let why = app.handle(&ws.token, op).unwrap_err().to_string();
        assert_eq!(why, "Could not open this pool. Choose its pool.json again.");
    }
    Ok(())
}

/// Another factory of the same person, which is not open.
fn neighbour(app: &Bridge, name: &str) -> Result<(PathBuf, String)> {
    let dir = app.default_pool.with_file_name(name);
    fs::create_dir(&dir)?;
    let pool = dir.canonicalize()?.join("pool.json");
    fs::copy(&app.default_pool, &pool)?;
    let all = app.engine.json(Some(&pool), &["factories"], None)?;
    assert_eq!(all["factories"].as_array().unwrap().len(), 2);
    app.look_again();
    let rows = app.factories()?;
    let row = rows.iter().find(|row| row["pool"] == json!(pool)).unwrap();
    Ok((pool, row["id"].as_str().unwrap().into()))
}
/// It works as long as this is held.
fn work(pool: &Path) -> Result<fs::File> {
    let queue = pool.with_file_name(".spool").join("queue");
    fs::create_dir_all(&queue)?;
    let lock = fs::File::create(queue.join("worker.lock"))?;
    lock.lock()?;
    Ok(lock)
}
/// Change the pool file, which nobody announces to the app.
fn rewrite(file: &Path, change: impl Fn(&mut Value)) -> Result<()> {
    let mut pool = serde_json::from_slice(&fs::read(file)?)?;
    change(&mut pool);
    Ok(fs::write(file, serde_json::to_vec_pretty(&pool)?)?)
}
fn pause() -> Request {
    request(json!({"op":"control","action":"pause","id":null}))
}
fn all_in() -> Access {
    Access {
        trusted: true,
        all_in: true,
        ..Access::default()
    }
}

#[test]
fn each_factory_keeps_the_access_that_was_given_to_it() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    let open = |app: &Bridge, id: &str| {
        let id = id.into();
        app.handle("", Request::OpenFactory { id })
    };
    let settings = |view: &Value, access| {
        app.handle(
            view["token"].as_str().unwrap(),
            Request::Settings { access },
        )
    };
    let (pool, other) = neighbour(&app, "other")?;
    // Only the list says what may open, and it has no path to give.
    for id in ["", "other", pool.to_str().unwrap()] {
        assert!(open(&app, id).is_err());
    }
    let list = app.handle("", Request::Factories {})?;
    let first = list.as_array().unwrap();
    let first = first.iter().find(|row| row["open"] == true).unwrap();
    assert_eq!(first["pool"], json!(ws.file));
    let first = first["id"].as_str().unwrap();

    // Nobody allowed it yet, and it says so. To look at it is fine.
    let seen = open(&app, &other)?;
    assert_eq!(seen["access"]["trusted"], false);
    assert_eq!(
        (&seen["name"], &seen["changed"]),
        (&json!("other"), &Value::Null)
    );
    assert_eq!(settings(&seen, all_in())?["access"]["allIn"], true);
    let back = open(&app, first)?;
    assert_eq!(back["access"], json!(ws.access));
    assert_eq!(open(&app, &other)?["access"]["allIn"], true);
    // The copy has the same words, but access counts for one file.
    assert_ne!(back["token"], seen["token"]);

    // Taken back, it stays so after another one was open.
    settings(&seen, Access::default())?;
    assert_eq!(open(&app, first)?["access"]["trusted"], true);
    assert_eq!(open(&app, &other)?, seen);
    // The last choice opens first after a restart.
    let again = setup(root.path())?;
    assert_eq!(again.handle("", Request::Bootstrap {})?, seen);
    assert_eq!(open(&again, first)?["access"]["trusted"], true);
    Ok(())
}

#[test]
fn a_full_disk_closes_no_factory_and_keeps_nobody_from_taking_access_away() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    let opens = |app: &Bridge| app.handle("", Request::Bootstrap {});
    let full = root.path().join("app/full");
    fs::write(&full, "")?;
    // Nothing is new, so nothing has to be written.
    assert_eq!(opens(&setup(root.path())?)?["access"]["trusted"], true);
    let settings = |access| Request::Settings { access };
    app.handle(&ws.token, settings(ws.access.clone()))?;
    let refused = app.handle(&ws.token, settings(all_in())).unwrap_err();
    assert!(refused.to_string().contains("No space left"));
    assert_eq!(opens(&app)?["access"]["allIn"], false);

    // It opens with a new version of its file too, for an app that is open and for the next one.
    rewrite(&ws.file, |pool| pool["groups"]["cpu"]["limit"] = json!(2))?;
    for app in [&app, &setup(root.path())?] {
        let now = opens(app)?;
        assert_eq!(now["access"]["trusted"], true);
        app.handle(now["token"].as_str().unwrap(), pause())?;
    }
    assert_eq!(app.allowed_version(&ws.file).unwrap(), ws.token);
    // Once there is room, a shift finds that version as well.
    fs::remove_file(&full)?;
    let token = app.selected()?.unwrap().token;
    app.handle(&token, pause())?;
    assert_eq!(app.allowed_version(&ws.file), Some(token));

    // To take all of it away needs no room, whichever version the disk knows.
    for limit in [2, 1] {
        opens(&app)?;
        fs::write(&full, "")?;
        rewrite(&ws.file, |pool| {
            pool["groups"]["cpu"]["limit"] = json!(limit)
        })?;
        let now = opens(&app)?;
        assert_eq!(now["access"]["trusted"], true);
        let token = now["token"].as_str().unwrap();
        let none = app.handle(token, settings(Access::default()))?;
        assert_eq!(none["access"]["trusted"], false);
        assert_eq!(opens(&setup(root.path())?)?["access"]["trusted"], false);
        fs::remove_file(&full)?;
        app.handle(token, settings(ws.access.clone()))?;
    }
    Ok(())
}

#[test]
fn what_an_earlier_spool_saved_about_access_still_counts() -> Result<()> {
    let root = tempfile::tempdir()?;
    let start = || setup(root.path())?.handle("", Request::Bootstrap {});
    let app = setup(root.path())?;
    let mut ws = local_workspace(root.path(), &app)?;
    ws.configure(all_in())?;
    let earlier = |ws: &Workspace| {
        fs::remove_dir_all(app.data.join("access"))?;
        keep(&app.data, "workspace.json", ws)
    };
    earlier(&ws)?;
    assert_eq!(start()?["access"], json!(ws.access));
    // It is kept from now on, and what that Spool takes back is gone.
    assert_eq!(fs::read_dir(app.data.join("access"))?.count(), 1);
    let mut revoked = ws.clone();
    revoked.configure(Access::default())?;
    keep(&app.data, "workspace.json", &revoked)?;
    assert_eq!(start()?["access"]["trusted"], false);

    // It did not keep what the pool said, so nobody can tell what is different.
    earlier(&ws)?;
    rewrite(&ws.file, |pool| pool["groups"]["cpu"]["limit"] = json!(1))?;
    let changed = start()?;
    assert_eq!(changed["access"]["trusted"], false);
    assert_eq!(changed["changed"], json!({}));
    Ok(())
}

#[test]
fn a_changed_pool_says_what_is_different_and_takes_one_answer() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    let agent = |word: &str| json!({"group":"cpu","command":[word],"units":1,"context_bytes":8192});
    rewrite(&ws.file, |pool| {
        for id in ["stays", "goes", "rests"] {
            pool["resources"][id] = agent("made-up-key");
        }
        pool["groups"]["gone"] = pool["groups"]["cpu"].clone();
        pool["windows"] = json!({"week":{"kind":"monthly","limit":5}});
    })?;
    let bootstrap = |app: &Bridge| app.handle("", Request::Bootstrap {});
    let token = |view: &Value| view["token"].as_str().unwrap().to_owned();
    let seen = bootstrap(&app)?;
    let access = all_in();
    let allowed = app.handle(&token(&seen), Request::Settings { access })?;
    // No word of the file is kept, because one can be a key.
    for file in fs::read_dir(app.data.join("access"))? {
        assert!(!fs::read_to_string(file?.path())?.contains("made-up-key"));
    }

    rewrite(&ws.file, |pool| {
        let resources = pool["resources"].as_object_mut().unwrap();
        resources.remove("goes");
        resources["rests"]["disabled"] = json!(true);
        resources["stays"]["env"] = json!(["ANOTHER_KEY"]);
        resources["local"]["units"] = json!(2);
        resources.insert("comes".into(), agent("unused"));
        pool["groups"]["cpu"] = json!({"billing":"local","slots":2,"limit":1});
        pool["groups"].as_object_mut().unwrap().remove("gone");
        pool["windows"]["week"]["limit"] = json!(6);
        pool["check_inside"] = json!(["unused"]);
        pool["storage"] = json!({"local":{"leftovers":true}});
    })?;
    assert!(app.selected().is_err());
    let changed = bootstrap(&app)?;
    assert_eq!(changed["access"], json!(Access::default()));
    assert_eq!(
        changed["changed"],
        json!({
            "added":["comes"], "removed":["goes","rests"], "commands":["stays"],
            "higher":["cpu","week"], "other":["check_inside","groups","resources","storage"],
        })
    );
    // It can be looked at and stopped, and starts nothing.
    let now = token(&changed);
    app.handle(
        &now,
        Request::Snapshot {
            refresh: false,
            since: 0,
        },
    )?;
    let resume = request(json!({"op":"control","action":"resume","id":null}));
    assert!(app.handle(&now, resume).is_err());
    // The answer is for the version that was shown.
    assert!(app.handle(&token(&allowed), Request::Allow {}).is_err());
    let answer = app.handle(&now, Request::Allow {})?;
    assert_eq!(answer["access"], allowed["access"]);
    assert_eq!(answer["changed"], Value::Null);
    assert_eq!(bootstrap(&setup(root.path())?)?, answer);
    Ok(())
}

#[test]
fn less_of_the_same_needs_no_new_answer() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    let limit = |to: u64| rewrite(&ws.file, |pool| pool["groups"]["cpu"]["limit"] = json!(to));
    let bootstrap = || app.handle("", Request::Bootstrap {});
    // The same settings in another layout, and then a lower limit.
    for to in [3, 2] {
        limit(to)?;
        let view = bootstrap()?;
        assert_eq!(view["access"], json!(ws.access));
        assert_eq!(view["token"], app.selected()?.unwrap().token);
    }
    // What was lower once is what this person allowed last.
    limit(3)?;
    let view = bootstrap()?;
    assert_eq!(view["access"]["trusted"], false);
    assert_eq!(view["changed"], json!({"higher":["cpu"]}));

    // The share of a plan, an agent that is turned off, and less for each call are the same.
    let week = json!({"week":{"kind":"observed","limit":10000,"max_age_seconds":300}});
    rewrite(&ws.file, |pool| pool["windows"] = week.clone())?;
    bootstrap()?;
    app.handle(&app.opened()?, Request::Allow {})?;
    let edits: [(&str, Value); 3] = [
        ("/windows/week/limit", json!(5000)),
        ("/resources/local/context_bytes", json!(4096)),
        ("/resources/local/disabled", json!(true)),
    ];
    for (at, less) in edits {
        rewrite(&ws.file, |pool| {
            let (row, key) = at.rsplit_once('/').unwrap();
            pool.pointer_mut(row).unwrap()[key] = less.clone();
        })?;
        assert_eq!(bootstrap()?["access"], json!(ws.access), "{at}");
    }
    rewrite(&ws.file, |pool| {
        pool["resources"]["local"]["disabled"] = json!(false)
    })?;
    let view = bootstrap()?;
    assert_eq!(view["access"]["trusted"], false);
    assert_eq!(view["changed"], json!({"added":["local"]}));
    Ok(())
}

#[test]
fn safe_pool_updates_follow_the_local_policy_without_approving_a_new_pool() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    let policy = |args: &[&str]| app.engine.json(Some(&ws.file), args, None);
    let slots = |count| {
        rewrite(&ws.file, |pool| {
            pool["groups"]["cpu"]["slots"] = json!(count)
        })
    };
    let restore = || app.handle("", Request::Bootstrap {});

    slots(2)?;
    assert_eq!(restore()?["access"]["trusted"], false);
    policy(&["pool", "--trust"])?;
    let accepted = restore()?;
    assert_eq!(accepted["access"], json!(ws.access));
    assert_ne!(accepted["token"], ws.token);
    assert_eq!(
        setup(root.path())?.handle("", Request::Bootstrap {})?,
        accepted
    );

    policy(&["pool", "--trust", "manual"])?;
    slots(3)?;
    assert_eq!(restore()?["access"]["trusted"], false);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_phone_watches_a_changed_pool_and_acts_once_it_is_allowed() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut app = setup(root.path())?;
    let file = local_workspace(root.path(), &app)?.file;
    let (_, other) = neighbour(&app, "other")?;
    let first = app.handle("", Request::Factories {})?;
    let first = first
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["open"] == true);
    let first = first.unwrap()["id"].as_str().unwrap().to_owned();
    wrap(
        root.path(),
        &mut app,
        r#"case "$*" in *"remote serve"*) echo >> servers; set -- "$@" --port 0;; esac"#,
    )?;
    let ask = |request| -> Result<Value> {
        let token = app.current()?.pool.clone().unwrap().token;
        app.handle(&token, request)
    };
    // How many servers there were, whether the last one runs, and whether this person
    // let a phone start work.
    let phone = || -> Result<_> {
        ask(Request::Bootstrap {})?;
        let status = app.phone_status(&app.selected()?.unwrap())?;
        let servers = fs::read_to_string(root.path().join("servers"))?.len();
        Ok((
            servers,
            status["running"] == true,
            status["policy"]["start"] == true,
        ))
    };
    let policy = json!({"start":true,"leaders":[]});
    ask(request(json!({"op":"phoneAccess","policy":policy})))?;
    assert_eq!(phone()?, (1, true, true));
    let limit = |to: u64| rewrite(&file, |pool| pool["groups"]["cpu"]["limit"] = json!(to));
    // The next one has read the new version.
    limit(2)?;
    assert_eq!(phone()?, (2, true, true));
    limit(4)?;
    assert_eq!(phone()?, (2, true, true));
    ask(Request::Allow {})?;
    assert_eq!(phone()?, (3, true, true));

    // It ends with another factory, and with the access of its own.
    limit(5)?;
    assert_eq!(phone()?, (3, true, true));
    ask(Request::OpenFactory { id: other })?;
    assert_eq!(phone()?, (3, false, false));
    ask(Request::OpenFactory { id: first })?;
    assert_eq!(phone()?, (4, true, true));
    ask(Request::Allow {})?;
    assert_eq!(phone()?, (5, true, true));
    // To take it away needs no yes to the new version, and to give more does.
    limit(6)?;
    assert_eq!(phone()?, (5, true, true));
    let refused = |request| ask(request).unwrap_err().to_string();
    let policy = json!({"start":true,"leaders":[]});
    let on = || request(json!({"op":"phoneAccess","policy":policy}));
    for more in [on(), request(json!({"op":"phonePair"}))] {
        assert!(refused(more).starts_with("Review this pool"));
    }
    let gone = refused(request(json!({"op":"phoneRevoke","id":"lost"})));
    assert_eq!(gone, "no phone has that ID");
    ask(request(json!({"op":"chatApps"})))?;
    let off = ask(request(json!({"op":"phoneAccess","policy":null})))?;
    assert_eq!(
        (&off["running"], &off["policy"]),
        (&json!(false), &Value::Null)
    );
    ask(Request::Allow {})?;
    assert_eq!(phone()?, (5, false, false));

    ask(on())?;
    assert_eq!(phone()?, (6, true, true));
    let access = Access::default();
    ask(Request::Settings { access })?;
    assert_eq!(phone()?, (6, false, false));
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_phone_watches_a_changed_pool_also_after_the_app_started_again() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    // What the engine gets, and a port that is free.
    let script =
        r#"case "$*" in *"remote serve"*) echo "$*" >> serves; set -- "$@" --port 0;; esac"#;
    wrap(root.path(), &mut app, script)?;
    let policy = json!({"start":true,"leaders":["local"]});
    let on = request(json!({"op":"phoneAccess","policy":policy}));
    assert_eq!(app.handle(&ws.token, on)?["running"], true);
    drop(app);
    // The leader that was chosen is not there any more in the version that waits.
    rewrite(&ws.file, |pool| {
        let resources = pool["resources"].as_object_mut().unwrap();
        let worker = resources.remove("local").unwrap();
        resources.insert("other".into(), worker);
        pool["actions"]["solo"]["writer"] = json!("other");
    })?;
    let mut app = setup(root.path())?;
    app.engine.0 = root.path().join("wrapped");
    let now = app.handle("", Request::Bootstrap {})?;
    assert_eq!(now["access"]["trusted"], false);
    let token = now["token"].as_str().unwrap();
    let phone = app.handle(token, request(json!({"op":"phone"})))?;
    assert_eq!(
        (&phone["running"], &phone["policy"]),
        (&json!(true), &policy)
    );
    // The engine takes from this file what a phone may act on. It still names the old one.
    let serves = fs::read_to_string(root.path().join("serves"))?;
    let access = app.access(&ws.file).display().to_string();
    assert!(serves.lines().count() == 2 && serves.lines().all(|args| args.contains(&access)));
    assert_eq!(app.allowed_version(&ws.file), Some(ws.token));
    Ok(())
}

#[test]
fn a_shift_stops_neither_a_look_at_a_new_version_nor_the_answer() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    let shift = (app.session.read().unwrap(), app.worker.lock().unwrap());
    rewrite(&ws.file, |pool| pool["groups"]["cpu"]["slots"] = json!(2))?;
    let changed = app.handle(&ws.token, Request::Bootstrap {})?;
    assert_eq!(changed["access"]["trusted"], false);
    let now = changed["token"].as_str().unwrap();
    // It can be stopped without a yes to that version, and not be let go on.
    app.handle(now, pause())?;
    let resume = request(json!({"op":"control","action":"resume","id":null}));
    assert!(app.handle(now, resume).is_err());
    let answer = app.handle(now, Request::Allow {})?;
    assert_eq!(answer["access"]["trusted"], true);
    app.handle(now, pause())?;
    drop(shift);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_review_at_work_keeps_nobody_from_a_new_version_nor_from_a_pause() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    let script =
        r#"case "$*" in *" proposal "*) touch begun; until [ -e go ]; do sleep 0.02; done;; esac"#;
    wrap(root.path(), &mut app, script)?;
    let status = app.engine.json(Some(&ws.file), &["status"], None)?;
    let review = json!({"op":"reviewProposal","poolSha256":status["pool_sha256"],"id":"one"});
    thread::scope(|s| {
        let review = s.spawn(|| app.handle(&ws.token, request(review)));
        until(|| root.path().join("begun").exists());
        // Less of the same, and something that waits for a yes.
        let stops = [(2, true), (9, false)].map(|(limit, trusted)| -> Result<()> {
            let limit = |pool: &mut Value| pool["groups"]["cpu"]["limit"] = json!(limit);
            rewrite(&ws.file, limit)?;
            let now = app.handle("", Request::Bootstrap {})?;
            ensure!(now["access"]["trusted"] == trusted, "{now}");
            let token = now["token"].as_str().unwrap();
            for action in ["pause", "handsStop", "drain"] {
                let stop = json!({"op":"control","action":action,"id":null});
                app.handle(token, request(stop))?;
            }
            Ok(())
        });
        fs::write(root.path().join("go"), "")?;
        assert!(review.join().unwrap().is_err());
        stops.into_iter().collect()
    })
}

#[cfg(unix)]
#[test]
fn a_slow_download_of_spool_holds_up_no_change_of_factory_or_access() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    let (_, other) = neighbour(&app, "other")?;
    let script = r#"case "$*" in
*"self update --unasked"*) touch loads; until [ -e go ]; do sleep 0.02; done; echo '{}'; exit;;
*"upkeep check"*) touch checked;;
esac"#;
    wrap(root.path(), &mut app, script)?;
    thread::scope(|s| {
        let check = request(json!({"op":"upkeep","refresh":true}));
        let check = s.spawn(|| app.handle(&ws.token, check));
        until(|| root.path().join("loads").exists());
        let access = Access::default();
        let (sent, changed) = std::sync::mpsc::channel();
        let (app, token) = (&app, &ws.token);
        s.spawn(move || {
            let none = app.handle(token, Request::Settings { access });
            let _ =
                sent.send(none.and_then(|_| app.handle("", Request::OpenFactory { id: other })));
        });
        let changed = changed.recv_timeout(Duration::from_secs(5));
        fs::write(root.path().join("go"), "")?;
        assert_ne!(changed??["file"], json!(ws.file));
        // Nobody allows the rest of it any more.
        assert!(check.join().unwrap().is_err());
        assert!(!root.path().join("checked").exists());
        Ok(())
    })
}

#[test]
fn what_an_operation_leaves_after_a_change_counts_no_more() {
    let gate = Gate::<Option<u8>>::default();
    *gate.try_lock().unwrap() = Some(1);
    assert_eq!(*gate.try_lock().unwrap(), Some(1));
    let mut at_work = gate.try_lock().unwrap();
    assert!(gate.try_lock().is_err());
    gate.clear();
    *at_work = Some(2);
    drop(at_work);
    assert_eq!(*gate.try_lock().unwrap(), None);
    *gate.try_lock().unwrap() = Some(3);
    assert_eq!(*gate.try_lock().unwrap(), Some(3));
}

#[test]
fn without_a_choice_the_factory_at_work_opens() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let first = local_workspace(root.path(), &app)?.file;
    let (second, _) = neighbour(&app, "other")?;
    let start = || -> Result<(Bridge, Value)> {
        let app = setup(root.path())?;
        let view = app.handle("", Request::Bootstrap {})?;
        Ok((app, view))
    };
    let forget = || fs::remove_file(app.data.join("workspace.json"));
    forget()?;
    for pool in [&second, &first] {
        let shift = work(pool)?;
        assert_eq!(start()?.1["file"], json!(pool));
        // That was no choice, so the next time another one may open.
        assert!(!app.data.join("workspace.json").exists());
        drop(shift);
    }
    // One that only a newer Spool can read stays where it is.
    let shift = work(&second)?;
    rewrite(&second, |pool| pool["newer"] = json!(1))?;
    assert_eq!(start()?.1["file"], json!(first));
    rewrite(&second, |pool| {
        pool.as_object_mut().unwrap().remove("newer");
    })?;
    drop(shift);

    // An answer about its access is one, also when it is taken back.
    let shift = work(&second)?;
    let (opened, view) = start()?;
    let token = view["token"].as_str().unwrap();
    for access in [all_in(), Access::default()] {
        opened.handle(token, Request::Settings { access })?;
    }
    drop(shift);
    let shift = work(&first)?;
    assert_eq!(start()?.1, view);
    // A choice that is gone does not keep the app from what works.
    fs::rename(&second, second.with_extension("moved"))?;
    assert_eq!(start()?.1["file"], json!(first));
    fs::rename(second.with_extension("moved"), &second)?;
    assert_eq!(start()?.1, view);
    drop(shift);
    Ok(())
}

#[test]
fn another_factory_at_work_is_told_until_this_person_dismisses_it() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    let (pool, id) = neighbour(&app, "other")?;
    // The window says it, and the second row of the menu bar with the same words.
    let told = |app: &Bridge| -> Result<_> {
        app.look_again();
        let report = app.handle(
            &ws.token,
            Request::Snapshot {
                refresh: false,
                since: 0,
            },
        )?;
        let row = app.glance().unwrap().rows.swap_remove(1);
        Ok((report["elsewhere"].clone(), row.id, row.text))
    };
    let nothing = (Value::Null, String::new(), String::new());
    assert_eq!(told(&app)?, nothing);
    let shift = work(&pool)?;
    let (other, opens, text) = told(&app)?;
    let says = "The factory in other is working: no job waits.";
    assert_eq!((&other["id"], &other["says"]), (&json!(id), &json!(says)));
    assert_eq!(text, format!("{says} Open it"));
    assert_eq!(opens, json!({"factory":id}).to_string());

    // Nobody needs to know while the open one works too.
    let busy = work(&ws.file)?;
    assert_eq!(told(&app)?, nothing);
    drop(busy);

    let dismiss = |id: &str| app.handle("", Request::DismissFactory { id: id.into() });
    assert!(dismiss("../a").is_err());
    let list = dismiss(&id)?;
    assert_eq!(
        (&list[0]["id"], &list[0]["state"]),
        (&json!(id), &json!("working"))
    );
    assert_eq!(told(&app)?, nothing);
    let again = setup(root.path())?;
    again.handle("", Request::Bootstrap {})?;
    assert_eq!(told(&again)?, nothing);
    drop(shift);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_factory_that_does_not_answer_keeps_nobody_waiting() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    let name = app.handle("", Request::Bootstrap {})?["name"].clone();
    wrap(
        root.path(),
        &mut app,
        r#"case "$*" in *factories) echo >> asked; until [ -e go ]; do sleep 0.02; done;; esac"#,
    )?;
    app.known = factories::Known::default();
    let started = Instant::now();
    app.handle("", Request::Bootstrap {})?;
    app.handle(
        &ws.token,
        Request::Snapshot {
            refresh: false,
            since: 0,
        },
    )?;
    assert!(started.elapsed() < Duration::from_secs(20));
    // It is asked once, however often somebody wants to know.
    assert_eq!(fs::read_to_string(root.path().join("asked"))?.len(), 1);
    fs::write(root.path().join("go"), "")?;
    assert_eq!(app.handle("", Request::Bootstrap {})?["name"], name);
    Ok(())
}

/// Whoever opens a pipe waits for its other end, as an app does while macOS
/// asks the person about a folder.
#[cfg(unix)]
struct Held(PathBuf);
#[cfg(unix)]
impl Held {
    fn new(pool: &Path) -> Result<Self> {
        fs::rename(pool, pool.with_extension("aside"))?;
        let made = std::process::Command::new("mkfifo").arg(pool).status()?;
        ensure!(made.success(), "no pipe");
        Ok(Self(pool.into()))
    }
    fn allow(self) -> Result<()> {
        let pipe = self.0.with_extension("pipe");
        fs::rename(&self.0, &pipe)?;
        fs::rename(self.0.with_extension("aside"), &self.0)?;
        fs::OpenOptions::new().write(true).open(pipe)?;
        Ok(())
    }
}

#[cfg(unix)]
#[test]
fn a_pool_that_cannot_be_read_yet_holds_up_nobody_and_opens_once_it_can() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    let (other, other_id) = neighbour(&app, "other")?;
    let held = Held::new(&ws.file)?;

    let app = setup(root.path())?;
    let bootstrap = || app.handle("", Request::Bootstrap {});
    let said = bootstrap()?;
    let id = said["barred"]["id"].as_str().unwrap().to_owned();
    let name = ws.name.as_str();
    let barred = json!({"id":id,"name":name,"folder":null,"denied":false});
    assert_eq!(said, json!({ "barred": barred }));
    let item = app.glance().unwrap();
    let line = format!("Spool cannot read {name} yet");
    assert_eq!((&item.rows[0].text, item.waits), (&line, true));
    // The window asks again and again. Only the first time takes two seconds.
    let asked = Instant::now();
    for _ in 0..10 {
        assert_eq!(bootstrap()?, said);
    }
    assert!(asked.elapsed() < Duration::from_secs(15));

    // Meanwhile a person can go to another one, whose list has names only.
    let list = app.handle("", Request::Factories {})?;
    let rows = list.as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row["state"] == "unread"));
    let open = |id: &str| app.handle("", Request::OpenFactory { id: id.into() });
    assert_eq!(open(&other_id)?["file"], json!(other));
    assert_eq!(open(&id)?, said);
    // It stays open, whatever comes of the one that waits.
    assert_eq!(app.selected()?.unwrap().file, other);

    held.allow()?;
    until(|| open(&id).is_ok_and(|said| said["file"] == json!(ws.file)));
    assert!(app.selected()?.unwrap().access.trusted);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_pool_that_spool_may_not_read_opens_once_it_may() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir()?;
    let ws = local_workspace(root.path(), &setup(root.path())?)?;
    let app = setup(root.path())?;
    let mode = |mode| fs::set_permissions(&ws.file, fs::Permissions::from_mode(mode));
    mode(0)?;
    if fs::File::open(&ws.file).is_ok() {
        return Ok(()); // Nobody can keep the administrator out.
    }
    for _ in 0..2 {
        let said = app.handle("", Request::Bootstrap {})?;
        assert_eq!(said["barred"]["denied"], true);
    }
    mode(0o600)?;
    let opened = app.handle("", Request::Bootstrap {})?;
    assert_eq!(opened["file"], json!(ws.file));
    Ok(())
}

#[test]
fn a_factory_keeps_the_name_that_this_person_gives_it() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    let contents = fs::read(&ws.file)?;
    let list = app.handle("", Request::Factories {})?;
    let id = list[0]["id"].as_str().unwrap();
    let call = |name: &str| {
        let (id, name) = (id.into(), name.into());
        app.handle("", Request::NameFactory { id, name })?;
        anyhow::Ok(app.handle("", Request::Bootstrap {})?["name"].clone())
    };
    let folder = call("")?;
    assert_eq!(call("Night shift")?, "Night shift");
    // It is a name, whatever it looks like.
    assert_eq!(call("--name=x")?, "--name=x");
    assert!(call(&"a".repeat(61)).is_err());
    assert_eq!(call("")?, folder);
    assert_eq!(fs::read(&ws.file)?, contents);
    Ok(())
}

#[test]
fn a_choice_from_before_early_resets_were_noticed_still_counts() -> Result<()> {
    let older = json!({"trusted":true,"allIn":true,"autoRefresh":true,"rolling":["week"]});
    let access: Access = serde_json::from_value(older)?;
    assert!(access.trusted && access.all_in && access.auto_refresh);
    assert!(json!(access).get("rolling").is_none());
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
            ..Access::default()
        },
    };
    let resume = || Request::ResumeLead {
        id: "from-cli".into(),
    };
    app.handle(token, access(false))?;
    assert!(app.handle(token, resume()).is_err());
    let full = app.handle(token, access(true))?;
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
    let challenge = &open_case(&app.handle("", Request::Catalog {})?)?;
    let ws = app.handle(
        "",
        Request::Practice {
            challenge: challenge.into(),
        },
    )?;
    let token = ws["token"].as_str().unwrap();
    let result = app.handle(
        token,
        Request::Snapshot {
            refresh: true,
            since: 0,
        },
    )?;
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
    assert_eq!(entry["challenge"], *challenge);
    let workspace = app.selected()?.unwrap();
    let dest = root.path().join("queued.json");
    app.artifact(&workspace, &id, Artifact::Contribution, |_| {
        Some(dest.clone())
    })?;
    assert_eq!(serde_json::from_slice::<Value>(&fs::read(dest)?)?, entry);
    let patch = root.path().join("contribution.patch");
    app.artifact(&workspace, &id, Artifact::ContributionPatch, |_| {
        Some(patch.clone())
    })?;
    assert!(fs::read_to_string(patch)?.starts_with("diff --git a/examples/community/cases.json "));
    // Queue receipts must still be exported from the trusted workspace.
    assert!(
        app.save_case(
            entry["case_sha256"].as_str().unwrap(),
            CaseFormat::Json,
            |_| unreachable!()
        )
        .is_err()
    );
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
                jobs: Some(1),
                seconds: 0,
                keep: false
            }
        )
        .is_err()
    );
    assert!(
        app.handle(
            token,
            Request::Snapshot {
                refresh: true,
                since: 0
            }
        )
        .is_err()
    );
    assert!(app.handle(token, Request::FirstMission {}).is_err());
    app.handle(
        token,
        request(
            json!({"op":"settings","access":{"trusted":true,"allIn":false,"autoRefresh":false}}),
        ),
    )?;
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
        app.handle(
            token,
            Request::Snapshot {
                refresh: false,
                since: 0
            }
        )?["queue"]["jobs"],
        json!([])
    );
    fs::write(&path, before)?;
    assert_eq!(submit()?["status"], "queued");
    assert!(submit().is_err());
    assert_eq!(
        app.handle(
            token,
            Request::Work {
                jobs: Some(1),
                seconds: 0,
                keep: false
            }
        )?["counts"]["verified"],
        1
    );
    fs::write(kit.join("pool.json"), "{}")?;
    assert!(
        app.handle(
            token,
            Request::Snapshot {
                refresh: false,
                since: 0
            }
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn a_person_enters_what_is_left_of_a_credit() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    rewrite(&ws.file, |pool| {
        pool["windows"]["openai-grant"] =
            json!({"kind":"observed","limit":10000,"max_age_seconds":300});
    })?;
    let mut ws = Workspace::open(&ws.file)?;
    ws.configure(all_in())?;
    app.select(ws.clone())?;
    let enter = |because: &str| {
        let data = json!({"op":"credit","window":"openai-grant","left":-0.5,"of":300,
            "ends":"2030-02-01","monthly":true,"next":400,"blockedUntil":"2030-01-01","because":because});
        app.handle(&ws.token, request(data))
    };
    let empty = json!({"op":"credit","window":"openai-grant","left":0,"of":300,"monthly":false});
    app.handle(&ws.token, request(empty))?;
    // No word of a person becomes an option.
    enter("--monthly")?;
    let snapshot = app.handle(&ws.token, request(json!({"op":"snapshot","refresh":false})))?;
    let credit = &snapshot["windows"]["openai-grant"]["credit"];
    assert_eq!(
        (
            &credit["left_micro_usd"],
            &credit["of_micro_usd"],
            &credit["next_micro_usd"],
            &credit["blocked_by"]
        ),
        (
            &json!(0),
            &json!(300_000_000),
            &json!(400_000_000),
            &json!("--monthly")
        )
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn words_to_an_agent_go_out_once_and_stand_in_no_list_of_programs() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir()?;
    let mut app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    rewrite(&ws.file, |pool| {
        pool["teammates"] =
            json!({"dot":{"kind":"chatgpt-dot","project":"acme/app","messages":"+15550100000"}});
    })?;
    // Messages is made up. It keeps what it gets, and nothing leaves this folder.
    let bin = root.path().join("bin");
    fs::create_dir(&bin)?;
    let script = "#!/bin/sh\ncat >> \"$(dirname \"$0\")/../sent\"\necho sent\n";
    fs::write(bin.join("osascript"), script)?;
    fs::set_permissions(bin.join("osascript"), fs::Permissions::from_mode(0o700))?;
    wrap(
        root.path(),
        &mut app,
        "echo \"$*\" >> asked\nexport PATH=\"$PWD/bin:$PATH\"",
    )?;
    let read = |name: &str| fs::read_to_string(root.path().join(name)).unwrap_or_default();
    let mut ws = Workspace::open(&ws.file)?;
    app.select(ws.clone())?;
    let ask = |ws: &Workspace, data: Value| app.handle(&ws.token, request(data));
    let words = "Is it --done, or is \"more\" to come?\nTake your time.";
    let write = json!({"op":"talkWrite","name":"dot","text":words});
    let talk = json!({"op":"talk","name":"dot"});

    // Nobody looked at this pool yet, so nothing is read and nothing goes out.
    for data in [&write, &talk] {
        let error = ask(&ws, data.clone()).unwrap_err().to_string();
        assert!(error.contains("Review this pool"), "{error}");
    }
    assert_eq!(read("sent"), "");

    ws.configure(Access {
        trusted: true,
        ..Access::default()
    })?;
    app.select(ws.clone())?;
    assert_eq!(ask(&ws, write.clone())?["sent"], true);
    // The same words again are a mistake, or a click too many.
    let error = ask(&ws, write).unwrap_err().to_string();
    assert!(error.contains("within the last day"), "{error}");
    let sent = read("sent");
    assert_eq!(sent.matches("Take your time.").count(), 1, "{sent}");
    let lines = ask(&ws, talk)?["lines"].take();
    assert_eq!(lines.as_array().unwrap().len(), 1);
    assert_eq!(
        (&lines[0]["by"], &lines[0]["text"], &lines[0]["sent"]),
        (&json!("you"), &json!(words), &json!(true))
    );

    let asked = read("asked");
    assert!(asked.contains("teammates --write dot\n"), "{asked}");
    assert!(asked.contains("teammates --talk dot\n"), "{asked}");
    assert!(
        !asked.contains("time") && !asked.contains("+1555"),
        "{asked}"
    );
    // A name is a name, and no option of the engine.
    for op in ["talk", "talkWrite"] {
        let mut data = json!({"op":op,"name":"--go-on"});
        if op == "talkWrite" {
            data["text"] = json!("Hello");
        }
        assert!(ask(&ws, data).is_err());
    }
    assert_eq!(read("asked"), asked);
    Ok(())
}

#[test]
fn a_person_sets_how_many_cores_checks_and_builds_may_use() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    let allowed = |more: Value| -> Result<Value> {
        let mut data = json!({"op":"compute","refresh":false});
        data.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        let report = app.handle(&ws.token, request(data))?;
        Ok(report["spool"]["cores_allowed"].clone())
    };
    let usual = allowed(json!({}))?;
    // More than there are means all of them.
    let all = json!(std::thread::available_parallelism()?.get());
    for (cores, now) in [(1, json!(1)), (65_535, all), (0, usual)] {
        assert_eq!(allowed(json!({"cores":cores}))?, now);
        assert_eq!(allowed(json!({}))?, now);
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_queue_can_go_on_until_somebody_stops_it() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    // The real one would add something to the sign-in of this computer.
    wrap(
        root.path(),
        &mut app,
        r#"case "$*" in *"service start"*)
    echo "$*" > asked
    cat answer
    exit 0;;
esac"#,
    )?;
    let start = |answer: &str| {
        fs::write(root.path().join("answer"), answer).unwrap();
        app.handle(
            &ws.token,
            request(json!({"op":"work","jobs":2,"seconds":0,"keep":true})),
        )
    };
    start(r#"{"status":"running","error":null}"#)?;
    let asked = fs::read_to_string(root.path().join("asked"))?;
    let (_, line) = asked.trim().split_once("pool.json ").unwrap();
    let (line, allowed) = line.split_once(" --allowed-pool ").unwrap();
    assert_eq!(
        line,
        "service start queue work --jobs 2 --for-seconds 0 --live --learn"
    );
    // `Source::allowed` in the engine reads this file.
    let allowed: Value = serde_json::from_slice(&fs::read(allowed)?)?;
    let version = [
        ws.file.as_os_str().as_encoded_bytes(),
        &[0],
        &fs::read(&ws.file)?,
    ];
    let token = format!("{:x}", Sha256::digest(version.concat()));
    assert_eq!(allowed["workspace"]["token"], token);
    assert_eq!(allowed["workspace"]["access"]["trusted"], true);
    let failed = start(r#"{"status":"failed","error":"no space left"}"#);
    assert!(failed.unwrap_err().to_string().contains("no space left"));
    Ok(())
}

#[test]
fn what_waits_is_answered_with_a_button_or_words_once_the_pool_is_trusted() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let mut ws = local_workspace(root.path(), &app)?;
    let file = ws.file.clone();
    let ask = |args: &[&str]| {
        let args = [&["ask"], args].concat();
        app.engine.json(Some(&file), &args, None).unwrap()
    };
    let (which, what) = (
        ["Which?", "--choice", "one", "--choice", "two"],
        ["What now?"],
    );
    let (first, second) = (ask(&which)["id"].clone(), ask(&what)["id"].clone());
    let token = ws.token.clone();
    let send = |data: Value| app.handle(&token, request(data));
    let entries = || {
        let snapshot = send(json!({"op":"snapshot","refresh":false})).unwrap();
        snapshot["inbox"]["entries"].as_array().unwrap().len()
    };
    assert_eq!(entries(), 2);
    send(json!({"op":"answer","ids":first,"answer":"2"}))?;
    send(json!({"op":"answer","ids":second,"text":"--help is fine"}))?;
    assert_eq!(entries(), 0);
    // Asked again, the same question has its answer.
    assert_eq!(ask(&which)["answer"], "two");
    assert_eq!(ask(&what)["answer"], "--help is fine");
    // One of them, and not both.
    for data in [
        json!({"op":"answer","ids":first}),
        json!({"op":"answer","ids":first,"answer":"1","text":"both"}),
    ] {
        assert!(send(data).is_err());
    }
    let on = |on| send(json!({"op":"always","kind":"held","on":on})).unwrap()["always"][0].clone();
    assert_eq!(on(true)["on"], true);
    assert_eq!(on(false)["on"], false);

    ws.access.trusted = false;
    app.select(ws.clone())?;
    for data in [
        json!({"op":"answer","ids":first,"answer":"1"}),
        json!({"op":"always","kind":"held","on":true}),
    ] {
        let refused = send(data).unwrap_err();
        assert!(refused.to_string().contains("Review this pool"));
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn an_answer_that_takes_long_is_on_its_way_until_it_is_there_or_failed() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    let id = app
        .engine
        .json(Some(&ws.file), &["ask", "What now?"], None)?["id"]
        .clone();
    // It ends as the file `go` says, on a full disk with no word of that in the list.
    let script = r#"case "$*" in *"inbox answer"*)
    until [ -e go ]; do sleep 0.02; done
    [ -s go ] || { cat > /dev/null; echo '{"error":"No space left on device"}' >&2; exit 2; };;
esac"#;
    wrap(root.path(), &mut app, script)?;
    app.patience = Duration::from_millis(100);
    let send = |data: Value| app.handle(&ws.token, request(data));
    let entry = || {
        let report = send(json!({"op":"snapshot","refresh":false})).unwrap();
        report["inbox"]["entries"][0].clone()
    };
    let words = json!({"op":"answer","ids":id,"text":"All that I typed"});
    let restart = || send(json!({"op":"restart","page":null,"seen":true}));
    assert_eq!(send(words.clone())?["pending"], true);
    assert_eq!(entry()["doing"]["says"], "Your answer is on its way.");
    // Who asked would hear it twice, and nobody would hear how it went.
    assert!(send(words.clone()).is_err() && restart().is_err());

    let go = root.path().join("go");
    fs::write(&go, "")?;
    until(|| entry()["failed"] == "No space left on device");
    assert_eq!(entry()["doing"], Value::Null);
    restart()?;
    fs::remove_file(&go)?;
    assert_eq!(send(words)?["pending"], true);
    assert_eq!(entry()["failed"], Value::Null);
    fs::write(root.path().join("went"), "yes")?;
    fs::rename(root.path().join("went"), &go)?;
    until(|| entry().is_null());
    // The question is gone as soon as the answer is written, and a moment later the engine ends.
    until(|| app.answers.lock().unwrap().is_empty());
    Ok(())
}

#[test]
fn maintenance_approved_again_from_the_inbox_goes_on_in_the_app() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    app.handle(
        &ws.token,
        request(
            json!({"op":"maintenance","policy":{"fleet":false,"tools":[],
            "integrations":true,"spoolCli":false,"spoolDesktop":false,
            "source":false,"intervalHours":24}}),
        ),
    )?;
    // Less of the same needs no new answer, but a policy belongs to one version.
    rewrite(&ws.file, |pool| pool["groups"]["cpu"]["limit"] = json!(2))?;
    let ws = app.handle("", request(json!({"op":"bootstrap"})))?;
    let token = ws["token"].as_str().unwrap();
    let send = |data: Value| app.handle(token, request(data));
    let authorized = || send(json!({"op":"upkeep","refresh":false})).unwrap()["authorized"].clone();
    assert_eq!(authorized(), false);
    let snapshot = send(json!({"op":"snapshot","refresh":false}))?;
    let entry = &snapshot["inbox"]["entries"][0];
    assert_eq!(entry["kind"], "policy");
    send(json!({"op":"answer","ids":entry["id"],"answer":"approve"}))?;
    assert_eq!(authorized(), true);
    Ok(())
}

#[test]
fn maintenance_that_this_person_leaves_off_stays_off_in_the_app() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    let mission = root.path().join("mission.json");
    let goal = |goal: &str| {
        let mut said = json!({"version":1,"family":"demo","root":".","files":["code"],
            "writable":["code"],"verify":["true"],"budget":1,"timeout_ms":1000});
        said["goal"] = json!(goal);
        fs::write(&mission, said.to_string())
    };
    fs::write(root.path().join("code"), "original")?;
    goal("Small change")?;
    // Approved in a terminal, which gives this app no consent.
    let args = "upkeep configure --interval-hours 24 --news --news-reader local --improve-test code --improve";
    let args: Vec<_> = args.split(' ').chain([path_str(&mission)?]).collect();
    app.engine.json(Some(&ws.file), &args, None)?;
    goal("Another change")?;
    let send = |data: Value| app.handle(&ws.token, request(data));
    let snapshot = send(json!({"op":"snapshot","refresh":false}))?;
    let entry = &snapshot["inbox"]["entries"][0];
    assert_eq!(entry["kind"], "policy");
    send(json!({"op":"answer","ids":entry["id"],"answer":"go"}))?;
    let status = send(json!({"op":"upkeep","refresh":false}))?;
    assert!(status["policy_sha256"].is_string());
    assert_eq!(status["authorized"], false);
    assert_eq!(app.selected()?.unwrap().maintenance, None);
    Ok(())
}

#[test]
fn a_notification_ends_with_the_factory_that_it_came_from() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let mut ws = local_workspace(root.path(), &app)?;
    let (_, other) = neighbour(&app, "other")?;
    let ask = |ws: &Workspace| -> Result<Vec<String>> {
        let args = ["ask", "May I go on?", "--from", "claude"];
        app.engine.json(Some(&ws.file), &args, None)?;
        let snapshot = request(json!({"op":"snapshot","refresh":false}));
        app.handle(&ws.token, snapshot)?;
        app.notify(ws);
        Ok(app.look.lock().unwrap().shown.clone().unwrap())
    };
    let first = ask(&ws)?;
    assert_eq!(first.len(), 1);
    // More access to the same factory leaves it on the screen.
    ws.access.all_in = true;
    app.select(ws)?;
    assert_eq!(app.look.lock().unwrap().shown.as_ref(), Some(&first));
    app.handle("", Request::OpenFactory { id: other })?;
    {
        let look = app.look.lock().unwrap();
        assert_eq!((&look.waits, &look.shown), (&None, &Some(vec![])));
    }
    // The same question has the same ID in every factory. Here nobody was told.
    let mut there = app.selected()?.unwrap();
    there.access.trusted = true;
    app.select(there.clone())?;
    assert_eq!(ask(&there)?, Vec::<String>::new());
    assert_eq!(app.look.lock().unwrap().waits.as_ref(), Some(&first));
    Ok(())
}

#[test]
fn what_goes_on_in_the_background_goes_on_with_a_new_version_that_nobody_looks_at() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    app.handle("", Request::MenuBar { on: Some(false) })?;
    for (limit, trusted) in [(2, true), (9, false)] {
        rewrite(&ws.file, |pool| {
            pool["groups"]["cpu"]["limit"] = json!(limit)
        })?;
        assert!(app.selected().is_err() && app.glance().is_none());
        let now = app.watched().unwrap();
        assert_eq!(now.token, Workspace::open(&ws.file)?.token);
        assert_eq!(now.access.trusted, trusted);
    }
    // One that is cut off while somebody writes it may do nothing until it is whole.
    let text = fs::read(&ws.file)?;
    let whole = app.watched().unwrap().token;
    fs::write(&ws.file, "{")?;
    let cut = app.watched().unwrap();
    assert!(cut.token != whole && !cut.access.trusted);
    fs::write(&ws.file, text)?;
    assert_eq!(app.watched().unwrap().token, whole);
    Ok(())
}

#[test]
fn regular_checks_of_a_usage_page_stay_after_an_edit_so_that_the_window_can_say_it() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let mut ws = local_workspace(root.path(), &app)?;
    let openai = crate::session::GrantSource::OpenAi;
    ws.maintenance = Some("c".repeat(64));
    ws.grok_binding = Some("a".repeat(64));
    ws.grant_bindings.insert(openai, "b".repeat(64));
    ws.grant_pools.insert(openai, "d".repeat(64));
    app.select(ws.clone())?;
    let checks = |now: &Value| {
        let of = |name: &str| now[name]["openai"].clone();
        json!([
            now["grokBinding"],
            of("grantBindings"),
            of("grantPools"),
            now["maintenance"]
        ])
    };
    let [grok, grant, pool, upkeep] = ["a", "b", "d", "c"].map(|digit| json!(digit.repeat(64)));
    let all = json!([grok, grant, pool, upkeep]);
    assert_eq!(checks(&app.handle("", Request::Bootstrap {})?), all);
    // The upkeep asks anew for each version. These say in the window that they ended.
    let kept = json!([grok, grant, pool, null]);
    let limit = |to: u64| rewrite(&ws.file, |pool| pool["groups"]["cpu"]["limit"] = json!(to));
    limit(2)?;
    assert_eq!(checks(&app.handle("", Request::Bootstrap {})?), kept);
    // A version that waits for a yes has none, and with the yes they are there again.
    limit(9)?;
    let now = app.handle("", Request::Bootstrap {})?;
    assert_eq!(now["access"]["trusted"], false);
    assert_eq!(checks(&now), json!([null, null, null, null]));
    let token = now["token"].as_str().unwrap();
    assert_eq!(checks(&app.handle(token, Request::Allow {})?), kept);
    // Without access nothing of it is left.
    let access = Access::default();
    let now = app.handle(token, Request::Settings { access })?;
    assert_eq!(checks(&now), json!([null, null, null, null]));
    Ok(())
}

/// What the notification stands for, as the monitor asks for it where macOS would show it,
/// and as if so many seconds had passed since the last time.
fn shown(root: &Path, app: &Bridge, later: u64) -> Result<Vec<String>> {
    rewrite(&root.join(".spool/inbox.json"), |book| {
        let Some(app) = book["tell"]["places"].get_mut("app") else {
            return;
        };
        let back = |at: &mut Value| *at = json!(at.as_u64().unwrap().saturating_sub(later));
        back(&mut app["last"]);
        let known = app["known"].as_object_mut().unwrap();
        known.values_mut().for_each(|known| back(&mut known[0]));
    })?;
    app.look.lock().unwrap().asked = Instant::now().checked_sub(glance::EVERY).unwrap();
    let ws = app.watched().unwrap();
    app.look.lock().unwrap().pool_told = None;
    app.notified(&ws, true);
    Ok(app.look.lock().unwrap().shown.clone().unwrap())
}

#[test]
fn a_mistake_in_the_pool_file_keeps_nobody_from_stopping_what_runs_and_is_told_once() -> Result<()>
{
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    app.handle(&ws.token, request(json!({"op":"tell","app":true})))?;
    assert_eq!(shown(root.path(), &app, 0)?, [""; 0]);
    let whole = fs::read_to_string(&ws.file)?;
    fs::write(&ws.file, whole.replacen(':', "", 1))?;
    let pool = format!("pool-{}", &Workspace::open(&ws.file)?.token[..16]);

    // A dot, what is wrong with the file, and a way to pause.
    assert_eq!(shown(root.path(), &app, 0)?, [""; 0]);
    let view = app.glance().unwrap();
    assert!(view.waits);
    let has =
        |view: &glance::View, words: &str| view.rows.iter().any(|row| row.text.contains(words));
    assert!(
        has(&view, "parse pool.json: ") && has(&view, " at line 1 column "),
        "{view:?}"
    );
    assert!(has(&view, "Pause new work"));
    // One notification, and only that.
    assert_eq!(shown(root.path(), &app, 700)?, [&*pool]);
    app.look.lock().unwrap().shown = Some(vec![]);
    assert_eq!(shown(root.path(), &app, 700)?, [""; 0]);

    let press = |token: &str, action: &str| {
        app.handle(
            token,
            request(json!({"op":"control","action":action,"id":null})),
        )
    };
    let token = app.opened()?;
    assert_eq!(token, ws.token);
    for action in ["checkpoint", "drain", "handsStop", "pause"] {
        press(&token, action)?;
    }
    let why = "The pool changed. See what is different before you go on.";
    for action in ["resume", "again", "handsResume"] {
        assert_eq!(press(&token, action).unwrap_err().to_string(), why);
    }
    shown(root.path(), &app, 0)?;
    let view = app.glance().unwrap();
    assert!(
        view.tip.contains("Paused") && !has(&view, "Pause new work"),
        "{view:?}"
    );

    // The window can still have the name from before the file changed, also once it is whole.
    fs::write(&ws.file, whole + " ")?;
    let now = app.handle("", Request::Bootstrap {})?;
    assert_ne!(now["token"], json!(ws.token));
    press(&ws.token, "pause")?;
    // One of another factory stops nothing here.
    let (_, other) = neighbour(&app, "other")?;
    app.handle("", Request::OpenFactory { id: other })?;
    assert_eq!(press(&ws.token, "pause").unwrap_err().to_string(), why);
    Ok(())
}

#[test]
fn a_mistake_from_before_the_app_was_opened_keeps_nobody_from_stopping_what_runs() -> Result<()> {
    let root = tempfile::tempdir()?;
    let ws = local_workspace(root.path(), &setup(root.path())?)?;
    let whole = fs::read_to_string(&ws.file)?;
    fs::write(&ws.file, whole.replacen(':', "", 1))?;
    let app = setup(root.path())?;
    let bootstrap = || app.handle("", Request::Bootstrap {});
    for _ in 0..2 {
        let open = bootstrap()?;
        assert_eq!(open["access"]["trusted"], false);
        assert!(open["changed"].is_object(), "{open}");
        let press = |action: &str| {
            let op = json!({"op":"control","action":action,"id":null});
            app.handle(open["token"].as_str().unwrap(), request(op))
        };
        press("pause")?;
        press("drain")?;
        assert!(press("resume").is_err());
    }
    // Whole again, it is the version that this person allowed.
    fs::write(&ws.file, &whole)?;
    assert_eq!(bootstrap()?["access"]["trusted"], true);

    // One that they never allowed has nothing that they could stop.
    fs::write(&ws.file, whole.replacen(':', "", 1))?;
    fs::remove_dir_all(root.path().join("app/access"))?;
    let choice = root.path().join("app").join("workspace.json");
    rewrite(&choice, |ws| ws["access"]["trusted"] = json!(false))?;
    let why = setup(root.path())?.handle("", Request::Bootstrap {});
    let why = why.unwrap_err().to_string();
    assert!(why.contains("pool.json: expected"), "{why}");
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_factory_that_the_engine_could_not_read_once_gets_its_access_back() -> Result<()> {
    let root = tempfile::tempdir()?;
    local_workspace(root.path(), &setup(root.path())?)?;
    let mut app = setup(root.path())?;
    wrap(root.path(), &mut app, "[ ! -e busy ] || exit 1")?;
    let busy = root.path().join("busy");
    fs::write(&busy, "")?;
    let trusted = || -> Result<Value> {
        Ok(app.handle("", Request::Bootstrap {})?["access"]["trusted"].clone())
    };
    assert_eq!((trusted()?, trusted()?), (json!(false), json!(false)));
    fs::remove_file(busy)?;
    assert_eq!(trusted()?, true);
    Ok(())
}

#[test]
fn an_answer_on_a_notification_counts_also_when_it_opens_the_app() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    app.handle(&ws.token, request(json!({"op":"tell","app":true})))?;
    let args = ["ask", "May I go on?", "--from", "claude"];
    app.engine.json(Some(&ws.file), &args, None)?;
    shown(root.path(), &app, 0)?;
    let [id] = &shown(root.path(), &app, 700)?[..] else {
        panic!("one question waits");
    };
    let next = setup(root.path())?;
    assert!(next.told(id.clone(), "yourself".into()));
    assert!(!next.told("question-none".into(), "yourself".into()));
    assert_eq!(shown(root.path(), &app, 700)?, [""; 0]);
    Ok(())
}

#[test]
fn a_changed_pool_that_waits_for_a_yes_is_told_once_and_with_it_what_else_waits() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    app.handle(&ws.token, request(json!({"op":"tell","app":true})))?;
    let shown = |later| shown(root.path(), &app, later);
    assert_eq!(shown(0)?, [""; 0]);
    rewrite(&ws.file, |pool| pool["groups"]["cpu"]["limit"] = json!(9))?;
    let token = Workspace::open(&ws.file)?.token;
    let pool = format!("pool-{}", &token[..16]);
    assert_eq!(shown(0)?, [""; 0]);
    assert_eq!(shown(700)?, [&*pool]);
    // Nothing else is quiet because of it.
    let args = ["ask", "May I go on?", "--from", "claude"];
    app.engine.json(Some(&ws.file), &args, None)?;
    assert_eq!(shown(0)?, [&*pool]);
    assert_eq!(shown(700)?.len(), 2);
    // With the yes only the question is left, and with its answer nothing.
    app.handle(&token, Request::Allow {})?;
    let left = shown(700)?;
    assert!(left.contains(&pool) && left.len() == 2);
    let ids = left.iter().find(|id| **id != pool);
    let answer = json!({"op":"answer","ids":ids,"answer":"yourself"});
    app.handle(&token, request(answer))?;
    assert_eq!(shown(0)?, [""; 0]);

    // One that nobody has ever allowed is no news.
    let (_, other) = neighbour(&app, "other")?;
    app.handle("", Request::OpenFactory { id: other })?;
    assert!(app.watched().is_none());
    Ok(())
}

#[cfg(unix)]
#[test]
fn phone_access_serves_only_the_pool_that_was_reviewed() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    // Any free port, and once a change just before the server reads the pool.
    wrap(
        root.path(),
        &mut app,
        r#"case "$*" in *"remote serve"*)
    set -- "$@" --port 0
    [ ! -e change ] || echo >> pool.json;;
esac"#,
    )?;
    let policy = json!({"start":true,"leaders":[]});
    let turn_on = || {
        app.handle(
            &ws.token,
            request(json!({"op":"phoneAccess","policy":policy})),
        )
    };
    let on = turn_on()?;
    assert_eq!((&on["running"], &on["error"]), (&json!(true), &Value::Null));
    app.handle(
        &ws.token,
        request(json!({"op":"phoneAccess","policy":null})),
    )?;
    fs::write(root.path().join("change"), "")?;
    let changed = turn_on()?;
    assert_eq!(changed["running"], false);
    assert!(
        changed["error"]
            .as_str()
            .unwrap()
            .contains("The pool changed")
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn phone_access_comes_back_after_its_server_has_ended() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    let (_, other) = neighbour(&app, "other")?;
    wrap(
        root.path(),
        &mut app,
        r#"case "$*" in *"remote serve"*)
    echo $$ >> servers
    [ ! -e taken ] || exit 1
    set -- "$@" --port 0;;
esac"#,
    )?;
    let servers = || -> Vec<String> {
        let all = fs::read_to_string(root.path().join("servers")).unwrap();
        all.lines().map(str::to_owned).collect()
    };
    let serves = || {
        let args = ["remote", "devices"];
        app.engine.json(Some(&ws.file), &args, None).unwrap()["serving"] == true
    };
    // It takes a moment to end, and the app looks once a minute.
    let end = |server: &str| {
        let done = std::process::Command::new("kill").arg(server).status();
        assert!(done.unwrap().success());
        until(|| !serves());
    };
    let policy = json!({"start":false,"leaders":[]});
    let on = request(json!({"op":"phoneAccess","policy":policy}));
    app.handle(&ws.token, on)?;
    app.phone_again();
    assert_eq!(servers().len(), 1);
    end(&servers()[0]);
    app.phone_again();
    assert!(serves());
    assert_eq!(servers().len(), 2);

    // Another program can have its port for a while.
    fs::write(root.path().join("taken"), "")?;
    end(&servers()[1]);
    app.phone_again();
    assert!(!serves());
    fs::remove_file(root.path().join("taken"))?;
    // Nobody starts one while a person changes the factory or its access.
    let changing = app.session.write().unwrap();
    app.phone_again();
    drop(changing);
    assert_eq!(servers().len(), 3);
    app.phone_again();
    assert!(serves());
    assert_eq!(servers().len(), 4);

    app.handle("", Request::OpenFactory { id: other })?;
    app.phone_again();
    assert!(!serves());
    assert_eq!(servers().len(), 4);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_pass_of_maintenance_holds_up_no_change_and_ends_where_it_began() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    let (_, other) = neighbour(&app, "other")?;
    // A pass can wait a quarter of an hour for the agents. This one gives up by itself.
    wrap(
        root.path(),
        &mut app,
        r#"case "$*" in *"upkeep maintain"*) echo "$*" >> passes
            until [ -e go ] || [ $((n += 1)) -gt 1500 ]; do sleep 0.02; done
            echo '{"version":1,"status":"complete"}'; exit 0;; esac"#,
    )?;
    let app = &app;
    let ask = |data: Value| {
        let open = app.current()?.pool.clone().unwrap();
        app.handle(&open.token, request(data))
    };
    let policy = json!({"fleet":false,"tools":[],"integrations":true,"spoolCli":false,
        "spoolDesktop":false,"source":false,"intervalHours":24});
    let approve = || ask(json!({"op":"maintenance","policy":policy}));
    let off = || ask(json!({"op":"maintenance","policy":null}));
    let pass = || ask(json!({"op":"maintain","ifDue":true}));
    let maintaining = || -> Result<Value> {
        Ok(ask(json!({"op":"upkeep","refresh":false}))?["maintaining"].take())
    };
    let refused = |said: Result<Value>| said.unwrap_err().to_string();
    let passes = || fs::read_to_string(root.path().join("passes"));
    let trust = |auto: bool| {
        ask(json!({"op":"settings","access":{"trusted":true,"allIn":false,"autoRefresh":auto}}))
    };
    approve()?;
    thread::scope(|scope| {
        let first = scope.spawn(pass);
        until(|| passes().is_ok());
        let changed = || {
            assert_eq!(maintaining()?, true);
            assert_eq!(trust(true)?["access"]["autoRefresh"], true);
            assert_eq!(refused(pass()), "Maintenance is already running");

            // The pass keeps its policy until it ends, but none follows it.
            let lock = fs::File::create(ws.file.with_file_name(".spool").join("upkeep.lock"))?;
            lock.lock()?;
            assert!(refused(off()).contains("another maintenance operation is running"));
            assert_eq!(refused(pass()), "Review maintenance settings first");
            drop(lock);
            off()?;

            ask(json!({"op":"openFactory","id":other}))?;
            trust(false)?;
            assert_eq!(maintaining()?, false);
            approve()?;
            assert!(refused(pass()).contains("another factory"));
            anyhow::Ok(())
        };
        let changed = changed();
        fs::write(root.path().join("go"), "")?;
        assert_eq!(first.join().unwrap()?["status"], "complete");
        changed
    })?;
    assert_eq!(passes()?.lines().count(), 1);
    assert!(passes()?.contains(path_str(&ws.file)?));
    pass()?;
    assert_eq!(passes()?.lines().count(), 2);
    Ok(())
}

#[cfg(unix)]
#[test]
fn the_window_and_the_menu_bar_answer_while_a_job_is_added() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    let mission = json!({
        "version":1,"family":"demo","goal":"small change","root":".","files":["code"],
        "writable":["code"],"verify":["true"],"budget":1,"timeout_ms":1000
    });
    fs::write(root.path().join("code"), "original")?;
    fs::write(root.path().join("mission.json"), mission.to_string())?;
    let draft = app.handle(&ws.token, Request::FirstMission {})?;
    let draft = draft["token"].as_str().unwrap();
    // It gives up by itself. A test that is stopped cannot always take it along.
    wrap(
        root.path(),
        &mut app,
        r#"case "$*" in *"queue add"*) touch adding
            until [ -e go ] || [ $((n += 1)) -gt 1500 ]; do sleep 0.02; done;; esac"#,
    )?;
    let app = &app;
    let add = || app.submit(&ws, draft, "job", 0);
    thread::scope(|scope| {
        let adding = scope.spawn(add);
        until(|| root.path().join("adding").exists());
        let (done, answer) = std::sync::mpsc::channel();
        scope.spawn(move || done.send(app.selected().is_ok()));
        let answer = answer.recv_timeout(Duration::from_secs(5));
        // What is being added cannot be added again.
        let again = answer.is_ok().then(add);
        fs::write(root.path().join("go"), "")?;
        assert_eq!(adding.join().unwrap()?["status"], "queued");
        assert_eq!(answer, Ok(true));
        assert!(again.is_some_and(|again| again.is_err()));
        anyhow::Ok(())
    })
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
    let queue = app.handle(
        &ws.token,
        Request::Snapshot {
            refresh: false,
            since: 0,
        },
    )?;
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
    let queue = reopened.handle(
        &ws.token,
        Request::Snapshot {
            refresh: false,
            since: 0,
        },
    )?;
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

fn open_demo(app: &Bridge) -> Result<Value> {
    let id = open_case(&app.handle("", Request::Catalog {})?)?;
    app.handle("", request(json!({"op":"demo","challenge":id})))
}

fn open_case(catalog: &Value) -> Result<String> {
    let mut rows = catalog["challenges"].as_array().unwrap().iter();
    let row = rows.find(|r| r["status"] == "open");
    let row = row.context("No open challenge")?;
    Ok(row["id"].as_str().unwrap().to_owned())
}

#[test]
fn public_demo_exports_a_checked_patch_without_a_workspace() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut app = setup(root.path())?;
    let record = open_demo(&app)?;
    let id = record["challenge"].as_str().unwrap();
    let hash = record["case_sha256"].as_str().unwrap();
    let folder = root.path().join("test cases");
    fs::create_dir(&folder)?;
    let patch = folder.join(format!("case-{id}.patch"));
    app.case_save_dir = Some(folder);
    let receipt = app.handle(
        "",
        request(json!({"op":"saveCheckedCase","caseSha256":hash,"format":"patch"})),
    )?;
    assert_eq!(receipt["file"], json!(patch));
    assert_eq!(receipt["bytes"], fs::metadata(&patch)?.len());
    let fixture = root.path().join("examples/community");
    fs::create_dir_all(&fixture)?;
    fs::write(
        fixture.join("cases.json"),
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/community/cases.json"
        ))
        .replace("\r\n", "\n"),
    )?;
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    assert!(
        std::process::Command::new("git")
            .current_dir(root.path())
            .env("GIT_DIR", null)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", null)
            .env("GIT_ATTR_NOSYSTEM", "1")
            .args(["-c", "core.autocrlf=false"])
            .args(["apply", "--no-index", "--check"])
            .arg(patch)
            .status()?
            .success()
    );
    assert!(app.selected()?.is_none());
    assert!(!app.data.exists() && !root.path().join(".spool").exists());
    Ok(())
}

#[test]
fn a_checked_case_replays_its_original_numbers_and_preserves_existing_files() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut app = setup(root.path())?;
    let path = root.path().join("contributor input.json");
    let copy = root.path().join("case-alias-2.json");
    fs::write(
        &path,
        br#"{"version":1,"challenge":"alias-2","values":[2,3,4,9]}"#,
    )?;
    let record = app.public_case(&["community", "check", path_str(&path)?])?;
    let hash = record["case_sha256"].as_str().unwrap();
    let mut changed = record.clone();
    changed["evidence"]["before"] = json!([0, 0]);
    fs::write(&path, serde_json::to_vec(&changed)?)?;
    assert!(
        app.public_case(&["community", "check", path_str(&path)?])
            .is_err()
    );
    fs::remove_file(path)?;
    assert!(
        app.save_case(hash, CaseFormat::Patch, |_| unreachable!())
            .is_err()
    );
    let save = || request(json!({"op":"saveCheckedCase","caseSha256":hash,"format":"json"}));
    assert!(app.handle("", save())?.is_null());
    assert!(!copy.exists());
    app.case_save_dir = Some(root.path().to_owned());
    let receipt = app.handle("", save())?;
    assert_eq!(receipt["file"], json!(copy));
    assert_eq!(receipt["bytes"], fs::metadata(&copy)?.len());
    assert_eq!(
        app.engine
            .json(None, &["community", "check", path_str(&copy)?], None)?,
        record
    );
    fs::write(&copy, b"existing")?;
    assert!(app.handle("", save()).is_err());
    assert_eq!(fs::read(copy)?, b"existing");
    assert!(app.selected()?.is_none());
    assert!(!app.data.exists() && !root.path().join(".spool").exists());
    Ok(())
}

#[test]
fn a_new_check_during_the_picker_invalidates_the_pending_save() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let demo = |id: &str| {
        app.handle(
            "",
            Request::Demo {
                challenge: id.into(),
            },
        )
    };
    let first = demo("alias-1")?;
    let hash = first["case_sha256"].as_str().unwrap();
    let destination = root.path().join("stale.json");
    let changed = app.save_case(hash, CaseFormat::Json, |_| {
        demo("alias-2").unwrap();
        Some(destination.clone())
    });
    assert!(changed.is_err() && !destination.exists());
    let request = || request(json!({"op":"saveCheckedCase","format":"json","caseSha256":hash}));
    assert!(app.handle("", request()).is_err());
    assert!(setup(root.path())?.handle("", request()).is_err());
    demo("alias-1")?;
    local_workspace(root.path(), &app)?;
    assert!(app.handle("", request()).is_err());
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_non_utf8_destination_leaves_the_checked_case_available_for_retry() -> Result<()> {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let record = app.handle("", request(json!({"op":"demo","challenge":"alias-2"})))?;
    let hash = record["case_sha256"].as_str().unwrap();
    let invalid = root.path().join(OsStr::from_bytes(b"case-\xff.json"));
    let error = app
        .save_case(hash, CaseFormat::Json, |_| Some(invalid.clone()))
        .unwrap_err();
    assert!(error.to_string().contains("UTF-8"));
    assert!(!invalid.exists());
    assert!(app.selected()?.is_none());
    let output = root.path().join("case.json");
    app.save_case(hash, CaseFormat::Json, |_| Some(output.clone()))?;
    assert_eq!(serde_json::from_slice::<Value>(&fs::read(output)?)?, record);
    Ok(())
}

#[cfg(unix)]
#[test]
fn missing_git_leaves_the_public_json_export_available() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut app = setup(root.path())?;
    // Isolate PATH for the bundled CLI without changing other test processes.
    wrap(root.path(), &mut app, "export PATH=/no-such-spool-tools")?;
    let record = open_demo(&app)?;
    let hash = record["case_sha256"].as_str().unwrap();
    let hint = app
        .save_case(hash, CaseFormat::Patch, |_| unreachable!())
        .unwrap_err()
        .to_string();
    assert!(hint.contains("Git") && hint.contains("Save JSON"));
    let output = root.path().join("case.json");
    app.save_case(hash, CaseFormat::Json, |_| Some(output.clone()))?;
    assert_eq!(serde_json::from_slice::<Value>(&fs::read(output)?)?, record);
    Ok(())
}

#[test]
fn a_leader_question_selects_one_checked_handoff_without_acknowledging_it() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let script = root.path().join("focus.py");
    fs::write(
        &script,
        r#"
import json, pathlib, sys
home = pathlib.Path(__file__).parent
with (home / "calls").open("a") as out:
    print("probe" if "--probe" in sys.argv else "work", file=out)
if "--probe" in sys.argv:
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
else:
    payload = json.load(sys.stdin)
    (home / "worker.json").write_text(json.dumps(payload))
    answer = json.dumps(dict(answer="Review the check.", action="none"))
    print(json.dumps(dict(brief="ok", edits={"answer.json":answer})))
"#,
    )?;
    let py = if cfg!(windows) { "python" } else { "python3" };
    let pool = json!({
        "version":1, "default":"solo",
        "groups":{"cpu":{"billing":"local","slots":1,"limit":3}},
        "resources":{"local":{"group":"cpu","units":1,"probe":true,"context_bytes":16384,
                "command":[py,"-I","-S",script]}},
        "actions":{"solo":{"writer":"local"}}
    });
    fs::write(&app.default_pool, serde_json::to_vec(&pool)?)?;
    let mut ws = Workspace::open(&app.default_pool)?;
    ws.access.trusted = true;
    app.select(ws.clone())?;
    let token = &ws.token;
    app.handle(token, Request::TeamInit { share_all: true })?;
    let send = |id: &str, text: &str| {
        app.handle(
            token,
            Request::TeamSend {
                id: id.into(),
                text: text.into(),
                to: "leader".into(),
                reply_to: None,
            },
        )
    };
    send("other", "UNRELATED_PRIVATE_HANDOFF")?;
    let team = send("review", "Check the repair.")?;
    let message = app.handle(
        token,
        Request::TeamRead {
            id: "review".into(),
            kind: "message".into(),
        },
    )?;
    let lead = json!({
        "op":"lead","id":"lead-review","resources":["local"],"history":[],"message":"What next?",
        "focus":{"id":"review","revision":team["revision"],"poolSha256":team["pool_sha256"],"sha256":message["sha256"]}
    });
    let mut spoof = lead.clone();
    spoof["focus"]["text"] = json!("different text");
    assert!(serde_json::from_value::<Request>(spoof).is_err());
    for (key, value) in [
        ("poolSha256", json!("1".repeat(64))),
        ("sha256", json!("2".repeat(64))),
        ("revision", json!(1)),
    ] {
        let mut stale = lead.clone();
        stale["focus"][key] = value;
        assert!(app.handle(token, request(stale)).is_err());
    }
    assert!(!root.path().join("calls").exists());
    let turn = app.handle(token, request(lead))?;
    assert_eq!(turn["status"], "verified", "{turn}");
    assert_eq!(turn["focus"], json!({"id":"review","from":"operator"}));
    let input: Value = serde_json::from_slice(&fs::read(root.path().join("worker.json"))?)?;
    let body: Value = serde_json::from_str(input["files"]["request.json"].as_str().unwrap())?;
    assert_eq!(body["focus"]["text"], "Check the repair.");
    assert_eq!(body["focus"]["untrusted"], true);
    assert!(!input.to_string().contains("UNRELATED_PRIVATE_HANDOFF"));
    assert!(
        !input
            .to_string()
            .contains(message["sha256"].as_str().unwrap())
    );
    assert_eq!(
        app.handle(token, Request::History {})?["turns"][0]["focus"],
        turn["focus"]
    );
    assert_eq!(
        app.handle(token, Request::Team {})?["revision"],
        team["revision"]
    );
    // Nobody but the leader's person can put its mail away.
    let ack = |more: Value| -> Result<Value> {
        let mut body = json!({"op":"teamAck","id":"other"});
        body.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        app.handle(token, serde_json::from_value(body)?)
    };
    assert!(ack(json!({})).is_err());
    let team = ack(json!({"leader":true}))?;
    let done = |id: &str| {
        let all = team["messages"].as_array().unwrap();
        !all.iter().find(|m| m["id"] == id).unwrap()["acknowledged_at"].is_null()
    };
    assert!(done("other") && !done("review"));
    Ok(())
}

#[test]
fn proposal_bridge_requires_native_files_and_an_exact_single_review() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    let call = |args: &[&str]| app.engine.json(Some(&ws.file), args, None);
    let pool = call(&["team", "init", "--share-all"])?["pool_sha256"].clone();
    let id = "fix-1";
    let choose =
        || request(json!({"op":"chooseProposal","id":id,"agent":"local","poolSha256":pool}));
    let file = root.path().join("mission name.json");
    let reply = root.path().join("return.json");
    let item = root.path().join("answer.txt");
    fs::write(&item, "original\n")?;
    fs::write(root.path().join("example.txt"), "expected\n")?;
    fs::write(
        &file,
        serde_json::to_vec(&json!({
            "version":1,"family":"check","goal":"Correct the file","root":".",
            "files":["answer.txt","example.txt"],"writable":["answer.txt"],
            "verify":["git","diff","--no-index","--quiet","--","answer.txt","example.txt"],
            "budget":1,"timeout_ms":5000
        }))?,
    )?;
    for extra in [
        json!({"path":"alternate.json"}),
        json!({"verify":["another"]}),
        json!({"edits":{"x":"bad"}}),
    ] {
        let mut op = json!({"op":"chooseProposal","id":id,"agent":"local","poolSha256":pool});
        op.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        assert!(serde_json::from_value::<Request>(op).is_err());
    }
    let run = |op| app.handle(&ws.token, request(op));
    assert_eq!(app.proposal.handle(choose(), call, |_| None)?, Value::Null);
    let preview = app
        .proposal
        .handle(choose(), call, |_| Some(file.clone()))?;
    let share = |pin: &Value| json!({"op":"shareProposal","poolSha256":pool,"id":id,"agent":"local","offerSha256":pin});
    let token = &preview["offer_sha256"];
    assert!(run(share(&json!("c".repeat(64)))).is_err());
    assert!(run(share(token)).is_err());
    assert_eq!(
        app.proposal
            .handle(choose(), call, |_| Some(file.clone()))?,
        preview
    );
    assert_eq!(run(share(token))?["status"], "offered");
    assert!(run(share(token)).is_err());
    let packet = run(json!({"op":"proposalRequest","id":id,"agent":"local","poolSha256":pool}))?;
    assert_eq!(packet, preview["request"]);
    let export = |sha: &Value| {
        request(
            json!({"op":"saveProposalPacket","id":id,"agent":"local","poolSha256":pool,"requestSha256":sha}),
        )
    };
    let packet_path = root.path().join("packet.json");
    let pin = &packet["request_sha256"];
    assert_eq!(
        app.proposal.handle(export(pin), call, |_| None)?,
        Value::Null
    );
    assert!(
        app.proposal
            .handle(export(&json!("c".repeat(64))), call, |_| Some(
                packet_path.clone()
            ))
            .is_err()
    );
    assert!(!packet_path.exists());
    let saved = app.proposal.handle(export(pin), call, |name| {
        assert_eq!(name, "spool-fix-1.json");
        Some(packet_path.clone())
    })?;
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&packet_path)?)?,
        packet
    );
    assert_eq!(saved["bytes"], fs::metadata(&packet_path)?.len());
    assert!(saved.get("file").is_none());
    assert!(
        app.proposal
            .handle(export(pin), call, |_| Some(file.clone()))
            .is_err()
    );
    let import = || {
        request(
            json!({"op":"importProposal","poolSha256":pool,"agent":"local",
        "id":id,"requestSha256":packet["request_sha256"]}),
        )
    };
    let edits = |edits: Value| {
        let answer = json!({"version":1,"request_sha256":packet["request_sha256"],"edits":edits});
        fs::write(&reply, answer.to_string())
    };
    // Whoever wrote the answer hears what is wrong with it, and nobody where it is.
    let refused = || {
        let said = app.proposal.handle(import(), call, |_| Some(reply.clone()));
        said.unwrap_err().to_string()
    };
    fs::write(&reply, "Here is my answer: {}")?;
    assert_eq!(refused(), "expected a versioned proposal object");
    fs::write(&reply, " ".repeat(300 * 1024))?;
    assert!(refused().starts_with("cannot read the answer file return.json: "));
    edits(json!({"example.txt":"x\n"}))?;
    assert!(refused().starts_with("the answer edits a file outside writable"));
    edits(json!({"answer.txt":"expected\n"}))?;
    assert_eq!(
        app.proposal
            .handle(import(), call, |_| Some(reply.clone()))?["status"],
        "submitted"
    );
    let review = || run(json!({"op":"reviewProposal","poolSha256":pool,"id":id}));
    let check = review()?;
    let pin = &check["review_sha256"];
    let verify =
        || run(json!({"op":"verifyProposal","poolSha256":pool,"id":id,"reviewSha256":pin}));
    let patch = || run(json!({"op":"proposalPatch","poolSha256":pool,"id":id,"reviewSha256":pin}));
    assert!(patch().is_err());
    assert!(verify().is_err());
    assert_eq!(review()?, check);
    app.proposal.clear();
    assert!(verify().is_err());
    let says = "cannot read /private/some/x.py: gone";
    let broken = |_: &[&str]| -> Result<Value> { bail!(says) };
    let op = json!({"op":"verifyProposal","poolSha256":pool,"id":id,"reviewSha256":pin});
    assert_eq!(review()?, check);
    let said = app.proposal.handle(request(op), broken, |_| None);
    assert_eq!(said.unwrap_err().to_string(), "cannot read x.py: gone");
    assert_eq!(review()?, check);
    assert_eq!(verify()?["status"], "verified");
    assert!(verify().is_err());
    assert!(patch().is_err());
    assert_eq!(review()?["status"], "verified");
    assert_eq!(patch()?["patch"], check["patch"]);
    assert_eq!(patch()?["patch"], check["patch"]);
    let save =
        || request(json!({"op":"saveProposalPatch","id":id,"poolSha256":pool,"reviewSha256":pin}));
    let destination = root.path().join("verified.patch");
    assert_eq!(app.proposal.handle(save(), call, |_| None)?, Value::Null);
    assert!(
        app.proposal
            .handle(save(), call, |_| Some(root.path().join("text.sh")))
            .is_err()
    );
    assert!(!root.path().join("text.sh").exists());
    let saved = app.proposal.handle(save(), call, |name| {
        assert_eq!(name, "spool-fix-1.patch");
        Some(destination.clone())
    })?;
    assert_eq!(
        fs::read(&destination)?,
        check["patch"].as_str().unwrap().as_bytes()
    );
    assert_eq!(
        saved,
        json!({"bytes":fs::metadata(&destination)?.len(),"sha256":check["patch_sha256"]})
    );
    assert!(
        app.proposal
            .handle(save(), call, |_| Some(destination.clone()))
            .is_err()
    );
    let stale = root.path().join("stale.patch");
    assert!(
        app.proposal
            .handle(save(), call, |_| {
                fs::write(&item, "changed while choosing a directory").unwrap();
                Some(stale.clone())
            })
            .is_err()
    );
    assert!(!stale.exists());
    fs::write(&item, "original\n")?;
    let list = run(json!({"op":"proposalList","poolSha256":pool}))?;
    let closed = run(json!({"op":"closeProposal","poolSha256":pool,"id":id,
        "closeSha256":list["proposals"][0]["close_sha256"]}))?;
    assert_eq!(closed["status"], "closed");
    assert!(review().is_err());
    assert!(
        app.proposal
            .handle(export(&packet["request_sha256"]), call, |_| Some(
                root.path().join("closed.json")
            ))
            .is_err()
    );
    assert!(!root.path().join("closed.json").exists());
    assert_eq!(fs::read_to_string(item)?, "original\n");
    Ok(())
}

#[test]
fn a_failed_check_of_a_proposal_says_why_and_what_it_printed() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    let call = |args: &[&str]| app.engine.json(Some(&ws.file), args, None);
    let pool = call(&["team", "init", "--share-all"])?["pool_sha256"].clone();
    let run = |op| app.handle(&ws.token, request(op));
    fs::write(root.path().join("answer.txt"), "original\n")?;
    fs::write(root.path().join("example.txt"), "expected\n")?;
    let (file, reply) = (
        root.path().join("mission.json"),
        root.path().join("return.json"),
    );
    let differs = json!([
        "git",
        "diff",
        "--no-index",
        "--",
        "answer.txt",
        "example.txt"
    ]);
    let verdict = |id: &str, verify: Value| -> Result<Value> {
        let mission = json!({
            "version":1,"family":"check","goal":"Correct the file","root":".",
            "files":["answer.txt","example.txt"],"writable":["answer.txt"],
            "verify":verify,"budget":1,"timeout_ms":5000
        });
        fs::write(&file, mission.to_string())?;
        let mut op = json!({"op":"chooseProposal","id":id,"agent":"local","poolSha256":pool});
        let preview = app
            .proposal
            .handle(request(op.clone()), call, |_| Some(file.clone()))?;
        op["op"] = json!("shareProposal");
        op["offerSha256"] = preview["offer_sha256"].clone();
        let sha = run(op.clone())?["request_sha256"].clone();
        let edits = json!({"answer.txt":"different\n"});
        let answer = json!({"version":1,"request_sha256":sha,"edits":edits});
        fs::write(&reply, answer.to_string())?;
        op.as_object_mut().unwrap().remove("offerSha256");
        op["op"] = json!("importProposal");
        op["requestSha256"] = sha;
        app.proposal
            .handle(request(op), call, |_| Some(reply.clone()))?;
        let review = run(json!({"op":"reviewProposal","poolSha256":pool,"id":id}))?;
        run(json!({"op":"verifyProposal","poolSha256":pool,"id":id,
            "reviewSha256":review["review_sha256"]}))
    };
    let wrong = verdict("wrong", differs)?;
    assert_eq!(wrong["status"], "failed");
    assert_eq!(wrong["reason"], "check_failed");
    assert!(wrong["output"].as_str().unwrap().contains("+expected"));
    let empty = verdict("empty", json!(["git", "--version"]))?;
    assert_eq!(empty["reason"], "passed_before");
    assert!(empty["why"].as_str().unwrap().contains("old files"));
    Ok(())
}

/// Thousands of jobs that ended are most of a report.
#[cfg(unix)]
#[test]
fn only_the_window_gets_jobs_that_are_over_and_only_those_it_lacks() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut app = setup(root.path())?;
    let ws = local_workspace(root.path(), &app)?;
    wrap(root.path(), &mut app, r#"echo "$*" >> asked"#)?;
    let window = |frame: Value| -> Result<_> {
        Ok(app.handle(&ws.token, serde_json::from_value(frame)?)?["queue"]["jobs"].take())
    };
    assert_eq!(window(json!({"op":"snapshot","refresh":false}))?, json!([]));
    window(json!({"op":"snapshot","refresh":false,"since":70}))?;
    app.look.lock().unwrap().asked = Instant::now().checked_sub(glance::EVERY).unwrap();
    assert!(app.glance().is_some());
    let asked = fs::read_to_string(root.path().join("asked"))?;
    let since = asked
        .lines()
        .filter_map(|l| l.split_once("--since ")?.1.split(' ').next());
    assert_eq!(
        since.collect::<Vec<_>>(),
        ["0", "70", &u64::MAX.to_string()]
    );
    Ok(())
}

#[test]
fn the_menu_bar_lives_on_what_the_window_reads_and_reads_only_without_it() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut app = setup(root.path())?;
    let line = |app: &Bridge| app.glance().unwrap().rows[0].text.clone();
    let later = |app: &Bridge| {
        app.look.lock().unwrap().asked = Instant::now().checked_sub(glance::EVERY).unwrap();
    };
    assert_eq!(line(&app), "No factory is open");
    let ws = local_workspace(root.path(), &app)?;
    app.item.set(thread::current()).unwrap();
    later(&app);
    app.handle(
        &ws.token,
        Request::Snapshot {
            refresh: false,
            since: 0,
        },
    )?;
    // The thread that draws need not wait for its next look.
    let started = Instant::now();
    thread::park_timeout(Duration::from_secs(60));
    assert!(started.elapsed() < Duration::from_secs(30));
    assert!(!app.unattended());
    // No engine answers now, so this is what the window read.
    let engine = std::mem::replace(&mut app.engine, Engine(root.path().join("gone")));
    assert_eq!(line(&app), "Nothing is running");
    later(&app);
    assert_eq!(line(&app), glance::LOST);
    app.engine = engine;
    later(&app);
    assert_eq!(line(&app), "Nothing is running");
    // Nobody else keeps the readings current now, except a shift.
    assert!(app.unattended());
    let shift = app.worker.lock().unwrap();
    assert!(!app.unattended());
    drop(shift);

    // Turned off, it reads nothing, and the readings are kept current all the same
    // once the window has not asked for a while.
    app.handle("", Request::MenuBar { on: Some(false) })?;
    app.look.lock().unwrap().alone = false;
    later(&app);
    assert_eq!(app.glance(), None);
    assert!(!app.unattended());
    assert!(app.look.lock().unwrap().asked.elapsed() >= glance::EVERY);
    app.look.lock().unwrap().asked = Instant::now().checked_sub(glance::SILENT).unwrap();
    assert!(app.unattended());
    app.handle("", Request::MenuBar { on: Some(true) })?;
    // Facts of a pool that changed since the person chose it are not shown.
    fs::write(&ws.file, b"{}")?;
    assert_eq!(line(&app), glance::LOST);
    Ok(())
}
