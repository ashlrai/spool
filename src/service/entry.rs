//! What the system knows, so that it starts the supervisor when the person
//! signs in: a launch agent on a Mac, a user unit of systemd on Linux and a
//! value in the registry on Windows. None of them needs an administrator.
//!
//! It names the program and the pool. No variable of the environment goes in,
//! because keys stand there and other programs can read this.
use super::{apart, release};
use crate::{spec::digest, store::replace};
use anyhow::{Context, Result, ensure};
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::Stdio,
    thread,
    time::{Duration, Instant},
};

const MAC: bool = cfg!(target_os = "macos");
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

pub(super) struct Entry {
    /// The same folder always has the same name, so it cannot be there twice.
    name: String,
    /// Windows has no file for this.
    file: PathBuf,
}

impl Entry {
    pub(super) fn new(state: &Path) -> Result<Self> {
        let id = &digest(state.as_os_str().as_encoded_bytes())[..12];
        let home = env::home_dir().context("cannot find your home folder")?;
        let (name, file) = if cfg!(windows) {
            (format!("Spool {id}"), PathBuf::new())
        } else if MAC {
            let name = format!("ai.ashlr.spool.{id}");
            let file = format!("Library/LaunchAgents/{name}.plist");
            (name, home.join(file))
        } else {
            let name = format!("spool-{id}.service");
            let file = format!(".config/systemd/user/{name}");
            (name, home.join(file))
        };
        Ok(Self { name, file })
    }

    /// From now on it starts when the person signs in. It also starts right
    /// away, unless a supervisor is there.
    pub(super) fn add(&self, program: &Path, pool: &Path, alive: bool) -> Result<()> {
        let [program_text, pool_text] = [program, pool].map(|path| {
            let text = path
                .to_str()
                .filter(|text| !text.contains(char::is_control));
            text.with_context(|| format!("the system cannot hold this path: {}", path.display()))
        });
        let (program_text, pool_text) = (program_text?, pool_text?);
        if cfg!(windows) {
            let line = value(program_text, pool_text)?;
            let what = ["/v", &self.name, "/t", "REG_SZ", "/d", &line, "/f"];
            tool("reg", &[&["add", RUN_KEY][..], &what].concat())?;
            return if alive {
                Ok(())
            } else {
                release(program, pool, &[])
            };
        }
        let text = if MAC {
            plist(&self.name, program_text, pool_text)
        } else {
            unit(program_text, pool_text)
        };
        let known = self.known();
        let same = own_file(&self.file)
            && fs::read(&self.file).is_ok_and(|old| old.as_slice() == text.as_bytes());
        if same && known && alive {
            return Ok(());
        }
        if !MAC {
            tool("systemctl", &["--user", "show", "--property", "Version"]).context(
                "nothing was changed, because this needs systemd, and it does not run for you here",
            )?;
        }
        if !same {
            let folder = self.file.parent().unwrap();
            fs::create_dir_all(folder)?;
            let mut new = tempfile::NamedTempFile::new_in(folder)?;
            new.write_all(text.as_bytes())?;
            replace(new, &self.file)?;
        }
        let done = self.load(alive);
        if done.is_err() && !known {
            self.remove()?;
        }
        done
    }

    fn load(&self, alive: bool) -> Result<()> {
        if !MAC {
            tool("systemctl", &["--user", "daemon-reload"])?;
            tool("systemctl", &["--user", "enable", &self.name])?;
            return if alive {
                Ok(())
            } else {
                tool("systemctl", &["--user", "restart", &self.name])
            };
        }
        if alive {
            return Ok(());
        }
        // One that has ended is still known, and in the way of the new one.
        // The system can take a moment to let go of it.
        self.unload();
        let file = self.file.to_string_lossy();
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            let done = tool("launchctl", &["bootstrap", &desktop(), &file]);
            if done.is_ok() || Instant::now() > end {
                return done;
            }
            thread::sleep(Duration::from_millis(200));
        }
    }

    /// Whether the system starts it when the person signs in.
    pub(super) fn known(&self) -> bool {
        if cfg!(windows) {
            tool("reg", &["query", RUN_KEY, "/v", &self.name]).is_ok()
        } else if MAC {
            self.file.exists()
        } else {
            self.link().exists()
        }
    }

    /// With this systemd starts a unit when the person signs in.
    fn link(&self) -> PathBuf {
        let folder = self.file.with_file_name("default.target.wants");
        folder.join(&self.name)
    }

    /// Nothing starts any more when the person signs in. What runs goes on.
    pub(super) fn remove(&self) -> Result<bool> {
        if cfg!(windows) {
            if self.known() {
                tool("reg", &["delete", RUN_KEY, "/v", &self.name, "/f"])?;
                return Ok(true);
            }
            return Ok(false);
        }
        let mut removed = false;
        for path in [self.link(), self.file.clone()] {
            match fs::remove_file(&path) {
                Ok(()) => removed = true,
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => {
                    return Err(err).with_context(|| format!("cannot remove {}", path.display()));
                }
            }
        }
        Ok(removed)
    }

    /// The system lets go of it. This ends the supervisor if it still runs.
    pub(super) fn unload(&self) {
        let _ = if MAC {
            let service = format!("{}/{}", desktop(), self.name);
            tool("launchctl", &["bootout", &service])
        } else if cfg!(windows) {
            Ok(())
        } else {
            let reload = tool("systemctl", &["--user", "daemon-reload"]);
            reload.and_then(|()| tool("systemctl", &["--user", "stop", &self.name]))
        };
    }
}

