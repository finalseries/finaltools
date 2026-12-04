//! Session rules that the vectors do not reach directly: menus bound to entries, removed entries, monitor
//! changes, display limits, stored numbers, name identity, start directories, the alias and window menus.

mod common;

use common::*;
use ft_launcher_core::catalog::{EntryKey, LaunchTarget, RawItem, RawTarget, SourceId};
use ft_launcher_core::persist::{decode_user_data, encode_user_data};
use ft_launcher_core::placement::{place, MonitorInfo, PlaceInput, PointPx};
use ft_launcher_core::session::{Command, Effect, Event, Key, LaunchOutcome, LaunchRequest, MenuItem, Section, WindowItem};
use ft_launcher_core::settings::{Settings, SummonPosition};
use ft_launcher_core::user::{QueryUse, UserData};

const A: &str = "D:\\资料\\报表甲.txt";
const B: &str = "D:\\资料\\报表乙.txt";

fn with_items(paths: &[&str]) -> Harness {
    let mut h = Harness::cat_a();
    for p in paths {
        h.ev(Event::Command(Command::AddUserItem { path: p.to_string(), is_dir: false }));
    }
    h
}

fn menu_items(fx: &[Effect]) -> (EntryKey, Vec<MenuItem>) {
    fx.iter()
        .find_map(|e| match e {
            Effect::ShowMenu { key, items } => Some((key.clone(), items.clone())),
            _ => None,
        })
        .expect("a menu is shown")
}

#[test]
fn a_menu_choice_acts_on_the_entry_it_was_shown_for() {
    let mut h = with_items(&[A, B]);
    h.type_text("报表");
    let first = h.s.view().rows[0].entry.key.clone();
    let (key, items) = menu_items(&h.ev(Event::RowMenu(0)));
    assert_eq!(key, first);
    assert!(items.contains(&MenuItem::RemoveUserItem));
    // Before the choice arrives, an alias moves the other item to the first row.
    let other = if first == EntryKey::for_user_item(A) { EntryKey::for_user_item(B) } else { EntryKey::for_user_item(A) };
    h.ev(Event::Command(Command::AddAlias { key: other.clone(), alias: "报表".into() }));
    assert_eq!(h.s.view().rows[0].entry.key, other);
    h.ev(Event::MenuChosen { key: key.clone(), item: MenuItem::RemoveUserItem });
    let left: Vec<EntryKey> = h.s.user().user_items.iter().map(|u| EntryKey::for_user_item(&u.path)).collect();
    assert_eq!(left, vec![other]);
}

#[test]
fn a_choice_for_an_entry_that_is_gone_does_nothing() {
    let mut h = with_items(&[A]);
    h.type_text("报表");
    let (key, _) = menu_items(&h.ev(Event::RowMenu(0)));
    h.ev(Event::Command(Command::RemoveUserItem(key.clone())));
    let user = h.s.user().clone();
    let fx = h.ev(Event::MenuChosen { key: key.clone(), item: MenuItem::Pin });
    assert!(fx.is_empty(), "{fx:?}");
    assert_eq!(h.s.user(), &user);
    // A choice that was not offered for that entry does nothing either.
    h.type_text("chrome");
    let (k, _) = menu_items(&h.ev(Event::RowMenu(0)));
    assert!(h.ev(Event::MenuChosen { key: k, item: MenuItem::RemoveUserItem }).is_empty());
    // Nor does an answer to the alias prompt once the entry is gone.
    h.ev(Event::Command(Command::AddAlias { key: key.clone(), alias: "x".into() }));
    assert!(!h.s.user().aliases.contains_key(&key));
}

#[test]
fn a_launch_outcome_for_a_removed_entry_records_nothing() {
    let mut h = with_items(&[A]);
    h.type_text("报表");
    let (ticket, _) = launch_of(&h.enter_on("报表甲.txt"));
    h.summon();
    h.ev(Event::Command(Command::RemoveUserItem(EntryKey::for_user_item(A))));
    h.finish(ticket, LaunchOutcome::Started);
    assert!(h.s.user().recents.is_empty());
    assert!(h.s.user().history.totals.is_empty());
}

