//! What the headless tests do to the private station's clipboard: another program's writer, on a thread of its
//! own with a message-only window and a message loop (so the clipboard thread's `EmptyClipboard` can reach it),
//! and reads made on the calling thread. Every thread here joins the private desktop before its first window.

use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HBITMAP, HGDIOBJ,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, CountClipboardFormats, EmptyClipboard, EnumClipboardFormats, GetClipboardData, GetClipboardFormatNameW,
    GetClipboardOwner, GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, GetMessageW, PeekMessageW, PostThreadMessageW, HWND_MESSAGE, MSG, PM_NOREMOVE,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_QUIT,
};

use super::station;

pub mod cf {
    pub const TEXT: u32 = 1;
    pub const BITMAP: u32 = 2;
    pub const OEMTEXT: u32 = 7;
    pub const DIB: u32 = 8;
    pub const UNICODETEXT: u32 = 13;
    pub const HDROP: u32 = 15;
    pub const LOCALE: u32 = 16;
    pub const DIBV5: u32 = 17;
}

/// One format of a write.
#[derive(Clone, Debug)]
pub enum Fmt {
    /// `CF_UNICODETEXT` with a NUL after it.
    Text(String),
    /// `CF_UNICODETEXT` exactly as given (a lone surrogate, say), NUL added.
    Units(Vec<u16>),
    /// A registered format by name with its data.
    Named(String, Vec<u8>),
    /// A standard format by id with its data (a `CF_DIB` block, say).
    Raw(u32, Vec<u8>),
    /// `CF_BITMAP` from 32-bit rows, top-down, BGRA.
    Bitmap { width: u32, height: u32, rows: Vec<u8> },
    /// `CF_HDROP` with these paths.
    Files(Vec<String>),
    /// `CF_BITMAP` of this size whose pixels were never set.
    BlankBitmap { width: u32, height: u32 },
}

/// A `DROPFILES` block: offset 20, no point, not client, wide; the paths NUL-separated, a second NUL at the end.
pub fn drop_files(paths: &[String]) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(&20u32.to_le_bytes());
    b.extend_from_slice(&[0; 12]);
    b.extend_from_slice(&1u32.to_le_bytes());
    for p in paths {
        for u in p.encode_utf16().chain([0]) {
            b.extend_from_slice(&u.to_le_bytes());
        }
    }
    b.extend_from_slice(&[0, 0]);
    b
}

/// A `CF_DIB` block: a 40-byte header of `bpp` bits, bottom-up rows given top-down here, then the rows.
pub fn dib(width: u32, height: i32, bpp: u16, compression: u32, top_down_rows: &[u8]) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(&40u32.to_le_bytes());
    b.extend_from_slice(&(width as i32).to_le_bytes());
    b.extend_from_slice(&height.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&bpp.to_le_bytes());
    b.extend_from_slice(&compression.to_le_bytes());
    b.extend_from_slice(&(top_down_rows.len() as u32).to_le_bytes());
    b.extend_from_slice(&[0; 16]);
    let stride = top_down_rows.len() / height.unsigned_abs().max(1) as usize;
    if height > 0 && stride > 0 {
        for r in top_down_rows.chunks(stride).rev() {
            b.extend_from_slice(r);
        }
    } else {
        b.extend_from_slice(top_down_rows);
    }
    b
}

pub fn global(bytes: &[u8]) -> HANDLE {
    // SAFETY: a movable block filled while locked; handed to the clipboard by the caller.
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)).expect("a global block");
        let p = GlobalLock(h) as *mut u8;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        let _ = GlobalUnlock(h);
        HANDLE(h.0)
    }
}

pub fn register(name: &str) -> u32 {
    // SAFETY: a plain registration.
    unsafe { RegisterClipboardFormatW(&HSTRING::from(name)) }
}

pub fn seq() -> u32 {
    // SAFETY: a plain query.
    unsafe { GetClipboardSequenceNumber() }
}

/// Opens the clipboard for `hwnd`, retrying for up to two seconds. Between attempts, messages sent to this
/// thread's windows are handled: the program holding the clipboard may be emptying it, which sends this
/// thread's window, the previous owner, `WM_DESTROYCLIPBOARD` and waits for the answer.
pub fn open(hwnd: Option<HWND>) -> bool {
    let end = Instant::now() + Duration::from_secs(2);
    loop {
        // SAFETY: opened here, closed by the caller.
        if unsafe { OpenClipboard(hwnd) }.is_ok() {
            return true;
        }
        if Instant::now() > end {
            return false;
        }
        pump_sent();
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Handles the messages other threads sent to this thread's windows; posted ones stay queued.
pub fn pump_sent() {
    let mut msg = MSG::default();
    // SAFETY: a peek that removes nothing; sent messages are dispatched during it.
    let _ = unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE) };
}

