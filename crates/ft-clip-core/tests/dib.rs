//! The bitmap reader and writer (REQ-217, REQ-221, REQ-223, REQ-240; plan 1.4): which headers are read and which
//! are refused, each by a rule the spec or the plan gives; pixel-exact round trips, alpha included; hostile sizes.

use ft_clip_core::content::{Alpha, Content, ImageBody, Lexical};
use ft_clip_core::dib::{peek, read, write, DibError, Form, BI_BITFIELDS, BI_RGB};
use ft_clip_core::model::metered;
use ft_clip_core::settings::{ClipSettings, MB};

const LIMIT: u64 = 256 * MB;

/// A header of `size` bytes with the common fields set and the rest zero.
fn header(size: u32, w: i32, h: i32, bpp: u16, compression: u32, clr_used: u32) -> Vec<u8> {
    let mut b = vec![0u8; size as usize];
    let put = |b: &mut Vec<u8>, at: usize, v: &[u8]| b[at..at + v.len()].copy_from_slice(v);
    put(&mut b, 0, &size.to_le_bytes());
    if size >= 16 {
        put(&mut b, 4, &w.to_le_bytes());
        put(&mut b, 8, &h.to_le_bytes());
        put(&mut b, 12, &1u16.to_le_bytes());
        put(&mut b, 14, &bpp.to_le_bytes());
    }
    if size >= 36 {
        put(&mut b, 16, &compression.to_le_bytes());
        put(&mut b, 32, &clr_used.to_le_bytes());
    }
    b
}

/// A V4 or V5 header with masks.
fn vheader(size: u32, w: i32, h: i32, bpp: u16, compression: u32, masks: [u32; 4]) -> Vec<u8> {
    let mut b = header(size, w, h, bpp, compression, 0);
    if size as usize >= 56 {
        for (i, m) in masks.iter().enumerate() {
            b[40 + 4 * i..44 + 4 * i].copy_from_slice(&m.to_le_bytes());
        }
    }
    b
}

const ARGB: [u32; 4] = [0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0xFF00_0000];
const RGB: [u32; 4] = [0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0];

/// Bytes for `rows` rows of `stride` bytes, each byte a function of its place.
fn rows(stride: usize, rows: usize) -> Vec<u8> {
    (0..stride * rows).map(|i| (i * 7 + 3) as u8).collect()
}

fn with(mut head: Vec<u8>, tail: &[u8]) -> Vec<u8> {
    head.extend_from_slice(tail);
    head
}

/// What a row of the table expects: the size and the alpha rule, or a refusal.
type Want = Result<(u32, u32, Alpha), DibError>;

