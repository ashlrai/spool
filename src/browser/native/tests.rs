use super::*;
use std::fs;

fn fixture() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().canonicalize().unwrap().join("pool.json");
    let week = json!({"kind":"observed","limit":100,"max_age_seconds":300});
    let pool = json!({"version":1,"default":"main","windows":{"custom":week,"other":week},
    "groups":{"shared":{"billing":"subscription","slots":1,"limit":100,"windows":["custom"]}},
    "resources":{"writer":{"group":"shared","units":1,"context_bytes":4096,"command":["never-dispatch"]}},
    "actions":{"main":{"writer":"writer"}}});
    fs::write(&path, pool.to_string()).unwrap();
    let profile = path.with_file_name("browser.json");
    fs::write(&profile,r#"{"version":1,"timezone":"UTC","interval":2,"sources":{"grok":{"account":"PRIVATE_GROK","windows":{"weekly":"custom"}}}}"#).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&profile, fs::Permissions::from_mode(0o600)).unwrap();
    }
    (tmp, path)
}

fn observation(id: &str, remaining: u64, reset: u64) -> Vec<u8> {
    serde_json::to_vec(&json!({"version":1,"observed_at":now(),"windows":{id:{"remaining_bps":remaining,"reset_at":reset}}})).unwrap()
}

fn refresh() -> Options {
    Options {
        refresh: true,
        ..Default::default()
    }
}

#[test]
fn background_scheduling_is_quiet_and_zero_is_an_observed_exhausted_week() -> Result<()> {
    let (_tmp, path) = fixture();
    let first = check(Options::default(), &path, |_, _| panic!())?;
    assert_eq!(first["window"], "custom");
    assert!(!first.to_string().contains("PRIVATE_"));
    assert!(!path.with_file_name(".spool").exists());
    let pin = first["binding_sha256"].as_str().unwrap().to_string();
    let reset = now() + 86400;
    let row = check(refresh(), &path, |m, open| {
        assert!(!open);
        assert_eq!(m.account, "PRIVATE_GROK");
        Ok(Reading::Observed(observation(&m.id, 0, reset)))
    })?;
    assert_eq!(row["status"], "observed");
    assert_eq!(row["remaining_bps"], 0);
    assert_eq!(row["available"], true);
    assert_eq!(row["reset_at"], reset);
    assert_eq!(row["next_at"], row["observed_at"].as_u64().unwrap() + 120);
    let skipped = check(
        Options {
            if_due: true,
            expect: Some(pin),
            ..refresh()
        },
        &path,
        |_, _| panic!(),
    )?;
    assert_eq!(skipped["status"], "not_due");
    assert_eq!(skipped["remaining_bps"], 0);
    Ok(())
}

#[test]
fn account_change_or_remapped_pool_cannot_reuse_the_pin_or_write_a_late_read() -> Result<()> {
    for which in ["account", "pool", "interval"] {
        let (_tmp, path) = fixture();
        let pin = Mapping::load(&path, &refresh())?.binding_sha256;
        let options = || Options {
            expect: Some(pin.clone()),
            ..refresh()
        };
        assert!(
            check(options(), &path, |m, _| {
                let profile = path.with_file_name("browser.json");
                if which == "pool" {
                    let mut pool: Value = read(&path)?;
                    pool["groups"]["shared"]["slots"] = json!(2);
                    fs::write(&path, pool.to_string())?;
                } else {
                    let mut doc: Value = read(&profile)?;
                    if which == "account" {
                        doc["sources"]["grok"]["account"] = json!("PRIVATE_OTHER");
                    } else {
                        doc["interval"] = json!(3);
                    }
                    fs::write(profile, doc.to_string())?;
                }
                Ok(Reading::Observed(observation(&m.id, 9900, now() + 86400)))
            })
            .is_err()
        );
        assert!(check(options(), &path, |_, _| panic!()).is_err());
        assert!(!path.with_file_name(".spool").join("capacity.json").exists());
    }
    Ok(())
}

