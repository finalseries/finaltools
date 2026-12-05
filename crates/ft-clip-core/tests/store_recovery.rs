//! The store's decisions over its files, run on a disk held in memory: every durable step of a capture, a file
//! refresh, a delete, a clear, an eviction, an unpin and an expiry is interrupted in turn, the log is loaded,
//! and recovery is itself interrupted at every step and then finished. Each table states the zones that survive
//! (plan 1.3, phase 3 of plan 4.4). Also: a restart keeps everything (REQ-207), a failed write changes nothing
//! (REQ-246), damage costs only the damaged item (REQ-247), and compaction keeps the history.

mod common;

use std::collections::{BTreeMap, HashMap, VecDeque};

use common::{picture, FakeClip, MINUTE, T0};
use ft_clip_core::content::{Content, Lexical, PathKind, TextBody};
use ft_clip_core::history::{Change, Clear, History, Store, StoreFailed};
use ft_clip_core::model::{Entry, ItemId, Time};
use ft_clip_core::settings::ClipSettings;
use ft_clip_core::store::blob::{image_from_file, text_from_blob, BlobKind, BlobName, Listed};
use ft_clip_core::store::compact::{compact, CompactError};
use ft_clip_core::store::frame::{LogHead, Sync};
use ft_clip_core::store::ledger::{change_steps, Kill, Ledger, Step, Where};
use ft_clip_core::store::load::{compaction_due, load, record_at, Loaded};
use ft_clip_core::store::record::{Cause, Record};

// ---- a disk in memory and an engine over it -------------------------------------------------------------------

#[derive(Clone, Default)]
struct Disk {
    log: Vec<u8>,
    blobs: BTreeMap<String, Vec<u8>>,
}

impl Disk {
    fn listing(&self) -> Vec<Listed> {
        self.blobs.iter().map(|(n, b)| Listed { name: n.clone(), len: b.len() as u64 }).collect()
    }

    fn load(&self) -> Loaded {
        load(&self.log, &self.listing()).unwrap_or_else(|_| panic!("unreadable log"))
    }

    /// Whether the text can be found anywhere on the disk, as UTF-8 or as UTF-16LE.
    fn holds_text(&self, text: &str) -> bool {
        let utf16: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let found = |hay: &[u8]| contains(hay, text.as_bytes()) || contains(hay, &utf16);
        found(&self.log) || self.blobs.values().any(|b| found(b))
    }

    fn holds_bytes(&self, needle: &[u8]) -> bool {
        contains(&self.log, needle) || self.blobs.values().any(|b| contains(b, needle))
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// Where the process dies: once `after` steps are done, the next one is cut to its first `cut` bytes (a write or
/// an append) or not done at all.
#[derive(Clone, Copy, Debug)]
struct Crash {
    after: usize,
    cut: Option<usize>,
}

#[derive(Default)]
struct Exec {
    done: usize,
    crash: Option<Crash>,
    dead: bool,
    trace: Vec<&'static str>,
    fail_append: bool,
    fail_write: bool,
}

fn label(step: &Step) -> &'static str {
    match step {
        Step::Write { .. } => "write",
        Step::Rename { .. } => "rename",
        Step::Append { .. } => "append",
        Step::Zero { .. } => "zero",
        Step::Overwrite { .. } => "overwrite",
        Step::Delete { .. } => "delete",
        Step::Cut { .. } => "cut",
    }
}

impl Exec {
    /// Runs one step; false when the process is dead or the step failed.
    fn run(&mut self, disk: &mut Disk, step: &Step) -> bool {
        if self.dead {
            return false;
        }
        if let Some(c) = self.crash {
            if self.done == c.after {
                self.dead = true;
                if let Some(cut) = c.cut {
                    match step {
                        Step::Append { bytes, .. } => disk.log.extend_from_slice(&bytes[..cut.min(bytes.len())]),
                        Step::Write { name, parts } => {
                            let all: Vec<u8> = parts.iter().flat_map(|p| p.iter().copied()).collect();
                            disk.blobs.insert(name.clone(), all[..cut.min(all.len())].to_vec());
                        }
                        _ => panic!("only writes are cut"),
                    }
                }
                return false;
            }
        }
        match step {
            Step::Write { .. } if self.fail_write => return false,
            Step::Append { .. } if self.fail_append => return false,
            Step::Write { name, parts } => {
                disk.blobs.insert(name.clone(), parts.iter().flat_map(|p| p.iter().copied()).collect());
            }
            Step::Rename { from, to } => {
                let b = disk.blobs.remove(from).expect("renamed file exists");
                disk.blobs.insert(to.clone(), b);
            }
            Step::Append { at, bytes } => {
                assert_eq!(*at, disk.log.len() as u64, "appends at the end");
                disk.log.extend_from_slice(bytes);
            }
            Step::Zero { from, to } => disk.log[*from as usize..*to as usize].fill(0),
            Step::Overwrite { at, bytes } => disk.log[*at as usize..*at as usize + bytes.len()].copy_from_slice(bytes),
            Step::Delete { name } => {
                disk.blobs.remove(name);
            }
            Step::Cut { len } => disk.log.truncate(*len as usize),
        }
        self.done += 1;
        self.trace.push(label(step));
        true
    }
}

/// The engine's side of the store: the disk, the ledger, the kills waiting, first in first out.
struct Engine {
    disk: Disk,
    sync: Sync,
    ledger: Ledger,
    queue: VecDeque<Kill>,
    cause: Cause,
    x: Exec,
    /// Kills wait until [`Engine::drain`], as when the engine thread appends new records before it gets to them.
    lazy: bool,
}

impl Engine {
    fn drain(&mut self) {
        while let Some(k) = self.queue.pop_front() {
            for s in k.steps(self.sync) {
                if !self.x.run(&mut self.disk, &s) {
                    return;
                }
            }
        }
    }
}

impl Store for Engine {
    fn holds(&self, id: ItemId, content: &Content) -> bool {
        read_back(&self.disk, &self.ledger, self.sync, id).is_some_and(|c| c.same_as(content, &Lexical))
    }

