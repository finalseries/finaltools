//! Every prefix of every M, H, R and L vector query, with the probes active (they always are).
//!
//! Entry level: the search over a set that holds only the vector's must-contain entry finds it for every
//! prefix and reaches no stop; with one entry, no other entry can disturb its decision.
//! Session level: the query typed one character at a time through the session; after every character the
//! view is results for that text or the unresolved state, and at the full query the vector holds.

mod common;

use std::collections::HashSet;

use common::*;
use ft_launcher_core::catalog::EntryKey;
use ft_launcher_core::matcher::Matcher;
use ft_launcher_core::search::{search, SearchSet};
use ft_launcher_core::session::{Command, Event};
use ft_launcher_core::text::Query;
use ft_launcher_core::user::UserData;

const REPORT: &str = "D:\\资料\\报告 2026.txt";
const CHROME_TXT: &str = "D:\\资料\\chrome.txt";

/// What a vector needs found: a CAT-A row (or B01), a user item, or A03 with the alias 编辑器.
#[derive(Clone, Copy, Debug)]
enum Target {
    Row(&'static str),
    UserItem(&'static str),
    AliasedA03,
}

fn b01() -> CatRow {
    CatRow { id: "B01".into(), name: "银杏客户端".into(), target: "C:\\Apps\\Ginkgo\\ginkgo.exe".into() }
}

fn rows_with_b01() -> Vec<CatRow> {
    let mut rows = cat_a();
    rows.push(b01());
    rows
}

fn row(id: &str) -> CatRow {
    rows_with_b01().into_iter().find(|r| r.id == id).unwrap_or_else(|| panic!("{id}"))
}

/// (vector id, query, targets that must be found).
fn cases() -> Vec<(String, String, Vec<Target>)> {
    let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
    let mut out = Vec::new();
    for m in m_rows() {
        let targets = m.must.iter().map(|id| Target::Row(leak(id.clone()))).collect();
        out.push((m.id, m.query, targets));
    }
    for h in h_rows() {
        let id = cat_a().into_iter().find(|r| r.name == h.name).expect("H entry in CAT-A").id;
        out.push((h.id, h.query, vec![Target::Row(leak(id))]));
    }
    let r = |id: &str, q: &str, t: &[&'static str]| (id.to_string(), q.to_string(), t.iter().map(|x| Target::Row(x)).collect());
    out.push(r("R-01", "edge", &["A12", "A11"]));
    out.push(r("R-02", "code", &["A13", "A03"]));
    out.push(r("R-03", "vs", &["A03", "A04"]));
    for id in ["R-04", "R-06", "R-07"] {
        out.push(r(id, "code", &["A03", "A13"]));
    }
    out.push(r("R-05", "edge", &["A12", "A11"]));
    out.push(r("R-08", "yinxing", &["A14"]));
    out.push(r("R-08", "yinhang", &["A14"]));
    out.push(r("R-09", "yinxing", &["B01", "A14"]));
    for q in ["报告", "baogao", "bg"] {
        out.push(("L-01".into(), q.into(), vec![Target::UserItem(REPORT)]));
    }
    out.push(("L-02".into(), "bjq".into(), vec![Target::AliasedA03]));
    out.push(("L-03".into(), "vsc".into(), vec![Target::AliasedA03]));
    out.push(("L-05".into(), "报告".into(), vec![]));
    out.push(("L-06".into(), "bjq".into(), vec![Target::AliasedA03]));
    out.push(("L-07".into(), "chrome".into(), vec![Target::UserItem(CHROME_TXT)]));
    out
}

fn prefixes(q: &str) -> Vec<String> {
    let chars: Vec<char> = q.chars().collect();
    (1..=chars.len()).map(|n| chars[..n].iter().collect()).collect()
}

/// A search set holding only `t`.
fn alone(t: Target) -> (SearchSet, String) {
    let mut user = UserData::default();
    match t {
        Target::Row(id) => {
            let r = row(id);
            let name = r.name.clone();
            (SearchSet::new(&snapshot(raw_items(&[r])), &user, &HashSet::new()), name)
        }
        Target::UserItem(path) => {
            user.add_user_item(path, false);
            let name = path.rsplit('\\').next().unwrap().to_string();
            (SearchSet::new(&snapshot(Vec::new()), &user, &HashSet::new()), name)
        }
        Target::AliasedA03 => {
            let r = row("A03");
            let catalog = snapshot(raw_items(&[r.clone()]));
            let key = catalog.entries[0].key.clone();
            user.set_aliases(&key, vec!["编辑器".into()]);
            (SearchSet::new(&catalog, &user, &HashSet::new()), r.name)
        }
    }
}

/// Prefixes of vector queries that are not a form any requirement states for their entry: a prefix of a
/// mixed form (REQ-46 has no prefix clause). The report lists them.
const HOLES: &[(&str, &str)] = &[
    ("M-20", "qqy"),
    ("M-21", "qqy"),
    ("M-21", "qqyi"),
    ("M-21", "qqyin"),
    ("M-21", "qqyiny"),
    ("M-21", "qqyinyu"),
    ("H-05", "qqy"),
];

#[test]
fn every_prefix_finds_the_entry_on_its_own() {
    let mut checked = 0;
    let mut holes = Vec::new();
    for (id, q, targets) in cases() {
        for t in targets {
            let (set, name) = alone(t);
            for p in prefixes(&q) {
                let Some(query) = Query::parse(&p) else { continue };
                let hits = search(&query, &set, &Default::default(), true, &mut Matcher::new());
                if hits.is_empty() {
                    holes.push((id.clone(), p.clone()));
                    continue;
                }
                assert_eq!(hits.len(), 1, "{id} {q:?}: prefix {p:?} on {name}");
                checked += 1;
            }
        }
    }
    let expected: Vec<(String, String)> = HOLES.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
    assert_eq!(holes, expected);
    assert!(checked >= 200, "{checked}");
}

/// A session in the state the vector starts from.
fn session_for(id: &str) -> Harness {
    let mut h = if id == "R-09" { Harness::with_rows(rows_with_b01()) } else { Harness::cat_a() };
    if id.starts_with("L-") {
        h.ev(Event::Command(Command::AddUserItem { path: REPORT.into(), is_dir: false }));
        if id != "L-01" {
            let a03 = h.key_of("A03");
            h.ev(Event::Command(Command::SetAliases(a03, vec!["编辑器".into()])));
        }
        if id == "L-05" {
            h.ev(Event::Command(Command::RemoveUserItem(EntryKey::for_user_item(REPORT))));
        }
        if id == "L-07" {
            h.ev(Event::Command(Command::AddUserItem { path: CHROME_TXT.into(), is_dir: false }));
            h.set(|s| s.search_local_apps = false);
        }
    }
    h
}

#[test]
fn every_prefix_typed_through_the_session() {
    let mut unresolved = Vec::new();
    for (id, q, targets) in cases() {
        let mut h = session_for(&id);
        h.ensure_visible();
        h.ev(Event::TextChanged(String::new()));
        for p in prefixes(&q) {
            h.ev(Event::TextChanged(p.clone()));
            h.check_view_for(&p);
            if h.unresolved() {
                unresolved.push(format!("{id} {p:?}"));
            }
        }
        assert!(!h.unresolved(), "{id}: the full query {q:?} is unresolved");
        let got = h.labels(ft_launcher_core::session::Section::Results);
        for t in targets {
            let label = match t {
                Target::Row(r) => r.to_string(),
                Target::UserItem(p) => p.rsplit('\\').next().unwrap().to_string(),
                Target::AliasedA03 => "A03".to_string(),
            };
            assert_eq!(got.iter().filter(|g| **g == label).count(), 1, "{id} {q:?}: {label} once in {got:?}");
        }
        if let Some(m) = m_rows().into_iter().find(|m| m.id == id) {
            for x in &m.must_not {
                assert!(!got.contains(x), "{id}: {x} in {got:?}");
            }
            if let Some(f) = &m.first {
                assert_eq!(got.first(), Some(f), "{id}");
            }
        }
        if id == "L-05" {
            assert!(!got.iter().any(|g| g.starts_with("报告")), "{got:?}");
        }
        if id == "L-07" {
            assert!(!got.contains(&"A08".to_string()), "{got:?}");
        }
    }
    // The inputs on the way that depend on an open question; the report lists them.
    println!("unresolved on the way: {unresolved:?}");
}
