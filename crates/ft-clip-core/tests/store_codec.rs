//! The record codec of the store as bytes (plan 1.3; phase 3 of plan 4.4, "codec round trips, torn records,
//! damaged records"): round trips of every record kind at the largest sizes the settings allow, every prefix of
//! a log, every bit of a log flipped, hostile and malformed payloads, the file head, the blob files.

use ft_clip_core::content::{Alpha, Content, FilePath, FilesBody, ImageBody, PathKind, TextBody, TextShape};
use ft_clip_core::history::{Change, Op};
use ft_clip_core::model::{metered, ContentHash, ItemId, Measure, SourceId, Time};
use ft_clip_core::settings::{ClipSettings, PIN_LIMIT};
use ft_clip_core::store::blob::{
    image_from_file, pixel_file, pixel_file_len, text_blob, text_from_blob, thumb_size, BlobKind, BlobName, PixelCheck, PixelHead,
    PIXEL_HEAD_LEN,
};
use ft_clip_core::store::crc::{crc32, Crc32};
use ft_clip_core::store::frame::{frame, Header, Liveness, LogHead, Scanned, Scanner, Sync, Unreadable, HEADER_LEN, LOG_HEAD_LEN, TRAILER_LEN};
use ft_clip_core::store::ledger::{record_frame, Ledger, Step};
use ft_clip_core::store::load::load;
use ft_clip_core::store::record::{Body, Cause, Malformed, Mismatch, Record, RecordKind, TextSummary, INLINE_TEXT_BYTES};
use ft_clip_core::search::names::SUMMARY_UNITS;
use ft_common::placement::PointPx;

const SYNC: [u8; 8] = [0xF7, 0x1C, 0x9A, 0x03, 0x5E, 0xD2, 0x68, 0xB4];

fn sync() -> Sync {
    Sync::new(SYNC).unwrap()
}

/// A small deterministic generator.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.next() as u8).collect()
    }
    /// UTF-16 units drawn from every class REQ-220 names: ASCII, white space, Han, pairs outside the basic
    /// plane, and unpaired surrogates of both halves.
    fn units(&mut self, n: usize) -> Vec<u16> {
        let mut u = Vec::with_capacity(n);
        while u.len() < n {
            match self.below(6) {
                0 => u.push(0x20 + self.below(0x5F) as u16),
                1 => u.push([0x09, 0x0A, 0x0D, 0x20, 0x3000][self.below(5) as usize]),
                2 => u.push(0x4E00 + self.below(0x5000) as u16),
                3 if u.len() + 2 <= n => u.extend(char::from_u32(0x1_0000 + self.below(0xF_0000) as u32).unwrap().encode_utf16(&mut [0; 2]).iter()),
                4 => u.push(0xD800 + self.below(0x400) as u16),
                _ => u.push(0xDC00 + self.below(0x400) as u16),
            }
        }
        u.truncate(n);
        u
    }
    fn path(&mut self, len: usize) -> String {
        let mut s = String::from("D:\\");
        while s.chars().count() < len {
            s.push(match self.below(4) {
                0 => '\\',
                1 => char::from_u32(0x4E00 + self.below(0x5000) as u32).unwrap(),
                2 => '𠀀',
                _ => char::from(b'a' + self.below(26) as u8),
            });
        }
        s
    }
    fn kind(&mut self) -> PathKind {
        [PathKind::File, PathKind::Folder, PathKind::Unknown][self.below(3) as usize]
    }
    fn ids(&mut self, n: usize) -> Vec<ItemId> {
        (0..n).map(|_| ItemId(self.next())).collect()
    }
}

fn text_measure(units: &[u16]) -> Measure {
    Measure::Text { utf8_bytes: TextShape::of(units).utf8_bytes }
}

fn files_measure(p: &FilesBody) -> Measure {
    let count = |k: PathKind| p.paths().iter().filter(|q| q.kind == k).count() as u32;
    Measure::Files { files: count(PathKind::File), folders: count(PathKind::Folder), unknown: count(PathKind::Unknown) }
}

/// The record, framed, read back by the scanner and decoded.
fn round_trip(r: &Record) -> Record {
    let mut log = LogHead { sync: sync() }.encode().to_vec();
    log.extend(record_frame(sync(), r).unwrap());
    let head = LogHead::decode(&log).unwrap();
    let items: Vec<Scanned> = Scanner::new(&log, head).collect();
    assert_eq!(items.len(), 1);
    let Scanned::Live { header, payload, .. } = items[0] else { panic!("one live record") };
    assert_eq!(header.kind, r.kind());
    assert_eq!(header.id, r.header_id());
    Record::decode(header.kind, header.id, payload).unwrap_or_else(|_| panic!("decodes"))
}

fn same(r: &Record) {
    assert!(round_trip(r) == *r, "{:?} round trips", r.kind());
}

/// The largest settings REQ-297's ranges allow.
fn largest() -> ClipSettings {
    ClipSettings {
        max_items: *ClipSettings::MAX_ITEMS.end(),
        text_limit: *ClipSettings::TEXT_LIMIT.end(),
        image_limit: *ClipSettings::IMAGE_LIMIT.end(),
        file_list_limit: *ClipSettings::FILE_LIST_LIMIT.end(),
        ..ClipSettings::default()
    }
}

