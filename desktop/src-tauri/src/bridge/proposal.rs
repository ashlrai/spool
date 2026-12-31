//! A selected mission stays native. A reviewed digest can release one share
//! or verification. The webview cannot supply file paths, edits or commands.
use super::{Request, digest, path_str};
use crate::engine::slack::local;
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const AGAIN: &str = "Review this proposal again in the current factory.";
const BUSY: &str = "Finish the active proposal operation first.";
const MISSING: &str = "Check team sharing, the assigned agent and current mission files.";

#[derive(Default)]
pub(super) struct Gate(super::Gate<Option<Approval>>);

enum Approval {
    Offer {
        pool: String,
        id: String,
        agent: String,
        pin: String,
        path: PathBuf,
        request: String,
    },
    Review {
        pool: String,
        id: String,
        pin: String,
        patch: String,
        verified: bool,
    },
}

/// The engine's own words, without the folders of this computer.
fn placeless(why: &str) -> String {
    let words = why.split(' ');
    let words = words.map(|word| word.rsplit(['/', '\\']).next().unwrap_or_default());
    words.collect::<Vec<_>>().join(" ")
}

fn hash(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

fn save(path: &Path, extension: &str, value: &str) -> Result<Value> {
    ensure!(
        path.is_absolute()
            && path
                .extension()
                .and_then(|x| x.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case(extension)),
        "Choose a new .{extension} file."
    );
    super::contribution::persist(path, value.as_bytes())
        .context("Choose a new file in a writable folder.")?;
    Ok(serde_json::json!({"bytes":value.len(),"sha256":hash(value)}))
}

fn target(pool: &str, id: &str, agent: &str) -> Result<()> {
    ensure!(
        digest(pool) && local(id) && local(agent) && !matches!(agent, "leader" | "operator"),
        AGAIN
    );
    Ok(())
}

// The bundled engine owns the detailed validation. Constrain projections
// here too so future receipt fields never silently expand the UI's scope.
fn keys(v: &Value, allowed: &[&str]) -> bool {
    v.as_object()
        .is_some_and(|o| o.keys().all(|k| allowed.contains(&k.as_str())))
}

fn field<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str().filter(|s| digest(s)).context(AGAIN)
}

fn row(v: &Value, id: &str, agent: Option<&str>, states: &[&str]) -> Result<()> {
    let assigned = v["agent"].as_str().context(AGAIN)?;
    ensure!(
        keys(
            v,
            &[
                "id",
                "agent",
                "request_sha256",
                "status",
                "created_at",
                "close_sha256",
                "submission_sha256",
                "source",
                "review_sha256"
            ]
        ) && v["id"] == id
            && local(id)
            && local(assigned)
            && !matches!(assigned, "operator" | "leader")
            && agent.is_none_or(|a| a == assigned)
            && v["created_at"].as_u64().is_some_and(|t| t > 0)
            && v["status"].as_str().is_some_and(|s| states.contains(&s)),
        AGAIN
    );
    field(v, "request_sha256")?;
    field(v, "close_sha256")?;
    let submitted = matches!(
        v["status"].as_str(),
        Some("submitted" | "checking" | "verified" | "failed")
    );
    if submitted || v.get("source").is_some() || v.get("submission_sha256").is_some() {
        ensure!(
            v["status"] != "offered" && matches!(v["source"].as_str(), Some("file" | "mcp")),
            AGAIN
        );
        field(v, "submission_sha256")?;
    }
    if v.get("review_sha256").is_some() {
        field(v, "review_sha256")?;
    }
    Ok(())
}

/// The answer to a check. Only a failed one also says why, with the end of what it printed.
fn verdict(v: &Value, id: &str) -> Result<()> {
    let mut receipt = v.clone();
    for key in ["reason", "why", "output"] {
        let said = receipt.as_object_mut().and_then(|v| v.remove(key));
        ensure!(
            said.is_none_or(|said| v["status"] == "failed"
                && said.as_str().is_some_and(|text| text.len() <= 16 * 1024)),
            AGAIN
        );
    }
    row(&receipt, id, None, &["verified", "failed"])
}