/// Whether this metadata is a plain file that only this person can write to.
pub(super) fn own_metadata(file: &fs::Metadata) -> bool {
    if !file.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no arguments or preconditions.
        let uid = unsafe { libc::geteuid() };
        if file.nlink() != 1 || file.mode() & 0o22 != 0 || file.uid() != uid {
            return false;
        }
    }
    true
}

/// Whether this path is a plain file that only this person can write to.
fn own_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|file| own_metadata(&file))
}

/// Where launchd keeps what belongs to the desktop of this person.
fn desktop() -> String {
    #[cfg(unix)]
    // SAFETY: getuid has no arguments or preconditions.
    let user = unsafe { libc::getuid() };
    #[cfg(not(unix))]
    let user = 0;
    format!("gui/{user}")
}

fn tool(program: &str, args: &[&str]) -> Result<()> {
    let out = apart(program).args(args).stdin(Stdio::null()).output();
    let out = out.with_context(|| format!("cannot start {program}"))?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let why = [stderr.trim(), stdout.trim()]
        .into_iter()
        .find(|text| !text.is_empty());
    ensure!(
        out.status.success(),
        "{program} {}",
        why.map_or_else(
            || format!("ended with {}", out.status),
            |text| format!("says: {text}")
        )
    );
    Ok(())
}

/// It starts again only after a failure, so that it can also end for good. The
/// usual type of process would slow down all that the agents do.
fn plist(name: &str, program: &str, pool: &str) -> String {
    let words = [program, "--pool", pool, "service", "run"].map(|word| {
        let word = word.replace('&', "&amp;");
        let word = word.replace('<', "&lt;").replace('>', "&gt;");
        format!("    <string>{word}</string>\n")
    });
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{name}</string>
  <key>ProgramArguments</key>
  <array>
{}  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <dict>
    <key>SuccessfulExit</key>
    <false/>
  </dict>
  <key>ProcessType</key>
  <string>Interactive</string>
</dict>
</plist>
"#,
        words.concat()
    )
}

/// The commands end by themselves once the supervisor is gone, so systemd must
/// not kill them.
fn unit(program: &str, pool: &str) -> String {
    let quoted = |word: &str| {
        let word = word.replace('\\', r"\\").replace('"', r#"\""#);
        format!("\"{}\"", word.replace('%', "%%"))
    };
    // A dollar sign is a variable, but not in the name of the program.
    let (program, pool) = (quoted(program), quoted(pool).replace('$', "$$"));
    format!(
        "[Unit]
Description=Keeps Spool commands going

[Service]
ExecStart={program} --pool {pool} service run
Restart=on-failure
RestartSec=10
KillMode=process

[Install]
WantedBy=default.target
"
    )
}

fn value(program: &str, pool: &str) -> Result<String> {
    let line = format!(r#""{program}" --pool "{pool}" service run"#);
    ensure!(
        line.encode_utf16().count() <= 260,
        "Windows starts nothing with more than 260 letters, and this has more: {line}"
    );
    Ok(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each of these letters means something to one of the three.
    const PROGRAM: &str = r#"/Größe <1> & "2"/50%h/$HOME/a\b/spool"#;
    const POOL: &str = r#"/it's & more/50%h/$HOME/"x"/pool.json"#;

    #[cfg(unix)]
    #[test]
    fn a_file_owned_by_another_user_is_not_ours() {
        use std::os::unix::fs::MetadataExt;
        let own = tempfile::NamedTempFile::new().unwrap();
        let other = Path::new("/etc/passwd");
        let file = fs::symlink_metadata(other).unwrap();
        if file.uid() != own.as_file().metadata().unwrap().uid() {
            assert!(!own_file(other));
        }
    }

    #[test]
    fn a_launch_agent_holds_any_path_and_no_environment() {
        let text = plist("ai.ashlr.spool.1", PROGRAM, POOL);
        let words: Vec<_> = text
            .lines()
            .filter_map(|line| line.strip_prefix("    <string>"))
            .map(|line| line.strip_suffix("</string>").unwrap())
            .collect();
        let program = r#"/Größe &lt;1&gt; &amp; "2"/50%h/$HOME/a\b/spool"#;
        let pool = r#"/it's &amp; more/50%h/$HOME/"x"/pool.json"#;
        assert_eq!(words, [program, "--pool", pool, "service", "run"]);
        assert!(!text.contains("Environment") && !text.contains("PATH"));
    }

    #[test]
    fn a_unit_holds_any_path_and_no_environment() {
        let text = unit(PROGRAM, POOL);
        let line = text
            .lines()
            .find(|line| line.starts_with("ExecStart="))
            .unwrap();
        let program = r#""/Größe <1> & \"2\"/50%%h/$HOME/a\\b/spool""#;
        let pool = r#""/it's & more/50%%h/$$HOME/\"x\"/pool.json""#;
        assert_eq!(
            line,
            format!("ExecStart={program} --pool {pool} service run")
        );
        assert!(!text.contains("Environment") && !text.contains("PATH"));
        assert!(text.contains("\nKillMode=process\n") && text.contains("\nRestart=on-failure\n"));
    }

    #[test]
    fn a_value_in_the_registry_holds_what_windows_starts() {
        let (program, pool) = (r"C:\Größe & Co\spool.exe", r"\\?\D:\50%\$HOME\pool.json");
        assert_eq!(
            value(program, pool).unwrap(),
            r#""C:\Größe & Co\spool.exe" --pool "\\?\D:\50%\$HOME\pool.json" service run"#
        );
        let long = |letters| value(program, &"ü".repeat(letters));
        let rest = value(program, "").unwrap().encode_utf16().count();
        assert!(long(260 - rest).is_ok() && long(261 - rest).is_err());
    }
}
