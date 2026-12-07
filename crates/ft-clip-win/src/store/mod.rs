//! The store of the clipboard history on real files (plan 1.3): `history.log` and `blobs\` under
//! `<data folder>\clipboard\`. The decisions are the core's ([`ft_clip_core::store`]); this module runs them.
//!
//! - **A change** ([`Store::record`]): the core's steps, each written and flushed before the next: blob files
//!   under a temporary name and renamed (an image's thumbnail too), then the record appended. A step that fails
//!   undoes the change: a partial append is cut back to the length the log had and the blob files the change
//!   made are deleted, so the history and the files are as before and the outcome is `StoreFailed` (REQ-246).
//!   After the append, the kills the record calls for run first in, first out, each step flushed.
//! - **At start** ([`FileStore::open`]), before the store is handed out: one read of the log and one listing
//!   of `blobs\`; the log cut back to its clean end; the kills still owed; the sweep; thumbnails rebuilt where
//!   missing; a compaction when due. A new log gets a random sync mark. A log whose head cannot be read is set
//!   aside under another name and a new one started; a log that cannot be opened or read at all is left in
//!   place and set aside by the first write, as the launcher does with its files (REQ-247).
//! - **Reading** an item's content checks it: a large text against the digest of its addition, pixels against
//!   their checksum with [`PixelCheck`] (REQ-243). A damaged body is reported as [`Unavailable`] and never
//!   confirms a copy. A text found so is then removed through `History::text_damaged`, which kills its records
//!   and blob like a delete; an image found so stays and is refused (REQ-243).
//! - **The disk readout** ([`FileStore::disk_bytes`]) counts the current history only (REQ-298, REQ-247).
//! - **Compaction** writes the core's compacted log under a temporary name and renames it over the old one.

mod disk;
mod thumb;

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use ft_clip_core::content::{Content, FilesBody, ImageBody, PathIdentity, TextBody};
use ft_clip_core::history::{Change, History, Store, StoreFailed};
use ft_clip_core::model::{ItemId, Kind, SourceId};
use ft_clip_core::settings::ClipSettings;
use ft_clip_core::store::blob::{
    image_from_file, pixel_file, pixel_file_len, text_from_blob, thumb_size, BlobKind, BlobName, Listed, PixelCheck, PixelHead,
    PIXEL_HEAD_LEN,
};
use ft_clip_core::store::compact::compact;
use ft_clip_core::store::frame::{LogHead, Sync};
use ft_clip_core::store::ledger::{change_steps, record_frame, Kill, Ledger, Span, Step, Where};
use ft_clip_core::store::load::{compaction_due, load, record_at, Damage, Loaded};
use ft_clip_core::store::record::{Body, Cause, Record, TextSummary};
use ft_common::placement::PointPx;
use ft_win_common::files::set_aside;

use crate::sys;
use disk::Disk;

pub use disk::label;
pub use thumb::{scaled, thumbnail};

/// The bytes a pixel file is read in.
const READ_CHUNK: usize = 64 * 1024;

/// How the store runs. [`Options::default`] is the program's.
pub struct Options {
    /// Flush every durable step to the disk. Only a test that stops the process at its steps turns it off: what
    /// a killed process leaves on the disk does not depend on it.
    pub flush: bool,
    /// Sees every durable step, and can make one fail. Tests only.
    #[doc(hidden)]
    pub probe: Option<Box<dyn Probe>>,
}

impl Default for Options {
    fn default() -> Options {
        Options { flush: true, probe: None }
    }
}

/// Watches the store's durable steps; for tests.
#[doc(hidden)]
pub trait Probe: Send {
    /// Asked as a step of this [`label`] begins: a fault makes it fail.
    fn fault(&mut self, _step: &'static str) -> Option<Fault> {
        None
    }
    /// Told when a step of this [`label`] is durable, before the next one begins.
    fn durable(&mut self, _step: &'static str) {}
    /// Told when the bytes a step wrote were flushed to the disk.
    fn flushed(&mut self) {}
}

/// An injected failure, as a full disk gives one.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The step fails before it writes anything.
    Fail,
    /// The step writes this many bytes, then fails.
    Partial(usize),
}

