//! Device-independent bitmaps as bytes: the reader for `CF_DIB` and `CF_DIBV5` (REQ-217) and a writer.
//!
//! **What the reader accepts.** The layouts plan 1.4 gives the pure reader, "uncompressed and bit-field layouts":
//! uncompressed (`BI_RGB`) at 1, 4, 8, 16, 24 or 32 bits per pixel, and bit fields (`BI_BITFIELDS`) at 16 or 32,
//! under a header whose size field reads 40 (`BITMAPINFOHEADER`), 108 (`BITMAPV4HEADER`) or 124
//! (`BITMAPV5HEADER`). Header sizes, field places and depths are facts of the bitmap format that `specs/` does
//! not state; the layouts of the locked `windows` crate were checked. Everything else is [`DibError::Header`]
//! or [`DibError::Layout`], and the adapter reads the picture through the bitmap handle instead (plan 1.4):
//! other header sizes, compressed layouts, masks that overlap or have gaps, and a V5 header that declares
//! profile data, whose place relative to the rows the bytes alone do not settle. Refusing those is this
//! reader's choice, not the spec's.
//!
//! **Alpha (REQ-221).** REQ-221: alpha exists only when the header declares an alpha channel, "for example the
//! header gives an alpha mask". So a V4 or V5 header with bit fields and a non-zero alpha mask is read with its
//! alpha, and a header that gives no alpha mask (every 40-byte header, and a zero mask) is fully opaque, its
//! 32-bit padding byte included, read as 255. A V4 or V5 header that gives a non-zero alpha mask while its
//! compression is not bit fields is [`DibError::AlphaUnsettled`]: the spec does not say whether that mask
//! declares an alpha channel, and the reader does not decide it.
//!
//! **Hostile sizes.** Every size is computed in 64 bits with overflow checks. The rows, the masks and the
//! colour table must lie inside the bytes given before anything is allocated, and the only allocation, the
//! picture itself, is refused when its metered size is above the caller's limit (REQ-240). Nothing panics.

use crate::content::{Alpha, ImageBody};
use crate::model::metered;

pub const BI_RGB: u32 = 0;
pub const BI_BITFIELDS: u32 = 3;
const INFO: usize = 40;
const V4: usize = 108;
const V5: usize = 124;
/// `LCS_sRGB`.
const LCS_SRGB: u32 = 0x7352_4742;
/// `LCS_GM_IMAGES`.
const LCS_GM_IMAGES: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DibError {
    /// Shorter than its header, masks, colour table or rows need.
    Truncated,
    /// A header size other than 40, 108 or 124.
    Header(u32),
    /// Planes other than 1, a negative width, or a palette index past the colour table.
    Malformed,
    /// A layout the pure reader does not decode (see the module).
    Layout,
    /// A width or height of zero. The spec does not say whether such a bitmap is an image item; the reader
    /// does not decide it.
    Empty,
    /// A V4 or V5 header that gives a non-zero alpha mask while its compression is not bit fields, at any bit
    /// depth. REQ-221 says alpha exists when the header declares an alpha channel, for example by giving an
    /// alpha mask; the spec leaves open whether a mask given with another compression declares one, so the
    /// reader does not decide it.
    AlphaUnsettled,
    /// The metered size is above the caller's limit.
    TooLarge,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Field {
    shift: u32,
    bits: u32,
}

impl Field {
    fn new(mask: u32, bpp: u16) -> Result<Field, DibError> {
        if mask == 0 {
            return Ok(Field { shift: 0, bits: 0 });
        }
        if u32::from(bpp) < 32 && mask >> bpp != 0 {
            return Err(DibError::Layout);
        }
        let shift = mask.trailing_zeros();
        let run = mask >> shift;
        let bits = run.trailing_ones();
        if run.checked_shr(bits).unwrap_or(0) != 0 {
            return Err(DibError::Layout);
        }
        Ok(Field { shift, bits })
    }

    /// The channel scaled to 8 bits, rounded to the nearest.
    fn get(self, px: u32) -> u8 {
        if self.bits == 0 {
            return 0;
        }
        let max = (1u64 << self.bits) - 1;
        let v = (u64::from(px) >> self.shift) & max;
        if self.bits == 8 {
            v as u8
        } else {
            ((v * 255 + max / 2) / max) as u8
        }
    }
}

/// What the header of a bitmap the reader can decode says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DibInfo {
    pub width: u32,
    pub height: u32,
    pub alpha: Alpha,
    pub bits_per_pixel: u16,
    top_down: bool,
    /// Red, green, blue, alpha.
    fields: [Field; 4],
    table_at: usize,
    table_len: usize,
    rows_at: usize,
    stride: usize,
}

