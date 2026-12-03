//! Each open question has one stop in the code. Each should-panic test builds the smallest state that
//! reaches one stop, in the function that holds it, and checks that it stops there instead of choosing an
//! answer. Stops inside the search are contained by the session, which shows the unresolved state.

mod common;

use std::collections::HashSet;

use common::*;
use ft_launcher_core::catalog::{CatalogBuilder, RawItem, RawTarget, ScanOutcome, SourceId};
use ft_launcher_core::matcher::Matcher;
use ft_launcher_core::search::{search, SearchSet};
use ft_launcher_core::session::{Command, Event};
use ft_launcher_core::settings::{Settings, SummonPosition};
use ft_launcher_core::text::Query;
use ft_launcher_core::user::UserData;

fn rows_of(rows: &[(&str, &str)]) -> Vec<CatRow> {
    rows.iter().enumerate().map(|(i, (n, t))| CatRow { id: format!("X{i:02}"), name: n.to_string(), target: t.to_string() }).collect()
}

const ONE_READING_ORDER: &[(&str, &str)] = &[("记事本", "C:\\A\\a.exe"), ("计算器机", "C:\\B\\b.exe")];
const UMLAUT: &[(&str, &str)] = &[("绿色", "C:\\A\\a.exe")];
const CASE_CHANGE: &[(&str, &str)] = &[("PowerShell", "C:\\A\\a.exe")];
const WHOLE_WITHOUT_SPACES: &[(&str, &str)] = &[("Google Chrome", "C:\\A\\a.exe"), ("googlechromes", "C:\\B\\b.exe")];

/// The search function itself, outside the session that contains its stops.
fn search_in(rows: Vec<CatRow>, q: &str) {
    let set = SearchSet::new(&snapshot(raw_items(&rows)), &UserData::default(), &HashSet::new());
    search(&Query::parse(q).unwrap(), &set, &Default::default(), true, &mut Matcher::new());
}

#[test]
#[should_panic(expected = "not yet implemented")]
fn stops_when_order_depends_on_an_unknown_common_reading() {
    // 事 has two readings and no word entry; with the other name longer, the order of the two depends on
    // whether the reading behind "s" is the common one.
    search_in(rows_of(ONE_READING_ORDER), "js");
}

#[test]
#[should_panic(expected = "not yet implemented")]
fn stops_when_an_ascii_spelling_for_u_umlaut_would_match() {
    search_in(rows_of(UMLAUT), "lv");
}

#[test]
#[should_panic(expected = "not yet implemented")]
fn stops_when_a_case_change_word_start_would_match() {
    search_in(rows_of(CASE_CHANGE), "ps");
}

#[test]
#[should_panic(expected = "not yet implemented")]
fn stops_when_a_later_start_through_readings_would_match() {
    search_in(cat_a(), "y");
}

#[test]
#[should_panic(expected = "not yet implemented")]
fn stops_when_a_pinned_app_would_show_while_local_apps_are_off() {
    let mut h = Harness::cat_a();
    let key = h.key_of("A08");
    h.ev(Event::Command(Command::Pin(key)));
    h.set(|s| s.search_local_apps = false);
    h.summon();
}

#[test]
#[should_panic(expected = "not yet implemented")]
fn stops_when_the_tier_of_a_whole_name_match_without_spaces_decides_order() {
    search_in(rows_of(WHOLE_WITHOUT_SPACES), "googlechrome");
}

#[test]
#[should_panic(expected = "not yet implemented")]
fn stops_when_duplicate_shortcuts_differ_in_arguments() {
    let item = |file: &str, args: &str| RawItem {
        source: SourceId::StartMenuUser,
        file: Some(file.into()),
        display_name: "Foo".into(),
        target: RawTarget::File { path: "C:\\Apps\\Foo\\foo.exe".into(), arguments: args.into(), working_dir: String::new() },
    };
    let mut b = CatalogBuilder::new();
    b.apply(SourceId::StartMenuUser, ScanOutcome::Ok(vec![item("C:\\Menu\\Foo.lnk", ""), item("C:\\Menu\\Sub\\Foo.lnk", "--safe")]));
    b.build();
}

#[test]
#[should_panic(expected = "not yet implemented")]
fn stops_when_a_script_target_asks_for_its_menu() {
    let mut h = Harness::with_rows(rows_of(&[("Run Script", "C:\\Tools\\run.bat")]));
    h.type_text("run");
    h.menu("X00");
}

#[test]
#[should_panic(expected = "not yet implemented")]
fn stops_when_remembered_mode_has_no_position_yet() {
    let settings = Settings { summon_position: SummonPosition::Remembered, ..Settings::default() };
    let mut h = Harness::new(cat_a(), snapshot(raw_items(&cat_a())), settings, Default::default(), one_monitor());
    h.summon();
}

/// That input shows the unresolved state with no rows; the next input searches normally.
fn unresolved_in_session(rows: Vec<CatRow>, q: &str, next: &str) {
    let mut h = Harness::with_rows(rows);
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
    unresolved_in_session(rows_of(ONE_READING_ORDER), "js", "jsb");
    unresolved_in_session(rows_of(UMLAUT), "lv", "ls");
    unresolved_in_session(rows_of(CASE_CHANGE), "ps", "pow");
    unresolved_in_session(cat_a(), "y", "w");
    unresolved_in_session(rows_of(WHOLE_WITHOUT_SPACES), "googlechrome", "googlechromes");
}

/// The same states with the trigger taken away do not stop: the stops are narrow.
#[test]
fn the_same_states_without_the_trigger_do_not_stop() {
    search_in(rows_of(&[("记事本", "C:\\A\\a.exe"), ("计算器", "C:\\B\\b.exe")]), "js");
    search_in(rows_of(UMLAUT), "ls");
    search_in(rows_of(CASE_CHANGE), "pow");
    search_in(cat_a(), "yinhang");
    let mut h = Harness::cat_a();
    let key = h.key_of("A08");
    h.ev(Event::Command(Command::Pin(key)));
    h.summon();
    search_in(rows_of(&[("Google Chrome", "C:\\A\\a.exe")]), "googlechrome");
    let mut h = Harness::with_rows(rows_of(&[("Run Tool", "C:\\Tools\\run.exe")]));
    h.type_text("run");
    h.menu("X00");
}
