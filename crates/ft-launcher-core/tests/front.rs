//! The window in front at summon (03's REQ-303, REQ-309, K-19, K-20): its rows beside the pinned and recent areas,
//! found by name, gone with an attachment or a hide; and the rule that a row built from it runs only by input made
//! after a frame displayed that row.

use ft_actions_core::content::{FrontWindow, Unread, WindowKind};
use ft_actions_core::offer::ContentAction;
use ft_launcher_core::catalog::{CatalogBuilder, EntryKey, ScanOutcome, SOURCES};
use ft_launcher_core::placement::{Dpi, MonitorInfo, PlaceInput, RectPx};
use ft_launcher_core::session::{
    Action, ActionSettings, Command, Effect, Event, Key, Line, PastedPaths, Pick, Section, Session, Spot,
};
use ft_launcher_core::settings::Settings;
use ft_launcher_core::user::UserData;

const AT: PlaceInput = PlaceInput { pointer_monitor: 0, foreground_monitor: 0 };
const COPY: &str = "复制路径";
const TERMINAL: &str = "在终端打开";
const FOLDER: &str = r"D:\工程 A&B";

fn monitors() -> Vec<MonitorInfo> {
    let b = RectPx { left: 0, top: 0, right: 1920, bottom: 1080 };
    vec![MonitorInfo { primary: true, bounds: b, work: RectPx { bottom: 1032, ..b }, dpi: Dpi(96) }]
}

fn explorer(folder: &str) -> FrontWindow {
    FrontWindow { program: "explorer.exe".into(), kind: WindowKind::FileManager { folder: Ok(folder.into()) } }
}

struct H {
    s: Session,
    now: u64,
}

impl H {
    /// A shown session with every source scanned and these user items, all pinned in order.
    fn new(pinned: &[&str]) -> H {
        let s = Session::with_actions(Settings::default(), UserData::default(), monitors(), ActionSettings::default());
        let mut h = H { s, now: 0 };
        let mut b = CatalogBuilder::new();
        for src in SOURCES {
            b.apply(src, ScanOutcome::Ok(Vec::new()));
        }
        h.ev(Event::CatalogReady(std::sync::Arc::new(b.build())));
        for p in pinned {
            h.ev(Event::Command(Command::AddUserItem { path: (*p).into(), is_dir: false }));
            h.ev(Event::Command(Command::Pin(EntryKey::for_user_item(p))));
        }
        h.summon();
        h
    }

    fn ev(&mut self, e: Event) -> Vec<Effect> {
        self.now += 1;
        self.s.handle(self.now, e)
    }

    fn summon(&mut self) -> Vec<Effect> {
        self.ev(Event::Hotkey { focused: false, at: AT })
    }

    /// The summon's front window, as the window reports it once read.
    fn front(&mut self, folder: &str) -> Vec<Effect> {
        self.ev(Event::Front(Some(explorer(folder))))
    }

    /// A drawn frame showing `lines` lines of the result area, on the screen at `at`.
    fn shown(&mut self, lines: usize, at: u32) {
        if let Some((front, rows)) = self.s.front_unshown(lines) {
            self.ev(Event::FrontShown { front, rows, at });
        }
    }

    fn enter(&mut self, made: u32) -> Vec<Effect> {
        self.ev(Event::KeyMade { key: Key::Enter, composing: false, held: false, made })
    }

    fn press(&mut self, made: u32) -> Vec<Effect> {
        self.ev(Event::Pressed { spot: Spot::Elsewhere, double: false, double_click_ms: 500, made })
    }

    fn picks(&self) -> Vec<String> {
        self.s
            .view()
            .picks()
            .map(|(_, p)| match p {
                Pick::Entry(r) => r.entry.name.display.to_string(),
                Pick::Action(a) => a.action.display().into_owned(),
            })
            .collect()
    }

    fn sections(&self) -> Vec<Section> {
        self.s
            .view()
            .picks()
            .map(|(_, p)| match p {
                Pick::Entry(r) => r.section,
                Pick::Action(a) => a.section,
            })
            .collect()
    }

    fn selected(&self) -> Option<String> {
        self.s.view().selected.map(|n| self.picks()[n].clone())
    }

    fn pick_of(&self, label: &str) -> usize {
        self.picks().iter().position(|p| p == label).unwrap_or_else(|| panic!("{label} in {:?}", self.picks()))
    }

