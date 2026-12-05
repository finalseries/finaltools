//! One read of the system clipboard while the clipboard thread holds it open: stages ② to ④ of REQ-214 and the
//! copy of the chosen content, nothing else (plan 1.3, "the capture decision", and 1.4, "not holding the
//! clipboard"). No file is touched, nothing is hashed, no other thread is called while it is open.
//!
//! Formats read (plan 1.4): the file-drop list, Unicode text up to its terminator, and a standard bitmap. Of the
//! three standard bitmap formats the one listed first is read, which is the one the source put: the system lists
//! the formats it synthesises at the close after those a program put. A `CF_DIB` or `CF_DIBV5` is decoded by
//! the pure reader ([`ft_clip_core::dib`]); a layout that reader does not decode, and a `CF_BITMAP`, are read
//! through the bitmap handle with `GetDIBits`.

use ft_clip_core::capture::{classify, sensitive, shape_amount, within_limit, Clipboard, Shape, Skip};
use ft_clip_core::content::{Alpha, Content, FilePath, FilesBody, ImageBody, PathKind, TextBody, TextShape};
use ft_clip_core::dib::{self, DibError};
use ft_clip_core::model::{metered, Kind, SourceId};
use ft_clip_core::settings::ClipSettings;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, GetDIBits, GetObjectW, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HGDIOBJ,
};
use windows::Win32::System::DataExchange::{EnumClipboardFormats, GetClipboardData, GetClipboardFormatNameW};
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use super::global::Locked;

/// The standard clipboard formats this crate reads or writes, by their documented numbers.
pub(crate) mod cf {
    pub(crate) const BITMAP: u32 = 2;
    pub(crate) const DIB: u32 = 8;
    pub(crate) const UNICODETEXT: u32 = 13;
    pub(crate) const HDROP: u32 = 15;
    pub(crate) const DIBV5: u32 = 17;
}

/// The registered format the shell reads a file list's drop effect from (REQ-281: a take always says "copy").
pub(crate) const PREFERRED_DROP_EFFECT: &str = "Preferred DropEffect";

/// What one read decided.
pub(crate) enum ReadResult {
    /// Not collected at ② to ④, or not readable (REQ-204).
    Skipped(Skip),
    /// A bitmap of a kind the spec leaves open; see [`unsettled_bitmap`].
    Unsettled,
    /// Admitted past ② to ④ and copied out.
    Captured(Captured),
}

/// The content of one copy, copied out of the clipboard, with what tells its source. Made only by [`capture`]
/// after the sensitive-format check let the copy through, and for a write this program made at the user's
/// request (REQ-209), so nothing an exclusion format marks can reach the engine (REQ-210, plan 1.3).
pub(crate) struct Captured {
    pub(crate) content: Content,
    pub(crate) origin: Origin,
}

/// Where a captured copy came from.
pub(crate) enum Origin {
    /// Another program; the process of the window in the foreground when the update was handled (REQ-202).
    Foreground(Option<u32>),
    /// FinalTools itself, at the user's request (REQ-209).
    FinalTools,
}

impl Captured {
    pub(crate) fn for_user(content: Content) -> Captured {
        Captured { content, origin: Origin::FinalTools }
    }
}

/// **Placeholder for a case the core's bitmap reader does not decode yet.** A V4 or V5 header that gives a
/// non-zero alpha mask under `BI_RGB` (REQ-221; [`DibError::AlphaUnsettled`] from the reader). Until the reader
/// returns such a picture with its alpha, the copy is routed here: it is not collected, the clipboard is not
/// changed, and nothing about its content is logged. This is the one place to remove when the reader does.
pub(crate) fn unsettled_bitmap(_case: DibError) -> ReadResult {
    ReadResult::Unsettled
}

/// Reads the open clipboard through stages ② to ④ (REQ-214) and copies out the chosen content. Stage ① is the
/// caller's: with recording off the clipboard is never opened.
pub(crate) fn capture(settings: &ClipSettings) -> ReadResult {
    let live = Live::list();
    if sensitive(&live) {
        // Nothing past the format names and the four bytes of `CanIncludeInClipboardHistory` was read, and no
        // source is looked up (REQ-210, REQ-211; plan 1.3, layer 1).
        return ReadResult::Skipped(Skip::Sensitive);
    }
    let (shape, picture) = live.shape_and_picture();
    let kind = match classify(&shape) {
        Ok(k) => k,
        Err(skip) => return ReadResult::Skipped(skip),
    };
    if kind == Kind::Image {
        if let Picture::Unsettled(case) = picture {
            return unsettled_bitmap(case);
        }
    }
    if !within_limit(kind, shape_amount(&shape, kind), settings) {
        return ReadResult::Skipped(Skip::TooLarge);
    }
    let Some(content) = live.read_kind(kind, picture, settings.image_limit) else {
        return ReadResult::Skipped(Skip::Unreadable);
    };
    if !within_limit(kind, content.measure().amount(), settings) {
        return ReadResult::Skipped(Skip::TooLarge);
    }
    ReadResult::Captured(Captured { content, origin: Origin::Foreground(foreground_pid()) })
}

