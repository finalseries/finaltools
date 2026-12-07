//! Loading the store at start (REQ-207, REQ-247) from the log's bytes and one listing of `blobs\`, and the
//! work recovery has to finish (plan 1.3).
//!
//! - **The history** is the changes of the live records in log order, replayed ([`Loaded::history`]).
//! - **Intents.** An id named by any intent (the removal list of any live record) is never loaded. It is
//!   *unprocessed* while one of its content-bearing records is live or torn, or a blob file with its id exists;
//!   its [`Kill`] is in [`Loaded::kills`], in the order the intents first named the ids.
//! - **Superseded paths.** A refresh with paths that is older than the item's newest valid one, still live or
//!   torn, is killed too (a refresh whose supersession was cut short).
//! - **Damage.** A record whose header fails is passed over to the next valid header; one whose payload fails is
//!   attributed to its id: killed when an intent names the id, otherwise skipped. An addition that is skipped
//!   drops its item. A large text whose blob is missing or of the wrong length drops its item; an image whose
//!   pixel file is missing or of the wrong length stays and is unavailable (REQ-243).
//! - **Sweep.** Temporary blob files, blob files of no loaded item, and thumbnails of the wrong length are
//!   deleted. Names the store does not write are left alone.
//!
//! The adapter, before the clipboard thread starts: cuts the log back to [`Loaded::clean_end`] (only torn or
//! unreadable bytes lie past it), then runs every kill's steps in order, then deletes the sweep. Kills and
//! deletes can be repeated, so a crash during recovery is finished at the next start.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use ft_common::placement::PointPx;

use crate::history::{Change, History};
use crate::model::ItemId;
use crate::settings::ClipSettings;
use crate::store::blob::{pixel_file_len, text_blob_len, thumb_size, BlobKind, BlobName, Listed};
use crate::store::crc::crc32;
use crate::store::frame::{Header, LogHead, Scanned, Scanner, Unreadable, HEADER_LEN, LOG_HEAD_LEN, TRAILER_LEN};
use crate::store::ledger::{Kill, Ledger, Span, Step, Where};
use crate::store::record::{Body, Record, RecordKind};

/// What a log and a listing hold, and what recovery has to do.
pub struct Loaded {
    pub head: LogHead,
    /// The changes to replay, in log order.
    pub changes: Vec<Change>,
    /// Where each loaded item's content lies.
    pub ledger: Ledger,
    /// The newest name of each source id (REQ-202).
    pub sources: BTreeMap<u32, String>,
    /// The newest remembered window position (REQ-257).
    pub state: Option<PointPx>,
    /// The lowest id no record, intent or blob file has used.
    pub next_id: ItemId,
    /// Unprocessed removals and superseded records, to run in this order.
    pub kills: Vec<Kill>,
    /// Blob files to delete.
    pub sweep: Vec<String>,
    /// Image items whose pixel file is missing or of the wrong length (REQ-243). A pixel file of the right
    /// length can still fail its checksum; the adapter finds that when it reads the file.
    pub unavailable: BTreeSet<ItemId>,
    /// Image items with a pixel file of the right length but no usable thumbnail, to rebuild.
    pub thumbs: Vec<ItemId>,
    pub damage: Damage,
    /// The end of the last intact record, live or dead; the head's end when there is none.
    pub clean_end: u64,
}

/// What was found damaged, as counts only (REQ-299).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Damage {
    /// Bytes that held no valid header.
    pub skipped_bytes: u64,
    /// Live headers whose payload failed its checksum or ran past the end.
    pub torn: u32,
    /// Payloads that held their checksum but were not a record.
    pub malformed: u32,
    /// Items not loaded because their addition or their text could not be read.
    pub dropped: u32,
}

impl Loaded {
    /// What recovery does to a log of `log_len` bytes, in order: the cut back to [`Loaded::clean_end`], every
    /// kill, the sweep. Each step can be repeated.
    pub fn recovery_steps(&self, log_len: u64) -> Vec<Step<'static>> {
        let mut steps = Vec::new();
        if self.clean_end < log_len {
            steps.push(Step::Cut { len: self.clean_end });
        }
        for k in &self.kills {
            steps.extend(k.steps(self.head.sync));
        }
        steps.extend(self.sweep.iter().map(|name| Step::Delete { name: name.clone() }));
        steps
    }

    /// The history the log describes, with ids above every id ever used.
    pub fn history(&self, settings: ClipSettings) -> History {
        let mut h = History::replay(settings, &self.changes);
        h.reserve_ids(self.next_id);
        h
    }
}

