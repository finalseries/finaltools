//! Window info (03's REQ-334): the facts of the window in front at summon, read with no message to it, in a small
//! window of read-only boxes whose values can be selected and copied. It opens while the launcher still shows,
//! takes the foreground and the focus, and only then lets the launcher hide (the sketch's §5). Esc closes it and
//! gives the foreground back; a click elsewhere closes it and leaves the foreground where the click put it.
//!
//! One window at a time lives in this thread's slot. Until its start is done, its window procedure paints but acts
//! on no ending: it records a deactivation or a destruction, which the start's checks then class. Its ticket is
//! completed once, by the start's answer; closing it completes nothing. Whatever closes it takes it out of the slot
//! first, so no key acts on it after that.

use std::cell::{Cell, RefCell};

use ft_actions_core::action::Failure;
use ft_actions_core::tools::{Area, WindowFacts};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, FillRect, SelectObject, SetBkColor, SetBkMode,
    SetTextColor, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE,
    DT_VCENTER, HBRUSH, HDC, HFONT, OUT_DEFAULT_PRECIS, PAINTSTRUCT, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::EM_SETSEL;
use windows::Win32::UI::Input::KeyboardAndMouse::{SetFocus, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::render::FONT;
use crate::theme::Palette;
use crate::tool::{after_hide, check, give_back, give_back_after, Lost, Started};
use crate::util::{guarded, log};

/// The window's class; the desktop tests find it by this name in the launcher's process.
pub const CLASS: &str = "FinalTools.WindowInfo";
/// Posted to a window closed when it lost activation: it is destroyed once the activation change is over. Its
/// `wParam` names that closing; any other is ignored.
const WM_INFO_CLOSE: u32 = WM_APP + 17;
/// The longest title shown, in UTF-16 units: 1,048,574. No caption a person reads is this long; a longer one shows
/// the placeholder, never a cut title. The read's largest buffer is two units more, one for the terminator and one
/// that tells a title that fits from a cut one.
pub const TITLE_MAX: usize = (1 << 20) - 2;
const ROWS: usize = 7;

/// Where the window goes and how it looks: the launcher's placement and palette at the run.
#[derive(Clone, Copy)]
pub struct Look {
    pub palette: Palette,
    pub dpi: u32,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    /// The lowest the window may reach: the bottom of the launcher's room on its monitor.
    pub bottom: i32,
}

struct Info {
    hwnd: HWND,
    edits: [HWND; ROWS],
    origin: Option<HWND>,
    lines: [(&'static str, String); ROWS],
    font: HFONT,
    brush: HBRUSH,
    palette: Palette,
    dpi: u32,
    /// The start is done: endings act from here on.
    live: bool,
}

impl Drop for Info {
    fn drop(&mut self) {
        // SAFETY: our own window and GDI objects; the window is gone before its font and brush are deleted.
        unsafe {
            if IsWindow(Some(self.hwnd)).as_bool() {
                let _ = DestroyWindow(self.hwnd);
            }
            if !self.font.is_invalid() {
                let _ = DeleteObject(self.font.into());
            }
            if !self.brush.is_invalid() {
                let _ = DeleteObject(self.brush.into());
            }
        }
    }
}

/// A window taken by a summon: destroyed when dropped, after the launcher or the history took the foreground.
pub struct Ending(#[allow(dead_code)] Info);

thread_local! {
    static SLOT: RefCell<Option<Info>> = const { RefCell::new(None) };
    /// A window closed when it lost activation, waiting for the posted message that names its closing.
    static DYING: RefCell<Option<(usize, Info)>> = const { RefCell::new(None) };
    /// The last name given to such a closing.
    static ENDS: Cell<usize> = const { Cell::new(0) };
    static LOST: Cell<Lost> = const { Cell::new(Lost::Nothing) };
    static REGISTERED: Cell<bool> = const { Cell::new(false) };
}

fn take() -> Option<Info> {
    SLOT.with(|s| s.try_borrow_mut().ok().and_then(|mut s| s.take()))
}

/// The window closed on a deactivation, when it is `hwnd`'s and, with `end`, that posted closing's.
fn take_dying(hwnd: Option<HWND>, end: Option<usize>) -> Option<Info> {
    DYING.with(|d| {
        let mut d = d.try_borrow_mut().ok()?;
        let fits = d.as_ref().is_some_and(|(e, i)| hwnd.is_none_or(|h| h == i.hwnd) && end.is_none_or(|n| n == *e));
        if fits {
            d.take().map(|(_, i)| i)
        } else {
            None
        }
    })
}

/// Runs `f` on the window in the slot when it is `hwnd`'s.
fn with_info<R>(hwnd: HWND, f: impl FnOnce(&mut Info) -> R) -> Option<R> {
    SLOT.with(|s| s.try_borrow_mut().ok().and_then(|mut s| s.as_mut().filter(|i| i.hwnd == hwnd).map(f)))
}

/// What the window in front at summon is, read with no message to it (spec 4, REQ-334). `Failure::NoWindow` when
/// there was none, or it has closed since.
pub fn read(origin: Option<HWND>) -> Result<WindowFacts, Failure> {
    // SAFETY: plain queries on a window handle; every buffer outlives its call.
    unsafe {
        let Some(w) = origin.filter(|w| IsWindow(Some(*w)).as_bool()) else { return Err(Failure::NoWindow) };
        let title = title_of(w);
        let frame = if IsIconic(w).as_bool() {
            None
        } else {
            let mut r = RECT::default();
            DwmGetWindowAttribute(w, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as *mut _, std::mem::size_of::<RECT>() as u32)
                .ok()
                .map(|_| Area { left: r.left, top: r.top, right: r.right, bottom: r.bottom })
        };
        let mut pid = 0u32;
        GetWindowThreadProcessId(w, Some(&mut pid));
        let pid = (pid != 0).then_some(pid);
        let program = pid.and_then(crate::front::program_of);
        Ok(WindowFacts { title, frame, pid, program })
    }
}

/// The whole title of another process's window, read without a message to it: the buffer grows until the title fits
/// with room to spare. `None` (the placeholder) for a title longer than [`TITLE_MAX`].
fn title_of(w: HWND) -> Option<String> {
    const LARGEST: usize = TITLE_MAX + 2;
    let mut size = 1024usize;
    loop {
        let mut buf = vec![0u16; size];
        // SAFETY: a plain query into a buffer that outlives the call.
        let n = unsafe { GetWindowTextW(w, &mut buf) }.max(0) as usize;
        if n + 1 < size {
            return Some(String::from_utf16_lossy(&buf[..n]));
        }
        if size >= LARGEST {
            return None;
        }
        size = (size * 2).min(LARGEST);
    }
}

fn px(dpi: u32, dip: u32) -> i32 {
    ft_launcher_core::placement::Dpi(dpi).px(dip)
}

/// The layout at `dpi`: outer padding, row height, label column width, box height.
fn metrics(dpi: u32) -> (i32, i32, i32, i32) {
    (px(dpi, 12), px(dpi, 30), px(dpi, 190), px(dpi, 24))
}

fn register() -> bool {
    if REGISTERED.with(|r| r.get()) {
        return true;
    }
    // SAFETY: registering a class of this module for this thread; the strings outlive the call.
    let ok = unsafe {
        let Ok(module) = GetModuleHandleW(None) else { return false };
        let class = HSTRING::from(CLASS);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(info_proc),
            hInstance: module.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        RegisterClassExW(&wc) != 0
    };
    REGISTERED.with(|r| r.set(ok));
    ok
}

/// Opens the window for `facts` while the launcher (`launcher`) is shown and active, in the sketch's order: the
/// launcher checked in front; the window created, shown, activated and the focus given to its first box;
/// postcondition A; `opened` (the launcher hides); postcondition B. Any failure destroys the window; one after the
/// hide gives the foreground back first, when the window holds it.
pub fn start(facts: &WindowFacts, origin: Option<HWND>, launcher: HWND, look: Look, opened: impl FnOnce()) -> Started {
    // Its ticket was completed when it opened: a window still here goes, completing nothing.
    drop(take());
    drop(take_dying(None, None));
    // SAFETY: a plain query.
    if unsafe { GetForegroundWindow() } != launcher {
        return Started::WentElsewhere;
    }
    if !register() {
        return Started::Failed(Failure::Refused);
    }
    LOST.with(|l| l.set(Lost::Nothing));
    let Some((hwnd, edits)) = create(facts, origin, look) else { return Started::Failed(Failure::Refused) };
    // SAFETY: showing, activating and focusing our own window.
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(edits[0]));
        SendMessageW(edits[0], EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
    }
    if let Err(s) = check(hwnd, edits[0], LOST.with(|l| l.get())) {
        drop(take());
        return s;
    }
    opened();
    // After the hide, every return but `Up` is classed against what was lost before it: a failure gives back here; a
    // user who went elsewhere keeps the foreground.
    let fail = |found: Started| {
        let s = after_hide(found, LOST.with(|l| l.get()));
        if let Some(i) = take() {
            give_back_after(s, i.hwnd, i.origin);
        }
        s
    };
    if let Err(s) = check(hwnd, edits[0], LOST.with(|l| l.get())) {
        return fail(s);
    }
    // Live right after B. The slot still holds it: only a new start could replace it, and none runs inside `opened`.
    if with_info(hwnd, |i| i.live = true).is_none() {
        return fail(Started::Failed(Failure::Refused));
    }
    Started::Up
}

/// Creates the hidden window and its boxes, and puts it in the slot (not live), with the window to give back to.
fn create(facts: &WindowFacts, origin: Option<HWND>, look: Look) -> Option<(HWND, [HWND; ROWS])> {
    let (pad, row, _, _) = metrics(look.dpi);
    let height = 2 * pad + ROWS as i32 * row + 2;
    let y = look.y.min(look.bottom - height);
    let lines = facts.lines();
    // SAFETY: creating our own windows; a partial creation is undone by dropping the `Info` that holds them.
    unsafe {
        let module = GetModuleHandleW(None).ok()?;
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_CONTROLPARENT,
            &HSTRING::from(CLASS),
            w!("窗口信息"),
            WS_POPUP | WS_BORDER | WS_CLIPCHILDREN,
            look.x,
            y,
            look.width,
            height,
            None,
            None,
            Some(module.into()),
            None,
        )
        .ok()?;
        let font = CreateFontW(
            -px(look.dpi, 15),
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            FONT,
        );
        let brush = CreateSolidBrush(look.palette.background.colorref());
        let mut info = Info { hwnd, edits: [HWND::default(); ROWS], origin, lines, font, brush, palette: look.palette, dpi: look.dpi, live: false };
        for (i, (_, value)) in info.lines.iter().enumerate() {
            let (x, y, w, h) = box_rect(look.dpi, look.width, i);
            let edit = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                &HSTRING::from(value.as_str()),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE((ES_READONLY | ES_AUTOHSCROLL) as u32),
                x,
                y,
                w,
                h,
                Some(hwnd),
                None,
                Some(module.into()),
                None,
            )
            .ok();
            let Some(edit) = edit else {
                drop(info);
                return None;
            };
            SendMessageW(edit, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(0)));
            info.edits[i] = edit;
        }
        let edits = info.edits;
        SLOT.with(|s| *s.borrow_mut() = Some(info));
        Some((hwnd, edits))
    }
}

