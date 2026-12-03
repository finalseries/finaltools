//! Phase 1 spikes, window side: a probe window (stands in for a text editor and for a launched app) and a
//! bare launcher window. Driven by the `spike` example. Measurement code, not product code.
#![windows_subsystem = "windows"]

use std::cell::RefCell;
use std::fs::File;
use std::io::Write as _;
use std::time::Instant;

use ft_launcher_core::{bench, reading};
use windows::core::{w, Interface, BOOL, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::Ime::{ImmAssociateContext, HIMC};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_ACTIVATE_OTHER: u32 = WM_APP + 1;
const WM_LAUNCH_DONE: u32 = WM_APP + 2;
const WM_RELEASE_RT: u32 = WM_APP + 3;
const WM_REPORT_MEMORY: u32 = WM_APP + 4;
const HOTKEY_ID: i32 = 1;

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("probe") => probe(&args[2..]),
        Some("launcher") => launcher(&args[2..]),
        _ => {}
    }
}

fn qpc_ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

// ---------------------------------------------------------------------------------------------- probe

fn probe(args: &[String]) {
    let title = args.first().cloned().unwrap_or_else(|| "probe".into());
    let x: i32 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(120);
    let y: i32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(120);
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(probe_proc),
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap(),
            hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as isize as *mut _),
            lpszClassName: w!("FtSpikeProbe"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let t = HSTRING::from(title.as_str());
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST,
            w!("FtSpikeProbe"),
            &t,
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            x,
            y,
            460,
            180,
            None,
            None,
            Some(hinst),
            None,
        )
        .unwrap();
        let edit = CreateWindowExW(
            WS_EX_CLIENTEDGE,
            w!("EDIT"),
            w!(""),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            10,
            10,
            400,
            30,
            Some(hwnd),
            None,
            Some(hinst),
            None,
        )
        .unwrap();
        // The probe stands in for a plain text editor: no input method, so injected letters become text.
        ImmAssociateContext(edit, HIMC::default());
        let _ = SetFocus(Some(edit));
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn probe_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_SETFOCUS => {
                if let Ok(edit) = FindWindowExW(Some(hwnd), None, w!("EDIT"), PCWSTR::null()) {
                    let _ = SetFocus(Some(edit));
                }
                LRESULT(0)
            }
            WM_ACTIVATE_OTHER => {
                let ok = SetForegroundWindow(HWND(wp.0 as *mut _));
                LRESULT(ok.0 as isize)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

// ------------------------------------------------------------------------------------------- launcher

#[derive(Clone, Copy, PartialEq)]
enum Order {
    HideFirst,
    CloakFirst,
}

#[derive(Clone, Copy, PartialEq)]
enum Render {
    None,
    Software,
    Hardware,
}

struct Icon {
    w: u32,
    h: u32,
    bgra: Vec<u8>,
}

struct Launcher {
    hwnd: HWND,
    edit: HWND,
    prev: HWND,
    order: Order,
    render: Render,
    release_on_hide: bool,
    log: File,
    t0: Instant,
    launching: bool,
    seq: u32,
    target: String,
    d2d: Option<ID2D1Factory>,
    format: Option<IDWriteTextFormat>,
    rt: Option<ID2D1HwndRenderTarget>,
    bitmaps: Vec<ID2D1Bitmap>,
    rows: Vec<String>,
    icons: Vec<Icon>,
    // Kept alive for the memory measurement: the indexed benchmark catalog and the scanned real entries.
    _catalog: Vec<(String, Vec<Vec<&'static str>>)>,
    _real: Vec<(String, String)>,
}

thread_local! {
    static STATE: RefCell<Option<Launcher>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Launcher) -> R) -> Option<R> {
    STATE.with(|s| s.borrow_mut().as_mut().map(f))
}

fn log(l: &mut Launcher, line: &str) {
    let _ = writeln!(l.log, "{:.3} {line}", qpc_ms(l.t0));
    let _ = l.log.flush();
}

fn launcher(args: &[String]) {
    let mut order = Order::HideFirst;
    let mut render = Render::None;
    let mut scan_real = false;
    let mut bench_n = 0usize;
    let mut icon_n = 0usize;
    let mut release_on_hide = false;
    let mut log_path = String::from("spike-launcher.log");
    let mut target = String::from("probe");
    let mut no_ime = false;
    let mut vk: u32 = VK_F9.0 as u32;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--order" => order = if it.next().map(String::as_str) == Some("cloak") { Order::CloakFirst } else { Order::HideFirst },
            "--render" => {
                render = match it.next().map(String::as_str) {
                    Some("software") => Render::Software,
                    Some("hardware") => Render::Hardware,
                    _ => Render::None,
                }
            }
            "--scan-real" => scan_real = true,
            "--bench" => bench_n = it.next().and_then(|s| s.parse().ok()).unwrap_or(2000),
            "--icons" => icon_n = it.next().and_then(|s| s.parse().ok()).unwrap_or(256),
            "--release-on-hide" => release_on_hide = true,
            "--no-ime" => no_ime = true,
            "--target" => target = it.next().cloned().unwrap_or(target),
            "--log" => log_path = it.next().cloned().unwrap_or(log_path),
            "--vk" => vk = it.next().and_then(|s| u32::from_str_radix(s.trim_start_matches("0x"), 16).ok()).unwrap_or(vk),
            _ => {}
        }
    }
    let t0 = Instant::now();
    let log_file = File::create(&log_path).unwrap();
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(launcher_proc),
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap(),
            hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as isize as *mut _),
            lpszClassName: w!("FtSpikeLauncher"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            w!("FtSpikeLauncher"),
            w!("starting"),
            WS_POPUP | WS_CLIPCHILDREN | WS_BORDER,
            0,
            0,
            640,
            408,
            None,
            None,
            Some(hinst),
            None,
        )
        .unwrap();
        let edit = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            w!(""),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            16,
            12,
            600,
            32,
            Some(hwnd),
            None,
            Some(hinst),
            None,
        )
        .unwrap();
        if no_ime {
            ImmAssociateContext(edit, HIMC::default());
        }
        let hotkey = RegisterHotKey(Some(hwnd), HOTKEY_ID, MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT, vk);

        let mut l = Launcher {
            hwnd,
            edit,
            prev: HWND::default(),
            order,
            render,
            release_on_hide,
            log: log_file,
            t0,
            launching: false,
            seq: 0,
            target,
            d2d: None,
            format: None,
            rt: None,
            bitmaps: Vec::new(),
            rows: Vec::new(),
            icons: Vec::new(),
            _catalog: Vec::new(),
            _real: Vec::new(),
        };
        log(&mut l, &format!("hotkey {}", if hotkey.is_ok() { "ok" } else { "FAILED" }));
        memory_line(&mut l, "start");

        if render != Render::None {
            l.d2d = Some(D2D1CreateFactory::<ID2D1Factory>(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).unwrap());
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap();
            l.format = Some(
                dw.CreateTextFormat(
                    w!("Segoe UI"),
                    None,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    15.0,
                    w!(""),
                )
                .unwrap(),
            );
            memory_line(&mut l, "d2d-factories");
        }

        if scan_real {
            let ts = Instant::now();
            let (real, icons) = scan_real_sources(icon_n);
            log(&mut l, &format!("scan-real entries {} icons {} ms {:.1}", real.len(), icons.len(), qpc_ms(ts)));
            l.rows = real.iter().take(8).map(|(n, _)| n.clone()).collect();
            l._real = real;
            l.icons = icons;
            memory_line(&mut l, "after-scan-real");
        }
        if bench_n > 0 {
            let ts = Instant::now();
            l._catalog = bench::bench_names(bench_n)
                .into_iter()
                .map(|n| {
                    let r = n.chars().map(reading::readings).collect();
                    (n, r)
                })
                .collect();
            if l.rows.is_empty() {
                l.rows = l._catalog.iter().take(8).map(|(n, _)| n.clone()).collect();
            }
            let n = l._catalog.len();
            log(&mut l, &format!("bench entries {n} ms {:.1}", qpc_ms(ts)));
            memory_line(&mut l, "after-bench");
        }
        if l.rows.is_empty() {
            l.rows = (0..8).map(|i| format!("Row {i}")).collect();
        }
        let _ = SetWindowTextW(hwnd, w!("ready"));
        log(&mut l, "ready");
        STATE.with(|s| *s.borrow_mut() = Some(l));

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message == WM_KEYDOWN {
                let h = handles();
                if msg.hwnd == h.edit && msg.wParam.0 == VK_RETURN.0 as usize {
                    on_enter(h);
                    continue;
                }
                if msg.hwnd == h.edit && msg.wParam.0 == VK_ESCAPE.0 as usize {
                    on_escape(h);
                    continue;
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn memory_line(l: &mut Launcher, label: &str) {
    let (private, ws) = memory();
    log(l, &format!("memory {label} private_kb {} ws_kb {}", private / 1024, ws / 1024));
}

fn memory() -> (usize, usize) {
    unsafe {
        let mut c = PROCESS_MEMORY_COUNTERS_EX::default();
        c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        let _ = GetProcessMemoryInfo(GetCurrentProcess(), &mut c as *mut _ as *mut PROCESS_MEMORY_COUNTERS, c.cb);
        (c.PrivateUsage, c.WorkingSetSize)
    }
}

/// Copies of what the OS calls need. The state is never borrowed across an OS call, because calls such as
/// `ShowWindow` and `SetForegroundWindow` send messages back into the window procedure.
#[derive(Clone, Copy)]
struct H {
    hwnd: HWND,
    edit: HWND,
    order: Order,
    release_on_hide: bool,
}

fn handles() -> H {
    with(|l| H { hwnd: l.hwnd, edit: l.edit, order: l.order, release_on_hide: l.release_on_hide }).unwrap()
}

fn note(line: String) {
    with(|l| log(l, &line));
}

unsafe fn summon(h: H) {
    unsafe {
        let ts = Instant::now();
        let prev = GetForegroundWindow();
        with(|l| l.prev = prev);
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let mut dx = 96u32;
        let mut dy = 96u32;
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let px = |dip: i32| (dip * dx as i32 + 48) / 96;
        let w = px(640).min(mi.rcWork.right - mi.rcWork.left);
        let hgt = px(56 + 8 * 44);
        let x = mi.rcWork.left + (mi.rcWork.right - mi.rcWork.left - w) / 2;
        let y = mi.rcWork.top + (mi.rcWork.bottom - mi.rcWork.top) / 5;
        let _ = SetWindowPos(h.hwnd, Some(HWND_TOPMOST), x, y, w, hgt, SWP_NOACTIVATE);
        let _ = SetWindowPos(h.edit, None, px(16), px(12), w - px(32), px(32), SWP_NOZORDER | SWP_NOACTIVATE);
        let _ = ShowWindow(h.hwnd, SW_SHOW);
        let fg = SetForegroundWindow(h.hwnd);
        let _ = SetFocus(Some(h.edit));
        let _ = UpdateWindow(h.hwnd);
        note(format!("summon handled ms {:.3} setfg {}", qpc_ms(ts), fg.as_bool()));
    }
}

unsafe fn hide(h: H, restore: bool) {
    unsafe {
        let prev = with(|l| l.prev).unwrap_or_default();
        if restore && !prev.is_invalid() {
            let _ = SetForegroundWindow(prev);
        }
        let _ = ShowWindow(h.hwnd, SW_HIDE);
        if h.release_on_hide {
            with(release_rt);
        }
    }
}

fn release_rt(l: &mut Launcher) {
    l.bitmaps.clear();
    l.rt = None;
}

unsafe fn on_escape(h: H) {
    unsafe {
        if GetWindowTextLengthW(h.edit) > 0 {
            let _ = SetWindowTextW(h.edit, w!(""));
        } else {
            hide(h, true);
        }
    }
}

unsafe fn on_enter(h: H) {
    unsafe {
        let (seq, target) = with(|l| {
            l.seq += 1;
            l.launching = true;
            (l.seq, l.target.clone())
        })
        .unwrap();
        let ts = Instant::now();
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        match h.order {
            Order::HideFirst => hide(h, false),
            Order::CloakFirst => {
                let on = BOOL(1);
                let _ = DwmSetWindowAttribute(h.hwnd, DWMWA_CLOAK, &on as *const _ as *const _, 4);
            }
        }
        note(format!("enter seq {seq} window-gone ms {:.3}", qpc_ms(ts)));
        let hwnd = h.hwnd.0 as usize;
        std::thread::spawn(move || {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            let ts = Instant::now();
            let ok = if let Some(aumid) = target.strip_prefix("packaged:") {
                let mgr: windows::core::Result<IApplicationActivationManager> =
                    CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER);
                mgr.and_then(|m| m.ActivateApplication(&HSTRING::from(aumid), PCWSTR::null(), AO_NONE)).is_ok()
            } else {
                let exe = HSTRING::from(std::env::current_exe().unwrap().as_os_str());
                let params = HSTRING::from(format!("probe target-{seq} 700 300"));
                let mut sei = SHELLEXECUTEINFOW {
                    cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
                    fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
                    lpVerb: w!("open"),
                    lpFile: PCWSTR(exe.as_ptr()),
                    lpParameters: PCWSTR(params.as_ptr()),
                    nShow: SW_SHOWNORMAL.0,
                    ..Default::default()
                };
                ShellExecuteExW(&mut sei).is_ok()
            };
            let us = (qpc_ms(ts) * 1000.0) as usize;
            let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_LAUNCH_DONE, WPARAM(ok as usize), LPARAM(us as isize));
        });
    }
}

