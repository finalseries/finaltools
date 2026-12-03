//! Measures how often input lands in the unresolved state, and what one contained stop costs.
//! Run with `cargo run --release -p ft-launcher-core --example unresolved`. Stops are reported by the
//! position of their entry in specs/GAPS.md.

use std::collections::{BTreeMap, HashSet};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Arc;
use std::time::Instant;

use ft_launcher_core::bench::bench_names;
use ft_launcher_core::catalog::{CatalogBuilder, CatalogSnapshot, RawItem, RawTarget, ScanOutcome, SourceId, SOURCES};
use ft_launcher_core::matcher::Matcher;
use ft_launcher_core::placement::{Dpi, MonitorInfo, PlaceInput, RectPx};
use ft_launcher_core::search::{search, SearchSet};
use ft_launcher_core::session::{Event, Session};
use ft_launcher_core::text::Query;
use ft_launcher_core::user::UserData;

const SPEC: &str = include_str!("../../../specs/01-launcher.md");

#[derive(serde::Deserialize)]
struct Row {
    name: String,
    target: String,
}

fn cat_a() -> Vec<Row> {
    let s = &SPEC[SPEC.find("### 4.1 ").unwrap()..];
    let s = &s[s.find("```json").unwrap() + 7..];
    serde_json::from_str(&s[..s.find("```").unwrap()]).unwrap()
}

fn items(rows: &[Row]) -> Vec<RawItem> {
    rows.iter()
        .map(|r| match r.target.strip_prefix("packaged:") {
            Some(app) => RawItem {
                source: SourceId::PackagedApps,
                file: None,
                display_name: r.name.clone(),
                target: RawTarget::Packaged { app_id: app.into() },
            },
            None => RawItem {
                source: SourceId::StartMenuUser,
                file: Some(format!("C:\\Menu\\{}.lnk", r.name)),
                display_name: r.name.clone(),
                target: RawTarget::File { path: r.target.clone(), arguments: String::new(), working_dir: String::new() },
            },
        })
        .collect()
}

fn snapshot(rows: &[Row]) -> Arc<CatalogSnapshot> {
    let all = items(rows);
    let mut b = CatalogBuilder::new();
    for s in SOURCES {
        b.apply(s, ScanOutcome::Ok(all.iter().filter(|i| i.source == s).cloned().collect()));
    }
    Arc::new(b.build())
}

/// The position of the stop a search reaches, or `None` when it reaches none.
fn stop_of(q: &str, set: &SearchSet, matcher: &mut Matcher) -> Option<u32> {
    let query = Query::parse(q)?;
    match catch_unwind(AssertUnwindSafe(|| search(&query, set, &Default::default(), true, matcher))) {
        Ok(_) => None,
        Err(p) => {
            let text = p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
            Some(text.rsplit('-').next().and_then(|n| n.trim().parse().ok()).unwrap_or(0))
        }
    }
}

fn prefixes(q: &str) -> Vec<String> {
    let c: Vec<char> = q.chars().collect();
    (1..=c.len()).map(|n| c[..n].iter().collect()).collect()
}

fn percentile(v: &mut [f64], p: f64) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[((v.len() as f64 - 1.0) * p).round() as usize]
}

