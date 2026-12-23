//! A shift that let go of the queue and still finishes the jobs it had begun.
//! The next one leaves those alone for as long as this one lives.
use super::Queue;
use crate::{
    spec::read,
    store::{held, lock, now, save},
};
use anyhow::Result;
use std::{
    collections::BTreeSet,
    ffi::OsStr,
    fs::{self, File},
    path::PathBuf,
};

/// Its jobs, beside a lock that ends with the process.
pub(super) struct Finishing {
    list: PathBuf,
    _lock: File,
}

impl Finishing {
    /// The caller holds the edit lock and the queue itself.
    pub(super) fn new(queue: &Queue, jobs: &BTreeSet<&str>) -> Result<Self> {
        let folder = queue.dir.join("finishing");
        fs::create_dir_all(&folder)?;
        let name = format!("{}-{}", now(), std::process::id());
        let list = folder.join(name).with_extension("json");
        save(&list, jobs)?;
        let _lock = lock(&list.with_extension("lock"))?;
        Ok(Self { list, _lock })
    }
    /// Only after the receipts of the others say how they ended.
    pub(super) fn keep(&self, jobs: &BTreeSet<&str>) -> Result<()> {
        save(&self.list, jobs)
    }
}

impl Drop for Finishing {
    fn drop(&mut self) {
        for end in ["json", "lock"] {
            let _ = fs::remove_file(self.list.with_extension(end));
        }
    }
}

impl Queue<'_> {
    fn finishing_lists(&self) -> Vec<PathBuf> {
        let files = fs::read_dir(self.dir.join("finishing"));
        let files = files.into_iter().flatten().filter_map(Result::ok);
        let files = files.map(|file| file.path());
        files
            .filter(|path| path.extension() == Some(OsStr::new("json")))
            .collect()
    }
    /// The jobs that an older shift still works on.
    pub(crate) fn finishing(&self) -> BTreeSet<String> {
        let lists = self.finishing_lists().into_iter();
        // Without the lock its shift has died, and its jobs are open like any other.
        let live = lists.filter(|list| held(&list.with_extension("lock")));
        // A list that is gone by now belongs to a shift that is done.
        let jobs = live.filter_map(|list| read::<BTreeSet<String>>(&list).ok());
        jobs.flatten().collect()
    }
    /// Remove what shifts that died have left. The caller holds the edit lock.
    pub(super) fn forget_dead_shifts(&self) {
        for list in self.finishing_lists() {
            let lock = list.with_extension("lock");
            if !held(&lock) {
                let _ = fs::remove_file(list).and_then(|()| fs::remove_file(lock));
            }
        }
    }
}
