//! One test per vector of group CQ (4.7), named by its id, testing the part the core decides: which items hit,
//! in what order, under which filter, and what their rows show and mark. HIST-A is collected through the
//! history, its items searched in zone order by the reference path and by the fast path, which must agree.
//! Queries and expectations are read from the spec's table.

mod common;

use common::{code_spans, row, spec_ids, FakeClip, H, SPEC};
use ft_clip_core::content::{Content, PathKind};
use ft_clip_core::model::{ItemId, Kind};
use ft_clip_core::search::names::{char_count, files_row, query_of_units, search_names, shown, text_row, RowText};
use ft_clip_core::search::{search_ref, Caps, Cost, FastIndex, Filter, Item, NameSource, Query};
use ft_common::matcher::Matcher;

macro_rules! vectors {
    ($($name:ident $body:block)*) => {
        $( #[test] fn $name() $body )*
        /// The ids tested above.
        const TESTED: &[&str] = &[$(stringify!($name)),*];
    };
}

// ---- HIST-A, read from the spec ----------------------------------------------------------------------------

/// A JSON string literal starting at `s` (after its opening quote): its value and the rest after the closing
/// quote.
fn json_string(s: &str) -> (String, &str) {
    let mut out = String::new();
    let mut it = s.char_indices();
    while let Some((i, c)) = it.next() {
        match c {
            '"' => return (out, &s[i + 1..]),
            '\\' => match it.next().map(|(_, e)| e) {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('u') => {
                    let hex: String = it.by_ref().take(4).map(|(_, h)| h).collect();
                    out.push(char::from_u32(u32::from_str_radix(&hex, 16).unwrap()).unwrap());
                }
                Some(e) => out.push(e),
                None => {}
            },
            c => out.push(c),
        }
    }
    panic!("unterminated string");
}

/// The value of the string field `key` in a JSON line.
fn field(line: &str, key: &str) -> Option<String> {
    let at = line.find(&format!("\"{key}\": \""))?;
    Some(json_string(&line[at + key.len() + 5..]).0)
}

/// The paths of the `paths` field.
fn paths_field(line: &str) -> Vec<String> {
    let at = line.find("\"paths\": [").expect("paths");
    let mut rest = &line[at + 10..];
    let mut out = Vec::new();
    while let Some(q) = rest.find('"').filter(|&q| !rest[..q].contains(']')) {
        let (s, r) = json_string(&rest[q + 1..]);
        out.push(s);
        rest = r;
    }
    out
}

#[derive(Clone)]
enum Spec {
    Text(String),
    Files(Vec<String>),
    Image(u32, u32),
}

/// HIST-A as the spec gives it. H08 and H09 are described in brackets; the paragraph under the block gives
/// their content, which this builds and checks against the paragraph's words.
fn hist_a() -> Vec<(String, Spec)> {
    let start = SPEC.find("测试用历史 HIST-A").unwrap();
    let block = &SPEC[start..];
    let block = &block[block.find("```json").unwrap()..];
    let block = &block[..block[7..].find("```").unwrap() + 7];
    let para = &SPEC[start..start + SPEC[start..].find("「必含」").unwrap()];
    let mut out = Vec::new();
    for line in block.lines().filter(|l| l.contains("\"id\"")) {
        let id = field(line, "id").unwrap();
        let spec = match field(line, "type").unwrap().as_str() {
            "text" => {
                let content = field(line, "content").unwrap();
                if content.starts_with('（') {
                    match id.as_str() {
                        "H08" => {
                            assert!(para.contains("500 个汉字「甲」后面紧跟 6 个字母 `needle`"));
                            Spec::Text(format!("{}needle", "甲".repeat(500)))
                        }
                        "H09" => {
                            assert!(para.contains("前 199 行每行都是 `row`，最后一行是 `tail-xyz`，行与行之间是换行符"));
                            let mut lines = vec!["row"; 199];
                            lines.push("tail-xyz");
                            Spec::Text(lines.join("\n"))
                        }
                        other => panic!("{other} is only described"),
                    }
                } else {
                    Spec::Text(content)
                }
            }
            "files" => Spec::Files(paths_field(line)),
            "image" => {
                let at = line.find("\"size\": [").unwrap() + 9;
                let nums: Vec<u32> = line[at..line[at..].find(']').unwrap() + at].split(',').map(|n| n.trim().parse().unwrap()).collect();
                Spec::Image(nums[0], nums[1])
            }
            t => panic!("type {t}"),
        };
        out.push((id, spec));
    }
    assert_eq!(out.len(), 9);
    // H07's path is a folder.
    assert!(para.contains("H07 的路径是一个文件夹"));
    out
}

/// A history holding `items` collected in order, each under its label.
fn collect(items: &[(String, Spec)]) -> H {
    let mut h = H::new();
    for (i, (label, spec)) in items.iter().enumerate() {
        h.now = h.now.plus(1_000 * i as i64);
        let clip = match spec {
            Spec::Text(t) => FakeClip::new().text(t),
            Spec::Files(paths) => {
                let kind = if label == "H07" { PathKind::Folder } else { PathKind::File };
                let p: Vec<(&str, PathKind)> = paths.iter().map(|p| (p.as_str(), kind)).collect();
                FakeClip::new().files(&p)
            }
            Spec::Image(w, ht) => FakeClip::new().image(common::picture(5, *w, *ht)),
        };
        h.copy(label, &clip);
    }
    h
}

fn hist() -> H {
    collect(&hist_a())
}

// ---- searching it --------------------------------------------------------------------------------------------

/// The history's items in zone order, as the search sees them.
fn items(h: &mut H) -> Vec<Item> {
    let (pinned, normal) = h.zones();
    pinned
        .iter()
        .chain(&normal)
        .map(|label| {
            let id = h.id(label);
            let body = &h.store.bodies[&id];
            Item { id, kind: body.kind(), names: search_names(body) }
        })
        .collect()
}

struct Src<'a>(&'a [Item]);

