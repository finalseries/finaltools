//! The search bounds the report states: 2,000 names of 64 letters searched with a two-letter miss, and one
//! name of 4,096 characters searched with a query of 4,096 characters, in each script. Run with
//! `cargo run --release -p ft-launcher-core --example bounds`.

use std::collections::HashSet;
use std::time::Instant;

use ft_launcher_core::catalog::{CatalogBuilder, RawItem, RawTarget, ScanOutcome, SourceId};
use ft_launcher_core::matcher::Matcher;
use ft_launcher_core::search::{search, SearchSet};
use ft_launcher_core::text::Query;
use ft_launcher_core::user::UserData;

fn set_of(names: &[String]) -> SearchSet {
    let items = names
        .iter()
        .enumerate()
        .map(|(i, n)| RawItem {
            source: SourceId::StartMenuUser,
            file: Some(format!("C:\\Menu\\{i}.lnk")),
            display_name: n.clone(),
            target: RawTarget::File { path: format!("C:\\Apps\\{i}\\a.exe"), arguments: String::new(), working_dir: String::new() },
        })
        .collect();
    let mut b = CatalogBuilder::new();
    b.apply(SourceId::StartMenuUser, ScanOutcome::Ok(items));
    SearchSet::new(&b.build(), &UserData::default(), &HashSet::new())
}

/// The slowest of `runs` searches, in milliseconds.
fn worst(set: &SearchSet, q: &str, runs: usize) -> (f64, usize) {
    let query = Query::parse(q).unwrap();
    let mut m = Matcher::new();
    let mut worst = 0f64;
    let mut found = 0;
    for _ in 0..runs {
        let t = Instant::now();
        found = search(&query, set, &Default::default(), true, &mut m).len();
        worst = worst.max(t.elapsed().as_secs_f64() * 1000.0);
    }
    (worst, found)
}

fn main() {
    let long: Vec<String> = (0..2000).map(|i| format!("{} {i}", "a".repeat(64))).collect();
    let set = set_of(&long);
    for q in ["a", "ab", "aaaab", &"a".repeat(64)] {
        let (ms, n) = worst(&set, q, 20);
        println!("2,000 names of 64 letters, query {:?}: worst {ms:.3} ms, {n} hits", if q.len() > 8 { "a x 64" } else { q });
    }
    let cases: [(&str, String, String); 4] = [
        ("Latin, same first letter, miss at the end", "a".repeat(4096), format!("{}b", "a".repeat(4095))),
        ("Latin words, initials", "ab ".repeat(1365) + "a", "a".repeat(1366)),
        ("Han, full readings", "行".repeat(4096), "xing".repeat(1024)),
        ("Han, reading initials", "行".repeat(4096), "x".repeat(4096)),
    ];
    for (label, name, q) in cases {
        let set = set_of(std::slice::from_ref(&name));
        let (ms, n) = worst(&set, &q, 20);
        println!(
            "one name of {} characters, query of {} characters ({label}): worst {ms:.3} ms, {n} hits",
            name.chars().count(),
            q.chars().count()
        );
    }
}
