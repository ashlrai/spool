//! Widen how many jobs run while a pool still has usage. Unrelated changes
//! share one check run. A real empty pool stops the widening.

/// Next parallelism. It rises by one while usage remains and room is left,
/// and falls to none when the pool is empty.
pub fn next(current: usize, remaining: u64, room: usize) -> usize {
    if remaining == 0 {
        0
    } else {
        current.saturating_add(1).min(room.max(1))
    }
}

pub struct Change<'a> {
    pub id: &'a str,
    pub files: &'a [&'a str],
}

/// Changes that touch no file in common share one check run.
pub fn batches<'a>(changes: &'a [Change<'a>]) -> Vec<Vec<&'a str>> {
    let mut groups: Vec<Vec<&Change<'a>>> = Vec::new();
    for change in changes {
        let apart = |group: &[&Change<'a>]| {
            group
                .iter()
                .all(|other| other.files.iter().all(|file| !change.files.contains(file)))
        };
        if let Some(group) = groups.iter_mut().find(|group| apart(group)) {
            group.push(change);
        } else {
            groups.push(vec![change]);
        }
    }
    groups
        .into_iter()
        .map(|group| group.into_iter().map(|change| change.id).collect())
        .collect()
}

/// Verified results in one hour, from a count and the seconds it took.
pub fn per_hour(verified: u64, seconds: u64) -> u64 {
    if seconds == 0 {
        0
    } else {
        verified.saturating_mul(3600) / seconds
    }
}
