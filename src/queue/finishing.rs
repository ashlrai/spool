//! A shift that let go of the queue and still finishes the jobs it had begun.
//! The next one leaves those alone for as long as this one lives.
use super::{Queue, open_receipt};
use crate::store::{held, now, replace, sync_directory};
use anyhow::{Result, anyhow, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::Duration,
};

static NEXT_SEQ: AtomicU64 = AtomicU64::new(0);
const MAX_STEM_ATTEMPTS: usize = 1024;
const LOCK_ATTEMPTS: usize = 40;
const LOCK_WAIT: Duration = Duration::from_millis(1);
/// How long a shift may take between two files before somebody takes them for broken.
const PATIENCE: Duration = Duration::from_secs(2);

/// Checked view of jobs owned by older shifts. `Unknown` fails closed.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Inventory {
    Known(BTreeSet<String>),
    Unknown,
}

/// The file that keeps one look at these shifts from telling anything.
enum Half {
    /// One of them writes it just now.
    Changing(PathBuf),
    /// Nobody does, or it cannot be read.
    Broken(PathBuf),
}

impl Inventory {
    pub(crate) fn is_known(&self) -> bool {
        matches!(self, Self::Known(_))
    }

    /// How many are known.
    pub(crate) fn len(&self) -> usize {
        match self {
            Self::Known(jobs) => jobs.len(),
            Self::Unknown => 0,
        }
    }

    pub(crate) fn protects(&self, id: &str) -> bool {
        match self {
            Self::Known(jobs) => jobs.contains(id),
            Self::Unknown => true,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        matches!(self, Self::Known(jobs) if jobs.is_empty())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FileId {
    dev: u64,
    ino: u64,
}

impl FileId {
    #[cfg(unix)]
    fn of_file(file: &File) -> Result<Self> {
        use std::os::unix::fs::MetadataExt;
        let meta = file.metadata()?;
        ensure!(meta.is_file(), "expected regular finishing file");
        Ok(Self {
            dev: meta.dev(),
            ino: meta.ino(),
        })
    }

    #[cfg(windows)]
    fn of_file(file: &File) -> Result<Self> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, GetFileInformationByHandle,
        };
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: file owns its open handle and info is a writable typed buffer.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        ensure!(
            file.metadata()?.is_file() && info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "expected regular finishing file"
        );
        Ok(Self {
            dev: u64::from(info.dwVolumeSerialNumber),
            ino: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        })
    }

    #[cfg(unix)]
    fn of_path_nofollow(path: &Path) -> Result<Option<Self>> {
        use std::os::unix::fs::MetadataExt;
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_file() => Ok(Some(Self {
                dev: meta.dev(),
                ino: meta.ino(),
            })),
            Ok(_) => Ok(None),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    #[cfg(windows)]
    fn of_path_nofollow(path: &Path) -> Result<Option<Self>> {
        match open_finishing_file(path, false) {
            Ok(file) => Ok(Some(Self::of_file(&file)?)),
            Err(_) => Ok(None),
        }
    }
}

#[derive(Default)]
struct Pair {
    json: Option<PathBuf>,
    lock: Option<PathBuf>,
}

#[derive(Clone, Copy)]
enum EntryKind {
    Json,
    Lock,
}

fn is_digits(part: &str) -> bool {
    !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())
}

fn valid_stem(stem: &str) -> bool {
    let mut parts = stem.split('-');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(a), Some(b), None, None) => is_digits(a) && is_digits(b),
        (Some(a), Some(b), Some(c), None) => is_digits(a) && is_digits(b) && is_digits(c),
        _ => false,
    }
}

/// Neither a list nor a lock, such as what the Finder of a Mac leaves in a folder, or the
/// half of a save by an older version. It says nothing about a shift.
fn is_stray(name: &OsStr) -> bool {
    let end = Path::new(name).extension().and_then(OsStr::to_str);
    !matches!(end, Some("json" | "lock"))
}

fn parse_entry_name(name: &OsStr) -> Option<(&str, EntryKind)> {
    let name = name.to_str()?;
    if let Some(stem) = name.strip_suffix(".json") {
        valid_stem(stem).then_some((stem, EntryKind::Json))
    } else if let Some(stem) = name.strip_suffix(".lock") {
        valid_stem(stem).then_some((stem, EntryKind::Lock))
    } else {
        None
    }
}

fn is_absent(path: &Path) -> bool {
    matches!(fs::symlink_metadata(path), Err(e) if e.kind() == io::ErrorKind::NotFound)
}

fn create_exclusive_lock(path: &Path) -> io::Result<File> {
    let mut options = File::options();
    options.read(true).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    options.open(path)
}

#[cfg(unix)]
fn open_finishing_file(path: &Path, write: bool) -> Result<File> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let file = File::options()
        .read(true)
        .write(write)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.nlink() == 1,
        "aliased finishing file"
    );
    Ok(file)
}

