//! Opens a receipt only if it is a file of its own, under this one name.
//! A proof diagnostic is kept only when it is this program's own short stage.
use super::*;

/// What a trusted proof may say when it cannot run. Other output is ignored.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Held {
    version: u8,
    status: String,
    stage: String,
}

/// The stage of a held proof, and only from this program's own `prove`.
pub(crate) fn proof_stage(command: &[String], raw: &[u8]) -> Option<&'static str> {
    if !crate::upkeep::ours(command.first()?) || command.get(1).map(String::as_str) != Some("prove")
    {
        return None;
    }
    let said: Held = crate::transport::object(raw).filter(|_| raw.len() <= 256)?;
    (said.version == 1 && said.status == "held")
        .then(|| crate::prove::stage_name(&said.stage))
        .flatten()
}

/// The held receipt text. A recognized stage is named; anything else stays generic.
pub(crate) fn held_why(code: Option<i32>, stage: Option<&str>) -> String {
    let ended = match code {
        Some(code) => format!("the check ended with code {code}, and only 0 and 1 are answers"),
        None => "the check was ended from outside".into(),
    };
    match stage.filter(|stage| crate::prove::known_stage(stage)) {
        Some(crate::prove::FILES) => {
            "the tests of this job pass in the project, and not with the files of the job alone. Add to \
             `files` what they need, such as pyproject.toml. Packages have to be installed by the \
             command itself, as in sh -c \"npm ci && npm test\""
                .into()
        }
        Some(stage) => format!("{ended}. What broke is its {stage}"),
        None => format!("{ended}. Run it yourself to see what it says"),
    }
}

#[cfg(unix)]
pub(crate) fn open_receipt(path: &Path) -> Result<File> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(meta.is_file() && meta.nlink() == 1, "aliased receipt");
    Ok(file)
}

#[cfg(windows)]
pub(crate) fn open_receipt(path: &Path) -> Result<File> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
        GetFileInformationByHandle,
    };
    let file = File::options()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file owns its open handle and info is a writable typed buffer.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    ensure!(
        file.metadata()?.is_file()
            && info.nNumberOfLinks == 1
            && info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "aliased receipt"
    );
    Ok(file)
}

#[test]
fn a_receipt_with_another_name_is_not_opened() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let receipt = dir.path().join("receipt.json");
    let alias = dir.path().join("alias.json");
    fs::write(&receipt, b"{}")?;
    assert!(open_receipt(&receipt).is_ok());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&receipt, &alias)?;
        assert!(open_receipt(&alias).is_err());
        fs::remove_file(&alias)?;
    }
    fs::hard_link(&receipt, &alias)?;
    assert!(open_receipt(&receipt).is_err());
    assert!(open_receipt(&alias).is_err());
    Ok(())
}

#[test]
fn a_proof_stage_is_taken_only_from_a_short_exact_receipt() {
    let spool = std::env::current_exe().unwrap();
    let own = [spool.to_string_lossy().into_owned(), "prove".into()];
    let told = |raw: &[u8]| proof_stage(&own, raw);
    for stage in ["prerequisites", "source", "cache", "setup", "files"] {
        let raw = serde_json::to_vec(&serde_json::json!({
            "version":1,"status":"held","stage":stage
        }))
        .unwrap();
        assert_eq!(told(&raw), Some(stage));
        assert!(told(&[&[b' '; 256][..], &raw].concat()).is_none());
    }
    for bad in [
        r#"[1,"held","source"]"#,
        r#"{"version":1,"status":"held"}"#,
        r#"{"version":1,"status":"held","stage":"private"}"#,
        r#"{"version":1,"status":"held","stage":{"source":null}}"#,
        r#"{"version":1,"status":"held","stage":"source","stage":"cache"}"#,
        r#"{"version":1,"status":"held","stage":"source","error":"secret"}"#,
        r#"{"version":1,"status":"proven","stage":"source"}"#,
        r#"{"version":1,"status":"held","stage":"source"}{}"#,
        r#"{"version":2,"status":"held","stage":"source"}"#,
        r#"{"version":1,"failed":["tests-fail"]}"#,
    ] {
        assert!(told(bad.as_bytes()).is_none(), "{bad}");
    }
    let good = br#"{"version":1,"status":"held","stage":"source"}"#;
    assert!(proof_stage(&["sh".into(), "prove".into()], good).is_none());
    assert!(proof_stage(&[own[0].clone(), "check".into()], good).is_none());
    assert_eq!(
        held_why(Some(2), Some("source")),
        "the check ended with code 2, and only 0 and 1 are answers. What broke is its source"
    );
    assert_eq!(
        held_why(Some(2), Some("private")),
        "the check ended with code 2, and only 0 and 1 are answers. Run it yourself to see what it says"
    );
    assert_eq!(
        held_why(Some(2), None),
        "the check ended with code 2, and only 0 and 1 are answers. Run it yourself to see what it says"
    );
}