/// An item's kept content is missing or damaged, or the item is not held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unavailable;

/// What the start found and did; counts and paths only, never content (REQ-299).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OpenReport {
    /// Damage in the log (REQ-247).
    pub damage: Damage,
    /// Where a log whose head could not be read was moved.
    pub set_aside: Option<PathBuf>,
    /// The log in place could not be opened, read or set aside; the first write tries to set it aside again.
    pub log_unusable: bool,
    /// A step of the recovery failed; the kills left are tried again after the next change, and the whole
    /// recovery again at the next start.
    pub recovery_incomplete: bool,
    pub thumbs_rebuilt: u32,
    pub compacted: bool,
}

/// A store opened, and the history it holds.
pub struct Opened {
    pub store: FileStore,
    pub history: History,
    pub report: OpenReport,
}

pub struct FileStore {
    disk: Disk,
    /// The head of the log in use; `None` until one exists.
    head: Option<LogHead>,
    /// The file at `history.log` could not be used: set it aside before writing a new log there.
    aside: bool,
    ledger: Ledger,
    /// Kills owed, run first in, first out.
    queue: VecDeque<Kill>,
    /// The cause of the next removal, as the history gives it.
    cause: Option<Cause>,
    sources: BTreeMap<u32, String>,
    /// Images whose pixels are known to be missing or damaged (REQ-243).
    unavailable: BTreeSet<ItemId>,
    /// The history window's remembered position, the newest the log holds (REQ-257).
    state: Option<PointPx>,
}

/// `<data folder>\clipboard`.
pub fn clipboard_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("clipboard")
}

impl FileStore {
    /// Opens the store in `dir` with the program's options.
    pub fn open(dir: &Path, settings: ClipSettings) -> Opened {
        FileStore::open_with(dir, settings, Options::default())
    }

    /// Opens the store in `dir`: loads it and finishes every recovery step before returning, so nothing else can
    /// use the store before it is consistent. It always opens; what could not be done is in the report, and a
    /// store without a usable log fails its writes as `StoreFailed` until it can make one (REQ-246, REQ-247).
    pub fn open_with(dir: &Path, settings: ClipSettings, options: Options) -> Opened {
        let mut store = FileStore {
            disk: Disk::new(dir, options),
            head: None,
            aside: false,
            ledger: Ledger::new(),
            queue: VecDeque::new(),
            cause: None,
            sources: BTreeMap::new(),
            unavailable: BTreeSet::new(),
            state: None,
        };
        let mut report = OpenReport::default();
        store.disk.make_dirs();
        store.disk.remove_temp_log();

        let log = match store.disk.open_log() {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(_) => return store.unusable(settings, report),
        };
        let listing = store.disk.list_blobs();
        let mut loaded = None;
        if let Some(bytes) = log {
            match load(&bytes, &listing) {
                Ok(l) => loaded = Some((l, bytes.len() as u64)),
                Err(_) => {
                    // Nothing in it can be told from noise: keep it under another name, start a new log.
                    store.disk.close_log();
                    let path = store.disk.log_path();
                    let moved = set_aside(&path);
                    if moved == path {
                        return store.unusable(settings, report);
                    }
                    report.set_aside = Some(moved);
                }
            }
        }
        let (loaded, log_len) = match loaded {
            Some(l) => l,
            None => match store.create_log().map(|head| load(&head.encode(), &listing)) {
                Ok(Ok(l)) => (l, store.disk.log_len()),
                _ => return store.pending(settings, &listing, report),
            },
        };

        report.damage = loaded.damage;
        let history = loaded.history(settings);
        let thumbs = store.recover(loaded, log_len, &mut report);
        for id in thumbs {
            if store.rebuild_thumb(id).is_ok() {
                report.thumbs_rebuilt += 1;
            }
        }
        if store.queue.is_empty() && compaction_due(store.disk.log_len(), store.ledger.live_bytes(), true) {
            report.compacted = store.compact().is_ok();
        }
        Opened { store, history, report }
    }

