use super::*;
use serde_json::json;

#[test]
fn consistent_snapshot_and_export_paths() {
    for path in [
        "",
        "/root",
        "./name",
        "x//y",
        "x/",
        "a/../b",
        "a/./b",
        "a/.GIT/data",
        "a\\b",
        "a/\nb",
        "a/\0b",
    ] {
        assert!(!source_path(path), "{path}");
    }
    assert!(source_path("a directory/日本語.rs"));
}

#[test]
fn odd_names_stay_inside_their_folder() {
    let names = ["src/a b/日本語.rs", ".github/x", "a.b-c_d"].map(String::from);
    crate::odd::each(names.to_vec(), |raw| {
        let name = String::from_utf8_lossy(raw);
        let long = name.repeat(1 + 5000 / (1 + name.len()));
        let short = compact(long.clone());
        assert!(short.len() <= 4096 && long.starts_with(&short));
        if ssh_alias(&name).is_ok() {
            assert!(!name.starts_with('-') && !name.contains([' ', '/', '\n', '$', '\'']));
        }
        if !source_path(&name) {
            assert!(identifier(&name).is_err());
            return false;
        }
        assert!(!name.starts_with('/') && !name.ends_with('/'));
        let odd = |part: &str| ["", ".", "..", ".git"].contains(&part);
        assert!(!name.to_ascii_lowercase().split('/').any(odd));
        true
    });
}

#[test]
fn gateways_need_api_permission_even_when_the_proxy_runs_here() {
    for gateway in ["openrouter", "litellm"] {
        for billing in ["local", "subscription", "credit", "api"] {
            let pool: Pool = serde_json::from_value(json!({
                "version":1, "default":"solo", "groups":{"g":{"slots":1, "billing":billing}},
                "resources":{"worker":{"group":"g", "units":1, "context_bytes":4096,
                    "command":["python3","-I","worker.py",gateway,"--model","alias","--allow-remote"]}},
                "actions":{"solo":{"writer":"worker"}}
            }))
            .unwrap();
            assert_eq!(pool.validate().is_ok(), billing == "api");
            assert_eq!(
                crate::integrations::adapter(&pool.resources["worker"], billing),
                ("api", Some(gateway))
            );
        }
    }
}

#[test]
fn a_pool_may_leave_out_a_limit_and_keeps_its_fingerprint() {
    let with = |group: serde_json::Value| -> Pool {
        serde_json::from_value(json!({
            "version":1,"default":"solo","groups":{"plan":group},
            "resources":{"near":{"group":"plan","command":["work"],"units":1,"context_bytes":4096}},
            "actions":{"solo":{"writer":"near"}}
        }))
        .unwrap()
    };
    let none = with(json!({"slots":1,"billing":"subscription"}));
    let largest = with(json!({"slots":1,"billing":"subscription","limit":4_294_967_295_u32}));
    // What Spool 0.1.13 made of the second one. Jobs wait under this name.
    let was = "cbb8611596abc0ecf3e3fd570dfd14b08424b412cb009d257671551b4b728e0c";
    assert_eq!(hash(&none).unwrap(), was);
    assert_eq!(hash(&largest).unwrap(), was);
    assert!(largest.file().unwrap()["groups"]["plan"]["limit"].is_null());
    let some = with(json!({"slots":1,"billing":"subscription","limit":5}));
    assert_eq!(some.file().unwrap()["groups"]["plan"]["limit"], 5);
}

