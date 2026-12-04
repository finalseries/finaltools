//! Each open question has one stop in the code. Each should-panic test builds the smallest state that
//! reaches one stop, in the function that holds it, and checks by the expected text that it is that
//! question's own stop. A stop inside building the view is contained by the session, which shows the
//! unresolved state; the other stops leave the session unchanged.

mod common;

use common::*;
use ft_launcher_core::catalog::EntryKey;
use ft_launcher_core::session::{Command, Event};

fn rows_of(rows: &[(&str, &str)]) -> Vec<CatRow> {
    rows.iter().enumerate().map(|(i, (n, t))| CatRow { id: format!("X{i:02}"), name: n.to_string(), target: t.to_string() }).collect()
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
    let mut h = Harness::with_rows(rows_of(&[("Run Tool", "C:\\Tools\\run.exe")]));
    h.type_text("run");
    h.menu("X00");
    // A removed user item that left nothing behind comes back without a stop.
    let mut h = Harness::cat_a();
    let path = "D:\\资料\\x.txt";
    h.ev(Event::Command(Command::AddUserItem { path: path.into(), is_dir: false }));
    h.ev(Event::Command(Command::RemoveUserItem(EntryKey::for_user_item(path))));
    h.ev(Event::Command(Command::AddUserItem { path: path.into(), is_dir: false }));
}
