//! What a Git leaves behind that ends in the middle, such as with the power. It never takes
//! its own locks away again, and all that comes after it fails. Whoever is here has Spool's
//! lock for this folder, so nobody else works in it or on its branch.
use super::*;
#[cfg(target_os = "macos")]
use std::os::unix::ffi::OsStringExt;

/// A lock younger than this can belong to a Git that goes on without the Spool that started it.
const FRESH: Duration = Duration::from_secs(3);
/// How long such a Git may take.
const PATIENCE: Duration = Duration::from_secs(60);

/// Leaves a worktree that Git can use at `dir`, or none and room for a new one. In the
/// project's own `.git` only the lock of Spool's branch is touched. A person's Git can be at
/// work with any other.
pub(super) fn recover(repo: &Path, dir: &Path, branch: Option<&str>) -> Result<()> {
    if let Some(branch) = branch {
        let lock = format!("refs/heads/{branch}.lock");
        let path = said(repo, &["rev-parse", "--git-path", &lock])?;
        free(&repo.join(path), dir)?;
    }
    if usable(dir).is_none() && dir.is_dir() {
        // It can still be at it.
        let began = Instant::now();
        while works(dir) {
            patient(began, dir)?;
        }
        if notes(dir).is_some_and(|notes| !notes.exists()) {
            repair(repo, dir)?;
        }
        if usable(dir).is_none() {
            aside(dir)?;
        }
    }
    let notes = usable(dir);
    if notes.is_none() || branch.is_some() {
        forget(repo, dir)?;
    }
    for file in notes.iter().flat_map(fs::read_dir).flatten().flatten() {
        let file = file.path();
        if file.extension().is_some_and(|end| end == "lock") {
            free(&file, dir)?;
        }
    }
    Ok(())
}

fn said(repo: &Path, args: &[&str]) -> Result<String> {
    let out = transport::project_git(repo, args, &[], None)?;
    if !out.success {
        if let Some(why) = checks::unreadable(repo)? {
            bail!(why);
        }
        bail!("git {} failed in {}", args[0], repo.display());
    }
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

/// The folder in the project's `.git` where Git keeps what it knows about this worktree.
fn notes(dir: &Path) -> Option<PathBuf> {
    let said = fs::read_to_string(dir.join(".git")).ok()?;
    Some(dir.join(said.strip_prefix("gitdir: ")?.trim_end()))
}

/// The same, if Git can use them.
fn usable(dir: &Path) -> Option<PathBuf> {
    notes(dir).filter(|notes| whole(notes))
}

/// Whether Git had written all of its notes.
fn whole(notes: &Path) -> bool {
    let read = |name: &str| fs::read_to_string(notes.join(name)).unwrap_or_default();
    let has = |name: &&str| !read(name).trim().is_empty();
    ["HEAD", "commondir"].iter().all(has) && read("locked").trim() != "initializing"
}

/// Take away a lock that nobody holds any more.
fn free(lock: &Path, dir: &Path) -> Result<()> {
    let began = Instant::now();
    loop {
        let Ok(there) = lock.symlink_metadata() else {
            return Ok(());
        };
        // Somebody can have set the clock back since.
        let age = there.modified().ok().and_then(|at| at.elapsed().ok());
        let old = age.unwrap_or_default().max(began.elapsed()) >= FRESH;
        if old && !open(lock) && !works(dir) {
            break;
        }
        patient(began, dir)?;
    }
    fs::remove_file(lock).with_context(|| format!("cannot remove {}", lock.display()))?;
    eprintln!(
        "removed a lock that Git had left behind: {}",
        lock.display()
    );
    Ok(())
}

fn patient(began: Instant, dir: &Path) -> Result<()> {
    ensure!(
        began.elapsed() < PATIENCE,
        "another Git is still at work in {}. Wait until it is done, or end it, and run this again",
        dir.display()
    );
    std::thread::sleep(Duration::from_millis(100));
    Ok(())
}

/// Every program that runs here. Linux lists them in `/proc`. A Mac has no such
/// folder, and recover would then take a lock or a worktree from a Git that is
/// still at work, after which Git cannot start in a folder that is gone.
fn pids() -> Vec<i32> {
    #[cfg(target_os = "linux")]
    {
        fs::read_dir("/proc")
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|one| one.file_name().to_str()?.parse().ok())
            .collect()
    }
    #[cfg(target_os = "macos")]
    {
        let mut all = vec![0; 16384];
        // SAFETY: fills a buffer of the given size.
        let count =
            unsafe { libc::proc_listallpids(all.as_mut_ptr().cast(), (all.len() * 4) as i32) };
        all.truncate(count.max(0) as usize);
        all
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        Vec::new()
    }
}

