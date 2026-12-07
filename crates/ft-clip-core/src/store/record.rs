//! The records of `history.log` (plan 1.3) and their payload bytes.
//!
//! One record keeps one [`Change`] of the history, and with it the intent of every removal the change causes:
//! the ids in its removal list are named before any of them is touched. An addition carries all of its
//! metadata, a text of at most [`INLINE_TEXT_BYTES`] and a file list inline; a refresh by a copy of a file item
//! carries the new paths with their kinds (REQ-225, REQ-226). The other records carry no content.
//!
//! Payloads are little-endian. A payload decodes only when every byte of it is used and every tag, flag and
//! string is valid; anything else is [`Malformed`].

use ft_common::placement::PointPx;

use crate::content::{Content, FilePath, FilesBody, PathKind, TextBody, TextShape};
use crate::history::{Change, Op};
use crate::model::{ContentHash, ItemId, Kind, Measure, SourceId, Time};
use crate::search::names::{text_row, SUMMARY_UNITS};
use crate::store::bytes::{len32, put_i32, put_i64, put_u32, put_u64, Cursor};

/// The largest text kept in the log itself: 8 KiB of UTF-16LE, 4,096 code units. A longer one is kept in
/// `blobs\<id>.txt` (plan 1.3).
pub const INLINE_TEXT_BYTES: usize = 8_192;

/// The kind byte of a record header.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RecordKind {
    Add,
    Refresh,
    Pin,
    Unpin,
    Remove,
    /// An interned source name (REQ-202).
    Source,
    /// The history window's remembered position (REQ-257).
    State,
    /// The lowest item id never assigned. Written by a compaction, which drops the records of removed items
    /// and with them the highest id ever used.
    Next,
}

impl RecordKind {
    pub(crate) fn byte(self) -> u8 {
        match self {
            RecordKind::Add => 1,
            RecordKind::Refresh => 2,
            RecordKind::Pin => 3,
            RecordKind::Unpin => 4,
            RecordKind::Remove => 5,
            RecordKind::Source => 6,
            RecordKind::State => 7,
            RecordKind::Next => 8,
        }
    }

    pub(crate) fn from_byte(b: u8) -> Option<RecordKind> {
        Some(match b {
            1 => RecordKind::Add,
            2 => RecordKind::Refresh,
            3 => RecordKind::Pin,
            4 => RecordKind::Unpin,
            5 => RecordKind::Remove,
            6 => RecordKind::Source,
            7 => RecordKind::State,
            8 => RecordKind::Next,
            _ => return None,
        })
    }

    /// Records of this kind can hold an item's content: an addition, and a refresh that carries paths. The id
    /// in such a header is an item id.
    pub fn may_bear_content(self) -> bool {
        matches!(self, RecordKind::Add | RecordKind::Refresh)
    }

    /// The id in the header is an item id.
    pub fn names_item(self) -> bool {
        matches!(self, RecordKind::Add | RecordKind::Refresh | RecordKind::Pin | RecordKind::Unpin)
    }
}

/// Why a [`Record::Remove`] removes (plan 1.3). It is kept for the log's own sake; loading does not depend on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    /// REQ-290.
    Delete,
    /// REQ-292, REQ-293.
    Clear,
    /// REQ-233, REQ-234.
    Expiry,
    /// A lowered limit (REQ-237).
    Limit,
}

impl Cause {
    fn byte(self) -> u8 {
        match self {
            Cause::Delete => 1,
            Cause::Clear => 2,
            Cause::Expiry => 3,
            Cause::Limit => 4,
        }
    }

    fn from_byte(b: u8) -> Option<Cause> {
        Some(match b {
            1 => Cause::Delete,
            2 => Cause::Clear,
            3 => Cause::Expiry,
            4 => Cause::Limit,
            _ => return None,
        })
    }
}

/// A long text's row summary (REQ-260), kept in its addition record so that it is written with the item, goes
/// with it, and outlives damage to the blob (REQ-243). It implements no `Debug`, since it is content (REQ-299).
#[derive(Clone, PartialEq, Eq)]
pub struct TextSummary {
    /// At most [`SUMMARY_UNITS`] UTF-16 code units, as [`text_row`] gives it.
    pub text: String,
    /// The text goes on after the summary.
    pub cut_after: bool,
}

impl TextSummary {
    /// The summary of a text, as its row shows it.
    pub fn of(units: &[u16]) -> TextSummary {
        let row = text_row(units, &[]);
        TextSummary { text: row.text, cut_after: row.cut_after }
    }
}

