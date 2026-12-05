//! Where the history window appears and how it is laid out (REQ-257, REQ-259 to REQ-263, WIN-201 to WIN-203):
//! pure geometry in physical pixels over the monitors the platform reports.
//!
//! The window is 760 × 480 logical units (plan 1.6): an input row with the four filter chips, 9 rows of 44, a
//! status line, and the preview pane to the right of the list. Placement is 01's (`ft_common::placement`) with
//! this size, so every rule of WIN-01 to WIN-09 applies unchanged (WIN-201). On a work area narrower than the
//! window the preview pane is dropped and the list takes the width; on a shorter one the list shows fewer rows
//! (WIN-203).

use ft_common::placement::{self as shared, Dpi, MonitorInfo, PlaceInput, Placement, PointPx, RectPx, SurfaceSpec};
use ft_common::summon::SummonPosition;

/// W, the history window's logical width.
pub const WIDTH_DIP: u32 = 760;
pub const INPUT_ROW_DIP: u32 = 56;
pub const STATUS_DIP: u32 = 28;
pub const ROW_DIP: u32 = 44;
pub const MAX_ROWS: u32 = 9;
/// The list's width when the preview pane is shown; the pane takes the rest.
pub const LIST_DIP: u32 = 412;
/// A filter chip, four of them at the right end of the input row.
pub const CHIP_DIP: u32 = 56;
/// The box a row's thumbnail is fitted into (REQ-261).
pub const THUMB_BOX_DIP: (u32, u32) = (64, 36);
/// A kept thumbnail's longest side, in pixels (plan 1.3).
pub const THUMB_MAX_PX: u32 = 256;
/// The margin inside the preview pane.
pub const PREVIEW_PAD_DIP: u32 = 8;

/// The history window's size: the input row and the status line are its fixed part, then up to 9 rows; 480
/// logical units in all.
pub const SURFACE: SurfaceSpec =
    SurfaceSpec { width_dip: WIDTH_DIP, input_height_dip: INPUT_ROW_DIP + STATUS_DIP, line_height_dip: ROW_DIP, max_lines: MAX_ROWS };

/// `monitors` is never empty.
pub fn place(mode: SummonPosition, input: PlaceInput, remembered: Option<PointPx>, monitors: &[MonitorInfo]) -> Placement {
    shared::place(SURFACE, mode, input, remembered, monitors)
}

/// The placement after a drag ends on `monitor`: sized for that monitor, inside its work area (WIN-03).
pub fn dragged(top_left: PointPx, monitor: usize, monitors: &[MonitorInfo]) -> Placement {
    shared::dragged(SURFACE, top_left, monitor, monitors)
}

/// The parts of the window, in pixels relative to its top left corner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub dpi: Dpi,
    /// The whole window: the placement's width and its full height.
    pub window: RectPx,
    pub search_box: RectPx,
    /// 全部, 文本, 图片, 文件 (REQ-269).
    pub chips: [RectPx; 4],
    pub list: RectPx,
    /// Rows the list shows at once.
    pub rows: u32,
    /// `None` on a work area narrower than the window (WIN-203).
    pub preview: Option<RectPx>,
    pub status: RectPx,
}

impl Layout {
    /// The rectangle of the `slot`-th visible row.
    pub fn row(&self, slot: u32) -> RectPx {
        let h = self.dpi.px(ROW_DIP);
        let top = self.list.top + self.dpi.px(slot * ROW_DIP);
        RectPx { left: self.list.left, top, right: self.list.right, bottom: top + h }
    }

    /// The visible row under a pixel of the window, if any.
    pub fn row_at(&self, x: i32, y: i32) -> Option<u32> {
        (0..self.rows).find(|&k| {
            let r = self.row(k);
            x >= r.left && x < r.right && y >= r.top && y < r.bottom
        })
    }

    /// The filter chip under a pixel of the window, if any.
    pub fn chip_at(&self, x: i32, y: i32) -> Option<usize> {
        self.chips.iter().position(|r| x >= r.left && x < r.right && y >= r.top && y < r.bottom)
    }

    /// The size, in pixels, at which a picture of `width` × `height` pixels is drawn in the preview pane: as large
    /// as the pane allows with its aspect kept, never larger than the picture (REQ-263). `None` without a pane.
    pub fn preview_size(&self, width: u32, height: u32) -> Option<(u32, u32)> {
        let p = self.preview?;
        let pad = self.dpi.px(PREVIEW_PAD_DIP);
        let w = (p.width() - 2 * pad).max(1) as u32;
        let h = (p.height() - 2 * pad).max(1) as u32;
        Some(fit(width, height, w, h))
    }

    /// The size, in pixels, at which a row's thumbnail of a picture of `width` × `height` pixels is drawn
    /// (REQ-261).
    pub fn thumbnail_size(&self, width: u32, height: u32) -> (u32, u32) {
        let (bw, bh) = THUMB_BOX_DIP;
        fit(width, height, self.dpi.px(bw) as u32, self.dpi.px(bh) as u32)
    }
}

/// The parts of the window at this placement. The window keeps its full height whatever the list holds.
pub fn layout(p: &Placement) -> Layout {
    let dpi = p.dpi;
    let width = p.width;
    let height = p.max_height;
    let input = dpi.px(INPUT_ROW_DIP).min(height);
    let status_h = dpi.px(STATUS_DIP).min(height - input);
    let status = RectPx { left: 0, top: height - status_h, right: width, bottom: height };
    // The preview pane only when the window has its full width (WIN-203).
    let with_preview = width >= dpi.px(WIDTH_DIP);
    let list_right = if with_preview { dpi.px(LIST_DIP) } else { width };
    let list = RectPx { left: 0, top: input, right: list_right, bottom: status.top };
    let preview = with_preview.then_some(RectPx { left: list_right, top: input, right: width, bottom: status.top });
    let chip = dpi.px(CHIP_DIP);
    let chips_left = (width - 4 * chip).max(0);
    let chips = [0, 1, 2, 3].map(|i| RectPx {
        left: (chips_left + i * chip).min(width),
        top: 0,
        right: (chips_left + (i + 1) * chip).min(width),
        bottom: input,
    });
    let search_box = RectPx { left: 0, top: 0, right: chips_left, bottom: input };
    Layout {
        dpi,
        window: RectPx { left: 0, top: 0, right: width, bottom: height },
        search_box,
        chips,
        rows: p.max_lines,
        list,
        preview,
        status,
    }
}

/// `width` × `height` scaled to fit `box_w` × `box_h` with its aspect kept, never enlarged, at least one pixel
/// each way.
pub fn fit(width: u32, height: u32, box_w: u32, box_h: u32) -> (u32, u32) {
    let (w, h) = (u64::from(width.max(1)), u64::from(height.max(1)));
    let (bw, bh) = (u64::from(box_w.max(1)), u64::from(box_h.max(1)));
    if w <= bw && h <= bh {
        return (w as u32, h as u32);
    }
    // The tighter of the two ratios, rounded down so the result never leaves the box.
    if w * bh >= h * bw {
        (bw as u32, ((h * bw) / w).max(1) as u32)
    } else {
        (((w * bh) / h).max(1) as u32, bh as u32)
    }
}

/// The size of the thumbnail kept for a picture: at most [`THUMB_MAX_PX`] on its longest side, aspect kept,
/// never enlarged (plan 1.3).
pub fn kept_thumbnail(width: u32, height: u32) -> (u32, u32) {
    fit(width, height, THUMB_MAX_PX, THUMB_MAX_PX)
}