fn same(one: &Path, two: &Path) -> bool {
    one == two
        || one
            .canonicalize()
            .ok()
            .zip(two.canonicalize().ok())
            .is_some_and(|(one, two)| one == two)
}

/// Whether a Git works in this folder, or makes it.
fn works(dir: &Path) -> bool {
    pids().into_iter().any(|pid| {
        git(pid)
            && (cwd(pid).is_some_and(|at| same(&at, dir))
                || args(pid).split(|b| *b == 0).any(|word| {
                    word == dir.as_os_str().as_encoded_bytes()
                        || std::str::from_utf8(word).is_ok_and(|word| {
                            let path = Path::new(word);
                            // A relative word belongs to that Git's folder, not ours.
                            path.is_absolute() && same(path, dir)
                        })
                }))
    })
}

/// Whether a program has this file open.
fn open(file: &Path) -> bool {
    pids().into_iter().any(|pid| holds(pid, file))
}

fn git(pid: i32) -> bool {
    name(pid).is_some_and(|name| name.starts_with(b"git"))
}

#[cfg(target_os = "linux")]
fn name(pid: i32) -> Option<Vec<u8>> {
    fs::read(format!("/proc/{pid}/comm")).ok()
}

#[cfg(target_os = "macos")]
fn name(pid: i32) -> Option<Vec<u8>> {
    let mut buf = [0u8; 256];
    // SAFETY: fills a buffer of the given size.
    let used = unsafe { libc::proc_name(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    (used > 0).then(|| buf[..used as usize].to_vec())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn name(_: i32) -> Option<Vec<u8>> {
    None
}

#[cfg(target_os = "linux")]
fn cwd(pid: i32) -> Option<PathBuf> {
    fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

#[cfg(target_os = "macos")]
fn cwd(pid: i32) -> Option<PathBuf> {
    // SAFETY: a plain record of numbers, for which zeros are fine.
    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of_val(&info) as i32;
    // SAFETY: fills a record of the given size.
    let used = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            (&raw mut info).cast(),
            size,
        )
    };
    (used == size).then(|| vip_path(&info.pvi_cdir))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn cwd(_: i32) -> Option<PathBuf> {
    None
}

#[cfg(target_os = "linux")]
fn args(pid: i32) -> Vec<u8> {
    fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default()
}

#[cfg(target_os = "macos")]
fn args(pid: i32) -> Vec<u8> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut size = 0usize;
    // SAFETY: asks for the length of this process's arguments.
    let asked = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            std::ptr::null_mut(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if asked != 0 || size == 0 {
        return Vec::new();
    }
    let mut buf = vec![0u8; size];
    // SAFETY: fills a buffer of the size just asked for.
    let read = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            buf.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if read != 0 {
        return Vec::new();
    }
    buf.truncate(size);
    buf
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn args(_: i32) -> Vec<u8> {
    Vec::new()
}

#[cfg(target_os = "linux")]
fn holds(pid: i32, file: &Path) -> bool {
    fs::read_dir(format!("/proc/{pid}/fd"))
        .into_iter()
        .flatten()
        .flatten()
        .any(|one| fs::read_link(one.path()).is_ok_and(|at| same(&at, file)))
}

#[cfg(target_os = "macos")]
fn holds(pid: i32, file: &Path) -> bool {
    // SAFETY: asks for the length of this process's file list.
    let asked =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
    if asked <= 0 {
        return false;
    }
    let mut fds = vec![
        libc::proc_fdinfo {
            proc_fd: 0,
            proc_fdtype: 0,
        };
        asked as usize / std::mem::size_of::<libc::proc_fdinfo>() + 8
    ];
    let size = (fds.len() * std::mem::size_of::<libc::proc_fdinfo>()) as i32;
    // SAFETY: fills a buffer of the given size.
    let used =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, fds.as_mut_ptr().cast(), size) };
    if used <= 0 {
        return false;
    }
    fds.truncate(used as usize / std::mem::size_of::<libc::proc_fdinfo>());
    fds.into_iter()
        .filter(|fd| fd.proc_fdtype == libc::PROX_FDTYPE_VNODE as u32)
        .any(|fd| vnode(pid, fd.proc_fd).is_some_and(|at| same(&at, file)))
}

#[cfg(target_os = "macos")]
fn vnode(pid: i32, fd: i32) -> Option<PathBuf> {
    #[repr(C)]
    struct FileInfo {
        fi_openflags: u32,
        fi_status: u32,
        fi_offset: i64,
        fi_type: i32,
        fi_guardflags: u32,
    }
    #[repr(C)]
    struct VnodeFd {
        pfi: FileInfo,
        pvip: libc::vnode_info_path,
    }
    const PATH: i32 = 2;
    // SAFETY: a plain record of numbers, for which zeros are fine.
    let mut info: VnodeFd = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of_val(&info) as i32;
    // SAFETY: fills a record of the given size.
    let used = unsafe { libc::proc_pidfdinfo(pid, fd, PATH, (&raw mut info).cast(), size) };
    (used == size).then(|| vip_path(&info.pvip))
}

#[cfg(target_os = "macos")]
fn vip_path(path: &libc::vnode_info_path) -> PathBuf {
    let bytes: Vec<u8> = path
        .vip_path
        .iter()
        .flatten()
        .map(|byte| *byte as u8)
        .take_while(|byte| *byte != 0)
        .collect();
    PathBuf::from(std::ffi::OsString::from_vec(bytes))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn holds(_: i32, _: &Path) -> bool {
    false
}

/// The project was moved, or the folder that has both. Each of the two still names the other
/// one where it was.
fn repair(repo: &Path, dir: &Path) -> Result<()> {
    let beside = dir.parent().context("missing folder")?;
    let own = fs::read_dir(beside)?.flatten().map(|one| one.path());
    let own: Vec<_> = own
        .filter(|one| notes(one).is_some())
        .filter_map(|one| Some(transport::for_git(&one).to_str()?.to_owned()))
        .collect();
    let args = ["worktree", "repair"].into_iter();
    let args: Vec<_> = args.chain(own.iter().map(String::as_str)).collect();
    // It also fails for one of several that is gone for good.
    transport::project_git(repo, &args, &[], None)?;
    if usable(dir).is_some() {
        eprintln!("the project was moved, so Spool ran `git worktree repair` for its own folders");
    }
    Ok(())
}

/// Put a folder that Git cannot use out of the way. All of Spool's work is in commits, so it
/// should hold nothing. In case it does, the last one stays.
fn aside(dir: &Path) -> Result<()> {
    if fs::remove_dir(dir).is_ok() {
        return Ok(());
    }
    let beside = dir.parent().context("missing folder")?;
    let number = |path: &PathBuf| -> Option<u64> {
        let (_, number) = path.file_name()?.to_str()?.rsplit_once(".broken-")?;
        number.parse().ok()
    };
    let older = fs::read_dir(beside)?.flatten().map(|one| one.path());
    let older: Vec<_> = older.filter(|path| number(path).is_some()).collect();
    let last = older.iter().filter_map(number).max().unwrap_or(0);
    let mut to = dir.file_name().context("missing folder")?.to_owned();
    to.push(format!(".broken-{}", last + 1));
    let to = beside.join(to);
    // It would lead to the notes about the new one.
    _ = fs::remove_file(dir.join(".git"));
    crate::store::rename(dir, &to)
        .with_context(|| format!("cannot move {} out of the way", dir.display()))?;
    for path in older {
        _ = fs::remove_dir_all(path);
    }
    eprintln!(
        "Git could not use {} any more. It is {} now, and a new one takes its place",
        dir.display(),
        to.display()
    );
    Ok(())
}

/// Take away what Git still knows about a worktree here whose folder is gone, because it would
/// refuse to add it again. And what it had only half written about any of Spool's own. Then
/// nothing works that asks for all worktrees, also not for the person.
fn forget(repo: &Path, dir: &Path) -> Result<()> {
    let common = repo.join(said(repo, &["rev-parse", "--git-common-dir"])?);
    let place = |path: &Path| {
        let beside = path.parent()?.canonicalize().ok()?;
        Some((beside, path.file_name()?.to_owned()))
    };
    let (beside, name) = place(dir).context("missing folder")?;
    let known = fs::read_dir(common.join("worktrees")).into_iter().flatten();
    for notes in known.flatten().map(|one| one.path()) {
        let at = fs::read_to_string(notes.join("gitdir")).unwrap_or_default();
        let at = notes.join(at.trim());
        let Some((_, own)) = at.parent().and_then(place).filter(|(at, _)| *at == beside) else {
            continue;
        };
        let at = beside.join(&own);
        let gone = own == name && !dir.exists();
        if !gone && (whole(&notes) || works(&at)) {
            continue;
        }
        fs::remove_dir_all(&notes)?;
        if !gone {
            eprintln!(
                "Git had only half made {}, so it is made again",
                at.display()
            );
        }
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    #[test]
    fn a_lock_stays_while_a_program_has_it_open_or_a_git_works_there() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let dir = dir.path().canonicalize()?;
        let (tree, lock) = (dir.join("tree"), dir.join("HEAD.lock"));
        fs::create_dir(&tree)?;
        let git = |args: &[&str]| {
            let mut git = Command::new("git");
            let git = git.current_dir(&tree).args(args);
            git.stdin(Stdio::piped()).stdout(Stdio::null()).spawn()
        };
        assert!(git(&["init", "-q"])?.wait()?.success());
        let file = fs::File::create(&lock)?;
        assert!(open(&lock) && !works(&tree));
        drop(file);
        // It waits for what to look up.
        let mut busy = git(&["cat-file", "--batch"])?;
        while !works(&tree) {
            assert!(busy.try_wait()?.is_none());
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!open(&lock));
        drop(busy.stdin.take());
        busy.wait()?;
        assert!(!works(&tree));
        free(&lock, &tree)?;
        assert!(!lock.exists());
        Ok(())
    }

    #[test]
    fn a_git_in_another_folder_is_not_at_work_here() -> Result<()> {
        // A relative word is looked up from Spool's folder. A Git elsewhere
        // that names that word is not at work in this folder.
        let cwd = std::env::current_dir()?;
        let name = format!("left-tree-{}", std::process::id());
        let tree = cwd.join(&name);
        fs::create_dir(&tree)?;
        let tree = tree.canonicalize()?;
        struct Gone(PathBuf);
        impl Drop for Gone {
            fn drop(&mut self) {
                _ = fs::remove_dir_all(&self.0);
            }
        }
        let _gone = Gone(tree.clone());
        let other = tempfile::tempdir()?;
        assert!(
            Command::new("git")
                .current_dir(other.path())
                .args(["init", "-q"])
                .status()?
                .success()
        );
        let mut busy = Command::new("git")
            .current_dir(other.path())
            .args(["--work-tree", &name, "cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()?;
        let began = Instant::now();
        while !args(busy.id() as i32)
            .split(|b| *b == 0)
            .any(|word| word == name.as_bytes())
        {
            assert!(busy.try_wait()?.is_none());
            assert!(began.elapsed() < PATIENCE);
            std::thread::sleep(Duration::from_millis(10));
        }
        let found = works(&tree);
        drop(busy.stdin.take());
        busy.wait()?;
        assert!(!found);
        Ok(())
    }
}
