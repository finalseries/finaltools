//! Each open question has one stop in the code. Each test here builds the smallest state that reaches one
//! stop and checks that the program stops there instead of choosing an answer.

mod common;

use common::*;
use ft_launcher_core::catalog::{CatalogBuilder, RawItem, RawTarget, ScanOutcome, SourceId};
use ft_launcher_core::session::{Command, Event};
use ft_launcher_core::settings::{Settings, SummonPosition};

fn row(id: &str, name: &str, target: &str) -> CatRow {
    CatRow { id: id.into(), name: name.into(), target: target.into() }
}

fn harness(rows: &[(&str, &str)]) -> Harness {
    Harness::with_rows(rows.iter().enumerate().map(|(i, (n, t))| row(&format!("X{i:02}"), n, t)).collect())
}

#[test]
#[should_panic(expected = "not yet implemented")]
fn stops_when_order_depends_on_an_unknown_common_reading() {
    // 事 has two readings and no word entry; with the other name longer, the order of the two depends on
    // whether the reading behind "s" is the common one.
    let mut h = harness(&[("记事本", "C:\\A\\a.exe"), ("计算器机", "C:\\B\\b.exe")]);
    h.search("js");
}

#[test]
#[should_panic(expected = "not yet implemented")]
fn stops_when_an_ascii_spelling_for_u_umlaut_would_match() {
    let mut h = harness(&[("绿色", "C:\\A\\a.exe")]);
    h.search("lv");
}

#[test]
#[should_panic(expected = "not yet implemented")]
fn stops_when_a_case_change_word_start_would_match() {
    let mut h = harness(&[("PowerShell", "C:\\A\\a.exe")]);
    h.search("ps");
}

#[test]
#[should_panic(expected = "not yet implemented")]
fn stops_when_a_later_start_through_readings_would_match() {
    Harness::cat_a().search("y");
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
    let mut h = harness(&[("Google Chrome", "C:\\A\\a.exe"), ("googlechromes", "C:\\B\\b.exe")]);
    h.search("googlechrome");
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
    let mut h = harness(&[("Run Script", "C:\\Tools\\run.bat")]);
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

/// The same states with the trigger taken away do not stop: the stops are narrow.
#[test]
fn the_same_states_without_the_trigger_do_not_stop() {
    harness(&[("记事本", "C:\\A\\a.exe"), ("计算器", "C:\\B\\b.exe")]).search("js");
    harness(&[("绿色", "C:\\A\\a.exe")]).search("ls");
    harness(&[("PowerShell", "C:\\A\\a.exe")]).search("pow");
    Harness::cat_a().search("yinhang");
    let mut h = Harness::cat_a();
    let key = h.key_of("A08");
    h.ev(Event::Command(Command::Pin(key)));
    h.summon();
    harness(&[("Google Chrome", "C:\\A\\a.exe")]).search("googlechrome");
    let mut h = harness(&[("Run Tool", "C:\\Tools\\run.exe")]);
    h.type_text("run");
    h.menu("X00");
}
