//! Phase 1 spikes, driver side. Measurement code, not product code.
//!
//!   spike focus   [--runs N]          hotkey summon, first characters, toggle back, launch hand-off; both orders
//!   spike memory  [--render software|hardware] [--runs N]
//!                                     memory hidden and shown, and summon time, with real shell objects loaded
//!                                     and the 2,000-entry benchmark catalog
//!   spike packaged [--launch]         packaged-app enumeration, Calculator, change listeners, rescan time
//!   spike monitors                    the attached monitors, work areas and DPI
//!
//! Uses the hotkey Ctrl+Alt+Shift+F9, its own probe windows and a temporary log folder. Puts the foreground
//! window and the pointer back when it is done.

use std::path::PathBuf;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use windows::core::{w, Interface, HSTRING, PCWSTR};
use windows::ApplicationModel::{PackageCatalog, PackageInstallingEventArgs, PackageStatusChangedEventArgs, PackageUninstallingEventArgs, PackageUpdatingEventArgs};
use windows::Foundation::TypedEventHandler;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::PropertiesSystem::PSGetPropertyKeyFromName;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_ACTIVATE_OTHER: u32 = WM_APP + 1;
const WM_RELEASE_RT: u32 = WM_APP + 3;
const HOTKEY_VK: VIRTUAL_KEY = VK_F9;

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let args: Vec<String> = std::env::args().collect();
    let opt = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let runs: usize = opt("--runs").and_then(|s| s.parse().ok()).unwrap_or(20);
    match args.get(1).map(String::as_str) {
        Some("focus") => focus(runs),
        Some("memory") => memory_spike(opt("--render").unwrap_or_else(|| "software".into()), runs),
        Some("monitors") => monitors(),
        Some("packaged") => packaged(args.iter().any(|a| a == "--launch")),
        _ => eprintln!("usage: spike focus|memory|packaged|monitors"),
    }
}

// ----------------------------------------------------------------------------------------------- input

fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, time: 0, dwExtraInfo: 0 },
        },
    }
}

fn send(inputs: &[INPUT]) {
    unsafe {
        SendInput(inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

/// The chord paced like a person presses it: modifiers, the key held for 30 ms, then releases. Sending all
/// eight events in one burst lets the key-ups reach the old foreground window before the launcher handles the
/// hotkey, and the system then refuses the launcher the foreground.
fn send_hotkey() {
    send(&[key(VK_CONTROL, false), key(VK_MENU, false), key(VK_SHIFT, false), key(HOTKEY_VK, false)]);
    std::thread::sleep(Duration::from_millis(30));
    send(&[key(HOTKEY_VK, true)]);
    std::thread::sleep(Duration::from_millis(10));
    send(&[key(VK_SHIFT, true), key(VK_MENU, true), key(VK_CONTROL, true)]);
}

fn hotkey_down() {
    send(&[key(VK_CONTROL, false), key(VK_MENU, false), key(VK_SHIFT, false), key(HOTKEY_VK, false)]);
}

fn hotkey_up() {
    send(&[key(HOTKEY_VK, true)]);
    send(&[key(VK_SHIFT, true), key(VK_MENU, true), key(VK_CONTROL, true)]);
}

/// The burst form, kept to measure how often it loses the foreground.
fn send_hotkey_burst() {
    send(&[
        key(VK_CONTROL, false),
        key(VK_MENU, false),
        key(VK_SHIFT, false),
        key(HOTKEY_VK, false),
        key(HOTKEY_VK, true),
        key(VK_SHIFT, true),
        key(VK_MENU, true),
        key(VK_CONTROL, true),
    ]);
}

fn targets() -> Vec<HWND> {
    unsafe extern "system" fn cb(h: HWND, l: LPARAM) -> windows::core::BOOL {
        let v = unsafe { &mut *(l.0 as *mut Vec<HWND>) };
        if class_of(h) == "FtSpikeProbe" && title_of(h).starts_with("target-") {
            v.push(h);
        }
        true.into()
    }
    let mut v: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut v as *mut _ as isize));
    }
    v
}

