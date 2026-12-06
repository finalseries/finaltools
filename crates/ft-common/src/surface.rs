//! The one top-level window of FinalTools and its two modes: hidden, the launcher (01's input window) or the
//! history (02's history window), and the origin window, the one the focus goes back to.
//!
//! The window is never in both modes (02's REQ-255): it is one window, and a hotkey for the mode not shown is
//! one step here: the shown mode's session is told to hide without giving the focus back, the other session
//! is summoned and shows the window again, laid out and moved for its own size, and the window itself is not
//! hidden in between. The origin is taken when the window leaves `Hidden`: the foreground window at that
//! instant, unless it belongs to FinalTools or there is none; it is kept across a switch of mode, so it is
//! always the window in front before the first summon of a chain of switches (02's REQ-287, CP-15, CW-06),
//! and it is cleared at hide.
//!
//! The summon gate (01's WIN-10, 02's WIN-204) decides three cases the same way ([`gate_heeded`]): a summon from
//! hidden, a switch to the other mode, and the hotkey of the shown mode pressed while the window has no keyboard
//! focus. Refused, nothing is shown, switched, hidden or brought to the front, and the origin stays (02's REQ-255,
//! CW-14; the mirror case, the history shown and the launcher's hotkey refused, and the refused re-focus in both
//! modes are the code owner's rulings of 2026-12-06). The hotkey of the shown mode with the focus is a hide, which
//! the gate never stops.
//!
//! The hotkey of the shown history mode, pressed while the window has no keyboard focus, brings it back to the
//! front without a new summon, and the origin becomes the window in front at that press, or none when that is a
//! window of FinalTools or there is none (02's REQ-248, REQ-287, CW-12, CW-13). The launcher keeps 01's rule
//! there: another program's window in front becomes the origin, a window of FinalTools keeps it.
//!
//! Each session (the launcher's, the history's) still decides on its own keys, its hotkey's toggle and its
//! hides; the platform tells this machine what each session did (`Shown`, `Hidden`) and carries out what this
//! machine answers. Events in, effects out; no operating-system call. `W` is the platform's window handle.

/// The two modes of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mode {
    Launcher,
    History,
}

impl Mode {
    pub fn other(self) -> Mode {
        match self {
            Mode::Launcher => Mode::History,
            Mode::History => Mode::Launcher,
        }
    }
}

/// The foreground window at an instant, as the platform found it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Foreground<W> {
    /// No window was in the foreground.
    None,
    /// A window of FinalTools: never an origin (REQ-287).
    Ours(W),
    /// Another program's window.
    Other(W),
}

/// What a session is told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    /// Its hotkey, as it was pressed: the session hides when shown and focused, and summons otherwise.
    Hotkey { focused: bool },
    /// Summon now, whatever it shows (a second start, or the other half of a switch). The session shows the
    /// window.
    Summon,
    /// The other mode takes the window: hide without giving the focus back (REQ-255).
    Replaced,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event<W> {
    /// The hotkey of `mode` was pressed. `focused`: the window is shown and has the keyboard focus.
    /// `allowed`: the summon gate's answer now (01's WIN-10, 02's WIN-204); heeded where [`gate_heeded`] says.
    Hotkey { mode: Mode, focused: bool, allowed: bool },
    /// Summon `mode` without a toggle and without asking the gate: the program was started again (01's REQ-07).
    Summon { mode: Mode },
    /// The session of `mode` shows the window, or brings the window it shows back to the front (02's REQ-248);
    /// `foreground` is the foreground window just before it is brought to the front.
    Shown { mode: Mode, foreground: Foreground<W> },
    /// The session of `mode` hides the window; `restore`: it asks for the focus to go back to the origin.
    Hidden { mode: Mode, restore: bool },
    /// The platform has carried out every effect of the last `Hotkey` or `Summon`.
    StepEnded,
}

