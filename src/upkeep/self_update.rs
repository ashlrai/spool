//! Narrow bridge to the embedded, standard-library release installer.
use super::keep;
use crate::{
    spec::digest,
    transport::{self, PYTHON},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{env, fs, path::Path};

pub(super) const INSTALL: &str = concat!(
    include_str!("../../release/source_build.py"),
    "\n",
    include_str!("../../release/install.py")
);
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(clap::Args)]
pub struct Options {
    /// Turn it on or off, update now, or handle one program step by step.
    #[arg(value_parser=["on","off","update","status","check","stage","build","install","recover","rollback","adopt","replace-local"])]
    action: String,
    /// Defaults to cli except for replace-local, which requires an explicit kind.
    #[arg(long,required_if_eq("action","replace-local"),value_parser=["cli","desktop"])]
    kind: Option<String>,
    /// For replace-local only. Pin installed_sha256 from the adopted build's status.
    #[arg(long,required_if_eq("action","replace-local"),conflicts_with_all=["tag","source"],value_parser=installed_digest)]
    expect_installed: Option<String>,
    /// Exact stable release (vMAJOR.MINOR.PATCH). Required to build or install.
    #[arg(long)]
    tag: Option<String>,
    /// Activate a developer desktop built locally from attested release source.
    #[arg(long)]
    source: bool,
    /// For the app. With update, leave what a person has to be there for.
    #[arg(long, hide = true)]
    unasked: bool,
}

fn installed_digest(value: &str) -> std::result::Result<String, &'static str> {
    if value.len() == 64
        && value
            .bytes()
            .all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
    {
        Ok(value.into())
    } else {
        Err("expected installed_sha256 from upkeep self status")
    }
}

impl Options {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.expect_installed.is_some() == (self.action == "replace-local"),
            "--expect-installed is only valid with replace-local"
        );
        ensure!(
            !self.unasked || self.updates(),
            "--unasked is only valid with update"
        );
        Ok(())
    }

    pub fn updates(&self) -> bool {
        self.action == "update"
    }

    /// What install.py calls it.
    pub fn when(&self) -> &'static str {
        if self.unasked { "check" } else { "now" }
    }

    /// Then the installer looks itself whether agents work, in every factory.
    pub fn returns(&self) -> bool {
        self.action == "rollback"
    }

    pub fn activates(&self) -> bool {
        matches!(
            self.action.as_str(),
            "install" | "rollback" | "recover" | "adopt" | "replace-local"
        )
    }
}

/// Homebrew replaces what it brought. Nobody else may do that.
fn homebrew() -> bool {
    let program = env::current_exe().and_then(|exe| exe.canonicalize());
    program.is_ok_and(|program| program.iter().any(|part| part == "Cellar"))
}

pub fn run(opts: Options, state: Option<&Path>) -> Result<Value> {
    opts.validate()?;
    ensure!(
        !opts.activates() || !homebrew(),
        "Homebrew manages this spool. Run: brew upgrade spool"
    );
    match opts.action.as_str() {
        "on" => keep::turn(true),
        "off" => keep::turn(false),
        action => {
            let mut done = call(
                action,
                opts.kind.as_deref().unwrap_or("cli"),
                opts.tag.as_deref(),
                opts.source,
                opts.expect_installed.as_deref(),
                state,
            )?;
            // Scripts go by the one word, and a person by these.
            if let Some(reason) = done["reason"].as_str() {
                done["why"] = json!(keep::why(reason));
            }
            Ok(done)
        }
    }
}

fn call(
    action: &str,
    kind: &str,
    tag: Option<&str>,
    source: bool,
    expect_installed: Option<&str>,
    state: Option<&Path>,
) -> Result<Value> {
    let mut argv = vec![action.to_owned(), "--kind".into(), kind.into()];
    if let Some(t) = tag {
        argv.extend(["--tag".into(), t.to_owned()]);
    }
    if source {
        argv.push("--source".into());
    }
    if let Some(pin) = expect_installed {
        argv.extend(["--expect-installed".into(), pin.to_owned()]);
    }
    if let Some(state) = state {
        let state = state.to_str().context("non-UTF8 folder")?;
        argv.extend(["--state".into(), state.to_owned()]);
    }
    if matches!(action, "status" | "rollback" | "recover") {
        // These are about the one a person uses, wherever it is. The installer knows
        // each place on Windows by its plain path.
        let program = transport::for_git(&keep::program()?.canonicalize()?);
        let program = program.to_str().context("non-UTF8 executable path")?;
        argv.extend(["--running-cli".into(), program.to_owned()]);
    }
    if matches!(action, "adopt" | "replace-local") {
        let exe = transport::for_git(&env::current_exe()?.canonicalize()?);
        let path = exe.to_str().context("non-UTF8 executable path")?;
        let identity = |path: &std::path::Path| -> Result<String> {
            if action == "replace-local" {
                let meta = fs::symlink_metadata(path)?;
                ensure!(
                    meta.is_file() && (1..=192 * 1024 * 1024).contains(&meta.len()),
                    "invalid local executable"
                );
            }
            Ok(digest(&fs::read(path)?))
        };
        argv.extend([
            "--running-cli".into(),
            path.to_owned(),
            "--running-sha256".into(),
            identity(&exe)?,
        ]);
        if kind == "desktop" {
            let companion = exe.with_file_name("spool-desktop");
            if companion.is_file() {
                argv.extend(["--desktop-sha256".into(), identity(&companion)?]);
            }
        }
    }
    let timeout = match action {
        // A slow line takes its time.
        "build" | "stage" => 3_600_000,
        "install" | "rollback" | "replace-local" => 420_000,
        _ => 180_000,
    };
    let argv: Vec<_> = argv.iter().map(String::as_str).collect();
    let v = script(&argv, timeout)?;
    ensure!(
        v["kind"] == kind || v["status"] == "error",
        "invalid release result"
    );
    Ok(v)
}