/// Where box `i` goes in a window `width` wide.
fn box_rect(dpi: u32, width: i32, i: usize) -> (i32, i32, i32, i32) {
    let (pad, row, label, h) = metrics(dpi);
    (pad + label, pad + i as i32 * row + (row - h) / 2, (width - 2 * pad - label - 2).max(1), h)
}

/// Closes the window, giving the foreground back when asked and the window holds it.
fn close(hwnd: HWND, back: bool) {
    let live = with_info(hwnd, |i| i.live).unwrap_or(false);
    if !live {
        return;
    }
    if let Some(i) = take() {
        if back {
            give_back(i.hwnd, i.origin);
        }
        drop(i);
    }
}

/// An allowed summon or a second start takes the window: it is destroyed once the returned value drops, after the
/// launcher or the history took the foreground. Nothing is given back.
pub fn take_for_summon() -> Option<Ending> {
    drop(take_dying(None, None));
    take().map(Ending)
}

/// At exit: the window goes, giving nothing back.
pub fn close_exit() {
    drop(take());
    drop(take_dying(None, None));
}

/// The live window lost activation: it is closed now, leaving the foreground where it went. It leaves its slot, so
/// no key acts on it; only its destruction waits until the activation change is over, by a posted message that
/// names this closing. If that cannot be posted, it goes now; a start, a summon or the exit also takes it.
fn deactivated(hwnd: HWND) {
    let taken = SLOT.with(|s| {
        let mut s = s.try_borrow_mut().ok()?;
        if s.as_ref().is_some_and(|i| i.live && i.hwnd == hwnd) {
            s.take()
        } else {
            None
        }
    });
    let Some(i) = taken else { return };
    let end = ENDS.with(|n| {
        n.set(n.get().wrapping_add(1));
        n.get()
    });
    drop(take_dying(None, None));
    DYING.with(|d| *d.borrow_mut() = Some((end, i)));
    // SAFETY: posting to our own window.
    if unsafe { PostMessageW(Some(hwnd), WM_INFO_CLOSE, WPARAM(end), LPARAM(0)) }.is_err() {
        log("window info: its closing could not be posted; it goes now");
        drop(take_dying(Some(hwnd), Some(end)));
    }
}