// REQ-207: every record kind round trips, generated, with the extreme values of every field.
#[test]
fn req_207_every_record_kind_round_trips() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for round in 0..200 {
        let n = rng.below(INLINE_TEXT_BYTES as u64 / 2 + 1) as usize;
        let units = rng.units(n);
        let removed = { let k = rng.below(5) as usize; rng.ids(k) };
        let at = Time([i64::MIN, -1, 0, 1, i64::MAX][round % 5] ^ (rng.next() as i64 & 0xFF));
        let id = ItemId([0, 1, u64::MAX][round % 3] ^ (rng.next() & 0xFF));
        let k = rng.below(8) as usize;
        let paths = FilesBody::new((0..k).map(|_| { let len = rng.below(300) as usize; FilePath { path: rng.path(len), kind: rng.kind() } }).collect());
        let records = [
            Record::Add { id, at, source: SourceId(rng.next() as u32), hash: ContentHash(rng.next()), measure: text_measure(&units), body: Body::Text(TextBody::new(units.clone())), removed: removed.clone() },
            Record::Add { id, at, source: SourceId(0), hash: ContentHash(rng.next()), measure: Measure::Text { utf8_bytes: rng.next() }, body: Body::TextBlob { units: rng.next() as u32, summary: None }, removed: removed.clone() },
            Record::Add { id, at, source: SourceId(u32::MAX), hash: ContentHash(0), measure: Measure::Image { width: rng.next() as u32, height: rng.next() as u32 }, body: Body::ImageBlob, removed: removed.clone() },
            Record::Add { id, at, source: SourceId(1), hash: ContentHash(u64::MAX), measure: files_measure(&paths), body: Body::Paths(paths.clone()), removed: removed.clone() },
            Record::Refresh { id, at, source: None, paths: None, removed: removed.clone() },
            Record::Refresh { id, at, source: Some(SourceId(rng.next() as u32)), paths: Some(paths.clone()), removed: removed.clone() },
            Record::Pin { id, removed: removed.clone() },
            Record::Unpin { id, at, removed: removed.clone() },
            Record::Remove { cause: [Cause::Delete, Cause::Clear, Cause::Expiry, Cause::Limit][round % 4], ids: removed.clone() },
            Record::Source { id: SourceId(rng.next() as u32), name: String::from_utf16_lossy(&units) },
            Record::State { at: PointPx { x: rng.next() as i32, y: [i32::MIN, i32::MAX, 0][round % 3] } },
            Record::Next { id },
        ];
        for r in &records {
            same(r);
        }
    }
}

// REQ-220, REQ-238: text outside the basic plane and unpaired surrogates of both halves, at the start, the end and
// beside each other, are kept unit for unit, inline and in a blob.
#[test]
fn req_220_text_outside_the_basic_plane_and_lone_surrogates_round_trip() {
    let cases: Vec<Vec<u16>> = vec![
        "𠀀👨\u{200d}👩\u{200d}👧".encode_utf16().collect(),
        vec![0xD800],
        vec![0xDC00],
        vec![0xDC00, 0xD800],
        vec![0x61, 0xD800, 0x62],
        "x".encode_utf16().chain([0xDBFF]).collect(),
        [0xDFFF].into_iter().chain("𠀀".encode_utf16()).collect(),
    ];
    for units in cases {
        let t = TextBody::new(units.clone());
        let content = Content::Text(t.clone());
        let change = Change { op: Op::Add { id: ItemId(3), at: Time(5), source: SourceId(1), hash: content.hash(), measure: content.measure() }, removed: vec![] };
        let r = Record::from_change(&change, Some(&content), Cause::Delete).unwrap();
        let back = round_trip(&r);
        assert!(back.to_change() == Some(change));
        match back {
            Record::Add { body: Body::Text(b), .. } => assert_eq!(b.units(), units),
            _ => panic!("inline text"),
        }
        assert_eq!(text_from_blob(&text_blob(&t), units.len() as u32, content.hash()).unwrap().units(), units);
    }
}

// REQ-239, REQ-297: text goes inline up to 8 KiB and to a blob above; at the largest 单条文本上限 the settings allow
// (4 MB), in one-byte and in four-byte characters, the record and the blob round trip.
#[test]
fn req_239_text_at_the_largest_limit_round_trips() {
    let limit = largest().text_limit as usize;
    let inline: Vec<u16> = vec![b'a' as u16; INLINE_TEXT_BYTES / 2];
    let over: Vec<u16> = vec![b'a' as u16; INLINE_TEXT_BYTES / 2 + 1];
    let ascii: Vec<u16> = vec![b'a' as u16; limit];
    let wide: Vec<u16> = "𠀀".encode_utf16().cycle().take(limit / 2).collect();
    for (units, inline_expected) in [(inline, true), (over, false), (ascii, false), (wide, false)] {
        let content = Content::Text(TextBody::new(units.clone()));
        let measure = content.measure();
        assert!(measure.amount() <= limit as u64);
        let change = Change { op: Op::Add { id: ItemId(9), at: Time(1), source: SourceId(2), hash: content.hash(), measure }, removed: vec![] };
        let r = Record::from_change(&change, Some(&content), Cause::Delete).unwrap();
        let back = round_trip(&r);
        assert!(back.to_change() == Some(change.clone()));
        match (&back, inline_expected) {
            (Record::Add { body: Body::Text(t), .. }, true) => assert_eq!(t.units(), units),
            (Record::Add { body: Body::TextBlob { units: n, .. }, hash, .. }, false) => {
                assert_eq!(*n as usize, units.len());
                let Content::Text(t) = &content else { unreachable!() };
                assert_eq!(text_from_blob(&text_blob(t), *n, *hash).unwrap().units(), units);
            }
            _ => panic!("inline {inline_expected} for {} units", units.len()),
        }
    }
}

