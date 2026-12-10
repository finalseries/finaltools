//! The engine thread `clip-engine` (plan 1.4): it owns the history ([`History`]) and its store ([`FileStore`]),
//! decides every copy the clipboard thread admits (REQ-214 ⑤ and ⑥), and runs takes, pins, deletes, clears and
//! settings changes in the order they arrive. Callers talk to it through [`Engine`]; every call is answered on
//! the engine thread, so the history is never shared.
//!
//! - **Start**: the store is opened and recovered before the clipboard thread starts (plan 1.3), and the
//!   clipboard thread takes the current sequence number as handled, so what is on the clipboard at start is not
//!   collected (REQ-205).
//! - **A copy**: the paths of a file list get their kinds here, within [`crate::paths::KIND_DEADLINE`]
//!   (REQ-216); the source application is looked up here (REQ-202); then the history decides.
//! - **A take** (REQ-279 to REQ-286): the item is checked (REQ-243, REQ-245), its content prepared, the clipboard
//!   thread writes it, and only a written take refreshes the item (REQ-229). The engine does not send the paste
//!   itself: [`TakeReply::paste`] tells the caller whether one may follow (phase 6 sends it).
//! - **Expiry** (REQ-233, REQ-234): one timer for the earliest expiry, re-armed after every message and on
//!   [`Engine::clock_changed`]; no periodic wake-up.
//! - **A taken image and its removal** (REQ-291): before the pixel file of the image that is on the clipboard as
//!   a delayed format is removed, the clipboard thread renders it, so removing the item does not change the
//!   clipboard.

use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ft_clip_core::capture::{Clipboard, Decision, Shape};
use ft_clip_core::content::{Content, FilePath, FilesBody, ImageBody, TextShape};
use ft_clip_core::history::{file_take, Change, Clear, History, Readouts, Refusal, Store, StoreFailed, Written};
use ft_clip_core::model::{Entry, ItemId, Kind, SourceId, Time};
use ft_clip_core::content::PathKind;
use ft_clip_core::search::names::{char_count, files_row, search_names, shown, text_row, RowText};
use ft_clip_core::session::layout::fit;
use ft_clip_core::settings::{ClipSettings, TakeMode};
use ft_clip_core::store::record::Cause;
use ft_common::placement::PointPx;
use ft_win_common::util::log;

use crate::io::{Captured, FromIo, IoHooks, Origin, Purpose, RenderSource, WriteContent};
pub use crate::io::{attempt_at, UpdateOutcome, WriteOutcome, READ_DEADLINE_MS, WRITE_DEADLINE_MS};
use crate::io::Io;
use crate::paths::{self, KIND_DEADLINE};
use crate::source::{self, Names, FINALTOOLS};
use crate::store::{clipboard_dir, scaled, FileStore, OpenReport, Options};
use crate::tap::Tap;

/// The wall clock the history's times come from.
pub trait Clock: Send {
    fn now(&self) -> Time;
}

/// The system's clock.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Time {
        Time(SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0))
    }
}

/// How the engine starts.
pub struct EngineOptions {
    pub settings: ClipSettings,
    pub store: Options,
    pub clock: Box<dyn Clock>,
    /// Test switches of the clipboard thread.
    #[doc(hidden)]
    pub io: IoHooks,
    /// What 03 may bring in (03's REQ-325): the clipboard thread fills it. `None` leaves the clipboard thread as it
    /// was before.
    pub tap: Option<Arc<Tap>>,
}

impl Default for EngineOptions {
    fn default() -> EngineOptions {
        EngineOptions {
            settings: ClipSettings::default(),
            store: Options::default(),
            clock: Box::new(SystemClock),
            io: IoHooks::default(),
            tap: None,
        }
    }
}

/// What the engine reports, in order, to every subscriber.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// One update of the system clipboard was handled.
    Update { seq: u32, outcome: UpdateOutcome },
    /// The clipboard listener was registered again after a session or power message (WIN-209).
    Reregistered { changed: bool },
    /// The history changed: an addition, a refresh, a pin, an unpin or a removal.
    Changed,
}

