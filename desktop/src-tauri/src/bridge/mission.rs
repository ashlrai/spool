//! Join an operator request to the native mission picker. Only reviewed
//! mission data may enter the queue. The rendered message is never input.
use super::*;
use crate::session::Handoff;

fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

pub(super) fn review(
    engine: &Engine,
    ws: &Workspace,
    path: PathBuf,
    pool: &str,
    revision: u64,
    message: &str,
) -> Result<Draft> {
    ws.trusted()?;
    ensure!(
        digest(pool) && revision > 0 && message.len() <= 64,
        "Refresh team metadata first"
    );
    let path = path.canonicalize()?;
    let raw = read_limited(&path)?;
    let row = engine.json(
        Some(&ws.file),
        &[
            "team",
            "--expect-pool",
            pool,
            "promote",
            "--id",
            identifier(message)?,
            "--revision",
            &revision.to_string(),
            "--mission",
            path_str(&path)?,
        ],
        None,
    )?;
    let invalid = "Unable to confirm this request and mission";
    let job = row["job"].as_str().context(invalid)?.to_owned();
    let proof = row["preview_sha256"].as_str().context(invalid)?.to_owned();
    ensure!(
        row["pool_sha256"] == pool
            && row["revision"] == revision
            && row["message_id"] == message
            && row["status"] == "preview"
            && row["preview"] == true
            && digest(&proof)
            && job.strip_prefix("team-").is_some_and(digest),
        invalid
    );
    let mut draft = Draft::from(path, &raw, row, &job)?;
    draft.preview["handoff"] = json!({
        "id":message,"worker":draft.identity["worker"],"agent":draft.identity["agent"],
        "revision":revision
    });
    draft.handoff = Some(Handoff {
        message: message.into(),
        revision,
        job,
        proof,
    });
    Ok(draft)
}

pub(super) fn submit(
    engine: &Engine,
    ws: &Workspace,
    pool: &str,
    path: &Path,
    h: &Handoff,
) -> Result<Value> {
    let row = engine.json(
        Some(&ws.file),
        &[
            "team",
            "--expect-pool",
            pool,
            "promote",
            "--id",
            &h.message,
            "--revision",
            &h.revision.to_string(),
            "--mission",
            path_str(path)?,
            "--submit",
            &h.proof,
        ],
        None,
    )?;
    ensure!(
        row["pool_sha256"] == pool
            && row["message_id"] == h.message
            && row["job"] == h.job
            && row["preview_sha256"] == h.proof
            && row["preview"] == false
            && (row["accepted"] == true || row["duplicate"] == true),
        "Check the original job in the queue before retrying"
    );
    Ok(row)
}
