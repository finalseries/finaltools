//! The four tools in the session (03's REQ-334 to REQ-337): window info, clipboard history and the colour picker run
//! while the launcher still shows and hide it once their window has the foreground; screenshot hides first, as an
//! action with a window of its own. A tool's ending is recorded as any named action's.

use std::sync::Arc;

use ft_actions_core::registry::{Builtin, Named};
use ft_launcher_core::catalog::{CatalogBuilder, EntryKey, ScanOutcome, SOURCES};
use ft_launcher_core::persist::encode_user_data;
use ft_launcher_core::placement::{Dpi, MonitorInfo, PlaceInput, RectPx};
use ft_launcher_core::session::{
    Action, ActionOutcome, ActionSettings, Effect, Event, Failure, Key, Notice, Pick, Rgb, Section, Session, Tool,
};
use ft_launcher_core::settings::Settings;
use ft_launcher_core::user::UserData;

const AT: PlaceInput = PlaceInput { pointer_monitor: 0, foreground_monitor: 0 };

fn monitors() -> Vec<MonitorInfo> {
    let b = RectPx { left: 0, top: 0, right: 1920, bottom: 1080 };
    vec![MonitorInfo { primary: true, bounds: b, work: RectPx { bottom: 1032, ..b }, dpi: Dpi(96) }]
}

fn key(n: Named) -> EntryKey {
    EntryKey::for_named(n)
}

struct H {
    s: Session,
    now: u64,
}

impl H {
    /// A shown session with every source scanned and every action on, unless `off` names some.
    fn new(user: UserData, off: &[Named]) -> H {
        let mut actions = ActionSettings::default();
        actions.disabled.extend(off.iter().map(|n| Builtin::from(*n)));
        let mut h = H { s: Session::with_actions(Settings::default(), user, monitors(), actions), now: 1_000 };
        let mut b = CatalogBuilder::new();
        for src in SOURCES {
            b.apply(src, ScanOutcome::Ok(Vec::new()));
        }
        h.ev(Event::CatalogReady(Arc::new(b.build())));
        h.summon();
        h
    }

    fn ev(&mut self, e: Event) -> Vec<Effect> {
        self.now += 1;
        self.s.handle(self.now, e)
    }

    fn summon(&mut self) {
        self.ev(Event::Hotkey { focused: false, at: AT });
    }

    fn type_text(&mut self, text: &str) -> Vec<Effect> {
        self.ev(Event::TextChanged(text.into()))
    }

    fn enter(&mut self) -> Vec<Effect> {
        self.ev(Event::KeyMade { key: Key::Enter, composing: false, held: false, made: 0 })
    }

    /// The named actions shown, with their sections, in display order.
    fn named(&self) -> Vec<(Named, Section)> {
        self.s
            .view()
            .picks()
            .filter_map(|(_, p)| match p {
                Pick::Action(a) => match a.action {
                    Action::Named(n) => Some((n, a.section)),
                    Action::Content(_) => None,
                },
                Pick::Entry(_) => None,
            })
            .collect()
    }

    /// Types `q`, which must show `n` first, and opens it with Enter.
    fn run(&mut self, q: &str, n: Named) -> Vec<Effect> {
        self.type_text(q);
        assert_eq!(self.named().first(), Some(&(n, Section::Results)), "{q}");
        assert_eq!(self.s.view().selected, Some(0));
        self.enter()
    }

    fn user_bytes(&self) -> String {
        encode_user_data(self.s.user())
    }
}

/// The ticket of the tool asked for, when the effects are that request alone.
fn tool(fx: &[Effect], want: Tool) -> u64 {
    match fx {
        [Effect::Tool { ticket, tool }] if *tool == want => *ticket,
        other => panic!("{other:?}"),
    }
}