/// Reads a log and a listing of `blobs\`. Fails only when the log's head is unreadable; an empty file is
/// unreadable too, so a new log starts with [`LogHead::encode`].
pub fn load(log: &[u8], listing: &[Listed]) -> Result<Loaded, Unreadable> {
    let head = LogHead::decode(log)?;
    let blobs: HashMap<BlobName, u64> = listing.iter().filter_map(|l| Some((BlobName::parse(&l.name)?, l.len))).collect();

    // Pass 1: every id an intent names, in the order first named, and the highest id in use.
    let mut named_order = Vec::new();
    let mut named = HashSet::new();
    let mut next = 1u64;
    for s in Scanner::new(log, head) {
        let (Scanned::Live { header, .. } | Scanned::Dead { header, .. } | Scanned::Torn { header, .. }) = s else { continue };
        if header.kind.names_item() {
            seen(header.id, &mut next);
        }
        if header.kind == RecordKind::Next {
            next = next.max(header.id);
        }
        if let Scanned::Live { payload, .. } = s {
            if let Ok(r) = Record::decode(header.kind, header.id, payload) {
                for id in r.removed() {
                    seen(id.0, &mut next);
                    if named.insert(*id) {
                        named_order.push(*id);
                    }
                }
            }
        }
    }
    for name in blobs.keys() {
        seen(name.id.0, &mut next);
    }

    // Pass 2.
    let mut out = Loaded {
        head,
        changes: Vec::new(),
        ledger: Ledger::new(),
        sources: BTreeMap::new(),
        state: None,
        next_id: ItemId(next),
        kills: Vec::new(),
        sweep: Vec::new(),
        unavailable: BTreeSet::new(),
        thumbs: Vec::new(),
        damage: Damage::default(),
        clean_end: LOG_HEAD_LEN.min(log.len()) as u64,
    };
    let mut named_records: HashMap<ItemId, Vec<Span>> = HashMap::new();
    let mut torn_refreshes: Vec<(ItemId, Span)> = Vec::new();
    let mut superseded: Vec<Kill> = Vec::new();
    let mut scanner = Scanner::new(log, head);
    while let Some(s) = scanner.next() {
        let torn = match s {
            Scanned::Skipped { from, to } => {
                out.damage.skipped_bytes += to - from;
                continue;
            }
            Scanned::Dead { .. } => {
                out.clean_end = scanner.position();
                continue;
            }
            Scanned::Torn { at, header, zero_end } => {
                out.damage.torn += 1;
                Span { at, header, zero_end }
            }
            Scanned::Live { at, header, payload } => match Record::decode(header.kind, header.id, payload) {
                Err(_) => {
                    out.damage.malformed += 1;
                    out.clean_end = scanner.position();
                    Span::whole(at, header)
                }
                Ok(r) => {
                    out.clean_end = scanner.position();
                    let span = Span::whole(at, header);
                    if let Some(kills) = take(&mut out, &named, &blobs, &mut named_records, span, &r) {
                        superseded.extend(kills);
                    }
                    continue;
                }
            },
        };
        // A torn or malformed record.
        if !torn.header.kind.names_item() {
            continue;
        }
        let id = ItemId(torn.header.id);
        if named.contains(&id) {
            if torn.header.kind.may_bear_content() {
                named_records.entry(id).or_default().push(torn);
            }
        } else if torn.header.kind == RecordKind::Add {
            out.damage.dropped += 1;
        } else if torn.header.kind == RecordKind::Refresh {
            torn_refreshes.push((id, torn));
        }
    }

    // Kills, first those of the intents, then the superseded records. Records past `clean_end` go with the cut.
    let clean_end = out.clean_end;
    for id in named_order {
        let mut records = named_records.remove(&id).unwrap_or_default();
        records.retain(|s| s.at < clean_end);
        let mut names: Vec<BlobName> = blobs.keys().filter(|n| n.id == id).copied().collect();
        names.sort();
        let kill = Kill { id, records, blobs: names.iter().map(BlobName::file_name).collect() };
        if !kill.is_empty() {
            out.kills.push(kill);
        }
    }
    out.kills.extend(superseded);
    for (id, span) in torn_refreshes {
        let newest = out.ledger.get(id).and_then(|l| l.paths);
        if span.at < clean_end && newest.is_some_and(|p| span.at < p.at) {
            out.kills.push(Kill { id, records: vec![span], blobs: Vec::new() });
        }
    }

    sweep(&mut out, &named, &blobs);
    Ok(out)
}

