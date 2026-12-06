//! The surface state machine (02's plan 1.6, rows "Never both shown" and "Origin window"): one test per
//! transition and per rule of those rows, named by the requirement or vector whose logic it is, and a run of
//! generated sequences from a fixed seed through two stand-in sessions.

use ft_common::surface::{Effect, Event, Foreground, Hide, Input, Mode, Surface};

/// Window handles: below 10 a window of FinalTools, from 10 on another program's.
type W = u32;
const OURS: W = 1;
const EDITOR: W = 10;
const EDITOR_2: W = 11;

fn ours(w: W) -> bool {
    w < 10
}

fn deliver(mode: Mode, input: Input) -> Effect<W> {
    Effect::Deliver { mode, input }
}

fn hotkey(mode: Mode, focused: bool) -> Event<W> {
    Event::Hotkey { mode, focused, allowed: true }
}

fn shown(mode: Mode, w: W) -> Event<W> {
    Event::Shown { mode, foreground: if ours(w) { Foreground::Ours(w) } else { Foreground::Other(w) } }
}

/// A surface showing `mode`, summoned while `w` was in front.
fn showing(mode: Mode, w: W) -> Surface<W> {
    let mut s = Surface::new();
    assert_eq!(s.handle(hotkey(mode, false)), vec![deliver(mode, Input::Hotkey { focused: false })]);
    assert_eq!(s.handle(shown(mode, w)), vec![]);
    assert_eq!(s.handle(Event::StepEnded), vec![]);
    s
}

/// The switch to `to` as the platform carries it out: the replaced session hides without giving the focus back,
/// the other one shows while `fg` is in front. Returns every effect after the hotkey's.
fn switch_to(s: &mut Surface<W>, to: Mode, fg: W) -> Vec<Effect<W>> {
    let from = to.other();
    assert_eq!(s.handle(hotkey(to, true)), vec![deliver(from, Input::Replaced), deliver(to, Input::Summon)]);
    let mut out = s.handle(Event::Hidden { mode: from, restore: false });
    out.extend(s.handle(shown(to, fg)));
    out.extend(s.handle(Event::StepEnded));
    out
}

// ---- Origin window (REQ-287) --------------------------------------------------------------------------------

#[test]
fn req_287_the_origin_is_the_window_in_front_when_the_surface_leaves_hidden() {
    for mode in [Mode::Launcher, Mode::History] {
        let s = showing(mode, EDITOR);
        assert_eq!((s.shown(), s.origin()), (Some(mode), Some(EDITOR)));
    }
}

#[test]
fn req_287_a_window_of_finaltools_is_never_the_origin() {
    for mode in [Mode::Launcher, Mode::History] {
        let s = showing(mode, OURS);
        assert_eq!((s.shown(), s.origin()), (Some(mode), None));
    }
}

#[test]
fn req_287_no_window_in_front_means_no_origin() {
    let mut s = Surface::<W>::new();
    s.handle(hotkey(Mode::History, false));
    s.handle(Event::Shown { mode: Mode::History, foreground: Foreground::None });
    assert_eq!((s.shown(), s.origin()), (Some(Mode::History), None));
    // A hide that gives the focus back has nowhere to give it (REQ-282's case).
    assert_eq!(s.handle(Event::Hidden { mode: Mode::History, restore: true }), vec![Effect::Hide(Hide::Restore(None))]);
}

#[test]
fn req_287_the_origin_is_cleared_at_hide() {
    let mut s = showing(Mode::Launcher, EDITOR);
    s.handle(Event::Hidden { mode: Mode::Launcher, restore: true });
    assert_eq!((s.shown(), s.origin()), (None, None));
    // The next summon finds only a window of FinalTools in front: no origin, not the earlier one.
    s.handle(hotkey(Mode::Launcher, false));
    s.handle(shown(Mode::Launcher, OURS));
    assert_eq!(s.origin(), None);
    assert_eq!(s.handle(Event::Hidden { mode: Mode::Launcher, restore: true }), vec![Effect::Hide(Hide::Restore(None))]);
}

#[test]
fn req_287_a_hide_that_gives_the_focus_back_gives_it_to_the_origin() {
    // 01's REQ-02, 02's REQ-251 and REQ-253: the hotkey again, or Esc on an empty box.
    for mode in [Mode::Launcher, Mode::History] {
        let mut s = showing(mode, EDITOR);
        assert_eq!(s.handle(Event::Hidden { mode, restore: true }), vec![Effect::Hide(Hide::Restore(Some(EDITOR)))]);
        assert_eq!(s.shown(), None);
    }
}

