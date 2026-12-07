//! Actions in the result area (03's REQ-301, REQ-304 to REQ-307, spec 2.8; K-06 to K-08, K-10, K-11): the
//! session offers them after the entries, runs them after hiding, and records nothing for them. The text is sent
//! whole, as one `TextChanged`.

use ft_actions_core::content::Context;
use ft_actions_core::offer::{offer, ContentAction, Offer};
use ft_actions_core::registry::{Builtin, ContentKind};
use ft_actions_core::search::Engine;
use ft_launcher_core::catalog::{CatalogBuilder, ScanOutcome, SOURCES};
use ft_launcher_core::persist::encode_user_data;
use ft_launcher_core::placement::{Dpi, MonitorInfo, PlaceInput, RectPx};
use ft_launcher_core::session::{
    Action, ActionOutcome, ActionSettings, Command, Effect, Event, Failure, Key, LaunchRequest, Line, Notice, Pick, Section,
    Session, Status,
};
use ft_launcher_core::settings::Settings;
use ft_launcher_core::user::UserData;

const AT: PlaceInput = PlaceInput { pointer_monitor: 0, foreground_monitor: 0 };

fn monitors() -> Vec<MonitorInfo> {
    let b = RectPx { left: 0, top: 0, right: 1920, bottom: 1080 };
    vec![MonitorInfo { primary: true, bounds: b, work: RectPx { bottom: 1032, ..b }, dpi: Dpi(96) }]
}

struct H {
    s: Session,
    now: u64,
}

impl H {
    /// A shown session with every source scanned and these user items.
    fn new(actions: ActionSettings, items: &[&str]) -> H {
        H::from(Session::with_actions(Settings::default(), UserData::default(), monitors(), actions), items)
    }

    fn from(s: Session, items: &[&str]) -> H {
        let mut h = H { s, now: 0 };
        let mut b = CatalogBuilder::new();
        for src in SOURCES {
            b.apply(src, ScanOutcome::Ok(Vec::new()));
        }
        h.ev(Event::CatalogReady(std::sync::Arc::new(b.build())));
        for p in items {
            h.ev(Event::Command(Command::AddUserItem { path: (*p).into(), is_dir: false }));
        }
        h.ev(Event::Hotkey { focused: false, at: AT });
        h
    }

    fn ev(&mut self, e: Event) -> Vec<Effect> {
        self.now += 1;
        self.s.handle(self.now, e)
    }

    fn type_text(&mut self, text: &str) -> Vec<Effect> {
        self.ev(Event::TextChanged(text.into()))
    }

    fn key(&mut self, key: Key) -> Vec<Effect> {
        self.ev(Event::Key { key, composing: false })
    }

    /// What each selectable line shows, in display order.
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

    fn kinds(&self) -> Vec<ContentKind> {
        self.s.view().actions.iter().map(|a| content(&a.action).kind()).collect()
    }

    fn user_bytes(&self) -> String {
        encode_user_data(self.s.user())
    }
}

fn content(a: &Action) -> &ContentAction {
    let Action::Content(c) = a else { panic!("{a:?} is not a content action") };
    c
}

fn run_of(fx: &[Effect]) -> (u64, Action) {
    fx.iter()
        .find_map(|e| match e {
            Effect::Run { ticket, action } => Some((*ticket, action.clone())),
            _ => None,
        })
        .unwrap_or_else(|| panic!("an action is run: {fx:?}"))
}

/// The action `offer` gives for this text, of this kind: what the session must run.
fn offered(typed: &str, kind: ContentKind) -> Action {
    let Offer::Query { after, .. } = offer(&Context { attached: None, typed, window: None }, &ActionSettings::default()) else {
        panic!("{typed:?} is a query");
    };
    Action::Content(after.into_iter().find(|c| c.kind() == kind).expect("offered"))
}

fn off(kinds: &[ContentKind]) -> ActionSettings {
    let mut s = ActionSettings::default();
    s.disabled.extend(kinds.iter().map(|k| Builtin::from(*k)));
    s
}

const SEARCHES: [&str; 3] = ["用必应搜索", "用Google搜索", "用百度搜索"];

/// REQ-301: entries, then the recognized actions, then one web search per enabled engine in list order; the first
/// line is selected, and no header separates the sections (the operator's decision 7.4).
#[test]
fn three_sections_in_order() {
    let mut h = H::new(ActionSettings::default(), &[r"D:\docs\readme.txt"]);
    h.type_text("readme.txt");
    assert_eq!(h.picks(), ["readme.txt", "打开网址", SEARCHES[0], SEARCHES[1], SEARCHES[2]]);
    assert_eq!(h.sections(), [Section::Results, Section::Recognized, Section::WebSearch, Section::WebSearch, Section::WebSearch]);
    let v = h.s.view();
    assert_eq!(v.lines, [Line::Row(0), Line::Action(0), Line::Action(1), Line::Action(2), Line::Action(3)]);
    assert_eq!(v.selected, Some(0));
    h.type_text(r"D:\资料");
    assert_eq!(h.picks(), ["前往路径", SEARCHES[0], SEARCHES[1], SEARCHES[2]]);
    assert_eq!(h.s.view().selected, Some(0), "REQ-301: the first line of the whole area, an action here");
}

