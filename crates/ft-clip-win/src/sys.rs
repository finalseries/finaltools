//! The few Windows calls the store makes that `std` does not offer: random bytes, a rename that reaches the disk
//! before it returns, and the identity of a file.

use std::fs::OpenOptions;
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;

use windows::core::HSTRING;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
use windows::Win32::Storage::FileSystem::{
    GetFileInformationByHandle, MoveFileExW, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, MOVEFILE_REPLACE_EXISTING,
    MOVEFILE_WRITE_THROUGH,
};

/// Fills `buf` from the system's preferred random number generator.
pub(crate) fn random(buf: &mut [u8]) -> io::Result<()> {
    // SAFETY: `buf` is a valid, writable slice for the whole call; no algorithm handle is passed, as the
    // system-preferred flag requires.
    let status = unsafe { BCryptGenRandom(None, buf, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    if status.is_ok() {
        Ok(())
    } else {
        Err(io::Error::other("BCryptGenRandom failed"))
    }
}

/// Renames `from` to `to`, replacing `to`, and returns only once the rename has been written through to the disk.
pub(crate) fn rename_through(from: &Path, to: &Path) -> io::Result<()> {
    let (from, to) = (HSTRING::from(from), HSTRING::from(to));
    // SAFETY: both arguments are NUL-terminated wide strings that live for the whole call.
    unsafe { MoveFileExW(&from, &to, MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH) }.map_err(io::Error::from)
}

/// The volume and file index of what `path` names, file or folder; `None` when it cannot be opened.
pub(crate) fn file_identity(path: &Path) -> Option<(u32, u64)> {
    let f = OpenOptions::new().access_mode(0).custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0).open(path).ok()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is open for the whole call (owned by `f`), and `info` is a valid out pointer.
    unsafe { GetFileInformationByHandle(HANDLE(f.as_raw_handle()), &mut info) }.ok()?;
    Some((info.dwVolumeSerialNumber, (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow)))
}

/// Posts `msg` to a window of this process without waiting; false when it could not be posted.
pub(crate) fn post(hwnd: isize, msg: u32) -> bool {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
    // SAFETY: posting a message with no pointers in it; a window that is gone makes the call fail.
    unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), msg, WPARAM(0), LPARAM(0)) }.is_ok()
}
