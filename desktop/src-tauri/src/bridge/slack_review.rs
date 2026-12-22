//! Only the engine supplies a destination and body. A review permits
//! one matching native confirmation in the current workspace.
use super::*;
use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
use sha2::{Digest, Sha256};

#[cfg(test)]
#[path = "slack_review_tests.rs"]
mod tests;

pub(in crate::bridge) struct Approval<'a> {
    pub expect: &'a str,
    pub sender: &'a str,
    pub timestamp: Option<&'a str>,
}

type Checked<T> = Result<T, &'static str>;
type Call<'a> = dyn FnMut(&[&str]) -> Result<Value> + 'a;
const LABELS: [&str; 3] = ["workspace_name", "channel_name", "sender_name"];

fn load(pool: &str, id: &str, call: &mut Call<'_>) -> Checked<Value> {
    let current = status(pool, call)?;
    let deliveries = current["deliveries"].as_array().ok_or("local_hold")?;
    let outbox = current["outbox"].as_array().ok_or("local_hold")?;
    let mut entries = outbox
        .iter()
        .map(|r| (false, r))
        .chain(deliveries.iter().map(|r| (true, r)))
        .filter(|(_, r)| r["id"] == id);
    let (submitted, entry) = entries.next().ok_or("local_hold")?;
    let agent = entry["agent"]
        .as_str()
        .filter(|a| wire::local(a) && !matches!(*a, "leader" | "operator"))
        .ok_or("local_hold")?;
    if entries.next().is_some()
        || entry["transport"] != "slack"
        || entry["state"]
            != if submitted {
                "submitted"
            } else {
                "awaiting_review"
            }
    {
        return Err("local_hold");
    }
    let action = if submitted { "pending" } else { "preview" };
    let packet =
        call(&["bus", "--expect-pool", pool, action, "--id", id]).map_err(|_| "local_hold")?;
    if packet["version"] != 1
        || packet["pool_sha256"] != pool
        || packet["id"] != id
        || packet["agent"] != agent
        || packet["transport"] != "slack"
        || packet["thread_root"] != entry["thread_root"]
        || (submitted && packet["submitted"].as_u64().is_none_or(|v| v == 0))
        || (!submitted && packet.get("submitted").is_some())
    {
        return Err("preview_changed");
    }
    let workspace = packet["workspace"]
        .as_str()
        .filter(|s| wire::service(s, b"T"))
        .ok_or("invalid_receipt")?;
    let target = packet["target"]
        .as_str()
        .filter(|s| wire::service(s, b"CG"))
        .ok_or("invalid_receipt")?;
    let expect = packet["expect"]
        .as_str()
        .filter(|s| digest(s))
        .ok_or("invalid_receipt")?;
    let text = packet["text"]
        .as_str()
        .filter(|s| {
            !s.trim().is_empty()
                && s.len() <= 4096
                && s.chars()
                    .all(|c| matches!(c, '\n' | '\r' | '\t') || !c.is_control())
        })
        .ok_or("invalid_receipt")?;
    let mut view = json!({"state":"review","id":id,"agent":agent,"submitted":submitted,
        "expect":expect,"workspace":workspace,"target":target,"text":text});
    // Keep existing local drafts readable, without an account check or a
    // publish permit. Readback of a prior submission is a separate operation.
    if !submitted && text.chars().count() > 4_000 {
        view["issue"] = json!("message_too_long");
    }
    match (packet.get("thread_root"), packet.get("thread")) {
        (None, None) => (),
        (Some(Value::String(root)), Some(Value::String(ts)))
            if wire::local(root)
                && root != id
                && wire::timestamp(ts)
                && root_agent(&current, root) == Some(agent) =>
        {
            view["thread_root"] = json!(root);
            view["thread"] = json!(ts);
        }
        _ => return Err("invalid_receipt"),
    }
    Ok(view)
}

fn checked_sender(
    pool: &str,
    id: &str,
    submitted: bool,
    call: &mut Call<'_>,
) -> Result<Value, Value> {
    let mut args = vec!["bus", "--expect-pool", pool, "slack", "--id", id, "check"];
    if submitted {
        args.push("--pending");
    }
    args.push("--labels");
    let row = call(&args).map_err(|_| failure("unavailable"))?;
    if row["state"] != "connected" {
        return Err(hold(&row));
    }
    let sender = row["sender"]
        .as_str()
        .filter(|s| wire::service(s, b"UW") && row.get("check_local_receipt").is_none())
        .ok_or_else(|| failure("invalid_receipt"))?;
    let mut checked = json!({"sender":sender});
    // Labels are optional descriptions, never identifiers or arguments.
    for key in LABELS {
        if let Some(label) = row[key].as_str().filter(|s| {
            (1..=80).contains(&s.chars().count())
                && s.trim() == *s
                && s.chars().any(char::is_alphanumeric)
                && s.chars().all(|c| c.is_alphanumeric() || " ._-".contains(c))
        }) {
            checked[key] = json!(label);
        }
    }
    Ok(checked)
}

fn fingerprint(pool: &str, view: &Value, checked: &Value) -> [u8; 32] {
    Sha256::digest(json!([pool, view, checked]).to_string()).into()
}