    /// Recovery, in the core's order: the cut back to the clean end, the kills owed, the sweep. Returns the
    /// images whose thumbnail is to be rebuilt.
    fn recover(&mut self, loaded: Loaded, log_len: u64, report: &mut OpenReport) -> Vec<ItemId> {
        self.head = Some(loaded.head);
        if loaded.clean_end < log_len && self.disk.run(&Step::Cut { len: loaded.clean_end }).is_err() {
            report.recovery_incomplete = true;
        }
        self.queue.extend(loaded.kills);
        self.drain();
        report.recovery_incomplete |= !self.queue.is_empty();
        for name in loaded.sweep {
            report.recovery_incomplete |= self.disk.run(&Step::Delete { name }).is_err();
        }
        self.ledger = loaded.ledger;
        self.sources = loaded.sources;
        self.unavailable = loaded.unavailable;
        self.state = loaded.state;
        loaded.thumbs
    }

    /// A start with the file at `history.log` unusable: it stays where it is, and the first write sets it aside.
    fn unusable(mut self, settings: ClipSettings, mut report: OpenReport) -> Opened {
        self.disk.close_log();
        self.aside = true;
        report.log_unusable = true;
        let listing = self.disk.list_blobs();
        self.pending(settings, &listing, report)
    }

    /// A start without a log: an empty history whose ids stay clear of every blob file present, which the next
    /// start sweeps once a new log exists.
    fn pending(self, settings: ClipSettings, listing: &[Listed], report: OpenReport) -> Opened {
        let mut history = History::new(settings);
        let next = listing.iter().filter_map(|l| BlobName::parse(&l.name)).map(|n| n.id.0.saturating_add(1)).max().unwrap_or(1);
        history.reserve_ids(ItemId(next));
        Opened { store: self, history, report }
    }

    /// A new, empty log with a random sync mark, written under a temporary name and renamed into place.
    fn create_log(&mut self) -> io::Result<LogHead> {
        let head = LogHead { sync: random_sync()? };
        self.disk.replace_log(&head.encode())?;
        self.head = Some(head);
        Ok(head)
    }

    /// The head of the log in use, making the log first when there is none.
    fn ensure_log(&mut self) -> io::Result<LogHead> {
        if let Some(head) = self.head {
            return Ok(head);
        }
        if self.aside {
            let path = self.disk.log_path();
            if path.exists() && set_aside(&path) == path {
                return Err(io::Error::other("the unusable log could not be set aside"));
            }
            self.aside = false;
        }
        self.create_log()
    }

    /// Runs the kills owed, first in, first out. A kill whose step fails stays first, to be run again: every
    /// step can be repeated.
    fn drain(&mut self) {
        let Some(head) = self.head else { return };
        while let Some(kill) = self.queue.front() {
            for step in kill.steps(head.sync) {
                if self.disk.run(&step).is_err() {
                    return;
                }
            }
            self.queue.pop_front();
        }
    }

    /// Undoes a change whose step failed: the log cut back to `at`, the blob files it made deleted.
    fn undo(&mut self, at: u64, made: &[String]) {
        if self.disk.log_len() > at {
            let _ = self.disk.run(&Step::Cut { len: at });
        }
        for name in made.iter().rev() {
            let _ = self.disk.run(&Step::Delete { name: name.clone() });
        }
    }

