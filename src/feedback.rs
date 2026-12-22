//! A verifier can select from explanations fixed before the run. It never
//! gets an arbitrary text channel to a worker, even across a resume.
use crate::{
    spec::{Map, Mission, Reply, compact},
    store::Record,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::json;
use std::collections::BTreeSet;

const LIMIT: usize = 4096;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Diagnostic {
    version: u8,
    failed: Vec<String>,
}

/// Called only for exit 1. Reject the whole selection on protocol drift.
/// Malformed diagnostics cannot change a failed result into a pass.
pub fn select(approved: &Map<String>, stdout: &[u8]) -> Vec<String> {
    if approved.is_empty() || stdout.len() > LIMIT {
        return vec![];
    }
    let Some(d) = crate::transport::object::<Diagnostic>(stdout) else {
        return vec![];
    };
    if d.version != 1
        || d.failed.len() > 4
        || d.failed.iter().any(|id| !approved.contains_key(id))
        || d.failed.iter().collect::<BTreeSet<_>>().len() != d.failed.len()
    {
        return vec![];
    }
    d.failed
}

#[derive(Default)]
pub struct Feedback {
    pub reader: String,
    pub writer: String,
}

impl Feedback {
    /// `last` is the latest proposal that was checked, and its attempt.
    pub fn for_attempt(m: &Mission, rec: &Record, last: Option<(u8, &Reply)>) -> Result<Self> {
        // A saved reply skips the check of a fresh one. Its edits must still
        // stay within the hash-bound mission on resume.
        let mut edited = rec.replies.values().flat_map(|reply| reply.edits.keys());
        ensure!(
            edited.all(|path| m.writable.contains(path)),
            "invalid proposal checkpoint"
        );
        let (prior, previous) = last.map_or((0, None), |(n, reply)| (n, Some(&reply.edits)));
        let ids = rec.hint_ids.get(&prior).map_or(&[][..], Vec::as_slice);
        if m.verify_hints.is_empty() {
            // Keep v1 writer feedback and old input digests compatible.
            // A reader has no need for another worker's full proposed files.
            return Ok(if let Some(edits) = previous {
                let mut writer = format!(
                    "Previous proposal failed. Try a different edit. Previous edits: {}",
                    serde_json::to_string(edits)?
                );
                // A cut object would look like the whole previous edit.
                if writer.len() > LIMIT {
                    let short = "Previous proposal failed. Try a different edit. \
                                 Previous edits were too long to include.";
                    writer = format!(
                        "{short} Files edited: {}",
                        serde_json::to_string(&edits.keys().collect::<Vec<_>>())?
                    );
                    // A cut list would look like all the edited files.
                    if writer.len() > LIMIT {
                        writer = short.into();
                    }
                }
                Self {
                    reader: "Previous proposal failed. Try a different approach.".into(),
                    writer: compact(writer),
                }
            } else {
                Self::default()
            });
        }
        if prior == 0 && ids.is_empty() {
            return Ok(Self::default());
        }
        // Validate persisted IDs against the hash-bound mission on resume.
        ensure!(ids.len() <= 4, "invalid verifier checkpoint");
        let hints = ids
            .iter()
            .map(|id| {
                m.verify_hints
                    .get(id)
                    .context("invalid verifier checkpoint")
            })
            .collect::<Result<Vec<_>>>()?;
        let mut message = json!({
            "version":1, "stage":if prior == 0 {"baseline"} else {"retry"},
            "hints": hints,
        });
        // An empty list alone does not say that anything failed.
        if ids.is_empty() {
            message["message"] = json!(
                "The checks rejected the previous proposal without naming a cause. \
                 Try a different approach."
            );
        }
        let reader = serde_json::to_string(&message)?;
        ensure!(reader.len() <= LIMIT, "verifier feedback exceeds limit");
        let mut writer = reader.clone();
        if let Some(edits) = previous {
            // Never truncate an encoded object. The last one that fits wins,
            // so edits that are too long still leave their file names.
            let names = edits.keys().collect::<Vec<_>>();
            let mut options = vec![("previous_edits_omitted", json!(names))];
            if edits.values().map(String::len).sum::<usize>() <= LIMIT {
                options.push(("previous_edits", json!(edits)));
            }
            for (key, value) in options {
                let mut told = message.clone();
                told[key] = value;
                let told = serde_json::to_string(&told)?;
                if told.len() <= LIMIT {
                    writer = told;
                }
            }
            // An older edit that failed would only fail again. Name each one
            // once, newest first, while they fit beside the last.
            let mut told: serde_json::Value = serde_json::from_str(&writer)?;
            let mut earlier: Vec<&Map<String>> = vec![];
            for older in (1..prior).rev() {
                let start = format!("{older}-writer-");
                let found = rec.replies.iter().find(|(id, _)| id.starts_with(&start));
                let Some((_, reply)) = found else {
                    continue;
                };
                if reply.edits == *edits || earlier.contains(&&reply.edits) {
                    continue;
                }
                earlier.push(&reply.edits);
                told["earlier_edits"] = json!(earlier);
                let text = serde_json::to_string(&told)?;
                if text.len() > LIMIT {
                    break;
                }
                writer = text;
            }
        }
        Ok(Self { reader, writer })
    }
}