impl DibInfo {
    /// Width × height × 4 bytes (REQ-240).
    pub fn metered(&self) -> u64 {
        metered(self.width, self.height)
    }
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// Reads and checks the header, and checks that everything it describes lies inside `dib`. Allocates nothing.
pub fn peek(dib: &[u8]) -> Result<DibInfo, DibError> {
    let size = u32_at(dib.get(..4).ok_or(DibError::Truncated)?, 0);
    let hsize = match size as usize {
        s @ (INFO | V4 | V5) => s,
        _ => return Err(DibError::Header(size)),
    };
    let h = dib.get(..hsize).ok_or(DibError::Truncated)?;
    let width = u32_at(h, 4) as i32;
    let height = u32_at(h, 8) as i32;
    let planes = u16_at(h, 12);
    let bpp = u16_at(h, 14);
    let compression = u32_at(h, 16);
    let clr_used = u32_at(h, 32);
    if planes != 1 || width < 0 {
        return Err(DibError::Malformed);
    }
    match (compression, bpp) {
        (BI_RGB, 1 | 4 | 8 | 16 | 24 | 32) | (BI_BITFIELDS, 16 | 32) => {}
        _ => return Err(DibError::Layout),
    }
    if hsize == V5 && u32_at(h, 116) != 0 {
        return Err(DibError::Layout);
    }
    if width == 0 || height == 0 {
        return Err(DibError::Empty);
    }
    if hsize >= V4 && compression != BI_BITFIELDS && u32_at(h, 52) != 0 {
        return Err(DibError::AlphaUnsettled);
    }

    let mut after_header = hsize;
    let masks: [u32; 4] = match (compression, bpp) {
        (BI_BITFIELDS, _) if hsize == INFO => {
            let m = dib.get(INFO..INFO + 12).ok_or(DibError::Truncated)?;
            after_header += 12;
            [u32_at(m, 0), u32_at(m, 4), u32_at(m, 8), 0]
        }
        (BI_BITFIELDS, _) => [u32_at(h, 40), u32_at(h, 44), u32_at(h, 48), u32_at(h, 52)],
        (_, 16) => [0x7C00, 0x03E0, 0x001F, 0],
        (_, 24 | 32) => [0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0],
        // A palette: the colours come from the table.
        _ => [0; 4],
    };
    let mut fields = [Field { shift: 0, bits: 0 }; 4];
    for (f, m) in fields.iter_mut().zip(masks) {
        *f = Field::new(m, bpp)?;
    }
    let overlap = masks[0] & masks[1] != 0 || masks[0] & masks[2] != 0 || masks[1] & masks[2] != 0 || masks[3] & (masks[0] | masks[1] | masks[2]) != 0;
    if overlap {
        return Err(DibError::Layout);
    }
    let alpha = if compression == BI_BITFIELDS && hsize >= V4 && masks[3] != 0 { Alpha::Declared } else { Alpha::Padding };

    let entries: u64 = if bpp <= 8 && clr_used == 0 { 1 << bpp } else { u64::from(clr_used) };
    let table_at = after_header as u64;
    let rows_at = table_at.checked_add(entries.checked_mul(4).ok_or(DibError::Truncated)?).ok_or(DibError::Truncated)?;
    let w = u64::from(width as u32);
    let rows = u64::from(height.unsigned_abs());
    let stride = (w * u64::from(bpp)).div_ceil(32) * 4;
    let end = stride.checked_mul(rows).and_then(|n| n.checked_add(rows_at)).ok_or(DibError::Truncated)?;
    if end > dib.len() as u64 {
        return Err(DibError::Truncated);
    }
    Ok(DibInfo {
        width: width as u32,
        height: height.unsigned_abs(),
        alpha,
        bits_per_pixel: bpp,
        top_down: height < 0,
        fields,
        table_at: table_at as usize,
        table_len: entries as usize,
        rows_at: rows_at as usize,
        stride: stride as usize,
    })
}

/// The picture of a bitmap, as top-down BGRA rows. Refused before any allocation when its metered size is
/// above `limit`.
pub fn read(dib: &[u8], limit: u64) -> Result<ImageBody, DibError> {
    let info = peek(dib)?;
    if info.metered() > limit {
        return Err(DibError::TooLarge);
    }
    let (w, h) = (info.width as usize, info.height as usize);
    let mut out = Vec::with_capacity(w * h * 4);
    let table = &dib[info.table_at..info.table_at + info.table_len * 4];
    let [r, g, b, a] = info.fields;
    let declared = info.alpha == Alpha::Declared;
    let standard = r == Field { shift: 16, bits: 8 } && g == Field { shift: 8, bits: 8 } && b == Field { shift: 0, bits: 8 };
    for y in 0..h {
        let src = if info.top_down { y } else { h - 1 - y };
        let row = &dib[info.rows_at + src * info.stride..][..info.stride];
        match info.bits_per_pixel {
            32 if standard && (!declared || a == (Field { shift: 24, bits: 8 })) => {
                for px in row[..w * 4].chunks_exact(4) {
                    out.extend_from_slice(&[px[0], px[1], px[2], if declared { px[3] } else { 0xFF }]);
                }
            }
            32 | 16 => {
                let bytes = usize::from(info.bits_per_pixel / 8);
                for px in row[..w * bytes].chunks_exact(bytes) {
                    let v = if bytes == 4 { u32::from_le_bytes([px[0], px[1], px[2], px[3]]) } else { u32::from(u16::from_le_bytes([px[0], px[1]])) };
                    out.extend_from_slice(&[b.get(v), g.get(v), r.get(v), if declared { a.get(v) } else { 0xFF }]);
                }
            }
            24 => {
                for px in row[..w * 3].chunks_exact(3) {
                    out.extend_from_slice(&[px[0], px[1], px[2], 0xFF]);
                }
            }
            bpp => {
                let bpp = usize::from(bpp);
                let per_byte = 8 / bpp;
                let mask = ((1u16 << bpp) - 1) as u8;
                for x in 0..w {
                    let byte = row[x / per_byte];
                    let index = usize::from((byte >> (8 - bpp * (x % per_byte + 1))) & mask);
                    let q = table.get(index * 4..index * 4 + 4).ok_or(DibError::Malformed)?;
                    out.extend_from_slice(&[q[0], q[1], q[2], 0xFF]);
                }
            }
        }
    }
    ImageBody::new(info.width, info.height, out, info.alpha).ok_or(DibError::Malformed)
}

/// The header a writer puts before the rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// `BITMAPV5HEADER` with bit fields and an alpha mask: alpha is kept (`CF_DIBV5`).
    V5,
    /// `BITMAPINFOHEADER`, uncompressed 32 bits: the fourth byte is written as stored and read back as padding,
    /// so only an opaque picture comes back unchanged (`CF_DIB`).
    Info,
}

