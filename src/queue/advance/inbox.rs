//! Only the current child of a pinned plan can run. Promotion history is
//! authoritative after a crash between publication and a progress update.
use super::*;
use std::{
    ffi::OsStr,
    io::Write,
    os::fd::OwnedFd,
    sync::atomic::{AtomicU64, Ordering},
};

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
enum State {
    #[default]
    Queued,
    Waiting,
    Verified,
    AlreadyPassing,
    BudgetExhausted,
    NoMatchingAction,
    Stopped,
    Cancelled,
    Invalid,
}

#[derive(Serialize, Deserialize, Default)]
struct Progress {
    status: State,
    passed: Option<usize>,
    promotions: Vec<String>,
    units: u64,
    promoted_units: Option<u64>,
    job: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ticket {
    id: String,
    plan: PathBuf,
    plan_sha256: String,
    pool_sha256: String,
    budget: u32,
    checks: usize,
    progress: Progress,
}

mod sys {
    #[cfg(target_os = "macos")]
    use std::{ffi::c_void, os::fd::IntoRawFd, ptr::addr_of, slice};
    use std::{
        ffi::{CString, OsStr, OsString, c_char, c_int, c_uint},
        fs::File,
        io,
        os::{
            fd::{AsRawFd, FromRawFd, OwnedFd},
            unix::ffi::OsStrExt,
        },
        path::Path,
    };

    #[cfg(target_os = "macos")]
    type Mode = u16;
    #[cfg(target_os = "linux")]
    type Mode = u32;

    #[cfg(target_os = "macos")]
    const O_NONBLOCK: c_int = 0x0004;
    #[cfg(target_os = "macos")]
    const O_CREAT: c_int = 0x0200;
    #[cfg(target_os = "macos")]
    const O_EXCL: c_int = 0x0800;
    #[cfg(target_os = "macos")]
    const O_NOFOLLOW: c_int = 0x0100;
    #[cfg(target_os = "macos")]
    const O_DIRECTORY: c_int = 0x10_0000;
    #[cfg(target_os = "macos")]
    const O_CLOEXEC: c_int = 0x100_0000;
    #[cfg(target_os = "macos")]
    const AT_FDCWD: c_int = -2;
    #[cfg(target_os = "macos")]
    const AT_REMOVEDIR: c_int = 0x0080;
    #[cfg(target_os = "macos")]
    const ELOOP: i32 = 62;