/// Where an added item's content is.
#[derive(Clone)]
pub enum Body {
    /// In the record, at most [`INLINE_TEXT_BYTES`].
    Text(TextBody),
    /// In `blobs\<id>.txt`, `units` UTF-16 code units long. The record's digest checks it. `summary` is `None`
    /// in an addition written before summaries were kept.
    TextBlob { units: u32, summary: Option<TextSummary> },
    /// In `blobs\<id>.px`.
    ImageBlob,
    /// In the record.
    Paths(FilesBody),
}

impl Body {
    pub fn kind(&self) -> Kind {
        match self {
            Body::Text(_) | Body::TextBlob { .. } => Kind::Text,
            Body::ImageBlob => Kind::Image,
            Body::Paths(_) => Kind::Files,
        }
    }

    /// The content when the record holds it.
    pub fn content(&self) -> Option<Content> {
        match self {
            Body::Text(t) => Some(Content::Text(t.clone())),
            Body::Paths(p) => Some(Content::Files(p.clone())),
            Body::TextBlob { .. } | Body::ImageBlob => None,
        }
    }
}

impl PartialEq for Body {
    fn eq(&self, other: &Body) -> bool {
        match (self, other) {
            (Body::Text(a), Body::Text(b)) => a.units() == b.units(),
            (Body::TextBlob { units: a, summary: x }, Body::TextBlob { units: b, summary: y }) => a == b && x == y,
            (Body::ImageBlob, Body::ImageBlob) => true,
            (Body::Paths(a), Body::Paths(b)) => same_paths(a, b),
            _ => false,
        }
    }
}

/// The same paths in the same order with the same kinds, spelled alike.
pub(crate) fn same_paths(a: &FilesBody, b: &FilesBody) -> bool {
    a.paths().len() == b.paths().len() && a.paths().iter().zip(b.paths()).all(|(p, q)| p.path == q.path && p.kind == q.kind)
}

/// One record. It implements neither `Debug` nor `Display`, since it can hold content (REQ-299).
#[derive(Clone)]
pub enum Record {
    Add { id: ItemId, at: Time, source: SourceId, hash: ContentHash, measure: Measure, body: Body, removed: Vec<ItemId> },
    Refresh { id: ItemId, at: Time, source: Option<SourceId>, paths: Option<FilesBody>, removed: Vec<ItemId> },
    Pin { id: ItemId, removed: Vec<ItemId> },
    Unpin { id: ItemId, at: Time, removed: Vec<ItemId> },
    Remove { cause: Cause, ids: Vec<ItemId> },
    Source { id: SourceId, name: String },
    State { at: PointPx },
    Next { id: ItemId },
}

impl PartialEq for Record {
    fn eq(&self, other: &Record) -> bool {
        use Record as R;
        match (self, other) {
            (R::Add { id, at, source, hash, measure, body, removed }, R::Add { id: i, at: a, source: s, hash: h, measure: m, body: b, removed: r }) => {
                (id, at, source, hash, measure, removed) == (i, a, s, h, m, r) && body == b
            }
            (R::Refresh { id, at, source, paths, removed }, R::Refresh { id: i, at: a, source: s, paths: p, removed: r }) => {
                let same = match (paths, p) {
                    (None, None) => true,
                    (Some(x), Some(y)) => same_paths(x, y),
                    _ => false,
                };
                (id, at, source, removed) == (i, a, s, r) && same
            }
            (R::Pin { id, removed }, R::Pin { id: i, removed: r }) => (id, removed) == (i, r),
            (R::Unpin { id, at, removed }, R::Unpin { id: i, at: a, removed: r }) => (id, at, removed) == (i, a, r),
            (R::Remove { cause, ids }, R::Remove { cause: c, ids: i }) => (cause, ids) == (c, i),
            (R::Source { id, name }, R::Source { id: i, name: n }) => (id, name) == (i, n),
            (R::State { at }, R::State { at: a }) => at == a,
            (R::Next { id }, R::Next { id: i }) => id == i,
            _ => false,
        }
    }
}

/// A change and its content do not fit together: an addition without its content, content of another kind or
/// size than the change says, or a length the format cannot hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mismatch;

/// A payload whose checksum held but whose bytes are not a record of its kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Malformed;

const MEASURE_TEXT: u8 = 1;
const MEASURE_IMAGE: u8 = 2;
const MEASURE_FILES: u8 = 3;

const BODY_TEXT: u8 = 1;
const BODY_TEXT_BLOB: u8 = 2;
const BODY_IMAGE_BLOB: u8 = 3;
const BODY_PATHS: u8 = 4;
/// A text blob with its row summary; [`BODY_TEXT_BLOB`] is one written before summaries were kept.
const BODY_TEXT_BLOB_SUMMARY: u8 = 5;