#[test]
fn empty_sections_do_not_show() {
    let mut h = H::new(off(&[ContentKind::WebSearch]), &[r"D:\docs\readme.txt"]);
    h.type_text("zzz");
    assert_eq!(h.s.view().lines, [Line::Status(Status::NoMatch { loading: false })]);
    assert_eq!(h.s.view().selected, None);
    let all_off = off(&[ContentKind::WebSearch, ContentKind::OpenUrl, ContentKind::GoToPath]);
    let mut h = H::new(all_off, &[r"D:\docs\readme.txt"]);
    h.type_text("readme.txt");
    assert_eq!(h.s.view().lines, [Line::Row(0)], "entries alone add no action line");
    assert!(h.s.view().actions.is_empty());
}

/// K-06.
#[test]
fn k06_open_url_is_offered_and_runs_with_https() {
    let mut h = H::new(ActionSettings::default(), &[]);
    h.type_text("github.com/rust-lang");
    assert_eq!(h.kinds()[0], ContentKind::OpenUrl);
    let fx = h.key(Key::Enter);
    let (_, action) = run_of(&fx);
    let ContentAction::OpenUrl(u) = content(&action) else { panic!("{action:?}") };
    assert_eq!(u.address(), "https://github.com/rust-lang");
}

/// K-07: numbers, versions and text with spaces are not addresses; each gets the three web searches.
#[test]
fn k07_numbers_versions_and_spaces_are_not_urls() {
    let mut h = H::new(ActionSettings::default(), &[]);
    for q in ["3.14", "v1.2", "hello world.com"] {
        h.type_text(q);
        assert_eq!(h.kinds(), [ContentKind::WebSearch; 3], "{q}");
        assert_eq!(h.picks(), SEARCHES, "{q}");
    }
}

/// K-08: a matching entry comes first, the open-URL action right after it.
#[test]
fn k08_a_matching_entry_comes_first() {
    let mut h = H::new(ActionSettings::default(), &[r"D:\docs\readme.txt"]);
    h.type_text("readme.txt");
    let v = h.s.view();
    assert!(matches!(v.pick(0), Some(Pick::Entry(r)) if &*r.entry.name.display == "readme.txt"));
    assert!(matches!(v.pick(1), Some(Pick::Action(a)) if content(&a.action).kind() == ContentKind::OpenUrl));
    assert_eq!(v.pick_count(), 5);
    assert!(v.pick(5).is_none());
}

/// REQ-304, REQ-306: Enter or a click runs the action after hiding, without giving the focus back (the action
/// opens a window of its own); the ticket is not one a launch has.
#[test]
fn enter_and_click_run_the_action_after_hiding() {
    let mut h = H::new(ActionSettings::default(), &[r"D:\docs\readme.txt"]);
    h.type_text("readme.txt");
    let launch = h.key(Key::Enter);
    let launch_ticket = launch
        .iter()
        .find_map(|e| match e {
            Effect::Launch { ticket, request: LaunchRequest::Open(_) } => Some(*ticket),
            _ => None,
        })
        .expect("the entry, pick 0, launches");
    h.ev(Event::Hotkey { focused: false, at: AT });
    h.type_text("readme.txt");
    h.key(Key::Down);
    let fx = h.key(Key::Enter);
    assert_eq!(fx, [Effect::Hide { restore_previous: false }, Effect::Run { ticket: launch_ticket + 1, action: offered("readme.txt", ContentKind::OpenUrl) }]);
    assert!(!h.s.visible());
    h.ev(Event::Hotkey { focused: false, at: AT });
    h.type_text("readme.txt");
    let fx = h.ev(Event::RowClicked(3));
    assert_eq!(fx.len(), 2, "{fx:?}");
    assert_eq!(fx[0], Effect::Hide { restore_previous: false });
    let (_, action) = run_of(&fx);
    let ContentAction::WebSearch(s) = content(&action) else { panic!("{action:?}") };
    assert_eq!(s.engine(), "Google");
}

/// REQ-307: a failure is a notice naming the action and why; nothing is recorded or saved, and the ticket is
/// spent.
#[test]
fn a_failed_action_notifies_and_records_nothing() {
    let mut h = H::new(ActionSettings::default(), &[r"D:\docs\readme.txt"]);
    let before = h.user_bytes();
    h.type_text(r"Z:\不存在");
    let (ticket, action) = run_of(&h.key(Key::Enter));
    let fx = h.ev(Event::ActionFinished { ticket, outcome: ActionOutcome::Failed(Failure::Missing) });
    assert_eq!(fx, [Effect::Notify(Notice::ActionFailed { action, failure: Failure::Missing })]);
    assert_eq!(h.user_bytes(), before);
    assert!(h.ev(Event::ActionFinished { ticket, outcome: ActionOutcome::Failed(Failure::Missing) }).is_empty(), "once only");
    h.ev(Event::Hotkey { focused: false, at: AT });
    h.type_text("");
    assert!(h.s.view().rows.is_empty(), "K-10: nothing pinned or recent");
}

