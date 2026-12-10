//! Starting a terminal: one `CreateProcessW` that names the file to run and hands it a command line built by
//! [`join_command_line`], so nothing searches for the program and no shell reads the line (SAFE-302).

use std::path::{Path, PathBuf};

use ft_actions_core::terminal::join_command_line;
use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_DIRECTORY, ERROR_FILENAME_EXCED_RANGE, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};
use windows::Win32::System::Threading::{
    CreateProcessW, CREATE_NEW_CONSOLE, CREATE_UNICODE_ENVIRONMENT, PROCESS_INFORMATION, STARTUPINFOW,
};

use crate::{Failure, Outcome, Start};

/// `s.exe` started as the module (`lpApplicationName`), with the command line of `s.exe` and the launch's
/// arguments, in a console of its own, inheriting no handle, in the launch's start folder. Both handles it returns
/// are closed at once; the terminal is not waited for.
pub(crate) fn start(s: &Start) -> Outcome {
    let Some(exe) = s.exe.to_str() else { return Outcome::Failed(Failure::Missing) };
    let module = HSTRING::from(exe);
    let mut line: Vec<u16> = join_command_line(exe, &s.launch.args).encode_utf16().chain(std::iter::once(0)).collect();
    let dir = HSTRING::from(s.launch.dir.as_str());
    let si = STARTUPINFOW { cb: std::mem::size_of::<STARTUPINFOW>() as u32, ..Default::default() };
    let mut pi = PROCESS_INFORMATION::default();
    // SAFETY: every string outlives the call; the line buffer is writable as CreateProcessW requires.
    let started = unsafe {
        CreateProcessW(
            PCWSTR(module.as_ptr()),
            Some(PWSTR(line.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_NEW_CONSOLE | CREATE_UNICODE_ENVIRONMENT,
            None,
            PCWSTR(dir.as_ptr()),
            &si,
            &mut pi,
        )
    };
    match started {
        Ok(()) => {
            // SAFETY: both handles were just returned to us and are closed once.
            unsafe {
                let _ = CloseHandle(pi.hThread);
                let _ = CloseHandle(pi.hProcess);
            }
            Outcome::Done
        }
        Err(e) => Outcome::Failed(match e.code() {
            c if c == ERROR_FILE_NOT_FOUND.to_hresult() || c == ERROR_PATH_NOT_FOUND.to_hresult() => Failure::NotInstalled,
            c if c == ERROR_DIRECTORY.to_hresult() => Failure::Missing,
            c if c == ERROR_FILENAME_EXCED_RANGE.to_hresult() => Failure::TooLong,
            _ => Failure::Refused,
        }),
    }
}

/// Whether `exe` is exactly one of `helpers`: the same file once both are resolved, not one in the same folder or
/// whose path starts the same. A path that cannot be resolved is no helper.
pub fn is_test_helper(exe: &Path, helpers: &[PathBuf]) -> bool {
    let Ok(exe) = std::fs::canonicalize(exe) else { return false };
    helpers.iter().filter_map(|h| std::fs::canonicalize(h).ok()).any(|h| h == exe)
}
