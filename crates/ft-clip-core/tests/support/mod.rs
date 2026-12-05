//! Shared by the search tests: a seeded generator of names and queries, the queries and names of the specs'
//! tables, and a name source held in memory.
#![allow(dead_code)]

use std::collections::HashMap;

use ft_clip_core::model::{ItemId, Kind};
use ft_clip_core::search::{Item, NameSource};
use ft_common::name::IndexedName;

pub const SPEC_02: &str = include_str!("../../../../specs/02-clipboard.md");
pub const SPEC_01: &str = include_str!("../../../../specs/01-launcher.md");

/// Deterministic xorshift generator, so every run builds the same names and queries.
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    pub fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }
    pub fn pick<T: Copy>(&mut self, xs: &[T]) -> T {
        xs[self.below(xs.len())]
    }
}

/// The cells of a table row.
fn cells(line: &str) -> Vec<&str> {
    let t = line.trim().trim_start_matches('|').trim_end_matches('|');
    t.split('|').map(str::trim).collect()
}

/// The code spans of the second cell of every table row whose id starts with one of `prefixes`.
pub fn table_queries(spec: &str, prefixes: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    for line in spec.lines().filter(|l| l.starts_with('|')) {
        let c = cells(line);
        if c.len() > 1 && prefixes.iter().any(|p| c[0].starts_with(p) && c[0][p.len()..].chars().all(|d| d.is_ascii_digit())) {
            for span in c[1].split('`').skip(1).step_by(2) {
                out.push(span.to_string());
            }
        }
    }
    out
}

/// Every `"name": "…"` of the spec's JSON blocks, with `\uXXXX` escapes read.
pub fn json_names(spec: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in spec.lines() {
        let Some(at) = line.find("\"name\": \"") else { continue };
        let rest = &line[at + 9..];
        let mut name = String::new();
        let mut chars = rest.chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => break,
                '\\' => match chars.next() {
                    Some('u') => {
                        let hex: String = chars.by_ref().take(4).collect();
                        name.push(char::from_u32(u32::from_str_radix(&hex, 16).unwrap()).unwrap());
                    }
                    Some(e) => name.push(e),
                    None => {}
                },
                c => name.push(c),
            }
        }
        out.push(name);
    }
    out
}

/// Every prefix of each query, the query included, once each in order of first appearance.
pub fn with_prefixes(queries: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for q in queries {
        let chars: Vec<char> = q.chars().collect();
        for n in 1..=chars.len() {
            let p: String = chars[..n].iter().collect();
            if seen.insert(p.clone()) {
                out.push(p);
            }
        }
    }
    out
}

// ---- generated names ----------------------------------------------------------------------------------------

const WORDS: &[&str] = &[
    "alpha", "bolt", "cedar", "delta", "echo", "flux", "grove", "harbor", "code", "studio", "visual", "notes", "release", "row",
    "tail", "needle", "x", "qq", "my", "app", "office", "tools", "win", "pro", "a", "ab",
];
/// Han characters with readings, polyphones (行 乐 长 重 还), ü readings (绿 女 吕 略), u readings (居 去 需 鱼) and the
/// two words 01 fixes (银行, 音乐).
const HAN: &[char] = &[
    '微', '信', '支', '付', '凭', '证', '网', '易', '云', '音', '乐', '歌', '单', '绿', '色', '下', '载', '器', '行', '长', '重', '还',
    '银', '客', '户', '端', '女', '吕', '略', '居', '去', '需', '鱼', '甲', '报', '告', '周', '资', '料', '第', '二', '助', '手',
];
const SKIP: &[char] = &['·', '-', '!', '?', '+', '.', '_', '©', '→', '(', ')', '，', '。', '😀', '\u{FFFD}', '\\', ':'];
/// Neither units nor passed over: other letters and numbers, a combining mark, letters that only fold to Latin,
/// characters outside the basic plane, a Han character with no reading.
const OTHER: &[char] = &['é', 'Ω', '②', '\u{212A}', '\u{017F}', '\u{0301}', '𝔸', 'ß', 'İ', '\u{200D}', '𠀀'];
const SPACE: &[char] = &[' ', ' ', '\t', '\n', '\r', '\u{3000}', '\u{00A0}'];
const FULL: &[char] = &['Ｏ', 'ｆ', 'ｉ', 'ｃ', 'ｅ', '１', '２', 'Ａ', 'ｚ'];

fn word(rng: &mut Rng) -> String {
    let w = rng.pick(WORDS);
    match rng.below(4) {
        0 => w.to_string(),
        1 => {
            let mut c = w.chars();
            let f = c.next().unwrap().to_ascii_uppercase();
            std::iter::once(f).chain(c).collect()
        }
        2 => w.to_uppercase(),
        _ => {
            let mut s = w.to_string();
            s.push_str(&rng.below(3000).to_string());
            s
        }
    }
}

