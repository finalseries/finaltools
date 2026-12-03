//! The monitors as the core sees them, and which of them the pointer and the foreground window are on.

use ft_launcher_core::placement::{Dpi, MonitorInfo, PlaceInput, RectPx};
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, HDC, HMONITOR, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetForegroundWindow, MONITORINFOF_PRIMARY};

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

/// Every monitor of the virtual desktop, with its work area and effective DPI. Never empty: when the system
/// reports nothing, one 1920 x 1080 monitor at 100 % stands in.
pub fn enumerate() -> Monitors {
    let mut list: Vec<HMONITOR> = Vec::new();
    // SAFETY: the callback only pushes into `list`, which outlives the call.
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(collect), LPARAM(&mut list as *mut _ as isize));
    }
    let mut out = Monitors::default();
    for h in list {
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        // SAFETY: plain queries on a monitor handle the system just gave us.
        let ok = unsafe { GetMonitorInfoW(h, &mut mi) }.as_bool();
        if !ok {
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
    if out.infos.is_empty() {
        let r = RectPx { left: 0, top: 0, right: 1920, bottom: 1080 };
        out.infos.push(MonitorInfo { primary: true, bounds: r, work: r, dpi: Dpi(96) });
        out.handles.push(0);
    }
    out
}

impl Monitors {
    fn index_of(&self, h: HMONITOR) -> usize {
        self.handles
            .iter()
            .position(|&x| x == h.0 as isize)
            .unwrap_or_else(|| self.infos.iter().position(|m| m.primary).unwrap_or(0))
    }

    /// The monitor the system calls nearest to the pointer (WIN-09) and to the foreground window.
    pub fn place_input(&self) -> PlaceInput {
        let mut pt = POINT::default();
        // SAFETY: plain queries.
        unsafe {
            let _ = GetCursorPos(&mut pt);
            let pointer = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            let foreground = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTONEAREST);
            PlaceInput { pointer_monitor: self.index_of(pointer), foreground_monitor: self.index_of(foreground) }
        }
    }

    /// The monitor nearest to a window.
    pub fn of_window(&self, hwnd: HWND) -> usize {
        // SAFETY: plain query.
        self.index_of(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) })
    }
}
