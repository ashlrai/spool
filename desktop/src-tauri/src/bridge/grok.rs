//! Only the engine reads the local account label. The desktop approves a
//! digest covering the pool, Grok mapping and interval, never a browser path.
use super::{Workspace, digest, identifier};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Mutex;

const REVIEW: &str = "Review the current Grok meter and factory again.";
const MISSING: &str = "Check the weekly Grok source in the private browser.json beside this pool.";

pub(super) fn require_host(ws: &Workspace) -> Result<()> {
    ws.trusted()?;
    ensure!(
        cfg!(target_os = "macos"),
        "Grok usage needs Chrome on macOS"
    );
    Ok(())
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Report {
    version: u8,
    source: String,
    pool_sha256: String,
    binding_sha256: String,
    window: String,
    native: bool,
    status: String,
    interval_seconds: u16,
    as_of: u64,
    next_at: u64,
    observed_at: Option<u64>,
    available: bool,
    remaining_bps: Option<u16>,
    reset_at: Option<u64>,
}

fn checked(raw: Value, pool: Option<&str>, pin: Option<&str>, states: &[&str]) -> Result<Value> {
    let row: Report = serde_json::from_value(raw).map_err(|_| anyhow::anyhow!(REVIEW))?;
    ensure!(
        row.version == 1
            && row.source == "grok"
            && row.native
            && states.contains(&row.status.as_str())
            && digest(&row.binding_sha256)
            && digest(&row.pool_sha256)
            && pool.is_none_or(|id| row.pool_sha256 == id)
            && pin.is_none_or(|id| row.binding_sha256 == id)
            && identifier(&row.window).is_ok()
            && (60..=3600).contains(&row.interval_seconds)
            && row.interval_seconds.is_multiple_of(60)
            && row.remaining_bps.is_none_or(|bps| bps <= 10_000)
            && (row.available || row.remaining_bps.is_none() && row.reset_at.is_none()),
        REVIEW
    );
    Ok(serde_json::to_value(row)?)
}

pub(super) fn inspect(
    pool: &str,
    pin: Option<&str>,
    call: impl FnOnce(&[&str]) -> Result<Value>,
) -> Result<Value> {
    ensure!(digest(pool) && pin.is_none_or(digest), REVIEW);
    let raw = call(&["browser", "grok"]).map_err(|_| anyhow::anyhow!(MISSING))?;
    checked(raw, Some(pool), pin, &["ready"])
}

pub(super) enum Mode<'a> {
    Manual { pool: &'a str, open_usage: bool },
    Due,
}

pub(super) fn refresh(
    lock: &Mutex<()>,
    pin: &str,
    mode: Mode<'_>,
    call: impl FnOnce(&[&str]) -> Result<Value>,
) -> Result<Value> {
    ensure!(digest(pin), REVIEW);
    let _guard = lock.try_lock().ok().context("Already checking usage")?;
    let mut args = vec!["browser", "grok", "--expect", pin, "--refresh"];
    let mut states = vec!["observed", "unavailable"];
    let expected_pool = match mode {
        Mode::Manual { pool, open_usage } => {
            if open_usage {
                args.push("--open-usage");
            }
            Some(pool)
        }
        Mode::Due => {
            args.push("--if-due");
            states.push("not_due");
            None // The persisted binding already includes this workspace's pool.
        }
    };
    let raw = call(&args).map_err(|_| anyhow::anyhow!(REVIEW))?;
    checked(raw, expected_pool, Some(pin), &states)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{bridge::Bridge, engine::Engine, requests::Request, session::Access};
    use serde_json::json;
    use std::{fs, path::Path};

    fn sample(status: &str) -> Value {
        json!({"version":1,"source":"grok","pool_sha256":"a".repeat(64),"binding_sha256":"b".repeat(64),
            "window":"week","native":true,"status":status,"interval_seconds":600,"as_of":1000,
            "next_at":0,"observed_at":null,"available":false,"remaining_bps":null,"reset_at":null})
    }

    #[test]
    fn grok_accepts_only_a_matching_aggregate_report() -> Result<()> {
        let pool = "a".repeat(64);
        let binding = "b".repeat(64);
        let inspect_once = |data| {
            inspect(&pool, Some(&binding), |args| {
                assert_eq!(args, ["browser", "grok"]);
                Ok(data)
            })
        };
        assert_eq!(inspect_once(sample("ready"))?, sample("ready"));
        for (key, bad) in [
            ("pool_sha256", json!("d".repeat(64))),
            ("binding_sha256", json!("d".repeat(64))),
            ("source", json!("other")),
            ("native", json!(false)),
            ("window", json!("--profile")),
            ("status", json!("observed")),
            ("account", json!("private")),
            ("remaining_bps", json!(10001)),
            ("interval_seconds", json!(61)),
        ] {
            let mut invalid = sample("ready");
            invalid[key] = bad;
            assert_eq!(inspect_once(invalid).unwrap_err().to_string(), REVIEW);
        }
        let error = inspect(&pool, None, |_| anyhow::bail!("private")).unwrap_err();
        assert_eq!(error.to_string(), MISSING);
        assert!(inspect(&pool, Some("--profile"), |_| unreachable!()).is_err());
        Ok(())
    }

    #[test]
    fn grok_background_reads_cannot_focus_or_run_twice() -> Result<()> {
        let gate = Mutex::new(());
        let pin = "b".repeat(64);
        let pool = "a".repeat(64);
        for open_usage in [false, true] {
            let mode = Mode::Manual {
                pool: &pool,
                open_usage,
            };
            refresh(&gate, &pin, mode, |args| {
                let mut expected = vec!["browser", "grok", "--expect", &pin, "--refresh"];
                if open_usage {
                    expected.push("--open-usage");
                }
                assert_eq!(args, expected);
                assert!(refresh(&gate, &pin, Mode::Due, |_| unreachable!()).is_err());
                Ok(sample("unavailable"))
            })?;
        }
        refresh(&gate, &pin, Mode::Due, |args| {
            assert_eq!(
                args,
                ["browser", "grok", "--expect", &pin, "--refresh", "--if-due"]
            );
            Ok(sample("not_due"))
        })?;
        assert!(
            refresh(&gate, &"c".repeat(64), Mode::Due, |_| Ok(sample(
                "observed"
            )))
            .is_err()
        );
        Ok(())
    }

    fn workspace(root: &Path) -> Result<Workspace> {
        let path = root.join("pool.json");
        fs::write(&path, "{}")?;
        Workspace::open(&path)
    }

    #[test]
    fn grok_trust_and_all_in_never_grant_background_access() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut ws = workspace(tmp.path())?;
        assert!(require_host(&ws).is_err());
        ws.configure(Access {
            trusted: true,
            all_in: true,
            ..Access::default()
        })?;
        assert_eq!(require_host(&ws).is_ok(), cfg!(target_os = "macos"));
        assert!(ws.grok_binding.is_none());
        let bridge = Bridge::new(
            Engine(tmp.path().join("no-engine")),
            tmp.path().to_owned(),
            ws.file.clone(),
        );
        bridge.current()?.pool = Some(ws.clone());
        assert!(
            bridge
                .handle(&ws.token, Request::GrokDue {})
                .unwrap_err()
                .to_string()
                .contains(if cfg!(target_os = "macos") {
                    "monitoring is off"
                } else {
                    "macOS"
                })
        );
        ws.grok_binding = Some("a".repeat(64));
        ws.configure(Access::default())?;
        assert!(ws.grok_binding.is_none());
        for raw in [
            json!({"op":"grokDue"}),
            json!({"op":"grokUsage","poolSha256":"a".repeat(64),"ifDue":true}),
            json!({"op":"grokUsage","poolSha256":"a".repeat(64),"profile":"alternate"}),
            json!({"op":"grokMonitor","poolSha256":"a".repeat(64),"openUsage":true}),
            json!({"op":"settings","access":{"trusted":true,"allIn":true,"autoRefresh":false,"rolling":[],"grokBinding":"a".repeat(64)}}),
        ] {
            assert!(serde_json::from_value::<Request>(raw).is_err());
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn grok_monitor_reviews_current_binding_and_restores_only_the_same_workspace() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let mut ws = workspace(root)?;
        ws.access.trusted = true;
        let exe = root.join("synthetic");
        // Only this fixed simulator is executable. No installed browser or CLI.
        fs::write(
            &exe,
            format!(
                r#"#!/bin/sh
test "$1" = "--pool" || exit 1
cd "$(dirname "$2")" || exit 1
shift 2
echo "$*" >> commands
case "$*" in
  status) echo '{{"pool_sha256":"{}"}}' ;;
  'browser grok') cat mapping ;;
  'browser grok --expect {} --refresh --if-due') cat due ;;
  'browser grok --expect {1} --refresh --open-usage') cat manual ;;
  *) exit 1 ;;