    fn select(&mut self, label: &str) {
        let n = self.pick_of(label);
        while self.s.view().selected != Some(n) {
            self.ev(Event::KeyMade { key: Key::Down, composing: false, held: false, made: 1 });
        }
    }
}

fn ran(fx: &[Effect]) -> Option<Action> {
    fx.iter().find_map(|e| match e {
        Effect::Run { action, .. } => Some(action.clone()),
        _ => None,
    })
}

fn launched(fx: &[Effect]) -> bool {
    fx.iter().any(|e| matches!(e, Effect::Launch { .. }))
}

fn copied_text(a: &Action) -> Result<String, Unread> {
    let Action::Content(ContentAction::CopyPath(c)) = a else { panic!("{a:?} is not copy path") };
    c.text().map(str::to_string)
}

/// REQ-303: with nothing typed or attached, the two rows on the front File Explorer follow the pinned area, with no
/// header of their own.
#[test]
fn front_rows_after_pinned_and_recent() {
    let mut h = H::new(&[r"D:\docs\readme.txt"]);
    h.front(FOLDER);
    assert_eq!(h.picks(), ["readme.txt", COPY, TERMINAL]);
    assert_eq!(h.sections(), [Section::Pinned, Section::Front, Section::Front]);
    assert_eq!(h.s.view().lines, [Line::Header(Section::Pinned), Line::Row(0), Line::Action(0), Line::Action(1)]);
}

/// REQ-303: typing their names finds them; K-20: a window that is no file manager gives no rows.
#[test]
fn front_rows_found_by_name() {
    let mut h = H::new(&[]);
    h.front(FOLDER);
    h.ev(Event::TextChanged(COPY.into()));
    assert_eq!(h.picks()[0], COPY);
    assert_eq!(h.sections()[0], Section::Results);
    h.ev(Event::TextChanged("终端".into()));
    assert!(h.picks().iter().any(|p| p == TERMINAL), "{:?}", h.picks());
    h.ev(Event::TextChanged(String::new()));
    h.ev(Event::Front(Some(FrontWindow { program: "notepad.exe".into(), kind: WindowKind::Other })));
    assert!(h.picks().is_empty(), "{:?}", h.picks());
    h.ev(Event::TextChanged(COPY.into()));
    assert!(!h.picks().iter().any(|p| p == COPY), "{:?}", h.picks());
}

/// REQ-309: window rules hold only with nothing attached; pasted files take their place.
#[test]
fn front_rows_gone_once_something_is_attached() {
    let mut h = H::new(&[]);
    h.front(FOLDER);
    h.ev(Event::Pasted(PastedPaths(vec![r"D:\a.txt".into(), r"D:\b.txt".into()])));
    assert_eq!(h.picks(), [COPY]);
    let Some(Pick::Action(a)) = h.s.view().pick(0) else { panic!("an action") };
    assert_eq!(copied_text(&a.action), Ok("D:\\a.txt\r\nD:\\b.txt".to_string()));
}

/// The front window lives until the hide; a result that comes in while hidden is dropped.
#[test]
fn hide_clears_the_front() {
    let mut h = H::new(&[]);
    h.front(FOLDER);
    h.ev(Event::KeyMade { key: Key::Escape, composing: false, held: false, made: 1 });
    assert!(!h.s.visible());
    h.front(FOLDER);
    h.summon();
    assert!(h.picks().is_empty(), "{:?}", h.picks());
}

/// A summon while shown takes the old front rows away before anything else.
#[test]
fn resummon_clears_the_old_front_first() {
    let mut h = H::new(&[]);
    h.front(FOLDER);
    h.shown(8, 100);
    h.summon();
    assert!(h.picks().is_empty(), "{:?}", h.picks());
    assert!(ran(&h.enter(200)).is_none());
}

/// REQ-67: rows that come in with nothing else shown take the highlight.
#[test]
fn front_rows_take_the_first_row_highlight() {
    let mut h = H::new(&[]);
    assert_eq!(h.s.view().selected, None);
    h.front(FOLDER);
    assert_eq!(h.selected().as_deref(), Some(COPY));
}

