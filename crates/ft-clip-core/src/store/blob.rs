//! The files of `blobs\` (plan 1.3) as bytes and names.
//!
//! - `<id>.txt`: a text longer than the log keeps inline, as UTF-16LE code units and nothing else. Its length
//!   and the digest in the item's addition record check it.
//! - `<id>.px`: an image, a [`PIXEL_HEAD_LEN`]-byte head, then width × height × 4 bytes of BGRA rows, top row
//!   first. Head: `magic (4) | version u8 | reserved (3) | id u64 | width u32 | height u32 | pixel checksum u32 |
//!   head checksum u32`. Valid when present, of the expected length, with a head that matches the item and a
//!   pixel checksum that matches the rows (REQ-243).
//! - `<id>.th`: the thumbnail, the same layout under its own magic, at most [`THUMB_SIDE`] pixels on its long
//!   side with the image's aspect kept ([`thumb_size`]).
//!
//! Each is written under its name with [`TEMP_SUFFIX`] added, then renamed.

use crate::content::{Alpha, Content, ImageBody, TextBody};
use crate::model::{ContentHash, ItemId};
use crate::store::crc::{crc32, Crc32};

pub const PIXEL_HEAD_LEN: usize = 32;
/// The longest side of a thumbnail.
pub const THUMB_SIDE: u32 = 256;
pub const TEMP_SUFFIX: &str = ".tmp";
const VERSION: u8 = 1;

/// The three kinds of blob file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum BlobKind {
    Text,
    Pixels,
    Thumb,
}

impl BlobKind {
    pub fn ext(self) -> &'static str {
        match self {
            BlobKind::Text => "txt",
            BlobKind::Pixels => "px",
            BlobKind::Thumb => "th",
        }
    }

    fn magic(self) -> [u8; 4] {
        match self {
            BlobKind::Text => *b"FTTX",
            BlobKind::Pixels => *b"FTPX",
            BlobKind::Thumb => *b"FTTH",
        }
    }
}

/// A file name of `blobs\` that the store wrote.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlobName {
    pub id: ItemId,
    pub kind: BlobKind,
    /// Written but not yet renamed to its final name.
    pub temp: bool,
}

impl BlobName {
    pub fn new(id: ItemId, kind: BlobKind) -> BlobName {
        BlobName { id, kind, temp: false }
    }

    pub fn temp(self) -> BlobName {
        BlobName { temp: true, ..self }
    }

    /// `<id>.<ext>`, plus [`TEMP_SUFFIX`] for a temporary file. The id is written in decimal without leading
    /// zeros.
    pub fn file_name(&self) -> String {
        format!("{}.{}{}", self.id.0, self.kind.ext(), if self.temp { TEMP_SUFFIX } else { "" })
    }

    /// The inverse of [`BlobName::file_name`]; `None` for any other name, which the store leaves alone.
    pub fn parse(name: &str) -> Option<BlobName> {
        let (rest, temp) = match name.strip_suffix(TEMP_SUFFIX) {
            Some(r) => (r, true),
            None => (name, false),
        };
        let (stem, ext) = rest.split_once('.')?;
        let kind = [BlobKind::Text, BlobKind::Pixels, BlobKind::Thumb].into_iter().find(|k| k.ext() == ext)?;
        if stem.is_empty() || !stem.bytes().all(|b| b.is_ascii_digit()) || (stem.len() > 1 && stem.starts_with('0')) {
            return None;
        }
        Some(BlobName { id: ItemId(stem.parse().ok()?), kind, temp })
    }
}

/// One entry of a listing of `blobs\`: a file's name and length.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub name: String,
    pub len: u64,
}

/// The bytes of `<id>.txt`.
pub fn text_blob(text: &TextBody) -> Vec<u8> {
    text.units().iter().flat_map(|u| u.to_le_bytes()).collect()
}

/// The length `<id>.txt` has for a text of `units` code units.
pub fn text_blob_len(units: u32) -> u64 {
    u64::from(units) * 2
}

/// The text of `<id>.txt`, if the file has the length and the digest its addition record gives.
pub fn text_from_blob(bytes: &[u8], units: u32, hash: ContentHash) -> Option<TextBody> {
    if bytes.len() as u64 != text_blob_len(units) {
        return None;
    }
    let text = TextBody::new(bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect());
    let content = Content::Text(text);
    if content.hash() != hash {
        return None;
    }
    match content {
        Content::Text(t) => Some(t),
        _ => None,
    }
}

/// The head of a pixel or thumbnail file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelHead {
    pub id: ItemId,
    pub width: u32,
    pub height: u32,
    /// The checksum of the rows that follow.
    pub pixels: u32,
}

