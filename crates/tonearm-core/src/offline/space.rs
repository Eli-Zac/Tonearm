//! How much room is left where the downloads are kept.

use crate::innertube::model::Item;
use std::path::Path;

/// What asking for songs came to.
pub enum Start {
    /// They download now; the ones that weren't here yet.
    Coming(Vec<Item>),
    /// They won't fit: what to ask before starting anyway.
    NoRoom(String),
}

/// Bytes the downloads may still take: what is free on their drive, but for
/// the room always left.
pub(super) fn left() -> u64 {
    super::downloads_dir().and_then(|dir| dir.ancestors().find_map(free)).map_or(u64::MAX, |free| free.saturating_sub(super::waiting::ROOM))
}

/// How big the cache, now `used` bytes, may be with `left` more to take on its
/// drive: its `limit`, but over 5 GB only as far as the drive has room.
pub(super) fn cache_room(limit: u64, used: u64, left: u64) -> u64 {
    limit.min(used.saturating_add(left).max(5 << 30))
}

/// What to ask before downloading `songs` when they, with those already on
/// their way, are about more than there is room for. None when they fit.
pub(super) fn too_big(songs: &[Item]) -> Option<String> {
    let new = songs.iter().filter(|song| song.video_id.as_deref().is_none_or(|id| !super::is_downloaded(id) && !super::waiting::is_queued(id)));
    let seconds: f64 = new.map(length).sum();
    if seconds == 0.0 {
        return None;
    }
    let coming: f64 = super::waiting::items().iter().map(length).sum();
    let rate = super::bytes_a_second();
    words((seconds * rate) as u64, (coming * rate) as u64, left())
}

/// A song's length in seconds, an ordinary one's where it isn't said.
fn length(song: &Item) -> f64 {
    match song.duration_secs() {
        said if said > 0.0 => said as f64,
        _ => 210.0,
    }
}

fn words(new: u64, coming: u64, left: u64) -> Option<String> {
    if new.saturating_add(coming) <= left {
        return None;
    }
    let device = if cfg!(target_os = "android") { "phone" } else { "computer" };
    let size = super::size_text;
    let room = left.saturating_sub(coming);
    let room = if room < 1 << 20 { "no room left".into() } else { format!("room for {}", size(room)) };
    Some(format!("It needs about {}, and there's {room} on this {device}.", size(new)))
}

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
    fn a_big_cache_stops_where_the_drive_is_full() {
        const GB: u64 = 1 << 30;
        assert_eq!(super::cache_room(50 * GB, 8 * GB, 100 * GB), 50 * GB);
        assert_eq!(super::cache_room(50 * GB, 8 * GB, 2 * GB), 10 * GB);
        assert_eq!(super::cache_room(50 * GB, 8 * GB, 0), 8 * GB);
        assert_eq!(super::cache_room(5 * GB, 4 * GB, 0), 5 * GB);
        assert_eq!(super::cache_room(GB, GB, u64::MAX), GB);
    }

    #[test]
    fn it_asks_only_when_they_wont_fit() {
        const GB: u64 = 1 << 30;
        assert_eq!(super::words(2 * GB, 0, 2 * GB), None);
        assert!(super::words(4 * GB, 0, 5 * GB / 2).unwrap().starts_with("It needs about 4 GB, and there's room for 2.5 GB on this "));
        // Those on their way take their part of the room first.
        assert!(super::words(2 * GB, GB, 2 * GB).unwrap().contains("room for 1 GB"));
        assert!(super::words(GB, GB, GB).unwrap().contains("no room left"));
    }

    #[test]
    fn it_tells_the_room_left() {
        assert!(super::free(&std::env::temp_dir()).is_some_and(|free| free > 0));
        assert_eq!(super::free(std::path::Path::new("no such folder/at all")), None);
    }
}