/// The answer to a take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TakeReply {
    pub result: Result<Written, Refusal>,
    /// The take was written in paste mode: the caller may now send the paste (REQ-280). Never after a refusal,
    /// so no paste follows a take that could not be written (REQ-286).
    pub paste: bool,
    /// What the clipboard thread reported for the write, when one was made.
    pub write: Option<WriteOutcome>,
}

/// What a row shows of an item that is not shown as a hit's fragment (REQ-259 to REQ-262).
#[derive(Clone)]
pub enum RowSummary {
    /// The summary of REQ-260.
    Text(RowText),
    /// The thumbnail (REQ-261).
    Image(ImageBody),
    /// The first path's name and what it was (REQ-262); the counts come from the item's measure.
    Files { name: RowText, first: PathKind, paths: usize },
    /// The content cannot be read: a damaged text, or an image whose pixel file is missing (REQ-243).
    Unavailable,
}

/// What the preview pane shows of an item (REQ-263).
#[derive(Clone)]
pub enum Preview {
    /// The whole text as it is shown (REQ-260's seven line breaks kept as breaks), and its length in code points.
    Text { text: String, chars: u64 },
    /// The picture scaled to the pane, and its own size.
    Image { shown: ImageBody, width: u32, height: u32 },
    /// Every path, what it was when copied, and whether it exists now (REQ-245).
    Files(Vec<(FilePath, bool)>),
    /// An image whose pixels are missing or damaged; it stays in the history (REQ-243).
    Unavailable,
    /// A text whose kept content was found unreadable. The engine has removed it as a delete would (REQ-243);
    /// the user is to be told that its content is damaged.
    Damaged,
}

/// The history as the user sees it at one instant (REQ-227, REQ-234, REQ-298).
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub pinned: Vec<Entry>,
    pub normal: Vec<Entry>,
    pub readouts: Readouts,
}

type Call = Box<dyn FnOnce(&mut Core) + Send>;

enum Msg {
    Io(FromIo),
    Call(Call),
    Stop,
}

/// The handle of the engine thread. Dropping it stops both threads.
pub struct Engine {
    tx: Sender<Msg>,
    thread: Option<JoinHandle<()>>,
    report: OpenReport,
}

impl Engine {
    /// Opens the store under `<data_dir>\clipboard\` (recovering it first), then starts the clipboard thread and
    /// the engine thread.
    pub fn start(data_dir: &Path, options: EngineOptions) -> Result<Engine, String> {
        let EngineOptions { settings, store, clock, io: hooks, tap } = options;
        settings.check().map_err(|s| format!("setting out of range: {s:?}"))?;
        let opened = FileStore::open_with(&clipboard_dir(data_dir), settings, store);
        let report = opened.report.clone();
        log(&format!(
            "clip-engine: store opened; {} torn and {} malformed records, {} items dropped, set aside: {}, recovery incomplete: {}",
            report.damage.torn,
            report.damage.malformed,
            report.damage.dropped,
            report.set_aside.is_some(),
            report.recovery_incomplete
        ));
        let (tx, rx) = mpsc::channel();
        let sink = tx.clone();
        let io = Io::start(settings, Box::new(move |m| drop(sink.send(Msg::Io(m)))), hooks, tap)?;
        let sources = opened.store.sources().iter().map(|(id, name)| (name.clone(), SourceId(*id))).collect();
        let core = Core {
            history: opened.history,
            store: opened.store,
            io,
            clock,
            subscribers: Vec::new(),
            sources,
            names: Names::default(),
            changed: false,
            windows: Vec::new(),
            summaries: HashMap::new(),
        };
        let thread = std::thread::Builder::new()
            .name("clip-engine".into())
            .spawn(move || core.run(rx))
            .map_err(|e| format!("clip-engine thread: {e}"))?;
        Ok(Engine { tx, thread: Some(thread), report })
    }

    /// What the store found and did when it opened.
    pub fn open_report(&self) -> &OpenReport {
        &self.report
    }

