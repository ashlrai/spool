use crate::{
    engine::Engine,
    requests::Factory,
    session::{identifier, names},
};
use anyhow::{Result, ensure};
use serde_json::Value;
use std::path::Path;

impl Factory {
    pub fn connects(&self, worker: &str) -> bool {
        self.connect.iter().any(|v| v == worker)
    }

    // Validate the renderer's intent before showing a native picker. The
    // engine remains authoritative for exact model syntax and pool limits.
    pub fn validate_connections(&self) -> Result<()> {
        identifier(&self.name)?;
        if !self.track.is_empty() {
            names(&self.track, 16)?;
        }
        if !self.connect.is_empty() {
            names(&self.connect, 10)?;
        }
        ensure!(
            !self.all_in || !self.track.is_empty(),
            "Choose usage profiles for all-in access"
        );
        ensure!(
            self.all_in || self.connect.is_empty(),
            "Connected accounts require all-in access"
        );
        let tracked = |id: &str| self.track.iter().any(|s| s == id);
        let claude = tracked("claude-cli") || tracked("claude-cli-dual");
        ensure!(
            self.track
                .iter()
                .filter(|s| s.starts_with("devin-"))
                .count()
                < 2,
            "Choose one Devin profile"
        );
        for worker in &self.connect {
            let monitored = match worker.as_str() {
                "codex" => tracked("codex") || tracked("codex-dual"),
                "claude" => claude || tracked("claude-web") || tracked("claude"),
                "opus" => claude,
                "fable" => claude && tracked("fable"),
                "devin" => self.track.iter().any(|s| s.starts_with("devin-")),
                "grok" => tracked("grok") || tracked("grok-cli"),
                "agy" | "glm" | "openai" | "anthropic" => tracked(worker),
                _ => false,
            };
            ensure!(monitored, "Each worker needs a compatible usage profile");
        }
        for (name, model) in [
            ("glm", &self.glm_model),
            ("openai", &self.openai_model),
            ("anthropic", &self.anthropic_model),
            ("devin", &self.devin_model),
        ] {
            let id = model.trim();
            if id.is_empty() {
                ensure!(
                    name == "devin" || !self.connects(name),
                    "Enter the model for {name}"
                );
                continue;
            }
            ensure!(
                self.connects(name)
                    && id.len() <= 128
                    && id.as_bytes()[0].is_ascii_alphanumeric()
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                    && !id.contains(".."),
                "Choose a connected worker and a model ID for {name}"
            );
        }
        let follows = self.connects("codex")
            || self.connects("agy")
            || (claude
                && ["claude", "opus", "fable"]
                    .iter()
                    .any(|id| self.connects(id)))
            || (self.connects("devin") && self.devin_model.trim().is_empty());
        ensure!(
            !self.follow_models || follows,
            "Connect a supported CLI before following models"
        );
        Ok(())
    }

