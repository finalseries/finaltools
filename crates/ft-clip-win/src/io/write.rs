//! Writes to the system clipboard (plan 1.4, "formats written" and "own writes: the exact boundary"). Every byte
//! is prepared before the clipboard is opened; while it is open the thread only empties it and sets the prepared
//! formats. An image is put by delayed rendering: `CF_BITMAP` with no data, rendered from the item's pixel file
//! with `CreateBitmap` when a program asks for it (design.md section 3). No global `CF_DIB` block is ever put.

use std::path::PathBuf;

use ft_clip_core::content::{ImageBody, TextBody};
use ft_clip_core::model::ItemId;
use ft_clip_core::store::blob::{BlobKind, PixelHead, PIXEL_HEAD_LEN};
use ft_clip_core::store::crc::crc32;
use windows::core::HSTRING;
use windows::Win32::Foundation::{SetLastError, HANDLE, WIN32_ERROR};
use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject, HBITMAP, HGDIOBJ};
use windows::Win32::System::DataExchange::{EmptyClipboard, RegisterClipboardFormatW, SetClipboardData};

use super::global::Block;
use super::read::{cf, PREFERRED_DROP_EFFECT};

/// `DROPEFFECT_COPY` (REQ-281: a taken file list is always a copy, never a move).
const DROPEFFECT_COPY: u32 = 1;

/// What a write puts on the clipboard.
pub(crate) enum WriteContent {
    /// Unicode text only (REQ-281, CK-02).
    Text(TextBody),
    /// The file list of the paths that exist, and the drop effect "copy" (REQ-245, REQ-281).
    Files(Vec<String>),
    /// An image item, rendered on request from its pixel file (S1).
    Image(RenderSource),
    /// A picture FinalTools holds at the user's request and that has no pixel file yet (REQ-209): put at once
    /// as a `CF_BITMAP`, which is held by the system, not by this process (S1).
    Picture(ImageBody),
}

/// Where a delayed image is rendered from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RenderSource {
    pub(crate) id: ItemId,
    pub(crate) path: PathBuf,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// Data owned until the clipboard takes it.
enum Payload {
    Block(Block),
    Bitmap(Bitmap),
}

/// A bitmap made here and not handed over yet; deleted when dropped.
pub(crate) struct Bitmap(HBITMAP);

// SAFETY: a GDI bitmap handle is not tied to a thread; it is made on the clipboard thread and used there.
unsafe impl Send for Bitmap {}

impl Bitmap {
    fn handle(&self) -> HANDLE {
        HANDLE(self.0 .0)
    }
    fn given(self) {
        std::mem::forget(self);
    }
}

impl Drop for Bitmap {
    fn drop(&mut self) {
        // SAFETY: the bitmap is still this program's, so it is deleted once, here.
        let _ = unsafe { DeleteObject(HGDIOBJ(self.0 .0)) };
    }
}

/// The formats of one write, ready to be set: a format with no payload is rendered on request.
pub(crate) struct Prepared {
    formats: Vec<(u32, Option<Payload>)>,
    /// The delayed image this write puts, if any.
    pub(crate) render: Option<RenderSource>,
}

/// Prepares every byte of a write. `None` when memory for it cannot be had; nothing is then written.
pub(crate) fn prepare(content: WriteContent) -> Option<Prepared> {
    let mut formats = Vec::new();
    let mut render = None;
    match content {
        WriteContent::Text(t) => {
            let bytes: Vec<u8> = t.units().iter().chain(&[0u16]).flat_map(|u| u.to_le_bytes()).collect();
            formats.push((cf::UNICODETEXT, Some(Payload::Block(Block::new(&bytes)?))));
        }
        WriteContent::Files(paths) => {
            formats.push((cf::HDROP, Some(Payload::Block(Block::new(&drop_files(&paths))?))));
            // SAFETY: a NUL-terminated name that lives for the call.
            let effect = unsafe { RegisterClipboardFormatW(&HSTRING::from(PREFERRED_DROP_EFFECT)) };
            if effect == 0 {
                return None;
            }
            formats.push((effect, Some(Payload::Block(Block::new(&DROPEFFECT_COPY.to_le_bytes())?))));
        }
        WriteContent::Image(src) => {
            formats.push((cf::BITMAP, None));
            render = Some(src);
        }
        WriteContent::Picture(image) => {
            formats.push((cf::BITMAP, Some(Payload::Bitmap(bitmap(&image)?))));
        }
    }
    Some(Prepared { formats, render })
}