impl PixelHead {
    /// The head for an image's rows.
    pub fn of(id: ItemId, image: &ImageBody) -> PixelHead {
        PixelHead { id, width: image.width(), height: image.height(), pixels: crc32(image.pixels()) }
    }

    pub fn encode(&self, kind: BlobKind) -> [u8; PIXEL_HEAD_LEN] {
        let mut h = [0u8; PIXEL_HEAD_LEN];
        h[..4].copy_from_slice(&kind.magic());
        h[4] = VERSION;
        h[8..16].copy_from_slice(&self.id.0.to_le_bytes());
        h[16..20].copy_from_slice(&self.width.to_le_bytes());
        h[20..24].copy_from_slice(&self.height.to_le_bytes());
        h[24..28].copy_from_slice(&self.pixels.to_le_bytes());
        let sum = crc32(&h[..28]);
        h[28..32].copy_from_slice(&sum.to_le_bytes());
        h
    }

    /// The head at the start of a file of `kind`, if it is intact.
    pub fn decode(kind: BlobKind, bytes: &[u8]) -> Option<PixelHead> {
        let h = bytes.get(..PIXEL_HEAD_LEN)?;
        let word = |at: usize| u32::from_le_bytes([h[at], h[at + 1], h[at + 2], h[at + 3]]);
        if h[..4] != kind.magic() || h[4] != VERSION || h[5..8] != [0, 0, 0] || crc32(&h[..28]) != word(28) {
            return None;
        }
        Some(PixelHead {
            id: ItemId(u64::from_le_bytes(h[8..16].try_into().ok()?)),
            width: word(16),
            height: word(20),
            pixels: word(24),
        })
    }

    /// The length of the whole file.
    pub fn file_len(&self) -> u64 {
        pixel_file_len(self.width, self.height)
    }
}

/// The length of a pixel or thumbnail file of `width` × `height` pixels.
pub fn pixel_file_len(width: u32, height: u32) -> u64 {
    PIXEL_HEAD_LEN as u64 + crate::model::metered(width, height)
}

/// The whole file of an image: head, then rows.
pub fn pixel_file(kind: BlobKind, id: ItemId, image: &ImageBody) -> Vec<u8> {
    let mut out = Vec::with_capacity(PIXEL_HEAD_LEN + image.pixels().len());
    out.extend_from_slice(&PixelHead::of(id, image).encode(kind));
    out.extend_from_slice(image.pixels());
    out
}

/// Checks a pixel file as it streams: feed the rows after the head, then ask whether they match.
pub struct PixelCheck {
    expected: PixelHead,
    sum: Crc32,
    seen: u64,
}

impl PixelCheck {
    pub fn new(expected: PixelHead) -> PixelCheck {
        PixelCheck { expected, sum: Crc32::new(), seen: 0 }
    }

    pub fn update(&mut self, rows: &[u8]) {
        self.sum.update(rows);
        self.seen += rows.len() as u64;
    }

    /// Every row was fed, and they hold the checksum of the head.
    pub fn matches(self) -> bool {
        self.seen == crate::model::metered(self.expected.width, self.expected.height) && self.sum.finish() == self.expected.pixels
    }
}

/// The image of a whole pixel or thumbnail file, if it is valid for item `id` of `width` × `height`
/// (REQ-243: present, of the expected length, its head matching the item, its rows matching their checksum).
pub fn image_from_file(kind: BlobKind, bytes: &[u8], id: ItemId, width: u32, height: u32) -> Option<ImageBody> {
    let head = PixelHead::decode(kind, bytes)?;
    if head.id != id || head.width != width || head.height != height || bytes.len() as u64 != head.file_len() {
        return None;
    }
    let rows = &bytes[PIXEL_HEAD_LEN..];
    if crc32(rows) != head.pixels {
        return None;
    }
    // The rows were stored with every padding byte already set to 255, so they are taken as they are.
    ImageBody::new(width, height, rows.to_vec(), Alpha::Declared)
}

/// The size of the thumbnail of a `width` × `height` image: the image's own size when its long side is at most
/// [`THUMB_SIDE`], else the long side becomes [`THUMB_SIDE`] and the short side keeps the aspect, rounded to the
/// nearest pixel and at least 1.
pub fn thumb_size(width: u32, height: u32) -> (u32, u32) {
    let long = width.max(height);
    if long <= THUMB_SIDE {
        return (width, height);
    }
    let scale = |short: u32| ((u64::from(short) * u64::from(THUMB_SIDE) + u64::from(long) / 2) / u64::from(long)).max(1) as u32;
    if width >= height {
        (THUMB_SIDE, scale(height))
    } else {
        (scale(width), THUMB_SIDE)
    }
}