    fn record(&mut self, change: &Change, content: Option<&Content>) -> Result<(), StoreFailed> {
        let at = self.disk.log.len() as u64;
        let (record, steps) = change_steps(self.sync, at, change, content, self.cause).map_err(|_| StoreFailed)?;
        let mut frame_len = 0;
        for s in &steps {
            if let Step::Append { bytes, .. } = s {
                frame_len = bytes.len() as u64;
            }
            if !self.x.run(&mut self.disk, s) {
                if matches!(s, Step::Append { .. }) && !self.x.dead {
                    // REQ-246: a failed append is cut back.
                    self.disk.log.truncate(at as usize);
                }
                return Err(StoreFailed);
            }
        }
        self.queue.extend(self.ledger.appended(at, frame_len, &record));
        if !self.lazy {
            self.drain();
        }
        Ok(())
    }
}

/// An item's content read back from the disk, as the adapter reads it.
fn read_back(disk: &Disk, ledger: &Ledger, sync: Sync, id: ItemId) -> Option<Content> {
    let head = LogHead { sync };
    let l = ledger.get(id)?;
    let Record::Add { hash, body, .. } = record_at(&disk.log, head, &l.add)? else { return None };
    match l.body {
        Where::InlineText => body.content(),
        Where::Paths => match l.paths {
            None => body.content(),
            Some(span) => match record_at(&disk.log, head, &span)? {
                Record::Refresh { paths: Some(p), .. } => Some(Content::Files(p)),
                _ => None,
            },
        },
        Where::TextBlob { units } => {
            let bytes = disk.blobs.get(&BlobName::new(id, BlobKind::Text).file_name())?;
            text_from_blob(bytes, units, hash).map(Content::Text)
        }
        Where::Image { width, height } => {
            let bytes = disk.blobs.get(&BlobName::new(id, BlobKind::Pixels).file_name())?;
            image_from_file(BlobKind::Pixels, bytes, id, width, height).map(Content::Image)
        }
    }
}

const SYNC: [u8; 8] = [0xF7, 0x1C, 0x9A, 0x03, 0x5E, 0xD2, 0x68, 0xB4];

/// A history over the engine, a clock and a label per item.
struct Sim {
    h: History,
    e: Engine,
    now: Time,
    labels: HashMap<ItemId, String>,
}

/// The content each label stands for: unique, and no label's text inside another's.
fn text_of(label: &str) -> String {
    format!("<{label}>内容𠀀</{label}>")
}

/// A text longer than the log keeps inline.
fn big_text_of(label: &str) -> String {
    text_of(label).repeat(700)
}

impl Sim {
    fn new(settings: ClipSettings) -> Sim {
        let sync = Sync::new(SYNC).unwrap();
        let disk = Disk { log: LogHead { sync }.encode().to_vec(), blobs: BTreeMap::new() };
        let e = Engine { disk, sync, ledger: Ledger::new(), queue: VecDeque::new(), cause: Cause::Delete, x: Exec::default(), lazy: false };
        Sim { h: History::new(settings), e, now: T0, labels: HashMap::new() }
    }

    fn copy(&mut self, label: &str, clip: &FakeClip) {
        if let ft_clip_core::capture::Decision::Added(id) = self.h.collect(clip, self.now, &mut self.e) {
            self.labels.insert(id, label.to_string());
        }
    }

    fn text(&mut self, label: &str) {
        self.copy(label, &FakeClip::new().text(&text_of(label)));
    }

    fn big(&mut self, label: &str) {
        self.copy(label, &FakeClip::new().text(&big_text_of(label)));
    }

    fn image(&mut self, label: &str, seed: u8) {
        self.copy(label, &FakeClip::new().image(picture(seed, 16, 16)));
    }

    fn files(&mut self, label: &str, paths: &[(&str, PathKind)]) {
        self.copy(label, &FakeClip::new().files(paths));
    }

    fn id(&self, label: &str) -> ItemId {
        self.known(label).unwrap_or_else(|| panic!("no item {label}"))
    }

    /// The item of a label; `None` when a crash came before it was added.
    fn known(&self, label: &str) -> Option<ItemId> {
        self.labels.iter().find(|(_, l)| *l == label).map(|(id, _)| *id)
    }

    fn pin(&mut self, label: &str) {
        if let Some(id) = self.known(label) {
            let _ = self.h.pin(id, self.now, &mut self.e);
        }
    }

    fn unpin(&mut self, label: &str) {
        if let Some(id) = self.known(label) {
            let _ = self.h.unpin(id, self.now, &mut self.e);
        }
    }

    fn delete(&mut self, label: &str) {
        self.e.cause = Cause::Delete;
        if let Some(id) = self.known(label) {
            let _ = self.h.delete(id, self.now, &mut self.e);
        }
    }

    fn clear(&mut self) {
        self.e.cause = Cause::Clear;
        let _ = self.h.clear(Clear { kind: None, pinned_too: false }, self.now, &mut self.e);
    }

