//! Where the launcher window appears: the shared placement with the launcher's size.

use ft_common::placement as shared;
pub use ft_common::placement::{
    primary_index, slot_at, slot_rect, window_height, Dpi, MonitorInfo, PlaceInput, Placement, PointPx, RectPx, SurfaceSpec,
};

use crate::settings::SummonPosition;

/// The launcher window's size, kept in `ft_common` so other modules place against the same value.
pub use ft_common::placement::LAUNCHER_SURFACE as SURFACE;

/// W, the window's logical width.
pub const WIDTH_DIP: u32 = SURFACE.width_dip;
pub const INPUT_HEIGHT_DIP: u32 = SURFACE.input_height_dip;
pub const LINE_HEIGHT_DIP: u32 = SURFACE.line_height_dip;
/// Lines of results, headers included, that the window shows at most.
pub const MAX_LINES: u32 = SURFACE.max_lines;

/// `monitors` is never empty.
pub fn place(mode: SummonPosition, input: PlaceInput, remembered: Option<PointPx>, monitors: &[MonitorInfo]) -> Placement {
    shared::place(SURFACE, mode, input, remembered, monitors)
}

/// The placement after a drag ends on `monitor` (WIN-03): sized for that monitor, moved inside its work area.
pub fn dragged(top_left: PointPx, monitor: usize, monitors: &[MonitorInfo]) -> Placement {
    shared::dragged(SURFACE, top_left, monitor, monitors)
}
