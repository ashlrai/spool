//! How much room a disk has, asked from the system.
use std::path::Path;

/// How large the disk under a folder is, and what this user can still write there.
#[cfg(target_os = "macos")]
pub(super) fn space(folder: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let folder = std::ffi::CString::new(folder.as_os_str().as_bytes()).ok()?;
    // SAFETY: all zeros are valid for these numbers, and the path ends with a zero. `statvfs`
    // of a Mac counts blocks in 32 bits, which are too few for a large disk.
    let mut of: libc::statfs = unsafe { std::mem::zeroed() };
    let done = unsafe { libc::statfs(folder.as_ptr(), &mut of) } == 0;
    let bytes = |blocks: u64| blocks.checked_mul(of.f_bsize.into());
    bytes(of.f_blocks).zip(bytes(of.f_bavail)).filter(|_| done)
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(super) fn space(folder: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let folder = std::ffi::CString::new(folder.as_os_str().as_bytes()).ok()?;
    // SAFETY: all zeros are valid for these numbers, and the path ends with a zero.
    let mut of: libc::statvfs = unsafe { std::mem::zeroed() };
    let done = unsafe { libc::statvfs(folder.as_ptr(), &mut of) } == 0;
    let bytes = |blocks: u64| blocks.checked_mul(of.f_frsize);
    bytes(of.f_blocks).zip(bytes(of.f_bavail)).filter(|_| done)
}

#[cfg(windows)]
pub(super) fn space(folder: &Path) -> Option<(u64, u64)> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let folder: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
    let (mut free, mut total) = (0, 0);
    // SAFETY: the path ends with a zero, and both numbers outlive the call.
    let done = unsafe {
        GetDiskFreeSpaceExW(folder.as_ptr(), &mut free, &mut total, std::ptr::null_mut())
    };
    (done != 0).then_some((total, free))
}
