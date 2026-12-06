//! The paste after a take (plan 1.6, design.md section 7): the focus goes back to the original window, then one
//! paste chord, whatever modifiers the user still holds (REQ-280, REQ-282 to REQ-284).
//!
//! [`strokes`] is the pure part: given the modifier keys physically down, the key events to inject. [`deliver`]
//! waits for the origin to be in front, reads the keys and injects them; it sends nothing to any other window.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
    VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, IsWindow, IsWindowVisible};

/// How long the origin may take to come to the front after the window hid (plan 1.6).
pub const FOREGROUND_WAIT: Duration = Duration::from_millis(500);

/// The neutral key: a virtual-key code Windows leaves unassigned, injected before an Alt or Win key-up so the
/// release opens no menu bar and no Start menu (pinned by S5).
pub const NEUTRAL: u16 = 0xE8;

pub const LSHIFT: u16 = 0xA0;
pub const RSHIFT: u16 = 0xA1;
pub const LCONTROL: u16 = 0xA2;
pub const RCONTROL: u16 = 0xA3;
pub const LALT: u16 = 0xA4;
pub const RALT: u16 = 0xA5;
pub const LWIN: u16 = 0x5B;
pub const RWIN: u16 = 0x5C;
const CONTROL: u16 = 0x11;
const V: u16 = 0x56;

/// The modifier keys whose physical state is read, each side on its own.
pub const MODIFIERS: [u16; 8] = [LSHIFT, RSHIFT, LCONTROL, RCONTROL, LALT, RALT, LWIN, RWIN];

/// One injected key event, by virtual-key code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stroke {
    Down(u16),
    Up(u16),
}

/// What became of the paste.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivered {
    /// The origin was in front and got the key events; whether it accepted the paste is not known (REQ-283).
    Sent,
    /// No origin, or it did not come to the front in time: nothing was sent (REQ-282).
    NoOrigin,
    /// The origin was in front but the system took only some of the key events, or none (input blocked,
    /// REQ-283): the keys it left down were released, and the paste is not tried again.
    NotInserted,
}

/// The key events for `held`, the modifiers physically down when the origin is in front. A paste releases every
/// held modifier but Ctrl, then sends one Ctrl+V, pressing Ctrl only when it is not down already. A copy-only
/// take sends no paste. Either way an Alt or Win that is down is first given the neutral key, so its release
/// (injected here, or the user's own later) triggers nothing in the origin (REQ-284).
pub fn strokes(held: &[u16], paste: bool) -> Vec<Stroke> {
    let down = |keys: &[u16]| held.iter().any(|k| keys.contains(k));
    let mut out = Vec::new();
    if down(&[LALT, RALT, LWIN, RWIN]) {
        out.extend([Stroke::Down(NEUTRAL), Stroke::Up(NEUTRAL)]);
    }
    if !paste {
        return out;
    }
    out.extend(held.iter().filter(|k| ![LCONTROL, RCONTROL].contains(k)).map(|k| Stroke::Up(*k)));
    let ctrl = down(&[LCONTROL, RCONTROL]);
    if !ctrl {
        out.push(Stroke::Down(CONTROL));
    }
    out.extend([Stroke::Down(V), Stroke::Up(V)]);
    if !ctrl {
        out.push(Stroke::Up(CONTROL));
    }
    out
}