pub(in crate::bridge) fn review(
    gate: &Gate,
    pool: &str,
    id: &str,
    mut call: impl FnMut(&[&str]) -> Result<Value>,
) -> Result<Value> {
    validate(pool, id)?;
    let Ok(mut saved) = gate.try_lock() else {
        return Ok(failure("busy"));
    };
    *saved = None;
    let mut view = match load(pool, id, &mut call) {
        Ok(row) => row,
        Err(code) => return Ok(failure(code)),
    };
    if view.get("issue").is_some() {
        return Ok(view);
    }
    let result = checked_sender(pool, id, view["submitted"] == true, &mut call);
    // A slow account check may overlap revocation or another local claim.
    if !load(pool, id, &mut call).is_ok_and(|fresh| fresh == view) {
        return Ok(failure("preview_changed"));
    }
    match result {
        Ok(checked) => {
            *saved = Some(fingerprint(pool, &view, &checked));
            for key in std::iter::once("sender").chain(LABELS) {
                if let Some(value) = checked.get(key) {
                    view[key] = value.clone();
                }
            }
        }
        Err(issue) => view["issue"] = issue["state"].clone(),
    }
    Ok(view)
}

fn prompt(detail: &str) -> bool {
    const SEND: &str = "Send to Slack";
    let choice = MessageDialog::new()
        .set_title("Send this message to Slack?")
        .set_description(detail)
        .set_level(MessageLevel::Warning)
        .set_buttons(MessageButtons::OkCancelCustom(SEND.into(), "Cancel".into()))
        .show();
    choice == MessageDialogResult::Custom(SEND.into())
}

pub(in crate::bridge) fn confirm(
    gate: &Gate,
    pool: &str,
    id: &str,
    approval: Approval<'_>,
    mut call: impl FnMut(&[&str]) -> Result<Value>,
) -> Result<Value> {
    confirm_with(gate, pool, id, approval, &mut call, prompt)
}

fn confirm_with(
    gate: &Gate,
    pool: &str,
    id: &str,
    approval: Approval<'_>,
    call: &mut Call<'_>,
    ask: impl FnOnce(&str) -> bool,
) -> Result<Value> {
    validate(pool, id)?;
    let Ok(mut saved) = gate.try_lock() else {
        return Ok(failure("busy"));
    };
    let Some(prior) = saved.take() else {
        return Ok(failure("preview_changed"));
    };
    let Approval {
        expect,
        sender,
        timestamp,
    } = approval;
    if !digest(expect)
        || !wire::service(sender, b"UW")
        || timestamp.is_some_and(|ts| !wire::timestamp(ts))
    {
        return Ok(failure("invalid_receipt"));
    }
    let view = match load(pool, id, call) {
        Ok(row) => row,
        Err(code) => return Ok(failure(code)),
    };
    let submitted = view["submitted"] == true;
    if view["issue"] == "message_too_long" {
        return Ok(failure("message_too_long"));
    }
    if submitted != timestamp.is_some() || view["expect"] != expect {
        return Ok(failure("preview_changed"));
    }
    let checked = match checked_sender(pool, id, submitted, call) {
        Ok(checked) if checked["sender"] == sender => checked,
        Ok(_) => return Ok(failure("different_sender")),
        Err(issue) => return Ok(issue),
    };
    if fingerprint(pool, &view, &checked) != prior {
        return Ok(failure("preview_changed"));
    }
    let action = if submitted { "reconcile" } else { "post" };
    let mut args = vec![
        "bus",
        "--expect-pool",
        pool,
        "slack",
        "--id",
        id,
        action,
        "--sender",
        sender,
        "--expect",
        expect,
    ];
    if let Some(ts) = timestamp {
        args.extend(["--timestamp", ts]);
    } else {
        let display = |field: &str, id: &str| match checked[field].as_str() {
            Some(label) => format!("{label} ({id})"),
            None => id.to_owned(),
        };
        let thread = match view["thread"].as_str() {
            Some(ts) => format!("Thread {ts} · {}", view["thread_root"].as_str().unwrap()),
            None => "New channel message".into(),
        };
        let detail = format!(
            "From {}\nWorkspace {} · Channel {}\n{}\nLocal message {id} · {}\n\n{}",
            display("sender_name", sender),
            display("workspace_name", view["workspace"].as_str().unwrap()),
            display("channel_name", view["target"].as_str().unwrap()),
            thread,
            view["agent"].as_str().unwrap(),
            view["text"].as_str().unwrap()
        );
        if !ask(&detail) {
            return Ok(failure("cancelled"));
        }
        // Never hold a CLI lock across a native dialog. Re-read the draft
        // and sharing state, then let the CLI check the sender and claim.
        if !load(pool, id, call).is_ok_and(|fresh| fresh == view) {
            return Ok(failure("preview_changed"));
        }
    }
    // A lost result can mean a successful post. Return only a closed state,
    // never an engine diagnostic, and never automatically invoke it again.
    let code = match call(&args) {
        Ok(row)
            if row["state"] == "delivered"
                && row["version"] == 1
                && row["id"] == id
                && row["pool_sha256"] == pool
                && row.get("check_local_receipt").is_none() =>
        {
            return Ok(json!({"state":"delivered"}));
        }
        Ok(row) if row["state"] == "delivered" => json!("invalid_receipt"),
        Ok(row) => hold(&row)["state"].clone(),
        Err(_) => json!("unavailable"),
    };
    Ok(json!({"state":code,"check_local_receipt":true}))
}
