//! Narrow bridge to the embedded, standard-library release installer.
use crate::{
    spec::digest,
    transport::{self, PYTHON},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

const INSTALL: &str = concat!(
    include_str!("../../release/source_build.py"),
    "\n",
    include_str!("../../release/install.py")
);
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(clap::Args)]
pub struct Options {
    /// Manage public releases or explicitly register a trusted local build.
    #[arg(value_parser=["status","check","stage","build","install","recover","rollback","adopt","replace-local"])]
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
}

fn lower_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

fn installed_digest(value: &str) -> std::result::Result<String, &'static str> {
    if lower_hex(value, 64) {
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
        Ok(())
    }

    pub fn activates(&self) -> bool {
        matches!(
            self.action.as_str(),
            "install" | "rollback" | "recover" | "adopt" | "replace-local"
        )
    }
}

/// True when this process is the `spool` that Homebrew put in its Cellar.
/// `current_exe` may be the prefix symlink; the resolved path is the keg.
fn cellar_spool(path: &Path) -> bool {
    let mut parts = path.components();
    while let Some(part) = parts.next() {
        if part.as_os_str() == "Cellar" {
            return parts.next().is_some_and(|name| name.as_os_str() == "spool");
        }
    }
    false
}

fn running_paths() -> Vec<PathBuf> {
    let Ok(exe) = env::current_exe() else {
        return Vec::new();
    };
    let mut paths = vec![exe.clone()];
    if let Ok(resolved) = exe.canonicalize()
        && resolved != exe
    {
        paths.push(resolved);
    }
    paths
}

pub fn homebrew() -> bool {
    running_paths().iter().any(|path| cellar_spool(path))
}

fn refuse_homebrew() -> Result<()> {
    if homebrew() {
        bail!("Homebrew manages this spool. Run: brew upgrade spool");
    }
    Ok(())
}

pub fn run(opts: Options) -> Result<Value> {
    opts.validate()?;
    if opts.activates() {
        refuse_homebrew()?;
    }
    call(
        &opts.action,
        opts.kind.as_deref().unwrap_or("cli"),
        opts.tag.as_deref(),
        opts.source,
        None,
        opts.expect_installed.as_deref(),
    )
}