impl Record {
    /// The record that keeps `change`. `content` is the new item's content for an addition and the new file
    /// list for a refresh that changes a file item's paths (the [`crate::history::Store`] contract); `cause`
    /// is kept only by a removal.
    pub fn from_change(change: &Change, content: Option<&Content>, cause: Cause) -> Result<Record, Mismatch> {
        let removed = change.removed.clone();
        Ok(match change.op {
            Op::Add { id, at, source, hash, measure } => {
                let content = content.ok_or(Mismatch)?;
                if content.measure() != measure {
                    return Err(Mismatch);
                }
                let body = match content {
                    Content::Text(t) if t.units().len() * 2 <= INLINE_TEXT_BYTES => Body::Text(t.clone()),
                    Content::Text(t) => Body::TextBlob { units: len32(t.units().len()).ok_or(Mismatch)?, summary: Some(TextSummary::of(t.units())) },
                    Content::Image(_) => Body::ImageBlob,
                    Content::Files(f) => Body::Paths(f.clone()),
                };
                Record::Add { id, at, source, hash, measure, body, removed }
            }
            Op::Refresh { id, at, source, measure } => {
                let paths = match measure {
                    None => None,
                    Some(m) => match content {
                        Some(c @ Content::Files(f)) if c.measure() == m => Some(f.clone()),
                        _ => return Err(Mismatch),
                    },
                };
                Record::Refresh { id, at, source, paths, removed }
            }
            Op::Pin { id } => Record::Pin { id, removed },
            Op::Unpin { id, at } => Record::Unpin { id, at, removed },
            Op::Remove => Record::Remove { cause, ids: removed },
        })
    }

    /// The change this record keeps; `None` for the records that keep no change.
    pub fn to_change(&self) -> Option<Change> {
        let (op, removed) = match self {
            Record::Add { id, at, source, hash, measure, removed, .. } => {
                (Op::Add { id: *id, at: *at, source: *source, hash: *hash, measure: *measure }, removed)
            }
            Record::Refresh { id, at, source, paths, removed } => {
                (Op::Refresh { id: *id, at: *at, source: *source, measure: paths.as_ref().map(files_measure) }, removed)
            }
            Record::Pin { id, removed } => (Op::Pin { id: *id }, removed),
            Record::Unpin { id, at, removed } => (Op::Unpin { id: *id, at: *at }, removed),
            Record::Remove { ids, .. } => (Op::Remove, ids),
            Record::Source { .. } | Record::State { .. } | Record::Next { .. } => return None,
        };
        Some(Change { op, removed: removed.clone() })
    }

    pub fn kind(&self) -> RecordKind {
        match self {
            Record::Add { .. } => RecordKind::Add,
            Record::Refresh { .. } => RecordKind::Refresh,
            Record::Pin { .. } => RecordKind::Pin,
            Record::Unpin { .. } => RecordKind::Unpin,
            Record::Remove { .. } => RecordKind::Remove,
            Record::Source { .. } => RecordKind::Source,
            Record::State { .. } => RecordKind::State,
            Record::Next { .. } => RecordKind::Next,
        }
    }

    /// The id the header carries: the item's for the item records, the source's for a source name, the next
    /// item id for [`Record::Next`], else 0.
    pub fn header_id(&self) -> u64 {
        match self {
            Record::Add { id, .. } | Record::Refresh { id, .. } | Record::Pin { id, .. } | Record::Unpin { id, .. } => id.0,
            Record::Source { id, .. } => u64::from(id.0),
            Record::Next { id } => id.0,
            Record::Remove { .. } | Record::State { .. } => 0,
        }
    }

    /// The item an item record is about.
    pub fn item(&self) -> Option<ItemId> {
        match self {
            Record::Add { id, .. } | Record::Refresh { id, .. } | Record::Pin { id, .. } | Record::Unpin { id, .. } => Some(*id),
            _ => None,
        }
    }

    /// The ids whose removal this record announces (its intent, plan 1.3).
    pub fn removed(&self) -> &[ItemId] {
        match self {
            Record::Add { removed, .. } | Record::Refresh { removed, .. } | Record::Pin { removed, .. } | Record::Unpin { removed, .. } => removed,
            Record::Remove { ids, .. } => ids,
            Record::Source { .. } | Record::State { .. } | Record::Next { .. } => &[],
        }
    }

    /// The record holds the item's content: an addition, or a refresh with paths.
    pub fn bears_content(&self) -> bool {
        matches!(self, Record::Add { .. } | Record::Refresh { paths: Some(_), .. })
    }

