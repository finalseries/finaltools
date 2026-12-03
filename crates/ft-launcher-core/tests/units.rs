//! Checks of single pieces that the vectors reach only indirectly.

mod common;

use common::*;
use ft_launcher_core::catalog::EntryKey;
use ft_launcher_core::filter::{keep_shortcut, keep_url};
use ft_launcher_core::matcher::{ranges, Matcher, DETERMINED};
use ft_launcher_core::name::IndexedName;
use ft_launcher_core::pathkey::{extension, file_name, parent, PathKey};
use ft_launcher_core::persist::{decode_settings, decode_user_data, encode_settings, encode_user_data, LoadError};
use ft_launcher_core::placement::{place, slot_at, slot_rect, window_height, Dpi, MonitorInfo, PlaceInput, PointPx, RectPx};
use ft_launcher_core::session::{Command, Event, Key};
use ft_launcher_core::settings::{InputRetention, Settings, SummonPosition};
use ft_launcher_core::text::Query;
use ft_launcher_core::user::UserData;

#[test]
fn path_keys_ignore_case_and_separator_spelling() {
    let a = PathKey::from_windows_path("C:\\Apps\\Baz\\baz.exe");
    for other in ["c:/apps/BAZ/Baz.exe", "C:\\Apps\\.\\Baz\\..\\Baz\\baz.exe", "\\\\?\\C:\\Apps\\Baz\\baz.exe", "C:\\\\Apps\\Baz\\baz.exe"] {
        assert_eq!(PathKey::from_windows_path(other), a, "{other}");
    }
    assert_ne!(PathKey::from_windows_path("D:\\Apps\\Baz\\baz.exe"), a);
    assert_eq!(
        PathKey::from_windows_path("\\\\?\\UNC\\server\\share\\x.exe"),
        PathKey::from_windows_path("\\\\SERVER\\share\\X.EXE")
    );
    assert_eq!(PathKey::from_windows_path("C:\\..\\..\\a.exe"), PathKey::from_windows_path("C:\\a.exe"));
}

#[test]
fn path_pieces() {
    assert_eq!(extension("C:\\A\\b.EXE").as_deref(), Some("exe"));
    assert_eq!(extension("C:\\A.d\\b"), None);
    assert_eq!(file_name("D:\\资料\\报告 2026.txt"), "报告 2026.txt");
    assert_eq!(file_name("D:\\资料\\"), "资料");
    assert_eq!(parent("C:\\Tools\\tool.exe"), Some("C:\\Tools"));
    assert_eq!(parent("C:\\tool.exe"), Some("C:\\"));
    assert_eq!(parent("tool.exe"), None);
}

#[test]
fn filter_rules() {
    assert!(keep_shortcut("C:\\Apps\\Cleaner\\cleaner.exe", ""));
    assert!(!keep_shortcut("C:\\Apps\\Foo\\unins000.exe", ""));
    assert!(!keep_shortcut("C:\\Apps\\Foo\\help.chm", ""));
    assert!(!keep_shortcut("C:\\Apps\\Foo\\readme.txt", ""));
    assert!(!keep_shortcut("C:\\Windows\\System32\\msiexec.exe", "/x {0000}"));
    assert!(keep_shortcut("C:\\Windows\\System32\\msiexec.exe", "/i pkg.msi"));
    assert!(!keep_shortcut("C:\\Apps\\Foo\\setup.exe", "--uninstall"));
    assert!(!keep_shortcut("", ""));
    assert!(keep_url("gamehub://run/12345", true));
    assert!(!keep_url("gamehub://run/12345", false));
    assert!(!keep_url("HTTPS://example.com/", true));
}

#[test]
fn query_folding() {
    let q = Query::parse("  ＱＱ　音乐  ").unwrap();
    assert_eq!(q.key.as_ref(), "qq音乐");
    assert_eq!(q.trimmed.iter().collect::<String>(), "qq\u{3000}音乐");
    // Symbols keep their width (REQ-49): a full-width plus is not an ASCII plus.
    assert_eq!(Query::parse("＋").unwrap().key.as_ref(), "＋");
    assert_eq!(Query::parse("Ａ１").unwrap().key.as_ref(), "a1");
    assert!(Query::parse(" \u{3000} ").is_none());
}