/// Enter on 取色, 窗口信息 or 剪贴板历史 asks for the tool and nothing else: the launcher stays, so the foreground
/// never leaves this program before the tool's window has it.
#[test]
fn picker_and_info_ask_for_their_tool_with_the_launcher_shown() {
    for (q, n, t) in [("取色", Named::ColorPicker, Tool::ColorPicker), ("窗口信息", Named::WindowInfo, Tool::WindowInfo), ("剪贴板历史", Named::ClipboardHistory, Tool::ClipboardHistory)] {
        let mut h = H::new(UserData::default(), &[]);
        tool(&h.run(q, n), t);
        assert!(h.s.view().picks().count() > 0, "{q}: still showing its rows");
        // Shown: a summon brings it back to the front instead of placing it again.
        let fx = h.ev(Event::Hotkey { focused: false, at: AT });
        assert!(matches!(fx[..], [Effect::Show { .. }]), "{q}: {fx:?}");
    }
}

/// `ToolOpened` hides the launcher, handing the foreground back to the window in front at summon only when asked.
#[test]
fn tool_opened_hides_with_or_without_handing_back() {
    for hand_back in [false, true] {
        let mut h = H::new(UserData::default(), &[]);
        tool(&h.run("窗口信息", Named::WindowInfo), Tool::WindowInfo);
        assert_eq!(h.ev(Event::ToolOpened { hand_back }), [Effect::Hide { restore_previous: hand_back }]);
    }
}

/// Once hidden, `ToolOpened` does nothing: a tool that ends after the launcher hid gives back by itself.
#[test]
fn tool_opened_does_nothing_when_hidden() {
    let mut h = H::new(UserData::default(), &[]);
    tool(&h.run("取色", Named::ColorPicker), Tool::ColorPicker);
    h.ev(Event::ToolOpened { hand_back: false });
    assert_eq!(h.ev(Event::ToolOpened { hand_back: true }), []);
    assert_eq!(h.ev(Event::ToolOpened { hand_back: false }), []);
}

/// REQ-335: the history entry is the history hotkey's switch. The launcher does not hide for it; the switch's
/// deactivation hides it without giving the foreground back, and the history's appearance is the run's success.
#[test]
fn history_switches_without_hiding() {
    let mut h = H::new(UserData::default(), &[]);
    let ticket = tool(&h.run("jtb", Named::ClipboardHistory), Tool::ClipboardHistory);
    assert_eq!(h.ev(Event::Deactivated), [Effect::Hide { restore_previous: false }]);
    assert_eq!(h.ev(Event::ActionFinished { ticket, outcome: ActionOutcome::Done }), [Effect::SaveUserData]);
    assert_eq!(h.s.user().recents, [key(Named::ClipboardHistory)]);
}

/// REQ-336: screenshot hides first, without giving the foreground back since the snipping tool's window takes it,
/// then runs through the system.
#[test]
fn screenshot_hides_for_a_window_of_its_own() {
    let mut h = H::new(UserData::default(), &[]);
    let fx = h.run("截图", Named::Screenshot);
    assert_eq!(fx, [Effect::Hide { restore_previous: false }, Effect::Run { ticket: 1, action: Action::Named(Named::Screenshot) }]);
    assert_eq!(h.ev(Event::ActionFinished { ticket: 1, outcome: ActionOutcome::Done }), [Effect::SaveUserData]);
    assert_eq!(h.s.user().recents, [key(Named::Screenshot)]);
}

/// REQ-337: a picked colour is recorded and learned as any named action that ran, then noticed with its value.
#[test]
fn a_picked_colour_is_recent_learned_and_noticed() {
    let mut h = H::new(UserData::default(), &[]);
    let ticket = tool(&h.run("quse", Named::ColorPicker), Tool::ColorPicker);
    h.ev(Event::ToolOpened { hand_back: false });
    let c = Rgb(0x1E, 0x90, 0xFF);
    let fx = h.ev(Event::ActionFinished { ticket, outcome: ActionOutcome::Picked(c) });
    assert_eq!(fx, [Effect::SaveUserData, Effect::Notify(Notice::ColorCopied(c))]);
    assert_eq!(h.s.user().recents, [key(Named::ColorPicker)]);
    assert_eq!(h.s.user().history.by_query["quse"][&key(Named::ColorPicker)].count, 1);
}

