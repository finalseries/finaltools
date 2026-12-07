//! Where each item's content lies, and the durable steps of a change and of a kill (plan 1.3).
//!
//! The adapter executes [`Step`]s in order and makes each one durable (written and flushed) before the next.
//! The order is the plan's:
//!
//! - **A change** ([`change_steps`]): its blob files first, each written under a temporary name and renamed,
//!   then the record appended. The history changes only after the append succeeded; a failed append is cut
//!   back to the length the log had (REQ-246).
//! - **A kill** ([`Kill::steps`]): the payloads of the item's content-bearing records zeroed, then their headers
//!   rewritten as dead, then its blob files deleted. Every step can be repeated, and a payload is zero before
//!   any header changes.
//!
//! After an append the [`Ledger`] tells which kills the record calls for: one per id of its intent, and for a
//! refresh with paths, the previous refresh with paths. Kills are executed one at a time in the order they are
//! returned. That order matters: a kill zeroes the record that holds it, and with it any intent the record
//! carries, so every id that record named must already be processed; first in, first out guarantees it.

use std::borrow::Cow;
use std::collections::HashMap;

use crate::content::Content;
use crate::history::Change;
use crate::model::{ItemId, Measure};
use crate::store::blob::{text_blob, BlobKind, BlobName, PixelHead};
use crate::store::frame::{frame, Header, Liveness, Sync, HEADER_LEN, TRAILER_LEN};
use crate::store::record::{Body, Cause, Mismatch, Record};

/// One durable step on the store's files. Names are file names in `blobs\`; offsets are in `history.log`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step<'a> {
    /// Create the file and write the parts, one after the other.
    Write { name: String, parts: Vec<Cow<'a, [u8]>> },
    /// Rename a file of `blobs\`, replacing any file of the new name.
    Rename { from: String, to: String },
    /// Append to the log, which is `at` bytes long. If it fails, cut the log back to `at`.
    Append { at: u64, bytes: Vec<u8> },
    /// Overwrite `from..to` of the log with zeros.
    Zero { from: u64, to: u64 },
    /// Overwrite the log at `at`.
    Overwrite { at: u64, bytes: Vec<u8> },
    /// Delete a file of `blobs\`; one that does not exist is not an error.
    Delete { name: String },
    /// Cut the log back to `len` bytes: after a failed append, and at start past the last intact record.
    Cut { len: u64 },
}

/// The record that keeps `change` and the steps that keep it: blobs, then the append at `at`, the log's length.
pub fn change_steps<'a>(
    sync: Sync,
    at: u64,
    change: &Change,
    content: Option<&'a Content>,
    cause: Cause,
) -> Result<(Record, Vec<Step<'a>>), Mismatch> {
    let record = Record::from_change(change, content, cause)?;
    let mut steps = Vec::new();
    if let Record::Add { id, body, .. } = &record {
        let blob = match (body, content) {
            (Body::TextBlob { .. }, Some(Content::Text(t))) => Some((BlobKind::Text, vec![Cow::Owned(text_blob(t))])),
            (Body::ImageBlob, Some(Content::Image(i))) => {
                Some((BlobKind::Pixels, vec![Cow::Owned(PixelHead::of(*id, i).encode(BlobKind::Pixels).to_vec()), Cow::Borrowed(i.pixels())]))
            }
            _ => None,
        };
        if let Some((kind, parts)) = blob {
            let name = BlobName::new(*id, kind);
            steps.push(Step::Write { name: name.temp().file_name(), parts });
            steps.push(Step::Rename { from: name.temp().file_name(), to: name.file_name() });
        }
    }
    steps.push(Step::Append { at, bytes: record_frame(sync, &record)? });
    Ok((record, steps))
}

/// The framed bytes of a record.
pub fn record_frame(sync: Sync, record: &Record) -> Result<Vec<u8>, Mismatch> {
    let payload = record.payload().ok_or(Mismatch)?;
    frame(sync, record.kind(), record.header_id(), &payload).ok_or(Mismatch)
}

/// A record of the log, as a kill needs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    /// Where its header starts.
    pub at: u64,
    pub header: Header,
    /// The end of the bytes a kill zeroes; the payload starts right after the header.
    pub zero_end: u64,
}

impl Span {
    /// A record framed whole at `at`.
    pub fn whole(at: u64, header: Header) -> Span {
        Span { at, header, zero_end: at + HEADER_LEN as u64 + u64::from(header.len) }
    }

    /// The bytes of the whole frame.
    pub fn frame_len(&self) -> u64 {
        HEADER_LEN as u64 + u64::from(self.header.len) + TRAILER_LEN as u64
    }
}

/// The removal of one item's content, or of a superseded record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kill {
    pub id: ItemId,
    /// Records to zero and mark dead, in log order.
    pub records: Vec<Span>,
    /// Blob files to delete.
    pub blobs: Vec<String>,
}

impl Kill {
    /// The plan's order: every payload zeroed, then every header dead, then the blobs deleted.
    pub fn steps(&self, sync: Sync) -> Vec<Step<'static>> {
        let mut steps: Vec<Step<'static>> =
            self.records.iter().map(|s| Step::Zero { from: s.at + HEADER_LEN as u64, to: s.zero_end }).collect();
        steps.extend(self.records.iter().map(|s| Step::Overwrite { at: s.at, bytes: s.header.dead().encode(sync).to_vec() }));
        steps.extend(self.blobs.iter().map(|b| Step::Delete { name: b.clone() }));
        steps
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty() && self.blobs.is_empty()
    }
}