fn type_char(c: char) {
    let mut buf = [0u16; 2];
    for &u in c.encode_utf16(&mut buf).iter() {
        let mk = |up: bool| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0),
                    wScan: u,
                    dwFlags: if up { KEYEVENTF_UNICODE | KEYEVENTF_KEYUP } else { KEYEVENTF_UNICODE },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        send(&[mk(false), mk(true)]);
    }
}

fn press(vk: VIRTUAL_KEY) {
    send(&[key(vk, false), key(vk, true)]);
}

fn click_client(hwnd: HWND, x: i32, y: i32) {
    unsafe {
        let mut p = POINT { x, y };
        let _ = ClientToScreen(hwnd, &mut p);
        let _ = SetCursorPos(p.x, p.y);
        let m = |flags: MOUSE_EVENT_FLAGS| INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 { mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
        };
        send(&[m(MOUSEEVENTF_LEFTDOWN), m(MOUSEEVENTF_LEFTUP)]);
    }
}

// --------------------------------------------------------------------------------------------- windows

fn find(class: PCWSTR, title: &str) -> Option<HWND> {
    unsafe {
        let t = HSTRING::from(title);
        FindWindowW(class, &t).ok().filter(|h| !h.is_invalid())
    }
}

fn wait_until(timeout_ms: u64, mut f: impl FnMut() -> bool) -> Option<f64> {
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(timeout_ms) {
        if f() {
            return Some(t.elapsed().as_secs_f64() * 1000.0);
        }
        std::thread::yield_now();
        std::thread::sleep(Duration::from_micros(200));
    }
    None
}

fn edit_of(top: HWND) -> HWND {
    unsafe { FindWindowExW(Some(top), None, w!("EDIT"), PCWSTR::null()).unwrap_or_default() }
}

fn text_of(hwnd: HWND) -> String {
    unsafe {
        let mut buf = [0u16; 512];
        let n = SendMessageW(hwnd, WM_GETTEXT, Some(WPARAM(buf.len())), Some(LPARAM(buf.as_mut_ptr() as isize)));
        String::from_utf16_lossy(&buf[..n.0 as usize])
    }
}

fn set_text(hwnd: HWND, s: &str) {
    let h = HSTRING::from(s);
    unsafe {
        SendMessageW(hwnd, WM_SETTEXT, None, Some(LPARAM(h.as_ptr() as isize)));
    }
}

fn fg() -> HWND {
    unsafe { GetForegroundWindow() }
}

fn focus_of(top: HWND) -> HWND {
    unsafe {
        let tid = GetWindowThreadProcessId(top, None);
        let mut gi = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        if GetGUIThreadInfo(tid, &mut gi).is_ok() {
            gi.hwndFocus
        } else {
            HWND::default()
        }
    }
}

fn visible(h: HWND) -> bool {
    unsafe { IsWindowVisible(h).as_bool() }
}

fn title_of(h: HWND) -> String {
    unsafe {
        let mut buf = [0u16; 256];
        let n = GetWindowTextW(h, &mut buf);
        String::from_utf16_lossy(&buf[..n as usize])
    }
}

fn class_of(h: HWND) -> String {
    unsafe {
        let mut buf = [0u16; 256];
        let n = GetClassNameW(h, &mut buf);
        String::from_utf16_lossy(&buf[..n as usize])
    }
}

fn close(h: HWND) {
    unsafe {
        let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

fn gui_exe() -> PathBuf {
    std::env::current_exe().unwrap().with_file_name("spike_gui.exe")
}

fn temp_dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("ft-spike-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn start_gui(args: &[&str]) -> Child {
    Command::new(gui_exe()).args(args).spawn().expect("start spike_gui")
}

fn percentile(v: &mut [f64], p: f64) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let i = ((p / 100.0) * (v.len() as f64 - 1.0)).round() as usize;
    v[i]
}

struct Restore {
    window: HWND,
    pointer: POINT,
}

fn save() -> Restore {
    let mut pointer = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pointer);
    }
    Restore { window: fg(), pointer }
}

