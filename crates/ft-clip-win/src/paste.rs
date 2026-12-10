//! The paste after a take (plan 1.6, design.md section 7): the focus goes back to the original window, then one
//! paste chord, whatever modifiers the user still holds (REQ-280, REQ-282 to REQ-284).
//!
//! [`strokes`] and [`decide`] are the pure parts: given the modifier keys physically down, the key events to
//! inject; given what the wait sees, whether the keys go now. [`deliver`] waits for the origin to be in front,
//! then for the paste's moment, reads the keys and injects them; it sends nothing to any other window.
//!
//! The paste's moment (decided by the owner on 2026-12-07): programs that read each clipboard change, such as
//! the system shell, open the clipboard right after a take's write, and a paste that reaches the origin while
//! one of them holds it is lost, since the origin's own open fails. So the keys go no earlier than
//! [`PASTE_FLOOR`] after the write completed, and then only when the origin is in front with the keyboard focus
//! and nothing holds the clipboard at that moment, all read-only, never by opening the clipboard; after
//! [`PASTE_CAP`] of that wait they go anyway. The race cannot be closed: a holder may open just after the check.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::System::DataExchange::GetOpenClipboardWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
    VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, IsChild, IsWindow, IsWindowVisible, GUITHREADINFO,
};

/// How long the origin may take to come to the front after the window hid (plan 1.6).
pub const FOREGROUND_WAIT: Duration = Duration::from_millis(500);

/// The earliest the paste keys go after the take's write to the clipboard completed.
///
/// Set by measurement on the development machine (2026-12-07; two PERF-204 loops of 400 takes with a watcher of
/// every clipboard holder, design.md section 7): after each write, explorer.exe opened the clipboard in a burst
/// of about 4 to 6 short holds, beginning 13 to 45 ms after the write and ending by about 60 ms (p90), the latest
/// about 85 ms; in the loop that saw every hold, each of its 7 lost pastes reached the editor during one of them.
/// 80 ms clears the burst's p90 end by 20 ms and the latest seen. It is tuned to that machine's explorer: other
/// programs that read the clipboard may hold it later.
pub const PASTE_FLOOR: Duration = Duration::from_millis(80);

/// The longest the paste waits, counted from [`PASTE_FLOOR`], for the origin's keyboard focus and for no
/// holder of the clipboard; then the keys go anyway (to the origin only while it is in front).
pub const PASTE_CAP: Duration = Duration::from_millis(200);

/// The pause between the wait's looks. This system gives no shorter sleep than about 0.5 ms (measured: asked 50
/// to 250 µs, slept 0.513 ms at the median), so this asks for 250 µs and gets about 0.5 ms; each look is three
/// read-only queries.
pub const PASTE_POLL: Duration = Duration::from_micros(250);

/// What the paste's wait does after one look.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moment {
    /// Not yet: before the floor, or the origin is not ready, or something holds the clipboard.
    Wait,
    /// The origin is in front with the keyboard focus and nothing holds the clipboard.
    Send,
    /// The cap is reached with the origin in front: the keys go anyway.
    SendAtCap,
}

/// The paste's moment, from one look: `since_write` since the take's write completed, whether the origin is in
/// front, whether the keyboard focus is in it, whether a program holds the clipboard open. The cap counts from
/// the floor. Keys never go to a window that is not the origin in front: that wait is [`FOREGROUND_WAIT`]'s.
pub fn decide(since_write: Duration, front: bool, focused: bool, held: bool) -> Moment {
    if since_write < PASTE_FLOOR {
        return Moment::Wait;
    }
    if front && focused && !held {
        return Moment::Send;
    }
    if front && since_write - PASTE_FLOOR >= PASTE_CAP {
        return Moment::SendAtCap;
    }
    Moment::Wait
}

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

