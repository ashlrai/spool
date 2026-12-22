//! Hand a staged, opted-in update to an independent CLI on a confirmed exit.
//! The CLI repeats the policy, queue, provenance and app-running checks.

use std::path::Path;

/// Whether an update waits for the app to end. The app quits on the thread that
/// draws its window, and the engine can take seconds to say more.
pub fn waiting() -> bool {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    return std::env::home_dir().is_some_and(|home| native::waiting(&home).unwrap_or(false));
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    false
}

pub fn schedule(trusted_pool: &Path, pool_hash: &str) {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        let (Some(home), Ok(exe)) = (std::env::home_dir(), std::env::current_exe()) else {
            return;
        };
        if let Ok((mut command, _private_copy)) =
            native::prepare(&home, &exe, trusted_pool, pool_hash)
        {
            // Unix spawn returns after exec. An executing private copy remains
            // mapped when the temporary directory is unlinked on this exit.
            let _ = command.spawn();
        }
    }
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    let _ = (trusted_pool, pool_hash);
}

#[cfg(any(all(target_os = "macos", target_arch = "aarch64"), all(unix, test)))]
mod native {
    use crate::engine::{digest, hex};
    use anyhow::{Context, Result, ensure};
    use serde::Deserialize;
    use sha2::{Digest, Sha256};
    use std::{
        fs::{self, File, Metadata, Permissions},
        io::Read,
        os::unix::{
            fs::{MetadataExt, PermissionsExt},
            process::CommandExt,
        },
        path::Path,
        process::{Command, Stdio},
    };
    use tempfile::TempDir;

    #[derive(Deserialize)]
    struct Policy {
        version: u8,
        pool_sha256: String,
        spool_cli: bool,
        spool_desktop: bool,
        source: bool,
    }

    #[derive(Deserialize)]
    struct Receipt {
        version: u8,
        kind: String,
        target: String,
        pending: serde_json::Value,
        installed: Installed,
        staged: Option<Staged>,
    }

    #[derive(Deserialize)]
    struct Installed {
        tag: String,
        asset: String,
        payload: String,
        sha: Option<String>,
        #[serde(default)]
        source: bool,
        engine_sha256: Option<String>,
        desktop_sha256: Option<String>,
    }

    #[derive(Deserialize)]
    struct Staged {
        tag: String,
        sha: String,
        #[serde(default)]
        source: bool,
    }

    impl Receipt {
        fn target(&self, source: bool) -> Option<(&str, &str)> {
            let (tag, sha, mode) = if let Some(stage) = &self.staged {
                (&stage.tag, &stage.sha, stage.source)
            } else {
                (
                    &self.installed.tag,
                    self.installed.sha.as_ref()?,
                    self.installed.source,
                )
            };
            (source == mode && hex(sha, 40)).then_some((tag, sha))
        }
    }

    fn owned(path: &Path, uid: u32, directory: bool) -> Result<Metadata> {
        let info = fs::symlink_metadata(path)?;
        ensure!(
            path.is_absolute()
                && path.canonicalize()? == path
                && info.uid() == uid
                && info.mode() & 0o022 == 0
                && if directory {
                    info.is_dir()
                } else {
                    info.is_file()
                },
            "Unsafe update path"
        );
        Ok(info)
    }

    fn json<T: serde::de::DeserializeOwned>(path: &Path, uid: u32) -> Result<T> {
        let info = owned(path, uid, false)?;
        ensure!(info.len() <= 16384, "Invalid update record");
        let mut raw = Vec::new();
        File::open(path)?.take(16385).read_to_end(&mut raw)?;
        ensure!(raw.len() <= 16384, "Invalid update record");
        Ok(serde_json::from_slice(&raw)?)
    }

    fn receipt(store: &Path, kind: &str, uid: u32) -> Result<Receipt> {
        let folder = store.join("updates").join(kind);
        owned(&folder, uid, true)?;
        let record: Receipt = json(&folder.join("state.json"), uid)?;
        ensure!(
            record.version == 1
                && record.kind == kind
                && record.target == "aarch64-apple-darwin"
                && record.pending.is_null()
                && digest(&record.installed.payload)
                && digest(&record.installed.asset),
            "Incomplete or invalid update receipt"
        );
        Ok(record)
    }