// REQ-240, REQ-297: an image at the largest 单张图片上限 (256 MB metered) round trips its record; its pixel file's
// head and length round trip, and its rows are checked as they stream without being held whole.
#[test]
fn req_240_image_at_the_largest_limit_round_trips() {
    let side = 8192u32;
    assert_eq!(metered(side, side), largest().image_limit);
    same(&Record::Add { id: ItemId(1), at: Time(0), source: SourceId(0), hash: ContentHash(7), measure: Measure::Image { width: side, height: side }, body: Body::ImageBlob, removed: vec![] });
    // One 1 MiB buffer, stamped with its index, stands for each MiB of rows.
    let mut buf: Vec<u8> = (0..1u32 << 20).map(|k| k.wrapping_mul(2_654_435_761) as u8).collect();
    fn stamp(buf: &mut [u8], i: u64) -> &[u8] {
        buf[..8].copy_from_slice(&i.to_le_bytes());
        buf
    }
    let chunks = metered(side, side) >> 20;
    let mut sum = Crc32::new();
    for i in 0..chunks {
        sum.update(stamp(&mut buf, i));
    }
    let head = PixelHead { id: ItemId(1), width: side, height: side, pixels: sum.finish() };
    let bytes = head.encode(BlobKind::Pixels);
    assert_eq!(PixelHead::decode(BlobKind::Pixels, &bytes), Some(head));
    assert_eq!(head.file_len(), PIXEL_HEAD_LEN as u64 + metered(side, side));
    let mut check = PixelCheck::new(head);
    for i in 0..chunks {
        check.update(stamp(&mut buf, i));
    }
    assert!(check.matches());
    // Rows short by one byte, or one byte changed, do not match.
    let small = PixelHead { id: ItemId(1), width: 4, height: 4, pixels: crc32(&[9u8; 64]) };
    let mut short = PixelCheck::new(small);
    short.update(&[9u8; 63]);
    assert!(!short.matches());
    let mut changed = PixelCheck::new(small);
    changed.update(&[9u8; 32]);
    changed.update(&[8u8; 1]);
    changed.update(&[9u8; 31]);
    assert!(!changed.matches());
}

// REQ-242, REQ-297, WIN-206: a file list of the largest 文件列表项数上限 (1,000 paths), with paths beyond the
// traditional length limit and non-ASCII names, round trips in an addition and in a refresh.
#[test]
fn req_242_file_list_at_the_largest_limit_round_trips() {
    let mut rng = Rng(77);
    let n = largest().file_list_limit as usize;
    let paths = FilesBody::new(
        (0..n).map(|i| FilePath { path: rng.path(if i % 100 == 0 { 32_767 } else { 261 + i % 40 }), kind: rng.kind() }).collect(),
    );
    let content = Content::Files(paths.clone());
    let add = Change { op: Op::Add { id: ItemId(4), at: Time(2), source: SourceId(3), hash: content.hash(), measure: content.measure() }, removed: vec![] };
    let refresh = Change { op: Op::Refresh { id: ItemId(4), at: Time(3), source: Some(SourceId(5)), measure: Some(content.measure()) }, removed: vec![ItemId(1)] };
    for change in [add, refresh] {
        let r = Record::from_change(&change, Some(&content), Cause::Delete).unwrap();
        let back = round_trip(&r);
        assert!(back == r);
        assert!(back.to_change() == Some(change));
    }
}

// REQ-293, REQ-231: removal lists as long as a clear of everything the settings allow (10,000 normal items and
// every pinned one) round trip in each record that carries one.
#[test]
fn req_293_longest_removal_lists_round_trip() {
    let ids: Vec<ItemId> = (0..largest().max_items as u64 + PIN_LIMIT as u64).map(|i| ItemId(i * 7919)).collect();
    for cause in [Cause::Delete, Cause::Clear, Cause::Expiry, Cause::Limit] {
        same(&Record::Remove { cause, ids: ids.clone() });
    }
    same(&Record::Unpin { id: ItemId(1), at: Time(1), removed: ids.clone() });
    same(&Record::Pin { id: ItemId(1), removed: ids.clone() });
}

// REQ-207: changes become records and back unchanged; a change and content that do not fit are refused.
#[test]
fn req_207_changes_round_trip_through_records() {
    let text = Content::Text(TextBody::new("hello".encode_utf16().collect()));
    let image = Content::Image(ImageBody::new(2, 1, vec![1, 2, 3, 4, 5, 6, 7, 8], Alpha::Declared).unwrap());
    let add = |c: &Content| Change { op: Op::Add { id: ItemId(1), at: Time(1), source: SourceId(1), hash: c.hash(), measure: c.measure() }, removed: vec![ItemId(9)] };
    for c in [&text, &image] {
        let r = Record::from_change(&add(c), Some(c), Cause::Delete).unwrap();
        assert!(round_trip(&r).to_change() == Some(add(c)));
    }
    let take = Change { op: Op::Refresh { id: ItemId(1), at: Time(2), source: None, measure: None }, removed: vec![] };
    assert!(round_trip(&Record::from_change(&take, None, Cause::Delete).unwrap()).to_change() == Some(take));
    let remove = Change { op: Op::Remove, removed: vec![ItemId(1), ItemId(2)] };
    let r = Record::from_change(&remove, None, Cause::Limit).unwrap();
    assert!(r == Record::Remove { cause: Cause::Limit, ids: vec![ItemId(1), ItemId(2)] });

    assert!(Record::from_change(&add(&text), None, Cause::Delete).err() == Some(Mismatch), "an addition needs its content");
    assert!(Record::from_change(&add(&text), Some(&image), Cause::Delete).err() == Some(Mismatch), "of its own kind and size");
    let paths = Change { op: Op::Refresh { id: ItemId(1), at: Time(2), source: None, measure: Some(Measure::Files { files: 1, folders: 0, unknown: 0 }) }, removed: vec![] };
    assert!(Record::from_change(&paths, Some(&text), Cause::Delete).err() == Some(Mismatch), "a path refresh needs its paths");
}