#[test]
fn odd_pools_are_refused_or_can_be_used() {
    let pool = json!({
        "version":1,"default":"solo","planner":["plan"],"check_inside":["box","{dir}"],
        "windows":{
            "week":{"kind":"periodic","limit":9,"seconds":604_800,"anchor":3},
            "month":{"kind":"monthly","limit":9},
            "roll":{"kind":"rolling","limit":9,"seconds":18_000},
            "seen":{"kind":"observed","limit":9,"max_age_seconds":600},
            "gift":{"kind":"expires","limit":9,"expires_at":2_000_000_000}
        },
        "collectors":{"meter":{"command":["read"],"windows":["seen"]}},
        "groups":{
            "here":{"slots":2,"limit":90,"billing":"local","windows":["week","month"]},
            "far":{"slots":1,"limit":9,"billing":"credit","windows":["roll","gift"],
                "expires_at":2_000_000_000}
        },
        "resources":{
            "near":{"group":"here","command":["work","--model","a"],"env":["HOME"],
                "units":1,"context_bytes":4096,"probe":true},
            "away":{"group":"far","command":["work"],"host":"peer","units":2,
                "context_bytes":4096,"capabilities":["gpu"]}
        },
        "actions":{
            "solo":{"writer":"near"},
            "pair":{"readers":["near"],"writer":"away","max_attempts":2}
        }
    });
    crate::odd::each(vec![pool.to_string()], |raw| {
        let Ok(pool) = serde_json::from_slice::<Pool>(raw) else {
            return false;
        };
        if pool.validate().is_err() {
            return false;
        }
        let saved = serde_json::to_vec(&pool).unwrap();
        let again: Pool = serde_json::from_slice(&saved).unwrap();
        assert_eq!(hash(&again).unwrap(), digest(&saved));
        // Every limit and time in it goes into a sum.
        let at = 1_700_000_000;
        let mut ledger = crate::store::Ledger::default();
        for action in pool.actions.values() {
            let keys: Vec<_> = action
                .readers
                .iter()
                .chain([&action.writer])
                .cloned()
                .collect();
            assert!(action.units(&pool) >= keys.len() as u64);
            for _ in 0..2 {
                let _ = ledger.stage_at(&pool, &keys, at);
            }
            ledger.pause_group(&pool, &action.writer, None, at);
            ledger.usage.priority(&pool, &action.writer, at);
        }
        ledger.balances(&pool, at + 1_000_000);
        true
    });
}

