//! A verifier can select from explanations fixed before the run. It never
//! gets an arbitrary text channel to a worker, even across a resume.
use crate::{
    patch,
    spec::{Map, Mission, Reply, with_edits},
    store::Record,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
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

/// What an attempt proposed.
fn written(rec: &Record, step: u8) -> Option<&Reply> {
    let start = format!("{step}-writer-");
    let mut replies = rec.replies.iter();
    replies
        .find(|(id, _)| id.starts_with(&start))
        .map(|(_, reply)| reply)
}

/// An older edit that failed would only fail again. Name each one once,
/// newest first, while they fit beside the last. Prefer the whole edit,
/// then its diff, then the names of the files it changed.
fn with_earlier(
    rec: &Record,
    prior: u8,
    files: &Map<String>,
    edits: &Map<Option<String>>,
    mut writer: String,
    mut tell: impl FnMut(&[Value]) -> String,
) -> String {
    let mut seen = vec![edits];
    let mut earlier: Vec<Value> = vec![];
    for older in (1..prior).rev() {
        let Some(reply) = written(rec, older) else {
            continue;
        };
        if seen.contains(&&reply.edits) {
            continue;
        }
        seen.push(&reply.edits);
        let mut add = |form: Value| {
            earlier.push(form);
            let text = tell(&earlier);
            let fits = text.len() <= LIMIT;
            if fits {
                writer = text;
            } else {
                earlier.pop();
            }
            fits
        };
        if add(json!(reply.edits))
            || changed(files, &reply.edits).is_some_and(|diff| add(json!(diff)))
        {
            continue;
        }
        let names: Vec<_> = reply
            .edits
            .iter()
            .filter(|(path, text)| files.get(*path) != text.as_ref())
            .map(|(path, _)| path)
            .collect();
        if !names.is_empty() {
            add(json!({"earlier_failed_files": names}));
        }
    }
    writer
}

/// What a proposal changed. An answer is mostly whole files, too long to repeat.
fn changed(files: &Map<String>, edits: &Map<Option<String>>) -> Option<String> {
    String::from_utf8(patch::diff(files, &with_edits(files, edits)).ok()?).ok()
}

#[derive(Default)]
pub struct Feedback {
    pub reader: String,
    pub writer: String,
    /// All that each attempt changed. The words above show only what has room in them.
    pub attempts: Vec<Map<Option<String>>>,
}

fn proposal_rejections(rec: &Record, step: u8) -> Vec<&str> {
    let mut seen = BTreeSet::new();
    rec.events
        .iter()
        .rev()
        .filter(|event| event["event"] == "proposal_rejected")
        .filter(|event| {
            event["detail"]["step"]
                .as_u64()
                .is_some_and(|n| n == u64::from(step) || n == u64::from(step.saturating_sub(1)))
        })
        .filter_map(|event| event["detail"]["why"].as_str())
        .filter(|reason| !reason.trim().is_empty() && seen.insert(*reason))
        .collect()
}

pub(crate) fn explanation(prior: u8, hints: &[&String]) -> Value {
    json!({
        "version":1, "stage":if prior == 0 {"baseline"} else {"retry"},
        "hints": hints,
    })
}

impl Feedback {
    /// `last` is the latest proposal that was checked, and its attempt.
    pub fn for_attempt(
        m: &Mission,
        files: &Map<String>,
        rec: &Record,
        step: u8,
        last: Option<(u8, &Reply)>,
    ) -> Result<Self> {
        // A saved reply skips the check of a fresh one. Its edits must still
        // stay within the hash-bound mission on resume.
        // A reader changes nothing.
        let allowed = |(id, reply): (&String, &Reply)| {
            let reader = id.split('-').nth(1) == Some("reader");
            let mut edited = reply.edits.keys();
            (reader || !reply.edits.is_empty())
                && edited.all(|path| !reader && m.writable.contains(path))
        };
        ensure!(
            rec.replies.iter().all(allowed),
            "invalid proposal checkpoint"
        );
        let rejections = proposal_rejections(rec, step);
        let plain = || {
            if rejections.is_empty() {
                String::new()
            } else {
                format!("Previous proposal rejected. {} ", rejections.join(" "))
            }
        };
        if !rec.looked.is_empty() {
            let told = plain() + &crate::lead::told(m, rec);
            return Ok(Self {
                reader: told.clone(),
                writer: told,
                attempts: vec![],
            });
        }
        let (prior, previous) = last.map_or((0, None), |(n, reply)| (n, Some(&reply.edits)));
        let mut attempts: Vec<_> = (1..=prior)
            .filter_map(|n| Some(written(rec, n)?.edits.clone()))
            .collect();
        attempts.dedup();
        let ids = rec.hint_ids.get(&prior).map_or(&[][..], Vec::as_slice);
        if m.verify_hints.is_empty() {
            // Keep v1 writer feedback and old input digests compatible.
            // A reader has no need for another worker's full proposed files.
            let plain = plain();
            return Ok(if let Some(edits) = previous {
                let say = |what: &str| {
                    format!(
                        "{plain}Previous proposal failed. Try a different edit. Previous edits{what}"
                    )
                };
                // Never cut. A part would look like the whole edit or all the files.
                let fits = |what: String| Some(say(&what)).filter(|text| text.len() <= LIMIT);
                let long = " were too long to include.";
                let names = json!(edits.keys().collect::<Vec<_>>());
                let writer = fits(format!(": {}", json!(edits)))
                    .or_else(|| fits(format!(" as a diff:\n{}", changed(files, edits)?)))
                    .or_else(|| fits(format!("{long} Files edited: {names}")))
                    .unwrap_or_else(|| say(long));
                let writer = with_earlier(rec, prior, files, edits, writer.clone(), |earlier| {
                    format!(
                        "{writer} Earlier edits that also failed: {}",
                        json!(earlier)
                    )
                });
                Self {
                    reader: format!("{plain}Previous proposal failed. Try a different approach."),
                    writer,
                    attempts,
                }
            } else {
                let told = plain.trim_end().to_string();
                Self {
                    reader: told.clone(),
                    writer: told,
                    attempts,
                }
            });
        }
        if prior == 0 && ids.is_empty() && rejections.is_empty() {
            return Ok(Self::default());
        }
        // Validate persisted IDs against the hash-bound mission on resume.
        let hints = |ids: &[String]| -> Result<Vec<_>> {
            ensure!(ids.len() <= 4, "invalid verifier checkpoint");
            ids.iter()
                .map(|id| {
                    m.verify_hints
                        .get(id)
                        .context("invalid verifier checkpoint")
                })
                .collect()
        };
        let mut message = explanation(prior, &hints(ids)?);
        if !rejections.is_empty() {
            message["proposal_rejections"] = json!(rejections);
        }
        // The engine does not check files again that it already turned down.
        let repeated = prior > 0
            && rec.events.iter().any(|e| {
                e["event"] == "check"
                    && e["detail"]["step"] == prior
                    && e["detail"]["changed"] == false
            });
        // An empty list alone does not say that anything failed.
        if repeated {
            message["message"] = json!(
                "The previous proposal was not checked because it repeats a version \
                 that was already turned down. Try a different approach."
            );
        } else if prior > 0 && ids.is_empty() {
            message["message"] = json!(
                "The checks rejected the previous proposal without naming a cause. \
                 Try a different approach."
            );
        }
        // Every attempt starts from the original files, so what the baseline
        // named still holds when the last check named nothing.
        if let Some(known) = rec.hint_ids.get(&0).filter(|_| ids.is_empty()) {
            let mut fuller = message.clone();
            fuller["hints_for_original_files"] = json!(hints(known)?);
            if fuller.to_string().len() <= LIMIT {
                message = fuller;
            }
        }
        let reader = message.to_string();
        ensure!(reader.len() <= LIMIT, "verifier feedback exceeds limit");
        let mut writer = reader.clone();
        if let Some(edits) = previous {
            // Never truncate an encoded object. Edits that are too long still leave
            // what they changed, or their file names.
            let fits = |key: &str, value: Value| {
                let mut fuller = message.clone();
                fuller[key] = value;
                (fuller.to_string().len() <= LIMIT).then_some(fuller)
            };
            let names = edits.keys().collect::<Vec<_>>();
            let mut told = fits("previous_edits", json!(edits))
                .or_else(|| fits("previous_diff", json!(changed(files, edits)?)))
                .or_else(|| fits("previous_edits_omitted", json!(names)))
                .unwrap_or_else(|| message.clone());
            writer = with_earlier(rec, prior, files, edits, told.to_string(), |earlier| {
                told["earlier_edits"] = json!(earlier);
                told.to_string()
            });
        }
        Ok(Self {
            reader,
            writer,
            attempts,
        })
    }
}