/// Brings `r.window` back through the editor probe, which may set the foreground while it has it.
fn restore(r: &Restore, editor: HWND) {
    click_client(editor, 20, 120);
    let _ = wait_until(1000, || fg() == editor);
    unsafe {
        let _ = PostMessageW(Some(editor), WM_ACTIVATE_OTHER, WPARAM(r.window.0 as usize), LPARAM(0));
    }
    let back = wait_until(1500, || fg() == r.window).is_some();
    close(editor);
    unsafe {
        let _ = SetCursorPos(r.pointer.x, r.pointer.y);
    }
    println!("restore: foreground window put back = {back}");
}

fn start_editor() -> (Child, HWND) {
    let child = start_gui(&["probe", "ft-spike-editor", "120", "120"]);
    let mut h = HWND::default();
    wait_until(5000, || {
        h = find(w!("FtSpikeProbe"), "ft-spike-editor").unwrap_or_default();
        !h.is_invalid()
    })
    .expect("editor window");
    wait_until(5000, || !edit_of(h).is_invalid()).expect("editor edit");
    (child, h)
}

fn activate_editor(editor: HWND) -> bool {
    click_client(editor, 20, 120);
    wait_until(1000, || fg() == editor).is_some()
}

// -------------------------------------------------------------------------------------------- spike 1

