//! The fast search against the reference search (plan 1.5): the same items hit, through the same search name,
//! with the same characters marked, for every generated name and query and every query of the CQ tables and of
//! 01's M, H, X and Y tables with each of its prefixes. Generated from a fixed seed.

mod support;

use ft_clip_core::search::{marks_ref, Caps, Cost, FastIndex, Filter, Item, Query};
use ft_common::matcher::Matcher;
use ft_common::name::{flat, IndexedName};
use support::*;

/// Names: the generated ones, 01's catalog names and the HIST-A texts and file names of 4.7.
fn corpus(rng: &mut Rng) -> Vec<Vec<String>> {
    let mut names: Vec<Vec<String>> = Vec::new();
    for n in json_names(SPEC_01) {
        names.push(vec![n]);
    }
    for n in ["微信支付凭证 2026", "Visual Studio Code 第二行 release notes", "网易云音乐 歌单", "绿色下载器", "Win10Pro"] {
        names.push(vec![n.to_string()]);
    }
    names.push(vec!["报告 2026.txt".into(), "周报.xlsx".into()]);
    names.push(vec!["readme.md".into(), "alpha-1.txt".into(), "alpha-2.txt".into()]);
    names.push(vec![format!("{}needle", "甲".repeat(500))]);
    names.push(vec![format!("{}tail-xyz", "row ".repeat(199))]);
    for _ in 0..360 {
        if rng.chance(15) {
            let k = 2 + rng.below(4);
            names.push((0..k).map(|_| name(rng)).collect());
        } else {
            names.push(vec![name(rng)]);
        }
    }
    // A name made only of white space has no search name in the history (REQ-219, REQ-267); drop it.
    names.retain(|n| n.iter().all(|s| !s.trim().is_empty()));
    names
}

/// The queries every item is searched with.
fn table_set() -> Vec<String> {
    let mut q = table_queries(SPEC_02, &["CQ-"]);
    q.extend(table_queries(SPEC_01, &["M-", "H-", "X-", "Y-"]));
    q.extend(["row tail", "rowtail", "tail-xyz", "needle", "alpha", "d:\\", "share", "a\u{FFFD}b"].map(String::from));
    with_prefixes(&q)
}

struct Diff {
    compared: u64,
    hits: u64,
    differences: Vec<String>,
}

impl Diff {
    fn check(&mut self, what: &str, same: bool) {
        self.compared += 1;
        if !same && self.differences.len() < 20 {
            self.differences.push(what.to_string());
        }
        if !same && self.differences.len() >= 20 {
            self.differences.push(String::from("…"));
        }
    }
}

/// The reference answer for each query on each item it is asked of: the first name that matches and its marks.
type Want = Vec<(usize, Option<(usize, Vec<u32>)>)>;

fn reference(refs: &[Vec<IndexedName>], queries: &[(Query, Vec<usize>)]) -> Vec<Want> {
    let mut m = Matcher::new();
    queries
        .iter()
        .map(|(q, on)| {
            on.iter()
                .map(|&i| (i, refs[i].iter().enumerate().find_map(|(k, n)| marks_ref(q, n, &mut m).map(|marks| (k, marks)))))
                .collect()
        })
        .collect()
}

/// Compares the fast path under `caps`, with a source handing out `piece` characters at a time, with the
/// reference answers.
fn compare(items: &[Item], queries: &[(Query, Vec<usize>)], want: &[Want], caps: Caps, piece: usize, diff: &mut Diff) {
    let index = FastIndex::build(items, caps);
    let mut src = MemSource::new(items, piece);
    let mut m = Matcher::new();
    for ((q, _), want) in queries.iter().zip(want) {
        let mut cost = Cost::default();
        for (i, w) in want {
            let got = index.hit(q, *i, &mut src, &mut m, &mut cost);
            let names = &items[*i].names;
            diff.check(&format!("hit {:?} on {names:?}: fast {got:?}, reference {:?}", q.key, w.as_ref().map(|w| w.0)), got == w.as_ref().map(|w| w.0));
            if let Some((k, marks)) = w {
                diff.hits += 1;
                let fm = index.marks(q, *i, *k, &mut src, &mut m);
                diff.check(&format!("marks {:?} on {:?}: fast {fm:?}, reference {marks:?}", q.key, names[*k]), fm.as_ref() == Some(marks));
            }
        }
    }
}

