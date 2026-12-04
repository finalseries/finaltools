//! Where the window appears (REQ-10 to REQ-12, WIN-02 to WIN-09). Pure geometry over the monitors the
//! platform reports; coordinates are physical pixels of the virtual desktop.

use serde::{Deserialize, Serialize};

use crate::settings::SummonPosition;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PointPx {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RectPx {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl RectPx {
    pub fn width(&self) -> i32 {
        self.right - self.left
    }
    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }
    pub fn contains(&self, r: &RectPx) -> bool {
        r.left >= self.left && r.top >= self.top && r.right <= self.right && r.bottom <= self.bottom
    }
    /// The area shared with `r`, zero when they do not overlap.
    pub fn overlap(&self, r: &RectPx) -> i64 {
        let w = i64::from(self.right.min(r.right)) - i64::from(self.left.max(r.left));
        let h = i64::from(self.bottom.min(r.bottom)) - i64::from(self.top.max(r.top));
        w.max(0) * h.max(0)
    }
}

/// Dots per inch of a monitor; 96 is 100 %.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dpi(pub u32);

impl Dpi {
    /// Logical units to physical pixels, rounded to the nearest pixel (WIN-02).
    pub fn px(self, dip: u32) -> i32 {
        ((dip as u64 * self.0 as u64 + 48) / 96) as i32
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MonitorInfo {
    pub primary: bool,
    pub bounds: RectPx,
    /// The bounds minus the taskbar and other docked bars (WIN-04).
    pub work: RectPx,
    pub dpi: Dpi,
}

/// W, the window's logical width.
pub const WIDTH_DIP: u32 = 640;
pub const INPUT_HEIGHT_DIP: u32 = 56;
pub const LINE_HEIGHT_DIP: u32 = 44;
/// Lines of results, headers included, that the window shows at most.
pub const MAX_LINES: u32 = 8;

/// What the platform knows when the hotkey arrives. Both indices point into the monitor list; the platform
/// resolves them with its nearest-monitor answer (WIN-09).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaceInput {
    pub pointer_monitor: usize,
    pub foreground_monitor: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub monitor: usize,
    pub dpi: Dpi,
    /// Top-left corner and width. The height grows with content up to `max_height`.
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub max_height: i32,
    /// Lines that fit in this work area (at most [`MAX_LINES`]).
    pub max_lines: u32,
    /// Set when the remembered position could not be used and this one replaces it (WIN-07).
    pub new_remembered: Option<PointPx>,
}

impl Placement {
    pub fn rect(&self, height: i32) -> RectPx {
        RectPx { left: self.x, top: self.y, right: self.x + self.width, bottom: self.y + height.min(self.max_height) }
    }
    pub fn max_rect(&self) -> RectPx {
        self.rect(self.max_height)
    }
}

/// Width, maximum height and line count for one monitor: W scaled, narrowed to the work area (WIN-06); the
/// line count reduced until the window fits the work-area height.
fn size_on(m: &MonitorInfo) -> (i32, i32, u32) {
    let width = m.dpi.px(WIDTH_DIP).min(m.work.width());
    let mut lines = MAX_LINES;
    let mut height = m.dpi.px(INPUT_HEIGHT_DIP + lines * LINE_HEIGHT_DIP);
    while height > m.work.height() && lines > 0 {
        lines -= 1;
        height = m.dpi.px(INPUT_HEIGHT_DIP + lines * LINE_HEIGHT_DIP);
    }
    (width, height.min(m.work.height()), lines)
}

/// Centred horizontally in the work area; the top edge a fifth of the way down, moved up if the window would
/// otherwise reach past the bottom.
fn centred(index: usize, m: &MonitorInfo) -> Placement {
    let (width, max_height, max_lines) = size_on(m);
    let x = m.work.left + (m.work.width() - width) / 2;
    let mut y = m.work.top + m.work.height() / 5;
    if y + max_height > m.work.bottom {
        y = m.work.bottom - max_height;
    }
    Placement { monitor: index, dpi: m.dpi, x, y, width, max_height, max_lines, new_remembered: None }
}

pub fn primary_index(monitors: &[MonitorInfo]) -> usize {
    monitors.iter().position(|m| m.primary).unwrap_or(0)
}

/// `monitors` is never empty.
pub fn place(mode: SummonPosition, input: PlaceInput, remembered: Option<PointPx>, monitors: &[MonitorInfo]) -> Placement {
    let clamp = |i: usize| i.min(monitors.len() - 1);
    match mode {
        SummonPosition::PointerMonitor => centred(clamp(input.pointer_monitor), &monitors[clamp(input.pointer_monitor)]),
        SummonPosition::ForegroundWindowMonitor => {
            centred(clamp(input.foreground_monitor), &monitors[clamp(input.foreground_monitor)])
        }
        SummonPosition::PrimaryMonitor => {
            let p = primary_index(monitors);
            centred(p, &monitors[p])
        }
        SummonPosition::Remembered => {
            // Before any drag there is nothing to remember: centred on the primary monitor's work area as it is
            // now, and nothing written; the first drag release writes the first position (the lead's ruling on
            // the third review, applying the code owner's answer of 2026-12-03, confirmed by the code owner on
            // 2026-12-04). WIN-07 is only for a position remembered.
            let Some(at) = remembered else {
                let p = primary_index(monitors);
                return centred(p, &monitors[p]);
            };
            for (i, m) in monitors.iter().enumerate() {
                let (width, max_height, max_lines) = size_on(m);
                // Stored coordinates can be anything; compare in a wider type.
                let (x, y) = (i64::from(at.x), i64::from(at.y));
                let w = &m.work;
                let inside = x >= i64::from(w.left)
                    && y >= i64::from(w.top)
                    && x + i64::from(width) <= i64::from(w.right)
                    && y + i64::from(max_height) <= i64::from(w.bottom);
                if inside {
                    return Placement { monitor: i, dpi: m.dpi, x: at.x, y: at.y, width, max_height, max_lines, new_remembered: None };
                }
            }
            // WIN-07: the remembered place is no longer fully visible.
            primary_fallback(monitors)
        }
    }
}

/// Centred in the primary monitor's work area, and remembered from now on (WIN-07).
fn primary_fallback(monitors: &[MonitorInfo]) -> Placement {
    let p = primary_index(monitors);
    let mut placed = centred(p, &monitors[p]);
    placed.new_remembered = Some(PointPx { x: placed.x, y: placed.y });
    placed
}

/// Where a dragged window may stop: moved the least distance so that, at its maximum height, it lies inside
/// the work area of the monitor nearest to it (REQ-11 with REQ-12). `monitor` is that monitor's index.
pub fn clamp_drag(top_left: PointPx, monitor: usize, monitors: &[MonitorInfo]) -> PointPx {
    let m = &monitors[monitor.min(monitors.len() - 1)];
    let (width, max_height, _) = size_on(m);
    PointPx {
        x: top_left.x.clamp(m.work.left, m.work.right - width),
        y: top_left.y.clamp(m.work.top, m.work.bottom - max_height),
    }
}

/// The placement after a drag ends on `monitor` (WIN-03): sized for that monitor, moved inside its work area.
pub fn dragged(top_left: PointPx, monitor: usize, monitors: &[MonitorInfo]) -> Placement {
    let index = monitor.min(monitors.len() - 1);
    let m = &monitors[index];
    let at = clamp_drag(top_left, index, monitors);
    let (width, max_height, max_lines) = size_on(m);
    Placement { monitor: index, dpi: m.dpi, x: at.x, y: at.y, width, max_height, max_lines, new_remembered: None }
}

/// The height of a window at this placement that shows `lines` result lines: at least one line, so a status
/// text always has room, and never taller than the placement allows. Drawing and hit testing both use the
/// slots below, so what is drawn and what is clickable agree.
pub fn window_height(p: &Placement, lines: usize) -> i32 {
    let n = u32::try_from(lines).unwrap_or(u32::MAX).clamp(1, p.max_lines.max(1));
    p.dpi.px(INPUT_HEIGHT_DIP + n * LINE_HEIGHT_DIP).min(p.max_height)
}

/// The top and bottom pixel, inside the window, of the `slot`-th visible result line.
pub fn slot_rect(p: &Placement, slot: usize) -> (i32, i32) {
    let k = u32::try_from(slot).unwrap_or(u32::MAX).min(MAX_LINES);
    (p.dpi.px(INPUT_HEIGHT_DIP + k * LINE_HEIGHT_DIP), p.dpi.px(INPUT_HEIGHT_DIP + (k + 1) * LINE_HEIGHT_DIP))
}

/// The visible result line under a pixel row inside the window; `None` over the input row or below the
/// last line the placement allows.
pub fn slot_at(p: &Placement, y: i32) -> Option<usize> {
    (0..p.max_lines as usize).find(|&k| {
        let (top, bottom) = slot_rect(p, k);
        y >= top && y < bottom
    })
}