// REQ-217, REQ-221, plan 1.4: each header variant is read or refused by a stated rule. A rule cites the spec's
// text or the plan. Where a row also rests on a fact of the bitmap format that `specs/` does not state (P5 and P20
// are named there only for what the spec's lines say of them), the rule says "format", and the outcome is the
// reader's choice within plan 1.4: what it does not decode goes to the bitmap-handle fallback.
#[test]
fn req_217_header_variants_are_read_or_refused_by_rule() {
    let p = Alpha::Padding;
    let d = Alpha::Declared;
    let profile = {
        let mut v = vheader(124, 2, 2, 32, BI_BITFIELDS, ARGB);
        v[116..120].copy_from_slice(&100u32.to_le_bytes());
        with(v, &rows(8, 2))
    };
    let mut planes = with(header(40, 2, 2, 32, BI_RGB, 0), &rows(12, 2));
    planes[12] = 2;
    const DECLARED: &str = "REQ-221: 32 bits, BI_RGB or BI_BITFIELDS alike, an alpha mask field that is not 0";
    const NOT_32: &str = "REQ-221: only a 32-bit bitmap declares alpha; the mask is ignored and the picture is opaque";
    let cases: Vec<(&str, &str, Vec<u8>, Want)> = vec![
        // Read: plan 1.4 gives the pure reader the uncompressed and bit-field layouts. Alpha by REQ-221.
        ("INFO RGB 32", "plan 1.4 uncompressed; REQ-221: no alpha mask, so padding", with(header(40, 3, 2, 32, BI_RGB, 0), &rows(12, 2)), Ok((3, 2, p))),
        ("INFO RGB 24", "plan 1.4 uncompressed", with(header(40, 3, 2, 24, BI_RGB, 0), &rows(12, 2)), Ok((3, 2, p))),
        ("INFO RGB 16", "plan 1.4 uncompressed", with(header(40, 3, 2, 16, BI_RGB, 0), &rows(8, 2)), Ok((3, 2, p))),
        ("INFO RGB 8", "plan 1.4 uncompressed; format: colour table before the rows", with(header(40, 3, 2, 8, BI_RGB, 0), &with(vec![9; 1024], &rows(4, 2))), Ok((3, 2, p))),
        ("INFO RGB 4", "plan 1.4 uncompressed; format: colour table", with(header(40, 3, 2, 4, BI_RGB, 0), &with(vec![9; 64], &[0; 8])), Ok((3, 2, p))),
        ("INFO RGB 1", "plan 1.4 uncompressed; format: colour table", with(header(40, 3, 2, 1, BI_RGB, 0), &with(vec![9; 8], &[0; 8])), Ok((3, 2, p))),
        ("INFO BITFIELDS 32", "plan 1.4 bit fields; format: three masks follow a 40-byte header; REQ-221: no alpha mask", with(header(40, 3, 2, 32, BI_BITFIELDS, 0), &with(u32s(&RGB[..3]), &rows(12, 2))), Ok((3, 2, p))),
        ("INFO BITFIELDS 16", "plan 1.4 bit fields; format: masks follow the header", with(header(40, 3, 2, 16, BI_BITFIELDS, 0), &with(u32s(&[0xF800, 0x07E0, 0x001F]), &rows(8, 2))), Ok((3, 2, p))),
        ("V4 BITFIELDS 32 + alpha mask", "REQ-221: the header gives an alpha mask; format: the 108-byte V4 header holds the masks", with(vheader(108, 3, 2, 32, BI_BITFIELDS, ARGB), &rows(12, 2)), Ok((3, 2, d))),
        ("V5 BITFIELDS 32 + alpha mask", "REQ-221: the header gives an alpha mask (bV5AlphaMask, P20 as the spec names it)", with(vheader(124, 3, 2, 32, BI_BITFIELDS, ARGB), &rows(12, 2)), Ok((3, 2, d))),
        ("V5 BITFIELDS 32, alpha mask 0", "REQ-221: no alpha mask, so padding", with(vheader(124, 3, 2, 32, BI_BITFIELDS, RGB), &rows(12, 2)), Ok((3, 2, p))),
        ("V5 BITFIELDS 16 + alpha mask", NOT_32, with(vheader(124, 3, 2, 16, BI_BITFIELDS, [0x7C00, 0x03E0, 0x001F, 0x8000]), &rows(8, 2)), Ok((3, 2, p))),
        ("V5 RGB 32, alpha mask 0", "REQ-221: no alpha mask, so padding", with(vheader(124, 3, 2, 32, BI_RGB, [0; 4]), &rows(12, 2)), Ok((3, 2, p))),
        ("INFO RGB 32 top-down", "plan 1.4 uncompressed; format: a negative height is top-down", with(header(40, 3, -2, 32, BI_RGB, 0), &rows(12, 2)), Ok((3, 2, p))),
        ("INFO RGB 32, colour table", "plan 1.4 uncompressed; format: biClrUsed table entries precede the rows", with(header(40, 3, 2, 32, BI_RGB, 2), &with(vec![0; 8], &rows(12, 2))), Ok((3, 2, p))),
        // An alpha mask without bit fields (settled by final 3 of the spec): declared at 32 bits, V4 and
        // V5 alike; at any other depth the mask is ignored.
        ("V5 RGB 32, alpha mask set", DECLARED, with(vheader(124, 3, 2, 32, BI_RGB, ARGB), &rows(12, 2)), Ok((3, 2, d))),
        ("V4 RGB 32, alpha mask set", DECLARED, with(vheader(108, 3, 2, 32, BI_RGB, ARGB), &rows(12, 2)), Ok((3, 2, d))),
        ("V5 RGB 32, only an alpha mask", DECLARED, with(vheader(124, 3, 2, 32, BI_RGB, [0, 0, 0, 0xFF00_0000]), &rows(12, 2)), Ok((3, 2, d))),
        ("V5 RGB 24, alpha mask set", NOT_32, with(vheader(124, 3, 2, 24, BI_RGB, ARGB), &rows(12, 2)), Ok((3, 2, p))),
        ("V5 RGB 16, alpha mask set", NOT_32, with(vheader(124, 3, 2, 16, BI_RGB, [0x7C00, 0x03E0, 0x001F, 0x8000]), &rows(8, 2)), Ok((3, 2, p))),
        ("V4 RGB 8, alpha mask set", NOT_32, with(vheader(108, 3, 2, 8, BI_RGB, ARGB), &with(vec![9; 1024], &rows(4, 2))), Ok((3, 2, p))),
        ("V5 RGB 1, alpha mask set", NOT_32, with(vheader(124, 3, 2, 1, BI_RGB, ARGB), &with(vec![9; 8], &[0; 8])), Ok((3, 2, p))),
        // Refused: a header size the reader does not take, so the adapter goes through the bitmap handle
        // (plan 1.4). Format: CF_DIB holds a 40-byte header, CF_DIBV5 a 124-byte one; the 12, 52, 56 and other
        // sizes are the reader's choice to refuse, reported as a departure.
        ("CORE (12)", "reader's choice; plan 1.4 fallback", with(header(12, 0, 0, 0, 0, 0), &rows(64, 1)), Err(DibError::Header(12))),
        ("V2 (52)", "reader's choice; plan 1.4 fallback", with(header(52, 3, 2, 32, BI_RGB, 0), &rows(12, 2)), Err(DibError::Header(52))),
        ("V3 (56)", "reader's choice; plan 1.4 fallback", with(header(56, 3, 2, 32, BI_RGB, 0), &rows(12, 2)), Err(DibError::Header(56))),
        ("size 64", "reader's choice; plan 1.4 fallback", with(header(64, 3, 2, 32, BI_RGB, 0), &rows(12, 2)), Err(DibError::Header(64))),
        // Refused: not an uncompressed or bit-field layout (plan 1.4: any other layout through the bitmap handle).
        ("RLE8", "plan 1.4: compressed; format: compression 1", with(header(40, 3, 2, 8, 1, 0), &rows(1100, 1)), Err(DibError::Layout)),
        ("RLE4", "plan 1.4: compressed; format: compression 2", with(header(40, 3, 2, 4, 2, 0), &rows(100, 1)), Err(DibError::Layout)),
        ("JPEG", "plan 1.4: compressed; format: compression 4", with(header(40, 3, 2, 0, 4, 0), &rows(100, 1)), Err(DibError::Layout)),
        ("PNG", "plan 1.4: compressed; format: compression 5", with(header(40, 3, 2, 0, 5, 0), &rows(100, 1)), Err(DibError::Layout)),
        ("compression 6", "plan 1.4: not BI_RGB or BI_BITFIELDS; the fallback reads it", with(header(40, 3, 2, 32, 6, 0), &rows(100, 1)), Err(DibError::Layout)),
        // Refused: within those layouts, what the reader does not map to channels (reader's choice; format
        // facts; plan 1.4 fallback).
        ("BITFIELDS 24", "format: bit fields are 16 or 32 bits", with(header(40, 3, 2, 24, BI_BITFIELDS, 0), &rows(100, 1)), Err(DibError::Layout)),
        ("RGB 2 bits", "format: not an uncompressed depth", with(header(40, 3, 2, 2, BI_RGB, 0), &rows(100, 1)), Err(DibError::Layout)),
        ("RGB 0 bits", "format: depth given by a compressed layout only", with(header(40, 3, 2, 0, BI_RGB, 0), &rows(100, 1)), Err(DibError::Layout)),
        ("V5 with profile data", "reader's choice: the rows' place is not settled by the bytes", profile, Err(DibError::Layout)),
        ("overlapping masks", "reader's choice: channels must not share bits", with(vheader(124, 3, 2, 32, BI_BITFIELDS, [0x00FF_0000, 0x0001_FF00, 0xFF, 0]), &rows(12, 2)), Err(DibError::Layout)),
        ("mask with a gap", "reader's choice: a channel is one run of bits", with(vheader(124, 3, 2, 32, BI_BITFIELDS, [0x00F0_F000, 0xFF, 0x0F00_0000, 0]), &rows(12, 2)), Err(DibError::Layout)),
        ("mask past 16 bits", "reader's choice: a mask inside the pixel", with(vheader(124, 3, 2, 16, BI_BITFIELDS, [0x1_0000, 0xFF, 0xFF00, 0]), &rows(8, 2)), Err(DibError::Layout)),
        // Refused: not a picture the header describes.
        ("planes 2", "format: one plane", planes, Err(DibError::Malformed)),
        ("negative width", "format: the width is positive", with(header(40, -3, 2, 32, BI_RGB, 0), &rows(12, 2)), Err(DibError::Malformed)),
        // Refused: REQ-217, a side of 0 is no valid picture, whatever else the header says.
        ("width 0", "REQ-217: not a bitmap", with(header(40, 0, 2, 32, BI_RGB, 0), &[]), Err(DibError::Empty)),
        ("height 0", "REQ-217: not a bitmap", header(40, 3, 0, 32, BI_RGB, 0), Err(DibError::Empty)),
        ("V5 width 0, alpha mask set", "REQ-217: not a bitmap", vheader(124, 0, 2, 32, BI_RGB, ARGB), Err(DibError::Empty)),
        ("width 0, compressed", "REQ-217: decided before the layout", header(40, 0, 2, 8, 1, 0), Err(DibError::Empty)),
        // Refused: shorter than it says.
        ("empty", "the bytes hold no header", vec![], Err(DibError::Truncated)),
        ("header cut", "", header(40, 3, 2, 32, BI_RGB, 0)[..39].to_vec(), Err(DibError::Truncated)),
        ("masks cut", "", with(header(40, 3, 2, 32, BI_BITFIELDS, 0), &[0; 11]), Err(DibError::Truncated)),
        ("table cut", "", with(header(40, 3, 2, 8, BI_RGB, 0), &[0; 1023]), Err(DibError::Truncated)),
        ("rows cut", "", with(header(40, 3, 2, 32, BI_RGB, 0), &rows(12, 2)[..23]), Err(DibError::Truncated)),
    ];
    for (name, rule, bytes, want) in cases {
        let got = peek(&bytes).map(|i| (i.width, i.height, i.alpha));
        assert_eq!(got, want, "{name} ({rule})");
        let read_back = read(&bytes, LIMIT).map(|i| (i.width(), i.height()));
        assert_eq!(read_back, want.map(|(w, h, _)| (w, h)), "{name} read");
    }
}

