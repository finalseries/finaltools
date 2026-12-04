//! Shared by the vector tests: the spec's tables read from the spec itself, a clipboard and a store held in
//! memory, and a harness that drives the history the way the engine will.
#![allow(dead_code)]

use std::cell::Cell;
use std::collections::{HashMap, HashSet};

use ft_clip_core::capture::{Clipboard, Decision, Shape};
use ft_clip_core::content::{Alpha, Content, FilePath, FilesBody, ImageBody, Lexical, PathKind, TextBody, TextShape};
use ft_clip_core::history::{Change, Clear, History, Op, Readouts, Refusal, Store, StoreFailed, Written};
use ft_clip_core::model::{Entry, ItemId, Kind, SourceId, Time};
use ft_clip_core::settings::ClipSettings;

pub const SPEC: &str = include_str!("../../../../specs/02-clipboard.md");

// ---- the spec's text ----------------------------------------------------------------------------------------

/// The cells of the table row whose first cell is `id`. Fails unless exactly one such row exists.
pub fn row(id: &str) -> Vec<&'static str> {
    let rows: Vec<Vec<&str>> = SPEC.lines().filter(|l| l.starts_with('|')).map(cells).filter(|c| c[0] == id).collect();
    assert_eq!(rows.len(), 1, "rows of {id} in the spec");
    rows.into_iter().next().unwrap()
}

fn cells(line: &str) -> Vec<&str> {
    let t = line.trim().trim_start_matches('|').trim_end_matches('|');
    t.split('|').map(str::trim).collect()
}

/// The paragraph that starts with `id`.
pub fn paragraph(id: &str) -> &'static str {
    let start = SPEC.find(&format!("\n{id}（")).unwrap_or_else(|| panic!("no paragraph {id}"));
    SPEC[start + 1..].lines().next().unwrap()
}