    /// The user looks at the history.
    fn look(&mut self) {
        self.e.cause = Cause::Expiry;
        let _ = self.h.at(self.now, &mut self.e);
    }
}

// ---- reading a disk back ------------------------------------------------------------------------------------

/// A store that keeps nothing, for reading zones.
struct Untouched;

impl Store for Untouched {
    fn holds(&self, _: ItemId, _: &Content) -> bool {
        false
    }
    fn record(&mut self, _: &Change, _: Option<&Content>) -> Result<(), StoreFailed> {
        Ok(())
    }
}

fn unlimited() -> ClipSettings {
    ClipSettings { max_items: u32::MAX, retention_days: u32::MAX, image_total: u64::MAX, ..ClipSettings::default() }
}

type Zones = (Vec<String>, Vec<String>);

/// The zones the log holds, as they are: nothing is expired or evicted by the look.
fn zones(loaded: &Loaded, labels: &HashMap<ItemId, String>) -> Zones {
    let mut h = loaded.history(unlimited());
    let v = h.at(Time(i64::MIN), &mut Untouched);
    let label = |e: &Entry| labels.get(&e.id()).cloned().unwrap_or_else(|| format!("#{}", e.id().0));
    (v.pinned().map(label).collect(), v.normal().map(label).collect())
}

/// Runs recovery on a disk; `crash` stops it part way. Returns how many steps recovery had.
fn recover(disk: &mut Disk, crash: Option<Crash>) -> usize {
    let loaded = disk.load();
    let steps = loaded.recovery_steps(disk.log.len() as u64);
    let mut x = Exec { crash, ..Exec::default() };
    for s in &steps {
        if !x.run(disk, s) {
            break;
        }
    }
    steps.len()
}

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

// ---- the tables ---------------------------------------------------------------------------------------------

/// One interrupted state: `after` steps of the operation are done, then the next is cut to `cut` bytes or not
/// done at all.
struct Row {
    after: usize,
    cut: Option<usize>,
    pinned: &'static [&'static str],
    normal: &'static [&'static str],
    /// Kills waiting at the next start.
    kills: usize,
    /// Blob files the sweep deletes at the next start.
    sweep: usize,
    /// Content that must be gone from the disk once recovery is done.
    gone: &'static [&'static str],
}

const fn row(after: usize, pinned: &'static [&'static str], normal: &'static [&'static str], kills: usize, sweep: usize) -> Row {
    Row { after, cut: None, pinned, normal, kills, sweep, gone: &[] }
}

const fn torn(after: usize, cut: usize, pinned: &'static [&'static str], normal: &'static [&'static str], sweep: usize) -> Row {
    Row { after, cut: Some(cut), pinned, normal, kills: 0, sweep, gone: &[] }
}

impl Row {
    const fn gone(self, gone: &'static [&'static str]) -> Row {
        Row { gone, ..self }
    }
}

/// Runs `setup`, then `op` interrupted at each row's place; checks the steps `op` takes, and for each row the
/// zones, the kills and the sweep at the next start; then interrupts recovery at each of its steps, finishes it,
/// and checks that the zones are the same, nothing is left to do, and the content of `gone` is off the disk.
fn table(settings: ClipSettings, setup: impl Fn(&mut Sim), op: impl Fn(&mut Sim), steps: &[&str], rows: &[Row]) {
    let mut r = Sim::new(settings);
    setup(&mut r);
    let base = r.e.x.done;
    op(&mut r);
    assert_eq!(r.e.x.trace[base..], *steps, "the operation's steps");
    let labels = r.labels.clone();
    for row in rows {
        let mut s = Sim::new(settings);
        s.e.x.crash = Some(Crash { after: base + row.after, cut: row.cut });
        setup(&mut s);
        op(&mut s);
        let disk = s.e.disk.clone();
        let loaded = disk.load();
        let at = format!("after {} steps, cut {:?}", row.after, row.cut);
        let want = (strings(row.pinned), strings(row.normal));
        assert_eq!(zones(&loaded, &labels), want, "zones {at}");
        assert_eq!(loaded.kills.len(), row.kills, "kills waiting {at}");
        assert_eq!(loaded.sweep.len(), row.sweep, "sweep {at}");

        let n = recover(&mut disk.clone(), None);
        for k in 0..=n {
            let mut d = disk.clone();
            recover(&mut d, Some(Crash { after: k, cut: None }));
            recover(&mut d, None);
            let done = d.load();
            assert_eq!(zones(&done, &labels), want, "zones after recovery cut at {k}, {at}");
            assert!(done.kills.is_empty() && done.sweep.is_empty(), "recovery finished, cut at {k}, {at}");
            assert_eq!(done.clean_end, d.log.len() as u64, "no torn tail after recovery, {at}");
            for g in row.gone {
                assert!(!d.holds_text(&text_of(g)), "{g} is off the disk, {at}");
            }
        }
    }
}

/// The length of the operation's first append, for cutting it.
fn appended_len(settings: ClipSettings, setup: impl Fn(&mut Sim), op: impl Fn(&mut Sim)) -> usize {
    let before = steps_before_append(&settings, &setup, &op);
    let mut r = Sim::new(settings);
    setup(&mut r);
    r.e.x.crash = Some(Crash { after: r.e.x.done + before + 1, cut: None });
    let start = r.e.disk.log.len();
    op(&mut r);
    r.e.disk.log.len() - start
}

/// How many steps of the operation come before its first append.
fn steps_before_append(settings: &ClipSettings, setup: &impl Fn(&mut Sim), op: &impl Fn(&mut Sim)) -> usize {
    let mut r = Sim::new(*settings);
    setup(&mut r);
    let base = r.e.x.done;
    op(&mut r);
    r.e.x.trace[base..].iter().position(|s| *s == "append").unwrap()
}

/// Rows that cut the operation's first append at each byte boundary of interest: in the header, at its end, in
/// the payload, one byte short. The log keeps what it had: zones `pinned`, `normal`, and `sweep` files to delete.
fn torn_rows(len: usize, after: usize, pinned: &'static [&'static str], normal: &'static [&'static str], sweep: usize) -> Vec<Row> {
    [1, 8, 27, 28, 29, len / 2, len - 4, len - 1].iter().map(|&c| torn(after, c, pinned, normal, sweep)).collect()
}

fn with(mut rows: Vec<Row>, more: Vec<Row>) -> Vec<Row> {
    rows.extend(more);
    rows
}

