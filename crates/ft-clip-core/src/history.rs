//! The history: two zones over an index of entries, changed only by [`Change`]s.
//!
//! Every operation works out its change from the current state without touching it, hands the change to the
//! [`Store`], and applies it only when the store kept it. Replaying the kept changes in order rebuilds the same
//! history ([`History::replay`]), which is how a restart restores it (REQ-207).

use std::collections::{hash_map, BTreeMap, HashMap};

use crate::capture::{screen, Clipboard, Decision};
use crate::content::Content;
use crate::model::{ContentHash, Entry, ItemId, Kind, Measure, Order, SourceId, Time, Zone};
use crate::settings::{ClipSettings, Setting, PIN_LIMIT};
use crate::store::record::Cause;

/// Where content and changes are kept.
pub trait Store {
    /// Whether the kept content of `id` is `content` (REQ-223), asked after the digests matched. False when
    /// the kept content cannot be read whole and intact, so a damaged image is never refreshed by a copy of
    /// its picture (REQ-230).
    fn holds(&self, id: ItemId, content: &Content) -> bool;

    /// Keeps a change before the history applies it. `content` is the new item's content for an addition, and
    /// the new file list for a copy that refreshes a file item (REQ-225); otherwise `None`. Content of every id
    /// in `change.removed` is to be deleted (REQ-234, REQ-290, REQ-294).
    ///
    /// On an error the history stays as it was, except for an expiry, the refresh after a successful take and
    /// the removal of a text found damaged: those record what has already happened, and are applied either way.
    fn record(&mut self, change: &Change, content: Option<&Content>) -> Result<(), StoreFailed>;

    /// Why the next change whose op is [`Op::Remove`] removes; the history says so right before it records one.
    fn removal_cause(&mut self, _cause: Cause) {}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoreFailed;

/// One change of the history: an operation, then the removal of every id in `removed`, in that order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub op: Op,
    /// Every item this change removes: expired ones first, then images over 图片总量上限, then items over
    /// 最大条数 (REQ-232, REQ-237), or the targets of a delete or clear.
    pub removed: Vec<ItemId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    /// A new item at the front of the normal zone.
    Add { id: ItemId, at: Time, source: SourceId, hash: ContentHash, measure: Measure },
    /// A copy (with its source, and for a file item its new path kinds) or a take of an existing item: its
    /// time is `at`, and in the normal zone it moves to the front (REQ-225, REQ-226, REQ-229).
    Refresh { id: ItemId, at: Time, source: Option<SourceId>, measure: Option<Measure> },
    /// To the end of the pinned zone (REQ-288).
    Pin { id: ItemId },
    /// To the front of the normal zone, used at `at` (REQ-289).
    Unpin { id: ItemId, at: Time },
    /// Removals only.
    Remove,
}

/// Why an operation did not happen. The history is unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// No such item, or it has expired (REQ-234).
    Gone,
    /// The pinned zone is full (REQ-236).
    PinnedFull,
    /// The image's kept pixels are missing or damaged (REQ-243).
    ImageUnavailable,
    /// The text's kept content is missing or damaged, found when it was to be shown or taken (REQ-243). Unlike
    /// the other refusals this one removes the item, from either zone (REQ-235, REQ-286).
    TextDamaged,
    /// Every path of the file item is gone (REQ-245).
    AllPathsGone,
    /// The clipboard stayed busy past the write deadline (REQ-286).
    ClipboardBusy,
    /// The clipboard was emptied, then the content could not be put on it (REQ-286).
    ClipboardEmptied,
    /// A setting outside its range (REQ-297).
    OutOfRange(Setting),
    /// The store could not keep the change.
    StoreFailed,
}

/// A take the adapter completed: the content is on the system clipboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Written {
    /// Gone paths left out of a file item (REQ-245); the user is told how many.
    pub skipped_paths: u32,
}

/// REQ-245: which paths of a file item a take writes. `exists` holds, in path order, whether each path exists
/// at the moment of the take. Returns how many are skipped, or a refusal when none exists.
pub fn file_take(exists: &[bool]) -> Result<u32, Refusal> {
    let gone = exists.iter().filter(|e| !**e).count() as u32;
    if gone as usize == exists.len() {
        Err(Refusal::AllPathsGone)
    } else {
        Ok(gone)
    }
}