// ---- a log as bytes -----------------------------------------------------------------------------------------

/// A log of every kind of record, one of them killed. Returns the log and the span of each record.
fn sample_log() -> (Vec<u8>, Vec<(usize, usize, Liveness)>) {
    let s = sync();
    let paths = FilesBody::new(vec![
        FilePath { path: "D:\\资料\\报告 2026.txt".into(), kind: PathKind::File },
        FilePath { path: "\\\\server\\share".into(), kind: PathKind::Unknown },
    ]);
    let units: Vec<u16> = "a\r\n𠀀".encode_utf16().chain([0xD800]).collect();
    let records = vec![
        Record::Source { id: SourceId(1), name: "编辑器".into() },
        Record::Add { id: ItemId(1), at: Time(10), source: SourceId(1), hash: ContentHash(11), measure: text_measure(&units), body: Body::Text(TextBody::new(units.clone())), removed: vec![] },
        Record::Add { id: ItemId(2), at: Time(20), source: SourceId(1), hash: ContentHash(12), measure: files_measure(&paths), body: Body::Paths(paths.clone()), removed: vec![] },
        Record::Add { id: ItemId(3), at: Time(30), source: SourceId(0), hash: ContentHash(13), measure: Measure::Image { width: 3, height: 2 }, body: Body::ImageBlob, removed: vec![] },
        Record::Refresh { id: ItemId(2), at: Time(40), source: Some(SourceId(1)), paths: Some(paths), removed: vec![] },
        Record::Pin { id: ItemId(1), removed: vec![] },
        Record::Add { id: ItemId(4), at: Time(50), source: SourceId(1), hash: ContentHash(14), measure: Measure::Text { utf8_bytes: 9000 }, body: Body::TextBlob { units: 9000, summary: None }, removed: vec![ItemId(3)] },
        Record::Unpin { id: ItemId(1), at: Time(60), removed: vec![] },
        Record::Refresh { id: ItemId(4), at: Time(70), source: None, paths: None, removed: vec![] },
        Record::Remove { cause: Cause::Delete, ids: vec![ItemId(4)] },
        Record::State { at: PointPx { x: -5, y: 7 } },
        Record::Next { id: ItemId(5) },
    ];
    let mut log = LogHead { sync: s }.encode().to_vec();
    let mut ledger = Ledger::new();
    let mut spans = Vec::new();
    for r in &records {
        let at = log.len();
        let f = record_frame(s, r).unwrap();
        log.extend_from_slice(&f);
        spans.push((at, f.len(), Liveness::Live));
        // Run the kills the record calls for, as the engine would.
        for k in ledger.appended(at as u64, f.len() as u64, r) {
            for step in k.steps(s) {
                match step {
                    Step::Zero { from, to } => log[from as usize..to as usize].fill(0),
                    Step::Overwrite { at, bytes } => log[at as usize..at as usize + bytes.len()].copy_from_slice(&bytes),
                    Step::Delete { .. } => {}
                    other => panic!("unexpected {other:?}"),
                }
            }
        }
    }
    // Items 3 and 4 were killed by the intents.
    for sp in spans.iter_mut() {
        if Header::decode(&log[sp.0..], s).unwrap().state == Liveness::Dead {
            sp.2 = Liveness::Dead;
        }
    }
    assert_eq!(spans.iter().filter(|s| s.2 == Liveness::Dead).count(), 2);
    (log, spans)
}

type Found<'a> = Vec<(u64, Header, &'a [u8])>;

fn live(log: &[u8]) -> Option<Found<'_>> {
    let head = LogHead::decode(log).ok()?;
    Some(Scanner::new(log, head).filter_map(|s| if let Scanned::Live { at, header, payload } = s { Some((at, header, payload)) } else { None }).collect())
}

fn dead(log: &[u8]) -> Vec<u64> {
    let head = LogHead::decode(log).unwrap();
    Scanner::new(log, head).filter_map(|s| if let Scanned::Dead { at, .. } = s { Some(at) } else { None }).collect()
}

// REQ-247: a log cut at any byte reads as a prefix of its records, never more, never something else, and nothing
// panics; the loader takes every prefix.
#[test]
fn req_247_every_prefix_reads_as_a_prefix_of_the_records() {
    let (log, spans) = sample_log();
    let full = live(&log).unwrap();
    assert_eq!(full.len(), spans.iter().filter(|s| s.2 == Liveness::Live).count());
    for cut in 0..=log.len() {
        let part = &log[..cut];
        match live(part) {
            None => assert!(cut < 24, "a head copy is whole from 24 bytes on, cut at {cut}"),
            Some(found) => {
                let whole = spans.iter().filter(|s| s.2 == Liveness::Live && s.0 + s.1 <= cut).count();
                assert_eq!(found.len(), whole, "cut at {cut}");
                assert_eq!(found[..], full[..whole], "cut at {cut}");
                let loaded = load(part, &[]).unwrap();
                assert!(loaded.clean_end <= cut as u64);
                assert!(loaded.kills.iter().all(|k| k.records.iter().all(|s| s.at < loaded.clean_end)));
            }
        }
    }
}