/// A bitmap of the picture, rows bottom-up. `None` when a side does not fit the header's signed 32-bit fields.
pub fn write(image: &ImageBody, form: Form) -> Option<Vec<u8>> {
    let width = i32::try_from(image.width()).ok()?;
    let height = i32::try_from(image.height()).ok()?;
    let hsize = match form {
        Form::V5 => V5,
        Form::Info => INFO,
    };
    let pixels = image.pixels();
    let mut out = Vec::with_capacity(hsize + pixels.len());
    let put = |out: &mut Vec<u8>, v: u32| out.extend_from_slice(&v.to_le_bytes());
    put(&mut out, hsize as u32);
    put(&mut out, width as u32);
    put(&mut out, height as u32);
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    put(&mut out, if form == Form::V5 { BI_BITFIELDS } else { BI_RGB });
    put(&mut out, u32::try_from(pixels.len()).unwrap_or(0));
    for _ in 0..4 {
        // Pixels per metre on both axes, colours used, colours important.
        put(&mut out, 0);
    }
    if form == Form::V5 {
        for m in [0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0xFF00_0000, LCS_SRGB] {
            put(&mut out, m);
        }
        // End points (three CIEXYZ of three values) and three gamma values.
        out.extend_from_slice(&[0u8; 48]);
        put(&mut out, LCS_GM_IMAGES);
        // Profile data, profile size, reserved.
        out.extend_from_slice(&[0u8; 12]);
    }
    let stride = image.width() as usize * 4;
    if stride > 0 {
        for row in pixels.chunks_exact(stride).rev() {
            out.extend_from_slice(row);
        }
    }
    Some(out)
}
