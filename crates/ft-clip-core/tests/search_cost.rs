//! The fast search's work, counted rather than timed, on the benchmark history of spike S4 (1,600 texts of 2,000
//! characters, 300 file items, 100 images) for every prefix of the bench's nine queries.
//!
//! S4's bound is PERF-202's 100 ms per key (design.md section 6, "PERF-202 allows 100 ms"). Its time went into
//! indexing whole names: 858 names of 2,000 characters for one key, 1.7 million characters. Indexing costs at
//! most 0.452 ms per 2,000 characters (S4's maximum, design.md section 6), 0.226 µs a character, so 100 ms buys
//! about 442,000 characters if nothing else ran. The machine-independent form asserted here: at most 50,000
//! characters indexed per key (11 ms at that rate; the rest of the 100 ms is left to the literal scan and the
//! matcher), at most 20,000 matcher steps per key, the literal scan reads each kept `flat` text at most once, and
//! no work but the literal scan grows with the length of the texts.

use ft_clip_core::model::ItemId;
use ft_clip_core::search::bench::{history, keys};
use ft_clip_core::search::{Caps, Cost, FastIndex, Filter, Item, NameSource, Query};
use ft_common::matcher::Matcher;

/// Characters indexed for one key, at most (14,592 measured on this history).
const INDEXED_PER_KEY: u64 = 50_000;
/// Matcher steps for one key, at most (1,370 measured on this history).
const STEPS_PER_KEY: u64 = 20_000;

struct Mem<'a>(&'a [Item]);

impl NameSource for Mem<'_> {
    fn read(&mut self, id: ItemId, name: usize, piece: &mut dyn FnMut(&str) -> bool) -> bool {
        match self.0.get(id.0 as usize - 1).and_then(|it| it.names.get(name)) {
            Some(n) => {
                piece(n);
                true
            }
            None => false,
        }
    }
}

/// Per key: the work counted, and the matcher's steps.
fn run(items: &[Item]) -> (FastIndex, Vec<(String, Cost, u64)>) {
    let index = FastIndex::build(items, Caps::PLAN);
    let mut src = Mem(items);
    let mut out = Vec::new();
    for key in keys() {
        let q = Query::parse(&key).unwrap();
        let mut m = Matcher::new();
        let mut cost = Cost::default();
        index.search(Some(&q), Filter::All, &mut src, &mut m, &mut cost);
        out.push((key, cost, m.steps()));
    }
    (index, out)
}

#[test]
fn search_work_per_key_is_bounded_and_does_not_grow_with_text_length() {
    let short = history(2_000);
    let (index, costs) = run(&short);
    let (flat, heads) = index.bytes();
    assert!(flat <= Caps::PLAN.flat_bytes && heads <= Caps::PLAN.head_bytes, "{flat} {heads}");
    let names = short.iter().map(|it| it.names.len() as u64).sum::<u64>();
    for (key, cost, steps) in &costs {
        assert!(cost.indexed_chars <= INDEXED_PER_KEY, "{key:?}: {} characters indexed", cost.indexed_chars);
        assert!(*steps <= STEPS_PER_KEY, "{key:?}: {steps} matcher steps");
        // Every name is kept, so the literal form reads each kept text at most once (a file item's later names
        // not at all once an earlier one hit), and nothing from the source but heads sized to the query.
        assert!(cost.flat_bytes as usize <= flat, "{key:?}");
        if key.starts_with("zzq") {
            assert_eq!(cost.flat_bytes as usize, flat, "{key:?} hits nothing, so every text is read once");
        }
        assert!(cost.read_chars <= cost.indexed_chars, "{key:?}: {cost:?}");
        assert!(cost.matched + cost.filtered <= names, "{key:?}: {cost:?}");
    }
    let most = costs.iter().map(|(_, c, _)| c.indexed_chars).max().unwrap();
    let most_steps = costs.iter().map(|(_, _, s)| *s).max().unwrap();
    println!("{} keys: at most {most} characters indexed and {most_steps} matcher steps for one key", costs.len());
    // The long query whose prefixes went to the whole names before the head sized to the query.
    let long = costs.iter().filter(|(k, _, _)| k.starts_with("alpha bolt")).map(|(_, c, _)| c.indexed_chars).max().unwrap();
    assert!(long > 0, "heads sized to the query are built for the long keys");

    // Twice the text length, the first half the same: no more indexing or matching; only the literal scan reads
    // more. (A key can now hit literally in the second half, which only saves work.)
    let double = history(4_000);
    let (_, costs2) = run(&double);
    let mut same = 0;
    for ((key, a, sa), (_, b, sb)) in costs.iter().zip(&costs2) {
        assert!(b.indexed_chars <= a.indexed_chars && b.matched <= a.matched && sb <= sa, "{key:?}: {a:?} {sa}, then {b:?} {sb}");
        assert!(b.flat_bytes > a.flat_bytes, "{key:?}");
        same += usize::from((a.indexed_chars, a.matched, sa) == (b.indexed_chars, b.matched, sb));
    }
    assert!(same * 2 > costs.len(), "most keys do exactly the same work: {same} of {}", costs.len());
}
