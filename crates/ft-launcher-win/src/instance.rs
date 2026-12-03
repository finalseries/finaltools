//! One running launcher per data folder (REQ-07). A second start hands over to the first and exits.

use std::path::Path;

use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, LPARAM, WPARAM};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, PostMessageW,
};

/// The window class of the launcher window.
pub const CLASS: &str = "FinalTools.Launcher";

/// Asks the running launcher to come to the front.
pub const WM_SECOND_INSTANCE: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 1;

/// FNV-1a over the lower-cased data folder: the same folder gives the same name in every process.
fn tag(data_dir: &Path) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in data_dir.to_string_lossy().to_lowercase().bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// The title of the launcher window for this data folder; the second instance finds the first by it.
pub fn window_title(data_dir: &Path) -> String {
    format!("FinalTools launcher {}", tag(data_dir))
}

pub struct Instance(HANDLE);

impl Drop for Instance {
    fn drop(&mut self) {
        // SAFETY: the mutex handle is ours and closed once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// `Some` for the first instance on this data folder; `None` after handing over to the running one.
pub fn acquire(data_dir: &Path) -> Option<Instance> {
    let name = HSTRING::from(format!("Local\\FinalTools.launcher.{}", tag(data_dir)));
    // SAFETY: creating or opening a named mutex; the handle is closed by `Instance` or right here.
    unsafe {
        let handle = CreateMutexW(None, false, &name).ok()?;
        if GetLastError() != ERROR_ALREADY_EXISTS {
            return Some(Instance(handle));
        }
        let _ = CloseHandle(handle);
        let title = HSTRING::from(window_title(data_dir));
        let class = HSTRING::from(CLASS);
        // The first instance may still be creating its window.
        for _ in 0..50 {
            if let Ok(hwnd) = FindWindowW(PCWSTR(class.as_ptr()), PCWSTR(title.as_ptr())) {
                let mut pid = 0u32;
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                let _ = AllowSetForegroundWindow(pid);
                let _ = PostMessageW(Some(hwnd), WM_SECOND_INSTANCE, WPARAM(0), LPARAM(0));
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        None
    }
}