unsafe extern "system" fn launcher_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_HOTKEY => {
                let h = handles();
                let launching = with(|l| l.launching).unwrap_or(false);
                if IsWindowVisible(h.hwnd).as_bool() && GetForegroundWindow() == h.hwnd && !launching {
                    hide(h, true);
                    note("toggle hide".into());
                } else {
                    summon(h);
                }
                LRESULT(0)
            }
            WM_ACTIVATE => {
                if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE {
                    let h = handles();
                    if IsWindowVisible(h.hwnd).as_bool() {
                        hide(h, false);
                        let launching = with(|l| l.launching).unwrap_or(false);
                        note(format!("deactivated hide launching {launching}"));
                    }
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_LAUNCH_DONE => {
                let h = handles();
                note(format!("launch-returned ok {} shell_ms {:.3}", wp.0, lp.0 as f64 / 1000.0));
                if h.order == Order::CloakFirst {
                    hide(h, false);
                    let off = BOOL(0);
                    let _ = DwmSetWindowAttribute(h.hwnd, DWMWA_CLOAK, &off as *const _ as *const _, 4);
                }
                with(|l| l.launching = false);
                LRESULT(0)
            }
            WM_RELEASE_RT => {
                with(release_rt);
                LRESULT(0)
            }
            WM_REPORT_MEMORY => {
                with(|l| {
                    let label = format!("report-{}", wp.0);
                    memory_line(l, &label)
                });
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                with(|l| paint(l));
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

unsafe fn paint(l: &mut Launcher) {
    unsafe {
        let Some(d2d) = l.d2d.clone() else { return };
        let ts = Instant::now();
        let dpi = GetDpiForWindow(l.hwnd) as f32;
        let mut rc = RECT::default();
        let _ = GetClientRect(l.hwnd, &mut rc);
        let size = D2D_SIZE_U { width: (rc.right - rc.left) as u32, height: (rc.bottom - rc.top) as u32 };
        let created = l.rt.is_none();
        if l.rt.is_none() {
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: if l.render == Render::Software {
                    D2D1_RENDER_TARGET_TYPE_SOFTWARE
                } else {
                    D2D1_RENDER_TARGET_TYPE_HARDWARE
                },
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: dpi,
                dpiY: dpi,
                ..Default::default()
            };
            let hprops = D2D1_HWND_RENDER_TARGET_PROPERTIES { hwnd: l.hwnd, pixelSize: size, presentOptions: D2D1_PRESENT_OPTIONS_NONE };
            l.rt = d2d.CreateHwndRenderTarget(&props, &hprops).ok();
            if let Some(rt) = &l.rt {
                for icon in l.icons.iter().take(8) {
                    let bp = D2D1_BITMAP_PROPERTIES {
                        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                        dpiX: 96.0,
                        dpiY: 96.0,
                    };
                    if let Ok(b) = rt.CreateBitmap(
                        D2D_SIZE_U { width: icon.w, height: icon.h },
                        Some(icon.bgra.as_ptr() as *const _),
                        icon.w * 4,
                        &bp,
                    ) {
                        l.bitmaps.push(b);
                    }
                }
            }
        }
        let Some(rt) = l.rt.clone() else { return };
        let _ = rt.Resize(&size);
        rt.SetDpi(dpi, dpi);
        rt.BeginDraw();
        rt.Clear(Some(&D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }));
        let brush = rt.CreateSolidColorBrush(&D2D1_COLOR_F { r: 0.1, g: 0.1, b: 0.1, a: 1.0 }, None).unwrap();
        let fmt = l.format.clone().unwrap();
        for (i, row) in l.rows.iter().enumerate().take(8) {
            let top = 56.0 + i as f32 * 44.0;
            if let Some(b) = l.bitmaps.get(i) {
                rt.DrawBitmap(
                    b,
                    Some(&D2D_RECT_F { left: 16.0, top: top + 6.0, right: 48.0, bottom: top + 38.0 }),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }
            let text: Vec<u16> = row.encode_utf16().collect();
            rt.DrawText(
                &text,
                &fmt,
                &D2D_RECT_F { left: 60.0, top: top + 10.0, right: 620.0, bottom: top + 40.0 },
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        let r = rt.EndDraw(None, None);
        let ms = qpc_ms(ts);
        log(l, &format!("paint ms {ms:.3} created_rt {created} ok {}", r.is_ok()));
    }
}

// -------------------------------------------------------------------------------------- real sources

/// Walks the four shortcut folders and the applications folder the way the product will, so the shell
/// components are loaded into the process, and extracts up to `icon_n` icons at 32 px.
fn scan_real_sources(icon_n: usize) -> (Vec<(String, String)>, Vec<Icon>) {
    let mut out = Vec::new();
    let mut icon_paths: Vec<IShellItem> = Vec::new();
    unsafe {
        let folders = [
            (&FOLDERID_Programs, true),
            (&FOLDERID_CommonPrograms, true),
            (&FOLDERID_Desktop, false),
            (&FOLDERID_PublicDesktop, false),
        ];
        for (id, recurse) in folders {
            if let Ok(p) = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) {
                let path = p.to_string().unwrap_or_default();
                CoTaskMemFree(Some(p.0 as *const _));
                let mut files = Vec::new();
                walk(std::path::Path::new(&path), recurse, &mut files);
                for f in files {
                    let fs = f.to_string_lossy().to_string();
                    let name = HSTRING::from(fs.as_str());
                    let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&name, None) else { continue };
                    let display = item
                        .GetDisplayName(SIGDN_NORMALDISPLAY)
                        .map(|s| {
                            let r = s.to_string().unwrap_or_default();
                            CoTaskMemFree(Some(s.0 as *const _));
                            r
                        })
                        .unwrap_or_default();
                    let target = if fs.to_ascii_lowercase().ends_with(".lnk") { resolve_lnk(&fs) } else { String::new() };
                    out.push((display, target));
                    if icon_paths.len() < icon_n {
                        icon_paths.push(item);
                    }
                }
            }
        }
        if let Ok(apps) = SHGetKnownFolderItem::<IShellItem>(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None) {
            if let Ok(en) = apps.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) {
                loop {
                    let mut items = [None];
                    let mut fetched = 0u32;
                    if en.Next(&mut items, Some(&mut fetched)).is_err() || fetched == 0 {
                        break;
                    }
                    let Some(item) = items[0].take() else { break };
                    let name = item.GetDisplayName(SIGDN_NORMALDISPLAY).map(|s| {
                        let r = s.to_string().unwrap_or_default();
                        CoTaskMemFree(Some(s.0 as *const _));
                        r
                    });
                    let parse = item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING).map(|s| {
                        let r = s.to_string().unwrap_or_default();
                        CoTaskMemFree(Some(s.0 as *const _));
                        r
                    });
                    out.push((name.unwrap_or_default(), parse.unwrap_or_default()));
                    if icon_paths.len() < icon_n {
                        icon_paths.push(item);
                    }
                }
            }
        }
    }
    let icons = icon_paths.iter().filter_map(|i| unsafe { icon_pixels(i, 32) }).collect();
    (out, icons)
}