// REQ-207, REQ-246: a capture of a short text is one append; until it is whole, the history is as before.
#[test]
fn req_207_capture_of_inline_text_interrupted() {
    let s = ClipSettings::default();
    let setup = |m: &mut Sim| m.text("A");
    let op = |m: &mut Sim| m.text("B");
    let len = appended_len(s, setup, op);
    let rows = with(torn_rows(len, 0, &[], &["A"], 0), vec![row(0, &[], &["A"], 0, 0).gone(&["B"]), row(1, &[], &["B", "A"], 0, 0)]);
    table(s, setup, op, &["append"], &rows);
}

// REQ-207, plan 1.3: a large text goes to its blob first; a blob with no addition is an orphan the sweep deletes.
#[test]
fn req_207_capture_of_large_text_interrupted() {
    let s = ClipSettings::default();
    let setup = |m: &mut Sim| m.text("A");
    let op = |m: &mut Sim| m.big("B");
    let len = appended_len(s, setup, op);
    let rows = with(
        torn_rows(len, 2, &[], &["A"], 1),
        vec![
            row(0, &[], &["A"], 0, 0),
            Row { after: 0, cut: Some(100), pinned: &[], normal: &["A"], kills: 0, sweep: 1, gone: &["B"] },
            row(1, &[], &["A"], 0, 1).gone(&["B"]),
            row(2, &[], &["A"], 0, 1).gone(&["B"]),
            row(3, &[], &["B", "A"], 0, 0),
        ],
    );
    table(s, setup, op, &["write", "rename", "append"], &rows);
}

// REQ-207, REQ-243: an image's pixels go first; until the addition is whole the history is as before.
#[test]
fn req_207_capture_of_image_interrupted() {
    let s = ClipSettings::default();
    let setup = |m: &mut Sim| m.text("A");
    let op = |m: &mut Sim| m.image("I", 7);
    let len = appended_len(s, setup, op);
    let rows = with(
        torn_rows(len, 2, &[], &["A"], 1),
        vec![row(0, &[], &["A"], 0, 0), row(1, &[], &["A"], 0, 1), row(2, &[], &["A"], 0, 1), row(3, &[], &["I", "A"], 0, 0)],
    );
    table(s, setup, op, &["write", "rename", "append"], &rows);
}

const P1: &str = "D:\\x\\1.txt";
const P2: &str = "D:\\x\\2.txt";

/// The paths of a file item as the disk holds them after recovery.
fn paths_after(disk: &Disk, label_id: ItemId) -> Vec<String> {
    let loaded = disk.load();
    match read_back(disk, &loaded.ledger, loaded.head.sync, label_id) {
        Some(Content::Files(f)) => f.paths().iter().map(|p| p.path.clone()).collect(),
        _ => panic!("not a file item"),
    }
}

// CD-09, REQ-225: a refresh by a copy of a file item carries the new order; the refresh it supersedes is killed.
// Interrupted, the item keeps the order of the newest whole record, and recovery finishes the supersession.
#[test]
fn cd_09_file_refresh_interrupted() {
    let s = ClipSettings::default();
    let setup = |m: &mut Sim| {
        m.files("F", &[(P1, PathKind::File), (P2, PathKind::File)]);
        m.text("mid");
        m.files("F", &[(P2, PathKind::File), (P1, PathKind::File)]);
    };
    let op = |m: &mut Sim| m.files("F", &[(P1, PathKind::File), (P2, PathKind::File)]);
    let rows = vec![
        row(0, &[], &["F", "mid"], 0, 0),
        torn(0, 40, &[], &["F", "mid"], 0),
        row(1, &[], &["F", "mid"], 1, 0),
        row(2, &[], &["F", "mid"], 1, 0),
        row(3, &[], &["F", "mid"], 0, 0),
    ];
    table(s, setup, op, &["append", "zero", "overwrite"], &rows);

    // The order is the newest whole record's, before and after recovery.
    for (after, want) in [(0, [P2, P1]), (1, [P1, P2]), (2, [P1, P2]), (3, [P1, P2])] {
        let mut m = Sim::new(s);
        setup(&mut m);
        let id = m.id("F");
        m.e.x.crash = Some(Crash { after: m.e.x.done + after, cut: None });
        op(&mut m);
        let mut d = m.e.disk.clone();
        assert_eq!(paths_after(&d, id), want, "paths after {after} steps");
        recover(&mut d, None);
        assert_eq!(paths_after(&d, id), want, "paths after {after} steps and recovery");
    }
}

// CT-05, REQ-290, REQ-243: a delete names the item first; from then on it is gone at every start, and recovery
// finishes zeroing its record and deleting its pixel files.
#[test]
fn ct_05_delete_of_image_interrupted() {
    let s = ClipSettings::default();
    let setup = |m: &mut Sim| {
        m.text("A");
        m.image("I", 3);
        m.text("B");
    };
    let op = |m: &mut Sim| m.delete("I");
    let len = appended_len(s, setup, op);
    let rows = with(
        torn_rows(len, 0, &[], &["B", "I", "A"], 0),
        vec![
            row(0, &[], &["B", "I", "A"], 0, 0),
            row(1, &[], &["B", "A"], 1, 0),
            row(2, &[], &["B", "A"], 1, 0),
            row(3, &[], &["B", "A"], 1, 0),
            row(4, &[], &["B", "A"], 0, 0),
            row(5, &[], &["B", "A"], 0, 0),
        ],
    );
    table(s, setup, op, &["append", "zero", "overwrite", "delete", "delete"], &rows);
    // Once named, its pixels are off the disk after recovery.
    let mut m = Sim::new(s);
    setup(&mut m);
    m.e.x.crash = Some(Crash { after: m.e.x.done + 1, cut: None });
    op(&mut m);
    let mut d = m.e.disk.clone();
    let px = picture(3, 16, 16);
    assert!(d.holds_bytes(&px.pixels()[..64]));
    recover(&mut d, None);
    assert!(!d.holds_bytes(&px.pixels()[..64]), "the deleted image's pixels are gone");
}

