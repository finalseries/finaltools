//! A diagnostic trace of what surrounds a paste, for finding why a paste can go missing (PERF-204's runs): every
//! hold of the clipboard by this program's clipboard thread, with its open and close times, and the state of the
//! foreground window's thread around the paste keys. Off unless a test build of the launcher switches it on;
//! when off it costs one atomic load at each place it could write.
//!
//! The lines carry times, window handles, thread and process ids, class names and sequence numbers, never
//! content (REQ-299). Times are seconds since 1970 with microseconds, so they line up with other processes'.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use ft_win_common::util::log;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::DataExchange::{GetClipboardSequenceNumber, GetOpenClipboardWindow};
use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, GUITHREADINFO};

static ON: AtomicBool = AtomicBool::new(false);

/// Switches the trace on for the rest of the process.
pub fn switch_on() {
    ON.store(true, Ordering::SeqCst);
}

pub(crate) fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Seconds since 1970, with microseconds.
pub(crate) fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// Writes a trace line when the trace is on.
pub(crate) fn line(text: impl FnOnce() -> String) {
    if on() {
        log(&text());
    }
}

/// A hold of the clipboard by the clipboard thread, from its open to its close.
pub(crate) fn held(why: &str, from: f64) {
    line(|| format!("diag: thread clip-io held the clipboard for {why} from {from:.6} to {:.6}", now()));
}

/// An open of the clipboard by the clipboard thread that the system refused (another program held it).
pub(crate) fn refused(why: &str) {
    line(|| format!("diag: thread clip-io was refused the clipboard for {why} at {:.6}; open by {}", now(), open_by()));
}

/// The foreground window, its thread's active, focus and capture windows and flags, the clipboard's sequence
/// number and the window holding it open, if any.
pub(crate) fn foreground_state() -> String {
    // SAFETY: plain queries; the structure is sized before the call and outlives it.
    unsafe {
        let fg = GetForegroundWindow();
        let mut pid = 0u32;
        let tid = GetWindowThreadProcessId(fg, Some(&mut pid));
        let mut gui = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        let info = if tid != 0 && GetGUIThreadInfo(tid, &mut gui).is_ok() {
            format!(
                "active {} focus {} capture {} flags {:#x}",
                window(gui.hwndActive),
                window(gui.hwndFocus),
                window(gui.hwndCapture),
                gui.flags.0
            )
        } else {
            "thread info not available".into()
        };
        format!(
            "foreground {} thread {tid} pid {pid}; {info}; clipboard number {}, open by {}",
            window(fg),
            GetClipboardSequenceNumber(),
            open_by()
        )
    }
}

/// The window holding the clipboard open: none, or its handle, process id and class.
fn open_by() -> String {
    // SAFETY: a plain query.
    match unsafe { GetOpenClipboardWindow() } {
        Ok(h) if !h.is_invalid() => {
            let mut pid = 0u32;
            // SAFETY: a plain query on a handle that may be stale.
            unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
            format!("{} pid {pid}", window(h))
        }
        _ => "none".into(),
    }
}

/// A window by handle and class, or `none`.
fn window(h: HWND) -> String {
    if h.is_invalid() {
        return "none".into();
    }
    let mut buf = [0u16; 64];
    // SAFETY: the buffer outlives the call; a stale handle gives an empty name.
    let n = unsafe { GetClassNameW(h, &mut buf) }.max(0) as usize;
    format!("{:#x} \"{}\"", h.0 as usize, String::from_utf16_lossy(&buf[..n]))
}