    /// Runs `f` on the engine thread and waits for its answer; `None` when the engine has stopped.
    fn call<R: Send + 'static>(&self, f: impl FnOnce(&mut Core) -> R + Send + 'static) -> Option<R> {
        let (tx, rx) = mpsc::sync_channel(1);
        let call: Call = Box::new(move |core| drop(tx.send(f(core))));
        self.tx.send(Msg::Call(call)).ok()?;
        rx.recv().ok()
    }

    /// Every event from now on.
    pub fn subscribe(&self) -> Receiver<Event> {
        let (tx, rx) = mpsc::channel();
        let _ = self.call(move |core| core.subscribers.push(tx));
        rx
    }

    /// The history now. Items expired by now are removed first, for good (REQ-234).
    pub fn snapshot(&self) -> Snapshot {
        self.call(Core::snapshot).unwrap_or(Snapshot { pinned: Vec::new(), normal: Vec::new(), readouts: Readouts::default() })
    }

    /// An item's kept content, checked; `None` when it is not held or not readable.
    pub fn content(&self, id: ItemId) -> Option<Content> {
        self.call(move |core| core.store.content(id).ok()).flatten()
    }

    /// The name of a source application; `None` for 未知来源 (REQ-202).
    pub fn source_name(&self, id: SourceId) -> Option<String> {
        self.call(move |core| core.store.sources().get(&id.0).cloned()).flatten()
    }

    /// Takes an item: puts it on the system clipboard (REQ-279 to REQ-286).
    pub fn take(&self, id: ItemId, mode: TakeMode) -> TakeReply {
        self.call(move |core| core.take(id, mode)).unwrap_or(TakeReply { result: Err(Refusal::Gone), paste: false, write: None })
    }

    /// REQ-288.
    pub fn pin(&self, id: ItemId) -> Result<(), Refusal> {
        self.call(move |core| core.with_store(|h, s, now| h.pin(id, now, s))).unwrap_or(Err(Refusal::Gone))
    }

    /// REQ-289.
    pub fn unpin(&self, id: ItemId) -> Result<(), Refusal> {
        self.call(move |core| core.with_store(|h, s, now| h.unpin(id, now, s))).unwrap_or(Err(Refusal::Gone))
    }

    /// REQ-290, REQ-291: the clipboard is not changed.
    pub fn delete(&self, id: ItemId) -> Result<(), Refusal> {
        self.call(move |core| core.with_store(|h, s, now| h.delete(id, now, s))).unwrap_or(Err(Refusal::Gone))
    }

    /// REQ-292 to REQ-296, after the user confirmed: the clipboard is not changed (REQ-295).
    pub fn clear(&self, clear: Clear) -> Result<usize, Refusal> {
        self.call(move |core| core.with_store(|h, s, now| h.clear(clear, now, s))).unwrap_or(Err(Refusal::Gone))
    }

    /// REQ-237, REQ-297: in effect at once. Switching recording on does not collect what is on the clipboard
    /// (REQ-208).
    pub fn set_settings(&self, settings: ClipSettings) -> Result<(), Refusal> {
        self.call(move |core| core.set_settings(settings)).unwrap_or(Err(Refusal::Gone))
    }

    pub fn settings(&self) -> ClipSettings {
        self.call(|core| *core.history.settings()).unwrap_or_default()
    }

    /// A write FinalTools makes at the user's request (REQ-209): collected like another program's copy, with
    /// the source FinalTools.
    pub fn copy_for_user(&self, content: Content) -> WriteOutcome {
        self.call(move |core| core.copy_for_user(content)).unwrap_or(WriteOutcome::Busy)
    }

    /// Posts `msg` to `hwnd` after every change of the history, until the window is gone (REQ-258).
    pub fn notify(&self, hwnd: isize, msg: u32) {
        let _ = self.call(move |core| core.windows.push((hwnd, msg)));
    }

    /// The history window's remembered position (REQ-257).
    pub fn remembered(&self) -> Option<PointPx> {
        self.call(|core| core.store.remembered()).flatten()
    }

    /// Keeps the history window's remembered position (REQ-257).
    pub fn remember(&self, at: PointPx) {
        if let Some(Err(e)) = self.call(move |core| core.store.remember(at)) {
            log(&format!("clip-engine: the remembered position was not kept: {e:?}"));
        }
    }

    /// The search names of each item (REQ-267), in the order given; an item not held has none.
    pub fn search_names(&self, ids: Vec<ItemId>) -> Vec<Vec<String>> {
        self.call(move |core| ids.iter().map(|id| core.names_of(*id)).collect()).unwrap_or_default()
    }

    /// Search name `name` of an item; `None` when it cannot be read.
    pub fn search_name(&self, id: ItemId, name: usize) -> Option<String> {
        self.call(move |core| core.names_of(id).into_iter().nth(name)).flatten()
    }

    /// The summaries of these items' rows, in the order given.
    pub fn summaries(&self, ids: Vec<ItemId>) -> Vec<RowSummary> {
        self.call(move |core| ids.iter().map(|id| core.summary(*id)).collect()).unwrap_or_default()
    }

    /// The row of a hit (REQ-270): search name `name` of the item, with these characters marked.
    pub fn hit_row(&self, id: ItemId, name: usize, marks: Vec<u32>) -> Option<RowText> {
        self.call(move |core| match core.store.kind(id)? {
            Kind::Text => core.store.text(id).ok().map(|t| text_row(t.units(), &marks)),
            Kind::Files => core.store.files(id).ok().map(|f| files_row(f.paths(), Some((name, &marks)))),
            Kind::Image => None,
        })
        .flatten()
    }

    /// The preview of an item, a picture scaled to fit `pane` pixels (REQ-263).
    pub fn preview(&self, id: ItemId, pane: (u32, u32)) -> Preview {
        self.call(move |core| core.preview(id, pane)).unwrap_or(Preview::Unavailable)
    }

    /// Handles a change of the clipboard that no update reported (plan 1.4: a catch-up read at a summon).
    pub fn catch_up(&self) {
        let _ = self.call(|core| core.io.catch_up());
    }

    /// The system clock was changed: the expiry timer is re-armed.
    pub fn clock_changed(&self) {
        let _ = self.call(|_| ());
    }

    /// Removes the clipboard listener as if the system had dropped it. Tests only.
    #[doc(hidden)]
    pub fn test_unlisten(&self) {
        let _ = self.call(|core| core.io.unlisten());
    }

    /// Posts a message to the clipboard thread's window as the system would (a session or power message).
    /// Tests only.
    #[doc(hidden)]
    pub fn test_post(&self, msg: u32, wparam: usize) -> bool {
        self.call(move |core| core.io.post(msg, wparam)).unwrap_or(false)
    }

    /// Stops the clipboard thread, then the engine thread.
    pub fn stop(mut self) {
        self.halt();
    }

    fn halt(&mut self) {
        if let Some(t) = self.thread.take() {
            let _ = self.tx.send(Msg::Stop);
            let _ = t.join();
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.halt();
    }
}