#[test]
fn req_287_a_hide_for_a_launch_or_a_click_elsewhere_lets_another_window_take_the_foreground() {
    // 01's REQ-03 and REQ-77, 02's REQ-252.
    for mode in [Mode::Launcher, Mode::History] {
        let mut s = showing(mode, EDITOR);
        assert_eq!(s.handle(Event::Hidden { mode, restore: false }), vec![Effect::Hide(Hide::Release)]);
        assert_eq!((s.shown(), s.origin()), (None, None));
    }
}

#[test]
fn req_287_the_origin_is_kept_across_every_switch_of_a_chain() {
    // History, then the launcher, then the history again: the origin is the window in front before the first.
    let mut s = showing(Mode::History, EDITOR);
    assert_eq!(switch_to(&mut s, Mode::Launcher, OURS), vec![]);
    assert_eq!((s.shown(), s.origin()), (Some(Mode::Launcher), Some(EDITOR)));
    // Even with another program's window reported in front during the switch.
    assert_eq!(switch_to(&mut s, Mode::History, EDITOR_2), vec![]);
    assert_eq!((s.shown(), s.origin()), (Some(Mode::History), Some(EDITOR)));
}

#[test]
fn req_02_summoned_again_while_shown_takes_the_window_now_in_front() {
    // The launcher as 01 built it: a summon of the mode already shown, without the focus (the hotkey, or a second
    // start), takes another program's window in front as the one to go back to, and keeps the origin when a
    // window of FinalTools is in front.
    let mut s = showing(Mode::Launcher, EDITOR);
    assert_eq!(s.handle(hotkey(Mode::Launcher, false)), vec![deliver(Mode::Launcher, Input::Hotkey { focused: false })]);
    s.handle(shown(Mode::Launcher, EDITOR_2));
    assert_eq!(s.origin(), Some(EDITOR_2));
    assert_eq!(s.handle(Event::Summon { mode: Mode::Launcher }), vec![deliver(Mode::Launcher, Input::Summon)]);
    s.handle(shown(Mode::Launcher, OURS));
    assert_eq!(s.origin(), Some(EDITOR_2));
    s.handle(Event::Shown { mode: Mode::Launcher, foreground: Foreground::None });
    assert_eq!(s.origin(), None);
}

// ---- Never both shown (REQ-255) -----------------------------------------------------------------------------

#[test]
fn req_255_the_hotkey_of_the_other_mode_replaces_the_shown_one_in_one_step() {
    for from in [Mode::Launcher, Mode::History] {
        let to = from.other();
        let mut s = showing(from, EDITOR);
        // The shown session first, told to hide without giving the focus back; then the other one, summoned.
        assert_eq!(s.handle(hotkey(to, true)), vec![deliver(from, Input::Replaced), deliver(to, Input::Summon)]);
        // Its hide is part of the step: the window is not hidden and the focus is not handed on.
        assert_eq!(s.handle(Event::Hidden { mode: from, restore: false }), vec![]);
        assert_eq!(s.handle(shown(to, OURS)), vec![]);
        assert_eq!(s.handle(Event::StepEnded), vec![]);
        assert_eq!((s.shown(), s.origin()), (Some(to), Some(EDITOR)));
    }
}

#[test]
fn req_255_the_switch_happens_whether_or_not_the_shown_mode_has_the_focus() {
    let mut s = showing(Mode::Launcher, EDITOR);
    let fx = s.handle(hotkey(Mode::History, false));
    assert_eq!(fx, vec![deliver(Mode::Launcher, Input::Replaced), deliver(Mode::History, Input::Summon)]);
}

#[test]
fn req_255_a_second_start_while_the_history_is_shown_switches_to_the_launcher() {
    let mut s = showing(Mode::History, EDITOR);
    let fx = s.handle(Event::Summon { mode: Mode::Launcher });
    assert_eq!(fx, vec![deliver(Mode::History, Input::Replaced), deliver(Mode::Launcher, Input::Summon)]);
    s.handle(Event::Hidden { mode: Mode::History, restore: false });
    s.handle(shown(Mode::Launcher, EDITOR_2));
    assert_eq!((s.shown(), s.origin()), (Some(Mode::Launcher), Some(EDITOR)));
}

