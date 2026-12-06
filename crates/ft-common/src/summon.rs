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

/// The program's two hotkeys: the launcher's (01's REQ-05) and the history's (02's REQ-249), which must differ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hotkeys {
    launcher: Hotkey,
    history: Hotkey,
}

/// A change refused because the two hotkeys would be equal (REQ-249); the earlier value stays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EqualHotkeys(pub Hotkey);

impl Hotkeys {
    /// The two hotkeys as the settings give them at start, even when they are equal.
    pub fn new(launcher: Hotkey, history: Hotkey) -> Hotkeys {
        Hotkeys { launcher, history }
    }

    pub fn launcher(&self) -> Hotkey {
        self.launcher
    }

    pub fn history(&self) -> Hotkey {
        self.history
    }

    /// The history hotkey to register: none while it equals the launcher's, which then keeps its own (the code
    /// owner's ruling of 2026-12-06 for the settings found at start); the user is told to change it.
    pub fn history_registered(&self) -> Option<Hotkey> {
        (self.history != self.launcher).then_some(self.history)
    }

    /// A new launcher hotkey; refused when it equals the history's (REQ-249, plan section 3).
    pub fn set_launcher(&mut self, hotkey: Hotkey) -> Result<(), EqualHotkeys> {
        if hotkey != self.launcher && hotkey == self.history {
            return Err(EqualHotkeys(hotkey));
        }
        self.launcher = hotkey;
        Ok(())
    }

    /// A new history hotkey; refused when it equals the launcher's.
    pub fn set_history(&mut self, hotkey: Hotkey) -> Result<(), EqualHotkeys> {
        if hotkey != self.history && hotkey == self.launcher {
            return Err(EqualHotkeys(hotkey));
        }
        self.history = hotkey;
        Ok(())
    }
}