    /// Appends one record that keeps no change, undoing a failed append.
    fn append(&mut self, record: &Record) -> Result<(), StoreFailed> {
        let head = self.ensure_log().map_err(|_| StoreFailed)?;
        let at = self.disk.log_len();
        let bytes = record_frame(head.sync, record).map_err(|_| StoreFailed)?;
        if self.disk.run(&Step::Append { at, bytes }).is_err() {
            self.undo(at, &[]);
            return Err(StoreFailed);
        }
        Ok(())
    }

    /// Compacts the log: the core's compacted log, under a temporary name, renamed over the old one. Refused
    /// while a kill is owed.
    fn compact(&mut self) -> io::Result<()> {
        if !self.queue.is_empty() {
            return Err(io::Error::other("a kill is owed"));
        }
        let old = self.head.ok_or_else(|| io::Error::other("no log"))?;
        let log = self.disk.read_log_all()?;
        let listing = self.disk.listing();
        let bytes = compact(&log, &listing, random_sync()?).map_err(|_| io::Error::other("compaction refused"))?;
        let loaded = load(&bytes, &listing).map_err(|_| io::Error::other("compacted log unreadable"))?;
        if let Err(e) = self.disk.replace_log(&bytes) {
            // The old log stays in use unless the rename went through.
            match self.disk.open_log() {
                Ok(now) if LogHead::decode(&now) == Ok(loaded.head) => {}
                Ok(now) if LogHead::decode(&now) == Ok(old) => return Err(e),
                _ => {
                    self.disk.close_log();
                    self.head = None;
                    self.aside = true;
                    return Err(e);
                }
            }
        }
        self.head = Some(loaded.head);
        self.ledger = loaded.ledger;
        Ok(())
    }

    /// After a change: the kills it called for, then a compaction when due.
    fn settle(&mut self) {
        self.drain();
        if self.queue.is_empty() && compaction_due(self.disk.log_len(), self.ledger.live_bytes(), false) {
            let _ = self.compact();
        }
    }

    /// Keeps the name of a source application (REQ-202).
    pub fn put_source(&mut self, id: SourceId, name: &str) -> Result<(), StoreFailed> {
        self.append(&Record::Source { id, name: name.to_string() })?;
        self.sources.insert(id.0, name.to_string());
        Ok(())
    }

    /// The history window's remembered position (REQ-257).
    pub fn remembered(&self) -> Option<PointPx> {
        self.state
    }

    /// Keeps the history window's remembered position (REQ-257); a compaction keeps the newest.
    pub fn remember(&mut self, at: PointPx) -> Result<(), StoreFailed> {
        self.append(&Record::State { at })?;
        self.state = Some(at);
        Ok(())
    }

    /// The newest name of each source id.
    pub fn sources(&self) -> &BTreeMap<u32, String> {
        &self.sources
    }

    /// What the current history occupies on disk: each held item's records and blob files (REQ-298). Data the
    /// start could not read, in the log or set aside beside it, is never counted (REQ-247).
    pub fn disk_bytes(&self) -> u64 {
        self.ledger.held_bytes(|name| self.disk.blob_len(name))
    }

    /// The bytes of the log's live item records, which a compaction keeps.
    pub fn live_bytes(&self) -> u64 {
        self.ledger.live_bytes()
    }

    pub fn log_len(&self) -> u64 {
        self.disk.log_len()
    }

    /// Kills waiting for a step that failed.
    pub fn kills_owed(&self) -> usize {
        self.queue.len()
    }

    /// Whether the store has a log to write to.
    pub fn writable(&self) -> bool {
        self.head.is_some() && self.disk.has_log()
    }

    /// An image whose pixels were found missing or damaged (REQ-243).
    pub fn is_unavailable(&self, id: ItemId) -> bool {
        self.unavailable.contains(&id)
    }

    /// The kind of a held item, from the ledger alone.
    pub fn kind(&self, id: ItemId) -> Option<Kind> {
        self.ledger.get(id).map(|l| match l.body {
            Where::InlineText | Where::TextBlob { .. } => Kind::Text,
            Where::Paths => Kind::Files,
            Where::Image { .. } => Kind::Image,
        })
    }

