//! Opens a receipt only if it is a file of its own, under this one name.
use super::*;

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
