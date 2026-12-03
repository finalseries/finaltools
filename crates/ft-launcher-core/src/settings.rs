//! The settings this module needs (REQ-60). 04-preferences edits them; changes apply without a restart.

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

/// REQ-08.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum InputRetention {
    Immediately,
    After { seconds: u32 },
    Never,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub hotkey: Hotkey,
    pub summon_position: SummonPosition,
    pub input_retention: InputRetention,
    pub search_local_apps: bool,
    pub show_recents: bool,
    pub pinned_limit: u16,
    pub recents_limit: u16,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            hotkey: Hotkey::DEFAULT,
            summon_position: SummonPosition::PointerMonitor,
            input_retention: InputRetention::After { seconds: 30 },
            search_local_apps: true,
            show_recents: true,
            pinned_limit: 10,
            recents_limit: 10,
        }
    }
}