    /// Whether a text item's content is kept in a blob file of its own rather than in the log (1.3).
    pub fn text_in_blob(&self, id: ItemId) -> bool {
        self.ledger.get(id).is_some_and(|l| matches!(l.body, Where::TextBlob { .. }))
    }

    /// The row summary kept in a long text's addition (REQ-243): there whatever became of its blob. `None` for a
    /// text kept inline and for an addition written before summaries were kept.
    pub fn kept_summary(&self, id: ItemId) -> Option<TextSummary> {
        let l = self.ledger.get(id)?;
        if !matches!(l.body, Where::TextBlob { .. }) {
            return None;
        }
        match self.record_of(&l.add)? {
            Record::Add { body: Body::TextBlob { summary, .. }, .. } => summary,
            _ => None,
        }
    }

    /// An item's content, checked.
    pub fn content(&self, id: ItemId) -> Result<Content, Unavailable> {
        match self.ledger.get(id).ok_or(Unavailable)?.body {
            Where::InlineText | Where::TextBlob { .. } => self.text(id).map(Content::Text),
            Where::Paths => self.files(id).map(Content::Files),
            Where::Image { .. } => self.image(id).map(Content::Image),
        }
    }

    /// A text item's text: from its addition record, or from its blob when the blob has the length and the
    /// digest the addition gives.
    pub fn text(&self, id: ItemId) -> Result<TextBody, Unavailable> {
        let l = self.ledger.get(id).ok_or(Unavailable)?;
        let Some(Record::Add { hash, body, .. }) = self.record_of(&l.add) else { return Err(Unavailable) };
        match (l.body, body) {
            (Where::InlineText, Body::Text(t)) => Ok(t),
            (Where::TextBlob { units }, Body::TextBlob { .. }) => {
                let bytes = std::fs::read(self.disk.blob_path(&BlobName::new(id, BlobKind::Text).file_name())).map_err(|_| Unavailable)?;
                text_from_blob(&bytes, units, hash).ok_or(Unavailable)
            }
            _ => Err(Unavailable),
        }
    }

    /// A file item's paths, from its newest record that holds them.
    pub fn files(&self, id: ItemId) -> Result<FilesBody, Unavailable> {
        let l = self.ledger.get(id).ok_or(Unavailable)?;
        match l.paths {
            Some(span) => match self.record_of(&span) {
                Some(Record::Refresh { paths: Some(p), .. }) => Ok(p),
                _ => Err(Unavailable),
            },
            None => match self.record_of(&l.add) {
                Some(Record::Add { body: Body::Paths(p), .. }) => Ok(p),
                _ => Err(Unavailable),
            },
        }
    }

    /// An image item's pixels, valid: the file present, of its length, its head matching the item and its rows
    /// matching their checksum (REQ-243). For a take and a preview.
    pub fn image(&self, id: ItemId) -> Result<ImageBody, Unavailable> {
        let (width, height) = self.image_size(id)?;
        let bytes = std::fs::read(self.disk.blob_path(&BlobName::new(id, BlobKind::Pixels).file_name())).map_err(|_| Unavailable)?;
        image_from_file(BlobKind::Pixels, &bytes, id, width, height).ok_or(Unavailable)
    }

    /// Checks an image's pixel file as it streams, without holding the picture (REQ-243); remembers the answer.
    pub fn check_image(&mut self, id: ItemId) -> bool {
        let ok = self.image_size(id).is_ok_and(|(w, h)| self.pixels_match(id, w, h, |_, _| true));
        if ok {
            self.unavailable.remove(&id);
        } else if self.ledger.get(id).is_some() {
            self.unavailable.insert(id);
        }
        ok
    }

