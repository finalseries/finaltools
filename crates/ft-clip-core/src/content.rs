//! The content of an item, as the adapter reads it from the clipboard, and the rule for "the same content"
//! (REQ-223). None of these types implements `Debug` or `Display` (REQ-299).

use ft_common::pathkey::PathKey;

use crate::model::{ContentHash, Kind, Measure};

/// Plain text as UTF-16 code units, exactly as read up to the terminator (REQ-220). Unpaired surrogates are
/// kept as they are.
#[derive(Clone)]
pub struct TextBody(Box<[u16]>);

impl TextBody {
    pub fn new(units: Vec<u16>) -> TextBody {
        TextBody(units.into_boxed_slice())
    }

    pub fn units(&self) -> &[u16] {
        &self.0
    }
}

/// What the capture rules need to know of a text before it is copied out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextShape {
    /// The size REQ-238 defines: UTF-8 bytes, 3 for each unpaired surrogate, no terminator.
    pub utf8_bytes: u64,
    /// Empty, or every character White_Space (REQ-219). An unpaired surrogate is not white space.
    pub blank: bool,
}

impl TextShape {
    pub fn of(units: &[u16]) -> TextShape {
        let mut utf8_bytes = 0u64;
        let mut blank = true;
        for unit in char::decode_utf16(units.iter().copied()) {
            match unit {
                Ok(c) => {
                    utf8_bytes += c.len_utf8() as u64;
                    blank &= c.is_whitespace();
                }
                Err(_) => {
                    utf8_bytes += 3;
                    blank = false;
                }
            }
        }
        TextShape { utf8_bytes, blank }
    }
}

/// Whether the fourth byte of each 32-bit pixel is alpha (REQ-221).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alpha {
    /// The bitmap header declares an alpha channel.
    Declared,
    /// It does not: the fourth byte is padding, and the picture is fully opaque.
    Padding,
}

/// A picture as 32-bit BGRA rows, top row first, with no gaps between rows. Every pixel's fourth byte is
/// its alpha; a picture whose source had no alpha channel is stored fully opaque, so two copies that differ
/// only in padding are the same picture (REQ-221, REQ-223).
#[derive(Clone)]
pub struct ImageBody {
    width: u32,
    height: u32,
    pixels: Box<[u8]>,
}

impl ImageBody {
    /// `None` when a side is 0, which is no valid picture (REQ-217), or when `pixels` is not exactly width ×
    /// height × 4 bytes.
    pub fn new(width: u32, height: u32, mut pixels: Vec<u8>, alpha: Alpha) -> Option<ImageBody> {
        if width == 0 || height == 0 || pixels.len() as u64 != crate::model::metered(width, height) {
            return None;
        }
        if alpha == Alpha::Padding {
            for px in pixels.chunks_exact_mut(4) {
                px[3] = 0xFF;
            }
        }
        Some(ImageBody { width, height, pixels: pixels.into_boxed_slice() })
    }

    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }
}

/// What a path was when it was copied (REQ-216).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PathKind {
    File,
    Folder,
    /// Gone at copy time, or its kind could not be read in time. Never shown or treated as a folder.
    Unknown,
}

#[derive(Clone)]
pub struct FilePath {
    pub path: String,
    pub kind: PathKind,
}

/// Every path of a file list in copy order, repeats included (REQ-216).
#[derive(Clone)]
pub struct FilesBody(Vec<FilePath>);

impl FilesBody {
    pub fn new(paths: Vec<FilePath>) -> FilesBody {
        FilesBody(paths)
    }

    pub fn paths(&self) -> &[FilePath] {
        &self.0
    }
}

/// Decides whether two spellings that differ only in letter case or separators name the same target
/// (REQ-223, 01 REQ-24). Asked only for such pairs; spellings with different [`PathKey`]s are never the same.
pub trait PathIdentity {
    fn same_target(&self, a: &str, b: &str) -> bool;
}

/// Letter case and separators never matter. This is REQ-223's rule when neither path exists, so the system
/// cannot interpret them.
pub struct Lexical;

impl PathIdentity for Lexical {
    fn same_target(&self, _: &str, _: &str) -> bool {
        true
    }
}

/// The content of one copy, of one of the three kinds.
#[derive(Clone)]
pub enum Content {
    Text(TextBody),
    Image(ImageBody),
    Files(FilesBody),
}

impl Content {
    pub fn kind(&self) -> Kind {
        match self {
            Content::Text(_) => Kind::Text,
            Content::Image(_) => Kind::Image,
            Content::Files(_) => Kind::Files,
        }
    }

