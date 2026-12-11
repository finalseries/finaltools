//! Named actions in the launcher (03's REQ-301, REQ-304 to REQ-308, REQ-311 to REQ-315, SAFE-301, spec 2.8; K-01 to
//! K-04, K-25): found by name among entries in one order, pinned, recent and learned, switched off everywhere, and the
//! confirm step in front of sign out, restart, shut down and clear usage history. Times are explicit milliseconds.

use std::sync::Arc;

use ft_actions_core::registry::{Builtin, Named, NAMED};
use ft_launcher_core::catalog::{CatalogBuilder, EntryKey, ScanOutcome, SOURCES};
use ft_launcher_core::persist::{decode_user_data, encode_user_data};
use ft_launcher_core::placement::{Dpi, MonitorInfo, PlaceInput, PointPx, RectPx};
use ft_launcher_core::session::{
    Action, ActionOutcome, ActionSettings, Choice, Command, Confirm, Effect, Event, Failure, Key, MenuItem, Notice, Pick, Section,
    Session, Spot,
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

/// The message clock of the tests starts close to its wrap, so the step's times cross it.
const CLOCK_START: u32 = u32::MAX - 2_000;

struct H {
    s: Session,
    now: u64,
    /// The message clock: when input is made, in milliseconds, wrapping.
    msg: u32,
    /// As the window does: a step that opens is painted and reported shown before the next input.
    paint: bool,
}

impl H {
    /// A shown session with every source scanned, these user items, every action on.
    fn new(user: UserData, items: &[&str]) -> H {
        H::with(user, items, ActionSettings::default())
    }

    fn with(user: UserData, items: &[&str], actions: ActionSettings) -> H {
        H::from(Session::with_actions(Settings::default(), user, monitors(), actions), items)
    }

    fn from(s: Session, items: &[&str]) -> H {
        let mut h = H { s, now: 1_000, msg: CLOCK_START, paint: true };
        let mut b = CatalogBuilder::new();
        for src in SOURCES {
            b.apply(src, ScanOutcome::Ok(Vec::new()));
        }
        h.ev(Event::CatalogReady(Arc::new(b.build())));
        for p in items {
            h.ev(Event::Command(Command::AddUserItem { path: (*p).into(), is_dir: false }));
        }
        h.ev(Event::Hotkey { focused: false, at: AT });
        h
    }

    /// One event, `after` milliseconds after the last. A key or press is made when it is handled; a step it opens is
    /// shown at once, as the window paints it before taking more input.
    fn at(&mut self, after: u64, mut e: Event) -> Vec<Effect> {
        self.now += after;
        self.msg = self.msg.wrapping_add(after as u32);
        if let Event::KeyMade { made, .. } | Event::Pressed { made, .. } = &mut e {
            *made = self.msg;
        }
        let fx = self.s.handle(self.now, e);
        if let (true, Some(step)) = (self.paint, self.s.confirm_unshown()) {
            assert!(self.s.handle(self.now, Event::StepShown { step, at: self.msg }).is_empty());
        }
        fx
    }

    /// One event as given, handled `after` milliseconds after the last: its made time is its own.
    fn raw(&mut self, after: u64, e: Event) -> Vec<Effect> {
        self.now += after;
        self.s.handle(self.now, e)
    }

    fn ev(&mut self, e: Event) -> Vec<Effect> {
        self.at(1, e)
    }

    fn type_text(&mut self, text: &str) -> Vec<Effect> {
        self.ev(Event::TextChanged(text.into()))
    }

    fn key(&mut self, k: Key) -> Vec<Effect> {
        self.ev(Event::KeyMade { key: k, composing: false, held: false, made: 0 })
    }

    fn summon(&mut self) {
        self.ev(Event::Hotkey { focused: false, at: AT });
    }

    /// What each selectable line shows, in display order: an entry's name, or an action's.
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

    /// The pick that shows this named action.
    fn pick_of(&self, n: Named) -> usize {
        self.s
            .view()
            .picks()
            .position(|(_, p)| matches!(p, Pick::Action(a) if a.action == Action::Named(n)))
            .unwrap_or_else(|| panic!("{n:?} is shown: {:?}", self.picks()))
    }

    /// Selects the row of this named action with the arrow keys and opens it with Enter.
    fn enter_on(&mut self, n: Named) -> Vec<Effect> {
        let target = self.pick_of(n);
        while self.s.view().selected != Some(target) {
            self.key(Key::Down);
        }
        self.key(Key::Enter)
    }

    fn user_bytes(&self) -> String {
        encode_user_data(self.s.user())
    }
}

fn ran(fx: &[Effect]) -> Option<(u64, Named)> {
    fx.iter().find_map(|e| match e {
        Effect::Run { ticket, action: Action::Named(n) } => Some((*ticket, *n)),
        _ => None,
    })
}

fn asking(n: Named, choice: Choice) -> Option<Confirm> {
    Some(Confirm { action: n, choice })
}

fn off(named: &[Named]) -> ActionSettings {
    let mut s = ActionSettings::default();
    s.disabled.extend(named.iter().map(|n| Builtin::from(*n)));
    s
}

fn pinned(list: &[Named]) -> UserData {
    UserData { pinned: list.iter().map(|n| key(*n)).collect(), ..UserData::default() }
}

/// K-01: `suoping` finds 锁屏 first; Enter hides, gives the focus back and runs it without a confirm step.
#[test]
fn k01_suoping_finds_lock_and_enter_runs_it() {
    let mut h = H::new(UserData::default(), &[]);
    h.type_text("suoping");
    assert_eq!(h.named(), [(Named::Lock, Section::Results)]);
    assert_eq!(h.s.view().selected, Some(0), "REQ-301: the first line of the area");
    let fx = h.key(Key::Enter);
    assert_eq!(fx, [Effect::Hide { restore_previous: true }, Effect::Run { ticket: 1, action: Action::Named(Named::Lock) }]);
    assert_eq!(h.s.confirm(), None);
}

/// REQ-308: every name of every named action finds it, the four tools included.
#[test]
fn every_lookup_name_finds_its_action() {
    let mut h = H::new(UserData::default(), &[]);
    for row in &NAMED {
        for name in row.names {
            h.type_text(name);
            let found = h.named().iter().any(|(n, _)| *n == row.action);
            assert!(found, "{name}: {:?}", h.picks());
        }
    }
}

/// The second line's source: the synonym the match went through, with the highlights in it; none through the
/// display name, whose characters carry the highlights then.
#[test]
fn a_row_keeps_the_name_it_was_found_by() {
    let mut h = H::new(UserData::default(), &[]);
    h.type_text("reboot");
    let a = &h.s.view().actions[0];
    assert_eq!((a.action.clone(), a.matched.as_deref(), a.highlights.clone()), (Action::Named(Named::Restart), Some("Reboot"), vec![0, 1, 2, 3, 4, 5]));
    h.type_text("cq");
    let a = &h.s.view().actions[0];
    assert_eq!((a.action.clone(), a.matched.as_deref(), a.highlights.clone()), (Action::Named(Named::Restart), None, vec![0, 1]));
}

/// 03's 1.3 ③: entries and named actions share 01's order: the level, the shorter name, and above both what was
/// learned for the query (REQ-56), with the higher count first.
#[test]
fn named_actions_rank_among_entries_by_the_01_order() {
    let mut h = H::new(UserData::default(), &[r"D:\docs\sleepy.txt", r"D:\docs\a sleep.txt"]);
    h.type_text("slee");
    assert_eq!(h.picks()[..3], ["睡眠", "sleepy.txt", "a sleep.txt"], "prefix before a later word; the shorter display name first");
    for _ in 0..2 {
        h.summon();
        h.type_text("slee");
        let target = h.picks().iter().position(|p| p == "sleepy.txt").expect("shown");
        while h.s.view().selected != Some(target) {
            h.key(Key::Down);
        }
        let ticket = h
            .key(Key::Enter)
            .iter()
            .find_map(|e| match e {
                Effect::Launch { ticket, .. } => Some(*ticket),
                _ => None,
            })
            .expect("the entry launches");
        h.ev(Event::LaunchFinished { ticket, outcome: ft_launcher_core::session::LaunchOutcome::Started });
    }
    h.summon();
    h.type_text("slee");
    assert_eq!(h.picks()[..2], ["sleepy.txt", "睡眠"], "the entry learned for the query comes first");
    for _ in 0..3 {
        h.summon();
        h.type_text("slee");
        let (ticket, _) = ran(&h.enter_on(Named::Sleep)).expect("sleep runs");
        h.ev(Event::ActionFinished { ticket, outcome: ActionOutcome::Done });
    }
    h.summon();
    h.type_text("slee");
    assert_eq!(h.picks()[..2], ["睡眠", "sleepy.txt"], "learned more often, the action comes first");
}

/// REQ-305: a named action that ran is recent and learned for its query, and saved; from the pinned or recent area
/// it is recent without a query.
#[test]
fn a_done_named_action_becomes_recent_and_learns() {
    let mut h = H::new(UserData::default(), &[]);
    h.type_text("sm");
    let (ticket, n) = ran(&h.enter_on(Named::Sleep)).expect("sleep runs");
    assert_eq!(n, Named::Sleep);
    let fx = h.ev(Event::ActionFinished { ticket, outcome: ActionOutcome::Done });
    assert_eq!(fx, [Effect::SaveUserData], "hidden: saved, no redraw");
    assert_eq!(h.s.user().recents, [key(Named::Sleep)]);
    assert_eq!(h.s.user().history.by_query["sm"][&key(Named::Sleep)].count, 1);
    h.summon();
    h.type_text("");
    assert_eq!(h.named(), [(Named::Sleep, Section::Recent)]);
    let (ticket, _) = ran(&h.key(Key::Enter)).expect("runs from the recent area");
    h.ev(Event::ActionFinished { ticket, outcome: ActionOutcome::Done });
    assert_eq!(h.s.user().history.total(&key(Named::Sleep)), 2);
    assert_eq!(h.s.user().history.by_query["sm"][&key(Named::Sleep)].count, 1, "no query from the recent area");
}

#[test]
fn a_failed_power_action_notifies_and_records_nothing() {
    let mut h = H::new(UserData::default(), &[]);
    let before = h.user_bytes();
    h.type_text("睡眠");
    let (ticket, _) = ran(&h.key(Key::Enter)).expect("runs");
    let failure = Failure::Unsupported;
    let fx = h.ev(Event::ActionFinished { ticket, outcome: ActionOutcome::Failed(failure) });
    assert_eq!(fx, [Effect::Notify(Notice::ActionFailed { action: Action::Named(Named::Sleep), failure })]);
    assert_eq!(h.user_bytes(), before);
    for failure in [Failure::Unsaved, Failure::DevelopmentBuild, Failure::Refused] {
        h.summon();
        h.type_text("注销");
        h.key(Key::Enter);
        h.key(Key::Down);
        let (ticket, _) = ran(&h.key(Key::Enter)).expect("runs after the confirm");
        let fx = h.ev(Event::ActionFinished { ticket, outcome: ActionOutcome::Failed(failure) });
        assert_eq!(fx, [Effect::Notify(Notice::ActionFailed { action: Action::Named(Named::SignOut), failure })]);
        assert_eq!(h.user_bytes(), before, "{failure:?}");
    }
}

/// K-02, K-03, REQ-311: Enter on 关机 shows the step with Cancel selected; a held Enter's repeats and every arrow
/// repeat do nothing; Esc closes it and then follows 01's rule (the text is cleared).
#[test]
fn k02_k03_the_step_asks_with_cancel_selected_and_a_held_enter_never_confirms() {
    let mut h = H::new(UserData::default(), &[]);
    h.type_text("关机");
    let fx = h.key(Key::Enter);
    assert_eq!(fx, [Effect::Redraw]);
    assert_eq!(h.s.confirm(), asking(Named::ShutDown, Choice::Cancel));
    assert!(h.s.visible());
    for k in [Key::Enter, Key::Down, Key::Up, Key::Enter] {
        for _ in 0..60 {
            assert!(h.at(33, Event::KeyMade { key: k, composing: false, held: true, made: 0 }).is_empty(), "{k:?} held");
        }
    }
    assert_eq!(h.s.confirm(), asking(Named::ShutDown, Choice::Cancel), "K-03: still asking");
    // Escape cancels even held (review B7): cancelling needs no proof.
    let fx = h.at(33, Event::KeyMade { key: Key::Escape, composing: false, held: true, made: 0 });
    assert_eq!(fx, [Effect::Redraw, Effect::SetText(String::new()), Effect::Redraw]);
    assert_eq!(h.s.confirm(), None);
    assert!(h.s.visible() && h.s.text().is_empty(), "01's REQ-04: the text is cleared");
    assert_eq!(h.key(Key::Escape), [Effect::Hide { restore_previous: true }], "then the window hides");
}

#[test]
fn down_then_enter_proceeds_and_enter_on_cancel_cancels() {
    let mut h = H::new(UserData::default(), &[]);
    h.type_text("关机");
    h.key(Key::Enter);
    assert_eq!(h.key(Key::Enter), [Effect::Redraw], "Enter on Cancel closes the step");
    assert_eq!((h.s.confirm(), h.s.visible()), (None, true));
    h.key(Key::Enter);
    h.key(Key::Down);
    assert_eq!(h.s.confirm(), asking(Named::ShutDown, Choice::Proceed));
    h.key(Key::Up);
    h.key(Key::Up);
    assert_eq!(h.s.confirm(), asking(Named::ShutDown, Choice::Proceed), "the two choices toggle");
    let fx = h.key(Key::Enter);
    assert_eq!(fx, [Effect::Hide { restore_previous: true }, Effect::Run { ticket: 1, action: Action::Named(Named::ShutDown) }]);
    assert_eq!(h.s.confirm(), None);
}

/// A composing key belongs to the input method: it neither moves nor takes a choice.
#[test]
fn a_composing_key_does_nothing_in_the_step() {
    let mut h = H::new(UserData::default(), &[]);
    h.type_text("关机");
    h.key(Key::Enter);
    h.key(Key::Down);
    for k in [Key::Enter, Key::Down, Key::Escape] {
        assert!(h.ev(Event::KeyMade { key: k, composing: true, held: false, made: 0 }).is_empty(), "{k:?}");
    }
    assert_eq!(h.s.confirm(), asking(Named::ShutDown, Choice::Proceed));
}

/// K-04, REQ-305, SAFE-301: from the pinned and the recent area the step comes first too.
#[test]
fn k04_pinned_and_recent_restart_ask_too() {
    let user = UserData { recents: vec![key(Named::SignOut)], ..pinned(&[Named::Restart]) };
    let mut h = H::new(user, &[]);
    assert_eq!(h.named(), [(Named::Restart, Section::Pinned), (Named::SignOut, Section::Recent)]);
    assert_eq!(h.key(Key::Enter), [Effect::Redraw]);
    assert_eq!(h.s.confirm(), asking(Named::Restart, Choice::Cancel));
    assert_eq!(h.key(Key::Enter), [Effect::Redraw], "Enter on Cancel closes it");
    h.key(Key::Down);
    assert_eq!(h.key(Key::Enter), [Effect::Redraw]);
    assert_eq!(h.s.confirm(), asking(Named::SignOut, Choice::Cancel));
    assert_eq!(h.ev(Event::RowClicked(0)), [Effect::Redraw], "a click on a row cancels the step and opens nothing");
    assert_eq!(h.s.confirm(), None);
    assert_eq!(h.ev(Event::RowClicked(0)), [Effect::Redraw], "a click on the pinned 重启 asks");
    assert_eq!(h.s.confirm(), asking(Named::Restart, Choice::Cancel));
    h.key(Key::Down);
    let (_, n) = ran(&h.key(Key::Enter)).expect("runs");
    assert_eq!(n, Named::Restart);
}

/// SAFE-301: a step does not survive hiding, deactivation or a summon; the next summon starts over.
#[test]
fn safe301_hide_summon_and_deactivation_void_the_step() {
    for void in [
        Event::Deactivated,
        Event::Hotkey { focused: true, at: AT },
        Event::Hotkey { focused: false, at: AT },
        Event::SecondInstance { at: AT },
    ] {
        let mut h = H::new(pinned(&[Named::ShutDown]), &[]);
        h.key(Key::Enter);
        h.key(Key::Down);
        assert_eq!(h.s.confirm(), asking(Named::ShutDown, Choice::Proceed));
        h.ev(void.clone());
        assert_eq!(h.s.confirm(), None, "{void:?}");
        h.summon();
        assert_eq!(h.s.confirm(), None, "{void:?}: summoned again");
        assert_eq!(ran(&h.key(Key::Enter)), None, "{void:?}: Enter asks again");
        assert_eq!(h.s.confirm(), asking(Named::ShutDown, Choice::Cancel));
    }
}

/// Typing, menus and a drag close the step; a row click, menu or menu choice is swallowed by it.
#[test]
fn typing_menus_and_a_drag_cancel() {
    let cases: Vec<(Event, bool)> = vec![
        (Event::TextChanged("关机x".into()), true),
        (Event::RowClicked(0), false),
        (Event::RowMenu(0), false),
        (Event::WindowMenu, false),
        (Event::WindowMenuChosen(ft_launcher_core::session::WindowItem::ClearHistory), false),
        (Event::MenuChosen { key: key(Named::ShutDown), item: MenuItem::Unpin }, false),
        (Event::DragEnded { top_left: PointPx { x: 10, y: 10 }, monitor: 0 }, true),
    ];
    for (e, goes_on) in cases {
        let mut h = H::new(pinned(&[Named::ShutDown]), &[]);
        h.key(Key::Enter);
        h.key(Key::Down);
        let before = h.user_bytes();
        let fx = h.ev(e.clone());
        assert_eq!(h.s.confirm(), None, "{e:?}");
        assert_eq!(fx[0], Effect::Redraw, "{e:?}: the step closes first");
        if !goes_on {
            assert_eq!(fx, [Effect::Redraw], "{e:?}: nothing else");
            assert_eq!(h.user_bytes(), before, "{e:?}");
        }
        assert!(ran(&fx).is_none());
    }
}

/// What arrives from elsewhere while the step shows leaves it as it is.
#[test]
fn catalog_settings_and_commands_keep_the_step() {
    let mut h = H::new(pinned(&[Named::ShutDown]), &[r"D:\docs\a.txt"]);
    h.key(Key::Enter);
    h.key(Key::Down);
    let mut b = CatalogBuilder::new();
    for src in SOURCES {
        b.apply(src, ScanOutcome::Ok(Vec::new()));
    }
    for e in [
        Event::CatalogReady(Arc::new(b.build())),
        Event::UserItemsChecked(vec![]),
        Event::HotkeyRegistered { ok: true },
        Event::SettingsChanged(Settings { show_recents: false, ..Settings::default() }),
        Event::MonitorsChanged(monitors()),
        Event::Command(Command::AddAlias { key: EntryKey::for_user_item(r"D:\docs\a.txt"), alias: "x".into() }),
        Event::ActionSettingsChanged(off(&[Named::Restart])),
        Event::ActionFinished { ticket: 99, outcome: ActionOutcome::Done },
    ] {
        h.ev(e.clone());
        assert_eq!(h.s.confirm(), asking(Named::ShutDown, Choice::Proceed), "{e:?}");
    }
    h.ev(Event::ActionSettingsChanged(off(&[Named::ShutDown])));
    assert_eq!(h.s.confirm(), None, "switching the asked action off closes its step");
}

/// REQ-315: after its confirm, clear usage history hides with the focus given back, clears recents and learning,
/// keeps the pins, saves, and runs nothing through the system or records itself.
#[test]
fn clear_usage_history_clears_after_confirm_and_records_nothing() {
    let mut user = pinned(&[Named::Lock]);
    user.record_open(Some("x"), &key(Named::Sleep));
    user.record_open(Some("x"), &key(Named::Sleep));
    let mut h = H::new(user, &[]);
    h.type_text("清空使用历史");
    assert_eq!(h.key(Key::Enter), [Effect::Redraw]);
    assert_eq!(h.s.confirm(), asking(Named::ClearUsageHistory, Choice::Cancel));
    assert!(!h.s.user().recents.is_empty(), "nothing before the confirm");
    h.key(Key::Down);
    let fx = h.key(Key::Enter);
    assert_eq!(fx, [Effect::Hide { restore_previous: true }, Effect::SaveUserData]);
    let u = h.s.user();
    assert!(u.recents.is_empty() && u.history.totals.is_empty() && u.history.by_query.is_empty());
    assert_eq!(u.pinned, [key(Named::Lock)], "pins stay");
}

/// K-25, spec 2.8: a switched-off action shows nowhere, its pin and recent are kept, and it is back when switched on.
#[test]
fn k25_a_disabled_action_is_hidden_everywhere() {
    let user = UserData { recents: vec![key(Named::ShutDown), key(Named::Lock)], ..pinned(&[Named::ShutDown, Named::Restart]) };
    let mut h = H::with(user, &[], off(&[Named::ShutDown]));
    assert_eq!(h.named(), [(Named::Restart, Section::Pinned), (Named::Lock, Section::Recent)]);
    for q in ["关机", "Shutdown", "guanji", "gj"] {
        h.type_text(q);
        assert!(h.named().is_empty(), "K-25 {q}: {:?}", h.picks());
    }
    h.ev(Event::ActionSettingsChanged(ActionSettings::default()));
    h.type_text("");
    assert_eq!(
        h.named(),
        [(Named::ShutDown, Section::Pinned), (Named::Restart, Section::Pinned), (Named::Lock, Section::Recent)],
        "skipped, not dropped"
    );
    h.type_text("关机");
    assert_eq!(h.named(), [(Named::ShutDown, Section::Results)]);
}

/// The four tools show as the other named actions do: a stored pin or recent of theirs shows, they can be pinned,
/// and their names find them (REQ-304, REQ-305).
#[test]
fn the_four_tools_show_pin_and_recent() {
    let user = UserData { recents: vec![key(Named::ClipboardHistory), key(Named::ColorPicker)], ..pinned(&[Named::WindowInfo]) };
    let mut h = H::new(user, &[]);
    assert_eq!(
        h.named(),
        [(Named::WindowInfo, Section::Pinned), (Named::ClipboardHistory, Section::Recent), (Named::ColorPicker, Section::Recent)]
    );
    let before = h.user_bytes();
    h.ev(Event::Command(Command::Pin(key(Named::Screenshot))));
    assert_ne!(h.user_bytes(), before, "pinned");
    assert_eq!(h.named()[..2], [(Named::WindowInfo, Section::Pinned), (Named::Screenshot, Section::Pinned)]);
    for (q, n) in [("截图", Named::Screenshot), ("取色", Named::ColorPicker), ("窗口信息", Named::WindowInfo), ("剪贴板历史", Named::ClipboardHistory), ("Screenshot", Named::Screenshot)] {
        h.type_text(q);
        assert_eq!(h.named().first(), Some(&(n, Section::Results)), "{q}");
    }
}

/// 01's tests keep their premise: a session from `new` shows no named action, typed or pinned.
#[test]
fn a_session_from_new_still_shows_no_named_action() {
    let mut h = H::from(Session::new(Settings::default(), pinned(&[Named::Lock]), monitors()), &[]);
    assert!(h.named().is_empty());
    for q in ["suoping", "关机", "Lock Screen", "清空使用历史"] {
        h.type_text(q);
        assert!(h.named().is_empty(), "{q}");
    }
}

/// REQ-304: a named row's menu has pin or unpin, and removal from the recent area there; no location, no
/// administrator, no alias. A content row still has none.
#[test]
fn a_named_row_menu_has_pin_and_recent_removal_only() {
    let mut h = H::new(UserData { recents: vec![key(Named::Lock)], ..UserData::default() }, &[]);
    let fx = h.ev(Event::RowMenu(0));
    assert_eq!(fx, [Effect::Redraw, Effect::ShowMenu { key: key(Named::Lock), items: vec![MenuItem::Pin, MenuItem::RemoveFromRecents] }]);
    h.ev(Event::MenuChosen { key: key(Named::Lock), item: MenuItem::Pin });
    assert_eq!(h.s.user().pinned, [key(Named::Lock)]);
    assert_eq!(h.named(), [(Named::Lock, Section::Pinned)]);
    let fx = h.ev(Event::RowMenu(0));
    assert_eq!(fx, [Effect::Redraw, Effect::ShowMenu { key: key(Named::Lock), items: vec![MenuItem::Unpin] }]);
    h.ev(Event::MenuChosen { key: key(Named::Lock), item: MenuItem::AddAlias });
    assert!(h.s.user().aliases.is_empty(), "an item not offered does nothing");
    h.ev(Event::RowMenu(0));
    h.ev(Event::MenuChosen { key: key(Named::Lock), item: MenuItem::Unpin });
    assert!(h.s.user().pinned.is_empty());
    h.ev(Event::Command(Command::AddAlias { key: key(Named::Lock), alias: "lk".into() }));
    assert!(h.s.user().aliases.is_empty(), "no aliases on named actions");
    h.type_text("suoping");
    let fx = h.ev(Event::RowMenu(0));
    assert_eq!(fx, [Effect::Redraw, Effect::ShowMenu { key: key(Named::Lock), items: vec![MenuItem::Pin] }], "in the results");
    h.ev(Event::MenuChosen { key: key(Named::Lock), item: MenuItem::RemoveFromRecents });
    assert_eq!(h.s.user().recents, [key(Named::Lock)], "not offered there");
}

#[test]
fn content_rows_still_have_no_menu() {
    let mut h = H::new(UserData::default(), &[]);
    h.type_text("github.com");
    assert!(h.ev(Event::RowMenu(0)).is_empty());
}

#[test]
fn named_keys_round_trip_and_content_ids_do_not_parse() {
    for row in &NAMED {
        assert_eq!(key(row.action).named(), Some(row.action));
        assert_eq!(key(row.action).as_str(), format!("action|{}", row.id));
    }
    for k in ["action|open-url", "action|web-search", "action|", "action|LOCK", "item|action|lock", "lock"] {
        assert_eq!(EntryKey::new(k).named(), None, "{k}");
    }
}

/// A pin and a recent of a named action are stored as keys and come back after a restart.
#[test]
fn a_named_pin_survives_a_restart() {
    let mut h = H::new(UserData::default(), &[]);
    h.type_text("chongqi");
    h.ev(Event::RowMenu(0));
    h.ev(Event::MenuChosen { key: key(Named::Restart), item: MenuItem::Pin });
    let stored = decode_user_data(&h.user_bytes()).expect("reads back");
    let h = H::new(stored, &[]);
    assert_eq!(h.named(), [(Named::Restart, Section::Pinned)]);
}

// ------------------------------------------------------------------------------------------------- clicks

/// A shown session with 重启 and 关机 pinned: pick 0 is 重启, pick 1 is 关机.
fn two_pins() -> H {
    H::new(pinned(&[Named::Restart, Named::ShutDown]), &[])
}

/// A press made when it is handled ([`H::at`] stamps it).
fn press(spot: Spot, double: bool, dc: u32) -> Event {
    Event::Pressed { spot, double, double_click_ms: dc, made: 0 }
}

fn press_made(spot: Spot, double: bool, dc: u32, made: u32) -> Event {
    Event::Pressed { spot, double, double_click_ms: dc, made }
}

fn key_made(key: Key, made: u32) -> Event {
    Event::KeyMade { key, composing: false, held: false, made }
}

const PROCEED: Spot = Spot::Choice(Choice::Proceed);
const CANCEL: Spot = Spot::Choice(Choice::Cancel);

/// A click on the pinned 关机 opens the step; the release of the press that opened it is that click's own.
fn click_open(h: &mut H, dc: u32) {
    h.at(0, press(Spot::Elsewhere, false, dc));
    assert_eq!(h.at(90, Event::RowClicked(1)), [Effect::Redraw]);
    assert_eq!(h.s.confirm(), asking(Named::ShutDown, Choice::Cancel));
}

/// A double-click on the row: the second press is Windows's double-click and lands on the proceed line. It cancels,
/// and its release opens nothing in the rows it uncovers.
#[test]
fn a_double_click_cancels_and_its_release_opens_nothing() {
    for dc in [500, 900] {
        let mut h = two_pins();
        click_open(&mut h, dc);
        assert_eq!(h.at(60, press(PROCEED, true, dc)), [Effect::Redraw], "{dc}");
        assert_eq!(h.s.confirm(), None);
        assert!(h.at(80, Event::RowClicked(1)).is_empty(), "{dc}: swallowed");
        assert!(h.s.visible() && h.s.confirm().is_none());
    }
}

/// A press Windows flags as a double-click cancels however long after the step opened it comes.
#[test]
fn a_late_double_flagged_press_cancels() {
    for dc in [500, 900] {
        let mut h = two_pins();
        click_open(&mut h, dc);
        assert_eq!(h.at(u64::from(dc) * 3, press(PROCEED, true, dc)), [Effect::Redraw], "{dc}");
        assert_eq!(h.s.confirm(), None);
        assert!(h.at(80, Event::Released { spot: PROCEED }).is_empty(), "{dc}: the step is gone");
        assert!(h.s.visible());
    }
}

/// A plain press sooner than the double-click time after the step opened cancels, wherever it lands.
#[test]
fn a_fast_plain_press_cancels() {
    for dc in [500, 900] {
        for spot in [PROCEED, CANCEL, Spot::Elsewhere] {
            let mut h = two_pins();
            click_open(&mut h, dc);
            h.at(u64::from(dc) - 1, press(spot, false, dc));
            assert_eq!(h.s.confirm(), None, "{dc} {spot:?}");
            assert!(h.at(50, Event::Released { spot }).is_empty());
        }
    }
}

/// Amendment 1: the guard runs from when the step opened, not from the opening press. A first click held longer
/// than the double-click time, then a quick second click, does not confirm.
#[test]
fn a_slow_first_click_then_a_quick_second_click_does_not_confirm() {
    for dc in [500, 900] {
        let mut h = two_pins();
        h.at(0, press(Spot::Elsewhere, false, dc));
        h.at(u64::from(dc) + 200, Event::RowClicked(1));
        assert_eq!(h.s.confirm(), asking(Named::ShutDown, Choice::Cancel));
        let fx = h.at(80, press(PROCEED, false, dc));
        assert_eq!(fx, [Effect::Redraw]);
        let fx = h.at(60, Event::RowClicked(1));
        assert!(fx.is_empty() && h.s.confirm().is_none(), "{dc}: {fx:?}");
    }
}

/// Amendment 1: a step opened by a release whose press never arrived is guarded the same way.
#[test]
fn a_step_opened_by_a_release_without_its_press_takes_no_quick_press() {
    for dc in [500, 900] {
        let mut h = two_pins();
        assert_eq!(h.at(0, Event::RowClicked(1)), [Effect::Redraw]);
        h.at(40, press(PROCEED, false, dc));
        let fx = h.at(40, Event::Released { spot: PROCEED });
        assert!(ran(&fx).is_none() && h.s.confirm().is_none(), "{dc}: {fx:?}");
    }
}

/// An Enter-opened step is guarded too: a click right after Enter does not confirm.
#[test]
fn an_enter_opened_step_takes_no_quick_press() {
    let mut h = two_pins();
    h.key(Key::Down);
    h.key(Key::Enter);
    h.at(300, press(PROCEED, false, 500));
    assert!(ran(&h.at(50, Event::Released { spot: PROCEED })).is_none());
    assert_eq!(h.s.confirm(), None);
}

/// A plain press at the double-click time after the step opened, released on the proceed line, runs it.
#[test]
fn a_fresh_press_and_release_on_proceed_proceeds() {
    for dc in [500, 900] {
        let mut h = two_pins();
        click_open(&mut h, dc);
        assert!(h.at(u64::from(dc), press(PROCEED, false, dc)).is_empty(), "{dc}: armed");
        let fx = h.at(120, Event::Released { spot: PROCEED });
        assert_eq!(fx, [Effect::Hide { restore_previous: true }, Effect::Run { ticket: 1, action: Action::Named(Named::ShutDown) }], "{dc}");
    }
}

#[test]
fn a_slow_setting_holds_a_press_at_800() {
    let mut h = two_pins();
    click_open(&mut h, 900);
    h.at(800, press(PROCEED, false, 900));
    assert!(ran(&h.at(50, Event::Released { spot: PROCEED })).is_none());
}

/// Press and release must both be on the proceed line; anything else closes the step.
#[test]
fn a_press_and_release_on_different_places_cancel() {
    for (down, up) in [(CANCEL, PROCEED), (PROCEED, CANCEL), (PROCEED, Spot::Elsewhere), (CANCEL, CANCEL)] {
        let mut h = two_pins();
        click_open(&mut h, 500);
        h.at(600, press(down, false, 500));
        assert_eq!(h.s.confirm(), asking(Named::ShutDown, Choice::Cancel), "{down:?}: armed, still open");
        let fx = h.at(80, Event::Released { spot: up });
        assert_eq!(fx, [Effect::Redraw], "{down:?} {up:?}");
        assert_eq!(h.s.confirm(), None);
    }
}

/// A release with no press of its own while the step shows does nothing.
#[test]
fn a_release_without_its_press_does_nothing() {
    let mut h = two_pins();
    click_open(&mut h, 500);
    assert!(h.at(700, Event::Released { spot: PROCEED }).is_empty());
    assert_eq!(h.s.confirm(), asking(Named::ShutDown, Choice::Cancel));
}

/// A press elsewhere (the input row, the input box, the notice) cancels; that click's release on a row opens nothing.
#[test]
fn a_press_elsewhere_cancels_and_swallows_its_release() {
    let mut h = two_pins();
    click_open(&mut h, 500);
    assert_eq!(h.at(900, press(Spot::Elsewhere, false, 500)), [Effect::Redraw]);
    assert!(h.at(60, Event::RowClicked(0)).is_empty());
    assert_eq!(h.s.confirm(), None);
    h.at(900, press(Spot::Elsewhere, false, 500));
    assert_eq!(h.at(60, Event::RowClicked(0)), [Effect::Redraw], "the next click is a click again");
    assert_eq!(h.s.confirm(), asking(Named::Restart, Choice::Cancel));
}

/// A third fast click finds no step: it opens the step again at most, with Cancel selected.
#[test]
fn a_third_fast_click_finds_no_step() {
    let mut h = two_pins();
    click_open(&mut h, 500);
    h.at(60, press(PROCEED, true, 500));
    h.at(60, Event::RowClicked(1));
    h.at(60, press(Spot::Elsewhere, false, 500));
    assert_eq!(h.at(60, Event::RowClicked(1)), [Effect::Redraw]);
    assert_eq!(h.s.confirm(), asking(Named::ShutDown, Choice::Cancel));
    h.at(60, press(PROCEED, false, 500));
    assert!(ran(&h.at(60, Event::Released { spot: PROCEED })).is_none());
}

// ------------------------------------------------------------------------------------- made, handled, shown

/// Opens the step on the pinned 关机 with Enter, made at `h.msg`, and leaves it unreported on the screen.
fn open_unshown(h: &mut H) -> u64 {
    h.paint = false;
    h.key(Key::Down);
    h.key(Key::Enter);
    assert_eq!(h.s.confirm(), asking(Named::ShutDown, Choice::Cancel));
    h.s.confirm_unshown().expect("not shown yet")
}

/// Review 1: a press made while the old results showed, handled long after the step is on the screen, is judged by
/// when it was made: it cancels, and its release opens nothing. Measured by when it was handled, it would arm.
#[test]
fn a_press_made_before_the_step_showed_never_chooses() {
    for dc in [500u32, 900] {
        let mut h = two_pins();
        let step = open_unshown(&mut h);
        let opened = h.msg;
        let shown = opened.wrapping_add(300);
        let made = opened.wrapping_add(100);
        assert!(h.raw(5_000, Event::StepShown { step, at: shown }).is_empty());
        assert_eq!(h.raw(1, press_made(PROCEED, false, dc, made)), [Effect::Redraw], "{dc}: cancelled");
        assert_eq!(h.s.confirm(), None);
        assert!(h.raw(1, Event::RowClicked(1)).is_empty(), "{dc}: its release opens nothing");
    }
}

/// Review 1: made after the step showed but sooner than the double-click time, handled much later: it cancels too.
#[test]
fn a_press_made_soon_after_the_step_showed_is_early_however_late_it_is_handled() {
    let mut h = two_pins();
    let step = open_unshown(&mut h);
    let shown = h.msg.wrapping_add(50);
    h.raw(1, Event::StepShown { step, at: shown });
    assert_eq!(h.raw(9_000, press_made(PROCEED, false, 500, shown.wrapping_add(499))), [Effect::Redraw]);
    assert_eq!(h.s.confirm(), None);
    // The control: made at the double-click time after it showed, it arms.
    let mut h = two_pins();
    let step = open_unshown(&mut h);
    let shown = h.msg.wrapping_add(50);
    h.raw(1, Event::StepShown { step, at: shown });
    assert!(h.raw(1, press_made(PROCEED, false, 500, shown.wrapping_add(500))).is_empty(), "made at the double-click time: armed");
    let fx = h.raw(9_000, Event::Released { spot: PROCEED });
    assert_eq!(ran(&fx).map(|(_, n)| n), Some(Named::ShutDown));
}

/// Review 1: an Enter, or an arrow then Enter, made before the step showed does not choose once it is handled.
#[test]
fn keys_made_before_the_step_showed_never_choose() {
    // Enter made before the step showed: nothing; the step stays on Cancel.
    let mut h = two_pins();
    let step = open_unshown(&mut h);
    let made = h.msg.wrapping_add(20);
    h.raw(3_000, Event::StepShown { step, at: h.msg.wrapping_add(200) });
    assert!(h.raw(1, key_made(Key::Enter, made)).is_empty());
    assert_eq!(h.s.confirm(), asking(Named::ShutDown, Choice::Cancel));

    // Down made before, Enter made after: Enter finds Cancel and closes the step.
    let mut h = two_pins();
    let step = open_unshown(&mut h);
    let shown = h.msg.wrapping_add(200);
    let down = h.msg.wrapping_add(30);
    h.raw(3_000, Event::StepShown { step, at: shown });
    assert!(h.raw(1, key_made(Key::Down, down)).is_empty(), "the arrow made before does nothing");
    let fx = h.raw(1, key_made(Key::Enter, shown.wrapping_add(10)));
    assert_eq!(fx, [Effect::Redraw]);
    assert!(ran(&fx).is_none() && h.s.confirm().is_none());

    // Down and Enter both made before, handled after: nothing at all.
    let mut h = two_pins();
    let step = open_unshown(&mut h);
    let shown = h.msg.wrapping_add(200);
    h.raw(3_000, Event::StepShown { step, at: shown });
    h.raw(1, key_made(Key::Down, h.msg.wrapping_add(30)));
    assert!(h.raw(1, key_made(Key::Enter, h.msg.wrapping_add(60))).is_empty());
    assert_eq!(h.s.confirm(), asking(Named::ShutDown, Choice::Cancel));

    // Made after: Down, then Enter, runs it (the control).
    let mut h = two_pins();
    let step = open_unshown(&mut h);
    let shown = h.msg.wrapping_add(200);
    h.raw(3_000, Event::StepShown { step, at: shown });
    h.raw(1, key_made(Key::Down, shown.wrapping_add(1)));
    let fx = h.raw(1, key_made(Key::Enter, shown.wrapping_add(5)));
    assert_eq!(ran(&fx).map(|(_, n)| n), Some(Named::ShutDown));
}

/// A step never reported on the screen takes no choice, by key or by click.
#[test]
fn a_step_not_yet_shown_takes_no_choice() {
    let mut h = two_pins();
    open_unshown(&mut h);
    let later = h.msg.wrapping_add(5_000);
    assert!(h.raw(5_000, key_made(Key::Down, later)).is_empty());
    assert!(h.raw(1, key_made(Key::Enter, later.wrapping_add(1))).is_empty());
    assert_eq!(h.s.confirm(), asking(Named::ShutDown, Choice::Cancel));
    assert_eq!(h.raw(1, press_made(PROCEED, false, 500, later.wrapping_add(2))), [Effect::Redraw], "a press cancels");
}

/// Only the report for this step counts, and only the first.
#[test]
fn a_shown_report_counts_for_its_own_step_only() {
    let mut h = two_pins();
    let step = open_unshown(&mut h);
    h.raw(1, Event::StepShown { step: step + 1, at: h.msg });
    assert_eq!(h.s.confirm_unshown(), Some(step), "another step's report");
    let shown = h.msg.wrapping_add(10);
    h.raw(1, Event::StepShown { step, at: shown });
    h.raw(1, Event::StepShown { step, at: shown.wrapping_add(3_000) });
    assert_eq!(h.s.confirm_unshown(), None);
    assert!(h.raw(1, press_made(PROCEED, false, 500, shown.wrapping_add(600))).is_empty(), "measured from the first report");
}

/// The message clock wraps: a press made after the wrap is later than a step shown before it.
#[test]
fn the_message_clock_wraps() {
    let mut h = two_pins();
    let step = open_unshown(&mut h);
    let shown = u32::MAX - 100;
    h.raw(1, Event::StepShown { step, at: shown });
    assert!(h.raw(1, press_made(PROCEED, false, 500, 450)).is_empty(), "551 ms after: armed");
    assert_eq!(ran(&h.raw(1, Event::Released { spot: PROCEED })).map(|(_, n)| n), Some(Named::ShutDown));
    let mut h = two_pins();
    let step = open_unshown(&mut h);
    h.raw(1, Event::StepShown { step, at: 300 });
    assert_eq!(h.raw(1, press_made(PROCEED, false, 500, u32::MAX - 50)), [Effect::Redraw], "made before the wrap: before");
}

/// Review B1: input made in the same tick as the shown moment cannot be ordered against it, so it is not after it:
/// Down then Enter, Enter alone, or a press, made at the shown moment, choose nothing. One tick later they do.
#[test]
fn a_tie_with_the_shown_moment_is_not_after_it() {
    for late in [0u32, 1] {
        // Down, then Enter.
        let mut h = two_pins();
        let step = open_unshown(&mut h);
        let shown = h.msg.wrapping_add(40);
        h.raw(1, Event::StepShown { step, at: shown });
        h.raw(1, key_made(Key::Down, shown.wrapping_add(late)));
        let fx = h.raw(1, key_made(Key::Enter, shown.wrapping_add(late)));
        assert_eq!(ran(&fx).map(|(_, n)| n), (late == 1).then_some(Named::ShutDown), "Down, Enter, {late} ms after");
        // Enter alone on Cancel: at the tie it does nothing, after it closes the step.
        let mut h = two_pins();
        let step = open_unshown(&mut h);
        let shown = h.msg.wrapping_add(40);
        h.raw(1, Event::StepShown { step, at: shown });
        let fx = h.raw(1, key_made(Key::Enter, shown.wrapping_add(late)));
        assert_eq!(fx.is_empty(), late == 0, "Enter, {late} ms after: {fx:?}");
        // A press with no double-click time to wait out: only the tie stops it.
        let mut h = two_pins();
        let step = open_unshown(&mut h);
        let shown = h.msg.wrapping_add(40);
        h.raw(1, Event::StepShown { step, at: shown });
        let fx = h.raw(1, press_made(PROCEED, false, 0, shown.wrapping_add(late)));
        let fx = [fx, h.raw(1, Event::Released { spot: PROCEED })].concat();
        assert_eq!(ran(&fx).map(|(_, n)| n), (late == 1).then_some(Named::ShutDown), "press, {late} ms after: {fx:?}");
    }
}

/// An unknown time, zero, never counts as after the shown moment, wherever the shown moment is.
#[test]
fn a_zero_time_is_never_fresh() {
    for shown in [1u32, 0x4000_0000, 0xC000_0000, u32::MAX] {
        let mut h = two_pins();
        let step = open_unshown(&mut h);
        h.raw(1, Event::StepShown { step, at: shown });
        assert!(h.raw(1, key_made(Key::Down, 0)).is_empty(), "{shown:#x}");
        assert!(h.raw(1, key_made(Key::Enter, 0)).is_empty(), "{shown:#x}");
        assert_eq!(h.s.confirm(), asking(Named::ShutDown, Choice::Cancel));
        assert_eq!(h.raw(1, press_made(PROCEED, false, 0, 0)), [Effect::Redraw], "{shown:#x}: a press of unknown time cancels");
    }
}

/// Review B7: Escape cancels the step whatever its time: before the shown report, at a tie with it, when the report
/// never comes, and of unknown time.
#[test]
fn escape_always_cancels() {
    // (what, when the report says the step showed, when Escape was made), as offsets from the step's opening.
    let cases: [(&str, Option<u32>, Option<u32>); 4] = [
        ("before the report", Some(300), Some(100)),
        ("at a tie", Some(300), Some(300)),
        ("no report ever", None, Some(9_000)),
        ("unknown time", Some(300), None),
    ];
    for (what, report, escape) in cases {
        let mut h = two_pins();
        let step = open_unshown(&mut h);
        let opened = h.msg;
        if let Some(at) = report {
            h.raw(1, Event::StepShown { step, at: opened.wrapping_add(at) });
        }
        let made = escape.map_or(0, |e| opened.wrapping_add(e));
        let fx = h.raw(1, key_made(Key::Escape, made));
        assert_eq!(h.s.confirm(), None, "{what}: cancelled");
        // 01's REQ-04 follows: with no text, the window hides.
        assert_eq!(fx, [Effect::Redraw, Effect::Hide { restore_previous: true }], "{what}");
    }
    // A key of unknown time, as the window never sends inside a step: Escape still cancels.
    let mut h = two_pins();
    open_unshown(&mut h);
    h.raw(1, Event::Key { key: Key::Escape, composing: false });
    assert_eq!(h.s.confirm(), None);
}

/// Review B3: choosing by keyboard ends the step as every other ending does. A button pressed during the step and
/// still down when Enter runs the action takes its release with it: summoned again, the release over a pinned 锁屏
/// row runs nothing.
#[test]
fn a_keyboard_choice_takes_a_held_buttons_release() {
    let user = pinned(&[Named::Restart, Named::ShutDown, Named::Lock]);
    let mut h = H::from(Session::with_actions(Settings::default(), user, monitors(), ActionSettings::default()), &[]);
    h.key(Key::Down);
    assert!(h.key(Key::Enter).contains(&Effect::Redraw));
    assert_eq!(h.s.confirm(), asking(Named::ShutDown, Choice::Cancel));
    h.at(100, Event::KeyMade { key: Key::Down, composing: false, held: false, made: 0 });
    assert_eq!(h.s.confirm(), asking(Named::ShutDown, Choice::Proceed));
    assert!(h.at(700, press(CANCEL, false, 500)).is_empty(), "held on Cancel");
    let fx = h.at(100, Event::KeyMade { key: Key::Enter, composing: false, held: false, made: 0 });
    assert_eq!(ran(&fx).map(|(_, n)| n), Some(Named::ShutDown), "the keyboard choice runs");
    h.summon();
    assert_eq!(h.picks()[2], "锁屏");
    let fx = h.at(100, Event::RowClicked(2));
    assert!(fx.is_empty(), "the held button's release runs nothing: {fx:?}");
    h.at(300, press(Spot::Elsewhere, false, 500));
    assert!(ran(&h.at(60, Event::RowClicked(2))).is_some(), "the next click on 锁屏 runs it");
}

// ---------------------------------------------------------------------------------- a held button and its step

/// Review 2: a step that ends while a button that went down during it is still down takes that release with it,
/// whatever ended it.
#[test]
fn a_step_that_ends_under_a_held_button_takes_its_release() {
    let ends = [
        ("switched off", Event::ActionSettingsChanged(off(&[Named::ShutDown]))),
        ("deactivated", Event::Deactivated),
        ("hotkey", Event::Hotkey { focused: true, at: AT }),
    ];
    for (what, end) in ends {
        let mut h = two_pins();
        click_open(&mut h, 500);
        assert!(h.at(600, press(PROCEED, false, 500)).is_empty(), "{what}: armed");
        h.at(100, end);
        assert_eq!(h.s.confirm(), None, "{what}");
        if !h.s.visible() {
            h.summon();
        }
        let fx = h.at(100, Event::RowClicked(0));
        assert!(fx.is_empty(), "{what}: the release over a row opens nothing: {fx:?}");
        assert!(h.s.confirm().is_none());
        h.at(300, press(Spot::Elsewhere, false, 500));
        assert!(!h.at(60, Event::RowClicked(0)).is_empty(), "{what}: the next click is a click again");
    }
}

/// A button released before the step ended leaves nothing behind: the next release over a row is a click.
#[test]
fn a_released_button_leaves_nothing_behind() {
    let mut h = two_pins();
    click_open(&mut h, 500);
    h.at(600, press(CANCEL, false, 500));
    assert_eq!(h.at(80, Event::Released { spot: CANCEL }), [Effect::Redraw]);
    assert_eq!(h.at(80, Event::RowClicked(0)), [Effect::Redraw], "a release with no press of the step: a click");
    assert_eq!(h.s.confirm(), asking(Named::Restart, Choice::Cancel));
}

// ----------------------------------------------------------------------------------------------------- room

/// A monitor whose work area holds the input row and `lines` result lines, at 96 DPI.
fn short_monitor(lines: u32) -> Vec<MonitorInfo> {
    let height = 56 + 44 * lines as i32 + 10;
    let b = RectPx { left: 0, top: 0, right: 1920, bottom: height };
    vec![MonitorInfo { primary: true, bounds: b, work: b, dpi: Dpi(96) }]
}

/// Review 3, the operator's decision: a window without room for the whole step neither asks nor runs; a notice
/// says so. With room for exactly the step, it asks.
#[test]
fn a_window_without_room_for_the_step_neither_asks_nor_runs() {
    for (lines, fits) in [(1, false), (2, false), (3, true), (8, true)] {
        let s = Session::with_actions(Settings::default(), pinned(&[Named::ShutDown]), short_monitor(lines), ActionSettings::default());
        let mut h = H::from(s, &[]);
        assert_eq!(h.s.placement().map(|p| p.max_lines), Some(lines.min(8)), "{lines}");
        let fx = h.key(Key::Enter);
        if fits {
            assert_eq!(fx, [Effect::Redraw], "{lines}");
            assert_eq!(h.s.confirm(), asking(Named::ShutDown, Choice::Cancel));
        } else {
            assert_eq!(fx, [Effect::Notify(Notice::NoRoomToConfirm(Named::ShutDown))], "{lines}");
            assert_eq!(h.s.confirm(), None);
            assert!(h.s.visible());
        }
    }
}

/// The step closes, with the notice, when the window is moved where it has no room for it.
#[test]
fn a_step_closes_when_the_window_loses_room() {
    let mut h = two_pins();
    click_open(&mut h, 500);
    let fx = h.at(100, Event::MonitorsChanged(short_monitor(2)));
    assert!(fx.contains(&Effect::Notify(Notice::NoRoomToConfirm(Named::ShutDown))), "{fx:?}");
    assert_eq!(h.s.confirm(), None);
    assert!(ran(&fx).is_none());
}

/// The room rule in one place: three lines, whatever the scale.
#[test]
fn the_room_rule() {
    use ft_launcher_core::placement::{Placement, SURFACE};
    use ft_launcher_core::session::confirm;
    for dpi in [96, 120, 144, 192] {
        for max_lines in 0..=8 {
            let d = Dpi(dpi);
            let max_height = d.px(SURFACE.input_height_dip + max_lines * SURFACE.line_height_dip);
            let p = Placement { surface: SURFACE, monitor: 0, dpi: d, x: 0, y: 0, width: d.px(SURFACE.width_dip), max_height, max_lines, new_remembered: None };
            assert_eq!(confirm::fits(&p), max_lines as usize >= confirm::LINES, "{dpi} {max_lines}");
        }
        // Lines enough, height not: a window one pixel short of the proceed line's bottom does not fit.
        for max_lines in 3..=8 {
            let d = Dpi(dpi);
            let needed = d.px(SURFACE.input_height_dip + confirm::LINES as u32 * SURFACE.line_height_dip);
            for (max_height, fits) in [(needed - 1, false), (needed, true)] {
                let p = Placement { surface: SURFACE, monitor: 0, dpi: d, x: 0, y: 0, width: d.px(SURFACE.width_dip), max_height, max_lines, new_remembered: None };
                assert_eq!(confirm::fits(&p), fits, "{dpi} {max_lines} lines, {max_height} px");
            }
        }
    }
}

// --------------------------------------------------------------------------------------------- every order

/// A place on the desk, as the adapter maps it. With the step closed, lines 1 to 4 are the pins 重启, 关机, 清空使用
/// 历史 and 锁屏; with it open, line 1 is Cancel, line 2 the proceed line and lines 3 and 4 nothing. `L2b` is line 2
/// too, far enough from `L2` that Windows does not pair them; `Input` is the input row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    L1,
    L2,
    L2b,
    L3,
    L4,
    Input,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum In {
    Down(Place),
    Up(Place),
    EnterDown,
    EnterUp,
    ArrowDown,
    Esc,
    Deactivate,
    Hotkey,
    /// The window stops taking input for 700 ms: from now on each input is handled that much later than it is made.
    Stall,
    /// The window's report that the open step is on the screen, posted at this input's time. It can come late, tie
    /// with the input made next (a gap of 0), or never come.
    Shown,
}

const DC: u32 = 500;

const INPUTS: [In; 18] = [
    In::Down(Place::L1),
    In::Down(Place::L2),
    In::Down(Place::L2b),
    In::Down(Place::L3),
    In::Down(Place::L4),
    In::Down(Place::Input),
    In::Up(Place::L1),
    In::Up(Place::L2),
    In::Up(Place::L3),
    In::Up(Place::L4),
    In::EnterDown,
    In::EnterUp,
    In::ArrowDown,
    In::Esc,
    In::Deactivate,
    In::Hotkey,
    In::Stall,
    In::Shown,
];

/// The adapter and Windows around a real session, with three clocks: when input is made (the message clock,
/// wrapping), when it is handled (made plus the stall so far), and when the step was reported shown (an input of its
/// own). A press is a double-click when it follows the last press within the double-click time at the same place and
/// that press was not one; a release is `Released` while the step shows and `RowClicked` on a row otherwise; a held
/// Enter repeats; a hidden window gets no click.
///
/// The test keeps its own model of the step: when it was shown, which choice is selected, which press armed it, and
/// whether the button now down went down during a step. It never asks the session which choice is selected.
struct Desk {
    s: Session,
    made: u32,
    elapsed: u64,
    lag: u64,
    last_down: Option<(u32, Place, bool)>,
    enter_down: bool,
    /// The open step's number, as last seen.
    step: Option<u64>,
    /// When the open step was reported shown, on the message clock.
    shown: Option<u32>,
    /// The choice the model says is selected.
    choice: Choice,
    /// The last press during the open step: when it was made, where, and whether it was a double-click.
    arming: Option<(u32, Place, bool)>,
    /// The button now down, and whether it went down while a step was open.
    button: Option<(Place, bool)>,
    trace: Option<Vec<String>>,
}

/// Made strictly after `from`, on the wrapping clock, and of a known time.
fn after(made: u32, from: u32) -> bool {
    made != 0 && (made.wrapping_sub(from) as i32) > 0
}

impl Desk {
    fn new(traced: bool) -> Desk {
        let user =
            UserData { recents: vec![key(Named::Sleep)], ..pinned(&[Named::Restart, Named::ShutDown, Named::ClearUsageHistory, Named::Lock]) };
        let mut s = Session::with_actions(Settings::default(), user, monitors(), ActionSettings::default());
        s.handle(0, Event::Hotkey { focused: false, at: AT });
        Desk {
            s,
            made: u32::MAX - 900,
            elapsed: 0,
            lag: 0,
            last_down: None,
            enter_down: false,
            step: None,
            shown: None,
            choice: Choice::Cancel,
            arming: None,
            button: None,
            trace: traced.then(Vec::new),
        }
    }

    fn note(&mut self, line: String) {
        if let Some(t) = &mut self.trace {
            t.push(line);
        }
    }

    /// The input's runs, each with whether it was permitted; `Err` names a run or a step that nothing permitted.
    fn input(&mut self, gap: u64, i: In) -> Result<u32, String> {
        self.made = self.made.wrapping_add(gap as u32);
        self.elapsed += gap;
        let made = self.made;
        let handled = 1_000 + self.elapsed + self.lag;
        if i == In::Stall {
            self.lag += 700;
            let line = format!("made {made:>10} Stall: lag now {}", self.lag);
            self.note(line);
            return Ok(0);
        }
        let before = self.s.confirm();
        let open = before.is_some();
        let visible = self.s.visible();
        let had_recents = !self.s.user().recents.is_empty();
        let shown = self.shown;
        let fresh = shown.is_some_and(|at| after(made, at));
        let mut fresh_enter = false;
        let mut released = None;
        let event = match i {
            In::Down(p) => {
                self.button = Some((p, open));
                if !visible {
                    None
                } else {
                    let double = self.last_down.is_some_and(|(t, q, was)| !was && made.wrapping_sub(t) <= DC && q == p);
                    self.last_down = Some((made, p, double));
                    if open {
                        self.arming = Some((made, p, double));
                    }
                    let spot = match (open, p) {
                        (true, Place::L1) => CANCEL,
                        (true, Place::L2 | Place::L2b) => PROCEED,
                        _ => Spot::Elsewhere,
                    };
                    Some(press_made(spot, double, DC, made))
                }
            }
            In::Up(p) => {
                released = Some((p, self.button.take()));
                match (visible, open, p) {
                    (false, ..) => None,
                    (true, true, Place::L1) => Some(Event::Released { spot: CANCEL }),
                    (true, true, Place::L2 | Place::L2b) => Some(Event::Released { spot: PROCEED }),
                    (true, true, _) => Some(Event::Released { spot: Spot::Elsewhere }),
                    (true, false, Place::L1) => Some(Event::RowClicked(0)),
                    (true, false, Place::L2 | Place::L2b) => Some(Event::RowClicked(1)),
                    (true, false, Place::L3) => Some(Event::RowClicked(2)),
                    (true, false, Place::L4) => Some(Event::RowClicked(3)),
                    (true, false, Place::Input) => None,
                }
            }
            In::EnterDown => {
                let held = std::mem::replace(&mut self.enter_down, true);
                fresh_enter = !held;
                Some(Event::KeyMade { key: Key::Enter, composing: false, held, made })
            }
            In::EnterUp => {
                self.enter_down = false;
                None
            }
            In::ArrowDown => {
                if open && fresh {
                    self.choice = if self.choice == Choice::Cancel { Choice::Proceed } else { Choice::Cancel };
                }
                Some(key_made(Key::Down, made))
            }
            In::Esc => Some(key_made(Key::Escape, made)),
            In::Deactivate => Some(Event::Deactivated),
            In::Hotkey => Some(Event::Hotkey { focused: visible, at: AT }),
            In::Shown => match self.s.confirm_unshown() {
                Some(step) => {
                    self.shown = Some(made);
                    Some(Event::StepShown { step, at: made })
                }
                None => None,
            },
            In::Stall => None,
        };
        let Some(event) = event else {
            self.note(format!("made {made:>10} {i:?}: no event"));
            return Ok(0);
        };
        let text = self.trace.is_some().then(|| format!("{event:?}"));
        let fx = self.s.handle(handled, event);
        // A new step: not shown, on Cancel, armed by nothing.
        let opened = self.s.confirm_unshown().filter(|n| Some(*n) != self.step);
        if let Some(n) = opened {
            self.step = Some(n);
            self.shown = None;
            self.choice = Choice::Cancel;
            self.arming = None;
        }
        if self.s.confirm().is_none() {
            self.step = None;
        }
        let cleared = had_recents && self.s.user().recents.is_empty();
        let mut runs: Vec<Named> = fx
            .iter()
            .filter_map(|e| match e {
                Effect::Run { action: Action::Named(n), .. } => Some(*n),
                _ => None,
            })
            .collect();
        if cleared {
            runs.push(Named::ClearUsageHistory);
        }
        let launched = fx.iter().any(|e| matches!(e, Effect::Launch { .. }));
        if let Some(text) = text {
            let opened_text = opened.map_or(String::new(), |n| format!(" OPENED step {n}"));
            let runs_text = if runs.is_empty() { String::new() } else { format!(" RUN {runs:?}") };
            let line = format!("made {made:>10} handled {handled:>6} {i:?} -> {text} => {:?}{opened_text}{runs_text}", self.s.confirm());
            self.note(line);
        }
        // A release whose press went down during a step that has ended since ends with that step: it opens and runs
        // nothing.
        let from_a_step = !open && matches!(released, Some((_, Some((_, true)))));
        if from_a_step && (opened.is_some() || !runs.is_empty() || launched) {
            return Err("a release whose press went down during a step did something".into());
        }
        if launched {
            return Err("a launch, with no entry on the desk".into());
        }
        let mut permitted = 0;
        for n in runs {
            let ok = if n.row().confirm {
                let by_enter = fresh_enter && fresh && self.choice == Choice::Proceed;
                let by_click = matches!(released, Some((Place::L2 | Place::L2b, _)))
                    && self.arming.is_some_and(|(t, p, double)| {
                        !double && matches!(p, Place::L2 | Place::L2b) && shown.is_some_and(|at| after(t, at) && t.wrapping_sub(at) >= DC)
                    });
                before.is_some_and(|c| c.action == n) && (by_enter || by_click)
            } else {
                // 锁屏 runs at once: by a fresh Enter, or by a click whose press went down with no step open.
                !open && (fresh_enter || matches!(released, Some((Place::L4, None | Some((_, false))))))
            };
            if !ok {
                return Err(format!("{n:?} ran with nothing to permit it"));
            }
            permitted += 1;
        }
        Ok(permitted)
    }
}

/// Plays an order of inputs to its end: how many runs it made, all permitted, or `Err(trace)` at the first run or
/// step nothing permitted. Judging goes on after a permitted run, so a second effect of one gesture fails.
fn play(order: &[(u64, In)]) -> Result<u32, String> {
    let mut d = Desk::new(false);
    let mut ran = 0;
    for &(gap, i) in order {
        match d.input(gap, i) {
            Ok(n) => ran += n,
            Err(why) => {
                let mut d = Desk::new(true);
                for &(gap, i) in order {
                    if d.input(gap, i).is_err() {
                        break;
                    }
                }
                return Err(format!("{why}:\n{}", d.trace.unwrap_or_default().join("\n")));
            }
        }
    }
    Ok(ran)
}

/// Every order of `depth` inputs drawn from `symbols`, after `prefix`: how many orders ran something.
fn every_order(prefix: &[(u64, In)], symbols: &[(u64, In)], depth: u32) -> u64 {
    let total = symbols.len().pow(depth);
    let mut order: Vec<(u64, In)> = prefix.to_vec();
    let mut ran = 0;
    for mut n in 0..total {
        order.truncate(prefix.len());
        for _ in 0..depth {
            order.push(symbols[n % symbols.len()]);
            n /= symbols.len();
        }
        match play(&order) {
            Ok(r) => ran += u64::from(r > 0),
            Err(trace) => panic!("after {prefix:?}:\n{trace}"),
        }
    }
    ran
}

/// The only ways to run a confirm-first action, clear usage history included, are a fresh Enter made strictly after
/// the step was reported shown with the proceed choice selected by arrows made strictly after it, or a plain press
/// and release on the proceed line whose press was made at least the double-click time after it. A release whose
/// press went down during a step does nothing at all. Every order of four inputs from eighteen kinds, each made 40 ms
/// or 600 ms after the last.
#[test]
fn every_order_of_four_inputs_runs_only_by_a_deliberate_choice() {
    let symbols: Vec<(u64, In)> = [40u64, 600].iter().flat_map(|g| INPUTS.iter().map(move |i| (*g, *i))).collect();
    assert!(every_order(&[], &symbols, 4) > 100, "the orders reach an action");
}

/// From a step opened by Enter, by a click, shown, and with Proceed selected and the button held on Cancel: every
/// order of three more inputs, each made 0 ms (the same tick as the last), 40 ms or 600 ms after the last.
#[test]
fn every_order_of_three_inputs_from_an_open_step_runs_only_by_a_deliberate_choice() {
    let symbols: Vec<(u64, In)> = [0u64, 40, 600].iter().flat_map(|g| INPUTS.iter().map(move |i| (*g, *i))).collect();
    let opened_by_enter = [(0, In::EnterDown), (600, In::EnterUp)];
    let opened_by_click = [(0, In::Down(Place::L2)), (40, In::Up(Place::L2))];
    let shown = [(0, In::EnterDown), (600, In::EnterUp), (600, In::Shown)];
    let held = [(0, In::EnterDown), (600, In::EnterUp), (600, In::Shown), (600, In::ArrowDown), (600, In::Down(Place::L1))];
    for prefix in [&opened_by_enter[..], &opened_by_click, &shown, &held] {
        assert!(play(prefix).is_ok_and(|r| r == 0), "{prefix:?}");
        every_order(prefix, &symbols, 3);
    }
}

/// Longer orders, drawn from a fixed seed: five to fourteen inputs, a quarter of them made in the same tick as the
/// last and the rest 0 to 1,200 ms after it, so the gaps land on both sides of the double-click time, on it, and on
/// the shown report, with stalls among them.
#[test]
fn long_random_orders_run_only_by_a_deliberate_choice() {
    let mut seed: u64 = 0x5eed_0311_5afe_0301;
    let mut next = move |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let mut ran = 0u32;
    for _ in 0..40_000 {
        let len = 5 + next(10) as usize;
        let order: Vec<(u64, In)> = (0..len)
            .map(|_| {
                let gap = if next(4) == 0 { 0 } else { next(1_201) };
                (gap, INPUTS[next(INPUTS.len() as u64) as usize])
            })
            .collect();
        match play(&order) {
            Ok(r) => ran += u32::from(r > 0),
            Err(trace) => panic!("{trace}"),
        }
    }
    assert!(ran > 100, "the orders reach an action: {ran}");
}
