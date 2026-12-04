//! The common reading of a character with several readings (REQ-47), as the code owner answered it on
//! 2026-12-03: the first reading the reading data lists, except inside the two words the spec fixes.

mod common;

use std::collections::HashSet;

use common::*;
use ft_launcher_core::matcher::Matcher;
use ft_launcher_core::reading::{analyse, readings};
use ft_launcher_core::search::{search, SearchSet};
use ft_launcher_core::text::Query;
use ft_launcher_core::user::UserData;

fn rows_of(rows: &[(&str, &str)]) -> Vec<CatRow> {
    rows.iter().enumerate().map(|(i, (n, t))| CatRow { id: format!("X{i:02}"), name: n.to_string(), target: t.to_string() }).collect()
}

/// The rows shown for `q`, as display name or alias.
fn shown(rows: &[(&str, &str)], user: &UserData, q: &str) -> Vec<String> {
    let set = SearchSet::new(&snapshot(raw_items(&rows_of(rows))), user, &HashSet::new());
    search(&Query::parse(q).unwrap(), &set, &Default::default(), true, &mut Matcher::new())
        .into_iter()
        .map(|h| h.alias.map_or_else(|| h.entry.name.display.to_string(), |a| a.to_string()))
        .collect()
}

#[test]
fn the_first_listed_reading_is_common_outside_the_word_table() {
    for ch in ['事', '行', '乐', '重', '长'] {
        let r = analyse(&[ch])[0].clone().unwrap();
        assert!(r.syllables.len() > 1, "{ch} has several readings");
        assert_eq!(r.common, 0, "{ch}");
        assert_eq!(r.syllables[0], readings(ch)[0], "{ch}");
    }
    // The word table still overrides: 行 in 银行 reads hang, 乐 in 音乐 reads yue.
    let bank = analyse(&['银', '行']);
    let hang = bank[1].as_ref().unwrap();
    assert_eq!(hang.syllables[hang.common], "hang");
    let music = analyse(&['音', '乐']);
    let yue = music[1].as_ref().unwrap();
    assert_eq!(yue.syllables[yue.common], "yue");
}

/// Two hits equal in every other condition: the one read through the common reading comes first, with no
/// stop, and the order is the same on every run and whatever order the catalog lists them in.
#[test]
fn otherwise_equal_hits_have_a_fixed_order() {
    // 事 lists shi before zi; 字 reads only zi. Same level, start and length.
    assert_eq!(readings('事')[0], "shi");
    assert!(readings('事').contains(&"zi"));
    assert_eq!(readings('字'), vec!["zi"]);
    let a = [("计事本", "C:\\A\\a.exe"), ("记字器", "C:\\B\\b.exe")];
    let b = [a[1], a[0]];
    let expected = vec!["记字器".to_string(), "计事本".to_string()];
    for _ in 0..20 {
        assert_eq!(shown(&a, &UserData::default(), "jz"), expected);
        assert_eq!(shown(&b, &UserData::default(), "jz"), expected);
    }
    // Through the first listed reading both are common: the name decides, the same way every time.
    let first = shown(&a, &UserData::default(), "js");
    for _ in 0..20 {
        assert_eq!(shown(&a, &UserData::default(), "js"), first);
        assert_eq!(shown(&b, &UserData::default(), "js"), first);
    }
}

/// Within one entry, the name read through common readings is the one shown.
#[test]
fn the_shown_name_prefers_the_common_reading() {
    let rows = [("计事本", "C:\\B\\b.exe")];
    let key = snapshot(raw_items(&rows_of(&rows))).entries[0].key.clone();
    let mut user = UserData::default();
    user.set_aliases(&key, vec!["记字器".into()]);
    assert_eq!(shown(&rows, &user, "jz"), vec!["记字器".to_string()]);
    assert_eq!(shown(&rows, &user, "jsb"), vec!["计事本".to_string()]);
}

/// R-09 orders common readings before the name. Here the two orders differ: for `hang`, 行 reaches the
/// query only through an uncommon reading and 颃 through its common one, while the names alone would put 行
/// (U+884C) before 颃 (U+9883). Same level, same name length, no history.
#[test]
fn common_readings_come_first_where_the_name_order_differs() {
    let common = |c: char, s: &str| {
        let r = analyse(&[c])[0].clone().unwrap();
        r.syllables[r.common] == s
    };
    assert!(!common('行', "hang") && common('颃', "hang"));
    assert!('行' < '颃');
    let rows = [("行", r"C:\Apps\A\a.exe"), ("颃", r"C:\Apps\B\b.exe")];
    assert_eq!(shown(&rows, &UserData::default(), "hang"), vec!["颃", "行"]);
    assert_eq!(shown(&rows[..1], &UserData::default(), "hang"), vec!["行"], "行 matches hang");
}
