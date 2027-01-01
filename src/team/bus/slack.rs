//! The local delivery ledger owns the only claim. This entry point launches
//! one isolated adapter and never interprets a hold as permission to retry.
use super::{Pool, Team, delivery, key, load, now};
use crate::transport;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{env, path::Path, process::Stdio};

const SCRIPT: &str = concat!(
    "import sys\nif sys.version_info < (3, 9): sys.exit(2)\n",
    include_str!("../../../adapters/slack_bus.py")
);
const TOKEN: &str = "SPOOL_SLACK_TOKEN";

#[derive(clap::Args)]
#[command(
    after_help = "Pin the pool before selecting Slack, for example\n  spool --pool PATH bus --expect-pool SHA slack --id LOCAL_ID check\nOnly SPOOL_SLACK_TOKEN authorizes Slack access. For a submitted message use check --pending and reconcile with the exact timestamp. Never post a held message again."
)]
pub struct Options {
    /// Local operator message ID. The route and body come from its pinned record.
    #[arg(long)]
    id: String,
    #[command(subcommand)]
    action: Action,
}

#[derive(clap::Subcommand)]
enum Action {
    /// Verify the account and channel for a message before any submission.
    Check {
        /// Check the original sender for a submitted attempt. Does not post.
        #[arg(long)]
        pending: bool,
        /// Also include private, human-readable Slack names when available.
        #[arg(long)]
        labels: bool,
    },
    /// Claim and submit the exact reviewed message once.
    Post(Review),
    /// Confirm an unresolved post by reading its precise service timestamp.
    Reconcile {
        #[command(flatten)]
        review: Review,
        #[arg(long)]
        timestamp: String,
    },
    /// Read one page after the last committed reply, including after restart.
    Replies {
        /// Replay one page after this exact timestamp, preserving the saved position.
        #[arg(long)]
        after: Option<String>,
        /// Replay the first page without moving the saved position.
        #[arg(long, conflicts_with = "after")]
        replay: bool,
    },
}

#[derive(clap::Args)]
struct Review {
    /// Slack member ID returned by check.
    #[arg(long)]
    sender: String,
    /// Digest of the operator-reviewed bus preview.
    #[arg(long)]
    expect: String,
}

fn timestamp(s: &str) -> bool {
    delivery::remote_id("slack", s)
}

// Canonical timestamps have no leading zero and exactly six fractional
// digits. Compare without floating-point rounding. No cursor sorts first.
fn order(s: Option<&str>) -> Option<(usize, &str)> {
    s.map(|s| (s.len(), s))
}

impl Action {
    fn args(&self) -> Result<Vec<&str>> {
        let (mut argv, review) = match self {
            Self::Check { pending, labels } => {
                let mut args = vec!["check"];
                if *pending {
                    args.push("--pending");
                }
                if *labels {
                    args.push("--labels");
                }
                return Ok(args);
            }
            Self::Replies { after, replay } => {
                let mut args = vec!["replies"];
                if *replay {
                    args.push("--replay");
                }
                if let Some(after) = after {
                    ensure!(
                        timestamp(after),
                        "invalid Slack cursor; copy the exact after value from a prior replies receipt, such as 1800000000.000100"
                    );
                    args.extend(["--after", after]);
                }
                return Ok(args);
            }
            Self::Post(review) => (vec!["post"], review),
            Self::Reconcile {
                timestamp: ts,
                review,
            } => {
                ensure!(
                    timestamp(ts),
                    "invalid Slack timestamp; copy the message link, take the digits after p and put a dot before the last six digits, such as 1800000000.000100"
                );
                (vec!["reconcile", "--timestamp", ts], review)
            }
        };
        ensure!(
            delivery::slack(&review.sender, b"UW"),
            "invalid Slack sender; copy sender from the connected receipt of bus --expect-pool SHA slack --id LOCAL_ID check"
        );
        ensure!(
            delivery::digest_ok(&review.expect),
            "invalid Slack preview digest; copy expect from bus preview --id LOCAL_ID"
        );
        argv.extend(["--sender", &review.sender, "--expect", &review.expect]);
        Ok(argv)
    }
}