fn u32s(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|m| m.to_le_bytes()).collect()
}

/// A picture with every alpha value, every byte depending on `seed`.
fn picture(seed: u32, w: u32, h: u32) -> ImageBody {
    let px: Vec<u8> = (0..(w * h * 4)).map(|i| ((i.wrapping_mul(2_654_435_761) >> 13) ^ seed) as u8).collect();
    ImageBody::new(w, h, px, Alpha::Declared).unwrap()
}

// REQ-221, CP-08, CP-09: the writer's V5 bitmap reads back pixel for pixel, alpha included, at every width's
// row padding, at CK-04's 640 × 480 and at the benchmark's 1920 × 1080.
#[test]
fn req_221_round_trip_is_pixel_exact_with_alpha() {
    for (i, (w, h)) in [(1, 1), (2, 3), (3, 2), (5, 7), (640, 480), (1920, 1080)].into_iter().enumerate() {
        let image = picture(i as u32, w, h);
        let dib = write(&image, Form::V5).unwrap();
        assert_eq!(dib.len(), 124 + (w * h * 4) as usize);
        let info = peek(&dib).unwrap();
        assert_eq!((info.width, info.height, info.alpha), (w, h, Alpha::Declared));
        let back = read(&dib, LIMIT).unwrap();
        assert_eq!((back.width(), back.height()), (w, h));
        assert!(back.pixels() == image.pixels(), "{w} × {h}");
    }
}