#[cfg(windows)]
fn open_finishing_file(path: &Path, write: bool) -> Result<File> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
        GetFileInformationByHandle,
    };
    let file = File::options()
        .read(true)
        .write(write)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file owns its open handle and info is a writable typed buffer.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    ensure!(
        file.metadata()?.is_file()
            && info.nNumberOfLinks == 1
            && info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "aliased finishing file"
    );
    Ok(file)
}

/// A read-only shared guard on an existing regular lock, with its identity checked.
/// This does not create the lock or wait for a writer.
pub(super) fn read_guard(path: &Path) -> Option<File> {
    let file = open_finishing_file(path, false).ok()?;
    let id = FileId::of_file(&file).ok()?;
    file.try_lock_shared().ok()?;
    same_single_link_file(path, id).then_some(file)
}

fn same_single_link_file(path: &Path, expected: FileId) -> bool {
    open_finishing_file(path, false)
        .and_then(|file| FileId::of_file(&file))
        .is_ok_and(|id| id == expected)
}

fn write_list_with(
    stage_dir: &Path,
    folder: &Path,
    list: &Path,
    jobs: &BTreeSet<&str>,
    sync: impl FnOnce(&Path) -> Result<()>,
) -> std::result::Result<FileId, (anyhow::Error, Option<FileId>)> {
    let raw = serde_json::to_vec_pretty(jobs).map_err(|e| (e.into(), None))?;
    let mut temp = tempfile::NamedTempFile::new_in(stage_dir).map_err(|e| (e.into(), None))?;
    temp.write_all(&raw).map_err(|e| (e.into(), None))?;
    let list_id = FileId::of_file(temp.as_file()).map_err(|e| (e, None))?;
    crate::io_counts::written(raw.len());
    replace(temp, list).map_err(|e| (e, None))?;
    if let Err(err) = sync(folder) {
        return Err((err, Some(list_id)));
    }
    Ok(list_id)
}

fn read_list(path: &Path) -> Result<(FileId, BTreeSet<String>)> {
    let mut file = open_receipt(path)?;
    let id = FileId::of_file(&file)?;
    let mut raw = String::new();
    file.read_to_string(&mut raw)?;
    Ok((id, serde_json::from_str(&raw)?))
}

/// Unlinks `path` only if its no-follow identity matches `expected`.
/// Returns true only when `path` is positively absent afterward.
fn unlink_if_same(path: &Path, expected: FileId) -> bool {
    if is_absent(path) {
        return true;
    }
    if !matches!(FileId::of_path_nofollow(path), Ok(Some(id)) if id == expected) {
        return false;
    }
    match fs::remove_file(path) {
        Ok(()) => true,
        Err(e) if e.kind() == io::ErrorKind::NotFound => true,
        Err(_) => false,
    }
}

fn release_lock_if_same(lock_path: &Path, lock_id: FileId, lock: &mut Option<File>) {
    #[cfg(windows)]
    {
        if matches!(FileId::of_path_nofollow(lock_path), Ok(Some(id)) if id == lock_id) {
            lock.take();
            let _ = unlink_if_same(lock_path, lock_id);
        } else {
            lock.take();
        }
    }
    #[cfg(not(windows))]
    {
        let _ = unlink_if_same(lock_path, lock_id);
        lock.take();
    }
}

fn acquire_exclusive_lock(lock: &File, attempts: usize, wait: Duration) -> Result<()> {
    for attempt in 0..attempts {
        match lock.try_lock() {
            Ok(()) => return Ok(()),
            Err(fs::TryLockError::WouldBlock) if attempt + 1 < attempts => thread::sleep(wait),
            Err(e) => return Err(anyhow!("failed to lock finishing shift: {e}")),
        }
    }
    Err(anyhow!("failed to lock finishing shift: would block"))
}