/// What a person does about a state in which nothing more happened. A program gets only
/// the state.
pub(crate) fn next(state: &str) -> &'static str {
    match state {
        "missing_oauth" => {
            "Put the token of your Slack app into SPOOL_SLACK_TOKEN and run it again."
        }
        "invalid_token" => {
            "SPOOL_SLACK_TOKEN is not a usable Slack token. Copy it from your Slack app again."
        }
        "invalid_auth" | "token_revoked" => {
            "Slack does not take the token in SPOOL_SLACK_TOKEN. Copy it from your Slack app again."
        }
        "missing_scope" => "Your Slack app needs more scopes. `spool docs bus` has the list.",
        "not_in_channel" | "channel_not_found" => {
            "Add your Slack app to the channel. If it is there, the IDs you bound are of another one."
        }
        "channel_not_approved" => {
            "Your Slack app has to be in the channel, and the channel has to belong to your workspace alone."
        }
        "different_workspace" => "The token is for another workspace than the one you bound.",
        "different_sender" => "Another account of Slack began this message. Use its token.",
        "sender_unbound" => "Another program began this message, so only that can confirm it.",
        "clock_mismatch" => {
            "Set the clock of this computer. It differs from Slack's by over five seconds, now or when you wrote this. If it is right now, write the message again."
        }
        "hidden_sign" => {
            "This sign cannot be seen or changes how others look, so it does not go to Slack. Write the message again without it."
        }
        "message_too_long" => "Slack takes at most 4,000 characters. Write a shorter message.",
        "pool_changed" => "The pool changed since. `spool pool` prints its new Pool sha256.",
        "preview_changed" => "This is not what you saw. Look at it again with `spool bus preview`.",
        "changed_body" | "different_sender_or_time" => {
            "The message in Slack at that time is not this one. Check the timestamp in its link."
        }
        "rate_limited" | "ratelimited" => "Slack takes no more requests right now. Wait a minute.",
        "service_unavailable" => "Slack did not answer.",
        "service_declined" => "Slack refused this and gave no reason that Spool knows.",
        "local_hold" => {
            "Spool has no such message left to send. If you sent it before, look in the channel. If it is not there, write it again as a new one."
        }
        "page_changed" => "Another reader took these answers in meanwhile. Run it again.",
        "mailbox_full" => "The mailbox of your team has no room for these answers.",
        "reconcile_required" => {
            "One of the answers can be your own post without a receipt. Confirm that one first."
        }
        _ => "Nobody could confirm it.",
    }
}

fn hold(name: &str) -> Value {
    json!({"state": name, "check_local_receipt": true})
}

