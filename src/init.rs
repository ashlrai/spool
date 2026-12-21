//! Generate an offline starter kit. Enable only explicitly selected workers.
use crate::spec::{Action, Group, Map, Mission, Pool, Resource, digest};
use crate::store::save;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, os::unix::fs::DirBuilderExt, path::Path};

pub const CONNECTABLE: [&str; 4] = ["codex", "claude", "grok", "agy"];
const WORKER: &str = include_str!("../adapters/worker.py");
const SOURCE: &str = "def free_slots(total, busy):\n    return max(0, total + busy)\n";
// Compare bytes instead of importing a model's proposed Python program.
const CHECK: &str = r#"from pathlib import Path

expected = b"def free_slots(total, busy):\n    return max(0, total - busy)"
try:
    actual = Path("slots.py").read_bytes()
except OSError:
    raise SystemExit(2)
raise SystemExit(0 if actual in (expected, expected + b"\n") else 1)
"#;

struct Peer<'a> {
    host: &'a str,
    model: &'a str,
    port: Option<u16>,
}

fn validate_model(name: &str, port: Option<u16>) -> Result<()> {
    // The server receives an identifier, never a path to open here. OpenSSH
    // joins argv, so even absolute MLX IDs must fit one literal shell word.
    ensure!(
        name.bytes().next().is_some_and(
            |b| b.is_ascii_alphanumeric() || (port.is_some() && b == b'/' && name.len() > 1)
        ) && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:/-+".contains(&b)),
        "expected a model ID such as org/model:tag or an absolute path with --port"
    );
    if let Some(port) = port {
        ensure!(port > 0, "model server port must be 1 through 65535");
    } else {
        let lower = name.to_ascii_lowercase();
        ensure!(
            !lower.ends_with("-cloud") && !lower.ends_with(":cloud"),
            "choose a local Ollama model"
        );
    }
    Ok(())
}

fn parse_peers(specs: &[String]) -> Result<Vec<Peer<'_>>> {
    ensure!(specs.len() <= 16, "at most 16 readers per team");
    let mut hosts = BTreeSet::new();
    let mut peers = Vec::new();
    for spec in specs {
        let (alias, model) = spec
            .split_once('=')
            .context("use --peer ALIAS=MODEL or ALIAS@PORT=MODEL")?;
        let (host, port) = if let Some((host, raw)) = alias.split_once('@') {
            ensure!(raw.bytes().all(|b| b.is_ascii_digit()), "invalid peer port");
            (host, Some(raw.parse::<u16>().context("invalid peer port")?))
        } else {
            (alias, None)
        };
        ensure!(
            host.bytes()
                .next()
                .is_some_and(|b| b.is_ascii_alphanumeric())
                && host
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
            "expected an SSH alias starting with a letter or digit"
        );
        ensure!(
            hosts.insert(host.to_ascii_lowercase()),
            "duplicate SSH alias"
        );
        validate_model(model, port)?;
        peers.push(Peer { host, model, port });
    }
    Ok(peers)
}