#[test]
fn req_255_a_session_that_shows_while_the_other_is_shown_replaces_it() {
    let mut s = showing(Mode::Launcher, EDITOR);
    assert_eq!(s.handle(shown(Mode::History, EDITOR_2)), vec![deliver(Mode::Launcher, Input::Replaced)]);
    assert_eq!((s.shown(), s.origin()), (Some(Mode::History), Some(EDITOR)));
    // The replaced session's hide comes from a mode no longer shown: nothing happens.
    assert_eq!(s.handle(Event::Hidden { mode: Mode::Launcher, restore: false }), vec![]);
    assert_eq!(s.shown(), Some(Mode::History));
}

#[test]
fn req_255_a_hide_from_a_mode_not_shown_changes_nothing() {
    let mut s = Surface::<W>::new();
    assert_eq!(s.handle(Event::Hidden { mode: Mode::Launcher, restore: true }), vec![]);
    let mut s = showing(Mode::History, EDITOR);
    assert_eq!(s.handle(Event::Hidden { mode: Mode::Launcher, restore: true }), vec![]);
    assert_eq!((s.shown(), s.origin()), (Some(Mode::History), Some(EDITOR)));
}

#[test]
fn req_255_a_switch_whose_mode_does_not_show_hides_the_window_and_gives_the_focus_back() {
    let mut s = showing(Mode::Launcher, EDITOR);
    s.handle(hotkey(Mode::History, true));
    assert_eq!(s.handle(Event::Hidden { mode: Mode::Launcher, restore: false }), vec![]);
    assert_eq!(s.handle(Event::StepEnded), vec![Effect::Hide(Hide::Restore(Some(EDITOR)))]);
    assert_eq!((s.shown(), s.origin()), (None, None));
}

// ---- The hotkey of the shown mode, the gate ------------------------------------------------------------------

#[test]
fn req_251_the_hotkey_of_the_shown_mode_goes_to_its_session_as_pressed() {
    // The session decides: shown and focused hides (01's REQ-02, 02's REQ-251), otherwise it summons again.
    for mode in [Mode::Launcher, Mode::History] {
        for focused in [true, false] {
            let mut s = showing(mode, EDITOR);
            assert_eq!(s.handle(hotkey(mode, focused)), vec![deliver(mode, Input::Hotkey { focused })]);
        }
    }
}

#[test]
fn win_204_owners_ruling_2026_12_06_the_gate_is_asked_for_a_summon_a_switch_and_a_refocus_not_for_a_hide() {
    // 01's WIN-10 and 02's WIN-204: a refused press shows nothing.
    for mode in [Mode::Launcher, Mode::History] {
        let mut s = Surface::<W>::new();
        assert_eq!(s.handle(Event::Hotkey { mode, focused: false, allowed: false }), vec![Effect::Refused { mode }]);
        assert_eq!(s.shown(), None);
        // Shown and focused: the press is a hide, which the gate never stops.
        let mut s = showing(mode, EDITOR);
        assert_eq!(s.handle(Event::Hotkey { mode, focused: true, allowed: false }), vec![deliver(mode, Input::Hotkey { focused: true })]);
        // The other mode's hotkey: refused, nothing switches (02's REQ-255).
        let mut s = showing(mode, EDITOR);
        let fx = s.handle(Event::Hotkey { mode: mode.other(), focused: true, allowed: false });
        assert_eq!(fx, vec![Effect::Refused { mode: mode.other() }]);
        // Its own hotkey without the focus, a re-focus: refused too (the code owner's ruling of 2026-12-06).
        let mut s = showing(mode, EDITOR);
        assert_eq!(s.handle(Event::Hotkey { mode, focused: false, allowed: false }), vec![Effect::Refused { mode }]);
    }
    // A second start does not ask it (01's REQ-07).
    let mut s = Surface::<W>::new();
    assert_eq!(s.handle(Event::Summon { mode: Mode::Launcher }), vec![deliver(Mode::Launcher, Input::Summon)]);
}

