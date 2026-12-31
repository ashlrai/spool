//! What a Git leaves behind that ends in the middle, such as with the power. It never takes
//! its own locks away again, and all that comes after it fails. Whoever is here has Spool's
//! lock for this folder, so nobody else works in it or on its branch.
use super::*;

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

/// All programs that run here, each as its folder. Only Linux tells.
fn programs() -> impl Iterator<Item = PathBuf> {
    let all = fs::read_dir("/proc").into_iter().flatten().flatten();
    all.map(|one| one.path())
}

/// Whether a Git works in this folder, or makes it.
fn works(dir: &Path) -> bool {
    let name = dir.as_os_str().as_encoded_bytes();
    programs().any(|program| {
        let read = |what| fs::read(program.join(what)).unwrap_or_default();
        read("comm").starts_with(b"git")
            && (fs::read_link(program.join("cwd")).is_ok_and(|at| at == dir)
                || read("cmdline").split(|b| *b == 0).any(|word| word == name))
    })
}

/// Whether a program has this file open.
fn open(file: &Path) -> bool {
    let files = programs().flat_map(|program| fs::read_dir(program.join("fd")));
    let mut files = files.flatten().flatten().map(|one| one.path());
    files.any(|one| fs::read_link(one).is_ok_and(|at| at == file))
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

#[cfg(all(test, target_os = "linux"))]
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
}
