//! Check the macOS permissions of this launcher without visiting a page.
//! Background reads have no path to --request. Only the system can grant access.
use super::*;
use crate::transport;

#[derive(clap::Args, Default)]
pub struct Options {
    /// Ask macOS for one permission after reviewing this launcher's status.
    #[arg(long, value_parser = ["accessibility", "automation"], requires = "expect_pool")]
    request: Option<String>,
    /// Require this exact pool_sha256 before opening a system prompt.
    #[arg(long, value_parser = digest, requires = "request")]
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

fn probe(request: Option<&str>) -> Result<Permissions> {
    let dir = tempfile::tempdir()?;
    let mut argv = vec!["/usr/bin/swift".into(), "-".into()];
    if let Some(name) = request {
        argv.push(name.to_owned());
    }
    let result = transport::invoke(
        &argv,
        dir.path(),
        include_bytes!("../../adapters/usage_access.swift"),
        if request.is_some() { 120_000 } else { 35_000 },
        1024,
        &["HOME".into(), "TMPDIR".into(), "DEVELOPER_DIR".into()],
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
    let pool = hash(&read::<Pool>(path)?)?;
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