#[test]
fn a_pool_that_still_names_where_models_come_from_hears_what_to_do() {
    let check = |sources: &str, follow: &str| {
        let text = format!(
            r#"{{"version":1,"default":"solo",{sources}
            "groups":{{"g":{{"slots":1,"limit":9,"billing":"local"}}}},
            "resources":{{"w":{{"group":"g",{follow}
                "command":["work"],"units":1,"context_bytes":4096}}}},
            "actions":{{"solo":{{"writer":"w"}}}}}}"#
        );
        serde_json::from_str::<Pool>(&text).map_err(|why| why.to_string())
    };
    let saved = serde_json::to_string(&check("", "").unwrap()).unwrap();
    assert!(!saved.contains("follow") && !saved.contains("model_sources"));
    for (sources, follow, line) in [
        (r#""model_sources":{"codex":{}},"#, "", "line 1 "),
        ("", r#""follow":{"source":"codex"},"#, "line 3 "),
    ] {
        let why = check(sources, follow).unwrap_err();
        assert!(why.contains("Take out model_sources and every follow at"));
        assert!(why.contains(line), "{why}");
    }
}

#[test]
fn only_a_model_of_ones_own_can_be_spare_and_that_leaves_the_pool_as_it_is() {
    let pool = |billing, spare: Option<bool>| {
        let mut pool = json!({
            "version":1,"default":"solo",
            "groups":{"own":{"slots":1,"limit":9,"billing":billing}},
            "resources":{"near":{"group":"own","command":["work"],"units":1,"context_bytes":4096}},
            "actions":{"solo":{"writer":"near"}}
        });
        if let Some(spare) = spare {
            pool["groups"]["own"]["spare"] = json!(spare);
        }
        serde_json::from_value::<Pool>(pool).unwrap()
    };
    let same = hash(&pool("local", None)).unwrap();
    for spare in [true, false] {
        let own = pool("local", Some(spare));
        own.validate().unwrap();
        assert_eq!(hash(&own).unwrap(), same);
        for billing in ["subscription", "credit", "api"] {
            let why = pool(billing, Some(spare)).validate().unwrap_err();
            assert!(why.to_string().contains("spare, and own is none"), "{why}");
        }
    }
}

#[test]
fn a_worker_elsewhere_hears_what_its_command_may_not_have() {
    let check = |command: &[&str], env: &[&str]| {
        let pool = json!({
            "version":1,"default":"solo",
            "groups":{"far":{"slots":1,"limit":9,"billing":"local"}},
            "resources":{"away":{"group":"far","command":command,"env":env,"host":"peer",
                "units":1,"context_bytes":4096}},
            "actions":{"solo":{"writer":"away"}}
        });
        let pool: Pool = serde_json::from_value(pool).unwrap();
        pool.validate().map_err(|why| why.to_string())
    };
    let plain = ["/bin/python3", "a_b.py", "--of=a:1.2+c"];
    assert_eq!(check(&plain, &[]), Ok(()));
    for (word, odd) in [("~/worker.py", "\"~\""), ("a b", "\" \""), ("", "\"\"")] {
        let why = check(&["/bin/python3", word], &[]).unwrap_err();
        assert!(why.starts_with("away works on peer, "), "{why}");
        assert!(why.ends_with(&format!(", not {odd}")), "{why}");
    }
    let why = check(&plain, &["HOME"]).unwrap_err();
    assert!(
        why.starts_with("away works on peer, ") && why.contains("env"),
        "{why}"
    );
}

#[test]
fn a_mission_without_a_time_has_ten_minutes() {
    let short = json!({"version":1,"family":"math","goal":"g","root":".","files":["a"],
        "writable":["a"],"verify":["true"],"budget":1});
    let mission: Mission = serde_json::from_value(short).unwrap();
    assert_eq!((mission.timeout_ms, mission.attempts), (600_000, 1));
}

/// Why this pool or mission is refused, as a person reads it.
fn why<T>(result: Result<T>) -> String {
    format!("{:#}", result.err().expect("it was taken"))
}

#[test]
fn a_name_that_the_pool_does_not_have_is_told_with_its_place() {
    let check = |default: &str, writer: &str, reader: &str| {
        let pool: Pool = serde_json::from_value(json!({
            "version":1, "default":default, "groups":{"g":{"slots":1, "billing":"local"}},
            "resources":{"codex":{"group":"g", "units":1, "context_bytes":4096, "command":["a"]}},
            "actions":{"solo":{"writer":writer, "readers":[reader]}}
        }))
        .unwrap();
        pool.validate()
    };
    check("solo", "codex", "codex").unwrap();
    for (names, says) in [
        (
            ("both", "codex", "codex"),
            "default names action both, which is not in the pool",
        ),
        (
            ("solo", "gemini", "codex"),
            "action solo names worker gemini, which is not in the pool",
        ),
        (
            ("solo", "codex", "grok"),
            "action solo names worker grok, which is not in the pool",
        ),
    ] {
        assert_eq!(why(check(names.0, names.1, names.2)), says);
    }
}

#[test]
fn what_a_mission_has_wrong_is_named() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    fs::write(base.join("a"), "text").unwrap();
    fs::write(base.join("large"), vec![b'x'; MAX + 1]).unwrap();
    let check = |field: &str, value: serde_json::Value| {
        let mut mission = json!({"version":1,"family":"math","goal":"g","root":".","files":["a"],
            "writable":["a"],"verify":["true"],"budget":1});
        mission[field] = value;
        let mission: Mission = serde_json::from_value(mission).unwrap();
        mission
            .snapshot(&base)
            .and_then(|_| mission.verifier(&base))
    };
    check("root", json!(".")).unwrap();
    // A whole path is no way out that somebody else could have written.
    check("root", json!(base)).unwrap();
    check("verify_files", json!([base.join("a")])).unwrap();
    let many: Vec<_> = (0..513).map(|n| format!("f{n}")).collect();
    let at = |name: &str| base.join(name).display().to_string();
    let missing = |field: &str| format!("{field}: cannot find {}: ", at("gone"));
    for (field, value, says) in [
        (
            "files",
            json!(many),
            "files names 513 files. A mission takes up to 512".into(),
        ),
        (
            "writable",
            json!([]),
            "writable must select at least one input file".into(),
        ),
        (
            "family",
            json!("bug fix"),
            "family \"bug fix\": expected an identifier".into(),
        ),
        (
            "verify_hints",
            json!({"a b":"x"}),
            "verify_hints \"a b\": expected an".into(),
        ),
        ("root", json!("gone"), missing("root")),
        ("root", json!("a"), format!("root {} is no folder", at("a"))),
        (
            "root",
            json!("../b"),
            "root ../b leaves the folder of the mission. Write".into(),
        ),
        ("verify_files", json!(["gone"]), missing("verify_files")),
        (
            "verify_files",
            json!(["."]),
            "verify_files names ., which is no file".into(),
        ),
        (
            "verify_files",
            json!(["large"]),
            "verify_files names large, which is over 2 MiB".into(),
        ),
        (
            "verify_files",
            json!(["../b"]),
            "verify_files ../b leaves the folder of the".into(),
        ),
        ("version", json!(2), "version of a mission must be 1".into()),
        ("goal", json!(" "), "goal must have 1 to 65536".into()),
        (
            "verify",
            json!([]),
            "verify must begin with a program".into(),
        ),
        (
            "verify_hints",
            json!({"a":"x".repeat(449)}),
            "verify_hints \"a\" must have 1 to 448 letters".into(),
        ),
        (
            "attempts",
            json!(9),
            "attempts must be from 1 to 8, not 9".into(),
        ),
        (
            "timeout_ms",
            json!(7_200_000),
            "timeout_ms must be from 1 to 3600000, which is an hour, not 7200000".into(),
        ),
        ("budget", json!(0), "budget must be 1 or more".into()),
    ] {
        let why = why(check(field, value));
        assert!(why.starts_with(&says), "{why}\n{says}");
    }
}

