//! Widen how many jobs run while a pool still has usage, and let unrelated
//! changes share one check run.
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// How many jobs may run. It rises while usage and room remain, and falls to
/// none when the pool is empty.
pub fn slots(running: usize, left: u64, room: usize) -> usize {
    if left == 0 || room == 0 {
        return 0;
    }
    running.saturating_add(1).min(room)
}

pub struct Change {
    pub id: String,
    pub files: BTreeSet<String>,
}

/// Ready changes that touch different files share one check run.
pub fn batches(changes: &[Change]) -> Vec<Vec<String>> {
    let mut groups: Vec<(BTreeSet<String>, Vec<String>)> = Vec::new();
    for change in changes {
        if let Some((_, ids)) = groups
            .iter_mut()
            .find(|(files, _)| files.is_disjoint(&change.files))
        {
            ids.push(change.id.clone());
            // The shared run covers every file of the batch.
            if let Some((files, _)) = groups.iter_mut().find(|(_, ids)| ids.contains(&change.id)) {
                files.extend(change.files.iter().cloned());
            }
        } else {
            groups.push((change.files.clone(), vec![change.id.clone()]));
        }
    }
    groups.into_iter().map(|(_, ids)| ids).collect()
}

pub fn report(running: usize, left: u64, room: usize, verified: u64, seconds: u64) -> Value {
    let slots = slots(running, left, room);
    let per_hour = if seconds == 0 {
        0
    } else {
        verified.saturating_mul(3600) / seconds
    };
    json!({"slots": slots, "verified_per_hour": per_hour})
}