fn focus(runs: usize) {
    let r = save();
    let dir = temp_dir();
    let (mut editor_child, editor) = start_editor();
    let gaps_ms = [0u64, 5, 15, 30, 50];
    for order in ["hide", "cloak"] {
        let logp = dir.join(format!("launcher-{order}.log"));
        let mut lch = start_gui(&["launcher", "--no-ime", "--order", order, "--log", logp.to_str().unwrap()]);
        let launcher = {
            let mut h = HWND::default();
            wait_until(10000, || {
                h = find(w!("FtSpikeLauncher"), "ready").unwrap_or_default();
                !h.is_invalid()
            })
            .expect("launcher ready");
            h
        };
        let ledit = edit_of(launcher);
        let eedit = edit_of(editor);
        let mut first_ok_by_gap = vec![(0usize, 0usize); gaps_ms.len()];
        let mut toggle_ok = 0;
        let mut toggle_ms = Vec::new();
        let mut launch_ok = 0;
        let mut launch_ms = Vec::new();
        let mut hidden_after_launch = 0;
        let mut summon_fail = 0;
        for run in 0..runs {
            if !activate_editor(editor) {
                println!("{order} run {run}: could not activate editor");
                continue;
            }
            set_text(eedit, "");
            set_text(ledit, "");
            let gi = run % gaps_ms.len();
            send_hotkey();
            if gaps_ms[gi] > 0 {
                std::thread::sleep(Duration::from_millis(gaps_ms[gi]));
            }
            for c in ['a', 'b', 'c'] {
                type_char(c);
                std::thread::sleep(Duration::from_millis(5));
            }
            let _ = wait_until(1000, || text_of(ledit).len() + text_of(eedit).len() >= 3);
            std::thread::sleep(Duration::from_millis(50));
            let (lt, et) = (text_of(ledit), text_of(eedit));
            first_ok_by_gap[gi].1 += 1;
            if lt == "abc" && et.is_empty() {
                first_ok_by_gap[gi].0 += 1;
            } else {
                println!("{order} run {run} gap {} ms: launcher {lt:?} editor {et:?}", gaps_ms[gi]);
            }
            // S-02: the hotkey again hides the window and gives the editor its focus back.
            if fg() != launcher {
                summon_fail += 1;
            }
            send_hotkey();
            match wait_until(1000, || !visible(launcher) && fg() == editor) {
                Some(ms) => {
                    toggle_ok += 1;
                    toggle_ms.push(ms);
                }
                None => println!("{order} run {run}: toggle did not return focus (fg {:?})", title_of(fg())),
            }
            // Launch hand-off: summon, Enter, the launched window must end in front.
            send_hotkey();
            if wait_until(1000, || fg() == launcher).is_none() {
                println!("{order} run {run}: summon for launch failed");
                continue;
            }
            set_text(ledit, "");
            press(VK_RETURN);
            let t = Instant::now();
            let got = wait_until(3000, || {
                let f = fg();
                class_of(f) == "FtSpikeProbe" && title_of(f).starts_with("target-")
            });
            match got {
                Some(_) => {
                    launch_ok += 1;
                    launch_ms.push(t.elapsed().as_secs_f64() * 1000.0);
                }
                None => println!("{order} run {run}: launched window not in front (fg {:?}/{:?})", class_of(fg()), title_of(fg())),
            }
            if !visible(launcher) {
                hidden_after_launch += 1;
            }
            let _ = wait_until(3000, || !targets().is_empty());
            for th in targets() {
                close(th);
            }
            let _ = wait_until(2000, || targets().is_empty());
        }
        // Tightest race: the chord in one burst and the three characters right behind it.
        let mut tight_ok = 0;
        for _ in 0..runs {
            if !activate_editor(editor) {
                continue;
            }
            set_text(eedit, "");
            set_text(ledit, "");
            send_hotkey_burst();
            for c in ['a', 'b', 'c'] {
                type_char(c);
            }
            let _ = wait_until(1000, || text_of(ledit).len() + text_of(eedit).len() >= 3);
            std::thread::sleep(Duration::from_millis(50));
            if text_of(ledit) == "abc" && text_of(eedit).is_empty() {
                tight_ok += 1;
            } else {
                println!("{order} tight: launcher {:?} editor {:?}", text_of(ledit), text_of(eedit));
            }
            if visible(launcher) {
                if fg() != launcher {
                    send_hotkey();
                }
                send_hotkey();
                let _ = wait_until(1000, || !visible(launcher));
            }
        }
        // How often a burst-injected chord still gets the foreground.
        let mut burst_ok = 0;
        for _ in 0..runs {
            if !activate_editor(editor) {
                continue;
            }
            send_hotkey_burst();
            if wait_until(500, || fg() == launcher).is_some() {
                burst_ok += 1;
                send_hotkey();
                let _ = wait_until(1000, || !visible(launcher));
            } else {
                let _ = wait_until(1000, || visible(launcher));
                unsafe {
                    let _ = PostMessageW(Some(launcher), WM_HOTKEY, WPARAM(0), LPARAM(0));
                }
                std::thread::sleep(Duration::from_millis(100));
                if visible(launcher) {
                    send_hotkey();
                    let _ = wait_until(1000, || !visible(launcher));
                }
            }
        }
        close(launcher);
        let _ = lch.wait();
        println!("== order {order}, {runs} runs");
        println!("  burst-injected chord: launcher got the foreground {burst_ok}/{runs}");
        println!("  burst chord with 'abc' right behind it: all three in launcher, none in editor {tight_ok}/{runs}");
        for (i, g) in gaps_ms.iter().enumerate() {
            println!("  hotkey then 'abc' after {g:>2} ms: all three in launcher, none in editor: {}/{}", first_ok_by_gap[i].0, first_ok_by_gap[i].1);
        }
        println!("  launcher was foreground after summon: {}/{}", runs - summon_fail, runs);
        println!("  toggle hides and editor regains focus: {toggle_ok}/{runs}, p95 {:.1} ms", percentile(&mut toggle_ms, 95.0));
        println!("  launched window in front within 3 s: {launch_ok}/{runs}, p50 {:.0} ms p95 {:.0} ms", percentile(&mut launch_ms.clone(), 50.0), percentile(&mut launch_ms, 95.0));
        println!("  launcher hidden after launch: {hidden_after_launch}/{runs}");
        println!("  log: {}", logp.display());
        if calculator_running() {
            println!("  packaged launch: Calculator already running, skipped");
            continue;
        }
        let logq = dir.join(format!("launcher-{order}-packaged.log"));
        let mut qch = start_gui(&[
            "launcher", "--no-ime", "--order", order, "--target", "packaged:Microsoft.WindowsCalculator_8wekyb3d8bbwe!App", "--log", logq.to_str().unwrap(),
        ]);
        let ql = {
            let mut h = HWND::default();
            wait_until(10000, || {
                h = find(w!("FtSpikeLauncher"), "ready").unwrap_or_default();
                !h.is_invalid()
            })
            .expect("launcher ready");
            h
        };
        let mut pk_ok = 0;
        let mut pk_ms = Vec::new();
        let pk_runs = 3;
        for run in 0..pk_runs {
            if !activate_editor(editor) {
                continue;
            }
            send_hotkey();
            if wait_until(1000, || fg() == ql).is_none() {
                println!("{order} packaged run {run}: summon failed");
                continue;
            }
            press(VK_RETURN);
            let t = Instant::now();
            match wait_until(8000, || title_of(fg()) == "Calculator") {
                Some(_) => {
                    pk_ok += 1;
                    pk_ms.push(t.elapsed().as_secs_f64() * 1000.0);
                }
                None => println!("{order} packaged run {run}: Calculator not in front (fg {:?})", title_of(fg())),
            }
            let _ = wait_until(8000, || calculator_running());
            std::thread::sleep(Duration::from_millis(500));
            if title_of(fg()) == "Calculator" {
                close(fg());
            }
            if wait_until(8000, || !calculator_running()).is_none() {
                let _ = Command::new("taskkill").args(["/IM", "CalculatorApp.exe", "/F"]).output();
            }
        }
        close(ql);
        let _ = qch.wait();
        println!("  packaged Calculator in front after Enter: {pk_ok}/{pk_runs}, max {:.0} ms", percentile(&mut pk_ms, 100.0));
    }
    restore(&r, editor);
    let _ = editor_child.wait();
}

