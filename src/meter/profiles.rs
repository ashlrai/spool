//! What `spool init --track` writes into a new pool for each account.
use super::*;

/// How long one look at a tool's own screen has to do.
const SCREEN: u64 = 600;

/// Common account shapes. A fully available period budgets 100 normalized
/// dispatch units. Keep the original provider percentage alongside this estimate.
pub fn configure(pool: &mut Pool, script: &Path, names: &[String]) -> Result<()> {
    let mut seen = BTreeSet::new();
    for source in names {
        let provider = match source.as_str() {
            "codex-dual" => "codex",
            "claude-web" | "claude-cli" | "claude-cli-dual" => "claude",
            "devin-pro" | "devin-max" | "devin-max-cli" => "devin",
            "grok-cli" => "grok",
            other => other,
        };
        ensure!(
            seen.insert(provider),
            "choose a single tracking profile per provider"
        );
        let screen = matches!(source.as_str(), "grok-cli" | "devin-max-cli");
        ensure!(
            !screen || cfg!(unix),
            "{source} needs macOS or Linux, see docs/usage.md"
        );
        let mut command = vec![crate::transport::PYTHON.into(), "-I".into()];
        let mut env = vec!["HOME".into()];
        if provider == "glm" {
            command.push(
                script
                    .with_file_name("glm_usage.py")
                    .to_str()
                    .context("expected UTF-8 path")?
                    .into(),
            );
            env = vec!["ZAI_CODING_PLAN_KEY".into()];
        } else if screen {
            let reader = script.with_file_name("screen_usage.py");
            command.push(reader.to_str().context("expected UTF-8 path")?.into());
            command.push(provider.to_owned());
            let mut workers = pool.resources.values().filter(|r| r.group == provider);
            let folder = workers.find_map(|r| r.argument(|a| a == "--devin-workspace"));
            if let Some(folder) = folder.filter(|f| !f.starts_with("/REPLACE/")) {
                command.extend(["--folder".into(), folder.into()]);
            }
        } else {
            command.push(script.to_str().context("expected UTF-8 path")?.into());
            command.push(provider.to_owned());
        }
        if !screen {
            command.push("--fetch".into());
        }
        let mut windows = vec![];
        let mut map = |source: &str, id: &str| {
            windows.push(id.to_owned());
            pool.windows.insert(
                id.to_owned(),
                Window::Observed {
                    limit: 100,
                    max_age_seconds: if screen { 3 * SCREEN } else { 300 },
                    // Devin can charge for what goes beyond the week.
                    estimate: screen && provider == "grok",
                },
            );
            command.extend(["--map".into(), format!("{source}={id}")]);
        };
        match provider {
            "codex" => {
                map("primary", "codex-primary");
                if source == "codex-dual" {
                    map("secondary", "codex-secondary");
                }
                command.extend(["--limit-id".into(), "codex".into()]);
                command.push("--require-complete".into());
            }
            "agy" => {
                map("5h", "google-short");
                map("weekly", "google-week");
                command.extend(["--group".into(), "Gemini Models".into()]);
            }
            "muse" => {
                map("window", "muse-short");
                map("weekly", "muse-week");
            }
            "claude" => {
                if matches!(source.as_str(), "claude" | "claude-cli-dual") {
                    map("five_hour", "claude-short");
                }
                map("seven_day", "claude-week");
            }
            "glm" => {
                map("5h", "glm-short");
                map("weekly", "glm-week");
            }
            // Plan-specific IDs prevent a weekly-only Max observation
            // from partially refreshing a Pro account or vice versa.
            "devin" if source == "devin-pro" => {
                map("daily", "devin-pro-day");
                map("weekly", "devin-pro-week");
            }
            "devin" => map("weekly", "devin-max-week"),
            // Other passive meters use the dashboard bridge. Dedicated
            // product quotas must not constrain unrelated general workers.
            "grok" => map("weekly", "grok-week"),
            "openai" => map("credit", "openai-grant"),
            "anthropic" => map("credit", "anthropic-grant"),
            "duet" => {
                map("Claude Duet credit", "duet-week");
                map("24-hour limit", "duet-day");
            }
            "fable" => map("Claude Fable", "fable"),
            _ => anyhow::bail!("unknown tracking profile"),
        }
        if let Some(group) = pool.groups.get_mut(provider) {
            group.windows = windows.clone();
        }
        let claude_cli = matches!(source.as_str(), "claude-cli" | "claude-cli-dual");
        if claude_cli {
            let reader = script.with_file_name("claude-usage").join("read.mjs");
            command = vec![
                "node".into(),
                reader.to_str().context("expected UTF-8 path")?.into(),
            ];
            if source == "claude-cli-dual" {
                command.push("--dual".into());
            }
            // Collect all tracked Claude balances in one call. Fable is a
            // separate model allowance, never a gate on the entire group.
            if names.iter().any(|id| id == "fable") {
                command.push("--fable".into());
                windows.push("fable".into());
            }
        }
        if claude_cli || screen || matches!(provider, "codex" | "agy" | "glm" | "muse") {
            pool.collectors.insert(
                provider.into(),
                Collector {
                    command,
                    env,
                    windows,
                    every_seconds: screen.then_some(SCREEN),
                },
            );
        }
    }
    Ok(())
}