#[test]
fn highlight_ranges_merge() {
    assert_eq!(ranges(&[0, 1, 2, 5, 7, 8]), vec![0..3, 5..6, 7..9]);
}

#[test]
fn no_length_limit() {
    let long: String = "网易云音乐".repeat(50);
    let name = IndexedName::new(&long);
    let q: String = "wangyiyunyinyue".repeat(50);
    let m = Matcher::new().match_name(&Query::parse(&q).unwrap(), &name, DETERMINED).expect("matches");
    assert_eq!(m.highlights.len(), 250);
}

#[test]
fn stores_round_trip_and_reject_damage() {
    let s = Settings { summon_position: SummonPosition::Remembered, input_retention: InputRetention::Never, ..Settings::default() };
    assert_eq!(decode_settings(&encode_settings(&s)), Ok(s));
    let mut u = UserData::default();
    u.add_user_item("D:\\资料\\报告 2026.txt", false);
    let k = EntryKey::new("lnk|C:\\APPS\\A.EXE|a");
    u.set_aliases(&k, vec!["编辑器".into(), "  ".into()]);
    u.pin(&k);
    u.record_open(Some("a"), &k);
    u.remembered_position = Some(PointPx { x: -100, y: 20 });
    assert_eq!(decode_user_data(&encode_user_data(&u)), Ok(u));
    assert_eq!(decode_user_data("{not json"), Err(LoadError::Unreadable));
    assert_eq!(decode_user_data("{\"v\":9,\"data\":{}}"), Err(LoadError::Version(9)));
    assert_eq!(decode_settings("{\"v\":1,\"data\":{}}"), Ok(Settings::default()));
}

#[test]
fn narrow_work_area_narrows_the_window() {
    let b = RectPx { left: 0, top: 0, right: 600, bottom: 300 };
    let m = [MonitorInfo { primary: true, bounds: b, work: b, dpi: Dpi(192) }];
    let at = PlaceInput { pointer_monitor: 0, foreground_monitor: 0 };
    let p = place(SummonPosition::PointerMonitor, at, None, &m);
    assert_eq!(p.width, 600);
    assert!(m[0].work.contains(&p.max_rect()));
    assert!(p.max_lines < 8);
}

#[test]
fn selection_scrolls_into_view() {
    let short = RectPx { left: 0, top: 0, right: 1920, bottom: 300 };
    let monitors = vec![MonitorInfo { primary: true, bounds: short, work: short, dpi: Dpi(96) }];
    let rows = cat_a();
    let mut h = Harness::new(rows.clone(), snapshot(raw_items(&rows)), Settings::default(), UserData::default(), monitors);
    h.search("e");
    let lines = h.s.placement().unwrap().max_lines as usize;
    let n = h.s.view().rows.len();
    assert!(n > lines, "{n} rows, {lines} lines");
    for _ in 0..n - 1 {
        h.key(Key::Down);
        let v = h.s.view();
        let l = v.lines.iter().position(|x| *x == ft_launcher_core::session::Line::Row(v.selected.unwrap())).unwrap();
        assert!(v.top <= l && l < v.top + lines, "line {l} outside {}..{}", v.top, v.top + lines);
    }
    h.key(Key::Down);
    assert_eq!(h.s.view().top, 0);
}

#[test]
fn retention_keeps_text_up_to_the_limit() {
    let mut h = Harness::cat_a();
    h.type_text("abc");
    h.ev(Event::Deactivated);
    h.advance(29_000);
    h.summon();
    assert_eq!(h.s.text(), "abc");
    h.ev(Event::Deactivated);
    h.advance(31_000);
    h.summon();
    assert_eq!(h.s.text(), "");
}

#[test]
fn removing_a_user_item_clears_pins_recents_and_history() {
    let mut h = Harness::cat_a();
    h.ev(Event::Command(Command::AddUserItem { path: "D:\\x\\a.txt".into(), is_dir: false }));
    h.open("a.txt", "a.txt");
    let key = EntryKey::for_user_item("D:\\x\\a.txt");
    h.ev(Event::Command(Command::Pin(key.clone())));
    h.ev(Event::Command(Command::RemoveUserItem(key.clone())));
    let u = h.s.user();
    assert!(u.user_items.is_empty() && !u.pinned.contains(&key) && !u.recents.contains(&key));
    assert!(u.history.totals.is_empty() && u.history.by_query.is_empty());
}

