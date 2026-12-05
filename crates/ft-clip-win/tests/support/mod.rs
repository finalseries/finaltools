//! What the store's tests share: a temporary folder each test makes and removes, a clipboard stand-in for the
//! core's capture pipeline, and readings of a store folder (zones by content, a scan for bytes, file sizes).
//! Nothing here touches the operator's data folder or the system clipboard.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use ft_clip_core::capture::{Clipboard, Decision, Shape};
use ft_clip_core::content::{Alpha, Content, FilePath, FilesBody, ImageBody, PathKind, TextBody, TextShape};
use ft_clip_core::history::{Change, History, Store, StoreFailed};
use ft_clip_core::model::{metered, ItemId, Kind, SourceId, Time};
use ft_clip_core::settings::ClipSettings;
use ft_clip_win::store::FileStore;

/// 2026-12-05 00:00 UTC. Every test runs its clock from here, so nothing expires unless a test says so.
pub const T0: Time = Time(1_796_428_800_000);

/// A folder under the system's temporary folder, removed when dropped.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(tag: &str) -> TempDir {
        static N: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let p = std::env::temp_dir().join(format!(
            "ft-clip-store-test-{}-{}-{}-{}",
            tag,
            std::process::id(),
            nanos,
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&p).expect("make the test folder");
        TempDir(p)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The clipboard during one copy, holding one content and no exclusion format.
pub struct FakeClip {
    pub content: Content,
    pub source: SourceId,
}

impl FakeClip {
    pub fn text(s: &str) -> FakeClip {
        FakeClip { content: text(s), source: SourceId(1) }
    }

    pub fn image(image: ImageBody) -> FakeClip {
        FakeClip { content: Content::Image(image), source: SourceId(1) }
    }

    pub fn files(paths: &[(&str, PathKind)]) -> FakeClip {
        FakeClip { content: files(paths), source: SourceId(1) }
    }

    pub fn from(content: &Content) -> FakeClip {
        FakeClip { content: content.clone(), source: SourceId(1) }
    }
}

impl Clipboard for FakeClip {
    fn has(&self, _: &str) -> bool {
        false
    }
    fn data(&self, _: &str) -> Option<Vec<u8>> {
        None
    }
    fn shape(&self) -> Shape {
        match &self.content {
            Content::Text(t) => Shape { text: Some(TextShape::of(t.units())), ..Shape::default() },
            Content::Image(i) => Shape { bitmap: Some((i.width(), i.height())), ..Shape::default() },
            Content::Files(f) => Shape { file_paths: f.paths().len() as u32, ..Shape::default() },
        }
    }
    fn read(&self, kind: Kind) -> Option<Content> {
        (self.content.kind() == kind).then(|| self.content.clone())
    }
    fn source(&self) -> SourceId {
        self.source
    }
}

pub fn text(s: &str) -> Content {
    Content::Text(TextBody::new(s.encode_utf16().collect()))
}

pub fn files(paths: &[(&str, PathKind)]) -> Content {
    Content::Files(FilesBody::new(paths.iter().map(|(p, k)| FilePath { path: p.to_string(), kind: *k }).collect()))
}

/// A picture whose bytes follow from `seed` and never repeat a 16-byte window of another seed's, alpha included.
pub fn picture(seed: u32, width: u32, height: u32) -> ImageBody {
    let mut x = 0x9E37_79B9u32 ^ seed.wrapping_mul(0x85EB_CA6B);
    let mut px = Vec::with_capacity(metered(width, height) as usize);
    for _ in 0..width * height * 4 {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        px.push((x >> 24) as u8);
    }
    ImageBody::new(width, height, px, Alpha::Declared).expect("a picture of its own size")
}

/// A label for content, for comparing zones: the text itself, the picture's size and a digest of its bytes,
/// or the paths with their kinds in order.
pub fn label(c: &Content) -> String {
    match c {
        Content::Text(t) => String::from_utf16_lossy(t.units()),
        Content::Image(i) => format!("image {}x{} {:016x}", i.width(), i.height(), c.hash().0),
        Content::Files(f) => {
            let parts: Vec<String> = f.paths().iter().map(|p| format!("{}={:?}", p.path, p.kind)).collect();
            format!("files [{}]", parts.join(", "))
        }
    }
}

/// A store that keeps nothing, for reading zones without changing them.
pub struct Untouched;

impl Store for Untouched {
    fn holds(&self, _: ItemId, _: &Content) -> bool {
        false
    }
    fn record(&mut self, _: &Change, _: Option<&Content>) -> Result<(), StoreFailed> {
        Ok(())
    }
}

/// The zones of a history by label, each item's content read back through the store; an item whose content
/// cannot be read is `<unavailable>`.
pub fn zones(h: &mut History, store: &FileStore) -> (Vec<String>, Vec<String>) {
    let v = h.at(T0, &mut Untouched);
    let read = |id: ItemId| store.content(id).map(|c| label(&c)).unwrap_or_else(|_| "<unavailable>".to_string());
    (v.pinned().map(|e| read(e.id())).collect(), v.normal().map(|e| read(e.id())).collect())
}

/// Copies one content into the history at `now`.
pub fn copy(h: &mut History, store: &mut FileStore, content: &Content, now: Time) -> Decision {
    h.collect(&FakeClip::from(content), now, store)
}

/// Every file under `dir` by path relative to it, with its bytes.
pub fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(root, &p, out);
        } else if let Ok(b) = fs::read(&p) {
            out.insert(p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"), b);
        }
    }
}

