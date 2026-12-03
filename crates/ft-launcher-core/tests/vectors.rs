//! One test per vector id of section 4 that the core can decide, named by the id. Every test drives the
//! session, typing each query one character at a time, and one test runs them all in a row.

mod common;

use std::sync::Arc;

use common::*;
use ft_launcher_core::catalog::{
    CatalogBuilder, Entry, EntryKey, LaunchTarget, RawItem, RawTarget, ScanOutcome, SourceHealth, SourceId, SOURCES,
};
use ft_launcher_core::placement::{Dpi, MonitorInfo, PlaceInput, Placement, PointPx, WIDTH_DIP};
use ft_launcher_core::session::{Command, Effect, Event, Key, LaunchOutcome, LaunchRequest, Line, MenuItem, Section, Status};
use ft_launcher_core::settings::{InputRetention, SummonPosition};
use ft_launcher_core::user::LEARN_AFTER;

// ---- 4.3 match and highlight tables -------------------------------------------------------------------------

fn check_m(id: &str) {
    let row = m_row(id);
    let mut h = Harness::cat_a();
    let got = h.search(&row.query);
    for m in &row.must {
        assert!(got.contains(m), "{id}: {m} missing from {got:?}");
    }
    for m in &row.must_not {
        assert!(!got.contains(m), "{id}: {m} must not be in {got:?}");
    }
    if let Some(f) = &row.first {
        assert_eq!(got.first(), Some(f), "{id}: first of {got:?}");
    }
    assert!(!h.unresolved(), "{id}");
    if row.query.trim().is_empty() {
        // M-27: the pinned and recent areas, which are empty in a fresh state: the guide, no rows.
        assert_eq!(h.s.view().lines, vec![Line::Status(Status::Guide { loading: false })], "{id}");
        assert!(h.s.view().rows.is_empty(), "{id}");
        // With something pinned, exactly that is shown, not the catalog.
        let key = h.key_of("A08");
        h.ev(Event::Command(Command::Pin(key)));
        assert_eq!(h.s.view().lines, vec![Line::Header(Section::Pinned), Line::Row(0)], "{id}");
        assert_eq!(h.labels(Section::Pinned), vec!["A08".to_string()], "{id}");
    } else if row.must.is_empty() && row.must_not.len() == h.rows.len() {
        // M-26: an explicit empty state.
        assert!(got.is_empty(), "{id}: {got:?}");
        assert_eq!(h.status(), Some(Status::NoMatch { loading: false }), "{id}");
    }
}

fn check_h(id: &str) {
    let row = h_row(id);
    let mut h = Harness::cat_a();
    h.search(&row.query);
    let r = h
        .s
        .view()
        .rows
        .iter()
        .find(|r| *r.entry.name.display == *row.name)
        .unwrap_or_else(|| panic!("{id}: {} not found", row.name));
    assert_eq!(r.alias, None, "{id}");
    assert_eq!(r.highlights, marked_indices(&row.name, &row.marked), "{id}");
}

// ---- 4.2 sources --------------------------------------------------------------------------------------------

fn lnk(source: SourceId, file: &str, target: &str) -> RawItem {
    let name = file.rsplit('\\').next().unwrap().trim_end_matches(".lnk").to_string();
    RawItem {
        source,
        file: Some(file.to_string()),
        display_name: name,
        target: RawTarget::File { path: target.to_string(), arguments: String::new(), working_dir: String::new() },
    }
}

fn url(source: SourceId, file: &str, link: &str, has_handler: bool) -> RawItem {
    let name = file.rsplit('\\').next().unwrap().trim_end_matches(".url").to_string();
    RawItem {
        source,
        file: Some(file.to_string()),
        display_name: name,
        target: RawTarget::Url { url: link.to_string(), scheme_has_handler: has_handler },
    }
}

const UM: SourceId = SourceId::StartMenuUser;
const CM: SourceId = SourceId::StartMenuCommon;
const DT: SourceId = SourceId::DesktopUser;

fn built(items: Vec<RawItem>) -> Vec<Arc<Entry>> {
    snapshot(items).entries.clone()
}

fn named<'a>(entries: &'a [Arc<Entry>], name: &str) -> Vec<&'a Arc<Entry>> {
    entries.iter().filter(|e| &*e.name.display == name).collect()
}

/// Searches the built entries through a session, the way a user finds them.
fn findable(items: Vec<RawItem>, q: &str) -> Vec<String> {
    let catalog = snapshot(items);
    let mut h = Harness::new(Vec::new(), catalog, Default::default(), Default::default(), one_monitor());
    h.search(q)
}

// ---- 4.8 layouts --------------------------------------------------------------------------------------------

fn layout_session(mode: SummonPosition) -> Harness {
    let monitors: Vec<MonitorInfo> = layout_1().iter().map(monitor_info).collect();
    let mut h = Harness::new(cat_a(), snapshot(raw_items(&cat_a())), Default::default(), Default::default(), monitors);
    h.set(|s| s.summon_position = mode);
    h
}

fn shown(effects: &[Effect]) -> Placement {
    effects
        .iter()
        .find_map(|e| match e {
            Effect::Show { placement, .. } => Some(*placement),
            _ => None,
        })
        .expect("the window is shown")
}

fn scaled(dpi: u32) -> i32 {
    ((WIDTH_DIP as f64) * dpi as f64 / 96.0).round() as i32
}

