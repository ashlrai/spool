//! One explicit read of an already delivered thread. Neither the webview nor
//! durable desktop preferences receive a service ID or pagination cursor.
use super::*;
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
                | "page_changed"
                | "mailbox_full"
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
    gate: &Mutex<()>,
    pool: &str,
    id: &str,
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
    // The CLI stores the position with its verified receipt. Only one local
    // check may be in flight. Other processes race through the CLI's CAS.
    let Ok(_reader) = gate.try_lock() else {
        return Ok(failure("busy"));
    };
    let Ok(status) = call(&["bus", "--expect-pool", pool, "status"]) else {
        return Ok(failure("local_hold"));
    };
    if status["pool_sha256"] != pool || status["enabled"] != true || status["share_all"] != true {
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
        return Ok(failure("local_hold"));
    }

    let args = ["bus", "--expect-pool", pool, "slack", "--id", id, "replies"];
    // The renderer cannot select or rewind a service cursor. It sees only
    // validated counts and whether another explicit read can advance.
    let Ok(row) = call(&args) else {
        return Ok(failure("unavailable"));
    };
    if row["state"] != "checked" {
        return Ok(hold(&row));
    }
    let (Some(matched @ 0..=15), Some(imported), Some(more)) = (
        row["matched"].as_u64(),
        row["imported"].as_u64(),
        row["more"].as_bool(),
    ) else {
        return Ok(failure("invalid_receipt"));
    };
    let valid_position = match row.get("after") {
        Some(Value::Null) => matched == 0,
        Some(Value::String(s)) => timestamp(s).is_some(),
        _ => false,
    };
    if !valid_position || imported > matched || (more && matched == 0) || row["replay"] != false {
        return Ok(failure("invalid_receipt"));
    }
    Ok(json!({"state":"checked","matched":matched,"imported":imported,"more":more}))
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
            "next",
            "replay",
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
            assert!(replies(&pages, &hash, id, |_| panic!()).is_err());
        }
        assert!(replies(&pages, "bad", "one", |_| panic!()).is_err());
        Ok(())
    }

    #[test]
    fn each_page_requires_the_same_shared_delivered_thread() -> Result<()> {
        let hash = "a".repeat(64);
        let pages = Mutex::default();
        for id in ["three", "four", "child", "missing"] {
            let row = replies(&pages, &hash, id, |args| {
                assert_eq!(args, ["bus", "--expect-pool", &hash, "status"]);
                Ok(status(&hash))
            })?;
            assert_eq!(row["state"], "local_hold");
        }
        let mut hidden = status(&hash);
        hidden["share_all"] = json!(false);
        for offline in [hidden, status("another-pool")] {
            let out = replies(&pages, &hash, "one", |args| {
                assert_eq!(args.last(), Some(&"status"));
                Ok(offline.clone())
            })?;
            assert_eq!(out["state"], "pool_changed");
        }
        let _active = pages.lock().unwrap();
        assert_eq!(
            replies(&pages, &hash, "one", |_| panic!())?["state"],
            "busy"
        );
        Ok(())
    }

    #[test]
    fn each_click_reads_one_incremental_page_and_never_forwards_slack_data() -> Result<()> {
        let hash = "b".repeat(64);
        let read = |result: Value| {
            // A fresh bridge must also continue from the saved position.
            replies(&Mutex::new(()), &hash, "one", |args| {
                if args.last() == Some(&"status") {
                    return Ok(status(&hash));
                }
                assert_eq!(
                    args,
                    [
                        "bus",
                        "--expect-pool",
                        &hash,
                        "slack",
                        "--id",
                        "one",
                        "replies"
                    ]
                );
                Ok(result.clone())
            })
        };
        let page = json!({"state":"checked","matched":14,"imported":8,"replay":false,"more":true,
            "after":"1800000000.000100","destination":"private","body":"private"});
        assert_eq!(
            read(page.clone())?,
            json!({"state":"checked","matched":14,"imported":8,"more":true})
        );
        for (key, value) in [
            ("matched", json!(16)),
            ("matched", json!(0)),
            ("imported", json!(15)),
            ("imported", json!(-1)),
            ("imported", Value::Null),
            ("more", json!(1)),
            ("replay", json!(true)),
            ("replay", Value::Null),
            ("after", json!("malformed")),
            ("after", Value::Null),
        ] {
            let mut invalid = page.clone();
            invalid[key] = value;
            assert_eq!(read(invalid)?["state"], "invalid_receipt");
        }
        for hold in ["rate_limited", "mailbox_full", "page_changed"] {
            let row = json!({"state":hold,"check_local_receipt":true,"details":"private"});
            assert_eq!(read(row)?, failure(hold));
        }
        for cursor in [Value::Null, json!("1800000001.000003")] {
            let empty = json!({"state":"checked","matched":0,"imported":0,"replay":false,"more":false,"after":cursor});
            assert_eq!(
                read(empty)?,
                json!({"state":"checked","matched":0,"imported":0,"more":false})
            );
        }
        Ok(())
    }

    #[test]
    fn errors_project_only_allowed_states() -> Result<()> {
        let hash = "c".repeat(64);
        let pages = Mutex::default();
        for state in ["missing_oauth", "invalid_auth", "private-diagnostics"] {
            let out = replies(&pages, &hash, "two", |args| {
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
        let out = replies(&pages, &hash, "one", |args| {
            if args.last() == Some(&"status") {
                return Ok(status(&hash));
            }
            bail!("private")
        })?;
        assert_eq!(out, failure("unavailable"));
        Ok(())
    }
}
