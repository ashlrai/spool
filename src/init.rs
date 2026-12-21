//! Generate an offline starter kit. Only an explicit local model enables a resource.
use crate::spec::{Action, Group, Map, Mission, Pool, Resource};
use crate::store::save;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{fs, os::unix::fs::DirBuilderExt, path::Path};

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

fn starter_pool(worker: &str, model: Option<&str>) -> Pool {
    let mut groups = Map::new();
    for (billing, names) in [
        ("local", &["here", "mini", "studio"][..]),
        (
            "subscription",
            &["codex", "claude", "grok", "devin", "glm"][..],
        ),
        ("credit", &["openai", "anthropic"][..]),
    ] {
        for name in names {
            groups.insert(
                (*name).into(),
                Group {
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
                group: group.into(),
                command,
                env: env.iter().copied().map(String::from).collect(),
                units: 1,
                context_bytes: 32_768,
                host: host.map(String::from),
                capabilities: vec!["python".into()],
                probe: true,
                disabled: id != "ollama" || model.is_none(),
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

    let ollama = ["ollama", "--model", model.unwrap_or("OLLAMA_MODEL")];
    add("ollama", "here", None, &ollama, &[]);
    add(
        "local",
        "here",
        None,
        &["local", "--model", "LOCAL_MODEL", "--port", "8000"],
        &[],
    );
    for cli in ["codex", "claude", "grok"] {
        add(cli, cli, None, &[cli, "--allow-remote"], &["HOME"]);
    }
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
        groups,
        resources,
        actions,
        default: "ollama".into(),
        planner: vec![],
    }
}

pub fn init(dir: &Path, model: Option<String>) -> Result<Value> {
    if let Some(name) = &model {
        // Reuse the ID as one literal word in the disabled SSH examples.
        ensure!(
            name.as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._:/-+".contains(&b))
                && !name.to_ascii_lowercase().ends_with("-cloud")
                && !name.to_ascii_lowercase().ends_with(":cloud"),
            "provide a local Ollama model ID such as model:tag"
        );
    }
    fs::DirBuilder::new()
        .mode(0o700)
        .create(dir)
        .context("choose a new directory under an existing parent")?;
    let root = dir.canonicalize()?;
    let script = root.join("worker.py");
    let pool = starter_pool(
        script.to_str().context("expected a UTF-8 path")?,
        model.as_deref(),
    );
    pool.validate()?;
    fs::write(&script, WORKER)?;
    fs::write(root.join("slots.py"), SOURCE)?;
    fs::write(root.join("check.py"), CHECK)?;
    fs::write(root.join(".gitignore"), ".spool/\npool.json\n")?;
    let mission: Mission = serde_json::from_value(json!({
        "version": 1, "family": "capacity", "root": ".",
        "goal": "Fix free_slots in slots.py. Change total + busy to total - busy. Preserve all other text.",
        "files": ["slots.py"], "writable": ["slots.py"], "budget": 3,
        "timeout_ms": 120000, "verify": ["python3", "-I", "-S", root.join("check.py")],
        "verify_files": [root.join("check.py")]
    }))?;
    mission.snapshot(&root)?;
    mission.verifier(&root)?;
    save(&root.join("mission.json"), &mission)?;
    save(&root.join("pool.json"), &pool)?;
    Ok(json!({
        "directory": root, "pool": root.join("pool.json"), "mission": root.join("mission.json"),
        "enabled": pool.resources.iter().filter(|(_, r)| !r.disabled).map(|(id, _)| id).collect::<Vec<_>>(),
        "next": if model.is_some() { "spool plan mission.json --action ollama --live" } else { "spool pool" }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::read;
    use std::process::Command;

    #[test]
    fn disabled_templates_match_worker_parser() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("my pool");
        let result = init(&dir, None)?;
        assert_eq!(result["enabled"], json!([]));
        let pool: Pool = read(&dir.join("pool.json"))?;
        pool.validate()?;
        assert_eq!(pool.resources.len(), 13);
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
        assert!(init(&dir, Some("model".into())).is_err());
        assert!(read::<Pool>(&dir.join("pool.json"))?.resources["ollama"].disabled);
        Ok(())
    }

    #[test]
    fn local_opt_in_and_text_only_verification() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("home");
        for invalid in ["", "--flag", "a b", "x:cloud", "x-CLOUD", "x;echo"] {
            assert!(init(&dir, Some(invalid.into())).is_err());
            assert!(!dir.exists());
        }
        let result = init(&dir, Some("org/model:7b".into()))?;
        assert_eq!(result["enabled"], json!(["ollama"]));
        let pool: Pool = read(&dir.join("pool.json"))?;
        assert_eq!(
            pool.resources["ollama"].command.last().unwrap(),
            "org/model:7b"
        );
        let mission: Mission = read(&dir.join("mission.json"))?;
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
}