/// A launch belongs to the entry that was opened, not to its path: an outcome that arrives after the item was
/// removed and the same path added back teaches the new entry nothing (the lead's ruling on the third review,
/// applying the code owner's answer of 2026-12-04, and confirmed by the code owner on 2026-12-04). The new
/// entry has no recent, no total and no learned query, through the alias or otherwise.
#[test]
fn an_old_launch_outcome_teaches_nothing_to_the_same_path_added_back() {
    let mut h = with_items(&[A]);
    let key = EntryKey::for_user_item(A);
    h.ev(Event::Command(Command::AddAlias { key: key.clone(), alias: "周报".into() }));
    h.type_text("周报");
    let (ticket, _) = launch_of(&h.enter_on("报表甲.txt"));
    h.summon();
    h.ev(Event::Command(Command::RemoveUserItem(key.clone())));
    h.ev(Event::Command(Command::AddUserItem { path: A.to_string(), is_dir: false }));
    h.finish(ticket, LaunchOutcome::Started);
    let u = h.s.user();
    assert!(u.recents.is_empty(), "{:?}", u.recents);
    assert_eq!(u.history.total(&key), 0);
    assert!(u.history.by_query.values().all(|m| !m.contains_key(&key)), "{:?}", u.history.by_query);
    assert!(!u.aliases.contains_key(&key));
    // The new entry is found as any fresh entry is, and its own launches do teach it.
    assert!(h.search("周报").is_empty());
    h.open("报表", "报表甲.txt");
    assert_eq!(h.s.user().history.total(&key), 1);
}

/// Removing a user item deletes its aliases and its usage history, and adding the same path again gives a
/// new entry with none (the code owner's answer of 2026-12-04). Another item's data is untouched.
#[test]
fn removal_deletes_aliases_and_history_and_adding_back_is_a_new_entry() {
    let mut h = with_items(&[A, B]);
    let key = EntryKey::for_user_item(A);
    let other = EntryKey::for_user_item(B);
    for k in [&key, &other] {
        h.ev(Event::Command(Command::AddAlias { key: k.clone(), alias: "周报".into() }));
        h.ev(Event::Command(Command::Pin(k.clone())));
    }
    for _ in 0..2 {
        h.open("周报", "报表甲.txt");
        h.open("报表", "报表乙.txt");
    }
    let qk = |q: &str| ft_launcher_core::text::Query::parse(q).unwrap().key.to_string();
    assert_eq!(h.s.user().history.learned(&qk("周报"), &key).0, 2);
    let others = |u: &UserData| {
        (u.aliases.get(&other).cloned(), u.history.total(&other), u.history.learned(&qk("报表"), &other), u.pinned.contains(&other))
    };
    let before = others(h.s.user());

    h.ev(Event::Command(Command::RemoveUserItem(key.clone())));
    let u = h.s.user();
    assert!(!u.aliases.contains_key(&key) && !u.history.totals.contains_key(&key));
    assert!(u.history.by_query.values().all(|m| !m.contains_key(&key)));
    assert!(!u.recents.contains(&key) && !u.pinned.contains(&key));
    assert_eq!(others(u), before, "another item keeps its data");

    h.ev(Event::Command(Command::AddUserItem { path: A.into(), is_dir: false }));
    let u = h.s.user().clone();
    assert!(u.user_items.iter().any(|i| i.path == A), "added again");
    assert!(!u.aliases.contains_key(&key), "no aliases");
    assert_eq!(u.history.total(&key), 0, "no usage history");
    assert_eq!(u.history.learned(&qk("周报"), &key), (0, 0));
    assert!(!u.recents.contains(&key) && !u.pinned.contains(&key));
    let labels: Vec<String> = h.search("周报");
    assert_eq!(labels, vec!["报表乙.txt".to_string()], "the alias reaches only the other item");
}

/// A stored user data file written while removed items' data was set aside still loads: the field is
/// dropped, and the next save does not write it.
#[test]
fn an_old_file_with_set_aside_data_loads_and_drops_it() {
    let mut u = UserData::default();
    u.user_items.push(ft_launcher_core::user::UserItem { path: B.into(), is_dir: false });
    u.record_open(Some("报表"), &EntryKey::for_user_item(B));
    let current = encode_user_data(&u);
    let key = serde_json::to_string(&EntryKey::for_user_item(A)).unwrap();
    let field = format!(
        r#""removed": {{ {key}: {{ "aliases": ["周报"], "by_query": {{ "周报": {{ "count": 2, "last": 1 }} }}, "total": 2 }} }},"#
    );
    let old = current.replacen("\"user_items\":", &format!("{field}\n    \"user_items\":"), 1);
    assert!(old.contains("\"removed\"") && old != current, "{old}");
    let loaded = decode_user_data(&old).expect("loads");
    assert_eq!(loaded, u);
    assert!(!encode_user_data(&loaded).contains("removed"));
}

