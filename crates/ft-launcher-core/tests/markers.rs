//! Each open question has one stop in the code. Each should-panic test builds the smallest state that
//! reaches one stop, in the function that holds it, and checks by the expected text that it is that
//! question's own stop. Stops inside the search and inside building the view are contained by the session,
//! which shows the unresolved state; the other stops leave the session unchanged.

mod common;

use std::collections::HashSet;

use common::*;
use std::sync::Arc;

use ft_launcher_core::catalog::{CatalogBuilder, Entry, EntryKey, RawItem, RawTarget, ScanOutcome, SourceId};
use ft_launcher_core::matcher::Matcher;
use ft_launcher_core::search::{search, SearchSet};
use ft_launcher_core::session::{empty_areas, Command, Effect, Event, Key, LaunchRequest, MenuItem, Notice};
use ft_launcher_core::settings::Settings;
use ft_launcher_core::text::Query;
use ft_launcher_core::user::UserData;

fn rows_of(rows: &[(&str, &str)]) -> Vec<CatRow> {
    rows.iter().enumerate().map(|(i, (n, t))| CatRow { id: format!("X{i:02}"), name: n.to_string(), target: t.to_string() }).collect()
}

const UMLAUT: &[(&str, &str)] = &[("绿色", "C:\\A\\a.exe")];
const CASE_CHANGE: &[(&str, &str)] = &[("PowerShell", "C:\\A\\a.exe")];
/// The first is the whole query only without its spaces and is longer than the second.
const WHOLE_WITHOUT_SPACES: &[(&str, &str)] = &[("Goo gle Chrome", "C:\\A\\a.exe"), ("googlechromes", "C:\\B\\b.exe")];
const DIGIT_WORD: &[(&str, &str)] = &[("Visual Studio 2022", "C:\\A\\a.exe")];
const OTHER_TEXT_BETWEEN: &[(&str, &str)] = &[("微信·网页版", "C:\\A\\a.exe")];

/// The search function itself, outside the session that contains its stops.
fn search_in(rows: &[(&str, &str)], q: &str) -> usize {
    search_with(rows, &UserData::default(), q)
}

fn search_with(rows: &[(&str, &str)], user: &UserData, q: &str) -> usize {
    let set = SearchSet::new(&snapshot(raw_items(&rows_of(rows))), user, &HashSet::new());
    search(&Query::parse(q).unwrap(), &set, &Default::default(), true, &mut Matcher::new()).len()
}

#[test]
#[should_panic(expected = "GAP-02")]
fn stops_when_an_ascii_spelling_for_u_umlaut_would_match() {
    search_in(UMLAUT, "lv");
}

#[test]
#[should_panic(expected = "GAP-03")]
fn stops_when_a_case_change_word_start_would_match() {
    search_in(CASE_CHANGE, "ps");
}

#[test]
#[should_panic(expected = "GAP-05")]
fn stops_when_a_pinned_app_would_show_while_local_apps_are_off() {
    let mut h = Harness::cat_a();
    let key = h.key_of("A08");
    h.ev(Event::Command(Command::Pin(key)));
    let settings = Settings { search_local_apps: false, ..Settings::default() };
    let set = SearchSet::new(h.s.catalog(), h.s.user(), &HashSet::new());
    empty_areas(&set, h.s.user(), &settings);
}

#[test]
#[should_panic(expected = "GAP-06")]
fn stops_when_the_level_of_a_whole_name_match_without_spaces_decides_order() {
    search_in(WHOLE_WITHOUT_SPACES, "googlechrome");
}

#[test]
#[should_panic(expected = "GAP-07")]
fn stops_when_the_launch_of_shortcuts_differing_in_arguments_is_built() {
    duplicates("", "--safe").launch_target();
}

#[test]
#[should_panic(expected = "GAP-07")]
fn stops_when_the_launch_of_shortcuts_differing_only_in_white_space_is_built() {
    duplicates("--safe", "--safe ").launch_target();
}

/// The code owner's answer of 2026-12-04 orders sources, not shortcuts within one source: two disagreeing
/// shortcuts in the first source still stop, even when a later source has a shortcut of its own.
#[test]
#[should_panic(expected = "GAP-07")]
fn stops_when_shortcuts_of_the_first_source_disagree_beside_a_later_source() {
    let mut items = duplicate_items("", "--safe");
    items.push(RawItem {
        source: SourceId::DesktopUser,
        file: Some(r"C:\Desk\Foo.lnk".into()),
        display_name: "Foo".into(),
        target: RawTarget::File { path: r"C:\Apps\Foo\foo.exe".into(), arguments: String::new(), working_dir: String::new() },
    });
    let mut b = CatalogBuilder::new();
    for s in ft_launcher_core::catalog::SOURCES {
        b.apply(s, ScanOutcome::Ok(items.iter().filter(|i| i.source == s).cloned().collect()));
    }
    let c = b.build();
    assert_eq!(c.entries.len(), 1, "one entry");
    c.entries[0].launch_target();
}