fn starter_pool(worker: &str, model: Option<&str>, port: Option<u16>, peers: &[Peer<'_>]) -> Pool {
    let mut groups = Map::new();
    for (billing, names) in [
        ("local", &["here", "mini", "studio"][..]),
        (
            "subscription",
            &["codex", "claude", "grok", "agy", "devin", "glm"][..],
        ),
        ("credit", &["openai", "anthropic"][..]),
    ] {
        for name in names {
            groups.insert(
                (*name).into(),
                Group {
                    windows: vec![],
                    slots: 1,
                    limit: if billing == "local" { 100 } else { 5 },
                    billing: billing.into(),
                    expires_at: None,
                },
            );
        }
    }

    let mut resources = Map::new();
    let mut actions = Map::new();
    let mut add = |id: &str, group: &str, host: Option<&str>, args: &[&str], env: &[&str]| {
        let path = if host.is_some() {
            "spool-home/worker.py"
        } else {
            worker
        };
        let command = ["python3", "-I", path]
            .into_iter()
            .chain(args.iter().copied())
            .map(String::from)
            .collect();
        resources.insert(
            id.into(),
            Resource {
                windows: vec![],
                group: group.into(),
                command,
                env: env.iter().copied().map(String::from).collect(),
                units: 1,
                context_bytes: 32_768,
                host: host.map(String::from),
                capabilities: vec!["python".into()],
                probe: true,
                disabled: true,
            },
        );
        actions.insert(
            id.into(),
            Action {
                max_attempts: None,
                readers: vec![],
                writer: id.into(),
            },
        );
    };

    let writer = if port.is_some() { "local" } else { "ollama" };
    let ollama = [
        "ollama",
        "--model",
        model.filter(|_| port.is_none()).unwrap_or("OLLAMA_MODEL"),
    ];
    add("ollama", "here", None, &ollama, &[]);
    add(
        "local",
        "here",
        None,
        &[
            "local",
            "--model",
            model.filter(|_| port.is_some()).unwrap_or("LOCAL_MODEL"),
            "--port",
            &port.unwrap_or(8000).to_string(),
        ],
        &[],
    );
    for cli in ["codex", "claude", "grok"] {
        add(cli, cli, None, &[cli, "--allow-remote"], &["HOME"]);
    }
    // Keep the worker in the Gemini Models bucket tracked by the agy collector.
    add(
        "agy",
        "agy",
        None,
        &["agy", "--allow-remote", "--model", "gemini-4-neon-low"],
        &["HOME"],
    );
    add(
        "devin",
        "devin",
        None,
        &[
            "devin",
            "--allow-remote",
            "--devin-workspace",
            "/REPLACE/trusted-empty-devin-directory",
        ],
        &["HOME"],
    );
    add(
        "glm",
        "glm",
        None,
        &["glm", "--allow-remote", "--model", "GLM_MODEL"],
        &["HOME", "ZAI_CODING_PLAN_KEY"],
    );
    add(
        "openai",
        "openai",
        None,
        &["openai", "--allow-remote", "--model", "OPENAI_MODEL"],
        &[
            "OPENAI_API_KEY",
            "OPENAI_ORGANIZATION_ID",
            "OPENAI_PROJECT_ID",
        ],
    );
    add(
        "anthropic",
        "anthropic",
        None,
        &["anthropic", "--allow-remote", "--model", "ANTHROPIC_MODEL"],
        &["ANTHROPIC_API_KEY", "ANTHROPIC_WORKSPACE_ID"],
    );

    // Different hosts may consume the same subscription. Reserve against one group.
    add("mini-ollama", "mini", Some("spool-mini"), &ollama, &[]);
    add(
        "studio-ollama",
        "studio",
        Some("spool-studio"),
        &ollama,
        &[],
    );
    add(
        "mini-codex",
        "codex",
        Some("spool-mini"),
        &["codex", "--allow-remote"],
        &[],
    );
    add(
        "studio-claude",
        "claude",
        Some("spool-studio"),
        &["claude", "--allow-remote"],
        &[],
    );
    let mut readers = Vec::new();
    for (index, peer) in peers.iter().enumerate() {
        let id = format!("peer-{}", index + 1);
        let port_arg = peer.port.map(|p| p.to_string());
        let provider = if peer.port.is_some() {
            "local"
        } else {
            "ollama"
        };
        let mut args = vec![provider, "--model", peer.model];
        if let Some(value) = port_arg.as_deref() {
            args.extend(["--port", value]);
        }
        add(&id, &id, Some(peer.host), &args, &[]);
        groups.insert(id.clone(), groups["here"].clone());
        readers.push(id);
    }
    if model.is_some() {
        resources.get_mut(writer).unwrap().disabled = false;
    }
    if !readers.is_empty() {
        for id in &readers {
            resources.get_mut(id).unwrap().disabled = false;
        }
        actions.insert(
            "team".into(),
            Action {
                max_attempts: None,
                readers,
                writer: writer.into(),
            },
        );
    }

    for (name, a, b) in [
        ("three-macs", "mini-ollama", "studio-ollama"),
        ("peer-review", "mini-codex", "studio-claude"),
    ] {
        actions.insert(
            name.into(),
            Action {
                max_attempts: None,
                readers: vec![a.into(), b.into()],
                writer: "ollama".into(),
            },
        );
    }
    Pool {
        version: 1,
        windows: Map::new(),
        collectors: Map::new(),
        groups,
        resources,
        actions,
        default: writer.into(),
        planner: vec![],
    }
}

pub fn init(
    dir: &Path,
    model: Option<String>,
    port: Option<u16>,
    peers: Vec<String>,
    track: &[String],
    all_in: bool,
    connect: &[String],
) -> Result<Value> {
    ensure!(
        model.is_some() || (port.is_none() && peers.is_empty()),
        "--port and --peer require --model"
    );
    if let Some(name) = &model {
        validate_model(name, port)?;
    }
    let peers = parse_peers(&peers)?;
    // Resolve only the existing parent so parameter errors leave no partial kit.
    let parent = dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let root = parent
        .canonicalize()?
        .join(dir.file_name().context("choose a new directory")?);
    let script = root.join("worker.py");
    let mut pool = starter_pool(
        script.to_str().context("expected a UTF-8 path")?,
        model.as_deref(),
        port,
        &peers,
    );
    crate::meter::configure(&mut pool, &root.join("usage.py"), track)?;
    if all_in {
        // A group limit is cumulative across resets. Keep the small default
        // for untracked accounts. For monitored accounts let each fresh
        // window, including the final 0.01%, control placement.
        for key in ["claude", "glm"] {
            pool.resources
                .get_mut(key)
                .unwrap()
                .command
                .push("--quota-events".into());
        }
        for group in pool.groups.values_mut().filter(|g| !g.windows.is_empty()) {
            group.limit = u64::from(u32::MAX);
        }
        for window in pool.windows.values_mut() {
            if let crate::quota::Window::Observed { limit, .. } = window {
                *limit = 10_000;
            }
        }
    }
    for id in connect {
        ensure!(
            all_in && CONNECTABLE.contains(&id.as_str()) && !pool.groups[id].windows.is_empty(),
            "--connect requires a tracked CLI account"
        );
        let r = pool.resources.get_mut(id).context("missing CLI template")?;
        ensure!(r.disabled, "duplicate connected account");
        r.disabled = false;
    }
    pool.validate()?;
    let team = pool.actions.get("team");
    let budget = team.map_or(3, |action| action.units(&pool));
    let mission: Mission = serde_json::from_value(json!({
        "version": 1, "family": "capacity", "root": ".",
        "goal": "Fix free_slots in slots.py. Change total + busy to total - busy. Preserve all other text.",
        "files": ["slots.py"], "writable": ["slots.py"], "budget": budget,
        "timeout_ms": 120000, "verify": ["python3", "-I", "-S", root.join("check.py")],
        "verify_files": [root.join("check.py")]
    }))?;
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .context("choose a new directory under an existing parent")?;
    fs::write(&script, WORKER)?;
    fs::write(root.join("usage.py"), include_str!("../adapters/usage.py"))?;
    fs::write(
        root.join("visible.py"),
        include_str!("../adapters/visible.py"),
    )?;
    fs::write(
        root.join("dashboard.py"),
        include_str!("../adapters/dashboard.py"),
    )?;
    for (name, content) in [
        ("glm_usage.py", include_str!("../adapters/glm_usage.py")),
        ("desktop.py", include_str!("../adapters/desktop.py")),
        ("watch.py", include_str!("../adapters/watch.py")),
        ("desktop.swift", include_str!("../adapters/desktop.swift")),
    ] {
        fs::write(root.join(name), content)?;
    }
    fs::write(root.join("slots.py"), SOURCE)?;
    fs::write(root.join("check.py"), CHECK)?;
    fs::write(
        root.join(".gitignore"),
        ".spool/\npool.json\nbrowser.json\n",
    )?;
    mission.snapshot(&root)?;
    mission.verifier(&root)?;
    save(&root.join("mission.json"), &mission)?;
    save(&root.join("pool.json"), &pool)?;
    let peer_info: Vec<_> = team
        .iter()
        .flat_map(|a| &a.readers)
        .zip(&peers)
        .map(|(id, peer)| {
            json!({
                "id":id, "host":peer.host, "model":peer.model, "port":peer.port,
                "provider": if peer.port.is_some() { "local" } else { "ollama" }
            })
        })
        .collect();
    Ok(json!({
        "track":track,"all_in":all_in,"directory": root, "pool": root.join("pool.json"), "mission": root.join("mission.json"),
        "enabled": pool.resources.iter().filter(|(_, r)| !r.disabled).map(|(id, _)| id).collect::<Vec<_>>(),
        "peers":peer_info, "worker": script, "worker_sha256":digest(WORKER.as_bytes()), "contacted":false,
        "next": if !connect.is_empty() { "spool usage --table --refresh".to_string() } else if model.is_some() { format!("spool plan mission.json --action {} --live", pool.default) } else { "spool pool".into() },
        "team_plan": team.map(|_| "spool plan mission.json --action team --live --allow ssh")
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::read;
    use std::process::Command;

    fn init(
        dir: &Path,
        model: Option<String>,
        port: Option<u16>,
        peers: Vec<String>,
    ) -> Result<Value> {
        super::init(dir, model, port, peers, &[], false, &[])
    }

    #[test]
    fn usage_setup_is_offline_and_separate_from_enabling_workers() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("pool");
        let opts = |names: &[&str]| names.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(
            super::init(
                &dir,
                None,
                None,
                vec![],
                &opts(&["codex", "codex-dual"]),
                false,
                &[]
            )
            .is_err()
        );
        assert!(!dir.exists());
        let result = super::init(
            &dir,
            None,
            None,
            vec![],
            &opts(&["codex-dual", "agy", "claude"]),
            false,
            &[],
        )?;
        assert_eq!(result["contacted"], false);
        assert_eq!(result["enabled"], json!([]));
        let pool: Pool = read(&dir.join("pool.json"))?;
        pool.validate()?;
        assert_eq!(pool.collectors.len(), 2);
        assert_eq!(pool.windows.len(), 6);
        assert!(pool.resources["agy"].disabled);
        assert_eq!(pool.groups["agy"].windows, ["google-short", "google-week"]);
        assert_eq!(pool.groups["agy"].limit, 5);
        assert_eq!(
            pool.groups["codex"].windows,
            ["codex-primary", "codex-secondary"]
        );
        assert_eq!(
            pool.groups["claude"].windows,
            ["claude-short", "claude-week"]
        );
        assert!(dir.join("usage.py").is_file());
        assert!(!dir.join(".spool").exists());
        Ok(())
    }

    #[test]
    fn agy_connection_requires_tracking_and_both_fresh_windows() -> Result<()> {
        use crate::store::Ledger;
        use clap::Parser;

        let temp = tempfile::tempdir()?;
        let dir = temp.path().join("kit");
        let connect = |tracked: &str, workers: &str| {
            crate::app(crate::Cli::try_parse_from([
                "spool",
                "init",
                dir.to_str().unwrap(),
                "--all-in",
                "--track",
                tracked,
                "--connect",
                workers,
            ])?)
        };
        assert!(connect("codex", "agy").is_err());
        assert!(connect("agy", "agy,agy").is_err());
        assert!(!dir.exists());
        let kit = connect("agy,codex", "agy")?;
        assert_eq!(kit["contacted"], false);
        assert_eq!(kit["enabled"], json!(["agy"]));
        let pool: Pool = read(&dir.join("pool.json"))?;
        pool.validate()?;
        let r = &pool.resources["agy"];
        assert_eq!(r.group, "agy");
        assert_eq!(r.env, ["HOME"]);
        assert_eq!(
            &r.command[3..],
            ["agy", "--allow-remote", "--model", "gemini-4-neon-low"]
        );
        assert!(r.probe && !r.disabled && r.host.is_none());
        assert_eq!(pool.actions["agy"].writer, "agy");
        let group = &pool.groups["agy"];
        assert_eq!(group.billing, "subscription");
        assert_eq!(group.limit, u64::from(u32::MAX));
        assert_eq!(group.windows, ["google-short", "google-week"]);
        assert_eq!(
            json!(pool.collectors["agy"])["windows"],
            json!(group.windows)
        );
        assert_eq!(pool.groups["claude"].limit, 5);
        assert_eq!(pool.default, "ollama");

        let keys = ["agy".to_owned()];
        let mut ledger = Ledger::default();
        for id in &group.windows {
            assert_eq!(pool.windows[id].limit(), 10_000);
            let mut partial = Ledger::default();
            partial.usage.observe(&pool, id, 1, 200, 100, 100)?;
            assert!(partial.stage_at(&pool, &keys, 100).is_err());
            ledger.usage.observe(&pool, id, 1, 200, 100, 100)?;
        }
        assert!(ledger.clone().stage_at(&pool, &keys, 200).is_err());
        ledger.stage_at(&pool, &keys, 100)?;
        let balances = ledger.balances(&pool, 100);
        for id in &group.windows {
            assert_eq!(balances[id]["remaining"], 0);
        }
        assert!(ledger.stage_at(&pool, &keys, 100).is_err());
        assert!(!dir.join(".spool").exists());
        Ok(())
    }

    #[test]
    fn passive_profiles_and_glm_are_scoped_to_independent_balances() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("tracked");
        let opts = |names: &[&str]| names.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(
            super::init(
                &dir,
                None,
                None,
                vec![],
                &opts(&["claude", "claude-web"]),
                false,
                &[]
            )
            .is_err()
        );
        let names = opts(&[
            "claude-web",
            "duet",
            "fable",
            "grok",
            "glm",
            "openai",
            "anthropic",
        ]);
        let result = super::init(&dir, None, None, vec![], &names, false, &[])?;
        assert_eq!(result["contacted"], false);
        let pool: Pool = read(&dir.join("pool.json"))?;
        pool.validate()?;
        assert_eq!(pool.collectors.len(), 1);
        assert_eq!(pool.windows.len(), 9);
        assert_eq!(pool.groups["claude"].windows, ["claude-week"]);
        assert_eq!(pool.groups["openai"].windows, ["openai-grant"]);
        assert_eq!(pool.groups["anthropic"].windows, ["anthropic-grant"]);
        assert_eq!(pool.groups["grok"].windows, ["grok-week"]);
        assert_eq!(pool.groups["glm"].windows, ["glm-short", "glm-week"]);
        assert_eq!(
            json!(pool.collectors["glm"])["env"],
            json!(["ZAI_CODING_PLAN_KEY"])
        );
        for file in ["desktop.py", "desktop.swift", "glm_usage.py", "watch.py"] {
            assert!(dir.join(file).is_file());
        }
        assert!(pool.resources.values().all(|r| r.disabled));
        Ok(())
    }

    #[test]
    fn disabled_templates_match_worker_parser() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("my pool");
        let result = init(&dir, None, None, vec![])?;
        assert_eq!(result["enabled"], json!([]));
        let pool: Pool = read(&dir.join("pool.json"))?;
        pool.validate()?;
        assert_eq!(pool.resources.len(), 14);
        for (id, resource) in &pool.resources {
            assert!(resource.disabled);
            assert!(resource.probe);
            assert_eq!(pool.actions[id].writer, *id);
            if resource.host.is_some() {
                assert!(resource.env.is_empty());
                assert_eq!(resource.command[2], "spool-home/worker.py");
            }
            // Parse each generated argv with the embedded adapter. Never invoke a provider.
            let status = Command::new("python3")
                .args([
                    "-I",
                    "-S",
                    "-c",
                    "import runpy,sys; sys.argv.pop(0); runpy.run_path(sys.argv[0])['options']()",
                ])
                .arg(dir.join("worker.py"))
                .args(&resource.command[3..])
                .status()?;
            assert!(status.success(), "bad arguments for {id}");
        }
        for (peer, local) in [("mini-codex", "codex"), ("studio-claude", "claude")] {
            assert_eq!(pool.resources[peer].group, pool.resources[local].group);
        }
        assert!(init(&dir, Some("model".into()), None, vec![]).is_err());
        assert!(read::<Pool>(&dir.join("pool.json"))?.resources["ollama"].disabled);
        Ok(())
    }

    #[test]
    fn local_opt_in_and_text_only_verification() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("home");
        for invalid in ["", "--flag", "a b", "x:cloud", "x-CLOUD", "x;echo"] {
            assert!(init(&dir, Some(invalid.into()), None, vec![]).is_err());
            assert!(!dir.exists());
        }
        let result = init(&dir, Some("org/model:7b".into()), None, vec![])?;
        assert_eq!(result["enabled"], json!(["ollama"]));
        assert_eq!(
            result["next"],
            "spool plan mission.json --action ollama --live"
        );
        assert_eq!(result["peers"], json!([]));
        assert!(result["team_plan"].is_null());
        let pool: Pool = read(&dir.join("pool.json"))?;
        assert_eq!(
            pool.resources["ollama"].command.last().unwrap(),
            "org/model:7b"
        );
        let mission: Mission = read(&dir.join("mission.json"))?;
        assert_eq!(pool.default, "ollama");
        assert_eq!(
            pool.actions["three-macs"].readers,
            ["mini-ollama", "studio-ollama"]
        );
        assert!(!pool.actions.contains_key("team"));
        assert_eq!(mission.budget, 3);
        assert_eq!(mission.snapshot(&dir)?.len(), 1);
        assert_eq!(mission.verifier(&dir)?.len(), 1);
        let check = || {
            Command::new(&mission.verify[0])
                .args(&mission.verify[1..])
                .current_dir(&dir)
                .status()
                .map(|status| status.code())
        };
        assert_eq!(check()?, Some(1));
        fs::write(dir.join("slots.py"), SOURCE.replace('+', "-"))?;
        assert_eq!(check()?, Some(0));
        fs::write(dir.join("slots.py"), "raise SystemExit(0)\n")?;
        assert_eq!(check()?, Some(1));
        Ok(())
    }

    #[test]
    fn mixed_fleet_preserves_order_and_enables_only_selected_workers() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("my fleet");
        let model = "/opt/models/MLX/v1.2:4bit";
        let summary = init(
            &dir,
            Some(model.into()),
            Some(18437),
            vec![
                "z-mini=org/model:8b".into(),
                "a.studio@65535=/models/reader".into(),
            ],
        )?;
        assert_eq!(summary["contacted"], false);
        assert_eq!(
            summary["worker_sha256"],
            digest(&fs::read(dir.join("worker.py"))?)
        );
        assert_eq!(summary["enabled"], json!(["local", "peer-1", "peer-2"]));
        assert_eq!(
            summary["peers"],
            json!([
                {"id":"peer-1","host":"z-mini","provider":"ollama","model":"org/model:8b","port":null},
                {"id":"peer-2","host":"a.studio","provider":"local","model":"/models/reader","port":65535}
            ])
        );
        assert_eq!(
            summary["team_plan"],
            "spool plan mission.json --action team --live --allow ssh"
        );
        let pool: Pool = read(&dir.join("pool.json"))?;
        assert_eq!(pool.default, "local");
        assert_eq!(pool.actions["team"].writer, "local");
        assert_eq!(pool.actions["team"].readers, ["peer-1", "peer-2"]);
        let writer = &pool.resources["local"];
        assert!(writer.host.is_none());
        assert_eq!(
            writer.command[3..],
            ["local", "--model", model, "--port", "18437"]
        );
        assert_eq!(
            pool.resources["peer-1"].command,
            [
                "python3",
                "-I",
                "spool-home/worker.py",
                "ollama",
                "--model",
                "org/model:8b"
            ]
        );
        assert_eq!(
            pool.resources["peer-2"].command,
            [
                "python3",
                "-I",
                "spool-home/worker.py",
                "local",
                "--model",
                "/models/reader",
                "--port",
                "65535"
            ]
        );
        for (id, host) in [("peer-1", "z-mini"), ("peer-2", "a.studio")] {
            let r = &pool.resources[id];
            assert_eq!(r.host.as_deref(), Some(host));
            assert_eq!(r.group, id);
            assert_eq!(pool.groups[id].billing, "local");
            assert_eq!(pool.actions[id].writer, id);
            assert!(r.probe && r.env.is_empty());
        }
        assert!(!dir.join(".spool").exists());
        Ok(())
    }

    #[test]
    fn budget_matches_every_supported_team_size() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        for count in [1, 2, 16] {
            let dir = tmp.path().join(count.to_string());
            let specs = (1..=count).map(|n| format!("host-{n}=model")).collect();
            init(&dir, Some("primary".into()), None, specs)?;
            let pool: Pool = read(&dir.join("pool.json"))?;
            let mission: Mission = read(&dir.join("mission.json"))?;
            let action = &pool.actions["team"];
            assert_eq!(action.writer, "ollama");
            assert_eq!(action.readers.len(), count);
            assert_eq!(action.readers[count - 1], format!("peer-{count}"));
            assert_eq!(mission.budget as usize, count + 1);
            assert_eq!(action.funded_attempts(&pool, &mission), 1);
        }
        Ok(())
    }

    #[test]
    fn invalid_fleet_arguments_create_no_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("invalid");
        let reject = |model: Option<&str>, port, peers| {
            assert!(init(&dir, model.map(str::to_owned), port, peers).is_err());
            assert!(!dir.exists());
        };
        reject(None, Some(8000), vec![]);
        reject(None, None, vec!["mini=model".into()]);
        reject(Some("local"), Some(0), vec![]);
        reject(Some("/path"), None, vec![]);
        reject(
            Some("local"),
            None,
            vec!["mini=m".into(), "MiNi@80=n".into()],
        );
        reject(
            Some("local"),
            None,
            (1..=17).map(|n| format!("h{n}=m")).collect(),
        );
        for bad in [
            "",
            "mini",
            "=model",
            "mini=",
            "user@mini=model",
            "-option=m",
            "m i=m",
            "mini@=m",
            "mini@0=m",
            "mini@+1=m",
            "mini@65536=m",
            "mini@1@2=m",
            "mini@2=--arg",
            "mini=extra=value",
            "mini=model:Cloud",
            "mini=model-CLOUD",
            "mini@1=/path;cmd",
            "mini@1=$(test)",
            "mini@1=foo bar",
            "mini*=m",
        ] {
            reject(Some("model"), None, vec![bad.into()]);
        }
    }
}