#[test]
fn req_255_cw_14_a_refused_switch_leaves_the_input_window_as_it_is() {
    // The input window shown and focused; the history hotkey, which the do-not-disturb gate refuses (WIN-204):
    // the launcher's session is told nothing, so it keeps its text and the focus, and the origin stays.
    for focused in [true, false] {
        let mut s = showing(Mode::Launcher, EDITOR);
        let fx = s.handle(Event::Hotkey { mode: Mode::History, focused, allowed: false });
        assert_eq!(fx, vec![Effect::Refused { mode: Mode::History }]);
        assert_eq!(s.handle(Event::StepEnded), vec![]);
        assert_eq!((s.shown(), s.origin()), (Some(Mode::Launcher), Some(EDITOR)));
        // The input window is still the one shown: its own hotkey still toggles it (01's REQ-02).
        assert_eq!(s.handle(hotkey(Mode::Launcher, true)), vec![deliver(Mode::Launcher, Input::Hotkey { focused: true })]);
    }
}

#[test]
fn owners_ruling_2026_12_06_a_refused_switch_leaves_the_history_window_as_it_is() {
    // The mirror of CW-14, which the spec does not state: the history shown, the launcher's hotkey refused.
    for focused in [true, false] {
        let mut s = showing(Mode::History, EDITOR);
        let fx = s.handle(Event::Hotkey { mode: Mode::Launcher, focused, allowed: false });
        assert_eq!(fx, vec![Effect::Refused { mode: Mode::Launcher }]);
        assert_eq!(s.handle(Event::StepEnded), vec![]);
        assert_eq!((s.shown(), s.origin()), (Some(Mode::History), Some(EDITOR)));
        assert_eq!(s.handle(Event::Hidden { mode: Mode::History, restore: true }), vec![Effect::Hide(Hide::Restore(Some(EDITOR)))]);
    }
}

#[test]
fn req_255_a_refused_switch_inside_a_chain_keeps_the_chains_origin() {
    // History, launcher, then the history hotkey refused: the launcher stays, with the origin of the chain.
    let mut s = showing(Mode::History, EDITOR);
    switch_to(&mut s, Mode::Launcher, OURS);
    assert_eq!(s.handle(Event::Hotkey { mode: Mode::History, focused: true, allowed: false }), vec![Effect::Refused { mode: Mode::History }]);
    assert_eq!((s.shown(), s.origin()), (Some(Mode::Launcher), Some(EDITOR)));
}

#[test]
fn owners_ruling_2026_12_06_a_refused_refocus_leaves_the_window_where_it_is_in_both_modes() {
    // The window shown without the keyboard focus, the gate refusing (a full-screen program in front with
    // do-not-disturb), the hotkey of the mode shown: no session is told anything, so the window is not brought to
    // the front, keeps its text, and the origin stays, whatever window is in front.
    for mode in [Mode::Launcher, Mode::History] {
        let mut s = showing(mode, EDITOR);
        assert_eq!(s.handle(Event::Hotkey { mode, focused: false, allowed: false }), vec![Effect::Refused { mode }]);
        assert_eq!(s.handle(Event::StepEnded), vec![]);
        assert_eq!((s.shown(), s.origin()), (Some(mode), Some(EDITOR)));
        // Allowed again, the same press brings it back and takes the window in front as the origin.
        assert_eq!(s.handle(hotkey(mode, false)), vec![deliver(mode, Input::Hotkey { focused: false })]);
        s.handle(shown(mode, EDITOR_2));
        assert_eq!(s.origin(), Some(EDITOR_2));
    }
}

// ---- The history's hotkey without the focus (REQ-248, REQ-287) ----------------------------------------------

/// The history shown, then its hotkey pressed while `fg` is in front and the window has no keyboard focus: the
/// session brings it back to the front, which it reports as shown again.
fn refocus_history(s: &mut Surface<W>, fg: Foreground<W>) {
    assert_eq!(s.handle(hotkey(Mode::History, false)), vec![deliver(Mode::History, Input::Hotkey { focused: false })]);
    assert_eq!(s.handle(Event::Shown { mode: Mode::History, foreground: fg }), vec![]);
    assert_eq!(s.handle(Event::StepEnded), vec![]);
}

#[test]
fn req_248_req_287_cw_12_a_refocused_history_takes_the_window_in_front_at_the_press() {
    // E1 in front at the summon; E2 in front when the hotkey brings the window back: E2 is the origin now.
    let mut s = showing(Mode::History, EDITOR);
    refocus_history(&mut s, Foreground::Other(EDITOR_2));
    assert_eq!((s.shown(), s.origin()), (Some(Mode::History), Some(EDITOR_2)));
    assert_eq!(s.handle(Event::Hidden { mode: Mode::History, restore: true }), vec![Effect::Hide(Hide::Restore(Some(EDITOR_2)))]);
}