    /// The payload bytes. `None` only when a length exceeds what the format holds.
    pub fn payload(&self) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        match self {
            Record::Add { at, source, hash, measure, body, removed, .. } => {
                put_i64(&mut out, at.0);
                put_u32(&mut out, source.0);
                put_u64(&mut out, hash.0);
                put_measure(&mut out, measure);
                match body {
                    Body::Text(t) => {
                        out.push(BODY_TEXT);
                        put_u32(&mut out, len32(t.units().len())?);
                        for u in t.units() {
                            out.extend_from_slice(&u.to_le_bytes());
                        }
                    }
                    Body::TextBlob { units, summary: None } => {
                        out.push(BODY_TEXT_BLOB);
                        put_u32(&mut out, *units);
                    }
                    Body::TextBlob { units, summary: Some(s) } => {
                        out.push(BODY_TEXT_BLOB_SUMMARY);
                        put_u32(&mut out, *units);
                        out.push(u8::from(s.cut_after));
                        put_str(&mut out, &s.text)?;
                    }
                    Body::ImageBlob => out.push(BODY_IMAGE_BLOB),
                    Body::Paths(p) => {
                        out.push(BODY_PATHS);
                        put_paths(&mut out, p)?;
                    }
                }
                put_ids(&mut out, removed)?;
            }
            Record::Refresh { at, source, paths, removed, .. } => {
                put_i64(&mut out, at.0);
                match source {
                    Some(s) => {
                        out.push(1);
                        put_u32(&mut out, s.0);
                    }
                    None => out.push(0),
                }
                match paths {
                    Some(p) => {
                        out.push(1);
                        put_paths(&mut out, p)?;
                    }
                    None => out.push(0),
                }
                put_ids(&mut out, removed)?;
            }
            Record::Pin { removed, .. } => put_ids(&mut out, removed)?,
            Record::Unpin { at, removed, .. } => {
                put_i64(&mut out, at.0);
                put_ids(&mut out, removed)?;
            }
            Record::Remove { cause, ids } => {
                out.push(cause.byte());
                put_ids(&mut out, ids)?;
            }
            Record::Source { name, .. } => put_str(&mut out, name)?,
            Record::State { at } => {
                put_i32(&mut out, at.x);
                put_i32(&mut out, at.y);
            }
            Record::Next { .. } => {}
        }
        Some(out)
    }

    /// The record a header and its checked payload describe.
    pub fn decode(kind: RecordKind, header_id: u64, payload: &[u8]) -> Result<Record, Malformed> {
        let mut c = Cursor::new(payload);
        let r = decode_in(kind, header_id, &mut c).ok_or(Malformed)?;
        if c.done() {
            Ok(r)
        } else {
            Err(Malformed)
        }
    }
}

fn decode_in(kind: RecordKind, header_id: u64, c: &mut Cursor<'_>) -> Option<Record> {
    let id = ItemId(header_id);
    Some(match kind {
        RecordKind::Add => {
            let at = Time(c.i64()?);
            let source = SourceId(c.u32()?);
            let hash = ContentHash(c.u64()?);
            let measure = get_measure(c)?;
            let body = match c.u8()? {
                BODY_TEXT => {
                    let n = c.count(2)?;
                    let units: Vec<u16> = c.take(n * 2)?.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
                    if units.len() * 2 > INLINE_TEXT_BYTES || measure != (Measure::Text { utf8_bytes: TextShape::of(&units).utf8_bytes }) {
                        return None;
                    }
                    Body::Text(TextBody::new(units))
                }
                BODY_TEXT_BLOB => {
                    let units = c.u32()?;
                    if !matches!(measure, Measure::Text { .. }) {
                        return None;
                    }
                    Body::TextBlob { units, summary: None }
                }
                BODY_TEXT_BLOB_SUMMARY => {
                    let units = c.u32()?;
                    let cut_after = match c.u8()? {
                        0 => false,
                        1 => true,
                        _ => return None,
                    };
                    let text = get_str(c)?;
                    if !matches!(measure, Measure::Text { .. }) || text.encode_utf16().count() > SUMMARY_UNITS {
                        return None;
                    }
                    Body::TextBlob { units, summary: Some(TextSummary { text, cut_after }) }
                }
                BODY_IMAGE_BLOB => {
                    if !matches!(measure, Measure::Image { .. }) {
                        return None;
                    }
                    Body::ImageBlob
                }
                BODY_PATHS => {
                    let p = get_paths(c)?;
                    if files_measure(&p) != measure {
                        return None;
                    }
                    Body::Paths(p)
                }
                _ => return None,
            };
            Record::Add { id, at, source, hash, measure, body, removed: get_ids(c)? }
        }
        RecordKind::Refresh => {
            let at = Time(c.i64()?);
            let source = match c.u8()? {
                0 => None,
                1 => Some(SourceId(c.u32()?)),
                _ => return None,
            };
            let paths = match c.u8()? {
                0 => None,
                1 => Some(get_paths(c)?),
                _ => return None,
            };
            Record::Refresh { id, at, source, paths, removed: get_ids(c)? }
        }
        RecordKind::Pin => Record::Pin { id, removed: get_ids(c)? },
        RecordKind::Unpin => Record::Unpin { id, at: Time(c.i64()?), removed: get_ids(c)? },
        RecordKind::Remove => {
            if header_id != 0 {
                return None;
            }
            let cause = Cause::from_byte(c.u8()?)?;
            Record::Remove { cause, ids: get_ids(c)? }
        }
        RecordKind::Source => Record::Source { id: SourceId(u32::try_from(header_id).ok()?), name: get_str(c)? },
        RecordKind::State => {
            if header_id != 0 {
                return None;
            }
            Record::State { at: PointPx { x: c.i32()?, y: c.i32()? } }
        }
        RecordKind::Next => Record::Next { id },
    })
}