#[test]
fn what_a_pool_has_wrong_is_named() {
    let check = |edit: &dyn Fn(&mut serde_json::Value)| {
        let mut pool = json!({
            "version":1,"default":"solo",
            "groups":{"plan":{"slots":1,"limit":9,"billing":"local"}},
            "resources":{"near":{"group":"plan","command":["work"],"units":1,"context_bytes":4096}},
            "actions":{"solo":{"writer":"near"}}
        });
        edit(&mut pool);
        serde_json::from_value::<Pool>(pool).unwrap().validate()
    };
    let twice = |field: &'static str, from: &'static str, name: &'static str| {
        why(check(&|pool| pool[field][name] = pool[field][from].clone()))
    };
    let near = |field: &'static str, value: serde_json::Value| {
        why(check(&|pool| {
            pool["resources"]["near"][field] = value.clone()
        }))
    };
    let names = "expected an identifier of 1–96 letters, digits, underscores or hyphens";
    for (why, says) in [
        (
            twice("resources", "near", "my worker"),
            "worker \"my worker\"",
        ),
        (twice("groups", "plan", "a.b"), "group \"a.b\""),
        (twice("actions", "solo", "a b"), "action \"a b\""),
        (near("env", json!(["A B"])), "env of worker near: \"A B\""),
    ] {
        assert_eq!(why, format!("{says}: {names}"));
    }
    let window = json!({"kind":"rolling","limit":1,"seconds":1});
    let window = why(check(&|pool| pool["windows"] = json!({"a week": window})));
    assert_eq!(window, format!("window \"a week\": {names}"));
    assert_eq!(
        near("group", json!("plam")),
        "worker near names group plam, which is not in the pool"
    );
    // The value of a variable is private, wherever somebody wrote it.
    assert_eq!(
        near("env", json!(["MY_KEY=PRIVATE"])),
        "env of worker near: only the name \"MY_KEY\" belongs there, without its value"
    );
    assert_eq!(
        near("host", json!("me@studio")),
        "host of worker near: use an SSH config alias"
    );
    let plan = |field: &'static str, value: serde_json::Value| {
        why(check(&|pool| pool["groups"]["plan"][field] = value.clone()))
    };
    assert_eq!(plan("slots", json!(0)), "group plan needs slots above 0");
    assert_eq!(
        plan("billing", json!("Subscription")),
        "group plan has billing \"Subscription\". It can be local, subscription, credit or api"
    );
    for (field, value) in [
        ("units", json!(0)),
        ("context_bytes", json!(0)),
        ("command", json!([])),
    ] {
        let why = near(field, value);
        assert_eq!(
            why,
            "worker near needs a command, and units and context_bytes above 0"
        );
    }
}