// -------------------------------------------------------------------------------------------- spike 2

fn proc_memory(pid: u32) -> (usize, usize) {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return (0, 0) };
        let mut c = PROCESS_MEMORY_COUNTERS_EX { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
        let _ = GetProcessMemoryInfo(h, &mut c as *mut _ as *mut PROCESS_MEMORY_COUNTERS, c.cb);
        let _ = CloseHandle(h);
        (c.PrivateUsage, c.WorkingSetSize)
    }
}

fn mb(b: usize) -> f64 {
    b as f64 / (1024.0 * 1024.0)
}

fn memory_spike(render: String, runs: usize) {
    let r = save();
    let dir = temp_dir();
    let logp = dir.join(format!("launcher-memory-{render}.log"));
    let t = Instant::now();
    let mut lch = start_gui(&[
        "launcher", "--no-ime", "--render", &render, "--scan-real", "--bench", "2000", "--icons", "256", "--log", logp.to_str().unwrap(),
    ]);
    let pid = lch.id();
    let launcher = {
        let mut h = HWND::default();
        wait_until(120000, || {
            h = find(w!("FtSpikeLauncher"), "ready").unwrap_or_default();
            !h.is_invalid()
        })
        .expect("launcher ready");
        h
    };
    println!("launcher ready after {:.0} ms (real scan of all sources, 256 icons, 2,000 indexed names)", t.elapsed().as_secs_f64() * 1000.0);
    let ledit = edit_of(launcher);
    let (mut editor_child, editor) = start_editor();
    std::thread::sleep(Duration::from_secs(3));
    let (p, ws) = proc_memory(pid);
    println!("hidden, never shown: private {:.1} MB, working set {:.1} MB", mb(p), mb(ws));

    let measure = |label: &str, cold: bool| {
        let mut ready_ms = Vec::new();
        let mut char_ms = Vec::new();
        let mut shown = (0, 0);
        for i in 0..runs {
            if cold {
                unsafe {
                    let _ = PostMessageW(Some(launcher), WM_RELEASE_RT, WPARAM(0), LPARAM(0));
                }
            }
            if !activate_editor(editor) {
                continue;
            }
            set_text(ledit, "");
            // From the key-down that fires the hotkey: the window must be in front with the caret in the
            // input; then the chord is released and a character typed, which must show up in the input.
            let t0 = Instant::now();
            hotkey_down();
            let ready = wait_until(2000, || fg() == launcher && focus_of(launcher) == ledit);
            if ready.is_none() {
                hotkey_up();
                println!("{label} run {i}: launcher did not take focus");
                continue;
            }
            ready_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
            hotkey_up();
            type_char('x');
            if wait_until(2000, || text_of(ledit) == "x").is_some() {
                char_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
            }
            if i == runs - 1 {
                std::thread::sleep(Duration::from_millis(300));
                shown = proc_memory(pid);
            }
            send_hotkey();
            let _ = wait_until(1000, || !visible(launcher));
        }
        println!(
            "{label}: {} runs, hotkey to focused input p50 {:.1} p95 {:.1} max {:.1} ms; hotkey to typed character shown p50 {:.1} p95 {:.1} max {:.1} ms",
            char_ms.len(),
            percentile(&mut ready_ms.clone(), 50.0),
            percentile(&mut ready_ms.clone(), 95.0),
            percentile(&mut ready_ms, 100.0),
            percentile(&mut char_ms.clone(), 50.0),
            percentile(&mut char_ms.clone(), 95.0),
            percentile(&mut char_ms, 100.0),
        );
        println!("{label}: shown with 8 rows and icons: private {:.1} MB, working set {:.1} MB", mb(shown.0), mb(shown.1));
    };
    measure("warm (render target kept)", false);
    std::thread::sleep(Duration::from_secs(2));
    let (p, ws) = proc_memory(pid);
    println!("hidden, render target kept: private {:.1} MB, working set {:.1} MB", mb(p), mb(ws));
    measure("cold (render target rebuilt on every summon)", true);
    unsafe {
        let _ = PostMessageW(Some(launcher), WM_RELEASE_RT, WPARAM(0), LPARAM(0));
    }
    std::thread::sleep(Duration::from_secs(5));
    let (p, ws) = proc_memory(pid);
    println!("hidden, render target released: private {:.1} MB, working set {:.1} MB", mb(p), mb(ws));

    // Paint times from the launcher's own log.
    let text = std::fs::read_to_string(&logp).unwrap_or_default();
    let mut paints: Vec<f64> = text
        .lines()
        .filter(|l| l.contains(" paint ms "))
        .filter_map(|l| l.split_whitespace().nth(3).and_then(|v| v.parse().ok()))
        .collect();
    let mut creates: Vec<f64> = text
        .lines()
        .filter(|l| l.contains(" paint ms ") && l.contains("created_rt true"))
        .filter_map(|l| l.split_whitespace().nth(3).and_then(|v| v.parse().ok()))
        .collect();
    println!(
        "paint of 8 rows: {} frames p50 {:.2} p95 {:.2} ms; frames that created the render target p95 {:.2} ms",
        paints.len(),
        percentile(&mut paints.clone(), 50.0),
        percentile(&mut paints, 95.0),
        percentile(&mut creates, 95.0)
    );
    for l in text.lines().filter(|l| l.contains("memory ") || l.contains("scan-real") || l.contains("bench entries") || l.contains("hotkey")) {
        println!("  log: {l}");
    }
    close(launcher);
    let _ = lch.wait();
    restore(&r, editor);
    let _ = editor_child.wait();
}