fn walk(dir: &std::path::Path, recurse: bool, out: &mut Vec<std::path::PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if recurse {
                walk(&p, recurse, out);
            }
        } else if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
            let ext = ext.to_ascii_lowercase();
            if ext == "lnk" || ext == "url" {
                out.push(p);
            }
        }
    }
}

unsafe fn resolve_lnk(path: &str) -> String {
    unsafe {
        let Ok(link) = CoCreateInstance::<_, IShellLinkW>(&ShellLink, None, CLSCTX_INPROC_SERVER) else { return String::new() };
        let Ok(pf) = link.cast::<IPersistFile>() else { return String::new() };
        if pf.Load(&HSTRING::from(path), STGM_READ).is_err() {
            return String::new();
        }
        let mut buf = [0u16; 1024];
        let _ = link.GetPath(&mut buf, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32);
        let mut args = [0u16; 1024];
        let _ = link.GetArguments(&mut args);
        let mut wd = [0u16; 1024];
        let _ = link.GetWorkingDirectory(&mut wd);
        let s = |b: &[u16]| String::from_utf16_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]);
        format!("{}|{}|{}", s(&buf), s(&args), s(&wd))
    }
}

unsafe fn icon_pixels(item: &IShellItem, px: i32) -> Option<Icon> {
    unsafe {
        let f: IShellItemImageFactory = item.cast().ok()?;
        let hbm = f.GetImage(SIZE { cx: px, cy: px }, SIIGBF_ICONONLY | SIIGBF_RESIZETOFIT).ok()?;
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: px,
                biHeight: -px,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bgra = vec![0u8; (px * px * 4) as usize];
        let hdc = GetDC(None);
        let lines = GetDIBits(hdc, hbm, 0, px as u32, Some(bgra.as_mut_ptr() as *mut _), &mut bmi, DIB_RGB_COLORS);
        ReleaseDC(None, hdc);
        let _ = DeleteObject(hbm.into());
        if lines == 0 {
            return None;
        }
        Some(Icon { w: px as u32, h: px as u32, bgra })
    }
}
