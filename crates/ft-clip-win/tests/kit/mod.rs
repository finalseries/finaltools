//! The headless kit (plan 4.1, "Isolation"): a private window station per test process, another program's
//! clipboard writer, and the engine started on a temporary data folder with a clock the test moves. Every test
//! that uses it runs inside [`child::isolated`], so nothing here can reach the operator's clipboard.
#![allow(dead_code)]

pub mod child;
pub mod clip;
pub mod station;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ft_clip_core::capture::Decision;
use ft_clip_core::content::{Content, ImageBody};
use ft_clip_core::dib::{self, Form};
use ft_clip_core::history::{Clear, Readouts, Refusal};
use ft_clip_core::model::{Entry, ItemId, Kind, Time};
use ft_clip_core::settings::{ClipSettings, TakeMode};
use ft_clip_win::engine::{Clock, Engine, EngineOptions, Event, Snapshot, TakeReply, UpdateOutcome};
use ft_clip_win::tap::Tap;
use ft_clip_win::IoHooks;

pub use clip::{Fmt, Writer};

/// 2027-01-15 08:00 UTC, the tests' `t`.
pub const T0: Time = Time(1_800_000_000_000);
pub const MINUTE: i64 = 60_000;

/// How long a test waits for the engine to report something before it fails.
pub const PATIENCE: Duration = Duration::from_secs(20);