#[test]
fn req_287_cw_13_a_refocused_history_with_finaltools_or_nothing_in_front_has_no_origin() {
    for fg in [Foreground::Ours(OURS), Foreground::None] {
        let mut s = showing(Mode::History, EDITOR);
        refocus_history(&mut s, fg);
        assert_eq!((s.shown(), s.origin()), (Some(Mode::History), None));
        // The focus is not handed back to E1 at the hide (REQ-287); a later re-focus with another program in front
        // takes that one.
        assert_eq!(s.handle(Event::Hidden { mode: Mode::History, restore: true }), vec![Effect::Hide(Hide::Restore(None))]);
    }
    let mut s = showing(Mode::History, EDITOR);
    refocus_history(&mut s, Foreground::Ours(OURS));
    refocus_history(&mut s, Foreground::Other(EDITOR_2));
    assert_eq!(s.origin(), Some(EDITOR_2));
}

#[test]
fn req_287_a_refocus_after_a_switch_takes_the_window_in_front_not_the_chains_origin() {
    // The chain began with E1; the history, switched to, is later brought back with E2 in front.
    let mut s = showing(Mode::Launcher, EDITOR);
    switch_to(&mut s, Mode::History, OURS);
    refocus_history(&mut s, Foreground::Other(EDITOR_2));
    assert_eq!(s.origin(), Some(EDITOR_2));
}

#[test]
fn req_02_the_launcher_keeps_01s_rule_when_summoned_again_with_finaltools_in_front() {
    // The code owner confirmed 01's behaviour stays for the launcher: a window of FinalTools in front keeps the
    // origin, where the history drops it.
    let mut s = showing(Mode::Launcher, EDITOR);
    s.handle(hotkey(Mode::Launcher, false));
    s.handle(shown(Mode::Launcher, OURS));
    assert_eq!(s.origin(), Some(EDITOR));
    let mut s = showing(Mode::History, EDITOR);
    refocus_history(&mut s, Foreground::Ours(OURS));
    assert_eq!(s.origin(), None);
}

// ---- The vectors ----------------------------------------------------------------------------------------------

#[test]
fn cp_15_after_history_launcher_history_the_paste_goes_to_the_editor() {
    // E1 in front; the history; 01's hotkey to the launcher; the history hotkey back; Enter on X.
    let mut s = showing(Mode::History, EDITOR);
    switch_to(&mut s, Mode::Launcher, OURS);
    switch_to(&mut s, Mode::History, OURS);
    // A take written: the history session hides and gives the focus back, then pastes (REQ-280).
    assert_eq!(s.handle(Event::Hidden { mode: Mode::History, restore: true }), vec![Effect::Hide(Hide::Restore(Some(EDITOR)))]);
}

#[test]
fn cw_06_from_the_input_window_to_the_history_the_take_goes_to_the_editor() {
    // The editor in front; the input window; the history hotkey; Enter on hello.
    let mut s = showing(Mode::Launcher, EDITOR);
    assert_eq!(switch_to(&mut s, Mode::History, OURS), vec![]);
    assert_eq!(s.shown(), Some(Mode::History));
    assert_eq!(s.handle(Event::Hidden { mode: Mode::History, restore: true }), vec![Effect::Hide(Hide::Restore(Some(EDITOR)))]);
}

// ---- Generated sequences ----------------------------------------------------------------------------------

/// splitmix64: a fixed seed gives the same sequences on every run and toolchain.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
    fn mode(&mut self) -> Mode {
        if self.chance(50) {
            Mode::Launcher
        } else {
            Mode::History
        }
    }
    /// A window of FinalTools (1 to 3), another program's (10 to 14), or none.
    fn foreground(&mut self) -> Foreground<W> {
        match self.below(9) {
            0 => Foreground::None,
            k @ 1..=3 => Foreground::Ours(k as W),
            k => Foreground::Other(6 + k as W),
        }
    }
}

/// A stand-in session: it shows when summoned (unless told to refuse, as a gate inside a session might) and
/// hides when its hotkey finds it shown and focused, or when it is replaced.
#[derive(Default)]
struct Session {
    visible: bool,
}

enum Did {
    Show,
    Hide { restore: bool },
}

