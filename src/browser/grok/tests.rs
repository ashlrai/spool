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
        Ok(observation(&m.id, 0, reset))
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
                Ok(observation(&m.id, 9900, now() + 86400))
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
        let first = check(refresh(), &path, |m, _| Ok(observation(&m.id, 9900, reset)))?;
        assert_eq!(first["remaining_bps"], 9900);
        let result = check(
            Options {
                open_usage: true,
                ..refresh()
            },
            &path,
            |_, open| {
                assert!(open);
                bad.context("missing account")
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
                Some(&sample)
            )?);
            if succeed {
                Ok(observation(&m.id, 9000, reset))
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