/// The process of the window in the foreground, if any.
fn foreground_pid() -> Option<u32> {
    // SAFETY: plain queries; a null window is checked before it is used.
    unsafe {
        let w = GetForegroundWindow();
        if w.is_invalid() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(w, Some(&mut pid));
        (pid != 0).then_some(pid)
    }
}

/// How the standard bitmap on the clipboard can be read.
#[derive(Clone, Copy)]
enum Picture {
    None,
    /// A `CF_DIB` or `CF_DIBV5` the pure reader decodes.
    Dib(u32, u32, u32),
    /// Through the `CF_BITMAP` handle: width and height.
    Handle(u32, u32),
    /// A standard bitmap whose width or height is 0: not a valid picture, so not a bitmap at all for the
    /// classification (REQ-217, REQ-240).
    ZeroSize,
    /// The case [`unsettled_bitmap`] stands for.
    Unsettled(DibError),
    /// Present but not readable.
    Unreadable,
}

/// The formats on the open clipboard.
struct Live {
    /// Every format in the clipboard's order, with the name of a registered one.
    formats: Vec<(u32, Option<String>)>,
}

impl Live {
    fn list() -> Live {
        let mut formats = Vec::new();
        let mut f = 0u32;
        loop {
            // SAFETY: the clipboard is open on this thread (the caller's state).
            f = unsafe { EnumClipboardFormats(f) };
            if f == 0 {
                break;
            }
            formats.push((f, registered_name(f)));
        }
        Live { formats }
    }

    fn present(&self, id: u32) -> bool {
        self.formats.iter().any(|(f, _)| *f == id)
    }

    /// The id of a registered format by name; names of registered formats do not depend on letter case.
    fn id_of(&self, name: &str) -> Option<u32> {
        self.formats.iter().find(|(_, n)| n.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(name))).map(|(f, _)| *f)
    }

    fn handle(&self, id: u32) -> Option<HANDLE> {
        if !self.present(id) {
            return None;
        }
        // SAFETY: the clipboard is open; the handle stays the clipboard's.
        unsafe { GetClipboardData(id) }.ok().filter(|h| !h.is_invalid())
    }

    fn shape_and_picture(&self) -> (Shape, Picture) {
        let picture = self.picture();
        let bitmap = match picture {
            // REQ-217: a bitmap of zero width or height does not count as a bitmap; whatever else the copy
            // holds is classified without it (text by REQ-218, else not collected by REQ-215).
            Picture::None | Picture::ZeroSize => None,
            Picture::Dib(_, w, h) | Picture::Handle(w, h) => Some((w, h)),
            // Present, so the classification sees a bitmap; its size is not used past the classification.
            Picture::Unsettled(_) | Picture::Unreadable => Some((0, 0)),
        };
        let text = self.handle(cf::UNICODETEXT).and_then(|h| {
            // SAFETY: a clipboard block while the clipboard is open.
            let l = unsafe { Locked::new(h) }?;
            Some(TextShape::of(l.units_to_nul()))
        });
        (Shape { file_paths: self.file_count(), bitmap, text }, picture)
    }

    fn file_count(&self) -> u32 {
        match self.handle(cf::HDROP) {
            // SAFETY: a file-drop block of the open clipboard; the count query writes nothing.
            Some(h) => unsafe { DragQueryFileW(HDROP(h.0), u32::MAX, None) },
            None => 0,
        }
    }

    fn picture(&self) -> Picture {
        let first = self.formats.iter().map(|(f, _)| *f).find(|f| [cf::DIBV5, cf::DIB, cf::BITMAP].contains(f));
        match first {
            None => Picture::None,
            Some(cf::BITMAP) => self.through_handle(),
            Some(format) => {
                let Some(h) = self.handle(format) else { return self.through_handle() };
                // SAFETY: a clipboard block while the clipboard is open.
                let Some(l) = (unsafe { Locked::new(h) }) else { return Picture::Unreadable };
                match dib::peek(l.bytes()) {
                    Ok(info) => Picture::Dib(format, info.width, info.height),
                    Err(DibError::Empty) => Picture::ZeroSize,
                    Err(e @ DibError::AlphaUnsettled) => Picture::Unsettled(e),
                    Err(DibError::Header(_) | DibError::Layout) => self.through_handle(),
                    Err(_) => Picture::Unreadable,
                }
            }
        }
    }

    fn through_handle(&self) -> Picture {
        let Some(h) = self.handle(cf::BITMAP) else { return Picture::Unreadable };
        let mut bm = BITMAP::default();
        // SAFETY: `bm` is a valid out buffer of the size given.
        let n = unsafe { GetObjectW(HGDIOBJ(h.0), size_of::<BITMAP>() as i32, Some(&mut bm as *mut BITMAP as *mut _)) };
        if n == 0 || bm.bmWidth < 0 {
            return Picture::Unreadable;
        }
        if bm.bmWidth == 0 || bm.bmHeight == 0 {
            return Picture::ZeroSize;
        }
        Picture::Handle(bm.bmWidth as u32, bm.bmHeight.unsigned_abs())
    }

    fn read_kind(&self, kind: Kind, picture: Picture, image_limit: u64) -> Option<Content> {
        match kind {
            Kind::Text => {
                let h = self.handle(cf::UNICODETEXT)?;
                // SAFETY: a clipboard block while the clipboard is open.
                let l = unsafe { Locked::new(h) }?;
                Some(Content::Text(TextBody::new(l.units_to_nul().to_vec())))
            }
            Kind::Files => self.paths().map(Content::Files),
            Kind::Image => match picture {
                Picture::Dib(format, _, _) => {
                    let h = self.handle(format)?;
                    // SAFETY: a clipboard block while the clipboard is open.
                    let l = unsafe { Locked::new(h) }?;
                    dib::read(l.bytes(), image_limit).ok().map(Content::Image)
                }
                Picture::Handle(w, h) if metered(w, h) <= image_limit => {
                    let hbm = self.handle(cf::BITMAP)?;
                    bitmap_pixels(HBITMAP(hbm.0), w, h).map(Content::Image)
                }
                _ => None,
            },
        }
    }

    /// Every path of the file list, in order; their kinds are found off this thread (plan 3: the existence
    /// check of a file list runs off the clipboard thread).
    fn paths(&self) -> Option<FilesBody> {
        let h = HDROP(self.handle(cf::HDROP)?.0);
        // SAFETY: a file-drop block of the open clipboard; each call writes into a buffer of the length it gives.
        unsafe {
            let count = DragQueryFileW(h, u32::MAX, None);
            let mut out = Vec::with_capacity(count as usize);
            for i in 0..count {
                let len = DragQueryFileW(h, i, None) as usize;
                let mut buf = vec![0u16; len + 1];
                let got = DragQueryFileW(h, i, Some(&mut buf)) as usize;
                out.push(FilePath { path: String::from_utf16_lossy(&buf[..got.min(len)]), kind: PathKind::Unknown });
            }
            Some(FilesBody::new(out))
        }
    }
}

