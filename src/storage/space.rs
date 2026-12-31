//! How much room a disk has, asked from the system, and when it is full.
use super::{GIB, trial};
use std::{fs, path::Path};

/// Why a job waits that needs room on a disk.
pub(crate) const NO_ROOM: &str = "disk_full";

/// With less than this free, a disk of this size is full.
pub(super) fn least(total: u64) -> u64 {
    (total / 100).min(2 * GIB)
}

/// The bytes that a test says are left. No test can fill a disk.
fn pretended() -> Option<u64> {
    let test = std::env::var_os("SPOOL_TEST_DISK_LEFT");
    let test = test.filter(|_| cfg!(debug_assertions))?;
    fs::read_to_string(test).ok()?.trim().parse().ok()
}

/// What a write meets on a disk that a test says is full.
#[cfg(debug_assertions)]
pub(crate) fn pretend() -> std::io::Result<()> {
    match pretended() {
        Some(0) => Err(std::io::ErrorKind::StorageFull.into()),
        _ => Ok(()),
    }
}

/// Whether the disk of this factory, or the one on which checks work, is as full as one that
/// gets no new job. What fails then says nothing about whoever made it.
pub(crate) fn full(state: &Path) -> bool {
    if let Some(left) = pretended() {
        return left < GIB;
    }
    // A trial leaves the jobs of others alone, also where a disk is only nearly full.
    let most = if trial(state) { 16 << 20 } else { 2 * GIB };
    let temp = std::env::temp_dir();
    [state, &temp]
        .into_iter()
        .filter_map(space)
        .any(|(total, free)| free < least(total).min(most))
}

/// What this user can still write on a disk that was made for a fixed number of files. With
/// next to none of them left it is as full as one without a byte, whatever else is free.
#[cfg(all(unix, not(target_os = "macos")))]
fn usable(free: u64, files: u64, left: u64) -> u64 {
    match left < (files / 100).min(10_000) {
        true => 0,
        false => free,
    }
}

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
    let free = bytes(of.f_bavail).map(|free| usable(free, of.f_files, of.f_favail));
    bytes(of.f_blocks).zip(free).filter(|_| done)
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

#[cfg(all(test, unix, not(target_os = "macos")))]
mod tests {
    use super::usable;

    #[test]
    fn a_disk_that_can_hold_no_more_files_is_full() {
        assert_eq!(usable(400, 6_000_000, 9_999), 0);
        assert_eq!(usable(400, 6_000_000, 10_000), 400);
        // A small one, such as a folder in memory.
        assert_eq!(usable(400, 65_536, 654), 0);
        assert_eq!(usable(400, 65_536, 655), 400);
        // Some kinds make room for files as they need it, and name no number.
        assert_eq!(usable(400, 0, 0), 400);
    }
}