#[test]
fn a_mark_before_the_first_letter_of_a_file_is_no_part_of_it() {
    let path = Path::new("pool.json");
    let marked = [&b"\xef\xbb\xbf"[..], b"{\"a\": 1}"].concat();
    assert_eq!(parse::<Map<u8>>(path, &marked).unwrap()["a"], 1);
    // Only the first one is a mark, and a place in the file is where an editor shows it.
    let twice = [&b"\xef\xbb\xbf"[..], &marked].concat();
    assert!(parse::<Map<u8>>(path, &twice).is_err());
    let wrong = why(parse::<Map<u8>>(path, b"\xef\xbb\xbf{\"a\": x}"));
    assert!(wrong.ends_with("at line 1 column 7"), "{wrong}");
    let wrong = why(parse::<Map<u8>>(path, b"\xff\xfe{\0}\0"));
    assert_eq!(wrong, "parse pool.json: it is UTF-16. Save it as UTF-8");
}

#[test]
fn odd_missions_are_refused_or_name_files_that_are_there() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("src/a b")).unwrap();
    for name in ["src/a b/c.rs", "src/d.rs", "check"] {
        fs::write(dir.path().join(name), "text").unwrap();
    }
    let base = dir.path().canonicalize().unwrap();
    let mission = json!({
        "version":1,"family":"fix","goal":"Fix it.","root":"src",
        "files":["a b/c.rs","d.rs"],"writable":["d.rs"],
        "verify":["test","-f","d.rs"],"verify_files":["check"],
        "guards":[{"verify":["true"],"timeout_ms":1000}],
        "verify_hints":{"near":"Look closer."},"verify_failure_line":"no",
        "budget":2,"timeout_ms":1000,"attempts":2,"requires":["gpu"],"allow_resources":["near"]
    });
    crate::odd::each(vec![mission.to_string()], move |raw| {
        let _keep = &dir;
        let Ok(mission) = serde_json::from_slice::<Mission>(raw) else {
            return false;
        };
        let Ok(files) = mission.snapshot(&base) else {
            return false;
        };
        assert!(mission.writable.iter().all(|name| files.contains_key(name)));
        assert!(
            files
                .iter()
                .all(|(name, text)| source_path(name) && text == "text")
        );
        let _ = mission.verifier(&base);
        InputSizes::minimum(&mission, &files).unwrap();
        true
    });
}

#[test]
fn no_windows_devices_streams_or_ambiguous_names() {
    for name in [
        "aux",
        "CON.txt",
        "NuL .file",
        "COM1",
        "lpt¹.txt",
        "PRN",
        "COM3.",
        "CONOUT$",
        "file:alt",
        "a\\..\\b",
        "name ",
        "name.",
        "quote\"",
        "a\tb",
    ] {
        assert!(!windows_component(name), "{name}");
    }
    for name in [".gitignore", "COM10.rs", "side-by-side", "nulled", "z ü.rs"] {
        assert!(windows_component(name), "{name}");
    }
}

#[test]
fn only_spools_own_worker_is_known_to_open_the_files_itself() {
    let files = Map::from([("a.rs".to_owned(), "\"x\"\n".repeat(25_000))]);
    let mission: Mission = serde_json::from_value(json!({
        "version":1,"family":"repair","goal":"Fix it.","root":".","files":["a.rs"],
        "writable":["a.rs"],"verify":["true"],"budget":2,"timeout_ms":1000
    }))
    .unwrap();
    let sizes = InputSizes::minimum(&mission, &files).unwrap();
    assert_eq!(sizes.text, 25_000 * r#"\"x\"\n"#.len());
    let told = |command: serde_json::Value| {
        let worker: Resource = serde_json::from_value(json!({
            "group":"g","units":1,"context_bytes":32_768,"command":command
        }))
        .unwrap();
        sizes.told(&worker, sizes.writer)
    };
    let own = ["python3", "-I", "/s/worker.py", "claude", "--project", "/p"];
    assert_eq!(told(json!(own)), (sizes.writer - sizes.text, 32_768));
    for other in [
        json!(["python3", "-I", "/s/worker.py", "claude"]),
        json!(["/opt/their-worker", "--project", "/p"]),
        json!([
            "python3",
            "/s/worker.py",
            "acp",
            "--",
            "x",
            "--project",
            "/p"
        ]),
    ] {
        assert_eq!(told(other), (sizes.writer, 32_768));
    }
}