impl Session {
    fn input(&mut self, input: Input, refuse: bool) -> Option<Did> {
        match input {
            Input::Hotkey { focused: true } if self.visible => {
                self.visible = false;
                Some(Did::Hide { restore: true })
            }
            Input::Hotkey { .. } | Input::Summon if refuse => None,
            Input::Hotkey { .. } | Input::Summon => {
                self.visible = true;
                Some(Did::Show)
            }
            Input::Replaced if self.visible => {
                self.visible = false;
                Some(Did::Hide { restore: false })
            }
            Input::Replaced => None,
        }
    }
}

fn index(mode: Mode) -> usize {
    match mode {
        Mode::Launcher => 0,
        Mode::History => 1,
    }
}

/// The platform: carries out the surface's effects on the two sessions and on one window.
struct Desk {
    surface: Surface<W>,
    sessions: [Session; 2],
    window_visible: bool,
    foreground: Foreground<W>,
    refuse: bool,
    /// Another program's windows reported in front at a summon since the window was last hidden.
    seen: Vec<W>,
    hides: Vec<Hide<W>>,
    log: Vec<String>,
}

impl Desk {
    fn new() -> Desk {
        Desk {
            surface: Surface::new(),
            sessions: [Session::default(), Session::default()],
            window_visible: false,
            foreground: Foreground::None,
            refuse: false,
            seen: Vec::new(),
            hides: Vec::new(),
            log: Vec::new(),
        }
    }

    fn event(&mut self, e: Event<W>) {
        self.log.push(format!("{e:?}"));
        for fx in self.surface.handle(e) {
            self.effect(fx);
        }
    }

    fn effect(&mut self, fx: Effect<W>) {
        self.log.push(format!("  -> {fx:?}"));
        match fx {
            Effect::Deliver { mode, input } => {
                let did = self.sessions[index(mode)].input(input, self.refuse);
                self.did(mode, did);
            }
            Effect::Refused { .. } => {}
            Effect::Hide(h) => {
                self.window_visible = false;
                self.hides.push(h);
            }
        }
    }

    fn did(&mut self, mode: Mode, did: Option<Did>) {
        match did {
            Some(Did::Show) => {
                if let Foreground::Other(w) = self.foreground {
                    self.seen.push(w);
                }
                self.event(Event::Shown { mode, foreground: self.foreground });
                self.window_visible = true;
            }
            Some(Did::Hide { restore }) => self.event(Event::Hidden { mode, restore }),
            None => {}
        }
    }

    fn visible_modes(&self) -> Vec<Mode> {
        [Mode::Launcher, Mode::History].into_iter().filter(|m| self.sessions[index(*m)].visible).collect()
    }

    fn check(&mut self) {
        let visible = self.visible_modes();
        let trail = || self.log.join("\n");
        assert!(visible.len() <= 1, "two modes shown\n{}", trail());
        assert_eq!(self.surface.shown(), visible.first().copied(), "the surface and the sessions disagree\n{}", trail());
        assert_eq!(self.window_visible, self.surface.shown().is_some(), "the window and the surface disagree\n{}", trail());
        if let Some(w) = self.surface.origin() {
            assert!(!ours(w), "an origin of FinalTools\n{}", trail());
            assert!(self.seen.contains(&w), "an origin never in front at a summon\n{}", trail());
        }
        if self.surface.shown().is_none() {
            assert_eq!(self.surface.origin(), None, "an origin while hidden\n{}", trail());
            self.seen.clear();
        }
        for h in &self.hides {
            if let Hide::Restore(Some(w)) = h {
                assert!(!ours(*w), "the focus handed to a window of FinalTools\n{}", trail());
            }
        }
    }
}