#[test]
fn a_monitor_change_while_visible_places_the_window_again() {
    let monitors: Vec<MonitorInfo> = layout_1().iter().map(monitor_info).collect();
    let settings = Settings::default();
    let mut h = Harness::new(cat_a(), snapshot(raw_items(&cat_a())), settings, UserData::default(), monitors.clone());
    h.at = PlaceInput { pointer_monitor: 1, foreground_monitor: 1 };
    h.summon();
    assert_eq!(h.s.placement().unwrap().monitor, 1);
    // The second monitor goes away.
    let only = vec![monitors[0]];
    let fx = h.ev(Event::MonitorsChanged(only.clone()));
    let moved = fx.iter().find_map(|e| if let Effect::Move(p) = e { Some(*p) } else { None }).expect("moved");
    assert_eq!(moved.monitor, 0);
    assert!(only[0].work.contains(&moved.max_rect()));
    // A second instance while visible shows it where it now is.
    let fx = h.ev(Event::SecondInstance { at: PlaceInput { pointer_monitor: 0, foreground_monitor: 0 } });
    assert!(fx.iter().any(|e| matches!(e, Effect::Show { placement, .. } if *placement == moved)), "{fx:?}");
}

#[test]
fn display_limits_cut_both_areas() {
    let mut h = Harness::cat_a();
    for id in ["A08", "A03"] {
        let key = h.key_of(id);
        h.ev(Event::Command(Command::Pin(key)));
    }
    h.open("wx", "A01");
    h.open("jsb", "A05");
    assert_eq!(h.empty_view(), (vec!["A08".into(), "A03".into()], vec!["A05".into(), "A01".into()]));
    h.set(|s| {
        s.pinned_limit = 1;
        s.recents_limit = 1;
    });
    assert_eq!(h.empty_view(), (vec!["A08".to_string()], vec!["A05".to_string()]));
}

#[test]
fn clear_history_from_the_window_menu() {
    let mut h = Harness::cat_a();
    h.open("wx", "A01");
    h.summon();
    let fx = h.ev(Event::WindowMenu);
    assert!(fx.contains(&Effect::ShowWindowMenu(vec![WindowItem::AddFile, WindowItem::AddFolder, WindowItem::ClearHistory])));
    h.ev(Event::WindowMenuChosen(WindowItem::ClearHistory));
    assert_eq!(h.empty_view(), (vec![], vec![]));
    assert!(h.s.user().history.totals.is_empty());
}

#[test]
fn add_file_and_folder_from_the_window_menu() {
    let mut h = Harness::cat_a();
    h.summon();
    assert_eq!(h.ev(Event::WindowMenuChosen(WindowItem::AddFile)), vec![Effect::PickPath { folder: false }]);
    assert_eq!(h.ev(Event::WindowMenuChosen(WindowItem::AddFolder)), vec![Effect::PickPath { folder: true }]);
    h.ev(Event::Command(Command::AddUserItem { path: "D:\\资料".into(), is_dir: true }));
    assert_eq!(h.search("资料"), vec!["资料".to_string()]);
}

#[test]
fn aliases_through_the_item_menu() {
    let mut h = Harness::cat_a();
    h.type_text("vsc");
    let key = h.key_of("A03");
    let fx = h.choose("A03", MenuItem::AddAlias);
    assert_eq!(fx, vec![Effect::AskAlias { key: key.clone(), name: "Visual Studio Code".into() }]);
    h.ev(Event::Command(Command::AddAlias { key: key.clone(), alias: "编辑器".into() }));
    assert_eq!(h.search("bjq"), vec!["A03".to_string()]);
    let items = h.menu("A03");
    assert!(items.contains(&MenuItem::RemoveAlias("编辑器".into())), "{items:?}");
    assert!(!items.contains(&MenuItem::RemoveUserItem), "a system entry is not removable");
    h.choose("A03", MenuItem::RemoveAlias("编辑器".into()));
    assert!(h.search("bjq").is_empty());
    assert!(!h.s.user().aliases.contains_key(&key));
}

