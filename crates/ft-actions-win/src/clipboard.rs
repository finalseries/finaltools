//! Copy path's own clipboard write, used only after the clipboard history's engine is known to have failed to
//! start, so no listener of this program sees it (REQ-331, SAFE-305). Runs on a thread of its own: the clipboard is
//! opened by a message-only window that thread creates, since `SetClipboardData` fails with no owner window.

use windows::core::w;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardOwner, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE};

use crate::{Failure, Outcome};

/// What a direct write saw, for a test build's state; a normal build ignores it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seen {
    /// `OpenClipboard` failed: another program held the clipboard.
    OpenFailed,
    /// Right after the text was set, whether the clipboard's owner was the writer's own window.
    Owner(bool),
}

/// Puts `text` on the clipboard as Unicode text. `go` is asked before each try to open the clipboard (every 10 ms)
/// and before emptying it; once it says no, nothing more is done. Every early exit frees the text block and closes
/// a clipboard it opened, and the window is destroyed on every path.
///
/// `TooLate` when `go` said no before the clipboard was ever refused to it; `ClipboardBusy` when the window, the
/// block, an open or the emptying failed, the clipboard unchanged; `ClipboardEmptied` when setting the text failed
/// after the clipboard was emptied, which leaves it empty (SAFE-305's exception).
pub fn write_text(text: &str, go: &dyn Fn() -> bool, seen: &dyn Fn(Seen)) -> Outcome {
    // SAFETY: a message-only window of a system class, destroyed below on every path.
    let window = unsafe {
        CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), None, WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None)
    };
    let Ok(window) = window else { return Outcome::Failed(Failure::ClipboardBusy) };
    let outcome = match block(text) {
        Some(block) => {
            let outcome = hand_over(window, block, go, seen);
            if outcome != Outcome::Done {
                // SAFETY: the block was not handed to the clipboard, so it is still ours to free, once.
                unsafe {
                    let _ = GlobalFree(Some(block));
                }
            }
            outcome
        }
        None => Outcome::Failed(Failure::ClipboardBusy),
    };
    // SAFETY: our own window, created above on this thread.
    unsafe {
        let _ = DestroyWindow(window);
    }
    outcome
}

/// The text with its terminating NUL in a movable global block, or `None` when it cannot be made.
fn block(text: &str) -> Option<HGLOBAL> {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: the block is locked only while it is filled, with exactly its size, and freed if it cannot be locked.
    unsafe {
        let block = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2).ok()?;
        let at = GlobalLock(block) as *mut u16;
        if at.is_null() {
            let _ = GlobalFree(Some(block));
            return None;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), at, wide.len());
        let _ = GlobalUnlock(block);
        Some(block)
    }
}

/// Opens the clipboard for `window`, empties it and gives it `block`; `Done` once the clipboard owns the block.
fn hand_over(window: HWND, block: HGLOBAL, go: &dyn Fn() -> bool, seen: &dyn Fn(Seen)) -> Outcome {
    let mut refused = false;
    loop {
        if !go() {
            return Outcome::Failed(if refused { Failure::ClipboardBusy } else { Failure::TooLate });
        }
        // SAFETY: plain call with our own window.
        if unsafe { OpenClipboard(Some(window)) }.is_ok() {
            break;
        }
        refused = true;
        seen(Seen::OpenFailed);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let outcome = if !go() {
        Outcome::Failed(Failure::TooLate)
    // SAFETY: the clipboard is open for our window.
    } else if unsafe { EmptyClipboard() }.is_err() {
        Outcome::Failed(Failure::ClipboardBusy)
    // SAFETY: the clipboard is open and empty; on success it owns the block.
    } else if unsafe { SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(block.0))) }.is_ok() {
        // SAFETY: plain query while the clipboard is still open.
        seen(Seen::Owner(unsafe { GetClipboardOwner() }.is_ok_and(|o| o == window)));
        Outcome::Done
    } else {
        Outcome::Failed(Failure::ClipboardEmptied)
    };
    // SAFETY: we opened it above.
    unsafe {
        let _ = CloseClipboard();
    }
    outcome
}