/// The whole fast search returns, in index order, exactly the items `hit` finds.
#[test]
fn search_returns_the_items_that_hit() {
    let mut rng = Rng(11);
    let names: Vec<Vec<String>> = (0..120).map(|_| vec![name(&mut rng)]).collect();
    let items = items_of(&names);
    let index = FastIndex::build(&items, SMALL);
    let mut src = MemSource::new(&items, 3);
    let mut m = Matcher::new();
    for raw in ["a", "q", "alpha", "银行", "yh", "微信", "1"] {
        let q = Query::parse(raw).unwrap();
        let mut cost = Cost::default();
        let found = index.search(Some(&q), Filter::All, &mut src, &mut m, &mut cost);
        let each: Vec<(usize, usize)> = (0..items.len()).filter_map(|i| index.hit(&q, i, &mut src, &mut m, &mut cost).map(|k| (i, k))).collect();
        let got: Vec<(usize, usize)> = found.iter().map(|f| (f.item, f.name.unwrap())).collect();
        assert_eq!(got, each, "{raw}");
        assert!(found.iter().all(|f| f.id == items[f.item].id));
    }
    let all = index.search(None, Filter::All, &mut src, &mut m, &mut Cost::default());
    assert_eq!(all.len(), items.len());
    assert!(index.search(None, Filter::Image, &mut src, &mut m, &mut Cost::default()).is_empty());
}

/// Small heads and pieces, so that every boundary is met by short queries; and a `flat` cap that keeps only
/// some names, so the rest are searched in pieces.
const SMALL: Caps = Caps { flat_bytes: 6_000, head_bytes: 40_000, head_units: 3, head_chars: 8, grow_from: 4 };

#[test]
fn fast_search_equals_reference_search() {
    let mut rng = Rng(0x0DD5_EED0_2C1A_5EA1);
    let names = corpus(&mut rng);
    let items = items_of(&names);
    let refs: Vec<Vec<IndexedName>> = items.iter().map(|it| it.names.iter().map(|n| IndexedName::new(n)).collect()).collect();

    // The literal form reads the same folded text the matcher does.
    for n in items.iter().flat_map(|it| &it.names) {
        assert_eq!(flat(n), *IndexedName::new(n).flat, "flat of {n:?}");
    }

    // Every table query against every item; queries made from each name against it and three others.
    let all: Vec<usize> = (0..items.len()).collect();
    let mut queries: Vec<(Query, Vec<usize>)> = table_set().iter().filter_map(|q| Some((Query::parse(q)?, all.clone()))).collect();
    let table_count = queries.len();
    for (i, it) in items.iter().enumerate() {
        for n in &it.names {
            for q in derived(&mut rng, n, &[SMALL.head_units, Caps::PLAN.head_units]) {
                let on = vec![i, rng.below(items.len()), rng.below(items.len()), rng.below(items.len())];
                if let Some(q) = Query::parse(&q) {
                    queries.push((q, on));
                }
            }
        }
    }
    let want = reference(&refs, &queries);

    let mut diff = Diff { compared: 0, hits: 0, differences: Vec::new() };
    for (caps, piece) in [(Caps::PLAN, 65_536), (SMALL, 5), (Caps { grow_from: 1, ..SMALL }, 1)] {
        compare(&items, &queries, &want, caps, piece, &mut diff);
    }
    assert!(diff.differences.is_empty(), "{} differences:\n{}", diff.differences.len(), diff.differences.join("\n"));
    // The run is large enough to mean something.
    assert!(items.len() >= 350, "{} items", items.len());
    assert!(table_count >= 300, "{table_count} table queries");
    assert!(queries.len() >= 10_000, "{} queries", queries.len());
    assert!(diff.compared >= 300_000, "{} comparisons", diff.compared);
    assert!(diff.hits >= 20_000, "{} hits", diff.hits);
    println!("{} items, {} queries ({table_count} from the tables), {} comparisons, {} hits", items.len(), queries.len(), diff.compared, diff.hits);
}

/// The caps hold: `flat` texts and heads beyond them are not kept, and the index still answers.
#[test]
fn caps_bound_what_is_kept() {
    let mut rng = Rng(7);
    let names: Vec<Vec<String>> = (0..200).map(|_| vec![name(&mut rng)]).collect();
    let items = items_of(&names);
    let (f, h) = FastIndex::build(&items, SMALL).bytes();
    assert!(f <= SMALL.flat_bytes && h <= SMALL.head_bytes, "{f} {h}");
    let all: usize = items.iter().map(|it| flat(&it.names[0]).len()).sum();
    assert!(all > SMALL.flat_bytes, "the cap is met: {all}");
    let (f, _) = FastIndex::build(&items, Caps::PLAN).bytes();
    assert_eq!(f, all);
}