fn allocate_stem(
    folder: &Path,
    stamp: u64,
    pid: u32,
    counter: &AtomicU64,
    max_attempts: usize,
) -> Result<(PathBuf, PathBuf, File)> {
    for _ in 0..max_attempts {
        let seq = counter.fetch_add(1, Ordering::Relaxed);
        let stem = if seq == 0 {
            format!("{stamp}-{pid}")
        } else {
            format!("{stamp}-{pid}-{seq}")
        };
        let lock_path = folder.join(format!("{stem}.lock"));
        let list = folder.join(format!("{stem}.json"));
        // Create a fresh stem only when both paths are absent; preserve any orphan .json.
        match fs::symlink_metadata(&list) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Ok(_) => continue,
            Err(e) => return Err(e.into()),
        }
        match create_exclusive_lock(&lock_path) {
            Ok(file) => return Ok((lock_path, list, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Err(anyhow!("failed to allocate unique finishing stem"))
}

/// Its jobs, beside a lock that ends with the process.
pub(super) struct Finishing {
    dir: PathBuf,
    list: PathBuf,
    lock_path: PathBuf,
    lock_id: FileId,
    list_id: FileId,
    lock: Option<File>,
}

impl Finishing {
    /// The caller holds the edit lock and the queue itself.
    pub(super) fn new(queue: &Queue, jobs: &BTreeSet<&str>) -> Result<Self> {
        Self::new_with_sync(queue, jobs, sync_directory)
    }

    fn new_with_sync(
        queue: &Queue,
        jobs: &BTreeSet<&str>,
        sync: impl FnOnce(&Path) -> Result<()>,
    ) -> Result<Self> {
        let folder = queue.dir.join("finishing");
        match fs::symlink_metadata(&folder) {
            Ok(meta) => ensure!(meta.is_dir(), "invalid finishing folder"),
            Err(e) if e.kind() == io::ErrorKind::NotFound => fs::create_dir_all(&folder)?,
            Err(e) => return Err(e.into()),
        }
        let (lock_path, list, lock) = allocate_stem(
            &folder,
            now(),
            std::process::id(),
            &NEXT_SEQ,
            MAX_STEM_ATTEMPTS,
        )?;
        let lock_id = FileId::of_file(&lock)?;
        let mut lock = Some(lock);
        if let Err(err) = acquire_exclusive_lock(
            lock.as_ref().expect("finishing lock open"),
            LOCK_ATTEMPTS,
            LOCK_WAIT,
        ) {
            if is_absent(&list) {
                release_lock_if_same(&lock_path, lock_id, &mut lock);
            }
            return Err(err);
        }
        let list_id = match write_list_with(&queue.dir, &folder, &list, jobs, sync) {
            Ok(id) => id,
            Err((err, placed_id)) => {
                let json_absent = match placed_id {
                    Some(id) => unlink_if_same(&list, id),
                    None => is_absent(&list),
                };
                if json_absent {
                    release_lock_if_same(&lock_path, lock_id, &mut lock);
                }
                return Err(err);
            }
        };
        Ok(Self {
            dir: queue.dir.clone(),
            list,
            lock_path,
            lock_id,
            list_id,
            lock,
        })
    }

    /// Only after the receipts of the others say how they ended.
    pub(super) fn keep(&mut self, jobs: &BTreeSet<&str>) -> Result<()> {
        self.keep_with_sync(jobs, sync_directory)
    }

    fn keep_with_sync(
        &mut self,
        jobs: &BTreeSet<&str>,
        sync: impl FnOnce(&Path) -> Result<()>,
    ) -> Result<()> {
        ensure!(
            same_single_link_file(&self.lock_path, self.lock_id),
            "finishing lock was replaced"
        );
        ensure!(
            same_single_link_file(&self.list, self.list_id),
            "finishing receipt was replaced"
        );
        let folder = self.dir.join("finishing");
        match write_list_with(&self.dir, &folder, &self.list, jobs, sync) {
            Ok(id) => {
                self.list_id = id;
                Ok(())
            }
            Err((err, placed_id)) => {
                if let Some(id) = placed_id {
                    self.list_id = id;
                }
                Err(err)
            }
        }
    }
}

impl Drop for Finishing {
    fn drop(&mut self) {
        if unlink_if_same(&self.list, self.list_id) {
            release_lock_if_same(&self.lock_path, self.lock_id, &mut self.lock);
        }
        self.lock.take();
    }
}

/// What the files say once nobody is at work on them. Only the rests between the looks count:
/// on a busy computer a single look can take longer than all of them, and says nothing about
/// the shift that writes.
fn settled(
    mut look: impl FnMut() -> std::result::Result<BTreeSet<String>, Half>,
) -> Result<BTreeSet<String>> {
    let (mut waited, mut wait) = (Duration::ZERO, LOCK_WAIT);
    loop {
        match look() {
            Ok(jobs) => return Ok(jobs),
            Err(Half::Changing(_)) if waited < PATIENCE => thread::sleep(wait),
            Err(Half::Changing(file) | Half::Broken(file)) => anyhow::bail!(
                "nothing new starts, because {} does not say which jobs an older shift still \
                 finishes. If no other Spool works here, move it away",
                file.display()
            ),
        }
        waited += wait;
        wait = (wait * 2).min(Duration::from_millis(50));
    }
}

impl Queue<'_> {
    /// Fails with the file or folder that no shift can have made.
    fn scan_finishing_entries(&self) -> std::result::Result<BTreeMap<String, Pair>, PathBuf> {
        let folder = self.dir.join("finishing");
        let entries = match fs::symlink_metadata(&folder) {
            Ok(meta) if !meta.is_dir() => return Err(folder),
            Ok(_) => fs::read_dir(&folder),
            Err(e) => Err(e),
        };
        let entries = match entries {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
            Err(_) => return Err(folder),
        };
        let mut pairs: BTreeMap<String, Pair> = BTreeMap::new();
        for item in entries {
            let entry = item.map_err(|_| folder.clone())?;
            if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
                return Err(entry.path());
            }
            let file_name = entry.file_name();
            if is_stray(&file_name) {
                continue;
            }
            let Some((stem, kind)) = parse_entry_name(&file_name) else {
                return Err(entry.path());
            };
            let slot = pairs.entry(stem.to_owned()).or_default();
            match kind {
                EntryKind::Json => slot.json = Some(entry.path()),
                EntryKind::Lock => slot.lock = Some(entry.path()),
            }
        }
        Ok(pairs)
    }

    /// The jobs that an older shift still works on. One that begins, drops a job or ends
    /// just now changes its files one after the other, so who sees half of that looks again.
    pub(crate) fn finishing(&self) -> Inventory {
        self.known_finishing()
            .map_or(Inventory::Unknown, Inventory::Known)
    }

    /// The same, or an error that names the file in the way.
    pub(super) fn known_finishing(&self) -> Result<BTreeSet<String>> {
        settled(|| self.look_at_finishing())
    }

    fn look_at_finishing(&self) -> std::result::Result<BTreeSet<String>, Half> {
        // What was there a moment ago and is gone was taken away by its owner. On Windows
        // it keeps its name until that is over, and nobody can open it meanwhile.
        let gone = |path: &Path| match is_absent(path) || cfg!(windows) && File::open(path).is_err()
        {
            true => Half::Changing(path.into()),
            false => Half::Broken(path.into()),
        };
        let pairs = self.scan_finishing_entries().map_err(Half::Broken)?;
        let folder = self.dir.join("finishing");
        let mut live = BTreeSet::new();
        for (stem, pair) in pairs {
            let list = folder.join(format!("{stem}.json"));
            let Some(lock_path) = pair.lock else {
                // The list goes first, so nobody leaves one without its lock behind.
                return Err(gone(&list));
            };
            let broken = || Half::Broken(lock_path.clone());
            let lock = open_finishing_file(&lock_path, false).map_err(|_| gone(&lock_path))?;
            let lock_id = FileId::of_file(&lock).map_err(|_| broken())?;
            let is_held = match lock.try_lock_shared() {
                Ok(()) => false,
                Err(fs::TryLockError::WouldBlock) => true,
                Err(_) => return Err(broken()),
            };
            if pair.json.is_some() {
                // Its owner puts another one in its place each time.
                let (_, jobs) = read_list(&list).map_err(|_| match is_held {
                    true => Half::Changing(list.clone()),
                    false => gone(&list),
                })?;
                if is_held {
                    live.extend(jobs);
                }
            } else if is_held || !is_absent(&list) {
                // Somebody begins or ends. A lock that nobody holds and that has no list
                // is what a dead one left. `forget_dead_shifts` takes it away later.
                return Err(Half::Changing(lock_path));
            }
            if !same_single_link_file(&lock_path, lock_id) {
                return Err(gone(&lock_path));
            }
        }
        Ok(live)
    }

    /// Whether this process let go of the queue and only ends what it began.
    pub(crate) fn finishes(&self, process: u32) -> bool {
        let process = process.to_string();
        let own = |stem: &str| stem.split('-').nth(1) == Some(&*process);
        let entries = self.scan_finishing_entries().unwrap_or_default();
        let mut entries = entries.iter().filter(|(stem, _)| own(stem));
        entries.any(|(_, pair)| pair.lock.as_deref().is_some_and(held))
    }

    /// Remove what shifts that died have left. The caller holds the edit lock.
    pub(super) fn forget_dead_shifts(&self) {
        let folder = self.dir.join("finishing");
        if !fs::symlink_metadata(&folder).is_ok_and(|meta| meta.is_dir()) {
            return;
        }
        let Ok(entries) = fs::read_dir(&folder) else {
            return;
        };
        let mut pairs: BTreeMap<String, Pair> = BTreeMap::new();
        for item in entries.flatten() {
            if !item.file_type().is_ok_and(|ft| ft.is_file()) {
                continue;
            }
            let file_name = item.file_name();
            let Some((stem, kind)) = parse_entry_name(&file_name) else {
                continue;
            };
            let slot = pairs.entry(stem.to_owned()).or_default();
            match kind {
                EntryKind::Json => slot.json = Some(item.path()),
                EntryKind::Lock => slot.lock = Some(item.path()),
            }
        }
        for (stem, pair) in pairs {
            let Some(lock_path) = pair.lock else {
                continue;
            };
            let Ok(lock_file) = open_finishing_file(&lock_path, true) else {
                continue;
            };
            if lock_file.try_lock().is_err() {
                continue;
            }
            let Ok(lock_id) = FileId::of_file(&lock_file) else {
                continue;
            };
            let mut lock = Some(lock_file);
            match pair.json {
                Some(json_path) => {
                    let Ok((json_id, _)) = read_list(&json_path) else {
                        continue;
                    };
                    if !same_single_link_file(&lock_path, lock_id) {
                        continue;
                    }
                    if unlink_if_same(&json_path, json_id) {
                        release_lock_if_same(&lock_path, lock_id, &mut lock);
                    }
                }
                None => {
                    // Clean known-dead lock-only entries only under exclusive lock
                    // with fresh absent-list evidence.
                    let json_path = folder.join(format!("{stem}.json"));
                    if !is_absent(&json_path) || !same_single_link_file(&lock_path, lock_id) {
                        continue;
                    }
                    release_lock_if_same(&lock_path, lock_id, &mut lock);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    use tempfile::tempdir;

    #[test]
    fn normal_handover_keep_and_release_clean_up_completely() {
        let dir = tempdir().unwrap();
        let queue = Queue::new(dir.path());
        let mut first = Finishing::new(&queue, &BTreeSet::from(["job-a", "job-b"])).unwrap();
        let second = Finishing::new(&queue, &BTreeSet::from(["job-c"])).unwrap();
        assert_ne!(first.list, second.list);

        assert_eq!(
            queue.finishing(),
            Inventory::Known(BTreeSet::from([
                "job-a".into(),
                "job-b".into(),
                "job-c".into()
            ]))
        );

        first.keep(&BTreeSet::from(["job-b"])).unwrap();
        assert_eq!(
            queue.finishing(),
            Inventory::Known(BTreeSet::from(["job-b".into(), "job-c".into()]))
        );

        drop(first);
        assert_eq!(
            queue.finishing(),
            Inventory::Known(BTreeSet::from(["job-c".into()]))
        );

        drop(second);
        assert_eq!(queue.finishing(), Inventory::Known(BTreeSet::new()));
        assert_eq!(
            fs::read_dir(queue.dir.join("finishing")).unwrap().count(),
            0
        );
    }

    #[test]
    fn concurrent_writer_partial_receipt_window_fails_closed_without_cleanup() {
        let dir = tempdir().unwrap();
        let queue = Queue::new(dir.path());
        let folder = queue.dir.join("finishing");
        fs::create_dir_all(&folder).unwrap();

        let lock_path = folder.join("100-42.lock");
        let lock = create_exclusive_lock(&lock_path).unwrap();
        lock.try_lock().unwrap();

        assert_eq!(queue.finishing(), Inventory::Unknown);
        assert!(queue.finishing().protects("any-job"));
        assert!(!queue.finishing().is_empty());

        queue.forget_dead_shifts();
        assert!(lock_path.exists());

        let json_path = folder.join("100-42.json");
        write_list_with(
            &queue.dir,
            &folder,
            &json_path,
            &BTreeSet::from(["live-job"]),
            sync_directory,
        )
        .unwrap();
        assert_eq!(
            queue.finishing(),
            Inventory::Known(BTreeSet::from(["live-job".into()]))
        );
        drop(lock);
    }

    #[test]
    fn live_lock_rename_fails_closed_and_never_unlinks_replacement() {
        let dir = tempdir().unwrap();
        let queue = Queue::new(dir.path());
        let finishing = Finishing::new(&queue, &BTreeSet::from(["active-job"])).unwrap();

        let moved_lock = queue.dir.join("finishing").join("999-999.lock");
        fs::rename(&finishing.lock_path, &moved_lock).unwrap();
        assert_eq!(queue.finishing(), Inventory::Unknown);
        assert!(queue.finishing().protects("active-job"));

        queue.forget_dead_shifts();
        assert!(finishing.list.exists());
        assert!(moved_lock.exists());

        let replacement_list = finishing.list.clone();
        let replacement_lock = finishing.lock_path.clone();
        let staged_list = dir.path().join("replacement.json");
        let staged_lock = dir.path().join("replacement.lock");
        fs::write(&staged_list, "[\"replacement-job\"]").unwrap();
        fs::write(&staged_lock, "replacement-lock").unwrap();
        fs::rename(&staged_list, &replacement_list).unwrap();
        fs::rename(&staged_lock, &replacement_lock).unwrap();

        drop(finishing);
        assert_eq!(
            fs::read_to_string(&replacement_list).unwrap(),
            "[\"replacement-job\"]"
        );
        assert_eq!(
            fs::read_to_string(&replacement_lock).unwrap(),
            "replacement-lock"
        );
    }

    #[test]
    fn drop_never_removes_lock_when_json_unlink_is_refused() {
        let dir = tempdir().unwrap();
        let queue = Queue::new(dir.path());
        let finishing = Finishing::new(&queue, &BTreeSet::from(["active-job"])).unwrap();
        let list_path = finishing.list.clone();
        let lock_path = finishing.lock_path.clone();

        // Replace JSON with a guaranteed distinct inode so unlink_if_same(list) refuses.
        let staged = dir.path().join("other.json");
        fs::write(&staged, "[\"other-job\"]").unwrap();
        fs::rename(&staged, &list_path).unwrap();

        drop(finishing);
        // Because list was not positively removed, lock must NOT be unlinked into an orphan.
        assert!(list_path.exists());
        assert!(lock_path.exists());
    }

    #[test]
    fn write_after_rename_sync_failure_reconciles_new_and_keep() {
        let dir = tempdir().unwrap();
        let queue = Queue::new(dir.path());

        // In Finishing::new, sync failure after rename rolls back both JSON and lock cleanly.
        let err = Finishing::new_with_sync(&queue, &BTreeSet::from(["job-a"]), |_| {
            anyhow::bail!("simulated sync_directory failure")
        });
        assert!(err.is_err());
        assert_eq!(
            fs::read_dir(queue.dir.join("finishing")).unwrap().count(),
            0
        );
        assert_eq!(queue.finishing(), Inventory::Known(BTreeSet::new()));

        // In Finishing::keep, sync failure after rename updates list_id so Drop still cleans up.
        let mut live = Finishing::new(&queue, &BTreeSet::from(["job-a", "job-b"])).unwrap();
        let err = live.keep_with_sync(&BTreeSet::from(["job-b"]), |_| {
            anyhow::bail!("simulated sync_directory failure")
        });
        assert!(err.is_err());
        assert_eq!(
            queue.finishing(),
            Inventory::Known(BTreeSet::from(["job-b".into()]))
        );
        drop(live);
        assert_eq!(
            fs::read_dir(queue.dir.join("finishing")).unwrap().count(),
            0
        );
    }

    #[test]
    fn keep_refuses_to_overwrite_replaced_paths() {
        let dir = tempdir().unwrap();
        let queue = Queue::new(dir.path());
        let mut finishing = Finishing::new(&queue, &BTreeSet::from(["job-a", "job-b"])).unwrap();

        let staged = dir.path().join("other.json");
        fs::write(&staged, "[\"other\"]").unwrap();
        fs::rename(&staged, &finishing.list).unwrap();
        assert!(finishing.keep(&BTreeSet::from(["job-b"])).is_err());
        assert_eq!(fs::read_to_string(&finishing.list).unwrap(), "[\"other\"]");
    }

    #[test]
    fn stray_files_are_ignored_without_deletion_while_unsafe_names_fail_closed() {
        let dir = tempdir().unwrap();
        let queue = Queue::new(dir.path());
        let folder = queue.dir.join("finishing");
        fs::create_dir_all(&folder).unwrap();

        for name in [".tmpAb12Cd", ".DS_Store"] {
            let stray = folder.join(name);
            fs::write(&stray, "partial legacy save").unwrap();
            assert_eq!(queue.finishing(), Inventory::Known(BTreeSet::new()));
            queue.forget_dead_shifts();
            assert!(stray.exists());
        }

        // Malformed .tmp.json / unsafe names still fail closed.
        let bad_tmp = folder.join(".tmp.json");
        fs::write(&bad_tmp, "[\"job-x\"]").unwrap();
        assert_eq!(queue.finishing(), Inventory::Unknown);
        fs::remove_file(&bad_tmp).unwrap();

        let bad_name = folder.join("evil..name.json");
        fs::write(&bad_name, "[\"job-x\"]").unwrap();
        assert_eq!(queue.finishing(), Inventory::Unknown);
        queue.forget_dead_shifts();
        assert!(bad_name.exists());
        fs::remove_file(&bad_name).unwrap();

        #[cfg(unix)]
        {
            let target = dir.path().join("outside.json");
            fs::write(&target, "[\"job-x\"]").unwrap();
            let link = folder.join("100-1.json");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            fs::write(folder.join("100-1.lock"), "").unwrap();
            assert_eq!(queue.finishing(), Inventory::Unknown);
            fs::remove_file(&link).unwrap();
            fs::remove_file(folder.join("100-1.lock")).unwrap();

            let real = folder.join("100-2.json");
            fs::write(&real, "[\"job-x\"]").unwrap();
            fs::write(folder.join("100-2.lock"), "").unwrap();
            let alias = dir.path().join("hardlink.json");
            fs::hard_link(&real, &alias).unwrap();
            assert_eq!(queue.finishing(), Inventory::Unknown);
        }
    }

    #[test]
    fn stale_dead_pairs_and_dead_lock_only_are_cleaned_while_json_orphans_are_preserved() {
        let dir = tempdir().unwrap();
        let queue = Queue::new(dir.path());
        let folder = queue.dir.join("finishing");
        fs::create_dir_all(&folder).unwrap();

        // Stale dead complete pair.
        let dead_json = folder.join("100-1.json");
        let dead_lock = folder.join("100-1.lock");
        fs::write(&dead_json, "[\"dead-job\"]").unwrap();
        fs::write(&dead_lock, "").unwrap();

        // Known-dead lock-only entry (unlocked, absent .json) reports known no live jobs
        // so an existing running consumer is not wedged, while leaving the lock for cleanup.
        let dead_lock_only = folder.join("100-2.lock");
        fs::write(&dead_lock_only, "").unwrap();

        let live = Finishing::new(&queue, &BTreeSet::from(["live-job"])).unwrap();

        assert_eq!(
            queue.finishing(),
            Inventory::Known(BTreeSet::from(["live-job".into()]))
        );
        assert!(dead_lock_only.exists());

        #[cfg(unix)]
        {
            // An aliased (hard-linked) dead lock-only entry must still fail closed.
            let alias = dir.path().join("lock-alias");
            fs::hard_link(&dead_lock_only, &alias).unwrap();
            assert_eq!(queue.finishing(), Inventory::Unknown);
            fs::remove_file(&alias).unwrap();
            assert_eq!(
                queue.finishing(),
                Inventory::Known(BTreeSet::from(["live-job".into()]))
            );
        }

        queue.forget_dead_shifts();
        assert!(!dead_json.exists());
        assert!(!dead_lock.exists());
        assert!(!dead_lock_only.exists());
        assert!(live.list.exists());
        assert!(live.lock_path.exists());
        assert_eq!(
            queue.finishing(),
            Inventory::Known(BTreeSet::from(["live-job".into()]))
        );

        // JSON-only orphan is never cleaned and keeps finishing() unknown.
        let orphan_json = folder.join("100-3.json");
        fs::write(&orphan_json, "[\"orphan-job\"]").unwrap();
        assert_eq!(queue.finishing(), Inventory::Unknown);
        queue.forget_dead_shifts();
        assert!(orphan_json.exists());
        assert_eq!(queue.finishing(), Inventory::Unknown);
    }

    #[test]
    fn new_stem_preserves_existing_orphan_json() {
        let dir = tempdir().unwrap();
        let queue = Queue::new(dir.path());
        let folder = queue.dir.join("finishing");
        fs::create_dir_all(&folder).unwrap();

        let stamp = 424_241;
        let pid = 776;
        let counter = AtomicU64::new(0);
        let orphan = folder.join(format!("{stamp}-{pid}.json"));
        fs::write(&orphan, "[\"orphan-job\"]").unwrap();

        let (_lock_path, list, _lock) =
            allocate_stem(&folder, stamp, pid, &counter, MAX_STEM_ATTEMPTS).unwrap();
        assert_ne!(list, orphan);
        assert_eq!(fs::read_to_string(&orphan).unwrap(), "[\"orphan-job\"]");
    }

    #[test]
    fn stem_allocation_fails_fast_on_error_and_bounds_collisions() {
        let dir = tempdir().unwrap();
        let queue = Queue::new(dir.path());
        let folder = queue.dir.join("finishing");
        fs::create_dir_all(&folder).unwrap();

        // Bounded collision retry: pre-seed two consecutive stems and cap attempts at 2.
        let stamp = 424_242;
        let pid = 777;
        let counter = AtomicU64::new(0);
        fs::write(folder.join(format!("{stamp}-{pid}.json")), "[\"orphan\"]").unwrap();
        fs::write(folder.join(format!("{stamp}-{pid}-1.json")), "[\"orphan\"]").unwrap();
        let err = allocate_stem(&folder, stamp, pid, &counter, 2);
        assert!(err.is_err());

        // Non-NotFound metadata error (inaccessible directory) returns immediately instead of spinning.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let restricted = dir.path().join("restricted");
            fs::create_dir_all(&restricted).unwrap();
            fs::set_permissions(&restricted, fs::Permissions::from_mode(0o000)).unwrap();
            let result = allocate_stem(&restricted, stamp, pid, &counter, MAX_STEM_ATTEMPTS);
            fs::set_permissions(&restricted, fs::Permissions::from_mode(0o755)).unwrap();
            if unsafe { libc::geteuid() } != 0 {
                assert!(result.is_err());
            }
        }
    }

    #[test]
    fn exclusive_lock_acquisition_waits_for_brief_shared_reader_and_bounds_contention() {
        use std::sync::mpsc::channel;

        let dir = tempdir().unwrap();
        let lock_path = dir.path().join("100-1.lock");
        let writer = create_exclusive_lock(&lock_path).unwrap();
        // Another test can start a program at any moment, and until that has begun it holds
        // a copy of every lock, also of one that was just given back. So the reader waits.
        // A channel ends with the thread that has its other end, so a failure there fails
        // this test. At a barrier it would wait for good.
        let (held, holds) = channel();
        let read = |wait: Box<dyn FnOnce() + Send>| {
            let (path, held) = (lock_path.clone(), held.clone());
            thread::spawn(move || {
                let file = open_finishing_file(&path, false).unwrap();
                file.lock_shared().unwrap();
                held.send(()).unwrap();
                wait();
                drop(file);
            })
        };

        // Cooperative case: a concurrent shared-lock reader releases within the bounded window.
        let reader = read(Box::new(|| thread::sleep(Duration::from_millis(5))));
        holds.recv_timeout(Duration::from_secs(60)).unwrap();
        acquire_exclusive_lock(&writer, LOCK_ATTEMPTS, LOCK_WAIT).unwrap();
        reader.join().unwrap();
        drop(writer);

        // Bounded negative control: persistent shared lock fails fast instead of waiting forever.
        let writer = open_finishing_file(&lock_path, true).unwrap();
        let (release, released) = channel::<()>();
        let reader = read(Box::new(move || released.recv().unwrap()));
        holds.recv_timeout(Duration::from_secs(60)).unwrap();
        assert!(acquire_exclusive_lock(&writer, 3, Duration::from_millis(1)).is_err());
        release.send(()).unwrap();
        reader.join().unwrap();
    }

    #[test]
    fn a_shift_that_ends_a_job_at_that_moment_is_not_taken_for_a_broken_one() {
        let dir = tempdir().unwrap();
        let queue = Queue::new(dir.path());
        let end = Instant::now() + Duration::from_millis(500);
        thread::scope(|scope| {
            // It drops one job, then the other, and then there is another shift like it.
            scope.spawn(|| {
                while Instant::now() < end {
                    let mut old = Finishing::new(&queue, &BTreeSet::from(["one", "two"])).unwrap();
                    old.keep(&BTreeSet::from(["two"])).unwrap();
                    thread::sleep(Duration::from_millis(2));
                }
            });
            while Instant::now() < end {
                assert_ne!(queue.finishing(), Inventory::Unknown);
            }
        });
    }

    /// The one who looks can lose its turn for that long, too.
    #[test]
    fn a_look_that_takes_long_is_not_the_last_one() {
        let mut looks = 0;
        let jobs = settled(|| {
            looks += 1;
            if looks == 1 {
                thread::sleep(PATIENCE);
                return Err(Half::Changing("list".into()));
            }
            Ok(BTreeSet::new())
        });
        assert!(jobs.unwrap().is_empty());
    }

    /// On a busy computer a program can lose its turn between two steps, for longer than one
    /// would think.
    #[test]
    fn a_shift_that_takes_its_time_between_two_files_is_waited_for() {
        let dir = tempdir().unwrap();
        let queue = Queue::new(dir.path());
        drop(Finishing::new(&queue, &BTreeSet::new()).unwrap());
        let folder = queue.dir.join("finishing");
        let (lock_path, list, lock) =
            allocate_stem(&folder, now(), 1, &AtomicU64::new(0), 1).unwrap();
        lock.lock().unwrap();
        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(300));
                let jobs = BTreeSet::from(["one"]);
                write_list_with(&queue.dir, &folder, &list, &jobs, sync_directory)
                    .map_err(|(error, _)| error)
                    .unwrap();
            });
            let jobs = BTreeSet::from(["one".to_owned()]);
            assert_eq!(queue.finishing(), Inventory::Known(jobs));
        });
        // And the same when it ends.
        fs::remove_file(&list).unwrap();
        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(300));
                fs::remove_file(&lock_path).unwrap();
            });
            assert_eq!(queue.finishing(), Inventory::Known(BTreeSet::new()));
        });
    }

    /// Windows opens no file that is being taken away, although its name is still there.
    #[cfg(windows)]
    #[test]
    fn a_lock_that_windows_does_not_open_just_now_is_waited_for() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempdir().unwrap();
        let queue = Queue::new(dir.path());
        let shift = Finishing::new(&queue, &BTreeSet::from(["one"])).unwrap();
        let lock = shift.lock_path.clone();
        drop(shift);
        File::create(&lock).unwrap();
        let alone = File::options().read(true).share_mode(0).open(&lock);
        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(300));
                drop(alone.unwrap());
            });
            assert_eq!(queue.finishing(), Inventory::Known(BTreeSet::new()));
        });
    }

    #[test]
    fn mixed_old_and_new_versions_interoperate_in_both_directions() {
        let dir = tempdir().unwrap();
        let queue = Queue::new(dir.path());
        let folder = queue.dir.join("finishing");
        fs::create_dir_all(&folder).unwrap();

        // Legacy writer creates `<secs>-<pid>.lock` + `<secs>-<pid>.json`.
        let old_lock_path = folder.join("1700000000-4242.lock");
        let old_json_path = folder.join("1700000000-4242.json");
        let old_lock = crate::store::lock(&old_lock_path).unwrap();
        crate::store::save(&old_json_path, &BTreeSet::from(["legacy-job"])).unwrap();

        let new_shift = Finishing::new(&queue, &BTreeSet::from(["new-job"])).unwrap();

        assert_eq!(
            queue.finishing(),
            Inventory::Known(BTreeSet::from(["legacy-job".into(), "new-job".into()]))
        );

        let raw = fs::read_to_string(&new_shift.list).unwrap();
        let old_reader_view: BTreeSet<String> = serde_json::from_str(&raw).unwrap();
        assert_eq!(old_reader_view, BTreeSet::from(["new-job".into()]));
        assert!(crate::store::held(&new_shift.lock_path));

        drop(old_lock);
        // A program that another test starts right now holds a copy of it for a moment.
        let end = Instant::now() + std::time::Duration::from_secs(5);
        while crate::store::held(&old_lock_path) && Instant::now() < end {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(
            queue.finishing(),
            Inventory::Known(BTreeSet::from(["new-job".into()]))
        );
        queue.forget_dead_shifts();
        assert!(!old_json_path.exists());
        assert!(!old_lock_path.exists());
        assert!(new_shift.list.exists());
    }

    #[test]
    fn status_report_preserves_numeric_finishing_contract() {
        let dir = tempdir().unwrap();
        let queue = Queue::new(dir.path());

        let live = Finishing::new(&queue, &BTreeSet::from(["job-a", "job-b"])).unwrap();
        let mut known_report = serde_json::json!({});
        queue.tell_hold(&mut known_report).unwrap();
        assert_eq!(known_report["finishing"], serde_json::json!(2));
        assert!(known_report.get("finishing_unknown").is_none());
        drop(live);

        let folder = queue.dir.join("finishing");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("100-1.json"), "[\"orphan\"]").unwrap();
        let mut unknown_report = serde_json::json!({});
        queue.tell_hold(&mut unknown_report).unwrap();
        assert!(unknown_report.get("finishing").is_none());
        assert_eq!(unknown_report["finishing_unknown"], serde_json::json!(true));
    }
}