    /// Whether an image's pixel file is there with its length, a check that reads no pixels: what a row shows
    /// before the picture itself is read (REQ-243). A file found missing marks the image unavailable.
    pub fn pixels_present(&mut self, id: ItemId) -> bool {
        let Ok((width, height)) = self.image_size(id) else { return false };
        let name = BlobName::new(id, BlobKind::Pixels).file_name();
        let ok = !self.unavailable.contains(&id)
            && std::fs::metadata(self.disk.blob_path(&name)).is_ok_and(|m| m.len() == pixel_file_len(width, height));
        if !ok {
            self.unavailable.insert(id);
        }
        ok
    }

    /// An image item's thumbnail; rebuilt from its pixels when its file is missing or damaged.
    pub fn thumbnail(&mut self, id: ItemId) -> Result<ImageBody, Unavailable> {
        let (width, height) = self.image_size(id)?;
        let (tw, th) = thumb_size(width, height);
        let name = BlobName::new(id, BlobKind::Thumb).file_name();
        if let Some(t) = std::fs::read(self.disk.blob_path(&name)).ok().and_then(|b| image_from_file(BlobKind::Thumb, &b, id, tw, th)) {
            return Ok(t);
        }
        self.rebuild_thumb(id)
    }

    /// Builds an image's thumbnail from its pixels and keeps it; an image whose pixels are not valid is marked
    /// unavailable. The thumbnail is returned even when it could not be written.
    fn rebuild_thumb(&mut self, id: ItemId) -> Result<ImageBody, Unavailable> {
        let image = match self.image(id) {
            Ok(i) => i,
            Err(e) => {
                self.unavailable.insert(id);
                return Err(e);
            }
        };
        let thumb = thumbnail(&image);
        let name = BlobName::new(id, BlobKind::Thumb);
        let write = Step::Write { name: name.temp().file_name(), parts: vec![Cow::Owned(pixel_file(BlobKind::Thumb, id, &thumb))] };
        let rename = Step::Rename { from: name.temp().file_name(), to: name.file_name() };
        if self.disk.run(&write).is_err() || self.disk.run(&rename).is_err() {
            let _ = self.disk.run(&Step::Delete { name: name.temp().file_name() });
        }
        Ok(thumb)
    }

    /// Where an image item's pixel file is, with the picture's width and height: what the clipboard thread reads
    /// when a program asks for a taken image (plan 1.4, render on request). The file is checked as it is read.
    pub fn pixel_file(&self, id: ItemId) -> Result<(PathBuf, u32, u32), Unavailable> {
        let (width, height) = self.image_size(id)?;
        Ok((self.disk.blob_path(&BlobName::new(id, BlobKind::Pixels).file_name()), width, height))
    }

    fn image_size(&self, id: ItemId) -> Result<(u32, u32), Unavailable> {
        match self.ledger.get(id).map(|l| l.body) {
            Some(Where::Image { width, height }) => Ok((width, height)),
            _ => Err(Unavailable),
        }
    }

    /// Streams the rows of `id`'s pixel file through [`PixelCheck`], handing each piece to `each` with its offset
    /// in the rows; true when the head matches, every row is there, `each` accepted every piece and the
    /// checksum holds.
    fn pixels_match(&self, id: ItemId, width: u32, height: u32, mut each: impl FnMut(u64, &[u8]) -> bool) -> bool {
        let name = BlobName::new(id, BlobKind::Pixels).file_name();
        let Ok(mut f) = File::open(self.disk.blob_path(&name)) else { return false };
        let mut head = [0u8; PIXEL_HEAD_LEN];
        if f.read_exact(&mut head).is_err() {
            return false;
        }
        let Some(h) = PixelHead::decode(BlobKind::Pixels, &head) else { return false };
        if h.id != id || h.width != width || h.height != height || f.metadata().map(|m| m.len()).ok() != Some(h.file_len()) {
            return false;
        }
        let mut check = PixelCheck::new(h);
        let mut buf = vec![0u8; READ_CHUNK];
        let mut at = 0u64;
        loop {
            match f.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    check.update(&buf[..n]);
                    if !each(at, &buf[..n]) {
                        return false;
                    }
                    at += n as u64;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return false,
            }
        }
        check.matches()
    }

    /// The live record a span points at, read again from the log and checked.
    fn record_of(&self, span: &Span) -> Option<Record> {
        let head = self.head?;
        let bytes = self.disk.read_log(span.at, span.frame_len()).ok()?;
        record_at(&bytes, head, &Span { at: 0, ..*span })
    }
}