/// REQ-305: a content action that ran is not learned and does not become recent.
#[test]
fn a_done_action_records_nothing() {
    let mut h = H::new(ActionSettings::default(), &[]);
    let before = h.user_bytes();
    h.type_text("github.com");
    let (ticket, _) = run_of(&h.key(Key::Enter));
    assert!(h.ev(Event::ActionFinished { ticket, outcome: ActionOutcome::Done }).is_empty());
    assert_eq!(h.user_bytes(), before);
}

/// The operator's decision 7.2: a right-click or the menu key on an action row does nothing.
#[test]
fn an_action_row_has_no_menu() {
    let mut h = H::new(ActionSettings::default(), &[]);
    h.type_text("github.com");
    assert!(h.ev(Event::RowMenu(0)).is_empty());
    assert!(h.ev(Event::RowMenu(9)).is_empty(), "past the last pick");
    assert!(h.s.visible());
}

#[test]
fn an_unknown_ticket_does_nothing() {
    let mut h = H::new(ActionSettings::default(), &[]);
    assert!(h.ev(Event::ActionFinished { ticket: 99, outcome: ActionOutcome::Failed(Failure::Refused) }).is_empty());
}

/// REQ-68 over the whole area: Down from the last pick wraps to the first, Up from the first to the last, and the
/// view scrolls to show the selected line.
#[test]
fn selection_wraps_across_entries_and_actions() {
    let items: Vec<String> = (0..10).map(|i| format!(r"D:\docs\item{i}.txt")).collect();
    let refs: Vec<&str> = items.iter().map(String::as_str).collect();
    let mut h = H::new(ActionSettings::default(), &refs);
    h.type_text("item");
    let n = h.s.view().pick_count();
    assert_eq!(n, 13);
    h.key(Key::Up);
    let v = h.s.view();
    assert_eq!(v.selected, Some(n - 1));
    assert!(matches!(v.pick(n - 1), Some(Pick::Action(_))));
    let line = v.line_of_pick(n - 1).unwrap();
    assert!(v.top > 0 && v.top <= line, "scrolled to line {line}: top {}", v.top);
    assert_eq!(v.pick_at_line(line), Some(n - 1));
    h.key(Key::Down);
    assert_eq!(h.s.view().selected, Some(0));
    assert_eq!(h.s.view().top, 0);
    for _ in 0..n - 1 {
        h.key(Key::Down);
    }
    assert_eq!(h.s.view().selected, Some(n - 1));
}

/// Spec 2.8: new settings apply while the window shows, and the launcher never writes them.
#[test]
fn action_settings_apply_while_shown() {
    let mut h = H::new(ActionSettings::default(), &[]);
    h.type_text("abc");
    let mut s = ActionSettings::default();
    s.engines[0].enabled = false;
    s.engines.swap(1, 2);
    let fx = h.ev(Event::ActionSettingsChanged(s.clone()));
    assert_eq!(fx, [Effect::Redraw]);
    assert_eq!(h.picks(), ["用百度搜索", "用Google搜索"]);
    assert_eq!(h.s.action_settings(), &s);
    s.engines.push(Engine::new("Example", "https://example.com/?q={q}", true).unwrap());
    h.ev(Event::ActionSettingsChanged(s));
    assert_eq!(h.picks(), ["用百度搜索", "用Google搜索", "用Example搜索"]);
    h.key(Key::Escape);
    h.key(Key::Escape);
    assert!(h.ev(Event::ActionSettingsChanged(off(&[ContentKind::WebSearch]))).is_empty(), "hidden: no redraw");
    h.ev(Event::Hotkey { focused: false, at: AT });
    h.type_text("abc");
    assert_eq!(h.s.view().lines, [Line::Status(Status::NoMatch { loading: false })]);
}

/// The premise of every test written before actions: a session from `new` is 01 alone.
#[test]
fn a_session_built_by_new_shows_no_actions() {
    let mut h = H::from(Session::new(Settings::default(), UserData::default(), monitors()), &[]);
    for q in ["github.com", r"D:\资料", "abc"] {
        h.type_text(q);
        assert_eq!(h.s.view().lines, [Line::Status(Status::NoMatch { loading: false })], "{q}");
    }
}

/// A hidden window runs nothing.
#[test]
fn nothing_runs_while_hidden() {
    let mut h = H::new(ActionSettings::default(), &[]);
    h.type_text("github.com");
    h.key(Key::Escape);
    h.key(Key::Escape);
    assert!(!h.s.visible());
    assert!(h.ev(Event::RowClicked(0)).is_empty());
    assert!(h.key(Key::Enter).is_empty());
}
