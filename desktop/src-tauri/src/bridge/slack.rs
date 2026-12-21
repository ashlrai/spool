//! One explicit read of an already delivered thread. Neither the webview nor
//! durable desktop preferences receive a service ID or pagination cursor.
use super::*;
use std::collections::HashMap;

pub(super) type Pages = HashMap<(String, String), String>;

fn timestamp(s: &str) -> Option<(u64, u32)> {
    let (seconds, micros) = s.split_once('.')?;
    if !(10..=12).contains(&seconds.len())
        || seconds.starts_with('0')
        || micros.len() != 6
        || !seconds
            .bytes()
            .chain(micros.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    Some((seconds.parse().ok()?, micros.parse().ok()?))
}

fn failure(state: &str) -> Value {
    json!({"state":state})
}

fn hold(row: &Value) -> Value {
    let state = row["state"].as_str().unwrap_or_default();
    if row["check_local_receipt"] == true
        && matches!(
            state,
            "invalid_receipt"
                | "missing_oauth"
                | "rate_limited"
                | "service_unavailable"
                | "not_in_channel"
                | "channel_not_found"
                | "missing_scope"
                | "invalid_auth"
                | "token_revoked"
                | "ratelimited"
                | "service_declined"
                | "different_workspace"
                | "unknown_sender"
                | "channel_not_approved"
                | "pool_changed"
                | "invalid_paths"
                | "local_hold"
                | "changed_body"
                | "preview_changed"
                | "message_too_long"
                | "different_sender"
                | "different_sender_or_time"
                | "unavailable"
        )
    {
        failure(state)
    } else {
        failure("unavailable")
    }
}

pub(super) fn replies(
    pages: &Mutex<Pages>,
    pool: &str,
    id: &str,
    next: bool,
    mut call: impl FnMut(&[&str]) -> Result<Value>,
) -> Result<Value> {
    ensure!(
        pool.len() == 64
            && pool
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
        "Invalid team pool"
    );
    ensure!(
        id.len() <= 64
            && id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
            && identifier(id).is_ok(),
        "Invalid delivery ID"
    );
    // Serialize successive reads. A second click cannot race the stored cursor.
    let Ok(mut pages) = pages.try_lock() else {
        return Ok(failure("busy"));
    };
    let key = (pool.to_owned(), id.to_owned());
    let Ok(status) = call(&["bus", "--expect-pool", pool, "status"]) else {
        return Ok(failure("local_hold"));
    };
    if status["pool_sha256"] != pool || status["enabled"] != true || status["share_all"] != true {
        pages.clear();
        return Ok(failure("pool_changed"));
    }
    let delivered = status["deliveries"].as_array().is_some_and(|ds| {
        ds.iter().any(|d| {
            d["id"] == id
                && d["transport"] == "slack"
                && d["thread_root"].is_null()
                && matches!(d["state"].as_str(), Some("delivered" | "acknowledged"))
        })
    });
    if !delivered {
        pages.remove(&key);
        return Ok(failure("local_hold"));
    }

    let mut args = vec!["bus", "--expect-pool", pool, "slack", "--id", id, "replies"];
    let previous = if next {
        let Some(after) = pages.get(&key) else {
            return Ok(failure("restart_page"));
        };
        args.extend(["--after", after]);
        timestamp(after)
    } else {
        pages.remove(&key);
        None
    };
    // Never forward engine diagnostics, destinations, reply bodies or arbitrary
    // provider strings. A failed page leaves the previous cursor available.
    let Ok(row) = call(&args) else {
        return Ok(failure("unavailable"));
    };
    if row["state"] != "checked" {
        return Ok(hold(&row));
    }
    let (Some(matched @ 0..=15), Some(more)) = (row["matched"].as_u64(), row["more"].as_bool())
    else {
        return Ok(failure("invalid_receipt"));
    };
    let after = match row.get("after") {
        Some(Value::Null) if matched == 0 && !more && previous.is_none() => None,
        Some(Value::String(s))
            if matched == 0 && !more && previous.is_some() && timestamp(s) == previous =>
        {
            None
        }
        Some(Value::String(s)) if matched > 0 && timestamp(s) > previous => Some(s),
        _ => return Ok(failure("invalid_receipt")),
    };
    if let Some(after) = after.filter(|_| more) {
        pages.insert(key, after.to_owned());
    } else {
        pages.remove(&key);
    }
    Ok(json!({"state":"checked", "matched":matched, "more":more}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(hash: &str) -> Value {
        json!({"pool_sha256":hash,"enabled":true,"share_all":true,"deliveries":[
            {"id":"one","transport":"slack","state":"delivered","replies":0},
            {"id":"two","transport":"slack","state":"acknowledged"},
            {"id":"three","transport":"slack","state":"submitted"},
            {"id":"four","transport":"imessage","state":"delivered"},
            {"id":"child","transport":"slack","state":"delivered","thread_root":"one"}
        ]})
    }

    #[test]
    fn rejects_new_destinations_cursors_and_untrusted_callers() -> Result<()> {
        let hash = "b".repeat(64);
        let request = json!({"op":"slackReplies","poolSha256":hash,"id":"one"});
        for key in [
            "body",
            "token",
            "target",
            "workspace",
            "after",
            "action",
            "command",
        ] {
            let mut spoof = request.clone();
            spoof[key] = json!("private");
            assert!(serde_json::from_value::<Request>(spoof).is_err());
        }
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("pool.json");
        std::fs::write(&path, b"{}")?;
        let ws = Workspace::open(&path)?;
        let app = Bridge::new(
            Engine(PathBuf::from("must-not-start")),
            dir.path().into(),
            path,
        );
        app.current()?.pool = Some(ws.clone());
        assert!(
            app.handle(&ws.token, serde_json::from_value(request)?)
                .is_err()
        );
        let pages = Mutex::default();
        for id in ["-flag", "_", "abc,def", "../foo", &"z".repeat(65)] {
            assert!(replies(&pages, &hash, id, false, |_| panic!()).is_err());
        }
        assert!(replies(&pages, "bad", "one", false, |_| panic!()).is_err());
        Ok(())
    }

    #[test]
    fn each_page_requires_the_same_shared_delivered_thread() -> Result<()> {
        let hash = "a".repeat(64);
        let pages = Mutex::default();
        for id in ["three", "four", "child", "missing"] {
            let row = replies(&pages, &hash, id, false, |args| {
                assert_eq!(args, ["bus", "--expect-pool", &hash, "status"]);
                Ok(status(&hash))
            })?;
            assert_eq!(row["state"], "local_hold");
        }
        let mut hidden = status(&hash);
        hidden["share_all"] = json!(false);
        for offline in [hidden, status("another-pool")] {
            let out = replies(&pages, &hash, "one", false, |args| {
                assert_eq!(args.last(), Some(&"status"));
                Ok(offline.clone())
            })?;
            assert_eq!(out["state"], "pool_changed");
        }
        let _active = pages.lock().unwrap();
        assert_eq!(
            replies(&pages, &hash, "one", false, |_| panic!())?["state"],
            "busy"
        );
        Ok(())
    }

    #[test]
    fn cursor_stays_native_and_retries_keep_the_last_approved_page() -> Result<()> {
        let hash = "b".repeat(64);
        let pages = Mutex::default();
        let stamp = "1800000000.000100";
        let read = |next: bool, result: Value| {
            replies(&pages, &hash, "one", next, |args| {
                if args.last() == Some(&"status") {
                    return Ok(status(&hash));
                }
                let mut expected = vec![
                    "bus",
                    "--expect-pool",
                    &hash,
                    "slack",
                    "--id",
                    "one",
                    "replies",
                ];
                if next {
                    expected.extend(["--after", stamp])
                }
                assert_eq!(args, expected);
                Ok(result.clone())
            })
        };
        let page = json!({"state":"checked","matched":14,"more":true,"after":stamp,"destination":"private","body":"private"});
        assert_eq!(
            read(false, page.clone())?,
            json!({"state":"checked","matched":14,"more":true})
        );
        let other = replies(&pages, &hash, "two", true, |args| {
            assert_eq!(args.last(), Some(&"status"));
            Ok(status(&hash))
        })?;
        assert_eq!(other["state"], "restart_page");
        for invalid in [
            page,
            json!({"state":"checked","matched":3,"more":true,"after":"malformed"}),
            json!({"state":"checked","matched":16,"more":true,"after":"1800000001.000001"}),
            json!({"state":"checked","matched":0,"more":true,"after":stamp}),
            json!({"state":"checked","matched":2,"more":false,"after":stamp}),
            json!({"state":"checked","matched":1,"more":true,"after":null}),
        ] {
            assert_eq!(read(true, invalid)?["state"], "invalid_receipt");
        }
        let hold = json!({"state":"rate_limited","check_local_receipt":true,"text":"private"});
        assert_eq!(read(true, hold)?, json!({"state":"rate_limited"}));
        assert_eq!(
            read(
                true,
                json!({"state":"checked","matched":2,"more":false,"after":"1800000000.000101"})
            )?,
            json!({"state":"checked","matched":2,"more":false})
        );
        assert_eq!(read(true, Value::Null)?["state"], "restart_page");
        Ok(())
    }

    #[test]
    fn errors_project_only_allowed_states() -> Result<()> {
        let hash = "c".repeat(64);
        let pages = Mutex::default();
        for state in ["missing_oauth", "invalid_auth", "private-diagnostics"] {
            let out = replies(&pages, &hash, "two", false, |args| {
                if args.last() == Some(&"status") {
                    return Ok(status(&hash));
                }
                Ok(json!({"state":state,"check_local_receipt":true,"error":"private"}))
            })?;
            assert_eq!(
                out,
                failure(if state.starts_with("private") {
                    "unavailable"
                } else {
                    state
                })
            );
        }
        let out = replies(&pages, &hash, "one", false, |args| {
            if args.last() == Some(&"status") {
                return Ok(status(&hash));
            }
            bail!("private")
        })?;
        assert_eq!(out, failure("unavailable"));
        Ok(())
    }
}
