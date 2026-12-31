//! A temp folder for one program. What it leaves there goes when it ends.
use anyhow::Result;
use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};

/// The file `lock` says this. adapters/storage.py removes no folder without it.
const NOTE: &str = "Spool made this folder for one program and removes it afterwards.\n";

/// On a Mac mktemp does not look at TMPDIR. This one does. Whatever names a
/// place itself, or needs more, goes to the system's own.
#[cfg(target_os = "macos")]
const MKTEMP: &str = r#"#!/bin/sh
own() { exec /usr/bin/mktemp "$@"; }
[ -n "$TMPDIR" ] || own "$@"
flags= prefix=tmp
while getopts :dqut: flag; do
  case $flag in
    t) case $OPTARG in */*) exit 1 ;; esac; prefix=$OPTARG ;;
    [dqu]) flags="$flags -$flag" ;;
    *) own "$@" ;;
  esac
done
[ $# -lt $OPTIND ] || own "$@"
exec /usr/bin/mktemp $flags "$TMPDIR/$prefix.XXXXXXXXXX"
"#;

/// Where temporary files go. The folder that Spool got from whoever started it can go away with
/// them, as in a nix-shell or a job on a cluster. From then on it is the usual one, for everything
/// here that asks `tempfile` too.
pub(crate) fn temp() -> PathBuf {
    let named = tempfile::env::temp_dir();
    if cfg!(windows) || named.is_dir() {
        return named;
    }
    let _ = tempfile::env::override_temp_dir(Path::new("/tmp"));
    tempfile::env::temp_dir()
}

/// Where these folders are.
pub(super) fn base() -> PathBuf {
    short(temp())
}

/// The user's own temp folder on a Mac has a long path, and the path of a
/// socket has to fit into about 100 letters.
fn short(temp: PathBuf) -> PathBuf {
    if cfg!(target_os = "macos") && temp.starts_with("/var/folders") {
        "/tmp".into()
    } else {
        temp
    }
}

/// Spool holds the lock in it. When Spool dies first, the lock is free and the
/// next sweep finds the folder.
pub(crate) struct Folder {
    path: PathBuf,
    lock: Option<File>,
}

impl Folder {
    pub(crate) fn new() -> Result<Self> {
        let mut made = tempfile::Builder::new();
        made.prefix("spool-");
        #[cfg(unix)]
        made.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
        let dir = made.tempdir_in(base())?;
        let mut lock = File::create_new(dir.path().join("lock"))?;
        lock.try_lock()?;
        lock.write_all(NOTE.as_bytes())?;
        #[cfg(target_os = "macos")]
        let _ = File::create_new(dir.path().join(".metadata_never_index"));
        let path = dir.path().join("t");
        fs::create_dir(&path)?;
        let _ = dir.keep();
        Ok(Self {
            path,
            lock: Some(lock),
        })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    fn outer(&self) -> &Path {
        self.path.parent().expect("a folder in a folder")
    }

    /// Give it to a program for its temporary files.
    pub(crate) fn lend(&self, command: &mut Command) -> Result<()> {
        let names: &[_] = if cfg!(windows) {
            &["TEMP", "TMP"]
        } else {
            &["TMPDIR"]
        };
        for name in names {
            command.env(name, &self.path);
        }
        #[cfg(target_os = "macos")]
        if let Some((_, Some(old))) = command.get_envs().find(|(name, _)| *name == "PATH") {
            use std::os::unix::fs::PermissionsExt;
            let mut path = self.outer().as_os_str().to_owned();
            path.push(":");
            path.push(old);
            command.env("PATH", path);
            let file = self.outer().join("mktemp");
            fs::write(&file, MKTEMP)?;
            fs::set_permissions(file, fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }
}

/// Give the owner of a folder its rights back. Nobody can take anything out of one that is
/// shut, and Go leaves such folders, as tests of rights do.
pub(crate) fn reopen(dir: &Path) {
    #[cfg(unix)]
    if let Ok(now) = dir.symlink_metadata()
        && now.is_dir()
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = now.permissions().mode();
        if mode & 0o700 != 0o700 {
            let _ = fs::set_permissions(dir, fs::Permissions::from_mode(mode | 0o700));
        }
    }
    #[cfg(windows)]
    let _ = dir;
}

/// Remove a folder with all that is in it, also where one of its folders is shut.
pub(crate) fn wipe(dir: &Path) -> std::io::Result<()> {
    fn open(dir: &Path) {
        reopen(dir);
        for item in fs::read_dir(dir).into_iter().flatten().flatten() {
            if item.file_type().is_ok_and(|kind| kind.is_dir()) {
                open(&item.path());
            }
        }
    }
    fs::remove_dir_all(dir).or_else(|_| {
        open(dir);
        fs::remove_dir_all(dir)
    })
}

impl Drop for Folder {
    fn drop(&mut self) {
        // While anything is left the note stays too, so that a sweep finds it.
        if wipe(&self.path).is_ok() {
            self.lock = None;
            let _ = fs::remove_dir_all(self.outer());
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::{store, transport::invoke};
    use std::os::unix::fs::PermissionsExt;

    fn sh(script: &str, seconds: u64) -> Result<String> {
        let argv = ["/bin/sh".into(), "-c".into(), script.into()];
        let out = invoke(&argv, "/".as_ref(), b"", seconds * 1000, 1 << 16, &[])?;
        anyhow::ensure!(out.success, "failed");
        Ok(String::from_utf8(out.stdout)?)
    }

    #[test]
    fn nothing_that_a_program_left_in_the_temp_folder_stays() {
        let here = tempfile::tempdir().unwrap();
        let told = here.path().join("told");
        let make = format!(
            r#"set -e; cd "$TMPDIR"; mkdir -p deep/er; echo x > deep/er/file
            printf '%s\n' "$TMPDIR" "$(mktemp)" "$(mktemp -d)" "$(mktemp -dqt mine.XXXXXX)" > '{}'"#,
            told.display()
        );
        for (rest, seconds, fine) in [
            ("", 60, true),
            ("; exit 1", 60, false),
            // Long enough to get as far as the sleep on a full computer.
            ("; sleep 60", 10, false),
        ] {
            let _ = fs::remove_file(&told);
            assert_eq!(sh(&format!("{make}{rest}"), seconds).is_ok(), fine);
            let told = fs::read_to_string(&told).unwrap();
            let lent = told.lines().next().unwrap();
            assert_eq!(told.lines().count(), 4);
            for path in told.lines() {
                assert!(path.starts_with(lent), "{path} is not in {lent}");
                assert!(!Path::new(path).exists(), "{path} is left");
            }
            assert!(!Path::new(lent).parent().unwrap().exists());
        }
        // A template that names a place keeps that place.
        let there = here.path().display();
        let made = sh(&format!("mktemp -d '{there}/mine.XXXXXX'"), 20).unwrap();
        assert!(Path::new(made.trim()).is_dir() && made.contains("/mine."));
    }

    #[test]
    fn the_path_leaves_room_for_a_socket() {
        let long = "/var/folders/zz/zyxvpxvq6csfxvn_n0000000000000/T/";
        let mac = cfg!(target_os = "macos");
        assert_eq!(
            short(long.into()),
            Path::new(if mac { "/tmp" } else { long })
        );
        assert_eq!(short("/data/tmp".into()), Path::new("/data/tmp"));
    }

    #[test]
    fn what_cannot_go_at_once_is_left_for_the_sweep_with_a_note_and_without_a_lock() {
        let folder = Folder::new().unwrap();
        let (outer, path) = (folder.outer().to_owned(), folder.path().to_owned());
        assert_eq!(
            fs::metadata(&outer).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let lock = outer.join("lock");
        assert!(store::lock(&lock).is_err());
        fs::create_dir(path.join("closed")).unwrap();
        fs::write(path.join("closed/file"), "").unwrap();
        fs::set_permissions(path.join("closed"), fs::Permissions::from_mode(0o500)).unwrap();
        drop(folder);
        // Whoever may write everywhere has removed it.
        if outer.exists() {
            assert_eq!(fs::read_to_string(&lock).unwrap(), NOTE);
            // A program that another test starts holds a copy of it until it runs.
            assert!((0..50).any(|_| store::lock(&lock).is_ok()));
            fs::set_permissions(path.join("closed"), fs::Permissions::from_mode(0o700)).unwrap();
            fs::remove_dir_all(outer).unwrap();
        }
    }

    #[test]
    fn the_scripts_look_for_the_same_words() {
        for script in [
            include_str!("../../adapters/storage.py"),
            include_str!("../../adapters/worker.py"),
        ] {
            assert!(script.contains(NOTE.trim_end()));
        }
    }
}
