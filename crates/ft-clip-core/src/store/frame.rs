//! The bytes of `history.log`: a file head, then framed records (plan 1.3).
//!
//! **File head**, [`LOG_HEAD_LEN`] bytes: two equal copies of `magic (8) | version u32 | sync (8) | checksum u32`,
//! so that damage to one copy does not cost the whole log. The sync mark is chosen when the log is created and
//! differs between logs.
//!
//! **Record**: `sync (8) | kind u8 | state u8 | reserved u16 (0) | id u64 | payload length u32 | header checksum
//! u32`, [`HEADER_LEN`] bytes, then the payload, then the payload's checksum (u32). The header checksum covers
//! the 16 bytes from `kind` to `payload length`; the payload checksum covers the payload. Killing a record
//! zeroes its payload, then rewrites its header with the state [`Liveness::Dead`] and a new header checksum.
//!
//! **Resynchronising.** A reader that meets bytes which are not a valid header searches for the next place that
//! holds the sync mark and a valid header. A payload that fails its checksum is searched past from the end of
//! its header, never skipped by its length, so a record torn by a crash cannot hide the records appended after
//! it. Because the sync mark belongs to one log, a copied text that contains framed bytes cannot be taken for a
//! record of the log that keeps it.

use crate::store::crc::crc32;
use crate::store::record::RecordKind;

pub const HEADER_LEN: usize = 28;
pub const TRAILER_LEN: usize = 4;
const HEAD_COPY_LEN: usize = 24;
pub const LOG_HEAD_LEN: usize = 2 * HEAD_COPY_LEN;
const MAGIC: [u8; 8] = *b"FTCLPLOG";
const VERSION: u32 = 1;
const LIVE: u8 = 0x4C;
const DEAD: u8 = 0x44;

/// The 8-byte mark that starts every record of one log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sync([u8; 8]);

impl Sync {
    /// `None` for a mark whose bytes are all equal, such as the zeros of a killed payload.
    pub fn new(bytes: [u8; 8]) -> Option<Sync> {
        bytes.iter().any(|b| *b != bytes[0]).then_some(Sync(bytes))
    }

    pub fn bytes(&self) -> [u8; 8] {
        self.0
    }
}

/// The head of a log: its sync mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogHead {
    pub sync: Sync,
}

/// The log has no readable head: neither copy holds the magic, the version and a matching checksum. Nothing
/// in it can be told from noise, so it is set aside as a whole (REQ-247).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unreadable;

impl LogHead {
    pub fn encode(&self) -> [u8; LOG_HEAD_LEN] {
        let mut copy = [0u8; HEAD_COPY_LEN];
        copy[..8].copy_from_slice(&MAGIC);
        copy[8..12].copy_from_slice(&VERSION.to_le_bytes());
        copy[12..20].copy_from_slice(&self.sync.0);
        let sum = crc32(&copy[..20]);
        copy[20..24].copy_from_slice(&sum.to_le_bytes());
        let mut out = [0u8; LOG_HEAD_LEN];
        out[..HEAD_COPY_LEN].copy_from_slice(&copy);
        out[HEAD_COPY_LEN..].copy_from_slice(&copy);
        out
    }

    /// The first intact copy. A log shorter than one copy, an empty file included, has no head.
    pub fn decode(log: &[u8]) -> Result<LogHead, Unreadable> {
        [0, HEAD_COPY_LEN].iter().find_map(|&at| log.get(at..at + HEAD_COPY_LEN).and_then(head_copy)).ok_or(Unreadable)
    }
}

fn head_copy(c: &[u8]) -> Option<LogHead> {
    let sum = u32::from_le_bytes(c[20..24].try_into().ok()?);
    if c[..8] != MAGIC || c[8..12] != VERSION.to_le_bytes() || crc32(&c[..20]) != sum {
        return None;
    }
    Some(LogHead { sync: Sync::new(c[12..20].try_into().ok()?)? })
}

/// A record kept or killed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Liveness {
    Live,
    Dead,
}

/// A record header with a valid checksum.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub kind: RecordKind,
    pub state: Liveness,
    pub id: u64,
    pub len: u32,
}

impl Header {
    pub fn encode(&self, sync: Sync) -> [u8; HEADER_LEN] {
        let mut h = [0u8; HEADER_LEN];
        h[..8].copy_from_slice(&sync.0);
        h[8] = self.kind.byte();
        h[9] = match self.state {
            Liveness::Live => LIVE,
            Liveness::Dead => DEAD,
        };
        h[12..20].copy_from_slice(&self.id.to_le_bytes());
        h[20..24].copy_from_slice(&self.len.to_le_bytes());
        let sum = crc32(&h[8..24]);
        h[24..28].copy_from_slice(&sum.to_le_bytes());
        h
    }