/// A folder under the system's temporary folder, removed when dropped.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(tag: &str) -> TempDir {
        static N: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let p = std::env::temp_dir().join(format!(
            "ft-clip-h-{}-{}-{}-{}",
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

/// How long a dropped [`TempDir`] waits for whatever still holds one of its files.
const REMOVAL_PATIENCE: Duration = Duration::from_secs(5);

impl Drop for TempDir {
    /// Removes the folder, retrying while something (a thread of the engine that is ending, the system's
    /// indexer or scanner) still holds a file in it. A folder that cannot be removed fails the test, so a
    /// leftover is seen; while the test is already failing, the first failure is kept and this one is only
    /// printed.
    fn drop(&mut self) {
        let start = Instant::now();
        let err = loop {
            match fs::remove_dir_all(&self.0) {
                Ok(()) => return,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
                Err(e) if start.elapsed() >= REMOVAL_PATIENCE => break e,
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        };
        let msg = format!("the test folder {} could not be removed: {err}", self.0.display());
        if std::thread::panicking() {
            eprintln!("{msg}");
        } else {
            panic!("{msg}");
        }
    }
}

/// A clock the test sets.
#[derive(Clone)]
pub struct TestClock(pub Arc<AtomicI64>);

impl Clock for TestClock {
    fn now(&self) -> Time {
        Time(self.0.load(Ordering::SeqCst))
    }
}

/// Hooks that put the clipboard thread on the private desktop, plus `more`.
pub fn hooks(more: IoHooks) -> IoHooks {
    IoHooks { thread_start: Some(Box::new(station::join_thread)), ..more }
}

/// The engine on a temporary data folder, another program's writer, and labels for the items.
pub struct Kit {
    pub data: TempDir,
    pub engine: Option<Engine>,
    pub events: Receiver<Event>,
    pub writer: Writer,
    pub clock: Arc<AtomicI64>,
    pub labels: HashMap<ItemId, String>,
    /// Every event seen, in order.
    pub seen: Vec<Event>,
    settings: ClipSettings,
    /// 03's tap the engine hands copies to, if any; kept across a restart.
    pub tap: Option<Arc<Tap>>,
}

impl Kit {
    pub fn new() -> Kit {
        Kit::with(ClipSettings::default())
    }

    pub fn set_up(f: impl FnOnce(&mut ClipSettings)) -> Kit {
        let mut s = ClipSettings::default();
        f(&mut s);
        Kit::with(s)
    }

    pub fn with(settings: ClipSettings) -> Kit {
        Kit::with_hooks(settings, IoHooks::default())
    }

    pub fn with_hooks(settings: ClipSettings, more: IoHooks) -> Kit {
        Kit::with_all(settings, more, None)
    }

    /// The engine with 03's `tap`.
    pub fn with_tap(settings: ClipSettings, tap: Arc<Tap>) -> Kit {
        Kit::with_all(settings, IoHooks::default(), Some(tap))
    }

    /// The engine with these hooks and 03's `tap`, if any.
    pub fn with_all(settings: ClipSettings, more: IoHooks, tap: Option<Arc<Tap>>) -> Kit {
        assert!(station::on_private() || station::join_thread(), "the kit runs on the private desktop");
        let data = TempDir::new("data");
        let clock = Arc::new(AtomicI64::new(T0.0));
        let writer = Writer::new();
        let (engine, events) = start(data.path(), settings, clock.clone(), more, tap.clone());
        Kit { data, engine: Some(engine), events, writer, clock, labels: HashMap::new(), seen: Vec::new(), settings, tap }
    }

    pub fn engine(&self) -> &Engine {
        self.engine.as_ref().expect("the engine runs")
    }

    pub fn now(&self) -> Time {
        Time(self.clock.load(Ordering::SeqCst))
    }

    pub fn tick(&self) {
        self.clock.fetch_add(1_000, Ordering::SeqCst);
    }

    pub fn set_now(&self, t: Time) {
        self.clock.store(t.0, Ordering::SeqCst);
        self.engine().clock_changed();
    }

    /// The next event, or a failure after [`PATIENCE`].
    pub fn next_event(&mut self) -> Event {
        let e = self.events.recv_timeout(PATIENCE).expect("an event from the engine");
        self.seen.push(e);
        e
    }

    /// Waits for the outcome of update `seq`.
    pub fn update(&mut self, seq: u32) -> UpdateOutcome {
        let end = Instant::now() + PATIENCE;
        loop {
            let left = end.checked_duration_since(Instant::now()).unwrap_or_else(|| panic!("no outcome for update {seq}"));
            let e = self.events.recv_timeout(left).unwrap_or_else(|_| panic!("no outcome for update {seq}; seen {:?}", self.seen));
            self.seen.push(e);
            if let Event::Update { seq: s, outcome } = e {
                if s == seq && outcome != UpdateOutcome::Repeat {
                    return outcome;
                }
            }
        }
    }

    /// Passes over the events already reported.
    pub fn drain(&mut self) {
        while let Ok(e) = self.events.try_recv() {
            self.seen.push(e);
        }
    }

    /// Some item's content, if the history holds any.
    pub fn content_of_any(&self) -> Option<Content> {
        let s = self.snapshot();
        s.pinned.iter().chain(&s.normal).find_map(|e| self.engine().content(e.id()))
    }

    /// Every event within `ms` from now.
    pub fn settle(&mut self, ms: u64) -> Vec<Event> {
        let end = Instant::now() + Duration::from_millis(ms);
        let mut out = Vec::new();
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            match self.events.recv_timeout(left) {
                Ok(e) => {
                    self.seen.push(e);
                    out.push(e);
                }
                Err(_) => break,
            }
        }
        out
    }

    /// Another program writes `formats`; the engine's outcome for it. A new item gets `label`.
    pub fn copy(&mut self, label: &str, formats: Vec<Fmt>) -> UpdateOutcome {
        let seq = self.writer.put(formats);
        let out = self.update(seq);
        if let UpdateOutcome::Decided(Decision::Added(id)) = out {
            self.labels.insert(id, label.to_string());
        }
        out
    }

    /// A copy of plain text: the label, with `↵` standing for a line feed.
    pub fn copy_text(&mut self, label: &str) -> UpdateOutcome {
        self.copy(label, vec![Fmt::Text(label.replace('↵', "\n"))])
    }

    /// A copy of a picture as a `CF_DIBV5` with its alpha (what a program that keeps alpha puts).
    pub fn copy_image(&mut self, label: &str, i: &ImageBody) -> UpdateOutcome {
        self.copy(label, vec![image_v5(i)])
    }

    pub fn copy_files(&mut self, label: &str, paths: &[&str]) -> UpdateOutcome {
        self.copy(label, vec![Fmt::Files(paths.iter().map(|p| p.to_string()).collect())])
    }

    pub fn id(&self, label: &str) -> ItemId {
        *self.labels.iter().find(|(_, l)| *l == label).unwrap_or_else(|| panic!("no item {label}")).0
    }

    pub fn label_of(&self, id: ItemId) -> String {
        self.labels.get(&id).cloned().unwrap_or_else(|| format!("<item {}>", id.0))
    }

    pub fn snapshot(&self) -> Snapshot {
        self.engine().snapshot()
    }

    pub fn zones(&self) -> (Vec<String>, Vec<String>) {
        let s = self.snapshot();
        (s.pinned.iter().map(|e| self.label_of(e.id())).collect(), s.normal.iter().map(|e| self.label_of(e.id())).collect())
    }

    pub fn normal(&self) -> Vec<String> {
        self.zones().1
    }

    pub fn entry(&self, label: &str) -> Option<Entry> {
        let id = self.id(label);
        let s = self.snapshot();
        s.pinned.into_iter().chain(s.normal).find(|e| e.id() == id)
    }

    pub fn readouts(&self) -> Readouts {
        self.snapshot().readouts
    }

    pub fn content(&self, label: &str) -> Option<Content> {
        self.engine().content(self.id(label))
    }

    pub fn pin(&self, label: &str) -> Result<(), Refusal> {
        self.engine().pin(self.id(label))
    }

    pub fn unpin(&self, label: &str) -> Result<(), Refusal> {
        self.engine().unpin(self.id(label))
    }

    pub fn delete(&self, label: &str) -> Result<(), Refusal> {
        self.engine().delete(self.id(label))
    }

    pub fn clear(&self, kind: Option<Kind>, pinned_too: bool) -> Result<usize, Refusal> {
        self.engine().clear(Clear { kind, pinned_too })
    }

    /// A take in copy-only mode, and the outcome of the update it caused, which must be the program's own.
    pub fn take(&mut self, label: &str) -> TakeReply {
        self.take_in(label, TakeMode::CopyOnly)
    }

    pub fn take_in(&mut self, label: &str, mode: TakeMode) -> TakeReply {
        let r = self.engine().take(self.id(label), mode);
        if let Some(ft_clip_win::engine::WriteOutcome::Written { seq }) = r.write {
            assert_eq!(self.update(seq), UpdateOutcome::Own, "a take is not a copy");
        }
        r
    }

    pub fn settings(&mut self, f: impl FnOnce(&mut ClipSettings)) -> Result<(), Refusal> {
        let mut s = self.engine().settings();
        f(&mut s);
        let r = self.engine().set_settings(s);
        if r.is_ok() {
            self.settings = s;
        }
        r
    }

    /// The program stops and starts again on the same folder.
    pub fn restart(&mut self) {
        self.restart_with(IoHooks::default());
    }

    pub fn restart_with(&mut self, more: IoHooks) {
        if let Some(e) = self.engine.take() {
            e.stop();
        }
        let (engine, events) = start(self.data.path(), self.settings, self.clock.clone(), more, self.tap.clone());
        self.engine = Some(engine);
        self.events = events;
    }

    pub fn stop(&mut self) {
        if let Some(e) = self.engine.take() {
            e.stop();
        }
    }

    pub fn log_path(&self) -> PathBuf {
        self.data.path().join("launcher.log")
    }
}

impl Drop for Kit {
    fn drop(&mut self) {
        self.stop();
    }
}

fn start(data: &Path, settings: ClipSettings, clock: Arc<AtomicI64>, more: IoHooks, tap: Option<Arc<Tap>>) -> (Engine, Receiver<Event>) {
    let options = EngineOptions { settings, clock: Box::new(TestClock(clock)), io: hooks(more), tap, ..EngineOptions::default() };
    let engine = Engine::start(data, options).expect("the engine starts");
    let events = engine.subscribe();
    (engine, events)
}

/// A picture as a `CF_DIBV5` with an alpha mask.
pub fn image_v5(i: &ImageBody) -> Fmt {
    Fmt::Raw(clip::cf::DIBV5, dib::write(i, Form::V5).expect("a V5 bitmap"))
}

/// A picture as a 40-byte `CF_DIB`: no alpha channel.
pub fn image_info(i: &ImageBody) -> Fmt {
    Fmt::Raw(clip::cf::DIB, dib::write(i, Form::Info).expect("a bitmap"))
}

/// A picture whose bytes follow from `seed`, alpha included.
pub fn picture(seed: u32, width: u32, height: u32) -> ImageBody {
    let mut x = 0x9E37_79B9u32 ^ seed.wrapping_mul(0x85EB_CA6B);
    let mut px = Vec::with_capacity((width * height * 4) as usize);
    for _ in 0..width * height * 4 {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        px.push((x >> 24) as u8);
    }
    ImageBody::new(width, height, px, ft_clip_core::content::Alpha::Declared).expect("a picture of its own size")
}

/// A picture with every alpha byte 255.
pub fn opaque(seed: u32, width: u32, height: u32) -> ImageBody {
    let p = picture(seed, width, height);
    ImageBody::new(width, height, p.pixels().to_vec(), ft_clip_core::content::Alpha::Padding).unwrap()
}

pub fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// Whether `needle` is in `hay`.
pub fn contains(hay: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

/// Every file under `dir`, recursively, with its bytes.
pub fn files_under(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if let Ok(b) = fs::read(&p) {
                out.push((p, b));
            }
        }
    }
    out
}

/// The files under `dir` that hold `s` as UTF-8 or as UTF-16LE.
pub fn text_found(dir: &Path, s: &str) -> Vec<PathBuf> {
    let utf16: Vec<u8> = s.encode_utf16().flat_map(u16::to_le_bytes).collect();
    files_under(dir).into_iter().filter(|(_, b)| contains(b, s.as_bytes()) || contains(b, &utf16)).map(|(p, _)| p).collect()
}
