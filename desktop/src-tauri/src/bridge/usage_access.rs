//! Keep permission setup outside the reader and every supervisor loop.
use super::{Result, Value, digest, ensure};
use serde::{Deserialize, Serialize};

const REVIEW: &str = "Check Mac access again for the selected factory.";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Access {
    version: u8,
    pool_sha256: String,
    accessibility: bool,
    chrome: String,
}

pub(super) fn check(
    pool: &str,
    request: Option<&str>,
    call: impl FnOnce(&[&str]) -> Result<Value>,
) -> Result<Value> {
    ensure!(digest(pool), REVIEW);
    let mut args = vec!["browser", "access", "--expect-pool", pool];
    if let Some(action) = request {
        ensure!(matches!(action, "accessibility" | "automation"), REVIEW);
        args.extend(["--request", action]);
    }
    let raw = call(&args).map_err(|_| anyhow::anyhow!(REVIEW))?;
    let state: Access = serde_json::from_value(raw).map_err(|_| anyhow::anyhow!(REVIEW))?;
    ensure!(
        state.version == 1
            && state.pool_sha256 == pool
            && matches!(
                state.chrome.as_str(),
                "allowed" | "prompt" | "denied" | "closed" | "ambiguous" | "unavailable"
            ),
        REVIEW
    );
    Ok(serde_json::to_value(state)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn inspection_never_requests_or_reads_chrome() -> Result<()> {
        let pool = "2".repeat(64);
        let row = json!({"version":1,"pool_sha256":pool,"accessibility":true,"chrome":"prompt"});
        let out = check(&pool, None, |args| {
            assert_eq!(args, ["browser", "access", "--expect-pool", &pool]);
            Ok(row.clone())
        })?;
        assert_eq!(out, row);
        for action in ["accessibility", "automation"] {
            check(&pool, Some(action), |args| {
                assert_eq!(
                    args,
                    [
                        "browser",
                        "access",
                        "--expect-pool",
                        &pool,
                        "--request",
                        action
                    ]
                );
                Ok(row.clone())
            })?;
        }
        Ok(())
    }

    #[test]
    fn setup_is_limited_to_fixed_actions_and_matching_reports() {
        let pool = "2".repeat(64);
        for (pin, action) in [
            ("bad", None),
            (pool.as_str(), Some("--open-usage")),
            (&pool, Some("usage")),
        ] {
            assert!(check(pin, action, |_| panic!("unexpected access request")).is_err());
        }
        for (key, value) in [
            ("pool_sha256", json!("b".repeat(64))),
            ("chrome", json!("connected")),
            ("version", json!(2)),
            ("private", json!("secret")),
        ] {
            let mut row =
                json!({"version":1,"pool_sha256":pool,"accessibility":true,"chrome":"allowed"});
            row[key] = value;
            assert_eq!(
                check(&pool, None, |_| Ok(row)).unwrap_err().to_string(),
                REVIEW
            );
        }
    }
}