// CT-06, REQ-290: a deleted large text leaves no trace once its intent is kept.
#[test]
fn ct_06_delete_of_large_text_interrupted() {
    let s = ClipSettings::default();
    let setup = |m: &mut Sim| {
        m.big("L");
        m.text("A");
    };
    let op = |m: &mut Sim| m.delete("L");
    let rows = vec![
        row(0, &[], &["A", "L"], 0, 0),
        row(1, &[], &["A"], 1, 0).gone(&["L"]),
        row(2, &[], &["A"], 1, 0).gone(&["L"]),
        row(3, &[], &["A"], 1, 0).gone(&["L"]),
        row(4, &[], &["A"], 0, 0).gone(&["L"]),
    ];
    table(s, setup, op, &["append", "zero", "overwrite", "delete"], &rows);
}

// CT-08, CT-09, REQ-293: a clear of 1,000 items is one intent; however far its kills got, the normal zone is
// empty at the next start, the pinned item stays, and recovery kills the rest.
#[test]
fn ct_09_clear_of_1000_items_interrupted() {
    let s = ClipSettings::default();
    let setup = |m: &mut Sim| {
        m.text("P");
        m.pin("P");
        for i in 0..1000 {
            m.text(&format!("n{i}"));
        }
    };
    let op = |m: &mut Sim| m.clear();
    let mut r = Sim::new(s);
    setup(&mut r);
    let base = r.e.x.done;
    op(&mut r);
    let steps = &r.e.x.trace[base..];
    assert_eq!(steps.len(), 1 + 2 * 1000);
    assert_eq!(steps[0], "append");
    assert!(steps[1..].chunks(2).all(|c| c == ["zero", "overwrite"]));

    let before: Vec<String> = (0..1000).rev().map(|i| format!("n{i}")).collect();
    let labels = r.labels.clone();
    // Kills waiting after k steps: an item whose header is not yet dead is still waiting.
    for (after, kills) in [(0, 0), (1, 1000), (2, 1000), (3, 999), (1000, 501), (1999, 1), (2000, 1), (2001, 0)] {
        let mut m = Sim::new(s);
        m.e.x.crash = Some(Crash { after: base + after, cut: None });
        setup(&mut m);
        op(&mut m);
        let loaded = m.e.disk.load();
        let want_normal = if after == 0 { before.clone() } else { Vec::new() };
        assert_eq!(zones(&loaded, &labels), (strings(&["P"]), want_normal.clone()), "after {after}");
        assert_eq!(loaded.kills.len(), kills, "kills waiting after {after}");
        // Recovery, cut part way at a few places, then finished.
        let mut d = m.e.disk.clone();
        let n = recover(&mut d.clone(), None);
        for k in [0, 1, n / 2, n.saturating_sub(1), n] {
            let mut e = d.clone();
            recover(&mut e, Some(Crash { after: k, cut: None }));
            recover(&mut e, None);
            let done = e.load();
            assert_eq!(zones(&done, &labels), (strings(&["P"]), want_normal.clone()));
            assert!(done.kills.is_empty());
        }
        recover(&mut d, None);
        if after > 0 {
            assert!(!d.holds_text(&text_of("n0")) && !d.holds_text(&text_of("n999")));
            assert!(d.holds_text(&text_of("P")));
        }
    }
}

// CG-10, REQ-241, REQ-232: an addition that evicts carries the eviction in its own record, so the two can never
// be split by a crash; the evicted item's kill follows.
#[test]
fn cg_10_eviction_during_an_add_interrupted() {
    let s = ClipSettings { image_total: 3 * 16 * 16 * 4, ..ClipSettings::default() };
    let setup = |m: &mut Sim| {
        m.image("I1", 1);
        m.image("I2", 2);
        m.image("I3", 3);
    };
    let op = |m: &mut Sim| m.image("I4", 4);
    let len = appended_len(s, setup, op);
    let rows = with(
        torn_rows(len, 2, &[], &["I3", "I2", "I1"], 1),
        vec![
            row(0, &[], &["I3", "I2", "I1"], 0, 0),
            row(1, &[], &["I3", "I2", "I1"], 0, 1),
            row(2, &[], &["I3", "I2", "I1"], 0, 1),
            row(3, &[], &["I4", "I3", "I2"], 1, 0),
            row(4, &[], &["I4", "I3", "I2"], 1, 0),
            row(5, &[], &["I4", "I3", "I2"], 1, 0),
            row(6, &[], &["I4", "I3", "I2"], 0, 0),
            row(7, &[], &["I4", "I3", "I2"], 0, 0),
        ],
    );
    table(s, setup, op, &["write", "rename", "append", "zero", "overwrite", "delete", "delete"], &rows);
}

// CL-03, REQ-289: an unpin that pushes the normal zone over 最大条数 names the evicted item in its own record.
#[test]
fn cl_03_unpin_with_eviction_interrupted() {
    let s = ClipSettings { max_items: 3, ..ClipSettings::default() };
    let setup = |m: &mut Sim| {
        for t in ["T1", "T2", "T3", "T4"] {
            m.text(t);
        }
        m.pin("T2");
        m.text("T5");
        m.text("T6");
    };
    let op = |m: &mut Sim| m.unpin("T2");
    let len = appended_len(s, setup, op);
    let rows = with(
        torn_rows(len, 0, &["T2"], &["T6", "T5", "T4"], 0),
        vec![
            row(0, &["T2"], &["T6", "T5", "T4"], 0, 0),
            row(1, &[], &["T2", "T6", "T5"], 1, 0).gone(&["T4"]),
            row(2, &[], &["T2", "T6", "T5"], 1, 0).gone(&["T4"]),
            row(3, &[], &["T2", "T6", "T5"], 0, 0).gone(&["T4"]),
        ],
    );
    table(s, setup, op, &["append", "zero", "overwrite"], &rows);
}