/// A front result never moves the highlight from the pick it is on.
#[test]
fn a_front_result_keeps_the_highlighted_pick() {
    let mut h = H::new(&[r"D:\a.txt", r"D:\b.txt"]);
    h.select("b.txt");
    h.front(FOLDER);
    assert_eq!(h.selected().as_deref(), Some("b.txt"));
    h.select(TERMINAL);
    h.front(r"D:\other");
    assert_eq!(h.selected().as_deref(), Some(TERMINAL));
}

/// K-19: a highlighted front row no frame displayed opens nothing, also after another rebuild.
#[test]
fn enter_on_an_unshown_front_row_opens_nothing() {
    let mut h = H::new(&[]);
    h.front(FOLDER);
    assert!(ran(&h.enter(100)).is_none());
    let mut b = CatalogBuilder::new();
    for src in SOURCES {
        b.apply(src, ScanOutcome::Ok(Vec::new()));
    }
    h.ev(Event::CatalogReady(std::sync::Arc::new(b.build())));
    assert_eq!(h.selected().as_deref(), Some(COPY));
    assert!(ran(&h.enter(200)).is_none());
    assert!(h.s.visible());
}

/// The first frame showed only the copy row: ↓ to the terminal row, then Enter, opens nothing.
#[test]
fn a_row_below_the_shown_lines_opens_nothing_after_down_then_enter() {
    let mut h = H::new(&[r"D:\a.txt"]);
    h.front(FOLDER);
    h.shown(3, 100);
    h.select(TERMINAL);
    assert!(ran(&h.enter(200)).is_none());
}

/// A row scrolled into view later is marked by the frame that shows it, not by an earlier one.
#[test]
fn a_row_scrolled_into_view_needs_its_own_mark() {
    let mut h = H::new(&[]);
    h.front(FOLDER);
    h.shown(1, 100);
    h.select(TERMINAL);
    assert!(ran(&h.enter(200)).is_none());
    assert_eq!(h.s.front_unshown(2).map(|(_, rows)| rows), Some(0b10));
    h.shown(2, 300);
    let action = ran(&h.enter(301)).expect("the terminal row runs once shown");
    assert_eq!(action.display(), TERMINAL);
}

/// Only front rows on the given lines, not yet marked, of the current generation.
#[test]
fn front_unshown_lists_only_rows_in_the_lines() {
    let mut h = H::new(&[r"D:\a.txt"]);
    assert_eq!(h.s.front_unshown(8), None);
    h.front(FOLDER);
    assert_eq!(h.s.front_unshown(2), None);
    let (g, rows) = h.s.front_unshown(3).expect("the copy row");
    assert_eq!(rows, 0b01);
    assert_eq!(h.s.front_unshown(8), Some((g, 0b11)));
    h.ev(Event::FrontShown { front: g, rows: 0b01, at: 100 });
    assert_eq!(h.s.front_unshown(8), Some((g, 0b10)));
    h.front(r"D:\other");
    let (g2, rows) = h.s.front_unshown(8).expect("a new generation, nothing marked");
    assert_ne!(g2, g);
    assert_eq!(rows, 0b11);
}

/// An Enter made at the shown moment, of unknown time, or before it opens nothing.
#[test]
fn enter_at_the_shown_moment_or_of_unknown_time_opens_nothing() {
    let mut h = H::new(&[]);
    h.front(FOLDER);
    h.shown(8, 100);
    assert!(ran(&h.enter(100)).is_none());
    assert!(ran(&h.enter(99)).is_none());
    assert!(ran(&h.enter(0)).is_none());
    assert!(ran(&h.ev(Event::Key { key: Key::Enter, composing: false })).is_none());
    assert!(h.s.visible());
}

/// An Enter made after the row's shown moment runs it, on the folder shown, also across the clock's wrap.
#[test]
fn enter_after_that_rows_shown_moment_opens_it() {
    let mut h = H::new(&[]);
    h.front(FOLDER);
    h.shown(8, 100);
    let action = ran(&h.enter(101)).expect("copy path runs");
    assert_eq!(copied_text(&action), Ok(FOLDER.to_string()));
    h.summon();
    h.front(FOLDER);
    h.shown(8, u32::MAX - 5);
    assert!(ran(&h.enter(3)).is_some());
}

