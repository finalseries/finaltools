//! The index of the history: what the rules need to know about an item, without its content.

/// An item's identity. Assigned once, never reused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ItemId(pub u64);

/// A tick of the logical clock that orders the zones (REQ-227). It rises on every change that moves an item,
/// so the order never depends on the system clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Order(pub u64);

/// A wall-clock instant in milliseconds since the Unix epoch. Shown to the user and used for expiry only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Time(pub i64);

impl Time {
    pub const HOUR: i64 = 3_600_000;
    pub const DAY: i64 = 24 * Time::HOUR;

    pub fn plus(self, ms: i64) -> Time {
        Time(self.0.saturating_add(ms))
    }
}

/// REQ-216 to REQ-218.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Text,
    Image,
    Files,
}

/// REQ-227: the pinned zone comes first, in pin order; the normal zone follows, most recent first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Zone {
    Pinned,
    Normal,
}

/// The application in the foreground when the copy happened (REQ-202). The adapter keeps the names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SourceId(pub u32);

impl SourceId {
    /// 未知来源: the source could not be determined.
    pub const UNKNOWN: SourceId = SourceId(0);
}

/// A 64-bit digest of an item's content. Equal content has an equal digest; an equal digest is only a
/// candidate, confirmed on the content itself (REQ-223).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ContentHash(pub u64);

/// The sizes the rules and the window need, kept in the index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Measure {
    /// UTF-8 bytes as REQ-238 counts them.
    Text { utf8_bytes: u64 },
    /// Pixels (REQ-240).
    Image { width: u32, height: u32 },
    /// Paths by the kind they had when copied (REQ-216, REQ-262).
    Files { files: u32, folders: u32, unknown: u32 },
}

impl Measure {
    pub fn kind(&self) -> Kind {
        match self {
            Measure::Text { .. } => Kind::Text,
            Measure::Image { .. } => Kind::Image,
            Measure::Files { .. } => Kind::Files,
        }
    }

    /// The metered size of an image, width × height × 4 bytes (REQ-240); zero for the other kinds.
    pub fn image_bytes(&self) -> u64 {
        match *self {
            Measure::Image { width, height } => metered(width, height),
            _ => 0,
        }
    }

    /// The amount a single-item limit is compared with (REQ-239, REQ-240, REQ-242).
    pub fn amount(&self) -> u64 {
        match *self {
            Measure::Text { utf8_bytes } => utf8_bytes,
            Measure::Image { width, height } => metered(width, height),
            Measure::Files { files, folders, unknown } => u64::from(files) + u64::from(folders) + u64::from(unknown),
        }
    }
}

/// Width × height × 4 bytes.
pub fn metered(width: u32, height: u32) -> u64 {
    u64::from(width) * u64::from(height) * 4
}

/// One item of the history as the index holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub(crate) id: ItemId,
    pub(crate) zone: Zone,
    /// Its key in its zone: the tick of its last copy, take or unpin in the normal zone, of its pin in the
    /// pinned zone.
    pub(crate) stamp: Order,
    pub(crate) last_used: Time,
    pub(crate) source: SourceId,
    pub(crate) hash: ContentHash,
    pub(crate) measure: Measure,
}

impl Entry {
    pub fn id(&self) -> ItemId {
        self.id
    }
    pub fn kind(&self) -> Kind {
        self.measure.kind()
    }
    pub fn zone(&self) -> Zone {
        self.zone
    }
    /// The time of the last copy, take or unpin (REQ-202, REQ-229, REQ-289).
    pub fn last_used(&self) -> Time {
        self.last_used
    }
    pub fn source(&self) -> SourceId {
        self.source
    }
    pub fn hash(&self) -> ContentHash {
        self.hash
    }
    pub fn measure(&self) -> Measure {
        self.measure
    }
}