// CL-05, REQ-234: the first look that finds an item expired writes its removal; from then on it never comes back.
#[test]
fn cl_05_expiry_interrupted() {
    let s = ClipSettings { retention_days: 1, ..ClipSettings::default() };
    let setup = |m: &mut Sim| {
        m.text("E1");
        m.now = T0.plus(Time::DAY / 2);
        m.text("E2");
        m.now = T0.plus(Time::DAY + MINUTE);
    };
    let op = |m: &mut Sim| m.look();
    let rows = vec![
        row(0, &[], &["E2", "E1"], 0, 0),
        torn(0, 30, &[], &["E2", "E1"], 0),
        row(1, &[], &["E2"], 1, 0).gone(&["E1"]),
        row(2, &[], &["E2"], 1, 0).gone(&["E1"]),
        row(3, &[], &["E2"], 0, 0).gone(&["E1"]),
    ];
    table(s, setup, op, &["append", "zero", "overwrite"], &rows);
}

// Plan 1.3, kills first in first out: an item evicted by an addition, then the addition deleted at once. Killing
// the addition zeroes its eviction list, so the evicted item must be processed first; at no crash point does it
// come back.
#[test]
fn req_290_kills_run_in_intent_order() {
    let s = ClipSettings { max_items: 1, ..ClipSettings::default() };
    let setup = |m: &mut Sim| m.text("A");
    let op = |m: &mut Sim| {
        m.text("B");
        m.delete("B");
    };
    let rows = vec![
        row(0, &[], &["A"], 0, 0),
        row(1, &[], &["B"], 1, 0),
        row(2, &[], &["B"], 1, 0),
        row(3, &[], &["B"], 0, 0).gone(&["A"]),
        row(4, &[], &[], 1, 0).gone(&["A", "B"]),
        row(5, &[], &[], 1, 0).gone(&["A", "B"]),
        row(6, &[], &[], 0, 0).gone(&["A", "B"]),
    ];
    table(s, setup, op, &["append", "zero", "overwrite", "append", "zero", "overwrite"], &rows);
}

// REQ-234, plan 1.3: kills can lag behind new records. A refresh with paths that also names an expired item is
// superseded before the expired item's kill ran; the kills keep their order, at run time and in recovery, so
// the record holding the intent is zeroed only after the item it names, and the item never comes back.
#[test]
fn req_234_kills_keep_their_order_behind_new_records() {
    let s = ClipSettings { retention_days: 1, ..ClipSettings::default() };
    let setup = |m: &mut Sim| {
        m.text("X");
        m.now = T0.plus(Time::DAY / 2);
        m.files("F", &[(P1, PathKind::File), (P2, PathKind::File)]);
        m.now = T0.plus(Time::DAY + MINUTE);
        m.e.lazy = true;
        // This refresh names X, expired, in its removal list; X's kill waits.
        m.files("F", &[(P2, PathKind::File), (P1, PathKind::File)]);
    };
    let op = |m: &mut Sim| {
        m.files("F", &[(P1, PathKind::File), (P2, PathKind::File)]);
        m.e.drain();
    };
    let rows = vec![
        row(0, &[], &["F"], 1, 0).gone(&["X"]),
        row(1, &[], &["F"], 2, 0).gone(&["X"]),
        row(2, &[], &["F"], 2, 0).gone(&["X"]),
        row(3, &[], &["F"], 1, 0).gone(&["X"]),
        row(4, &[], &["F"], 1, 0).gone(&["X"]),
        row(5, &[], &["F"], 0, 0).gone(&["X"]),
    ];
    table(s, setup, op, &["append", "zero", "overwrite", "zero", "overwrite"], &rows);
}

// ---- restart, failed writes, damage --------------------------------------------------------------------------

/// Everything REQ-207 lists, per item.
fn entries(loaded: &Loaded) -> Vec<(ItemId, ft_clip_core::model::Zone, Time, ft_clip_core::model::SourceId, u64, ft_clip_core::model::Measure)> {
    let mut h = loaded.history(unlimited());
    let v = h.at(Time(i64::MIN), &mut Untouched);
    v.pinned().chain(v.normal()).map(|e| (e.id(), e.zone(), e.last_used(), e.source(), e.hash().0, e.measure())).collect()
}

fn mixed() -> Sim {
    let mut m = Sim::new(ClipSettings::default());
    m.text("A");
    m.now = T0.plus(MINUTE);
    m.big("L");
    m.copy("S", &FakeClip::new().units(vec![0x61, 0xD800, 0x62]).source(ft_clip_core::model::SourceId(7)));
    m.image("I", 9);
    m.files("F", &[(P1, PathKind::File), ("D:\\资料\\文件夹", PathKind::Folder), ("D:\\gone", PathKind::Unknown)]);
    m.pin("A");
    m.now = T0.plus(2 * MINUTE);
    m.files("F", &[("D:\\gone", PathKind::Unknown), (P1, PathKind::File), ("D:\\资料\\文件夹", PathKind::Folder)]);
    m.pin("I");
    m
}

// CR-01, REQ-207: content, kind, time, source, pinned state and the order of both zones survive a restart.
#[test]
fn req_207_restart_keeps_every_item() {
    let mut m = mixed();
    let loaded = m.e.disk.load();
    assert!(loaded.kills.is_empty() && loaded.sweep.is_empty());
    assert_eq!(zones(&loaded, &m.labels), (strings(&["A", "I"]), strings(&["F", "S", "L"])));
    let v = m.h.at(Time(i64::MIN), &mut Untouched);
    let want: Vec<_> = v.pinned().chain(v.normal()).map(|e| (e.id(), e.zone(), e.last_used(), e.source(), e.hash().0, e.measure())).collect();
    assert_eq!(entries(&loaded), want);
    for (id, label) in &m.labels {
        let c = read_back(&m.e.disk, &loaded.ledger, loaded.head.sync, *id).unwrap_or_else(|| panic!("{label} reads back"));
        let same = read_back(&m.e.disk, &m.e.ledger, m.e.sync, *id).unwrap();
        assert!(c.same_as(&same, &Lexical), "{label}");
    }
    // REQ-220: the lone surrogate is kept as it was read.
    match read_back(&m.e.disk, &loaded.ledger, loaded.head.sync, m.id("S")) {
        Some(Content::Text(t)) => assert_eq!(t.units(), [0x61, 0xD800, 0x62]),
        _ => panic!("S is text"),
    }
    // CD-09: the file item has the newest order.
    assert_eq!(paths_after(&m.e.disk, m.id("F")), ["D:\\gone", P1, "D:\\资料\\文件夹"]);
}

