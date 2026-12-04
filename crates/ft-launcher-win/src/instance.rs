//! One running launcher per data folder (REQ-07). A second start hands over to the first and exits.

use std::path::{Path, PathBuf};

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

/// The data folder as the file system names it: links, `.` and `..` resolved and the spelling of each part
/// as stored, so every spelling of one folder gives one name. Falls back to the path as given when the folder
/// cannot be resolved.
pub fn canonical(data_dir: &Path) -> PathBuf {
    let c = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    let s = c.to_string_lossy().to_string();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with(r"UNC\") => PathBuf::from(rest),
        _ => c,
    }
}

/// FNV-1a over the lower-cased canonical data folder: the same folder gives the same name in every process.
fn tag(data_dir: &Path) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in canonical(data_dir).to_string_lossy().to_lowercase().bytes() {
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

/// How long a second start waits for the first one's window.
const HANDOVER_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

pub enum Acquired {
    /// The first launcher on this data folder.
    First(Instance),
    /// Another launcher runs on this data folder and was asked to come to the front.
    HandedOver,
    /// Neither: the reason, for the user.
    Failed(String),
}

/// The name of the single-instance mutex for a data folder.
pub fn mutex_name(data_dir: &Path) -> String {
    format!(r"Local\FinalTools.launcher.{}", tag(data_dir))
}

pub fn acquire(data_dir: &Path) -> Acquired {
    let name = HSTRING::from(mutex_name(data_dir));
    // SAFETY: creating or opening a named mutex; the handle is closed by `Instance` or right here.
    unsafe {
        let handle = match CreateMutexW(None, false, &name) {
            Ok(h) => h,
            Err(e) => return Acquired::Failed(format!("无法确认是否已有 FinalTools 在运行（{e}）。")),
        };
        if GetLastError() != ERROR_ALREADY_EXISTS {
            return Acquired::First(Instance(handle));
        }
        let _ = CloseHandle(handle);
        let title = HSTRING::from(window_title(data_dir));
        let class = HSTRING::from(CLASS);
        // The first instance may still be creating its window.
        let end = std::time::Instant::now() + HANDOVER_WAIT;
        while std::time::Instant::now() < end {
            if let Ok(hwnd) = FindWindowW(PCWSTR(class.as_ptr()), PCWSTR(title.as_ptr())) {
                let mut pid = 0u32;
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                let _ = AllowSetForegroundWindow(pid);
                return match PostMessageW(Some(hwnd), WM_SECOND_INSTANCE, WPARAM(0), LPARAM(0)) {
                    Ok(()) => Acquired::HandedOver,
                    Err(e) => Acquired::Failed(format!("FinalTools 已在运行，但无法把输入窗叫到前台（{e}）。")),
                };
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        Acquired::Failed("FinalTools 已在运行，但它的窗口没有响应，无法把输入窗叫到前台。".into())
    }
}
