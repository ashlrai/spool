//! A shift that only ends its calls while the next one works already, maybe as another
//! version. An update puts another file where its own program was, and it can still need that
//! one, to prove a change for example. So it gives the file a name of its own first, and only
//! then lets go of the lock that an update needs.
use super::keep;
use crate::{service, store};
use anyhow::{Context, Result, ensure};
use std::{
    borrow::Cow,
    env,
    fs::{self, File},
    path::{Path, PathBuf},
    sync::OnceLock,
};

/// Beside the queue. Each file belongs to one shift, and the lock beside it to its process.
const FOLDER: &str = "queue/older";
const LOCK: &str = "lock";
const TRY_MS: u64 = 10_000;

/// What this process starts in place of its own program from now on, and where that one was.
static OWN: OnceLock<(String, PathBuf)> = OnceLock::new();

/// The file that this program is, as long as nobody may replace it.
pub(crate) struct Program {
    path: PathBuf,
    stamp: service::Stamp,
}

impl Program {
    /// The caller has the lock that an update waits for.
    pub(crate) fn here() -> Option<Self> {
        let path = keep::program().ok()?.canonicalize().ok()?;
        let stamp = service::stamp(&path);
        stamp.is_some().then_some(Self { path, stamp })
    }

    /// Give it a second name that no update takes away. The caller holds the edit lock.
    pub(crate) fn keep(&self, state: &Path) -> Result<Kept> {
        let folder = state.join(FOLDER);
        fs::create_dir_all(&folder)?;
        let file = folder.join(format!("{}-{}", store::now(), std::process::id()));
        let lock = store::lock(&file.with_extension(LOCK))?;
        // From here on whatever goes wrong takes both away again.
        let kept = Kept {
            file,
            was: self.path.clone(),
            _lock: lock,
        };
        // A link needs no room, and it is the very file. It does not reach another disk, and
        // some systems allow none to a file of somebody else.
        let there = match fs::hard_link(&self.path, &kept.file) {
            Ok(()) => &kept.file,
            Err(_) => {
                fs::copy(&self.path, &kept.file)?;
                &self.path
            }
        };
        ensure!(service::stamp(there) == self.stamp, "the program changed");
        Ok(kept)
    }
}

/// The second name, for as long as this lives.
pub(crate) struct Kept {
    file: PathBuf,
    was: PathBuf,
    _lock: File,
}

impl Kept {
    /// Go on with it, once it has shown that it starts and is this version.
    pub(crate) fn begin(&self) -> Result<()> {
        let file = self.file.to_str().context("spool needs a UTF-8 path")?;
        let ask = [file.to_owned(), "--version".into()];
        let said = crate::transport::invoke(&ask, &env::temp_dir(), &[], TRY_MS, 4096, &[])?;
        ensure!(
            said.success
                && said.stdout.trim_ascii()
                    == concat!("spool ", env!("CARGO_PKG_VERSION")).as_bytes(),
            "it is another version"
        );
        let _ = OWN.set((file.to_owned(), self.was.clone()));
        Ok(())
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.file);
        let _ = fs::remove_file(self.file.with_extension(LOCK));
    }
}

/// Take away what shifts that died have left here. The caller holds the edit lock.
pub(crate) fn forget(state: &Path) {
    let files = fs::read_dir(state.join(FOLDER)).into_iter().flatten();
    for file in files.flatten().map(|file| file.path()) {
        let (file, lock) = (file.with_extension(""), file.with_extension(LOCK));
        if store::lock(&lock).is_ok() {
            let _ = fs::remove_file(file);
            let _ = fs::remove_file(lock);
        }
    }
}

/// The same command with the program that this shift goes on with.
pub(crate) fn own(argv: &[String]) -> Cow<'_, [String]> {
    match OWN.get() {
        Some((own, was)) => swapped(argv, own, |word| keep::ours(word) || leads_to(word, was)),
        None => argv.into(),
    }
}

/// A command can name the program through other links than this process was started with, as
/// below `/var` on a Mac.
fn leads_to(word: &str, file: &Path) -> bool {
    let word = Path::new(word);
    word.is_absolute() && word.canonicalize().is_ok_and(|there| there == file)
}