// -------------------------------------------------------------------------------------------- spike 3

struct AppItem {
    name: String,
    id: String,
    packaged: bool,
}

unsafe fn enumerate_apps() -> Vec<AppItem> {
    unsafe {
        let mut out = Vec::new();
        let mut pfn_key = Default::default();
        let have_key = PSGetPropertyKeyFromName(w!("System.AppUserModel.PackageFamilyName"), &mut pfn_key).is_ok();
        let apps: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None).unwrap();
        let en: IEnumShellItems = apps.BindToHandler(None, &BHID_EnumItems).unwrap();
        loop {
            let mut items = [None];
            let mut fetched = 0u32;
            if en.Next(&mut items, Some(&mut fetched)).is_err() || fetched == 0 {
                break;
            }
            let Some(item) = items[0].take() else { break };
            let take = |s: windows::core::PWSTR| {
                let r = s.to_string().unwrap_or_default();
                CoTaskMemFree(Some(s.0 as *const _));
                r
            };
            let name = item.GetDisplayName(SIGDN_NORMALDISPLAY).map(take).unwrap_or_default();
            let id = item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING).map(take).unwrap_or_default();
            let packaged = have_key
                && item.cast::<IShellItem2>().ok().and_then(|i2| i2.GetString(&pfn_key).ok()).map(take).is_some_and(|s| !s.is_empty());
            out.push(AppItem { name, id, packaged });
        }
        out
    }
}