/// What the ledger knows of one live item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Located {
    /// Its addition record.
    pub add: Span,
    /// Its newest refresh with paths, when it has one; the addition holds the paths until then.
    pub paths: Option<Span>,
    /// Where its content lies.
    pub body: Where,
}

/// Where an item's content lies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Where {
    /// In its addition record.
    InlineText,
    /// In its addition record or its newest refresh with paths.
    Paths,
    /// In `<id>.txt`, of this many code units.
    TextBlob { units: u32 },
    /// In `<id>.px`, with its thumbnail in `<id>.th`.
    Image { width: u32, height: u32 },
}

impl Where {
    fn of(body: &Body, measure: Measure) -> Where {
        match (body, measure) {
            (Body::Text(_), _) => Where::InlineText,
            (Body::TextBlob { units, .. }, _) => Where::TextBlob { units: *units },
            (Body::ImageBlob, Measure::Image { width, height }) => Where::Image { width, height },
            (Body::ImageBlob, _) => Where::Image { width: 0, height: 0 },
            (Body::Paths(_), _) => Where::Paths,
        }
    }

    /// The blob files an item of this kind has.
    pub fn blobs(&self) -> &'static [BlobKind] {
        match self {
            Where::InlineText | Where::Paths => &[],
            Where::TextBlob { .. } => &[BlobKind::Text],
            Where::Image { .. } => &[BlobKind::Pixels, BlobKind::Thumb],
        }
    }
}

/// The location of every live item's content records, kept beside the history's index.
#[derive(Clone, Debug, Default)]
pub struct Ledger {
    items: HashMap<ItemId, Located>,
}

impl Ledger {
    pub fn new() -> Ledger {
        Ledger::default()
    }

    pub fn get(&self, id: ItemId) -> Option<&Located> {
        self.items.get(&id)
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn ids(&self) -> impl Iterator<Item = ItemId> + '_ {
        self.items.keys().copied()
    }

    /// The bytes a compaction would keep of the items' records: each item's addition and newest refresh with
    /// paths. The log's length minus this, less the few bytes of source and state records, is what a
    /// compaction gives back.
    pub fn live_bytes(&self) -> u64 {
        self.items.values().map(|l| l.add.frame_len() + l.paths.map_or(0, |p| p.frame_len())).sum()
    }

    /// REQ-298: what the current history occupies on disk, each item's content-bearing records
    /// ([`Ledger::live_bytes`]) and its blob files, whose lengths `blob_len` gives by file name (0 for a file
    /// that is not there). Nothing else in the folder counts: not data that could not be read at start and
    /// stays on disk (REQ-247), nor the records of removed items, nor the log's own head and bookkeeping, so
    /// the readout depends on the history alone.
    pub fn held_bytes(&self, blob_len: impl Fn(&str) -> u64) -> u64 {
        let blobs: u64 = self.items.iter().flat_map(|(id, l)| l.body.blobs().iter().map(|k| blob_len(&BlobName::new(*id, *k).file_name()))).sum();
        self.live_bytes() + blobs
    }

    /// Notes a record appended whole at `at` and returns the kills it calls for, in the order to run them:
    /// one per id of its intent, then the refresh with paths it supersedes.
    /// `frame_len` is the length of the appended bytes.
    pub fn appended(&mut self, at: u64, frame_len: u64, record: &Record) -> Vec<Kill> {
        let len = frame_len.saturating_sub((HEADER_LEN + TRAILER_LEN) as u64) as u32;
        let header = Header { kind: record.kind(), state: Liveness::Live, id: record.header_id(), len };
        self.note(Span::whole(at, header), record)
    }

    /// [`Ledger::appended`] for a record whose span is known, as a loader reads it.
    pub(crate) fn note(&mut self, span: Span, record: &Record) -> Vec<Kill> {
        let mut superseded = None;
        match record {
            Record::Add { id, body, measure, .. } => {
                self.items.insert(*id, Located { add: span, paths: None, body: Where::of(body, *measure) });
            }
            Record::Refresh { id, paths: Some(_), .. } => {
                if let Some(l) = self.items.get_mut(id) {
                    superseded = l.paths.replace(span);
                }
            }
            _ => {}
        }
        let mut kills: Vec<Kill> = record.removed().iter().filter_map(|id| self.forget(*id)).collect();
        if let (Some(old), Some(id)) = (superseded, record.item()) {
            kills.push(Kill { id, records: vec![old], blobs: Vec::new() });
        }
        kills
    }

    /// Drops an item and returns the kill of its content; `None` for an id the ledger does not hold.
    pub fn forget(&mut self, id: ItemId) -> Option<Kill> {
        let l = self.items.remove(&id)?;
        let mut records = vec![l.add];
        records.extend(l.paths);
        let blobs = l.body.blobs().iter().map(|k| BlobName::new(id, *k).file_name()).collect();
        Some(Kill { id, records, blobs })
    }
}