#[test]
fn stored_extremes_do_not_overflow() {
    let monitors = one_monitor();
    let far = PointPx { x: i32::MAX, y: 0 };
    let p = place(SummonPosition::Remembered, AT_0, Some(far), &monitors);
    assert!(monitors[0].work.contains(&p.max_rect()));
    assert!(p.new_remembered.is_some());
    let p = place(SummonPosition::Remembered, AT_0, Some(PointPx { x: i32::MIN, y: i32::MIN }), &monitors);
    assert!(monitors[0].work.contains(&p.max_rect()));
    // Counters at their limits stay at their limits; the clock is never behind a recorded open.
    let mut u = UserData::default();
    let key = EntryKey::new("item|x");
    u.history.by_query.entry("x".into()).or_default().insert(key.clone(), QueryUse { count: u32::MAX, last: u64::MAX });
    u.history.totals.insert(key.clone(), u32::MAX);
    let mut u = decode_user_data(&encode_user_data(&u)).unwrap();
    assert_eq!(u.history.clock, u64::MAX);
    u.record_open(Some("x"), &key);
    assert_eq!(u.history.by_query["x"][&key], QueryUse { count: u32::MAX, last: u64::MAX });
    assert_eq!(u.history.totals[&key], u32::MAX);
}

#[test]
fn names_that_look_alike_but_differ_stay_two_entries() {
    let item = |name: &str| RawItem {
        source: SourceId::StartMenuUser,
        file: Some(format!("C:\\Menu\\{name}.lnk")),
        display_name: name.into(),
        target: RawTarget::File { path: "C:\\Apps\\A\\a.exe".into(), arguments: String::new(), working_dir: String::new() },
    };
    let catalog = snapshot(vec![item("A"), item("Ａ")]);
    assert_eq!(catalog.entries.len(), 2);
    let catalog = snapshot(vec![item("Foo"), item("foo")]);
    assert_eq!(catalog.entries.len(), 2);
}

#[test]
fn only_an_executable_user_item_gets_its_own_folder_as_start_directory() {
    let mut h = with_items(&["C:\\Tools\\tool.exe", "D:\\资料\\notes.md"]);
    h.type_text("tool");
    let (_, req) = launch_of(&h.enter_on("tool.exe"));
    assert_eq!(req, LaunchRequest::Open(LaunchTarget::ShellFile { file: "C:\\Tools\\tool.exe".into(), working_dir: Some("C:\\Tools".into()) }));
    h.type_text("notes");
    let (_, req) = launch_of(&h.enter_on("notes.md"));
    assert_eq!(req, LaunchRequest::Open(LaunchTarget::ShellFile { file: "D:\\资料\\notes.md".into(), working_dir: None }));
}

#[test]
fn the_window_menu_is_offered_only_while_shown() {
    let mut h = Harness::cat_a();
    assert!(h.ev(Event::WindowMenu).is_empty());
    assert!(h.ev(Event::WindowMenuChosen(WindowItem::ClearHistory)).is_empty());
    h.summon();
    h.key(Key::Escape);
    assert!(!h.s.visible());
    assert!(h.labels(Section::Results).is_empty());
}