fn main() {
    std::panic::set_hook(Box::new(|_| {}));

    // 1. CAT-A states the vectors start from: every prefix of the M, H, R and L queries.
    let mut rows = cat_a();
    let base = snapshot(&rows);
    rows.push(Row { name: "银杏客户端".into(), target: "C:\\Apps\\Ginkgo\\ginkgo.exe".into() });
    let with_b01 = snapshot(&rows);
    let mut user = UserData::default();
    user.add_user_item("D:\\资料\\报告 2026.txt", false);
    let a03 = base.entries.iter().find(|e| &*e.name.display == "Visual Studio Code").unwrap().key.clone();
    user.set_aliases(&a03, vec!["编辑器".into()]);
    let states = [
        ("CAT-A", SearchSet::new(&base, &UserData::default(), &HashSet::new())),
        ("CAT-A + B01", SearchSet::new(&with_b01, &UserData::default(), &HashSet::new())),
        ("CAT-A + user item + alias", SearchSet::new(&base, &user, &HashSet::new())),
    ];
    let queries = [
        "微信", "wx", "weixin", "weix", "xw", "wyy", "wangyiyunyinyue", "wangyiyunyinle", "vsc", "vs", "chrome", "CHROME",
        "ｃｈｒｏｍｅ", "  chrome  ", "googlechrome", "notepad", "notepad++", "jsb", "jsq", "qqyy", "qqyinyue", "qq音乐",
        "txhy", "yinhang", "yinxing", "zzqqxx", "edge", "code", "报告", "baogao", "bg", "bjq",
    ];
    let mut m = Matcher::new();
    println!("== Prefixes of vector queries that land in the unresolved state");
    for (label, set) in &states {
        let mut seen = BTreeMap::new();
        for q in queries {
            for p in prefixes(q) {
                if let Some(n) = stop_of(&p, set, &mut m) {
                    seen.insert(p, n);
                }
            }
        }
        for (p, n) in seen {
            println!("{label}: {p:?} -> entry {n}");
        }
    }

    // 2. The benchmark catalog: share of one-, two- and three-letter queries that land there.
    let bench: Vec<Row> = bench_names(2000)
        .into_iter()
        .enumerate()
        .map(|(i, n)| Row { name: n, target: format!("C:\\Bench\\{i}\\app.exe") })
        .collect();
    let set = SearchSet::new(&snapshot(&bench), &UserData::default(), &HashSet::new());
    println!("== Benchmark catalog, {} entries", set.items.len());
    let letters: Vec<char> = ('a'..='z').collect();
    let mut queries: Vec<String> = letters.iter().map(|c| c.to_string()).collect();
    for len in 2..=3 {
        let mut next = Vec::new();
        for q in queries.iter().filter(|q| q.len() == len - 1) {
            for c in &letters {
                next.push(format!("{q}{c}"));
            }
        }
        queries.extend(next);
    }
    for len in 1..=3 {
        let mut by_entry: BTreeMap<u32, usize> = BTreeMap::new();
        let mut total = 0;
        let mut times = Vec::new();
        for q in queries.iter().filter(|q| q.len() == len) {
            total += 1;
            let t = Instant::now();
            let stop = stop_of(q, &set, &mut m);
            times.push(t.elapsed().as_secs_f64() * 1000.0);
            if let Some(n) = stop {
                *by_entry.entry(n).or_default() += 1;
            }
        }
        let hit: usize = by_entry.values().sum();
        println!(
            "{len} letter(s): {hit} of {total} unresolved ({:.1} %), by entry {by_entry:?}; search p50 {:.2} ms, p95 {:.2} ms",
            100.0 * hit as f64 / total as f64,
            percentile(&mut times.clone(), 0.5),
            percentile(&mut times, 0.95)
        );
    }

    // 3. The cost of one contained stop: the panic and its catch alone, then whole session inputs that end
    // unresolved next to ones that resolve.
    for hook in ["silent hook", "default hook"] {
        if hook == "default hook" {
            let _ = std::panic::take_hook();
        } else {
            std::panic::set_hook(Box::new(|_| {}));
        }
        let mut v = Vec::new();
        for _ in 0..1000 {
            let t = Instant::now();
            let r = catch_unwind(|| -> u32 { todo!("measure") });
            v.push(t.elapsed().as_secs_f64() * 1000.0);
            assert!(r.is_err());
        }
        eprintln!("panic and catch alone, {hook}: p50 {:.4} ms, p95 {:.4} ms, max {:.4} ms", percentile(&mut v.clone(), 0.5), percentile(&mut v.clone(), 0.95), percentile(&mut v, 1.0));
    }
    std::panic::set_hook(Box::new(|_| {}));
    let b = RectPx { left: 0, top: 0, right: 1920, bottom: 1080 };
    let monitors = vec![MonitorInfo { primary: true, bounds: b, work: b, dpi: Dpi(96) }];
    let at = PlaceInput { pointer_monitor: 0, foreground_monitor: 0 };
    for (label, catalog) in [("CAT-A", base.clone()), ("benchmark", snapshot(&bench))] {
        let set = SearchSet::new(&catalog, &UserData::default(), &HashSet::new());
        let pick = |want: bool, m: &mut Matcher| queries.iter().find(|q| stop_of(q, &set, m).is_some() == want).cloned();
        let (Some(bad), Some(good)) = (pick(true, &mut m), pick(false, &mut m)) else { continue };
        let mut s = Session::new(Default::default(), UserData::default(), monitors.clone());
        s.handle(0, Event::CatalogReady(catalog.clone()));
        s.handle(1, Event::Hotkey { focused: false, at });
        let mut run = |q: &str| {
            let mut v = Vec::new();
            for i in 0..200 {
                s.handle(2 + i, Event::TextChanged(String::new()));
                let t = Instant::now();
                s.handle(2 + i, Event::TextChanged(q.into()));
                v.push(t.elapsed().as_secs_f64() * 1000.0);
            }
            (percentile(&mut v.clone(), 0.5), percentile(&mut v, 0.95))
        };
        let (u, r) = (run(&bad), run(&good));
        eprintln!(
            "{label}, session input: unresolved {bad:?} p50 {:.3} ms p95 {:.3} ms; resolved {good:?} p50 {:.3} ms p95 {:.3} ms",
            u.0, u.1, r.0, r.1
        );
    }
    std::panic::set_hook(Box::new(|_| {}));
}
