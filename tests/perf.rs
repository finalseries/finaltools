//! Phase 4 measurements of PERF-01 to PERF-08. Not part of `cargo test`; run on purpose with
//!
//! ```text
//! cargo build --release --bin finaltools --target-dir target/measure
//! FT_MEASURE_LAUNCHER=target/measure/release/finaltools.exe FT_MEASURE_OUT=<file> \
//!     cargo test --release --features desktop-tests --test perf
//! ```
//!
//! The launcher measured is a release build without the test feature: it has no test switches and no state
//! file, so everything is read from outside the process: the window's visibility, the foreground and focus
//! windows, the screen's pixels, and the process's times and memory. Its data folder is temporary and holds the
//! 2,000 benchmark names as user items (files in a temporary folder) and the test hotkey; its other sources are
//! this machine's own, read only. Input goes only to windows of processes this run started (the kit's guard).
//!
//! It also scans this machine's real sources once, read only, with the launcher's own scanner and indexer, and
//! measures PERF-05 both on a lone watched folder and on the real sources with a watched folder in the user
//! desktop's place. `FT_MEASURE_ONLY=REAL` runs only that part; `FT_MEASURE_ONLY=PERF-04` stops after PERF-04.

#[path = "desktop/kit.rs"]
#[allow(dead_code)]
mod kit;

use std::fmt::Write as _;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use ft_launcher_core::catalog::SourceId;
use ft_launcher_core::persist::{encode_settings, encode_user_data, SETTINGS_FILE, USER_DATA_FILE};
use ft_launcher_core::settings::Settings;
use ft_launcher_core::user::UserData;
use ft_launcher_win::windows::Win32::Foundation::{FILETIME, HANDLE, HWND, RECT};
use ft_launcher_win::windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SelectObject, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, SRCCOPY,
};
use ft_launcher_win::windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
use ft_launcher_win::windows::Win32::System::Threading::GetProcessTimes;
use ft_launcher_win::windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_CONTROL, VK_ESCAPE, VK_F9, VK_MENU, VK_RETURN, VK_SHIFT};
use ft_launcher_win::windows::Win32::UI::WindowsAndMessaging::{GetGUIThreadInfo, GetWindowThreadProcessId, GUITHREADINFO};
use ft_launcher_win::util::Apartment;
use kit::*;

/// Samples per timing. `FT_MEASURE_QUICK` (a shakedown of this harness, never a measurement) takes 3 and a
/// 5-second idle window, and says so in the output.
/// A user item 25 characters long; PERF-08 types its first 20.
const LONG_NAME: &str = "微信网易云音乐记事本计算器腾讯会议银行客户端编辑器";

fn quick() -> bool {
    std::env::var_os("FT_MEASURE_QUICK").is_some()
}

// ------------------------------------------------------------------------------------------------ report

struct Out(String);

impl Out {
    fn line(&mut self, s: &str) {
        println!("{s}");
        self.0.push_str(s);
        self.0.push('\n');
        if let Ok(p) = std::env::var("FT_MEASURE_OUT") {
            let _ = std::fs::write(p, &self.0);
        }
    }

    /// p50, p95 (nearest rank) and maximum, then every value.
    fn series(&mut self, name: &str, unit: &str, values: &[f64]) {
        let mut v = values.to_vec();
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let rank = |p: f64| v[((p * v.len() as f64).ceil() as usize).clamp(1, v.len()) - 1];
        let raw = values.iter().map(|x| format!("{x:.2}")).collect::<Vec<_>>().join(" ");
        self.line(&format!("{name}: n={} p50={:.2}{unit} p95={:.2}{unit} max={:.2}{unit}", v.len(), rank(0.50), rank(0.95), v[v.len() - 1]));
        self.line(&format!("  raw ({unit}): {raw}"));
    }
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

// ------------------------------------------------------------------------------------------------ screen

/// Pixels of a screen rectangle, read from the screen device context, hashed with a masked rectangle left out
/// (the input box, whose caret blinks).
struct Screen {
    screen: HDC,
    mem: HDC,
    bmp: HBITMAP,
    w: i32,
    h: i32,
    buf: Vec<u8>,
}

impl Screen {
    fn new(w: i32, h: i32) -> Screen {
        // SAFETY: device contexts and a bitmap owned by this value, released in `drop`.
        unsafe {
            let screen = GetDC(None);
            let mem = CreateCompatibleDC(Some(screen));
            let bmp = CreateCompatibleBitmap(screen, w, h);
            SelectObject(mem, bmp.into());
            Screen { screen, mem, bmp, w, h, buf: vec![0; (w * h * 4) as usize] }
        }
    }