    #[cfg(target_os = "linux")]
    const O_NONBLOCK: c_int = 0x0800;
    #[cfg(target_os = "linux")]
    const O_CREAT: c_int = 0x0040;
    #[cfg(target_os = "linux")]
    const O_EXCL: c_int = 0x0080;
    #[cfg(all(target_os = "linux", any(target_arch = "aarch64", target_arch = "arm")))]
    const O_NOFOLLOW: c_int = 0x8000;
    #[cfg(all(
        target_os = "linux",
        not(any(target_arch = "aarch64", target_arch = "arm"))
    ))]
    const O_NOFOLLOW: c_int = 0x2_0000;
    #[cfg(all(target_os = "linux", any(target_arch = "aarch64", target_arch = "arm")))]
    const O_DIRECTORY: c_int = 0x4000;
    #[cfg(all(
        target_os = "linux",
        not(any(target_arch = "aarch64", target_arch = "arm"))
    ))]
    const O_DIRECTORY: c_int = 0x1_0000;
    #[cfg(target_os = "linux")]
    const O_CLOEXEC: c_int = 0x8_0000;
    #[cfg(target_os = "linux")]
    const AT_FDCWD: c_int = -100;
    #[cfg(target_os = "linux")]
    const AT_REMOVEDIR: c_int = 0x0200;
    #[cfg(target_os = "linux")]
    const ELOOP: i32 = 40;

    const O_RDONLY: c_int = 0;
    const O_WRONLY: c_int = 1;
    const ENXIO: i32 = 6;

    #[cfg(target_os = "macos")]
    #[repr(C)]
    #[allow(dead_code)]
    struct Dirent {
        d_ino: u64,
        d_seekoff: u64,
        d_reclen: u16,
        d_namlen: u16,
        d_type: u8,
        d_name: [u8; 1024],
    }

    unsafe extern "C" {
        fn openat(dirfd: c_int, path: *const c_char, oflag: c_int, ...) -> c_int;
        fn mkdirat(dirfd: c_int, path: *const c_char, mode: Mode) -> c_int;
        fn unlinkat(dirfd: c_int, path: *const c_char, flag: c_int) -> c_int;
        fn renameat(
            olddirfd: c_int,
            oldpath: *const c_char,
            newdirfd: c_int,
            newpath: *const c_char,
        ) -> c_int;
    }

    #[cfg(target_os = "macos")]
    unsafe extern "C" {
        #[cfg_attr(target_arch = "x86_64", link_name = "fdopendir$INODE64")]
        fn fdopendir(fd: c_int) -> *mut c_void;
        #[cfg_attr(target_arch = "x86_64", link_name = "readdir$INODE64")]
        fn readdir(dirp: *mut c_void) -> *const Dirent;
        fn closedir(dirp: *mut c_void) -> c_int;
        fn __error() -> *mut c_int;
    }

    fn cstr(s: &OsStr) -> io::Result<CString> {
        CString::new(s.as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid path"))
    }

    pub(super) fn is_loop(e: &io::Error) -> bool {
        e.raw_os_error() == Some(ELOOP)
    }

    pub(super) fn is_not_real_dir(e: &io::Error) -> bool {
        is_loop(e) || e.kind() == io::ErrorKind::NotADirectory
    }

    pub(super) fn is_non_regular(e: &io::Error) -> bool {
        e.raw_os_error() == Some(ENXIO)
            || e.kind() == io::ErrorKind::IsADirectory
            || e.kind() == io::ErrorKind::InvalidInput
    }

    pub(super) fn open_dir_nofollow(path: &Path) -> io::Result<OwnedFd> {
        let c = cstr(path.as_os_str())?;
        let flags = O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK;
        let fd = unsafe { openat(AT_FDCWD, c.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    pub(super) fn open_dir_in(dir: &OwnedFd, name: &OsStr) -> io::Result<OwnedFd> {
        let c = cstr(name)?;
        let flags = O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK;
        let fd = unsafe { openat(dir.as_raw_fd(), c.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    pub(super) fn open_file_in(dir: &OwnedFd, name: &OsStr) -> io::Result<File> {
        let c = cstr(name)?;
        let flags = O_RDONLY | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK;
        let fd = unsafe { openat(dir.as_raw_fd(), c.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    pub(super) fn create_new_in(dir: &OwnedFd, name: &OsStr) -> io::Result<File> {
        let c = cstr(name)?;
        let flags = O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC;
        let fd = unsafe { openat(dir.as_raw_fd(), c.as_ptr(), flags, 0o644 as c_uint) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    pub(super) fn touch_in(dir: &OwnedFd, name: &OsStr) -> io::Result<()> {
        let c = cstr(name)?;
        let flags = O_WRONLY | O_CREAT | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK;
        let fd = unsafe { openat(dir.as_raw_fd(), c.as_ptr(), flags, 0o644 as c_uint) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let file = unsafe { File::from_raw_fd(fd) };
        if !file.metadata()?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid plan registration",
            ));
        }
        Ok(())
    }

    pub(super) fn mkdir_in(dir: &OwnedFd, name: &OsStr) -> io::Result<()> {
        let c = cstr(name)?;
        if unsafe { mkdirat(dir.as_raw_fd(), c.as_ptr(), 0o755 as Mode) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn unlink_in(dir: &OwnedFd, name: &OsStr, is_dir: bool) -> io::Result<()> {
        let c = cstr(name)?;
        let flag = if is_dir { AT_REMOVEDIR } else { 0 };
        if unsafe { unlinkat(dir.as_raw_fd(), c.as_ptr(), flag) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn rename_in(dir: &OwnedFd, from: &OsStr, to: &OsStr) -> io::Result<()> {
        let from = cstr(from)?;
        let to = cstr(to)?;
        if unsafe { renameat(dir.as_raw_fd(), from.as_ptr(), dir.as_raw_fd(), to.as_ptr()) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    pub(super) fn read_dir_names(dir: &OwnedFd) -> io::Result<Vec<OsString>> {
        let fd = open_dir_in(dir, OsStr::new("."))?;
        let raw = fd.into_raw_fd();
        let dirp = unsafe { fdopendir(raw) };
        if dirp.is_null() {
            let err = io::Error::last_os_error();
            drop(unsafe { OwnedFd::from_raw_fd(raw) });
            return Err(err);
        }
        struct Dir(*mut c_void);
        impl Drop for Dir {
            fn drop(&mut self) {
                unsafe {
                    closedir(self.0);
                }
            }
        }
        let guard = Dir(dirp);
        let mut names = Vec::new();
        loop {
            unsafe { *__error() = 0 };
            let entry = unsafe { readdir(guard.0) };
            if entry.is_null() {
                let err = unsafe { *__error() };
                if err != 0 {
                    return Err(io::Error::from_raw_os_error(err));
                }
                break;
            }
            let namlen = unsafe { (*entry).d_namlen as usize };
            let ptr = unsafe { addr_of!((*entry).d_name).cast::<u8>() };
            let bytes = unsafe { slice::from_raw_parts(ptr, namlen.min(1024)) };
            if bytes != b"." && bytes != b".." {
                names.push(OsStr::from_bytes(bytes).to_os_string());
            }
        }
        Ok(names)
    }

    #[cfg(target_os = "linux")]
    pub(super) fn read_dir_names(dir: &OwnedFd) -> io::Result<Vec<OsString>> {
        let path = format!("/proc/self/fd/{}", dir.as_raw_fd());
        let mut names = Vec::new();
        for item in std::fs::read_dir(path)? {
            names.push(item?.file_name());
        }
        Ok(names)
    }
}

fn ticket_name(id: &str) -> Result<String> {
    validate_id(id)?;
    ensure!(id.len() <= 80, "plan ID exceeds 80 characters");
    Ok(format!("{id}.json"))
}

fn open_registered_dir(q: &Queue, create: bool) -> Result<Option<OwnedFd>> {
    let dir = q.dir.join("registered");
    match sys::open_dir_nofollow(&dir) {
        Ok(fd) => Ok(Some(fd)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && create => {
            fs::create_dir_all(&q.dir)?;
            match fs::create_dir(&dir) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
            match sys::open_dir_nofollow(&dir) {
                Ok(fd) => Ok(Some(fd)),
                Err(e) if sys::is_not_real_dir(&e) => {
                    ensure!(false, "invalid plan registration directory");
                    unreachable!()
                }
                Err(e) => Err(e.into()),
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) if sys::is_not_real_dir(&e) => {
            ensure!(false, "invalid plan registration directory");
            unreachable!()
        }
        Err(e) => Err(e.into()),
    }
}

fn open_subdir(dir: &OwnedFd, name: &str) -> Result<Option<OwnedFd>> {
    open_subdir_os(dir, OsStr::new(name))
}

fn open_subdir_os(dir: &OwnedFd, name: &OsStr) -> Result<Option<OwnedFd>> {
    match sys::open_dir_in(dir, name) {
        Ok(fd) => Ok(Some(fd)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound || sys::is_not_real_dir(&e) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn entry_exists_in(dir: &OwnedFd, name: &str) -> Result<bool> {
    match sys::open_file_in(dir, OsStr::new(name)) {
        Ok(_) => Ok(true),
        Err(e) if sys::is_loop(&e) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn entry_present_in(dir: &OwnedFd, name: &str) -> bool {
    !matches!(
        sys::open_file_in(dir, OsStr::new(name)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound
    )
}

fn save_in(dir: &OwnedFd, name: &str, value: &impl Serialize) -> Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let bytes = serde_json::to_vec(value)?;
    let tmp = format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let tmp_os = OsStr::new(&tmp);
    let mut file = sys::create_new_in(dir, tmp_os)?;
    let write = file.write_all(&bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(e) = write {
        let _ = sys::unlink_in(dir, tmp_os, false);
        return Err(e.into());
    }
    if let Err(e) = sys::rename_in(dir, tmp_os, OsStr::new(name)) {
        let _ = sys::unlink_in(dir, tmp_os, false);
        return Err(e.into());
    }
    Ok(())
}

fn ticket(q: &Queue, id: &str) -> Result<Ticket> {
    let _ = ticket_name(id)?;
    let Some(dir) = open_registered_dir(q, false)? else {
        return Err(std::io::Error::from(std::io::ErrorKind::NotFound).into());
    };
    ticket_in(&dir, id)
}

fn ticket_in(dir: &OwnedFd, id: &str) -> Result<Ticket> {
    let name = ticket_name(id)?;
    let file = match sys::open_file_in(dir, OsStr::new(&name)) {
        Ok(file) => file,
        Err(e) if sys::is_loop(&e) => {
            ensure!(false, "invalid plan registration");
            unreachable!()
        }
        Err(e) => return Err(e.into()),
    };
    ensure!(file.metadata()?.is_file(), "invalid plan registration");
    let item: Ticket = serde_json::from_reader(file)?;
    // The file names a job to look up. Never follow it to another plan's work.
    let owned = |job: &String| (0..item.checks.min(32)).any(|n| *job == key(&item.id, n));
    ensure!(
        item.id == id && item.progress.job.as_ref().is_none_or(owned),
        "plan registration changed"
    );
    Ok(item)
}

impl Ticket {
    fn active(&self) -> bool {
        matches!(self.progress.status, State::Queued | State::Waiting)
    }

    fn closed(&self) -> bool {
        matches!(self.progress.status, State::Cancelled | State::Invalid)
    }

    fn report(&self) -> Value {
        let p = &self.progress;
        json!({
            "version":1,"id":self.id,"plan_sha256":self.plan_sha256,
            "checks":self.checks,"budget":self.budget,"status":p.status,
            "passed":p.passed,"promotions":p.promotions,"units":p.units,"job":p.job,
        })
    }
    fn ready(&self, q: &Queue) -> bool {
        let p = &self.progress;
        match p.status {
            State::Queued => true,
            State::Waiting | State::Stopped => {
                // Infrastructure holds can be explicitly retried. Never spin on a
                // blocked or uncertain child, or repeat a failed generation.
                let Some(job) = p.job.as_ref() else {
                    return true;
                };
                match q.get(job) {
                    Ok(e) => {
                        e.status == Status::Verified
                            || (p.status == State::Waiting && !e.resumable())
                    }
                    Err(_) => true,
                }
            }
            _ => false,
        }
    }
}

pub(super) fn authorized(p: &Producer) -> Result<bool> {
    let name = ticket_name(&p.opts.id)?;
    // Only an absent registration leaves the work unowned. An unreadable one fails below.
    if !p.opts.enqueue {
        let Some(dir) = open_registered_dir(p.queue, false)? else {
            return Ok(true);
        };
        if !entry_exists_in(&dir, &name)? {
            return Ok(true);
        }
    }
    let t = ticket(p.queue, &p.opts.id)?;
    Ok(t.plan_sha256 == p.suite.fingerprint
        && (if p.opts.enqueue {
            t.progress.status != State::Cancelled
        } else {
            p.opts.patch && t.progress.status == State::Verified
        }))
}

pub(super) fn register(p: &Producer) -> Result<Value> {
    let q = p.queue;
    let id = &p.opts.id;
    let name = ticket_name(id)?;
    let reply = |t: &Ticket, duplicate| -> Result<Value> {
        ensure!(
            t.plan_sha256 == p.suite.fingerprint,
            "plan ID belongs to different inputs; restore them or choose a different --id"
        );
        let mut result = t.report();
        result["duplicate"] = json!(duplicate);
        Ok(result)
    };
    if let Some(dir) = open_registered_dir(q, false)?
        && entry_exists_in(&dir, &name)?
    {
        return reply(&ticket_in(&dir, id)?, true);
    }
    // Serialize the transition from manual production to automatic work.
    let _plan = lock(&p.checkpoint.with_extension("lock"))?;
    let mut promoted = 0;
    if p.checkpoint.try_exists()? {
        let history: History = read(&p.checkpoint)?;
        promoted = history.promotions.len();
        ensure!(
            history.pending.is_none(),
            "finish pending manual work first"
        );
        ensure!(
            history.fingerprint == p.suite.fingerprint,
            "plan ID already used"
        );
    }
    let item = Ticket {
        id: id.clone(),
        plan: p.opts.plan.canonicalize()?,
        plan_sha256: p.suite.fingerprint.clone(),
        pool_sha256: p.suite.pool_sha256.clone(),
        budget: p.suite.plan.budget,
        checks: p.suite.missions.len(),
        progress: Progress::default(),
    };
    p.unchanged()?;
    let _edit = q.edit()?;
    let dir = open_registered_dir(q, true)?.context("invalid plan registration directory")?;
    if entry_exists_in(&dir, &name)? {
        return reply(&ticket_in(&dir, id)?, true);
    }
    // A manual producer may have crashed after publishing its next job
    // but before recording it. Never adopt a job without a plan binding.
    for index in promoted..item.checks {
        let job = key(id, index);
        ensure!(
            entry_missing(&q.path(&job))?,
            "unrecorded job {} blocks registration; register again with a different --id",
            job
        );
    }
    let open = match open_subdir(&dir, "open-v2")? {
        Some(open) => open,
        None => {
            rebuild_open_in(&dir)?;
            open_subdir(&dir, "open-v2")?.context("invalid plan registration directory")?
        }
    };
    match sys::touch_in(&open, OsStr::new(id)) {
        Ok(()) => {}
        Err(e) if sys::is_loop(&e) || sys::is_non_regular(&e) => {
            ensure!(false, "plan registration changed");
        }
        Err(e) => return Err(e.into()),
    }
    save_in(&dir, &name, &item)?;
    reply(&item, false)
}

pub(in crate::queue) fn cancel(q: &Queue, id: &str) -> Result<Value> {
    let _edit = q.edit()?;
    let name = ticket_name(id)?;
    let Some(dir) = open_registered_dir(q, false)? else {
        ensure!(
            false,
            "there is no plan called {id}. `spool queue status` lists them"
        );
        unreachable!()
    };
    match sys::open_file_in(&dir, OsStr::new(&name)) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            ensure!(
                false,
                "there is no plan called {id}. `spool queue status` lists them"
            );
            unreachable!()
        }
        // A symlink is treated as a damaged registration below.
        Err(e) if sys::is_loop(&e) => {}
        // One that cannot be opened may be whole, and would go on once it can be.
        Err(e) => return Err(e.into()),
    }
    let Ok(mut t) = ticket_in(&dir, id) else {
        // A damaged registration publishes nothing, but a begun child could go on.
        retract_in(q, &dir, id, 32)?;
        return Ok(json!({"version":1,"id":id,"status":State::Invalid}));
    };
    ensure!(
        t.active() || t.closed(),
        "{id} has ended already. `spool queue status` says how"
    );
    if t.active() {
        t.progress.status = State::Cancelled;
        save_in(&dir, &name, &t)?;
    }
    // A crash after that save can leave children, so always finish them.
    retract_in(q, &dir, id, t.checks)?;
    Ok(t.report())
}

fn retract(q: &Queue, id: &str, checks: usize) -> Result<()> {
    if cancel_children(q, id, checks)?
        && let Some(dir) = open_registered_dir(q, false)?
    {
        close_open_in(&dir, id)?;
    }
    Ok(())
}

fn retract_in(q: &Queue, dir: &OwnedFd, id: &str, checks: usize) -> Result<()> {
    if cancel_children(q, id, checks)? {
        close_open_in(dir, id)?;
    }
    Ok(())
}

fn cancel_children(q: &Queue, id: &str, checks: usize) -> Result<bool> {
    let mut all_closed = true;
    // Publication can precede a progress update. Bound the search by the plan length.
    for n in 0..checks.min(32) {
        let job = key(id, n);
        if entry_missing(&q.path(&job))? {
            break;
        }
        match q.get(&job) {
            Ok(e) if e.plan.as_deref() == Some(id) => {
                all_closed &= cancel_child(q, &e)?;
            }
            Ok(_) => {}
            Err(_) => all_closed = false,
        }
    }
    Ok(all_closed)
}

fn remove_entry_in(dir: &OwnedFd, name: &OsStr) -> Result<()> {
    if let Some(sub) = open_subdir_os(dir, name)? {
        for child in sys::read_dir_names(&sub)? {
            remove_entry_in(&sub, &child)?;
        }
        drop(sub);
        match sys::unlink_in(dir, name, true) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    } else {
        match sys::unlink_in(dir, name, false) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}

fn rebuild_open_in(dir: &OwnedFd) -> Result<()> {
    // Index every earlier plan too, and publish the index only once it is whole.
    // A symlink here points at another directory; replace the link, not its target.
    let next = OsStr::new("open-v2.next");
    let open = OsStr::new("open-v2");
    remove_entry_in(dir, next)?;
    sys::mkdir_in(dir, next)?;
    let next_fd = open_subdir_os(dir, next)?.context("invalid plan registration directory")?;
    for earlier in ids_in(dir)? {
        if ticket_in(dir, &earlier).map_or(true, |t| t.active() || t.closed()) {
            sys::touch_in(&next_fd, OsStr::new(&earlier))?;
        }
    }
    drop(next_fd);
    match sys::unlink_in(dir, open, false) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    sys::rename_in(dir, next, open)?;
    Ok(())
}

fn ids(q: &Queue) -> Result<BTreeSet<String>> {
    let Some(dir) = open_registered_dir(q, false)? else {
        return Ok(BTreeSet::new());
    };
    ids_in(&dir)
}

fn ids_in(dir: &OwnedFd) -> Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    for name in sys::read_dir_names(dir)? {
        if let Some(id) = name.to_str().and_then(|s| s.strip_suffix(".json"))
            && validate_id(id).is_ok()
            && id.len() <= 80
        {
            names.insert(id.to_owned());
        }
    }
    Ok(names)
}

fn entry_missing(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e.into()),
    }
}

fn close_open_in(dir: &OwnedFd, id: &str) -> Result<()> {
    let _ = ticket_name(id)?;
    // Removing through a symlink would delete another directory's file.
    let Some(open) = open_subdir(dir, "open-v2")? else {
        return Ok(());
    };
    match sys::unlink_in(&open, OsStr::new(id), false) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

fn open_ids(q: &Queue) -> Result<BTreeSet<String>> {
    let Some(dir) = open_registered_dir(q, false)? else {
        return Ok(BTreeSet::new());
    };
    // A symlink would list another directory and hide plans that are still open.
    let open = match open_subdir(&dir, "open-v2")? {
        Some(open) => open,
        None => {
            let _edit = q.edit()?;
            let dir =
                open_registered_dir(q, true)?.context("invalid plan registration directory")?;
            match open_subdir(&dir, "open-v2")? {
                Some(open) => open,
                None => {
                    rebuild_open_in(&dir)?;
                    open_subdir(&dir, "open-v2")?.context("invalid plan registration directory")?
                }
            }
        }
    };
    let mut names = BTreeSet::new();
    for name in sys::read_dir_names(&open)? {
        if let Some(id) = name.to_str()
            && validate_id(id).is_ok()
            && id.len() <= 80
        {
            names.insert(id.to_owned());
        }
    }
    Ok(names)
}

pub(in crate::queue) fn summarize(
    q: &Queue,
    summary: &mut Value,
    omitted: impl Fn(&str) -> Result<Option<Value>>,
) -> Result<()> {
    let mut plans = Map::new();
    let jobs: Map<_> = summary["jobs"]
        .as_array()
        .context("missing jobs")?
        .iter()
        .filter_map(|j| Some((j["id"].as_str()?.to_owned(), j)))
        .collect();
    for id in ids(q)? {
        let Ok(t) = ticket(q, &id) else {
            plans.insert(id, json!({"status":"invalid"}));
            continue;
        };
        let mut row = t.report();
        if let Some(name) = t.progress.job.as_ref() {
            let extra;
            let job = match jobs.get(name) {
                Some(job) => Some(*job),
                None => {
                    extra = omitted(name)?;
                    extra.as_ref()
                }
            };
            if let Some(job) = job {
                row["job_status"] = job["status"].clone();
                if let (Some(spent), Some(units)) =
                    (t.progress.promoted_units, job["units"].as_u64())
                {
                    row["units"] = json!(spent.saturating_add(units));
                }
            }
        }
        plans.insert(id, row);
    }
    if !plans.is_empty() {
        summary["plans"] = json!(plans);
    }
    Ok(())
}

#[derive(Default)]
pub(in crate::queue) struct Inbox {
    // Completed registrations cannot be reopened. Keep their receipts off
    // the hot path for the remainder of a long-running shift.
    done: BTreeSet<String>,
}

impl Inbox {
    pub(in crate::queue) fn ready(
        &mut self,
        q: &Queue,
        pool_hash: &str,
        skipped: &mut Map<String>,
    ) -> Result<Vec<String>> {
        let mut ready = vec![];
        for id in open_ids(q)? {
            if self.done.contains(&id) {
                continue;
            }
            let Ok(t) = ticket(q, &id) else {
                if let Some(dir) = open_registered_dir(q, false)? {
                    let name = ticket_name(&id)?;
                    if entry_present_in(&dir, &name) {
                        ready.push(id.clone());
                        self.done.insert(id);
                    } else {
                        let _edit = q.edit()?;
                        if let Some(dir) = open_registered_dir(q, false)?
                            && !entry_present_in(&dir, &name)
                        {
                            close_open_in(&dir, &id)?;
                        }
                    }
                }
                continue;
            };
            if !t.active() {
                // A crash can close a plan before its children. Finish that once.
                if t.closed() {
                    ready.push(id.clone());
                } else if let Some(dir) = open_registered_dir(q, false)? {
                    close_open_in(&dir, &id)?;
                }
                self.done.insert(id);
            } else if t.pool_sha256 != pool_hash {
                skipped.insert(format!("plan:{id}"), "pool_changed".into());
                self.done.insert(id);
            } else if t.ready(q) {
                ready.push(id);
            }
        }
        Ok(ready)
    }
}

pub(in crate::queue) fn step(
    q: &Queue,
    pool: &Pool,
    pool_path: &Path,
    id: &str,
    deadline: Option<Instant>,
    cancelled: &AtomicBool,
) -> Result<()> {
    let mut t = match ticket(q, id) {
        Ok(t) if !t.closed() => t,
        Ok(t) => {
            let _edit = q.edit()?;
            return retract(q, id, t.checks);
        }
        Err(_)
            if open_registered_dir(q, false)?
                .is_some_and(|dir| ticket_name(id).is_ok_and(|n| entry_present_in(&dir, &n))) =>
        {
            let _edit = q.edit()?;
            return retract(q, id, 32);
        }
        Err(e) => return Err(e),
    };
    if !t.ready(q) {
        return Ok(());
    }
    let opts = Options {
        plan: t.plan.clone(),
        id: id.to_owned(),
        wait_seconds: 0,
        patch: false,
        enqueue: true,
    };
    let generation = q.stop_generation()?;
    let advance = || -> Result<Option<Progress>> {
        let suite = Suite::load(&t.plan, pool)?;
        ensure!(suite.fingerprint == t.plan_sha256, "plan changed");
        let p = Producer {
            queue: q,
            pool,
            pool_path,
            opts: &opts,
            generation,
            cancelled,
            suite,
            checkpoint: q.dir.join("plans").join(format!("{id}.json")),
        };
        if !p.admission(deadline)? {
            return Ok(None);
        }
        let result = p.advance(deadline)?;
        if result["status"] == "ready" {
            return Ok(None);
        }
        Ok(Some(serde_json::from_value(result)?))
    };
    // One bad plan must neither prevent other work nor repeatedly run a
    // failed check. Keep private verifier output out of the queue summary.
    match advance() {
        Ok(Some(progress)) => t.progress = progress,
        Ok(None) => return Ok(()),
        Err(_) => t.progress.status = State::Invalid,
    }
    let _edit = q.edit()?;
    let dir = open_registered_dir(q, false)?.context("invalid plan registration")?;
    let prior = ticket_in(&dir, id)?;
    ensure!(
        prior.plan_sha256 == t.plan_sha256,
        "plan registration changed"
    );
    if prior.progress.status != State::Cancelled {
        // Retract first, so a crash here leaves the plan open for another step.
        let all_closed = if t.progress.status == State::Invalid {
            cancel_children(q, id, t.checks)?
        } else {
            true
        };
        save_in(&dir, &ticket_name(id)?, &t)?;
        if all_closed && !t.active() {
            close_open_in(&dir, id)?;
        }
    }
    Ok(())
}

// Called with the admission lock immediately before each claim.
pub(in crate::queue) fn claimable(q: &Queue, e: &Entry, pool: &Pool) -> Result<bool> {
    let Some(id) = &e.plan else { return Ok(true) };
    let begun = e.binding.is_some();
    let Some(dir) = open_registered_dir(q, false)? else {
        return Ok(begun);
    };
    let name = ticket_name(id)?;
    let Ok(mut t) = ticket_in(&dir, id) else {
        if entry_present_in(&dir, &name) {
            cancel_child(q, e)?;
            return Ok(false);
        }
        return Ok(begun);
    };
    if t.closed() {
        cancel_child(q, e)?;
        return Ok(false);
    }
    if begun {
        return Ok(true);
    }
    // Publication precedes progress persistence. A crash in that interval
    // is recovered by step() before this child is eligible.
    if !matches!(t.progress.status, State::Waiting | State::Stopped)
        || t.progress.job.as_ref() != Some(&e.id)
    {
        return Ok(false);
    }
    if !Suite::load(&t.plan, pool).is_ok_and(|s| s.fingerprint == t.plan_sha256) {
        t.progress.status = State::Invalid;
        save_in(&dir, &name, &t)?;
        if cancel_child(q, e)? {
            close_open_in(&dir, id)?;
        }
        return Ok(false);
    }
    Ok(true)
}

/// One that an agent may still work on ends first. No shift goes on with it.
fn cancel_child(q: &Queue, e: &Entry) -> Result<bool> {
    if !e.open() {
        return Ok(true);
    }
    if q.idle(e)? {
        q.give_up(e, Some("plan_closed"))?;
        return Ok(true);
    }
    Ok(false)
}