    pub(super) fn waiting(home: &Path) -> Result<bool> {
        let uid = fs::symlink_metadata(home)?.uid();
        let store = home.join(".local/share/spool");
        let staged = |kind| receipt(&store, kind, uid).map(|record| record.staged.is_some());
        Ok(staged("desktop")? || staged("cli")?)
    }

    fn executable(path: &Path, uid: u32) -> Result<String> {
        const MAX: u64 = 64 * 1024 * 1024;
        let info = owned(path, uid, false)?;
        ensure!(
            info.mode() & 0o100 != 0 && (1..=MAX).contains(&info.len()),
            "Unsafe executable"
        );
        let mut hash = Sha256::new();
        let bytes = std::io::copy(&mut File::open(path)?.take(MAX + 1), &mut hash)?;
        ensure!(bytes == info.len(), "Executable changed");
        Ok(format!("{:x}", hash.finalize()))
    }

    pub(super) fn prepare(
        home: &Path,
        running: &Path,
        pool: &Path,
        pool_hash: &str,
    ) -> Result<(Command, Option<TempDir>)> {
        ensure!(digest(pool_hash), "Invalid pool hash");
        let uid = fs::symlink_metadata(running)?.uid();
        owned(home, uid, true)?;
        owned(pool, uid, false)?;
        let state = pool.parent().context("Missing pool folder")?.join(".spool");
        owned(&state, uid, true)?;
        let policy: Policy = json(&state.join(format!("upkeep-policy-{pool_hash}.json")), uid)?;
        ensure!(
            policy.version == 1
                && policy.pool_sha256 == pool_hash
                && policy.spool_cli
                && policy.spool_desktop,
            "Paired updates are disabled"
        );

        let bundle = home.join("Applications/Spool.app/Contents/MacOS");
        ensure!(
            running == bundle.join("spool-desktop"),
            "Outside the managed app"
        );
        let store = home.join(".local/share/spool");
        let bin = store.join("bin");
        for folder in [
            "Applications",
            "Applications/Spool.app",
            "Applications/Spool.app/Contents",
            ".local",
            ".local/share",
            ".local/share/spool",
            ".local/share/spool/updates",
        ] {
            owned(&home.join(folder), uid, true)?;
        }
        owned(&bundle, uid, true)?;
        owned(&bin, uid, true)?;
        let desktop = receipt(&store, "desktop", uid)?;
        let cli = receipt(&store, "cli", uid)?;
        let target = desktop
            .target(policy.source)
            .context("No trusted desktop revision")?;
        ensure!(
            desktop.installed.tag == concat!("v", env!("CARGO_PKG_VERSION"))
                && (desktop.staged.is_some() || cli.staged.is_some())
                && cli.target(false) == Some(target),
            "Incomplete or unrelated update pair"
        );

        let managed = bin.join("spool");
        let active = executable(&managed, uid)?;
        ensure!(
            active == cli.installed.asset && active == cli.installed.payload,
            "Managed CLI changed"
        );
        let sibling = bundle.join("spool");
        let trusted = executable(&sibling, uid)?;
        ensure!(
            desktop.installed.engine_sha256.as_ref() == Some(&trusted)
                && desktop.installed.desktop_sha256 == Some(executable(running, uid)?),
            "Installed app changed"
        );
        // A CLI released separately can differ from the app's engine after
        // local compilation or signing. Never dispatch a differing executable
        // just because a mutable local receipt contains its hash.
        let mut private_copy = None;
        let program = if trusted == active {
            managed
        } else {
            let directory = tempfile::Builder::new()
                .prefix(".finish-")
                .permissions(Permissions::from_mode(0o700))
                .tempdir_in(bin)?;
            let copy = directory.path().join("spool");
            fs::copy(&sibling, &copy)?;
            ensure!(executable(&copy, uid)? == trusted, "Copied engine changed");
            private_copy = Some(directory);
            copy
        };
        let mut command = Command::new(program);
        command
            .arg("--pool")
            .arg(pool)
            .args(["upkeep", "finish-desktop"])
            .env_clear()
            .env("HOME", home)
            .env(
                "PATH",
                "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin",
            )
            .current_dir(home)
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        Ok((command, private_copy))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use serde_json::{Value, json};
        use std::{os::unix::fs::symlink, path::PathBuf};

        const ENGINE: &[u8] = b"trusted bundled engine";
        const NEXT: &str = "v900.0.0";
        const SHA: &str = "1234567890123456789012345678901234567890";

        struct Fixture {
            _root: TempDir,
            home: PathBuf,
            pool: PathBuf,
            policy: PathBuf,
            running: PathBuf,
            managed: PathBuf,
            hash: String,
        }

        fn write(path: &Path, body: &[u8], mode: u32) -> Result<()> {
            let dir = path.parent().unwrap();
            fs::create_dir_all(dir)?;
            fs::write(path, body)?;
            fs::set_permissions(path, Permissions::from_mode(mode))?;
            Ok(())
        }

        impl Fixture {
            fn new() -> Result<Self> {
                let tmp = tempfile::tempdir()?;
                let home = tmp.path().canonicalize()?;
                let hash = "a".repeat(64);
                let pool = home.join("example factory/pool.json");
                let policy = home.join(format!("example factory/.spool/upkeep-policy-{hash}.json"));
                let running = home.join("Applications/Spool.app/Contents/MacOS/spool-desktop");
                let managed = home.join(".local/share/spool/bin/spool");
                write(&pool, b"{}", 0o600)?;
                write(&running, b"fixture app", 0o755)?;
                write(&running.with_file_name("spool"), ENGINE, 0o755)?;
                write(&managed, ENGINE, 0o755)?;
                write(
                    &policy,
                    json!({"version":1,"pool_sha256":hash,"spool_cli":true,
                    "spool_desktop":true,"source":false})
                    .to_string()
                    .as_bytes(),
                    0o600,
                )?;
                let output = Self {
                    _root: tmp,
                    home,
                    pool,
                    policy,
                    running,
                    managed,
                    hash,
                };
                for kind in ["cli", "desktop"] {
                    let digest = format!("{:x}", Sha256::digest(ENGINE));
                    let record = json!({"version":1, "target":"aarch64-apple-darwin",
                        "kind":kind, "pending":null, "installed":{"asset":digest, "payload":digest,
                        "engine_sha256":digest,"desktop_sha256":format!("{:x}", Sha256::digest(b"fixture app")),
                        "tag":concat!("v", env!("CARGO_PKG_VERSION"))}, "staged":{"tag":NEXT,"sha":SHA}});
                    write(&output.receipt(kind), record.to_string().as_bytes(), 0o600)?;
                }
                Ok(output)
            }

            fn receipt(&self, kind: &str) -> PathBuf {
                self.home
                    .join(format!(".local/share/spool/updates/{kind}/state.json"))
            }

            fn prepare(&self) -> Result<(Command, Option<TempDir>)> {
                prepare(&self.home, &self.running, &self.pool, &self.hash)
            }
        }

        #[test]
        fn fixed_program_arguments_and_environment_never_use_an_alternate_path() -> Result<()> {
            let fixture = Fixture::new()?;
            let (command, private) = fixture.prepare()?;
            assert!(private.is_none());
            assert_eq!(command.get_program(), fixture.managed);
            assert_eq!(
                command.get_args().collect::<Vec<_>>(),
                [
                    Path::new("--pool"),
                    fixture.pool.as_path(),
                    Path::new("upkeep"),
                    Path::new("finish-desktop"),
                ]
            );
            assert_eq!(command.get_envs().count(), 2);
            assert_eq!(command.get_current_dir(), Some(fixture.home.as_path()));
            Ok(())
        }

        #[test]
        fn later_upgrade_uses_an_ephemeral_verified_sibling_when_builds_differ() -> Result<()> {
            let fixture = Fixture::new()?;
            let sibling = fixture.running.with_file_name("spool");
            write(&sibling, b"trusted local build", 0o755)?;
            let record = fixture.receipt("desktop");
            let mut json: Value = serde_json::from_slice(&fs::read(&record)?)?;
            json["installed"]["engine_sha256"] =
                json!(format!("{:x}", Sha256::digest(b"trusted local build")));
            fs::write(record, json.to_string())?;
            let (command, private) = fixture.prepare()?;
            let path = Path::new(command.get_program());
            assert!(path.starts_with(private.as_ref().unwrap().path()));
            assert_eq!(fs::read(path)?, fs::read(sibling)?);
            assert_eq!(fs::read(&fixture.managed)?, ENGINE);
            drop(private);
            assert!(!path.exists());
            Ok(())
        }

        #[test]
        fn policy_requires_the_active_revision_both_permissions_and_matching_source() -> Result<()>
        {
            let fixture = Fixture::new()?;
            let original: Value = serde_json::from_slice(&fs::read(&fixture.policy)?)?;
            for (key, value) in [
                ("version", json!(2)),
                ("spool_cli", json!(false)),
                ("spool_desktop", json!(false)),
                ("source", json!(true)),
                ("pool_sha256", json!("b".repeat(64))),
            ] {
                let mut changed = original.clone();
                changed[key] = value;
                fs::write(&fixture.policy, changed.to_string())?;
                assert!(fixture.prepare().is_err(), "{key}");
            }
            fs::remove_file(&fixture.policy)?;
            assert!(fixture.prepare().is_err());
            Ok(())
        }

        #[test]
        fn mismatched_or_running_updates_and_unmanaged_apps_are_ignored() -> Result<()> {
            let fixture = Fixture::new()?;
            for kind in ["cli", "desktop"] {
                let path = fixture.receipt(kind);
                let raw = fs::read(&path)?;
                for (field, value) in [
                    ("pending", json!({"slot":"in-flight"})),
                    ("installed", Value::Null),
                    ("staged", Value::Null),
                    ("staged", json!({"tag":"v5.0.0","sha":SHA})),
                    ("staged", json!({"tag":NEXT,"sha":"b".repeat(40)})),
                ] {
                    let mut record: Value = serde_json::from_slice(&raw)?;
                    record[field] = value;
                    fs::write(&path, record.to_string())?;
                    assert!(fixture.prepare().is_err(), "{kind} {field}");
                }
                fs::write(&path, raw)?;
            }
            assert!(
                prepare(
                    &fixture.home,
                    &fixture.managed,
                    &fixture.pool,
                    &fixture.hash
                )
                .is_err()
            );
            Ok(())
        }

        #[test]
        fn quitting_asks_the_engine_only_while_an_update_waits() -> Result<()> {
            let fixture = Fixture::new()?;
            for kind in ["desktop", "cli"] {
                assert!(waiting(&fixture.home)?);
                let path = fixture.receipt(kind);
                let mut record: Value = serde_json::from_slice(&fs::read(&path)?)?;
                record["staged"] = Value::Null;
                fs::write(path, record.to_string())?;
            }
            assert!(!waiting(&fixture.home)?);
            fs::remove_file(fixture.receipt("cli"))?;
            assert!(waiting(&fixture.home).is_err());
            Ok(())
        }

        #[test]
        fn a_new_app_can_finish_only_the_cli_from_its_own_release() -> Result<()> {
            let fixture = Fixture::new()?;
            let path = fixture.receipt("desktop");
            let mut app: Value = serde_json::from_slice(&fs::read(&path)?)?;
            app["staged"] = Value::Null;
            app["installed"]["sha"] = json!(SHA);
            fs::write(&path, app.to_string())?;
            let path = fixture.receipt("cli");
            let mut cli: Value = serde_json::from_slice(&fs::read(&path)?)?;
            cli["staged"]["tag"] = app["installed"]["tag"].clone();
            fs::write(&path, cli.to_string())?;
            assert!(fixture.prepare().is_ok());
            cli["staged"]["sha"] = json!("a".repeat(40));
            fs::write(&path, cli.to_string())?;
            assert!(fixture.prepare().is_err());
            Ok(())
        }

        #[test]
        fn a_replaced_sibling_or_desktop_is_never_copied_or_launched() -> Result<()> {
            for name in ["spool", "spool-desktop"] {
                let fixture = Fixture::new()?;
                write(&fixture.running.with_file_name(name), b"foreign", 0o755)?;
                assert!(fixture.prepare().is_err());
                assert_eq!(fs::read_dir(fixture.managed.parent().unwrap())?.count(), 1);
            }
            Ok(())
        }

        #[test]
        fn changed_untrusted_or_symlinked_managed_executable_cannot_launch() -> Result<()> {
            let fixture = Fixture::new()?;
            for (data, mode) in [
                (b"changed" as &[u8], 0o700),
                (ENGINE, 0o777),
                (ENGINE, 0o600),
            ] {
                write(&fixture.managed, data, mode)?;
                assert!(fixture.prepare().is_err());
            }
            fs::remove_file(&fixture.managed)?;
            symlink(fixture.running.with_file_name("spool"), &fixture.managed)?;
            assert!(fixture.prepare().is_err());
            Ok(())
        }
    }
}
