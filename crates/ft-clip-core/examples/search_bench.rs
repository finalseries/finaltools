//! Spike S4's bench on the fast search as built: the benchmark history of `search::bench` (1,600 texts of 2,000
//! characters, 300 file items, 100 images), every prefix of nine queries, the worst of 7 runs per key, and the
//! reference path once per key to check the hit sets. A pure computation: no clipboard, no window.
//! Run with `cargo run --release -p ft-clip-core --example search_bench`.

use std::time::Instant;

use ft_clip_core::model::ItemId;
use ft_clip_core::search::bench::{history, keys};
use ft_clip_core::search::{search_ref, Caps, Cost, FastIndex, Filter, Item, NameSource, Query};
use ft_common::matcher::Matcher;
use ft_common::name::IndexedName;

/// The names in memory, handed out in pieces of 32,768 characters (the worker's 64 KiB of UTF-16).
struct Mem<'a>(&'a [Item]);

impl NameSource for Mem<'_> {
    fn read(&mut self, id: ItemId, name: usize, piece: &mut dyn FnMut(&str) -> bool) -> bool {
        let Some(n) = self.0.get(id.0 as usize - 1).and_then(|it| it.names.get(name)) else { return false };
        let mut at = 0;
        for (count, (i, _)) in n.char_indices().enumerate() {
            if count > 0 && count % 32_768 == 0 {
                if !piece(&n[at..i]) {
                    return true;
                }
                at = i;
            }
        }
        piece(&n[at..]);
        true
    }
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

fn main() {
    let items = history(2_000);
    let t = Instant::now();
    let mut sample = 0usize;
    for it in items.iter().take(50) {
        sample += IndexedName::new(&it.names[0]).chars.len();
    }
    println!("IndexedName::new, 50 texts of 2,000 characters: {:.3} ms each ({sample} characters)", ms(t) / 50.0);

    let t = Instant::now();
    let index = FastIndex::build(&items, Caps::PLAN);
    let (flat, heads) = index.bytes();
    println!("build of the fast index: {:.1} ms; flat {flat} bytes, heads {heads} bytes", ms(t));

    let mut src = Mem(&items);
    let mut m = Matcher::new();
    let mut worst: Vec<(String, f64, Cost)> = Vec::new();
    let mut equal = 0;
    let keys = keys();
    for key in &keys {
        let q = Query::parse(key).unwrap();
        let mut w = 0f64;
        let mut cost = Cost::default();
        let mut hits = Vec::new();
        for _ in 0..7 {
            cost = Cost::default();
            let t = Instant::now();
            hits = index.search(Some(&q), Filter::All, &mut src, &mut m, &mut cost);
            w = w.max(ms(t));
        }
        let want: Vec<ItemId> = search_ref(Some(&q), Filter::All, &items, &mut Matcher::new()).into_iter().map(|(id, _)| id).collect();
        let got: Vec<ItemId> = hits.iter().map(|f| f.id).collect();
        if got == want {
            equal += 1;
        } else {
            println!("DIFFERENT hit set for {key:?}: fast {} items, reference {}", got.len(), want.len());
        }
        worst.push((key.clone(), w, cost));
    }
    let mut times: Vec<f64> = worst.iter().map(|w| w.1).collect();
    times.sort_by(|a, b| a.total_cmp(b));
    let p95 = times[(times.len() * 95).div_ceil(100) - 1];
    let (key, max, cost) = worst.iter().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
    println!(
        "per key, worst of 7 runs, {} keys: median {:.2} ms, p95 {:.2} ms, max {:.2} ms (key {key:?}); keys over 100 ms: {}; hit sets equal to the reference: {equal} of {}",
        keys.len(),
        times[times.len() / 2],
        p95,
        max,
        times.iter().filter(|t| **t > 100.0).count(),
        keys.len()
    );
    println!("cost of the slowest key: {cost:?}");
    let most = worst.iter().map(|w| w.2.indexed_chars).max().unwrap();
    println!("most characters indexed for one key: {most}");
}
