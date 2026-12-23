//! Whether a pool can be read. macOS asks a person before an app may look into
//! Desktop and some other folders, and holds up whoever looks until they
//! answer. Nobody may be there, so a thread of its own waits for that, and the
//! window says what it waits for.
use super::{Bridge, factories::id};
use crate::session::called;
use anyhow::{Result, bail};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fmt,
    fs::{self, File},
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    sync::{Mutex, mpsc, mpsc::Receiver},
    thread,
    time::Duration,
};

const PATIENCE: Duration = Duration::from_secs(2);

/// The pools that could not be read, by their ID, and who still waits for one.
pub(super) type Asked = Mutex<HashMap<String, (PathBuf, Option<Receiver<io::Result<()>>>)>>;

/// Why a pool cannot be read, or not yet.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Barred {
    id: String,
    name: String,
    /// The folder that macOS asks about, by the name that a person knows.
    folder: Option<String>,
    /// It said no. Otherwise there is no answer yet.
    denied: bool,
}
impl fmt::Display for Barred {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let place = self.folder.as_ref().unwrap_or(&self.name);
        match self.denied {
            true => write!(f, "Spool may not read {place}"),
            false => write!(f, "Spool cannot read {place} yet"),
        }
    }
}
impl std::error::Error for Barred {}

fn guarded(file: &Path, home: &Path) -> Option<String> {
    let names = |path: &Path| -> Vec<String> {
        let names = path.iter().map(|name| name.to_string_lossy().into_owned());
        names.collect()
    };
    if let Ok(disk) = file.strip_prefix("/Volumes") {
        return names(disk).into_iter().next();
    }
    let inside = names(file.strip_prefix(home).ok()?);
    let inside: Vec<_> = inside.iter().map(String::as_str).collect();
    let name = match inside[..] {
        [name @ ("Desktop" | "Documents" | "Downloads"), ..] => name,
        ["Library", "Mobile Documents", ..] => "iCloud Drive",
        // The rest of that name is the address of an account.
        ["Library", "CloudStorage", cloud, ..] => cloud.split('-').next()?,
        _ => return None,
    };
    Some(name.into())
}

fn read(pool: &Path) -> io::Result<()> {
    let file = pool.canonicalize()?;
    File::open(&file)?;
    // A file that a person picks is open to the app at once, and its folder
    // with the jobs is not.
    #[cfg(target_os = "macos")]
    fs::read_dir(file.parent().unwrap_or(&file))?;
    Ok(())
}

impl Bridge {
    /// An answer to the window, and no error, if a pool cannot be read. The
    /// window can be hidden, so the menu bar says it as well.
    pub(super) fn or_barred(&self, said: Result<Value>) -> Result<Value> {
        said.or_else(|error| {
            let barred = error.downcast::<Barred>()?;
            if self.current()?.pool.is_none() {
                self.stuck(&barred.to_string());
            }
            Ok(json!({ "barred": barred }))
        })
    }

    /// Fails with `Barred` if a pool cannot be read within two seconds. Asked
    /// again, it says at once whether that is still so.
    pub(super) fn reach(&self, pool: &Path) -> Result<()> {
        let id = id(pool);
        let mut asked = self.asked.lock().unwrap();
        let waiting = asked.remove(&id).and_then(|(_, answer)| answer);
        let patience = waiting.as_ref().map_or(PATIENCE, |_| Duration::ZERO);
        let answer = waiting.unwrap_or_else(|| {
            let (pool, (send, answer)) = (pool.to_owned(), mpsc::channel());
            thread::spawn(move || send.send(read(&pool)));
            answer
        });
        let denied = match answer.recv_timeout(patience) {
            Err(mpsc::RecvTimeoutError::Timeout) => false,
            Ok(Err(error)) if error.kind() == ErrorKind::PermissionDenied => true,
            // Whoever reads it next says what else is wrong with it.
            _ => return Ok(()),
        };
        asked.insert(id.clone(), (pool.to_owned(), (!denied).then_some(answer)));
        let home = std::env::home_dir().filter(|_| cfg!(target_os = "macos"));
        bail!(Barred {
            id,
            name: called(pool),
            folder: home.and_then(|home| guarded(pool, &home)),
            denied,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_has_the_name_that_a_person_knows() {
        let home = Path::new("/Users/someone");
        for (pool, name) in [
            ("/Users/someone/Desktop/work/pool.json", Some("Desktop")),
            ("/Users/someone/Documents/pool.json", Some("Documents")),
            (
                "/Users/someone/Library/Mobile Documents/com~apple~CloudDocs/pool.json",
                Some("iCloud Drive"),
            ),
            (
                "/Users/someone/Library/CloudStorage/Dropbox-Acme/pool.json",
                Some("Dropbox"),
            ),
            ("/Volumes/Backup/pool.json", Some("Backup")),
            ("/Users/someone/work/Desktop/pool.json", None),
            ("/Users/another/Desktop/pool.json", None),
            (
                "/Users/someone/Library/Application Support/Spool/pool/pool.json",
                None,
            ),
        ] {
            assert_eq!(guarded(Path::new(pool), home).as_deref(), name, "{pool}");
        }
    }
}