    /// The header at the start of `bytes`, if they begin with the sync mark and a valid header.
    pub fn decode(bytes: &[u8], sync: Sync) -> Option<Header> {
        let h = bytes.get(..HEADER_LEN)?;
        if h[..8] != sync.0 || crc32(&h[8..24]) != u32::from_le_bytes(h[24..28].try_into().ok()?) || h[10..12] != [0, 0] {
            return None;
        }
        let state = match h[9] {
            LIVE => Liveness::Live,
            DEAD => Liveness::Dead,
            _ => return None,
        };
        Some(Header {
            kind: RecordKind::from_byte(h[8])?,
            state,
            id: u64::from_le_bytes(h[12..20].try_into().ok()?),
            len: u32::from_le_bytes(h[20..24].try_into().ok()?),
        })
    }

    /// The same header marked dead, as a kill rewrites it.
    pub fn dead(&self) -> Header {
        Header { state: Liveness::Dead, ..*self }
    }
}

/// A live record: header, payload and payload checksum. `None` when the payload is longer than a `u32` holds.
pub fn frame(sync: Sync, kind: RecordKind, id: u64, payload: &[u8]) -> Option<Vec<u8>> {
    let len = u32::try_from(payload.len()).ok()?;
    let mut out = Vec::with_capacity(HEADER_LEN + payload.len() + TRAILER_LEN);
    out.extend_from_slice(&Header { kind, state: Liveness::Live, id, len }.encode(sync));
    out.extend_from_slice(payload);
    out.extend_from_slice(&crc32(payload).to_le_bytes());
    Some(out)
}

/// What a reader finds at one place in the log. Offsets are from the start of the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scanned<'a> {
    /// A live record whose header and payload both hold their checksums.
    Live { at: u64, header: Header, payload: &'a [u8] },
    /// A killed record. Its payload is not read, so damage inside it goes unnoticed and changes nothing.
    Dead { at: u64, header: Header },
    /// A live header whose payload fails its checksum or runs past the end of the file: an append cut short,
    /// a kill cut short after the payload was zeroed, or damage. `zero_end` bounds the bytes a kill zeroes:
    /// the end of the claimed payload, the next valid header, or the end of the file, whichever comes first.
    Torn { at: u64, header: Header, zero_end: u64 },
    /// Bytes that hold no valid header.
    Skipped { from: u64, to: u64 },
}

/// Reads the records of a log after its head, front to back. It never panics and allocates nothing.
pub struct Scanner<'a> {
    log: &'a [u8],
    sync: Sync,
    pos: usize,
}

impl<'a> Scanner<'a> {
    pub fn new(log: &'a [u8], head: LogHead) -> Scanner<'a> {
        Scanner { log, sync: head.sync, pos: LOG_HEAD_LEN.min(log.len()) }
    }

    /// Where the next item starts: after the last one returned.
    pub fn position(&self) -> u64 {
        self.pos as u64
    }

    /// The first place at or after `from` that holds a valid header, or the end of the log.
    fn next_header(&self, from: usize) -> usize {
        let mut i = from;
        while i < self.log.len() {
            match self.log[i..].windows(8).position(|w| w == self.sync.0) {
                None => return self.log.len(),
                Some(k) => {
                    if Header::decode(&self.log[i + k..], self.sync).is_some() {
                        return i + k;
                    }
                    i += k + 1;
                }
            }
        }
        self.log.len()
    }
}

impl<'a> Iterator for Scanner<'a> {
    type Item = Scanned<'a>;

    fn next(&mut self) -> Option<Scanned<'a>> {
        let at = self.pos;
        if at >= self.log.len() {
            return None;
        }
        let Some(header) = Header::decode(&self.log[at..], self.sync) else {
            self.pos = self.next_header(at + 1);
            return Some(Scanned::Skipped { from: at as u64, to: self.pos as u64 });
        };
        let start = at + HEADER_LEN;
        let end = start.checked_add(header.len as usize).filter(|e| e.checked_add(TRAILER_LEN).is_some_and(|t| t <= self.log.len()));
        match (header.state, end) {
            // A dead record is passed by its length only when a header or the end of the file follows; a
            // killed torn record can claim more bytes than it has.
            (Liveness::Dead, end) => {
                let after = end.map(|e| e + TRAILER_LEN);
                self.pos = match after {
                    Some(a) if a == self.log.len() || Header::decode(&self.log[a..], self.sync).is_some() => a,
                    _ => self.next_header(start),
                };
                Some(Scanned::Dead { at: at as u64, header })
            }
            (Liveness::Live, Some(end)) if crc32(&self.log[start..end]).to_le_bytes() == self.log[end..end + TRAILER_LEN] => {
                self.pos = end + TRAILER_LEN;
                Some(Scanned::Live { at: at as u64, header, payload: &self.log[start..end] })
            }
            (Liveness::Live, _) => {
                self.pos = self.next_header(start);
                let claimed = start.saturating_add(header.len as usize);
                Some(Scanned::Torn { at: at as u64, header, zero_end: claimed.min(self.pos) as u64 })
            }
        }
    }
}