/// What the engine thread owns.
struct Core {
    history: History,
    store: FileStore,
    io: Io,
    clock: Box<dyn Clock>,
    subscribers: Vec<Sender<Event>>,
    /// Source ids by name.
    sources: HashMap<String, SourceId>,
    names: Names,
    /// A change was kept since the last [`Event::Changed`].
    changed: bool,
    /// Windows told of every change by a posted message: (window, message).
    windows: Vec<(isize, u32)>,
    /// The row summaries of texts kept in blob files, read once: from the addition record, which keeps it, or,
    /// for an addition written before summaries were kept, from the blob at its first read. A blob found damaged
    /// later still shows its summary until a preview or a take finds it (REQ-243, CI-09). An entry leaves with
    /// its item.
    summaries: HashMap<ItemId, RowText>,
}

/// The store as the history sees it from the engine: the file store, plus the rendering of a taken image
/// before its pixel file is removed (REQ-291).
struct Kept<'a> {
    store: &'a mut FileStore,
    io: &'a Io,
    changed: &'a mut bool,
    summaries: &'a mut HashMap<ItemId, RowText>,
}

impl Store for Kept<'_> {
    fn holds(&self, id: ItemId, content: &Content) -> bool {
        self.store.holds(id, content)
    }

    fn record(&mut self, change: &Change, content: Option<&Content>) -> Result<(), StoreFailed> {
        if let Some(d) = self.io.delayed() {
            if change.removed.contains(&d) {
                self.io.materialise(d);
            }
        }
        *self.changed = true;
        for id in &change.removed {
            self.summaries.remove(id);
        }
        self.store.record(change, content)
    }

    fn removal_cause(&mut self, cause: Cause) {
        self.store.removal_cause(cause);
    }
}

