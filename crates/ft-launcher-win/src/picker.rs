//! The colour picker (03's REQ-337), branch H of the sketch: the launcher hides behind an overlay that holds the
//! foreground off every screen, one frame is flushed, the screens are read once, and the overlay then covers them
//! with that frozen picture. A lens beside the pointer shows the pixels around it and the value under it; a left
//! click copies `#RRGGBB`. Esc or a right click cancels.
//!
//! One picker at a time lives in this thread's slot. Until its start is done it acts on no ending: its window
//! procedure paints and records a deactivation or a destruction, which the start's checks then class. From then on
//! whatever ends it takes the picker out of its slot first ([`finish`], [`take_for_summon`], [`deactivated`]), so
//! the ticket is completed at most once and no input acts after the ending.

use std::cell::{Cell, RefCell};

use ft_actions_core::action::Failure;
use ft_actions_core::tools::{lens_at, lens_source, may_pick, on_input, pixel_at, Area, In, Rgb, Step};
use ft_launcher_core::placement::MonitorInfo;
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleDC, CreateDIBSection, CreateFontW, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint,
    FillRect, FrameRect, GdiFlush, GetDC, InvalidateRect, ReleaseDC, SelectObject, SetBkMode, SetStretchBltMode, SetTextColor,
    StretchBlt, UpdateWindow, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, COLORONCOLOR,
    DEFAULT_CHARSET, DIB_RGB_COLORS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, HBITMAP, HDC, HGDIOBJ, OUT_DEFAULT_PRECIS,
    PAINTSTRUCT, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{WTSRegisterSessionNotification, WTSUnRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION};