/// Puts `formats` on the open clipboard after emptying it. The caller opened it with a window.
pub fn put_open(formats: &[Fmt]) -> bool {
    // SAFETY: the clipboard is open on this thread with a window; each handle is handed over or freed.
    unsafe {
        if EmptyClipboard().is_err() {
            return false;
        }
        for f in formats {
            let (id, h) = match f {
                Fmt::Text(s) => (cf::UNICODETEXT, global(&units_nul(s.encode_utf16()))),
                Fmt::Units(u) => (cf::UNICODETEXT, global(&units_nul(u.iter().copied()))),
                Fmt::Named(n, d) => (register(n), global(d)),
                Fmt::Raw(id, d) => (*id, global(d)),
                Fmt::Files(p) => (cf::HDROP, global(&drop_files(p))),
                Fmt::Bitmap { width, height, rows } => {
                    let b = CreateBitmap(*width as i32, *height as i32, 1, 32, Some(rows.as_ptr().cast()));
                    (cf::BITMAP, HANDLE(b.0))
                }
                Fmt::BlankBitmap { width, height } => {
                    let b = CreateBitmap(*width as i32, *height as i32, 1, 32, None);
                    (cf::BITMAP, HANDLE(b.0))
                }
            };
            if SetClipboardData(id, Some(h)).is_err() {
                if id == cf::BITMAP {
                    let _ = DeleteObject(HGDIOBJ(h.0));
                } else {
                    let _ = GlobalFree(Some(HGLOBAL(h.0)));
                }
                return false;
            }
        }
        true
    }
}

fn units_nul(units: impl Iterator<Item = u16>) -> Vec<u8> {
    units.chain([0]).flat_map(u16::to_le_bytes).collect()
}

enum Job {
    /// Formats, how long to keep the clipboard open after setting them, the reply.
    Put(Vec<Fmt>, u64, SyncSender<u32>),
    /// Formats, then the clipboard opened again at once with no window and held this long.
    PutThenHold(Vec<Fmt>, u64, SyncSender<u32>),
}

/// Another program's writer: a thread with a message-only window that owns what it writes.
pub struct Writer {
    thread_id: u32,
    tx: Sender<Job>,
    thread: Option<JoinHandle<()>>,
}

impl Writer {
    pub fn new() -> Writer {
        let (tx, rx) = mpsc::channel::<Job>();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("test-writer".into())
            .spawn(move || writer_loop(rx, ready_tx))
            .expect("the writer thread");
        let thread_id = ready_rx.recv().expect("the writer is ready");
        Writer { thread_id, tx, thread: Some(thread) }
    }

    /// Writes `formats` and returns the sequence number read right after the close.
    pub fn put(&self, formats: Vec<Fmt>) -> u32 {
        self.put_holding(formats, 0)
    }

    /// Writes `formats`, keeps the clipboard open `hold_ms` longer, then closes it.
    pub fn put_holding(&self, formats: Vec<Fmt>, hold_ms: u64) -> u32 {
        let (tx, rx) = mpsc::sync_channel(1);
        self.tx.send(Job::Put(formats, hold_ms, tx)).expect("the writer runs");
        // SAFETY: wakes the writer's message loop.
        unsafe { PostThreadMessageW(self.thread_id, WM_APP, WPARAM(0), LPARAM(0)) }.expect("wake the writer");
        let n = rx.recv_timeout(Duration::from_secs(10)).expect("the writer answers");
        assert_ne!(n, 0, "the writer could not write");
        n
    }

    /// Writes `formats`, closes, opens the clipboard again at once and holds it `hold_ms` (a program that keeps
    /// the clipboard busy right after its own write). Returns the write's number once the hold began.
    pub fn put_then_hold(&self, formats: Vec<Fmt>, hold_ms: u64) -> u32 {
        let (tx, rx) = mpsc::sync_channel(1);
        self.tx.send(Job::PutThenHold(formats, hold_ms, tx)).expect("the writer runs");
        // SAFETY: wakes the writer's message loop.
        unsafe { PostThreadMessageW(self.thread_id, WM_APP, WPARAM(0), LPARAM(0)) }.expect("wake the writer");
        let n = rx.recv_timeout(Duration::from_secs(10)).expect("the writer answers");
        assert_ne!(n, 0, "the writer could not write");
        n
    }