fn packet(v: &Value, id: &str, agent: &str) -> Result<()> {
    ensure!(
        keys(
            v,
            &[
                "version",
                "id",
                "agent",
                "request_sha256",
                "role",
                "goal",
                "files",
                "writable"
            ]
        ) && v["version"] == 1
            && v["id"] == id
            && v["agent"] == agent
            && v["role"] == "writer"
            && v["goal"].as_str().is_some_and(|s| !s.trim().is_empty())
            && v["files"]
                .as_object()
                .is_some_and(|f| (1..=128).contains(&f.len()) && f.values().all(Value::is_string))
            && v["writable"].as_array().is_some_and(|xs| !xs.is_empty()
                && xs
                    .iter()
                    .all(|x| x.as_str().is_some_and(|k| v["files"][k].is_string())))
            && serde_json::to_vec(v)?.len() <= 256 * 1024,
        AGAIN
    );
    field(v, "request_sha256")?;
    Ok(())
}

fn diff(v: &Value) -> Result<String> {
    let pin = field(v, "patch_sha256")?;
    ensure!(
        v["patch"]
            .as_str()
            .is_some_and(|text| text.starts_with("diff --git ")
                && text.len() <= 768 * 1024
                && hash(text) == pin),
        AGAIN
    );
    Ok(pin.to_owned())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Guard {
    verify: Vec<String>,
    timeout_ms: u64,
}

fn review(v: &Value, id: &str, pool: &str) -> Result<Approval> {
    let valid = |cmd: &[String], ms: u64| {
        !cmd.is_empty() && !cmd[0].is_empty() && (1..=3_600_000).contains(&ms)
    };
    let cmd = serde_json::from_value::<Vec<String>>(v["verify"].clone())
        .ok()
        .context(AGAIN)?;
    let guards = serde_json::from_value::<Vec<Guard>>(v["guards"].clone())
        .ok()
        .context(AGAIN)?;
    ensure!(
        keys(
            v,
            &[
                "id",
                "agent",
                "pool_sha256",
                "source",
                "status",
                "review_sha256",
                "patch",
                "patch_sha256",
                "candidate_sha256",
                "input_sha256",
                "definition_sha256",
                "request_sha256",
                "submission_sha256",
                "verify",
                "guards",
                "timeout_ms",
                "verify_files",
                "verify_failure_line"
            ]
        ) && v["id"] == id
            && v["pool_sha256"] == pool
            && matches!(
                v["status"].as_str(),
                Some("submitted" | "verified" | "failed")
            )
            && matches!(v["source"].as_str(), Some("file" | "mcp"))
            && valid(&cmd, v["timeout_ms"].as_u64().context(AGAIN)?)
            && guards.len() <= 32
            && guards.iter().all(|g| valid(&g.verify, g.timeout_ms))
            && v["verify_files"]
                .as_object()
                .is_some_and(|o| o.values().all(|p| p.as_str().is_some_and(digest)))
            && (v["verify_failure_line"].is_null() || v["verify_failure_line"].is_string()),
        AGAIN
    );
    target(pool, id, v["agent"].as_str().context(AGAIN)?)?;
    for k in [
        "candidate_sha256",
        "input_sha256",
        "definition_sha256",
        "request_sha256",
        "submission_sha256",
    ] {
        field(v, k)?;
    }
    let pin = field(v, "review_sha256")?.to_owned();
    Ok(Approval::Review {
        pool: pool.into(),
        id: id.into(),
        pin,
        patch: diff(v)?,
        verified: v["status"] == "verified",
    })
}

impl Gate {
    pub(super) fn clear(&self) {
        self.0.clear();
    }

    pub(super) fn handle(
        &self,
        op: Request,
        call: impl Fn(&[&str]) -> Result<Value>,
        pick: impl FnOnce(&str) -> Option<PathBuf>,
    ) -> Result<Value> {
        type Told<'a> = &'a dyn Fn(String) -> String;
        let ask = |pool: &str, id: Option<&str>, args: &[&str], told: Told| -> Result<Value> {
            ensure!(digest(pool) && id.is_none_or(local), AGAIN);
            let mut cmd = vec!["team", "--expect-pool", pool, "proposal"];
            cmd.extend(args);
            if let Some(name) = id {
                cmd.extend(["--id", name]);
            }
            call(&cmd).map_err(|why| anyhow::anyhow!(told(why.to_string())))
        };
        let invoke =
            |pool: &str, id: Option<&str>, args: &[&str]| ask(pool, id, args, &|_| MISSING.into());
        if let Request::ProposalList { pool_sha256: pool } = op {
            let v = invoke(&pool, None, &["list"])?;
            let rows = v["proposals"].as_array().context(AGAIN)?;
            ensure!(
                keys(&v, &["pool_sha256", "proposals"])
                    && v["pool_sha256"] == pool
                    && rows.len() <= 2048,
                AGAIN
            );
            for p in rows {
                row(
                    p,
                    p["id"].as_str().context(AGAIN)?,
                    None,
                    &[
                        "offered",
                        "submitted",
                        "verified",
                        "checking",
                        "failed",
                        "closed",
                    ],
                )?;
            }
            return Ok(v);
        }
        let mut gate = self.0.try_lock().map_err(|_| anyhow::anyhow!(BUSY))?;
        let save_patch = matches!(op, Request::SaveProposalPatch { .. });
        match op {
            Request::ChooseProposal {
                pool_sha256: pool,
                id,
                agent,
            } => {
                *gate = None;
                target(&pool, &id, &agent)?;
                let Some(path) = pick("Choose a trusted mission to review") else {
                    return Ok(Value::Null);
                };
                ensure!(
                    path.is_absolute() && path.symlink_metadata()?.is_file(),
                    AGAIN
                );
                let v = invoke(
                    &pool,
                    Some(&id),
                    &["offer", path_str(&path)?, "--agent", &agent],
                )?;
                ensure!(
                    keys(&v, &["pool_sha256", "offer_sha256", "request"])
                        && v["pool_sha256"] == pool,
                    AGAIN
                );
                packet(&v["request"], &id, &agent)?;
                let request = field(&v["request"], "request_sha256")?.into();
                *gate = Some(Approval::Offer {
                    pool,
                    id,
                    agent,
                    pin: field(&v, "offer_sha256")?.into(),
                    path,
                    request,
                });
                Ok(v)
            }
            Request::ShareProposal {
                pool_sha256,
                id,
                agent,
                offer_sha256,
            } => {
                let Some(Approval::Offer {
                    pool,
                    id: saved,
                    agent: member,
                    pin,
                    path,
                    request,
                }) = gate.take()
                else {
                    bail!(AGAIN)
                };
                ensure!(
                    pool_sha256 == pool && saved == id && member == agent && pin == offer_sha256,
                    AGAIN
                );
                let v = invoke(
                    &pool,
                    Some(&id),
                    &[
                        "offer",
                        path_str(&path)?,
                        "--agent",
                        &agent,
                        "--expect",
                        &pin,
                    ],
                )?;
                row(&v, &id, Some(&agent), &["offered"])?;
                ensure!(v["request_sha256"] == request, AGAIN);
                Ok(v)
            }
            Request::ProposalPacket {
                pool_sha256: pool,
                id,
                agent,
            } => {
                target(&pool, &id, &agent)?;
                let v = invoke(&pool, Some(&id), &["request", "--agent", &agent])?;
                packet(&v, &id, &agent)?;
                Ok(v)
            }
            Request::SaveProposalPacket {
                pool_sha256: pool,
                id,
                agent,
                request_sha256,
            } => {
                target(&pool, &id, &agent)?;
                ensure!(digest(&request_sha256), AGAIN);
                let Some(path) = pick(&format!("spool-{id}.json")) else {
                    return Ok(Value::Null);
                };
                // The assignment can be revoked while the native dialog is open.
                let v = invoke(&pool, Some(&id), &["request", "--agent", &agent])?;
                packet(&v, &id, &agent)?;
                ensure!(v["request_sha256"] == request_sha256, AGAIN);
                save(&path, "json", &serde_json::to_string(&v)?)
            }
            Request::ImportProposal {
                pool_sha256: pool,
                id,
                agent,
                request_sha256,
            } => {
                *gate = None;
                target(&pool, &id, &agent)?;
                ensure!(digest(&request_sha256), AGAIN);
                let Some(path) = pick("Choose the returned proposal JSON") else {
                    return Ok(Value::Null);
                };
                ensure!(
                    path.is_absolute() && path.symlink_metadata()?.is_file(),
                    AGAIN
                );
                // The engine parses the original file, including duplicate
                // keys. Never turn renderer JSON into a submitted edit.
                let request = invoke(&pool, Some(&id), &["request", "--agent", &agent])?;
                packet(&request, &id, &agent)?;
                ensure!(request["request_sha256"] == request_sha256, AGAIN);
                let file = path_str(&path)?;
                let name = path.file_name().and_then(|name| name.to_str());
                let v = ask(
                    &pool,
                    Some(&id),
                    &["submit", "--agent", &agent, "--file", file],
                    &|why| placeless(&why.replace(file, name.unwrap_or_default())),
                )?;
                row(&v, &id, Some(&agent), &["submitted"])?;
                ensure!(
                    v["source"] == "file" && v["request_sha256"] == request_sha256,
                    AGAIN
                );
                Ok(v)
            }
            Request::ReviewProposal {
                pool_sha256: pool,
                id,
            } => {
                *gate = None;
                let v = invoke(&pool, Some(&id), &["review"])?;
                let valid = review(&v, &id, &pool)?;
                if v["status"] != "failed" {
                    *gate = Some(valid);
                }
                Ok(v)
            }
            Request::VerifyProposal {
                pool_sha256,
                id,
                review_sha256,
            } => {
                let Some(Approval::Review {
                    pool,
                    id: saved,
                    pin,
                    verified: false,
                    ..
                }) = gate.take()
                else {
                    bail!(AGAIN)
                };
                ensure!(
                    id == saved && pool_sha256 == pool && review_sha256 == pin,
                    AGAIN
                );
                let v = ask(&pool, Some(&id), &["verify", "--expect", &pin], &|why| {
                    placeless(&why)
                })?;
                verdict(&v, &id)?;
                ensure!(v["review_sha256"] == pin, AGAIN);
                Ok(v)
            }
            Request::ProposalPatch {
                pool_sha256,
                id,
                review_sha256,
            }
            | Request::SaveProposalPatch {
                pool_sha256,
                id,
                review_sha256,
            } => {
                // Only verification consumes approval. Exports are repeatable
                // and revalidate the original inputs after every file dialog.
                let Some(Approval::Review {
                    pool,
                    id: saved,
                    pin,
                    patch,
                    verified: true,
                }) = gate.as_ref()
                else {
                    *gate = None;
                    bail!(AGAIN)
                };
                ensure!(
                    &id == saved && &pool_sha256 == pool && &review_sha256 == pin,
                    AGAIN
                );
                let destination = if save_patch {
                    let Some(path) = pick(&format!("spool-{id}.patch")) else {
                        return Ok(Value::Null);
                    };
                    Some(path)
                } else {
                    None
                };
                let v = invoke(pool, Some(&id), &["patch", "--expect", pin])?;
                ensure!(
                    keys(&v, &["id", "patch_sha256", "patch"])
                        && v["id"] == id
                        && &diff(&v)? == patch,
                    AGAIN
                );
                if let Some(path) = destination {
                    save(&path, "patch", v["patch"].as_str().context(AGAIN)?)
                } else {
                    Ok(v)
                }
            }
            Request::CloseProposal {
                pool_sha256: pool,
                id,
                close_sha256,
            } => {
                *gate = None;
                ensure!(digest(&close_sha256), AGAIN);
                let v = invoke(&pool, Some(&id), &["close", "--expect", &close_sha256])?;
                row(&v, &id, None, &["closed"])?;
                Ok(v)
            }
            _ => bail!(AGAIN),
        }
    }
}
