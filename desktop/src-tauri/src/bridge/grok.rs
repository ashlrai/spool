//! Only the engine reads local account labels. The desktop approves a digest
//! covering the pool, one browser mapping and its refresh interval.
use super::{Workspace, digest, identifier};
use crate::session::GrantSource;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Mutex;

const REVIEW: &str = "Review the current browser meter and factory again.";
const MISSING: &str = "Check the weekly Grok source in the private browser.json beside this pool.";

#[derive(Clone, Copy)]
pub(super) enum Meter {
    Grok,
    Grant(GrantSource),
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

pub(super) enum Mode<'a> {
    Manual { pool: &'a str, open_usage: bool },
    Due,
}

pub(super) fn require_host(ws: &Workspace) -> Result<()> {
    ws.trusted()?;
    ensure!(
        cfg!(target_os = "macos"),
        "Browser usage needs Chrome on macOS"
    );
    Ok(())
}

impl Meter {
    fn name(self) -> &'static str {
        match self {
            Self::Grok => "grok",
            Self::Grant(GrantSource::Anthropic) => "anthropic",
            Self::Grant(GrantSource::OpenAi) => "openai",
        }
    }

    fn command(self) -> Vec<&'static str> {
        match self {
            Self::Grok => vec!["browser", "grok"],
            Self::Grant(_) => vec!["browser", "grants", self.name()],
        }
    }

    fn checked(
        self,
        raw: Value,
        pool: Option<&str>,
        pin: Option<&str>,
        states: &[&str],
    ) -> Result<Value> {
        let row: Report = serde_json::from_value(raw).map_err(|_| anyhow::anyhow!(REVIEW))?;
        ensure!(
            row.version == 1
                && row.source == self.name()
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
                && (row.available || row.remaining_bps.is_none() && row.reset_at.is_none())
                && (row.status != "inactive" || !row.available),
            REVIEW
        );
        Ok(serde_json::to_value(row)?)
    }

    pub(super) fn inspect(
        self,
        pool: &str,
        pin: Option<&str>,
        call: impl FnOnce(&[&str]) -> Result<Value>,
    ) -> Result<Value> {
        ensure!(digest(pool) && pin.is_none_or(digest), REVIEW);
        let missing = match self {
            Self::Grok => MISSING,
            Self::Grant(_) => {
                "Check this organization’s grant mapping in the private browser.json beside this pool."
            }
        };
        let raw = call(&self.command()).map_err(|_| anyhow::anyhow!(missing))?;
        self.checked(raw, Some(pool), pin, &["ready"])
    }

    pub(super) fn usage(
        self,
        ws: &Workspace,
        lock: &Mutex<()>,
        pool: &str,
        pin: Option<&str>,
        open_usage: bool,
        call: impl Fn(&[&str]) -> Result<Value>,
    ) -> Result<Value> {
        require_host(ws)?;
        ensure!(pin.is_some() || !open_usage, REVIEW);
        let reviewed = self.inspect(pool, pin, &call)?;
        let Some(pin) = pin else {
            return Ok(reviewed);
        };
        let fresh = self.refresh(lock, pin, Mode::Manual { pool, open_usage }, call)?;
        ensure!(
            fresh["window"] == reviewed["window"]
                && fresh["interval_seconds"] == reviewed["interval_seconds"],
            REVIEW
        );
        Ok(fresh)
    }

    pub(super) fn refresh(
        self,
        lock: &Mutex<()>,
        pin: &str,
        mode: Mode<'_>,
        call: impl FnOnce(&[&str]) -> Result<Value>,
    ) -> Result<Value> {
        ensure!(digest(pin), REVIEW);
        let _guard = lock.try_lock().ok().context("Already checking usage")?;
        let mut args = self.command();
        args.extend(["--expect", pin, "--refresh"]);
        let mut states = vec!["observed", "unavailable"];
        if matches!(self, Self::Grant(_)) {
            states.push("inactive");
        }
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
        self.checked(raw, expected_pool, Some(pin), &states)
    }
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

    fn grant(source: &str, status: &str) -> Value {
        let mut row = sample(status);
        row["source"] = json!(source);
        row["window"] = json!(format!("{source}-grant"));
        row["binding_sha256"] = json!(if source == "anthropic" {
            "c".repeat(64)
        } else {
            "d".repeat(64)
        });
        if status == "observed" {
            row["observed_at"] = json!(1000);
            row["available"] = json!(true);
            row["remaining_bps"] = json!(5000);
            row["reset_at"] = json!(2000);
        }
        row
    }

    #[test]
    fn grants_are_pinned_per_source_and_due_reads_never_open_or_prompt() -> Result<()> {
        let pool = "a".repeat(64);
        let gate = Mutex::new(());
        for (source, name) in [
            (GrantSource::Anthropic, "anthropic"),
            (GrantSource::OpenAi, "openai"),
        ] {
            let meter = Meter::Grant(source);
            let ready = grant(name, "ready");
            let pin = ready["binding_sha256"].as_str().unwrap();
            let out = meter.inspect(&pool, Some(pin), |args| {
                assert_eq!(args, ["browser", "grants", name]);
                Ok(ready.clone())
            })?;
            assert_eq!(out, ready);
            for status in ["not_due", "inactive", "observed", "unavailable"] {
                let row = meter.refresh(&gate, pin, Mode::Due, |args| {
                    assert_eq!(
                        args,
                        [
                            "browser",
                            "grants",
                            name,
                            "--expect",
                            pin,
                            "--refresh",
                            "--if-due"
                        ]
                    );
                    assert!(
                        Meter::Grok
                            .refresh(&gate, pin, Mode::Due, |_| unreachable!())
                            .is_err()
                    );
                    Ok(grant(name, status))
                })?;
                assert_eq!(row, grant(name, status));
            }
            for open_usage in [false, true] {
                let mode = Mode::Manual {
                    pool: &pool,
                    open_usage,
                };
                let row = meter.refresh(&gate, pin, mode, |args| {
                    let mut expected =
                        vec!["browser", "grants", name, "--expect", pin, "--refresh"];
                    if open_usage {
                        expected.push("--open-usage");
                    }
                    assert_eq!(args, expected);
                    Ok(grant(name, "inactive"))
                })?;
                assert_eq!(row, grant(name, "inactive"));
            }
            assert!(
                meter
                    .inspect(&pool, None, |_| Ok(grant(name, "inactive")))
                    .is_err()
            );
            assert!(
                meter
                    .refresh(
                        &gate,
                        pin,
                        Mode::Manual {
                            pool: &pool,
                            open_usage: false
                        },
                        |_| Ok(grant(name, "not_due"))
                    )
                    .is_err()
            );
            assert!(
                meter
                    .refresh(&gate, pin, Mode::Due, |_| Ok(grant(name, "ready")))
                    .is_err()
            );
        }
        assert!(
            Meter::Grok
                .refresh(&gate, &"b".repeat(64), Mode::Due, |_| Ok(sample(
                    "inactive"
                )))
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn grants_reject_swapped_providers_private_fields_and_false_inactive_balances() {
        let meter = Meter::Grant(GrantSource::OpenAi);
        let gate = Mutex::new(());
        let pin = "d".repeat(64);
        for (k, value) in [
            ("source", json!("anthropic")),
            ("source", json!("grok")),
            ("binding_sha256", json!("c".repeat(64))),
            ("window", json!("--profile")),
            ("account", json!("private")),
            ("grant", json!("private")),
            ("available", json!(true)),
            ("remaining_bps", json!(0)),
            ("reset_at", json!(1200)),
        ] {
            let mut hold = grant("openai", "inactive");
            hold[k] = value;
            let err = meter
                .refresh(&gate, &pin, Mode::Due, |_| Ok(hold))
                .unwrap_err();
            assert_eq!(err.to_string(), REVIEW);
        }
        assert_eq!(
            meter
                .refresh(&gate, &pin, Mode::Due, |_| anyhow::bail!("private account"))
                .unwrap_err()
                .to_string(),
            REVIEW
        );
        assert!(
            meter
                .inspect(&"a".repeat(64), Some(&pin), |_| Ok(grant(
                    "anthropic",
                    "ready"
                )))
                .is_err()
        );
        assert!(
            meter
                .inspect(&"b".repeat(64), Some(&pin), |_| Ok(grant(
                    "openai", "ready"
                )))
                .is_err()
        );
    }

    #[test]
    fn grant_commands_and_saved_permissions_are_closed_and_off_by_default() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut ws = workspace(root.path())?;
        let app = Bridge::new(
            Engine(root.path().join("absent")),
            root.path().join("app"),
            ws.file.clone(),
        );
        let pool = "a".repeat(64);
        let pin = "d".repeat(64);
        let usage = json!({"op":"grantUsage","source":"openai","poolSha256":pool});
        let watch =
            json!({"op":"grantMonitor","source":"openai","poolSha256":pool,"bindingSha256":pin});
        let mut missing = watch.clone();
        missing.as_object_mut().unwrap().remove("bindingSha256");
        for bad in [
            missing,
            json!({"op":"grantDue","source":"openai"}),
            json!({"op":"grantUsage","source":"grok","poolSha256":pool}),
            json!({"op":"grantUsage","source":"openai","poolSha256":pool,"bindingSha256":null}),
            json!({"op":"grantUsage","source":"openai","poolSha256":pool,"ifDue":true}),
            json!({"op":"grantUsage","source":"openai","poolSha256":pool,"profile":"private"}),
            json!({"op":"grantMonitor","source":"anthropic","poolSha256":pool,"bindingSha256":pin,"openUsage":true}),
            json!({"op":"settings","access":{"trusted":true,"allIn":true,"autoRefresh":false,"grantBindings":{"openai":pin}}}),
        ] {
            assert!(serde_json::from_value::<Request>(bad).is_err());
        }
        app.current()?.pool = Some(ws.clone());
        for op in [usage, watch] {
            let err = app
                .handle(&ws.token, serde_json::from_value(op)?)
                .unwrap_err();
            assert!(err.to_string().contains("Settings"));
        }
        ws.configure(Access {
            trusted: true,
            all_in: true,
            ..Access::default()
        })?;
        assert!(json!(ws).get("grantBindings").is_none());
        app.current()?.pool = Some(ws.clone());
        let denied = app
            .handle(
                &ws.token,
                Request::GrantDue {
                    source: GrantSource::OpenAi,
                },
            )
            .unwrap_err();
        assert!(denied.to_string().contains(if cfg!(target_os = "macos") {
            "monitoring is off"
        } else {
            "macOS"
        }));
        for malformed in [
            json!({"grok":pin}),
            json!({"OpenAI":pin}),
            json!({"openai":""}),
            json!({"anthropic":null}),
        ] {
            let mut invalid = json!(ws);
            invalid["grantBindings"] = malformed;
            assert!(serde_json::from_value::<Workspace>(invalid).is_err());
        }
        ws.grant_bindings.insert(GrantSource::OpenAi, pin.clone());
        let saved: Workspace = serde_json::from_value(json!(ws))?;
        assert_eq!(json!(saved)["grantBindings"], json!({"openai":pin}));
        ws.configure(Access::default())?;
        assert!(ws.grant_bindings.is_empty());
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn grant_consent_survives_only_the_exact_workspace_and_revokes_independently() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let mut ws = workspace(root)?;
        ws.access.trusted = true;
        ws.grok_binding = Some("b".repeat(64));
        let pool = "a".repeat(64);
        let anthropic = "c".repeat(64);
        let openai = "d".repeat(64);
        let exe = root.join("synthetic");
        fs::write(
            &exe,
            format!(
                r#"#!/bin/sh
test "$1" = "--pool" || exit 1
cd "$(dirname "$2")" || exit 1
shift 2
echo "$*" >> commands
case "$*" in
  status) echo '{{"pool_sha256":"{pool}"}}' ;;
  'browser grants openai') cat openai ;;
  'browser grants anthropic') cat anthropic ;;
  'browser grants openai --expect {openai} --refresh --if-due') cat due ;;
  'browser grants anthropic --expect {anthropic} --refresh --open-usage') cat manual ;;
  *) echo "private" >&2; exit 1 ;;
