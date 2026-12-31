//! What a factory keeps of its work: each job with its files as they were, and each run with
//! what its agents said. The history, the prices and the patches come from there, so nothing
//! removes it, and it only grows. After some months it is hundreds of thousands of files. So
//! what a folder takes is remembered, and only one that changed since is measured again.
use super::Kind;
use crate::{
    io_counts,
    spec::{Map, read},
    store::{save, spread},
};
use std::{
    fs::{self, Metadata},
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

pub(super) const KEPT: &str = "kept";
const FILE: &str = "kept.json";

/// When a folder changed last, in nanoseconds since 1970, and what it takes.
type Known = Map<Map<(u64, u64)>>;

/// Whatever a job or a run does ends with a new receipt or record, which changes the time
/// of its own folder.
pub(super) fn measure(state: &Path) -> Kind {
    let file = state.join(FILE);
    let known: Known = read(&file).unwrap_or_default();
    let (mut now, mut all) = (Known::new(), Kind::default());
    for place in ["queue/jobs", "runs"] {
        let old = known.get(place);
        let rows = spread(&folders(&state.join(place)), |path| {
            let name = path.file_name()?.to_str()?.to_owned();
            let info = fs::symlink_metadata(path).ok()?;
            // Zero right after a change. Another may come within the same tick of the clock.
            let at = changed(&info).unwrap_or(0);
            let same = old
                .and_then(|old| old.get(&name))
                .filter(|(was, _)| at > 0 && *was == at);
            Some((
                name,
                (
                    at,
                    same.map_or_else(|| size(&info) + weigh(path), |(_, bytes)| *bytes),
                ),
            ))
        });
        let rows: Map<_> = rows.into_iter().flatten().collect();
        all.items += rows.len() as u64;
        all.bytes += rows.values().map(|(_, bytes)| bytes).sum::<u64>();
        now.insert(place.into(), rows);
    }
    if now != known {
        // On a full disk the next look takes as long as this one, and says the same.
        let _ = save(&file, &now);
    }
    all
}

/// The real folders in a folder.
fn folders(dir: &Path) -> Vec<PathBuf> {
    let items = fs::read_dir(dir).into_iter().flatten().flatten();
    let items = items.inspect(|_| io_counts::entry(false, false));
    let real = items.filter(|item| item.file_type().is_ok_and(|kind| kind.is_dir()));
    real.map(|item| item.path()).collect()
}

fn changed(info: &Metadata) -> Option<u64> {
    let at = info.modified().ok()?;
    if at.elapsed().ok()? < Duration::from_secs(2) {
        return None;
    }
    let at = at.duration_since(UNIX_EPOCH).ok()?;
    at.as_nanos().try_into().ok()
}

/// All that lies in a folder. Of a link only the link itself counts.
fn weigh(dir: &Path) -> u64 {
    let items = fs::read_dir(dir).into_iter().flatten().flatten();
    items
        .filter_map(|item| {
            io_counts::entry(false, false);
            let info = item.metadata().ok()?;
            let within = if info.is_dir() {
                weigh(&item.path())
            } else {
                0
            };
            Some(size(&info) + within)
        })
        .sum()
}

/// What it takes on the disk, as in adapters/storage.py.
fn size(info: &Metadata) -> u64 {
    #[cfg(unix)]
    return std::os::unix::fs::MetadataExt::blocks(info) * 512;
    #[cfg(not(unix))]
    info.len()
}