    pub fn measure(&self) -> Measure {
        match self {
            Content::Text(t) => Measure::Text { utf8_bytes: TextShape::of(t.units()).utf8_bytes },
            Content::Image(i) => Measure::Image { width: i.width, height: i.height },
            Content::Files(f) => {
                let count = |k: PathKind| f.0.iter().filter(|p| p.kind == k).count() as u32;
                Measure::Files { files: count(PathKind::File), folders: count(PathKind::Folder), unknown: count(PathKind::Unknown) }
            }
        }
    }

    /// Equal for content that REQ-223 calls the same. A file list hashes its set of path keys, so order and
    /// repeats do not change it.
    pub fn hash(&self) -> ContentHash {
        let mut h = Hasher::new(self.kind());
        match self {
            Content::Text(t) => h.units(t.units()),
            Content::Image(i) => {
                h.word(u64::from(i.width));
                h.word(u64::from(i.height));
                h.bytes(&i.pixels);
            }
            Content::Files(f) => {
                for key in path_set(f) {
                    h.bytes(key.as_str().as_bytes());
                }
            }
        }
        ContentHash(h.finish())
    }

    /// REQ-223: the same kind, and the same characters, the same pixels, or the same set of paths.
    pub fn same_as(&self, other: &Content, paths: &dyn PathIdentity) -> bool {
        match (self, other) {
            (Content::Text(a), Content::Text(b)) => a.0 == b.0,
            (Content::Image(a), Content::Image(b)) => a.width == b.width && a.height == b.height && a.pixels == b.pixels,
            (Content::Files(a), Content::Files(b)) => covers(a, b, paths) && covers(b, a, paths),
            _ => false,
        }
    }
}

fn path_set(f: &FilesBody) -> Vec<PathKey> {
    let mut keys: Vec<PathKey> = f.0.iter().map(|p| PathKey::from_windows_path(&p.path)).collect();
    keys.sort();
    keys.dedup();
    keys
}

/// Every path of `a` names a path of `b`.
fn covers(a: &FilesBody, b: &FilesBody, paths: &dyn PathIdentity) -> bool {
    let keys: Vec<PathKey> = b.0.iter().map(|p| PathKey::from_windows_path(&p.path)).collect();
    a.0.iter().all(|p| {
        let key = PathKey::from_windows_path(&p.path);
        b.0.iter().zip(&keys).any(|(q, k)| *k == key && (q.path == p.path || paths.same_target(&p.path, &q.path)))
    })
}

/// A word-at-a-time multiply-and-rotate digest. Its values are pinned by tests: the store keeps them on
/// disk, so they must not change with the toolchain, as `std`'s hasher may.
struct Hasher(u64);

const MUL: u64 = 0x9E37_79B9_7F4A_7C15;

impl Hasher {
    fn new(kind: Kind) -> Hasher {
        let tag = match kind {
            Kind::Text => 1,
            Kind::Image => 2,
            Kind::Files => 3,
        };
        Hasher(tag)
    }

    fn word(&mut self, w: u64) {
        self.0 = (self.0 ^ w).wrapping_mul(MUL).rotate_left(27);
    }

    /// The bytes, then their length, so that two sequences of byte strings never run together.
    fn bytes(&mut self, b: &[u8]) {
        let mut chunks = b.chunks_exact(8);
        for c in &mut chunks {
            self.word(u64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]));
        }
        let rest = chunks.remainder();
        if !rest.is_empty() {
            let mut last = [0u8; 8];
            last[..rest.len()].copy_from_slice(rest);
            self.word(u64::from_le_bytes(last));
        }
        self.word(b.len() as u64);
    }

    fn units(&mut self, u: &[u16]) {
        let mut chunks = u.chunks_exact(4);
        for c in &mut chunks {
            self.word(u64::from(c[0]) | (u64::from(c[1]) << 16) | (u64::from(c[2]) << 32) | (u64::from(c[3]) << 48));
        }
        let mut last = 0u64;
        for (i, &unit) in chunks.remainder().iter().enumerate() {
            last |= u64::from(unit) << (16 * i);
        }
        if !chunks.remainder().is_empty() {
            self.word(last);
        }
        self.word(u.len() as u64);
    }

    fn finish(self) -> u64 {
        let mut h = self.0;
        h ^= h >> 31;
        h = h.wrapping_mul(MUL);
        h ^ (h >> 29)
    }
}