// REQ-246: an append that fails is cut back; the history and the disk are as before.
#[test]
fn req_246_a_failed_append_changes_nothing() {
    let mut m = Sim::new(ClipSettings::default());
    m.text("A");
    let before = m.e.disk.clone();
    m.e.x.fail_append = true;
    m.text("B");
    assert_eq!(m.e.disk.log, before.log);
    assert_eq!(zones(&m.e.disk.load(), &m.labels), (vec![], strings(&["A"])));
    m.delete("A");
    assert_eq!(m.e.disk.log, before.log, "a delete that cannot be kept changes nothing either");
    m.e.x.fail_append = false;
    m.text("C");
    assert_eq!(zones(&m.e.disk.load(), &m.labels), (vec![], strings(&["C", "A"])));
}

// REQ-246: a blob that cannot be written stops the capture before its record.
#[test]
fn req_246_a_failed_blob_write_changes_nothing() {
    let mut m = Sim::new(ClipSettings::default());
    m.text("A");
    let before = m.e.disk.clone();
    m.e.x.fail_write = true;
    m.big("L");
    m.image("I", 1);
    assert_eq!(m.e.disk.log, before.log);
    assert!(m.e.disk.blobs.is_empty());
    assert_eq!(m.h.at(T0, &mut Untouched).normal().count(), 1);
}

// REQ-247: damage to one item's addition drops that item and its later records; every other item loads.
#[test]
fn req_247_damage_costs_only_the_damaged_item() {
    let m = mixed();
    let loaded = m.e.disk.load();
    let span = loaded.ledger.get(m.id("S")).unwrap().add;
    let mut d = m.e.disk.clone();
    d.log[span.at as usize + 40] ^= 0x10;
    let damaged = d.load();
    assert_eq!(damaged.damage.torn, 1);
    assert_eq!(damaged.damage.dropped, 1);
    assert_eq!(zones(&damaged, &m.labels), (strings(&["A", "I"]), strings(&["F", "L"])));

    // A header damaged in the middle: the reader resynchronises on the next record.
    let mut d = m.e.disk.clone();
    d.log[span.at as usize + 12] ^= 0x01;
    let damaged = d.load();
    assert!(damaged.damage.skipped_bytes > 0);
    assert_eq!(zones(&damaged, &m.labels), (strings(&["A", "I"]), strings(&["F", "L"])));

    // A large text whose blob is missing is dropped; an image whose pixels are missing stays, unavailable.
    let mut d = m.e.disk.clone();
    d.blobs.remove(&BlobName::new(m.id("L"), BlobKind::Text).file_name());
    d.blobs.remove(&BlobName::new(m.id("I"), BlobKind::Pixels).file_name());
    let damaged = d.load();
    assert_eq!(zones(&damaged, &m.labels), (strings(&["A", "I"]), strings(&["F", "S"])));
    assert!(damaged.unavailable.contains(&m.id("I")));
    assert_eq!(damaged.damage.dropped, 1);
}

// REQ-243: a pixel file of the wrong length is unavailable at load; one whose rows fail their checksum does not
// read back, so it neither previews nor dedupes; a thumbnail is rebuilt when missing or of the wrong length.
#[test]
fn req_243_damaged_pixels_are_unavailable() {
    let m = mixed();
    let id = m.id("I");
    let px = BlobName::new(id, BlobKind::Pixels).file_name();
    let loaded = m.e.disk.load();
    assert_eq!(loaded.thumbs, [id], "no thumbnail was written yet");

    let mut d = m.e.disk.clone();
    d.blobs.get_mut(&px).unwrap().pop();
    assert!(d.load().unavailable.contains(&id));

    let mut d = m.e.disk.clone();
    let last = d.blobs[&px].len() - 1;
    d.blobs.get_mut(&px).unwrap()[last] ^= 1;
    let l = d.load();
    assert!(!l.unavailable.contains(&id), "the length is right");
    assert!(read_back(&d, &l.ledger, l.head.sync, id).is_none(), "but the rows fail their checksum");

    let mut d = m.e.disk.clone();
    d.blobs.insert(BlobName::new(id, BlobKind::Thumb).file_name(), vec![0; 10]);
    let l = d.load();
    assert_eq!(l.sweep, [BlobName::new(id, BlobKind::Thumb).file_name()]);
    assert_eq!(l.thumbs, [id]);
}

// Plan 1.3, sweep: temporary files and blobs of no item are deleted; names the store does not write are left.
#[test]
fn req_247_sweep_deletes_orphans_only() {
    let m = mixed();
    let mut d = m.e.disk.clone();
    for name in ["99.px", "99.px.tmp", "5.txt.tmp", "0099.px", "notes.txt", "7.png"] {
        d.blobs.insert(name.to_string(), vec![1, 2, 3]);
    }
    // A text blob beside an image item, and a pixel file beside a text item.
    d.blobs.insert(BlobName::new(m.id("I"), BlobKind::Text).file_name(), vec![0; 4]);
    d.blobs.insert(BlobName::new(m.id("A"), BlobKind::Pixels).file_name(), vec![0; 4]);
    let l = d.load();
    let mut want = vec![
        "99.px".to_string(),
        "99.px.tmp".to_string(),
        "5.txt.tmp".to_string(),
        BlobName::new(m.id("I"), BlobKind::Text).file_name(),
        BlobName::new(m.id("A"), BlobKind::Pixels).file_name(),
    ];
    want.sort_by_key(|n| BlobName::parse(n).unwrap());
    assert_eq!(l.sweep, want);
    assert!(l.next_id.0 >= 100, "ids above every blob seen");
}