use windows::Win32::UI::HiDpi::{AreDpiAwarenessContextsEqual, GetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::KeyboardAndMouse::{SetFocus, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::render::FONT;
use crate::tool::{after_hide, check, give_back, give_back_after, Lost, Started};
use crate::util::{guarded, log};

/// The overlay's class; the desktop tests find it by this name in the launcher's process.
pub const CLASS: &str = "FinalTools.Picker";
/// Frames flushed between the launcher's hide and the screen read: the probe's measured count (0) plus one, as the
/// operator ruled (branch H, k_H = 1).
const FLUSHES: u32 = 1;
/// Posted to an overlay whose pick ended when it lost activation: it is destroyed once the activation change is
/// over. Its `wParam` names that ending; any other is ignored.
const WM_PICKER_END: u32 = WM_APP + 18;
/// The widest and tallest the screens may be, in physical pixels: the overlay's mouse messages carry client
/// coordinates in 16 unsigned bits, which hold 0 to 65 535. A larger desktop refuses the pick.
const MAX_SIDE: i32 = 65_536;
/// The lens: source pixels per side, and its zoom, label height and distance from the pointer in DIP.
const LENS_PIXELS: i32 = 15;
const LENS_ZOOM_DIP: u32 = 10;
const LENS_LABEL_DIP: u32 = 28;
const LENS_GAP_DIP: u32 = 16;

/// Why a pick ended. Its `Debug` shows no colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Picked(Rgb),
    Escape,
    RightButton,
    /// Another window was activated, ours included.
    Deactivated,
    /// The session was locked or disconnected.
    Locked,
    /// The displays changed: the picture no longer matches them.
    Display,
    /// Closed by the system (Alt+F4) or destroyed from outside.
    Closed,
    /// An allowed hotkey or a second start.
    Summon,
    /// The program ends.
    Exit,
}

impl Why {
    /// The endings that give the foreground back to the window in front at summon (when the overlay holds it).
    fn gives_back(self) -> bool {
        matches!(self, Why::Picked(_) | Why::Escape | Why::RightButton | Why::Display | Why::Closed)
    }
}

/// What the app does with an ending: the ticket, the window in front at summon, and why. Never called for `Exit`.
pub type Done = fn(ticket: u64, origin: Option<HWND>, why: Why);

/// The screens as read once: a top-down 32-bit DIB of `area` selected into a memory DC.
struct Capture {
    mem: HDC,
    old: HGDIOBJ,
    dib: HBITMAP,
    bits: *const u8,
    len: usize,
    area: Area,
}

impl Capture {
    /// The screens of `area`, read with the probe's blit flags; `None` when a call fails, with what was made freed.
    fn take(area: Area) -> Option<Capture> {
        let (w, h) = (area.width(), area.height());
        if w <= 0 || h <= 0 {
            return None;
        }
        // SAFETY: GDI objects made here and freed on every path; the bits are read only after `GdiFlush`.
        unsafe {
            let screen = GetDC(None);
            if screen.is_invalid() {
                return None;
            }
            let mem = CreateCompatibleDC(Some(screen));
            if mem.is_invalid() {
                ReleaseDC(None, screen);
                return None;
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let dib = match CreateDIBSection(Some(mem), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(d) if !bits.is_null() => d,
                Ok(d) => {
                    let _ = DeleteObject(d.into());
                    let _ = DeleteDC(mem);
                    ReleaseDC(None, screen);
                    return None;
                }
                Err(_) => {
                    let _ = DeleteDC(mem);
                    ReleaseDC(None, screen);
                    return None;
                }
            };
            let old = SelectObject(mem, dib.into());
            if old.is_invalid() {
                // Not selected: a blit would land in whatever the DC holds, not in this picture.
                let _ = DeleteObject(dib.into());
                let _ = DeleteDC(mem);
                ReleaseDC(None, screen);
                return None;
            }
            let read = BitBlt(mem, 0, 0, w, h, Some(screen), area.left, area.top, SRCCOPY | CAPTUREBLT).is_ok();
            ReleaseDC(None, screen);
            let flushed = GdiFlush().as_bool();
            let capture = Capture { mem, old, dib, bits: bits as *const u8, len: w as usize * h as usize * 4, area };
            (read && flushed).then_some(capture)
        }
    }

    fn bits(&self) -> &[u8] {
        // SAFETY: the DIB section's bits, `len` bytes, alive while the section is; read after `GdiFlush`.
        unsafe { std::slice::from_raw_parts(self.bits, self.len) }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        // SAFETY: deselected before deletion, then the DC; each once.
        unsafe {
            SelectObject(self.mem, self.old);
            let _ = DeleteObject(self.dib.into());
            let _ = DeleteDC(self.mem);
        }
    }
}

struct Picker {
    hwnd: HWND,
    ticket: u64,
    origin: Option<HWND>,
    done: Done,
    armed: bool,
    guard_until: u32,
    wts: bool,
    monitors: Vec<MonitorInfo>,
    /// The pointer, in physical screen pixels, once known.
    at: Option<POINT>,
    /// The lens drawn last, in client coordinates.
    lens: Option<RECT>,
    /// The start is done: endings act from here on.
    live: bool,
    /// Dropped after the window (fields drop after `drop`).
    capture: Option<Capture>,
}

impl Drop for Picker {
    fn drop(&mut self) {
        // SAFETY: our own window; the capture it showed is freed after it, with the fields.
        unsafe {
            if self.wts {
                let _ = WTSUnRegisterSessionNotification(self.hwnd);
            }
            if IsWindow(Some(self.hwnd)).as_bool() {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

/// A pick taken by a summon: its window goes when this drops, after the launcher or the history took the foreground.
pub struct Ending(#[allow(dead_code)] Picker);

thread_local! {
    static SLOT: RefCell<Option<Picker>> = const { RefCell::new(None) };
    /// A pick that ended on a deactivation, its overlay waiting for the posted end that names it.
    static DYING: RefCell<Option<(usize, Picker)>> = const { RefCell::new(None) };
    /// The last name given to such an end.
    static ENDS: Cell<usize> = const { Cell::new(0) };
    static LOST: Cell<Lost> = const { Cell::new(Lost::Nothing) };
    static REGISTERED: Cell<bool> = const { Cell::new(false) };
}

fn take() -> Option<Picker> {
    SLOT.with(|s| s.try_borrow_mut().ok().and_then(|mut s| s.take()))
}

fn take_live() -> Option<Picker> {
    SLOT.with(|s| s.try_borrow_mut().ok().and_then(|mut s| if s.as_ref().is_some_and(|p| p.live) { s.take() } else { None }))
}

/// The pick that ended on a deactivation, when it is `hwnd`'s and, with `end`, that posted end's.
fn take_dying(hwnd: Option<HWND>, end: Option<usize>) -> Option<Picker> {
    DYING.with(|d| {
        let mut d = d.try_borrow_mut().ok()?;
        let fits = d.as_ref().is_some_and(|(e, p)| hwnd.is_none_or(|h| h == p.hwnd) && end.is_none_or(|n| n == *e));
        if fits {
            d.take().map(|(_, p)| p)
        } else {
            None
        }
    })
}

fn with_picker<R>(hwnd: HWND, f: impl FnOnce(&mut Picker) -> R) -> Option<R> {
    SLOT.with(|s| s.try_borrow_mut().ok().and_then(|mut s| s.as_mut().filter(|p| p.hwnd == hwnd).map(f)))
}

fn px(dpi: u32, dip: u32) -> i32 {
    ft_launcher_core::placement::Dpi(dpi).px(dip)
}

fn area_of(r: ft_launcher_core::placement::RectPx) -> Area {
    Area { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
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
            lpfnWndProc: Some(picker_proc),
            hInstance: module.into(),
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        RegisterClassExW(&wc) != 0
    };
    REGISTERED.with(|r| r.set(ok));
    ok
}

/// Starts a pick for `ticket` while the launcher (`launcher`) is shown and active, in branch H's order (the sketch's
/// §3.1 and §3.2): the refusals; the launcher checked in front; the overlay made off every screen, shown, activated
/// and focused; postcondition A; `opened` (the launcher hides and a notice is ended); postcondition B; the flush and
/// the screen read; the overlay moved onto the screens and painted; postcondition C; then the pick is live. A
/// failure before the hide leaves the hand-back to the caller; one after it gives back here, when the overlay holds
/// the foreground. `guard_until` is the run's input time plus the double-click time.
pub fn start(ticket: u64, origin: Option<HWND>, launcher: HWND, guard_until: u32, done: Done, opened: impl FnOnce()) -> Started {
    // No pick runs here: a run needs the launcher shown, and both ways it shows take the pick first (§6 lines 1 and
    // 2). Should one run all the same, it ends as a second start does, its ticket completed as `Summon`. No pick is
    // still starting either: every way out of `start` leaves the slot empty or live.
    drop(take_for_summon());
    drop(take());
    // SAFETY: plain queries.
    let aware = unsafe { AreDpiAwarenessContextsEqual(GetThreadDpiAwarenessContext(), DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).as_bool() };
    let monitors = crate::monitors::complete_now();
    let complete = monitors.is_some();
    let (true, Some(monitors)) = (may_pick(aware, complete), monitors) else {
        log(&format!("picker: refused, per-monitor aware {aware}, every monitor read {complete}"));
        return Started::Failed(Failure::Unsupported);
    };
    let area = monitors.iter().map(|m| area_of(m.bounds)).fold(None, |u: Option<Area>, a| {
        Some(match u {
            None => a,
            Some(u) => Area { left: u.left.min(a.left), top: u.top.min(a.top), right: u.right.max(a.right), bottom: u.bottom.max(a.bottom) },
        })
    });
    let Some(area) = area.filter(|a| a.width() <= MAX_SIDE && a.height() <= MAX_SIDE) else {
        log("picker: refused, the screens are larger than the overlay's coordinates hold");
        return Started::Failed(Failure::Unsupported);
    };
    // SAFETY: a plain query.
    if unsafe { GetForegroundWindow() } != launcher {
        return Started::WentElsewhere;
    }
    if !register() {
        return Started::Failed(Failure::Refused);
    }
    LOST.with(|l| l.set(Lost::Nothing));
    // SAFETY: creating, showing, activating and focusing our own window.
    let hwnd = unsafe {
        let Ok(module) = GetModuleHandleW(None) else { return Started::Failed(Failure::Refused) };
        let made = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            &HSTRING::from(CLASS),
            &HSTRING::from("取色"),
            WS_POPUP,
            -32000,
            -32000,
            1,
            1,
            None,
            None,
            Some(module.into()),
            None,
        );
        let Ok(hwnd) = made else { return Started::Failed(Failure::Refused) };
        hwnd
    };
    let picker = Picker {
        hwnd,
        ticket,
        origin,
        done,
        armed: false,
        guard_until,
        wts: false,
        monitors,
        at: None,
        lens: None,
        live: false,
        capture: None,
    };
    SLOT.with(|s| *s.borrow_mut() = Some(picker));
    // SAFETY: as above.
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
    }
    let lost = || LOST.with(|l| l.get());
    // Postcondition A, with the launcher still shown: the caller hands back.
    if let Err(s) = check(hwnd, hwnd, lost()) {
        drop(take());
        return s;
    }
    opened();
    // From here the launcher is hidden. Every return but `Up` goes through `fail`: classed once more against what was
    // lost before it, so a remembered deactivation is silent whatever failed; a failure gives back here, and a user
    // who went elsewhere keeps the foreground.
    let fail = |found: Started| {
        let s = after_hide(found, lost());
        if let Some(p) = take() {
            give_back_after(s, p.hwnd, p.origin);
        }
        log(&format!("picker: start failed after the hide: {s:?}"));
        s
    };
    if let Err(s) = check(hwnd, hwnd, lost()) {
        return fail(s);
    }
    for _ in 0..FLUSHES {
        // SAFETY: waits for the next composition.
        if unsafe { DwmFlush() }.is_err() {
            return fail(Started::Failed(Failure::Refused));
        }
    }
    let Some(capture) = Capture::take(area) else { return fail(Started::Failed(Failure::Refused)) };
    if with_picker(hwnd, |p| p.capture = Some(capture)).is_none() {
        return fail(Started::Failed(Failure::Refused));
    }
    // SAFETY: moving and painting our own window. The move asks for no activation: a window the user activated
    // since keeps it, and C classes that as row 1.
    let moved = unsafe {
        let moved =
            SetWindowPos(hwnd, Some(HWND_TOPMOST), area.left, area.top, area.width(), area.height(), SWP_SHOWWINDOW | SWP_NOACTIVATE).is_ok();
        let _ = InvalidateRect(Some(hwnd), None, false);
        let _ = UpdateWindow(hwnd);
        moved
    };
    if !moved {
        return fail(Started::Failed(Failure::Refused));
    }
    if let Err(s) = check(hwnd, hwnd, lost()) {
        return fail(s);
    }
    // Live right after C, with no call between: from here the window procedure ends the pick, and whatever ends it
    // completes the ticket. `start` only adds the session notices and the first lens.
    if with_picker(hwnd, |p| p.live = true).is_none() {
        return fail(Started::Failed(Failure::Refused));
    }
    // SAFETY: registering our own window for session notices.
    let wts = unsafe { WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION).is_ok() };
    if !wts {
        log("picker: no session notices; a lock may leave the pick up");
    } else if with_picker(hwnd, |p| p.wts = true).is_none() {
        // The pick ended meanwhile, its ticket completed by that ending: let the notices go with it.
        // SAFETY: as above.
        unsafe {
            let _ = WTSUnRegisterSessionNotification(hwnd);
        }
    }
    let mut at = POINT::default();
    // SAFETY: a plain query.
    if unsafe { GetCursorPos(&mut at).is_ok() } {
        move_lens(hwnd, at);
    }
    Started::Up
}

/// Ends the live pick: the session notices let go, the foreground given back for the endings that give it, the
/// ticket completed by `done` (never at exit), then the overlay and the picture go. `destroying`: the window is
/// already being destroyed.
fn finish(why: Why, destroying: bool) {
    let Some(mut p) = take_live() else { return };
    if why.gives_back() {
        give_back(p.hwnd, p.origin);
    }
    log(&format!("picker: ended, {why:?}"));
    if why != Why::Exit {
        (p.done)(p.ticket, p.origin, why);
    }
    if destroying {
        // SAFETY: as in `Drop`; the window is on its way already.
        unsafe {
            if p.wts {
                let _ = WTSUnRegisterSessionNotification(p.hwnd);
            }
        }
        p.wts = false;
        p.hwnd = HWND::default();
    }
    drop(p);
}

/// A live pick lost activation (the sketch's §3.3, Deactivated): the decision is made now. The pick leaves its
/// slot, so no later input acts on it, and its ticket is completed here, once; nothing is given back. Only the
/// overlay's destruction waits until the activation change is over, by a posted message that names this ending.
/// If that cannot be posted, the overlay goes now; a start, a summon or the exit also takes it.
fn deactivated(hwnd: HWND) {
    let taken = SLOT.with(|s| {
        let mut s = s.try_borrow_mut().ok()?;
        if s.as_ref().is_some_and(|p| p.live && p.hwnd == hwnd) {
            s.take()
        } else {
            None
        }
    });
    let Some(p) = taken else { return };
    log("picker: ended, Deactivated");
    (p.done)(p.ticket, p.origin, Why::Deactivated);
    let end = ENDS.with(|n| {
        n.set(n.get().wrapping_add(1));
        n.get()
    });
    drop(take_dying(None, None));
    DYING.with(|d| *d.borrow_mut() = Some((end, p)));
    // SAFETY: posting to our own window.
    if unsafe { PostMessageW(Some(hwnd), WM_PICKER_END, WPARAM(end), LPARAM(0)) }.is_err() {
        log("picker: its end could not be posted; the overlay goes now");
        drop(take_dying(Some(hwnd), Some(end)));
    }
}

/// An allowed summon or a second start ends the pick with nothing given back; the overlay goes when the returned
/// value drops, after the launcher or the history took the foreground.
pub fn take_for_summon() -> Option<Ending> {
    drop(take_dying(None, None));
    let p = take_live()?;
    log("picker: ended, Summon");
    (p.done)(p.ticket, p.origin, Why::Summon);
    Some(Ending(p))
}

/// At exit: the pick ends, its ticket abandoned with the session, nothing given back.
pub fn finish_exit() {
    finish(Why::Exit, false);
    drop(take());
    drop(take_dying(None, None));
}

/// The overlay while a pick runs: a notice is placed right under it.
pub fn overlay() -> Option<HWND> {
    SLOT.with(|s| s.try_borrow().ok().and_then(|s| s.as_ref().map(|p| p.hwnd)))
}

/// Test builds only: the pick's phase for the state file.
#[cfg(feature = "desktop-tests")]
pub fn test_phase() -> Option<&'static str> {
    SLOT.with(|s| s.try_borrow().ok().and_then(|s| s.as_ref().map(|p| if p.live { "up" } else { "starting" })))
}

/// The lens for a pointer at `at` (physical screen pixels) in client coordinates, with the monitor it is on.
fn lens_rect(p: &Picker, at: POINT) -> Option<(RECT, MonitorInfo)> {
    let cap = p.capture.as_ref()?;
    let m = *p.monitors.iter().find(|m| {
        let b = m.bounds;
        (b.left..b.right).contains(&at.x) && (b.top..b.bottom).contains(&at.y)
    })?;
    let dpi = m.dpi.0;
    let side = LENS_PIXELS * px(dpi, LENS_ZOOM_DIP).max(1);
    let l = lens_at(at.x, at.y, area_of(m.bounds), side, side + px(dpi, LENS_LABEL_DIP), px(dpi, LENS_GAP_DIP));
    let (dx, dy) = (cap.area.left, cap.area.top);
    Some((RECT { left: l.left - dx, top: l.top - dy, right: l.right - dx, bottom: l.bottom - dy }, m))
}

/// The pointer moved: the old lens and the new one are painted again.
fn move_lens(hwnd: HWND, at: POINT) {
    let Some((old, new)) = with_picker(hwnd, |p| {
        p.at = Some(at);
        let new = lens_rect(p, at).map(|(r, _)| r);
        (std::mem::replace(&mut p.lens, new), new)
    }) else {
        return;
    };
    // SAFETY: invalidating our own window.
    unsafe {
        for r in [old, new].into_iter().flatten() {
            let _ = InvalidateRect(Some(hwnd), Some(&r), false);
        }
    }
}

/// Draws the frozen picture where asked, then the lens: the source block magnified, a frame on the centre pixel,
/// and under it a swatch and the value.
fn paint(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    // SAFETY: the paint cycle of our own window, reading the picture it owns; no message is sent while the slot is
    // borrowed.
    unsafe {
        let hdc = BeginPaint(hwnd, &mut ps);
        SLOT.with(|s| {
            let Ok(s) = s.try_borrow() else { return };
            let Some(p) = s.as_ref().filter(|p| p.hwnd == hwnd) else { return };
            let Some(cap) = p.capture.as_ref() else { return };
            let r = ps.rcPaint;
            let _ = BitBlt(hdc, r.left, r.top, r.right - r.left, r.bottom - r.top, Some(cap.mem), r.left, r.top, SRCCOPY);
            if let (Some(at), true) = (p.at, p.live) {
                draw_lens(hdc, p, cap, at);
            }
        });
        let _ = EndPaint(hwnd, &ps);
    }
}

/// # Safety
/// `hdc` is the overlay's paint DC and `cap` its picture.
unsafe fn draw_lens(hdc: HDC, p: &Picker, cap: &Capture, at: POINT) {
    let Some((lens, m)) = lens_rect(p, at) else { return };
    let dpi = m.dpi.0;
    let zoom = px(dpi, LENS_ZOOM_DIP).max(1);
    let side = LENS_PIXELS * zoom;
    let (dx, dy) = (cap.area.left, cap.area.top);
    // SAFETY: GDI calls on the paint DC with objects made and deleted here.
    unsafe {
        let grey = CreateSolidBrush(windows::Win32::Foundation::COLORREF(0x0040_4040));
        let black = CreateSolidBrush(windows::Win32::Foundation::COLORREF(0));
        let white = CreateSolidBrush(windows::Win32::Foundation::COLORREF(0x00FF_FFFF));
        FillRect(hdc, &lens, grey);
        if let Some((src, dest)) = lens_source(at.x, at.y, area_of(m.bounds), LENS_PIXELS, zoom) {
            SetStretchBltMode(hdc, COLORONCOLOR);
            let _ = StretchBlt(
                hdc,
                lens.left + dest.left,
                lens.top + dest.top,
                dest.width(),
                dest.height(),
                Some(cap.mem),
                src.left - dx,
                src.top - dy,
                src.width(),
                src.height(),
                SRCCOPY,
            );
        }
        let c = LENS_PIXELS / 2 * zoom;
        let cell = RECT { left: lens.left + c - 1, top: lens.top + c - 1, right: lens.left + c + zoom + 1, bottom: lens.top + c + zoom + 1 };
        FrameRect(hdc, &cell, black);
        let inner = RECT { left: cell.left + 1, top: cell.top + 1, right: cell.right - 1, bottom: cell.bottom - 1 };
        FrameRect(hdc, &inner, white);
        let label = RECT { left: lens.left, top: lens.top + side, right: lens.right, bottom: lens.bottom };
        FillRect(hdc, &label, black);
        if let Some(colour) = pixel_at(cap.bits(), cap.area, at.x, at.y) {
            let pad = px(dpi, 6);
            let sw = label.bottom - label.top - 2 * pad;
            let swatch = RECT { left: label.left + pad, top: label.top + pad, right: label.left + pad + sw, bottom: label.bottom - pad };
            let fill = CreateSolidBrush(windows::Win32::Foundation::COLORREF(
                u32::from(colour.0) | (u32::from(colour.1) << 8) | (u32::from(colour.2) << 16),
            ));
            FillRect(hdc, &swatch, fill);
            FrameRect(hdc, &swatch, white);
            let _ = DeleteObject(fill.into());
            let font = CreateFontW(
                -px(dpi, 14),
                0,
                0,
                0,
                600,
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
            let old = SelectObject(hdc, font.into());
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, windows::Win32::Foundation::COLORREF(0x00FF_FFFF));
            let mut text: Vec<u16> = colour.hex().encode_utf16().collect();
            let mut r = RECT { left: swatch.right + pad, top: label.top, right: label.right - pad, bottom: label.bottom };
            DrawTextW(hdc, &mut text, &mut r, DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX);
            SelectObject(hdc, old);
            let _ = DeleteObject(font.into());
        }
        FrameRect(hdc, &lens, white);
        for b in [grey, black, white] {
            let _ = DeleteObject(b.into());
        }
    }
}

/// The client point of a mouse message to the overlay. Not captured, it gets them only for its own client points,
/// 0 up to its side less one, and `start` refuses a side over [`MAX_SIDE`]: the halves are read unsigned, which
/// holds them all, where signed halves would turn a point past 32 767 negative.
fn client_point(lp: LPARAM) -> (i32, i32) {
    ((lp.0 & 0xFFFF) as i32, ((lp.0 >> 16) & 0xFFFF) as i32)
}

/// The colour under a client point of the overlay.
fn colour_at(hwnd: HWND, lp: LPARAM) -> Option<Rgb> {
    let (x, y) = client_point(lp);
    with_picker(hwnd, |p| p.capture.as_ref().and_then(|c| pixel_at(c.bits(), c.area, x + c.area.left, y + c.area.top))).flatten()
}

/// One input through the picker's rule.
fn input(hwnd: HWND, e: In) -> Step {
    with_picker(hwnd, |p| on_input(&mut p.armed, p.guard_until, e)).unwrap_or(Step::Nothing)
}

unsafe extern "system" fn picker_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match guarded("picker message", || on_message(hwnd, msg, wp, lp)).flatten() {
        Some(r) => r,
        // SAFETY: default handling of a message for our window.
        None => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn on_message(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    // Whether the slot holds this window, and whether it is live; a window that left the slot records nothing.
    let held = with_picker(hwnd, |p| p.live);
    let live = held == Some(true);
    match msg {
        WM_PAINT => {
            paint(hwnd);
            Some(LRESULT(0))
        }
        WM_ERASEBKGND => Some(LRESULT(1)),
        WM_ACTIVATE if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE => {
            #[cfg(feature = "desktop-tests")]
            log(&format!("picker: inactive, to {}, live {live}", test_window(HWND(lp.0 as *mut _))));
            if live {
                deactivated(hwnd);
                return Some(LRESULT(0));
            }
            if held == Some(false) {
                Lost::record(&LOST, Lost::Inactive);
            }
            None
        }
        WM_NCDESTROY => {
            if live {
                finish(Why::Closed, true);
            } else if let Some(mut p) = take_dying(Some(hwnd), None) {
                // Destroyed before its posted end came: what holds it goes without destroying it again.
                // SAFETY: as in `Drop`.
                unsafe {
                    if p.wts {
                        let _ = WTSUnRegisterSessionNotification(hwnd);
                    }
                }
                p.wts = false;
                p.hwnd = HWND::default();
            } else if held == Some(false) {
                Lost::record(&LOST, Lost::Destroyed);
            }
            None
        }
        WM_PICKER_END => {
            drop(take_dying(Some(hwnd), Some(wp.0)));
            Some(LRESULT(0))
        }
        // Until the start is done, and after the ending, nothing else acts.
        _ if !live => None,
        WM_SETCURSOR => {
            // SAFETY: the system's cross cursor.
            unsafe {
                if let Ok(c) = LoadCursorW(None, IDC_CROSS) {
                    SetCursor(Some(c));
                }
            }
            Some(LRESULT(1))
        }
        WM_MOUSEMOVE => {
            let (x, y) = client_point(lp);
            let origin = with_picker(hwnd, |p| p.capture.as_ref().map(|c| (c.area.left, c.area.top))).flatten();
            if let Some((ox, oy)) = origin {
                move_lens(hwnd, POINT { x: x + ox, y: y + oy });
            }
            Some(LRESULT(0))
        }
        WM_LBUTTONDOWN => {
            // SAFETY: the time of the message being handled.
            let time = unsafe { GetMessageTime() } as u32;
            input(hwnd, In::LeftDown(time));
            #[cfg(feature = "desktop-tests")]
            {
                if let Some((guard_until, armed)) = with_picker(hwnd, |p| (p.guard_until, p.armed)) {
                    log(&format!("picker: left press at {time}, guard until {guard_until}, armed {armed}"));
                }
            }
            Some(LRESULT(0))
        }
        WM_LBUTTONUP => {
            // Logged before the rule runs: `armed` here is whether this release picks.
            #[cfg(feature = "desktop-tests")]
            {
                // SAFETY: the time of the message being handled.
                let time = unsafe { GetMessageTime() } as u32;
                if let Some(armed) = with_picker(hwnd, |p| p.armed) {
                    log(&format!("picker: left release at {time}, armed {armed}"));
                }
            }
            if input(hwnd, In::LeftUp) == Step::Pick {
                match colour_at(hwnd, lp) {
                    Some(c) => finish(Why::Picked(c), false),
                    None => log("picker: a release outside the picture picks nothing"),
                }
            }
            Some(LRESULT(0))
        }
        WM_RBUTTONUP => {
            if input(hwnd, In::RightUp) == Step::Cancel {
                finish(Why::RightButton, false);
            }
            Some(LRESULT(0))
        }
        WM_KEYDOWN if wp.0 == usize::from(VK_ESCAPE.0) => {
            if input(hwnd, In::Escape) == Step::Cancel {
                finish(Why::Escape, false);
            }
            Some(LRESULT(0))
        }
        WM_XBUTTONDOWN | WM_XBUTTONUP | WM_XBUTTONDBLCLK => Some(LRESULT(1)),
        WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_MBUTTONUP | WM_MOUSEWHEEL | WM_MOUSEHWHEEL | WM_CONTEXTMENU | WM_KEYDOWN | WM_KEYUP
        | WM_CHAR | WM_DEADCHAR => {
            input(hwnd, In::Other);
            Some(LRESULT(0))
        }
        WM_WTSSESSION_CHANGE if matches!(wp.0 as u32, WTS_SESSION_LOCK | WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT) => {
            finish(Why::Locked, false);
            Some(LRESULT(0))
        }
        WM_DISPLAYCHANGE => {
            finish(Why::Display, false);
            Some(LRESULT(0))
        }
        // Alt+F4 through the system's handling.
        WM_CLOSE => {
            finish(Why::Closed, false);
            Some(LRESULT(0))
        }
        // The picture is in physical pixels and stays valid: no move.
        WM_DPICHANGED => Some(LRESULT(0)),
        _ => None,
    }
}

/// Test builds only: a window for the launcher log, by handle, class and process (its id and the image's file name);
/// never a caption or a path.
#[cfg(feature = "desktop-tests")]
fn test_window(hwnd: HWND) -> String {
    if hwnd.is_invalid() {
        return "none".into();
    }
    let mut pid = 0u32;
    let mut class = [0u16; 128];
    // SAFETY: plain queries; the buffer outlives the call.
    let n = unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        GetClassNameW(hwnd, &mut class)
    };
    let class = String::from_utf16_lossy(&class[..n.max(0) as usize]);
    let image = crate::front::program_of(pid)
        .and_then(|p| std::path::Path::new(&p).file_name().map(|f| f.to_string_lossy().into_owned()))
        .unwrap_or_default();
    format!("{:?} class {class:?} process {pid} {image}", hwnd.0)
}