impl Store for FileStore {
    /// REQ-223, confirmed on the kept content after the digests matched. Content that cannot be read whole
    /// and intact never confirms, so a damaged image is not refreshed by a copy of its picture (REQ-230).
    fn holds(&self, id: ItemId, content: &Content) -> bool {
        let Some(l) = self.ledger.get(id) else { return false };
        match (l.body, content) {
            (Where::InlineText | Where::TextBlob { .. }, Content::Text(t)) => self.text(id).is_ok_and(|k| k.units() == t.units()),
            (Where::Paths, Content::Files(_)) => self.files(id).is_ok_and(|k| Content::Files(k).same_as(content, &FsPaths)),
            (Where::Image { width, height }, Content::Image(i)) => {
                let want = i.pixels();
                width == i.width()
                    && height == i.height()
                    && self.pixels_match(id, width, height, |at, piece| want.get(at as usize..at as usize + piece.len()) == Some(piece))
            }
            _ => false,
        }
    }

    fn record(&mut self, change: &Change, content: Option<&Content>) -> Result<(), StoreFailed> {
        let cause = self.cause.take().unwrap_or(Cause::Delete);
        let head = self.ensure_log().map_err(|_| StoreFailed)?;
        let at = self.disk.log_len();
        let (record, mut steps) = change_steps(head.sync, at, change, content, cause).map_err(|_| StoreFailed)?;
        if let (Record::Add { id, .. }, Some(Content::Image(image))) = (&record, content) {
            // The thumbnail is a blob file too: written and renamed before the addition is appended.
            let name = BlobName::new(*id, BlobKind::Thumb);
            let file = pixel_file(BlobKind::Thumb, *id, &thumbnail(image));
            let append = steps.len() - 1;
            steps.insert(append, Step::Rename { from: name.temp().file_name(), to: name.file_name() });
            steps.insert(append, Step::Write { name: name.temp().file_name(), parts: vec![Cow::Owned(file)] });
        }
        let mut made = Vec::new();
        for step in &steps {
            match step {
                Step::Write { name, .. } => made.push(name.clone()),
                Step::Rename { to, .. } => made.push(to.clone()),
                _ => {}
            }
            if self.disk.run(step).is_err() {
                self.undo(at, &made);
                return Err(StoreFailed);
            }
        }
        let kills = self.ledger.appended(at, self.disk.log_len() - at, &record);
        for id in record.removed() {
            self.unavailable.remove(id);
        }
        self.queue.extend(kills);
        self.settle();
        Ok(())
    }

    fn removal_cause(&mut self, cause: Cause) {
        self.cause = Some(cause);
    }
}

/// REQ-223 for two spellings of a path that differ only in letter case or separators: the same target when the
/// system resolves both to one file or folder, or when neither can be resolved.
struct FsPaths;

impl PathIdentity for FsPaths {
    fn same_target(&self, a: &str, b: &str) -> bool {
        match (sys::file_identity(Path::new(a)), sys::file_identity(Path::new(b))) {
            (Some(x), Some(y)) => x == y,
            (None, None) => true,
            _ => false,
        }
    }
}

/// A sync mark from the system's random source; never one whose bytes are all equal.
fn random_sync() -> io::Result<Sync> {
    loop {
        let mut bytes = [0u8; 8];
        sys::random(&mut bytes)?;
        if let Some(sync) = Sync::new(bytes) {
            return Ok(sync);
        }
    }
}