fn duplicate_items(a: &str, b: &str) -> Vec<RawItem> {
    let item = |file: &str, args: &str| RawItem {
        source: SourceId::StartMenuUser,
        file: Some(file.into()),
        display_name: "Foo".into(),
        target: RawTarget::File { path: r"C:\Apps\Foo\foo.exe".into(), arguments: args.into(), working_dir: String::new() },
    };
    vec![item(r"C:\Menu\Foo.lnk", a), item(r"C:\Menu\Sub\Foo.lnk", b)]
}

/// The catalog build never stops on such shortcuts: they are one entry (REQ-24), which remembers that they
/// disagree.
fn duplicates(a: &str, b: &str) -> Arc<Entry> {
    let mut b2 = CatalogBuilder::new();
    b2.apply(SourceId::StartMenuUser, ScanOutcome::Ok(duplicate_items(a, b)));
    let c = b2.build();
    assert_eq!(c.entries.len(), 1, "one entry");
    c.entries[0].clone()
}

/// The launch stop is contained where the request is built: the entry is shown and searchable, Enter and
/// "run as administrator" launch nothing, record nothing, keep the window and give a notice; "open
/// location" does not depend on the open question and works.
#[test]
fn a_launch_stop_launches_nothing_and_gives_a_notice() {
    let mut b = CatalogBuilder::new();
    for s in ft_launcher_core::catalog::SOURCES {
        b.apply(s, ScanOutcome::Ok(if s == SourceId::StartMenuUser { duplicate_items("", "--safe") } else { Vec::new() }));
    }
    let mut h = Harness::new(Vec::new(), Arc::new(b.build()), Settings::default(), UserData::default(), one_monitor());
    h.summon();
    h.ev(Event::TextChanged("foo".into()));
    assert!(!h.unresolved());
    assert_eq!(h.s.view().rows.len(), 1, "shown and searchable");
    let user = h.s.user().clone();
    let unresolved = |fx: &[Effect]| {
        assert!(fx.iter().any(|e| matches!(e, Effect::Notify(Notice::LaunchUnresolved { name }) if name == "Foo")), "{fx:?}");
        assert!(!fx.iter().any(|e| matches!(e, Effect::Launch { .. } | Effect::Hide { .. })), "{fx:?}");
    };
    unresolved(&h.key(Key::Enter));
    assert!(h.s.visible());
    assert_eq!(h.s.user(), &user, "nothing recorded");
    let key = h.s.view().rows[0].entry.key.clone();
    h.ev(Event::RowMenu(0));
    unresolved(&h.ev(Event::MenuChosen { key: key.clone(), item: MenuItem::RunAsAdmin }));
    assert_eq!(h.s.user(), &user, "nothing recorded");
    h.ev(Event::RowMenu(0));
    let fx = h.ev(Event::MenuChosen { key, item: MenuItem::OpenLocation });
    assert!(fx.iter().any(|e| matches!(e, Effect::Launch { request: LaunchRequest::OpenLocation { .. }, .. })), "{fx:?}");
}

#[test]
#[should_panic(expected = "GAP-10")]
fn stops_when_a_protocol_entry_asks_for_its_menu() {
    let mut h = Harness::with_rows(rows_of(&[("某游戏", "gamehub://run/12345")]));
    h.type_text("某游戏");
    h.menu("X00");
}

#[test]
#[should_panic(expected = "GAP-11")]
fn stops_when_a_removed_user_item_with_an_alias_is_added_back() {
    let mut h = Harness::cat_a();
    let path = "D:\\资料\\报告 2026.txt";
    h.ev(Event::Command(Command::AddUserItem { path: path.into(), is_dir: false }));
    let key = EntryKey::for_user_item(path);
    h.ev(Event::Command(Command::AddAlias { key: key.clone(), alias: "周报".into() }));
    h.ev(Event::Command(Command::RemoveUserItem(key)));
    h.ev(Event::Command(Command::AddUserItem { path: path.into(), is_dir: false }));
}

#[test]
#[should_panic(expected = "GAP-13")]
fn stops_when_a_digit_run_as_a_word_would_match() {
    search_in(DIGIT_WORD, "vs2");
}

#[test]
#[should_panic(expected = "GAP-13")]
fn stops_when_digits_in_a_mixed_name_would_match_as_written() {
    search_in(&[("微信2", "C:\\A\\a.exe")], "weixin2");
}

#[test]
#[should_panic(expected = "GAP-14")]
fn stops_when_passing_over_other_text_would_match() {
    search_in(OTHER_TEXT_BETWEEN, "wxw");
}

