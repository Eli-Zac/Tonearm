//! How much room is left where the downloads are kept.

use std::path::Path;

/// Bytes free for the app on the drive of `dir`. None when it can't be told.
#[cfg(windows)]
pub(super) fn free(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let path: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0;
    // SAFETY: the path ends in a zero, and only the first count is asked for.
    let ok = unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(free)
}

/// Bytes free for the app on the drive of `dir`. None when it can't be told.
#[cfg(unix)]
pub(super) fn free(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut drive = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: the path ends in a zero, and `drive` is read only once filled.
    let drive = unsafe { (libc::statvfs(path.as_ptr(), drive.as_mut_ptr()) == 0).then(|| drive.assume_init())? };
    #[allow(clippy::unnecessary_cast)] // Their sizes differ between systems.
    Some(drive.f_bavail as u64 * drive.f_frsize as u64)
}

#[cfg(test)]
mod tests {
    #[test]
    fn it_tells_the_room_left() {
        assert!(super::free(&std::env::temp_dir()).is_some_and(|free| free > 0));
        assert_eq!(super::free(std::path::Path::new("no such folder/at all")), None);
    }
}