/// One generated name: a run of tokens of every class, sometimes long, sometimes one long run of one class.
pub fn name(rng: &mut Rng) -> String {
    let mut s = String::new();
    match rng.below(10) {
        // One long unbroken run of lower-case letters: few units, so heads sized to the query grow.
        0 => {
            let n = 1 + rng.below(700);
            s.extend(std::iter::repeat_n(rng.pick(&['a', 'b', 'q']), n));
            if rng.chance(50) {
                s.push_str(&word(rng));
            }
        }
        // A long Han run.
        1 => {
            for _ in 0..1 + rng.below(400) {
                s.push(rng.pick(HAN));
            }
        }
        _ => {
            let most = if rng.chance(30) { 120 } else { 12 };
            let tokens = 1 + rng.below(most);
            for _ in 0..tokens {
                match rng.below(14) {
                    0..=3 => s.push_str(&word(rng)),
                    4..=6 => {
                        for _ in 0..1 + rng.below(4) {
                            s.push(rng.pick(HAN));
                        }
                    }
                    7 => s.push_str(if rng.chance(50) { "银行" } else { "音乐" }),
                    8 => s.push(rng.pick(SKIP)),
                    9 => s.push(rng.pick(OTHER)),
                    10 | 11 => s.push(rng.pick(SPACE)),
                    12 => s.push(rng.pick(FULL)),
                    _ => s.push_str(&rng.below(100_000).to_string()),
                }
            }
        }
    }
    s
}

/// Queries made from a name so that they often hit, or just miss, through every form: a literal piece,
/// initials or readings of the first `k` units, a mixed typed form, each also with its last character changed.
/// `k` is drawn near `around` as well, so that heads holding exactly as many units as Q has characters are met.
pub fn derived(rng: &mut Rng, name: &str, around: &[usize]) -> Vec<String> {
    let ix = IndexedName::new(name);
    let chars: Vec<char> = name.chars().collect();
    let mut out = Vec::new();
    if chars.is_empty() {
        return out;
    }
    // A literal piece.
    let a = rng.below(chars.len());
    let b = (a + 1 + rng.below(12)).min(chars.len());
    out.push(chars[a..b].iter().collect());
    let mut ks: Vec<usize> = vec![1 + rng.below(6), 1 + rng.below(40)];
    for &x in around {
        for d in [0usize, 1, 2] {
            ks.push(x + d);
            if x > d {
                ks.push(x - d);
            }
        }
    }
    for k in ks {
        // Initials or readings of the units in order; full readings or initials per Han run, whole words.
        let mut q = String::new();
        let mut units = 0;
        let mut full_run = rng.chance(50);
        let mut prev_han = false;
        for c in ix.chars.iter() {
            if units >= k {
                break;
            }
            match c.readings() {
                Some(r) => {
                    if !prev_han {
                        full_run = rng.chance(50);
                    }
                    let syl = r.syllables[rng.below(r.syllables.len())];
                    let syl = if rng.chance(20) { syl.replace('ü', "v") } else { syl.to_string() };
                    if full_run {
                        q.push_str(&syl);
                    } else {
                        q.push(syl.chars().next().unwrap());
                    }
                    units += 1;
                    prev_han = true;
                }
                None if c.is_word() => {
                    prev_han = false;
                    if c.word_start {
                        units += 1;
                    }
                    if rng.chance(70) || c.word_start {
                        q.extend(c.folded.iter());
                    }
                }
                None => {
                    prev_han = false;
                    if rng.chance(30) {
                        q.extend(c.folded.iter());
                    }
                }
            }
        }
        if !q.is_empty() {
            let mut changed: Vec<char> = q.chars().collect();
            out.push(q);
            let last = changed.len() - 1;
            changed[last] = rng.pick(&['z', 'a', '1', '甲']);
            out.push(changed.into_iter().collect());
        }
    }
    out
}

// ---- items and a name source --------------------------------------------------------------------------------

/// Items of one name each (text) or of several (files), ids from 1.
pub fn items_of(names: &[Vec<String>]) -> Vec<Item> {
    names
        .iter()
        .enumerate()
        .map(|(i, n)| Item { id: ItemId(i as u64 + 1), kind: if n.len() == 1 { Kind::Text } else { Kind::Files }, names: n.clone() })
        .collect()
}

/// Names held in memory, handed out in pieces of `piece` characters.
pub struct MemSource {
    pub names: HashMap<ItemId, Vec<String>>,
    pub piece: usize,
}

impl MemSource {
    pub fn new(items: &[Item], piece: usize) -> MemSource {
        MemSource { names: items.iter().map(|it| (it.id, it.names.clone())).collect(), piece }
    }
}

impl NameSource for MemSource {
    fn read(&mut self, id: ItemId, name: usize, piece: &mut dyn FnMut(&str) -> bool) -> bool {
        let Some(n) = self.names.get(&id).and_then(|v| v.get(name)) else { return false };
        let chars: Vec<char> = n.chars().collect();
        for chunk in chars.chunks(self.piece.max(1)) {
            let s: String = chunk.iter().collect();
            if !piece(&s) {
                break;
            }
        }
        true
    }
}