/// The sum of the lengths of every file under `dir`.
pub fn bytes_on_disk(dir: &Path) -> u64 {
    snapshot(dir).values().map(|b| b.len() as u64).sum()
}

/// The files under `dir` that hold `needle`.
pub fn files_holding(dir: &Path, needle: &[u8]) -> Vec<String> {
    snapshot(dir).into_iter().filter(|(_, b)| contains(b, needle)).map(|(n, _)| n).collect()
}

/// Where a text can be found under `dir`, as UTF-8 or as UTF-16LE.
pub fn text_found(dir: &Path, s: &str) -> Vec<String> {
    let utf16: Vec<u8> = s.encode_utf16().flat_map(u16::to_le_bytes).collect();
    snapshot(dir).into_iter().filter(|(_, b)| contains(b, s.as_bytes()) || contains(b, &utf16)).map(|(n, _)| n).collect()
}

/// A 32-byte window from the middle of a picture's rows: no other picture of [`picture`] holds it.
pub fn pixel_window(i: &ImageBody) -> Vec<u8> {
    let mid = i.pixels().len() / 2;
    i.pixels()[mid..mid + 32].to_vec()
}

pub fn contains(hay: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

/// Settings with a normal zone of `max_items`.
pub fn settings(max_items: u32) -> ClipSettings {
    ClipSettings { max_items, ..ClipSettings::default() }
}

/// A probe the test keeps a handle to: it records every durable step and fails the `nth` step of one label.
#[derive(Clone, Default)]
pub struct Watch(pub std::sync::Arc<std::sync::Mutex<Watched>>);

#[derive(Default)]
pub struct Watched {
    pub trace: Vec<&'static str>,
    seen: BTreeMap<&'static str, usize>,
    fail: Option<(&'static str, usize, ft_clip_win::store::Fault)>,
}

impl Watch {
    /// Fails the `nth` (from 0) step of `label` begun from now on.
    pub fn fail(&self, label: &'static str, nth: usize, fault: ft_clip_win::store::Fault) {
        let mut w = self.0.lock().unwrap();
        w.seen.clear();
        w.fail = Some((label, nth, fault));
    }

    pub fn clear(&self) {
        let mut w = self.0.lock().unwrap();
        w.fail = None;
        w.trace.clear();
        w.seen.clear();
    }

    pub fn trace(&self) -> Vec<&'static str> {
        self.0.lock().unwrap().trace.clone()
    }

    pub fn options(&self, flush: bool) -> ft_clip_win::store::Options {
        ft_clip_win::store::Options { flush, probe: Some(Box::new(self.clone())) }
    }
}

impl ft_clip_win::store::Probe for Watch {
    fn fault(&mut self, step: &'static str) -> Option<ft_clip_win::store::Fault> {
        let mut w = self.0.lock().unwrap();
        let n = *w.seen.entry(step).and_modify(|n| *n += 1).or_insert(0);
        match w.fail {
            Some((label, nth, fault)) if label == step && nth == n => {
                w.fail = None;
                Some(fault)
            }
            _ => None,
        }
    }

    fn durable(&mut self, step: &'static str) {
        self.0.lock().unwrap().trace.push(step);
    }

    fn flushed(&mut self) {
        self.0.lock().unwrap().trace.push(FLUSH);
    }
}

/// The entry a [`Watch`] makes for an OS flush.
pub const FLUSH: &str = "flush";

/// The ids of every item of the history at [`T0`], pinned then normal.
pub fn held_ids(h: &mut History) -> Vec<ItemId> {
    let v = h.at(T0, &mut Untouched);
    v.pinned().chain(v.normal()).map(|e| e.id()).collect()
}

/// REQ-298 read from the folder: for each of `ids`, the whole frames of its live addition and of its newest live
/// refresh with paths in `history.log`, and every finished file of `blobs\` named for it. Nothing else in the
/// folder counts.
pub fn history_bytes(dir: &Path, ids: &[ItemId]) -> u64 {
    use ft_clip_core::store::blob::BlobName;
    use ft_clip_core::store::frame::{LogHead, Scanned, Scanner, HEADER_LEN, TRAILER_LEN};
    use ft_clip_core::store::record::Record;
    let log = fs::read(dir.join("history.log")).unwrap_or_default();
    let mut add: BTreeMap<u64, u64> = BTreeMap::new();
    let mut paths: BTreeMap<u64, u64> = BTreeMap::new();
    if let Ok(head) = LogHead::decode(&log) {
        for s in Scanner::new(&log, head) {
            let Scanned::Live { header, payload, .. } = s else { continue };
            let frame = (HEADER_LEN + TRAILER_LEN) as u64 + u64::from(header.len);
            match Record::decode(header.kind, header.id, payload) {
                Ok(Record::Add { id, .. }) => {
                    add.insert(id.0, frame);
                }
                Ok(Record::Refresh { id, paths: Some(_), .. }) => {
                    paths.insert(id.0, frame);
                }
                _ => {}
            }
        }
    }
    let blobs: u64 = fs::read_dir(dir.join("blobs"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = BlobName::parse(&e.file_name().to_string_lossy())?;
            (!name.temp && ids.contains(&name.id)).then(|| e.metadata().map(|m| m.len()).unwrap_or(0))
        })
        .sum();
    ids.iter().map(|id| add.get(&id.0).copied().unwrap_or(0) + paths.get(&id.0).copied().unwrap_or(0)).sum::<u64>() + blobs
}