#[test]
#[should_panic(expected = "GAP-14")]
fn stops_when_passing_over_han_text_between_words_would_match() {
    search_in(&[("QQ音乐 Player", "C:\\A\\a.exe")], "qp");
}

/// That input shows the unresolved state with no rows; the next input searches normally.
fn unresolved_in_session(rows: &[(&str, &str)], q: &str, next: &str) {
    let mut h = Harness::with_rows(rows_of(rows));
    h.ensure_visible();
    h.ev(Event::TextChanged(next.into()));
    assert!(!h.s.view().rows.is_empty(), "{next}");
    h.ev(Event::TextChanged(q.into()));
    h.check_view_for(q);
    assert!(h.unresolved(), "{q}");
    h.ev(Event::TextChanged(next.into()));
    h.check_view_for(next);
    assert!(!h.unresolved(), "{next}");
    assert!(!h.s.view().rows.is_empty(), "{next}");
}

#[test]
fn search_stops_end_in_the_unresolved_state() {
    unresolved_in_session(UMLAUT, "lv", "ls");
    unresolved_in_session(CASE_CHANGE, "ps", "pow");
    unresolved_in_session(WHOLE_WITHOUT_SPACES, "googlechrome", "googlechromes");
    unresolved_in_session(DIGIT_WORD, "vs2", "vs");
    unresolved_in_session(OTHER_TEXT_BETWEEN, "wxw", "wx");
}

/// A stop reached while the empty view is built is contained there: the summon still shows the window.
#[test]
fn an_empty_view_stop_still_shows_the_window() {
    let mut h = Harness::cat_a();
    let key = h.key_of("A08");
    h.ev(Event::Command(Command::Pin(key)));
    h.set(|s| s.search_local_apps = false);
    let fx = h.summon();
    assert!(fx.iter().any(|e| matches!(e, ft_launcher_core::session::Effect::Show { .. })), "{fx:?}");
    assert!(h.s.visible());
    assert!(h.unresolved());
    assert!(h.s.view().rows.is_empty());
}

/// The other stops leave the session as it was.
#[test]
fn stops_outside_the_view_change_nothing() {
    let mut h = Harness::with_rows(rows_of(&[("某游戏", "gamehub://run/12345"), ("Run Tool", "C:\\Tools\\run.exe")]));
    h.type_text("某游戏");
    let before = (h.s.view().selected, h.s.text().to_string(), h.s.user().clone());
    let row = h.row_of("X00");
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| h.ev(Event::RowMenu(row)))).is_err());
    assert_eq!((h.s.view().selected, h.s.text().to_string(), h.s.user().clone()), before);
}

/// The same states with the trigger taken away do not stop: the stops are narrow.
#[test]
fn the_same_states_without_the_trigger_do_not_stop() {
    assert_eq!(search_in(UMLAUT, "ls"), 1);
    assert_eq!(search_in(CASE_CHANGE, "pow"), 1);
    assert_eq!(search_in(&[("Goo gle Chrome", "C:\\A\\a.exe")], "googlechrome"), 1);
    assert_eq!(search_in(DIGIT_WORD, "vs"), 1);
    assert_eq!(search_in(OTHER_TEXT_BETWEEN, "wx"), 1);
    // An exact display name wins under every answer, whatever the alias does.
    for (name, alias, q) in [("ps", "PowerShell", "ps"), ("lv", "绿色", "lv")] {
        let rows = [(name, "C:\\A\\a.exe")];
        let mut user = UserData::default();
        let key = snapshot(raw_items(&rows_of(&rows))).entries[0].key.clone();
        user.set_aliases(&key, vec![alias.into()]);
        assert_eq!(search_with(&rows, &user, q), 1, "{name} {alias}");
    }
    let mut h = Harness::cat_a();
    let key = h.key_of("A08");
    h.ev(Event::Command(Command::Pin(key)));
    h.summon();
    assert!(!h.unresolved());
    // Local apps off with nothing of theirs within the limit.
    h.set(|s| {
        s.search_local_apps = false;
        s.pinned_limit = 0;
    });
    h.ev(Event::TextChanged(String::new()));
    assert!(!h.unresolved());
    let mut h = Harness::with_rows(rows_of(&[("Run Tool", "C:\\Tools\\run.exe")]));
    h.type_text("run");
    h.menu("X00");
    duplicates("--safe", "--safe").launch_target();
    // A removed user item that left nothing behind comes back without a stop.
    let mut h = Harness::cat_a();
    let path = "D:\\资料\\x.txt";
    h.ev(Event::Command(Command::AddUserItem { path: path.into(), is_dir: false }));
    h.ev(Event::Command(Command::RemoveUserItem(EntryKey::for_user_item(path))));
    h.ev(Event::Command(Command::AddUserItem { path: path.into(), is_dir: false }));
}
