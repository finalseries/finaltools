//! What window info and the colour picker share (03's REQ-334, REQ-337): how a tool's start ends, the check that its
//! window holds the foreground and the focus, and the hand-back to the window in front at summon.

use std::cell::Cell;

use ft_actions_core::action::Failure;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, IsWindow, SetForegroundWindow};

use crate::dialogs::ours;

/// How a tool's start ended. Only [`Started::Up`] leaves a window open; the start completes nothing itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Started {
    /// The tool's window is up, with the foreground and the focus.
    Up,
    /// It failed; a notice says why.
    Failed(Failure),
    /// The user went to another program's window first, or none is in front: nothing to say.
    WentElsewhere,
}

/// What a tool's window lost while its start ran, recorded by its window procedure before the start is done.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lost {
    #[default]
    Nothing,
    /// It was deactivated.
    Inactive,
    /// It was destroyed.
    Destroyed,
}

impl Lost {
    /// Records `l` in `cell`, a destruction over a deactivation.
    pub fn record(cell: &'static std::thread::LocalKey<Cell<Lost>>, l: Lost) {
        cell.with(|c| {
            if c.get() != Lost::Destroyed {
                c.set(l);
            }
        });
    }
}

/// The postcondition of a tool's start: `window` is the foreground window, `focus` has the keyboard focus, nothing
/// was lost, and `window` exists. Otherwise the failure table of the sketch's §3.2: a destroyed window is a
/// refusal; a remembered deactivation, or another program's window in front, or none, is the user going elsewhere
/// (row 1, whatever is in front now); one of ours in front without the focus where it should be is
/// [`Failure::NoFocus`].
pub fn check(window: HWND, focus: HWND, lost: Lost) -> Result<(), Started> {
    // SAFETY: plain queries.
    let (exists, fg, has_focus) = unsafe { (IsWindow(Some(window)).as_bool(), GetForegroundWindow(), GetFocus()) };
    if lost == Lost::Destroyed || !exists {
        return Err(Started::Failed(Failure::Refused));
    }
    if lost == Lost::Inactive {
        return Err(Started::WentElsewhere);
    }
    if fg == window && has_focus == focus {
        return Ok(());
    }
    if fg.is_invalid() || !ours(fg) {
        Err(Started::WentElsewhere)
    } else {
        Err(Started::Failed(Failure::NoFocus))
    }
}

/// Every return of a start after the launcher hid that is not [`Started::Up`] passes here, so all are classed alike
/// (the sketch's §3.2 table): a destruction of the tool's window is row 4, a refusal, whatever else was found; a
/// deactivation recorded before this return is row 1, the user going elsewhere, silent, whatever else failed;
/// otherwise what was found stands.
pub fn after_hide(found: Started, lost: Lost) -> Started {
    match lost {
        Lost::Destroyed => Started::Failed(Failure::Refused),
        Lost::Inactive => Started::WentElsewhere,
        Lost::Nothing => found,
    }
}

/// After the launcher hid, a start that did not come up gives the foreground back itself (the sketch's §3.2): only
/// for a failure, never when the user went elsewhere, and then by [`give_back`]'s rule.
pub fn give_back_after(failed: Started, window: HWND, origin: Option<HWND>) {
    if matches!(failed, Started::Failed(_)) {
        give_back(window, origin);
    }
}

/// Gives the foreground back to `origin`, only when `window` holds it and `origin` still exists. Returns whether it
/// was given.
pub fn give_back(window: HWND, origin: Option<HWND>) -> bool {
    // SAFETY: plain queries, and handing the foreground to a window that exists.
    unsafe {
        let Some(origin) = origin else { return false };
        GetForegroundWindow() == window && IsWindow(Some(origin)).as_bool() && SetForegroundWindow(origin).as_bool()
    }
}