impl NameSource for Src<'_> {
    fn read(&mut self, id: ItemId, name: usize, piece: &mut dyn FnMut(&str) -> bool) -> bool {
        let Some(n) = self.0.iter().find(|it| it.id == id).and_then(|it| it.names.get(name)) else { return false };
        // Small pieces, so that names cross piece boundaries.
        let chars: Vec<char> = n.chars().collect();
        for c in chars.chunks(7) {
            if !piece(&c.iter().collect::<String>()) {
                break;
            }
        }
        true
    }
}

/// The labels the search lists for `q` under `filter`, in order; the reference and the fast path (with every
/// kept cap and with none kept) must agree, marks included.
fn found(h: &mut H, q: &str, filter: Filter) -> Vec<String> {
    let items = items(h);
    let q = Query::parse(q);
    let want = search_ref(q.as_ref(), filter, &items, &mut Matcher::new());
    for caps in [Caps::PLAN, Caps { flat_bytes: 0, head_bytes: 0, ..Caps::PLAN }] {
        let index = FastIndex::build(&items, caps);
        let mut m = Matcher::new();
        let fast = index.search(q.as_ref(), filter, &mut Src(&items), &mut m, &mut Cost::default());
        let got: Vec<(ItemId, Option<usize>)> = fast.iter().map(|f| (f.id, f.name)).collect();
        let wanted: Vec<(ItemId, Option<usize>)> = want.iter().map(|(id, hit)| (*id, hit.as_ref().map(|h| h.name))).collect();
        assert_eq!(got, wanted, "{q:?}");
        if let Some(q) = &q {
            for (f, (_, hit)) in fast.iter().zip(&want) {
                let marks = index.marks(q, f.item, f.name.unwrap(), &mut Src(&items), &mut m);
                assert_eq!(marks.as_ref(), hit.as_ref().map(|h| &h.marks));
            }
        }
    }
    want.iter().map(|(id, _)| h.labels[id].clone()).collect()
}

/// The row of item `label` for query `q`: its text and the marked characters.
fn row_of(h: &mut H, label: &str, q: &str) -> RowText {
    let id = h.id(label);
    let body = h.store.bodies[&id].clone();
    let q = Query::parse(q).unwrap();
    let hit = ft_clip_core::search::hit_ref(&q, &search_names(&body), &mut Matcher::new()).expect("a hit");
    match &body {
        Content::Text(t) => text_row(t.units(), &hit.marks),
        Content::Files(f) => files_row(f.paths(), Some((hit.name, &hit.marks))),
        Content::Image(_) => panic!("an image has no row text"),
    }
}

fn marked(r: &RowText) -> Vec<String> {
    let chars: Vec<char> = r.text.chars().collect();
    r.marks.iter().map(|m| chars[m.start as usize..m.end as usize].iter().collect()).collect()
}

/// The ids of a 必含 or 必不含 cell: `H01, H04`, or `H01 ～ H09 全部`.
fn ids(cell: &str) -> Vec<String> {
    if cell.contains("全部") {
        return (1..=9).map(|i| format!("H{i:02}")).collect();
    }
    cell.split([',', '，']).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()
}

/// A row of the first CQ table: Q, 必含, 必不含.
fn cq(id: &str) {
    let c = row(id);
    let q = code_spans(c[1]).pop().unwrap();
    let mut h = hist();
    let hits = found(&mut h, &q, Filter::All);
    for must in ids(c[2]) {
        assert!(hits.contains(&must), "{id}: {q:?} must list {must}, lists {hits:?}");
    }
    for not in ids(c[3]) {
        assert!(!hits.contains(&not), "{id}: {q:?} must not list {not}, lists {hits:?}");
    }
    assert!(!c[2].is_empty() || !c[3].is_empty(), "{id}");
}

