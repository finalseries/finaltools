//! Compaction (plan 1.3): a new log with one addition per live item, carrying its current state and paths, so
//! that dead and superseded records stop taking space. Pinned items are each followed by their pin, in pin
//! order; the normal zone follows from its back to its front, so replaying the new log gives the same zones
//! (REQ-227). The new log also keeps the newest name of every source, the remembered window position and the
//! next item id. It is built only when no kill is waiting: deleted content is then already zero, and every
//! record the new log leaves out belongs to an item that is gone or to a change already absorbed.

use crate::content::Content;
use crate::history::{Change, Store, StoreFailed};
use crate::model::{Entry, ItemId, Time};
use crate::settings::ClipSettings;
use crate::store::blob::Listed;
use crate::store::frame::{LogHead, Sync, Unreadable};
use crate::store::ledger::{record_frame, Where};
use crate::store::load::{load, record_at, Loaded};
use crate::store::record::{Body, Record};
use ft_common::placement::PointPx;

/// Why no compacted log was built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompactError {
    /// The log's head cannot be read.
    Unreadable,
    /// A kill is waiting; run it first.
    Pending,
    /// A live item's record could not be read again or encoded.
    Damaged,
}

impl From<Unreadable> for CompactError {
    fn from(_: Unreadable) -> CompactError {
        CompactError::Unreadable
    }
}

/// The bytes of the compacted log, with the new sync mark `sync`. The adapter writes them to a temporary file
/// and renames it over the old log.
pub fn compact(log: &[u8], listing: &[Listed], sync: Sync) -> Result<Vec<u8>, CompactError> {
    let loaded = load(log, listing)?;
    if !loaded.kills.is_empty() {
        return Err(CompactError::Pending);
    }
    let mut history = loaded.history(unlimited());
    // Long before any item was used: nothing has expired, so the view holds every item.
    let view = history.at(Time(i64::MIN), &mut Untouched);
    let mut out = LogHead { sync }.encode().to_vec();
    let mut put = |r: &Record| -> Result<(), CompactError> {
        out.extend(record_frame(sync, r).map_err(|_| CompactError::Damaged)?);
        Ok(())
    };
    put(&Record::Next { id: loaded.next_id })?;
    for (id, name) in &loaded.sources {
        put(&Record::Source { id: crate::model::SourceId(*id), name: name.clone() })?;
    }
    if let Some(at) = loaded.state {
        put(&Record::State { at: PointPx { x: at.x, y: at.y } })?;
    }
    for e in view.pinned() {
        put(&addition(log, &loaded, e)?)?;
        put(&Record::Pin { id: e.id(), removed: Vec::new() })?;
    }
    let normal: Vec<&Entry> = view.normal().collect();
    for e in normal.into_iter().rev() {
        put(&addition(log, &loaded, e)?)?;
    }
    Ok(out)
}

/// The item's addition record with its current time, source, measure and paths.
fn addition(log: &[u8], loaded: &Loaded, e: &Entry) -> Result<Record, CompactError> {
    let place = loaded.ledger.get(e.id()).ok_or(CompactError::Damaged)?;
    let Some(Record::Add { body, .. }) = record_at(log, loaded.head, &place.add) else {
        return Err(CompactError::Damaged);
    };
    let body = match (place.body, place.paths) {
        (Where::Paths, Some(span)) => match record_at(log, loaded.head, &span) {
            Some(Record::Refresh { paths: Some(p), .. }) => Body::Paths(p),
            _ => return Err(CompactError::Damaged),
        },
        _ => body,
    };
    Ok(Record::Add { id: e.id(), at: e.last_used(), source: e.source(), hash: e.hash(), measure: e.measure(), body, removed: Vec::new() })
}

/// Settings under which nothing is ever removed, for reading the zones of a log as they are.
fn unlimited() -> ClipSettings {
    ClipSettings { max_items: u32::MAX, retention_days: u32::MAX, image_total: u64::MAX, ..ClipSettings::default() }
}

/// A store that keeps nothing, for a history that only reads.
struct Untouched;

impl Store for Untouched {
    fn holds(&self, _: ItemId, _: &Content) -> bool {
        false
    }

    fn record(&mut self, _: &Change, _: Option<&Content>) -> Result<(), StoreFailed> {
        Ok(())
    }
}