/// After a take that wrote: waits up to [`FOREGROUND_WAIT`] for `origin` to be the foreground window, then
/// injects [`strokes`]. `origin` is a window handle; `None` when there is none (REQ-287).
pub fn deliver(origin: Option<isize>, paste: bool) -> Delivered {
    let Some(origin) = origin.map(|h| HWND(h as *mut _)) else { return Delivered::NoOrigin };
    let start = Instant::now();
    // SAFETY: plain queries on a window handle that may be stale; each tolerates one.
    let in_front = loop {
        unsafe {
            if !IsWindow(Some(origin)).as_bool() || !IsWindowVisible(origin).as_bool() {
                break false;
            }
            if GetForegroundWindow() == origin {
                break true;
            }
        }
        if start.elapsed() >= FOREGROUND_WAIT {
            break false;
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    if !in_front {
        return Delivered::NoOrigin;
    }
    let held: Vec<u16> = MODIFIERS.iter().copied().filter(|k| key_down(*k)).collect();
    let all = strokes(&held, paste);
    // The trace (off but in a diagnosing test build): the foreground thread's state right before the keys, the
    // keys' send, and the state right after.
    let before = crate::diag::on().then(crate::diag::foreground_state);
    let sent_at = crate::diag::now();
    let inserted = send(&all);
    crate::diag::line(|| {
        format!(
            "diag: paste keys {all:?} to {:#x}, {inserted} of {} inserted, sent from {sent_at:.6} to {:.6}, {:.1} ms after the wait began; before: {}; after: {}",
            origin.0 as usize,
            all.len(),
            crate::diag::now(),
            start.elapsed().as_secs_f64() * 1000.0,
            before.unwrap_or_default(),
            crate::diag::foreground_state()
        )
    });
    if inserted < all.len() {
        send(&left_down(&all, inserted));
        return Delivered::NotInserted;
    }
    Delivered::Sent
}

/// The key-ups for the keys the first `inserted` of `strokes` pressed and did not release, so that a paste the
/// system cut short leaves no key down.
pub fn left_down(strokes: &[Stroke], inserted: usize) -> Vec<Stroke> {
    let done = &strokes[..inserted.min(strokes.len())];
    let mut down: Vec<u16> = Vec::new();
    for s in done {
        match *s {
            Stroke::Down(k) => down.push(k),
            Stroke::Up(k) => down.retain(|d| *d != k),
        }
    }
    down.into_iter().rev().map(Stroke::Up).collect()
}

fn key_down(vk: u16) -> bool {
    // SAFETY: plain query of the physical key state.
    (unsafe { GetAsyncKeyState(i32::from(vk)) } as u16 & 0x8000) != 0
}

/// Injects the events and returns how many the system took.
fn send(strokes: &[Stroke]) -> usize {
    if strokes.is_empty() {
        return 0;
    }
    let inputs: Vec<INPUT> = strokes
        .iter()
        .map(|s| {
            let (vk, up) = match *s {
                Stroke::Down(k) => (k, false),
                Stroke::Up(k) => (k, true),
            };
            let mut flags = KEYBD_EVENT_FLAGS(0);
            if up {
                flags |= KEYEVENTF_KEYUP;
            }
            if [RCONTROL, RALT, LWIN, RWIN].contains(&vk) {
                flags |= KEYEVENTF_EXTENDEDKEY;
            }
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
            }
        })
        .collect();
    // SAFETY: the inputs are fully initialised keyboard events; the size is that of one INPUT.
    unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) as usize }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Stroke::{Down, Up};

    #[test]
    fn a_paste_cut_short_releases_what_it_pressed() {
        let all = strokes(&[], true);
        assert_eq!(left_down(&all, 0), vec![]);
        assert_eq!(left_down(&all, 1), vec![Up(CONTROL)]);
        assert_eq!(left_down(&all, 2), vec![Up(V), Up(CONTROL)]);
        assert_eq!(left_down(&all, 3), vec![Up(CONTROL)]);
        assert_eq!(left_down(&all, all.len()), vec![]);
        // A held Alt: the neutral key went down and up; the Alt released by the paste is the user's own.
        let all = strokes(&[LALT], true);
        assert_eq!(left_down(&all, 1), vec![Up(NEUTRAL)]);
        assert_eq!(left_down(&all, 3), vec![]);
    }

    #[test]
    fn a_paste_with_nothing_held_is_one_ctrl_v() {
        assert_eq!(strokes(&[], true), vec![Down(CONTROL), Down(V), Up(V), Up(CONTROL)]);
    }

    #[test]
    fn a_held_ctrl_is_used_and_left_down() {
        assert_eq!(strokes(&[RCONTROL], true), vec![Down(V), Up(V)]);
    }

    #[test]
    fn the_summon_chords_alt_and_shift_are_released_after_the_neutral_key() {
        assert_eq!(
            strokes(&[LSHIFT, LALT], true),
            vec![Down(NEUTRAL), Up(NEUTRAL), Up(LSHIFT), Up(LALT), Down(CONTROL), Down(V), Up(V), Up(CONTROL)]
        );
    }

    #[test]
    fn a_held_win_gets_the_neutral_key_before_its_release() {
        let s = strokes(&[LWIN, LCONTROL], true);
        assert_eq!(s, vec![Down(NEUTRAL), Up(NEUTRAL), Up(LWIN), Down(V), Up(V)]);
    }

    #[test]
    fn a_shift_alone_is_released_without_the_neutral_key() {
        assert_eq!(strokes(&[RSHIFT], true), vec![Up(RSHIFT), Down(CONTROL), Down(V), Up(V), Up(CONTROL)]);
    }

    #[test]
    fn copy_only_sends_no_paste_and_only_the_neutral_key_for_alt_or_win() {
        assert_eq!(strokes(&[], false), vec![]);
        assert_eq!(strokes(&[LSHIFT], false), vec![]);
        assert_eq!(strokes(&[LCONTROL], false), vec![]);
        assert_eq!(strokes(&[RALT, LSHIFT], false), vec![Down(NEUTRAL), Up(NEUTRAL)]);
        assert_eq!(strokes(&[RWIN], false), vec![Down(NEUTRAL), Up(NEUTRAL)]);
    }

    #[test]
    fn no_origin_sends_nothing() {
        assert_eq!(deliver(None, true), Delivered::NoOrigin);
    }
}