#[test]
fn opening_from_the_empty_view_does_not_teach_a_query() {
    let mut h = Harness::cat_a();
    h.open("chrome", "A08");
    h.empty_view();
    let (t, _) = h.click("A08");
    h.finish(t, ft_launcher_core::session::LaunchOutcome::Started);
    assert_eq!(h.s.user().history.by_query["chrome"].values().next().unwrap().count, 1);
}

/// Drawing and hit testing share the line slots: every pixel row of a slot maps back to that slot, the input
/// row maps to none, and the window grows with the shown lines up to the placement's limit.
#[test]
fn layout_slots_agree_with_hit_testing() {
    for dpi in [96, 120, 144, 168, 192, 216] {
        let m = MonitorInfo {
            primary: true,
            bounds: RectPx { left: 0, top: 0, right: 3840, bottom: 2160 },
            work: RectPx { left: 0, top: 0, right: 3840, bottom: 2100 },
            dpi: Dpi(dpi),
        };
        let p = place(SummonPosition::PointerMonitor, PlaceInput { pointer_monitor: 0, foreground_monitor: 0 }, None, &[m]);
        assert_eq!(slot_at(&p, 0), None);
        assert_eq!(slot_at(&p, Dpi(dpi).px(56) - 1), None);
        for k in 0..p.max_lines as usize {
            let (top, bottom) = slot_rect(&p, k);
            assert!(bottom > top);
            for y in top..bottom {
                assert_eq!(slot_at(&p, y), Some(k), "dpi {dpi} y {y}");
            }
        }
        assert_eq!(slot_at(&p, slot_rect(&p, p.max_lines as usize - 1).1), None);
        assert_eq!(window_height(&p, 0), Dpi(dpi).px(56 + 44));
        assert_eq!(window_height(&p, 3), Dpi(dpi).px(56 + 3 * 44));
        assert_eq!(window_height(&p, 100), p.max_height);
    }
}

/// REQ-27: a shortcut file that could not be read keeps the item it gave before; the others are replaced as
/// usual, and a file that never gave an item adds none.
#[test]
fn an_unreadable_shortcut_keeps_its_previous_item() {
    use ft_launcher_core::catalog::{CatalogBuilder, RawItem, RawTarget, ScanOutcome, SourceHealth, SourceId};
    let item = |file: &str, name: &str| RawItem {
        source: SourceId::StartMenuUser,
        file: Some(file.into()),
        display_name: name.into(),
        target: RawTarget::File { path: format!("C:/Apps/{name}.exe"), arguments: String::new(), working_dir: String::new() },
    };
    let s = SourceId::StartMenuUser;
    let mut b = CatalogBuilder::new();
    b.apply(s, ScanOutcome::Ok(vec![item("m/a.lnk", "Alpha"), item("m/b.lnk", "Beta")]));
    b.apply(
        s,
        ScanOutcome::Partial { items: vec![item("m/a.lnk", "Alpha"), item("m/c.lnk", "Gamma")], unreadable: vec!["m/b.lnk".into(), "m/d.lnk".into()] },
    );
    let mut names: Vec<&str> = b.items(s).iter().map(|i| i.display_name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["Alpha", "Beta", "Gamma"]);
    assert_eq!(b.health(s), SourceHealth::Stale);
    assert!(ScanOutcome::Partial { items: Vec::new(), unreadable: Vec::new() }.needs_retry());
    // Once it reads again, the file's item is the one read now.
    b.apply(s, ScanOutcome::Ok(vec![item("m/a.lnk", "Alpha"), item("m/b.lnk", "Beta 2")]));
    let names: Vec<&str> = b.items(s).iter().map(|i| i.display_name.as_str()).collect();
    assert_eq!(names, ["Alpha", "Beta 2"]);
    assert_eq!(b.health(s), SourceHealth::Fresh);
}