/// The measure REQ-216 and REQ-262 count for a file list.
pub(crate) fn files_measure(p: &FilesBody) -> Measure {
    let count = |k: PathKind| p.paths().iter().filter(|q| q.kind == k).count() as u32;
    Measure::Files { files: count(PathKind::File), folders: count(PathKind::Folder), unknown: count(PathKind::Unknown) }
}

fn put_measure(out: &mut Vec<u8>, m: &Measure) {
    match *m {
        Measure::Text { utf8_bytes } => {
            out.push(MEASURE_TEXT);
            put_u64(out, utf8_bytes);
        }
        Measure::Image { width, height } => {
            out.push(MEASURE_IMAGE);
            put_u32(out, width);
            put_u32(out, height);
        }
        Measure::Files { files, folders, unknown } => {
            out.push(MEASURE_FILES);
            put_u32(out, files);
            put_u32(out, folders);
            put_u32(out, unknown);
        }
    }
}

fn get_measure(c: &mut Cursor<'_>) -> Option<Measure> {
    Some(match c.u8()? {
        MEASURE_TEXT => Measure::Text { utf8_bytes: c.u64()? },
        MEASURE_IMAGE => Measure::Image { width: c.u32()?, height: c.u32()? },
        MEASURE_FILES => Measure::Files { files: c.u32()?, folders: c.u32()?, unknown: c.u32()? },
        _ => return None,
    })
}

fn put_ids(out: &mut Vec<u8>, ids: &[ItemId]) -> Option<()> {
    put_u32(out, len32(ids.len())?);
    for id in ids {
        put_u64(out, id.0);
    }
    Some(())
}

fn get_ids(c: &mut Cursor<'_>) -> Option<Vec<ItemId>> {
    let n = c.count(8)?;
    let mut ids = Vec::with_capacity(n);
    for _ in 0..n {
        ids.push(ItemId(c.u64()?));
    }
    Some(ids)
}

fn put_str(out: &mut Vec<u8>, s: &str) -> Option<()> {
    put_u32(out, len32(s.len())?);
    out.extend_from_slice(s.as_bytes());
    Some(())
}

fn get_str(c: &mut Cursor<'_>) -> Option<String> {
    let n = c.count(1)?;
    String::from_utf8(c.take(n)?.to_vec()).ok()
}

fn put_paths(out: &mut Vec<u8>, p: &FilesBody) -> Option<()> {
    put_u32(out, len32(p.paths().len())?);
    for q in p.paths() {
        out.push(match q.kind {
            PathKind::File => 1,
            PathKind::Folder => 2,
            PathKind::Unknown => 3,
        });
        put_str(out, &q.path)?;
    }
    Some(())
}

fn get_paths(c: &mut Cursor<'_>) -> Option<FilesBody> {
    // Each path takes at least its kind byte and its length.
    let n = c.count(5)?;
    let mut paths = Vec::with_capacity(n);
    for _ in 0..n {
        let kind = match c.u8()? {
            1 => PathKind::File,
            2 => PathKind::Folder,
            3 => PathKind::Unknown,
            _ => return None,
        };
        paths.push(FilePath { path: get_str(c)?, kind });
    }
    Some(FilesBody::new(paths))
}