/// What a clear removes (REQ-292, REQ-293).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clear {
    /// `None` for 清空全部, or one kind.
    pub kind: Option<Kind>,
    /// 同时移除置顶项.
    pub pinned_too: bool,
}

/// REQ-298, counting every item not expired at the instant of the [`View`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Readouts {
    pub total: u32,
    pub text: u32,
    pub image: u32,
    pub files: u32,
    pub pinned: u32,
    /// Metered bytes of every image item, pinned and unavailable ones included (REQ-241); above 图片总量上限
    /// while pinned images alone exceed it (REQ-237).
    pub image_bytes: u64,
    /// What the store occupies on disk, as the store reports it.
    pub disk_bytes: u64,
}

pub struct History {
    settings: ClipSettings,
    entries: HashMap<ItemId, Entry>,
    /// By pin tick, first pinned first.
    pinned: BTreeMap<Order, ItemId>,
    /// By use tick; iterated from the back, most recent first.
    normal: BTreeMap<Order, ItemId>,
    next_id: u64,
    next_order: u64,
}

/// An item at the front of the normal zone after a change.
struct Front {
    id: ItemId,
    image_bytes: u64,
    /// A new item, whose image bytes the history does not hold yet.
    new: bool,
}

impl History {
    pub fn new(settings: ClipSettings) -> History {
        History {
            settings,
            entries: HashMap::new(),
            pinned: BTreeMap::new(),
            normal: BTreeMap::new(),
            next_id: 1,
            next_order: 1,
        }
    }