/// Remember-position mode before any drag (the code owner's answer of 2026-12-03, as the lead ruled on the
/// third review and the code owner confirmed on 2026-12-04):
/// every summon centres on the primary monitor's work area as it is at that summon, and nothing is written.
/// The first drag release writes the first remembered position.
#[test]
fn remembered_mode_before_any_drag_centres_on_the_primary_monitor() {
    let monitors: Vec<MonitorInfo> = layout_1().iter().map(monitor_info).collect();
    let primary = monitors.iter().position(|m| m.primary).unwrap();
    let other = (primary + 1) % monitors.len();
    let at = PlaceInput { pointer_monitor: other, foreground_monitor: other };
    let p = place(SummonPosition::Remembered, at, None, &monitors);
    let centred = place(SummonPosition::PrimaryMonitor, at, None, &monitors);
    assert_eq!((p.monitor, p.x, p.y, p.width), (primary, centred.x, centred.y, centred.width));
    assert_eq!(p.new_remembered, None, "nothing to remember before a drag");

    let settings = Settings { summon_position: SummonPosition::Remembered, ..Settings::default() };
    let mut h = Harness::new(cat_a(), snapshot(raw_items(&cat_a())), settings, UserData::default(), monitors.clone());
    h.at = at;
    let fx = h.summon();
    assert!(!fx.contains(&Effect::SaveUserData), "nothing is written before a drag: {fx:?}");
    assert_eq!(h.s.user().remembered_position, None);
    assert_eq!(h.s.placement().map(|p| (p.x, p.y)), Some((centred.x, centred.y)));
    h.key(Key::Escape);

    // The primary work area grows to the whole monitor (its taskbar hidden) while the first rectangle would
    // still be fully visible; the next summon, still without a drag, centres on the work area as it is now.
    let mut grown = monitors.clone();
    assert_ne!(grown[primary].work, grown[primary].bounds, "the layout has a taskbar");
    grown[primary].work = grown[primary].bounds;
    h.ev(Event::MonitorsChanged(grown.clone()));
    let now = place(SummonPosition::PrimaryMonitor, at, None, &grown);
    assert_ne!((now.x, now.y), (centred.x, centred.y), "the test moves the centre");
    let fx = h.summon();
    assert!(!fx.contains(&Effect::SaveUserData), "{fx:?}");
    assert_eq!(h.s.placement().map(|p| (p.x, p.y)), Some((now.x, now.y)));
    assert_eq!(h.s.user().remembered_position, None);

    // The first drag release writes the first remembered position.
    let fx = h.ev(Event::DragEnded { top_left: PointPx { x: now.x + 30, y: now.y + 20 }, monitor: primary });
    assert!(fx.contains(&Effect::SaveUserData), "{fx:?}");
    assert_eq!(h.s.user().remembered_position, Some(PointPx { x: now.x + 30, y: now.y + 20 }));
}

/// `.com`, `.bat` and `.cmd` targets are executable entries, as the code owner answered it on 2026-12-03:
/// their menu offers run as administrator (REQ-71), and a user item that is such a file starts in its own
/// folder (REQ-73), exactly as `.exe` does.
#[test]
fn com_bat_and_cmd_are_handled_as_executables() {
    for ext in ["exe", "com", "bat", "cmd", "BAT", "Cmd"] {
        let rows = vec![CatRow { id: "X00".into(), name: "Run Tool".into(), target: format!(r"C:\Tools\run.{ext}") }];
        let mut h = Harness::with_rows(rows);
        h.type_text("run");
        let items = h.menu("X00");
        assert!(items.contains(&MenuItem::RunAsAdmin), "{ext}: {items:?}");
        let (_, req) = {
            let fx = h.choose("X00", MenuItem::RunAsAdmin);
            fx.iter()
                .find_map(|e| match e {
                    Effect::Launch { ticket, request } => Some((*ticket, request.clone())),
                    _ => None,
                })
                .expect("a launch")
        };
        assert!(matches!(req, LaunchRequest::RunAsAdmin(_)), "{ext}: {req:?}");

        let path = format!(r"D:\Tools\build.{ext}");
        let mut h = with_items(&[&path]);
        h.type_text("build");
        let items = h.menu(&format!("build.{ext}"));
        assert!(items.contains(&MenuItem::RunAsAdmin), "{ext}: {items:?}");
        let fx = h.enter_on(&format!("build.{ext}"));
        let req = fx.iter().find_map(|e| if let Effect::Launch { request, .. } = e { Some(request.clone()) } else { None }).unwrap();
        assert_eq!(req, LaunchRequest::Open(LaunchTarget::ShellFile { file: path.clone(), working_dir: Some(r"D:\Tools".into()) }), "{ext}");
    }
    // Anything else still gets neither.
    let mut h = with_items(&[A]);
    h.type_text("报表甲");
    assert!(!h.menu("报表甲.txt").contains(&MenuItem::RunAsAdmin));
    let fx = h.enter_on("报表甲.txt");
    let req = fx.iter().find_map(|e| if let Effect::Launch { request, .. } = e { Some(request.clone()) } else { None }).unwrap();
    assert_eq!(req, LaunchRequest::Open(LaunchTarget::ShellFile { file: A.into(), working_dir: None }));
}