/// After a take that wrote: waits up to [`FOREGROUND_WAIT`] for `origin` to be the foreground window; for a
/// paste, also for the paste's moment ([`decide`], counted from `written`, when the take's write completed, or
/// from now when not known); then injects [`strokes`]. `origin` is a window handle; `None` when there is none
/// (REQ-287). A copy-only take's keys (the neutral key, REQ-284) go as soon as the origin is in front.
pub fn deliver(origin: Option<isize>, paste: bool, written: Option<Instant>) -> Delivered {
    let Some(origin) = origin.map(|h| HWND(h as *mut _)) else { return Delivered::NoOrigin };
    let start = Instant::now();
    let written = written.unwrap_or(start);
    let (mut looks, mut held_looks) = (0u32, 0u32);
    let moment = loop {
        // SAFETY: plain queries on a window handle that may be stale; each tolerates one.
        let (alive, front) = unsafe { (IsWindow(Some(origin)).as_bool() && IsWindowVisible(origin).as_bool(), GetForegroundWindow() == origin) };
        if !alive || (!front && start.elapsed() >= FOREGROUND_WAIT) {
            return Delivered::NoOrigin;
        }
        let moment = if !paste {
            if front { Moment::Send } else { Moment::Wait }
        } else {
            let since = written.elapsed();
            if since < PASTE_FLOOR {
                Moment::Wait
            } else {
                looks += 1;
                let held = clipboard_held();
                held_looks += u32::from(held);
                decide(since, front, front && focus_in(origin), held)
            }
        };
        if moment != Moment::Wait {
            break moment;
        }
        std::thread::sleep(PASTE_POLL);
    };
    crate::diag::line(|| {
        // The decision on the trace's monotonic clock, read right before the moment below.
        let decided = crate::diag::mono();
        let at = written.elapsed().as_secs_f64() * 1000.0;
        format!(
            "diag: paste moment {moment:?} at +{at:.1} ms after the write, {looks} looks from the floor, {held_looks} saw a holder (mono {decided:.6})"
        )
    });
    let held: Vec<u16> = MODIFIERS.iter().copied().filter(|k| key_down(*k)).collect();
    let all = strokes(&held, paste);
    // The trace (off but in a diagnosing test build): the foreground thread's state right before the keys, the
    // keys' send, and the state right after.
    let before = crate::diag::on().then(crate::diag::foreground_state);
    let sent_at = crate::diag::now();
    let sent_mono = crate::diag::mono();
    let inserted = send(&all);
    crate::diag::line(|| {
        format!(
            "diag: paste keys {all:?} to {:#x}, {inserted} of {} inserted, sent from {sent_at:.6} (mono {sent_mono:.6}) to {:.6}, {:.1} ms after the wait began; before: {}; after: {}",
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

/// Whether a program holds the clipboard open now: a read-only query, never an open (a window-less holder is not
/// seen).
fn clipboard_held() -> bool {
    // SAFETY: a plain query.
    unsafe { GetOpenClipboardWindow() }.is_ok_and(|h| !h.is_invalid())
}

/// Whether the keyboard focus of the origin's thread is the origin or one of its children.
fn focus_in(origin: HWND) -> bool {
    // SAFETY: plain queries on a handle that may be stale; the structure is sized before the call.
    unsafe {
        let thread = GetWindowThreadProcessId(origin, None);
        let mut gui = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        if thread == 0 || GetGUIThreadInfo(thread, &mut gui).is_err() || gui.hwndFocus.is_invalid() {
            return false;
        }
        gui.hwndFocus == origin || IsChild(origin, gui.hwndFocus).as_bool()
    }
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
    fn the_paste_waits_for_the_floor_then_for_the_origin_and_a_free_clipboard() {
        let ms = Duration::from_millis;
        let floor = PASTE_FLOOR;
        // Before the floor, nothing goes, however ready the origin is.
        assert_eq!(decide(ms(0), true, true, false), Moment::Wait);
        assert_eq!(decide(floor - ms(1), true, true, false), Moment::Wait);
        // At the floor: in front, focused and nothing holding the clipboard -> at once, no quiet time.
        assert_eq!(decide(floor, true, true, false), Moment::Send);
        // A holder, a missing focus or the origin not in front: wait, within the cap counted from the floor.
        assert_eq!(decide(floor, true, true, true), Moment::Wait);
        assert_eq!(decide(floor + ms(50), true, false, false), Moment::Wait);
        assert_eq!(decide(floor + PASTE_CAP - ms(1), true, true, true), Moment::Wait);
        // The holder lets go: the next look sends, however briefly the clipboard has been free.
        assert_eq!(decide(floor + ms(37), true, true, false), Moment::Send);
        // The cap: the keys go anyway, to the origin in front, held clipboard or not, focus or not.
        assert_eq!(decide(floor + PASTE_CAP, true, true, true), Moment::SendAtCap);
        assert_eq!(decide(floor + PASTE_CAP, true, false, false), Moment::SendAtCap);
        assert_eq!(decide(floor + PASTE_CAP + ms(500), true, false, true), Moment::SendAtCap);
        // Never to a window that is not the origin in front, cap or not (REQ-282 is the foreground wait's).
        assert_eq!(decide(floor + PASTE_CAP, false, false, false), Moment::Wait);
        assert_eq!(decide(floor + ms(10), false, true, false), Moment::Wait);
    }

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
        assert_eq!(deliver(None, true, None), Delivered::NoOrigin);
    }
}