impl Clipboard for Live {
    fn has(&self, name: &str) -> bool {
        self.id_of(name).is_some()
    }

    fn data(&self, name: &str) -> Option<Vec<u8>> {
        let h = self.handle(self.id_of(name)?)?;
        // SAFETY: a clipboard block while the clipboard is open.
        let l = unsafe { Locked::new(h) }?;
        Some(l.bytes().to_vec())
    }

    fn shape(&self) -> Shape {
        self.shape_and_picture().0
    }

    fn read(&self, kind: Kind) -> Option<Content> {
        let (_, picture) = self.shape_and_picture();
        self.read_kind(kind, picture, u64::MAX)
    }

    /// The source is looked up by the engine after the clipboard is closed.
    fn source(&self) -> SourceId {
        SourceId::UNKNOWN
    }
}

/// The name of a registered format (ids from 0xC000); `None` for the predefined ones.
fn registered_name(id: u32) -> Option<String> {
    if id < 0xC000 {
        return None;
    }
    let mut buf = [0u16; 256];
    // SAFETY: the buffer and its length are given together.
    let n = unsafe { GetClipboardFormatNameW(id, &mut buf) };
    (n > 0).then(|| String::from_utf16_lossy(&buf[..n as usize]))
}

/// A device-dependent bitmap's pixels as 32-bit top-down rows. Such a bitmap has no header that declares an
/// alpha channel, so the fourth byte is padding (REQ-221).
fn bitmap_pixels(hbm: HBITMAP, width: u32, height: u32) -> Option<ImageBody> {
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: i32::try_from(width).ok()?,
            biHeight: -i32::try_from(height).ok()?,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut px = vec![0u8; usize::try_from(metered(width, height)).ok()?];
    // SAFETY: a memory DC made and deleted here; `px` holds exactly the rows the header asks for, 32 bits each.
    let lines = unsafe {
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return None;
        }
        let lines = GetDIBits(dc, hbm, 0, height, Some(px.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
        let _ = DeleteDC(dc);
        lines
    };
    if lines <= 0 || lines as u32 != height {
        return None;
    }
    ImageBody::new(width, height, px, Alpha::Padding)
}