// REQ-247: one bit flipped anywhere. In a live record (sync mark, header, payload or payload checksum) the flip is
// always detected: the record is reported torn or skipped, never decoded, and every other record reads as
// before. In a copy of the file head it is detected and the other copy serves. In a dead record's header it is
// detected; in a dead record's zeroed payload or stale checksum it goes unnoticed and changes nothing, because a
// dead payload is never read.
#[test]
fn req_247_every_flipped_bit_is_detected_or_harmless() {
    let (log, spans) = sample_log();
    let full = live(&log).unwrap();
    let all_dead = dead(&log);
    for i in 0..log.len() {
        let owner = spans.iter().find(|s| s.0 <= i && i < s.0 + s.1);
        for bit in 0..8 {
            let mut f = log.clone();
            f[i] ^= 1 << bit;
            let found = live(&f).unwrap_or_else(|| panic!("byte {i} bit {bit}: the other head copy serves"));
            match owner {
                None => {
                    assert!(i < LOG_HEAD_LEN);
                    assert_eq!(found, full, "head byte {i} bit {bit}");
                }
                Some(&(at, _, Liveness::Live)) => {
                    let want: Found = full.iter().filter(|r| r.0 != at as u64).copied().collect();
                    assert_eq!(found, want, "live record at {at}, byte {i} bit {bit}");
                }
                Some(&(at, _, Liveness::Dead)) => {
                    assert_eq!(found, full, "dead record at {at}, byte {i} bit {bit}");
                    let gone = i < at + HEADER_LEN;
                    let want: Vec<u64> = all_dead.iter().copied().filter(|d| !gone || *d != at as u64).collect();
                    assert_eq!(dead(&f), want, "dead record at {at}, byte {i} bit {bit}");
                }
            }
        }
    }
}