/// How the window is hidden.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hide<W> {
    /// Give the foreground to the origin, when there is one, then hide (01's REQ-02; 02's REQ-251, REQ-253,
    /// REQ-279, REQ-287).
    Restore(Option<W>),
    /// Hide and let another program take the foreground: an entry is being opened, or the user went elsewhere
    /// (01's REQ-03, REQ-77; 02's REQ-252).
    Release,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect<W> {
    /// Hand `input` to the session of `mode`.
    Deliver { mode: Mode, input: Input },
    /// The summon gate refused this press: nothing is shown, switched, hidden or brought to the front.
    Refused { mode: Mode },
    /// Hide the window.
    Hide(Hide<W>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Surface<W> {
    shown: Option<Mode>,
    origin: Option<W>,
    /// A switch is under way to this mode: the shown mode's session was told it is replaced, this one to summon.
    switching: Option<Mode>,
}

impl<W> Default for Surface<W> {
    fn default() -> Self {
        Surface { shown: None, origin: None, switching: None }
    }
}

impl<W: Copy + PartialEq> Surface<W> {
    pub fn new() -> Self {
        Self::default()
    }

    /// The mode the window shows; `None` while hidden.
    pub fn shown(&self) -> Option<Mode> {
        self.shown
    }

    /// The window the focus goes back to; `None` while hidden, or when the summon found no window of another
    /// program in front.
    pub fn origin(&self) -> Option<W> {
        self.origin
    }

    pub fn handle(&mut self, event: Event<W>) -> Vec<Effect<W>> {
        let mut out = Vec::new();
        match event {
            Event::Hotkey { mode, focused, allowed } => match self.shown {
                _ if !allowed && gate_heeded(self.shown, mode, focused) => out.push(Effect::Refused { mode }),
                Some(shown) if shown != mode => self.switch(shown, mode, &mut out),
                _ => out.push(Effect::Deliver { mode, input: Input::Hotkey { focused } }),
            },
            Event::Summon { mode } => match self.shown {
                Some(shown) if shown != mode => self.switch(shown, mode, &mut out),
                _ => out.push(Effect::Deliver { mode, input: Input::Summon }),
            },
            Event::Shown { mode, foreground } => {
                if self.switching == Some(mode) {
                    // The second half of a switch: the origin stays (REQ-287).
                    self.switching = None;
                } else {
                    match self.shown {
                        None => self.origin = origin_of(foreground),
                        // Summoned again while shown, without the focus.
                        Some(shown) if shown == mode => self.origin = origin_again(mode, foreground, self.origin),
                        // The other session showed without a switch: it takes the window, the shown one is told so.
                        Some(shown) => out.push(Effect::Deliver { mode: shown, input: Input::Replaced }),
                    }
                }
                self.shown = Some(mode);
            }
            Event::Hidden { mode, restore } => {
                // During a switch the replaced session hides; the window stays (REQ-255). A hide from a session
                // that does not show the window changes nothing.
                if self.switching.is_none() && self.shown == Some(mode) {
                    out.push(Effect::Hide(if restore { Hide::Restore(self.origin) } else { Hide::Release }));
                    self.shown = None;
                    self.origin = None;
                }
            }
            Event::StepEnded => {
                if self.switching.take().is_some() {
                    // The mode switched to did not show: no session shows the window any more, so it is hidden
                    // and the focus goes back where the chain began.
                    out.push(Effect::Hide(Hide::Restore(self.origin)));
                    self.shown = None;
                    self.origin = None;
                }
            }
        }
        out
    }

    /// One step from `from` to `to`: `from` hides without giving the focus back, `to` is summoned.
    fn switch(&mut self, from: Mode, to: Mode, out: &mut Vec<Effect<W>>) {
        self.switching = Some(to);
        out.push(Effect::Deliver { mode: from, input: Input::Replaced });
        out.push(Effect::Deliver { mode: to, input: Input::Summon });
    }
}

/// Whether the summon gate's answer counts for a press of `mode`'s hotkey while the window shows `shown`.
pub fn gate_heeded(shown: Option<Mode>, mode: Mode, focused: bool) -> bool {
    match shown {
        // A summon (01's WIN-10, 02's WIN-204).
        None => true,
        // A switch: refused, the shown mode stays as it is (02's REQ-255, WIN-204, CW-14; from the history to the
        // launcher, the code owner's ruling of 2026-12-06).
        Some(shown) if shown != mode => true,
        // The shown mode's own hotkey with the focus: a hide, never gated.
        Some(_) if focused => false,
        // The shown mode's own hotkey without the focus, a re-focus (02's REQ-248; 01's summon again): refused, the
        // window stays as it is and is not brought to the front (the code owner's ruling of 2026-12-06, both modes).
        Some(_) => true,
    }
}

/// The origin a summon from hidden takes: another program's window in front, or none.
fn origin_of<W>(foreground: Foreground<W>) -> Option<W> {
    match foreground {
        Foreground::None | Foreground::Ours(_) => None,
        Foreground::Other(w) => Some(w),
    }
}

/// The origin after `mode`, shown, is summoned again without the focus. The history takes the window in front
/// now, or none when that is a window of FinalTools or there is none (02's REQ-248, REQ-287, CW-12, CW-13). The
/// launcher keeps 01's rule (REQ-02): another program's window becomes the origin, a window of FinalTools keeps
/// `kept`, and with no window in front there is none.
fn origin_again<W>(mode: Mode, foreground: Foreground<W>, kept: Option<W>) -> Option<W> {
    match (mode, &foreground) {
        (Mode::Launcher, Foreground::Ours(_)) => kept,
        _ => origin_of(foreground),
    }
}
