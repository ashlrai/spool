//! One explicit Slack operation at a time. Read cursors stay in the CLI.
//! Only an interactive review can expose a private destination or sender.
use super::*;
use crate::engine::slack as wire;
#[path = "slack_review.rs"]
mod send;
pub(super) use send::{Approval, confirm, review};

// A single-use fingerprint of the private review, cleared on workspace or
// access changes. No body, service identity or permanent approval is saved.
pub(super) type Gate = super::Gate<Option<[u8; 32]>>;

fn validate(pool: &str, id: &str) -> Result<()> {
    ensure!(digest(pool), "Invalid team pool");
    ensure!(wire::local(id), "Invalid delivery ID");
    Ok(())
}

fn status(
    pool: &str,
    call: &mut (impl FnMut(&[&str]) -> Result<Value> + ?Sized),
) -> Result<Value, &'static str> {
    let row = call(&["bus", "--expect-pool", pool, "status"]).map_err(|_| "local_hold")?;
    if row["version"] != 1
        || row["pool_sha256"] != pool
        || row["enabled"] != true
        || row["share_all"] != true
    {
        return Err("pool_changed");
    }
    Ok(row)
}

fn failure(state: &str) -> Value {
    json!({"state":state})
}

fn root_agent<'a>(current: &'a Value, id: &str) -> Option<&'a str> {
    let mut matches = current["deliveries"]
        .as_array()?
        .iter()
        .filter(|d| d["id"] == id);
    let row = matches.next()?;
    if matches.next().is_some()
        || row["transport"] != "slack"
        || !row["thread_root"].is_null()
        || !matches!(row["state"].as_str(), Some("delivered" | "acknowledged"))
    {
        return None;
    }
    row["agent"]
        .as_str()
        .filter(|a| wire::local(a) && !matches!(*a, "leader" | "operator"))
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
                | "sender_unbound"
                | "channel_not_approved"
                | "pool_changed"
                | "invalid_paths"
                | "local_hold"
                | "page_changed"
                | "mailbox_full"
                | "changed_body"
                | "preview_changed"
                | "message_too_long"
                | "hidden_sign"
                | "different_sender"
                | "different_sender_or_time"
                | "clock_mismatch"
                | "unavailable"
        )
    {
        failure(state)
    } else {
        failure("unavailable")
    }
}

pub(super) fn replies(
    gate: &Gate,
    pool: &str,
    id: &str,
    mut call: impl FnMut(&[&str]) -> Result<Value>,
) -> Result<Value> {
    validate(pool, id)?;
    // The CLI stores the position with its verified receipt. Only one local
    // check may be in flight. Other processes race through the CLI's CAS.
    let Ok(_reader) = gate.try_lock() else {
        return Ok(failure("busy"));
    };
    let current = match status(pool, &mut call) {
        Ok(s) => s,
        Err(code) => return Ok(failure(code)),
    };
    let Some(agent) = root_agent(&current, id) else {
        return Ok(failure("local_hold"));
    };

    let args = ["bus", "--expect-pool", pool, "slack", "--id", id, "replies"];
    // The renderer cannot select or rewind a service cursor. It sees only
    // validated counts and whether another explicit read can advance.
    let Ok(row) = call(&args) else {
        return Ok(failure("unavailable"));
    };
    if row["state"] == "reconcile_required" && row["check_local_receipt"] == true {
        if let Some(held) = row["id"].as_str().filter(|s| wire::local(s) && *s != id)
            && let Ok(fresh) = status(pool, &mut call)
            && root_agent(&fresh, id) == Some(agent)
            && fresh["deliveries"].as_array().is_some_and(|ds| {
                ds.iter().any(|d| {
                    d["id"] == held
                        && d["agent"] == agent
                        && d["transport"] == "slack"
                        && d["thread_root"] == id
                        && d["state"] == "submitted"
                })
            })
        {
            return Ok(json!({"state":"reconcile_required","id":held,"check_local_receipt":true}));
        }
        return Ok(failure("local_hold"));
    }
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
        Some(Value::String(s)) => wire::timestamp(s),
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
        json!({"version":1,"pool_sha256":hash,"enabled":true,"share_all":true,"deliveries":[
            {"id":"one","agent":"room","transport":"slack","state":"delivered","replies":0},
            {"id":"two","agent":"room","transport":"slack","state":"acknowledged"},
            {"id":"three","agent":"room","transport":"slack","state":"submitted"},
            {"id":"four","transport":"imessage","state":"delivered"},
            {"id":"child","agent":"room","transport":"slack","state":"delivered","thread_root":"one"},
            {"id":"other","agent":"stranger","transport":"slack","state":"submitted","thread_root":"one"}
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
        for op in [
            request,
            json!({"op":"slackReview","poolSha256":hash,"id":"one"}),
            json!({"op":"slackConfirm","poolSha256":hash,"id":"one","expect":hash,"sender":"U12345678"}),
        ] {
            assert!(
                app.handle(&ws.token, serde_json::from_value(op.clone())?)
                    .is_err()
            );
            for key in [
                "body",
                "title",
                "agent",
                "text",
                "target",
                "workspace",
                "auto",
                "approved",
                "token",
                "action",
                "command",
                "thread",
            ] {
                let mut spoof = op.clone();
                spoof[key] = json!("private");
                assert!(serde_json::from_value::<Request>(spoof).is_err());
            }
        }
        assert!(
            serde_json::from_value::<Request>(json!({"op":"slackConfirm","poolSha256":hash,
            "id":"one","expect":hash,"sender":"U12345678","timestamp":null}))
            .is_err()
        );
        let pages = Gate::default();
        for id in ["-flag", "_", "abc,def", "../foo", &"z".repeat(65)] {
            assert!(replies(&pages, &hash, id, |_| panic!()).is_err());
        }
        assert!(replies(&pages, "bad", "one", |_| panic!()).is_err());
        Ok(())
    }

    #[test]
    fn each_page_requires_the_same_shared_delivered_thread() -> Result<()> {
        let hash = "a".repeat(64);
        let pages = Gate::default();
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
        let _active = pages.try_lock().unwrap();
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
            replies(&Gate::default(), &hash, "one", |args| {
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
    fn an_ambiguous_echo_points_only_to_a_current_local_thread_reply() -> Result<()> {
        let hash = "c".repeat(64);
        let read = |held: &str, root: &str, state: &str, share: bool| {
            let mut reads = 0;
            replies(&Gate::default(), &hash, "one", |args| {
                if args.last() == Some(&"status") {
                    let mut current = status(&hash);
                    if reads > 0 {
                        current["share_all"] = json!(share);
                        current["deliveries"][2]["thread_root"] = json!(root);
                        current["deliveries"][2]["state"] = json!(state);
                    }
                    reads += 1;
                    return Ok(current);
                }
                Ok(
                    json!({"state":"reconcile_required","check_local_receipt":true,"id":held,
                    "body":"private","sender":"U12345678","after":"private"}),
                )
            })
        };
        assert_eq!(
            read("three", "one", "submitted", true)?,
            json!({"state":"reconcile_required","id":"three","check_local_receipt":true})
        );
        for result in [
            read("spoof", "one", "submitted", true)?,
            read("other", "one", "submitted", true)?,
            read("three", "two", "submitted", true)?,
            read("three", "one", "delivered", true)?,
            read("three", "one", "submitted", false)?,
        ] {
            assert_eq!(result, failure("local_hold"));
        }
        Ok(())
    }

    #[test]
    fn errors_project_only_allowed_states() -> Result<()> {
        let hash = "c".repeat(64);
        let pages = Gate::default();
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