// REQ-221, CD-14: the writer's 40-byte bitmap declares no alpha; an opaque picture comes back unchanged, and one
// with alpha comes back opaque, its colours kept.
#[test]
fn req_221_info_bitmaps_are_opaque() {
    let image = picture(3, 4, 3);
    let opaque = ImageBody::new(4, 3, image.pixels().to_vec(), Alpha::Padding).unwrap();
    let back = read(&write(&opaque, Form::Info).unwrap(), LIMIT).unwrap();
    assert!(back.pixels() == opaque.pixels());
    let back = read(&write(&image, Form::Info).unwrap(), LIMIT).unwrap();
    assert!(back.pixels() == opaque.pixels());
}

// CD-14, REQ-221, REQ-223: two 32-bit bitmaps without a declared alpha channel, one with a fourth byte of 0, the
// other of 255, are the same opaque picture.
#[test]
fn cd_14_padding_is_not_alpha() {
    let mut g1 = with(header(40, 4, 4, 32, BI_RGB, 0), &rows(16, 4));
    let mut g2 = g1.clone();
    for px in g1[40..].chunks_exact_mut(4) {
        px[3] = 0;
    }
    for px in g2[40..].chunks_exact_mut(4) {
        px[3] = 255;
    }
    let (a, b) = (read(&g1, LIMIT).unwrap(), read(&g2, LIMIT).unwrap());
    assert!(a.pixels().chunks_exact(4).all(|p| p[3] == 255));
    let (a, b) = (Content::Image(a), Content::Image(b));
    assert_eq!(a.hash(), b.hash());
    assert!(a.same_as(&b, &Lexical));
    // With bit fields and no alpha mask the same holds.
    let g3 = with(header(40, 4, 4, 32, BI_BITFIELDS, 0), &with(u32s(&RGB[..3]), &g1[40..]));
    assert!(Content::Image(read(&g3, LIMIT).unwrap()).same_as(&a, &Lexical));
}

