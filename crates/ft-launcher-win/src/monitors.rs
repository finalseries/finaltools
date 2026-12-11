//! The monitors as the core sees them, and which of them the pointer and the foreground window are on.

use ft_launcher_core::placement::{Dpi, MonitorInfo, PlaceInput, RectPx};
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, HDC, HMONITOR, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForSystem, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, GetMessagePos, GetSystemMetrics, SystemParametersInfoW, MONITORINFOF_PRIMARY, SM_CXSCREEN,
    SM_CYSCREEN, SPI_GETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

use crate::util::log;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Monitors {
    pub infos: Vec<MonitorInfo>,
    handles: Vec<isize>,
}

fn rect(r: RECT) -> RectPx {
    RectPx { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
}

unsafe extern "system" fn collect(h: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
    // SAFETY: `data` is the address of the vector `enumerate` passes, alive for the whole call.
    let list = unsafe { &mut *(data.0 as *mut Vec<HMONITOR>) };
    list.push(h);
    BOOL(1)
}

/// Every monitor of the virtual desktop, with its work area and effective DPI. When enumeration reports
/// nothing, the system's primary work area stands in; when that fails too, the list is empty and the window is
/// not shown.
pub fn enumerate() -> Monitors {
    let (mut out, _) = read_all();
    if out.infos.is_empty() {
        match primary_from_system() {
            Some(m) => {
                log("monitor enumeration returned nothing; using the system's primary work area");
                out.infos.push(m);
                out.handles.push(0);
            }
            None => log("monitor enumeration and the primary work area both failed; the window is not shown"),
        }
    }
    out
}

/// Every monitor, read now, when each one could be read (03's REQ-337: the picker's bounds and its check come from
/// this one enumeration). `None` when the enumeration failed, found nothing, or a monitor's information could not be
/// read; no stand-in is made.
pub fn complete_now() -> Option<Vec<MonitorInfo>> {
    let (out, complete) = read_all();
    (complete && !out.infos.is_empty()).then_some(out.infos)
}

/// One enumeration: the monitors that could be read, and whether the enumeration and every read succeeded.
fn read_all() -> (Monitors, bool) {
    let mut list: Vec<HMONITOR> = Vec::new();
    // SAFETY: the callback only pushes into `list`, which outlives the call.
    let mut complete = unsafe { EnumDisplayMonitors(None, None, Some(collect), LPARAM(&mut list as *mut _ as isize)) }.as_bool();
    let mut out = Monitors::default();
    for h in list {
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        // SAFETY: plain queries on a monitor handle the system just gave us.
        let ok = unsafe { GetMonitorInfoW(h, &mut mi) }.as_bool();
        if !ok {
            complete = false;
            continue;
        }
        let (mut dx, mut dy) = (96u32, 96u32);
        // SAFETY: as above.
        if unsafe { GetDpiForMonitor(h, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) }.is_err() {
            dx = 96;
        }
        out.infos.push(MonitorInfo {
            primary: mi.dwFlags & MONITORINFOF_PRIMARY != 0,
            bounds: rect(mi.rcMonitor),
            work: rect(mi.rcWork),
            dpi: Dpi(dx),
        });
        out.handles.push(h.0 as isize);
    }
    (out, complete)
}

/// The primary monitor as the system reports it outside monitor enumeration: its size, its work area and the
/// system DPI. `None` when the system reports no work area.
pub fn primary_from_system() -> Option<MonitorInfo> {
    let mut work = RECT::default();
    // SAFETY: plain queries; `work` outlives the call.
    unsafe {
        SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut work as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)).ok()?;
        let (w, h) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        if w <= 0 || h <= 0 || work.right <= work.left || work.bottom <= work.top {
            return None;
        }
        Some(MonitorInfo { primary: true, bounds: RectPx { left: 0, top: 0, right: w, bottom: h }, work: rect(work), dpi: Dpi(GetDpiForSystem()) })
    }
}

impl Monitors {
    fn index_of(&self, h: HMONITOR) -> usize {
        self.handles
            .iter()
            .position(|&x| x == h.0 as isize)
            .unwrap_or_else(|| self.infos.iter().position(|m| m.primary).unwrap_or(0))
    }

    /// The monitor the system calls nearest to `pointer` (WIN-09) and the one of the foreground window.
    pub fn place_input(&self, pointer: POINT) -> PlaceInput {
        // SAFETY: plain queries.
        unsafe {
            let p = MonitorFromPoint(pointer, MONITOR_DEFAULTTONEAREST);
            let foreground = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTONEAREST);
            PlaceInput { pointer_monitor: self.index_of(p), foreground_monitor: self.index_of(foreground) }
        }
    }

    /// Where the pointer is now.
    pub fn pointer_now() -> POINT {
        let mut pt = POINT::default();
        // SAFETY: plain query.
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        pt
    }

    /// Where the pointer was when the message being handled was posted (for the hotkey: when it was pressed).
    pub fn pointer_of_message() -> POINT {
        // SAFETY: plain query about the message this thread retrieved last.
        let pos = unsafe { GetMessagePos() };
        POINT { x: (pos & 0xFFFF) as u16 as i16 as i32, y: ((pos >> 16) & 0xFFFF) as u16 as i16 as i32 }
    }

    /// The monitor nearest to a window.
    pub fn of_window(&self, hwnd: HWND) -> usize {
        // SAFETY: plain query.
        self.index_of(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) })
    }
}
