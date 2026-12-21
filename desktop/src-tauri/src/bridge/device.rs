//! Local assertions of access only. No measurement, remote command, worker
//! provisioning, service lookup or SSH connection is available on this path.
use crate::{
    requests::DeviceLink,
    session::{identifier, names},
};
use anyhow::{Context, Result, ensure};
use serde_json::Value;

pub(super) fn record(
    pool: &str,
    head: u64,
    link: DeviceLink,
    call: impl Fn(&[&str]) -> Result<Value>,
) -> Result<Value> {
    ensure!(
        head > 0
            && pool.len() == 64
            && pool
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
        "Invalid activity snapshot"
    );
    let status = call(&["bus", "--expect-pool", pool, "status"])?;
    ensure!(
        status["pool_sha256"] == pool && status["enabled"] == true && status["head"] == head,
        "Refresh the team network and review the computer link again"
    );
    let agents = status["agents"]
        .as_array()
        .context("Missing team members")?;
    let devices = status["devices"]
        .as_array()
        .context("Missing computer inventory")?;
    let member = |id: &str| -> Result<()> {
        identifier(id)?;
        ensure!(agents.iter().any(|a| a["id"] == id), "Unknown team member");
        Ok(())
    };
    let members = |ids: &[String]| -> Result<String> {
        let selected = names(ids, 512)?;
        for id in ids {
            member(id)?;
        }
        Ok(selected)
    };
    let exists = |owner: &str| {
        devices
            .iter()
            .any(|d| d["kind"] == "hosted" && d["agent"] == owner)
    };
    // The CLI compares the head again under its lock. Do not turn an edit
    // into a second command if the first receipt was lost.
    let stamp = head.to_string();
    let mut args = vec!["bus", "--expect-pool", pool];
    let list;
    match &link {
        DeviceLink::Connected { host, agents } => {
            // The engine also requires local or an enabled SSH alias in this pool.
            ensure!(
                !host.is_empty()
                    && host.len() <= 255
                    && !host.starts_with('-')
                    && host
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
                "Invalid host"
            );
            list = members(agents)?;
            args.extend(["device", "--host", host.as_str(), "--agent", &list]);
        }
        DeviceLink::Hosted { owner, platform } => {
            member(owner)?;
            ensure!(
                !owner.starts_with("gb-")
                    && !exists(owner)
                    && matches!(platform.as_str(), "linux" | "macos" | "windows" | "unknown"),
                "Choose a new hosted computer"
            );
            args.extend([
                "device",
                "--hosted",
                platform.as_str(),
                "--agent",
                owner.as_str(),
            ]);
        }
        DeviceLink::Share { owner, agents } => {
            member(owner)?;
            ensure!(
                exists(owner) && !agents.contains(owner),
                "Choose additional members of an existing hosted computer"
            );
            args.extend(["share", "--owner", owner.as_str()]);
            if agents.is_empty() {
                args.push("--clear");
            } else {
                list = members(agents)?;
                args.extend(["--agent", &list]);
            }
        }
    }
    args.extend(["--expect-head", &stamp]);
    call(&args)
}