unsafe fn icon_stats(id: &str) -> Option<(u32, u32)> {
    unsafe {
        let apps: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None).ok()?;
        let parent: IShellFolder = apps.BindToHandler(None, &BHID_SFObject).ok()?;
        let _ = parent;
        let path = HSTRING::from(format!("shell:AppsFolder\\{id}"));
        let item: IShellItem = SHCreateItemFromParsingName(&path, None).ok()?;
        let f: IShellItemImageFactory = item.cast().ok()?;
        let hbm = f.GetImage(SIZE { cx: 32, cy: 32 }, SIIGBF_ICONONLY | SIIGBF_RESIZETOFIT).ok()?;
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: 32,
                biHeight: -32,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut px = vec![0u8; 32 * 32 * 4];
        let hdc = GetDC(None);
        GetDIBits(hdc, hbm, 0, 32, Some(px.as_mut_ptr() as *mut _), &mut bmi, DIB_RGB_COLORS);
        ReleaseDC(None, hdc);
        let _ = DeleteObject(hbm.into());
        let opaque = px.chunks(4).filter(|p| p[3] > 0).count() as u32;
        let distinct = {
            let mut v: Vec<u32> = px.chunks(4).map(|p| u32::from_le_bytes([p[0], p[1], p[2], p[3]])).collect();
            v.sort_unstable();
            v.dedup();
            v.len() as u32
        };
        Some((opaque, distinct))
    }
}

fn packaged(launch: bool) {
    unsafe {
        // Enumeration and rescan time.
        let mut times = Vec::new();
        let mut apps = Vec::new();
        for _ in 0..6 {
            let t = Instant::now();
            apps = enumerate_apps();
            times.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        let first = times[0];
        let mut rest = times[1..].to_vec();
        let packaged_n = apps.iter().filter(|a| a.packaged).count();
        println!("applications folder: {} items, {} with a package family name", apps.len(), packaged_n);
        println!(
            "full enumeration (name, id, package flag): first {:.0} ms, next five p50 {:.0} ms max {:.0} ms",
            first,
            percentile(&mut rest.clone(), 50.0),
            percentile(&mut rest, 100.0)
        );
        let bang = apps.iter().filter(|a| a.id.contains('!')).count();
        let bang_packaged = apps.iter().filter(|a| a.id.contains('!') && a.packaged).count();
        println!("items whose id has the form family!app: {bang}; of those flagged packaged: {bang_packaged}");

        let calc = apps.iter().find(|a| a.id.starts_with("Microsoft.WindowsCalculator_"));
        match calc {
            Some(c) => {
                println!("Calculator: name {:?}, id {:?}, packaged flag {}", c.name, c.id, c.packaged);
                match icon_stats(&c.id) {
                    Some((opaque, distinct)) => println!("Calculator icon at 32 px: {opaque} opaque pixels, {distinct} distinct colours"),
                    None => println!("Calculator icon: none"),
                }
            }
            None => println!("Calculator: NOT FOUND"),
        }

        // Change listeners: does each register without error?
        match PackageCatalog::OpenForCurrentUser() {
            Ok(cat) => {
                let a = cat.PackageInstalling(&TypedEventHandler::<PackageCatalog, PackageInstallingEventArgs>::new(|_, _| Ok(())));
                let b = cat.PackageUninstalling(&TypedEventHandler::<PackageCatalog, PackageUninstallingEventArgs>::new(|_, _| Ok(())));
                let c = cat.PackageUpdating(&TypedEventHandler::<PackageCatalog, PackageUpdatingEventArgs>::new(|_, _| Ok(())));
                let d = cat.PackageStatusChanged(&TypedEventHandler::<PackageCatalog, PackageStatusChangedEventArgs>::new(|_, _| Ok(())));
                println!(
                    "package catalog events: open ok; installing {}, uninstalling {}, updating {}, status changed {}",
                    ok_str(&a),
                    ok_str(&b),
                    ok_str(&c),
                    ok_str(&d)
                );
            }
            Err(e) => println!("package catalog events: open FAILED {e}"),
        }
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(def_proc),
            hInstance: hinst,
            lpszClassName: w!("FtSpikeNotify"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let msgwin = CreateWindowExW(WINDOW_EX_STYLE(0), w!("FtSpikeNotify"), w!(""), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(hinst), None).unwrap();
        let pidl = SHGetKnownFolderIDList(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT.0 as u32, None).unwrap();
        let entry = SHChangeNotifyEntry { pidl, fRecursive: true.into() };
        let id = SHChangeNotifyRegister(
            msgwin,
            SHCNRF_ShellLevel | SHCNRF_InterruptLevel | SHCNRF_NewDelivery,
            SHCNE_ALLEVENTS.0 as i32,
            WM_APP + 10,
            1,
            &entry,
        );
        println!("shell change notification on the applications folder: registration id {id} ({})", if id != 0 { "ok" } else { "FAILED" });
        if id != 0 {
            let _ = SHChangeNotifyDeregister(id);
        }
        CoTaskMemFree(Some(pidl as *const _));

        if launch {
            if let Some(c) = calc {
                launch_calculator(&c.id);
            }
        }
    }
}

fn ok_str<T>(r: &windows::core::Result<T>) -> &'static str {
    if r.is_ok() {
        "ok"
    } else {
        "FAILED"
    }
}

unsafe extern "system" fn def_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, m, w, l) }
}