#[test]
fn failure_only_withdraws_the_mapped_window_and_hides_the_old_balance() -> Result<()> {
    for bad in [
        None,
        Some(vec![0]),
        Some(observation("other", 9000, now() + 86400)),
    ] {
        let (_tmp, path) = fixture();
        let reset = now() + 86400;
        let first = check(refresh(), &path, |m, _| {
            Ok(Reading::Observed(observation(&m.id, 9900, reset)))
        })?;
        assert_eq!(first["remaining_bps"], 9900);
        let result = check(
            Options {
                open_usage: true,
                ..refresh()
            },
            &path,
            |_, open| {
                assert!(open);
                bad.context("missing account").map(Reading::Observed)
            },
        )?;
        assert_eq!(result["status"], "unavailable");
        assert_eq!(result["available"], false);
        assert!(result["remaining_bps"].is_null() && result["reset_at"].is_null());
        let state = Ledger::load(&path.with_file_name(".spool"))?;
        assert_eq!(state.failures.len(), 1);
        assert!(state.failures["custom"].passive);
        assert!(state.usage.observed_at("other").is_none());
    }
    Ok(())
}

#[test]
fn an_overlapping_read_rejects_duplicate_refresh_and_preserves_the_newer_value() -> Result<()> {
    for succeed in [false, true] {
        let (_tmp, path) = fixture();
        let state = path.with_file_name(".spool");
        let reset = now() + 86400;
        let race = check(refresh(), &path, |m, _| {
            assert!(check(refresh(), &path, |_, _| panic!()).is_err());
            let sample = observation(&m.id, 4000, reset);
            assert!(meter::dashboard(
                &m.pool,
                &state,
                &m.id,
                &Ledger::load(&state)?,
                0,
                Some(&sample),
                None
            )?);
            if succeed {
                Ok(Reading::Observed(observation(&m.id, 9000, reset)))
            } else {
                anyhow::bail!("tab changed")
            }
        });
        assert!(race.is_err());
        let latest = check(Options::default(), &path, |_, _| panic!())?;
        assert_eq!(latest["remaining_bps"], 4000);
        assert_eq!(latest["available"], true);
    }
    Ok(())
}

fn grant_fixture() -> (tempfile::TempDir, PathBuf) {
    let (tmp, path) = fixture();
    let mut pool: Value = read(&path).unwrap();
    pool["groups"]["shared"]["billing"] = json!("credit");
    fs::write(&path, pool.to_string()).unwrap();
    let profile = json!({"version":1,"timezone":"UTC","interval":2,"sources":{
        "anthropic":{"account":"PRIVATE_ORG","grant":"PRIVATE_LABEL","windows":{"credit":"custom"}},
        "openai":{"account":"PRIVATE_OTHER","windows":{"credit":"other"}}
    }});
    fs::write(path.with_file_name("browser.json"), profile.to_string()).unwrap();
    (tmp, path)
}

fn grant(source: Grant) -> Options {
    Options {
        grant: Some(source),
        ..refresh()
    }
}

#[test]
fn grant_pins_bind_the_provider_label_and_timezone_and_hide_previous_balances() -> Result<()> {
    let (_tmp, path) = grant_fixture();
    let profile = path.with_file_name("browser.json");
    let initial: Value = read(&profile)?;
    let first = check(grant(Grant::Anthropic), &path, |m, _| {
        assert_eq!(m.site, "anthropic");
        assert_eq!(m.grant.as_deref(), Some("PRIVATE_LABEL"));
        let mut sample: Value = serde_json::from_slice(&observation(&m.id, 8000, now() + 3600))?;
        sample["windows"][&m.id]["grant"] = json!({
            "scope_sha256":"1".repeat(64),"row_sha256":"2".repeat(64),"depleted":[]
        });
        Ok(Reading::Observed(serde_json::to_vec(&sample)?))
    })?;
    let pin = first["binding_sha256"].as_str().unwrap();
    assert_eq!(first["remaining_bps"], 8000);
    assert!(!first.to_string().contains("PRIVATE_"));
    let reviewed = |site| Options {
        expect: Some(pin.into()),
        ..grant(site)
    };
    assert!(check(reviewed(Grant::Openai), &path, |_, _| panic!()).is_err());
    for pointer in [
        "/sources/anthropic/grant",
        "/sources/anthropic/account",
        "/timezone",
    ] {
        fs::write(&profile, initial.to_string())?;
        let mut changed = initial.clone();
        *changed.pointer_mut(pointer).unwrap() = json!(if pointer == "/timezone" {
            "America/New_York"
        } else {
            "PRIVATE_CHANGED"
        });
        let stale = check(reviewed(Grant::Anthropic), &path, |_, _| {
            fs::write(&profile, changed.to_string())?;
            Ok(Reading::Inactive)
        });
        assert!(stale.is_err());
        let other = Mapping::load(&path, &grant(Grant::Anthropic))?;
        assert_ne!(other.binding_sha256, pin);
        let ledger = Ledger::load(&path.with_file_name(".spool"))?;
        assert!(ledger.failures.is_empty());
        let report = other.report(&ledger, "ready");
        assert!(report["remaining_bps"].is_null() && report["observed_at"].is_null());
        assert_eq!(report["next_at"], 0);
    }
    Ok(())
}

