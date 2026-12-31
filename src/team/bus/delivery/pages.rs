//! Each confirmed Slack root owns its read position across clients.
//! A page and its position commit together.
use super::*;

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Scan {
    after: Option<String>,
    more: bool,
    checked_at: u64,
}

impl Delivery {
    pub(super) fn position(&self) -> Option<&str> {
        self.scan.as_ref()?.after.as_deref()
    }

    pub(super) fn page_key(&self) -> Result<String> {
        hash(&("slack-page-v1", &self.digest, &self.external_id, &self.scan))
    }

    pub(in crate::team::bus) fn scan_status(&self, row: &mut Value) {
        row["more"] = json!(self.scan.as_ref().is_some_and(|s| s.more));
        if let Some(scan) = &self.scan {
            row["checked_at"] = json!(scan.checked_at);
        }
    }

    pub(super) fn valid_scan(&self, id: &str, team: &Team) -> bool {
        let Some(scan) = &self.scan else { return true };
        let Some(root) = self.external_id.as_deref().and_then(|s| stamp(s).ok()) else {
            return false;
        };
        // The local clock may step back after delivery. Compare with Slack's time.
        if self.delivered.is_none()
            || self.transport != "slack"
            || team.messages[id].reply_to.is_some()
            || scan.checked_at.saturating_add(30) < root.0
        {
            return false;
        }
        let Some(after) = scan.after.as_deref() else {
            return !scan.more;
        };
        // A stored cursor must refer to a persisted inbound row or a confirmed
        // reply from this same thread, including pages made only of echoes.
        // The local clock may step back after that reply, so do not compare it.
        stamp(after).is_ok_and(|at| at > root)
            && (self.received.contains_key(after)
                || team.bus.deliveries.iter().any(|(key, d)| {
                    d.agent == self.agent
                        && d.external_id.as_deref() == Some(after)
                        && team.messages.get(key).is_some_and(|m| {
                            thread_parent(team, m).is_ok_and(|p| p.is_some_and(|p| p.local == id))
                        })
                }))
    }
}

// Deserializing nested structs directly would also accept positional arrays.
// Each receipt is a flat map of unique named strings, including its route.
#[derive(Deserialize)]
#[serde(transparent)]
struct Row(#[serde(deserialize_with = "unique_map")] Map<String>);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    version: u8,
    page_sha256: String,
    replay: bool,
    after: Value,
    more: bool,
    rows: Vec<Row>,
}

pub(in crate::team::bus) fn receive_page(
    pool: &Pool,
    state: &Path,
    id: &str,
    expect: &str,
) -> Result<Value> {
    // Fifteen 4096-byte bodies plus envelope and JSON escaping. Leave the
    // smaller limits for existing single-observation bridges untouched.
    let mut buf = vec![];
    const LIMIT: u64 = 256 * 1024;
    io::stdin().take(LIMIT + 1).read_to_end(&mut buf)?;
    ensure!(buf.len() as u64 <= LIMIT, "network page too large");
    let page = crate::transport::object::<Page>(&buf).context("invalid network page")?;
    ensure!(
        page.version == 1 && page.rows.len() <= 15 && (!page.more || !page.rows.is_empty()),
        "invalid Slack page size"
    );
    let mut result = json!({"version":1,"pool_sha256":hash(pool)?,"id":id});
    let mut imported = 0;
    let mut corrected = 0;
    let mut late = vec![];
    let mut stale = false;
    let commit = edit(pool, state, None, |team| {
        let d = team.bus.deliveries.get(id).context("unknown delivery")?;
        ensure!(
            team.share_all
                && d.transport == "slack"
                && d.digest == expect
                && team.messages[id].reply_to.is_none(),
            "unverified Slack page"
        );
        let root = stamp(d.external_id.as_deref().context("unconfirmed delivery")?)?;
        if d.page_key()? != page.page_sha256 || (!page.replay && page.after != json!(d.position()))
        {
            stale = true;
            return Ok(false);
        }
        let mut after = match page.after {
            Value::String(s) if stamp(&s)? > root => Some(s),
            Value::Null => None,
            _ => anyhow::bail!("invalid Slack page position"),
        };
        let at = now();
        let mut previous = after.as_deref().map(stamp).transpose()?.unwrap_or(root);
        for row in page.rows {
            let data: Observation = serde_json::from_value(json!(row.0))
                .ok()
                .context("invalid Slack row")?;
            let next = stamp(&data.external_id)?;
            ensure!(next > previous, "Slack page must advance");
            previous = next;
            after = Some(data.external_id.clone());
            let applied = apply(team, id, expect, data, true, true, at)?;
            match (applied.corrected, applied.changed) {
                (true, true) => corrected += 1,
                (true, false) => late.push(applied.id),
                (false, new) => imported += usize::from(new),
            }
        }
        // An explicit replay can fill a gap without advancing or rewinding
        // normal reads. Never infer progress from unrelated single imports.
        if !page.replay {
            let scan = Scan {
                after,
                more: page.more,
                checked_at: at,
            };
            let d = team.bus.deliveries.get_mut(id).unwrap();
            if d.scan.as_ref() != Some(&scan) {
                d.scan = Some(scan);
                return Ok(true);
            }
        }
        Ok(imported + corrected > 0)
    });
    match commit {
        Err(e) if e.is::<state::MailboxFull>() => result["state"] = json!("mailbox_full"),
        Err(e) if e.is::<ReconcileRequired>() => {
            result["state"] = json!("reconcile_required");
            result["pending_id"] = json!(e.downcast::<ReconcileRequired>()?.0);
        }
        Err(e) => return Err(e),
        Ok(_) if stale => result["state"] = json!("page_changed"),
        Ok(_) => {
            result["state"] = json!("recorded");
            result["imported"] = json!(imported);
            result["corrected"] = json!(corrected);
            result["too_late"] = json!(late);
            return Ok(result);
        }
    }
    result["check_local_receipt"] = json!(true);
    Ok(result)
}