esac
"#
            ),
        )?;
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700))?;
        for source in ["anthropic", "openai"] {
            fs::write(root.join(source), grant(source, "ready").to_string())?;
        }
        fs::write(root.join("due"), grant("openai", "not_due").to_string())?;
        fs::write(
            root.join("manual"),
            grant("anthropic", "inactive").to_string(),
        )?;
        let app = || Bridge::new(Engine(exe.clone()), root.join("app"), ws.file.clone());
        let bridge = app();
        bridge.select(ws.clone())?;
        let watch = |source, pin: Option<&str>| Request::GrantMonitor {
            source,
            pool_sha256: pool.clone(),
            binding_sha256: pin.map(str::to_owned),
        };
        let usage = |pin: Option<&str>, open_usage| Request::GrantUsage {
            source: GrantSource::Anthropic,
            pool_sha256: pool.clone(),
            binding_sha256: pin.map(str::to_owned),
            open_usage,
        };
        let due = || Request::GrantDue {
            source: GrantSource::OpenAi,
        };
        assert!(bridge.handle(&ws.token, usage(None, true)).is_err());
        assert_eq!(
            bridge.handle(&ws.token, usage(None, false))?["status"],
            "ready"
        );
        assert!(
            bridge
                .handle(&ws.token, usage(Some(&openai), true))
                .is_err()
        );
        assert!(
            bridge
                .handle(&ws.token, watch(GrantSource::OpenAi, Some(&anthropic)))
                .is_err()
        );
        assert_eq!(
            fs::read_to_string(root.join("commands"))?,
            "status\nfactories\nbrowser grants anthropic\nbrowser grants anthropic\nbrowser grants openai\n"
        );
        assert_eq!(
            bridge.handle(&ws.token, usage(Some(&anthropic), true))?["status"],
            "inactive"
        );
        assert!(bridge.selected()?.unwrap().grant_bindings.is_empty());
        let saved = bridge.handle(&ws.token, watch(GrantSource::Anthropic, Some(&anthropic)))?;
        assert_eq!(saved["grantBindings"], json!({"anthropic":anthropic}));
        assert_eq!(saved["grantPools"], json!({"anthropic":pool}));
        assert!(bridge.handle(&ws.token, due()).is_err());
        bridge.handle(&ws.token, watch(GrantSource::OpenAi, Some(&openai)))?;
        let restored = app();
        let saved = restored.restore()?;
        assert_eq!(
            saved["grantBindings"],
            json!({"openai":openai,"anthropic":anthropic})
        );
        assert_eq!(saved["grokBinding"], "b".repeat(64));
        assert_eq!(restored.handle(&ws.token, due())?["status"], "not_due");
        fs::remove_file(root.join("openai"))?;
        let wrong_pool = Request::GrantMonitor {
            source: GrantSource::OpenAi,
            pool_sha256: "e".repeat(64),
            binding_sha256: None,
        };
        assert!(restored.handle(&ws.token, wrong_pool).is_err());
        assert_eq!(restored.selected()?.unwrap().grant_bindings.len(), 2);
        let disabled = restored.handle(&ws.token, watch(GrantSource::OpenAi, None))?;
        assert_eq!(disabled["grantBindings"], json!({"anthropic":anthropic}));
        assert_eq!(disabled["grantPools"], json!({"anthropic":pool}));
        assert_eq!(disabled["grokBinding"], "b".repeat(64));
        assert!(restored.handle(&ws.token, due()).is_err());
        let revoked = restored.handle(
            &ws.token,
            Request::Settings {
                access: Access::default(),
            },
        )?;
        assert!(revoked.get("grantBindings").is_none() && revoked.get("grokBinding").is_none());
        restored.handle(
            &ws.token,
            Request::Settings {
                access: ws.access.clone(),
            },
        )?;
        assert!(app().restore()?.get("grantBindings").is_none());
        restored.handle(&ws.token, watch(GrantSource::Anthropic, Some(&anthropic)))?;
        fs::write(&ws.file, "{ }")?;
        assert!(app().restore()?.get("grantBindings").is_none());
        Ok(())
    }

    #[test]
    fn grok_accepts_only_a_matching_aggregate_report() -> Result<()> {
        let pool = "a".repeat(64);
        let binding = "b".repeat(64);
        let inspect_once = |data| {
            Meter::Grok.inspect(&pool, Some(&binding), |args| {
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
        let error = Meter::Grok
            .inspect(&pool, None, |_| anyhow::bail!("private"))
            .unwrap_err();
        assert_eq!(error.to_string(), MISSING);
        assert!(
            Meter::Grok
                .inspect(&pool, Some("--profile"), |_| unreachable!())
                .is_err()
        );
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
            Meter::Grok.refresh(&gate, &pin, mode, |args| {
                let mut expected = vec!["browser", "grok", "--expect", &pin, "--refresh"];
                if open_usage {
                    expected.push("--open-usage");
                }
                assert_eq!(args, expected);
                assert!(
                    Meter::Grok
                        .refresh(&gate, &pin, Mode::Due, |_| unreachable!())
                        .is_err()
                );
                Ok(sample("unavailable"))
            })?;
        }
        Meter::Grok.refresh(&gate, &pin, Mode::Due, |args| {
            assert_eq!(
                args,
                ["browser", "grok", "--expect", &pin, "--refresh", "--if-due"]
            );
            Ok(sample("not_due"))
        })?;
        assert!(
            Meter::Grok
                .refresh(&gate, &"c".repeat(64), Mode::Due, |_| Ok(sample(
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
            json!({"op":"settings","access":{"trusted":true,"allIn":true,"autoRefresh":false,"grokBinding":"a".repeat(64)}}),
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
            "status\nfactories\nbrowser grok\n"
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