/// A value for the state file: one field of one line, whatever it holds.
#[cfg(feature = "desktop-tests")]
fn escaped(v: &str) -> String {
    v.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n").replace('\r', "\\r")
}

/// The window's keys, before the message is translated: Esc closes it with the foreground given back; the rest go
/// through the dialog manager, so Tab moves between the boxes and Enter does nothing. Only messages for the window
/// or its boxes are taken.
pub fn pre_translate(msg: &MSG) -> bool {
    let Some(hwnd) = SLOT.with(|s| s.try_borrow().ok().and_then(|s| s.as_ref().filter(|i| i.live).map(|i| i.hwnd))) else { return false };
    // SAFETY: plain queries on our own window.
    let mine = msg.hwnd == hwnd || unsafe { IsChild(hwnd, msg.hwnd).as_bool() };
    if !mine {
        return false;
    }
    if msg.message == WM_KEYDOWN && msg.wParam.0 == usize::from(VK_ESCAPE.0) {
        close(hwnd, true);
        return true;
    }
    // SAFETY: the dialog manager on our own window with a message of this thread.
    unsafe { IsDialogMessageW(hwnd, msg).as_bool() }
}

/// Test builds only: the state file's lines for the window, when it is up: its values in order.
#[cfg(feature = "desktop-tests")]
pub fn test_lines() -> String {
    SLOT.with(|s| {
        let Ok(s) = s.try_borrow() else { return String::new() };
        let Some(i) = s.as_ref().filter(|i| i.live) else { return String::new() };
        let mut out = String::from("info\tup\n");
        for (label, value) in &i.lines {
            out.push_str(&format!("info_line\t{label}\t{}\n", escaped(value)));
        }
        out
    })
}