    pub fn text(&self, s: &str) -> u32 {
        self.put(vec![Fmt::Text(s.to_string())])
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        // SAFETY: ends the writer's message loop.
        let _ = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// A message-only window of a system class for the calling thread, which owns it.
pub fn window() -> HWND {
    // SAFETY: a message-only window of a system class; destroyed with its thread.
    unsafe {
        CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!(""), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None)
            .expect("a message-only window")
    }
}

/// Writes `formats` with the clipboard open for `hwnd` (opened and closed here); the number after the close.
pub fn put_with(hwnd: HWND, formats: &[Fmt]) -> Option<u32> {
    if !open(Some(hwnd)) {
        return None;
    }
    let ok = put_open(formats);
    // SAFETY: opened above.
    unsafe {
        let _ = CloseClipboard();
        ok.then(|| GetClipboardSequenceNumber())
    }
}

fn writer_loop(rx: Receiver<Job>, ready: SyncSender<u32>) {
    assert!(station::join_thread(), "the writer is on the private desktop");
    // SAFETY: a message-only window of a system class, owned and destroyed by this thread.
    unsafe {
        let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!(""), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None)
            .expect("the writer's window");
        let _ = ready.send(GetCurrentThreadId());
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.hwnd.is_invalid() && msg.message == WM_APP {
                while let Ok(job) = rx.try_recv() {
                    match job {
                        Job::Put(formats, hold, reply) => {
                            let n = if open(Some(hwnd)) {
                                let ok = put_open(&formats);
                                if hold > 0 {
                                    std::thread::sleep(Duration::from_millis(hold));
                                }
                                let _ = CloseClipboard();
                                let n = GetClipboardSequenceNumber();
                                if ok {
                                    n
                                } else {
                                    0
                                }
                            } else {
                                0
                            };
                            let _ = reply.send(n);
                        }
                        Job::PutThenHold(formats, hold, reply) => {
                            if !open(Some(hwnd)) {
                                let _ = reply.send(0);
                                continue;
                            }
                            let ok = put_open(&formats);
                            let _ = CloseClipboard();
                            let n = GetClipboardSequenceNumber();
                            let held = OpenClipboard(None).is_ok();
                            let _ = reply.send(if ok && held { n } else { 0 });
                            if held {
                                std::thread::sleep(Duration::from_millis(hold));
                                let _ = CloseClipboard();
                            }
                        }
                    }
                }
            } else {
                DispatchMessageW(&msg);
            }
        }
        let _ = DestroyWindow(hwnd);
    }
}

/// Holds the clipboard open from another thread for `ms`; returns once it is open.
pub fn hold(ms: u64) -> JoinHandle<()> {
    let (tx, rx) = mpsc::sync_channel(1);
    let t = std::thread::spawn(move || {
        assert!(station::join_thread());
        assert!(open(None), "the holder opens the clipboard");
        let _ = tx.send(());
        std::thread::sleep(Duration::from_millis(ms));
        // SAFETY: opened above.
        let _ = unsafe { CloseClipboard() };
    });
    rx.recv().expect("the holder opened");
    t
}

/// The clipboard held open by another thread until released.
pub struct Held {
    release: SyncSender<()>,
    thread: Option<JoinHandle<()>>,
}

