//! What summons a window: its hotkey, where it appears, and whether a press may summon it now.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    /// Windows virtual-key code.
    pub virtual_key: u16,
}

impl Hotkey {
    /// The declared default, Alt+Space (REQ-06).
    pub const DEFAULT: Hotkey = Hotkey { ctrl: false, alt: true, shift: false, win: false, virtual_key: 0x20 };
}

/// REQ-10.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SummonPosition {
    PointerMonitor,
    PrimaryMonitor,
    ForegroundWindowMonitor,
    Remembered,
}

/// Asked before a hotkey press summons the window (WIN-10). 04-preferences supplies the do-not-disturb
/// rule; until then every press is allowed.
pub trait SummonGate {
    fn allows_summon(&self) -> bool;
}