    /// The history the kept changes describe, in the order they were kept.
    pub fn replay<'a>(settings: ClipSettings, changes: impl IntoIterator<Item = &'a Change>) -> History {
        let mut h = History::new(settings);
        for c in changes {
            h.apply(c);
        }
        h
    }

    /// Ids below `next` are never assigned from now on: a store that has seen them, even only in removed
    /// records, passes its lowest unused id here after a replay.
    pub fn reserve_ids(&mut self, next: ItemId) {
        self.next_id = self.next_id.max(next.0);
    }

    pub fn settings(&self) -> &ClipSettings {
        &self.settings
    }

    /// The history at `now`. Items expired by then are removed first and for good: a later clock set back does
    /// not bring them back (REQ-234).
    pub fn at(&mut self, now: Time, store: &mut impl Store) -> View<'_> {
        let removed = self.removals(now, &self.settings, None, &[]);
        if !removed.is_empty() {
            let change = Change { op: Op::Remove, removed };
            store.removal_cause(Cause::Expiry);
            let _ = store.record(&change, None);
            self.apply(&change);
        }
        View(self)
    }

    /// One copy, through every stage of REQ-214.
    pub fn collect(&mut self, clip: &impl Clipboard, now: Time, store: &mut impl Store) -> Decision {
        let content = match screen(clip, &self.settings) {
            Ok(c) => c,
            Err(skip) => return Decision::Skipped(skip),
        };
        let source = clip.source();
        let measure = content.measure();
        let hash = content.hash();
        // Expired items take no part: an expired item is never refreshed back into the history.
        let expired = self.removals(now, &self.settings, None, &[]);
        let same = self
            .zone_order()
            .find(|e| e.measure.kind() == measure.kind() && e.hash == hash && !expired.contains(&e.id) && store.holds(e.id, &content));
        let (change, decision) = match same {
            Some(e) => {
                let id = e.id;
                let front = (e.zone == Zone::Normal).then_some(Front { id, image_bytes: 0, new: false });
                let files = (measure.kind() == Kind::Files).then_some(measure);
                let removed = self.removals(now, &self.settings, front, &[]);
                (Change { op: Op::Refresh { id, at: now, source: Some(source), measure: files }, removed }, Decision::Refreshed(id))
            }
            None => {
                let image_bytes = measure.image_bytes();
                if image_bytes > 0 && self.pinned_image_bytes() + image_bytes > self.settings.image_total {
                    return Decision::ImageQuota;
                }
                let id = ItemId(self.next_id);
                let removed = self.removals(now, &self.settings, Some(Front { id, image_bytes, new: true }), &[]);
                (Change { op: Op::Add { id, at: now, source, hash, measure }, removed }, Decision::Added(id))
            }
        };
        let kept = match change.op {
            Op::Add { .. } => Some(&content),
            Op::Refresh { measure: Some(_), .. } => Some(&content),
            _ => None,
        };
        if store.record(&change, kept).is_err() {
            return Decision::StoreFailed;
        }
        self.apply(&change);
        decision
    }

    /// REQ-288, REQ-236. Pinning a pinned item changes nothing.
    pub fn pin(&mut self, id: ItemId, now: Time, store: &mut impl Store) -> Result<(), Refusal> {
        let e = self.live(id, now)?;
        if e.zone == Zone::Pinned {
            return Ok(());
        }
        if self.pinned.len() >= PIN_LIMIT {
            return Err(Refusal::PinnedFull);
        }
        let removed = self.removals(now, &self.settings, None, &[id]);
        self.commit(Change { op: Op::Pin { id }, removed }, store)
    }

    /// REQ-289. Unpinning an item of the normal zone changes nothing.
    pub fn unpin(&mut self, id: ItemId, now: Time, store: &mut impl Store) -> Result<(), Refusal> {
        let e = self.live(id, now)?;
        if e.zone == Zone::Normal {
            return Ok(());
        }
        let front = Front { id, image_bytes: e.measure.image_bytes(), new: false };
        let removed = self.removals(now, &self.settings, Some(front), &[]);
        self.commit(Change { op: Op::Unpin { id, at: now }, removed }, store)
    }

    /// REQ-290.
    pub fn delete(&mut self, id: ItemId, now: Time, store: &mut impl Store) -> Result<(), Refusal> {
        self.live(id, now)?;
        let mut removed = vec![id];
        removed.extend(self.removals(now, &self.settings, None, &[id]));
        store.removal_cause(Cause::Delete);
        self.commit(Change { op: Op::Remove, removed }, store)
    }

    /// REQ-292, REQ-293, after the user confirmed. Returns how many items were removed.
    pub fn clear(&mut self, clear: Clear, now: Time, store: &mut impl Store) -> Result<usize, Refusal> {
        let zones: &[Zone] = if clear.pinned_too { &[Zone::Pinned, Zone::Normal] } else { &[Zone::Normal] };
        let targets: Vec<ItemId> = self
            .zone_order()
            .filter(|e| zones.contains(&e.zone) && clear.kind.is_none_or(|k| e.measure.kind() == k))
            .map(|e| e.id)
            .collect();
        let count = targets.len();
        let mut removed = targets.clone();
        removed.extend(self.removals(now, &self.settings, None, &targets));
        if removed.is_empty() {
            return Ok(0);
        }
        store.removal_cause(Cause::Clear);
        self.commit(Change { op: Op::Remove, removed }, store)?;
        Ok(count)
    }

    /// REQ-237: new settings take effect at once. Lowered limits remove, in REQ-232's order; raised ones
    /// restore nothing; a lowered single-item limit applies to later copies only.
    pub fn set_settings(&mut self, settings: ClipSettings, now: Time, store: &mut impl Store) -> Result<(), Refusal> {
        settings.check().map_err(Refusal::OutOfRange)?;
        let removed = self.removals(now, &settings, None, &[]);
        if !removed.is_empty() {
            store.removal_cause(Cause::Limit);
            self.commit(Change { op: Op::Remove, removed }, store)?;
        }
        self.settings = settings;
        Ok(())
    }

    /// REQ-243: a text item whose kept content the preview or a take found missing or damaged. It is removed
    /// as a delete removes it (REQ-290), whichever zone it is in (REQ-235); the removal is applied even when
    /// the store cannot record it, since the content is already lost. Any other kind is left as it is and
    /// refused with [`Refusal::Gone`]: an image with damaged pixels stays ([`Refusal::ImageUnavailable`]).
    pub fn text_damaged(&mut self, id: ItemId, now: Time, store: &mut impl Store) -> Result<(), Refusal> {
        let e = self.live(id, now)?;
        if e.measure.kind() != Kind::Text {
            return Err(Refusal::Gone);
        }
        let mut removed = vec![id];
        removed.extend(self.removals(now, &self.settings, None, &[id]));
        let change = Change { op: Op::Remove, removed };
        store.removal_cause(Cause::Delete);
        let _ = store.record(&change, None);
        self.apply(&change);
        Ok(())
    }

    /// REQ-229, REQ-279 to REQ-286. `write` puts the item back on the system clipboard and reports what
    /// happened; only a successful write refreshes the item. A refusal leaves the item as it was, except
    /// [`Refusal::TextDamaged`] for a text item, which removes it ([`History::text_damaged`]).
    pub fn take(
        &mut self,
        id: ItemId,
        now: Time,
        store: &mut impl Store,
        write: impl FnOnce(&Entry) -> Result<Written, Refusal>,
    ) -> Result<Written, Refusal> {
        let e = self.live(id, now)?;
        let written = match write(e) {
            Ok(w) => w,
            Err(Refusal::TextDamaged) => {
                // Only a text item is removed; any other is left as it is.
                let _ = self.text_damaged(id, now, store);
                return Err(Refusal::TextDamaged);
            }
            Err(r) => return Err(r),
        };
        let front = (e.zone == Zone::Normal).then_some(Front { id, image_bytes: 0, new: false });
        let removed = self.removals(now, &self.settings, front, &[]);
        let change = Change { op: Op::Refresh { id, at: now, source: None, measure: None }, removed };
        let _ = store.record(&change, None);
        self.apply(&change);
        Ok(written)
    }

    /// Applies one change. Ids the history does not hold are passed over, so a replay of a damaged store
    /// keeps what it can (REQ-247).
    pub fn apply(&mut self, change: &Change) {
        match change.op {
            Op::Add { id, at, source, hash, measure } => {
                if let hash_map::Entry::Vacant(slot) = self.entries.entry(id) {
                    // `self.tick()` inlined: it would borrow all of `self` while `slot` holds `self.entries`.
                    let stamp = Order(self.next_order);
                    self.next_order += 1;
                    self.normal.insert(stamp, id);
                    slot.insert(Entry { id, zone: Zone::Normal, stamp, last_used: at, source, hash, measure });
                    self.next_id = self.next_id.max(id.0 + 1);
                }
            }
            Op::Refresh { id, at, source, measure } => {
                if let Some(e) = self.entries.get_mut(&id) {
                    e.last_used = at;
                    e.source = source.unwrap_or(e.source);
                    e.measure = measure.unwrap_or(e.measure);
                    if e.zone == Zone::Normal {
                        self.place(id, Zone::Normal);
                    }
                }
            }
            Op::Pin { id } => {
                if self.entries.get(&id).is_some_and(|e| e.zone == Zone::Normal) {
                    self.place(id, Zone::Pinned);
                }
            }
            Op::Unpin { id, at } => {
                if let Some(e) = self.entries.get_mut(&id).filter(|e| e.zone == Zone::Pinned) {
                    e.last_used = at;
                    self.place(id, Zone::Normal);
                }
            }
            Op::Remove => {}
        }
        for id in &change.removed {
            if let Some(e) = self.entries.remove(id) {
                self.zone_mut(e.zone).remove(&e.stamp);
            }
        }
    }

    fn commit(&mut self, change: Change, store: &mut impl Store) -> Result<(), Refusal> {
        store.record(&change, None).map_err(|_| Refusal::StoreFailed)?;
        self.apply(&change);
        Ok(())
    }

    fn tick(&mut self) -> Order {
        let o = Order(self.next_order);
        self.next_order += 1;
        o
    }

    fn zone_mut(&mut self, zone: Zone) -> &mut BTreeMap<Order, ItemId> {
        match zone {
            Zone::Pinned => &mut self.pinned,
            Zone::Normal => &mut self.normal,
        }
    }

    /// Moves an item to the end of the pinned zone or the front of the normal zone.
    fn place(&mut self, id: ItemId, zone: Zone) {
        let stamp = self.tick();
        let Some(e) = self.entries.get_mut(&id) else { return };
        let (old_zone, old_stamp) = (e.zone, e.stamp);
        e.zone = zone;
        e.stamp = stamp;
        self.zone_mut(old_zone).remove(&old_stamp);
        self.zone_mut(zone).insert(stamp, id);
    }

    /// The item, unless it is missing or expired at `now`.
    fn live(&self, id: ItemId, now: Time) -> Result<&Entry, Refusal> {
        self.entries.get(&id).filter(|e| !self.expired(e, now, &self.settings)).ok_or(Refusal::Gone)
    }

    /// REQ-233: a normal item expires once more than the retention has passed since its last use; exactly the
    /// retention is not expired, and a last use in the future never is.
    fn expired(&self, e: &Entry, now: Time, s: &ClipSettings) -> bool {
        e.zone == Zone::Normal && now.0.saturating_sub(e.last_used.0) > i64::from(s.retention_days) * Time::DAY
    }

    /// Pinned zone, then normal zone (REQ-227).
    fn zone_order(&self) -> impl Iterator<Item = &Entry> {
        self.pinned.values().chain(self.normal.values().rev()).map(|id| &self.entries[id])
    }

    fn image_bytes(&self) -> u64 {
        self.entries.values().map(|e| e.measure.image_bytes()).sum()
    }

    fn pinned_image_bytes(&self) -> u64 {
        self.pinned.values().map(|id| self.entries[id].measure.image_bytes()).sum()
    }

    /// The items a change removes under `s`, in REQ-232's order, once `front` (if any) is at the front of the
    /// normal zone and the items of `leaving` are gone: expired items, then normal-zone images from the back
    /// while the image total is over its limit, then normal-zone items from the back while there are more
    /// than 最大条数. Pinned items never (REQ-235); a damaged text leaves by [`History::text_damaged`].
    fn removals(&self, now: Time, s: &ClipSettings, front: Option<Front>, leaving: &[ItemId]) -> Vec<ItemId> {
        struct Slot {
            id: ItemId,
            image_bytes: u64,
            expired: bool,
        }
        let mut total = self.image_bytes();
        for id in leaving {
            total -= self.entries.get(id).map_or(0, |e| e.measure.image_bytes());
        }
        let front_id = front.as_ref().map(|f| f.id);
        let mut seq: Vec<Slot> = Vec::with_capacity(self.normal.len() + 1);
        if let Some(f) = front {
            if f.new {
                total += f.image_bytes;
            }
            seq.push(Slot { id: f.id, image_bytes: f.image_bytes, expired: false });
        }
        for id in self.normal.values().rev() {
            if Some(*id) != front_id && !leaving.contains(id) {
                let e = &self.entries[id];
                seq.push(Slot { id: *id, image_bytes: e.measure.image_bytes(), expired: self.expired(e, now, s) });
            }
        }

        let mut gone = vec![false; seq.len()];
        let mut out = Vec::new();
        for (i, slot) in seq.iter().enumerate() {
            if slot.expired {
                gone[i] = true;
                total -= slot.image_bytes;
                out.push(slot.id);
            }
        }
        for i in (0..seq.len()).rev() {
            if total <= s.image_total {
                break;
            }
            if !gone[i] && seq[i].image_bytes > 0 {
                gone[i] = true;
                total -= seq[i].image_bytes;
                out.push(seq[i].id);
            }
        }
        let mut count = seq.len() - out.len();
        for i in (0..seq.len()).rev() {
            if count <= s.max_items as usize {
                break;
            }
            if !gone[i] {
                gone[i] = true;
                count -= 1;
                out.push(seq[i].id);
            }
        }
        out
    }
}

/// The history as the user sees it at one instant: nothing in it has expired.
pub struct View<'a>(&'a History);

impl<'a> View<'a> {
    pub fn pinned(&self) -> impl Iterator<Item = &'a Entry> + '_ {
        self.0.pinned.values().map(|id| &self.0.entries[id])
    }

    pub fn normal(&self) -> impl Iterator<Item = &'a Entry> + '_ {
        self.0.normal.values().rev().map(|id| &self.0.entries[id])
    }

    pub fn entry(&self, id: ItemId) -> Option<&'a Entry> {
        self.0.entries.get(&id)
    }

    pub fn readouts(&self, disk_bytes: u64) -> Readouts {
        let mut r = Readouts { disk_bytes, image_bytes: self.0.image_bytes(), pinned: self.0.pinned.len() as u32, ..Readouts::default() };
        for e in self.0.entries.values() {
            r.total += 1;
            match e.measure.kind() {
                Kind::Text => r.text += 1,
                Kind::Image => r.image += 1,
                Kind::Files => r.files += 1,
            }
        }
        r
    }
}