fn call(
    action: &str,
    kind: &str,
    tag: Option<&str>,
    source: bool,
    expected_sha: Option<&str>,
    expect_installed: Option<&str>,
) -> Result<Value> {
    let mut argv: Vec<String> = [
        PYTHON,
        "-I",
        "-S",
        "-",
        action,
        "--kind",
        kind,
        "--current",
        VERSION,
    ]
    .into_iter()
    .map(String::from)
    .collect();
    if let Some(t) = tag {
        argv.extend(["--tag".into(), t.to_owned()]);
    }
    if source {
        argv.push("--source".into());
    }
    if let Some(sha) = expected_sha {
        argv.extend(["--expected-sha".into(), sha.to_owned()]);
    }
    if let Some(pin) = expect_installed {
        argv.extend(["--expect-installed".into(), pin.to_owned()]);
    }
    if matches!(action, "adopt" | "replace-local") {
        let exe = env::current_exe()?.canonicalize()?;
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
    // No ambient tokens, Python modules, CLI arguments, network URLs or
    // custom mirrors enter the release utility. It verifies public evidence.
    let tmp = tempfile::tempdir()?;
    let timeout = match action {
        "build" => 3_600_000,
        "stage" | "install" | "rollback" | "replace-local" => 420_000,
        _ => 180_000,
    };
    let result = transport::invoke(
        &argv,
        tmp.path(),
        INSTALL.as_bytes(),
        timeout,
        32 * 1024,
        &[
            "HOME".into(),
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
            && ((result.success
                && v["kind"] == kind
                && v["status"].is_string()
                && v["status"] != "error")
                || (result.code == Some(2) && v["status"] == "error")),
        "invalid release result"
    );
    Ok(v)
}

fn failed(kind: &str, error: impl std::fmt::Display) -> Value {
    let detail: String = format!("{error:#}").chars().take(300).collect();
    json!({"version":1,"kind":kind,"status":"error","reason":"installer_unavailable","detail":detail,
        "next":format!("Fix the cause in detail, then run: spool upkeep self status --kind {kind}")})
}
fn safe_call(action: &str, kind: &str) -> Value {
    call(action, kind, None, false, None, None).unwrap_or_else(|e| failed(kind, e))
}

fn pinned(action: &str, kind: &str, tag: &str, source: bool, sha: &str) -> Value {
    call(action, kind, Some(tag), source, Some(sha), None).unwrap_or_else(|e| failed(kind, e))
}

pub fn inspect(check: bool) -> Value {
    let action = if check { "check" } else { "status" };
    json!({"cli":safe_call(action,"cli"),"desktop":safe_call(action,"desktop")})
}

fn stage(kind: &str, source: bool) -> Value {
    let status = safe_call("status", kind);
    if status["pending"] == true || status["status"] != "ready" || status["managed"] != true {
        return status;
    }
    let check = safe_call("check", kind);
    if check["status"] != "available" {
        return check;
    }
    let (Some(tag), Some(sha)) = (check["tag"].as_str(), check["sha"].as_str()) else {
        return failed(kind, "the release check named no tag or commit");
    };
    if !exact(tag.strip_prefix('v').unwrap_or_default(), sha) {
        return failed(kind, "the release check named a malformed tag or commit");
    }
    if status["staged"] == check["latest"] && status["staged_sha"] != sha {
        return json!({"version":1,"kind":kind,"status":"error","reason":"revision_changed"});
    }
    if status["staged"] == check["latest"] && status["source"] == source {
        return status;
    }
    pinned(
        if source { "build" } else { "stage" },
        kind,
        tag,
        false,
        sha,
    )
}

/// Release names come from outside. Only a plain version and a full commit
/// may become arguments of the installer.
fn exact(version: &str, sha: &str) -> bool {
    let number = |n: &str| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
    version.split('.').count() == 3 && version.split('.').all(number) && lower_hex(sha, 40)
}

/// A staged target wins over the installed version. An adopted local copy
/// has no release SHA and cannot stand in for a missing half of a pair.
fn target(v: &Value, source: bool) -> Option<(&str, &str)> {
    if v["managed"] != true || v["pending"] != false {
        return None;
    }
    let status = v["status"].as_str()?;
    let (version, sha) = if let Some(version) = v["staged"].as_str() {
        if !matches!(status, "staged" | "ready")
            || v["source"] != source
            || v["tag"].as_str()?.strip_prefix('v')? != version
            || v["sha"] != v["staged_sha"]
        {
            return None;
        }
        (version, v["staged_sha"].as_str()?)
    } else {
        if !matches!(status, "current" | "ready" | "installed") || v["installed_source"] != source {
            return None;
        }
        (v["installed"].as_str()?, v["installed_sha"].as_str()?)
    };
    exact(version, sha).then_some((version, sha))
}

/// The one release both halves can reach, if there is one.
fn pair<'a>(binary: &'a Value, app: &Value, source: bool) -> Option<(&'a str, &'a str)> {
    target(binary, false).filter(|t| Some(*t) == target(app, source))
}

fn finish_pair(
    mut binary: Value,
    mut app: Value,
    source: bool,
    mut invoke: impl FnMut(&str, &str, &str, bool, &str) -> Value,
) -> Value {
    let cli_staged = binary["staged"].is_string();
    let app_staged = app["staged"].is_string();
    if cli_staged || app_staged {
        let Some(destination) = pair(&binary, &app, source) else {
            return json!({"cli":binary,"desktop":app,"deferred":"waiting_for_matching_pair"});
        };
        let (version, commit) = destination;
        let tag = format!("v{version}");
        // On a later exit the staged CLI may have changed since verification.
        // Verify it before exchanging the app, then again under the CLI lock.
        if app_staged && cli_staged && binary["verified"] != true {
            let proof = invoke("preflight", "cli", &tag, false, commit);
            if proof["verified"] != true || target(&proof, false) != Some(destination) {
                return json!({"cli":proof,"desktop":app,"deferred":"cli_preflight_failed"});
            }
        }
        if app_staged {
            app = invoke("install", "desktop", &tag, source, commit);
            if app["status"] != "installed" || target(&app, source) != Some(destination) {
                return json!({"cli":binary,"desktop":app,"deferred":"waiting_for_desktop"});
            }
        }
        if cli_staged {
            binary = invoke("install", "cli", &tag, false, commit);
        }
    }
    json!({"cli":binary,"desktop":app})
}

/// When both are managed, prepare both before swapping either. The active
/// desktop can finish the paired activation on a normal exit. Running
/// workers stay on their existing executable until the next process starts.
/// `DISABLE_UPDATES=1` stops this automatic path, never a manual `run`.
/// Nobody may work while a program is exchanged, and `rest` sees to that.
/// Everything before, such as a download or a build, happens beside the work.
pub fn maintain(
    desktop: bool,
    source: bool,
    finish: bool,
    rest: impl FnOnce() -> Result<fs::File>,
) -> Value {
    if homebrew() {
        let cli = json!({"version":1,"kind":"cli","status":"unmanaged","reason":"homebrew",
            "next":"brew upgrade spool"});
        let app = if desktop {
            safe_call("status", "desktop")
        } else {
            Value::Null
        };
        return json!({"cli":cli,"desktop":app});
    }
    let disabled = env::var_os("DISABLE_UPDATES").is_some_and(|v| v == "1");
    let prepare = |kind: &str, build: bool| {
        if !finish && !disabled {
            return stage(kind, build);
        }
        let mut status = safe_call("status", kind);
        if disabled && status["status"] != "error" {
            status["reason"] = json!("updates_disabled");
        }
        status
    };
    let mut binary = prepare("cli", false);
    let app = if desktop {
        prepare("desktop", source)
    } else {
        Value::Null
    };
    if disabled
        || !(binary["staged"].is_string() || app["staged"].is_string())
        || (!desktop && target(&binary, false).is_none())
    {
        return json!({"cli":binary,"desktop":app});
    }
    // Nobody has to stop for a pair that cannot be exchanged yet.
    if desktop && pair(&binary, &app, source).is_none() {
        return json!({"cli":binary,"desktop":app,"deferred":"waiting_for_matching_pair"});
    }
    let Ok(_rest) = rest() else {
        return json!({"cli":binary,"desktop":app,"deferred":"busy"});
    };
    if desktop {
        return finish_pair(binary, app, source, pinned);
    }
    if let Some((version, sha)) = target(&binary, false) {
        binary = pinned("install", "cli", &format!("v{version}"), false, sha);
    }
    json!({"cli":binary,"desktop":null})
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    const SHA: &str = "1234567890123456789012345678901234567890";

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

    fn staged(source: bool) -> Value {
        json!({"managed":true,"status":"ready","pending":false,"staged":"1.2.0","source":source,
            "tag":"v1.2.0","staged_sha":SHA,"sha":SHA,"verified":false})
    }
    fn installed(source: bool) -> Value {
        json!({"managed":true,"status":"installed","pending":false,
            "installed":"1.2.0","installed_sha":SHA,"installed_source":source})
    }

    #[test]
    fn unknown_unmanaged_or_changed_pair_never_installs_either_target() {
        for (field, value) in [
            ("managed", json!(false)),
            ("pending", json!(true)),
            ("status", json!("error")),
            ("source", json!(true)),
            ("staged_sha", json!("b".repeat(40))),
            ("staged", json!("1.3.0")),
            ("tag", json!("v1.3.0")),
            ("sha", Value::Null),
        ] {
            let mut invalid = staged(false);
            invalid[field] = value;
            for (binary, app) in [(invalid.clone(), staged(false)), (staged(false), invalid)] {
                let report = finish_pair(binary, app, false, |_, _, _, _, _| {
                    panic!("unexpected activation")
                });
                assert_eq!(report["deferred"], "waiting_for_matching_pair");
            }
        }
        let mut moved = staged(false);
        moved["sha"] = json!("a".repeat(40));
        moved["staged_sha"] = moved["sha"].clone();
        let report = finish_pair(staged(false), moved, false, |_, _, _, _, _| {
            panic!("mixed revisions")
        });
        assert_eq!(report["deferred"], "waiting_for_matching_pair");
    }

    #[test]
    fn preflight_and_each_swap_are_pinned_to_the_pair() {
        let mut calls = Vec::new();
        let report = finish_pair(
            staged(false),
            staged(true),
            true,
            |action, kind, tag, source, sha| {
                assert_eq!((tag, sha), ("v1.2.0", SHA));
                assert_eq!(source, kind == "desktop");
                calls.push(format!("{action} {kind}"));
                if action == "preflight" {
                    let mut proof = staged(false);
                    proof["verified"] = json!(true);
                    proof
                } else {
                    installed(source)
                }
            },
        );
        assert_eq!(calls, ["preflight cli", "install desktop", "install cli"]);
        assert_eq!(report["cli"]["installed"], report["desktop"]["installed"]);
    }

    #[test]
    fn unusable_cli_or_busy_desktop_keeps_the_pair_staged() {
        let failed = finish_pair(staged(false), staged(true), true, |action, _, _, _, _| {
            assert_eq!(action, "preflight");
            json!({"status":"error"})
        });
        assert_eq!(failed["deferred"], "cli_preflight_failed");
        let mut checked = staged(false);
        checked["verified"] = json!(true);
        let busy = finish_pair(checked, staged(true), true, |action, kind, _, _, _| {
            assert_eq!((action, kind), ("install", "desktop"));
            json!({"status":"staged","reason":"desktop_running"})
        });
        assert_eq!(busy["desktop"]["reason"], "desktop_running");
        assert_eq!(busy["cli"]["staged"], "1.2.0");
    }

    #[test]
    fn interrupted_pair_only_finishes_the_missing_cli_at_the_exact_installed_revision() {
        let mut previous = installed(true);
        previous["status"] = json!("current");
        let report = finish_pair(
            staged(false),
            previous.clone(),
            true,
            |action, kind, _, _, _| {
                assert_eq!((action, kind), ("install", "cli"));
                installed(false)
            },
        );
        assert_eq!(report["cli"]["status"], "installed");
        previous["installed_sha"] = Value::Null;
        let skipped = finish_pair(staged(false), previous, true, |_, _, _, _, _| {
            panic!("unproven counterpart")
        });
        assert_eq!(skipped["deferred"], "waiting_for_matching_pair");
    }
}
