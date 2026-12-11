//! The rules of the small tools that need no operating-system call (REQ-334, REQ-336, REQ-337): what window info
//! shows, how screenshot reads the system's answers, and the colour picker's pixels, lens and input.

use std::fmt;

use crate::action::Failure;

/// A rectangle in physical pixels of the virtual screen: the primary monitor's top-left is (0, 0), and a monitor
/// left of it or above it has negative coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// A colour as the screen capture holds it: 8 bits each of red, green and blue. Its `Debug` shows no value: a screen
/// pixel never reaches a log.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    /// `#RRGGBB`, upper-case hexadecimal, no alpha (REQ-337).
    pub fn hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.0, self.1, self.2)
    }
}

impl fmt::Debug for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Rgb(..)")
    }
}

impl Area {
    pub fn width(&self) -> i32 {
        self.right - self.left
    }
    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }
    fn holds(&self, x: i32, y: i32) -> bool {
        (self.left..self.right).contains(&x) && (self.top..self.bottom).contains(&y)
    }
}

/// The pixel at physical (x, y) of a top-down 32-bit BGRX capture of `area`; `None` outside it or past the bits.
pub fn pixel_at(bits: &[u8], area: Area, x: i32, y: i32) -> Option<Rgb> {
    if !area.holds(x, y) {
        return None;
    }
    let at = (usize::try_from(y - area.top).ok()? * usize::try_from(area.width()).ok()? + usize::try_from(x - area.left).ok()?) * 4;
    let px = bits.get(at..at + 3)?;
    Some(Rgb(px[2], px[1], px[0]))
}

/// The lens box, `w` by `h`, for a pointer at (x, y) on monitor `m`: below and right of the pointer by `gap`, flipped
/// to the left or above at `m`'s right or bottom edge, then kept inside `m` (its top-left edge wins on a monitor
/// smaller than the lens).
pub fn lens_at(x: i32, y: i32, m: Area, w: i32, h: i32, gap: i32) -> Area {
    let place = |at: i32, low: i32, high: i32, size: i32| {
        let after = at + gap;
        let start = if after + size > high { at - gap - size } else { after };
        start.min(high - size).max(low)
    };
    let left = place(x, m.left, m.right, w);
    let top = place(y, m.top, m.bottom, h);
    Area { left, top, right: left + w, bottom: top + h }
}

/// The `n` by `n` block of physical pixels centred on (x, y), cut to monitor `m`, and where that part goes in a lens
/// of `n * zoom` by `n * zoom` (lens coordinates, top-left (0, 0)). `None` when nothing of the block is on `m`;
/// the lens shows no picture where the block left `m`.
pub fn lens_source(x: i32, y: i32, m: Area, n: i32, zoom: i32) -> Option<(Area, Area)> {
    let (left, top) = (x - n / 2, y - n / 2);
    let src = Area { left: left.max(m.left), top: top.max(m.top), right: (left + n).min(m.right), bottom: (top + n).min(m.bottom) };
    if src.left >= src.right || src.top >= src.bottom {
        return None;
    }
    let dest = Area {
        left: (src.left - left) * zoom,
        top: (src.top - top) * zoom,
        right: (src.right - left) * zoom,
        bottom: (src.bottom - top) * zoom,
    };
    Some((src, dest))
}

/// Whether the picker may start: the thread is Per-Monitor v2 aware, so every coordinate is a physical pixel, and
/// every monitor was read. Either false refuses the pick, since a value could come from the wrong place.
pub fn may_pick(per_monitor_v2: bool, monitors_complete: bool) -> bool {
    per_monitor_v2 && monitors_complete
}

/// The input the picker reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum In {
    /// A left press, with its message time.
    LeftDown(u32),
    LeftUp,
    RightUp,
    /// An Esc key-down, a repeat included.
    Escape,
    /// Anything else: other keys, key-ups, the wheel, middle and X buttons, a right press.
    Other,
}

/// What the picker does with one input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Nothing,
    /// Pick the pixel under the release.
    Pick,
    Cancel,
}