/// Raises `next` above `id`.
fn seen(id: u64, next: &mut u64) {
    *next = (*next).max(id.saturating_add(1));
}

/// Takes one decoded live record into the load. Returns the kills of superseded records it calls for.
fn take(
    out: &mut Loaded,
    named: &HashSet<ItemId>,
    blobs: &HashMap<BlobName, u64>,
    named_records: &mut HashMap<ItemId, Vec<Span>>,
    span: Span,
    r: &Record,
) -> Option<Vec<Kill>> {
    if let Some(id) = r.item() {
        if named.contains(&id) {
            if r.bears_content() {
                named_records.entry(id).or_default().push(span);
            }
            return None;
        }
    }
    match r {
        Record::Add { id, body, .. } => {
            let text_blob_ok = match body {
                Body::TextBlob { units, .. } => blobs.get(&BlobName::new(*id, BlobKind::Text)) == Some(&text_blob_len(*units)),
                _ => true,
            };
            // A second addition of a held id is a writer's error; the first one stands.
            if out.ledger.get(*id).is_some() || !text_blob_ok {
                out.damage.dropped += u32::from(!text_blob_ok);
                return None;
            }
        }
        Record::Refresh { id, .. } if out.ledger.get(*id).is_none() => return None,
        Record::Source { id, name } => {
            out.sources.insert(id.0, name.clone());
            return None;
        }
        Record::State { at } => {
            out.state = Some(*at);
            return None;
        }
        _ => {}
    }
    // The ids of the removal lists are all named, so none is held: only supersessions come back.
    let kills = out.ledger.note(span, r);
    out.changes.extend(r.to_change());
    Some(kills)
}

fn sweep(out: &mut Loaded, named: &HashSet<ItemId>, blobs: &HashMap<BlobName, u64>) {
    let mut sweep = Vec::new();
    for (name, len) in blobs {
        if named.contains(&name.id) {
            continue;
        }
        let place = out.ledger.get(name.id).map(|l| l.body);
        match place {
            _ if name.temp => sweep.push(*name),
            Some(w) if w.blobs().contains(&name.kind) => {
                if let (Where::Image { width, height }, BlobKind::Thumb) = (w, name.kind) {
                    let (tw, th) = thumb_size(width, height);
                    if *len != pixel_file_len(tw, th) {
                        sweep.push(*name);
                    }
                }
            }
            _ => sweep.push(*name),
        }
    }
    let ids: Vec<ItemId> = out.ledger.ids().collect();
    for id in ids {
        let Some(Where::Image { width, height }) = out.ledger.get(id).map(|l| l.body) else { continue };
        let px = blobs.get(&BlobName::new(id, BlobKind::Pixels));
        if px != Some(&pixel_file_len(width, height)) {
            out.unavailable.insert(id);
            continue;
        }
        let th = BlobName::new(id, BlobKind::Thumb);
        if !blobs.contains_key(&th) || sweep.contains(&th) {
            out.thumbs.push(id);
        }
    }
    out.thumbs.sort();
    sweep.sort();
    out.sweep = sweep.iter().map(BlobName::file_name).collect();
}

/// Whether to compact: when the bytes a compaction gives back exceed half of the log while running, or a
/// quarter at start (plan 1.3). `live_bytes` is [`Ledger::live_bytes`]. The adapter compacts only when no kill
/// is waiting.
pub fn compaction_due(log_len: u64, live_bytes: u64, at_start: bool) -> bool {
    let waste = log_len.saturating_sub(LOG_HEAD_LEN as u64 + live_bytes);
    if at_start {
        waste.saturating_mul(4) > log_len
    } else {
        waste.saturating_mul(2) > log_len
    }
}

/// The live record a span points at, read again from the log: its header and payload intact and its payload
/// a record. The adapter reads an item's inline text or paths this way (`Store::holds`, a take).
pub fn record_at(log: &[u8], head: LogHead, span: &Span) -> Option<Record> {
    let at = usize::try_from(span.at).ok()?;
    let bytes = log.get(at..)?;
    let header = Header::decode(bytes, head.sync)?;
    if header != span.header {
        return None;
    }
    let end = HEADER_LEN.checked_add(header.len as usize)?;
    let payload = bytes.get(HEADER_LEN..end)?;
    let sum = bytes.get(end..end.checked_add(TRAILER_LEN)?)?;
    if crc32(payload).to_le_bytes() != sum {
        return None;
    }
    Record::decode(header.kind, header.id, payload).ok()
}