/// One shortcut named Foo to the same program, in `source`, with its own arguments and start directory.
fn foo_shortcut(source: SourceId, file: &str, arguments: &str, working_dir: &str) -> RawItem {
    RawItem {
        source,
        file: Some(file.into()),
        display_name: "Foo".into(),
        target: RawTarget::File {
            path: r"C:\Apps\Foo\foo.exe".into(),
            arguments: arguments.into(),
            working_dir: working_dir.into(),
        },
    }
}

fn foo_harness(items: Vec<RawItem>) -> Harness {
    let rows = vec![CatRow { id: "X00".into(), name: "Foo".into(), target: r"C:\Apps\Foo\foo.exe".into() }];
    Harness::new(rows, snapshot(items), Settings::default(), UserData::default(), one_monitor())
}

fn launched(fx: &[Effect]) -> LaunchRequest {
    fx.iter()
        .find_map(|e| if let Effect::Launch { request, .. } = e { Some(request.clone()) } else { None })
        .unwrap_or_else(|| panic!("a launch: {fx:?}"))
}

/// Shortcuts with one display name and target that disagree on arguments or start directory are one entry
/// (REQ-24), launched through the shortcut of the first source in the order the code owner gave on 2026-12-04:
/// user Start menu, common Start menu, user desktop, public desktop. Every pair of sources, with the
/// shortcuts differing in arguments and then in start directory, by Enter and by run as administrator.
#[test]
fn disagreeing_shortcuts_launch_the_one_of_the_first_source() {
    let order = [SourceId::StartMenuUser, SourceId::StartMenuCommon, SourceId::DesktopUser, SourceId::DesktopCommon];
    let file = |s: SourceId| format!(r"C:\{s:?}\Foo.lnk");
    for (i, &first) in order.iter().enumerate() {
        for &later in &order[i + 1..] {
            for (args, dirs) in [(("--a", "--b"), (r"C:\W", r"C:\W")), (("--a", "--a"), (r"C:\W1", r"C:\W2"))] {
                // The later source's shortcut is listed first, so only the source order can decide.
                let items = vec![
                    foo_shortcut(later, &file(later), args.1, dirs.1),
                    foo_shortcut(first, &file(first), args.0, dirs.0),
                ];
                let case = format!("{first:?} before {later:?}, arguments {args:?}, start directories {dirs:?}");
                let chosen = LaunchTarget::ShellFile { file: file(first), working_dir: None };

                let mut h = foo_harness(items.clone());
                assert_eq!(h.catalog.entries.len(), 1, "{case}: one entry");
                assert_eq!(h.entry("X00").launch_target(), &chosen, "{case}");
                h.type_text("foo");
                assert_eq!(launched(&h.enter_on("X00")), LaunchRequest::Open(chosen.clone()), "{case}");

                let mut h = foo_harness(items);
                h.type_text("foo");
                assert!(h.menu("X00").contains(&MenuItem::RunAsAdmin), "{case}");
                assert_eq!(launched(&h.choose("X00", MenuItem::RunAsAdmin)), LaunchRequest::RunAsAdmin(chosen), "{case}");
            }
        }
    }
}

/// Shortcuts of later sources that disagree among themselves do not matter when the first source has one
/// shortcut: that one is launched.
#[test]
fn disagreement_after_the_first_source_does_not_stop_the_launch() {
    let items = vec![
        foo_shortcut(SourceId::StartMenuCommon, r"C:\Common\Foo.lnk", "", ""),
        foo_shortcut(SourceId::DesktopUser, r"C:\Desk\Foo.lnk", "--a", ""),
        foo_shortcut(SourceId::DesktopUser, r"C:\Desk\Sub\Foo.lnk", "--b", ""),
        foo_shortcut(SourceId::DesktopCommon, r"C:\Public\Foo.lnk", "--c", r"C:\W"),
    ];
    let mut h = foo_harness(items);
    h.type_text("foo");
    let chosen = LaunchTarget::ShellFile { file: r"C:\Common\Foo.lnk".into(), working_dir: None };
    assert_eq!(launched(&h.enter_on("X00")), LaunchRequest::Open(chosen));
}

