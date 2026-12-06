//! Thumbnails (REQ-261): the picture scaled down to [`thumb_size`], its aspect kept.
//!
//! A picture no larger than the thumbnail size is its own thumbnail, pixel for pixel. A larger one is reduced by
//! averaging, for every thumbnail pixel, the block of source pixels it covers. Colours are averaged weighted by
//! their alpha, so a fully transparent pixel lends no colour to its neighbours; alpha is the plain average.

use ft_clip_core::content::{Alpha, ImageBody};
use ft_clip_core::store::blob::thumb_size;

/// The thumbnail of `image`.
pub fn thumbnail(image: &ImageBody) -> ImageBody {
    let (tw, th) = thumb_size(image.width(), image.height());
    scaled(image, tw, th)
}

/// `image` reduced to `tw` × `th` pixels the same way, each no larger than the picture's own side: the preview
/// pane's picture, scaled before it reaches the renderer (REQ-263, plan 1.6).
pub fn scaled(image: &ImageBody, tw: u32, th: u32) -> ImageBody {
    let (w, h) = (image.width(), image.height());
    let (tw, th) = (tw.clamp(1, w), th.clamp(1, h));
    if (tw, th) == (w, h) {
        return image.clone();
    }
    let src = image.pixels();
    let stride = w as usize * 4;
    let mut out = Vec::with_capacity(tw as usize * th as usize * 4);
    for ty in 0..th {
        let (y0, y1) = span(ty, th, h);
        for tx in 0..tw {
            let (x0, x1) = span(tx, tw, w);
            let mut sum = [0u64; 4];
            for y in y0..y1 {
                let row = &src[y as usize * stride..];
                for x in x0..x1 {
                    let p = &row[x as usize * 4..x as usize * 4 + 4];
                    let a = u64::from(p[3]);
                    sum[0] += u64::from(p[0]) * a;
                    sum[1] += u64::from(p[1]) * a;
                    sum[2] += u64::from(p[2]) * a;
                    sum[3] += a;
                }
            }
            let count = u64::from(x1 - x0) * u64::from(y1 - y0);
            let colour = |c: u64| (c + sum[3] / 2).checked_div(sum[3]).unwrap_or(0) as u8;
            out.extend_from_slice(&[colour(sum[0]), colour(sum[1]), colour(sum[2]), ((sum[3] + count / 2) / count) as u8]);
        }
    }
    // The size is the thumbnail's own and the alpha is already computed, so the constructor cannot refuse it.
    ImageBody::new(tw, th, out, Alpha::Declared).unwrap_or_else(|| image.clone())
}

/// The source pixels `[start, end)` that thumbnail pixel `i` of `n` covers along a side of `len` pixels; never
/// empty, since `n <= len`.
fn span(i: u32, n: u32, len: u32) -> (u32, u32) {
    let at = |k: u32| (u64::from(k) * u64::from(len) / u64::from(n)) as u32;
    let (start, end) = (at(i), at(i + 1));
    (start, end.max(start + 1))
}