/// A copy the clipboard thread admitted, as the history's capture pipeline reads it. It carries no exclusion
/// format: the clipboard thread let it through stage ② already.
struct Admitted<'a> {
    content: &'a Content,
    source: SourceId,
}

impl Clipboard for Admitted<'_> {
    fn has(&self, _: &str) -> bool {
        false
    }
    fn data(&self, _: &str) -> Option<Vec<u8>> {
        None
    }
    fn shape(&self) -> Shape {
        match self.content {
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

impl Core {
    fn run(mut self, rx: Receiver<Msg>) {
        loop {
            let wait = self.expire();
            self.announce();
            let msg = match wait {
                Some(d) => rx.recv_timeout(d),
                None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match msg {
                Ok(Msg::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(Msg::Io(m)) => self.on_io(m),
                Ok(Msg::Call(f)) => f(&mut self),
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        self.io.stop();
    }

    fn broadcast(&mut self, e: Event) {
        self.subscribers.retain(|s| s.send(e).is_ok());
    }

    fn announce(&mut self) {
        if std::mem::take(&mut self.changed) {
            self.broadcast(Event::Changed);
            self.windows.retain(|(hwnd, msg)| crate::sys::post(*hwnd, *msg));
        }
    }

    /// An item's search names (REQ-267), read without touching an image's pixels: an image has none.
    fn names_of(&self, id: ItemId) -> Vec<String> {
        match self.store.kind(id) {
            Some(Kind::Text) => self.store.text(id).map(|t| search_names(&Content::Text(t))).unwrap_or_default(),
            Some(Kind::Files) => self.store.files(id).map(|f| search_names(&Content::Files(f))).unwrap_or_default(),
            Some(Kind::Image) | None => Vec::new(),
        }
    }

    /// A row's summary. An image row checks only that its pixel file is there with its length (REQ-243); its
    /// pixels are read for a preview or a take.
    fn summary(&mut self, id: ItemId) -> RowSummary {
        let Some(kind) = self.store.kind(id) else { return RowSummary::Unavailable };
        match kind {
            Kind::Text => {
                if let Some(row) = self.summaries.get(&id) {
                    return RowSummary::Text(row.clone());
                }
                // A long text's summary is in its addition, so a damaged blob still shows it (REQ-243).
                if let Some(kept) = self.store.kept_summary(id) {
                    let row = RowText { text: kept.text, marks: Vec::new(), cut_before: false, cut_after: kept.cut_after };
                    self.summaries.insert(id, row.clone());
                    return RowSummary::Text(row);
                }
                match self.store.text(id) {
                    Ok(t) => {
                        let row = text_row(t.units(), &[]);
                        if self.store.text_in_blob(id) {
                            self.summaries.insert(id, row.clone());
                        }
                        RowSummary::Text(row)
                    }
                    Err(_) => RowSummary::Unavailable,
                }
            }
            Kind::Files => match self.store.files(id) {
                Ok(f) => match f.paths().first() {
                    Some(first) => RowSummary::Files { name: files_row(f.paths(), None), first: first.kind, paths: f.paths().len() },
                    None => RowSummary::Unavailable,
                },
                Err(_) => RowSummary::Unavailable,
            },
            Kind::Image => {
                if !self.store.pixels_present(id) {
                    return RowSummary::Unavailable;
                }
                self.store.thumbnail(id).map_or(RowSummary::Unavailable, RowSummary::Image)
            }
        }
    }

    fn preview(&mut self, id: ItemId, pane: (u32, u32)) -> Preview {
        match self.store.content(id) {
            Ok(Content::Text(t)) => Preview::Text { text: shown(t.units()), chars: char_count(t.units()) },
            Ok(Content::Image(image)) => {
                let (w, h) = (image.width(), image.height());
                let (sw, sh) = fit(w, h, pane.0, pane.1);
                Preview::Image { shown: scaled(&image, sw, sh), width: w, height: h }
            }
            Ok(Content::Files(f)) => {
                let names: Vec<String> = f.paths().iter().map(|p| p.path.clone()).collect();
                let exist = paths::exist(&names);
                Preview::Files(f.paths().iter().cloned().zip(exist).collect())
            }
            Err(_) => match self.store.kind(id) {
                // REQ-243: found now, so it goes, as a delete removes it.
                Some(Kind::Text) => {
                    let _ = self.with_store(|h, s, now| h.text_damaged(id, now, s));
                    Preview::Damaged
                }
                Some(Kind::Image) => {
                    self.store.check_image(id);
                    Preview::Unavailable
                }
                _ => Preview::Unavailable,
            },
        }
    }

    /// Runs `f` on the history with the store, at the clock's time.
    fn with_store<R>(&mut self, f: impl FnOnce(&mut History, &mut Kept<'_>, Time) -> R) -> R {
        let now = self.clock.now();
        let Core { history, store, io, changed, summaries, .. } = self;
        let mut kept = Kept { store, io, changed, summaries };
        f(history, &mut kept, now)
    }

    /// Removes what has expired by now, and says how long until the next item expires (REQ-233, REQ-234).
    fn expire(&mut self) -> Option<Duration> {
        let days = i64::from(self.history.settings().retention_days);
        let now = self.clock.now();
        let oldest = self.with_store(|h, s, now| h.at(now, s).normal().map(|e| e.last_used().0).min())?;
        let due = oldest.saturating_add(days * Time::DAY).saturating_add(1);
        Some(Duration::from_millis(due.saturating_sub(now.0).max(0) as u64))
    }

    fn on_io(&mut self, m: FromIo) {
        match m {
            FromIo::Update { seq, outcome } => self.broadcast(Event::Update { seq, outcome }),
            FromIo::Reregistered { changed } => {
                log(&format!("clip-engine: clipboard listener registered again; number moved: {changed}"));
                self.broadcast(Event::Reregistered { changed });
            }
            FromIo::Copy { seq, captured } => {
                let decision = self.collect(captured);
                if decision == Decision::StoreFailed {
                    log(&format!("clip-engine: update {seq} not kept: the store could not write"));
                }
                self.broadcast(Event::Update { seq, outcome: UpdateOutcome::Decided(decision) });
            }
        }
    }

    /// The id of a source name, kept in the store the first time it is seen.
    fn intern(&mut self, name: &str) -> SourceId {
        if let Some(id) = self.sources.get(name) {
            return *id;
        }
        let next = SourceId(self.sources.values().map(|s| s.0).max().unwrap_or(0) + 1);
        match self.store.put_source(next, name) {
            Ok(()) => {
                self.sources.insert(name.to_string(), next);
                next
            }
            Err(_) => SourceId::UNKNOWN,
        }
    }

    /// REQ-214 ⑤ and ⑥ for a copy the clipboard thread admitted.
    fn collect(&mut self, captured: Captured) -> Decision {
        let Captured { mut content, origin } = captured;
        if let Content::Files(f) = &content {
            let list: Vec<String> = f.paths().iter().map(|p| p.path.clone()).collect();
            let kinds = paths::kinds(&list, KIND_DEADLINE);
            content = Content::Files(FilesBody::new(list.into_iter().zip(kinds).map(|(path, kind)| FilePath { path, kind }).collect()));
        }
        let source = match origin {
            Origin::Foreground(Some(pid)) => match self.names.of(pid) {
                Some(name) => self.intern(&name),
                None => SourceId::UNKNOWN,
            },
            Origin::Foreground(None) => SourceId::UNKNOWN,
            Origin::FinalTools => self.intern(FINALTOOLS),
        };
        let admitted = Admitted { content: &content, source };
        self.with_store(|h, s, now| h.collect(&admitted, now, s))
    }

    fn snapshot(&mut self) -> Snapshot {
        let (pinned, normal, mut readouts) = self.with_store(|h, s, now| {
            let v = h.at(now, s);
            (v.pinned().cloned().collect(), v.normal().cloned().collect(), v.readouts(0))
        });
        readouts.disk_bytes = self.store.disk_bytes();
        Snapshot { pinned, normal, readouts }
    }

    /// The content a take writes, and how many gone paths it leaves out (REQ-243, REQ-245).
    fn prepare(&mut self, id: ItemId, kind: Kind) -> Result<(WriteContent, u32), Refusal> {
        match kind {
            // REQ-243: a kept text found unreadable is refused as damaged, and the core's take removes it.
            Kind::Text => self.store.text(id).map(|t| (WriteContent::Text(t), 0)).map_err(|_| Refusal::TextDamaged),
            Kind::Files => {
                // A path list is read at start with the log (REQ-247); one the store cannot give back now fails the
                // take as REQ-286 says: the item and the clipboard as they were.
                let list: Vec<String> = self.store.files(id).map_err(|_| Refusal::StoreFailed)?.paths().iter().map(|p| p.path.clone()).collect();
                let exist = paths::exist(&list);
                let skipped = file_take(&exist)?;
                let kept = list.into_iter().zip(exist).filter(|(_, e)| *e).map(|(p, _)| p).collect();
                Ok((WriteContent::Files(kept), skipped))
            }
            Kind::Image => {
                if !self.store.check_image(id) {
                    return Err(Refusal::ImageUnavailable);
                }
                let (path, width, height) = self.store.pixel_file(id).map_err(|_| Refusal::ImageUnavailable)?;
                Ok((WriteContent::Image(RenderSource { id, path, width, height }), 0))
            }
        }
    }

    fn take(&mut self, id: ItemId, mode: TakeMode) -> TakeReply {
        let kind = self.with_store(|h, s, now| h.at(now, s).entry(id).map(|e| e.kind()));
        let prepared = match kind {
            Some(k) => self.prepare(id, k),
            None => Err(Refusal::Gone),
        };
        let mut write = None;
        let result = self.with_store(|h, s, now| {
            let io = s.io;
            h.take(id, now, s, |_| {
                let (content, skipped) = prepared?;
                let outcome = io.write(content, Purpose::Take);
                write = Some(outcome);
                match outcome {
                    WriteOutcome::Written { .. } => Ok(Written { skipped_paths: skipped }),
                    WriteOutcome::Busy => Err(Refusal::ClipboardBusy),
                    WriteOutcome::Emptied { .. } => Err(Refusal::ClipboardEmptied),
                }
            })
        });
        TakeReply { result, paste: result.is_ok() && mode == TakeMode::Paste, write }
    }

    fn set_settings(&mut self, settings: ClipSettings) -> Result<(), Refusal> {
        let was_on = self.history.settings().record;
        self.with_store(|h, s, now| h.set_settings(settings, now, s))?;
        if let Ok(mut shared) = self.io.shared.settings.lock() {
            *shared = settings;
        }
        if settings.record && !was_on {
            self.io.resync();
        }
        Ok(())
    }

    fn copy_for_user(&mut self, content: Content) -> WriteOutcome {
        let write = match &content {
            Content::Text(t) => WriteContent::Text(t.clone()),
            Content::Files(f) => WriteContent::Files(f.paths().iter().map(|p| p.path.clone()).collect()),
            Content::Image(i) => WriteContent::Picture(i.clone()),
        };
        self.io.write(write, Purpose::ForUser(content))
    }
}

/// The executable path of a process, for tests of the source lookup.
#[doc(hidden)]
pub fn source_of_process(pid: u32) -> Option<String> {
    Names::default().of(pid).or_else(|| source::image_path(pid))
}