/// Every id `<group>-<two digits>` the spec names, sorted, once each.
pub fn spec_ids(group: &str) -> Vec<String> {
    let pat = format!("{group}-");
    let mut ids: Vec<String> = SPEC
        .match_indices(&pat)
        .filter_map(|(i, _)| {
            let digits = &SPEC[i + pat.len()..];
            let n: String = digits.chars().take_while(char::is_ascii_digit).collect();
            (n.len() == 2).then(|| format!("{pat}{n}"))
        })
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

/// The contents of every code span of a cell, in order.
pub fn code_spans(cell: &str) -> Vec<String> {
    cell.split('`').skip(1).step_by(2).map(str::to_string).collect()
}

/// The first number of a cell, with its thousands separators.
pub fn first_number(cell: &str) -> u64 {
    let start = cell.find(|c: char| c.is_ascii_digit()).unwrap_or_else(|| panic!("no number in {cell}"));
    let n: String = cell[start..].chars().take_while(|c| c.is_ascii_digit() || *c == ',').filter(char::is_ascii_digit).collect();
    n.parse().unwrap()
}

/// `宽 × 高` in a cell.
pub fn dims(cell: &str) -> (u32, u32) {
    let at = cell.find('×').unwrap_or_else(|| panic!("no size in {cell}"));
    (first_number(&cell[..at]) as u32, first_number(&cell[at..]) as u32)
}

/// The items a zone cell lists, from front to back. A cell reads `空`, `不变…` (the same as before), or a
/// list separated by `、` whose items are code spans or bare labels, the first after a lead-in such as
/// `两次之后都只有`. Anything after `（`, `；` or `，` is a remark.
pub fn zone_cell(cell: &str, before: &[String]) -> Vec<String> {
    let cut = cell.find(['（', '；', '，']).map_or(cell, |i| &cell[..i]).trim();
    if cut == "空" {
        Vec::new()
    } else if cut.starts_with("不变") {
        before.to_vec()
    } else {
        cut.split('、')
            .map(|p| match code_spans(p).pop() {
                Some(span) => span,
                None => p.rsplit(' ').next().unwrap().to_string(),
            })
            .collect()
    }
}

/// A sequence table's expected zones at step `id`, given the zones of the step before.
pub fn zones_at(id: &str, before: &(Vec<String>, Vec<String>)) -> (Vec<String>, Vec<String>) {
    let c = row(id);
    (zone_cell(c[2], &before.0), zone_cell(c[3], &before.1))
}

// ---- a clipboard in memory ----------------------------------------------------------------------------------

/// One copy: registered formats with their data, and contents of the three kinds. Counts every read past the
/// format names.
#[derive(Clone, Default)]
pub struct FakeClip {
    formats: Vec<(String, Option<Vec<u8>>)>,
    text: Option<TextBody>,
    image: Option<ImageBody>,
    files: Option<FilesBody>,
    /// A standard bitmap with no readable content behind it.
    bitmap_only: Option<(u32, u32)>,
    unreadable: bool,
    source: Option<SourceId>,
    pub reads: Cell<u32>,
}

impl FakeClip {
    pub fn new() -> FakeClip {
        FakeClip::default()
    }
    pub fn text(mut self, s: &str) -> FakeClip {
        self.text = Some(TextBody::new(s.encode_utf16().collect()));
        self
    }
    pub fn units(mut self, u: Vec<u16>) -> FakeClip {
        self.text = Some(TextBody::new(u));
        self
    }
    pub fn image(mut self, i: ImageBody) -> FakeClip {
        self.image = Some(i);
        self
    }
    pub fn bitmap(mut self, w: u32, h: u32) -> FakeClip {
        self.bitmap_only = Some((w, h));
        self
    }
    pub fn files(mut self, paths: &[(&str, PathKind)]) -> FakeClip {
        self.files = Some(files(paths));
        self
    }
    /// A registered format; `data` is what reading it gives.
    pub fn format(mut self, name: &str, data: Option<Vec<u8>>) -> FakeClip {
        self.formats.push((name.to_string(), data));
        self
    }
    pub fn named(self, name: &str) -> FakeClip {
        self.format(name, Some(b"data".to_vec()))
    }
    pub fn source(mut self, s: SourceId) -> FakeClip {
        self.source = Some(s);
        self
    }
    /// The content cannot be read (REQ-204).
    pub fn unreadable(mut self) -> FakeClip {
        self.unreadable = true;
        self
    }

    fn count(&self) {
        self.reads.set(self.reads.get() + 1);
    }
}

impl Clipboard for FakeClip {
    fn has(&self, name: &str) -> bool {
        self.formats.iter().any(|(n, _)| n == name)
    }
    fn data(&self, name: &str) -> Option<Vec<u8>> {
        self.formats.iter().find(|(n, _)| n == name).and_then(|(_, d)| d.clone())
    }
    fn shape(&self) -> Shape {
        self.count();
        Shape {
            file_paths: self.files.as_ref().map_or(0, |f| f.paths().len() as u32),
            bitmap: self.image.as_ref().map(|i| (i.width(), i.height())).or(self.bitmap_only),
            text: self.text.as_ref().map(|t| TextShape::of(t.units())),
        }
    }
    fn read(&self, kind: Kind) -> Option<Content> {
        self.count();
        if self.unreadable {
            return None;
        }
        match kind {
            Kind::Text => self.text.clone().map(Content::Text),
            Kind::Image => self.image.clone().map(Content::Image),
            Kind::Files => self.files.clone().map(Content::Files),
        }
    }
    fn source(&self) -> SourceId {
        self.count();
        self.source.unwrap_or(SourceId(1))
    }
}

pub fn files(paths: &[(&str, PathKind)]) -> FilesBody {
    FilesBody::new(paths.iter().map(|(p, k)| FilePath { path: p.to_string(), kind: *k }).collect())
}

/// A `w` × `h` picture with alpha, every byte depending on `seed`.
pub fn picture(seed: u8, w: u32, h: u32) -> ImageBody {
    let px: Vec<u8> = (0..(w * h * 4) as usize).map(|i| (i as u8).wrapping_mul(31) ^ seed).collect();
    ImageBody::new(w, h, px, Alpha::Declared).unwrap()
}

// ---- a store in memory --------------------------------------------------------------------------------------

#[derive(Clone, Default)]
pub struct MemStore {
    pub bodies: HashMap<ItemId, Content>,
    pub log: Vec<Change>,
    pub fail: bool,
    /// Items whose kept content no longer reads back (REQ-243).
    pub damaged: HashSet<ItemId>,
}

impl Store for MemStore {
    fn holds(&self, id: ItemId, content: &Content) -> bool {
        !self.damaged.contains(&id) && self.bodies.get(&id).is_some_and(|b| b.same_as(content, &Lexical))
    }

    fn record(&mut self, change: &Change, content: Option<&Content>) -> Result<(), StoreFailed> {
        if self.fail {
            return Err(StoreFailed);
        }
        self.log.push(change.clone());
        if let (Some(c), Op::Add { id, .. } | Op::Refresh { id, .. }) = (content, &change.op) {
            self.bodies.insert(*id, c.clone());
        }
        for id in &change.removed {
            self.bodies.remove(id);
        }
        Ok(())
    }
}

impl MemStore {
    pub fn text_of(&self, id: ItemId) -> String {
        match &self.bodies[&id] {
            Content::Text(t) => String::from_utf16(t.units()).unwrap(),
            _ => panic!("not a text item"),
        }
    }
    pub fn paths_of(&self, id: ItemId) -> Vec<(String, PathKind)> {
        match &self.bodies[&id] {
            Content::Files(f) => f.paths().iter().map(|p| (p.path.clone(), p.kind)).collect(),
            _ => panic!("not a file item"),
        }
    }
    pub fn pixels_of(&self, id: ItemId) -> Vec<u8> {
        match &self.bodies[&id] {
            Content::Image(i) => i.pixels().to_vec(),
            _ => panic!("not an image item"),
        }
    }
}

// ---- the harness --------------------------------------------------------------------------------------------

/// An instant in 2027; the vectors' `t`.
pub const T0: Time = Time(1_800_000_000_000);
pub const MINUTE: i64 = 60_000;

/// A history, its store, a clock, and a label for each item.
pub struct H {
    pub h: History,
    pub store: MemStore,
    pub now: Time,
    pub labels: HashMap<ItemId, String>,
}

impl H {
    pub fn new() -> H {
        H::with(ClipSettings::default())
    }

    pub fn with(settings: ClipSettings) -> H {
        H { h: History::new(settings), store: MemStore::default(), now: T0, labels: HashMap::new() }
    }

    /// Default settings changed by `f`.
    pub fn set_up(f: impl FnOnce(&mut ClipSettings)) -> H {
        let mut s = ClipSettings::default();
        f(&mut s);
        H::with(s)
    }

    pub fn at(&mut self, t: Time) -> &mut H {
        self.now = t;
        self
    }

    /// One copy; a new item gets `label`.
    pub fn copy(&mut self, label: &str, clip: &FakeClip) -> Decision {
        let d = self.h.collect(clip, self.now, &mut self.store);
        if let Decision::Added(id) = d {
            self.labels.insert(id, label.to_string());
        }
        d
    }

    /// A copy of plain text: the label, with `↵` standing for a line feed.
    pub fn copy_text(&mut self, label: &str) -> Decision {
        let clip = FakeClip::new().text(&label.replace('↵', "\n"));
        self.copy(label, &clip)
    }

    pub fn copy_image(&mut self, label: &str, i: ImageBody) -> Decision {
        self.copy(label, &FakeClip::new().image(i))
    }

    pub fn copy_files(&mut self, label: &str, paths: &[(&str, PathKind)]) -> Decision {
        self.copy(label, &FakeClip::new().files(paths))
    }

    pub fn id(&self, label: &str) -> ItemId {
        *self.labels.iter().find(|(_, l)| *l == label).unwrap_or_else(|| panic!("no item {label}")).0
    }

    pub fn pin(&mut self, label: &str) -> Result<(), Refusal> {
        let id = self.id(label);
        self.h.pin(id, self.now, &mut self.store)
    }

    pub fn unpin(&mut self, label: &str) -> Result<(), Refusal> {
        let id = self.id(label);
        self.h.unpin(id, self.now, &mut self.store)
    }

    pub fn delete(&mut self, label: &str) -> Result<(), Refusal> {
        let id = self.id(label);
        self.h.delete(id, self.now, &mut self.store)
    }

    pub fn clear(&mut self, kind: Option<Kind>, pinned_too: bool) -> Result<usize, Refusal> {
        self.h.clear(Clear { kind, pinned_too }, self.now, &mut self.store)
    }

    /// A take whose write succeeds.
    pub fn take(&mut self, label: &str) -> Result<Written, Refusal> {
        self.take_with(label, Ok(Written { skipped_paths: 0 }))
    }

    pub fn take_with(&mut self, label: &str, outcome: Result<Written, Refusal>) -> Result<Written, Refusal> {
        let id = self.id(label);
        self.h.take(id, self.now, &mut self.store, |_| outcome)
    }

    pub fn settings(&mut self, f: impl FnOnce(&mut ClipSettings)) -> Result<(), Refusal> {
        let mut s = *self.h.settings();
        f(&mut s);
        self.h.set_settings(s, self.now, &mut self.store)
    }

    /// Both zones as the user sees them now, by label.
    pub fn zones(&mut self) -> (Vec<String>, Vec<String>) {
        let v = self.h.at(self.now, &mut self.store);
        let label = |e: &Entry| self.labels[&e.id()].clone();
        (v.pinned().map(label).collect(), v.normal().map(label).collect())
    }

    pub fn normal(&mut self) -> Vec<String> {
        self.zones().1
    }

    pub fn entry(&mut self, label: &str) -> Option<Entry> {
        let id = self.id(label);
        self.h.at(self.now, &mut self.store).entry(id).cloned()
    }

    pub fn readouts(&mut self) -> Readouts {
        self.h.at(self.now, &mut self.store).readouts(0)
    }

    /// The program restarted: the history rebuilt from what the store kept.
    pub fn restart(&self) -> H {
        H {
            h: History::replay(*self.h.settings(), &self.store.log),
            store: self.store.clone(),
            now: self.now,
            labels: self.labels.clone(),
        }
    }
}

pub fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}
