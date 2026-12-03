//! A match through word initials or readings starts at the beginning of the name only; leading text of
//! another script is not skipped. A literal substring still matches anywhere (REQ-42).

mod common;

use common::*;
use ft_launcher_core::matcher::{Matcher, Tier, DETERMINED};
use ft_launcher_core::name::IndexedName;
use ft_launcher_core::text::Query;

fn matches(name: &str, q: &str) -> Option<Tier> {
    Matcher::new().match_name(&Query::parse(q).unwrap(), &IndexedName::new(name), DETERMINED).map(|m| m.tier)
}

const NOT_FROM_THE_START: &[(&str, &str, &str)] = &[
    ("A02", "网易云音乐", "y"),
    ("A02", "网易云音乐", "yi"),
    ("A02", "网易云音乐", "yy"),
    ("A10", "QQ音乐", "y"),
    ("A10", "QQ音乐", "yy"),
    ("A10", "QQ音乐", "yinyue"),
    ("A03", "Visual Studio Code", "sc"),
];

#[test]
fn initials_and_readings_do_not_start_later_in_the_name() {
    for (_, name, q) in NOT_FROM_THE_START {
        assert_eq!(matches(name, q), None, "{q} must not match {name}");
    }
}

#[test]
fn initials_and_readings_do_not_start_later_through_the_session() {
    for (id, name, q) in NOT_FROM_THE_START {
        let mut h = Harness::cat_a();
        let got = h.search(q);
        assert!(!got.contains(&id.to_string()), "{q} must not find {name}: {got:?}");
        assert!(!h.unresolved(), "{q}");
    }
}

#[test]
fn the_same_names_still_match_from_their_start() {
    assert_eq!(matches("网易云音乐", "wyy"), Some(Tier::Prefix));
    assert_eq!(matches("QQ音乐", "qqyy"), Some(Tier::Prefix));
    assert_eq!(matches("Visual Studio Code", "vsc"), Some(Tier::InitialsFromStart));
}

#[test]
fn a_literal_substring_still_matches_anywhere() {
    for (name, q) in [("网易云音乐", "音乐"), ("网易云音乐", "易云"), ("QQ音乐", "音乐"), ("Visual Studio Code", "studio c"), ("Visual Studio Code", "ode")] {
        assert_eq!(matches(name, q), Some(Tier::Inner), "{q} in {name}");
    }
    let mut h = Harness::cat_a();
    let got = h.search("音乐");
    assert!(got.contains(&"A02".to_string()) && got.contains(&"A10".to_string()), "{got:?}");
}
