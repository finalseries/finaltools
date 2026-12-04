//! The matcher's work, counted in steps rather than timed: what bounds it and what it does not grow with.

use ft_launcher_core::matcher::Matcher;
use ft_launcher_core::name::{Ch, Class, IndexedName};
use ft_launcher_core::reading::HanReadings;
use ft_launcher_core::text::Query;

/// A name built straight from the public indexed form: `k` Han characters, the letter `a`, `k` more Han
/// characters, each Han character readable as `a` (its common reading) or as `aa`. No real character has
/// those readings, so the reading table cannot produce this name; the indexed form can.
fn two_runs(k: usize) -> IndexedName {
    let mut chars = Vec::new();
    let mut display = String::new();
    let han = |src: u32| Ch {
        src,
        folded: Box::new(['甲']),
        class: Class::Han(Some(HanReadings { syllables: Box::new(["a", "aa"]), common: 0 })),
        word_start: false,
    };
    for i in 0..2 * k + 1 {
        let src = i as u32;
        if i == k {
            chars.push(Ch { src, folded: Box::new(['a']), class: Class::English, word_start: true });
            display.push('a');
        } else {
            chars.push(han(src));
            display.push('甲');
        }
    }
    let folded: Box<[char]> = display.chars().collect();
    IndexedName {
        char_count: chars.len() as u32,
        flat_src: (0..chars.len() as u32).collect(),
        flat: display.clone().into(),
        folded,
        display: display.into(),
        chars: chars.into(),
        mixed: true,
    }
}

fn steps(q: &str, names: &[IndexedName]) -> u64 {
    let q = Query::parse(q).unwrap();
    let mut m = Matcher::new();
    for n in names {
        m.match_name(&q, n);
    }
    m.steps()
}

/// The reviewer's input for the mixed form: two Han runs of `k` characters separated by a literal `a`, every
/// character readable as `a` and as `aa`, and a query of `3k` letters `a`. The work is bounded by the name's
/// length times the query's length times the longest syllable, so doubling both the name and the query at
/// most quadruples the steps; a search from every reachable start of the second run on its own would
/// multiply them by eight.
#[test]
fn mixed_work_grows_with_name_times_query_not_query_squared() {
    let run = |k: usize| {
        let name = two_runs(k);
        let q = "a".repeat(3 * k);
        let s = steps(&q, std::slice::from_ref(&name));
        // The bound itself: characters × (query positions + 1) × longest syllable × readings per character,
        // for the full-reading and the initials sets, plus the literal.
        let bound = (name.chars.len() as u64) * (3 * k as u64 + 1) * 2 * 2 * 2;
        assert!(s <= bound, "k = {k}: {s} steps, more than the bound {bound}");
        s
    };
    let (small, large) = (run(40), run(80));
    let growth = large as f64 / small as f64;
    assert!(growth <= 4.4, "doubling name and query took {small} to {large} steps, {growth:.2} times");
    assert!(growth >= 3.0, "the input still reaches many positions: {small} to {large} steps");
}

/// A one-letter query that matches nothing, over several thousand long names: the work for each name does
/// not depend on how long the parts are that cannot match. (The literal form's substring search, which
/// reads the name's text once, is not counted in these steps.)
#[test]
fn a_one_letter_miss_does_no_work_for_parts_that_cannot_match() {
    let names = |filler: usize| -> Vec<IndexedName> {
        (0..4000)
            .map(|i| IndexedName::new(&format!("CodeBlocks{}{}2022·绿色{}", "Pro".repeat(filler), i % 10, "工具".repeat(filler))))
            .collect()
    };
    let short = steps("z", &names(1));
    let long = steps("z", &names(40));
    assert_eq!(short, long, "steps must not grow with the name: {short} for short names, {long} for long ones");
    assert!(short <= 4000 * 4, "a handful of steps per name: {short}");
    // The same for a Han name that a one-letter query cannot follow past its first character.
    let han = |filler: usize| -> Vec<IndexedName> { (0..4000).map(|_| IndexedName::new(&format!("绿色{}", "工具".repeat(filler)))).collect() };
    assert_eq!(steps("z", &han(1)), steps("z", &han(40)));
}