// CP-09, REQ-221: a declared alpha channel keeps every alpha value, 0 and 255 included.
#[test]
fn cp_09_declared_alpha_is_kept() {
    let mut v5 = vheader(124, 256, 1, 32, BI_BITFIELDS, ARGB);
    for a in 0..=255u8 {
        v5.extend_from_slice(&[10, 20, 30, a]);
    }
    let image = read(&v5, LIMIT).unwrap();
    assert!(image.pixels().chunks_exact(4).enumerate().all(|(i, p)| p == [10, 20, 30, i as u8]));
}

// REQ-221: with BI_RGB and a non-zero alpha mask the alpha is declared and kept, every value of it, the colours
// in their standard places; the same bytes under a 40-byte header are opaque.
#[test]
fn req_221_bi_rgb_with_an_alpha_mask_keeps_alpha() {
    for (size, mask, want) in [(124, 0xFF00_0000u32, None), (108, 0xFF00_0000, None), (124, 0, Some(255u8))] {
        let mut v = vheader(size, 256, 1, 32, BI_RGB, [0, 0, 0, mask]);
        for a in 0..=255u8 {
            v.extend_from_slice(&[10, 20, 30, a]);
        }
        let image = read(&v, LIMIT).unwrap();
        assert!(image.pixels().chunks_exact(4).enumerate().all(|(i, p)| p == [10, 20, 30, want.unwrap_or(i as u8)]), "{size} {mask:#x}");
    }
    let mut info = header(40, 256, 1, 32, BI_RGB, 0);
    for a in 0..=255u8 {
        info.extend_from_slice(&[10, 20, 30, a]);
    }
    assert!(read(&info, LIMIT).unwrap().pixels().chunks_exact(4).all(|p| p == [10, 20, 30, 255]));
}