/// A `DROPFILES` block: the 20-byte header (list offset, point, non-client flag, wide flag), then each path in
/// UTF-16 with its terminator, then one more terminator.
fn drop_files(paths: &[String]) -> Vec<u8> {
    let mut out = Vec::new();
    for v in [20u32, 0, 0, 0, 1] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for p in paths {
        out.extend(p.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    }
    out.extend_from_slice(&[0, 0]);
    out
}

/// Fails the `SetClipboardData` at a given place of the next write, after `EmptyClipboard` (the method CP-17
/// asks the implementation to give for making a write fail once the clipboard was emptied; plan 4.1). Tests only.
#[doc(hidden)]
#[derive(Clone, Default)]
pub struct WriteFault(std::sync::Arc<std::sync::Mutex<Option<usize>>>);

impl WriteFault {
    /// The next write fails at its format number `at` (0 for the first format it sets).
    pub fn fail_next_at(&self, at: usize) {
        if let Ok(mut f) = self.0.lock() {
            *f = Some(at);
        }
    }

    /// The next write finds `EmptyClipboard` failing: it changes nothing (`NotEmptied`).
    pub fn fail_next_empty(&self) {
        self.fail_next_at(EMPTY);
    }

    /// Whether format number `at` of the current write is to fail; a fault is used once.
    fn hit(&self, at: usize) -> bool {
        match self.0.lock() {
            Ok(mut f) if *f == Some(at) => {
                *f = None;
                true
            }
            _ => false,
        }
    }

    /// Ends the current write: a fault not reached is dropped.
    fn done(&self) {
        if let Ok(mut f) = self.0.lock() {
            *f = None;
        }
    }
}

/// The place of a fault on `EmptyClipboard` itself, before any format.
const EMPTY: usize = usize::MAX;

/// What [`put`] did on the open clipboard.
pub(crate) enum Put {
    /// `EmptyClipboard` failed: nothing was changed.
    NotEmptied,
    /// Every format was set.
    Set,
    /// The clipboard was emptied and a format could not be set; it was emptied again, so none of the item's
    /// formats stays (plan 1.4, "a take that emptied the clipboard and then failed").
    Emptied,
}

/// Empties the open clipboard and sets every prepared format, in order.
pub(crate) fn put(prepared: Prepared, fault: Option<&WriteFault>) -> Put {
    // SAFETY: the clipboard is open on this thread (the caller's state). With no fault, as in a normal build,
    // `EmptyClipboard` alone decides.
    if fault.is_some_and(|f| f.hit(EMPTY)) || unsafe { EmptyClipboard() }.is_err() {
        fault.inspect(|f| f.done());
        return Put::NotEmptied;
    }
    let mut formats = prepared.formats.into_iter().enumerate();
    for (at, (format, payload)) in formats.by_ref() {
        let failed = fault.is_some_and(|f| f.hit(at));
        if failed || !set(format, payload) {
            drop(formats);
            // SAFETY: the clipboard is still open on this thread.
            let _ = unsafe { EmptyClipboard() };
            fault.inspect(|f| f.done());
            return Put::Emptied;
        }
    }
    fault.inspect(|f| f.done());
    Put::Set
}

/// Sets one format; a payload the clipboard took is no longer freed here, one it refused is freed on drop.
fn set(format: u32, payload: Option<Payload>) -> bool {
    match payload {
        None => {
            // A delayed format: success returns no handle, so the error code tells success from failure.
            // SAFETY: the clipboard is open on this thread.
            unsafe {
                SetLastError(WIN32_ERROR(0));
                match SetClipboardData(format, None) {
                    Ok(_) => true,
                    Err(e) => e.code().is_ok(),
                }
            }
        }
        Some(Payload::Block(b)) => {
            // SAFETY: the clipboard is open on this thread; `b` is a movable global block this program owns.
            let ok = unsafe { SetClipboardData(format, Some(b.handle())) }.is_ok();
            if ok {
                b.given();
            }
            ok
        }
        Some(Payload::Bitmap(b)) => {
            // SAFETY: as above, for a bitmap this program owns and that no DC has selected.
            let ok = unsafe { SetClipboardData(format, Some(b.handle())) }.is_ok();
            if ok {
                b.given();
            }
            ok
        }
    }
}

/// Renders a delayed image: the item's pixel file, checked as the store checks it (REQ-243), made into a 32-bit
/// `CF_BITMAP` with `CreateBitmap` from the stored rows. `None` when the file is missing or damaged.
pub(crate) fn render(src: &RenderSource) -> Option<Bitmap> {
    let bytes = std::fs::read(&src.path).ok()?;
    let head = PixelHead::decode(BlobKind::Pixels, &bytes)?;
    if head.id != src.id || head.width != src.width || head.height != src.height || bytes.len() as u64 != head.file_len() {
        return None;
    }
    let rows = &bytes[PIXEL_HEAD_LEN..];
    if crc32(rows) != head.pixels {
        return None;
    }
    rows_bitmap(src.width, src.height, rows)
}

fn bitmap(image: &ImageBody) -> Option<Bitmap> {
    rows_bitmap(image.width(), image.height(), image.pixels())
}

/// A device-dependent 32-bit bitmap of top-down BGRA rows; its fourth byte is kept (design.md section 3).
fn rows_bitmap(width: u32, height: u32, rows: &[u8]) -> Option<Bitmap> {
    let (w, h) = (i32::try_from(width).ok()?, i32::try_from(height).ok()?);
    if rows.len() as u64 != ft_clip_core::model::metered(width, height) || w == 0 || h == 0 {
        return None;
    }
    // SAFETY: `rows` holds width × height 32-bit pixels, each row a multiple of 2 bytes as `CreateBitmap` needs.
    let hbm = unsafe { CreateBitmap(w, h, 1, 32, Some(rows.as_ptr().cast())) };
    (!hbm.is_invalid()).then_some(Bitmap(hbm))
}

/// Hands a rendered bitmap to the open clipboard, or to the system inside `WM_RENDERFORMAT`.
pub(crate) fn set_bitmap(b: Bitmap) -> bool {
    set(cf::BITMAP, Some(Payload::Bitmap(b)))
}