    /// Hash of `area` (screen coordinates, at most the size given to `new`) without `mask`.
    fn hash(&mut self, area: RECT, mask: RECT) -> u64 {
        let (w, h) = ((area.right - area.left).min(self.w), (area.bottom - area.top).min(self.h));
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: self.w,
                biHeight: -self.h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: copying from the screen into our bitmap and reading it into our buffer, sized for it.
        unsafe {
            let _ = BitBlt(self.mem, 0, 0, w, h, Some(self.screen), area.left, area.top, SRCCOPY);
            GetDIBits(self.mem, self.bmp, 0, self.h as u32, Some(self.buf.as_mut_ptr() as *mut _), &mut info, DIB_RGB_COLORS);
        }
        let mut x: u64 = 0xcbf2_9ce4_8422_2325 ^ ((w as u64) << 20) ^ h as u64;
        for row in 0..h {
            let sy = area.top + row;
            for col in 0..w {
                let sx = area.left + col;
                if sx >= mask.left && sx < mask.right && sy >= mask.top && sy < mask.bottom {
                    continue;
                }
                let i = ((row * self.w + col) * 4) as usize;
                let px = u32::from_le_bytes([self.buf[i], self.buf[i + 1], self.buf[i + 2], 0]);
                x ^= u64::from(px);
                x = x.wrapping_mul(0x0100_0000_01b3);
            }
        }
        x
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        // SAFETY: releasing what `new` made.
        unsafe {
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.mem);
            ReleaseDC(None, self.screen);
        }
    }
}

// ---------------------------------------------------------------------------------------------- launcher

/// The release launcher under measurement.
struct Measured {
    child: ChildGuard,
    hwnd: HWND,
    edit: HWND,
}

fn launcher_exe() -> PathBuf {
    let p = PathBuf::from(std::env::var("FT_MEASURE_LAUNCHER").expect("FT_MEASURE_LAUNCHER names the release launcher"));
    assert!(p.is_file(), "{}", p.display());
    p
}

fn start(exe: &Path, data: &Path) -> Measured {
    let child = ChildGuard::spawn(Command::new(exe).arg("--data-dir").arg(data));
    let title = ft_launcher_win::instance::window_title(data);
    let mut hwnd = HWND::default();
    assert!(
        wait_until(WAIT, || {
            hwnd = find(ft_launcher_win::instance::CLASS, &title).unwrap_or_default();
            !hwnd.is_invalid() && !edit_of(hwnd).is_invalid()
        }),
        "the launcher window"
    );
    Measured { child, hwnd, edit: edit_of(hwnd) }
}

impl Measured {
    fn handle(&self) -> HANDLE {
        HANDLE(self.child.0.as_raw_handle())
    }

    /// Shown, in front, and the input box has the keyboard focus.
    fn ready(&self) -> bool {
        if !is_shown(self.hwnd) || foreground() != self.hwnd {
            return false;
        }
        // SAFETY: plain queries.
        unsafe {
            let tid = GetWindowThreadProcessId(self.hwnd, None);
            let mut info = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
            GetGUIThreadInfo(tid, &mut info).is_ok() && info.hwndFocus == self.edit
        }
    }