/// A cancelled tool (a cancelled pick, a gate-refused history switch, a user who went elsewhere) records nothing and
/// says nothing, shown or hidden.
#[test]
fn a_cancelled_tool_records_and_shows_nothing() {
    for (q, n, t) in [("取色", Named::ColorPicker, Tool::ColorPicker), ("剪贴板历史", Named::ClipboardHistory, Tool::ClipboardHistory), ("窗口信息", Named::WindowInfo, Tool::WindowInfo)] {
        let mut h = H::new(UserData::default(), &[]);
        let before = h.user_bytes();
        let ticket = tool(&h.run(q, n), t);
        assert_eq!(h.ev(Event::ActionFinished { ticket, outcome: ActionOutcome::Cancelled }), [], "{q}: shown");
        assert_eq!(h.user_bytes(), before, "{q}");
        let ticket = tool(&h.run(q, n), t);
        h.ev(Event::ToolOpened { hand_back: false });
        assert_eq!(h.ev(Event::ActionFinished { ticket, outcome: ActionOutcome::Cancelled }), [], "{q}: hidden");
        assert_eq!(h.user_bytes(), before, "{q}");
    }
}

/// REQ-307: a failed tool gives its notice and records nothing.
#[test]
fn a_failed_tool_notices_and_records_nothing() {
    let mut h = H::new(UserData::default(), &[]);
    let before = h.user_bytes();
    for (q, n, t, failure) in [
        ("窗口信息", Named::WindowInfo, Tool::WindowInfo, Failure::NoWindow),
        ("取色", Named::ColorPicker, Tool::ColorPicker, Failure::Unsupported),
        ("取色", Named::ColorPicker, Tool::ColorPicker, Failure::NoFocus),
    ] {
        h.summon();
        let ticket = tool(&h.run(q, n), t);
        h.ev(Event::ToolOpened { hand_back: true });
        let fx = h.ev(Event::ActionFinished { ticket, outcome: ActionOutcome::Failed(failure) });
        assert_eq!(fx, [Effect::Notify(Notice::ActionFailed { action: Action::Named(n), failure })]);
        assert_eq!(h.user_bytes(), before, "{q}");
    }
    h.summon();
    h.run("截图", Named::Screenshot);
    let fx = h.ev(Event::ActionFinished { ticket: 4, outcome: ActionOutcome::Failed(Failure::Disabled) });
    assert_eq!(fx, [Effect::Notify(Notice::ActionFailed { action: Action::Named(Named::Screenshot), failure: Failure::Disabled })]);
    assert_eq!(h.user_bytes(), before);
}

/// A pinned or recent tool runs from its row as one found by name.
#[test]
fn pinned_and_recent_tools_run() {
    let user = UserData { pinned: vec![key(Named::WindowInfo)], recents: vec![key(Named::ColorPicker)], ..UserData::default() };
    let mut h = H::new(user, &[]);
    assert_eq!(h.named(), [(Named::WindowInfo, Section::Pinned), (Named::ColorPicker, Section::Recent)]);
    tool(&h.enter(), Tool::WindowInfo);
    h.ev(Event::ToolOpened { hand_back: false });
    h.summon();
    h.type_text("");
    h.ev(Event::KeyMade { key: Key::Down, composing: false, held: false, made: 0 });
    tool(&h.enter(), Tool::ColorPicker);
}

/// K-21, K-23, K-24: `jietu`, `quse` and `jtb` find their tools first.
#[test]
fn jtb_jietu_quse_find_their_tools() {
    let mut h = H::new(UserData::default(), &[]);
    for (q, n) in [("jtb", Named::ClipboardHistory), ("jietu", Named::Screenshot), ("quse", Named::ColorPicker), ("Window Info", Named::WindowInfo)] {
        h.type_text(q);
        assert_eq!(h.named().first(), Some(&(n, Section::Results)), "{q}");
    }
}

/// A tool switched off shows nowhere: not by name, not pinned, not recent (spec 2.8).
#[test]
fn a_switched_off_tool_shows_nowhere() {
    let user = UserData { pinned: vec![key(Named::ColorPicker)], recents: vec![key(Named::WindowInfo)], ..UserData::default() };
    let mut h = H::new(user, &[Named::ColorPicker, Named::WindowInfo]);
    assert_eq!(h.named(), []);
    for q in ["取色", "quse", "窗口信息", "Window Info"] {
        h.type_text(q);
        assert!(h.named().iter().all(|(n, _)| !matches!(n, Named::ColorPicker | Named::WindowInfo)), "{q}: {:?}", h.named());
    }
}