/// A mark reported for the rows before a change counts for nothing.
#[test]
fn an_old_generations_mark_counts_for_nothing() {
    let mut h = H::new(&[]);
    h.front(FOLDER);
    let (old, _) = h.s.front_unshown(8).expect("rows");
    h.front(r"D:\other");
    h.ev(Event::FrontShown { front: old, rows: 0b11, at: 100 });
    assert!(ran(&h.enter(200)).is_none());
    assert!(h.s.front_unshown(8).is_some());
}

/// A release opens a front row only when its press was made after that row was displayed and the rows have not
/// changed since; the press is spent by its release and by a hide.
#[test]
fn presses_before_that_row_was_shown_or_before_a_change_open_nothing() {
    let mut h = H::new(&[]);
    h.front(FOLDER);
    // Held from before the row showed.
    h.press(50);
    h.shown(8, 100);
    assert!(ran(&h.ev(Event::RowClicked(0))).is_none());
    // Made at the shown moment, or of unknown time.
    for made in [100, 0] {
        h.press(made);
        assert!(ran(&h.ev(Event::RowClicked(0))).is_none());
    }
    // No press at all.
    assert!(ran(&h.ev(Event::RowClicked(0))).is_none());
    // Spent by a release elsewhere.
    h.press(150);
    h.ev(Event::Released { spot: Spot::Elsewhere });
    assert!(ran(&h.ev(Event::RowClicked(0))).is_none());
    // Before a change of the rows. Its time is later than the new shown moment, so only its clearing stops it.
    h.press(200);
    h.front(r"D:\other");
    h.shown(8, 170);
    assert!(ran(&h.ev(Event::RowClicked(0))).is_none());
    // Before a hide, again later than the next showing's shown moment.
    h.press(300);
    h.ev(Event::KeyMade { key: Key::Escape, composing: false, held: false, made: 301 });
    h.summon();
    h.front(FOLDER);
    h.shown(8, 190);
    assert!(ran(&h.ev(Event::RowClicked(0))).is_none());
    assert!(h.s.visible());
}

/// A front row that left the view with an attachment and came back with its removal runs only by input made after
/// a frame displayed it again.
#[test]
fn front_rows_back_from_an_attachment_need_a_new_frame() {
    let mut h = H::new(&[]);
    h.front(FOLDER);
    h.shown(8, 100);
    assert_eq!(h.s.front_shown(), [true, true]);
    h.ev(Event::Pasted(PastedPaths(vec![r"D:\a.txt".into()])));
    assert!(h.s.attachment().is_some());
    h.ev(Event::KeyMade { key: Key::Backspace, composing: false, held: false, made: 110 });
    assert!(h.s.attachment().is_none());
    assert_eq!(h.selected().as_deref(), Some(COPY));
    assert_eq!(h.s.front_shown(), [false, false], "unshown until a frame draws them again");
    assert!(ran(&h.enter(120)).is_none(), "Enter before the next frame's mark opens nothing");
    assert!(h.s.visible());
    h.shown(8, 130);
    let action = ran(&h.enter(131)).expect("Enter after the mark opens copy path");
    assert_eq!(copied_text(&action).as_deref(), Ok(FOLDER));
}

/// A press made after the row's shown moment, then its release on the row, runs it.
#[test]
fn a_press_after_that_rows_shown_moment_opens_it() {
    let mut h = H::new(&[]);
    h.front(FOLDER);
    h.shown(8, 100);
    h.press(101);
    let action = ran(&h.ev(Event::RowClicked(1))).expect("the terminal row runs");
    assert_eq!(action.display(), TERMINAL);
}

/// Every other row opens as on main: a click with no recorded press, an Enter of unknown time.
#[test]
fn other_rows_open_as_on_main() {
    let mut h = H::new(&[r"D:\a.txt"]);
    h.front(FOLDER);
    assert!(launched(&h.ev(Event::RowClicked(0))));
    h.summon();
    h.front(FOLDER);
    assert_eq!(h.selected().as_deref(), Some("a.txt"));
    assert!(launched(&h.ev(Event::Key { key: Key::Enter, composing: false })));
}

/// A summon while our own window is in front reports no front window: the rows of the showing before are gone and
/// none come.
#[test]
fn resummon_with_our_window_in_front_has_no_front() {
    let mut h = H::new(&[]);
    h.front(FOLDER);
    h.summon();
    h.ev(Event::Front(None));
    assert!(h.picks().is_empty(), "{:?}", h.picks());
    assert_eq!(h.s.front_unshown(8), None);
}
