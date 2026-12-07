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
//! desktop's place. `FT_MEASURE_ONLY=REAL` runs only that part; `FT_MEASURE_ONLY=PERF-04` stops after PERF-04;
//! `FT_MEASURE_ONLY=PERF-204` runs only the PERF-204 loop (`FT_MEASURE_PERF204_SAMPLES` sets its samples), with
//! the launcher's clipboard trace and the desk editor's log switched on and every sample's record written to
//! `FT_MEASURE_PERF204_RECORDS` (default: the output file's name with `.records.txt` added).
//! `FT_MEASURE_RIVAL=<delay ms>,<hold ms>` adds a rival clipboard listener to that run (`ft-probe rival`).

#[path = "desktop/kit.rs"]
#[allow(dead_code)]
mod kit;

use std::collections::{BTreeMap, BTreeSet};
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
use ft_launcher_win::windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_F9, VK_MENU, VK_RETURN, VK_SHIFT};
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
    write_clip_settings(&data);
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

    // `FT_MEASURE_ONLY=PERF-204`: the PERF-204 loop alone, after the twelve texts are copied, for a close look
    // at the paste (best with a launcher built with the test feature, whose log carries the trace).
    if std::env::var("FT_MEASURE_ONLY").as_deref() == Ok("PERF-204") {
        // The diagnosis of a paste that does not arrive: the launcher's clipboard holds and paste surroundings
        // (a launcher built with the test feature) and the desk editor's keys, focus and pastes, in every
        // sample's record. Set before the editor and the launcher start, so both inherit them.
        let probe_log = data.join("probe.log");
        // Kept beside the output file when there is one: the data folder goes with the run.
        let records = std::env::var_os("FT_MEASURE_PERF204_RECORDS")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("FT_MEASURE_OUT").map(|o| PathBuf::from(format!("{}.records.txt", o.to_string_lossy()))))
            .unwrap_or_else(|| data.join("perf204-records.txt"));
        std::env::set_var("FT_TRACE_CLIPBOARD", "1");
        std::env::set_var("FT_PROBE_LOG", &probe_log);
        out.line(&format!("PERF-204 records: {}", records.display()));
        let desk = Desk::new();
        let _clip = kit::Clipboard::save();
        let m = start(&exe, &data);
        std::thread::sleep(Duration::from_secs(5));
        for t in &twelve_texts() {
            kit::copy_text(t);
        }
        std::thread::sleep(Duration::from_millis(500));
        // `FT_MEASURE_RIVAL=<delay ms>,<hold ms>`: a rival listener that holds the clipboard open for `hold` ms
        // starting `delay` ms after each change, as a program reading each copy does; started after the copies
        // above, so it meets only the takes. Its lines go to the editor's log, so into every record.
        let rival = std::env::var("FT_MEASURE_RIVAL").ok().map(|v| {
            let (delay, hold) = v.split_once(',').expect("FT_MEASURE_RIVAL is <delay ms>,<hold ms>");
            out.line(&format!("PERF-204 rival: opens {delay} ms after each change, holds {hold} ms"));
            let g = kit::ChildGuard::spawn(Command::new(env!("CARGO_BIN_EXE_ft-probe")).args(["rival", delay, hold]));
            std::thread::sleep(Duration::from_millis(500));
            g
        });
        let traces = Traces { probe_log: &probe_log, records: &records };
        perf204(&mut out, &m, &desk, samples, &data.join("launcher.log"), Some(traces));
        drop(rival);
        m.quit();
        drop(desk);
        out.line("done (PERF-204 only)");
        return;
    }

    // This machine's real sources, read only, through the launcher's own scanner and indexer.
    let real_scan = real_sources(&mut out);
    if std::env::var("FT_MEASURE_ONLY").as_deref() == Ok("REAL") {
        perf05(&mut out, &root, &target, samples, true);
        out.line("done (real sources and PERF-05 only)");
        return;
    }
    if std::env::var("FT_MEASURE_ONLY").as_deref() == Ok("MEMSTEPS") {
        let desk = Desk::new();
        if std::env::var_os("FT_MEASURE_PROBE_ONLY").is_none() {
            memory_steps(&mut out, &root, &settings, &user, real_scan, &exe, None);
        }
        if let Ok(probe) = std::env::var("FT_MEASURE_PROBE_LAUNCHER") {
            memory_steps(&mut out, &root, &settings, &user, real_scan, &exe, Some(PathBuf::from(probe)));
        }
        drop(desk);
        out.line("done (memory steps only)");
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
            // A person at the desk waits here, not inside the timed part.
            kit::quiet_desk();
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
            // The launcher writes the log line when it registers the hotkey and names its window a little later,
            // so the window is looked up inside the timed wait, not once here: a single lookup missed it on a
            // cold first start. The hotkey is still pressed right after the log line.
            send(&[(VK_CONTROL, false), (VK_MENU, false), (VK_SHIFT, false), (VK_F9, false)]);
            let mut m = Measured { child, hwnd: HWND::default(), edit: HWND::default() };
            let mut at = None;
            while t0.elapsed() < Duration::from_secs(5) {
                if m.hwnd.is_invalid() {
                    if let Some(h) = find(ft_launcher_win::instance::CLASS, &title) {
                        m.hwnd = h;
                        m.edit = edit_of(h);
                    }
                }
                if !m.hwnd.is_invalid() && m.ready() {
                    at = Some(t0.elapsed());
                    break;
                }
            }
            send(&[(VK_F9, true), (VK_SHIFT, true), (VK_MENU, true), (VK_CONTROL, true)]);
            assert!(!m.hwnd.is_invalid(), "the launcher window, named within 5 s of its start");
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

    // 02's history mode, on request (`FT_MEASURE_HISTORY`), measured as PERF-01 is: PERF-201 with twelve texts
    // in the history; then PERF-01 again, each sample right after a history view and its hide, which lets go of
    // the renderer's factory (plan 1.6), so the launcher's next frame is drawn cold. Phase 7 measures PERF-201 in
    // full; this is the check that the hide of 1.6 keeps it.
    if std::env::var_os("FT_MEASURE_HISTORY").is_some() {
        let saved = kit::clipboard_units();
        for t in &twelve_texts() {
            kit::copy_text(t);
        }
        std::thread::sleep(Duration::from_millis(500));
        let mut timed = |key: VIRTUAL_KEY, what: &str| {
            desk.focus_editor();
            std::thread::sleep(Duration::from_millis(200));
            send(&[(VK_CONTROL, false), (VK_MENU, false), (VK_SHIFT, false)]);
            std::thread::sleep(Duration::from_millis(30));
            let t0 = Instant::now();
            send(&[(key, false)]);
            let mut first_ready = None;
            while t0.elapsed() < Duration::from_millis(500) {
                if m.ready() {
                    first_ready = Some(t0.elapsed());
                    break;
                }
            }
            let v = frames(&m, &mut scr, t0, Duration::from_millis(450));
            send(&[(key, true), (VK_SHIFT, true), (VK_MENU, true), (VK_CONTROL, true)]);
            let r = (ms(first_ready.unwrap_or_else(|| panic!("{what} ready"))), ms(first_settled(&v, true).unwrap_or_else(|| panic!("{what} frame"))));
            m.hide();
            r
        };
        let (mut ready_t, mut frame_t) = (Vec::new(), Vec::new());
        for _ in 0..samples {
            let (r, f) = timed(VIRTUAL_KEY(kit::HISTORY_HOTKEY.virtual_key), "PERF-201");
            ready_t.push(r);
            frame_t.push(f);
        }
        out.series("PERF-201 key-down to the history shown, in front, input focused", "ms", &ready_t);
        out.series("PERF-201 key-down to the first screen frame equal to the final one (input box masked)", "ms", &frame_t);
        let (mut ready_t, mut frame_t) = (Vec::new(), Vec::new());
        for _ in 0..samples {
            front_editor_if_needed();
            kit::history_hotkey();
            assert!(wait_until(WAIT, || m.ready()), "the history shown");
            std::thread::sleep(Duration::from_millis(300));
            m.hide();
            std::thread::sleep(Duration::from_millis(300));
            let (r, f) = timed(VK_F9, "PERF-01 after a history view");
            ready_t.push(r);
            frame_t.push(f);
        }
        out.series("PERF-01 after a history view: key-down to shown, in front, input focused", "ms", &ready_t);
        out.series("PERF-01 after a history view: key-down to the first screen frame equal to the final one (input box masked)", "ms", &frame_t);
        perf204(&mut out, &m, &desk, samples, &data.join("launcher.log"), None);
        kit::set_clipboard_units(saved.as_deref());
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
            // A person at the desk waits here, not inside the timed part.
            kit::quiet_desk();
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
            // A person at the desk waits here, not inside the timed part.
            kit::quiet_desk();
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
    if std::env::var_os("FT_MEASURE_PROBE").is_some() {
        print_breakdown(&mut out, &probe_now(m.hwnd, &data));
    }
    hidden_mem.push(p);
    out.series("PERF-07 shown, private MB, sampled after each PERF-01 and PERF-02 sample", "MB", &shown_mem);

    // PERF-06: 600 s hidden with no input, starting 60 s after the last hide.
    let last_hide = Instant::now() - Duration::from_secs(5);
    while last_hide.elapsed() < settle {
        std::thread::sleep(Duration::from_millis(500));
    }
    let (c0, w0) = (m.cpu(), Instant::now());
    let wall0 = std::time::SystemTime::now();
    out.line("PERF-06 window started");
    // Where the processor time goes: the launcher's times are read once a second (from outside, so the reading
    // costs the launcher nothing), and each second in which they advanced is kept.
    let mut busy_seconds = Vec::new();
    let mut last = c0;
    while w0.elapsed() < idle {
        std::thread::sleep(Duration::from_secs(1).min(idle.saturating_sub(w0.elapsed())));
        let c = m.cpu();
        if c > last {
            busy_seconds.push((w0.elapsed(), c - last));
            last = c;
        }
    }
    let (c1, w1) = (m.cpu(), w0.elapsed());
    let busy = c1 - c0;
    out.line(&format!(
        "PERF-06: {:.3} s of processor time in {:.1} s = {:.4} % of one logical processor",
        busy.as_secs_f64(),
        w1.as_secs_f64(),
        busy.as_secs_f64() / w1.as_secs_f64() * 100.0
    ));
    let mut s = String::new();
    for (at, used) in &busy_seconds {
        let _ = write!(s, " {:.0}s:{:.1}ms", at.as_secs_f64(), used.as_secs_f64() * 1000.0);
    }
    out.line(&format!("PERF-06 seconds in which the launcher used processor time: {}:{s}", busy_seconds.len()));
    // The launcher's own log lines written in the window (scans, display and settings changes, notices).
    let from = wall0.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    let to = from + w1.as_secs_f64();
    let text = std::fs::read_to_string(data.join("launcher.log")).unwrap_or_default();
    let in_window: Vec<&str> = text
        .lines()
        .filter(|l| l.split(' ').next().and_then(|t| t.parse::<f64>().ok()).is_some_and(|t| (from..=to).contains(&t)))
        .collect();
    out.line(&format!("PERF-06 launcher log lines in the window: {}", in_window.len()));
    for l in in_window {
        let t = l.split(' ').next().and_then(|t| t.parse::<f64>().ok()).unwrap_or(from);
        out.line(&format!("  at {:.1}s:{}", t - from, &l[l.find(' ').unwrap_or(0)..]));
    }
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
    use ft_launcher_core::catalog::{RawTarget, ScanOutcome, SourceHealth, SOURCES};
    use ft_launcher_core::filter::keep_shortcut;
    use ft_launcher_core::pathkey::PathKey;
    use ft_launcher_win::indexer::{FromIndexer, Scanner, SystemScanner};
    use ft_launcher_win::sources::SourceDirs;
    let _com = Apartment::enter();
    let scanner = SystemScanner(SourceDirs::system());
    // (display name, target) to (source, arguments, start directory) per shortcut.
    type Shortcuts = BTreeMap<(String, String), Vec<(SourceId, String, String)>>;
    let mut shortcuts = Shortcuts::new();
    for s in SOURCES {
        let t = Instant::now();
        let done = scanner.scan(s, false);
        if let ScanOutcome::Ok(items) | ScanOutcome::Partial { items, .. } = &done.outcome {
            for it in items {
                if let RawTarget::File { path, arguments, working_dir } = &it.target {
                    if keep_shortcut(path, arguments) {
                        let key = (it.display_name.clone(), PathKey::from_windows_path(path).as_str().to_string());
                        let dir = PathKey::from_windows_path(working_dir).as_str().to_string();
                        shortcuts.entry(key).or_default().push((s, arguments.clone(), dir));
                    }
                }
            }
        }
        let what = match &done.outcome {
            ScanOutcome::Ok(items) => format!("ok, {} items", items.len()),
            ScanOutcome::Partial { items, unreadable } => format!("partial, {} items, {} unreadable", items.len(), unreadable.len()),
            other => format!("{other:?}"),
        };
        out.line(&format!("real source {s:?}: {what} ({:.1} ms)", ms(t.elapsed())));
    }
    // Shortcuts with one display name and target whose arguments or start directories differ anywhere, and those
    // that differ within the first source they appear in, where the shortcut file's path decides.
    let differ = |v: &[&(SourceId, String, String)]| v.iter().any(|x| (&x.1, &x.2) != (&v[0].1, &v[0].2));
    let mut anywhere = 0;
    let mut first_source = 0;
    for list in shortcuts.values() {
        let all: Vec<_> = list.iter().collect();
        let first = list.iter().map(|x| x.0).min().expect("a non-empty group");
        let in_first: Vec<_> = list.iter().filter(|x| x.0 == first).collect();
        anywhere += usize::from(differ(&all));
        first_source += usize::from(differ(&in_first));
    }
    out.line(&format!(
        "real sources, scanned once: {anywhere} names with one target whose shortcuts disagree on arguments or start directory; {} decided by the source order, {first_source} by the shortcut file path within one source",
        anywhere - first_source
    ));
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
        out.line(&format!("PERF-05 on the real sources: {} entries at the start", first.entries.len()));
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

/// One fresh launcher, its private bytes sampled after each single step. With `probe` (a release build with the
/// test feature, which answers `WM_MEMPROBE`), the probe build is the one run, and after each step it also
/// reports its heaps, regions, threads and modules from inside.
fn memory_steps(out: &mut Out, root: &Temp, settings: &Settings, user: &UserData, real_scan: Duration, plain: &Path, probe: Option<PathBuf>) {
    use ft_launcher_win::windows::Win32::UI::Input::KeyboardAndMouse::{VK_APPS, VK_SPACE};
    let exe = probe.clone().unwrap_or_else(|| plain.to_path_buf());
    let which = if probe.is_some() { "probe build" } else { "release build" };
    let data = root.dir(if probe.is_some() { "mem-probe" } else { "mem-plain" });
    std::fs::write(data.join(SETTINGS_FILE), encode_settings(settings)).unwrap();
    std::fs::write(data.join(USER_DATA_FILE), encode_user_data(user)).unwrap();
    write_clip_settings(&data);
    let m = start(&exe, &data);
    let mut steps: Vec<(String, f64, Option<Probe>)> = Vec::new();
    let mut sample = |name: &str, m: &Measured| {
        let private = m.private_mb().0;
        let report = probe.as_ref().map(|_| probe_now(m.hwnd, &data));
        steps.push((name.to_string(), private, report));
    };
    std::thread::sleep(real_scan * 3 + Duration::from_secs(5));
    sample("started and scanned", &m);
    m.summon();
    std::thread::sleep(Duration::from_millis(500));
    sample("first summon", &m);
    send_text("!");
    std::thread::sleep(Duration::from_millis(800));
    let ascii = m.text();
    sample(&format!("one ASCII character typed (input now {ascii:?})"), &m);
    press(VIRTUAL_KEY(0x57));
    press(VK_SPACE);
    std::thread::sleep(Duration::from_millis(800));
    let ime = m.text();
    sample(&format!("one character through the input method: W then Space (input now {ime:?})"), &m);
    press(VK_ESCAPE);
    assert!(wait_until(WAIT, || m.text().is_empty()), "input cleared");
    send_text("微");
    std::thread::sleep(Duration::from_millis(2500));
    sample("a result list with icons drawn (input 微)", &m);
    press(VK_APPS);
    std::thread::sleep(Duration::from_millis(600));
    let menus = windows_of_process("#32768", m.child.0.id()).len();
    press(VK_ESCAPE);
    std::thread::sleep(Duration::from_millis(600));
    assert!(is_shown(m.hwnd), "the launcher still shown after the menu closed");
    sample(&format!("the item menu opened and closed ({menus} menu window seen)"), &m);
    press(VK_ESCAPE);
    assert!(wait_until(WAIT, || m.text().is_empty()), "input cleared");
    send_text("性能探针");
    std::thread::sleep(Duration::from_millis(800));
    press(VK_RETURN);
    assert!(wait_until(WAIT, || !is_shown(m.hwnd)), "hidden by the launch");
    let opened = wait_until(Duration::from_secs(5), || !windows_of("FtProbe", "ft-probe target").is_empty());
    std::thread::sleep(Duration::from_millis(1500));
    for h in windows_of("FtProbe", "ft-probe target") {
        if driven(h) {
            close(h);
        }
    }
    sample(&format!("one launch (the probe program opened: {opened}; the launch hid the window)"), &m);
    m.summon();
    m.hide();
    std::thread::sleep(Duration::from_millis(1500));
    sample("hidden again (summoned and hidden with Esc)", &m);
    std::thread::sleep(Duration::from_millis(5000));
    sample("hidden again, 6.5 s after the hide", &m);
    // 02's history mode, on request (`FT_MEASURE_HISTORY`): twelve texts copied by this process, the history
    // summoned with the kit's history hotkey and hidden with Esc, then sampled while the rasteriser gives its
    // block back. The operator's clipboard text is saved first and put back after. With
    // `FT_MEASURE_HISTORY=picture` a 1920 × 1080 picture is copied after the texts: the newest row, highlighted at
    // the summon, so its thumbnail and its preview scaled to the pane are both drawn.
    if let Some(kind) = std::env::var_os("FT_MEASURE_HISTORY") {
        let picture = kind == "picture";
        let saved = kit::clipboard_units();
        let texts = twelve_texts();
        for t in &texts {
            kit::copy_text(t);
        }
        if picture {
            kit::copy_picture(1920, 1080, 11);
            std::thread::sleep(Duration::from_millis(1500));
        }
        std::thread::sleep(Duration::from_millis(500));
        sample(if picture { "history: twelve texts and a 1920 × 1080 picture copied" } else { "history: twelve texts copied" }, &m);
        front_editor_if_needed();
        kit::history_hotkey();
        assert!(wait_until(WAIT, || is_shown(m.hwnd)), "the history shown");
        std::thread::sleep(Duration::from_millis(if picture { 1500 } else { 800 }));
        sample(
            if picture {
                "history: shown, the picture highlighted, its thumbnail and its preview scaled to the pane"
            } else {
                "history: shown, nine rows and the preview of the long text"
            },
            &m,
        );
        press(VK_ESCAPE);
        assert!(wait_until(WAIT, || !is_shown(m.hwnd)), "the history hidden");
        let hidden = Instant::now();
        for at in [1500u64, 2500, 4500, 6500, 10500] {
            std::thread::sleep(Duration::from_millis(at).saturating_sub(hidden.elapsed()));
            sample(&format!("history: hidden, {:.1} s after the hide", at as f64 / 1000.0), &m);
        }
        // The launcher used again after the history (a result list with icons), then the history shown and
        // hidden three more times: the figure a person sees after both modes, and no growth with repeats.
        m.summon();
        std::thread::sleep(Duration::from_millis(500));
        send_text("微");
        std::thread::sleep(Duration::from_millis(2500));
        m.hide();
        std::thread::sleep(Duration::from_millis(6500));
        sample("history: then the launcher with a result list, hidden, 6.5 s after the hide", &m);
        for round in 1..=3 {
            front_editor_if_needed();
            kit::history_hotkey();
            assert!(wait_until(WAIT, || is_shown(m.hwnd)), "the history shown again");
            std::thread::sleep(Duration::from_millis(800));
            press(VK_ESCAPE);
            assert!(wait_until(WAIT, || !is_shown(m.hwnd)), "the history hidden again");
            std::thread::sleep(Duration::from_millis(6500));
            sample(&format!("history: shown and hidden again ({round} of 3), 6.5 s after the hide"), &m);
        }
        if picture {
            // Whether the picture's bytes stay with the clipboard's content: a text replaces it.
            kit::copy_text("a text after the picture");
            std::thread::sleep(Duration::from_millis(1500));
            sample("history: a text copied after the picture, 1.5 s later", &m);
        }
        if kind == "take" {
            // Phase 6c: a take of a text, of files and of a 1920 × 1080 picture, each sampled while hidden
            // after the take, as the steps above are after a view. The picture is put on the clipboard by this
            // program (the take) and then read from it here, as a program pasting it would.
            let _clip = kit::Clipboard::save();
            let take = |what: &str, downs: usize, read_picture: bool, record: &mut dyn FnMut(&str, &Measured)| {
                front_editor_if_needed();
                kit::history_hotkey();
                assert!(wait_until(WAIT, || is_shown(m.hwnd)), "the history shown for the take of {what}");
                std::thread::sleep(Duration::from_millis(800));
                for _ in 0..downs {
                    press(VK_DOWN);
                }
                std::thread::sleep(Duration::from_millis(300));
                press(VK_RETURN);
                assert!(wait_until(WAIT, || !is_shown(m.hwnd)), "hidden by the take of {what}");
                let hidden = Instant::now();
                if read_picture {
                    std::thread::sleep(Duration::from_millis(500));
                    let size = kit::clipboard_picture_size();
                    assert_eq!(size, Some((1920, 1080)), "the picture the take put on the clipboard");
                }
                for at in [1500u64, 2500, 4500, 6500] {
                    std::thread::sleep(Duration::from_millis(at).saturating_sub(hidden.elapsed()));
                    record(&format!("take: {what}, hidden, {:.1} s after the hide", at as f64 / 1000.0), &m);
                }
            };
            // The second-newest row, a one-line text.
            take("a text (pasted into the editor)", 1, false, &mut sample);
            let dir = root.dir("take-files");
            let files: Vec<String> = (1..=3)
                .map(|k| {
                    let p = dir.join(format!("file {k}.txt"));
                    std::fs::write(&p, b"a file").unwrap();
                    p.display().to_string()
                })
                .collect();
            kit::copy_files(&files.iter().map(String::as_str).collect::<Vec<_>>());
            kit::copy_text("a text after the files");
            std::thread::sleep(Duration::from_millis(1500));
            take("three files", 1, false, &mut sample);
            kit::copy_picture(1920, 1080, 13);
            std::thread::sleep(Duration::from_millis(1500));
            kit::copy_text("a text after the picture of the take");
            std::thread::sleep(Duration::from_millis(1500));
            take("a 1920 × 1080 picture (read back from the clipboard)", 1, true, &mut sample);
            // A text replaces the picture on the clipboard.
            kit::copy_text("a text after the taken picture");
            std::thread::sleep(Duration::from_millis(1500));
            sample("take: a text copied after the taken picture, 1.5 s later", &m);
        }
        kit::set_clipboard_units(saved.as_deref());
    }
    m.quit();

    out.line(&format!("MEMSTEPS {which}: {}", exe.display()));
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut prev = 0.0;
    for (i, (name, private, report)) in steps.iter().enumerate() {
        out.line(&format!("  step {} {name}: private {private:.2} MB ({:+.2})", i + 1, private - prev));
        prev = *private;
        if let Some(r) = report {
            out.line(&format!(
                "    inside: private {:.2} MB; heaps committed {:.2} MB (default heap {:.2} MB committed, {:.2} MB busy; {} heaps); stacks {:.2} MB in {} threads; other private {:.2} MB; images {:.2} MB; total {:.2} MB",
                mb(r.private),
                mb(r.heaps.iter().map(|h| h.committed).sum()),
                mb(r.heaps.iter().filter(|h| h.default).map(|h| h.committed).sum()),
                mb(r.heaps.iter().filter(|h| h.default).map(|h| h.busy).sum()),
                r.heaps.len(),
                mb(r.stacks.iter().sum()),
                r.threads,
                mb(r.other.iter().map(|o| o.1).sum()),
                mb(r.images.iter().map(|i| i.0).sum()),
                mb(r.total())
            ));
            let new: Vec<&String> = r.modules.iter().filter(|m| !seen.contains(*m)).collect();
            if i > 0 {
                let charged: BTreeMap<&str, usize> = r.images.iter().map(|(b, n)| (n.as_str(), *b)).collect();
                for n in &new {
                    out.line(&format!("    loaded: {} ({:.1} KB charged)", base_name(n), charged.get(n.as_str()).copied().unwrap_or(0) as f64 / 1024.0));
                }
            } else {
                out.line(&format!("    {} modules loaded", new.len()));
            }
            seen.extend(r.modules.iter().cloned());
        }
    }
    if let Some((_, _, Some(r))) = steps.last() {
        out.line("  held when hidden after use:");
        print_breakdown(out, r);
    }
}

/// PERF-204 with the twelve texts in the history: Enter on a highlighted one-line text (at most 2,000 characters)
/// to the history window not visible, and to the whole text in the desk's editor, a standard edit box that takes
/// a paste at once. The editor is emptied and in front before each sample; the row is the second-newest one-line
/// text, so each take writes content the clipboard does not hold yet.
///
/// On a miss it records what the editor holds, the foreground window, and the launcher's log lines of that
/// take: with a launcher built with the test feature they include the trace (the take's answer, the hide, the
/// foreground given back and what became of the paste). At the end it counts what became of every paste.
/// With `traces` (the PERF-204-only run), every sample's record goes to a file: its outcome and times, and the
/// launcher's and the desk editor's lines from the editor's emptying to the next sample.
fn perf204(out: &mut Out, m: &Measured, desk: &Desk, samples: usize, log: &Path, traces: Option<Traces>) {
    // `FT_MEASURE_PERF204_SAMPLES` sets the number of samples of this one, for a closer look at it.
    let samples = std::env::var("FT_MEASURE_PERF204_SAMPLES").ok().and_then(|v| v.parse().ok()).unwrap_or(samples);
    let _clip = kit::Clipboard::save();
    // Newest first, as the history lists them.
    let mut order: Vec<String> = twelve_texts().into_iter().rev().collect();
    let (mut hide_t, mut paste_t) = (Vec::new(), Vec::new());
    let mut pasted = 0;
    let log_len = || std::fs::read_to_string(log).map(|t| t.len()).unwrap_or(0);
    let probe_len = || traces.as_ref().and_then(|t| std::fs::read_to_string(t.probe_log).ok()).map_or(0, |t| t.len());
    let since = |path: &Path, at: usize| std::fs::read_to_string(path).unwrap_or_default().get(at..).unwrap_or("").to_string();
    let mut records = traces.as_ref().map(|t| std::fs::File::create(t.records).expect("the records file"));
    let run_start = log_len();
    for sample in 0..samples {
        let log_at = log_len();
        let probe_at = probe_len();
        desk.focus_editor();
        send_to(edit_of(desk.editor), 0x000C, 0);
        assert!(desk.editor_text().is_empty(), "PERF-204: the editor emptied");
        let row = order.iter().enumerate().skip(1).find(|(_, t)| !t.contains('\n')).map(|(i, _)| i).expect("a one-line text");
        let text = order[row].clone();
        assert!(text.chars().count() <= 2_000);
        kit::history_hotkey();
        assert!(wait_until(WAIT, || m.ready()), "the history shown");
        std::thread::sleep(Duration::from_millis(400));
        for _ in 0..row {
            press(VK_DOWN);
        }
        std::thread::sleep(Duration::from_millis(300));
        // A person at the desk waits here, not inside the timed part.
        kit::quiet_desk();
        let t0 = Instant::now();
        send(&[(VK_RETURN, false), (VK_RETURN, true)]);
        while is_shown(m.hwnd) && t0.elapsed() < Duration::from_secs(2) {}
        let hidden = t0.elapsed();
        while desk.editor_text() != text && t0.elapsed() < Duration::from_secs(3) {}
        let at = t0.elapsed();
        if desk.editor_text() == text {
            pasted += 1;
            paste_t.push(ms(at));
        } else {
            paste_t.push(f64::INFINITY);
            let got = desk.editor_text();
            let which = order.iter().position(|t| *t == got).map_or_else(|| format!("none of the texts, {} characters", got.chars().count()), |i| format!("row {i}"));
            out.line(&format!("PERF-204 miss in sample {}: row {row} wanted, the editor holds {which}", sample + 1));
            out.line(&format!("  hidden after {:.2} ms; foreground now {}", ms(hidden), describe_window(foreground())));
            for l in since(log, log_at).lines() {
                out.line(&format!("  log: {l}"));
            }
            if let Some(t) = &traces {
                for l in since(t.probe_log, probe_at).lines() {
                    out.line(&format!("  probe: {l}"));
                }
            }
        }
        hide_t.push(ms(hidden));
        let taken = order.remove(row);
        order.insert(0, taken);
        // With the traces on, long enough for the launcher's clipboard watcher (300 ms after the write) to end
        // and its lines to reach the log, so they land in this sample's record.
        std::thread::sleep(Duration::from_millis(if traces.is_some() { 700 } else { 300 }));
        if let (Some(f), Some(t)) = (records.as_mut(), &traces) {
            use std::io::Write;
            let outcome = if paste_t.last().is_some_and(|p| p.is_finite()) { "pasted".to_string() } else { format!("MISS, the editor holds {} characters", desk.editor_text().chars().count()) };
            let _ = writeln!(f, "== sample {}: row {row}, {outcome}, hidden {:.2} ms, text {:.2} ms", sample + 1, ms(hidden), paste_t.last().copied().unwrap_or(f64::NAN));
            for l in since(log, log_at).lines() {
                let _ = writeln!(f, "launcher: {l}");
            }
            for l in since(t.probe_log, probe_at).lines() {
                let _ = writeln!(f, "probe: {l}");
            }
        }
    }
    out.line(&format!("PERF-204 the whole text in the editor: {pasted} of {samples}"));
    // What became of each paste, as the trace says (a launcher with the test feature only).
    let mut outcomes: BTreeMap<String, usize> = BTreeMap::new();
    for l in std::fs::read_to_string(log).unwrap_or_default().get(run_start..).unwrap_or("").lines() {
        if let Some(at) = l.find("delivered: ").or_else(|| l.find("notice: ")) {
            *outcomes.entry(l[at..].to_string()).or_default() += 1;
        }
    }
    for (what, n) in &outcomes {
        out.line(&format!("PERF-204 log: {what}: {n}"));
    }
    out.series("PERF-204 Enter key-down to the history window not visible", "ms", &hide_t);
    out.series("PERF-204 Enter key-down to the whole text in the editor", "ms", &paste_t);
}

/// Where the PERF-204-only run's diagnosis goes: the desk editor's log and every sample's record.
struct Traces<'a> {
    probe_log: &'a Path,
    records: &'a Path,
}

/// Twelve texts of the kinds a person copies: Chinese and Latin, short and long, one of many lines.
fn twelve_texts() -> Vec<String> {
    let long: String = (1..=40).map(|k| format!("第{k}行：微信网易云音乐记事本计算器腾讯会议 line {k} of the preview\n")).collect::<Vec<_>>().concat();
    let mut v: Vec<String> = [
        "微信",
        "https://example.com/a/very/long/path/of/a/link?with=query&and=more",
        "会议纪要：下周二上午十点，三楼会议室",
        "cargo test --workspace",
        "网易云音乐 每日推荐",
        "Quarterly report, final draft",
        "银行客户端的转账说明与注意事项",
        "SELECT * FROM items WHERE zone = 'normal'",
        "记事本",
        "计算器 12345 + 67890",
        "腾讯会议 号码 123 456 789",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    v.push(long);
    v
}

/// The clipboard history's settings: the kit's unusual history hotkey, so a run never takes the default one.
fn write_clip_settings(data: &Path) {
    let hk = kit::HISTORY_HOTKEY;
    let clip = format!(
        r#"{{ "v": 1, "data": {{ "hotkey": {{ "ctrl": {}, "alt": {}, "shift": {}, "win": {}, "virtual_key": {} }} }} }}"#,
        hk.ctrl, hk.alt, hk.shift, hk.win, hk.virtual_key
    );
    std::fs::write(data.join("clipboard.json"), clip).unwrap();
}

fn mb(b: usize) -> f64 {
    b as f64 / 1_048_576.0
}

fn base_name(p: &str) -> &str {
    p.rsplit(['\\', '/']).next().unwrap_or(p)
}

struct ProbeHeap {
    handle: String,
    default: bool,
    committed: usize,
    summary_committed: usize,
    busy: usize,
    blocks: usize,
}

/// The memory probe's report (see `ft_launcher_win::memprobe`).
struct Probe {
    private: usize,
    threads: usize,
    heaps: Vec<ProbeHeap>,
    stacks: Vec<usize>,
    other: Vec<(String, usize)>,
    images: Vec<(usize, String)>,
    mapped: usize,
    modules: Vec<String>,
}

impl Probe {
    fn parse(text: &str) -> Probe {
        let mut p = Probe { private: 0, threads: 0, heaps: Vec::new(), stacks: Vec::new(), other: Vec::new(), images: Vec::new(), mapped: 0, modules: Vec::new() };
        for line in text.lines() {
            let (key, rest) = line.split_once(' ').unwrap_or((line, ""));
            let num = |s: &str| s.parse::<usize>().unwrap_or(0);
            match key {
                "private" => p.private = num(rest.split(' ').next().unwrap_or("0")),
                "threads" => p.threads = num(rest),
                "heap" => {
                    let mut h = ProbeHeap { handle: String::new(), default: false, committed: 0, summary_committed: 0, busy: 0, blocks: 0 };
                    for (i, part) in rest.split(' ').enumerate() {
                        if i == 0 {
                            h.handle = part.to_string();
                        }
                        if let Some((k, v)) = part.split_once('=') {
                            match k {
                                "default" => h.default = v == "1",
                                "committed_regions" => h.committed = num(v),
                                "summary_committed" => h.summary_committed = num(v),
                                "busy" => h.busy = num(v),
                                "blocks" => h.blocks = num(v),
                                _ => {}
                            }
                        }
                    }
                    p.heaps.push(h);
                }
                "stack" => p.stacks.push(num(rest.split(' ').nth(1).unwrap_or("0"))),
                "other" => {
                    let mut it = rest.split(' ');
                    let base = it.next().unwrap_or("").to_string();
                    let size = num(it.next().unwrap_or("0"));
                    let protect = it.next().unwrap_or("");
                    p.other.push((format!("{base} protect {protect}"), size));
                }
                "image" => {
                    let (size, name) = rest.split_once(' ').unwrap_or((rest, ""));
                    p.images.push((num(size), name.to_string()));
                }
                "mapped" => p.mapped = num(rest),
                "module" => p.modules.push(rest.to_string()),
                _ => {}
            }
        }
        p
    }

    /// What the categories add up to: it should be close to `private`.
    fn total(&self) -> usize {
        self.heaps.iter().map(|h| h.committed).sum::<usize>() + self.stacks.iter().sum::<usize>() + self.other.iter().map(|o| o.1).sum::<usize>() + self.images.iter().map(|i| i.0).sum::<usize>()
    }
}

/// Asks a probe build for its memory report (`WM_MEMPROBE`) and reads it.
fn probe_now(hwnd: HWND, data: &Path) -> Probe {
    use ft_launcher_win::memprobe::WM_MEMPROBE;
    use ft_launcher_win::windows::Win32::Foundation::{LPARAM, WPARAM};
    use ft_launcher_win::windows::Win32::UI::WindowsAndMessaging::{SendMessageTimeoutW, SMTO_ABORTIFHUNG};
    let file = data.join("memprobe.txt");
    let _ = std::fs::remove_file(&file);
    let mut result = 0usize;
    // SAFETY: a message to the launcher's window; no pointers are passed.
    unsafe {
        let _ = SendMessageTimeoutW(hwnd, WM_MEMPROBE, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 60_000, Some(&mut result));
    }
    Probe::parse(&std::fs::read_to_string(&file).expect("the probe's report"))
}

/// What a probe report says is held: per heap, stacks and threads, other private regions by size, images.
fn print_breakdown(out: &mut Out, r: &Probe) {
    out.line(&format!("    inside: private {:.2} MB; the categories below add up to {:.2} MB", mb(r.private), mb(r.total())));
    for h in &r.heaps {
        out.line(&format!(
            "    heap {}{}: committed {:.2} MB, busy {:.2} MB in {} blocks, summary committed {:.2} MB",
            h.handle,
            if h.default { " (default)" } else { "" },
            mb(h.committed),
            mb(h.busy),
            h.blocks,
            mb(h.summary_committed)
        ));
    }
    out.line(&format!("    threads {}; stack commit {:.2} MB in {} stacks", r.threads, mb(r.stacks.iter().sum()), r.stacks.len()));
    let mut other = r.other.clone();
    other.sort_by(|a, b| b.1.cmp(&a.1));
    out.line(&format!("    other private regions: {} allocations, {:.2} MB; the largest:", other.len(), mb(other.iter().map(|o| o.1).sum())));
    for (base, size) in other.iter().take(15) {
        out.line(&format!("      {base} {:.1} KB", *size as f64 / 1024.0));
    }
    let mut images = r.images.clone();
    images.sort_by(|a, b| b.0.cmp(&a.0));
    out.line(&format!("    images: {} modules, {:.2} MB charged; the largest:", images.len(), mb(images.iter().map(|i| i.0).sum())));
    for (size, name) in images.iter().take(25) {
        out.line(&format!("      {} {:.1} KB", base_name(name), *size as f64 / 1024.0));
    }
    out.line(&format!("    mapped (not charged) {:.2} MB", mb(r.mapped)));
}
