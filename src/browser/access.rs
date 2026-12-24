//! Check the macOS permissions of this launcher without visiting a page.
//! Background reads have no path to --request. Only the system can grant access.
use super::*;
use crate::transport;

#[derive(clap::Args, Default)]
pub struct Options {
    /// Ask macOS for one permission after reviewing this launcher's status.
    #[arg(long, value_parser = ["accessibility", "automation"], requires = "expect_pool")]
    request: Option<String>,
    /// Require this exact pool_sha256 before checking access or opening a system prompt.
    #[arg(long, value_parser = digest)]
    expect_pool: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Permissions {
    accessibility: bool,
    chrome: Automation,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Automation {
    Allowed,
    Prompt,
    Denied,
    Closed,
    Ambiguous,
    Unavailable,
}

fn digest(text: &str) -> Result<String> {
    ensure!(
        text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
        "Copy the whole pool_sha256 from spool browser access"
    );
    Ok(text.to_owned())
}

impl Permissions {
    fn obstacle(&self) -> Option<&'static str> {
        Some(match self.chrome {
            _ if !self.accessibility => {
                "Spool needs Accessibility to read Claude's usage page. Allow it in System Settings, under Privacy & Security."
            }
            Automation::Allowed => return None,
            Automation::Prompt => {
                "macOS has to let Spool find pages in Google Chrome. Request it in Usage, under Offers."
            }
            Automation::Denied => {
                "Switch on Google Chrome for Spool in System Settings, under Privacy & Security, Automation."
            }
            Automation::Closed => {
                "Google Chrome is closed. Spool reads this on Claude's usage page there."
            }
            Automation::Ambiguous => "More than one Google Chrome is running. Quit all but one.",
            Automation::Unavailable => "Google Chrome does not answer. Start it again.",
        })
    }
}

/// What keeps this launcher from reading Claude's usage page, if anything does.
pub(crate) fn obstacle() -> Option<String> {
    if !cfg!(target_os = "macos") {
        return Some("Here only Spool's Chrome extension can read Claude's usage page.".into());
    }
    match probe(None) {
        Ok(access) => access.obstacle().map(Into::into),
        Err(error) => Some(format!("{error}.")),
    }
}

/// Whether Chrome runs behind another app, so that no work in it is disturbed.
pub(crate) fn behind() -> bool {
    let ask = |args: &[&str]| {
        let argv = [&["/usr/bin/lsappinfo"], args].concat();
        let argv: Vec<_> = argv.into_iter().map(String::from).collect();
        let said = transport::invoke(&argv, &std::env::temp_dir(), &[], 2_000, 4096, &[]);
        said.map_or_else(
            |_| String::new(),
            |out| String::from_utf8_lossy(&out.stdout).into(),
        )
    };
    let chrome = ask(&["find", "bundleid=com.google.Chrome"]);
    waits(&chrome, &ask(&["front"]))
}

/// Both name an app by a number first. Chrome's is followed by its name.
fn waits(chrome: &str, front: &str) -> bool {
    let front = front.trim().trim_end_matches(':');
    !front.is_empty() && !chrome.trim().is_empty() && !chrome.starts_with(front)
}

fn probe(request: Option<&str>) -> Result<Permissions> {
    let dir = tempfile::tempdir()?;
    let mut args = vec!["-"];
    args.extend(request);
    let result = transport::swift(
        &args,
        dir.path(),
        include_bytes!("../../adapters/usage_access.swift"),
        if request.is_some() { 120_000 } else { 35_000 },
        1024,
    )?;
    ensure!(
        result.success,
        "Cannot check access. Check Swift on this Mac"
    );
    transport::object(&result.stdout).context("Invalid Mac permission report")
}

pub(super) fn run(options: Options, path: &Path) -> Result<Value> {
    ensure!(
        cfg!(target_os = "macos"),
        "Chrome permission checks require macOS"
    );
    check(options, path, probe)
}

fn check(
    options: Options,
    path: &Path,
    inspect: impl FnOnce(Option<&str>) -> Result<Permissions>,
) -> Result<Value> {
    ensure!(
        path.is_symlink() || path.try_exists().unwrap_or(true),
        "No pool file at {}. Run from the folder that has it or pass --pool",
        path.display()
    );
    // A file that cannot be opened may still hold a valid pool.
    let cannot_open = || {
        format!(
            "Cannot open the pool file at {}. Check its permissions and links",
            path.display()
        )
    };
    let meta = fs::metadata(path).with_context(cannot_open)?;
    ensure!(
        !meta.is_dir(),
        "{} is a folder, not a pool file. Pass the pool file with --pool",
        path.display()
    );
    ensure!(
        meta.is_file(),
        "{} is not a regular file. Pass the pool file with --pool",
        path.display()
    );
    ensure!(
        meta.len() <= 1024 * 1024,
        "{} is too large to be a pool file. Pass the pool file with --pool",
        path.display()
    );
    let raw = fs::read(path).with_context(cannot_open)?;
    ensure!(
        !raw.iter().all(u8::is_ascii_whitespace),
        "{} is empty. Write a pool file or pass one with --pool",
        path.display()
    );
    // Parser errors can quote private pool values. Name only the file.
    let pool = read::<Pool>(path).ok().with_context(|| {
        format!(
            "Cannot read a valid pool from {}. Check the file",
            path.display()
        )
    })?;
    let pool = hash(&pool)?;
    ensure!(
        match options.expect_pool {
            Some(pin) => pin == pool,
            None => options.request.is_none(),
        },
        "The expected pool_sha256 does not match the current pool. Run spool browser access and copy its pool_sha256"
    );
    let access = inspect(options.request.as_deref())?;
    Ok(json!({"version":1,"pool_sha256":pool,
        "accessibility":access.accessibility,"chrome":access.chrome}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(clap::Parser)]
    struct AccessArgs {
        #[command(flatten)]
        options: Options,
    }

    #[test]
    fn passive_pin_is_accepted_but_requests_still_require_a_pin() -> Result<()> {
        let pool = "2".repeat(64);
        let options = AccessArgs::try_parse_from(["access"])?.options;
        assert!(options.request.is_none() && options.expect_pool.is_none());
        let options = AccessArgs::try_parse_from(["access", "--expect-pool", &pool])?.options;
        assert!(options.request.is_none());
        assert_eq!(options.expect_pool.as_deref(), Some(pool.as_str()));
        for invalid in ["bad".to_owned(), "A".repeat(64), "0".repeat(63)] {
            assert!(
                AccessArgs::try_parse_from(["access", "--expect-pool", invalid.as_str()]).is_err()
            );
        }
        for action in ["accessibility", "automation"] {
            assert!(AccessArgs::try_parse_from(["access", "--request", action]).is_err());
            let options = AccessArgs::try_parse_from([
                "access",
                "--expect-pool",
                &pool,
                "--request",
                action,
            ])?
            .options;
            assert_eq!(options.request.as_deref(), Some(action));
            assert_eq!(options.expect_pool.as_deref(), Some(pool.as_str()));
        }
        Ok(())
    }

    #[test]
    fn permission_check_is_passive_and_requests_pin_the_pool() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("pool.json");
        fs::write(
            &path,
            r#"{"version":1,"default":"local","groups":{},"resources":{},"actions":{}}"#,
        )?;
        let ok = || {
            Ok(Permissions {
                accessibility: false,
                chrome: Automation::Prompt,
            })
        };
        let report = check(Options::default(), &path, |action| {
            assert_eq!(action, None);
            ok()
        })?;
        assert_eq!(report["chrome"], "prompt");
        assert_eq!(report["accessibility"], false);
        let current = report["pool_sha256"].as_str().unwrap().to_owned();
        let wrong = if current == "0".repeat(64) {
            "1".repeat(64)
        } else {
            "0".repeat(64)
        };
        let pinned = AccessArgs::try_parse_from(["access", "--expect-pool", &current])?.options;
        assert_eq!(
            check(pinned, &path, |action| {
                assert_eq!(action, None);
                ok()
            })?,
            report
        );
        let stale = AccessArgs::try_parse_from(["access", "--expect-pool", &wrong])?.options;
        assert!(check(stale, &path, |_| panic!("stale passive inspection")).is_err());
        for pin in [None, Some("0".repeat(64))] {
            let opts = Options {
                request: Some("automation".into()),
                expect_pool: pin,
            };
            assert!(check(opts, &path, |_| panic!("stale setup")).is_err());
        }
        let opts = Options {
            request: Some("accessibility".into()),
            expect_pool: Some(report["pool_sha256"].as_str().unwrap().to_owned()),
        };
        check(opts, &path, |action| {
            assert_eq!(action, Some("accessibility"));
            ok()
        })?;
        Ok(())
    }

    #[test]
    fn chrome_is_left_alone_while_it_is_in_front_or_closed() {
        let chrome = "ASN:0x0-0x2e05d02f-\"Google_Chrome\":\n";
        assert!(waits(chrome, "ASN:0x0-0x2e075047:\n"));
        assert!(!waits(chrome, "ASN:0x0-0x2e05d02f:\n"));
        assert!(!waits("\n", "ASN:0x0-0x2e075047:\n"));
        assert!(!waits(chrome, ""));
    }

    #[test]
    fn each_obstacle_says_what_helps() {
        let words = |accessibility, chrome| {
            Permissions {
                accessibility,
                chrome,
            }
            .obstacle()
        };
        assert_eq!(words(true, Automation::Allowed), None);
        for (accessibility, chrome, part) in [
            (false, Automation::Allowed, "Allow it in System Settings"),
            (true, Automation::Prompt, "Request it in Usage"),
            (true, Automation::Denied, "Switch on Google Chrome"),
            (true, Automation::Closed, "is closed"),
            (true, Automation::Ambiguous, "Quit all but one"),
            (true, Automation::Unavailable, "Start it again"),
        ] {
            let said = words(accessibility, chrome).unwrap();
            assert!(said.contains(part), "{said}");
        }
    }

    #[test]
    fn permission_status_cannot_contain_account_or_tab_data() {
        for raw in [
            r#"{"accessibility":true,"chrome":"granted"}"#,
            r#"{"accessibility":false,"chrome":"closed","url":"private"}"#,
            r#"{"accessibility":"true","chrome":"allowed"}"#,
        ] {
            assert!(transport::object::<Permissions>(raw.as_bytes()).is_none());
        }
    }
}