    fn private_mb(&self) -> (f64, f64) {
        let mut c = PROCESS_MEMORY_COUNTERS_EX { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
        // SAFETY: the counters structure is ours and sized in `cb`.
        unsafe {
            GetProcessMemoryInfo(self.handle(), &mut c as *mut _ as *mut PROCESS_MEMORY_COUNTERS, c.cb).unwrap();
        }
        (c.PrivateUsage as f64 / 1_048_576.0, c.WorkingSetSize as f64 / 1_048_576.0)
    }

    /// Kernel plus user time so far.
    fn cpu(&self) -> Duration {
        let (mut a, mut b, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        // SAFETY: plain query into our structures.
        unsafe {
            GetProcessTimes(self.handle(), &mut a, &mut b, &mut k, &mut u).unwrap();
        }
        let t = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
        Duration::from_nanos((t(k) + t(u)) * 100)
    }

    fn text(&self) -> String {
        text_of(self.edit)
    }

    fn rect(&self) -> RECT {
        rect_of(self.hwnd)
    }

    fn mask(&self) -> RECT {
        rect_of(self.edit)
    }

    /// Summons with the test hotkey and waits until ready and painted.
    fn summon(&self) {
        front_editor_if_needed();
        hotkey();
        assert!(wait_until(WAIT, || self.ready()), "summoned");
        // Input kept from an open (the retention time) is cleared, so every sample starts empty.
        if !self.text().is_empty() {
            press(VK_ESCAPE);
            assert!(wait_until(WAIT, || self.text().is_empty() && self.ready()), "input cleared");
        }
        std::thread::sleep(Duration::from_millis(250));
    }

    /// Esc until hidden (the first clears a non-empty input).
    fn hide(&self) {
        for _ in 0..3 {
            if !is_shown(self.hwnd) {
                break;
            }
            press(VK_ESCAPE);
            wait_until(Duration::from_millis(500), || !is_shown(self.hwnd));
        }
        assert!(!is_shown(self.hwnd), "hidden");
    }

    fn quit(mut self) {
        close(self.hwnd);
        self.child.wait_for(Duration::from_secs(5));
    }
}

/// Frames taken after an action: when each was complete, whether the window was ready just before it, its
/// rectangle and its hash.
struct Frame {
    at: Duration,
    ready: bool,
    rect: RECT,
    hash: u64,
}

fn frames(m: &Measured, scr: &mut Screen, t0: Instant, for_: Duration) -> Vec<Frame> {
    let mut v = Vec::new();
    while t0.elapsed() < for_ {
        let ready = m.ready();
        let rect = m.rect();
        let hash = if is_shown(m.hwnd) { scr.hash(rect, m.mask()) } else { 0 };
        v.push(Frame { at: t0.elapsed(), ready, rect, hash });
    }
    v
}

/// The first frame equal to the last one, and ready when `need_ready`.
fn first_settled(v: &[Frame], need_ready: bool) -> Option<Duration> {
    let last = v.last()?;
    v.iter().find(|f| f.hash == last.hash && f.rect == last.rect && f.hash != 0 && (!need_ready || f.ready)).map(|f| f.at)
}

fn send(keys: &[(VIRTUAL_KEY, bool)]) {
    let v: Vec<_> = keys.iter().map(|(k, up)| key_input(*k, *up)).collect();
    send_keys(&v);
}

fn send_text(s: &str) {
    let v: Vec<_> = s.encode_utf16().flat_map(|u| [unicode_input(u, false), unicode_input(u, true)]).collect();
    send_keys(&v);
}

// -------------------------------------------------------------------------------------------------- main

fn main() {
    let samples: usize = if quick() { 3 } else { 32 };
    let (settle, idle) = if quick() { (Duration::from_secs(5), Duration::from_secs(5)) } else { (Duration::from_secs(60), Duration::from_secs(600)) };
    let _one = serial();
    let mut out = Out(String::new());
    let exe = launcher_exe();
    let root = Temp::new("perf");
    let data = root.dir("data");
    let bench = root.dir("bench");
    let target = root.dir("Apps").join("性能探针.exe");
    probe_copy(&target);

    // The data folder: the test hotkey and 2,000 benchmark names as user items.
    let settings = Settings { hotkey: HOTKEY, ..Settings::default() };
    std::fs::write(data.join(SETTINGS_FILE), encode_settings(&settings)).unwrap();
    let names = ft_launcher_core::bench::bench_names(2000);
    let mut user = UserData::default();
    for n in &names {
        let p = bench.join(n);
        std::fs::write(&p, b"").unwrap();
        user.add_user_item(&p.display().to_string(), false);
    }
    user.add_user_item(&target.display().to_string(), false);
    // PERF-08 types 20 characters that name one entry.
    let long = bench.join(LONG_NAME);
    std::fs::write(&long, b"").unwrap();
    user.add_user_item(&long.display().to_string(), false);
    std::fs::write(data.join(USER_DATA_FILE), encode_user_data(&user)).unwrap();
    if quick() {
        out.line("SHAKEDOWN ONLY (FT_MEASURE_QUICK): not a measurement");
    }
    out.line(&format!("launcher: {}", exe.display()));
    out.line(&format!("catalog: {} benchmark user items, 2 test user items, plus what this machine's own sources publish", names.len()));

    // This machine's real sources, read only, through the launcher's own scanner and indexer.
    let real_scan = real_sources(&mut out);
    if std::env::var("FT_MEASURE_ONLY").as_deref() == Ok("REAL") {
        perf05(&mut out, &root, &target, samples, true);
        out.line("done (real sources and PERF-05 only)");
        return;
    }

    let desk = Desk::new();

    // PERF-04: start to summoned and focused, warm starts. The hotkey is pressed once, as soon as the launcher's
    // log says it is registered; the time includes the log's own delay, so it is an upper bound.
    {
        let log = data.join("launcher.log");
        let mut times = Vec::new();
        let mut log_delay = Vec::new();
        for _ in 0..samples {
            desk.focus_editor();
            let before = std::fs::read_to_string(&log).map(|t| t.len()).unwrap_or(0);
            let t0 = Instant::now();
            let child = ChildGuard::spawn(Command::new(&exe).arg("--data-dir").arg(&data));
            let title = ft_launcher_win::instance::window_title(&data);
            let mut registered = None;
            while t0.elapsed() < Duration::from_secs(5) {
                let t = std::fs::read_to_string(&log).unwrap_or_default();
                if t.get(before..).is_some_and(|new| new.contains("registered: true")) {
                    registered = Some(t0.elapsed());
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            let registered = registered.expect("the log says the hotkey is registered");
            let h = find(ft_launcher_win::instance::CLASS, &title).expect("the launcher window");
            let m = Measured { child, hwnd: h, edit: edit_of(h) };
            send(&[(VK_CONTROL, false), (VK_MENU, false), (VK_SHIFT, false), (VK_F9, false)]);
            let mut at = None;
            while t0.elapsed() < Duration::from_secs(5) {
                if m.ready() {
                    at = Some(t0.elapsed());
                    break;
                }
            }
            send(&[(VK_F9, true), (VK_SHIFT, true), (VK_MENU, true), (VK_CONTROL, true)]);
            let at = at.expect("summoned after start");
            send_text("微");
            assert!(wait_until(WAIT, || m.text() == "微"), "typed after start");
            times.push(ms(at));
            log_delay.push(ms(registered));
            m.quit();
            std::thread::sleep(Duration::from_millis(500));
        }
        out.series("PERF-04 process start to the hotkey registered, as the log shows it", "ms", &log_delay);
        out.series("PERF-04 process start to summoned, in front and focused (the hotkey pressed once, right after the log line)", "ms", &times);
        if std::env::var("FT_MEASURE_ONLY").as_deref() == Ok("PERF-04") {
            out.line("done (PERF-04 only)");
            return;
        }
    }

    // The launcher measured from here on. It scans the same sources; a successful scan is not logged, so it
    // is given three times what the in-process scan of them took, plus 5 s.
    let m = start(&exe, &data);
    let log = data.join("launcher.log");
    std::thread::sleep(real_scan * 3 + Duration::from_secs(5));
    let scan_lines: Vec<String> = std::fs::read_to_string(&log).unwrap_or_default().lines().filter(|l| l.contains("scan of") || l.contains("caught panic")).map(String::from).collect();
    out.line(&format!("launcher log after {:.1} s: {} scan problem or panic lines", (real_scan * 3 + Duration::from_secs(5)).as_secs_f64(), scan_lines.len()));
    for l in &scan_lines {
        out.line(&format!("  log: {l}"));
    }
    let mut hidden_mem = Vec::new();
    let mut shown_mem = Vec::new();
    let (p, w) = m.private_mb();
    out.line(&format!("PERF-07 hidden, never shown: private {p:.1} MB, working set {w:.1} MB"));
    hidden_mem.push(p);

    // A first summon gives the window's place and size.
    m.summon();
    let shown_rect = m.rect();
    let (mon_w, mon_h) = (3840, 2160);
    let mut scr = Screen::new(mon_w, mon_h);
    out.line(&format!("window: {shown_rect:?}"));
    let t = Instant::now();
    for _ in 0..20 {
        scr.hash(shown_rect, m.mask());
    }
    out.line(&format!("one screen capture of the window: {:.2} ms", ms(t.elapsed()) / 20.0));
    m.hide();

    // PERF-01: hotkey key-down to shown, in front, focused, and the first frame equal to the final one.
    {
        let (mut ready_t, mut frame_t) = (Vec::new(), Vec::new());
        for _ in 0..samples {
            desk.focus_editor();
            std::thread::sleep(Duration::from_millis(200));
            send(&[(VK_CONTROL, false), (VK_MENU, false), (VK_SHIFT, false)]);
            std::thread::sleep(Duration::from_millis(30));
            let t0 = Instant::now();
            send(&[(VK_F9, false)]);
            let mut first_ready = None;
            while t0.elapsed() < Duration::from_millis(500) {
                if m.ready() {
                    first_ready = Some(t0.elapsed());
                    break;
                }
            }
            let v = frames(&m, &mut scr, t0, Duration::from_millis(450));
            send(&[(VK_F9, true), (VK_SHIFT, true), (VK_MENU, true), (VK_CONTROL, true)]);
            ready_t.push(ms(first_ready.expect("PERF-01 ready")));
            frame_t.push(ms(first_settled(&v, true).expect("PERF-01 frame")));
            shown_mem.push(m.private_mb().0);
            m.hide();
        }
        out.series("PERF-01 key-down to shown, in front, input focused", "ms", &ready_t);
        out.series("PERF-01 key-down to the first screen frame equal to the final one (input box masked)", "ms", &frame_t);
    }

    // PERF-02: one character typed into the empty input to the first frame equal to the final one.
    {
        // Committed characters: with the Chinese input method in Chinese mode, Latin letters go to composition.
        let chars: Vec<char> = "微网音记计腾银客编文图视下管浏播设系工助安输翻地天日0123456789".chars().collect();
        // Icons first, so the frames compare results, not icons arriving.
        for c in &chars {
            m.summon();
            send_text(&c.to_string());
            std::thread::sleep(Duration::from_millis(600));
            m.hide();
        }
        let mut times = Vec::new();
        for c in &chars {
            m.summon();
            let t0 = Instant::now();
            send_text(&c.to_string());
            let v = frames(&m, &mut scr, t0, Duration::from_millis(600));
            assert_eq!(m.text(), c.to_string(), "PERF-02: the character reached the input box");
            times.push(ms(first_settled(&v, false).expect("PERF-02 frame")));
            shown_mem.push(m.private_mb().0);
            m.hide();
        }
        out.series("PERF-02 character injected to the first frame equal to the final one", "ms", &times);
    }

    // PERF-08: 20 characters in one burst; all taken, the final view that of the whole input, and its time.
    {
        let q: String = LONG_NAME.chars().take(20).collect();
        out.line(&format!("PERF-08 query: {q:?}"));
        m.summon();
        for c in q.chars() {
            send_text(&c.to_string());
            std::thread::sleep(Duration::from_millis(60));
        }
        std::thread::sleep(Duration::from_millis(1000));
        assert_eq!(m.text(), q);
        let reference = (m.rect(), scr.hash(m.rect(), m.mask()));
        m.hide();
        let mut times = Vec::new();
        let mut wrong = 0;
        for _ in 0..samples {
            m.summon();
            send_text(&q);
            let t0 = Instant::now();
            let v = frames(&m, &mut scr, t0, Duration::from_millis(800));
            let all_taken = m.text() == q;
            let last = v.last().unwrap();
            if !all_taken || (last.rect, last.hash) != reference {
                wrong += 1;
            }
            match v.iter().find(|f| (f.rect, f.hash) == reference) {
                Some(f) => times.push(ms(f.at)),
                None => times.push(f64::INFINITY),
            }
            m.hide();
        }
        out.line(&format!("PERF-08 bursts with a character missing or a final view not that of the whole input: {wrong} of {samples}"));
        out.series("PERF-08 last character injected to the first frame equal to the whole input's view", "ms", &times);
    }

    // PERF-03: Enter on the highlighted item to the window hidden, and to the first changed frame.
    {
        let (mut vis_t, mut pix_t) = (Vec::new(), Vec::new());
        let mut opened = 0;
        for _ in 0..samples {
            m.summon();
            send_text("性能探针");
            std::thread::sleep(Duration::from_millis(500));
            let rect = m.rect();
            let mask = m.mask();
            let shown = scr.hash(rect, mask);
            let t0 = Instant::now();
            send(&[(VK_RETURN, false), (VK_RETURN, true)]);
            while is_shown(m.hwnd) && t0.elapsed() < Duration::from_secs(2) {}
            vis_t.push(ms(t0.elapsed()));
            while scr.hash(rect, mask) == shown && t0.elapsed() < Duration::from_secs(2) {}
            pix_t.push(ms(t0.elapsed()));
            let mut probe = HWND::default();
            if wait_until(Duration::from_secs(5), || {
                probe = windows_of("FtProbe", "ft-probe target").into_iter().find(|h| driven(*h)).unwrap_or_default();
                !probe.is_invalid()
            }) {
                opened += 1;
            }
            desk.focus_editor();
            for h in windows_of("FtProbe", "ft-probe target") {
                if driven(h) {
                    close(h);
                }
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        out.line(&format!("PERF-03 probe opened: {opened} of {samples}"));
        out.series("PERF-03 Enter key-down to the window not visible", "ms", &vis_t);
        out.series("PERF-03 Enter key-down to the first frame that differs from the shown window", "ms", &pix_t);
    }

    // PERF-07 summary of what was sampled while shown, and hidden after use.
    desk.focus_editor();
    std::thread::sleep(Duration::from_secs(5));
    let (p, w) = m.private_mb();
    out.line(&format!("PERF-07 hidden after use: private {p:.1} MB, working set {w:.1} MB"));
    hidden_mem.push(p);
    out.series("PERF-07 shown, private MB, sampled after each PERF-01 and PERF-02 sample", "MB", &shown_mem);

    // PERF-06: 600 s hidden with no input, starting 60 s after the last hide.
    let last_hide = Instant::now() - Duration::from_secs(5);
    while last_hide.elapsed() < settle {
        std::thread::sleep(Duration::from_millis(500));
    }
    let (c0, w0) = (m.cpu(), Instant::now());
    out.line("PERF-06 window started");
    std::thread::sleep(idle);
    let (c1, w1) = (m.cpu(), w0.elapsed());
    let busy = c1 - c0;
    out.line(&format!(
        "PERF-06: {:.3} s of processor time in {:.1} s = {:.4} % of one logical processor",
        busy.as_secs_f64(),
        w1.as_secs_f64(),
        busy.as_secs_f64() / w1.as_secs_f64() * 100.0
    ));
    let (p, w) = m.private_mb();
    out.line(&format!("PERF-07 hidden after the idle window: private {p:.1} MB, working set {w:.1} MB"));
    hidden_mem.push(p);
    let mut s = String::new();
    for x in &hidden_mem {
        let _ = write!(s, "{x:.1} ");
    }
    out.line(&format!("PERF-07 hidden samples (private MB): {s}"));
    m.quit();
    drop(desk);

    perf05(&mut out, &root, &target, samples, false);
    perf05(&mut out, &root, &target, samples, true);
    out.line("done");
}

/// Each real source scanned once by the launcher's scanner, then the launcher's indexer on all of them until
/// every source is scanned. Returns how long the indexer took. Nothing is written to any source.
fn real_sources(out: &mut Out) -> Duration {
    use ft_launcher_core::catalog::{ScanOutcome, SourceHealth, SOURCES};
    use ft_launcher_win::indexer::{FromIndexer, Scanner, SystemScanner};
    use ft_launcher_win::sources::SourceDirs;
    let _com = Apartment::enter();
    let scanner = SystemScanner(SourceDirs::system());
    for s in SOURCES {
        let t = Instant::now();
        let done = scanner.scan(s, false);
        let what = match &done.outcome {
            ScanOutcome::Ok(items) => format!("ok, {} items", items.len()),
            ScanOutcome::Partial { items, unreadable } => format!("partial, {} items, {} unreadable", items.len(), unreadable.len()),
            other => format!("{other:?}"),
        };
        out.line(&format!("real source {s:?}: {what} ({:.1} ms)", ms(t.elapsed())));
    }
    let t0 = Instant::now();
    let (ix, rx) = ft_launcher_win::indexer::spawn(SourceDirs::system(), 0, 0);
    let catalog = loop {
        match rx.recv_timeout(Duration::from_secs(60)) {
            Ok(FromIndexer::Catalog(c)) if c.all_scanned() => break c,
            Ok(_) => {}
            Err(e) => panic!("the real sources were not all scanned: {e:?}"),
        }
    };
    let took = t0.elapsed();
    drop(ix);
    out.line(&format!("real sources: every source scanned and the catalog published after {:.1} ms; {} entries", ms(took), catalog.entries.len()));
    for s in SOURCES {
        let n = catalog.entries.iter().filter(|e| e.source == Some(s)).count();
        let health = catalog.health.get(&s).copied().unwrap_or(SourceHealth::NeverScanned);
        out.line(&format!("  catalog entries from {s:?}: {n} ({health:?})"));
    }
    let disagree = catalog.entries.iter().filter(|e| e.launch_settings_disagree).count();
    out.line(&format!("  entries whose shortcuts disagree on arguments or start directory: {disagree} (built, shown and searchable; only their launch stops)"));
    let start_menu = catalog.entries.iter().filter(|e| matches!(e.source, Some(SourceId::StartMenuUser | SourceId::StartMenuCommon))).count();
    assert!(start_menu > 0, "the Start menu entries are in the catalog");
    took
}

/// PERF-05: the release indexer, from a shortcut created in a watched folder to a published catalog holding it.
/// With `real`, the other sources are this machine's own (read only) and the watched folder takes the user
/// desktop's place; otherwise the watched folder is the only source.
fn perf05(out: &mut Out, root: &Temp, target: &Path, samples: usize, real: bool) {
    use ft_launcher_core::catalog::CatalogSnapshot;
    use ft_launcher_win::indexer::FromIndexer;
    use ft_launcher_win::sources::{Folder, SourceDirs};
    let _com = Apartment::enter();
    let folder = root.dir(if real { "perf05-real" } else { "perf05-menu" });
    let dirs = if real {
        SourceDirs { desktop_user: Folder::Path(folder.clone()), ..SourceDirs::system() }
    } else {
        SourceDirs { start_menu_user: Folder::Path(folder.clone()), ..SourceDirs::none() }
    };
    let (ix, rx) = ft_launcher_win::indexer::spawn(dirs, 0, 0);
    let has = |c: &CatalogSnapshot, n: &str| c.entries.iter().any(|e| &*e.name.display == n);
    let first = loop {
        match rx.recv_timeout(Duration::from_secs(60)) {
            Ok(FromIndexer::Catalog(c)) if c.all_scanned() => break c,
            Ok(_) => {}
            Err(_) => panic!("first scan"),
        }
    };
    if real {
        let disagree = first.entries.iter().filter(|e| e.launch_settings_disagree).count();
        out.line(&format!("PERF-05 on the real sources: {} entries at the start, {disagree} of them with disagreeing shortcuts", first.entries.len()));
    }
    let mut times = Vec::new();
    for i in 0..samples {
        let name = format!("PerfFive {i}");
        std::thread::sleep(Duration::from_secs(2));
        while rx.try_recv().is_ok() {}
        let t0 = Instant::now();
        make_lnk(&folder.join(format!("{name}.lnk")), target, "", None);
        let mut at = None;
        while t0.elapsed() < Duration::from_secs(15) {
            if let Ok(FromIndexer::Catalog(c)) = rx.recv_timeout(Duration::from_millis(50)) {
                if has(&c, &name) {
                    at = Some(t0.elapsed());
                    break;
                }
            }
        }
        times.push(at.map_or(f64::INFINITY, ms));
    }
    drop(ix);
    if real {
        out.series("PERF-05 on this machine's real sources (read only) plus a watched temporary folder in the user desktop's place: shortcut created to a published catalog holding it (release indexer)", "ms", &times);
    } else {
        out.series("PERF-05 shortcut created in a watched folder to a published catalog holding it (release indexer)", "ms", &times);
    }
}