#[test]
fn req_255_req_287_no_generated_sequence_shows_two_modes_or_takes_an_origin_of_finaltools() {
    let mut rng = Rng(0x02C1_1B0A_8D5E_2026);
    let mut switches = 0;
    let (mut refused_switches, mut refocused, mut refused_refocus, mut relaunched) = (0, 0, [0; 2], 0);
    for _ in 0..2_000 {
        let mut d = Desk::new();
        for _ in 0..60 {
            d.foreground = rng.foreground();
            d.refuse = rng.chance(10);
            let before = (d.surface.shown(), d.surface.origin());
            match rng.below(4) {
                0 | 1 => {
                    let mode = rng.mode();
                    let focused = d.surface.shown().is_some() && rng.chance(70);
                    let allowed = rng.chance(85);
                    d.event(Event::Hotkey { mode, focused, allowed });
                    d.event(Event::StepEnded);
                    let after = (d.surface.shown(), d.surface.origin());
                    match before.0 {
                        // A switch the gate refused: the shown mode and the origin as they were (REQ-255, CW-14,
                        // and the owner's ruling for the mirror case).
                        Some(shown) if shown != mode && !allowed => {
                            refused_switches += 1;
                            assert_eq!(after, before, "a refused switch changed something\n{}", d.log.join("\n"));
                        }
                        // The shown mode's hotkey without the focus, refused: nothing moves (the code owner's ruling
                        // of 2026-12-06, both modes).
                        Some(shown) if shown == mode && !focused && !allowed => {
                            refused_refocus[index(mode)] += 1;
                            assert_eq!(after, before, "a refused re-focus changed something\n{}", d.log.join("\n"));
                        }
                        // The history brought back without a new summon: the origin is the window in front now
                        // (REQ-248, REQ-287).
                        Some(Mode::History) if mode == Mode::History && !focused && !d.refuse => {
                            refocused += 1;
                            let want = match d.foreground {
                                Foreground::Other(w) => Some(w),
                                Foreground::Ours(_) | Foreground::None => None,
                            };
                            assert_eq!(after, (Some(Mode::History), want), "a re-focus took the wrong origin\n{}", d.log.join("\n"));
                        }
                        // The launcher summoned again keeps 01's rule: a window of FinalTools in front keeps the
                        // origin.
                        Some(Mode::Launcher) if mode == Mode::Launcher && !focused && !d.refuse => {
                            relaunched += 1;
                            let want = match d.foreground {
                                Foreground::Other(w) => Some(w),
                                Foreground::Ours(_) => before.1,
                                Foreground::None => None,
                            };
                            assert_eq!(after, (Some(Mode::Launcher), want), "a launcher summoned again took the wrong origin\n{}", d.log.join("\n"));
                        }
                        _ => {}
                    }
                }
                2 => {
                    d.event(Event::Summon { mode: rng.mode() });
                    d.event(Event::StepEnded);
                }
                _ => {
                    // The shown session hides on its own: Esc, a take, a launch, a click elsewhere.
                    if let Some(mode) = d.visible_modes().first().copied() {
                        let restore = rng.chance(50);
                        d.sessions[index(mode)].visible = false;
                        d.event(Event::Hidden { mode, restore });
                    }
                }
            }
            d.check();
            // A completed switch keeps the origin (REQ-287).
            if let ((Some(a), origin), Some(b)) = (before, d.surface.shown()) {
                if a != b {
                    switches += 1;
                    assert_eq!(d.surface.origin(), origin, "a switch changed the origin\n{}", d.log.join("\n"));
                }
            }
        }
    }
    // The run did reach the cases it is about.
    assert!(switches > 1_000, "only {switches} switches");
    assert!(refused_switches > 1_000, "only {refused_switches} refused switches");
    assert!(refocused > 1_000, "only {refocused} re-focused history windows");
    assert!(relaunched > 1_000, "only {relaunched} launchers summoned again");
    assert!(refused_refocus.iter().all(|n| *n > 300), "too few refused re-focuses: {refused_refocus:?}");
}

#[test]
fn req_287_no_raw_event_sequence_takes_an_origin_of_finaltools() {
    // Events in any order, even ones a platform would not send.
    let mut rng = Rng(0x5EED_0000_0000_0287);
    for _ in 0..2_000 {
        let mut s = Surface::<W>::new();
        for _ in 0..60 {
            let mode = rng.mode();
            let e = match rng.below(5) {
                0 => Event::Hotkey { mode, focused: rng.chance(50), allowed: rng.chance(80) },
                1 => Event::Summon { mode },
                2 => Event::Shown { mode, foreground: rng.foreground() },
                3 => Event::Hidden { mode, restore: rng.chance(50) },
                _ => Event::StepEnded,
            };
            for fx in s.handle(e) {
                if let Effect::Hide(Hide::Restore(Some(w))) = fx {
                    assert!(!ours(w));
                }
            }
            assert!(s.origin().is_none_or(|w| !ours(w)));
            if s.shown().is_none() {
                assert_eq!(s.origin(), None);
            }
        }
    }
}
