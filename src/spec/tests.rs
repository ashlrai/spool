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

#[test]
fn a_job_too_large_for_every_route_hears_which_has_the_most_room() {
    let mission = |files: &[&str]| -> Mission {
        serde_json::from_value(
            json!({"version":1,"family":"repair","goal":"Fix it.","root":".",
            "files":files,"writable":[files[0]],"verify":["true"],"budget":2}),
        )
        .unwrap()
    };
    let pool = |most: usize| -> Pool {
        let worker =
            |room| json!({"group":"g","command":["unused"],"units":1,"context_bytes":room});
        serde_json::from_value(json!({
            "version":1,"default":"small",
            "resources":{"small":worker(65_536),"large":worker(most),"reader":worker(131_072)},
            "groups":{"g":{"slots":1,"limit":10,"billing":"local"}},
            "actions":{"small":{"writer":"small"},"large":{"writer":"large"},
                "team":{"readers":["large","reader"],"writer":"large"}}
        }))
        .unwrap()
    };
    let sizes = InputSizes {
        reader: 426_800,
        writer: 426_911,
    };
    let says = |files: &[&str], most: usize, routes: &[&str]| {
        let routes: Vec<_> = routes.iter().map(|id| (*id).to_owned()).collect();
        sizes.largest(&mission(files), &pool(most), routes.iter())
    };
    let all = ["large", "small", "team"];
    assert_eq!(
        says(&["a", "b"], 393_216, &all).unwrap(),
        "The largest allowed route is large. It takes 393216 of the 426911 bytes that the writer \
         needs. The job has 2 files, so smaller jobs may fit."
    );
    // The reader with the least room decides what a team takes.
    assert_eq!(
        says(&["a"], 393_216, &["small", "team"]).unwrap(),
        "The largest allowed route is team. It takes 131072 of the 426800 bytes that the reader \
         needs. The job has only one file."
    );
    // A job that fits one of them says nothing, and neither does one without a route.
    assert_eq!(says(&["a", "b"], 426_911, &all), None);
    assert_eq!(says(&["a", "b"], 393_216, &[]), None);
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