#[test]
fn inactive_is_scoped_throttled_and_cleared_on_replacement() -> Result<()> {
    let (_tmp, path) = grant_fixture();
    let options = || grant(Grant::Openai);
    let row = check(options(), &path, |_, _| Ok(Reading::Inactive))?;
    assert_eq!(row["status"], "inactive");
    assert_eq!(row["available"], false);
    assert!(row["remaining_bps"].is_null() && row["reset_at"].is_null());
    let rejected = check(grant(Grant::Anthropic), &path, |_, _| {
        anyhow::bail!("bad table")
    })?;
    assert_eq!(rejected["status"], "unavailable");
    let pin = row["binding_sha256"].as_str().unwrap();
    let cached = check(
        Options {
            if_due: true,
            expect: Some(pin.into()),
            ..options()
        },
        &path,
        |_, _| panic!(),
    )?;
    assert_eq!(cached["status"], "not_due");
    let mapping = Mapping::load(&path, &options())?;
    let mut ledger = Ledger::load(&path.with_file_name(".spool"))?;
    let view = ledger.balances(&mapping.pool, now());
    assert_eq!(view["other"]["grant_check"]["status"], "inactive");
    assert_eq!(view["other"]["error"], "no eligible grant");
    let due = view["other"]["unavailable_at"].as_u64().unwrap() + 120;
    assert_eq!(
        ledger.balances(&mapping.pool, due)["other"]["error"],
        "grant check due"
    );
    assert_eq!(view["other"]["grant_check"]["binding_sha256"], pin);
    assert_eq!(
        view["other"]["grant_check"]["checked_at"],
        view["other"]["unavailable_at"]
    );
    assert_eq!(view["custom"]["grant_check"]["status"], "unavailable");
    assert!(!serde_json::to_string(&ledger)?.contains("PRIVATE_"));
    ledger.clear_window("other");
    assert!(!ledger.grant_checks.contains_key("other"));
    assert!(ledger.grant_checks.contains_key("custom"));
    Ok(())
}

#[test]
fn a_positive_unscoped_percentage_cannot_impersonate_a_grant() -> Result<()> {
    let (_tmp, path) = grant_fixture();
    let row = check(grant(Grant::Openai), &path, |m, _| {
        Ok(Reading::Observed(observation(&m.id, 9500, now() + 3600)))
    })?;
    assert_eq!(row["status"], "unavailable");
    assert_eq!(row["available"], false);
    assert!(row["remaining_bps"].is_null());
    Ok(())
}

#[cfg(unix)]
#[test]
fn native_tables_preserve_the_normalizers_scope_and_row_proofs() -> Result<()> {
    let (tmp, path) = grant_fixture();
    for (source, rows) in [
        (
            Grant::Anthropic,
            json!([[
                "PRIVATE_LABEL",
                "$12 of $24",
                "API",
                "Jan 1, 2099",
                "Jan 1, 2020"
            ]]),
        ),
        (
            Grant::Openai,
            json!([["Jan 1, 2020", "Active", "$12 / $24", "Jan 1, 2099"]]),
        ),
    ] {
        let report = check(grant(source), &path, |m, _| {
            let result = normalize(tmp.path(), m, &serde_json::to_vec(&rows)?)?;
            let Reading::Observed(ref data) = result else {
                panic!("expected positive credit")
            };
            let decoded: Value = serde_json::from_slice(data)?;
            let proof = &decoded["windows"][&m.id]["grant"];
            for field in ["row_sha256", "scope_sha256"] {
                assert_eq!(proof[field].as_str().unwrap().len(), 64);
            }
            assert!(!decoded.to_string().contains("PRIVATE_"));
            Ok(result)
        })?;
        assert_eq!(report["status"], "observed");
        assert_eq!(report["remaining_bps"], 5000);
    }
    let openai = Mapping::load(&path, &grant(Grant::Openai))?;
    assert!(matches!(
        normalize(
            tmp.path(),
            &openai,
            br#"[["Jan 1, 2020","Inactive","$0 / $24","-"]]"#
        )?,
        Reading::Inactive
    ));
    assert!(normalize(tmp.path(), &openai, br#"[["garbled"]]"#).is_err());
    assert!(normalize(tmp.path(), &openai, b"null").is_err());
    Ok(())
}