/// Inside the work area of `m`; centred within one pixel when `centred`.
fn assert_placed(p: &Placement, m: &MonitorInfo, centred: bool) {
    let r = p.max_rect();
    assert!(m.work.contains(&r), "{r:?} not inside {:?}", m.work);
    if centred {
        let (wc, rc) = (m.work.left + m.work.right, r.left + r.right);
        assert!((wc - rc).abs() <= 2, "centre {rc}/2 vs {wc}/2");
    }
}

fn monitors_of(_: &Harness) -> Vec<MonitorInfo> {
    layout_1().iter().map(monitor_info).collect()
}

// ---- 4.5 pinned and recent sequence -------------------------------------------------------------------------

fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// Runs P-01 to P-`upto`, checking every step on the way.
fn pinned_and_recent(upto: usize) {
    let mut h = Harness::cat_a();
    // Each step checks the whole view: headers, rows in order, or the guide when both areas are empty.
    let step = |n: usize, h: &mut Harness, pinned: &[&str], recent: Option<&[&str]>| {
        let (p, r) = h.empty_view();
        let recent = recent.unwrap_or(&[]);
        assert_eq!(p, strs(pinned), "P-{n:02} pinned");
        assert_eq!(r, strs(recent), "P-{n:02} recent");
        let mut lines = Vec::new();
        let mut row = 0;
        for (section, list) in [(Section::Pinned, pinned), (Section::Recent, recent)] {
            if !list.is_empty() {
                lines.push(Line::Header(section));
                for _ in list.iter() {
                    lines.push(Line::Row(row));
                    row += 1;
                }
            }
        }
        if lines.is_empty() {
            lines.push(Line::Status(Status::Guide { loading: false }));
        }
        assert_eq!(h.s.view().lines, lines, "P-{n:02} view");
        n >= upto
    };
    // P-01
    if step(1, &mut h, &[], Some(&[])) {
        return;
    }
    h.open("wx", "A01");
    if step(2, &mut h, &[], Some(&["A01"])) {
        return;
    }
    h.open("chrome", "A08");
    if step(3, &mut h, &[], Some(&["A08", "A01"])) {
        return;
    }
    h.empty_view();
    let (t, _) = h.click("A01");
    h.finish(t, LaunchOutcome::Started);
    if step(4, &mut h, &[], Some(&["A01", "A08"])) {
        return;
    }
    h.empty_view();
    assert!(h.menu("A08").contains(&MenuItem::Pin));
    h.choose("A08", MenuItem::Pin);
    if step(5, &mut h, &["A08"], Some(&["A01"])) {
        return;
    }
    h.type_text("vsc");
    h.choose("A03", MenuItem::Pin);
    if step(6, &mut h, &["A08", "A03"], Some(&["A01"])) {
        return;
    }
    let key = h.key_of("A03");
    h.ev(Event::Command(Command::MovePinned { key, to: 0 }));
    if step(7, &mut h, &["A03", "A08"], Some(&["A01"])) {
        return;
    }
    h.empty_view();
    assert!(h.menu("A01").contains(&MenuItem::RemoveFromRecents));
    h.choose("A01", MenuItem::RemoveFromRecents);
    if step(8, &mut h, &["A03", "A08"], Some(&[])) {
        return;
    }
    let mut h = h.restart();
    if step(9, &mut h, &["A03", "A08"], Some(&[])) {
        return;
    }
    h.empty_view();
    h.choose("A08", MenuItem::Unpin);
    // Declared: A08 is still in the recent list, so it shows there again once it is no longer pinned.
    if step(10, &mut h, &["A03"], Some(&["A08"])) {
        return;
    }
    h.set(|s| s.show_recents = false);
    h.open("jsb", "A05");
    h.ev(Event::Deactivated);
    h.summon();
    step(11, &mut h, &["A03"], None);
}

// ---- 4.10 user items and aliases ----------------------------------------------------------------------------

const REPORT: &str = "D:\\资料\\报告 2026.txt";
const REPORT_NAME: &str = "报告 2026.txt";

/// Runs L-01 to L-`upto`.
fn user_items(upto: usize) {
    let mut h = Harness::cat_a();
    // L-01
    h.ev(Event::Command(Command::AddUserItem { path: REPORT.into(), is_dir: false }));
    for q in ["报告", "baogao", "bg"] {
        assert!(h.search(q).contains(&REPORT_NAME.to_string()), "L-01 {q}");
    }
    if upto == 1 {
        return;
    }
    // L-02
    let a03 = h.key_of("A03");
    h.ev(Event::Command(Command::SetAliases(a03.clone(), vec!["编辑器".into()])));
    let got = h.search("bjq");
    assert_eq!(got.iter().filter(|x| *x == "A03").count(), 1, "L-02 {got:?}");
    let row = &h.s.view().rows[h.row_of("A03")];
    assert_eq!(row.alias.as_deref(), Some("编辑器"), "L-02 the row names the alias");
    if upto == 2 {
        return;
    }
    // L-03
    let got = h.search("vsc");
    assert_eq!(got.iter().filter(|x| *x == "A03").count(), 1, "L-03 {got:?}");
    if upto == 3 {
        return;
    }
    // L-04
    let report = EntryKey::for_user_item(REPORT);
    h.ev(Event::UserItemsChecked(vec![(report.clone(), false)]));
    h.search("报告");
    let row = &h.s.view().rows[h.row_of(REPORT_NAME)];
    assert!(row.entry.broken, "L-04");
    if upto == 4 {
        return;
    }
    // L-05: another user item stays.
    h.ev(Event::Command(Command::AddUserItem { path: "D:\\资料\\备忘.txt".into(), is_dir: false }));
    h.search("报告");
    assert!(h.menu(REPORT_NAME).contains(&MenuItem::RemoveUserItem));
    h.choose(REPORT_NAME, MenuItem::RemoveUserItem);
    assert!(!h.search("报告").contains(&REPORT_NAME.to_string()), "L-05");
    assert!(h.search("备忘").contains(&"备忘.txt".to_string()), "L-05 other item");
    assert!(h.s.user().user_items.iter().all(|u| u.path != REPORT));
    if upto == 5 {
        return;
    }
    // L-06
    let mut h = h.restart();
    let got = h.search("bjq");
    assert_eq!(got.iter().filter(|x| *x == "A03").count(), 1, "L-06 {got:?}");
    if upto == 6 {
        return;
    }
    // L-07
    h.ev(Event::Command(Command::AddUserItem { path: "D:\\资料\\chrome.txt".into(), is_dir: false }));
    h.set(|s| s.search_local_apps = false);
    let got = h.search("chrome");
    assert!(!got.contains(&"A08".to_string()), "L-07 {got:?}");
    assert!(got.contains(&"chrome.txt".to_string()), "L-07 {got:?}");
}