// REQ-221: a 16-bit bitmap is never one with alpha, so an alpha mask in its header leaves every pixel opaque and
// its colours as the colour masks give them.
#[test]
fn req_221_a_16_bit_alpha_mask_is_ignored() {
    // One pixel 0xFFFF: every colour bit set, and the top bit, which the alpha mask names.
    let v5 = with(vheader(124, 1, 1, 16, BI_BITFIELDS, [0x7C00, 0x03E0, 0x001F, 0x8000]), &[0xFF, 0xFF, 0, 0]);
    assert_eq!(read(&v5, LIMIT).unwrap().pixels(), &[255, 255, 255, 255]);
    let v5 = with(vheader(124, 1, 1, 16, BI_BITFIELDS, [0x7C00, 0x03E0, 0x001F, 0x8000]), &[0x00, 0x00, 0, 0]);
    assert_eq!(read(&v5, LIMIT).unwrap().pixels(), &[0, 0, 0, 255]);
}

// REQ-217: the other layouts decode to the right colours: rows bottom-up or top-down, 24-bit, 5-5-5 and 5-6-5
// scaled to 8 bits, palettes of 1, 4 and 8 bits at widths that pad their rows.
#[test]
fn req_217_layouts_decode_to_the_right_pixels() {
    // 2 × 2, 24-bit, bottom-up: the first row in the bytes is the bottom row.
    let mut b = header(40, 2, 2, 24, BI_RGB, 0);
    b.extend_from_slice(&[1, 2, 3, 4, 5, 6, 0, 0, 7, 8, 9, 10, 11, 12, 0, 0]);
    assert_eq!(read(&b, LIMIT).unwrap().pixels(), [7, 8, 9, 255, 10, 11, 12, 255, 1, 2, 3, 255, 4, 5, 6, 255]);
    // The same rows top-down.
    let mut t = header(40, 2, -2, 24, BI_RGB, 0);
    t.extend_from_slice(&b[40..]);
    assert_eq!(read(&t, LIMIT).unwrap().pixels(), [1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255, 10, 11, 12, 255]);
    // 5-5-5: white, black, and a half step of each channel.
    let px555 = [0x7FFFu16, 0x0000, 0x4000, 0x0200, 0x0010];
    let mut s = header(40, 5, 1, 16, BI_RGB, 0);
    s.extend(px555.iter().flat_map(|v| v.to_le_bytes()));
    s.extend_from_slice(&[0, 0]);
    let got = read(&s, LIMIT).unwrap();
    assert_eq!(got.pixels(), [255, 255, 255, 255, 0, 0, 0, 255, 0, 0, 132, 255, 0, 132, 0, 255, 132, 0, 0, 255]);
    // 5-6-5 by bit fields: green has 6 bits.
    let mut f = header(40, 1, 1, 16, BI_BITFIELDS, 0);
    f.extend(u32s(&[0xF800, 0x07E0, 0x001F]));
    f.extend_from_slice(&[0x20, 0x00, 0, 0]);
    assert_eq!(read(&f, LIMIT).unwrap().pixels(), [0, 4, 0, 255]);
    // Palettes: index i is colour (i, 2i, 3i).
    let palette = |n: usize| -> Vec<u8> { (0..n).flat_map(|i| [i as u8, (2 * i) as u8, (3 * i) as u8, 0xEE]).collect() };
    let mut p8 = header(40, 3, 1, 8, BI_RGB, 0);
    p8.extend(palette(256));
    p8.extend_from_slice(&[5, 0, 255, 0]);
    assert_eq!(read(&p8, LIMIT).unwrap().pixels(), [5, 10, 15, 255, 0, 0, 0, 255, 255, 254, 253, 255]);
    let mut p4 = header(40, 3, 1, 4, BI_RGB, 0);
    p4.extend(palette(16));
    p4.extend_from_slice(&[0x1F, 0x20, 0, 0]);
    assert_eq!(read(&p4, LIMIT).unwrap().pixels(), [1, 2, 3, 255, 15, 30, 45, 255, 2, 4, 6, 255]);
    let mut p1 = header(40, 9, 1, 1, BI_RGB, 2);
    p1.extend(palette(2));
    p1.extend_from_slice(&[0b1010_0000, 0b1000_0000, 0, 0]);
    let ones: Vec<u8> = read(&p1, LIMIT).unwrap().pixels().chunks_exact(4).map(|p| p[0]).collect();
    assert_eq!(ones, [1, 0, 1, 0, 0, 0, 0, 0, 1]);
    // An index past a table of 2 entries.
    let mut bad = header(40, 1, 1, 8, BI_RGB, 2);
    bad.extend(palette(2));
    bad.extend_from_slice(&[2, 0, 0, 0]);
    assert_eq!(read(&bad, LIMIT).err(), Some(DibError::Malformed));
}

