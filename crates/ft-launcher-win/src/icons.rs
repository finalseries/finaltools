//! Entry icons (REQ-25, WIN-11), extracted at the window's pixel size on a thread of their own. A failed
//! extraction is remembered as such and drawn as the placeholder.

use std::sync::mpsc::{channel, Receiver, Sender};

use ft_launcher_core::catalog::{Entry, EntryKey, LaunchTarget};
use windows::core::{Interface, HSTRING};
use windows::Win32::Foundation::{HWND, LPARAM, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, ReleaseDC, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows::Win32::UI::Shell::{IShellItem, IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_ICONONLY, SIIGBF_RESIZETOFIT};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::sources::app_parsing_name;
use crate::util::{guarded, Apartment};

pub struct IconRequest {
    pub key: EntryKey,
    pub source: String,
    pub px: u32,
}

pub struct IconReady {
    pub key: EntryKey,
    pub px: u32,
    /// Premultiplied BGRA, `px` x `px`; `None` when the system had no icon.
    pub pixels: Option<Vec<u8>>,
}

/// What the shell is asked for: the shortcut or file itself, or the packaged app's item.
pub fn source_of(entry: &Entry) -> String {
    match &entry.launch {
        LaunchTarget::Packaged { app_id } => app_parsing_name(app_id),
        LaunchTarget::ShellFile { file, .. } => file.clone(),
    }
}

/// Starts the icon thread. Every finished icon is sent back and announced with `msg` posted to `hwnd`.
pub fn spawn(hwnd: isize, msg: u32) -> (Sender<IconRequest>, Receiver<IconReady>) {
    let (req_tx, req_rx) = channel::<IconRequest>();
    let (done_tx, done_rx) = channel::<IconReady>();
    let _ = std::thread::Builder::new().name("icons".into()).spawn(move || {
        let _apartment = Apartment::enter();
        while let Ok(r) = req_rx.recv() {
            let pixels = guarded("icon extraction", || extract(&r.source, r.px)).flatten();
            if done_tx.send(IconReady { key: r.key, px: r.px, pixels }).is_err() {
                break;
            }
            // SAFETY: posting to a window of this process; a failure only loses the redraw hint.
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), msg, WPARAM(0), LPARAM(0));
            }
        }
    });
    (req_tx, done_rx)
}

fn extract(source: &str, px: u32) -> Option<Vec<u8>> {
    let side = i32::try_from(px).ok()?;
    // SAFETY: COM and GDI calls on objects created here; the bitmap is deleted and the DC released.
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(source), None).ok()?;
        let factory: IShellItemImageFactory = item.cast().ok()?;
        let hbm = factory.GetImage(SIZE { cx: side, cy: side }, SIIGBF_ICONONLY | SIIGBF_RESIZETOFIT).ok()?;
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: side,
                biHeight: -side,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bgra = vec![0u8; px as usize * px as usize * 4];
        let hdc = GetDC(None);
        let lines = GetDIBits(hdc, hbm, 0, px, Some(bgra.as_mut_ptr() as *mut _), &mut bmi, DIB_RGB_COLORS);
        ReleaseDC(None, hdc);
        let _ = DeleteObject(hbm.into());
        (lines != 0).then_some(bgra)
    }
}