    pub fn create(
        self,
        engine: &Engine,
        parent: &Path,
        devin_workspace: Option<&Path>,
    ) -> Result<Value> {
        self.validate_connections()?;
        ensure!(
            self.connects("devin") == devin_workspace.is_some(),
            "Choose a dedicated Devin workspace"
        );
        let root = parent.join(&self.name);
        ensure!(
            !root.try_exists()?,
            "Choose a new directory for your factory"
        );
        let dest = root
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("Expected a UTF-8 path"))?;
        let mut args = vec!["init", dest];
        let model = self.model.trim();
        let clean = |s: &str| {
            !s.is_empty()
                && !s.starts_with('-')
                && s.len() <= 256
                && !s.chars().any(char::is_control)
        };
        if !model.is_empty() {
            ensure!(clean(model), "Enter a model name");
            args.extend(["--model", model]);
        }
        let port;
        if let Some(n) = self.port {
            ensure!(
                n > 0 && !model.is_empty(),
                "Enter a local model and a valid port"
            );
            port = n.to_string();
            args.extend(["--port", &port]);
        }
        ensure!(self.peers.len() <= 16, "Too many peers");
        for peer in &self.peers {
            ensure!(
                clean(peer) && !model.is_empty(),
                "Each peer needs an alias and model"
            );
            args.extend(["--peer", peer]);
        }
        let track;
        let connect;
        if !self.track.is_empty() {
            track = names(&self.track, 16)?;
            args.extend(["--track", &track]);
            if self.all_in {
                args.push("--all-in");
            }
        }
        if !self.connect.is_empty() {
            connect = names(&self.connect, 10)?;
            args.extend(["--connect", &connect]);
            if let Some(path) = devin_workspace {
                args.extend([
                    "--devin-workspace",
                    path.to_str()
                        .ok_or_else(|| anyhow::anyhow!("Expected a UTF-8 Devin path"))?,
                ]);
            }
            for (flag, value) in [
                ("--glm-model", &self.glm_model),
                ("--openai-model", &self.openai_model),
                ("--anthropic-model", &self.anthropic_model),
                ("--devin-model", &self.devin_model),
            ] {
                if !value.trim().is_empty() {
                    args.extend([flag, value.trim()]);
                }
            }
        }
        if self.follow_models {
            args.push("--follow-models");
        }
        engine.json(None, &args, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{env, fs};

    fn request() -> Value {
        json!({
            "name":"kit","model":"","port":null,"peers":[],"allIn":false,
            "track":[],"connect":[],"glmModel":""
        })
    }

    fn parse(value: Value) -> Factory {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn compatibility_and_native_picker_boundary() {
        assert!(parse(request()).validate_connections().is_ok());
        for field in ["devinWorkspace", "workspace", "parent", "command", "env"] {
            let mut input = request();
            input[field] = json!("/renderer/path");
            assert!(serde_json::from_value::<Factory>(input).is_err());
        }
        let mut tracking = request();
        tracking["track"] = json!(["devin-max", "openai", "anthropic", "glm"]);
        assert!(parse(tracking).validate_connections().is_ok());
    }

    #[test]
    fn reject_ambiguous_or_incomplete_connections_before_picking_folders() {
        for invalid in [
            json!({"track":["devin-max","devin-pro"]}),
            json!({"track":["devin-max"],"connect":["devin"]}),
            json!({"allIn":true,"track":["devin-max"],"connect":["devin","devin"]}),
            json!({"allIn":true,"track":["codex"],"connect":["devin"]}),
            json!({"allIn":true,"track":["codex"],"connect":["codex"],"devinModel":"glm-5.3"}),
            json!({"allIn":true,"track":["devin-max"],"connect":["devin"],"devinModel":"../path"}),
            json!({"allIn":true,"track":["devin-max"],"connect":["devin"],"devinModel":"glm-5.3","followModels":true}),
            json!({"allIn":true,"track":["grok"],"connect":["grok"],"followModels":true}),
            json!({"allIn":true,"track":["openai"],"connect":["openai"]}),
            json!({"allIn":true,"track":["anthropic"],"connect":["anthropic"]}),
            json!({"allIn":true,"track":["glm"],"connect":["glm"]}),
            json!({"allIn":true,"track":["claude-web"],"connect":["opus"]}),
            json!({"allIn":true,"track":["claude-cli"],"connect":["fable"]}),
            json!({"allIn":true,"track":["claude-cli"],"connect":["unknown"]}),
            json!({"allIn":true,"track":["codex"],"connect":["codex"],"openaiModel":"gpt-example"}),
        ] {
            let mut input = request();
            input
                .as_object_mut()
                .unwrap()
                .extend(invalid.as_object().unwrap().clone());
            assert!(parse(input).validate_connections().is_err(), "{invalid}");
        }
    }

    #[test]
    #[ignore = "Set SPOOL_TEST_ENGINE to a freshly built local Spool CLI"]
    fn native_starter_with_real_engine() -> Result<()> {
        let engine = Engine(
            env::var_os("SPOOL_TEST_ENGINE")
                .expect("set SPOOL_TEST_ENGINE")
                .into(),
        );
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let trusted = root.join("empty workspace");
        fs::create_dir(&trusted)?;
        let mut form = request();
        form["allIn"] = json!(true);
        form["track"] = json!([
            "codex-dual",
            "agy",
            "claude-cli-dual",
            "fable",
            "glm",
            "grok-cli",
            "devin-max-cli",
            "openai",
            "anthropic"
        ]);
        form["connect"] = json!([
            "codex",
            "agy",
            "claude",
            "opus",
            "fable",
            "glm",
            "grok",
            "devin",
            "openai",
            "anthropic"
        ]);
        form["followModels"] = json!(true);
        form["glmModel"] = json!("glm-5.3");
        form["openaiModel"] = json!("gpt-example");
        form["anthropicModel"] = json!("claude-example");
        assert!(parse(form.clone()).create(&engine, root, None).is_err());
        fs::write(trusted.join("marker"), "occupied")?;
        assert!(
            parse(form.clone())
                .create(&engine, root, Some(&trusted))
                .is_err()
        );
        assert!(!root.join("kit").exists());
        fs::remove_file(trusted.join("marker"))?;
        let data = parse(form.clone()).create(&engine, root, Some(&trusted))?;
        assert_eq!(data["contacted"], false);
        assert_eq!(data["enabled"].as_array().unwrap().len(), 10);
        let pool: Value = serde_json::from_slice(&fs::read(root.join("kit/pool.json"))?)?;
        let workers = &pool["resources"];
        for (id, channel) in [
            ("devin", "swe-high"),
            ("codex", "default"),
            ("agy", "neon-low"),
            ("opus", "opus"),
            ("fable", "fable"),
            ("claude", "sonnet"),
        ] {
            assert_eq!(workers[id]["follow"]["channel"], channel);
        }
        assert_eq!(workers["devin"]["group"], "devin-included");
        assert!(
            workers["devin"]["command"]
                .as_array()
                .unwrap()
                .contains(&json!(trusted))
        );
        for (id, name, flag) in [
            ("openai", "gpt-example", "--require-account"),
            ("anthropic", "claude-example", "--require-account"),
            ("glm", "glm-5.3", "--quota-events"),
        ] {
            let argv = workers[id]["command"].as_array().unwrap();
            assert!(argv.contains(&json!(name)) && argv.contains(&json!(flag)));
        }
        form["name"] = json!("metered");
        form["devinModel"] = json!("glm-5.3");
        parse(form).create(&engine, root, Some(&trusted))?;
        let pool: Value = serde_json::from_slice(&fs::read(root.join("metered/pool.json"))?)?;
        let worker = &pool["resources"]["devin"];
        assert_eq!(worker["group"], "devin");
        assert!(worker["follow"].is_null());
        assert!(
            worker["command"]
                .as_array()
                .unwrap()
                .contains(&json!("glm-5.3"))
        );
        assert!(fs::read_dir(trusted)?.next().is_none());
        Ok(())
    }
}