/// Disagreeing shortcuts in one source launch the one whose shortcut file path sorts first (the code owner's
/// answer of 2026-12-04), compared as the catalog compares paths for identity: case and separators do not
/// count, and the order is ascending. In the first source with shortcuts, by Enter and by run as administrator.
#[test]
fn disagreeing_shortcuts_in_one_source_launch_the_one_whose_path_sorts_first() {
    let cases: &[(SourceId, &[&str], &str)] = &[
        (SourceId::StartMenuUser, &[r"C:\Menu\Sub\Foo.lnk", r"C:\Menu\Foo.lnk"], r"C:\Menu\Foo.lnk"),
        (SourceId::StartMenuUser, &[r"C:\Menu\b.lnk", r"c:\menu\A.lnk"], r"c:\menu\A.lnk"),
        (SourceId::StartMenuCommon, &[r"C:\Menu\B\Foo.lnk", r"C:/Menu/a/Foo.lnk", r"C:\Menu\C.lnk"], r"C:/Menu/a/Foo.lnk"),
        (SourceId::DesktopCommon, &[r"C:\Public\Foo 2.lnk", r"C:\Public\Foo 10.lnk"], r"C:\Public\Foo 10.lnk"),
    ];
    for (source, files, first) in cases {
        for (args, dir) in [(true, false), (false, true)] {
            let items: Vec<RawItem> = files
                .iter()
                .enumerate()
                .map(|(i, f)| {
                    let a = if args { format!("--{i}") } else { String::new() };
                    let w = if dir { format!(r"C:\W{i}") } else { String::new() };
                    foo_shortcut(*source, f, &a, &w)
                })
                .collect();
            let case = format!("{files:?} in {source:?}, differing in {}", if args { "arguments" } else { "start directory" });
            let chosen = LaunchTarget::ShellFile { file: first.to_string(), working_dir: None };

            let mut h = foo_harness(items.clone());
            assert_eq!(h.catalog.entries.len(), 1, "{case}: one entry");
            h.type_text("foo");
            assert_eq!(launched(&h.enter_on("X00")), LaunchRequest::Open(chosen.clone()), "{case}");

            let mut h = foo_harness(items);
            h.type_text("foo");
            assert_eq!(launched(&h.choose("X00", MenuItem::RunAsAdmin)), LaunchRequest::RunAsAdmin(chosen), "{case}");
        }
    }
}

/// The item menu of an entry whose target is a protocol address has no "open location" (the code owner's
/// answer of 2026-12-04). The rest of its menu works: pin, unpin and aliases, and the entry still launches.
/// A file entry beside it keeps "open location".
#[test]
fn a_protocol_entry_has_no_open_location_and_the_rest_of_its_menu_works() {
    let rows = vec![
        CatRow { id: "X00".into(), name: "某游戏".into(), target: "gamehub://run/12345".into() },
        CatRow { id: "X01".into(), name: "某工具".into(), target: r"C:\Tools\tool.exe".into() },
    ];
    let mut h = Harness::with_rows(rows);
    h.type_text("某游戏");
    assert_eq!(h.menu("X00"), vec![MenuItem::Pin, MenuItem::AddAlias]);
    // Not offered, so not acted on.
    let fx = h.choose("X00", MenuItem::OpenLocation);
    assert!(!fx.iter().any(|e| matches!(e, Effect::Launch { .. })), "{fx:?}");

    let key = h.key_of("X00");
    h.choose("X00", MenuItem::Pin);
    assert!(h.s.user().pinned.contains(&key));
    assert_eq!(h.menu("X00"), vec![MenuItem::Unpin, MenuItem::AddAlias]);
    h.ev(Event::Command(Command::AddAlias { key: key.clone(), alias: "游戏".into() }));
    assert_eq!(h.menu("X00"), vec![MenuItem::Unpin, MenuItem::AddAlias, MenuItem::RemoveAlias("游戏".into())]);
    h.choose("X00", MenuItem::RemoveAlias("游戏".into()));
    h.choose("X00", MenuItem::Unpin);
    assert!(!h.s.user().pinned.contains(&key));
    assert!(h.s.user().aliases.get(&key).is_none_or(|a| a.is_empty()));

    let fx = h.enter_on("X00");
    assert!(matches!(launched(&fx), LaunchRequest::Open(LaunchTarget::ShellFile { ref file, .. }) if file.ends_with(".url")), "{fx:?}");

    h.type_text("某工具");
    assert!(h.menu("X01").contains(&MenuItem::OpenLocation));
}