// REQ-207, ids are never reused: not after a delete, a restart or a compaction.
#[test]
fn req_207_ids_are_never_reused() {
    let mut m = Sim::new(ClipSettings::default());
    m.text("A");
    m.text("B");
    let b = m.id("B");
    m.delete("B");
    let loaded = m.e.disk.load();
    let mut h = loaded.history(ClipSettings::default());
    let mut e = Untouched;
    let d = h.collect(&FakeClip::new().text("C"), T0, &mut e);
    assert_eq!(d, ft_clip_core::capture::Decision::Added(ItemId(b.0 + 1)));
    let compacted = compact(&m.e.disk.log, &m.e.disk.listing(), Sync::new([9, 9, 9, 9, 9, 9, 9, 1]).unwrap()).unwrap();
    let again = load(&compacted, &[]).unwrap();
    assert_eq!(again.next_id, ItemId(b.0 + 1));
}

// ---- compaction ---------------------------------------------------------------------------------------------

// Plan 1.3: a compacted log loads to the same zones, items, content, sources and window position, and is shorter.
#[test]
fn req_207_compaction_keeps_the_history() {
    let mut m = mixed();
    for i in 0..30 {
        m.text(&format!("x{i}"));
        m.delete(&format!("x{i}"));
    }
    m.files("F", &[(P1, PathKind::File), ("D:\\gone", PathKind::Unknown), ("D:\\资料\\文件夹", PathKind::Folder)]);
    m.unpin("A");
    let state = Record::State { at: ft_common::placement::PointPx { x: -1200, y: 340 } };
    let source = Record::Source { id: ft_clip_core::model::SourceId(7), name: "编辑器".to_string() };
    for r in [&source, &state] {
        let at = m.e.disk.log.len() as u64;
        m.e.disk.log.extend(ft_clip_core::store::ledger::record_frame(m.e.sync, r).unwrap());
        assert!(m.e.ledger.appended(at, 0, r).is_empty());
    }
    let before = m.e.disk.load();
    assert!(before.kills.is_empty());
    assert!(compaction_due(m.e.disk.log.len() as u64, before.ledger.live_bytes(), true));
    let new_sync = Sync::new([1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
    let out = compact(&m.e.disk.log, &m.e.disk.listing(), new_sync).unwrap();
    assert!(out.len() < m.e.disk.log.len());
    let mut d = m.e.disk.clone();
    d.log = out;
    let after = d.load();
    assert_eq!(after.head.sync, new_sync);
    assert_eq!(zones(&after, &m.labels), zones(&before, &m.labels));
    assert_eq!(entries(&after), entries(&before));
    assert_eq!(after.sources.get(&7).map(String::as_str), Some("编辑器"));
    assert_eq!(after.state, Some(ft_common::placement::PointPx { x: -1200, y: 340 }));
    assert_eq!(after.next_id, before.next_id);
    for id in m.labels.keys().filter(|id| before.ledger.get(**id).is_some()) {
        let a = read_back(&d, &after.ledger, after.head.sync, *id).unwrap();
        let b = read_back(&m.e.disk, &before.ledger, before.head.sync, *id).unwrap();
        assert!(a.same_as(&b, &Lexical));
    }
    assert_eq!(paths_after(&d, m.id("F")), [P1, "D:\\gone", "D:\\资料\\文件夹"]);
    assert!(after.kills.is_empty() && after.sweep.is_empty());
}

// Plan 1.3: no compaction while a kill waits.
#[test]
fn req_290_compaction_waits_for_kills() {
    let mut m = Sim::new(ClipSettings::default());
    m.text("A");
    m.text("B");
    m.e.x.crash = Some(Crash { after: m.e.x.done + 1, cut: None });
    m.delete("B");
    let r = compact(&m.e.disk.log, &m.e.disk.listing(), Sync::new([1, 2, 3, 4, 5, 6, 7, 8]).unwrap());
    assert_eq!(r.err(), Some(CompactError::Pending));
}

// Plan 1.3: compaction is due when what it gives back exceeds half of the log, a quarter at start.
#[test]
fn compaction_is_due_past_half_or_a_quarter_at_start() {
    // A log of 1,048 bytes: 48 of head, the rest records. Running: more than 524 bytes to give back.
    assert!(!compaction_due(1048, 476, false));
    assert!(compaction_due(1048, 475, false));
    // At start: more than 262.
    assert!(!compaction_due(1048, 738, true));
    assert!(compaction_due(1048, 737, true));
    assert!(!compaction_due(48, 0, true), "an empty log");
    let mut m = Sim::new(ClipSettings::default());
    for i in 0..20 {
        m.text(&format!("y{i}"));
    }
    m.clear();
    let l = m.e.disk.load();
    assert!(compaction_due(m.e.disk.log.len() as u64, l.ledger.live_bytes(), false));
}

// REQ-220, WIN-206: a text body survives the blob round trip unit for unit; a damaged blob does not read back.
#[test]
fn req_220_text_blob_round_trip() {
    let units: Vec<u16> = "a\r\nb\n\tc  👨\u{200d}👩\u{200d}👧 émoji 𠀀".encode_utf16().chain([0xDC00, 0xD800]).collect();
    let t = TextBody::new(units.clone());
    let hash = Content::Text(t.clone()).hash();
    let bytes = ft_clip_core::store::blob::text_blob(&t);
    assert_eq!(text_from_blob(&bytes, units.len() as u32, hash).unwrap().units(), units);
    let mut bad = bytes.clone();
    bad[3] ^= 0x40;
    assert!(text_from_blob(&bad, units.len() as u32, hash).is_none());
    assert!(text_from_blob(&bytes[1..], units.len() as u32, hash).is_none());
}