// CG-05, CG-06, REQ-240: a picture over the caller's limit is refused before it is decoded; one exactly at it is
// read. The default 单张图片上限 decides between 4096 × 4096 and 4096 × 4097.
#[test]
fn cg_06_over_the_limit_is_refused_before_decoding() {
    let limit = ClipSettings::default().image_limit;
    let at = with(header(40, 4096, 4096, 32, BI_RGB, 0), &vec![0; 4096 * 4096 * 4]);
    assert_eq!(peek(&at).unwrap().metered(), limit);
    let over = with(header(40, 4096, 4097, 32, BI_RGB, 0), &vec![0; 4096 * 4097 * 4]);
    assert_eq!(peek(&over).unwrap().metered(), metered(4096, 4097));
    assert_eq!(read(&over, limit).err(), Some(DibError::TooLarge));
    let small = with(header(40, 3, 2, 32, BI_RGB, 0), &rows(12, 2));
    assert!(read(&small, 24).is_ok());
    assert_eq!(read(&small, 23).err(), Some(DibError::TooLarge));
}

/// A small deterministic generator.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

// REQ-240: hostile sizes never panic: extreme widths, heights, depths, table sizes and masks, over bytes that
// are short, random or long.
#[test]
fn req_240_hostile_sizes_never_panic() {
    let extremes = [0i32, 1, -1, 2, 7, 4096, 65_535, i32::MAX, i32::MIN, i32::MIN + 1];
    let depths = [0u16, 1, 2, 4, 8, 15, 16, 24, 32, 48, 64, u16::MAX];
    let sizes = [40u32, 108, 124];
    let mut rng = Rng(99);
    for &size in &sizes {
        for &w in &extremes {
            for &h in &extremes {
                for &bpp in &depths {
                    for compression in [BI_RGB, BI_BITFIELDS, 1, 2, u32::MAX] {
                        let clr = [0, 1, 256, u32::MAX][(rng.next() % 4) as usize];
                        let mut b = vheader(size, w, h, bpp, compression, [rng.next() as u32, rng.next() as u32, rng.next() as u32, rng.next() as u32]);
                        b[32..36].copy_from_slice(&clr.to_le_bytes());
                        let tail = (rng.next() % 300) as usize;
                        b.extend((0..tail).map(|_| rng.next() as u8));
                        let _ = peek(&b);
                        let _ = read(&b, LIMIT);
                        let _ = read(&b, u64::MAX);
                    }
                }
            }
        }
    }
    for _ in 0..20_000 {
        let n = (rng.next() % 200) as usize;
        let mut b: Vec<u8> = (0..n).map(|_| rng.next() as u8).collect();
        if n >= 4 {
            b[..4].copy_from_slice(&[40u32, 108, 124][(rng.next() % 3) as usize].to_le_bytes());
        }
        let _ = read(&b, LIMIT);
    }
}