/// The picker's input rule: one flag, no waiting. A left press arms unless its time is not after `guard_until` (the
/// run's input time plus the double-click time), so a press of a double-click on the row is ignored with its
/// release. A left release picks when armed. A right release or an Esc key-down cancels. Everything else does
/// nothing. Message times wrap, so the comparison is wrap-safe.
pub fn on_input(armed: &mut bool, guard_until: u32, e: In) -> Step {
    match e {
        In::LeftDown(time) => {
            *armed = (time.wrapping_sub(guard_until) as i32) > 0;
            Step::Nothing
        }
        In::LeftUp if std::mem::take(armed) => Step::Pick,
        In::LeftUp | In::Other => Step::Nothing,
        In::RightUp | In::Escape => Step::Cancel,
    }
}

/// What window info read of the window in front at summon. `None` is "could not be read". Its `Debug` says which
/// were read, never a value: a title or a path is the user's.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct WindowFacts {
    pub title: Option<String>,
    /// The visible frame, without the invisible resize borders; `None` for a minimised window.
    pub frame: Option<Area>,
    pub pid: Option<u32>,
    /// The program file's full path.
    pub program: Option<String>,
}

/// What every value that could not be read shows (REQ-334: one placeholder for all).
pub const PLACEHOLDER: &str = "（无法读取）";

impl fmt::Debug for WindowFacts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WindowFacts")
            .field("title", &self.title.is_some())
            .field("frame", &self.frame.is_some())
            .field("pid", &self.pid.is_some())
            .field("program", &self.program.is_some())
            .finish()
    }
}

impl WindowFacts {
    /// The seven lines in REQ-334's order, each its label and its value or [`PLACEHOLDER`]. Position and size are
    /// physical pixels, as the labels say (spec 4: the unit is stated and kept). An empty title, or a program path
    /// with no file name, shows the placeholder too.
    pub fn lines(&self) -> [(&'static str, String); 7] {
        let or_placeholder = |v: Option<String>| v.filter(|v| !v.is_empty()).unwrap_or_else(|| PLACEHOLDER.to_string());
        let frame = |f: fn(&Area) -> String| or_placeholder(self.frame.as_ref().map(f));
        let program = self.program.as_deref().filter(|p| !p.is_empty());
        let name = program.and_then(|p| p.rsplit(['\\', '/']).next()).map(str::to_string);
        [
            ("标题", or_placeholder(self.title.clone())),
            ("左上角坐标（物理像素）", frame(|a| format!("{}, {}", a.left, a.top))),
            ("宽（物理像素）", frame(|a| (a.right - a.left).to_string())),
            ("高（物理像素）", frame(|a| (a.bottom - a.top).to_string())),
            ("进程编号", or_placeholder(self.pid.map(|p| p.to_string()))),
            ("程序名称", or_placeholder(name)),
            ("程序所在位置", or_placeholder(program.map(str::to_string))),
        ]
    }
}

/// The error that says no program handles an address: `ERROR_NO_ASSOCIATION`.
pub const ERROR_NO_ASSOCIATION: u32 = 1155;
/// The shell's own code for the same: `SE_ERR_NOASSOC`.
pub const SE_ERR_NOASSOC: u32 = 31;

/// Why the snipping tool's address was refused, from the system's last error and the shell's own code: no handler
/// for it is [`Failure::NotInstalled`] (the tool is missing or broken; "no association" alone does not prove which),
/// anything else [`Failure::Refused`].
pub fn snip_failure(last_error: Option<u32>, inst_app: Option<u32>) -> Failure {
    if last_error == Some(ERROR_NO_ASSOCIATION) || inst_app == Some(SE_ERR_NOASSOC) {
        Failure::NotInstalled
    } else {
        Failure::Refused
    }
}

/// Whether policy switches the snipping tool off: `DisableSnippingTool` is 1 for the user or for the machine (Policy
/// CSP ADMX_TabletShell). A missing or other value leaves it on.
pub fn snip_policy_off(user: Option<u32>, machine: Option<u32>) -> bool {
    user == Some(1) || machine == Some(1)
}