/// Run install.py. No ambient tokens, Python modules, command-line arguments,
/// network URLs or custom mirrors enter it. It verifies public evidence.
pub(super) fn script(args: &[&str], timeout: u64) -> Result<Value> {
    let tmp = tempfile::tempdir()?;
    let argv: Vec<_> = [PYTHON, "-I", "-S", "-"]
        .iter()
        .chain(args)
        .chain(&["--current", VERSION])
        .map(|arg| (*arg).to_owned())
        .collect();
    let result = transport::invoke(
        &argv,
        tmp.path(),
        INSTALL.as_bytes(),
        timeout,
        64 * 1024,
        &[
            "HOME".into(),
            "XDG_CONFIG_HOME".into(),
            "USERPROFILE".into(),
            "LOCALAPPDATA".into(),
            "APPDATA".into(),
            "TEMP".into(),
            "TMP".into(),
        ],
    )?;
    let v: Value = transport::object(&result.stdout).context("invalid release response")?;
    ensure!(
        v["version"] == 1
            && v["status"].is_string()
            && (v["status"] == "error") == (result.code == Some(2))
            && (result.success || result.code == Some(2)),
        "invalid release result"
    );
    Ok(v)
}

/// What the installer says about both kinds, for the page and for scripts.
pub fn inspect(check: bool) -> Value {
    let action = if check { "check" } else { "status" };
    let ask = |kind: &str| {
        call(action, kind, None, false, None, None).unwrap_or_else(|error| {
            let detail: String = format!("{error:#}").chars().take(300).collect();
            json!({"version":1,"kind":kind,"status":"error","reason":"installer_unavailable","detail":detail,
                "next":format!("Fix the cause in detail, then run: spool upkeep self status --kind {kind}")})
        })
    };
    json!({"cli":ask("cli"),"desktop":ask("desktop")})
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn local_replacement_requires_an_explicit_kind_and_digest_and_uses_the_idle_barrier() {
        #[derive(Parser)]
        struct Local {
            #[command(flatten)]
            options: Options,
        }
        let pin = "a".repeat(64);
        for kind in ["desktop", "cli"] {
            let args = [
                "self",
                "replace-local",
                "--kind",
                kind,
                "--expect-installed",
                &pin,
            ];
            let opts = Local::try_parse_from(args).unwrap().options;
            assert!(opts.activates());
            assert_eq!(opts.kind.as_deref(), Some(kind));
            assert_eq!(opts.expect_installed.as_deref(), Some(pin.as_str()));
            assert!(Local::try_parse_from(&args[..4]).is_err());
            assert!(Local::try_parse_from([&args[..], &["--source"]].concat()).is_err());
            assert!(Local::try_parse_from([&args[..], &["--tag", "v1.2.0"]].concat()).is_err());
            for bad in ["", "abc", &"0".repeat(65), &"A".repeat(64), &"g".repeat(64)] {
                assert!(Local::try_parse_from([&args[..5], &[bad]].concat()).is_err());
            }
            for flag in [
                "--running-cli",
                "--running-sha256",
                "--desktop-sha256",
                "--file",
            ] {
                assert!(Local::try_parse_from([&args[..], &[flag, "other"]].concat()).is_err());
            }
        }
        assert!(
            Local::try_parse_from(["self", "replace-local", "--expect-installed", &pin]).is_err()
        );
        for action in ["status", "adopt", "stage", "install", "recover", "rollback"] {
            let opts = Local::try_parse_from(["self", action, "--expect-installed", &pin])
                .unwrap()
                .options;
            assert!(opts.validate().is_err());
        }
    }
}