// REQ-247: arbitrary bytes, as a payload of any kind or as a whole log after a valid head, never panic.
#[test]
fn req_247_hostile_bytes_never_panic() {
    let mut rng = Rng(12345);
    let kinds = [RecordKind::Add, RecordKind::Refresh, RecordKind::Pin, RecordKind::Unpin, RecordKind::Remove, RecordKind::Source, RecordKind::State, RecordKind::Next];
    for _ in 0..20_000 {
        let n = rng.below(64) as usize;
        let mut payload = rng.bytes(n);
        // Counts that claim far more than there is.
        if n >= 4 && rng.below(2) == 0 {
            let at = rng.below(n as u64 - 3) as usize;
            payload[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        }
        for k in kinds {
            let _ = Record::decode(k, rng.next(), &payload);
        }
    }
    let head = LogHead { sync: sync() }.encode();
    for _ in 0..300 {
        let mut log = head.to_vec();
        let n = rng.below(4000) as usize;
        log.extend(rng.bytes(n));
        // Sprinkle sync marks and valid headers with lying lengths.
        for _ in 0..rng.below(20) {
            let at = LOG_HEAD_LEN + rng.below(n as u64 + 1) as usize;
            let h = Header { kind: RecordKind::Add, state: if rng.below(2) == 0 { Liveness::Live } else { Liveness::Dead }, id: rng.next(), len: rng.next() as u32 };
            let bytes = h.encode(sync());
            let end = (at + bytes.len()).min(log.len());
            log[at..end].copy_from_slice(&bytes[..end - at]);
        }
        let l = load(&log, &[]).unwrap();
        assert!(l.clean_end <= log.len() as u64);
        for k in &l.kills {
            for s in &k.records {
                assert!(s.zero_end <= log.len() as u64 && s.at + HEADER_LEN as u64 <= s.zero_end);
            }
        }
    }
}

// Plan 1.3: a payload that holds its checksum but is not a record of its kind is refused, not guessed at.
#[test]
fn malformed_payloads_are_refused() {
    let units: Vec<u16> = "ab".encode_utf16().collect();
    let add = Record::Add { id: ItemId(1), at: Time(1), source: SourceId(1), hash: ContentHash(1), measure: text_measure(&units), body: Body::Text(TextBody::new(units)), removed: vec![] };
    let good = add.payload().unwrap();
    let mut extra = good.clone();
    extra.push(0);
    let mut wrong_measure = good.clone();
    wrong_measure[21] ^= 1; // the UTF-8 size no longer matches the text
    let mut wrong_tag = good.clone();
    wrong_tag[20] = 9; // measure tag
    let paths = Record::Add {
        id: ItemId(1), at: Time(1), source: SourceId(1), hash: ContentHash(1),
        measure: Measure::Files { files: 1, folders: 0, unknown: 0 },
        body: Body::Paths(FilesBody::new(vec![FilePath { path: "D:\\a".into(), kind: PathKind::File }])), removed: vec![],
    };
    let p = paths.payload().unwrap();
    let mut bad_kind = p.clone();
    bad_kind[38] = 4; // the path kind
    let mut bad_utf8 = p.clone();
    let last = bad_utf8.len() - 5;
    bad_utf8[last] = 0xFF; // inside the path string
    let mut wrong_count = p.clone();
    wrong_count[29] = 2; // the files count of the measure
    for (what, bytes) in [("a byte too many", extra), ("measure", wrong_measure), ("tag", wrong_tag), ("path kind", bad_kind), ("UTF-8", bad_utf8), ("file count", wrong_count)] {
        assert!(Record::decode(RecordKind::Add, 1, &bytes).err() == Some(Malformed), "{what}");
    }
    assert!(Record::decode(RecordKind::Add, 1, &good[..good.len() - 1]).is_err(), "a byte short");
    assert!(Record::decode(RecordKind::Remove, 1, &[1, 0, 0, 0, 0]).is_err(), "a removal names no item in its header");
    assert!(Record::decode(RecordKind::Remove, 0, &[9, 0, 0, 0, 0]).is_err(), "an unknown cause");
    assert!(Record::decode(RecordKind::Source, 1 << 32, &[0, 0, 0, 0]).is_err(), "a source id past 32 bits");
    assert!(Record::decode(RecordKind::Refresh, 1, &[0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0]).is_err(), "a flag of 2");
    assert!(Record::decode(RecordKind::Remove, 0, &[1, 0, 0, 0, 0]).is_ok());
}

// Plan 1.3: the file head survives damage to one copy; with both copies damaged, or an empty file, the log is
// unreadable as a whole. A sync mark whose bytes are all equal is refused: zeroed payloads would match it.
#[test]
fn req_247_the_file_head_has_two_copies() {
    let head = LogHead { sync: sync() }.encode();
    assert_eq!(head[..24], head[24..]);
    let mut a = head;
    a[3] ^= 1;
    assert_eq!(LogHead::decode(&a), Ok(LogHead { sync: sync() }));
    let mut b = a;
    b[30] ^= 1;
    assert_eq!(LogHead::decode(&b), Err(Unreadable));
    assert_eq!(LogHead::decode(&[]), Err(Unreadable));
    assert_eq!(LogHead::decode(&head[..23]), Err(Unreadable));
    assert!(load(&[], &[]).is_err());
    assert!(Sync::new([0; 8]).is_none() && Sync::new([7; 8]).is_none());
}

// REQ-210, REQ-247: framed bytes inside a copied text are content, not records. With the outer record's header
// damaged the reader searches through its payload, and finds nothing: the copied bytes cannot carry this log's
// sync mark, which is chosen when the log is created.
#[test]
fn req_247_a_framed_record_inside_copied_text_is_not_a_record() {
    let forged_sync = Sync::new(*b"guessed!").unwrap();
    let forged = frame(forged_sync, RecordKind::Remove, 0, &Record::Remove { cause: Cause::Delete, ids: vec![ItemId(1)] }.payload().unwrap()).unwrap();
    let mut units: Vec<u16> = forged.chunks(2).map(|c| u16::from_le_bytes([c[0], *c.get(1).unwrap_or(&0)])).collect();
    units.truncate(INLINE_TEXT_BYTES / 2);
    let s = sync();
    let mut log = LogHead { sync: s }.encode().to_vec();
    let a = Record::Add { id: ItemId(1), at: Time(1), source: SourceId(1), hash: ContentHash(1), measure: Measure::Image { width: 1, height: 1 }, body: Body::ImageBlob, removed: vec![] };
    log.extend(record_frame(s, &a).unwrap());
    let carrier_at = log.len();
    let b = Record::Add { id: ItemId(2), at: Time(2), source: SourceId(1), hash: ContentHash(2), measure: text_measure(&units), body: Body::Text(TextBody::new(units)), removed: vec![] };
    log.extend(record_frame(s, &b).unwrap());
    log[carrier_at + 9] ^= 0xFF;
    let loaded = load(&log, &[]).unwrap();
    assert!(loaded.kills.is_empty());
    assert!(loaded.ledger.get(ItemId(1)).is_some(), "item 1 is still there");
    assert!(loaded.changes.iter().all(|c| !matches!(c.op, Op::Remove)));
}

// The checksum and the byte layout are kept on disk, so their values are pinned.
#[test]
fn checksum_and_layout_are_pinned() {
    assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    assert_eq!(crc32(b""), 0);
    let mut c = Crc32::new();
    c.update(b"1234");
    c.update(b"56789");
    assert_eq!(c.finish(), 0xCBF4_3926);
    let hex = |b: &[u8]| {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        b.iter().flat_map(|x| [DIGITS[usize::from(x >> 4)] as char, DIGITS[usize::from(x & 15)] as char]).collect::<String>()
    };
    let head = LogHead { sync: sync() }.encode();
    assert_eq!(hex(&head[..24]), "4654434c504c4f4701000000f71c9a035ed268b4a6f522f0");
    let pin = record_frame(sync(), &Record::Pin { id: ItemId(5), removed: vec![ItemId(7)] }).unwrap();
    assert_eq!(pin.len(), HEADER_LEN + 12 + TRAILER_LEN);
    assert_eq!(hex(&pin), "f71c9a035ed268b4034c000005000000000000000c00000096e508980100000007000000000000001983b5ea");
    let px = PixelHead { id: ItemId(5), width: 3, height: 2, pixels: 0xDEAD_BEEF }.encode(BlobKind::Pixels);
    assert_eq!(hex(&px), "465450580100000005000000000000000300000002000000efbeadde2f999670");
}

// ---- blob files ---------------------------------------------------------------------------------------------

// REQ-221, REQ-243: a pixel file round trips every byte, alpha included; a file for another item or size, of
// another length, or with a changed row is not valid.
#[test]
fn req_243_pixel_files_round_trip_and_check() {
    let px: Vec<u8> = (0..5 * 3 * 4).map(|i| (i * 37) as u8).collect();
    let image = ImageBody::new(5, 3, px.clone(), Alpha::Declared).unwrap();
    for kind in [BlobKind::Pixels, BlobKind::Thumb] {
        let file = pixel_file(kind, ItemId(8), &image);
        assert_eq!(file.len() as u64, pixel_file_len(5, 3));
        assert_eq!(image_from_file(kind, &file, ItemId(8), 5, 3).unwrap().pixels(), &px[..]);
        assert!(image_from_file(kind, &file, ItemId(9), 5, 3).is_none(), "another item");
        assert!(image_from_file(kind, &file, ItemId(8), 3, 5).is_none(), "another size");
        assert!(image_from_file(kind, &file[..file.len() - 1], ItemId(8), 5, 3).is_none(), "short");
        let mut longer = file.clone();
        longer.push(0);
        assert!(image_from_file(kind, &longer, ItemId(8), 5, 3).is_none(), "long");
        for i in 0..file.len() {
            let mut f = file.clone();
            f[i] ^= 0x04;
            assert!(image_from_file(kind, &f, ItemId(8), 5, 3).is_none(), "byte {i} changed");
        }
    }
    let file = pixel_file(BlobKind::Pixels, ItemId(8), &image);
    assert!(image_from_file(BlobKind::Thumb, &file, ItemId(8), 5, 3).is_none(), "a pixel file is not a thumbnail");
}

// Plan 1.3: blob names, and the names the store leaves alone.
#[test]
fn blob_names_round_trip() {
    for (id, kind) in [(0, BlobKind::Text), (1, BlobKind::Pixels), (u64::MAX, BlobKind::Thumb)] {
        for name in [BlobName::new(ItemId(id), kind), BlobName::new(ItemId(id), kind).temp()] {
            assert_eq!(BlobName::parse(&name.file_name()), Some(name));
        }
    }
    assert_eq!(BlobName::new(ItemId(42), BlobKind::Pixels).temp().file_name(), "42.px.tmp");
    for other in ["", ".px", "42", "42.", "042.px", "+42.px", "-1.px", "42.png", "42.px.bak", "4 2.px", "18446744073709551616.px", "42.PX"] {
        assert_eq!(BlobName::parse(other), None, "{other}");
    }
}

// Plan 1.3: a thumbnail is at most 256 pixels on its long side, with the aspect kept.
#[test]
fn thumbnail_size_keeps_the_aspect() {
    for (w, h, want) in [
        (1920, 1080, (256, 144)),
        (1080, 1920, (144, 256)),
        (256, 10, (256, 10)),
        (100, 50, (100, 50)),
        (257, 1, (256, 1)),
        (100_000, 1, (256, 1)),
        (4096, 4097, (256, 256)),
        (u32::MAX, u32::MAX, (256, 256)),
    ] {
        assert_eq!(thumb_size(w, h), want, "{w} × {h}");
    }
}

// REQ-247, plan 1.3: a record cut short, with whole records appended after it (a tail that was not cut back),
// does not hide them: the reader searches past its header instead of trusting its length. Killed, its zeroing
// stops at the next record, and its dead header, which still claims the full length, hides nothing either.
#[test]
fn req_247_a_torn_record_does_not_hide_later_ones() {
    let s = sync();
    let units: Vec<u16> = vec![0x41; 500];
    let big = Record::Add { id: ItemId(1), at: Time(1), source: SourceId(1), hash: ContentHash(1), measure: text_measure(&units), body: Body::Text(TextBody::new(units)), removed: vec![] };
    // More whole records after it than its claimed length covers.
    let mut after: Vec<Record> = (0..40).map(|i| Record::Pin { id: ItemId(10 + i), removed: vec![] }).collect();
    after.push(Record::Remove { cause: Cause::Delete, ids: vec![ItemId(1)] });
    let mut log = LogHead { sync: s }.encode().to_vec();
    let torn_at = log.len();
    let f = record_frame(s, &big).unwrap();
    log.extend_from_slice(&f[..f.len() / 2]);
    let later = log.len();
    for r in &after {
        log.extend(record_frame(s, r).unwrap());
    }
    assert!(torn_at + f.len() < log.len(), "the claimed length ends inside the later records");
    let owned = |log: &[u8]| -> Vec<(u64, Vec<u8>)> { live(log).unwrap().iter().map(|r| (r.0, r.2.to_vec())).collect() };
    let found = owned(&log);
    assert_eq!(found.len(), after.len());
    assert_eq!(found[0].0, later as u64);
    let loaded = load(&log, &[]).unwrap();
    assert_eq!(loaded.kills.len(), 1, "the removal names the torn addition");
    let kill = &loaded.kills[0];
    assert_eq!((kill.records[0].at, kill.records[0].zero_end), (torn_at as u64, later as u64));
    for step in kill.steps(s) {
        match step {
            Step::Zero { from, to } => log[from as usize..to as usize].fill(0),
            Step::Overwrite { at, bytes } => log[at as usize..at as usize + bytes.len()].copy_from_slice(&bytes),
            other => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!(owned(&log), found, "the later records still read");
    assert_eq!(dead(&log), [torn_at as u64]);
    assert!(load(&log, &[]).unwrap().kills.is_empty());
}

// REQ-247, plan 1.3 (recovery of an interrupted removal): the store never appends a record of an item after an
// intent that names it, but a damaged log can hold one: a content-bearing record of a named id, torn, after the
// last intact record. The cut takes it, so its kill must not reach it, and no step of recovery may write at or
// past the cut.
#[test]
fn req_247_recovery_writes_nothing_past_the_cut() {
    let s = sync();
    let units: Vec<u16> = vec![0x41; 40];
    let text = Record::Add { id: ItemId(1), at: Time(1), source: SourceId(1), hash: ContentHash(1), measure: text_measure(&units), body: Body::Text(TextBody::new(units.clone())), removed: vec![] };
    let paths = FilesBody::new(vec![FilePath { path: r"D:\a".into(), kind: PathKind::File }]);
    let files = Record::Add { id: ItemId(1), at: Time(1), source: SourceId(1), hash: ContentHash(1), measure: files_measure(&paths), body: Body::Paths(paths.clone()), removed: vec![] };
    let refresh = Record::Refresh { id: ItemId(1), at: Time(3), source: None, paths: Some(paths), removed: vec![] };
    let evict = Record::Add { id: ItemId(2), at: Time(2), source: SourceId(1), hash: ContentHash(2), measure: text_measure(&units), body: Body::Text(TextBody::new(units)), removed: vec![ItemId(1)] };
    let flipped = |f: Vec<u8>| -> Vec<u8> {
        let mut f = f;
        f[HEADER_LEN] ^= 1;
        f
    };
    let half = |f: Vec<u8>| -> Vec<u8> { f[..HEADER_LEN + (f.len() - HEADER_LEN) / 2].to_vec() };
    let cases: Vec<(&str, &Record, Vec<u8>)> = vec![
        ("an addition with a damaged payload", &text, flipped(record_frame(s, &text).unwrap())),
        ("an addition cut short", &text, half(record_frame(s, &text).unwrap())),
        ("a file refresh with a damaged payload", &files, flipped(record_frame(s, &refresh).unwrap())),
        ("a file refresh cut short", &files, half(record_frame(s, &refresh).unwrap())),
    ];
    for (name, first, tail) in cases {
        let mut log = LogHead { sync: s }.encode().to_vec();
        let first_at = log.len() as u64;
        log.extend(record_frame(s, first).unwrap());
        log.extend(record_frame(s, &evict).unwrap());
        let cut = log.len() as u64;
        log.extend_from_slice(&tail);

        let loaded = load(&log, &[]).unwrap();
        assert_eq!(loaded.clean_end, cut, "{name}");
        assert_eq!(loaded.damage.torn, 1, "{name}");
        assert_eq!(loaded.kills.len(), 1, "{name}");
        let spans: Vec<u64> = loaded.kills[0].records.iter().map(|r| r.at).collect();
        assert_eq!(spans, [first_at], "{name}: only the intact record is killed");

        let steps = loaded.recovery_steps(log.len() as u64);
        assert!(matches!(steps.first(), Some(Step::Cut { len }) if *len == cut), "{name}: the cut comes first");
        for step in &steps[1..] {
            match step {
                Step::Zero { from, to } => assert!(from <= to && *to <= cut, "{name}: zero {from}..{to} past {cut}"),
                Step::Overwrite { at, bytes } => assert!(at + bytes.len() as u64 <= cut, "{name}: overwrite at {at} past {cut}"),
                Step::Delete { .. } => {}
                other => panic!("{name}: unexpected {other:?}"),
            }
        }
        for step in steps {
            match step {
                Step::Cut { len } => log.truncate(len as usize),
                Step::Zero { from, to } => log[from as usize..to as usize].fill(0),
                Step::Overwrite { at, bytes } => log[at as usize..at as usize + bytes.len()].copy_from_slice(&bytes),
                _ => {}
            }
        }
        let after = load(&log, &[]).unwrap();
        assert_eq!(log.len() as u64, cut, "{name}");
        assert!(after.kills.is_empty() && after.recovery_steps(cut).is_empty(), "{name}: recovery is finished");
        assert_eq!(after.ledger.ids().collect::<Vec<_>>(), [ItemId(2)], "{name}");
    }
}

// REQ-243, REQ-260: a long text's addition keeps its row summary, so a damaged blob still has the summary it had;
// an addition written before summaries were kept still decodes, without one; a summary longer than a row's or a
// bad flag is malformed.
#[test]
fn req_243_a_long_text_keeps_its_summary_in_its_addition() {
    let units: Vec<u16> = format!("  Long {}", "长文本".repeat(3_000)).encode_utf16().collect();
    let content = Content::Text(TextBody::new(units.clone()));
    let measure = content.measure();
    let change = Change { op: Op::Add { id: ItemId(7), at: Time(1), source: SourceId(2), hash: content.hash(), measure }, removed: vec![] };
    let r = Record::from_change(&change, Some(&content), Cause::Delete).unwrap();
    let want = TextSummary::of(&units);
    assert!(want.text.starts_with("Long 长文本") && want.cut_after);
    assert!(want.text.encode_utf16().count() <= SUMMARY_UNITS);
    let Record::Add { body: Body::TextBlob { summary: Some(kept), .. }, .. } = round_trip(&r) else { panic!("a blob with its summary") };
    assert!(kept == want);
    let add = |body: Body| Record::Add { id: ItemId(8), at: Time(1), source: SourceId(2), hash: content.hash(), measure, body, removed: vec![] };
    // Before summaries were kept.
    let Record::Add { body: Body::TextBlob { summary: None, units: n }, .. } = round_trip(&add(Body::TextBlob { units: units.len() as u32, summary: None }))
    else {
        panic!("an old blob record")
    };
    assert_eq!(n as usize, units.len());
    // Malformed: a summary longer than a row's, and a flag other than 0 or 1.
    let summary = |text: String, cut_after: bool| Body::TextBlob { units: 9_000, summary: Some(TextSummary { text, cut_after }) };
    let long = add(summary("x".repeat(SUMMARY_UNITS + 1), true)).payload().unwrap();
    assert!(Record::decode(RecordKind::Add, 8, &long).is_err());
    let cut = add(summary("x".into(), true)).payload().unwrap();
    let whole = add(summary("x".into(), false)).payload().unwrap();
    assert!(Record::decode(RecordKind::Add, 8, &cut).is_ok() && Record::decode(RecordKind::Add, 8, &whole).is_ok());
    let differ: Vec<usize> = (0..cut.len()).filter(|&i| cut[i] != whole[i]).collect();
    assert_eq!(differ.len(), 1, "only the flag differs");
    let mut bad = cut;
    bad[differ[0]] = 2;
    assert!(Record::decode(RecordKind::Add, 8, &bad).is_err());
}