fn post_hold(preview: &Value, review: &Review) -> Option<Value> {
    if preview["expect"] != review.expect {
        Some(hold("preview_changed"))
    } else if preview["text"]
        .as_str()
        .is_some_and(|text| text.chars().count() > 4000)
    {
        Some(hold("message_too_long"))
    } else {
        None
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Hold {
    state: String,
    check_local_receipt: bool,
    id: Option<String>,
    sign: Option<String>,
    // What the adapter knows besides. None of it goes any further, because the state has its
    // own words.
    #[serde(rename = "retry_after_seconds")]
    _retry: Option<u64>,
    #[serde(rename = "service_time_skew_seconds")]
    _skew: Option<i64>,
    #[serde(rename = "cause")]
    _cause: Option<String>,
    #[serde(rename = "next")]
    _next: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
enum Receipt {
    Connected {
        sender: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        workspace_name: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        sender_name: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        channel_name: Option<String>,
    },
    Checked {
        matched: u8,
        imported: u8,
        replay: bool,
        more: bool,
        after: Value,
        // Answers that somebody wrote anew in Slack, and those among them that had gone further.
        #[serde(skip_serializing_if = "Option::is_none")]
        corrected: Option<u8>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        too_late: Vec<String>,
    },
}

fn delivered(pool: &Pool, state: &Path, scope: &str, id: &str) -> bool {
    load(pool, state).ok().flatten().is_some_and(|t| {
        t.pool_sha256 == scope
            && t.bus
                .deliveries
                .get(id)
                .is_some_and(|d| d.delivered.is_some())
    })
}

// Never pass through interpreter output, service errors or local message text.
fn accepted(
    pool: &Pool,
    state: &Path,
    opts: &Options,
    scope: &str,
    token: &str,
    result: transport::Output,
) -> Option<Value> {
    if result.code == Some(2) {
        let err = transport::object::<Hold>(&result.stdout)?;
        if err.state == "reconcile_required" {
            // Only a real unresolved local reply to this exact root may
            // appear in an error. Never echo arbitrary interpreter strings.
            let id = err.id?;
            if !err.check_local_receipt
                || !matches!(opts.action, Action::Replies { .. })
                || !key(&id)
            {
                return None;
            }
            let pending = delivery::pending(pool, state, &id).ok()?;
            if pending["pool_sha256"] != scope || pending["thread_root"] != opts.id {
                return None;
            }
            return Some(json!({"state":"reconcile_required","check_local_receipt":true,"id":id}));
        }
        if err.state == "hidden_sign" {
            // Its number and its name in Unicode, and nothing else that an adapter could say.
            let sign = err.sign.filter(|s| {
                let plain =
                    |b: u8| b.is_ascii_uppercase() || b.is_ascii_digit() || b"+- ".contains(&b);
                s.starts_with("U+") && s.len() <= 100 && s.bytes().all(plain)
            })?;
            let mut held = hold(&err.state);
            held["sign"] = json!(sign);
            return err.check_local_receipt.then_some(held);
        }
        return (err.check_local_receipt
            && err.id.is_none()
            && err.sign.is_none()
            && matches!(
                err.state.as_str(),
                "missing_oauth"
                    | "invalid_token"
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
                    | "mailbox_full"
                    | "page_changed"
                    | "changed_body"
                    | "preview_changed"
                    | "message_too_long"
                    | "different_sender"
                    | "different_sender_or_time"
                    | "clock_mismatch"
                    | "invalid_receipt"
                    | "unavailable"
            ))
        .then(|| hold(&err.state));
    }
    if !result.success {
        return None;
    }
    let receipt = transport::object::<Receipt>(&result.stdout)?;
    let valid = match (&opts.action, &receipt) {
        (
            Action::Check { labels, .. },
            Receipt::Connected {
                sender,
                workspace_name,
                sender_name,
                channel_name,
            },
        ) => {
            delivery::slack(sender, b"UW")
                && [workspace_name, sender_name, channel_name]
                    .into_iter()
                    .flatten()
                    .all(|s| {
                        *labels
                            && s.trim() == s
                            && s.chars().count() <= 80
                            && s.chars().any(char::is_alphanumeric)
                            && s.chars().all(|c| c.is_alphanumeric() || " ._-".contains(c))
                    })
        }
        (
            Action::Replies {
                after: prior,
                replay: requested,
            },
            Receipt::Checked {
                matched,
                imported,
                replay,
                after,
                more,
                corrected,
                too_late,
            },
        ) => {
            // A normal scan saves its position. Another scan may already have
            // moved it further, but it can never be behind this receipt.
            let next = order(after.as_str());
            let committed = delivered(pool, state, scope, &opts.id)
                && delivery::thread(pool, state, &opts.id).is_ok_and(|t| {
                    *replay
                        || (order(t["after"].as_str()) >= next
                            && (next.is_some() || t["after"].is_null()))
                });
            let team = load(pool, state).ok().flatten();
            let here = |id: &String| {
                let source = |t| delivery::confirmed_inbound(t, id).ok();
                (team.as_ref().and_then(source)).is_some_and(|(_, thread)| thread.local == opts.id)
            };
            let seen =
                usize::from(*imported) + usize::from(corrected.unwrap_or(0)) + too_late.len();
            if !committed
                || seen > usize::from(*matched)
                || !too_late.iter().all(here)
                || *replay != (*requested || prior.is_some())
            {
                false
            } else if *matched == 0 {
                !more
                    && (after.is_null() || after.as_str().is_some_and(timestamp))
                    && (!replay || *after == json!(prior))
            } else {
                *matched <= 15
                    && after.as_str().is_some_and(timestamp)
                    && next > order(prior.as_deref())
            }
        }
        _ => false,
    };
    let mut receipt = json!(receipt);
    let mut says = vec![];
    if receipt["corrected"].is_u64() {
        says.push("Somebody corrected an answer. It waits in your inbox again, with its new text.");
    }
    if receipt["too_late"].is_array() {
        says.push("Somebody corrected an answer that you had already answered or passed on. Your team keeps the old text, so read the new one in Slack.");
    }
    if !says.is_empty() {
        receipt["says"] = json!(says.join(" "));
    }
    (valid && !receipt.to_string().contains(token)).then_some(receipt)
}

fn invoke(
    path: &Path,
    scope: &str,
    id: &str,
    args: &[&str],
    token: &str,
) -> Option<transport::Output> {
    let exe = crate::upkeep::program().ok()?.canonicalize().ok()?;
    let script = transport::uncommented(&transport::with_runtime(SCRIPT));
    let mut cmd = transport::isolated_python(&script)?;
    cmd.arg("--spool")
        .arg(&exe)
        .arg("--pool")
        .arg(path)
        .args(["--expect-pool", scope, "--id", id])
        .args(args)
        .current_dir(exe.parent()?)
        .env(TOKEN, token)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // No caller stdin, no retries. The adapter passes only fixed local
    // operations to this same executable, without the OAuth environment.
    transport::run(cmd, &[], 90_000, 4096).ok()
}

pub(super) fn run(pool: &Pool, path: &Path, scope: Option<&str>, opts: Options) -> Result<Value> {
    let scope = scope.context(
        "Slack needs --expect-pool SHA between bus and slack; copy pool_sha256 from bus status",
    )?;
    ensure!(
        key(&opts.id),
        "invalid local message ID; copy id from bus status"
    );
    let args = opts.action.args()?;
    let state = path
        .parent()
        .context("missing pool directory")?
        .join(".spool");
    if !state.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Ok(hold("invalid_paths"));
    }
    let token = env::var(TOKEN).ok().map(|v| v.trim().to_owned());
    let malformed = token.as_deref().is_some_and(|v| {
        !v.is_empty() && (v.len() >= 2048 || v.bytes().any(|b| !b.is_ascii_graphic()))
    });
    let token = token.filter(|v| !v.is_empty() && !malformed);
    let unclaimed_only = matches!(
        opts.action,
        Action::Post(_) | Action::Check { pending: false, .. }
    );
    if token.is_none() && unclaimed_only {
        if load(pool, &state).ok().flatten().is_some_and(|t| {
            t.pool_sha256 == scope && t.bus.deliveries.contains_key(opts.id.as_str())
        }) {
            return Ok(hold("local_hold"));
        }
        if let Ok(preview) = delivery::preview(pool, &state, opts.id.clone())
            && let Action::Post(ref review) = opts.action
            && let Some(held) = post_hold(&preview, review)
        {
            return Ok(held);
        }
    }
    if token.is_none()
        && let Action::Reconcile {
            ref review,
            ref timestamp,
            ..
        } = opts.action
        && let Ok(pending) = delivery::pending(pool, &state, &opts.id)
    {
        if pending["sender_sha256"].as_str().is_none() {
            return Ok(hold("sender_unbound"));
        }
        if pending["expect"] != review.expect {
            return Ok(hold("preview_changed"));
        }
        if timestamp
            .split_once('.')
            .and_then(|(seconds, _)| seconds.parse::<u64>().ok())
            .zip(pending["service_time"].as_u64())
            .is_some_and(|(at, start)| at < start)
        {
            return Ok(hold("invalid_receipt"));
        }
    }
    if token.is_none()
        && matches!(
            opts.action,
            Action::Reconcile { .. } | Action::Check { pending: true, .. }
        )
        && delivered(pool, &state, scope, &opts.id)
    {
        return Ok(hold("local_hold"));
    }
    if token.is_none()
        && matches!(opts.action, Action::Replies { .. })
        && load(pool, &state).ok().flatten().is_some_and(|t| {
            t.pool_sha256 == scope
                && t.bus.deliveries.get(opts.id.as_str()).is_some_and(|d| {
                    d.delivered.is_none() || delivery::thread(pool, &state, &opts.id).is_err()
                })
        })
    {
        return Ok(hold("local_hold"));
    }
    let Some(token) = token else {
        let state = if malformed {
            "invalid_token"
        } else {
            "missing_oauth"
        };
        return Ok(hold(state));
    };
    // Its own time would come after that of the post.
    let ahead = |t: Team| {
        let m = t.messages.get(&opts.id);
        m.is_some_and(|m| m.at > now() + 5 && !t.bus.outgoing(&opts.id))
    };
    if unclaimed_only && load(pool, &state).ok().flatten().is_some_and(ahead) {
        return Ok(hold("clock_mismatch"));
    }
    // A claimed message can never be posted again, nor checked for a first
    // post. A pending check requires an unresolved attempt, and a reconcile
    // requires an attempt. Do not start an interpreter only to learn that
    // from the same ledger.
    let held = if unclaimed_only {
        match delivery::preview(pool, &state, opts.id.clone()) {
            Ok(preview) => {
                if let Action::Post(ref review) = opts.action
                    && let Some(held) = post_hold(&preview, review)
                {
                    return Ok(held);
                }
                false
            }
            Err(_) => true,
        }
    } else if let Action::Reconcile {
        review, timestamp, ..
    } = &opts.action
    {
        match delivery::pending(pool, &state, &opts.id) {
            Ok(pending) => {
                if pending["sender_sha256"].as_str().is_none() {
                    return Ok(hold("sender_unbound"));
                }
                if pending["expect"] != review.expect {
                    return Ok(hold("preview_changed"));
                }
                if timestamp
                    .split_once('.')
                    .and_then(|(seconds, _)| seconds.parse::<u64>().ok())
                    .zip(pending["service_time"].as_u64())
                    .is_some_and(|(at, start)| at < start)
                {
                    return Ok(hold("invalid_receipt"));
                }
                false
            }
            Err(_) => true,
        }
    } else if matches!(opts.action, Action::Check { pending: true, .. }) {
        match delivery::pending(pool, &state, &opts.id) {
            Ok(pending) => {
                if pending["sender_sha256"].as_str().is_none() {
                    return Ok(hold("sender_unbound"));
                }
                false
            }
            Err(_) => true,
        }
    } else if matches!(opts.action, Action::Replies { .. }) {
        !delivered(pool, &state, scope, &opts.id)
            || delivery::thread(pool, &state, &opts.id).is_err()
    } else {
        false
    };
    if held {
        return Ok(hold("local_hold"));
    }
    // The bridge calls this same binary several times. Keep idle software
    // replacement out of the interval between a claim and its receipt. A
    // local hold claims nothing, so it never waits for that lease.
    let _lease = crate::upkeep::using_tools(&state)?;
    let was_delivered =
        matches!(opts.action, Action::Reconcile { .. }) && delivered(pool, &state, scope, &opts.id);
    let result = invoke(path, scope, &opts.id, &args, &token)
        .and_then(|out| accepted(pool, &state, &opts, scope, &token, out))
        .unwrap_or_else(|| hold("unavailable"));
    // The ledger, not the adapter's output, proves a new delivery, even if the
    // adapter stops or reports unavailable after recording it.
    if result["state"] == "unavailable"
        && matches!(opts.action, Action::Post(_) | Action::Reconcile { .. })
        && !was_delivered
        && delivered(pool, &state, scope, &opts.id)
    {
        return Ok(json!({
            "state": "delivered",
            "version": 1,
            "pool_sha256": scope,
            "id": opts.id,
        }));
    }
    Ok(result)
}