unsafe extern "system" fn info_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match guarded("window info message", || on_message(hwnd, msg, wp)).flatten() {
        Some(r) => r,
        // SAFETY: default handling of a message for our window.
        None => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn on_message(hwnd: HWND, msg: u32, wp: WPARAM) -> Option<LRESULT> {
    // Whether the slot holds this window, and whether it is live; a window that left the slot records nothing.
    let held = with_info(hwnd, |i| i.live);
    let live = held == Some(true);
    match msg {
        WM_ACTIVATE if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE => {
            if live {
                deactivated(hwnd);
                return Some(LRESULT(0));
            }
            if held == Some(false) {
                Lost::record(&LOST, Lost::Inactive);
            }
            None
        }
        WM_INFO_CLOSE => {
            drop(take_dying(Some(hwnd), Some(wp.0)));
            Some(LRESULT(0))
        }
        WM_CLOSE => {
            log("window info: closed by the system");
            close(hwnd, true);
            Some(LRESULT(0))
        }
        WM_NCDESTROY => {
            // Destroyed from outside: what holds it goes without destroying it again.
            let gone = if live { take() } else { take_dying(Some(hwnd), None) };
            if let Some(mut i) = gone {
                i.hwnd = HWND::default();
            } else if held == Some(false) {
                Lost::record(&LOST, Lost::Destroyed);
            }
            None
        }
        // Enter and Esc as the dialog manager turns them into commands: neither does anything here.
        WM_COMMAND => Some(LRESULT(0)),
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT => {
            let (palette, brush) = with_info(hwnd, |i| (i.palette, i.brush))?;
            let hdc = HDC(wp.0 as *mut _);
            // SAFETY: colouring the device context the box hands us.
            unsafe {
                SetTextColor(hdc, palette.text.colorref());
                SetBkColor(hdc, palette.background.colorref());
            }
            Some(LRESULT(brush.0 as isize))
        }
        WM_ERASEBKGND => Some(LRESULT(1)),
        WM_PAINT => {
            let (labels, palette, brush, font, dpi) =
                with_info(hwnd, |i| (i.lines.iter().map(|(l, _)| *l).collect::<Vec<_>>(), i.palette, i.brush, i.font, i.dpi))?;
            let (pad, row, label, _) = metrics(dpi);
            let mut ps = PAINTSTRUCT::default();
            // SAFETY: the paint cycle of our own window, with objects it owns.
            unsafe {
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                FillRect(hdc, &rc, brush);
                let old = SelectObject(hdc, font.into());
                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, palette.secondary.colorref());
                for (i, l) in labels.iter().enumerate() {
                    let top = pad + i as i32 * row;
                    let mut r = RECT { left: pad, top, right: pad + label - px(dpi, 8), bottom: top + row };
                    let mut wide: Vec<u16> = l.encode_utf16().collect();
                    DrawTextW(hdc, &mut wide, &mut r, DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS);
                }
                SelectObject(hdc, old);
                let _ = EndPaint(hwnd, &ps);
            }
            Some(LRESULT(0))
        }
        _ => None,
    }
}