fn swapped<'a>(argv: &'a [String], own: &str, ours: impl Fn(&str) -> bool) -> Cow<'a, [String]> {
    // Before a check there can be the sandbox that Spool itself brings. It shows all files of
    // this computer. What one of somebody else shows is not known here, so there the name stays.
    let first = argv.first().and_then(|word| Path::new(word).file_name());
    let sandbox = first.is_some_and(|name| name == "bwrap" || name == "sandbox-exec");
    let reach = if sandbox { argv.len() } else { 1 };
    let mut argv = Cow::from(argv);
    let at = argv.iter().take(reach).position(|word| ours(word));
    if let Some(at) = at {
        argv.to_mut()[at] = own.into();
    }
    argv
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn program(dir: &Path) -> Program {
        let path = dir.join("spool");
        fs::write(&path, "this version").unwrap();
        let stamp = service::stamp(&path);
        Program { path, stamp }
    }

    #[test]
    fn the_program_of_an_older_shift_stays_while_another_takes_its_place() {
        let dir = tempfile::tempdir().unwrap();
        let program = program(dir.path());
        let kept = program.keep(dir.path()).unwrap();
        fs::write(dir.path().join("new"), "the next version").unwrap();
        fs::rename(dir.path().join("new"), &program.path).unwrap();
        assert_eq!(fs::read_to_string(&kept.file).unwrap(), "this version");
        // The next shift looks for what the dead have left.
        forget(dir.path());
        assert!(kept.file.exists());
        // What takes its place now is another one, and nobody goes on with that.
        assert!(program.keep(dir.path()).is_err());
        let left = || fs::read_dir(dir.path().join(FOLDER)).unwrap().count();
        assert_eq!(left(), 2);
        drop(kept);
        assert_eq!(left(), 0);
        for name in ["1-2", "1-2.lock", "3-4", "5-6.lock"] {
            fs::write(dir.path().join(FOLDER).join(name), "").unwrap();
        }
        forget(dir.path());
        assert_eq!(left(), 0);
    }

    #[test]
    fn only_a_program_that_starts_as_this_version_is_gone_on_with() {
        let dir = tempfile::tempdir().unwrap();
        let kept = program(dir.path()).keep(dir.path()).unwrap();
        // This one does not start at all.
        assert!(kept.begin().is_err());
        assert!(OWN.get().is_none());
    }

    #[test]
    fn a_name_through_a_link_is_the_same_program() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().canonicalize().unwrap().join("real");
        fs::create_dir(&real).unwrap();
        fs::write(real.join("spool"), "this version").unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let through = link.join("spool");
        assert!(leads_to(through.to_str().unwrap(), &real.join("spool")));
        assert!(!leads_to("spool", &real.join("spool")));
        // After an update the same path is another file. The check still names it.
        fs::write(real.join("next"), "the next version").unwrap();
        fs::rename(real.join("next"), real.join("spool")).unwrap();
        assert!(leads_to(through.to_str().unwrap(), &real.join("spool")));
        assert!(leads_to(
            real.join("spool").to_str().unwrap(),
            &real.join("spool")
        ));
    }

    #[test]
    fn a_command_with_this_program_in_it_starts_the_kept_one() {
        let words = |line: &str| line.split(' ').map(str::to_owned).collect::<Vec<_>>();
        let ours = |word: &str| word == "/bin/spool";
        let same = |line: &str| swapped(&words(line), "/kept", ours).join(" ");
        for (was, is) in [
            ("/bin/spool prove a", "/kept prove a"),
            (
                "/usr/bin/bwrap -- env /bin/spool prove",
                "/usr/bin/bwrap -- env /kept prove",
            ),
            // Another sandbox may not show that file, and a word is not always a program.
            ("docker run /bin/spool prove", "docker run /bin/spool prove"),
            ("grep /bin/spool code", "grep /bin/spool code"),
        ] {
            assert_eq!(same(was), is);
        }
    }
}