/// The source order comes before the path order: a later source's shortcut whose path sorts first is not
/// launched.
#[test]
fn the_source_order_comes_before_the_path_order() {
    let items = vec![
        foo_shortcut(SourceId::StartMenuUser, r"C:\Z\Foo.lnk", "--z", ""),
        foo_shortcut(SourceId::StartMenuUser, r"C:\Y\Foo.lnk", "--y", ""),
        foo_shortcut(SourceId::StartMenuCommon, r"C:\A\Foo.lnk", "--a", ""),
    ];
    let mut h = foo_harness(items);
    h.type_text("foo");
    let chosen = LaunchTarget::ShellFile { file: r"C:\Y\Foo.lnk".into(), working_dir: None };
    assert_eq!(launched(&h.enter_on("X00")), LaunchRequest::Open(chosen));
}

/// While "search local apps" is off, pinned and recent entries from the system sources are not shown, and
/// their records are kept: turned on again, they are shown where they were, in the same order (the code
/// owner's answer of 2026-12-04). The display limits apply to what is shown.
#[test]
fn local_apps_off_hides_their_pins_and_recents_and_keeps_them() {
    let mut h = with_items(&[A, B]);
    for key in [h.key_of("A08"), EntryKey::for_user_item(A), h.key_of("A03")] {
        h.ev(Event::Command(Command::Pin(key)));
    }
    h.open("wx", "A01");
    h.open("报表乙", "报表乙.txt");
    h.open("jsb", "A05");
    let all = (vec!["A08".to_string(), "报表甲.txt".into(), "A03".into()], vec!["A05".to_string(), "报表乙.txt".into(), "A01".into()]);
    assert_eq!(h.empty_view(), all);
    let user = h.s.user().clone();

    h.set(|s| s.search_local_apps = false);
    assert_eq!(h.empty_view(), (vec!["报表甲.txt".to_string()], vec!["报表乙.txt".to_string()]));
    assert_eq!(h.s.user(), &user, "the records are kept");
    h.set(|s| {
        s.pinned_limit = 1;
        s.recents_limit = 1;
    });
    assert_eq!(h.empty_view(), (vec!["报表甲.txt".to_string()], vec!["报表乙.txt".to_string()]), "limits cut what is shown");

    h.set(|s| {
        s.search_local_apps = true;
        s.pinned_limit = 10;
        s.recents_limit = 10;
    });
    assert_eq!(h.empty_view(), all, "shown again where they were");
    assert_eq!(h.s.user(), &user);
}

/// REQ-80: launches of a removed user item that end after it was removed and its path added back teach the
/// new entry nothing, whether they fail, are cancelled or succeed, even when all of them are outstanding at
/// once.
#[test]
fn late_failures_and_successes_of_a_removed_item_teach_the_item_added_back_nothing() {
    for outcomes in [
        vec![LaunchOutcome::Failed, LaunchOutcome::Failed],
        vec![LaunchOutcome::Failed, LaunchOutcome::Started],
        vec![LaunchOutcome::Started, LaunchOutcome::Cancelled, LaunchOutcome::Failed],
    ] {
        let mut h = with_items(&[A]);
        let key = EntryKey::for_user_item(A);
        let tickets: Vec<u64> = outcomes
            .iter()
            .map(|_| {
                h.type_text("报表甲");
                launch_of(&h.enter_on("报表甲.txt")).0
            })
            .collect();
        h.ev(Event::Command(Command::RemoveUserItem(key.clone())));
        h.ev(Event::Command(Command::AddUserItem { path: A.into(), is_dir: false }));
        for (t, o) in tickets.into_iter().zip(&outcomes) {
            h.finish(t, *o);
        }
        let u = h.s.user();
        assert!(u.recents.is_empty(), "{outcomes:?}: {:?}", u.recents);
        assert_eq!(u.history.total(&key), 0, "{outcomes:?}");
        assert!(u.history.by_query.values().all(|m| !m.contains_key(&key)), "{outcomes:?}");
        assert!(h.empty_view().1.is_empty(), "{outcomes:?}");
    }
}