impl Held {
    /// Closes the clipboard and returns once it is closed.
    pub fn release(mut self) {
        let _ = self.release.send(());
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let _ = self.release.send(());
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Opens the clipboard on another thread and keeps it open until [`Held::release`].
pub fn hold_open() -> Held {
    let (opened_tx, opened_rx) = mpsc::sync_channel(1);
    let (release, release_rx) = mpsc::sync_channel::<()>(1);
    let thread = std::thread::spawn(move || {
        assert!(station::join_thread());
        assert!(open(None), "the holder opens the clipboard");
        let _ = opened_tx.send(());
        let _ = release_rx.recv();
        // SAFETY: opened above.
        let _ = unsafe { CloseClipboard() };
    });
    opened_rx.recv().expect("the holder opened");
    Held { release, thread: Some(thread) }
}

/// Reads with the clipboard open on the calling thread, with no window.
pub fn reading<R>(f: impl FnOnce() -> R) -> R {
    assert!(open(None), "the test opens the clipboard to read it");
    let r = f();
    // SAFETY: opened above.
    let _ = unsafe { CloseClipboard() };
    r
}

/// The formats on the clipboard, in enumeration order. Call inside [`reading`].
pub fn formats() -> Vec<u32> {
    let mut out = Vec::new();
    let mut f = 0;
    loop {
        // SAFETY: the clipboard is open (the caller's guarantee).
        f = unsafe { EnumClipboardFormats(f) };
        if f == 0 {
            return out;
        }
        out.push(f);
    }
}

/// A registered format's name; `None` for a standard one.
pub fn name_of(f: u32) -> Option<String> {
    let mut buf = [0u16; 256];
    // SAFETY: the buffer and its length go together.
    let n = unsafe { GetClipboardFormatNameW(f, &mut buf) };
    (n > 0).then(|| String::from_utf16_lossy(&buf[..n as usize]))
}

pub fn count() -> i32 {
    // SAFETY: a plain query.
    unsafe { CountClipboardFormats() }
}

pub fn owner() -> isize {
    // SAFETY: a plain query.
    unsafe { GetClipboardOwner() }.map(|h| h.0 as isize).unwrap_or(0)
}

/// A global format's bytes. Call inside [`reading`].
pub fn data(f: u32) -> Option<Vec<u8>> {
    // SAFETY: the clipboard is open; the block is locked only while copied.
    unsafe {
        let h = GetClipboardData(f).ok()?;
        let g = HGLOBAL(h.0);
        let len = GlobalSize(g);
        let p = GlobalLock(g) as *const u8;
        if p.is_null() {
            return None;
        }
        let v = std::slice::from_raw_parts(p, len).to_vec();
        let _ = GlobalUnlock(g);
        Some(v)
    }
}

/// `CF_UNICODETEXT` up to its NUL. Call inside [`reading`].
pub fn text() -> Option<String> {
    let b = data(cf::UNICODETEXT)?;
    let u: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&u| u != 0).collect();
    Some(String::from_utf16_lossy(&u))
}

/// The paths of `CF_HDROP`. Call inside [`reading`].
pub fn paths() -> Option<Vec<String>> {
    let b = data(cf::HDROP)?;
    let off = u32::from_le_bytes(b[0..4].try_into().unwrap()) as usize;
    let u: Vec<u16> = b[off..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    Some(u.split(|&x| x == 0).take_while(|s| !s.is_empty()).map(String::from_utf16_lossy).collect())
}

/// `CF_BITMAP` as width, height and 32-bit top-down rows (BGRA, the alpha byte as the bitmap holds it). Call
/// inside [`reading`]; a delayed bitmap is rendered by its owner first.
pub fn bitmap() -> Option<(u32, u32, Vec<u8>)> {
    // SAFETY: the clipboard is open; the bitmap stays the clipboard's; the DC is made and freed here.
    unsafe {
        let h = GetClipboardData(cf::BITMAP).ok()?;
        let hb = HBITMAP(h.0);
        let mut bm = BITMAP::default();
        if GetObjectW(HGDIOBJ(hb.0), size_of::<BITMAP>() as i32, Some((&mut bm as *mut BITMAP).cast())) == 0 {
            return None;
        }
        let (w, hgt) = (bm.bmWidth as u32, bm.bmHeight as u32);
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(hgt as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut rows = vec![0u8; (w * hgt * 4) as usize];
        let dc = CreateCompatibleDC(None);
        let n = GetDIBits(dc, hb, 0, hgt, Some(rows.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
        let _ = DeleteDC(dc);
        (n as u32 == hgt).then_some((w, hgt, rows))
    }
}

/// A `CF_DIB` or `CF_DIBV5` block as width, height and top-down rows of its declared depth. Call inside
/// [`reading`].
pub fn dib_rows(f: u32) -> Option<(u32, u32, u16, Vec<u8>)> {
    let b = data(f)?;
    let size = u32::from_le_bytes(b[0..4].try_into().unwrap()) as usize;
    let w = i32::from_le_bytes(b[4..8].try_into().unwrap()) as u32;
    let h = i32::from_le_bytes(b[8..12].try_into().unwrap());
    let bpp = u16::from_le_bytes(b[14..16].try_into().unwrap());
    let compression = u32::from_le_bytes(b[16..20].try_into().unwrap());
    let stride = (w as usize * bpp as usize).div_ceil(32) * 4;
    let n = h.unsigned_abs() as usize;
    // Three masks follow a 40-byte header with bit fields; the system also puts them after the V5 header of a
    // `CF_DIBV5` it makes, which the block's length shows.
    let masks = if compression == 3 && (size == 40 || b.len() >= size + 12 + stride * n) { 12 } else { 0 };
    let start = size + masks;
    let body = b.get(start..start + stride * n)?;
    let mut rows = Vec::with_capacity(stride * n);
    if h > 0 {
        for r in body.chunks(stride).rev() {
            rows.extend_from_slice(r);
        }
    } else {
        rows.extend_from_slice(body);
    }
    Some((w, n as u32, bpp, rows))
}

/// Empties the clipboard with no owner: a program clearing it.
pub fn empty() -> u32 {
    reading(|| {
        // SAFETY: the clipboard is open on this thread.
        let _ = unsafe { EmptyClipboard() };
    });
    seq()
}