fn calculator_running() -> bool {
    let out = Command::new("tasklist").args(["/FI", "IMAGENAME eq CalculatorApp.exe", "/NH"]).output();
    out.map(|o| String::from_utf8_lossy(&o.stdout).contains("CalculatorApp.exe")).unwrap_or(true)
}

unsafe fn launch_calculator(id: &str) {
    unsafe {
        if calculator_running() {
            println!("launch: Calculator is already running; not launched so the operator's window is left alone");
            return;
        }
        let r = save();
        let mgr: IApplicationActivationManager = CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER).unwrap();
        let t = Instant::now();
        let res = mgr.ActivateApplication(&HSTRING::from(id), PCWSTR::null(), AO_NONE);
        let call_ms = t.elapsed().as_secs_f64() * 1000.0;
        let Ok(pid) = res else {
            println!("launch: ActivateApplication FAILED {:?}", res.err());
            return;
        };
        let front = wait_until(8000, || {
            let mut p = 0u32;
            GetWindowThreadProcessId(fg(), Some(&mut p));
            p == pid || title_of(fg()) == "Calculator"
        });
        {
            let mut p = 0u32;
            GetWindowThreadProcessId(fg(), Some(&mut p));
            println!("launch: foreground now class {:?} title {:?} pid {p}", class_of(fg()), title_of(fg()));
        }
        println!(
            "launch: ActivateApplication returned pid {pid} in {call_ms:.0} ms; its window in front: {}",
            front.map(|ms| format!("yes after {:.0} ms", ms + call_ms)).unwrap_or_else(|| "no within 8 s".into())
        );
        // Close it again and give the foreground back.
        let f = fg();
        if title_of(f) == "Calculator" {
            close(f);
        }
        let gone = wait_until(5000, || !calculator_running()).is_some();
        if !gone {
            if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) {
                let _ = TerminateProcess(h, 0);
                let _ = CloseHandle(h);
            }
        }
        let back = wait_until(1500, || fg() == r.window).is_some() || SetForegroundWindow(r.window).as_bool();
        let _ = SetCursorPos(r.pointer.x, r.pointer.y);
        println!("launch: Calculator closed {}; foreground window put back = {back}", if gone { "normally" } else { "by terminating it" });
    }
}

fn monitors() {
    unsafe extern "system" fn cb(m: HMONITOR, _: HDC, _: *mut RECT, _: LPARAM) -> windows::core::BOOL {
        unsafe {
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(m, &mut mi);
            let (mut dx, mut dy) = (0u32, 0u32);
            let _ = GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            println!(
                "monitor bounds {:?} work {:?} dpi {dx} primary {}",
                (mi.rcMonitor.left, mi.rcMonitor.top, mi.rcMonitor.right, mi.rcMonitor.bottom),
                (mi.rcWork.left, mi.rcWork.top, mi.rcWork.right, mi.rcWork.bottom),
                mi.dwFlags & 1 == 1
            );
        }
        true.into()
    }
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(0));
    }
}