vectors! {
    cq_01 { cq("CQ-01") }
    cq_02 { cq("CQ-02") }
    cq_03 { cq("CQ-03") }
    cq_04 { cq("CQ-04") }
    cq_05 { cq("CQ-05") }
    cq_06 { cq("CQ-06") }
    cq_07 { cq("CQ-07") }
    cq_08 { cq("CQ-08") }
    cq_09 { cq("CQ-09") }
    cq_10 { cq("CQ-10") }
    cq_11 { cq("CQ-11") }
    cq_12 { cq("CQ-12") }
    cq_13 { cq("CQ-13") }
    cq_14 { cq("CQ-14") }
    cq_15 { cq("CQ-15") }
    cq_16 { cq("CQ-16") }
    cq_17 { cq("CQ-17") }
    cq_18 { cq("CQ-18") }
    cq_19 {
        cq("CQ-19");
        // Nothing hits: the list is empty, and the window shows its empty state (the session's NoMatch).
        let mut h = hist();
        assert!(found(&mut h, "edoc", Filter::All).is_empty());
    }
    cq_20 {
        cq("CQ-20");
        let mut h = hist();
        let r = row_of(&mut h, "H08", "needle");
        // The summary would show the first 96 units of 甲; the row shows a fragment holding the hit instead.
        assert_eq!(marked(&r), vec!["needle"]);
        assert!(r.cut_before && r.text.ends_with("needle"), "{r:?}");
    }
    cq_21 {
        let c = row("CQ-21");
        assert!(c[1].contains("Q 为空") && c[1].contains("筛选「图片」"));
        let mut h = hist();
        assert_eq!(found(&mut h, "", Filter::Image), vec!["H05"]);
        assert!(c[2].contains("只有 H05"));
    }
    cq_22 {
        let c = row("CQ-22");
        assert!(c[1].contains("`2026`") && c[1].contains("筛选「文件」") && c[2].contains("只有 H04"));
        let mut h = hist();
        assert_eq!(found(&mut h, "2026", Filter::Files), vec!["H04"]);
    }
    cq_23 {
        let c = row("CQ-23");
        assert!(c[1].contains("`a`") && c[1].contains("筛选「图片」") && c[2].contains("空状态"));
        let mut h = hist();
        assert!(found(&mut h, "a", Filter::Image).is_empty());
    }
    cq_24 {
        let c = row("CQ-24");
        assert!(c[1].contains("`2026`") && c[2].contains("H04 在 H01 之前"));
        let mut h = hist();
        assert_eq!(found(&mut h, "2026", Filter::All), vec!["H04", "H01"]);
    }
    cq_25 {
        let c = row("CQ-25");
        assert!(c[1].contains("置顶 H01") && c[2].contains("H01 在 H04 之前"));
        let mut h = hist();
        h.pin("H01").unwrap();
        assert_eq!(found(&mut h, "2026", Filter::All), vec!["H01", "H04"]);
    }
    cq_26 {
        let c = row("CQ-26");
        assert!(c[1].contains("`wx`") && c[2].contains("标出「微」「信」"));
        let mut h = hist();
        let r = row_of(&mut h, "H01", "wx");
        assert_eq!(marked(&r), vec!["微信"]);
        assert!(r.text.starts_with("微信支付凭证") && !r.cut_before);
    }
    cq_27 {
        let c = row("CQ-27");
        assert!(c[1].contains("`zb`") && c[2].contains("摘要显示「周报.xlsx」，标出「周」「报」"));
        let mut h = hist();
        let r = row_of(&mut h, "H04", "zb");
        assert_eq!(r.text, "周报.xlsx");
        assert_eq!(marked(&r), vec!["周报"]);
        // Without a query the row shows the first path's name.
        let id = h.id("H04");
        let Content::Files(f) = &h.store.bodies[&id] else { panic!() };
        assert_eq!(files_row(f.paths(), None).text, "报告 2026.txt");
    }
    cq_28 { cq("CQ-28") }
    cq_29 { cq("CQ-29") }
    cq_30 { cq("CQ-30") }
    cq_31 {
        let c = row("CQ-31");
        let paths = code_spans(c[1]);
        assert_eq!(paths.len(), 4);
        let q = paths[3].clone();
        let p: Vec<(&str, PathKind)> = paths[..3].iter().map(|p| (p.as_str(), PathKind::File)).collect();
        let mut h = H::new();
        h.copy("F", &FakeClip::new().files(&p));
        assert_eq!(found(&mut h, &q, Filter::All), vec!["F"]);
        let r = row_of(&mut h, "F", &q);
        assert_eq!(code_spans(c[2]), vec!["alpha-1.txt", "alpha"]);
        assert_eq!(r.text, "alpha-1.txt");
        assert_eq!(marked(&r), vec!["alpha"]);
    }
    cq_32 {
        let c = row("CQ-32");
        let spans = code_spans(c[1]);
        assert_eq!(spans, vec![r"D:\", r"\\server\share\", r"d:\", "share"]);
        let mut h = H::new();
        h.copy("D", &FakeClip::new().files(&[(&spans[0], PathKind::Folder)]));
        h.copy("S", &FakeClip::new().files(&[(&spans[1], PathKind::Unknown)]));
        let shown_names: Vec<String> = ["D", "S"]
            .iter()
            .map(|l| {
                let id = h.id(l);
                let Content::Files(f) = &h.store.bodies[&id] else { panic!() };
                files_row(f.paths(), None).text
            })
            .collect();
        assert_eq!(shown_names, code_spans(c[2])[..2].to_vec());
        assert_eq!(found(&mut h, &spans[2], Filter::All), vec!["D"]);
        assert_eq!(found(&mut h, &spans[3], Filter::All), vec!["S"]);
    }
    cq_33 {
        let c = row("CQ-33");
        assert!(c[1].contains("U+D800") && c[2].contains("U+0061、U+D800、U+0062"));
        let units = vec![0x61, 0xD800, 0x62];
        let mut h = H::new();
        h.copy("T", &FakeClip::new().units(units.clone()));
        let id = h.id("T");
        // Row and preview show U+FFFD; the preview counts three characters.
        let r = text_row(&units, &[]);
        assert_eq!(r.text, "a\u{FFFD}b");
        assert_eq!(shown(&units), "a\u{FFFD}b");
        assert_eq!(char_count(&units), 3);
        // Q typed as a, U+FFFD, b hits; so does a box holding the unpaired unit itself.
        assert_eq!(found(&mut h, "a\u{FFFD}b", Filter::All), vec!["T"]);
        let q = query_of_units(&[0x61, 0xFFFD, 0x62]).unwrap();
        assert_eq!(query_of_units(&units), Some(q.clone()));
        // What a copy-only take writes is the kept content, its units unchanged (the write itself is the
        // desktop test's).
        h.take("T").unwrap();
        let Content::Text(t) = &h.store.bodies[&id] else { panic!() };
        assert_eq!(t.units(), &units[..]);
        assert_eq!(h.entry("T").unwrap().kind(), Kind::Text);
    }
    cq_34 {
        let c = row("CQ-34");
        // The content as the row lists it: code spans are letters, U+XXXX one character each.
        let content: Vec<char> = c[1][..c[1].find('；').unwrap()]
            .split('、')
            .flat_map(|part| match code_spans(part).pop() {
                Some(span) => span.chars().collect::<Vec<_>>(),
                None => {
                    let at = part.find("U+").unwrap_or_else(|| panic!("{part}"));
                    vec![char::from_u32(u32::from_str_radix(&part[at + 2..at + 6], 16).unwrap()).unwrap()]
                }
            })
            .collect();
        let text: String = content.iter().collect();
        assert_eq!(text, "a\u{0B}b\u{0C}c\u{85}d\u{2028}e\u{2029}f\ng");
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut h = H::new();
        h.copy("T", &FakeClip::new().units(units.clone()));
        // The row: all seven line breaks shown as spaces (REQ-260).
        let summary = code_spans(c[2]).remove(0);
        assert_eq!(summary, "a b c d e f g");
        assert_eq!(text_row(&units, &[]).text, summary);
        // The search name joins only the line feed; the other five stay as they are (REQ-267).
        let body = h.store.bodies[&h.id("T")].clone();
        assert_eq!(search_names(&body), vec!["a\u{0B}b\u{0C}c\u{85}d\u{2028}e\u{2029}f g".to_string()]);
        let q = code_spans(c[1]).pop().unwrap();
        assert_eq!(q, "g");
        assert_eq!(found(&mut h, &q, Filter::All), vec!["T"]);
        // The row marks the `g` it shows.
        assert_eq!(marked(&row_of(&mut h, "T", &q)), vec!["g"]);
        // What a copy-only take writes is the kept text, the six characters unchanged (REQ-220).
        h.take("T").unwrap();
        let Content::Text(t) = &h.store.bodies[&h.id("T")] else { panic!() };
        assert_eq!(t.units(), &units[..]);
    }
}

/// Every CQ id of the spec has a test above.
#[test]
fn every_cq_vector_has_a_test() {
    let tested: Vec<String> = TESTED.iter().map(|t| t.to_uppercase().replace('_', "-")).collect();
    assert_eq!(tested, spec_ids("CQ"));
    assert_eq!(tested.len(), 34);
}
