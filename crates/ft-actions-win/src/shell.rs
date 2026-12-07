//! The real calls. Each runs on a thread with a COM apartment. The two that hand something to another program
//! (an address to the browser, a network path to Explorer) do not exist in a `desktop-tests` build.

use std::path::Path;

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    FOLDERID_Profile, SHGetKnownFolderPath, SHOpenFolderAndSelectItems, SHParseDisplayName, ShellExecuteExW, KF_FLAG_DONT_VERIFY,
    SEE_MASK_CLASSNAME, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::{Failure, Kind, Outcome};

pub(crate) fn home() -> Option<String> {
    known_folder(&FOLDERID_Profile)
}

pub(crate) fn variable(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

pub(crate) fn kind(path: &Path) -> Option<Kind> {
    std::fs::metadata(path).ok().map(|m| if m.is_dir() { Kind::Folder } else { Kind::File })
}

/// A known folder's path, as recorded: not verified, so a redirected folder's host is not contacted to find it.
fn known_folder(id: &windows::core::GUID) -> Option<String> {
    // SAFETY: the string comes from the shell and is freed once with the COM allocator.
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

/// `open` on `file`, with no dialog of the shell's own. `class` pins the handler: with `Folder`, a file put in
/// the folder's place after the check is not started (SAFE-302).
fn execute(file: &str, class: Option<PCWSTR>) -> Outcome {
    let file = HSTRING::from(file);
    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI | if class.is_some() { SEE_MASK_CLASSNAME } else { Default::default() },
        lpVerb: w!("open"),
        lpFile: PCWSTR(file.as_ptr()),
        lpClass: class.unwrap_or(PCWSTR::null()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: every string the structure points at outlives the call.
    match unsafe { ShellExecuteExW(&mut sei) } {
        Ok(()) => Outcome::Done,
        Err(_) => Outcome::Failed(Failure::Refused),
    }
}

/// An `http://` or `https://` address in the default browser (REQ-317, REQ-324). Anything else is refused here
/// too, so no other kind of address reaches the shell (SAFE-302).
#[cfg(not(feature = "desktop-tests"))]
pub(crate) fn open_address(address: &str) -> Outcome {
    let web = ["http://", "https://"].iter().any(|s| address.get(..s.len()).is_some_and(|p| p.eq_ignore_ascii_case(s)));
    if !web {
        return Outcome::Failed(Failure::Refused);
    }
    execute(address, None)
}

pub(crate) fn open_folder(folder: &Path) -> Outcome {
    execute(&folder.to_string_lossy(), Some(w!("Folder")))
}

/// The folder that holds `file`, opened with `file` selected.
pub(crate) fn select_in_folder(file: &Path) -> Outcome {
    let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
    // SAFETY: the item list comes from the shell and is freed once with the COM allocator.
    unsafe {
        if SHParseDisplayName(&HSTRING::from(file.as_os_str()), None, &mut pidl, 0, None).is_err() || pidl.is_null() {
            return Outcome::Failed(Failure::Missing);
        }
        let r = SHOpenFolderAndSelectItems(pidl, None, 0);
        CoTaskMemFree(Some(pidl as *const _));
        if r.is_ok() {
            Outcome::Done
        } else {
            Outcome::Failed(Failure::Refused)
        }
    }
}

/// Explorer, as a process of its own started from the Windows folder, selects `path`; this process never reads it
/// (SAFE-304). `path` is one quoted argument: it holds no quote and does not end in `\`, so no text in it can end
/// the argument or add another, and `/select` only ever selects, never opens (SAFE-302).
#[cfg(not(feature = "desktop-tests"))]
pub(crate) fn select_in_explorer(path: &Path) -> Outcome {
    use std::os::windows::process::CommandExt;
    use windows::Win32::UI::Shell::FOLDERID_Windows;

    let text = path.to_string_lossy();
    if text.contains('"') || text.ends_with('\\') {
        return Outcome::Failed(Failure::Missing);
    }
    let Some(windows) = known_folder(&FOLDERID_Windows) else { return Outcome::Failed(Failure::Refused) };
    let started = std::process::Command::new(Path::new(&windows).join("explorer.exe")).raw_arg(format!("/select,\"{text}\"")).spawn();
    match started {
        Ok(_) => Outcome::Done,
        Err(_) => Outcome::Failed(Failure::Refused),
    }
}