// ---- 4.11 refresh -------------------------------------------------------------------------------------------

fn new_app() -> RawItem {
    lnk(UM, "C:\\Menu\\NewApp.lnk", "C:\\Apps\\NewApp\\newapp.exe")
}

fn names_in(b: &CatalogBuilder) -> Vec<String> {
    b.build().entries.iter().map(|e| e.name.display.to_string()).collect()
}

fn scanned_builder(items: &[RawItem]) -> CatalogBuilder {
    let mut b = CatalogBuilder::new();
    for s in SOURCES {
        b.apply(s, ScanOutcome::Ok(items.iter().filter(|i| i.source == s).cloned().collect()));
    }
    b
}

macro_rules! vectors {
    ($($name:ident $body:block)*) => {
        mod run {
            #[allow(unused_imports)]
            use super::*;
            $( pub fn $name() $body )*
        }
        $( #[test] fn $name() { run::$name() } )*
        /// Every vector above in one run. Probes are always active; no vector query reaches a stop.
        #[test]
        fn all_spec_vectors_with_probes_active_reach_no_marker() { $( run::$name(); )* }
    };
}

vectors! {
    // 4.1
    cat_a_catalog {
        let rows = cat_a();
        assert_eq!(rows.len(), 14);
        let catalog = snapshot(raw_items(&rows));
        assert_eq!(catalog.entries.len(), rows.len());
        assert!(catalog.all_scanned());
    }

    // 4.2
    src_01 {
        let e = built(vec![lnk(UM, "C:\\Menu\\微信.lnk", "C:\\Apps\\Weixin\\Weixin.exe")]);
        assert_eq!(e.len(), 1);
        assert_eq!(&*e[0].name.display, "微信");
    }
    src_02 {
        let e = built(vec![lnk(UM, "C:\\Menu\\工具\\Notepad++.lnk", "C:\\Apps\\Npp\\notepad++.exe")]);
        assert_eq!(named(&e, "Notepad++").len(), 1);
    }
    src_03 {
        assert!(built(vec![lnk(UM, "C:\\Menu\\微信\\卸载微信.lnk", "C:\\Apps\\Weixin\\uninst.exe")]).is_empty());
    }
    src_04 {
        assert!(built(vec![lnk(CM, "C:\\Common\\Foo\\Uninstall Foo.lnk", "C:\\Apps\\Foo\\unins000.exe")]).is_empty());
    }
    src_05 {
        assert!(built(vec![lnk(CM, "C:\\Common\\Foo\\Foo 帮助文档.lnk", "C:\\Apps\\Foo\\help.chm")]).is_empty());
    }
    src_06 {
        assert!(built(vec![url(CM, "C:\\Common\\Foo\\Foo 官方网站.url", "https://example.com/", true)]).is_empty());
    }
    src_07 {
        let e = built(vec![url(DT, "C:\\Desk\\某游戏.url", "gamehub://run/12345", true)]);
        assert_eq!(e.len(), 1);
        assert_eq!(&*e[0].name.display, "某游戏");
    }
    src_08 {
        assert!(built(vec![url(DT, "C:\\Desk\\新闻站.url", "http://example.com/news", true)]).is_empty());
    }
    src_09 {
        let items = vec![lnk(UM, "C:\\Menu\\Foo.lnk", "C:\\Apps\\Foo\\foo.exe"), lnk(CM, "C:\\Common\\Foo.lnk", "C:\\Apps\\Foo\\foo.exe")];
        assert_eq!(named(&built(items.clone()), "Foo").len(), 1);
        assert_eq!(findable(items, "foo"), vec!["Foo".to_string()]);
    }
    src_10 {
        let e = built(vec![lnk(UM, "C:\\Menu\\Foo.lnk", "C:\\Apps\\Foo\\foo.exe"), lnk(UM, "C:\\Menu\\Foo（安全模式）.lnk", "C:\\Apps\\Foo\\foo.exe")]);
        assert_eq!(e.len(), 2);
        assert_eq!(named(&e, "Foo").len(), 1);
        assert_eq!(named(&e, "Foo（安全模式）").len(), 1);
    }
    src_11 {
        let e = built(vec![lnk(UM, "C:\\Menu\\Bar.lnk", "C:\\Apps\\Bar1\\bar.exe"), lnk(DT, "C:\\Desk\\Bar.lnk", "D:\\Bar2\\bar.exe")]);
        let bars = named(&e, "Bar");
        assert_eq!(bars.len(), 2);
        let details: Vec<_> = bars.iter().map(|b| b.detail.clone().expect("a detail tells them apart")).collect();
        assert_ne!(details[0], details[1]);
    }
    src_12 {
        let e = built(vec![lnk(UM, "C:\\Menu\\Baz.lnk", "C:\\Apps\\Baz\\baz.exe"), lnk(DT, "C:\\Desk\\Baz.lnk", "c:/apps/BAZ/Baz.exe")]);
        assert_eq!(named(&e, "Baz").len(), 1);
    }
    src_13 {
        let e = built(vec![RawItem {
            source: SourceId::PackagedApps,
            file: None,
            display_name: "计算器".into(),
            target: RawTarget::Packaged { app_id: "Calculator".into() },
        }]);
        assert_eq!(e.len(), 1);
        assert_eq!(&*e[0].name.display, "计算器");
        assert_eq!(e[0].launch, LaunchTarget::Packaged { app_id: "Calculator".into() });
    }
    src_14 {
        let e = built(vec![lnk(UM, "C:\\Menu\\卸载管家.lnk", "C:\\Apps\\Cleaner\\cleaner.exe")]);
        assert_eq!(named(&e, "卸载管家").len(), 1);
    }

    // 4.3
    m_01 { check_m("M-01") }
    m_02 { check_m("M-02") }
    m_03 { check_m("M-03") }
    m_04 { check_m("M-04") }
    m_05 { check_m("M-05") }
    m_06 { check_m("M-06") }
    m_07 { check_m("M-07") }
    m_08 { check_m("M-08") }
    m_09 { check_m("M-09") }
    m_10 { check_m("M-10") }
    m_11 { check_m("M-11") }
    m_12 { check_m("M-12") }
    m_13 { check_m("M-13") }
    m_14 { check_m("M-14") }
    m_15 { check_m("M-15") }
    m_16 { check_m("M-16") }
    m_17 { check_m("M-17") }
    m_18 { check_m("M-18") }
    m_19 { check_m("M-19") }
    m_20 { check_m("M-20") }
    m_21 { check_m("M-21") }
    m_22 { check_m("M-22") }
    m_23 { check_m("M-23") }
    m_24 { check_m("M-24") }
    m_25 { check_m("M-25") }
    m_26 { check_m("M-26") }
    m_27 { check_m("M-27") }
    h_01 { check_h("H-01") }
    h_02 { check_h("H-02") }
    h_03 { check_h("H-03") }
    h_04 { check_h("H-04") }
    h_05 { check_h("H-05") }
    h_06 { check_h("H-06") }

    // 4.4
    r_01 {
        let got = Harness::cat_a().search("edge");
        assert!(pos(&got, "A12") < pos(&got, "A11"), "{got:?}");
    }
    r_02 {
        let got = Harness::cat_a().search("code");
        assert!(pos(&got, "A13") < pos(&got, "A03"), "{got:?}");
    }
    r_03 {
        let mut h = Harness::cat_a();
        let first = h.search("vs");
        assert!(!first.is_empty());
        for _ in 0..4 {
            h.type_text("");
            assert_eq!(h.search("vs"), first);
        }
    }
    r_04 {
        let mut h = Harness::cat_a();
        for _ in 0..LEARN_AFTER {
            h.open("code", "A03");
        }
        let got = h.search("code");
        assert!(pos(&got, "A03") < pos(&got, "A13"), "{got:?}");
    }
    r_05 {
        let mut h = Harness::cat_a();
        let before = h.search("edge");
        for _ in 0..LEARN_AFTER {
            h.open("code", "A03");
        }
        let got = h.search("edge");
        assert_eq!(got, before);
        assert!(pos(&got, "A12") < pos(&got, "A11"), "{got:?}");
    }
    r_06 {
        let mut h = Harness::cat_a();
        for _ in 0..LEARN_AFTER {
            h.open("code", "A03");
        }
        assert_eq!(h.empty_view().1, vec!["A03".to_string()]);
        h.ev(Event::Command(Command::ClearHistory));
        // REQ-58: the recent area is empty and learning is gone.
        assert_eq!(h.empty_view(), (vec![], vec![]));
        let got = h.search("code");
        assert!(pos(&got, "A13") < pos(&got, "A03"), "{got:?}");
    }
    r_07 {
        let mut h = Harness::cat_a();
        for _ in 0..LEARN_AFTER {
            h.open_with("code", "A03", LaunchOutcome::Failed);
        }
        let got = h.search("code");
        assert!(pos(&got, "A13") < pos(&got, "A03"), "{got:?}");
        let (_, recent) = h.empty_view();
        assert!(!recent.contains(&"A03".to_string()));
    }
    r_08 {
        let mut h = Harness::cat_a();
        assert!(h.search("yinxing").contains(&"A14".to_string()));
        assert!(h.search("yinhang").contains(&"A14".to_string()));
    }
    r_09 {
        let mut rows = cat_a();
        rows.push(CatRow { id: "B01".into(), name: "银杏客户端".into(), target: "C:\\Apps\\Ginkgo\\ginkgo.exe".into() });
        let got = Harness::with_rows(rows).search("yinxing");
        assert!(pos(&got, "B01") < pos(&got, "A14"), "{got:?}");
    }

    // 4.5
    p_01 { pinned_and_recent(1) }
    p_02 { pinned_and_recent(2) }
    p_03 { pinned_and_recent(3) }
    p_04 { pinned_and_recent(4) }
    p_05 { pinned_and_recent(5) }
    p_06 { pinned_and_recent(6) }
    p_07 { pinned_and_recent(7) }
    p_08 { pinned_and_recent(8) }
    p_09 { pinned_and_recent(9) }
    p_10 { pinned_and_recent(10) }
    p_11 { pinned_and_recent(11) }

    // 4.6: "t" gives five results in CAT-A.
    k_01 {
        let mut h = Harness::cat_a();
        assert_eq!(h.search("t").len(), 5);
        h.key(Key::Down);
        assert_eq!(h.s.view().selected, Some(1));
    }
    k_02 {
        let mut h = Harness::cat_a();
        assert_eq!(h.search("t").len(), 5);
        for _ in 0..4 {
            h.key(Key::Down);
        }
        assert_eq!(h.s.view().selected, Some(4));
    }
    k_03 {
        let mut h = Harness::cat_a();
        assert_eq!(h.search("t").len(), 5);
        for _ in 0..4 {
            h.key(Key::Down);
        }
        h.key(Key::Down);
        assert_eq!(h.s.view().selected, Some(0));
    }
    k_04 {
        let mut h = Harness::cat_a();
        assert_eq!(h.search("t").len(), 5);
        h.key(Key::Up);
        assert_eq!(h.s.view().selected, Some(4));
    }
    k_05 {
        let mut h = Harness::cat_a();
        let before = h.search("t");
        h.key(Key::Down);
        h.key(Key::Down);
        assert_eq!(h.s.view().selected, Some(2));
        // The input changes from "t" to "te" without passing through an empty input.
        h.ev(Event::TextChanged("te".into()));
        let after = h.labels(Section::Results);
        assert_ne!(after, before);
        assert!(!after.is_empty());
        assert_eq!(h.s.view().selected, Some(0));
    }
    k_06 {
        let mut h = Harness::cat_a();
        assert_eq!(h.search("t").len(), 5);
        h.key(Key::Down);
        let second = h.s.view().rows[1].entry.clone();
        let fx = h.key(Key::Enter);
        assert_eq!(launch_of(&fx).1, LaunchRequest::Open(second.launch.clone()));
        assert!(fx.contains(&Effect::Hide { restore_previous: false }));
        assert!(!h.s.visible());
    }

    // 4.7, the parts the core decides.
    s_01 {
        let mut h = Harness::cat_a();
        let fx = h.summon();
        assert!(h.s.visible());
        assert_eq!(shown(&fx).monitor, 0);
        h.ev(Event::TextChanged("abc".into()));
        assert_eq!(h.s.text(), "abc");
    }
    s_02 {
        let mut h = Harness::cat_a();
        h.summon();
        h.ev(Event::TextChanged("abc".into()));
        let fx = h.ev(Event::Hotkey { focused: true, at: AT_0 });
        assert_eq!(fx, vec![Effect::Hide { restore_previous: true }]);
        assert!(!h.s.visible());
    }
    s_03 {
        let mut h = Harness::cat_a();
        h.type_text("abc");
        let fx = h.key(Key::Escape);
        assert!(fx.contains(&Effect::SetText(String::new())));
        assert_eq!(h.s.text(), "");
        assert!(h.s.visible());
    }
    s_04 {
        let mut h = Harness::cat_a();
        h.type_text("abc");
        h.key(Key::Escape);
        let fx = h.key(Key::Escape);
        assert_eq!(fx, vec![Effect::Hide { restore_previous: true }]);
        assert!(!h.s.visible());
    }
    s_05 {
        let mut h = Harness::cat_a();
        h.summon();
        let fx = h.ev(Event::Deactivated);
        assert_eq!(fx, vec![Effect::Hide { restore_previous: false }]);
        assert!(!h.s.visible());
    }
    s_06 {
        let mut h = Harness::cat_a();
        h.set(|s| s.input_retention = InputRetention::Never);
        h.type_text("abc");
        h.ev(Event::Deactivated);
        h.advance(24 * 3600 * 1000);
        let fx = h.summon();
        assert!(matches!(&fx[..], [.., Effect::Show { text, .. }] if text == "abc"));
        assert_eq!(h.s.text(), "abc");
    }
    s_07 {
        let mut h = Harness::cat_a();
        h.set(|s| s.input_retention = InputRetention::Immediately);
        h.type_text("abc");
        h.ev(Event::Deactivated);
        let fx = h.summon();
        assert!(matches!(&fx[..], [.., Effect::Show { text, .. }] if text.is_empty()));
    }
    s_08 {
        let mut h = Harness::cat_a();
        let fx = h.ev(Event::SecondInstance { at: AT_0 });
        assert_eq!(fx.iter().filter(|e| matches!(e, Effect::Show { .. })).count(), 1);
        assert!(h.s.visible());
        let fx = h.ev(Event::SecondInstance { at: AT_0 });
        assert_eq!(fx.iter().filter(|e| matches!(e, Effect::Show { .. })).count(), 1);
        assert!(h.s.visible());
    }
    s_09 {
        let mut h = Harness::cat_a();
        let fx = h.ev(Event::HotkeyRegistered { ok: false });
        assert!(matches!(&fx[..], [Effect::Notify(ft_launcher_core::session::Notice::HotkeyUnavailable(_))]));
        h.summon();
        assert!(h.s.visible());
    }
    s_11 {
        let mut h = Harness::cat_a();
        h.search("chrome");
        let fx = h.ev(Event::Key { key: Key::Enter, composing: true });
        assert!(fx.is_empty());
        assert!(h.s.visible());
    }

    // 4.8, the placement the core computes.
    d_01 {
        let mut h = layout_session(SummonPosition::PointerMonitor);
        let p = shown(&h.summon());
        let m = monitors_of(&h);
        assert_eq!(p.monitor, 0);
        assert_placed(&p, &m[0], true);
    }
    d_02 {
        let mut h = layout_session(SummonPosition::PointerMonitor);
        h.at = PlaceInput { pointer_monitor: 1, foreground_monitor: 0 };
        let p = shown(&h.summon());
        assert_eq!(p.monitor, 1);
        assert_eq!(p.width, scaled(144));
        assert_eq!(p.dpi, Dpi(144));
        assert_placed(&p, &monitors_of(&h)[1], true);
    }
    d_03 {
        let mut h = layout_session(SummonPosition::PointerMonitor);
        h.at = PlaceInput { pointer_monitor: 2, foreground_monitor: 0 };
        let p = shown(&h.summon());
        let m = monitors_of(&h);
        assert_eq!(p.monitor, 2);
        assert!(p.x < 0);
        assert_eq!(p.width, scaled(120).min(m[2].work.width()));
        assert_placed(&p, &m[2], true);
    }
    d_04 {
        let mut h = layout_session(SummonPosition::PrimaryMonitor);
        h.at = PlaceInput { pointer_monitor: 1, foreground_monitor: 1 };
        let p = shown(&h.summon());
        assert_eq!(p.monitor, 0);
        assert_placed(&p, &monitors_of(&h)[0], true);
    }
    d_05 {
        let mut h = layout_session(SummonPosition::ForegroundWindowMonitor);
        h.at = PlaceInput { pointer_monitor: 0, foreground_monitor: 1 };
        let p = shown(&h.summon());
        assert_eq!(p.monitor, 1);
        assert_placed(&p, &monitors_of(&h)[1], true);
    }
    d_06 {
        let mut h = layout_session(SummonPosition::PointerMonitor);
        h.summon();
        h.set(|s| s.summon_position = SummonPosition::Remembered);
        let drop = PointPx { x: 2000, y: 100 };
        h.ev(Event::DragEnded { top_left: drop, monitor: 1 });
        h.ev(Event::Deactivated);
        let p = shown(&h.summon());
        assert_eq!((p.monitor, p.x, p.y), (1, drop.x, drop.y));
        assert_placed(&p, &monitors_of(&h)[1], false);
    }
    d_07 {
        let mut h = layout_session(SummonPosition::PointerMonitor);
        h.summon();
        h.set(|s| s.summon_position = SummonPosition::Remembered);
        h.ev(Event::DragEnded { top_left: PointPx { x: 2000, y: 100 }, monitor: 1 });
        h.ev(Event::Deactivated);
        let all = monitors_of(&h);
        h.ev(Event::MonitorsChanged(vec![all[0], all[2]]));
        let fx = h.summon();
        let p = shown(&fx);
        assert_eq!(p.monitor, 0);
        assert_placed(&p, &all[0], true);
        assert!(fx.contains(&Effect::SaveUserData));
        assert_eq!(h.s.user().remembered_position, Some(PointPx { x: p.x, y: p.y }));
        h.ev(Event::Deactivated);
        let again = shown(&h.summon());
        assert_eq!((again.monitor, again.x, again.y), (0, p.x, p.y));
    }
    d_08 {
        let mut h = layout_session(SummonPosition::PointerMonitor);
        assert_eq!(shown(&h.summon()).width, scaled(96));
        h.ev(Event::Deactivated);
        h.at = PlaceInput { pointer_monitor: 1, foreground_monitor: 0 };
        let p = shown(&h.summon());
        assert_eq!((p.monitor, p.width, p.dpi), (1, scaled(144), Dpi(144)));
    }
    d_09 {
        let mut h = layout_session(SummonPosition::PointerMonitor);
        h.summon();
        h.ev(Event::Deactivated);
        let mut layout = layout_1();
        layout[0].scale = 1.75;
        let monitors: Vec<MonitorInfo> = layout.iter().map(monitor_info).collect();
        h.ev(Event::MonitorsChanged(monitors.clone()));
        let p = shown(&h.summon());
        assert_eq!((p.monitor, p.width), (0, scaled(168)));
        assert_placed(&p, &monitors[0], true);
    }
    d_10 {
        let mut h = layout_session(SummonPosition::PointerMonitor);
        let mut layout = layout_1();
        layout[0].taskbar = "left".into();
        let monitors: Vec<MonitorInfo> = layout.iter().map(monitor_info).collect();
        h.ev(Event::MonitorsChanged(monitors.clone()));
        let p = shown(&h.summon());
        assert_eq!(p.monitor, 0);
        assert!(p.x >= monitors[0].work.left);
        assert_placed(&p, &monitors[0], true);
    }
    d_11 {
        let mut h = layout_session(SummonPosition::PointerMonitor);
        h.summon();
        let fx = h.ev(Event::DragEnded { top_left: PointPx { x: 2100, y: 300 }, monitor: 1 });
        let p = fx
            .iter()
            .find_map(|e| match e {
                Effect::Move(p) => Some(*p),
                _ => None,
            })
            .expect("moved");
        assert_eq!((p.monitor, p.dpi, p.width), (1, Dpi(144), scaled(144)));
        assert_placed(&p, &monitors_of(&h)[1], false);
    }

    // 4.9, the requests the core makes and what it does with the outcome.
    o_01 {
        let mut h = Harness::cat_a();
        h.type_text("chrome");
        let fx = h.enter_on("A08");
        // The window hides at once and the app's own launch is requested.
        assert!(fx.iter().any(|e| matches!(e, Effect::Hide { .. })), "{fx:?}");
        assert!(!h.s.visible());
        assert_eq!(launch_of(&fx).1, LaunchRequest::Open(h.entry("A08").launch.clone()));
    }
    o_02 {
        let mut h = Harness::cat_a();
        h.ev(Event::Command(Command::AddUserItem { path: REPORT.into(), is_dir: false }));
        h.type_text("报告");
        // The file itself goes to the shell, which opens it with its default program.
        let (_, req) = launch_of(&h.enter_on(REPORT_NAME));
        assert!(matches!(&req, LaunchRequest::Open(LaunchTarget::ShellFile { file, .. }) if file == REPORT), "{req:?}");
    }
    o_03 {
        let mut h = Harness::cat_a();
        h.ev(Event::Command(Command::AddUserItem { path: "D:\\资料".into(), is_dir: true }));
        h.type_text("资料");
        let (_, req) = launch_of(&h.enter_on("资料"));
        assert_eq!(req, LaunchRequest::Open(LaunchTarget::ShellFile { file: "D:\\资料".into(), working_dir: None }));
    }
    o_04 {
        let mut h = Harness::cat_a();
        h.type_text("jsq");
        let (_, req) = launch_of(&h.enter_on("A07"));
        assert_eq!(req, LaunchRequest::Open(LaunchTarget::Packaged { app_id: "Calculator".into() }));
    }
    o_05 {
        let mut h = Harness::cat_a();
        h.type_text("chrome");
        let (ticket, _) = launch_of(&h.enter_on("A08"));
        let fx = h.finish(ticket, LaunchOutcome::Failed);
        assert!(matches!(&fx[..], [Effect::Notify(ft_launcher_core::session::Notice::LaunchFailed { .. })]));
        let (_, recent) = h.empty_view();
        assert!(!recent.contains(&"A08".to_string()));
        assert!(h.search("chrome").contains(&"A08".to_string()));
    }
    o_06 {
        let mut h = Harness::cat_a();
        h.type_text("chrome");
        assert!(h.menu("A08").contains(&MenuItem::RunAsAdmin));
        let fx = h.choose("A08", MenuItem::RunAsAdmin);
        let (ticket, req) = launch_of(&fx);
        assert_eq!(req, LaunchRequest::RunAsAdmin(h.entry("A08").launch.clone()));
        assert_eq!(
            req,
            LaunchRequest::RunAsAdmin(LaunchTarget::ShellFile { file: "C:\\Menu\\Google Chrome.lnk".into(), working_dir: None })
        );
        h.finish(ticket, LaunchOutcome::Started);
        assert_eq!(h.empty_view().1, vec!["A08".to_string()]);
    }
    o_07 {
        let mut h = Harness::cat_a();
        h.type_text("chrome");
        let (ticket, _) = launch_of(&h.choose("A08", MenuItem::RunAsAdmin));
        let fx = h.finish(ticket, LaunchOutcome::Cancelled);
        assert!(fx.is_empty(), "no failure notice: {fx:?}");
        assert!(h.empty_view().1.is_empty());
        assert!(h.s.user().history.totals.is_empty());
    }
    o_08 {
        let mut h = Harness::cat_a();
        h.type_text("chrome");
        assert!(h.menu("A08").contains(&MenuItem::OpenLocation));
        let (_, req) = launch_of(&h.choose("A08", MenuItem::OpenLocation));
        assert_eq!(req, LaunchRequest::OpenLocation { path: "C:\\Apps\\Chrome\\chrome.exe".into() });
    }
    o_09 {
        let mut h = Harness::cat_a();
        h.type_text("jsq");
        assert!(!h.menu("A07").contains(&MenuItem::OpenLocation));
    }
    o_10 {
        let item = RawItem {
            source: UM,
            file: Some("C:\\Menu\\Work.lnk".into()),
            display_name: "Work".into(),
            target: RawTarget::File { path: "C:\\Apps\\Work\\work.exe".into(), arguments: "--safe".into(), working_dir: "D:\\Work".into() },
        };
        let catalog = snapshot(vec![item]);
        let mut h = Harness::new(Vec::new(), catalog, Default::default(), Default::default(), one_monitor());
        h.type_text("work");
        // The shell opens the shortcut itself, so its own arguments and start directory apply.
        let (_, req) = launch_of(&h.enter_on("Work"));
        assert_eq!(req, LaunchRequest::Open(LaunchTarget::ShellFile { file: "C:\\Menu\\Work.lnk".into(), working_dir: None }));
    }
    o_11 {
        let mut h = Harness::cat_a();
        h.ev(Event::Command(Command::AddUserItem { path: "C:\\Tools\\tool.exe".into(), is_dir: false }));
        h.type_text("tool");
        let (_, req) = launch_of(&h.enter_on("tool.exe"));
        assert_eq!(req, LaunchRequest::Open(LaunchTarget::ShellFile { file: "C:\\Tools\\tool.exe".into(), working_dir: Some("C:\\Tools".into()) }));
    }

    // 4.10
    l_01 { user_items(1) }
    l_02 { user_items(2) }
    l_03 { user_items(3) }
    l_04 { user_items(4) }
    l_05 { user_items(5) }
    l_06 { user_items(6) }
    l_07 { user_items(7) }

    // 4.11, the catalog decisions with injected sources.
    u_01 {
        let mut b = scanned_builder(&raw_items(&cat_a()));
        assert!(!names_in(&b).contains(&"NewApp".to_string()));
        b.apply(UM, ScanOutcome::Ok(raw_items(&cat_a()).into_iter().filter(|i| i.source == UM).chain([new_app()]).collect()));
        assert_eq!(findable_snapshot(&b, "newapp"), vec!["NewApp".to_string()]);
    }
    u_02 {
        let mut b = scanned_builder(&[raw_items(&cat_a()), vec![new_app()]].concat());
        assert_eq!(findable_snapshot(&b, "newapp"), vec!["NewApp".to_string()]);
        b.apply(UM, ScanOutcome::Ok(raw_items(&cat_a()).into_iter().filter(|i| i.source == UM).collect()));
        assert!(findable_snapshot(&b, "newapp").is_empty());
    }
    u_03 {
        let mut b = scanned_builder(&raw_items(&cat_a()));
        let packaged = RawItem {
            source: SourceId::PackagedApps,
            file: None,
            display_name: "NewPackagedApp".into(),
            target: RawTarget::Packaged { app_id: "Example.NewPackagedApp_0000000000000!App".into() },
        };
        let mut items: Vec<RawItem> = raw_items(&cat_a()).into_iter().filter(|i| i.source == SourceId::PackagedApps).collect();
        items.push(packaged);
        b.apply(SourceId::PackagedApps, ScanOutcome::Ok(items));
        assert_eq!(findable_snapshot(&b, "newpackagedapp"), vec!["NewPackagedApp".to_string()]);
        assert!(findable_snapshot(&b, "jsq").contains(&"计算器".to_string()));
    }
    u_04 {
        let desk = lnk(DT, "C:\\Desk\\DeskTool.lnk", "C:\\Apps\\DeskTool\\desktool.exe");
        let mut b = scanned_builder(&[raw_items(&cat_a()), vec![desk]].concat());
        b.apply(DT, ScanOutcome::Failed);
        b.apply(DT, ScanOutcome::TimedOut);
        assert_eq!(b.health(DT), SourceHealth::Stale);
        assert_eq!(findable_snapshot(&b, "desktool"), vec!["DeskTool".to_string()], "items of the unreadable source stay");
        for r in cat_a() {
            assert!(findable_snapshot(&b, &r.name).contains(&r.name), "{} is still found", r.name);
        }
    }
    u_05 {
        let rows = cat_a();
        let mut s = ft_launcher_core::session::Session::new(Default::default(), Default::default(), one_monitor());
        let fx = s.handle(1, Event::Hotkey { focused: false, at: AT_0 });
        assert!(fx.iter().any(|e| matches!(e, Effect::Show { .. })), "summons before any scan");
        s.handle(2, Event::TextChanged("chrome".into()));
        assert!(s.view().rows.is_empty());
        assert!(s.view().lines.contains(&ft_launcher_core::session::Line::Status(Status::NoMatch { loading: true })));
        // The Start menu is ready first; the packaged apps later.
        let mut b = CatalogBuilder::new();
        b.apply(UM, ScanOutcome::Ok(raw_items(&rows).into_iter().filter(|i| i.source == UM).collect()));
        s.handle(3, Event::CatalogReady(Arc::new(b.build())));
        let names = |s: &ft_launcher_core::session::Session| s.view().rows.iter().map(|r| r.entry.name.display.to_string()).collect::<Vec<_>>();
        assert_eq!(names(&s), vec!["Google Chrome".to_string()], "ready entries are searchable at once");
        s.handle(4, Event::TextChanged("jsq".into()));
        assert!(s.view().rows.is_empty());
        for src in SOURCES.into_iter().filter(|s| *s != UM) {
            b.apply(src, ScanOutcome::Ok(raw_items(&rows).into_iter().filter(|i| i.source == src).collect()));
        }
        s.handle(5, Event::CatalogReady(Arc::new(b.build())));
        assert_eq!(names(&s), vec!["计算器".to_string()], "the rest is searchable once ready");
    }
}

fn findable_snapshot(b: &CatalogBuilder, q: &str) -> Vec<String> {
    let mut h = Harness::new(Vec::new(), Arc::new(b.build()), Default::default(), Default::default(), one_monitor());
    h.search(q)
}

/// Every id in the 4.3 tables has a test above.
#[test]
fn every_match_and_highlight_row_has_a_test() {
    let tested_m = 27;
    let tested_h = 6;
    let m: Vec<String> = m_rows().into_iter().map(|r| r.id).collect();
    let h: Vec<String> = h_rows().into_iter().map(|r| r.id).collect();
    assert_eq!(m, (1..=tested_m).map(|i| format!("M-{i:02}")).collect::<Vec<_>>());
    assert_eq!(h, (1..=tested_h).map(|i| format!("H-{i:02}")).collect::<Vec<_>>());
}
