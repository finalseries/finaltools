//! Opening entries (REQ-72 to REQ-77). Runs on a short-lived thread with a COM apartment; the window has
//! already hidden and allowed any process to take the foreground.

use std::path::Path;

use ft_launcher_core::catalog::LaunchTarget;
use ft_launcher_core::session::{LaunchOutcome, LaunchRequest};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::ERROR_CANCELLED;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_LOCAL_SERVER};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    ApplicationActivationManager, IApplicationActivationManager, SHOpenFolderAndSelectItems, SHParseDisplayName,
    ShellExecuteExW, AO_NONE, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::sources::read_link;

pub fn launch(request: &LaunchRequest) -> LaunchOutcome {
    match request {
        LaunchRequest::Open(target) => open(target, false),
        LaunchRequest::RunAsAdmin(target) => open(target, true),
        LaunchRequest::OpenLocation { path } => open_location(path),
    }
}

/// A file target that is gone, or a shortcut whose target file is gone, fails before the shell is asked, so
/// the shell neither searches for a replacement nor shows a dialog of its own (REQ-74).
fn target_missing(file: &str) -> bool {
    if !Path::new(file).exists() {
        return true;
    }
    if Path::new(file).extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")) {
        if let Some(link) = read_link(file) {
            return !link.target.is_empty() && !Path::new(&link.target).exists();
        }
    }
    false
}

fn open(target: &LaunchTarget, elevated: bool) -> LaunchOutcome {
    match target {
        LaunchTarget::Packaged { app_id } => {
            // SAFETY: COM activation on an object created here.
            let ok = unsafe {
                CoCreateInstance::<_, IApplicationActivationManager>(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER)
                    .and_then(|m| m.ActivateApplication(&HSTRING::from(app_id.as_str()), PCWSTR::null(), AO_NONE))
                    .is_ok()
            };
            if ok {
                LaunchOutcome::Started
            } else {
                LaunchOutcome::Failed
            }
        }
        LaunchTarget::ShellFile { file, working_dir } => {
            let is_address = !Path::new(file).is_absolute() && file.contains(':');
            if !is_address && target_missing(file) {
                return LaunchOutcome::Failed;
            }
            shell_execute(file, working_dir.as_deref(), elevated)
        }
    }
}

fn shell_execute(file: &str, dir: Option<&str>, elevated: bool) -> LaunchOutcome {
    let file_w = HSTRING::from(file);
    let dir_w = dir.map(HSTRING::from);
    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: if elevated { w!("runas") } else { PCWSTR::null() },
        lpFile: PCWSTR(file_w.as_ptr()),
        lpDirectory: dir_w.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: every string the structure points at outlives the call.
    match unsafe { ShellExecuteExW(&mut sei) } {
        Ok(()) => LaunchOutcome::Started,
        Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => LaunchOutcome::Cancelled,
        Err(_) => LaunchOutcome::Failed,
    }
}

/// The folder that holds `path`, opened with `path` selected (REQ-76).
fn open_location(path: &str) -> LaunchOutcome {
    if !Path::new(path).exists() {
        return LaunchOutcome::Failed;
    }
    let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
    // SAFETY: the item list comes from the shell and is freed once with the COM allocator.
    unsafe {
        if SHParseDisplayName(&HSTRING::from(path), None, &mut pidl, 0, None).is_err() || pidl.is_null() {
            return LaunchOutcome::Failed;
        }
        let r = SHOpenFolderAndSelectItems(pidl, None, 0);
        CoTaskMemFree(Some(pidl as *const _));
        if r.is_ok() {
            LaunchOutcome::Started
        } else {
            LaunchOutcome::Failed
        }
    }
}