esac
"#,
                "a".repeat(64),
                "b".repeat(64)
            ),
        )?;
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700))?;
        let app = || Bridge::new(Engine(exe.clone()), root.join("app"), ws.file.clone());
        let bridge = app();
        bridge.select(ws.clone())?;
        let watch = |binding_sha256| Request::GrokMonitor {
            pool_sha256: "a".repeat(64),
            binding_sha256,
        };
        let mapping = root.join("mapping");
        fs::write(&mapping, sample("ready").to_string())?;
        let check = |pin| Request::GrokUsage {
            pool_sha256: "a".repeat(64),
            binding_sha256: Some(pin),
            open_usage: true,
        };
        assert!(bridge.handle(&ws.token, check("c".repeat(64))).is_err());
        assert_eq!(
            fs::read_to_string(root.join("commands"))?,
            "status\nbrowser grok\n"
        );
        fs::write(root.join("manual"), sample("unavailable").to_string())?;
        assert_eq!(
            bridge.handle(&ws.token, check("b".repeat(64)))?["status"],
            "unavailable"
        );
        assert!(
            bridge
                .handle(&ws.token, watch(Some("c".repeat(64))))
                .is_err()
        );
        assert!(bridge.selected()?.unwrap().grok_binding.is_none());
        bridge.handle(&ws.token, watch(Some("b".repeat(64))))?;
        let restored = app();
        assert_eq!(restored.restore()?["grokBinding"], "b".repeat(64));
        fs::write(root.join("due"), sample("not_due").to_string())?;
        // A parallel collector refresh must not starve the scheduled read.
        let _other = restored.refresh.lock().unwrap();
        assert_eq!(
            restored.handle(&ws.token, Request::GrokDue {})?["status"],
            "not_due"
        );
        restored.handle(
            &ws.token,
            Request::Settings {
                access: Access::default(),
            },
        )?;
        let revoked = app();
        assert!(revoked.restore()?["grokBinding"].is_null());
        assert!(
            revoked
                .handle(&ws.token, watch(Some("b".repeat(64))))
                .is_err()
        );
        revoked.handle(
            &ws.token,
            Request::Settings {
                access: ws.access.clone(),
            },
        )?;
        assert!(revoked.selected()?.unwrap().grok_binding.is_none());
        revoked.handle(&ws.token, watch(Some("b".repeat(64))))?;
        fs::remove_file(&mapping)?;
        revoked.handle(&ws.token, watch(None))?;
        assert!(app().restore()?["grokBinding"].is_null());
        fs::write(&mapping, sample("ready").to_string())?;
        revoked.handle(&ws.token, watch(Some("b".repeat(64))))?;
        fs::write(&ws.file, "{ }")?;
        assert!(app().restore()?["grokBinding"].is_null());
        Ok(())
    }
}
