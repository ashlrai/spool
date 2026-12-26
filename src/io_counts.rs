//! Counts payload I/O, file locks, walks over a pool and what is hashed at instrumented
//! boundaries.
use std::{
    path::PathBuf,
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
};

#[derive(Default)]
struct Counts {
    files_read: AtomicU64,
    files_written: AtomicU64,
    dir_entries_read: AtomicU64,
    queue_dir_entries_read: AtomicU64,
    run_dir_entries_read: AtomicU64,
    locks_taken: AtomicU64,
    bytes_read: AtomicU64,
    bytes_written: AtomicU64,
    agents_walked: AtomicU64,
    bytes_hashed: AtomicU64,
}

static ENABLED: OnceLock<Option<(PathBuf, Counts)>> = OnceLock::new();

pub(crate) fn start() {
    ENABLED.get_or_init(|| {
        std::env::var_os("SPOOL_IO_COUNTS_FILE")
            .map(|path| (PathBuf::from(path), Counts::default()))
    });
}

fn count(f: impl FnOnce(&Counts)) {
    if let Some(Some((_, counts))) = ENABLED.get() {
        f(counts);
    }
}

pub(crate) fn read(bytes: usize) {
    count(|c| {
        c.files_read.fetch_add(1, Relaxed);
        c.bytes_read.fetch_add(bytes as u64, Relaxed);
    });
}

pub(crate) fn written(bytes: usize) {
    count(|c| {
        c.files_written.fetch_add(1, Relaxed);
        c.bytes_written.fetch_add(bytes as u64, Relaxed);
    });
}

/// A walk over this many agents or accounts of a pool.
pub(crate) fn walked(many: usize) {
    count(|c| {
        c.agents_walked.fetch_add(many as u64, Relaxed);
    });
}

pub(crate) fn hashed(bytes: usize) {
    count(|c| {
        c.bytes_hashed.fetch_add(bytes as u64, Relaxed);
    });
}

pub(crate) fn entry(queue: bool, run: bool) {
    count(|c| {
        c.dir_entries_read.fetch_add(1, Relaxed);
        if queue {
            c.queue_dir_entries_read.fetch_add(1, Relaxed);
        }
        if run {
            c.run_dir_entries_read.fetch_add(1, Relaxed);
        }
    });
}

pub(crate) fn locked() {
    count(|c| {
        c.locks_taken.fetch_add(1, Relaxed);
    });
}

pub(crate) fn finish() -> std::io::Result<()> {
    let Some(Some((path, c))) = ENABLED.get() else {
        return Ok(());
    };
    let report = serde_json::json!({
        "files_read": c.files_read.load(Relaxed),
        "files_written": c.files_written.load(Relaxed),
        "dir_entries_read": c.dir_entries_read.load(Relaxed),
        "queue_dir_entries_read": c.queue_dir_entries_read.load(Relaxed),
        "run_dir_entries_read": c.run_dir_entries_read.load(Relaxed),
        "locks_taken": c.locks_taken.load(Relaxed),
        "bytes_read": c.bytes_read.load(Relaxed),
        "bytes_written": c.bytes_written.load(Relaxed),
        "agents_walked": c.agents_walked.load(Relaxed),
        "bytes_hashed": c.bytes_hashed.load(Relaxed),
    });
    std::fs::write(path, report.to_string())
}
