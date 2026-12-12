//! Desktop tests: the real launcher window driven with injected input. Run with
//! `cargo test --features desktop-tests --test desktop -- --test-threads=1`. Each test uses a temporary data
//! folder, injected source folders, the hotkey Ctrl+Alt+Shift+F9 and an editor probe, and puts the foreground
//! window and the pointer back. Input goes only to windows of processes the test started; see the kit.

#[path = "desktop/kit.rs"]
mod kit;

use std::time::{Duration, Instant};

use ft_launcher_core::catalog::EntryKey;
use ft_launcher_core::settings::{Hotkey, InputRetention, SummonPosition};
use ft_launcher_core::user::UserData;
use ft_launcher_win::windows::core::HSTRING;
use ft_launcher_win::windows::Win32::Foundation::CloseHandle;
use ft_launcher_win::windows::Win32::System::Threading::CreateMutexW;
use ft_launcher_win::windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_SHIFT, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_F8, VK_RETURN,
};
use ft_launcher_win::windows::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, GWL_EXSTYLE, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW};
use kit::*;

/// PERF-02 and PERF-03: 0.1 s.
const TENTH: Duration = Duration::from_millis(100);

/// S-01: how long after the chord's release the first character is sent. The smallest gap a spike of 50
/// tries per value found taken by the launcher every time on the test machine.
const FIRST_KEY_GAP: Duration = Duration::from_millis(0);

fn user_with(items: &[(&std::path::Path, bool)]) -> UserData {
    let mut u = UserData::default();
    for (p, dir) in items {
        u.add_user_item(&p.display().to_string(), *dir);
    }
    u
}

fn record(setup: &Setup) -> Option<String> {
    std::fs::read_to_string(&setup.record).ok()
}

fn close_targets() {
    for h in windows_of("FtProbe", "ft-probe target") {
        if driven(h) {
            close(h);
        }
    }
}

fn file_manager_windows() -> Vec<ft_launcher_win::windows::Win32::Foundation::HWND> {
    folder_windows().into_iter().map(|w| w.hwnd).collect()
}

/// How long the window stays shown after `act`, sampled every millisecond; `None` past two seconds.
fn time_to_hide(l: &Launcher, act: impl FnOnce()) -> Option<Duration> {
    let t = Instant::now();
    act();
    while l.shown() {
        if t.elapsed() > Duration::from_secs(2) {
            return None;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    Some(t.elapsed())
}

/// S-01 and S-02.
#[test]
fn s01_s02_summon_takes_the_first_keys_and_toggles_back() {
    let _one = serial();
    let desk = Desk::new();
    let setup = Setup::new("s01");
    let l = setup.start();
    desk.focus_editor();
    hotkey_then_text(FIRST_KEY_GAP, "abc");
    l.wait_shown("S-01 text", |s| s.text == "abc");
    assert_eq!(text_of(l.edit()), "abc", "S-01: the input box");
    assert_eq!(desk.editor_text(), "", "S-01: the editor got none of the characters");
    hotkey();
    l.wait_hidden("S-02 hidden");
    assert!(wait_until(WAIT, || foreground() == desk.editor), "S-02: the editor has the focus back");
}

/// S-03 and S-04.
#[test]
fn s03_s04_escape_clears_then_hides() {
    let _one = serial();
    let _desk = Desk::new();
    let setup = Setup::new("s03");
    let l = setup.start();
    l.summon();
    type_text("abc");
    l.wait("typed", |s| s.text == "abc");
    press(VK_ESCAPE);
    l.wait_shown("S-03 cleared, still shown", |s| s.text.is_empty());
    press(VK_ESCAPE);
    l.wait_hidden("S-04 hidden");
}

/// S-05: a click in another application hides the window. A click on another application's window stands in
/// for the desktop: the tests click only windows of processes they started.
#[test]
fn s05_a_click_elsewhere_hides() {
    let _one = serial();
    let desk = Desk::new();
    let setup = Setup::new("s05");
    let l = setup.start();
    l.summon();
    click_client(desk.editor, 200, 100, false);
    l.wait_hidden("S-05 hidden");
}

/// S-06 and S-07.
#[test]
fn s06_s07_input_retention_never_and_immediately() {
    let _one = serial();
    let _desk = Desk::new();
    for (retention, expected, id) in [(InputRetention::Never, "abc", "S-06"), (InputRetention::Immediately, "", "S-07")] {
        let mut setup = Setup::new(id);
        setup.settings.input_retention = retention;
        let l = setup.start();
        l.summon();
        type_text("abc");
        l.wait("typed", |s| s.text == "abc");
        hotkey();
        l.wait_hidden("hidden");
        l.summon();
        let s = l.wait_shown(id, |s| s.text == expected);
        assert_eq!(s.text, expected, "{id}");
        assert_eq!(text_of(l.edit()), expected, "{id}: the input box");
        l.quit();
    }
}

/// S-08: a second start shows the running window and does not make another.
#[test]
fn s08_second_start_summons_the_first() {
    let _one = serial();
    let _desk = Desk::new();
    let setup = Setup::new("s08");
    let l = setup.start();
    let mut second = ChildGuard::spawn(std::process::Command::new(env!("CARGO_BIN_EXE_finaltools")).arg("--data-dir").arg(&setup.data).arg("--no-packaged"));
    assert_eq!(second.wait_for(Duration::from_secs(15)), Some(0), "S-08: the second start hands over and exits");
    l.wait_shown("S-08 shown", |_| true);
    assert!(wait_until(WAIT, || foreground() == l.hwnd), "S-08: the window has the focus");
    let title = ft_launcher_win::instance::window_title(&setup.data);
    assert_eq!(windows_of(ft_launcher_win::instance::CLASS, &title).len(), 1, "S-08: one window");
}

/// A second start that cannot hand over says why and exits with a failure code.
#[test]
fn a_second_start_that_cannot_hand_over_fails_visibly() {
    let _one = serial();
    let _desk = Desk::new();
    let setup = Setup::new("handover");
    // The single-instance mutex held with no launcher window behind it.
    let name = HSTRING::from(ft_launcher_win::instance::mutex_name(&setup.data));
    // SAFETY: a named mutex of this test, closed below.
    let held = unsafe { CreateMutexW(None, false, &name) }.unwrap();
    let mut second = ChildGuard::spawn(std::process::Command::new(env!("CARGO_BIN_EXE_finaltools")).arg("--data-dir").arg(&setup.data).arg("--no-packaged"));
    let pid = second.0.id();
    let mut boxes = Vec::new();
    let shown = wait_until(Duration::from_secs(20), || {
        boxes = windows_of_process("#32770", pid).into_iter().filter(|h| is_shown(*h)).collect();
        !boxes.is_empty()
    });
    assert!(shown, "a visible reason");
    assert_eq!(title_of(boxes[0]), "FinalTools");
    assert_eq!(second.wait_for(Duration::from_millis(300)), None, "it waits for the reason to be read");
    close(boxes[0]);
    let code = second.wait_for(Duration::from_secs(5));
    // SAFETY: closing the mutex opened above.
    unsafe {
        let _ = CloseHandle(held);
    }
    assert_eq!(code, Some(4), "a failure exit code");
}

/// A launcher that another process can find can be summoned: when its window first appears under its name,
/// its hotkey is already registered (this test cannot register the same hotkey). Five starts.
#[test]
fn the_window_is_found_only_once_its_hotkey_is_registered() {
    let _one = serial();
    let _desk = Desk::new();
    for i in 0..5 {
        let setup = Setup::new(&format!("named{i}"));
        setup.write_settings();
        let child = ChildGuard::spawn(&mut setup.command());
        let title = ft_launcher_win::instance::window_title(&setup.data);
        let end = Instant::now() + WAIT;
        let mut found = None;
        while Instant::now() < end {
            if let Some(h) = find(ft_launcher_win::instance::CLASS, &title) {
                found = Some(h);
                break;
            }
        }
        let h = found.expect("the launcher window");
        // SAFETY: a thread hotkey of this test process, released at once if it was granted.
        let free = unsafe { RegisterHotKey(None, 0x3F01, MOD_CONTROL | MOD_ALT | MOD_SHIFT, 0x78) }.is_ok();
        if free {
            // SAFETY: releasing the hotkey taken above.
            unsafe {
                let _ = UnregisterHotKey(None, 0x3F01);
            }
        }
        assert!(!free, "start {i}: the window could be found before its hotkey was registered");
        close(h);
        let mut child = child;
        child.wait_for(Duration::from_secs(5));
    }
}

/// S-09: the hotkey is taken; the launcher starts and says so.
#[test]
fn s09_a_taken_hotkey_is_reported() {
    let _one = serial();
    let _desk = Desk::new();
    // SAFETY: a thread hotkey of this test process, released below.
    let taken = unsafe { RegisterHotKey(None, 0x3F00, MOD_CONTROL | MOD_ALT | MOD_SHIFT, 0x78) }.is_ok();
    assert!(taken, "the test could take the hotkey first");
    let setup = Setup::new("s09");
    let mut l = setup.start();
    let s = l.wait("S-09 notice", |s| s.notice.is_some());
    assert!(s.notice.unwrap().contains("Ctrl+Alt+Shift+F9"));
    assert!(wait_until(WAIT, || l.notice_shown()), "S-09: the notice is on screen");
    assert!(l.alive(), "S-09: the launcher keeps running");
    // SAFETY: releasing the hotkey taken above.
    unsafe {
        let _ = UnregisterHotKey(None, 0x3F00);
    }
}

/// S-10: checks the window styles that decide it: a tool window without the app-window style gets neither a
/// taskbar button nor an Alt+Tab entry.
#[test]
fn s10_no_taskbar_button_and_no_alt_tab_entry() {
    let _one = serial();
    let _desk = Desk::new();
    let setup = Setup::new("s10");
    let l = setup.start();
    l.summon();
    // SAFETY: plain query.
    let ex = unsafe { GetWindowLongPtrW(l.hwnd, GWL_EXSTYLE) } as u32;
    assert_ne!(ex & WS_EX_TOOLWINDOW.0, 0);
    assert_eq!(ex & WS_EX_APPWINDOW.0, 0);
}

/// S-11: with the input method composing, Enter commits the text and opens nothing.
#[test]
fn s11_enter_while_composing_commits_and_opens_nothing() {
    let _one = serial();
    let _desk = Desk::new();
    let mut setup = Setup::new("s11");
    setup.detach_input_method = false;
    let exe = setup.root.0.join("Apps").join("pinned.exe");
    probe_copy(&exe);
    let mut u = user_with(&[(&exe, false)]);
    u.pin(&EntryKey::for_user_item(&exe.display().to_string()));
    setup.write_user_data(&u);
    let l = setup.start();
    let s = l.summon();
    assert_eq!(s.selected, Some(0), "a highlighted row before composing");
    type_keys("ni");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        l.state().text,
        "",
        "S-11 needs the Chinese input method in Chinese mode for new windows: the letters were not composed"
    );
    press(VK_RETURN);
    l.wait("S-11 committed", |s| !s.text.is_empty());
    assert!(l.shown(), "S-11: the window stays");
    std::thread::sleep(Duration::from_millis(700));
    assert!(record(&setup).is_none(), "S-11: nothing was opened");
    press(VK_ESCAPE);
}

/// REQ-60: a hotkey changed in the settings file while the launcher runs takes effect without a restart.
#[test]
fn a_hotkey_changed_in_the_settings_file_applies_while_running() {
    let _one = serial();
    let _desk = Desk::new();
    let mut setup = Setup::new("live");
    let l = setup.start();
    setup.settings.hotkey = Hotkey { virtual_key: 0x77, ..HOTKEY };
    setup.write_settings();
    let summoned = wait_until(Duration::from_secs(5), || {
        front_editor_if_needed();
        hotkey_with(VK_F8);
        wait_until(Duration::from_millis(400), || l.shown())
    });
    assert!(summoned, "the new hotkey summons");
    hotkey_with(VK_F8);
    l.wait_hidden("the new hotkey hides");
    assert!(wait_until(WAIT, || foreground() != l.hwnd));
    front_editor_if_needed();
    hotkey();
    std::thread::sleep(Duration::from_millis(500));
    assert!(!l.shown(), "the old hotkey no longer summons");
}

/// L-07: a user file named chrome.txt, then "search local apps" turned off through the settings file while
/// the launcher runs: `chrome` finds the user file and no longer the Start menu app (A08).
#[test]
fn l07_search_local_apps_off_through_the_settings_file() {
    let _one = serial();
    let _desk = Desk::new();
    let mut setup = Setup::new("l07");
    let exe = setup.root.0.join("Apps").join("Chrome").join("chrome.exe");
    probe_copy(&exe);
    make_lnk(&setup.start_menu.join("Google Chrome.lnk"), &exe, "", None);
    let file = setup.root.dir("资料").join("chrome.txt");
    std::fs::write(&file, b"L-07").unwrap();
    setup.write_user_data(&user_with(&[(&file, false)]));
    let l = setup.start();
    l.summon();
    let before = l.search("chrome");
    assert!(before.names().contains(&"Google Chrome") && before.names().contains(&"chrome.txt"), "L-07 before: {:?}", before.names());
    setup.settings.search_local_apps = false;
    setup.write_settings();
    let mut last = Vec::new();
    let applied = wait_until(Duration::from_secs(5), || {
        l.clear();
        let s = l.search("chrome");
        last = s.names().iter().map(|n| n.to_string()).collect();
        !last.iter().any(|n| n == "Google Chrome")
    });
    assert!(applied, "L-07: the Start menu app still found after the settings file turned local apps off: {last:?}");
    assert_eq!(last, ["chrome.txt"], "L-07: the user file is still found");
}

/// PERF-07: the launcher executable carries a manifest asking for the segment heap, which gives freed memory
/// back to the system (without it the default heap kept up to 15 MB of freed memory committed after use).
#[test]
fn the_launcher_asks_for_the_segment_heap() {
    use ft_launcher_win::windows::core::{HSTRING, PCWSTR};
    use ft_launcher_win::windows::Win32::Foundation::FreeLibrary;
    use ft_launcher_win::windows::Win32::System::LibraryLoader::{
        FindResourceW, LoadLibraryExW, LoadResource, LockResource, SizeofResource, LOAD_LIBRARY_AS_DATAFILE, LOAD_LIBRARY_AS_IMAGE_RESOURCE,
    };
    let exe = env!("CARGO_BIN_EXE_finaltools");
    // SAFETY: the executable is mapped as resources only; the resource bytes are read while it stays loaded.
    let text = unsafe {
        let module = LoadLibraryExW(&HSTRING::from(exe), None, LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE).expect("the executable maps");
        // The application manifest: resource type 24, id 1.
        let res = FindResourceW(Some(module), PCWSTR(std::ptr::without_provenance(1)), PCWSTR(24 as *const u16));
        assert!(!res.is_invalid(), "the executable has no application manifest");
        let data = LoadResource(Some(module), res).expect("the manifest loads");
        let bytes = std::slice::from_raw_parts(LockResource(data) as *const u8, SizeofResource(Some(module), res) as usize);
        let text = String::from_utf8_lossy(bytes).into_owned();
        let _ = FreeLibrary(module);
        text
    };
    assert!(text.contains(">SegmentHeap</heapType>"), "the manifest does not ask for the segment heap: {text}");
}

/// D-01 on the monitor under the pointer: inside the work area, centred, W x scale wide.
#[test]
fn d01_pointer_monitor_placement() {
    let _one = serial();
    let _desk = Desk::new();
    let setup = Setup::new("d01");
    let l = setup.start();
    let s = l.summon();
    let rc = rect_of(l.hwnd);
    let mons = ft_launcher_win::monitors::enumerate();
    let at = mons.place_input(ft_launcher_win::monitors::Monitors::pointer_now());
    let m = &mons.infos[at.pointer_monitor];
    let w = &m.work;
    assert!(rc.left >= w.left && rc.top >= w.top && rc.right <= w.right && rc.bottom <= w.bottom, "D-01 inside the work area: {rc:?} {w:?}");
    let centre = (rc.left + rc.right) - (w.left + w.right);
    assert!(centre.abs() <= 2, "D-01 centred within 1 px");
    assert_eq!(rc.right - rc.left, m.dpi.px(640).min(w.width()), "W x scale");
    assert_eq!((s.rect.2, s.rect.3), (rc.right - rc.left, rc.bottom - rc.top));
}

/// D-06: remember-position mode shows the window where it was last dropped. Before any drag it is centred on
/// the primary monitor's work area (the code owner's answer of 2026-12-03; that nothing is written before the
/// first drag is the lead's ruling on the third review, confirmed by the code owner on 2026-12-04).
#[test]
fn d06_remembered_position_after_a_drag() {
    let _one = serial();
    let _desk = Desk::new();
    let mons = ft_launcher_win::monitors::enumerate();
    let m = *mons.infos.iter().find(|m| m.primary).unwrap();
    let mut setup = Setup::new("d06");
    setup.settings.summon_position = SummonPosition::Remembered;
    let l = setup.start();
    l.summon();
    let before = rect_of(l.hwnd);
    let w = m.work;
    assert!((before.left + before.right) - (w.left + w.right) <= 2 && (w.left + w.right) - (before.left + before.right) <= 2, "centred: {before:?}");
    assert!(before.top >= w.top && before.bottom <= w.bottom);
    drag(before.left + m.dpi.px(6), before.top + m.dpi.px(30), -300, 150);
    let after = l.wait("dragged", |s| s.rect.0 != before.left).rect;
    assert_eq!((after.0, after.1), (before.left - 300, before.top + 150));
    press(VK_ESCAPE);
    l.wait_hidden("hidden");
    l.summon();
    let again = rect_of(l.hwnd);
    assert_eq!((again.left, again.top), (after.0, after.1), "D-06 the same place");
}

/// O-01 (and K-06 on a real window): Enter hides within the PERF-03 limit and the app comes to the front.
#[test]
fn o01_enter_opens_an_app_that_comes_to_the_front() {
    let _one = serial();
    let _desk = Desk::new();
    let setup = Setup::new("o01");
    let exe = setup.root.0.join("Apps").join("Chrome").join("chrome.exe");
    probe_copy(&exe);
    make_lnk(&setup.start_menu.join("Google Chrome.lnk"), &exe, "", None);
    let l = setup.start();
    l.summon();
    let s = l.search("chrome");
    assert_eq!(s.names(), vec!["Google Chrome"]);
    let t = Instant::now();
    let hidden = time_to_hide(&l, || tap(VK_RETURN));
    assert!(hidden.is_some_and(|d| d <= TENTH), "O-01: hidden within the PERF-03 limit; took {hidden:?}");
    assert!(wait_until(Duration::from_secs(3), || title_of(foreground()) == "ft-probe target"), "O-01: the app in front");
    println!("O-01: hidden after {hidden:?}, app in front after {:?}", t.elapsed());
    close_targets();
}

/// O-03: a user folder opens in the file manager.
#[test]
fn o03_a_user_folder_opens_in_the_file_manager() {
    let _one = serial();
    let _desk = Desk::new();
    let setup = Setup::new("o03");
    let folder = setup.root.dir("资料夹O3");
    setup.write_user_data(&user_with(&[(&folder, true)]));
    let before = file_manager_windows();
    let l = setup.start();
    l.summon();
    l.search("资料夹O3");
    press(VK_RETURN);
    l.wait_hidden("hidden");
    let opened = wait_until(Duration::from_secs(5), || !new_folder_windows(&before, &folder).is_empty());
    close_new_folder_windows(&before, &folder);
    assert!(opened, "O-03: a file manager window on the folder");
}

/// The kit's clicks: one input batch moves the pointer to the exact pixel and presses there, so a person's
/// mouse cannot move the pointer between the two. Every pixel of a band of the editor is reached exactly.
#[test]
fn the_kits_clicks_land_on_the_exact_pixel() {
    use ft_launcher_win::windows::Win32::Foundation::{POINT, RECT};
    use ft_launcher_win::windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetWindowRect};
    let _one = serial();
    let desk = Desk::new();
    let mut r = RECT::default();
    // SAFETY: plain query on the editor probe's window.
    unsafe { GetWindowRect(desk.editor, &mut r).unwrap() };
    let y0 = r.top + 60;
    for (i, x) in (r.left + 10..r.right - 10).enumerate() {
        let y = y0 + (i % 40) as i32;
        kit::pointer_to(x, y);
        let mut p = POINT::default();
        // SAFETY: plain query.
        unsafe { GetCursorPos(&mut p).unwrap() };
        assert_eq!((p.x, p.y), (x, y), "the pointer after an absolute move to ({x}, {y})");
    }
}

/// O-05: the target file is gone: a failure notice, the program goes on, and the recent area gains nothing.
#[test]
fn o05_a_missing_target_fails_visibly_and_records_nothing() {
    let _one = serial();
    let _desk = Desk::new();
    let setup = Setup::new("o05");
    let exe = setup.root.0.join("Apps").join("Chrome").join("chrome.exe");
    probe_copy(&exe);
    make_lnk(&setup.start_menu.join("Google Chrome.lnk"), &exe, "", None);
    let mut l = setup.start();
    std::fs::remove_file(&exe).unwrap();
    l.summon();
    l.search("chrome");
    press(VK_RETURN);
    let s = l.wait("O-05 notice", |s| s.notice.is_some());
    assert!(s.notice.unwrap().contains("Google Chrome"));
    assert!(wait_until(WAIT, || l.notice_shown()), "O-05: the notice is on screen");
    assert!(l.alive());
    l.summon();
    l.clear();
    let s = l.state();
    assert!(s.section("Recent").is_empty(), "O-05: nothing new in the recent area: {s:#?}");
    assert!(record(&setup).is_none());
}

/// O-08 through the real item menu: the file manager opens the target's folder with the target selected.
#[test]
fn o08_open_location_through_the_menu() {
    let _one = serial();
    let _desk = Desk::new();
    let setup = Setup::new("o08");
    let exe = setup.root.0.join("Apps").join("ChromeO8").join("chrome.exe");
    let folder = exe.parent().unwrap().to_path_buf();
    probe_copy(&exe);
    make_lnk(&setup.start_menu.join("Google Chrome.lnk"), &exe, "", None);
    let before = file_manager_windows();
    let l = setup.start();
    l.summon();
    l.search("chrome");
    let items = l.choose("打开所在位置");
    assert!(items.contains(&"以管理员身份运行".to_string()), "REQ-71: run as administrator for an executable");
    let mut seen = Vec::new();
    let found = wait_until(Duration::from_secs(5), || {
        seen = new_folder_windows(&before, &folder);
        seen.iter().any(|w| w.selected.len() == 1 && same_path(&w.selected[0], &exe))
    });
    close_new_folder_windows(&before, &folder);
    assert!(found, "O-08: the folder opens with the target file selected; got {seen:?}");
    assert!(record(&setup).is_none(), "open location does not start the app");
}

/// O-09: the packaged Calculator's menu has no "open location". Reads this machine's applications folder.
#[test]
fn o09_packaged_app_menu_has_no_open_location() {
    let _one = serial();
    let _desk = Desk::new();
    let mut setup = Setup::new("o09");
    setup.packaged = true;
    com();
    let calc = ft_launcher_win::sources::display_name(&ft_launcher_win::sources::app_parsing_name("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App")).unwrap();
    let l = setup.start();
    l.summon();
    let s = l.search(&calc.to_lowercase());
    assert_eq!(s.rows.first().map(|r| r.name.as_str()), Some(calc.as_str()));
    press(ft_launcher_win::windows::Win32::UI::Input::KeyboardAndMouse::VK_APPS);
    let s = l.wait("menu", |s| s.menu.is_some());
    let menu = s.menu.unwrap();
    assert!(!menu.contains(&"打开所在位置".to_string()), "O-09: {menu:?}");
    assert!(!menu.contains(&"以管理员身份运行".to_string()));
    press(VK_ESCAPE);
    l.wait_shown("menu closed", |s| s.menu.is_none());
}

/// O-10: a shortcut's own arguments and start directory apply.
#[test]
fn o10_shortcut_arguments_and_start_directory() {
    let _one = serial();
    let _desk = Desk::new();
    let setup = Setup::new("o10");
    let exe = setup.root.0.join("Apps").join("Tool").join("tool.exe");
    probe_copy(&exe);
    let work = setup.root.dir("Work");
    make_lnk(&setup.start_menu.join("Safe Tool.lnk"), &exe, "--safe", Some(&work));
    let l = setup.start();
    l.summon();
    l.search("safe tool");
    press(VK_RETURN);
    assert!(wait_until(Duration::from_secs(5), || record(&setup).is_some()), "O-10: the app started");
    let r = record(&setup).unwrap();
    close_targets();
    assert!(r.contains(&format!("cwd\t{}\n", work.display())), "O-10 start directory: {r}");
    assert!(r.contains("args\t--safe\n"), "O-10 arguments: {r}");
}

/// O-11: a user-added executable starts in its own folder.
#[test]
fn o11_user_executable_starts_in_its_folder() {
    let _one = serial();
    let _desk = Desk::new();
    let setup = Setup::new("o11");
    let tools = setup.root.dir("Tools");
    let exe = tools.join("tool.exe");
    probe_copy(&exe);
    setup.write_user_data(&user_with(&[(&exe, false)]));
    let l = setup.start();
    l.summon();
    l.search("tool");
    press(VK_RETURN);
    assert!(wait_until(Duration::from_secs(5), || record(&setup).is_some()), "O-11: the app started");
    let r = record(&setup).unwrap();
    close_targets();
    assert!(r.contains(&format!("cwd\t{}\n", tools.display())), "O-11: {r}");
}

/// N-02a: a Foo shortcut in the user Start menu and one in the public desktop, same target, different
/// arguments and start directories. One row, and Enter starts the program with the user menu's `--a` in its
/// start directory (REQ-79, REQ-73).
#[test]
fn n02a_merged_shortcuts_start_with_the_first_sources_arguments() {
    let _one = serial();
    let _desk = Desk::new();
    let mut setup = Setup::new("n02a");
    let exe = setup.root.0.join("Apps").join("Foo").join("foo.exe");
    probe_copy(&exe);
    let (a, b) = (setup.root.dir("A"), setup.root.dir("B"));
    let public = setup.root.dir("desktop-public");
    make_lnk(&setup.start_menu.join("Foo.lnk"), &exe, "--a", Some(&a));
    make_lnk(&public.join("Foo.lnk"), &exe, "--b", Some(&b));
    setup.desktop_common = Some(public);
    let l = setup.start();
    l.summon();
    let s = l.search("foo");
    assert_eq!(s.names(), vec!["Foo"], "N-02a: one row");
    press(VK_RETURN);
    assert!(wait_until(Duration::from_secs(5), || record(&setup).is_some()), "N-02a: the app started");
    let r = record(&setup).unwrap();
    close_targets();
    assert!(r.contains(&format!("cwd\t{}\n", a.display())), "N-02a start directory: {r}");
    assert!(r.contains("args\t--a\n"), "N-02a arguments: {r}");
}

/// N-03 through the real item menu: run as administrator for a shortcut to a `.bat` file and a `.cmd` user
/// item, not for a user document, a user folder or a protocol entry; the protocol entry has no "open
/// location", and pinning it works (REQ-88, REQ-76).
#[test]
fn n03_item_menus_offer_run_as_administrator_for_executables_only() {
    let _one = serial();
    let _desk = Desk::new();
    let setup = Setup::new("n03");
    let tools = setup.root.dir("Tools");
    let docs = setup.root.dir("资料");
    let bat = tools.join("run.bat");
    let cmd = tools.join("job.cmd");
    let weekly = docs.join("周报.txt");
    for f in [&bat, &cmd, &weekly] {
        std::fs::write(f, "@exit\r\n").unwrap();
    }
    make_lnk(&setup.start_menu.join("run.lnk"), &bat, "", None);
    std::fs::write(setup.desktop.join("某游戏.url"), "[InternetShortcut]\r\nURL=ms-calculator:\r\n").unwrap();
    setup.write_user_data(&user_with(&[(&cmd, false), (&weekly, false), (&docs, true)]));
    let l = setup.start();
    l.summon();
    const ADMIN: &str = "以管理员身份运行";
    const LOCATION: &str = "打开所在位置";
    let menu_of = |q: &str, name: &str| {
        l.clear();
        let s = l.search(q);
        assert_eq!(s.names().first(), Some(&name), "{q}: {:?}", s.names());
        press(ft_launcher_win::windows::Win32::UI::Input::KeyboardAndMouse::VK_APPS);
        let menu = l.wait("item menu", |s| s.menu.is_some()).menu.unwrap();
        press(VK_ESCAPE);
        l.wait_shown("menu closed", |s| s.menu.is_none());
        menu
    };
    assert!(menu_of("run", "run").contains(&ADMIN.to_string()), "N-03a");
    assert!(menu_of("job", "job.cmd").contains(&ADMIN.to_string()), "N-03c");
    assert!(!menu_of("周报", "周报.txt").contains(&ADMIN.to_string()), "N-03g file");
    assert!(!menu_of("资料", "资料").contains(&ADMIN.to_string()), "N-03g folder");
    let game = menu_of("某游戏", "某游戏");
    assert!(!game.contains(&ADMIN.to_string()) && !game.contains(&LOCATION.to_string()), "N-03f: {game:?}");
    l.choose("固定");
    l.clear();
    l.wait_shown("N-03f pinned", |s| s.menu.is_none() && s.section("Pinned") == vec!["某游戏"]);
}

/// N-03d: a `.cmd` user item starts in its own folder (REQ-73). The file starts the probe, which records the
/// start directory it inherits.
#[test]
fn n03d_a_cmd_user_item_starts_in_its_folder() {
    let _one = serial();
    let _desk = Desk::new();
    let setup = Setup::new("n03d");
    let tools = setup.root.dir("Tools");
    let probe = setup.root.0.join("Apps").join("Job").join("job-probe.exe");
    probe_copy(&probe);
    let cmd = tools.join("job.cmd");
    std::fs::write(&cmd, format!("@start \"\" \"{}\"\r\n", probe.display())).unwrap();
    setup.write_user_data(&user_with(&[(&cmd, false)]));
    let l = setup.start();
    l.summon();
    l.search("job");
    press(VK_RETURN);
    assert!(wait_until(Duration::from_secs(10), || record(&setup).is_some()), "N-03d: the file ran");
    let r = record(&setup).unwrap();
    close_targets();
    assert!(r.contains(&format!("cwd\t{}\n", tools.display())), "N-03d: {r}");
}

/// L-04 and L-05 through the real item menu: a user item whose file is gone is marked, and "remove item"
/// takes it out while another user item stays.
#[test]
fn l04_l05_broken_user_item_is_marked_and_removed_through_the_menu() {
    let _one = serial();
    let _desk = Desk::new();
    let setup = Setup::new("l04");
    let docs = setup.root.dir("资料");
    let report = docs.join("报告 2026.txt");
    let other = docs.join("chrome.txt");
    std::fs::write(&report, "x").unwrap();
    std::fs::write(&other, "x").unwrap();
    setup.write_user_data(&user_with(&[(&report, false), (&other, false)]));
    let l = setup.start();
    std::fs::remove_file(&report).unwrap();
    l.summon();
    let s = l.search("报告");
    let s = if s.rows.first().is_some_and(|r| r.broken) { s } else { l.wait("L-04 marked", |s| s.rows.first().is_some_and(|r| r.broken)) };
    assert_eq!(s.names(), vec!["报告 2026.txt"]);
    let items = l.choose("移除条目");
    assert!(items.contains(&"移除条目".to_string()));
    l.wait_shown("L-05 gone", |s| s.rows.is_empty());
    press(VK_ESCAPE);
    l.wait("cleared", |s| s.text.is_empty());
    let s = l.search("chrome");
    assert_eq!(s.names(), vec!["chrome.txt"], "L-05: the other user item stays");
}

/// L-02, L-03 and L-06 through the real item menu and alias prompt, and P-09 (pins survive a restart).
#[test]
fn l02_alias_through_the_menu_survives_a_restart_with_pins() {
    let _one = serial();
    let _desk = Desk::new();
    let setup = Setup::new("l02");
    let exe = setup.root.0.join("Apps").join("Code").join("Code.exe");
    probe_copy(&exe);
    make_lnk(&setup.start_menu.join("Visual Studio Code.lnk"), &exe, "", None);
    let l = setup.start();
    l.summon();
    l.search("vsc");
    l.choose("添加别名…");
    let mut prompt = Default::default();
    assert!(
        wait_until(WAIT, || {
            prompt = find(ft_launcher_win::dialogs::PROMPT_CLASS, "添加别名").unwrap_or_default();
            !prompt.is_invalid() && foreground() == prompt
        }),
        "the alias prompt"
    );
    type_text("编辑器");
    assert!(wait_until(WAIT, || text_of(edit_of(prompt)) == "编辑器"));
    press(VK_RETURN);
    l.wait_shown("prompt closed", |s| s.menu.is_none());
    assert!(wait_until(WAIT, || foreground() == l.hwnd), "back to the launcher");
    l.clear();
    let s = l.search("bjq");
    assert_eq!(s.names(), vec!["Visual Studio Code"], "L-02");
    assert_eq!(s.rows[0].alias, "编辑器", "L-02: the alias shows");
    l.clear();
    let s = l.search("vsc");
    assert_eq!(s.names(), vec!["Visual Studio Code"], "L-03");
    l.choose("固定");
    l.wait_shown("pinned", |s| s.menu.is_none());
    l.quit();

    let l = setup.start();
    l.summon();
    let s = l.state();
    assert_eq!(s.section("Pinned"), vec!["Visual Studio Code"], "P-09");
    let s = l.search("bjq");
    assert_eq!(s.names(), vec!["Visual Studio Code"], "L-06");
    assert_eq!(s.rows[0].alias, "编辑器");
}

/// REQ-58 through the real window menu (Ctrl+M): clearing the usage history empties the recent area.
#[test]
fn clear_history_through_the_window_menu() {
    let _one = serial();
    let _desk = Desk::new();
    let setup = Setup::new("clear");
    let exe = setup.root.0.join("Apps").join("Tool").join("tool.exe");
    probe_copy(&exe);
    make_lnk(&setup.start_menu.join("Tool.lnk"), &exe, "", None);
    let l = setup.start();
    l.summon();
    l.search("tool");
    press(VK_RETURN);
    assert!(wait_until(Duration::from_secs(5), || record(&setup).is_some()));
    close_targets();
    l.summon();
    l.clear();
    l.wait("recent", |s| s.section("Recent") == vec!["Tool"]);
    chord(VK_CONTROL, ft_launcher_win::windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY(u16::from(b'M')));
    let s = l.wait("window menu", |s| s.menu.is_some());
    let menu = s.menu.unwrap();
    assert_eq!(menu, vec!["添加文件…", "添加文件夹…", "清空使用历史"]);
    for _ in 0..3 {
        press(VK_DOWN);
    }
    press(VK_RETURN);
    l.wait_shown("REQ-58 recent empty", |s| s.menu.is_none() && s.section("Recent").is_empty());
}

/// REQ-71: a click on a row opens it, as Enter does.
#[test]
fn a_click_on_a_row_opens_it() {
    let _one = serial();
    let _desk = Desk::new();
    let setup = Setup::new("click");
    let exe = setup.root.0.join("Apps").join("Tool").join("tool.exe");
    probe_copy(&exe);
    make_lnk(&setup.start_menu.join("Tool.lnk"), &exe, "", None);
    let l = setup.start();
    l.summon();
    l.search("tool");
    let dpi = ft_launcher_win::monitors::enumerate().infos[0].dpi;
    click_client(l.hwnd, dpi.px(200), dpi.px(56 + 22), false);
    l.wait_hidden("hidden");
    assert!(wait_until(Duration::from_secs(5), || record(&setup).is_some()), "the row opened");
    close_targets();
}

/// U-05 with the packaged apps on: the window can be summoned and typed into right after start; entries
/// found once their source is ready.
#[test]
fn u05_summon_and_type_right_after_start() {
    let _one = serial();
    let _desk = Desk::new();
    let mut setup = Setup::new("u05");
    setup.packaged = true;
    let exe = setup.root.0.join("Apps").join("Tool").join("tool.exe");
    probe_copy(&exe);
    make_lnk(&setup.start_menu.join("Tool.lnk"), &exe, "", None);
    let t = Instant::now();
    let l = setup.launch();
    hotkey();
    l.wait_shown("U-05 summoned", |_| true);
    println!("U-05: shown {:?} after start", t.elapsed());
    type_text("tool");
    l.wait("U-05: found", |s| s.text == "tool" && s.names().contains(&"Tool"));
    com();
    let calc = ft_launcher_win::sources::display_name(&ft_launcher_win::sources::app_parsing_name("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App")).unwrap();
    press(VK_ESCAPE);
    type_text(&calc.to_lowercase());
    l.wait_for(Duration::from_secs(10), "U-05: the packaged app is found once ready", |s| s.names().contains(&calc.as_str()));
}

/// PERF-08: 20 characters typed in one burst are all taken, the final view is for the whole input, and it
/// arrives within the PERF-02 limit of the last character.
#[test]
fn perf08_twenty_fast_characters() {
    let _one = serial();
    let desk = Desk::new();
    let setup = Setup::new("perf08");
    let exe = setup.root.0.join("Apps").join("Tool").join("tool.exe");
    probe_copy(&exe);
    make_lnk(&setup.start_menu.join("abcdefghij klmnopqrst.lnk"), &exe, "", None);
    let l = setup.start();
    l.summon();
    let q = "abcdefghij klmnopqrs";
    assert_eq!(q.chars().count(), 20);
    type_burst(q);
    let t = Instant::now();
    let mut s = None;
    while t.elapsed() < WAIT {
        s = l.try_state().filter(|s| s.text == q && s.names() == vec!["abcdefghij klmnopqrst"]);
        if s.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let took = t.elapsed();
    let last = l.try_state();
    assert!(s.is_some(), "PERF-08: every character taken and the view for the whole input; last state {last:#?}");
    assert!(took <= TENTH, "PERF-08: the update after the last character took {took:?}");
    assert_eq!(text_of(l.edit()), q);
    assert_eq!(desk.editor_text(), "", "PERF-08: nothing went to the editor");
}

/// 02-clipboard phase 6b: the history mode shown. Each history test saves the operator's clipboard text first and
/// puts it back last (plan 4.1); its own copies are made by this test process into the kit's temporary data
/// folder. The take, pin, delete and the menus are phase 6c's: the vectors that end in a take run up to it, as
/// each test says.
mod history {
    use super::*;
    use ft_launcher_win::app::{WM_TEST_FRONT, WM_TEST_HOLD};
    use ft_launcher_win::windows::Win32::Foundation::HWND;
    use ft_launcher_win::windows::Win32::UI::Input::KeyboardAndMouse::{VK_TAB, VK_UP};

    fn value(h: HWND) -> Option<isize> {
        Some(h.0 as isize)
    }

    /// Starts the program and gives its clipboard thread time to begin listening; nothing on the clipboard at
    /// start is collected (the engine's rule).
    fn start(setup: &Setup) -> Launcher {
        let l = setup.start();
        std::thread::sleep(Duration::from_millis(400));
        l
    }

    /// Copies these texts, oldest first, as another program would.
    fn copy_all(texts: &[&str]) {
        for t in texts {
            copy_text(t);
        }
    }

    fn row_texts(s: &State) -> Vec<&str> {
        s.hrows.iter().map(|r| r.text.as_str()).collect()
    }

    /// A second editor left of the history window, which is centred, and below the desk's editor.
    fn second_editor() -> Editor {
        Editor::new("e2", 20, 330)
    }

    /// What the memory probe of the test build (`WM_MEMPROBE`) reports: the private bytes, and the sizes of the
    /// private regions outside the heaps, stacks and images (where a picture the renderer keeps would be), largest
    /// first.
    struct Probe {
        private: usize,
        others: Vec<usize>,
    }

    fn probe(l: &Launcher, setup: &Setup) -> Probe {
        let file = setup.data.join("memprobe.txt");
        let _ = std::fs::remove_file(&file);
        send_to(l.hwnd, ft_launcher_win::memprobe::WM_MEMPROBE, 0);
        let text = std::fs::read_to_string(&file).expect("the probe's report");
        let second = |rest: &str| rest.split(' ').nth(1).and_then(|n| n.parse().ok());
        let private = text.lines().find_map(|line| line.strip_prefix("private ").and_then(second)).expect("private bytes");
        let mut others: Vec<usize> = text.lines().filter_map(|line| line.strip_prefix("other ").and_then(second)).collect();
        others.sort_unstable_by(|a, b| b.cmp(a));
        Probe { private, others }
    }

    fn memprobe(l: &Launcher, setup: &Setup) -> Vec<usize> {
        probe(l, setup).others
    }

    fn log_of(setup: &Setup) -> String {
        std::fs::read_to_string(setup.data.join("launcher.log")).unwrap_or_default()
    }

    /// CW-01 and CW-02: the first keys after the hotkey reach the search box; the hotkey again hides it and the
    /// editor, the origin, has the focus again; the clipboard is unchanged.
    #[test]
    fn cw_01_cw_02_the_history_takes_the_first_keys_and_the_hotkey_toggles_back() {
        let _one = serial();
        let _clip = Clipboard::save();
        let desk = Desk::new();
        let setup = Setup::new("cw01");
        let l = start(&setup);
        copy_text("cw01 seed");
        desk.focus_editor();
        history_hotkey_then_text("abc");
        let s = l.wait_shown("CW-01 text", |s| s.mode == "history" && s.htext == "abc");
        assert_eq!(text_of(l.edit()), "abc", "CW-01: the search box");
        assert_eq!(desk.editor_text(), "", "CW-01: the editor got none of the characters");
        assert_eq!(s.origin, value(desk.editor), "CW-01: the origin is the editor");
        let before = clipboard_units();
        history_hotkey();
        l.wait_hidden("CW-02 hidden");
        assert!(wait_until(WAIT, || foreground() == desk.editor), "CW-02: the editor has the focus again; {}", desk_report());
        assert_eq!(l.state().mode, "hidden");
        assert_eq!(clipboard_units(), before, "CW-02: the clipboard is unchanged");
    }

    /// CW-03: Esc clears the box first, then hides.
    #[test]
    fn cw_03_escape_clears_then_hides() {
        let _one = serial();
        let _clip = Clipboard::save();
        let desk = Desk::new();
        let setup = Setup::new("cw03");
        let l = start(&setup);
        l.history();
        type_text("abc");
        l.wait("CW-03 typed", |s| s.htext == "abc");
        press(VK_ESCAPE);
        l.wait("CW-03 cleared", |s| s.htext.is_empty());
        assert!(l.shown(), "CW-03: still shown after the first Esc");
        press(VK_ESCAPE);
        l.wait_hidden("CW-03 hidden");
        assert!(wait_until(WAIT, || foreground() == desk.editor), "CW-03: back to the editor");
    }

    /// CW-04: a click elsewhere hides it; the clipboard is unchanged.
    #[test]
    fn cw_04_a_click_elsewhere_hides() {
        let _one = serial();
        let _clip = Clipboard::save();
        let desk = Desk::new();
        let setup = Setup::new("cw04");
        let l = start(&setup);
        copy_text("cw04 seed");
        l.history();
        let before = clipboard_units();
        click_client(desk.editor, 200, 100, false);
        l.wait_hidden("CW-04 hidden");
        assert_eq!(clipboard_units(), before, "CW-04: the clipboard is unchanged");
    }

    /// CW-05 (REQ-250): each summon starts with an empty box, 全部 and the first row.
    #[test]
    fn cw_05_each_summon_starts_empty_on_all_with_the_first_row() {
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let setup = Setup::new("cw05");
        let l = start(&setup);
        copy_all(&["abc one", "abc two", "other"]);
        l.history();
        l.wait("CW-05 three rows", |s| s.hrows.len() == 3);
        type_text("abc");
        l.wait("CW-05 searched", |s| s.htext == "abc" && s.hrows.len() == 2);
        press(VK_TAB);
        press(VK_TAB);
        l.wait("CW-05 filter 图片", |s| s.hfilter == "Image");
        history_hotkey();
        l.wait_hidden("CW-05 hidden");
        l.history();
        let s = l.wait("CW-05 fresh", |s| s.htext.is_empty() && s.hfilter == "All" && s.hrows.len() == 3);
        assert_eq!(s.hselected, Some(0), "CW-05: the first row");
        assert_eq!(text_of(l.edit()), "");
    }

    /// CW-06 up to the take (the take is phase 6c's): from the input window to the history in one step, the
    /// origin still the editor.
    #[test]
    fn cw_06_from_the_input_window_to_the_history_the_origin_is_the_editor() {
        let _one = serial();
        let _clip = Clipboard::save();
        let desk = Desk::new();
        let setup = Setup::new("cw06");
        let l = start(&setup);
        copy_text("hello");
        l.summon();
        history_hotkey();
        let s = l.wait_shown("CW-06 the history", |s| s.mode == "history" && s.hrows.len() == 1);
        assert_eq!(s.origin, value(desk.editor), "CW-06: the origin is the editor, not the input window");
        assert_eq!(row_texts(&s), vec!["hello"]);
        assert!(wait_until(WAIT, || foreground() == l.hwnd), "CW-06: the history in front");
    }

    /// CW-07 (REQ-254): no taskbar button and no Alt+Tab entry while the history is shown.
    #[test]
    fn cw_07_no_taskbar_button_and_no_alt_tab_entry() {
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let setup = Setup::new("cw07");
        let l = start(&setup);
        l.history();
        // SAFETY: plain query.
        let ex = unsafe { GetWindowLongPtrW(l.hwnd, GWL_EXSTYLE) } as u32;
        assert_ne!(ex & WS_EX_TOOLWINDOW.0, 0, "CW-07: a tool window");
        assert_eq!(ex & WS_EX_APPWINDOW.0, 0, "CW-07: not an app window");
    }

    /// CW-08 (REQ-256): an empty history shows its empty state.
    #[test]
    fn cw_08_an_empty_history_shows_its_empty_state() {
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let setup = Setup::new("cw08");
        let l = start(&setup);
        l.history();
        let s = l.wait("CW-08 empty", |s| s.hstatus.is_some());
        assert_eq!(s.hstatus.as_deref(), Some("剪贴板历史为空"));
        assert!(s.hrows.is_empty());
    }

    /// CW-09 (REQ-249): the history hotkey is taken; the program starts and says so.
    #[test]
    fn cw_09_a_taken_history_hotkey_is_reported() {
        let _one = serial();
        let _desk = Desk::new();
        // SAFETY: a thread hotkey of this test process, released below.
        let taken = unsafe { RegisterHotKey(None, 0x3F01, MOD_CONTROL | MOD_ALT | MOD_SHIFT, 0x7A) }.is_ok();
        assert!(taken, "the test could take the history hotkey first");
        let setup = Setup::new("cw09");
        let mut l = setup.start();
        let s = l.wait("CW-09 notice", |s| s.notice.is_some());
        // SAFETY: releasing the hotkey taken above.
        unsafe {
            let _ = UnregisterHotKey(None, 0x3F01);
        }
        let notice = s.notice.unwrap();
        assert!(notice.contains("Ctrl+Alt+Shift+F11") && notice.contains("剪贴板历史"), "CW-09: {notice}");
        assert!(wait_until(WAIT, || l.notice_shown()), "CW-09: the notice is on screen");
        assert!(l.alive(), "CW-09: the program keeps running");
    }

    /// CW-10 (REQ-258): a copy while shown puts the new item first and keeps the highlight on the same item.
    #[test]
    fn cw_10_a_copy_while_shown_keeps_the_highlighted_item() {
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let setup = Setup::new("cw10");
        let l = start(&setup);
        copy_all(&["one", "two", "three", "four", "five"]);
        l.history();
        l.wait("CW-10 five rows", |s| s.hrows.len() == 5);
        press(VK_DOWN);
        press(VK_DOWN);
        let s = l.wait("CW-10 third", |s| s.hselected == Some(2));
        assert_eq!(s.hrows[2].text, "three");
        copy_text("six");
        let s = l.wait("CW-10 six rows", |s| s.hrows.len() == 6);
        assert_eq!(s.hrows[0].text, "six", "CW-10: the new item first");
        assert_eq!(s.hselected, Some(3), "CW-10: the same item, now the fourth row");
        assert_eq!(s.hrows[3].text, "three");
        assert!(l.shown());
    }

    /// CW-11 (REQ-263): the preview counts code points.
    #[test]
    fn cw_11_the_preview_counts_code_points() {
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let setup = Setup::new("cw11");
        let l = start(&setup);
        copy_text("甲\u{20000}\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}");
        l.history();
        let s = l.wait("CW-11 preview", |s| s.hpreview.as_deref().is_some_and(|p| p.contains("\tlines\t")));
        let p = s.hpreview.unwrap();
        assert!(p.contains("  ·  7 个字符"), "CW-11: {p}");
    }

    /// CW-12 up to the take (the take is phase 6c's): shown without the focus with E2 in front, the hotkey
    /// brings the history back as it was, the next character reaches it, and E2 becomes the origin. The history
    /// is kept shown without the focus by the test build's hold message, then a click on E2.
    #[test]
    fn cw_12_the_history_without_the_focus_comes_back_and_takes_e2_as_origin() {
        let _one = serial();
        let _clip = Clipboard::save();
        let desk = Desk::new();
        let e2 = second_editor();
        let setup = Setup::new("cw12");
        let l = start(&setup);
        copy_text("hello");
        desk.focus_editor();
        l.history();
        type_text("he");
        let s = l.wait("CW-12 typed", |s| s.htext == "he" && s.hrows.len() == 1);
        assert_eq!(s.origin, value(desk.editor), "CW-12: E1 is the origin at first");
        assert_eq!(send_to(l.hwnd, WM_TEST_HOLD, 0), 1);
        click_client(e2.hwnd, 200, 100, false);
        assert!(wait_until(WAIT, || foreground() == e2.hwnd), "CW-12: E2 in front; {}", desk_report());
        assert!(l.shown(), "CW-12: the history stays shown without the focus");
        history_hotkey_then_text("l");
        let s = l.wait_shown("CW-12 back", |s| s.htext == "hel");
        assert!(wait_until(WAIT, || foreground() == l.hwnd), "CW-12: the history in front again");
        assert_eq!(e2.text(), "", "CW-12: the l did not reach E2");
        assert_eq!(desk.editor_text(), "");
        assert_eq!(row_texts(&s), vec!["hello"], "CW-12: the list is kept");
        assert_eq!(s.origin, value(e2.hwnd), "CW-12: E2 is the origin now");
    }

    /// CW-13 up to the take (the take and REQ-282's notice are phase 6c's): with a window of FinalTools in front,
    /// the hotkey brings the history back and there is no origin any more. The window of FinalTools is the test
    /// build's front window.
    #[test]
    fn cw_13_with_a_window_of_finaltools_in_front_the_history_comes_back_without_an_origin() {
        let _one = serial();
        let _clip = Clipboard::save();
        let desk = Desk::new();
        let setup = Setup::new("cw13");
        let l = start(&setup);
        copy_text("hello");
        desk.focus_editor();
        let s = l.history();
        assert_eq!(s.origin, value(desk.editor));
        assert_eq!(send_to(l.hwnd, WM_TEST_FRONT, 0), 1);
        assert!(wait_until(WAIT, || class_of(foreground()) == "FinalTools.TestFront"), "CW-13: our own window in front; {}", desk_report());
        assert!(l.shown(), "CW-13: the history stays shown");
        history_hotkey();
        assert!(wait_until(WAIT, || foreground() == l.hwnd), "CW-13: the history has the focus again");
        let s = l.wait_shown("CW-13 no origin", |s| s.origin.is_none());
        assert_eq!(s.mode, "history");
        send_to(l.hwnd, WM_TEST_FRONT, 1);
        press(VK_ESCAPE);
        l.wait_hidden("CW-13 hidden");
        assert_eq!(desk.editor_text(), "", "CW-13: E1's document is unchanged");
    }

    /// CW-14 (REQ-255, WIN-204): the input window shown with `abc`, the gate refusing: the history hotkey
    /// switches nothing and the next key reaches the input box. The gate is the test build's gate file.
    #[test]
    fn cw_14_a_refused_switch_leaves_the_input_window_as_it_is() {
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let setup = Setup::new("cw14");
        let l = start(&setup);
        l.summon();
        l.search("abc");
        std::fs::write(&setup.gate, "").unwrap();
        history_hotkey_then_text("d");
        let s = l.wait_shown("CW-14 abcd", |s| s.text == "abcd");
        std::fs::remove_file(&setup.gate).unwrap();
        assert_eq!(s.mode, "launcher", "CW-14: the history did not appear");
        assert_eq!(foreground(), l.hwnd, "CW-14: the focus stayed");
    }

    /// The code owner's ruling of 2026-12-06, the mirror of CW-14: the history shown with `ab`, the gate
    /// refusing: the launcher's hotkey switches nothing and the next key reaches the search box.
    #[test]
    fn owners_ruling_2026_12_06_a_refused_switch_leaves_the_history_as_it_is() {
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let setup = Setup::new("mirror");
        let l = start(&setup);
        l.history();
        type_text("ab");
        l.wait("typed", |s| s.htext == "ab");
        std::fs::write(&setup.gate, "").unwrap();
        hotkey_then_text(FIRST_KEY_GAP, "c");
        let s = l.wait_shown("abc", |s| s.htext == "abc");
        std::fs::remove_file(&setup.gate).unwrap();
        assert_eq!(s.mode, "history", "the input window did not appear");
        assert_eq!(foreground(), l.hwnd);
    }

    /// The code owner's ruling of 2026-12-06: the history shown without the focus, the gate refusing: its hotkey
    /// leaves it where it is, behind E2, with the origin it had.
    #[test]
    fn owners_ruling_2026_12_06_a_refused_refocus_leaves_the_history_where_it_is() {
        let _one = serial();
        let _clip = Clipboard::save();
        let desk = Desk::new();
        let e2 = second_editor();
        let setup = Setup::new("refocus");
        let l = start(&setup);
        desk.focus_editor();
        l.history();
        type_text("x");
        l.wait("typed", |s| s.htext == "x");
        assert_eq!(send_to(l.hwnd, WM_TEST_HOLD, 0), 1);
        click_client(e2.hwnd, 200, 100, false);
        assert!(wait_until(WAIT, || foreground() == e2.hwnd), "E2 in front");
        std::fs::write(&setup.gate, "").unwrap();
        history_hotkey();
        std::thread::sleep(Duration::from_millis(500));
        std::fs::remove_file(&setup.gate).unwrap();
        assert_eq!(foreground(), e2.hwnd, "not brought to the front");
        let s = l.state();
        assert!(l.shown() && s.mode == "history" && s.htext == "x", "left as it was");
        assert_eq!(s.origin, value(desk.editor), "the origin is unchanged");
        assert_eq!(e2.text(), "");
    }

    /// REQ-249, the code owner's ruling of 2026-12-06: equal hotkeys at start; the launcher keeps its hotkey, the
    /// history's is not registered, and the user is told to change it.
    #[test]
    fn req_249_owners_ruling_2026_12_06_equal_hotkeys_at_start_the_launcher_keeps_its_hotkey() {
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let mut setup = Setup::new("equal");
        setup.history_hotkey = HOTKEY;
        let l = start(&setup);
        let s = l.wait("notice", |s| s.notice.is_some());
        let notice = s.notice.unwrap();
        assert!(notice.contains("相同") && notice.contains("Ctrl+Alt+Shift+F9"), "{notice}");
        let s = l.summon();
        assert_eq!(s.mode, "launcher", "the hotkey summons the input window");
        assert!(
            wait_until(WAIT, || log_of(&setup).contains("equals the launcher's; not registered")),
            "the history hotkey is not registered"
        );
    }

    /// CN-01 to CN-06 (REQ-273, REQ-274): the highlight moves, wraps and goes to the first row of a new result;
    /// typing after an arrow goes to the box; a click on a row highlights it and the preview shows it.
    #[test]
    fn cn_01_to_cn_06_the_highlight_moves_wraps_and_follows_the_list() {
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let setup = Setup::new("cn");
        let l = start(&setup);
        copy_all(&["e five", "d four", "c three", "b two", "a one"]);
        l.history();
        l.wait("five rows", |s| s.hrows.len() == 5 && s.hselected == Some(0));
        press(VK_DOWN);
        l.wait("CN-01", |s| s.hselected == Some(1));
        for _ in 0..3 {
            press(VK_DOWN);
        }
        l.wait("on 5", |s| s.hselected == Some(4));
        press(VK_DOWN);
        l.wait("CN-02 wraps to 1", |s| s.hselected == Some(0));
        press(VK_UP);
        l.wait("CN-03 wraps to 5", |s| s.hselected == Some(4));
        press(VK_UP);
        press(VK_UP);
        l.wait("on 3", |s| s.hselected == Some(2));
        type_text("o");
        let s = l.wait("CN-04 the first of the new result", |s| s.htext == "o" && s.hrows.len() == 3);
        assert_eq!(s.hselected, Some(0), "CN-04");
        press(VK_ESCAPE);
        l.wait("cleared", |s| s.htext.is_empty() && s.hrows.len() == 5);
        press(VK_DOWN);
        type_text("x");
        l.wait("CN-05 x in the box", |s| s.htext == "x");
        press(VK_ESCAPE);
        let s = l.wait("cleared again", |s| s.htext.is_empty() && s.hrows.len() == 5 && s.hselected == Some(0));
        let before = clipboard_units();
        // CN-06: a click on the fourth row.
        let dpi = ft_launcher_win::monitors::enumerate().infos[s.hplace[0] as usize].dpi;
        click_client(l.hwnd, dpi.px(120), dpi.px(56 + 3 * 44 + 22), false);
        let s = l.wait("CN-06 the fourth", |s| s.hselected == Some(3));
        assert_eq!(s.hrows[3].text, "d four");
        l.wait("CN-06 the preview", |s| s.hpreview.as_deref().is_some_and(|p| p.ends_with("\td four")));
        assert!(l.shown(), "CN-06: still shown");
        assert_eq!(clipboard_units(), before, "CN-06: the clipboard is unchanged");
    }

    /// CK-17 (REQ-216, REQ-245, REQ-262): a file list with a path gone at copy time: the row counts one file, the
    /// preview marks the gone path and says nothing of its kind.
    #[test]
    fn ck_17_a_path_gone_at_copy_time_is_marked_gone_and_not_counted() {
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let setup = Setup::new("ck17");
        let l = start(&setup);
        let dir = setup.root.dir("t");
        let a = dir.join("a.txt");
        std::fs::write(&a, "a").unwrap();
        let none = dir.join("none.txt");
        copy_files(&[&a.display().to_string(), &none.display().to_string()]);
        l.history();
        let s = l.wait("CK-17 row", |s| s.hrows.len() == 1);
        assert_eq!(s.hrows[0].kind, "文件");
        assert_eq!(s.hrows[0].text, "a.txt  等 2 项：1 个文件", "CK-17: the summary");
        let s = l.wait("CK-17 preview", |s| s.hpreview.as_deref().is_some_and(|p| p.contains("\tlines\t")));
        let p = s.hpreview.unwrap();
        assert!(p.contains(&format!("{}（文件）", a.display())), "CK-17: a.txt is a file: {p}");
        assert!(p.contains(&format!("{}（已失效）", none.display())), "CK-17: none.txt gone, no kind: {p}");
    }

    /// CQ-20, CQ-26, CQ-27, CQ-31 and CQ-32 on the real window (a smoke test; the matcher's own vectors are pure
    /// tests).
    #[test]
    fn cq_20_26_27_31_32_rows_show_their_hits() {
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let setup = Setup::new("cq");
        let l = start(&setup);
        let dir = setup.root.dir("q");
        let zb = dir.join("周报.xlsx");
        std::fs::write(&zb, "x").unwrap();
        let readme = dir.join("readme.md");
        let a1 = dir.join("alpha-1.txt");
        let a2 = dir.join("alpha-2.txt");
        for f in [&readme, &a1, &a2] {
            std::fs::write(f, "x").unwrap();
        }
        copy_text("微信");
        copy_files(&[&zb.display().to_string()]);
        copy_text(&format!("{}needle", "甲".repeat(500)));
        copy_files(&[&readme.display().to_string(), &a1.display().to_string(), &a2.display().to_string()]);
        let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        copy_files(&[&format!("{drive}\\")]);
        copy_files(&["\\\\server\\share\\"]);
        l.history();
        let s = l.wait("all rows", |s| s.hrows.len() == 6 && s.hrows.iter().all(|r| !r.text.is_empty()));
        assert!(row_texts(&s).iter().any(|t| t.starts_with(&format!("{drive}\\"))), "CQ-32: {:?}", row_texts(&s));
        assert!(row_texts(&s).contains(&"\\\\server\\share"), "CQ-32: {:?}", row_texts(&s));
        // CQ-20: the fragment with needle, marked.
        let s = l.history_search("needle");
        assert_eq!(s.hrows.len(), 1);
        let r = &s.hrows[0];
        assert!(r.text.starts_with('…') && r.text.contains("needle"), "CQ-20: {}", r.text);
        let at = r.text.chars().position(|c| c == 'n').unwrap() as u32;
        assert_eq!(r.marks, (at..at + 6).collect::<Vec<_>>(), "CQ-20 marks");
        press(VK_ESCAPE);
        // CQ-26: 微信 by its initials.
        let s = l.history_search("wx");
        let r = s.hrows.iter().find(|r| r.text == "微信").expect("CQ-26 hit");
        assert_eq!(r.marks, vec![0, 1], "CQ-26 marks");
        press(VK_ESCAPE);
        // CQ-27: 周报.xlsx.
        let s = l.history_search("zb");
        let r = s.hrows.iter().find(|r| r.text.starts_with("周报.xlsx")).expect("CQ-27 hit");
        assert_eq!(r.marks, vec![0, 1], "CQ-27 marks");
        press(VK_ESCAPE);
        // CQ-31: the first name that hits.
        let s = l.history_search("alpha");
        assert_eq!(s.hrows.len(), 1);
        assert!(s.hrows[0].text.starts_with("alpha-1.txt"), "CQ-31: {}", s.hrows[0].text);
        assert_eq!(s.hrows[0].marks, vec![0, 1, 2, 3, 4], "CQ-31 marks");
        press(VK_ESCAPE);
        // CQ-32: the drive and the share each hit by their own query only.
        let s = l.history_search(&format!("{}\\", drive.to_lowercase()));
        assert_eq!(s.hrows.len(), 1, "CQ-32 drive: {:?}", row_texts(&s));
        assert!(s.hrows[0].text.starts_with(&format!("{drive}\\")));
        press(VK_ESCAPE);
        let s = l.history_search("share");
        assert_eq!(row_texts(&s), vec!["\\\\server\\share"], "CQ-32 share");
    }

    /// CK-04 shown (REQ-261, REQ-263): a 640 × 480 picture is an image row in the normal zone with a thumbnail;
    /// the preview shows the picture fitted into the pane and gives its size.
    #[test]
    fn ck_04_a_picture_row_has_a_thumbnail_and_the_preview_shows_it() {
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let setup = Setup::new("ck04");
        let l = start(&setup);
        copy_picture(640, 480, 7);
        assert_eq!(clipboard_text(), None, "the copy has no text");
        l.history();
        let s = l.wait("CK-04 row", |s| s.hrows.len() == 1 && s.hrows[0].thumb);
        assert_eq!((s.hrows[0].kind.as_str(), s.hrows[0].zone.as_str()), ("图片", "Normal"));
        let s = l.wait("CK-04 preview", |s| s.hpreview.as_deref().is_some_and(|p| p.contains("\tpicture\t")));
        let p = s.hpreview.unwrap();
        assert!(p.contains("640 × 480"), "CK-04: the size: {p}");
        let f: Vec<&str> = p.split('\t').collect();
        let (w, h): (u32, u32) = (f[3].parse().unwrap(), f[4].parse().unwrap());
        assert!(w <= 640 && h <= 480 && w > 0 && (w * 480).abs_diff(h * 640) <= 640, "fitted with its aspect: {w} × {h}");
    }

    /// CR-06 (REQ-202, REQ-259): the source application is the one in front at the copy.
    #[test]
    fn cr_06_the_row_shows_the_application_in_front_at_the_copy() {
        let _one = serial();
        let _clip = Clipboard::save();
        let desk = Desk::new();
        let setup = Setup::new("cr06");
        let l = start(&setup);
        desk.focus_editor();
        copy_text("from-a");
        l.history();
        let s = l.wait("CR-06 row", |s| s.hrows.len() == 1);
        assert!(s.hrows[0].source.contains("ft-probe"), "CR-06: {:?}", s.hrows[0].source);
    }

    /// D-01 for the history window (WIN-201): inside the work area of the monitor under the pointer, centred, its
    /// width 760 logical units at the monitor's scale.
    #[test]
    fn d01_history_pointer_monitor_placement() {
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let setup = Setup::new("hd01");
        let l = start(&setup);
        l.history();
        let rc = rect_of(l.hwnd);
        let mons = ft_launcher_win::monitors::enumerate();
        let at = mons.place_input(ft_launcher_win::monitors::Monitors::pointer_now());
        let m = &mons.infos[at.pointer_monitor];
        let w = &m.work;
        assert!(rc.left >= w.left && rc.top >= w.top && rc.right <= w.right && rc.bottom <= w.bottom, "D-01 inside the work area: {rc:?} {w:?}");
        assert!(((rc.left + rc.right) - (w.left + w.right)).abs() <= 2, "D-01 centred");
        assert_eq!(rc.right - rc.left, m.dpi.px(760).min(w.width()), "W x scale");
    }

    /// D-06 and REQ-257 for the history window: never dragged it is centred on the primary monitor; it comes
    /// back where it was dropped; the input window's place is its own.
    #[test]
    fn d06_history_remembers_its_own_position() {
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let mons = ft_launcher_win::monitors::enumerate();
        let m = *mons.infos.iter().find(|m| m.primary).unwrap();
        let mut setup = Setup::new("hd06");
        setup.settings.summon_position = SummonPosition::Remembered;
        let l = start(&setup);
        l.summon();
        let launcher = rect_of(l.hwnd);
        press(VK_ESCAPE);
        l.wait_hidden("launcher hidden");
        l.history();
        let before = rect_of(l.hwnd);
        let w = m.work;
        assert!(((before.left + before.right) - (w.left + w.right)).abs() <= 2, "never dragged: centred on the primary monitor: {before:?}");
        drag(before.left + m.dpi.px(6), before.top + m.dpi.px(30), -200, 60);
        let after = l.wait("dragged", |s| s.hplace.get(1).is_some_and(|x| *x != before.left));
        assert_eq!((after.hplace[1], after.hplace[2]), (before.left - 200, before.top + 60));
        press(VK_ESCAPE);
        l.wait_hidden("history hidden");
        l.history();
        let again = rect_of(l.hwnd);
        assert_eq!((again.left, again.top), (before.left - 200, before.top + 60), "D-06: the same place");
        press(VK_ESCAPE);
        l.wait_hidden("hidden");
        l.summon();
        let launcher_again = rect_of(l.hwnd);
        assert_eq!((launcher_again.left, launcher_again.top), (launcher.left, launcher.top), "the input window's place is its own");
    }

    /// CM-05 and WIN-203 on one monitor: a work area smaller than the window. The window shrinks to fit inside it
    /// and drops the preview, and the list can still be browsed and searched (the take is phase 6c's). The small
    /// work area is the test build's cut of every work area to 500 × 300 pixels.
    #[test]
    fn cm_05_a_small_work_area_shrinks_the_history_window() {
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let mut setup = Setup::new("cm05");
        setup.work_area = Some((500, 300));
        let l = start(&setup);
        copy_all(&["test", "other one", "other two"]);
        let s = l.history();
        let rc = rect_of(l.hwnd);
        let mons = ft_launcher_win::monitors::enumerate();
        let m = &mons.infos[s.hplace[0] as usize];
        let (right, bottom) = ((m.work.left + 500).min(m.work.right), (m.work.top + 300).min(m.work.bottom));
        assert!(rc.left >= m.work.left && rc.top >= m.work.top && rc.right <= right && rc.bottom <= bottom, "CM-05 inside: {rc:?}");
        let s = l.wait("rows", |s| s.hrows.len() == 3);
        assert_eq!(s.hplace[6], 0, "WIN-203: no preview pane");
        assert!(s.hplace[5] < 9, "WIN-203: fewer rows");
        press(VK_DOWN);
        l.wait("browsed", |s| s.hselected == Some(1));
        let s = l.history_search("test");
        assert_eq!(row_texts(&s), vec!["test"]);
    }

    /// Twelve texts for the memory vectors: Chinese and Latin, short and long, and one of 40 lines for the preview.
    fn twelve_texts() -> Vec<String> {
        let long = (1..=40).map(|k| format!("第{k}行：会议纪要与记事本 line {k} of the preview\n")).collect::<Vec<_>>().concat();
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

    /// PERF-208 and plan 1.6's hide from the history mode, the renderer diagnostic of plan 1.8 S2. The baseline is
    /// the launcher hidden after a summon, once its own block has gone back (6.5 s). While the history is shown the
    /// rasteriser holds one private block of 4 MB or more outside the heaps; sampled from 4.5 s after a hide from
    /// the history mode, there is none, and the private bytes are at most the baseline plus S2's 1.5 MB. With no
    /// release at the hide, or the 1 × 1 frame of design.md section 4 instead, the rasteriser's per-thread scratch
    /// stays (6 to 12 MB at twelve rows) and this fails.
    #[test]
    fn perf_208_after_a_history_hide_no_rasteriser_block_of_the_history_size_stays() {
        const FOUR_MB: usize = 4 * 1024 * 1024;
        const S2_LINE: usize = 1536 * 1024;
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let setup = Setup::new("perf208");
        let l = start(&setup);
        l.summon();
        press(VK_ESCAPE);
        l.wait_hidden("hidden");
        let texts = twelve_texts();
        for t in &texts {
            copy_text(t);
        }
        std::thread::sleep(Duration::from_millis(6500));
        let base = probe(&l, &setup).private;
        let large = |sizes: &[usize]| sizes.iter().copied().filter(|b| *b >= FOUR_MB).collect::<Vec<_>>();
        l.history();
        l.wait("rows", |s| s.hrows.len() == texts.len());
        let shown = memprobe(&l, &setup);
        eprintln!("PERF-208 shown: {:?}", &shown[..shown.len().min(4)]);
        assert_eq!(large(&shown).len(), 1, "the probe sees the history-size block while shown: {shown:?}");
        press(VK_ESCAPE);
        l.wait_hidden("hidden");
        let t = Instant::now();
        std::thread::sleep(Duration::from_millis(4500));
        for _ in 0..4 {
            let hidden = probe(&l, &setup);
            let at = t.elapsed().as_millis();
            eprintln!("PERF-208 {at} ms after the hide: private {} (baseline {base}); {:?}", hidden.private, &hidden.others[..hidden.others.len().min(4)]);
            assert!(large(&hidden.others).is_empty(), "PERF-208: a block of 4 MB or more stays after the hide: {:?}", hidden.others);
            assert!(
                hidden.private <= base + S2_LINE,
                "PERF-208: {at} ms after the hide the private bytes are {} against the baseline {base}, more than S2's 1.5 MB above it",
                hidden.private
            );
            std::thread::sleep(Duration::from_millis(1000));
        }
    }

    /// The launcher's result area as shown on screen: the window below its input box, as 32-bit pixels.
    fn result_area(l: &Launcher) -> Vec<u8> {
        use ft_launcher_win::windows::Win32::Graphics::Gdi::{
            BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SelectObject, BITMAPINFO,
            BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, SRCCOPY,
        };
        let (win, edit) = (rect_of(l.hwnd), rect_of(l.edit()));
        let (x, y, w, h) = (win.left, edit.bottom, win.right - win.left, win.bottom - edit.bottom);
        assert!(w > 0 && h > 0, "a result area below the input box: {win:?} {edit:?}");
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buf = vec![0u8; (w * h * 4) as usize];
        // SAFETY: device contexts and a bitmap made and released here; the buffer is sized for the bitmap.
        unsafe {
            let screen = GetDC(None);
            let mem = CreateCompatibleDC(Some(screen));
            let bmp = CreateCompatibleBitmap(screen, w, h);
            let old = SelectObject(mem, bmp.into());
            let _ = BitBlt(mem, 0, 0, w, h, Some(screen), x, y, SRCCOPY);
            GetDIBits(mem, bmp, 0, h as u32, Some(buf.as_mut_ptr() as *mut _), &mut info, DIB_RGB_COLORS);
            SelectObject(mem, old);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
        }
        buf
    }

    /// The result area once two captures 300 ms apart agree (icons arrive after the first frame).
    fn settled_result_area(l: &Launcher) -> Vec<u8> {
        let mut last = result_area(l);
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(300));
            let now = result_area(l);
            if now == last {
                return now;
            }
            last = now;
        }
        panic!("the launcher's result area did not settle");
    }

    /// Plan 1.6: a hide from the history mode lets the renderer's factory go, so the launcher summoned right after
    /// it draws with a new one. It finds, selects and draws as before: the same query's result area is the same,
    /// pixel for pixel, as before any history view, and Down, Esc and Esc work as before.
    #[test]
    fn the_launcher_right_after_a_history_hide_draws_and_works_as_before() {
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let setup = Setup::new("afterhist");
        let dir = setup.root.dir("资料");
        let files: Vec<_> = ["factory-one.txt", "factory-two.txt"].iter().map(|n| dir.join(n)).collect();
        for f in &files {
            std::fs::write(f, b"after a history hide").unwrap();
        }
        setup.write_user_data(&user_with(&[(&files[0], false), (&files[1], false)]));
        setup.write_actions_json(r#"{ "v": 1, "data": { "bring_in_seconds": 0 } }"#);
        let l = start(&setup);
        copy_all(&twelve_texts().iter().map(|t| t.as_str()).collect::<Vec<_>>());
        l.summon();
        let before = l.search("factory");
        assert_eq!(before.rows.len(), 2, "two results: {:?}", before.names());
        let before_pixels = settled_result_area(&l);
        assert!(before_pixels.chunks(4).any(|p| p != &before_pixels[..4]), "the result area is drawn, not one colour");
        l.clear();
        press(VK_ESCAPE);
        l.wait_hidden("hidden");
        l.history();
        l.wait("rows", |s| s.hrows.len() == 12);
        press(VK_ESCAPE);
        l.wait_hidden("history hidden");
        l.summon();
        let after = l.search("factory");
        assert_eq!((after.names(), after.selected), (before.names(), before.selected), "the same results and selection");
        assert_eq!(after.mode, before.mode, "the launcher mode");
        let after_pixels = settled_result_area(&l);
        assert_eq!(after_pixels.len(), before_pixels.len(), "the same result area");
        let differ = after_pixels.chunks(4).zip(before_pixels.chunks(4)).filter(|(a, b)| a != b).count();
        assert_eq!(differ, 0, "the result area drawn with the new factory differs from before in {differ} pixels");
        press(VK_DOWN);
        l.wait("Down moves the selection", |s| s.selected == Some(1));
        press(VK_ESCAPE);
        l.wait("Esc clears", |s| s.text.is_empty());
        press(VK_ESCAPE);
        l.wait_hidden("Esc hides");
    }

    /// The vectors that need LAYOUT-1 (three monitors, M2 at 150 %, M3 portrait at negative coordinates). On a
    /// desk with fewer monitors they are skipped, saying so; they run on a LAYOUT-1 desk.
    fn layout_1(vector: &str) -> bool {
        let n = ft_launcher_win::monitors::enumerate().infos.len();
        if n < 3 {
            eprintln!("{vector}: skipped: needs LAYOUT-1 (three monitors); this desk has {n}");
            return false;
        }
        true
    }

    #[test]
    fn d02_history_on_m2_at_150_percent() {
        if !layout_1("D-02 (history)") {
            return;
        }
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let setup = Setup::new("hd02");
        let l = start(&setup);
        let mons = ft_launcher_win::monitors::enumerate();
        let (i, m) = mons.infos.iter().enumerate().find(|(_, m)| m.dpi.0 == 144).expect("M2 at 150 %");
        pointer_to(m.work.left + m.work.width() / 2, m.work.top + m.work.height() / 2);
        let s = l.history();
        assert_eq!(s.hplace[0], i as i32, "D-02 on M2");
        assert_eq!(s.hplace[3], m.dpi.px(760).min(m.work.width()), "D-02 W x 1.5");
    }

    #[test]
    fn d03_history_on_m3_portrait_fully_visible() {
        if !layout_1("D-03 (history)") {
            return;
        }
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let setup = Setup::new("hd03");
        let l = start(&setup);
        let mons = ft_launcher_win::monitors::enumerate();
        let m = *mons.infos.iter().find(|m| m.bounds.left < 0).expect("M3 at negative coordinates");
        pointer_to(m.work.left + m.work.width() / 2, m.work.top + m.work.height() / 2);
        l.history();
        let rc = rect_of(l.hwnd);
        assert!(rc.left >= m.work.left && rc.right <= m.work.right && rc.top >= m.work.top && rc.bottom <= m.work.bottom, "D-03 fully visible");
    }

    #[test]
    fn d04_history_primary_monitor_mode() {
        if !layout_1("D-04 (history)") {
            return;
        }
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let mut setup = Setup::new("hd04");
        setup.settings.summon_position = SummonPosition::PrimaryMonitor;
        let l = start(&setup);
        let mons = ft_launcher_win::monitors::enumerate();
        let m2 = *mons.infos.iter().find(|m| m.dpi.0 == 144).expect("M2");
        pointer_to(m2.work.left + 50, m2.work.top + 50);
        let s = l.history();
        let primary = mons.infos.iter().position(|m| m.primary).unwrap();
        assert_eq!(s.hplace[0], primary as i32, "D-04 on M1");
    }

    #[test]
    fn d05_history_foreground_window_monitor_mode() {
        if !layout_1("D-05 (history)") {
            return;
        }
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let mons = ft_launcher_win::monitors::enumerate();
        let (i, m2) = mons.infos.iter().enumerate().find(|(_, m)| m.dpi.0 == 144).map(|(i, m)| (i, *m)).expect("M2");
        let e2 = Editor::new("d05", m2.work.left + 20, m2.work.top + 20);
        let mut setup = Setup::new("hd05");
        setup.settings.summon_position = SummonPosition::ForegroundWindowMonitor;
        let l = start(&setup);
        click_client(e2.hwnd, 200, 100, false);
        assert!(wait_until(WAIT, || foreground() == e2.hwnd));
        let m1 = mons.infos.iter().find(|m| m.primary).unwrap();
        pointer_to(m1.work.left + 50, m1.work.top + 50);
        history_hotkey();
        let s = l.wait_shown("D-05", |s| s.mode == "history");
        assert_eq!(s.hplace[0], i as i32, "D-05 on M2");
    }

    #[test]
    fn d08_history_follows_the_pointer_to_m2_at_its_scale() {
        if !layout_1("D-08 (history)") {
            return;
        }
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let setup = Setup::new("hd08");
        let l = start(&setup);
        let mons = ft_launcher_win::monitors::enumerate();
        let m1 = *mons.infos.iter().find(|m| m.primary).unwrap();
        let (i, m2) = mons.infos.iter().enumerate().find(|(_, m)| m.dpi.0 == 144).map(|(i, m)| (i, *m)).expect("M2");
        pointer_to(m1.work.left + 50, m1.work.top + 50);
        l.history();
        press(VK_ESCAPE);
        l.wait_hidden("hidden");
        pointer_to(m2.work.left + 50, m2.work.top + 50);
        let s = l.history();
        assert_eq!(s.hplace[0], i as i32);
        assert_eq!(s.hplace[3], m2.dpi.px(760).min(m2.work.width()), "D-08 at M2's scale");
    }

    #[test]
    fn cm_01_both_windows_on_the_monitor_under_the_pointer() {
        if !layout_1("CM-01") {
            return;
        }
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let setup = Setup::new("cm01");
        let l = start(&setup);
        let mons = ft_launcher_win::monitors::enumerate();
        let m2 = *mons.infos.iter().find(|m| m.dpi.0 == 144).expect("M2");
        pointer_to(m2.work.left + 50, m2.work.top + 50);
        l.summon();
        let a = rect_of(l.hwnd);
        press(VK_ESCAPE);
        l.wait_hidden("hidden");
        l.history();
        let b = rect_of(l.hwnd);
        for r in [a, b] {
            assert!(((r.left + r.right) - (m2.work.left + m2.work.right)).abs() <= 2, "CM-01 centred on M2: {r:?}");
        }
    }

    #[test]
    fn cm_02_a_never_dragged_history_in_remembered_mode_goes_where_the_primary_mode_puts_it() {
        if !layout_1("CM-02") {
            return;
        }
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let mut setup = Setup::new("cm02");
        setup.settings.summon_position = SummonPosition::Remembered;
        let l = start(&setup);
        let mons = ft_launcher_win::monitors::enumerate();
        let m1 = *mons.infos.iter().find(|m| m.primary).unwrap();
        let m2 = *mons.infos.iter().find(|m| m.dpi.0 == 144).expect("M2");
        l.summon();
        let r = rect_of(l.hwnd);
        drag(r.left + m1.dpi.px(6), r.top + m1.dpi.px(30), m2.work.left + 100 - r.left, m2.work.top + 100 - r.top);
        press(VK_ESCAPE);
        l.wait_hidden("hidden");
        l.history();
        let h = rect_of(l.hwnd);
        assert!(((h.left + h.right) - (m1.work.left + m1.work.right)).abs() <= 2, "CM-02 on M1 as in the primary mode");
    }

    #[test]
    fn cm_03_the_history_comes_back_where_it_was_dropped_on_m3() {
        if !layout_1("CM-03") {
            return;
        }
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let mut setup = Setup::new("cm03");
        setup.settings.summon_position = SummonPosition::Remembered;
        let l = start(&setup);
        let mons = ft_launcher_win::monitors::enumerate();
        let m3 = *mons.infos.iter().find(|m| m.bounds.left < 0).expect("M3");
        l.history();
        let r = rect_of(l.hwnd);
        let dpi = mons.infos[mons.of_window(l.hwnd)].dpi;
        drag(r.left + dpi.px(6), r.top + dpi.px(30), m3.work.left + 20 - r.left, m3.work.top + 20 - r.top);
        let dropped = rect_of(l.hwnd);
        press(VK_ESCAPE);
        l.wait_hidden("hidden");
        l.summon();
        press(VK_ESCAPE);
        l.wait_hidden("hidden");
        l.history();
        let again = rect_of(l.hwnd);
        assert_eq!((again.left, again.top), (dropped.left, dropped.top), "CM-03 at the drop on M3");
    }
}

/// 02-clipboard phase 6c: the history mode's actions. Take and paste (REQ-278 to REQ-287), pin, delete and clear
/// (REQ-288 to REQ-295), the menus, notices and damaged items (REQ-243, REQ-245), each through the real window.
/// Like 6b's tests, each saves the operator's clipboard text first and puts it back last (plan 4.1).
mod history_actions {
    use super::*;
    use ft_launcher_win::app::{WM_TEST_FRONT, WM_TEST_HOLD, WM_TEST_WRITE_FAULT};
    use ft_launcher_win::windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP};
    use std::path::{Path, PathBuf};

    /// The text item X of 4.9.
    const X: &str = "hello 世界";

    fn start(setup: &Setup) -> Launcher {
        let l = setup.start();
        std::thread::sleep(Duration::from_millis(400));
        l
    }

    fn copy_all(texts: &[&str]) {
        for t in texts {
            copy_text(t);
        }
    }

    fn row_texts(s: &State) -> Vec<&str> {
        s.hrows.iter().map(|r| r.text.as_str()).collect()
    }

    fn units(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn ctrl(letter: u8) {
        chord(VK_CONTROL, VIRTUAL_KEY(u16::from(letter)));
    }

    /// Text on the clipboard that no copy collects (it carries the exclusion format of REQ-210): 4.9's "the
    /// clipboard holds `other`" with the history left as the vector sets it.
    fn put_uncollected_text(s: &str) {
        let bytes: Vec<u8> = s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        let exclude = register_format("ExcludeClipboardContentFromMonitorProcessing");
        set_clipboard_formats(&[(13, bytes), (exclude, vec![0])]);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(clipboard_text().as_deref(), Some(s));
    }

    /// The store's blob files with this extension (`txt`, `px`, `th`): where the tests damage kept content.
    fn blob_files(setup: &Setup, ext: &str) -> Vec<PathBuf> {
        let dir = setup.data.join("clipboard").join("blobs");
        std::fs::read_dir(dir)
            .map(|d| d.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == ext)).collect())
            .unwrap_or_default()
    }

    /// Flips one byte of a file in place: the file stays, with its length, but no longer matches what was kept.
    fn damage(file: &Path, at: usize) {
        let mut b = std::fs::read(file).unwrap();
        b[at] ^= 0x20;
        std::fs::write(file, &b).unwrap();
    }

    /// Moves the highlight from where it is to row `row`.
    fn highlight(l: &Launcher, row: usize) -> State {
        let s = l.wait("a highlighted row", |s| s.hselected.is_some());
        let at = s.hselected.unwrap();
        for _ in at..row {
            press(VK_DOWN);
        }
        for _ in row..at {
            press(VK_UP);
        }
        l.wait(&format!("row {row} highlighted"), |s| s.hselected == Some(row))
    }

    /// The pinned zone, then the normal zone, by name: a text by its text, the picture as `I1`, the file item as
    /// `F1` (4.10).
    fn zones(s: &State) -> (Vec<String>, Vec<String>) {
        let name = |r: &HRow| match r.kind.as_str() {
            "图片" => "I1".to_string(),
            "文件" => "F1".to_string(),
            _ => r.text.clone(),
        };
        let pinned = s.hrows.iter().filter(|r| r.zone == "Pinned").map(name).collect();
        let normal = s.hrows.iter().filter(|r| r.zone == "Normal").map(name).collect();
        (pinned, normal)
    }

    fn strs(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// Holds `modifier` down, presses Enter, keeps the modifier down until the window is hidden and a moment
    /// more, then lets it go (CP-07: the modifier still down when the take acts).
    fn enter_holding(l: &Launcher, modifier: VIRTUAL_KEY) {
        send_keys(&[key_input(modifier, false), key_input(VK_RETURN, false), key_input(VK_RETURN, true)]);
        l.wait_hidden("hidden by the take");
        std::thread::sleep(Duration::from_millis(300));
        send_keys(&[key_input(modifier, true)]);
    }

    fn second_editor() -> Editor {
        Editor::new("e2", 20, 330)
    }

    /// E1 of 4.9 when the test closes it: an editor probe of its own, in front.
    fn closable_e1() -> Editor {
        let e1 = Editor::new("e1", 200, 150);
        click_client(e1.hwnd, 200, 100, false);
        assert!(wait_until(WAIT, || foreground() == e1.hwnd), "E1 in front; {}", desk_report());
        e1
    }

    /// The history summoned again and its view settled at its placement: the rows of this showing.
    fn rows_now(l: &Launcher, what: &str, n: usize) -> State {
        let s = l.history();
        l.wait(what, |t| t.hrows.len() == n && t.hplace == s.hplace && t.hselected.is_some())
    }

    // ------------------------------------------------------------------------------------------ 4.9 take

    /// CP-01 (REQ-280): Enter pastes X once into E1, which has the focus again; the clipboard keeps X.
    #[test]
    fn cp_01_enter_pastes_once_into_the_origin() {
        let _one = serial();
        let _clip = Clipboard::save();
        let desk = Desk::new();
        let setup = Setup::new("cp01");
        let l = start(&setup);
        copy_text(X);
        desk.focus_editor();
        rows_now(&l, "one row", 1);
        press(VK_RETURN);
        l.wait_hidden("CP-01 hidden");
        assert!(wait_until(WAIT, || desk.editor_text() == X), "CP-01: X in E1; it has {:?}", desk.editor_text());
        assert_eq!(foreground(), desk.editor, "CP-01: E1 has the focus again");
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(desk.editor_text(), X, "CP-01: exactly once");
        assert_eq!(clipboard_text().as_deref(), Some(X));
    }

    /// The paste's moment against a program that reads each clipboard change (REQ-280, REQ-283; the lost paste
    /// found in 6c): a rival listener (`ft-probe rival <delay> <hold>`) opens the clipboard 60 ms after each
    /// change. Held 100 ms, across the paste's 80 ms floor and letting go within the cap, every paste arrives,
    /// its keys sent once the rival let go. Held 400 ms, past the floor plus the 200 ms cap, the keys go at the
    /// cap, the editor's paste finds the clipboard held and inserts nothing, and the text stays on the clipboard
    /// for a paste by hand, with no notice (REQ-283).
    #[test]
    fn the_paste_waits_for_a_rival_holding_the_clipboard_and_goes_at_the_cap() {
        let _one = serial();
        let _clip = Clipboard::save();
        let desk = Desk::new();
        let setup = Setup::new("rival");
        // The paste's trace, for this launcher only: it inherits the variable at its start.
        std::env::set_var("FT_TRACE_CLIPBOARD", "1");
        let l = start(&setup);
        std::env::remove_var("FT_TRACE_CLIPBOARD");
        copy_all(&["rival one", "rival two", "rival three"]);
        rows_now(&l, "three rows", 3);
        press(VK_ESCAPE);
        l.wait_hidden("hidden before the rival listens");
        let moments = |l: &Launcher| -> Vec<(String, f64)> {
            l.log_text()
                .lines()
                .filter_map(|line| {
                    let rest = &line[line.find("diag: paste moment ")? + "diag: paste moment ".len()..];
                    let (moment, rest) = rest.split_once(" at +")?;
                    Some((moment.to_string(), rest.split(' ').next()?.parse().ok()?))
                })
                .collect()
        };
        // The trace on one monotonic clock (`Instant`, printed as `mono`; ft-clip-win's diag.rs, `mono_of`): each
        // watch prints the instant its hold offsets count from (`mono_of(start)`, taken on the clipboard thread after
        // the take's write closed the clipboard) and its last look; each hold line carries its watch's zero as a key;
        // the paste's decision and its keys print their own readings (paste.rs, `decided`, `sent_mono`).
        struct Watch {
            zero: f64,
            declared: usize,
            last_look: f64,
            holds: Vec<(u32, f64, f64)>,
        }
        struct Trace {
            watches: Vec<Watch>,
            decided: Vec<f64>,
            sent: Vec<f64>,
        }
        let trace = |l: &Launcher| -> Result<Trace, String> {
            let after = |line: &str, key: &str, end: char| -> Result<String, String> {
                let at = line.find(key).ok_or_else(|| format!("no {key:?} in {line:?}"))?;
                Ok(line[at + key.len()..].split(end).next().unwrap_or("").to_string())
            };
            let num = |line: &str, key: &str, end: char| -> Result<f64, String> {
                after(line, key, end)?.parse().map_err(|_| format!("{key:?} not followed by a number in {line:?}"))
            };
            let (mut watches, mut decided, mut sent) = (Vec::new(), Vec::new(), Vec::new());
            let mut holds: std::collections::HashMap<String, Vec<(u32, f64, f64)>> = Default::default();
            for line in l.log_text().lines() {
                if let Some(i) = line.find("diag: watch: hold by ") {
                    let rest = &line[i..];
                    let j = rest.rfind(" from +").ok_or_else(|| format!("a hold without its start: {line:?}"))?;
                    let who = &rest[..j];
                    // The holder prints its window, class in quotes, pid and executable's file name, in that order. A
                    // file name cannot contain `"`, so the last `" pid ` is the one after the class.
                    let pid = who.rfind("\" pid ").and_then(|p| who[p + "\" pid ".len()..].split(' ').next()?.parse().ok());
                    let pid: u32 = pid.ok_or_else(|| format!("a hold without a pid: {line:?}"))?;
                    let hold = (pid, num(&rest[j..], " from +", ' ')?, num(&rest[j..], " to +", ' ')?);
                    holds.entry(after(line, "(watch mono ", ')')?).or_default().push(hold);
                } else if line.contains("diag: watch: the take's write closed at ") {
                    let zero = after(line, "(mono ", ')')?;
                    let declared = after(line, "); ", ' ')?.parse().map_err(|_| format!("no hold count in {line:?}"))?;
                    let last_look = num(line, "the last look at +", ' ')?;
                    watches.push((zero, declared, last_look));
                } else if line.contains("diag: paste moment ") {
                    decided.push(num(line, "(mono ", ')')?);
                } else if line.contains("diag: paste keys ") {
                    sent.push(num(line, "(mono ", ')')?);
                }
            }
            let mut out = Vec::new();
            for (zero, declared, last_look) in watches {
                let found = holds.remove(&zero).unwrap_or_default();
                let zero = zero.parse().map_err(|_| format!("a watch zero that is not a number: {zero:?}"))?;
                out.push(Watch { zero, declared, last_look, holds: found });
            }
            if !holds.is_empty() {
                return Err(format!("hold lines whose watch printed no close line: {:?}", holds.keys().collect::<Vec<_>>()));
            }
            out.sort_by(|a, b| a.zero.total_cmp(&b.zero));
            decided.sort_by(f64::total_cmp);
            sent.sort_by(f64::total_cmp);
            Ok(Trace { watches: out, decided, sent })
        };
        let take_second_row = |what: &str| -> String {
            desk.focus_editor();
            send_to(edit_of(desk.editor), 0x000C, 0);
            let s = rows_now(&l, what, 3);
            let want = s.hrows[1].text.clone();
            press(VK_DOWN);
            l.wait(what, |t| t.hselected == Some(1));
            press(VK_RETURN);
            l.wait_hidden(what);
            want
        };
        {
            let _rival = ChildGuard::spawn(std::process::Command::new(env!("CARGO_BIN_EXE_ft-probe")).args(["rival", "60", "100"]));
            std::thread::sleep(Duration::from_millis(500));
            for k in 0..5 {
                let want = take_second_row(&format!("take {k} with the rival holding 100 ms"));
                assert!(
                    wait_until(WAIT, || desk.editor_text() == want),
                    "take {k}: the paste arrives despite the rival; the editor has {:?}; moments {:?}",
                    desk.editor_text(),
                    moments(&l)
                );
                std::thread::sleep(Duration::from_millis(600));
            }
            // Each take is paired with its watch by the monotonic order of write, decision, keys and the next write.
            // The floor: the rival opens no earlier than 60 ms after it hears the change and holds 100 ms, so a paste
            // that waited for it is decided no earlier than about 160 ms after the write's close. 157 ms counts from
            // the watch's zero, taken on the clipboard thread after the close and before the take returns (the
            // moment's zero is stamped after the store's flush); nothing bounds how long after the close, so the 3 ms
            // left is nominal. It is the old 150 at an ordinary flush.
            // The decision's reading is taken after the polling loop ended, so it bounds the decision from above.
            // On top of it: the spawned rival (by process id) held exactly once in the watch, at least 95 ms, and that
            // hold's last look is earlier than both the decision's reading and the keys' stamp. Two holds by it fail:
            // the trace cannot say which one answered this write. The stamp is strictly later than the last look that
            // saw each holder that began before it, and earlier than the watch's last look. A release lies between a
            // hold's last look and the next look, about 0.5 ms later unless the watcher was delayed. Not compared: a
            // hold shorter than a look, and a holder that opens between the stamp and the keys' injection. The rival's
            // one hold is matched by process and length, not proven to answer this write.
            let rival = _rival.0.id();
            assert!(
                wait_until(WAIT, || trace(&l).is_ok_and(|t| t.watches.len() >= 5 && t.decided.len() >= 5 && t.sent.len() >= 5)),
                "a watch, a decision and a keys line per take: {:?}",
                trace(&l).err()
            );
            let m = moments(&l);
            assert_eq!(m.len(), 5, "one paste moment per take: {m:?}");
            for (moment, at) in &m {
                assert!(moment == "Send" && *at < 280.0, "sent once the rival let go, before the cap: {m:?}");
            }
            let Trace { watches, decided, sent } = trace(&l).unwrap_or_else(|e| panic!("the takes' trace: {e}"));
            assert_eq!((watches.len(), decided.len(), sent.len()), (5, 5, 5), "one watch, one decision and one keys line per take");
            for (k, w) in watches.iter().enumerate() {
                let next = watches.get(k + 1).map_or(f64::INFINITY, |n| n.zero);
                assert!(w.zero < decided[k] && decided[k] <= sent[k] && sent[k] < next, "take {k}: write, decision, keys and the next write out of order");
                assert_eq!(w.holds.len(), w.declared, "take {k}: the watch declared {} holds, {} hold lines found", w.declared, w.holds.len());
                let (decision, at) = ((decided[k] - w.zero) * 1000.0, (sent[k] - w.zero) * 1000.0);
                assert!(decision >= 157.0, "take {k}: decided at +{decision:.3} ms after the write's close; moments {m:?}");
                assert!(at < w.last_look, "take {k}: the keys at +{at:.3} ms went after the watch's last look at +{:.3} ms", w.last_look);
                let theirs: Vec<_> = w.holds.iter().filter(|(pid, ..)| *pid == rival).collect();
                assert!(
                    theirs.len() <= 1,
                    "take {k}: the rival (pid {rival}) held {} times in this watch, so the trace cannot say which hold answered this write: {:?}; moments {m:?}",
                    theirs.len(),
                    w.holds
                );
                assert!(
                    theirs.iter().any(|(_, a, b)| *a < at && b - a >= 95.0 && *b < decision && at > *b),
                    "take {k}: the rival (pid {rival}) held at least 95 ms, ending before the decision at +{decision:.3} ms and the keys at +{at:.3} ms: {:?}; moments {m:?}",
                    w.holds
                );
                for (pid, a, b) in w.holds.iter().filter(|(_, a, _)| *a < at) {
                    assert!(*b < w.last_look, "take {k}: pid {pid}, holding from +{a} ms, still held at the watch's last look");
                    assert!(at > *b, "take {k}: the keys at +{at:.3} ms while pid {pid} held from +{a} to +{b} ms; moments {m:?}");
                }
            }
        }
        {
            let _rival = ChildGuard::spawn(std::process::Command::new(env!("CARGO_BIN_EXE_ft-probe")).args(["rival", "60", "400"]));
            std::thread::sleep(Duration::from_millis(500));
            let want = take_second_row("a take with the rival holding 400 ms");
            assert!(wait_until(WAIT, || moments(&l).len() == 6), "the sixth paste moment: {:?}", moments(&l));
            let (moment, at) = moments(&l)[5].clone();
            assert!(moment == "SendAtCap" && (279.0..330.0).contains(&at), "the keys go at the cap: {moment} at +{at} ms");
            std::thread::sleep(Duration::from_millis(1_000));
            assert_eq!(desk.editor_text(), "", "the editor's paste found the clipboard held");
            assert_eq!(clipboard_text().as_deref(), Some(want.as_str()), "the text stays on the clipboard (REQ-283)");
            assert!(!l.notice_shown(), "no notice: the program cannot know the paste was refused (REQ-283)");
        }
    }

    /// CP-02 (REQ-279): copy only (its key, Shift+Enter): E1 unchanged and in front; the clipboard holds X.
    #[test]
    fn cp_02_copy_only_puts_x_on_the_clipboard_and_pastes_nothing() {
        let _one = serial();
        let _clip = Clipboard::save();
        let desk = Desk::new();
        let setup = Setup::new("cp02");
        let l = start(&setup);
        copy_text(X);
        put_uncollected_text("other");
        rows_now(&l, "one row", 1);
        chord(VK_SHIFT, VK_RETURN);
        l.wait_hidden("CP-02 hidden");
        assert!(wait_until(WAIT, || clipboard_text().as_deref() == Some(X)), "CP-02: X on the clipboard");
        assert!(wait_until(WAIT, || foreground() == desk.editor), "CP-02: E1 has the focus again");
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(desk.editor_text(), "", "CP-02: no paste");
    }

    /// CP-03 (REQ-280): the clipboard is not put back to `other`: a paste by hand afterwards gives X again.
    #[test]
    fn cp_03_the_clipboard_keeps_x_after_the_paste() {
        let _one = serial();
        let _clip = Clipboard::save();
        let desk = Desk::new();
        let setup = Setup::new("cp03");
        let l = start(&setup);
        copy_text(X);
        put_uncollected_text("other");
        rows_now(&l, "one row", 1);
        chord(VK_CONTROL, VK_RETURN);
        l.wait_hidden("CP-03 hidden");
        assert!(wait_until(WAIT, || desk.editor_text() == X), "CP-03: the paste");
        ctrl(b'V');
        let both = format!("{X}{X}");
        assert!(wait_until(WAIT, || desk.editor_text() == both), "CP-03: {:?}", desk.editor_text());
    }

    /// CP-04 (REQ-282): E1 closed while the history is shown: no paste anywhere, X on the clipboard, a notice.
    #[test]
    fn cp_04_the_origin_closed_meanwhile_gets_no_paste_and_a_notice_says_so() {
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let e2 = second_editor();
        let e1 = closable_e1();
        let setup = Setup::new("cp04");
        let l = start(&setup);
        copy_text(X);
        click_client(e1.hwnd, 200, 100, false);
        let s = rows_now(&l, "one row", 1);
        assert_eq!(s.origin, Some(e1.hwnd.0 as isize));
        close(e1.hwnd);
        assert!(wait_until(WAIT, || !is_shown(e1.hwnd)), "E1 closed");
        assert!(l.shown() && foreground() == l.hwnd, "CP-04: the history keeps the focus");
        press(VK_RETURN);
        l.wait_hidden("CP-04 hidden");
        let s = l.wait_notice("CP-04 notice", "手动粘贴");
        assert!(s.notice.unwrap().contains("已复制"));
        assert_eq!(clipboard_text().as_deref(), Some(X));
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(e2.text(), "", "CP-04: E2 is unchanged");
    }

    /// CP-05's substitute (plan 4.1): an origin that takes no paste in, here a read-only rich edit box. The take
    /// still ends, X is on the clipboard and the program goes on working; no notice is required.
    #[test]
    fn cp_05_substitute_an_origin_that_takes_no_paste_leaves_x_on_the_clipboard() {
        let _one = serial();
        let _clip = Clipboard::save();
        let desk = Desk::new();
        let setup = Setup::new("cp05");
        let l = start(&setup);
        copy_text(X);
        let deaf = ProbeEditor::new("richedit", "deaf", 140, 160);
        // EM_SETREADONLY on the probe's own box.
        send_to(deaf.text_box, 0x00CF, 1);
        deaf.focus();
        rows_now(&l, "one row", 1);
        press(VK_RETURN);
        l.wait_hidden("CP-05 hidden");
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(deaf.text(), "", "the origin took nothing in");
        assert_eq!(clipboard_text().as_deref(), Some(X), "CP-05: X on the clipboard");
        // The probe covers the desk editor.
        drop(deaf);
        desk.focus_editor();
        rows_now(&l, "one row again", 1);
        press(VK_RETURN);
        assert!(wait_until(WAIT, || desk.editor_text() == X), "CP-05: the program goes on working");
    }

    /// CP-06 (REQ-278): 默认取用动作 仅复制: Enter copies only; the menu's 粘贴 pastes.
    #[test]
    fn cp_06_copy_only_as_the_default_and_paste_from_the_menu() {
        let _one = serial();
        let _clip = Clipboard::save();
        let desk = Desk::new();
        let mut setup = Setup::new("cp06");
        setup.copy_only = true;
        let l = start(&setup);
        copy_text(X);
        put_uncollected_text("other");
        rows_now(&l, "one row", 1);
        press(VK_RETURN);
        l.wait_hidden("CP-06 hidden");
        assert!(wait_until(WAIT, || clipboard_text().as_deref() == Some(X)), "CP-06: as CP-02");
        assert!(wait_until(WAIT, || foreground() == desk.editor));
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(desk.editor_text(), "", "CP-06: as CP-02, no paste");
        rows_now(&l, "one row again", 1);
        let items = l.choose_history("粘贴");
        assert_eq!(items, strs(&["粘贴  Ctrl+Enter", "仅复制  Shift+Enter", "置顶  Ctrl+P", "删除  Ctrl+D"]), "REQ-276, REQ-277");
        l.wait_hidden("CP-06 hidden again");
        assert!(wait_until(WAIT, || desk.editor_text() == X), "CP-06: as CP-01");
    }

    /// CP-07 (REQ-277, REQ-284): the menu's keys, each with its modifier still down when the take acts:
    /// Shift+Enter copies only, Ctrl+Enter pastes once; no stray character and no menu bar in E1.
    #[test]
    fn cp_07_the_menu_keys_with_their_modifiers_held() {
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let e1 = ProbeEditor::new("raw", "e1", 140, 160);
        let setup = Setup::new("cp07");
        let l = start(&setup);
        copy_text(X);
        put_uncollected_text("other");
        e1.focus();
        rows_now(&l, "one row", 1);
        enter_holding(&l, VK_SHIFT);
        assert!(wait_until(WAIT, || clipboard_text().as_deref() == Some(X)), "CP-07: copied");
        assert!(wait_until(WAIT, || foreground() == e1.hwnd), "CP-07: E1 in front");
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(e1.text(), "", "CP-07: as CP-02");
        rows_now(&l, "one row again", 1);
        enter_holding(&l, VK_CONTROL);
        assert!(wait_until(WAIT, || e1.text() == X), "CP-07: as CP-01; E1 has {:?}", e1.text());
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(e1.units(), units(X), "CP-07: nothing more in E1");
        assert_eq!(e1.menu_asks(), 0, "CP-07: no shortcut of E1 triggered");
    }

    /// CP-10 and CP-11 (REQ-281): a file item pasted into a folder window copies, whether it was collected from
    /// a copy (a file and a folder) or from a cut; the originals stay.
    #[test]
    fn cp_10_cp_11_files_paste_as_copies() {
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let setup = Setup::new("cp10");
        let t = setup.root.dir("t");
        let out = setup.root.dir("out");
        let out11 = setup.root.dir("out11");
        std::fs::write(t.join("a.txt"), b"a").unwrap();
        std::fs::create_dir_all(t.join("dir")).unwrap();
        std::fs::write(t.join("dir").join("in.txt"), b"in").unwrap();
        let l = start(&setup);
        let (a, dir) = (t.join("a.txt").display().to_string(), t.join("dir").display().to_string());
        copy_files(&[&a, &dir]);
        let explorer = Explorer::open(&out);
        explorer.focus();
        let s = rows_now(&l, "one row", 1);
        assert_eq!(s.origin, Some(explorer.hwnd.0 as isize));
        chord(VK_CONTROL, VK_RETURN);
        l.wait_hidden("CP-10 hidden");
        assert!(
            wait_until(Duration::from_secs(10), || out.join("a.txt").exists() && out.join("dir").join("in.txt").exists()),
            "CP-10: the copies in out"
        );
        assert!(t.join("a.txt").exists() && t.join("dir").join("in.txt").exists(), "CP-10: the originals stay");
        drop(explorer);
        // CP-11: the same file collected from a cut (preferred drop effect: move).
        let mut drop_list = Vec::new();
        for v in [20u32, 0, 0, 0, 1] {
            drop_list.extend_from_slice(&v.to_le_bytes());
        }
        drop_list.extend(a.encode_utf16().chain([0, 0]).flat_map(u16::to_le_bytes));
        set_clipboard_formats(&[(15, drop_list), (register_format("Preferred DropEffect"), 2u32.to_le_bytes().to_vec())]);
        std::thread::sleep(Duration::from_millis(300));
        let explorer = Explorer::open(&out11);
        explorer.focus();
        let s = rows_now(&l, "two rows", 2);
        assert_eq!(s.hrows[0].kind, "文件");
        chord(VK_CONTROL, VK_RETURN);
        l.wait_hidden("CP-11 hidden");
        assert!(wait_until(Duration::from_secs(10), || out11.join("a.txt").exists()), "CP-11: a copy in out11");
        std::thread::sleep(Duration::from_millis(500));
        assert!(t.join("a.txt").exists(), "CP-11: the original stays");
    }

    /// CP-12 (REQ-229, REQ-285): a paste of the last item puts it first; nothing is added.
    #[test]
    fn cp_12_a_taken_item_goes_first_and_nothing_is_added() {
        let _one = serial();
        let _clip = Clipboard::save();
        let desk = Desk::new();
        let setup = Setup::new("cp12");
        let l = start(&setup);
        copy_all(&[X, "b", "c"]);
        rows_now(&l, "three rows", 3);
        let s = highlight(&l, 2);
        assert_eq!(row_texts(&s), vec!["c", "b", X]);
        chord(VK_CONTROL, VK_RETURN);
        l.wait_hidden("CP-12 hidden");
        assert!(wait_until(WAIT, || desk.editor_text() == X));
        let s = rows_now(&l, "three rows again", 3);
        assert_eq!(row_texts(&s), vec![X, "c", "b"], "CP-12: X first");
        assert_eq!(s.hreadouts[0], 3, "CP-12: nothing added");
    }

    /// CP-13 (REQ-220, REQ-281): line breaks, a tab, trailing spaces, a joined emoji and a character outside the
    /// basic plane reach an editor that changes nothing, unit for unit.
    #[test]
    fn cp_13_every_character_reaches_the_editor_as_it_was() {
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let e1 = ProbeEditor::new("raw", "e1", 140, 160);
        let setup = Setup::new("cp13");
        let l = start(&setup);
        let y1 = "a\r\nb\n\tc  ";
        let y2 = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467} émoji \u{20000}";
        copy_all(&[y1, y2]);
        e1.focus();
        rows_now(&l, "two rows", 2);
        highlight(&l, 1);
        chord(VK_CONTROL, VK_RETURN);
        l.wait_hidden("CP-13 Y1");
        assert!(wait_until(WAIT, || e1.units() == units(y1)), "CP-13: Y1 as it was; E1 has {:?}", e1.units());
        send_to(e1.text_box, 0x000C, 0);
        assert!(e1.units().is_empty());
        rows_now(&l, "two rows again", 2);
        // Y1 went first with its take (REQ-285).
        let s = highlight(&l, 1);
        assert!(s.hrows[1].text.contains("émoji"), "{:?}", s.hrows[1]);
        chord(VK_CONTROL, VK_RETURN);
        l.wait_hidden("CP-13 Y2");
        assert!(wait_until(WAIT, || e1.units() == units(y2)), "CP-13: Y2 as it was; E1 has {:?}", e1.units());
    }

    /// CP-14 (REQ-286): the clipboard busy past the write deadline: no paste, the window stays, a notice, X
    /// where it was.
    #[test]
    fn cp_14_a_busy_clipboard_refuses_the_take() {
        let _one = serial();
        let _clip = Clipboard::save();
        let desk = Desk::new();
        let setup = Setup::new("cp14");
        let l = start(&setup);
        copy_all(&[X, "c"]);
        rows_now(&l, "two rows", 2);
        let s = highlight(&l, 1);
        assert_eq!(row_texts(&s), vec!["c", X]);
        let holder = hold_clipboard(Duration::from_millis(1_500));
        press(VK_RETURN);
        let s = l.wait_notice("CP-14 notice", "占用");
        holder.join().unwrap();
        assert!(l.shown(), "CP-14: the window stays");
        assert_eq!(row_texts(&s), vec!["c", X], "CP-14: X still after c");
        assert_eq!(desk.editor_text(), "", "CP-14: E1 unchanged");
        press(VK_RETURN);
        l.wait_hidden("CP-14 a take afterwards");
        assert!(wait_until(WAIT, || desk.editor_text() == X), "CP-14: the program goes on working");
    }

    /// CP-15 (REQ-287): history, input window, history again: E1 stays the origin and gets the paste.
    #[test]
    fn cp_15_after_switching_back_and_forth_the_paste_goes_to_e1() {
        let _one = serial();
        let _clip = Clipboard::save();
        let desk = Desk::new();
        let setup = Setup::new("cp15");
        let l = start(&setup);
        copy_text(X);
        rows_now(&l, "one row", 1);
        hotkey();
        l.wait_shown("the input window", |s| s.mode == "launcher");
        history_hotkey();
        let s = l.wait_shown("the history again", |s| s.mode == "history" && s.hrows.len() == 1);
        assert_eq!(s.origin, Some(desk.editor.0 as isize));
        assert!(wait_until(WAIT, || foreground() == l.hwnd));
        press(VK_RETURN);
        l.wait_hidden("CP-15 hidden");
        assert!(wait_until(WAIT, || desk.editor_text() == X), "CP-15: as CP-01");
    }

    /// CP-16 (REQ-287): copy only with E1 closed meanwhile: hidden, X on the clipboard, E2 unchanged, no error.
    #[test]
    fn cp_16_copy_only_with_the_origin_closed() {
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let e2 = second_editor();
        let e1 = closable_e1();
        let setup = Setup::new("cp16");
        let l = start(&setup);
        copy_text(X);
        put_uncollected_text("other");
        click_client(e1.hwnd, 200, 100, false);
        rows_now(&l, "one row", 1);
        close(e1.hwnd);
        assert!(wait_until(WAIT, || !is_shown(e1.hwnd)), "E1 closed");
        chord(VK_SHIFT, VK_RETURN);
        l.wait_hidden("CP-16 hidden");
        assert!(wait_until(WAIT, || clipboard_text().as_deref() == Some(X)), "CP-16: X on the clipboard");
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(e2.text(), "", "CP-16: E2 unchanged");
        assert_eq!(l.state().notice, None, "CP-16: no error");
    }

    /// CP-17 (REQ-286): the clipboard emptied, then the write fails (the test build's write fault): no paste, a
    /// notice that the write failed, the window stays, X where it was, nothing added or removed.
    #[test]
    fn cp_17_a_write_that_fails_after_emptying_is_reported() {
        let _one = serial();
        let _clip = Clipboard::save();
        let desk = Desk::new();
        let setup = Setup::new("cp17");
        let l = start(&setup);
        copy_all(&[X, "c"]);
        put_uncollected_text("other");
        rows_now(&l, "two rows", 2);
        let s = highlight(&l, 1);
        assert_eq!(s.hreadouts[0], 2);
        assert_eq!(send_to(l.hwnd, WM_TEST_WRITE_FAULT, 0), 1);
        press(VK_RETURN);
        let s = l.wait_notice("CP-17 notice", "写入剪贴板失败");
        assert!(l.shown(), "CP-17: the window stays");
        assert_eq!(row_texts(&s), vec!["c", X], "CP-17: X still after c");
        std::thread::sleep(Duration::from_millis(400));
        let s = l.state();
        assert_eq!(s.hreadouts[0], 2, "CP-17: nothing added or removed");
        assert_eq!(desk.editor_text(), "", "CP-17: E1 unchanged");
        assert_eq!(clipboard_text(), None, "CP-17: the clipboard was left empty");
    }

    // --------------------------------------------------------------------- 4.8, 4.12 and 4.11 with a take

    /// CW-06 with its take: from the input window to the history, Enter pastes `hello` into the editor.
    #[test]
    fn cw_06_the_take_after_the_switch_reaches_the_editor() {
        let _one = serial();
        let _clip = Clipboard::save();
        let desk = Desk::new();
        let setup = Setup::new("cw06t");
        let l = start(&setup);
        copy_text("hello");
        l.summon();
        history_hotkey();
        l.wait_shown("CW-06 the history", |s| s.mode == "history" && s.hrows.len() == 1);
        assert!(wait_until(WAIT, || foreground() == l.hwnd));
        press(VK_RETURN);
        l.wait_hidden("CW-06 hidden");
        assert!(wait_until(WAIT, || desk.editor_text() == "hello"), "CW-06: hello in the editor");
    }

    /// CW-12 with its take: the paste goes to E2, the origin taken at the second hotkey; E1 is unchanged.
    #[test]
    fn cw_12_the_take_goes_to_e2() {
        let _one = serial();
        let _clip = Clipboard::save();
        let desk = Desk::new();
        let e2 = second_editor();
        let setup = Setup::new("cw12t");
        let l = start(&setup);
        copy_text("hello");
        desk.focus_editor();
        l.history();
        type_text("he");
        l.wait("typed", |s| s.htext == "he" && s.hrows.len() == 1);
        assert_eq!(send_to(l.hwnd, WM_TEST_HOLD, 0), 1);
        click_client(e2.hwnd, 200, 100, false);
        assert!(wait_until(WAIT, || foreground() == e2.hwnd));
        history_hotkey_then_text("l");
        l.wait_shown("back", |s| s.htext == "hel" && s.hrows.len() == 1);
        assert!(wait_until(WAIT, || foreground() == l.hwnd));
        press(VK_RETURN);
        l.wait_hidden("CW-12 hidden");
        assert!(wait_until(WAIT, || e2.text() == "hello"), "CW-12: hello in E2; it has {:?}", e2.text());
        assert_eq!(desk.editor_text(), "", "CW-12: E1 unchanged");
    }

    /// CW-13 with its take: no origin, so no paste anywhere; `hello` on the clipboard and a notice (REQ-282).
    #[test]
    fn cw_13_without_an_origin_the_take_pastes_nothing_and_says_so() {
        let _one = serial();
        let _clip = Clipboard::save();
        let desk = Desk::new();
        let setup = Setup::new("cw13t");
        let l = start(&setup);
        copy_text("hello");
        desk.focus_editor();
        l.history();
        assert_eq!(send_to(l.hwnd, WM_TEST_FRONT, 0), 1);
        assert!(wait_until(WAIT, || class_of(foreground()) == "FinalTools.TestFront"));
        history_hotkey();
        assert!(wait_until(WAIT, || foreground() == l.hwnd));
        l.wait_shown("no origin", |s| s.origin.is_none() && s.hrows.len() == 1);
        press(VK_RETURN);
        l.wait_hidden("CW-13 hidden");
        l.wait_notice("CW-13 notice", "手动粘贴");
        send_to(l.hwnd, WM_TEST_FRONT, 1);
        assert_eq!(clipboard_text().as_deref(), Some("hello"), "CW-13: hello on the clipboard");
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(desk.editor_text(), "", "CW-13: E1 unchanged");
    }

    /// CM-05 with its take: in the shrunken window the list still takes.
    #[test]
    fn cm_05_the_shrunken_history_still_takes() {
        let _one = serial();
        let _clip = Clipboard::save();
        let desk = Desk::new();
        let mut setup = Setup::new("cm05t");
        setup.work_area = Some((500, 300));
        let l = start(&setup);
        copy_all(&["test", "other one"]);
        rows_now(&l, "two rows", 2);
        let s = l.history_search("test");
        assert_eq!(row_texts(&s), vec!["test"]);
        press(VK_RETURN);
        l.wait_hidden("CM-05 hidden");
        assert!(wait_until(WAIT, || desk.editor_text() == "test"), "CM-05: taken");
    }

    /// CN-07 (REQ-276): a double click on the fourth row is the fourth row highlighted, then Enter.
    #[test]
    fn cn_07_a_double_click_takes_the_row() {
        let _one = serial();
        let _clip = Clipboard::save();
        let desk = Desk::new();
        let setup = Setup::new("cn07");
        let l = start(&setup);
        copy_all(&["e five", "d four", "c three", "b two", "a one"]);
        let s = rows_now(&l, "five rows", 5);
        let dpi = ft_launcher_win::monitors::enumerate().infos[s.hplace[0] as usize].dpi;
        double_click_client(l.hwnd, dpi.px(120), dpi.px(56 + 3 * 44 + 22));
        l.wait_hidden("CN-07 hidden");
        assert!(wait_until(WAIT, || desk.editor_text() == "d four"), "CN-07: the fourth row taken; E1 has {:?}", desk.editor_text());
    }

    /// CN-08 (REQ-275): Enter while the input method composes commits the text and takes nothing. Needs the
    /// Chinese input method in Chinese mode, as 01's S-11 does.
    #[test]
    fn cn_08_enter_while_composing_takes_nothing() {
        let _one = serial();
        let _clip = Clipboard::save();
        let desk = Desk::new();
        let mut setup = Setup::new("cn08");
        setup.detach_input_method = false;
        let l = start(&setup);
        copy_all(&["e five", "d four"]);
        put_uncollected_text("other");
        rows_now(&l, "two rows", 2);
        let seq = clipboard_seq();
        type_keys("ni");
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(l.state().htext, "", "CN-08 needs the Chinese input method in Chinese mode for new windows: the letters were not composed");
        press(VK_RETURN);
        l.wait("CN-08 committed", |s| !s.htext.is_empty());
        std::thread::sleep(Duration::from_millis(500));
        assert!(l.shown(), "CN-08: the window stays");
        assert_eq!(clipboard_seq(), seq, "CN-08: nothing taken");
        assert_eq!(desk.editor_text(), "");
        press(VK_ESCAPE);
        press(VK_ESCAPE);
    }

    /// CR-01 (REQ-202, REQ-247): a text, a picture and a file list, the text pinned; after a restart all three
    /// are there as before, and the picture previews and takes.
    #[test]
    fn cr_01_everything_survives_a_restart() {
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let setup = Setup::new("cr01");
        let f = setup.root.dir("t").join("kept.txt");
        std::fs::write(&f, b"kept").unwrap();
        let l = start(&setup);
        copy_text("cr text");
        copy_picture(64, 48, 5);
        copy_files(&[&f.display().to_string()]);
        rows_now(&l, "three rows", 3);
        highlight(&l, 2);
        ctrl(b'P');
        let before = l.wait("pinned", |s| s.hrows.first().is_some_and(|r| r.zone == "Pinned" && r.text == "cr text"));
        let info = |s: &State| s.hpreview.as_deref().map(|p| p.split('\t').nth(1).unwrap_or("").to_string());
        let before_info = info(&before);
        press(VK_ESCAPE);
        l.wait_hidden("hidden");
        l.quit();
        let l = start(&setup);
        let after = rows_now(&l, "CR-01 three", 3);
        let after = l.wait("CR-01 the text's preview", |s| s.hpreview.as_deref().is_some_and(|p| p.contains("\tlines\t")) && s.hplace == after.hplace);
        let view = |s: &State| s.hrows.iter().map(|r| (r.kind.clone(), r.zone.clone(), r.text.clone(), r.source.clone())).collect::<Vec<_>>();
        assert_eq!(view(&after), view(&before), "CR-01: content, order, pin and source");
        assert_eq!(info(&after), before_info, "CR-01: the source and time of last use as before");
        let s = highlight(&l, 2);
        assert_eq!(s.hrows[2].kind, "图片");
        l.wait("CR-01 the picture previews", |s| s.hpreview.as_deref().is_some_and(|p| p.contains("\tpicture\t")));
        chord(VK_SHIFT, VK_RETURN);
        l.wait_hidden("CR-01 taken");
        assert!(wait_until(WAIT, || clipboard_picture_size() == Some((64, 48))), "CR-01: the picture taken");
    }

    // ---------------------------------------------------------------------------------------- 4.6 damage

    /// CI-01 to CI-05 (REQ-230, REQ-243): a picture whose kept pixels went missing, then one damaged in place.
    /// The way the test does it: the picture's pixel file in `clipboard\blobs` removed, or one byte of it flipped.
    #[test]
    fn ci_01_to_ci_05_a_picture_whose_kept_pixels_are_missing_or_damaged() {
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let setup = Setup::new("ci01");
        let mut l = start(&setup);
        copy_picture(64, 48, 9);
        let px = blob_files(&setup, "px");
        assert_eq!(px.len(), 1, "the picture's pixel file");
        std::fs::remove_file(&px[0]).unwrap();
        // CI-01.
        let s = rows_now(&l, "CI-01 one row", 1);
        let s = l.wait("CI-01 row", |t| t.hrows.len() == 1 && t.hrows[0].text == "图片不可用" && t.hplace == s.hplace);
        assert!(!s.hrows[0].thumb, "CI-01: no thumbnail");
        l.wait("CI-01 preview", |t| t.hpreview.as_deref().is_some_and(|p| p.ends_with("\tunavailable\t图片不可用")));
        // CI-02.
        let seq = set_private_clipboard();
        press(VK_RETURN);
        l.wait_notice("CI-02 notice", "图片不可用");
        assert!(l.shown(), "CI-02: the window stays");
        assert!(private_clipboard_kept(seq), "CI-02: the clipboard is unchanged");
        // CI-03.
        press(VK_ESCAPE);
        l.wait_hidden("hidden");
        copy_picture(64, 48, 9);
        let s = rows_now(&l, "CI-03 two rows", 2);
        assert!(s.hrows[0].thumb && s.hrows[0].text == "64 × 48", "CI-03: a valid item first: {:?}", s.hrows[0]);
        assert_eq!(s.hrows[1].text, "图片不可用", "CI-03: the invalid one after it");
        l.wait("CI-03 preview", |t| t.hpreview.as_deref().is_some_and(|p| p.contains("\tpicture\t")));
        // CI-04, before CI-03's take hides the window.
        highlight(&l, 1);
        ctrl(b'D');
        let s = l.wait("CI-04 deleted", |t| t.hrows.len() == 1);
        assert!(s.hrows[0].thumb, "CI-04: the new item is unaffected");
        // CI-03's take.
        chord(VK_SHIFT, VK_RETURN);
        l.wait_hidden("CI-03 taken");
        assert!(wait_until(WAIT, || clipboard_picture_size() == Some((64, 48))), "CI-03: the new item takes");
        // CI-05.
        let px = blob_files(&setup, "px");
        assert_eq!(px.len(), 1);
        let len = std::fs::metadata(&px[0]).unwrap().len() as usize;
        damage(&px[0], len - 100);
        let s = rows_now(&l, "CI-05 one row", 1);
        l.wait("CI-05 row", |t| t.hrows.len() == 1 && t.hrows[0].text == "图片不可用" && !t.hrows[0].thumb && t.hplace == s.hplace);
        l.wait("CI-05 preview", |t| t.hpreview.as_deref().is_some_and(|p| p.ends_with("\tunavailable\t图片不可用")));
        assert!(l.alive(), "CI-05: the program keeps running");
    }

    /// CI-06 to CI-08 (REQ-245): a file item with a gone path previews it as gone, pastes the rest into a folder
    /// window with a notice of one skipped, and is refused once every path is gone.
    #[test]
    fn ci_06_to_ci_08_gone_paths() {
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let setup = Setup::new("ci06");
        let t = setup.root.dir("t");
        let out = setup.root.dir("out");
        std::fs::write(t.join("a.txt"), b"a").unwrap();
        std::fs::write(t.join("b.txt"), b"b").unwrap();
        let l = start(&setup);
        copy_files(&[&t.join("a.txt").display().to_string(), &t.join("b.txt").display().to_string()]);
        std::fs::remove_file(t.join("b.txt")).unwrap();
        let explorer = Explorer::open(&out);
        explorer.focus();
        // CI-06.
        let s = rows_now(&l, "one row", 1);
        assert_eq!(s.origin, Some(explorer.hwnd.0 as isize));
        let s = l.wait("CI-06 preview", |t| t.hpreview.as_deref().is_some_and(|p| p.contains("\tlines\t2\t")));
        let p = s.hpreview.unwrap();
        assert!(p.contains("b.txt（文件）（已失效）") && p.contains("a.txt（文件） |"), "CI-06: {p}");
        // CI-07.
        chord(VK_CONTROL, VK_RETURN);
        l.wait_hidden("CI-07 hidden");
        l.wait_notice("CI-07 notice", "略过了 1 项");
        assert!(wait_until(Duration::from_secs(10), || out.join("a.txt").exists()), "CI-07: a copy of a.txt in out");
        assert!(t.join("a.txt").exists(), "CI-07: a.txt stays");
        // CI-08.
        std::fs::remove_file(t.join("a.txt")).unwrap();
        let seq = set_private_clipboard();
        let s = rows_now(&l, "one row again", 1);
        let before: Vec<String> = row_texts(&s).iter().map(|x| x.to_string()).collect();
        press(VK_RETURN);
        let s = l.wait_notice("CI-08 notice", "都已不存在");
        assert!(l.shown(), "CI-08: the window stays");
        assert!(private_clipboard_kept(seq), "CI-08: the clipboard is unchanged");
        assert_eq!(row_texts(&s), before, "CI-08: the item where it was");
        press(VK_ESCAPE);
    }

    /// CI-09 and CI-10 (REQ-243): a long text whose kept file was damaged is listed with its summary until the
    /// preview finds it; then a notice says so, the item goes, and the rest works. The way the test damages it:
    /// one byte flipped in the text's own file in `clipboard\blobs` (a text over 8 KiB is kept there).
    #[test]
    fn ci_09_ci_10_a_damaged_long_text() {
        let _one = serial();
        let _clip = Clipboard::save();
        let desk = Desk::new();
        let setup = Setup::new("ci09");
        let mut l = start(&setup);
        let long = format!("CI09 {}", "长文本".repeat(2_000));
        copy_all(&[&long, "c"]);
        desk.focus_editor();
        let s = rows_now(&l, "two rows", 2);
        let summary = s.hrows[1].text.clone();
        assert!(summary.starts_with("CI09 长文本"), "{summary}");
        press(VK_ESCAPE);
        l.wait_hidden("hidden");
        let txt = blob_files(&setup, "txt");
        assert_eq!(txt.len(), 1, "L's own file");
        damage(&txt[0], 100);
        let seq = set_private_clipboard();
        // CI-09.
        let s = rows_now(&l, "CI-09 rows", 2);
        assert_eq!(s.hselected, Some(0), "CI-09: the highlight on c");
        assert_eq!(s.hrows[1].text, summary, "CI-09: the summary it had");
        assert_eq!(s.hreadouts[0], 2);
        assert_eq!(s.notice, None, "CI-09: no notice");
        // CI-10: the preview finds it, so no Enter is pressed.
        press(VK_DOWN);
        l.wait_notice("CI-10 notice", "已损坏");
        let s = l.wait("CI-10 L gone", |t| row_texts(t) == vec!["c"] && t.hreadouts.first() == Some(&1));
        assert_eq!(s.hreadouts[0], 1, "CI-10: the total one less");
        assert!(l.shown(), "CI-10: the window stays");
        assert!(private_clipboard_kept(seq), "CI-10: the clipboard is unchanged");
        assert_eq!(desk.editor_text(), "", "CI-10: E1 unchanged");
        l.wait("CI-10 c previews", |t| t.hpreview.as_deref().is_some_and(|p| p.ends_with("\tlines\t1\tc")));
        press(VK_RETURN);
        l.wait_hidden("CI-10 c taken");
        assert!(wait_until(WAIT, || desk.editor_text() == "c"), "CI-10: c takes");
        assert!(l.alive());
    }

    /// CI-09 and CI-10 across a restart (REQ-243): L's own file is damaged while the program is not running.
    /// After the start L is listed with the summary it had, kept in its record, and no notice shows. The preview
    /// then finds the damage, and the notice and the removal follow as in CI-10.
    #[test]
    fn ci_09_ci_10_a_long_text_damaged_while_the_program_was_stopped() {
        let _one = serial();
        let _clip = Clipboard::save();
        let desk = Desk::new();
        let setup = Setup::new("ci09r");
        let l = start(&setup);
        let long = format!("CI09R {}", "长文本".repeat(2_000));
        copy_all(&[&long, "c"]);
        desk.focus_editor();
        let s = rows_now(&l, "two rows", 2);
        let summary = s.hrows[1].text.clone();
        assert!(summary.starts_with("CI09R 长文本"), "{summary}");
        press(VK_ESCAPE);
        l.wait_hidden("hidden");
        l.quit();
        let txt = blob_files(&setup, "txt");
        assert_eq!(txt.len(), 1, "L's own file");
        damage(&txt[0], 100);
        let l = start(&setup);
        let seq = set_private_clipboard();
        desk.focus_editor();
        let s = rows_now(&l, "two rows after the restart", 2);
        assert_eq!(s.hselected, Some(0), "the highlight on c");
        assert_eq!(s.hrows[1].text, summary, "CI-09 after a restart: the summary it had");
        assert_eq!(s.hreadouts[0], 2);
        assert_eq!(s.notice, None, "no notice before the damage is found");
        press(VK_DOWN);
        l.wait_notice("CI-10 after a restart: notice", "已损坏");
        l.wait("L gone", |t| row_texts(t) == vec!["c"] && t.hreadouts.first() == Some(&1));
        assert!(l.shown(), "the window stays");
        assert!(private_clipboard_kept(seq), "the clipboard is unchanged");
        assert_eq!(desk.editor_text(), "", "E1 unchanged");
    }

    // ---------------------------------------------------------------------------------------- 4.10 zones

    /// CT-01 to CT-10 (REQ-288 to REQ-295), in order: pin, a restart, unpin, delete, copy only then delete, and
    /// the clear dialog cancelled, confirmed, and confirmed with 同时移除置顶项.
    #[test]
    fn ct_01_to_ct_10_pin_delete_and_clear() {
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let setup = Setup::new("ct");
        let f1 = setup.root.dir("t").join("f1.txt");
        std::fs::write(&f1, b"f1").unwrap();
        let l = start(&setup);
        copy_all(&["A", "B", "C"]);
        copy_picture(32, 24, 3);
        copy_files(&[&f1.display().to_string()]);
        let pick = |l: &Launcher, name: &str| {
            let s = l.wait("rows", |s| !s.hrows.is_empty() && s.hselected.is_some());
            let (p, n) = zones(&s);
            let at = p.iter().chain(&n).position(|x| x == name).unwrap_or_else(|| panic!("{name} in {p:?} {n:?}"));
            highlight(l, at);
        };
        let expect = |l: &Launcher, what: &str, pinned: &[&str], normal: &[&str]| l.wait(what, |s| zones(s) == (strs(pinned), strs(normal)));
        rows_now(&l, "five rows", 5);
        expect(&l, "start", &[], &["F1", "I1", "C", "B", "A"]);
        pick(&l, "A");
        ctrl(b'P');
        expect(&l, "CT-01", &["A"], &["F1", "I1", "C", "B"]);
        pick(&l, "C");
        ctrl(b'P');
        expect(&l, "CT-02", &["A", "C"], &["F1", "I1", "B"]);
        press(VK_ESCAPE);
        l.wait_hidden("hidden");
        l.quit();
        let l = start(&setup);
        rows_now(&l, "five rows after the restart", 5);
        expect(&l, "CT-03", &["A", "C"], &["F1", "I1", "B"]);
        pick(&l, "A");
        ctrl(b'P');
        expect(&l, "CT-04", &["C"], &["A", "F1", "I1", "B"]);
        assert_eq!(blob_files(&setup, "px").len(), 1);
        pick(&l, "I1");
        ctrl(b'D');
        expect(&l, "CT-05", &["C"], &["A", "F1", "B"]);
        assert!(
            wait_until(Duration::from_secs(2), || blob_files(&setup, "px").is_empty() && blob_files(&setup, "th").is_empty()),
            "CT-05: I1's files gone within the declared 2 s"
        );
        pick(&l, "B");
        chord(VK_SHIFT, VK_RETURN);
        l.wait_hidden("CT-06 copied");
        assert!(wait_until(WAIT, || clipboard_text().as_deref() == Some("B")));
        rows_now(&l, "four rows", 4);
        pick(&l, "B");
        ctrl(b'D');
        expect(&l, "CT-06", &["C"], &["A", "F1"]);
        assert_eq!(clipboard_text().as_deref(), Some("B"), "CT-06: the clipboard still holds B");
        std::thread::sleep(Duration::from_millis(1_000));
        expect(&l, "CT-06 B stays gone", &["C"], &["A", "F1"]);
        // CT-07: 取消, reached with Tab from the check box past 清空.
        l.choose_clear("清空文件");
        press(VK_TAB);
        press(VK_TAB);
        press(VK_RETURN);
        l.wait("CT-07 dialog closed", |s| s.dialog.is_none());
        assert!(l.shown(), "CT-07: the history stays");
        expect(&l, "CT-07", &["C"], &["A", "F1"]);
        l.choose_clear("清空文件");
        press(VK_RETURN);
        expect(&l, "CT-08", &["C"], &["A"]);
        l.choose_clear("清空全部");
        press(VK_RETURN);
        expect(&l, "CT-09", &["C"], &[]);
        l.choose_clear("清空全部");
        press(VK_SPACE);
        press(VK_RETURN);
        expect(&l, "CT-10", &[], &[]);
        press(VK_ESCAPE);
        l.wait_hidden("hidden");
        let s = l.history();
        let s = l.wait("CT-10 empty state", |t| t.hstatus.is_some() && t.hplace == s.hplace);
        assert_eq!(s.hstatus.as_deref(), Some("剪贴板历史为空"));
        assert_eq!(clipboard_text().as_deref(), Some("B"), "REQ-295: the clipboard is not changed by a clear");
        press(VK_ESCAPE);
    }

    // ------------------------------------------------------------------------- 4.1, 4.5 and 4.7 with a take

    /// CK-02 (REQ-215, REQ-281): plain text with rich and web formats beside it is taken as plain text: a rich
    /// edit box that applies no style gets `标题` with no bold and no link.
    #[test]
    fn ck_02_rich_text_is_taken_as_plain_text() {
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let e1 = ProbeEditor::new("richedit", "e1", 140, 160);
        let setup = Setup::new("ck02");
        let l = start(&setup);
        let text: Vec<u8> = "标题".encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        // Bold and a link; the two characters as RTF's decimal escapes of U+6807 and U+9898.
        let rtf = format!(
            r#"{{\rtf1\ansi{{\field{{\*\fldinst HYPERLINK "https://example.invalid/"}}{{\fldrslt{{\b \u{}?\u{}?}}}}}}}}"#,
            0x6807, 0x9898
        )
        .into_bytes();
        let fragment = r#"<a href="https://example.invalid/"><b>标题</b></a>"#;
        let head = |a: usize, b: usize, c: usize, d: usize| format!("Version:0.9\r\nStartHTML:{a:010}\r\nEndHTML:{b:010}\r\nStartFragment:{c:010}\r\nEndFragment:{d:010}\r\n");
        let head_len = head(0, 0, 0, 0).len();
        let start_frag = head_len + "<html><body><!--StartFragment-->".len();
        let end_frag = start_frag + fragment.len();
        let end = end_frag + "<!--EndFragment--></body></html>".len();
        let html = format!("{}<html><body><!--StartFragment-->{fragment}<!--EndFragment--></body></html>", head(head_len, end, start_frag, end_frag));
        set_clipboard_formats(&[(13, text), (register_format("Rich Text Format"), rtf), (register_format("HTML Format"), html.into_bytes())]);
        std::thread::sleep(Duration::from_millis(300));
        e1.focus();
        let s = rows_now(&l, "CK-02 one row", 1);
        assert_eq!((s.hrows[0].kind.as_str(), s.hrows[0].text.as_str()), ("文本", "标题"), "CK-02: a text item");
        press(VK_RETURN);
        l.wait_hidden("CK-02 hidden");
        assert!(wait_until(WAIT, || e1.text().trim_end() == "标题"), "CK-02: 标题 pasted; it has {:?}", e1.text());
        assert_eq!(e1.rich_report(), 0, "CK-02: no bold and no link");
    }

    /// CG-01 and CG-02 (REQ-240): 1,048,576 letters are kept, previewed to the end and pasted whole; one more is
    /// not kept, and a paste by hand still gets them all.
    #[test]
    fn cg_01_cg_02_the_largest_text() {
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let e1 = ProbeEditor::new("raw", "e1", 140, 160);
        let setup = Setup::new("cg01");
        let l = start(&setup);
        const MAX: usize = 1_048_576;
        set_clipboard_units(Some(&vec![u16::from(b'a'); MAX]));
        std::thread::sleep(Duration::from_millis(1_000));
        e1.focus();
        let s = rows_now(&l, "CG-01 kept", 1);
        assert_eq!(s.hreadouts[0], 1);
        let s = l.wait_for(Duration::from_secs(10), "CG-01 preview", |t| t.hscroll.len() == 3);
        let pieces = s.hscroll[1];
        assert_eq!(s.hscroll[2], MAX - (pieces - 1) * 4_096, "the last piece's length");
        let rc = rect_of(l.hwnd);
        // The wheel's delta is 16 bits wide: at most 273 notches in one event.
        for _ in 0..400 {
            if l.state().hscroll.first() == Some(&(pieces - 1)) {
                break;
            }
            wheel_at(rc.right - 120, (rc.top + rc.bottom) / 2, -270);
        }
        l.wait_for(Duration::from_secs(1), "CG-01: the preview scrolls to its last line", |t| t.hscroll.first() == Some(&(pieces - 1)));
        chord(VK_CONTROL, VK_RETURN);
        l.wait_hidden("CG-01 hidden");
        assert!(wait_until(Duration::from_secs(10), || e1.units().len() == MAX), "CG-01: the whole text pasted; {} units", e1.units().len());
        assert!(e1.units().iter().all(|u| *u == u16::from(b'a')));
        // CG-02.
        send_to(e1.text_box, 0x000C, 0);
        set_clipboard_units(Some(&vec![u16::from(b'a'); MAX + 1]));
        std::thread::sleep(Duration::from_millis(1_500));
        ctrl(b'V');
        assert!(wait_until(Duration::from_secs(10), || e1.units().len() == MAX + 1), "CG-02: the clipboard still gives every character");
        let s = rows_now(&l, "CG-02 not kept", 1);
        assert_eq!(s.hreadouts[0], 1, "CG-02: nothing added, no placeholder");
        press(VK_ESCAPE);
    }

    /// CQ-33 (REQ-220): an unpaired surrogate shows as U+FFFD, is found by it, and is taken as it was.
    #[test]
    fn cq_33_an_unpaired_surrogate_is_taken_as_it_was() {
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let setup = Setup::new("cq33");
        let l = start(&setup);
        let item = [0x61u16, 0xD800, 0x62];
        set_clipboard_units(Some(&item));
        std::thread::sleep(Duration::from_millis(300));
        put_uncollected_text("other");
        let s = rows_now(&l, "CQ-33 one row", 1);
        assert_eq!(s.hrows[0].text, "a\u{FFFD}b", "CQ-33: the row");
        l.wait("CQ-33 preview", |t| t.hpreview.as_deref().is_some_and(|p| p.ends_with("\tlines\t1\ta\u{FFFD}b")));
        let s = l.history_search("a\u{FFFD}b");
        assert_eq!(s.hrows.len(), 1, "CQ-33: found");
        chord(VK_SHIFT, VK_RETURN);
        l.wait_hidden("CQ-33 copied");
        assert!(wait_until(WAIT, || clipboard_units().as_deref() == Some(&item[..])), "CQ-33: {:?}", clipboard_units());
    }

    /// CQ-34 (REQ-260, REQ-220): the six other line breaks show as spaces in the row and are taken unchanged.
    #[test]
    fn cq_34_other_line_breaks_are_taken_unchanged() {
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let setup = Setup::new("cq34");
        let l = start(&setup);
        let item = units("a\u{B}b\u{C}c\u{85}d\u{2028}e\u{2029}f\ng");
        set_clipboard_units(Some(&item));
        std::thread::sleep(Duration::from_millis(300));
        put_uncollected_text("other");
        let s = rows_now(&l, "CQ-34 one row", 1);
        assert_eq!(s.hrows[0].text, "a b c d e f g", "CQ-34: the row");
        let s = l.history_search("g");
        assert_eq!(s.hrows.len(), 1, "CQ-34: found");
        chord(VK_SHIFT, VK_RETURN);
        l.wait_hidden("CQ-34 copied");
        assert!(wait_until(WAIT, || clipboard_units().as_deref() == Some(&item[..])), "CQ-34: {:?}", clipboard_units());
    }

    // ------------------------------------------------------------------------------------ menus and keys

    /// REQ-276, REQ-277: a right-click on a row highlights it and opens its item menu with each entry's key; Esc
    /// closes it with the history still in front; the menu's 置顶, 取消置顶 and 删除 act.
    #[test]
    fn req_276_the_item_menu_by_right_click_and_from_the_keyboard() {
        let _one = serial();
        let _clip = Clipboard::save();
        let _desk = Desk::new();
        let setup = Setup::new("r276");
        let l = start(&setup);
        copy_all(&["two", "one"]);
        let s = rows_now(&l, "two rows", 2);
        let dpi = ft_launcher_win::monitors::enumerate().infos[s.hplace[0] as usize].dpi;
        click_client(l.hwnd, dpi.px(120), dpi.px(56 + 44 + 22), true);
        let s = l.wait("the item menu", |t| t.menu.is_some());
        assert_eq!(s.hselected, Some(1), "the right-clicked row is highlighted");
        assert_eq!(s.menu.unwrap(), strs(&["粘贴  Ctrl+Enter", "仅复制  Shift+Enter", "置顶  Ctrl+P", "删除  Ctrl+D"]));
        press(VK_ESCAPE);
        l.wait("menu closed", |t| t.menu.is_none());
        assert!(l.shown() && wait_until(WAIT, || foreground() == l.hwnd), "the history stays in front");
        l.choose_history("置顶");
        l.wait("pinned from the menu", |t| zones(t) == (strs(&["two"]), strs(&["one"])));
        let items = l.choose_history("取消置顶");
        assert!(items.contains(&"取消置顶  Ctrl+P".to_string()), "{items:?}");
        l.wait("unpinned", |t| zones(t) == (strs(&[]), strs(&["two", "one"])));
        l.choose_history("删除");
        l.wait("deleted", |t| row_texts(t) == vec!["one"]);
        press(VK_ESCAPE);
    }
}

/// 03's actions in the result area (K-06 to K-11, spec 2.8). The test build hands no address to a browser and no
/// network path to Explorer: it records them, and the state file reports them as `opened` and `explorer` lines.
/// Only K-09 opens real file manager windows, on the test's own folder, and closes them.
mod actions {
    use super::*;
    use ft_launcher_core::placement::Dpi;
    use ft_launcher_win::windows::Win32::UI::HiDpi::GetDpiForWindow;
    use ft_launcher_win::windows::Win32::UI::Input::KeyboardAndMouse::VK_DOWN;

    const SEARCHES: [&str; 3] = ["用必应搜索", "用Google搜索", "用百度搜索"];

    fn action_names(s: &State) -> Vec<&str> {
        s.actions.iter().map(|a| a.name.as_str()).collect()
    }

    fn pick(list: &str, index: usize) -> Option<(String, usize)> {
        Some((list.to_string(), index))
    }

    /// The text a percent-encoded query value stands for.
    fn decoded(value: &str) -> String {
        let b = value.as_bytes();
        let mut out = Vec::new();
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'%' && i + 2 < b.len() {
                out.push(u8::from_str_radix(&value[i + 1..i + 3], 16).expect("two hex digits after %"));
                i += 3;
            } else {
                out.push(b[i]);
                i += 1;
            }
        }
        String::from_utf8(out).expect("UTF-8")
    }

    /// K-06: the address, with `https://` added, is handed over once Enter has hidden the window.
    #[test]
    fn k06_open_url_hands_the_address_over() {
        let _one = serial();
        let _desk = Desk::new();
        let setup = Setup::new("k06");
        let l = setup.start();
        l.summon();
        let s = l.search("github.com/rust-lang");
        assert_eq!(s.actions.first().map(|a| (a.kind.as_str(), a.target.as_str())), Some(("open-url", "https://github.com/rust-lang")), "K-06: {:?}", s.actions);
        assert_eq!(s.pick, pick("action", 0), "REQ-301: the first line is selected");
        press(VK_RETURN);
        l.wait_hidden("K-06: Enter hides the window");
        let s = l.wait("K-06: the address handed over", |s| !s.opened.is_empty());
        assert_eq!(s.opened, ["https://github.com/rust-lang"]);
        assert!(!l.notice_shown(), "no failure");
    }

    /// K-07: a number, a version and text with a space are not addresses; each gets the three web searches.
    #[test]
    fn k07_no_open_url_for_numbers_versions_and_spaces() {
        let _one = serial();
        let _desk = Desk::new();
        let setup = Setup::new("k07");
        let l = setup.start();
        l.summon();
        for q in ["3.14", "v1.2", "hello world.com"] {
            l.clear();
            let s = l.search(q);
            assert!(s.actions.iter().all(|a| a.section == "WebSearch" && a.kind == "web-search"), "K-07 {q}: {:?}", s.actions);
            assert_eq!(action_names(&s), SEARCHES, "K-07 {q}");
            assert!(s.actions.iter().all(|a| a.target == q), "K-07 {q}: each searches the text");
        }
    }

    /// K-08: the entry comes first and is selected; open URL is the next line down.
    #[test]
    fn k08_the_entry_comes_before_open_url() {
        let _one = serial();
        let _desk = Desk::new();
        let setup = Setup::new("k08");
        let file = setup.root.dir("docs").join("readme.txt");
        std::fs::write(&file, b"K-08").unwrap();
        setup.write_user_data(&user_with(&[(&file, false)]));
        let l = setup.start();
        l.summon();
        let s = l.search("readme.txt");
        assert_eq!(s.names(), ["readme.txt"], "K-08: the entry");
        assert_eq!(s.pick, pick("row", 0), "K-08: the entry is the first line, selected");
        assert_eq!(s.actions.first().map(|a| a.name.as_str()), Some("打开网址"), "{:?}", s.actions);
        press(VK_DOWN);
        l.wait("K-08: open URL right after the entry", |s| s.pick == pick("action", 0));
    }

    /// K-09: a folder opens in the file manager; a file opens its folder with the file selected. On the test's own
    /// folder, since `D:` may not exist on the desk; every file manager window the test opened there is closed, also
    /// when an assertion fails midway.
    #[test]
    fn k09_go_to_path_opens_a_folder_and_selects_a_file() {
        let _one = serial();
        let _desk = Desk::new();
        let setup = Setup::new("k09");
        let folder = setup.root.dir("资料");
        let file = folder.join("周报.txt");
        std::fs::write(&file, b"K-09").unwrap();
        let opened_here = OpenedOn::new(&folder);
        let before = &opened_here.before;
        let l = setup.start();
        l.summon();
        let s = l.search(&folder.display().to_string());
        assert_eq!(s.actions.first().map(|a| a.kind.as_str()), Some("go-to-path"), "{:?}", s.actions);
        press(VK_RETURN);
        l.wait_hidden("K-09: Enter hides the window");
        let mut seen = Vec::new();
        let opened = wait_until(Duration::from_secs(10), || {
            seen = new_folder_windows(before, &folder);
            !seen.is_empty()
        });
        let mut selected = false;
        if opened {
            l.summon();
            l.clear();
            l.search(&file.display().to_string());
            press(VK_RETURN);
            l.wait_hidden("K-09: Enter hides the window");
            selected = wait_until(Duration::from_secs(10), || {
                seen = new_folder_windows(before, &folder);
                seen.iter().any(|w| w.selected.len() == 1 && same_path(&w.selected[0], &file))
            });
        }
        assert!(opened, "K-09: the folder opens in the file manager");
        assert!(selected, "K-09: the file's folder opens with the file selected; got {seen:?}");
        assert!(!l.notice_shown(), "no failure");
    }

    /// K-10: a path that does not exist gives a notice, records nothing, and the focus goes back to the window in
    /// front at summon (REQ-306), since nothing opened.
    #[test]
    fn k10_a_missing_path_fails_visibly_and_records_nothing() {
        let _one = serial();
        let desk = Desk::new();
        let setup = Setup::new("k10");
        let missing = setup.root.0.join("不存在");
        let l = setup.start();
        l.summon();
        let s = l.search(&missing.display().to_string());
        assert_eq!(s.actions.first().map(|a| a.kind.as_str()), Some("go-to-path"), "{:?}", s.actions);
        press(VK_RETURN);
        l.wait_hidden("K-10: Enter hides the window");
        l.wait_notice("K-10: the failure notice", "无法前往");
        assert!(l.notice_shown(), "K-10: the notice is on screen");
        assert!(
            wait_until(WAIT, || foreground() == desk.editor),
            "REQ-306: the editor has the focus back after the failure; {}\n{}\ntimeline:\n{}",
            person_report(),
            desk_report(),
            timeline()
        );
        l.summon();
        l.clear();
        let s = l.wait_shown("the empty view", |s| s.text.is_empty());
        assert!(s.section("Recent").is_empty(), "K-10: nothing new in the recent area: {:?}", s.rows);
        assert!(s.opened.is_empty() && s.explorer.is_empty(), "nothing handed over");
    }

    /// K-11 and REQ-304: a click on 用必应搜索 searches the whole text; the query value decodes to it, and the
    /// address has no other parameter.
    #[test]
    fn k11_web_search_encodes_the_whole_text() {
        let _one = serial();
        let _desk = Desk::new();
        let setup = Setup::new("k11");
        let l = setup.start();
        l.summon();
        let text = "a&b #1 中文";
        let s = l.search(text);
        assert!(s.rows.is_empty(), "no entry above the actions: {:?}", s.rows);
        assert_eq!(action_names(&s), SEARCHES, "K-11: the web searches only");
        // SAFETY: plain query on the launcher's window.
        let dpi = Dpi(unsafe { GetDpiForWindow(l.hwnd) });
        click_client(l.hwnd, dpi.px(200), dpi.px(56 + 22), false);
        l.wait_hidden("REQ-304: a click runs the action and hides the window");
        let s = l.wait("K-11: the address handed over", |s| !s.opened.is_empty());
        assert_eq!(s.opened.len(), 1, "{:?}", s.opened);
        let address = &s.opened[0];
        let value = address.strip_prefix("https://www.bing.com/search?q=").unwrap_or_else(|| panic!("K-11: {address}"));
        assert!(!value.contains(['&', '#', ' ', '?']), "K-11: no other parameter or fragment: {address}");
        assert_eq!(decoded(value), text, "K-11: {address}");
    }

    /// Spec 2.8 and the operator's decision 7.3: `actions.json` applies while the window shows; a file that does not
    /// parse leaves the last good settings in force.
    #[test]
    fn actions_json_applies_while_running() {
        let _one = serial();
        let _desk = Desk::new();
        let setup = Setup::new("actions-json");
        let l = setup.start();
        l.summon();
        let s = l.search("abc");
        assert_eq!(action_names(&s), SEARCHES);
        setup.write_actions_json(
            r#"{ "v": 1, "data": { "engines": [
                { "name": "必应", "template": "https://www.bing.com/search?q={q}", "enabled": false },
                { "name": "Google", "template": "https://www.google.com/search?q={q}", "enabled": true },
                { "name": "百度", "template": "https://www.baidu.com/s?wd={q}", "enabled": false } ] } }"#,
        );
        l.wait_shown("only Google's search", |s| action_names(s) == ["用Google搜索"]);
        setup.write_actions_json(r#"{ "v": 1, "data": { "disabled": ["web-search", "open-url"] } }"#);
        let s = l.wait_shown("no action line", |s| s.actions.is_empty());
        assert!(s.status.is_some(), "no match shows: {:?}", s.status);
        setup.write_actions_json("{ broken");
        assert!(wait_until(WAIT, || l.log_text().contains("action settings file changed but could not be used")), "the bad file is logged");
        let s = l.state();
        assert!(s.actions.is_empty(), "the last good settings stay: {:?}", s.actions);
        assert!(l.shown());
    }
}

/// 03's named actions on the real window, in a desktop-tests build: power actions reach the build's recorder
/// (`ran`), never the system. Every test proves the build before any input.
mod named_actions {
    use super::*;
    use ft_launcher_core::placement::Dpi;
    use ft_launcher_win::windows::Win32::UI::HiDpi::GetDpiForWindow;
    use ft_launcher_win::windows::Win32::UI::Input::KeyboardAndMouse::VK_DOWN;

    fn pinned(ids: &[&str]) -> UserData {
        UserData { pinned: ids.iter().map(|id| EntryKey::new(format!("action|{id}"))).collect(), ..UserData::default() }
    }

    /// The section and id of every action line.
    fn named(s: &State) -> Vec<(&str, &str)> {
        s.actions.iter().map(|a| (a.section.as_str(), a.kind.as_str())).collect()
    }

    /// The client point in the middle of the `line`-th line of the view, counted from the first shown.
    fn line_point(l: &Launcher, line: usize) -> (i32, i32) {
        // SAFETY: plain query on the launcher's window.
        let dpi = Dpi(unsafe { GetDpiForWindow(l.hwnd) });
        (dpi.px(200), dpi.px(56 + 44 * line as u32 + 22))
    }

    /// The line of the view an action's line is on.
    fn line_of(s: &State, kind: &str) -> usize {
        let j = s.actions.iter().position(|a| a.kind == kind).unwrap_or_else(|| panic!("{kind} in {:?}", s.actions));
        s.lines.iter().enumerate().filter(|(_, k)| *k == "action").nth(j).map(|(i, _)| i).expect("its line")
    }

    /// K-01: `suoping` finds 锁屏 first; Enter hides, gives the focus back and locks, with no confirm step. 锁屏 is
    /// recent afterwards.
    #[test]
    fn k01_suoping_locks_and_gives_the_focus_back() {
        let _one = serial();
        let mut setup = Setup::new("k01");
        // Summoned again, the window shows the recent area, not the last text.
        setup.settings.input_retention = InputRetention::Immediately;
        let l = setup.start_test_build();
        // The build marker is checked above, before the editor probe's click or any other input.
        let desk = Desk::new();
        l.summon();
        let s = l.search("suoping");
        assert_eq!(named(&s).first(), Some(&("Results", "lock")), "K-01: {:?}", s.actions);
        assert_eq!(s.pick, Some(("action".to_string(), 0)), "the first line is selected");
        press(VK_RETURN);
        l.wait_hidden("K-01: Enter hides the window");
        let s = l.wait("K-01: locked", |s| !s.ran.is_empty());
        assert_eq!(s.ran, ["lock"]);
        assert_eq!(s.confirm, None, "no confirm step");
        assert!(wait_until(WAIT, || foreground() == desk.editor), "K-01: the focus goes back");
        l.summon();
        let s = l.wait_shown("锁屏 recent", |s| named(s).contains(&("Recent", "lock")));
        assert_eq!(s.ran, ["lock"], "nothing more ran");
    }

    /// K-02: Enter on 关机 shows the step with Cancel selected; Esc closes it, nothing runs, and 01's rule follows.
    #[test]
    fn k02_shut_down_asks_and_escape_cancels() {
        let _one = serial();
        let setup = Setup::new("k02");
        let l = setup.start_test_build();
        // The build marker is checked above, before the editor probe's click or any other input.
        let _desk = Desk::new();
        l.summon();
        l.search("关机");
        press(VK_RETURN);
        let s = l.wait_step("K-02: the step");
        assert_eq!(s.confirm, Some(("shut-down".to_string(), "cancel".to_string())), "K-02: Cancel selected");
        assert!(s.ran.is_empty());
        press(VK_ESCAPE);
        let s = l.wait_shown("K-02: Esc closes the step and clears the text", |s| s.confirm.is_none() && s.text.is_empty());
        assert!(s.ran.is_empty(), "K-02: nothing ran");
        std::thread::sleep(Duration::from_millis(500));
        assert!(l.state().ran.is_empty() && l.shown());
    }

    /// K-03: Enter held down for two seconds opens the step and stays there: no repeat confirms.
    #[test]
    fn k03_a_held_enter_stays_at_the_confirm() {
        let _one = serial();
        let setup = Setup::new("k03");
        let l = setup.start_test_build();
        // The build marker is checked above, before the editor probe's click or any other input.
        let _desk = Desk::new();
        l.summon();
        l.search("关机");
        hold(VK_RETURN, Duration::from_secs(2));
        let s = l.wait_step("K-03: the step");
        assert_eq!(s.confirm, Some(("shut-down".to_string(), "cancel".to_string())), "K-03: still on Cancel");
        std::thread::sleep(Duration::from_millis(500));
        let s = l.state();
        assert!(s.ran.is_empty() && l.shown(), "K-03: nothing ran: {:?}", s.ran);
        press(VK_ESCAPE);
        l.wait("closed", |s| s.confirm.is_none());
    }

    /// K-04: a pinned 重启 asks from the pinned area too; Down, then Enter runs it.
    #[test]
    fn k04_a_pinned_restart_asks_from_the_pinned_area() {
        let _one = serial();
        let setup = Setup::new("k04");
        setup.write_user_data(&pinned(&["restart"]));
        let l = setup.start_test_build();
        // The build marker is checked above, before the editor probe's click or any other input.
        let _desk = Desk::new();
        let s = l.summon();
        assert_eq!(named(&s), [("Pinned", "restart")], "K-04");
        assert_eq!(s.pick, Some(("action".to_string(), 0)));
        press(VK_RETURN);
        let s = l.wait_step("K-04: the step");
        assert_eq!(s.confirm, Some(("restart".to_string(), "cancel".to_string())));
        assert!(s.ran.is_empty(), "K-04: not before the confirm");
        press(VK_DOWN);
        l.wait("Proceed selected", |s| s.confirm.as_ref().is_some_and(|c| c.1 == "proceed"));
        press(VK_RETURN);
        l.wait_hidden("K-04: confirmed");
        let s = l.wait("K-04: restarted", |s| !s.ran.is_empty());
        assert_eq!(s.ran, ["restart"]);
    }

    /// K-05: 注销 runs only after the confirm, and only once what was saved before is on disk: the pin made just
    /// before is in the data file when the action is recorded.
    #[test]
    fn k05_sign_out_runs_only_after_confirm_with_state_on_disk() {
        let _one = serial();
        let setup = Setup::new("k05");
        let l = setup.start_test_build();
        // The build marker is checked above, before the editor probe's click or any other input.
        let _desk = Desk::new();
        l.summon();
        let s = l.search("注销");
        assert_eq!(named(&s).first(), Some(&("Results", "sign-out")));
        let items = l.choose("固定");
        assert_eq!(items, ["固定"], "a named row's menu");
        l.wait_shown("pinned", |s| s.menu.is_none());
        press(VK_RETURN);
        let s = l.wait_step("K-05: the step");
        assert_eq!(s.confirm, Some(("sign-out".to_string(), "cancel".to_string())));
        assert!(s.ran.is_empty(), "K-05: not before the confirm");
        press(VK_DOWN);
        press(VK_RETURN);
        l.wait_hidden("K-05: confirmed");
        l.wait("K-05: signed out", |s| s.ran == ["sign-out"]);
        let disk = std::fs::read_to_string(setup.data.join(ft_launcher_core::persist::USER_DATA_FILE)).expect("the data file");
        assert!(disk.contains("action|sign-out"), "K-05: the pin is on disk when the action runs: {disk}");
    }

    /// K-25: with 关机 switched off it is gone from the results, the pinned area and the recent area alike. A pinned
    /// entry stays out of the recent area, so 关机 starts recent, then is pinned by its menu.
    #[test]
    fn k25_a_switched_off_shut_down_is_hidden_everywhere() {
        let _one = serial();
        let setup = Setup::new("k25");
        let recent = |ids: &[&str]| -> Vec<EntryKey> { ids.iter().map(|id| EntryKey::new(format!("action|{id}"))).collect() };
        setup.write_user_data(&UserData { recents: recent(&["shut-down", "lock"]), ..pinned(&["restart"]) });
        setup.write_actions_json(r#"{ "v": 1, "data": { "disabled": ["shut-down"] } }"#);
        let l = setup.start_test_build();
        // The build marker is checked above, before the editor probe's click or any other input.
        let _desk = Desk::new();
        let s = l.summon();
        assert_eq!(named(&s), [("Pinned", "restart"), ("Recent", "lock")], "K-25: not recent any more on screen");
        for q in ["关机", "Shutdown", "guanji"] {
            l.clear();
            let s = l.search(q);
            assert!(s.actions.iter().all(|a| a.kind != "shut-down"), "K-25 {q}: {:?}", s.actions);
        }
        setup.write_actions_json(r#"{ "v": 1, "data": { "disabled": [] } }"#);
        l.clear();
        l.wait_shown("switched on again, it is recent again", |s| named(s).contains(&("Recent", "shut-down")));
        let s = l.search("关机");
        assert_eq!(named(&s).first(), Some(&("Results", "shut-down")));
        assert_eq!(l.choose("固定"), ["固定"], "a named row's menu");
        l.wait_shown("pinned", |s| s.menu.is_none());
        l.clear();
        l.wait_shown("pinned, not recent", |s| named(s).contains(&("Pinned", "shut-down")) && !named(s).contains(&("Recent", "shut-down")));
        setup.write_actions_json(r#"{ "v": 1, "data": { "disabled": ["shut-down"] } }"#);
        l.wait_shown("K-25: not pinned any more on screen", |s| named(s) == [("Pinned", "restart"), ("Recent", "lock")]);
        assert!(l.state().ran.is_empty());
    }

    /// 清空使用历史 asks first; confirmed, the recent area is empty and the pins stay.
    #[test]
    fn clear_usage_history_confirms_then_clears() {
        let _one = serial();
        let mut setup = Setup::new("clear-usage");
        setup.settings.input_retention = InputRetention::Immediately;
        setup.write_user_data(&pinned(&["restart"]));
        let l = setup.start_test_build();
        // The build marker is checked above, before the editor probe's click or any other input.
        let _desk = Desk::new();
        l.summon();
        l.search("锁屏");
        press(VK_RETURN);
        l.wait("locked", |s| s.ran == ["lock"]);
        l.summon();
        l.wait_shown("锁屏 recent", |s| named(s).contains(&("Recent", "lock")));
        l.search("清空使用历史");
        press(VK_RETURN);
        let s = l.wait_step("the step");
        assert_eq!(s.confirm, Some(("clear-usage-history".to_string(), "cancel".to_string())));
        press(VK_DOWN);
        press(VK_RETURN);
        l.wait_hidden("confirmed: the window hides");
        l.summon();
        let s = l.wait_shown("cleared", |s| !named(s).iter().any(|(section, _)| *section == "Recent"));
        assert_eq!(named(&s), [("Pinned", "restart")], "the pins stay");
        assert_eq!(s.ran, ["lock"], "clearing is no power action");
    }

    /// SAFE-301: a step is void once the window hides; summoned again, Enter starts over at Cancel.
    #[test]
    fn safe301_a_confirm_is_void_after_hide_and_summon() {
        let _one = serial();
        let setup = Setup::new("safe301");
        setup.write_user_data(&pinned(&["restart"]));
        let l = setup.start_test_build();
        // The build marker is checked above, before the editor probe's click or any other input.
        let _desk = Desk::new();
        l.summon();
        press(VK_RETURN);
        l.wait_step("the step");
        press(VK_DOWN);
        l.wait("Proceed selected", |s| s.confirm.as_ref().is_some_and(|c| c.1 == "proceed"));
        hotkey();
        l.wait_hidden("the hotkey hides it");
        let s = l.summon();
        assert_eq!(s.confirm, None, "SAFE-301: the step is void");
        press(VK_RETURN);
        let s = l.wait_step("a new step");
        assert_eq!(s.confirm, Some(("restart".to_string(), "cancel".to_string())), "SAFE-301: from Cancel again");
        press(VK_RETURN);
        let s = l.wait_shown("Enter on Cancel closes it", |s| s.confirm.is_none());
        assert!(s.ran.is_empty(), "SAFE-301: nothing ran: {:?}", s.ran);
    }

    /// REQ-311 by mouse: a double-click on 关机 opens nothing; a press elsewhere voids a step; only a plain click on
    /// the proceed line, at least the double-click time after the step opened, runs it.
    #[test]
    fn clicks_never_slip_through() {
        let _one = serial();
        let setup = Setup::new("clicks");
        setup.write_user_data(&pinned(&["restart", "shut-down"]));
        let l = setup.start_test_build();
        // The build marker is checked above, before the editor probe's click or any other input.
        let _desk = Desk::new();
        let s = l.summon();
        assert_eq!(named(&s), [("Pinned", "restart"), ("Pinned", "shut-down")]);
        let (x, y) = line_point(&l, line_of(&s, "shut-down"));
        double_click_client(l.hwnd, x, y);
        std::thread::sleep(double_click_time() + Duration::from_millis(200));
        let s = l.state();
        assert_eq!((s.confirm.clone(), s.ran.clone()), (None, Vec::new()), "a double-click opens nothing");
        assert!(l.shown());
        l.search("关机");
        press(VK_RETURN);
        l.wait_step("the step");
        std::thread::sleep(double_click_time() + Duration::from_millis(200));
        // SAFETY: plain query on the launcher's window.
        let dpi = Dpi(unsafe { GetDpiForWindow(l.hwnd) });
        click_client(l.hwnd, dpi.px(8), dpi.px(28), false);
        l.wait_shown("a press on the input row voids the step", |s| s.confirm.is_none());
        press(VK_RETURN);
        l.wait_step("the step again");
        press(VK_DOWN);
        l.wait("Proceed selected", |s| s.confirm.as_ref().is_some_and(|c| c.1 == "proceed"));
        assert!(l.state().ran.is_empty());
        std::thread::sleep(double_click_time() + Duration::from_millis(200));
        let (x, y) = line_point(&l, 2);
        click_client(l.hwnd, x, y, false);
        l.wait_hidden("a deliberate click on the proceed line");
        let s = l.wait("shut down", |s| !s.ran.is_empty());
        assert_eq!(s.ran, ["shut-down"]);
    }
}

/// 03's attached content on the real window, in a desktop-tests build (REQ-325 to REQ-330, SAFE-303, K-12 to K-16).
/// Copies come from the kit's `Copier`, a window of the test process that owns what it copies as a real program
/// does; the kit's `copy_text` and `copy_files` copy with no owner, and are used only where bring-in is off. Every
/// test proves the build before any input.
mod attached_content {
    use super::*;
    use ft_launcher_win::windows::Win32::UI::HiDpi::GetDpiForWindow;
    use ft_launcher_win::windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_BACK, VK_SHIFT};

    const SEARCHES: [&str; 3] = ["用必应搜索", "用Google搜索", "用百度搜索"];
    const BRING_IN_OFF: &str = r#"{ "v": 1, "data": { "bring_in_seconds": 0 } }"#;

    /// [`Setup::start_test_build`], then time for the clipboard thread to begin listening.
    fn start(setup: &Setup) -> Launcher {
        let l = setup.start_test_build();
        std::thread::sleep(Duration::from_millis(400));
        l
    }

    fn action_names(s: &State) -> Vec<&str> {
        s.actions.iter().map(|a| a.name.as_str()).collect()
    }

    fn text_line(text: &str) -> AttachedLine {
        AttachedLine { kind: "text".into(), count: text.chars().count(), label: text.into(), age_ms: None }
    }

    /// The attached line without its age.
    fn without_age(s: &State) -> Option<AttachedLine> {
        s.attached.clone().map(|a| AttachedLine { age_ms: None, ..a })
    }

    /// Summons the launcher and waits for the view of this showing, then a moment more: what a summon brings in is
    /// reported with the view of that summon, so a state read now has it or never will.
    fn summon_settled(l: &Launcher) -> State {
        l.summon();
        l.wait_shown("the launcher's view", |s| s.mode == "launcher");
        std::thread::sleep(Duration::from_millis(300));
        l.state()
    }

    /// What a view shows (its lines, rows, actions, status and pick), to compare one with another.
    fn view(s: &State) -> String {
        format!("{:#?}", (&s.lines, s.names(), &s.actions, &s.status, &s.pick))
    }

    fn hide(l: &Launcher) {
        press(VK_ESCAPE);
        l.wait_hidden("Esc on an empty box hides the window");
    }

    fn ctrl(letter: u8) {
        chord(VK_CONTROL, VIRTUAL_KEY(u16::from(letter)));
    }

    /// Every file under the test's folder (data, state file, log, stores) holding `needle` as UTF-8 or UTF-16, read
    /// once the launcher has ended. A folder or file that cannot be read fails the test: the scan never passes by
    /// not looking. It must have read the state file and the log.
    fn traces(setup: &Setup, needle: &str) -> Vec<String> {
        let forms: [Vec<u8>; 2] = [needle.as_bytes().to_vec(), needle.encode_utf16().flat_map(u16::to_le_bytes).collect()];
        let mut found = Vec::new();
        let mut read = Vec::new();
        let mut dirs = vec![setup.root.0.clone()];
        while let Some(dir) = dirs.pop() {
            let entries = std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("the scan could not read {}: {e}", dir.display()));
            for e in entries {
                let path = e.unwrap_or_else(|e| panic!("the scan could not read an entry of {}: {e}", dir.display())).path();
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("the scan could not read {}: {e}", path.display()));
                if forms.iter().any(|f| bytes.windows(f.len()).any(|w| w == f.as_slice())) {
                    found.push(path.display().to_string());
                }
                read.push(path);
            }
        }
        for must in [setup.state_file(), setup.data.join("launcher.log")] {
            assert!(read.iter().any(|p| same_path(p, &must)), "the scan did not read {}", must.display());
        }
        found
    }

    /// Closes the windows of the tool a test opened when dropped, also when an assertion fails first. The tool
    /// writes its record before its window appears, so the guard looks again for up to two seconds: it stops once
    /// it has closed a window and none is left, and otherwise when the two seconds are up.
    struct CloseTargets;

    impl Drop for CloseTargets {
        fn drop(&mut self) {
            let end = Instant::now() + Duration::from_secs(2);
            let mut closed = false;
            loop {
                let open: Vec<_> = windows_of("FtProbe", "ft-probe target").into_iter().filter(|&h| driven(h)).collect();
                if open.is_empty() && closed {
                    return;
                }
                for &h in &open {
                    close(h);
                }
                closed |= !open.is_empty();
                if Instant::now() >= end {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }

    /// The screen's pixels in this rectangle (screen coordinates), as 32-bit pixels. A capture that fails panics
    /// saying so, never with pixels that are not the screen's.
    fn screen_pixels(x: i32, y: i32, w: i32, h: i32) -> Vec<u8> {
        use ft_launcher_win::windows::Win32::Graphics::Gdi::{
            BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SelectObject, BITMAPINFO,
            BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, SRCCOPY,
        };
        assert!(w > 0 && h > 0, "an empty rectangle: {w} x {h}");
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buf = vec![0u8; (w * h * 4) as usize];
        // SAFETY: device contexts and a bitmap made and released here; the buffer is sized for the bitmap, which is
        // out of its device context when its bits are read, as `GetDIBits` requires.
        let (made, copied, lines) = unsafe {
            let screen = GetDC(None);
            let mem = CreateCompatibleDC(Some(screen));
            let bmp = CreateCompatibleBitmap(screen, w, h);
            let made = !screen.is_invalid() && !mem.is_invalid() && !bmp.is_invalid();
            let mut copied = false;
            let mut lines = 0;
            if made {
                let old = SelectObject(mem, bmp.into());
                copied = BitBlt(mem, 0, 0, w, h, Some(screen), x, y, SRCCOPY).is_ok();
                SelectObject(mem, old);
                lines = GetDIBits(mem, bmp, 0, h as u32, Some(buf.as_mut_ptr() as *mut _), &mut info, DIB_RGB_COLORS);
            }
            if !bmp.is_invalid() {
                let _ = DeleteObject(bmp.into());
            }
            if !mem.is_invalid() {
                let _ = DeleteDC(mem);
            }
            ReleaseDC(None, screen);
            (made, copied, lines)
        };
        assert!(made, "the screen capture failed: no device context or bitmap for {w} x {h}");
        assert!(copied, "the screen capture failed: BitBlt of {w} x {h} at ({x}, {y})");
        assert_eq!(lines, h, "the screen capture failed: GetDIBits read {lines} of {h} lines");
        buf
    }

    /// [`screen_pixels`] once two captures 150 ms apart agree.
    fn settled_pixels(x: i32, y: i32, w: i32, h: i32) -> Vec<u8> {
        let mut last = screen_pixels(x, y, w, h);
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(150));
            let now = screen_pixels(x, y, w, h);
            if now == last {
                return now;
            }
            last = now;
        }
        panic!("the input row did not settle");
    }

    /// How many different colours these pixels hold.
    fn colours(pixels: &[u8]) -> usize {
        let mut seen: Vec<&[u8]> = pixels.chunks(4).collect();
        seen.sort_unstable();
        seen.dedup();
        seen.len()
    }

    /// K-12 and amendment 4: `hello` copied by a program and the window summoned within a second shows it as the
    /// chip, with only the three web searches, each on `hello`. The age the tap gave the copy agrees with this
    /// test's clock between the copy and the hotkey. Typing `bing` leaves 用必应搜索, and Enter searches `hello`.
    #[test]
    fn k12_brought_in_text_searches_with_bing() {
        let _one = serial();
        let _clip = Clipboard::save();
        let setup = Setup::new("k12");
        let l = start(&setup);
        // The build marker is checked above, before the editor probe's click or any other input.
        let _desk = Desk::new();
        let copier = Copier::new();
        let (before_copy, after_copy) = copier.copy_timed("hello");
        // The launcher's read of the copy lands within a few ms; the summon comes after it (REQ-325's 0 ≤ age).
        std::thread::sleep(Duration::from_millis(100));
        front_editor_if_needed();
        let before_hotkey = Instant::now();
        hotkey();
        let after_hotkey = Instant::now();
        let s = l.wait_shown("K-12: summoned with the copy", |s| s.attached.is_some());
        assert!(after_hotkey - before_copy < Duration::from_secs(1), "K-12: summoned within a second of the copy");
        assert_eq!(without_age(&s), Some(text_line("hello")), "K-12: the chip");
        // The copy's update was posted between `before_copy` and `after_copy`, the hotkey's between `before_hotkey`
        // and `after_hotkey`; both message times are tick counts, each up to one tick (at most 16 ms) behind the
        // moment, so their difference is off by less than one tick either way. Two ticks of tolerance.
        let age = i128::from(s.attached.as_ref().and_then(|a| a.age_ms).expect("amendment 4: the age at the summon"));
        let ms = |d: Duration| d.as_millis() as i128;
        let low = ms(before_hotkey - after_copy) - 32;
        let high = ms(after_hotkey - before_copy) + 32;
        assert!((low..=high).contains(&age), "amendment 4: the tap's age {age} ms is not within [{low}, {high}] ms of this test's clock");
        assert!(s.rows.is_empty(), "K-12: only content actions: {:?}", s.names());
        assert_eq!(action_names(&s), SEARCHES, "K-12: the three web searches");
        assert!(s.actions.iter().all(|a| a.kind == "web-search" && a.target == "hello"), "K-12: each on hello: {:?}", s.actions);
        let s = l.search("bing");
        assert_eq!(action_names(&s), ["用必应搜索", "取色"], "K-12: bing");
        assert_eq!(s.actions[0].target, "hello", "K-12: it searches the attached text");
        assert_eq!(s.pick, Some(("action".to_string(), 0)));
        press(VK_RETURN);
        l.wait_hidden("K-12: Enter hides the window");
        let s = l.wait("K-12: the address handed over", |s| !s.opened.is_empty());
        assert_eq!(s.opened, ["https://www.bing.com/search?q=hello"], "K-12: the search is for hello, not bing");
        assert!(!l.notice_shown(), "no failure");
    }

    /// K-12: with the chip, a name typed finds the entry and Enter opens it; Backspace in typed text removes a
    /// character and keeps the chip; on an empty box it removes the chip, and the view is the one without it. The
    /// chip is drawn: where it is, right of the caret's place in the plain box, the row is not plain background
    /// while it is attached, and is after Backspace.
    #[test]
    fn k12_names_backspace_and_the_areas() {
        let _one = serial();
        let _clip = Clipboard::save();
        let setup = Setup::new("k12-names");
        let tools = setup.root.dir("Tools");
        let exe = tools.join("tool.exe");
        probe_copy(&exe);
        setup.write_user_data(&user_with(&[(&exe, false)]));
        let l = start(&setup);
        // The build marker is checked above, before the editor probe's click or any other input.
        let _desk = Desk::new();
        let _tool = CloseTargets;
        let base = summon_settled(&l);
        assert_eq!(base.attached, None);
        let plain_box = rect_of(l.edit());
        hide(&l);
        let copier = Copier::new();
        copier.copy("hello");
        let s = summon_settled(&l);
        assert_eq!(without_age(&s), Some(text_line("hello")), "K-12: the chip");
        let chip_box = rect_of(l.edit());
        // SAFETY: plain query on the launcher's window.
        let caret = 12 * unsafe { GetDpiForWindow(l.hwnd) } as i32 / 96;
        let (x, y) = (plain_box.left + caret, chip_box.top + 2);
        let (w, h) = (chip_box.left - 2 - x, chip_box.bottom - 2 - y);
        assert!(w > 4 && h > 4, "the box moved right of the chip: {plain_box:?} → {chip_box:?}");
        let with_chip = settled_pixels(x, y, w, h);
        assert!(colours(&with_chip) > 1, "K-12: the chip is drawn left of the box");
        let s = l.search("tool");
        assert!(s.names().first().is_some_and(|n| n.starts_with("tool")), "K-12: the name is found: {:?}", s.names());
        press(VK_BACK);
        let s = l.wait("Backspace in typed text removes a character", |s| s.text == "too");
        assert!(s.attached.is_some(), "REQ-330: the chip stays while the box has text");
        press(VK_ESCAPE);
        let s = l.wait_shown("Esc clears the text", |s| s.text.is_empty());
        assert!(s.attached.is_some(), "Esc on typed text keeps the chip");
        assert_eq!(action_names(&s), SEARCHES);
        press(VK_BACK);
        let s = l.wait_shown("K-12: Backspace on the empty box removes the chip", |s| s.attached.is_none());
        assert_eq!(view(&s), view(&base), "K-12: the view without the chip");
        assert!(wait_until(WAIT, || rect_of(l.edit()) == plain_box), "the box is back where it was: {:?}", rect_of(l.edit()));
        let plain = settled_pixels(x, y, w, h);
        let background = screen_pixels(plain_box.right - caret, y, 1, 1);
        assert_eq!(colours(&plain), 1, "K-12: no chip drawn after Backspace");
        assert_eq!(&plain[..4], &background[..], "K-12: the row there is its plain background");
        assert_ne!(with_chip, plain);
        hide(&l);
        copier.copy("hello again");
        let s = summon_settled(&l);
        assert_eq!(without_age(&s), Some(text_line("hello again")));
        l.search("tool");
        press(VK_RETURN);
        assert!(wait_until(Duration::from_secs(5), || record(&setup).is_some()), "K-12: the entry opens with the chip shown");
        l.wait_hidden("hidden by the launch");
    }

    /// The same text copied again by a program is a new copy and is brought in again (the deliberate re-copy).
    #[test]
    fn k12_a_deliberate_recopy_is_brought_in_again() {
        let _one = serial();
        let _clip = Clipboard::save();
        let setup = Setup::new("k12-recopy");
        let l = start(&setup);
        // The build marker is checked above, before the editor probe's click or any other input.
        let _desk = Desk::new();
        let copier = Copier::new();
        copier.copy("same");
        assert_eq!(without_age(&summon_settled(&l)), Some(text_line("same")));
        hide(&l);
        copier.copy("same");
        assert_eq!(without_age(&summon_settled(&l)), Some(text_line("same")), "the re-copy is brought in");
    }

    /// K-13: hidden and summoned again at once, nothing is brought in again.
    #[test]
    fn k13_brought_in_once() {
        let _one = serial();
        let _clip = Clipboard::save();
        let setup = Setup::new("k13");
        let l = start(&setup);
        // The build marker is checked above, before the editor probe's click or any other input.
        let _desk = Desk::new();
        let copier = Copier::new();
        copier.copy("hello");
        assert_eq!(without_age(&summon_settled(&l)), Some(text_line("hello")));
        hide(&l);
        let s = summon_settled(&l);
        assert_eq!(s.attached, None, "K-13: not brought in again");
    }

    /// Risk 2 and the once-rule: the source's exit renders what it still owns, which gives an update with no
    /// owner; the content is the copy brought in already, and a summon right after brings nothing.
    #[test]
    fn k13_an_exit_render_is_the_same_copy() {
        let _one = serial();
        let _clip = Clipboard::save();
        let setup = Setup::new("k13-exit");
        let l = start(&setup);
        // The build marker is checked above, before the editor probe's click or any other input.
        let _desk = Desk::new();
        let copier = Copier::new();
        copier.copy_delayed("late");
        assert_eq!(without_age(&summon_settled(&l)), Some(text_line("late")), "a delayed copy is brought in");
        hide(&l);
        let before = clipboard_seq();
        copier.exit();
        assert!(
            wait_until(Duration::from_secs(1), || clipboard_seq() != before),
            "risk 2: the copier's exit changed nothing on the clipboard, so this test proves nothing"
        );
        std::thread::sleep(Duration::from_millis(150));
        let s = summon_settled(&l);
        assert_eq!(s.attached, None, "the exit render is the copy brought in already");
    }

    /// K-14: five seconds after the copy, past the default three, nothing is brought in.
    #[test]
    fn k14_five_seconds_later_nothing() {
        let _one = serial();
        let _clip = Clipboard::save();
        let setup = Setup::new("k14");
        let l = start(&setup);
        // The build marker is checked above, before the editor probe's click or any other input.
        let _desk = Desk::new();
        let copier = Copier::new();
        copier.copy("hello");
        std::thread::sleep(Duration::from_secs(5));
        let s = summon_settled(&l);
        assert_eq!(s.attached, None, "K-14");
    }

    /// K-15 and SAFE-303: a copy with 02's exclusion mark is not brought in, and its text is nowhere: not on the
    /// window (the state file reports it), not in the log, not in any file under the test's folder.
    #[test]
    fn k15_a_marked_copy_leaves_no_trace() {
        let _one = serial();
        let _clip = Clipboard::save();
        let setup = Setup::new("k15");
        let l = start(&setup);
        // The build marker is checked above, before the editor probe's click or any other input.
        let _desk = Desk::new();
        let copier = Copier::new();
        copier.copy_excluded("Pa55-示例");
        let s = summon_settled(&l);
        assert_eq!(s.attached, None, "K-15: not brought in");
        hide(&l);
        assert!(!l.log_text().contains("Pa55"), "K-15: the log");
        // Ended, so every file it wrote is complete and can be read.
        l.quit();
        assert_eq!(traces(&setup, "Pa55"), Vec::<String>::new(), "K-15: files holding the text");
    }

    /// K-15 with clipboard history recording off (REQ-327).
    #[test]
    fn k15_with_recording_off_too() {
        let _one = serial();
        let _clip = Clipboard::save();
        let mut setup = Setup::new("k15-off");
        setup.recording_off = true;
        let l = start(&setup);
        // The build marker is checked above, before the editor probe's click or any other input.
        let _desk = Desk::new();
        let copier = Copier::new();
        copier.copy_excluded("Pa55-示例");
        let s = summon_settled(&l);
        assert_eq!(s.attached, None, "K-15: not brought in");
        hide(&l);
        assert!(!l.log_text().contains("Pa55"), "K-15: the log");
        // Ended, so every file it wrote is complete and can be read.
        l.quit();
        assert_eq!(traces(&setup, "Pa55"), Vec::<String>::new(), "K-15: files holding the text");
    }

    /// K-16: 仅复制 of the history's `old`, then a summon at once: the take is this program's and is not brought in.
    /// `old` and then `other` were copied past the limit before, so only the take could be; the clipboard holds
    /// `other` until the take puts `old` there, so a take that did nothing fails the test.
    #[test]
    fn k16_copy_only_is_not_brought_in() {
        let _one = serial();
        let _clip = Clipboard::save();
        let setup = Setup::new("k16");
        let l = start(&setup);
        // The build marker is checked above, before the editor probe's click or any other input.
        let _desk = Desk::new();
        let copier = Copier::new();
        copier.copy("old");
        copier.copy("other");
        std::thread::sleep(Duration::from_millis(3200));
        l.history();
        let s = l.wait("the history's rows", |s| s.hrows.len() == 2 && s.hselected == Some(0));
        assert_eq!(s.hrows.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), ["other", "old"]);
        assert_eq!(clipboard_text().as_deref(), Some("other"));
        press(VK_DOWN);
        l.wait("old highlighted", |s| s.hselected == Some(1));
        let before = clipboard_seq();
        chord(VK_SHIFT, VK_RETURN);
        l.wait_hidden("K-16: the take hides the history");
        assert!(wait_until(WAIT, || clipboard_text().as_deref() == Some("old")), "K-16: the take put old on the clipboard");
        assert_ne!(clipboard_seq(), before, "K-16: the take wrote");
        let s = summon_settled(&l);
        assert_eq!(s.attached, None, "K-16: the take is not brought in");
    }

    /// REQ-327: with recording off, a copy is still brought in, and the history gets nothing.
    #[test]
    fn bring_in_works_with_recording_off() {
        let _one = serial();
        let _clip = Clipboard::save();
        let mut setup = Setup::new("bring-in-record-off");
        setup.recording_off = true;
        let l = start(&setup);
        // The build marker is checked above, before the editor probe's click or any other input.
        let _desk = Desk::new();
        let copier = Copier::new();
        copier.copy("hello");
        assert_eq!(without_age(&summon_settled(&l)), Some(text_line("hello")), "REQ-327: brought in");
        hide(&l);
        l.history();
        std::thread::sleep(Duration::from_millis(300));
        assert!(l.state().hrows.is_empty(), "recording off: no history row");
        press(VK_ESCAPE);
        l.wait_hidden("the history hidden");
    }

    /// Bring-in off: a copy changes nothing; the view after it is the view before it, as on `main`.
    #[test]
    fn bring_in_off_is_mains() {
        let _one = serial();
        let _clip = Clipboard::save();
        let setup = Setup::new("bring-in-off");
        setup.write_actions_json(BRING_IN_OFF);
        let l = start(&setup);
        // The build marker is checked above, before the editor probe's click or any other input.
        let _desk = Desk::new();
        let base = summon_settled(&l);
        hide(&l);
        let copier = Copier::new();
        copier.copy("hello");
        let s = summon_settled(&l);
        assert_eq!(s.attached, None, "off: nothing brought in");
        assert_eq!(view(&s), view(&base), "off: the view as before the copy");
    }

    /// REQ-328: Ctrl+V with files on the clipboard attaches them: the chip, the status line, the box moved right of
    /// the chip and still taking text. Bring-in is off, so only the paste attaches.
    #[test]
    fn ctrl_v_of_files_attaches_them() {
        let _one = serial();
        let _clip = Clipboard::save();
        let setup = Setup::new("paste-files");
        setup.write_actions_json(BRING_IN_OFF);
        let dir = setup.root.dir("资料");
        let l = start(&setup);
        // The build marker is checked above, before the editor probe's click or any other input.
        let _desk = Desk::new();
        copy_files(&[&dir.display().to_string()]);
        let s = summon_settled(&l);
        assert_eq!(s.attached, None);
        let before = rect_of(l.edit());
        ctrl(b'V');
        let s = l.wait_shown("REQ-328: the files attached", |s| s.attached.is_some());
        let files = AttachedLine { kind: "files".into(), count: 1, label: "资料".into(), age_ms: None };
        assert_eq!(s.attached, Some(files), "REQ-328: the chip");
        assert_eq!(s.text, "", "nothing pasted into the box");
        assert_eq!(action_names(&s), ["复制路径", "在终端打开"], "REQ-331, REQ-332: the file actions");
        assert_eq!(s.status, None, "no status line");
        let after = rect_of(l.edit());
        assert!(after.left > before.left, "the box moved right of the chip: {before:?} → {after:?}");
        type_text("ab");
        let s = l.wait("the box takes text", |s| s.text == "ab");
        assert!(s.attached.is_some());
    }

    /// Ctrl+V with text on the clipboard pastes into the box, and Ctrl+Z takes it back, as on `main`.
    #[test]
    fn ctrl_v_of_text_inserts_and_undoes_as_before() {
        let _one = serial();
        let _clip = Clipboard::save();
        let setup = Setup::new("paste-text");
        setup.write_actions_json(BRING_IN_OFF);
        let l = start(&setup);
        // The build marker is checked above, before the editor probe's click or any other input.
        let _desk = Desk::new();
        copy_text("xyz");
        assert_eq!(summon_settled(&l).attached, None);
        ctrl(b'V');
        let s = l.wait_shown("the text pasted", |s| s.text == "xyz");
        assert_eq!(s.attached, None, "text is never attached by a paste");
        ctrl(b'Z');
        l.wait_shown("Ctrl+Z undoes the paste", |s| s.text.is_empty());
    }

    /// Hiding drops what is attached even when the typed text is kept (input retention never).
    #[test]
    fn hiding_drops_it_even_when_the_input_is_kept() {
        let _one = serial();
        let _clip = Clipboard::save();
        let mut setup = Setup::new("hide-drops");
        setup.settings.input_retention = InputRetention::Never;
        let l = start(&setup);
        // The build marker is checked above, before the editor probe's click or any other input.
        let _desk = Desk::new();
        let copier = Copier::new();
        copier.copy("hello");
        assert_eq!(without_age(&summon_settled(&l)), Some(text_line("hello")));
        l.search("ab");
        hotkey();
        l.wait_hidden("the hotkey hides the window");
        let s = summon_settled(&l);
        assert_eq!(s.text, "ab", "the typed text is kept");
        assert_eq!(s.attached, None, "the chip is not");
    }
}

/// 03's file actions and the window in front (REQ-303, REQ-331 to REQ-333, SAFE-302, SAFE-305; K-17 to K-20, K-26).
/// Run with `cargo test --features desktop-tests --test desktop -- --test-threads=1 front_and_files::`, only in a
/// cleared slot. Terminal starts reach only the test's own probe copies (`Setup::helpers`); every other start is
/// recorded and starts nothing. The three tests that write the clipboard save its text and put it back.
mod front_and_files {
    use super::*;
    use ft_launcher_win::windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY;
    use std::path::{Path, PathBuf};

    const COPY: &str = "复制路径";
    const TERMINAL: &str = "在终端打开";

    /// A JSON string holding `s`.
    fn json_text(s: &str) -> String {
        let mut out = String::from('"');
        for c in s.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                c => out.push(c),
            }
        }
        out.push('"');
        out
    }

    /// `actions.json` with bring-in off (a folder is attached only by a paste) and this terminal setting.
    fn actions_json(terminal: &str, custom: &str) -> String {
        format!(r#"{{ "v": 1, "data": {{ "bring_in_seconds": 0, "terminal": "{terminal}", "custom_command": {} }} }}"#, json_text(custom))
    }

    /// A path as the file system spells it, without the `\\?\` prefix.
    fn plain(p: &Path) -> String {
        let c = std::fs::canonicalize(p).unwrap().display().to_string();
        c.strip_prefix(r"\\?\").map(str::to_owned).unwrap_or(c)
    }

    /// A copy of the probe as the custom terminal, the only file this test's starts may run.
    fn helper(setup: &mut Setup) -> PathBuf {
        let exe = setup.root.dir("helpers").join("term.exe");
        probe_copy(&exe);
        setup.helpers = vec![exe.clone()];
        setup.write_actions_json(&actions_json("custom", &format!("\"{}\" {{path}}", plain(&exe))));
        exe
    }

    /// [`Setup::start_test_build`], before any input, then time for the clipboard thread to begin listening.
    fn start(setup: &Setup) -> Launcher {
        let l = setup.start_test_build();
        std::thread::sleep(Duration::from_millis(400));
        l
    }

    fn action_names(s: &State) -> Vec<&str> {
        s.actions.iter().map(|a| a.name.as_str()).collect()
    }

    /// Summons the launcher and attaches `folder` with a paste of files (REQ-328).
    fn attach(l: &Launcher, folder: &Path) -> State {
        copy_files(&[&folder.display().to_string()]);
        l.summon();
        l.wait_shown("the launcher's view", |s| s.mode == "launcher");
        chord(ft_launcher_win::windows::Win32::UI::Input::KeyboardAndMouse::VK_CONTROL, VIRTUAL_KEY(u16::from(b'V')));
        l.wait_shown("the folder attached", |s| s.attached.as_ref().is_some_and(|a| a.kind == "files" && a.count == 1))
    }

    /// Moves the highlight to the action named `name` and presses Enter; returns once the window hid. At most one
    /// Down per pick in the view and one more: a highlight that never gets there fails the test.
    fn run_action(l: &Launcher, name: &str) {
        let s = l.state();
        let i = s.actions.iter().position(|a| a.name == name).unwrap_or_else(|| panic!("{name} in {:?}", s.actions));
        let most = s.actions.len() + s.rows.len() + 1;
        let mut downs = 0;
        while l.state().pick != Some(("action".to_string(), i)) {
            assert!(downs < most, "the highlight did not reach {name} after {downs} Down presses: {:?}", l.state().pick);
            press(VK_DOWN);
            downs += 1;
            std::thread::sleep(Duration::from_millis(50));
        }
        press(VK_RETURN);
        l.wait_hidden("the action hides the window");
    }

    /// The helpers a test started from its own folder, ended when it ends, pass or fail. Made right after the test's
    /// `Setup`, so it drops before the folder is removed: their windows are closed and the processes waited for; at
    /// 5 s, any still running whose program lies in the test's folder (checked on the handle it is ended and waited
    /// through) is ended. The whole clean-up takes at most 7 s. What fails is said on stderr, naming no path.
    struct Targets(PathBuf);

    impl Targets {
        fn of(setup: &Setup) -> Targets {
            Targets(setup.root.0.clone())
        }
    }

    impl Drop for Targets {
        fn drop(&mut self) {
            let started = Instant::now();
            let (end_at, give_up) = (started + Duration::from_secs(5), started + Duration::from_secs(7));
            loop {
                close_targets();
                let (left, unread) = match own_processes_under(&self.0) {
                    Ok(found) => found,
                    Err(what) => {
                        eprintln!("helper clean-up failed: {what}; the test's helpers may still run");
                        return;
                    }
                };
                if unread > 0 {
                    eprintln!("helper clean-up: the program of {unread} process(es) could not be read; they were left alone");
                }
                if left.is_empty() {
                    return;
                }
                if Instant::now() >= end_at {
                    for p in &left {
                        if !p.end() {
                            eprintln!("helper clean-up: ending one of the test's helpers failed");
                        }
                    }
                    for p in &left {
                        if !p.wait(give_up.saturating_duration_since(Instant::now())) {
                            eprintln!("helper clean-up: one of the test's helpers had not ended within 7 s");
                        }
                    }
                    return;
                }
                drop(left);
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }

    /// What the helper wrote at its start: its start folder and its arguments.
    fn helper_record(setup: &Setup) -> Option<(String, Vec<String>)> {
        let text = record(setup)?;
        let mut cwd = None;
        let mut args = None;
        for line in text.lines() {
            match line.split_once('\t') {
                Some(("cwd", v)) => cwd = Some(v.to_string()),
                Some(("args", v)) => args = Some(v.split('\t').map(str::to_owned).collect()),
                _ => {}
            }
        }
        Some((cwd?, args?))
    }

    /// K-17: an attached folder whose name holds a space and `&` opens the custom terminal in it, with the folder
    /// as its one argument.
    #[test]
    fn k17_attached_folder_opens_the_custom_terminal_in_it() {
        let _one = serial();
        let _clip = Clipboard::save();
        let mut setup = Setup::new("k17-custom");
        let _targets = Targets::of(&setup);
        helper(&mut setup);
        let folder = setup.root.dir("工程 A&B");
        let l = start(&setup);
        let _desk = Desk::new();
        let s = attach(&l, &folder);
        assert_eq!(action_names(&s), [COPY, TERMINAL], "REQ-331, REQ-332");
        run_action(&l, TERMINAL);
        assert!(wait_until(Duration::from_secs(5), || helper_record(&setup).is_some()), "K-17: the helper started");
        let (cwd, args) = helper_record(&setup).unwrap();
        assert!(same_path(Path::new(&cwd), &folder), "K-17: started in the folder: {cwd}");
        assert_eq!(args, [folder.display().to_string()], "K-26: the folder is one argument");
        let s = l.state();
        assert!(s.started.is_empty(), "the helper was started, not recorded: {:?}", s.started);
        assert!(!l.notice_shown(), "no failure");
    }

    /// K-17: each preset is looked for in its places; the first one installed is asked to start in the folder (the
    /// test build records it and starts nothing). Command Prompt is always there, so the system default always
    /// starts: the first of the three presets before it that was installed. Then the custom line `wt -d {path}`: its
    /// bare name finds the same app execution alias the Windows Terminal preset found. This assumes no other `wt.exe`
    /// lies earlier on `PATH` than the alias's folder.
    #[test]
    fn k17_each_preset_is_found_and_asked_to_start_in_the_folder() {
        let _one = serial();
        let _clip = Clipboard::save();
        let mut desk = None;
        let mut wt_alias = None;
        // What the first three presets started, in their order: the system default's choice is the first.
        let mut installed: Vec<String> = Vec::new();
        let presets: [(&str, &str, &[&str]); 5] = [
            ("windows-terminal", "", &["wt.exe"]),
            ("powershell", "", &["pwsh.exe", "powershell.exe"]),
            ("command-prompt", "", &["cmd.exe"]),
            ("system-default", "", &["wt.exe", "pwsh.exe", "powershell.exe", "cmd.exe"]),
            ("custom", "wt -d {path}", &["wt.exe"]),
        ];
        for (terminal, custom, programs) in presets {
            let setup = Setup::new(&format!("k17-{terminal}"));
            setup.write_actions_json(&actions_json(terminal, custom));
            let folder = setup.root.dir("工程 A&B");
            let l = start(&setup);
            if desk.is_none() {
                desk = Some(Desk::new());
            }
            attach(&l, &folder);
            run_action(&l, TERMINAL);
            let found = wait_until(Duration::from_secs(5), || l.state().started.len() == 1 || l.notice_shown());
            assert!(found, "{terminal}: a start was asked for, or a notice says why not");
            let s = l.state();
            let Some(start) = s.started.first() else {
                assert_ne!(terminal, "command-prompt", "Command Prompt is always installed");
                assert_ne!(terminal, "system-default", "the system default starts the first installed terminal");
                assert!(terminal != "custom" || wt_alias.is_none(), "REQ-333: the bare name wt finds the alias the preset found");
                println!("{terminal}: not installed here");
                continue;
            };
            assert_eq!(s.started.len(), 1, "{terminal}: one start: {:?}", s.started);
            assert_eq!(start.custom, terminal == "custom", "{terminal}: preset or custom");
            let file = Path::new(&start.exe).file_name().unwrap().to_string_lossy().to_lowercase();
            assert!(programs.contains(&file.as_str()), "{terminal}: {file} is one of {programs:?}");
            assert!(Path::new(&start.exe).is_absolute(), "{terminal}: found in its place: {}", start.exe);
            assert!(same_path(Path::new(&start.dir), &folder), "{terminal}: the start folder {}", start.dir);
            let expected: &[&str] = if file == "wt.exe" { &["-d", "."] } else { &[] };
            assert_eq!(start.args, expected, "{terminal}: the folder is in no argument");
            assert!(!l.notice_shown(), "{terminal}: no failure");
            match terminal {
                "windows-terminal" => wt_alias = Some(start.exe.to_lowercase()),
                "custom" => assert_eq!(Some(start.exe.to_lowercase()), wt_alias, "REQ-333: the same alias as the preset"),
                "system-default" => {
                    assert_eq!(installed.first(), Some(&start.exe.to_lowercase()), "REQ-332: the first installed terminal")
                }
                _ => {}
            }
            if matches!(terminal, "windows-terminal" | "powershell" | "command-prompt") {
                installed.push(start.exe.to_lowercase());
            }
        }
    }

    /// K-18: copy path puts the folder on the clipboard exactly and into the history, with the source FinalTools.
    #[test]
    fn k18_copy_path_puts_the_folder_on_the_clipboard_and_in_the_history() {
        let _one = serial();
        let _clip = Clipboard::save();
        let setup = Setup::new("k18-engine");
        setup.write_actions_json(&actions_json("system-default", ""));
        let folder = setup.root.dir("资料 K18");
        let l = start(&setup);
        let _desk = Desk::new();
        attach(&l, &folder);
        run_action(&l, COPY);
        let text = folder.display().to_string();
        assert!(wait_until(Duration::from_secs(3), || clipboard_text().as_deref() == Some(text.as_str())), "K-18: {:?}", clipboard_text());
        assert!(!l.notice_shown(), "no failure");
        let s = l.history();
        let row = s.hrows.iter().find(|r| r.text == text).unwrap_or_else(|| panic!("K-18: the copy in the history: {:?}", s.hrows));
        assert!(row.source.contains("FinalTools"), "REQ-209: the source {:?}", row.source);
        press(VK_ESCAPE);
    }

    /// K-18 without the engine (SAFE-305): the engine never starts, so copy path writes the clipboard itself. A
    /// clipboard held by another program is waited for: the write is seen refused at least once, then lands within
    /// the deadline, owned by the writer's own window.
    #[test]
    fn k18_copy_path_without_the_engine_writes_directly() {
        let _one = serial();
        let _clip = Clipboard::save();
        let mut setup = Setup::new("k18-direct");
        setup.engine_fail = true;
        setup.write_actions_json(&actions_json("system-default", ""));
        let folder = setup.root.dir("资料 直接");
        let l = start(&setup);
        let _desk = Desk::new();
        let s = attach(&l, &folder);
        assert_eq!(s.pick, Some(("action".to_string(), 0)), "copy path is highlighted");
        assert_eq!(action_names(&s), [COPY, TERMINAL]);
        let holder = hold_clipboard(Duration::from_millis(1_500));
        let t = Instant::now();
        press(VK_RETURN);
        l.wait_hidden("Enter hides the window");
        l.wait_for(Duration::from_secs(3), "the direct write found the clipboard held", |s| s.direct_opens_failed >= 1);
        holder.join().unwrap();
        let s = l.wait_for(Duration::from_secs(3), "the direct write's owner seen", |s| s.direct_owner_ok.is_some());
        assert!(t.elapsed() < Duration::from_secs(3), "within the deadline: {:?}", t.elapsed());
        assert_eq!(s.direct_owner_ok, Some(true), "the writer's own window owned the clipboard");
        assert_eq!(clipboard_text(), Some(folder.display().to_string()), "K-18: the folder exactly");
        assert!(!l.notice_shown(), "no failure");
    }

    /// K-19: with File Explorer in front at summon, both rows act on its folder, which their second line shows; the
    /// first row is highlighted and runs once a frame showed it.
    #[test]
    fn k19_a_file_manager_in_front_offers_both_on_its_folder() {
        let _one = serial();
        let _clip = Clipboard::save();
        let setup = Setup::new("k19");
        setup.write_actions_json(&actions_json("system-default", ""));
        let folder = setup.root.dir(&format!("k19 文件夹 {}", std::process::id()));
        let l = start(&setup);
        let _desk = Desk::new();
        let own = OwnExplorer::open(&folder);
        own.focus();
        l.summon();
        let text = folder.display().to_string();
        let s = l.wait_shown("REQ-303: the folder read", |s| s.front.as_ref().is_some_and(|f| f.1 == text));
        assert_eq!(s.front.as_ref().map(|f| f.0.to_lowercase()), Some("explorer.exe".to_string()));
        assert_eq!(action_names(&s), [COPY, TERMINAL], "REQ-303");
        assert!(s.actions.iter().all(|a| a.section == "Front" && a.target == text), "K-19: {:?}", s.actions);
        assert_eq!(s.pick, Some(("action".to_string(), 0)), "the first row is highlighted");
        l.wait_shown("the front rows on the screen", |s| s.front_shown == (true, true));
        // Input in the same tick as the report cannot be ordered against it.
        std::thread::sleep(Duration::from_millis(50));
        press(VK_RETURN);
        l.wait_hidden("Enter hides the window");
        assert!(wait_until(Duration::from_secs(3), || clipboard_text().as_deref() == Some(text.as_str())), "K-19: {:?}", clipboard_text());
        assert!(!l.notice_shown(), "no failure");
    }

    /// K-20: an editor in front gives no window rows.
    #[test]
    fn k20_no_file_manager_no_window_rows() {
        let _one = serial();
        let setup = Setup::new("k20");
        let l = start(&setup);
        let desk = Desk::new();
        desk.focus_editor();
        l.summon();
        let s = l.wait_shown("the editor known as the window in front", |s| s.front.is_some());
        assert_eq!(s.front.as_ref().map(|f| f.1.as_str()), Some("-"), "K-20: not a file manager");
        std::thread::sleep(Duration::from_millis(300));
        let s = l.state();
        assert!(s.actions.is_empty(), "K-20: no window rows: {:?}", s.actions);
    }

    /// K-26: a folder named like a chained command starts the helper alone, with the name as its one argument.
    #[test]
    fn k26_a_chained_name_in_the_folder_starts_nothing_else() {
        let _one = serial();
        let _clip = Clipboard::save();
        let mut setup = Setup::new("k26");
        let _targets = Targets::of(&setup);
        helper(&mut setup);
        let folders = [setup.root.dir("a & ftchain"), setup.root.dir("a&ftchain")];
        let l = start(&setup);
        let _desk = Desk::new();
        for folder in &folders {
            let marked = [setup.root.0.as_path(), folder.as_path()];
            ftchain(&marked);
            let _ = std::fs::remove_file(&setup.record);
            attach(&l, folder);
            run_action(&l, TERMINAL);
            assert!(wait_until(Duration::from_secs(5), || helper_record(&setup).is_some()), "K-26: the helper started");
            let (cwd, args) = helper_record(&setup).unwrap();
            assert!(same_path(Path::new(&cwd), folder), "K-26: started in the folder: {cwd}");
            assert_eq!(args, [folder.display().to_string()], "K-26: one argument, the folder");
            // A run leaves a file that stays, so a short-lived one is seen too.
            assert!(!wait_until(Duration::from_secs(2), || ftchain_ran(&marked)), "K-26: nothing named in the folder started");
            assert!(l.state().started.is_empty(), "one start, the helper's");
            close_targets();
        }
    }
}

/// 03's four tools (REQ-334 to REQ-337), on the real build: the colour picker's frozen picture and its input, window
/// info, the history entry, and screenshot through the recorder. Run with
/// `cargo test --features desktop-tests --test desktop -- --test-threads=1 small_tools::`. Windows on the desk are the
/// editor probe, swatches of the probe, and the launcher's own; no other program's window is clicked or read.
mod small_tools {
    use super::*;
    use ft_launcher_core::placement::Dpi;
    use ft_launcher_win::app::WM_TEST_FRONT;
    use ft_launcher_win::windows::Win32::Foundation::{POINT, RECT};
    use ft_launcher_win::windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
    use ft_launcher_win::windows::Win32::Graphics::Gdi::ClientToScreen;
    use ft_launcher_win::windows::Win32::UI::HiDpi::GetDpiForWindow;
    use ft_launcher_win::windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY;
    use ft_launcher_win::windows::Win32::UI::WindowsAndMessaging::{GetAncestor, GetGUIThreadInfo, GA_ROOT, GUITHREADINFO};
    use ft_launcher_win::{info, picker};

    /// What the clipboard holds before a pick: a cancel must leave it.
    const SENTINEL: &str = "ft small tools sentinel";
    /// A path that recognizes as one to go to and does not exist: its failure raises a notice.
    const MISSING: &str = r"C:\ft-desktop-no-such-folder\x";

    fn setup(name: &str) -> Setup {
        let mut setup = Setup::new(name);
        // Summoned again, the window shows the recent area, not the last text.
        setup.settings.input_retention = InputRetention::Immediately;
        setup
    }

    /// The section and id of every action line.
    fn named(s: &State) -> Vec<(&str, &str)> {
        s.actions.iter().map(|a| (a.section.as_str(), a.kind.as_str())).collect()
    }

    /// Types `q` into the shown launcher; the first line must be the action `id`, selected.
    fn find_first(l: &Launcher, q: &str, id: &str) -> State {
        let s = l.search(q);
        let kinds: Vec<&str> = s.actions.iter().map(|a| a.kind.as_str()).collect();
        assert_eq!(kinds.first().copied(), Some(id), "{q}: the lines' actions {kinds:?}");
        assert_eq!(s.pick, Some(("action".to_string(), 0)), "{q}: the first line selected");
        s
    }

    /// Waits until a pick is up and the launcher hid behind it, then past the run's double-click guard, so a press
    /// arms.
    fn picker_up(l: &Launcher, what: &str) {
        l.wait(what, |s| s.picker.as_deref() == Some("up"));
        l.wait_hidden(what);
        assert_eq!(windows_of_process(picker::CLASS, l.pid()).len(), 1, "{what}: one overlay");
        std::thread::sleep(double_click_time() + Duration::from_millis(150));
    }

    /// `quse` and Enter from a shown launcher, then [`picker_up`].
    fn run_picker(l: &Launcher) {
        find_first(l, "quse", "color-picker");
        press(VK_RETURN);
        picker_up(l, "the picker up");
    }

    fn picker_gone(l: &Launcher, what: &str) {
        let pid = l.pid();
        assert!(wait_until(WAIT, || windows_of_process(picker::CLASS, pid).is_empty()), "{what}: the overlay is gone");
        l.wait(what, |s| s.picker.is_none());
    }

    fn info_window(l: &Launcher) -> Option<ft_launcher_win::windows::Win32::Foundation::HWND> {
        windows_of_process(info::CLASS, l.pid()).into_iter().find(|h| is_shown(*h))
    }

    fn info_gone(l: &Launcher, what: &str) {
        let pid = l.pid();
        assert!(wait_until(WAIT, || windows_of_process(info::CLASS, pid).is_empty()), "{what}: window info is gone");
    }

    /// No tool window is left in the launcher's process, and the launcher ends when closed.
    fn ends_clean(mut l: Launcher) {
        let pid = l.pid();
        assert!(
            wait_until(WAIT, || windows_of_process(picker::CLASS, pid).is_empty() && windows_of_process(info::CLASS, pid).is_empty()),
            "no tool window left"
        );
        close(l.hwnd);
        assert!(wait_until(WAIT, || !l.alive()), "the launcher ends when closed");
    }

    /// A swatch beside the desk's editor.
    fn swatch_beside(desk: &Desk, name: &str, rgb: &str) -> Swatch {
        withhold_value(&format!("#{rgb}"));
        let e = rect_of(desk.editor);
        Swatch::new(name, e.right + 40, e.top, rgb, 160)
    }

    fn sentinel() {
        copy_text(SENTINEL);
        assert!(wait_until(WAIT, || clipboard_text().as_deref() == Some(SENTINEL)), "the sentinel on the clipboard");
    }

    /// Text on the clipboard that 02 does not record (the exclusion format beside it).
    /// Confirmed: it returns once the clipboard holds the text and the exclusion format.
    fn put_uncollected_text(s: &str) {
        let bytes: Vec<u8> = s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        let exclude = register_format("ExcludeClipboardContentFromMonitorProcessing");
        set_clipboard_formats(&[(13, bytes), (exclude, vec![0])]);
        assert!(
            wait_until(WAIT, || clipboard_text().as_deref() == Some(s) && clipboard_has(exclude)),
            "the uncollected text and its exclusion on the clipboard"
        );
    }

    /// 02's record of exactly `text` in this test's own store: its log (`<data>\clipboard\history.log`) holds the
    /// text as an addition keeps a short text inline, its length in code units (`u32`, little-endian) right before
    /// the units (UTF-16LE), so a longer text that begins with it does not count. An absent or unreadable log is "not
    /// yet", never a baseline. The test reaches no crate of 02's, so it reads those bytes itself.
    fn in_store(setup: &Setup, text: &str) -> bool {
        let Ok(bytes) = std::fs::read(setup.data.join("clipboard").join("history.log")) else { return false };
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut want = (units.len() as u32).to_le_bytes().to_vec();
        want.extend(units.iter().flat_map(|u| u.to_le_bytes()));
        bytes.windows(want.len()).any(|w| w == want.as_slice())
    }

    /// Waits, bounded, until 02 recorded `text` in this test's store.
    fn recorded(setup: &Setup, text: &str, what: &str) {
        assert!(wait_until(WAIT, || in_store(setup, text)), "{what}: 02 recorded the copy in this test's store");
    }

    fn recent(l: &Launcher, id: &str) -> bool {
        named(&l.state()).contains(&("Recent", id))
    }

    /// K-23 (REQ-337): `quse` picks the swatch's colour: `#1E90FF` on the clipboard, a notice with it, nothing reaches
    /// the swatch, the editor gets the foreground back, and 取色 is recent.
    #[test]
    fn k23_quse_picks_the_swatch_into_the_clipboard() {
        let _one = serial();
        let _clip = Clipboard::save();
        // Titles, paths, clipboard and history texts and picked values stay out of failure output.
        let _private = withhold();
        let setup = setup("st01");
        let l = setup.start_test_build();
        // The build marker is checked above, before the editor probe's click or any other input.
        let desk = Desk::new();
        let swatch = swatch_beside(&desk, "k23", "1E90FF");
        sentinel();
        l.summon();
        run_picker(&l);
        let (x, y) = swatch.centre();
        click_at(x, y, false);
        let s = l.wait_notice("K-23: the notice", "已复制颜色值");
        assert!(s.notice.as_deref() == Some("已复制颜色值 #1E90FF"), "K-23: the notice names the picked value");
        assert!(wait_until(WAIT, || clipboard_text().as_deref() == Some("#1E90FF")), "K-23: the picked value on the clipboard");
        picker_gone(&l, "K-23: the pick ends");
        assert_eq!((swatch.presses(), swatch.releases()), (0, 0), "K-23: the click went to the picture, not the swatch");
        assert!(wait_until(WAIT, || foreground() == desk.editor), "K-23: the editor in front again");
        l.summon();
        l.wait_shown("取色 recent", |s| named(s).contains(&("Recent", "color-picker")));
        press(VK_ESCAPE);
        ends_clean(l);
    }

    /// Branch H on this build: the picture has neither the launcher nor a notice in it. Swatch B lies under the
    /// launcher and C under a notice when the pick starts; the picks there give B's and C's colours. The swatches are
    /// not topmost, so the launcher and the notice, which are, lie above them whichever came first; before anything is
    /// meant to cover them, the test shows each swatch clear of the editor probe and uncovered at its centre.
    #[test]
    fn picker_sees_through_the_launcher_and_a_notice() {
        let _one = serial();
        let _clip = Clipboard::save();
        // Titles, paths, clipboard and history texts and picked values stay out of failure output.
        let _private = withhold();
        let setup = setup("st02");
        let l = setup.start_test_build();
        // The build marker is checked above, before the editor probe's click or any other input.
        let desk = Desk::new();
        let notice = || windows_of_process("FinalTools.Notice", l.pid()).into_iter().find(|h| is_shown(*h));
        let fail_once = || {
            l.summon();
            find_first(&l, MISSING, "go-to-path");
            press(VK_RETURN);
            l.wait_hidden("the failing action hides");
            l.wait_notice("its notice", "无法前往");
            notice().expect("the notice window")
        };
        l.summon();
        let launcher = rect_of(l.hwnd);
        press(VK_ESCAPE);
        l.wait_hidden("hidden");
        // A first notice gives the notice's place; a click on it closes it, so nothing covers that place any more.
        let n = rect_of(fail_once());
        click_at((n.left + n.right) / 2, (n.top + n.bottom) / 2, false);
        assert!(wait_until(WAIT, || !l.notice_shown()), "the first notice closes on a click");
        // Inside the launcher's input row, and the middle of the notice.
        withhold_value("#22AA44");
        withhold_value("#AA2244");
        let (bx, by) = ((launcher.left + launcher.right) / 2 - 12, launcher.top + 8);
        let (cx, cy) = ((n.left + n.right) / 2 - 12, (n.top + n.bottom) / 2 - 12);
        // The editor probe is topmost and would lie above a swatch: both places must be clear of it on this screen.
        let editor = rect_of(desk.editor);
        let clear = |x: i32, y: i32| {
            x + 24 <= editor.left || x >= editor.right || y + 24 <= editor.top || y >= editor.bottom
        };
        assert!(
            clear(bx, by) && clear(cx, cy),
            "the screen is too small: a 24 px swatch at B ({bx}, {by}) or C ({cx}, {cy}) overlaps the editor probe \
             at {editor:?}"
        );
        let b = Swatch::plain("b", bx, by, "22AA44", 24);
        let c = Swatch::plain("c", cx, cy, "AA2244", 24);
        let at = |sw: &Swatch| {
            let (x, y) = sw.centre();
            let h = window_at(x, y);
            // SAFETY: plain query.
            unsafe { GetAncestor(h, GA_ROOT) }
        };
        // What is at a swatch's centre, for a failure: handle, process, image and class; never a caption. Then the
        // swatch's handle and rectangle.
        let seen = |sw: &Swatch| {
            format!("at its centre {}; the swatch {:?} at {:?}", describe_window(at(sw)), sw.hwnd, sw.rect)
        };
        // Before the launcher and the notice are meant to cover them, nothing does: each swatch is the window at
        // its centre.
        for (name, sw) in [("B", &b), ("C", &c)] {
            assert!(wait_until(WAIT, || at(sw) == sw.hwnd), "swatch {name} uncovered: {}", seen(sw));
        }
        let n = fail_once();
        // The notice is topmost and C is not: once the notice shows, it covers C.
        assert!(
            wait_until(WAIT, || at(&c) == n),
            "the notice covers C: {}; the notice {n:?} at {:?}",
            seen(&c),
            rect_of(n)
        );
        l.summon();
        find_first(&l, "quse", "color-picker");
        assert!(
            at(&b) == l.hwnd,
            "the launcher covers B: {}; the launcher {:?} at {:?}",
            seen(&b),
            l.hwnd,
            rect_of(l.hwnd)
        );
        assert!(at(&c) == n, "the notice still covers C: {}; the notice {n:?} at {:?}", seen(&c), rect_of(n));
        press(VK_RETURN);
        picker_up(&l, "the first pick up");
        let (x, y) = c.centre();
        click_at(x, y, false);
        assert!(wait_until(WAIT, || clipboard_text().as_deref() == Some("#AA2244")), "C's colour, not the notice's");
        picker_gone(&l, "the first pick ends");
        l.summon();
        find_first(&l, "quse", "color-picker");
        assert!(
            at(&b) == l.hwnd,
            "the launcher covers B again: {}; the launcher {:?} at {:?}",
            seen(&b),
            l.hwnd,
            rect_of(l.hwnd)
        );
        press(VK_RETURN);
        picker_up(&l, "the second pick up");
        let (x, y) = b.centre();
        click_at(x, y, false);
        assert!(wait_until(WAIT, || clipboard_text().as_deref() == Some("#22AA44")), "B's colour, not the launcher's");
        picker_gone(&l, "the second pick ends");
        assert_eq!((b.presses(), c.presses()), (0, 0), "no click reached a swatch");
        ends_clean(l);
    }

    /// REQ-337, SAFE-305: Esc cancels at once, also in the middle of a left press: the clipboard keeps the sentinel,
    /// no press reaches the swatch (the release after the overlay went is the one L5 allows), nothing is said, and
    /// 取色 is not recent.
    #[test]
    fn picker_escape_cancels_at_once() {
        let _one = serial();
        let _clip = Clipboard::save();
        // Titles, paths, clipboard and history texts and picked values stay out of failure output.
        let _private = withhold();
        let setup = setup("st03");
        let l = setup.start_test_build();
        // The build marker is checked above, before the editor probe's click or any other input.
        let desk = Desk::new();
        let swatch = swatch_beside(&desk, "esc", "1E90FF");
        sentinel();
        l.summon();
        run_picker(&l);
        press(VK_ESCAPE);
        picker_gone(&l, "Esc ends the pick");
        assert!(wait_until(WAIT, || foreground() == desk.editor), "Esc gives the foreground back");
        l.summon();
        run_picker(&l);
        let (x, y) = swatch.centre();
        // The guard lets the button go on every way out of this test.
        let held = left_down_at(x, y);
        press(VK_ESCAPE);
        picker_gone(&l, "Esc during a press ends the pick");
        held.release();
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(swatch.presses(), 0, "no press reached the swatch");
        assert!(clipboard_text().as_deref() == Some(SENTINEL), "SAFE-305: the clipboard unchanged");
        assert!(!l.notice_shown(), "nothing is said");
        l.summon();
        assert!(!recent(&l, "color-picker"), "a cancelled pick is not recent");
        press(VK_ESCAPE);
        ends_clean(l);
    }

    /// REQ-337: a right click cancels; nothing reaches the swatch and the clipboard keeps the sentinel.
    #[test]
    fn picker_right_button_cancels() {
        let _one = serial();
        let _clip = Clipboard::save();
        // Titles, paths, clipboard and history texts and picked values stay out of failure output.
        let _private = withhold();
        let setup = setup("st04");
        let l = setup.start_test_build();
        // The build marker is checked above, before the editor probe's click or any other input.
        let desk = Desk::new();
        let swatch = swatch_beside(&desk, "right", "1E90FF");
        sentinel();
        l.summon();
        run_picker(&l);
        let (x, y) = swatch.centre();
        click_at(x, y, true);
        picker_gone(&l, "a right click ends the pick");
        assert_eq!((swatch.presses(), swatch.releases()), (0, 0), "the right click went to the picture");
        assert!(clipboard_text().as_deref() == Some(SENTINEL), "SAFE-305: the clipboard unchanged");
        assert!(wait_until(WAIT, || foreground() == desk.editor), "the foreground given back");
        assert!(!l.notice_shown());
        ends_clean(l);
    }

    /// The key or button that ran the pick picks nothing: a held Enter's repeats, and the second click of a
    /// double-click on the 取色 row.
    #[test]
    fn picker_held_enter_and_a_double_click_on_the_row_pick_nothing() {
        let _one = serial();
        let _clip = Clipboard::save();
        // Titles, paths, clipboard and history texts and picked values stay out of failure output.
        let _private = withhold();
        let setup = setup("st05");
        let l = setup.start_test_build();
        // The build marker is checked above, before the editor probe's click or any other input.
        let desk = Desk::new();
        let swatch = swatch_beside(&desk, "held", "1E90FF");
        sentinel();
        l.summon();
        find_first(&l, "quse", "color-picker");
        hold(VK_RETURN, Duration::from_secs(1));
        picker_up(&l, "a held Enter runs the pick once");
        assert!(clipboard_text().as_deref() == Some(SENTINEL), "the repeats picked nothing");
        press(VK_ESCAPE);
        picker_gone(&l, "Esc ends it");
        l.summon();
        find_first(&l, "quse", "color-picker");
        // SAFETY: plain query on the launcher's window.
        let dpi = Dpi(unsafe { GetDpiForWindow(l.hwnd) });
        // The 取色 row, in screen pixels.
        let mut row = POINT { x: dpi.px(200), y: dpi.px(56 + 22) };
        // SAFETY: plain conversion on the launcher's window.
        unsafe {
            let _ = ClientToScreen(l.hwnd, &mut row);
        }
        // A double-click on the row whose second press can never reach a window behind the launcher: the first
        // press runs the pick; the second goes out only once the overlay covers the row. `click_at` checks the point
        // right before each press. The proof that the second press was tested is the product's own receipt below;
        // `first` only gives the failure messages an upper bound of the time between the presses.
        let log_from = l.log_text().lines().count();
        let first = Instant::now();
        click_at(row.x, row.y, false);
        let pid = l.pid();
        let at_row = || {
            let h = window_at(row.x, row.y);
            // SAFETY: plain query.
            let root = unsafe { GetAncestor(h, GA_ROOT) };
            if root.is_invalid() {
                h
            } else {
                root
            }
        };
        let mut last = None;
        let covered = wait_until(WAIT, || {
            last = l.try_state();
            let w = at_row();
            let up = last.as_ref().is_some_and(|s| s.picker.as_deref() == Some("up"));
            up && class_of(w) == picker::CLASS && pid_of(w) == pid
        });
        assert!(
            covered,
            "the click on the row runs the pick and its overlay covers the row: not reached {} ms after the first press; \
             at the row {}; picker {:?}; the launcher pid {pid}; {}",
            first.elapsed().as_millis(),
            describe_window(at_row()),
            last.map(|s| s.picker),
            desk_report()
        );
        click_at(row.x, row.y, false);
        let span = first.elapsed().as_millis();
        // The receipt (test builds only): after the first click, which the launcher took, the overlay logged a left
        // press with its message time, its guard and whether it armed, and then its release. The first press line
        // after the first click is the second press's. Times and booleans only.
        fn press_of(rest: &str) -> Option<(u32, u32, bool)> {
            let mut parts = rest.split(", ");
            let time = parts.next()?.trim().parse().ok()?;
            let guard = parts.next()?.strip_prefix("guard until ")?.trim().parse().ok()?;
            let armed = parts.next()?.strip_prefix("armed ")?.trim() == "true";
            Some((time, guard, armed))
        }
        let receipt = || {
            let mut press = None;
            let mut release = None;
            for line in l.log_text().lines().skip(log_from) {
                if press.is_none() {
                    press = line.split("picker: left press at ").nth(1).and_then(press_of);
                } else if let Some(rest) = line.split("picker: left release at ").nth(1) {
                    release = rest.rsplit("armed ").next().map(|a| a.trim() == "true");
                    break;
                }
            }
            (press, release)
        };
        let mut seen = (None, None);
        wait_until(WAIT, || {
            seen = receipt();
            seen.0.is_some() && seen.1.is_some()
        });
        let Some((time, guard, armed)) = seen.0 else {
            panic!(
                "the second press did not reach the overlay: no press line in the launcher log within {WAIT:?} (up to \
                 {span} ms after the first press by the test's clock)"
            )
        };
        assert!(
            !armed && (time.wrapping_sub(guard) as i32) <= 0,
            "the second press came after the guard (message time {time}, guard until {guard}, armed {armed}), so the \
             rule was not tested (up to {span} ms after the first press by the test's clock)"
        );
        assert!(
            seen.1 == Some(false),
            "the second press's release did not reach the overlay as an unarmed release (release armed {:?}); the \
             button may be down",
            seen.1
        );
        std::thread::sleep(double_click_time() + Duration::from_millis(150));
        assert_eq!(windows_of_process(picker::CLASS, l.pid()).len(), 1, "the second click did not end it");
        assert!(clipboard_text().as_deref() == Some(SENTINEL), "the second click picked nothing");
        assert_eq!(swatch.presses(), 0);
        press(VK_ESCAPE);
        picker_gone(&l, "Esc ends it");
        ends_clean(l);
    }

    /// Another window of ours coming forward ends the pick and nothing is given back (`WM_TEST_FRONT`, a window of
    /// the launcher's process: it proves the ending, not another program's).
    #[test]
    fn picker_ends_when_another_window_of_ours_comes_forward_and_gives_nothing_back() {
        let _one = serial();
        let _clip = Clipboard::save();
        // Titles, paths, clipboard and history texts and picked values stay out of failure output.
        let _private = withhold();
        let setup = setup("st06");
        let l = setup.start_test_build();
        // The build marker is checked above, before the editor probe's click or any other input.
        let _desk = Desk::new();
        sentinel();
        l.summon();
        run_picker(&l);
        assert_eq!(send_to(l.hwnd, WM_TEST_FRONT, 0), 1);
        picker_gone(&l, "the deactivation ends the pick");
        assert_eq!(class_of(foreground()), "FinalTools.TestFront", "nothing given back");
        assert!(clipboard_text().as_deref() == Some(SENTINEL), "the clipboard unchanged");
        assert!(!l.notice_shown());
        send_to(l.hwnd, WM_TEST_FRONT, 1);
        ends_clean(l);
    }

    /// An allowed hotkey ends the pick and shows the launcher, which has the foreground.
    #[test]
    fn picker_summon_ends_it_and_shows_the_launcher() {
        let _one = serial();
        let _clip = Clipboard::save();
        // Titles, paths, clipboard and history texts and picked values stay out of failure output.
        let _private = withhold();
        let setup = setup("st07");
        let l = setup.start_test_build();
        // The build marker is checked above, before the editor probe's click or any other input.
        let _desk = Desk::new();
        sentinel();
        l.summon();
        run_picker(&l);
        let s = l.summon();
        assert_eq!(s.mode, "launcher");
        picker_gone(&l, "the summon ends the pick");
        assert!(clipboard_text().as_deref() == Some(SENTINEL), "the clipboard unchanged");
        press(VK_ESCAPE);
        ends_clean(l);
    }

    /// A hotkey the summon gate refuses leaves the pick as it is.
    #[test]
    fn picker_stays_through_a_refused_hotkey() {
        let _one = serial();
        let _clip = Clipboard::save();
        // Titles, paths, clipboard and history texts and picked values stay out of failure output.
        let _private = withhold();
        let setup = setup("st08");
        let l = setup.start_test_build();
        // The build marker is checked above, before the editor probe's click or any other input.
        let desk = Desk::new();
        sentinel();
        l.summon();
        run_picker(&l);
        std::fs::write(&setup.gate, "").unwrap();
        hotkey();
        std::thread::sleep(Duration::from_millis(500));
        std::fs::remove_file(&setup.gate).unwrap();
        assert!(!l.shown(), "the launcher did not show");
        assert_eq!(windows_of_process(picker::CLASS, l.pid()).len(), 1, "the pick stays");
        assert_eq!(l.state().picker.as_deref(), Some("up"));
        press(VK_ESCAPE);
        picker_gone(&l, "Esc ends it");
        assert!(wait_until(WAIT, || foreground() == desk.editor));
        assert!(clipboard_text().as_deref() == Some(SENTINEL), "the clipboard unchanged");
        ends_clean(l);
    }

    /// The window info facts the test reads itself: title, frame, process id and program path.
    fn facts_of(w: ft_launcher_win::windows::Win32::Foundation::HWND) -> (String, RECT, u32, String) {
        let mut r = RECT::default();
        // SAFETY: plain query on the probe's window.
        unsafe {
            DwmGetWindowAttribute(w, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as *mut _, std::mem::size_of::<RECT>() as u32).unwrap();
        }
        let pid = pid_of(w);
        let path = image_of(pid).expect("the probe's program").to_string_lossy().into_owned();
        let title = title_of(w);
        withhold_value(&title);
        withhold_value(&path);
        (title, r, pid, path)
    }

    /// Opens window info from a shown launcher and waits until it is up with the foreground.
    fn run_info(l: &Launcher) -> (State, ft_launcher_win::windows::Win32::Foundation::HWND) {
        find_first(l, "窗口信息", "window-info");
        press(VK_RETURN);
        let s = l.wait("window info up", |s| s.info_up);
        l.wait_hidden("the launcher hides behind window info");
        let w = info_window(l).expect("the window info window");
        assert!(wait_until(WAIT, || foreground() == w), "window info has the foreground");
        (s, w)
    }

    /// REQ-334, spec 4: the editor's seven facts, position and size in physical pixels as the labels say, and the
    /// focus in the first box.
    #[test]
    fn window_info_shows_the_editor_in_physical_pixels() {
        let _one = serial();
        let _clip = Clipboard::save();
        // Titles, paths, clipboard and history texts and picked values stay out of failure output.
        let _private = withhold();
        let setup = setup("st09");
        let l = setup.start_test_build();
        // The build marker is checked above, before the editor probe's click or any other input.
        let desk = Desk::new();
        let (title, r, pid, path) = facts_of(desk.editor);
        l.summon();
        let (s, _) = run_info(&l);
        let name = path.rsplit('\\').next().unwrap().to_string();
        let want: Vec<(String, String)> = [
            ("标题", title),
            ("左上角坐标（物理像素）", format!("{}, {}", r.left, r.top)),
            ("宽（物理像素）", (r.right - r.left).to_string()),
            ("高（物理像素）", (r.bottom - r.top).to_string()),
            ("进程编号", pid.to_string()),
            ("程序名称", name),
            ("程序所在位置", path),
        ]
        .into_iter()
        .map(|(a, b)| (a.to_string(), b))
        .collect();
        // Compared line by line; a failure names the label, never a value (a title or a path).
        assert_eq!(s.info.len(), want.len(), "REQ-334: seven lines");
        for ((label, got), (want_label, want_value)) in s.info.iter().zip(&want) {
            assert_eq!(label, want_label, "REQ-334: the labels in order");
            assert!(got == want_value, "REQ-334: the value of {label} differs from the editor's own");
        }
        let mut gui = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        // SAFETY: plain query about the foreground thread.
        unsafe { GetGUIThreadInfo(0, &mut gui).unwrap() };
        assert_eq!(class_of(gui.hwndFocus), "Edit", "the focus in a box");
        press(VK_ESCAPE);
        info_gone(&l, "Esc closes it");
        assert!(wait_until(WAIT, || foreground() == desk.editor), "Esc gives the foreground back");
        ends_clean(l);
    }

    /// L2: a copy from window info is an ordinary copy of the selected value: the window stays, and 02 records it as
    /// a copy of the program in front (the launcher's executable by its file name), not as FinalTools' own write.
    #[test]
    fn window_info_copy_is_an_ordinary_copy() {
        let _one = serial();
        let _clip = Clipboard::save();
        // Titles, paths, clipboard and history texts and picked values stay out of failure output.
        let _private = withhold();
        let setup = setup("st10");
        let l = setup.start_test_build();
        // The build marker is checked above, before the editor probe's click or any other input.
        let desk = Desk::new();
        let title = title_of(desk.editor);
        withhold_value(&title);
        sentinel();
        l.summon();
        run_info(&l);
        chord(VK_CONTROL, VIRTUAL_KEY(u16::from(b'C')));
        assert!(wait_until(WAIT, || clipboard_text().as_deref() == Some(title.as_str())), "the title copied");
        // 02 reads the program in front when it records: window info stays until the record is there.
        recorded(&setup, &title, "while window info is in front");
        assert!(info_window(&l).is_some(), "the window stays after a copy");
        press(VK_ESCAPE);
        info_gone(&l, "Esc closes it");
        assert!(wait_until(WAIT, || foreground() == desk.editor));
        let exe = image_of(l.pid()).expect("the launcher's program");
        let exe = exe.file_name().expect("a file name").to_string_lossy().into_owned();
        let s = l.history();
        let row = s.hrows.iter().find(|r| r.text == title);
        assert!(row.is_some(), "02 recorded the copy");
        let source = &row.unwrap().source;
        assert!(source != "FinalTools", "an ordinary copy, not FinalTools' own write");
        assert!(*source == exe, "the copy's program is the one in front: the launcher's, by its file name");
        press(VK_ESCAPE);
        l.wait_hidden("Esc hides the history");
        ends_clean(l);
    }

    /// REQ-334: Esc closes it and gives the foreground back; a click on another window closes it and leaves the
    /// foreground there. Neither says anything.
    #[test]
    fn window_info_escape_and_a_click_elsewhere_close_it() {
        let _one = serial();
        let _clip = Clipboard::save();
        // Titles, paths, clipboard and history texts and picked values stay out of failure output.
        let _private = withhold();
        let setup = setup("st11");
        let l = setup.start_test_build();
        // The build marker is checked above, before the editor probe's click or any other input.
        let desk = Desk::new();
        l.summon();
        run_info(&l);
        press(VK_ESCAPE);
        info_gone(&l, "Esc closes it");
        assert!(wait_until(WAIT, || foreground() == desk.editor), "Esc gives the foreground back");
        l.summon();
        let (_, w) = run_info(&l);
        // A point of the editor that window info does not cover.
        let e = rect_of(desk.editor);
        let i = rect_of(w);
        let point = [(e.left + 40, e.top + 60), (e.right - 40, e.top + 60), (e.left + 40, e.bottom - 30), (e.right - 40, e.bottom - 30)]
            .into_iter()
            .find(|&(x, y)| !(i.left..i.right).contains(&x) || !(i.top..i.bottom).contains(&y))
            .expect("a point of the editor outside window info");
        click_at(point.0, point.1, false);
        info_gone(&l, "a click elsewhere closes it");
        assert!(wait_until(WAIT, || foreground() == desk.editor), "the foreground where the click put it");
        assert!(!l.notice_shown(), "nothing is said");
        ends_clean(l);
    }

    /// REQ-334, REQ-307: summoned over a window of FinalTools, there is no window in front at summon: a notice, and
    /// no window info.
    #[test]
    fn window_info_without_a_front_window_gives_a_notice() {
        let _one = serial();
        let _clip = Clipboard::save();
        // Titles, paths, clipboard and history texts and picked values stay out of failure output.
        let _private = withhold();
        let setup = setup("st12");
        let l = setup.start_test_build();
        // The build marker is checked above, before the editor probe's click or any other input.
        let _desk = Desk::new();
        assert_eq!(send_to(l.hwnd, WM_TEST_FRONT, 0), 1);
        let mut front = None;
        wait_until(WAIT, || {
            front = windows_of_process("FinalTools.TestFront", l.pid()).into_iter().find(|h| is_shown(*h));
            front.is_some()
        });
        let front = front.expect("the test window shown");
        // The launcher's process does not hold the foreground here, so Windows refuses its own SetForegroundWindow;
        // a checked click gives the window the foreground, as the kit gives it to the editor.
        click_client(front, 60, 30, false);
        assert!(
            wait_until(WAIT, || class_of(foreground()) == "FinalTools.TestFront"),
            "our own window in front: the foreground {}; the test window {front:?}; {}",
            describe_window(foreground()),
            desk_report()
        );
        let s = l.summon();
        assert_eq!(s.origin, None, "no window in front at summon");
        find_first(&l, "窗口信息", "window-info");
        press(VK_RETURN);
        l.wait_notice("the notice", "无法显示窗口信息");
        l.wait_hidden("the launcher hides");
        assert!(windows_of_process(info::CLASS, l.pid()).is_empty(), "no window info");
        send_to(l.hwnd, WM_TEST_FRONT, 1);
        ends_clean(l);
    }

    /// The history's rows and place, once its list is read.
    fn history_up(l: &Launcher, what: &str) -> State {
        let s = l.wait_shown(what, |s| s.mode == "history" && !s.hrows.is_empty() && s.hselected.is_some());
        assert!(wait_until(WAIT, || foreground() == l.hwnd), "{what}: the history has the foreground");
        s
    }

    /// A copy the history holds, and past 03's bring-in time (3 s), so nothing is attached at the next summon.
    fn history_with(text: &str) {
        copy_text(text);
        std::thread::sleep(Duration::from_millis(3_500));
    }

    /// K-24 (REQ-335): `jtb` opens the history as its hotkey does, and a take lands in the window in front before the
    /// launcher was summoned.
    #[test]
    fn k24_jtb_opens_the_history_and_a_take_lands_in_the_editor() {
        let _one = serial();
        let _clip = Clipboard::save();
        // Titles, paths, clipboard and history texts and picked values stay out of failure output.
        let _private = withhold();
        let setup = setup("st13");
        let l = setup.start_test_build();
        // The build marker is checked above, before the editor probe's click or any other input.
        let desk = Desk::new();
        std::thread::sleep(Duration::from_millis(400));
        history_with("hello k24");
        l.summon();
        find_first(&l, "jtb", "clipboard-history");
        press(VK_RETURN);
        let s = history_up(&l, "K-24: the history");
        assert!(s.hrows[0].text == "hello k24", "K-24: the newest row is the copy");
        press(VK_RETURN);
        l.wait_hidden("K-24: the take hides the history");
        assert!(wait_until(WAIT, || desk.editor_text() == "hello k24"), "K-24: the copy in the editor");
        l.summon();
        l.wait_shown("剪贴板历史 recent", |s| named(s).contains(&("Recent", "clipboard-history")));
        press(VK_ESCAPE);
        ends_clean(l);
    }

    /// The operator's (S): the Enter that ran the entry, held, and the second click of a double-click on its row take
    /// nothing in the history. The history's item differs from what the clipboard holds, a text 02 does not record:
    /// a take would change the clipboard and paste the item.
    #[test]
    fn k24_held_enter_and_a_double_click_take_nothing() {
        let _one = serial();
        let _clip = Clipboard::save();
        // Titles, paths, clipboard and history texts and picked values stay out of failure output.
        let _private = withhold();
        let setup = setup("st14");
        let l = setup.start_test_build();
        // The build marker is checked above, before the editor probe's click or any other input.
        let desk = Desk::new();
        copy_text("item k24");
        recorded(&setup, "item k24", "the history's item");
        put_uncollected_text(SENTINEL);
        // Past the bring-in time: nothing is attached at the summon.
        std::thread::sleep(Duration::from_millis(3_500));
        let seq = clipboard_seq();
        let untouched = |what: &str| {
            assert_eq!(clipboard_seq(), seq, "{what}: the clipboard unchanged");
            assert!(clipboard_text().as_deref() == Some(SENTINEL), "{what}: the clipboard still holds the sentinel");
            assert!(desk.editor_text().is_empty(), "{what}: nothing pasted");
        };
        l.summon();
        find_first(&l, "jtb", "clipboard-history");
        hold(VK_RETURN, Duration::from_millis(1_500));
        let s = history_up(&l, "a held Enter opens the history once");
        assert!(s.hrows.iter().any(|r| r.text == "item k24"), "the item in the history");
        assert!(!s.hrows.iter().any(|r| r.text == SENTINEL), "the sentinel is not recorded");
        std::thread::sleep(Duration::from_millis(500));
        assert!(l.shown() && l.state().mode == "history", "the repeats took nothing: the history stays");
        untouched("a held Enter");
        press(VK_ESCAPE);
        l.wait_hidden("Esc hides the history");
        l.summon();
        find_first(&l, "jtb", "clipboard-history");
        // SAFETY: plain query on the launcher's window.
        let dpi = Dpi(unsafe { GetDpiForWindow(l.hwnd) });
        double_click_client(l.hwnd, dpi.px(200), dpi.px(56 + 22));
        history_up(&l, "the click on the row opens the history");
        std::thread::sleep(Duration::from_millis(500));
        assert!(l.shown() && l.state().mode == "history", "the second click took nothing: the history stays");
        untouched("a double-click");
        press(VK_ESCAPE);
        l.wait_hidden("Esc hides the history");
        ends_clean(l);
    }

    /// 02's CW-14 through the entry: the gate refuses the switch; the launcher stays as it is, nothing is said, and
    /// 剪贴板历史 is not recent.
    #[test]
    fn history_entry_refused_by_the_gate_leaves_the_launcher() {
        let _one = serial();
        let _clip = Clipboard::save();
        // Titles, paths, clipboard and history texts and picked values stay out of failure output.
        let _private = withhold();
        let setup = setup("st15");
        let l = setup.start_test_build();
        // The build marker is checked above, before the editor probe's click or any other input.
        let _desk = Desk::new();
        l.summon();
        find_first(&l, "jtb", "clipboard-history");
        std::fs::write(&setup.gate, "").unwrap();
        press(VK_RETURN);
        std::thread::sleep(Duration::from_millis(500));
        std::fs::remove_file(&setup.gate).unwrap();
        let s = l.state();
        assert!(l.shown(), "the launcher stays");
        assert_eq!(s.mode, "launcher", "the history did not appear");
        assert_eq!(foreground(), l.hwnd, "the focus stayed");
        assert!(!l.notice_shown(), "CW-14: silent");
        press(VK_ESCAPE);
        let s = l.wait_shown("the text cleared", |s| s.text.is_empty());
        assert!(!named(&s).contains(&("Recent", "clipboard-history")), "a refused entry is not recent");
        press(VK_ESCAPE);
        ends_clean(l);
    }

    /// REQ-336, K-22: the launcher hides first, then the run reaches the snipping call, which the test build
    /// records; nothing is said, and 截图 is recent.
    #[test]
    fn screenshot_hides_then_reaches_the_double_through_the_run() {
        let _one = serial();
        let _clip = Clipboard::save();
        // Titles, paths, clipboard and history texts and picked values stay out of failure output.
        let _private = withhold();
        let setup = setup("st16");
        let l = setup.start_test_build();
        // The build marker is checked above, before the editor probe's click or any other input.
        let _desk = Desk::new();
        l.summon();
        find_first(&l, "jietu", "screenshot");
        press(VK_RETURN);
        l.wait_hidden("REQ-336: the launcher hides first");
        let s = l.wait("the snip recorded", |s| s.snipped > 0);
        assert_eq!(s.snipped, 1);
        std::thread::sleep(Duration::from_millis(300));
        assert!(!l.notice_shown(), "K-22: nothing is said");
        l.summon();
        l.wait_shown("截图 recent", |s| named(s).contains(&("Recent", "screenshot")));
        press(VK_ESCAPE);
        ends_clean(l);
    }
}

/// 04-preferences, PR 1: the settings files at start and while running, the startup notice, and hotkeys of a form
/// that is not a hotkey. No input is sent: each test reads the state file, the log, the data folder and the notice
/// window.
mod preferences {
    use super::*;
    use ft_launcher_core::persist::{encode_settings, SETTINGS_FILE};
    use ft_launcher_core::placement::Dpi;
    use ft_launcher_core::settings::Settings;
    use ft_launcher_win::windows::Win32::Foundation::{HWND, POINT, RECT};
    use ft_launcher_win::windows::Win32::UI::Input::KeyboardAndMouse::HOT_KEY_MODIFIERS;
    use ft_prefs_core::groups::{decode, Group, Value};
    use std::path::Path;

    /// A launcher or history hotkey of a form that is not a hotkey: 0x07 is reserved, so no key sends it.
    const BAD: Hotkey = Hotkey { ctrl: true, alt: true, shift: true, win: false, virtual_key: 0x07 };
    const BAD_TEXT: &str = "Ctrl+Alt+Shift+0x07";
    const CTRL_ALT_SHIFT: HOT_KEY_MODIFIERS = HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_ALT.0 | MOD_SHIFT.0);
    const DARK: &str = r#"{"v":1,"data":{"theme":"dark"}}"#;
    /// Bring-in off and 锁定 switched off: not 03's defaults.
    const ACTIONS: &str = r#"{"v":1,"data":{"bring_in_seconds":0,"disabled":["lock"]}}"#;

    fn name(g: Group) -> &'static str {
        match g {
            Group::Launcher => "launcher",
            Group::Clipboard => "clipboard",
            Group::Actions => "actions",
            Group::Preferences => "preferences",
        }
    }

    /// What group `g` runs, from its `settings` line.
    fn runs(s: &kit::State, g: Group) -> Value {
        let line = s.settings.get(name(g)).unwrap_or_else(|| panic!("no settings line for {}", name(g)));
        decode(g, line).unwrap_or_else(|e| panic!("the {} line does not decode: {e:?}", name(g)))
    }

    fn file_value(setup: &Setup, g: Group) -> Value {
        decode(g, &std::fs::read_to_string(setup.data.join(g.file())).unwrap()).unwrap()
    }

    /// The names of the files kept in the data folder, sorted.
    fn kept(data: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(data)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .filter(|n| n.contains(".unreadable-"))
            .collect();
        v.sort();
        v
    }

    fn write(setup: &Setup, file: &str, text: &str) {
        std::fs::write(setup.data.join(file), text).unwrap();
    }

    /// K-429 (sketch 6.3): an unreadable clipboard.json resets that group alone, is named and kept, and the notice of
    /// the history hotkey placed first is not cut.
    #[test]
    fn k429_unreadable_clipboard_settings() {
        let _one = serial();
        let held = hold_chord(HOT_KEY_MODIFIERS(MOD_ALT.0 | MOD_SHIFT.0), 0x56);
        assert!(held.granted, "the test could take Alt+Shift+V first, so the launcher cannot");
        let setup = Setup::new("k429");
        setup.write_settings();
        write(&setup, "preferences.json", DARK);
        write(&setup, "actions.json", ACTIONS);
        write(&setup, "clipboard.json", "这不是设置 {");
        let l = setup.start_as_written();
        let s = l.wait("K-429 notice", |s| s.notice.as_deref().is_some_and(|n| n.contains("设置无法读取")));
        let notice = s.notice.clone().unwrap();
        for part in ["「剪贴板历史」设置无法读取", "clipboard.json.unreadable-", "Alt+Shift+V 已被其他程序占用"] {
            assert!(notice.contains(part), "K-429: {part:?} in {notice:?}");
        }
        assert!(wait_until(WAIT, || l.notice_shown()), "K-429: the notice is on screen");
        assert_eq!(runs(&s, Group::Clipboard), Value::default_for(Group::Clipboard));
        assert_eq!(runs(&s, Group::Launcher), Value::Launcher(setup.settings.clone()));
        assert_eq!(runs(&s, Group::Actions), file_value(&setup, Group::Actions));
        assert_ne!(runs(&s, Group::Actions), Value::default_for(Group::Actions));
        assert_eq!(runs(&s, Group::Preferences), file_value(&setup, Group::Preferences));
        assert_ne!(runs(&s, Group::Preferences), Value::default_for(Group::Preferences));
        let names = kept(&setup.data);
        assert_eq!(names.len(), 1, "{names:?}");
        assert!(names[0].starts_with("clipboard.json.unreadable-"));
        assert_eq!(std::fs::read_to_string(setup.data.join(&names[0])).unwrap(), "这不是设置 {");
        l.quit();
        let l = setup.start_as_written();
        let s = l.state();
        assert!(!s.notice.as_deref().unwrap_or("").contains("设置无法读取"), "a missing clipboard.json is not a reset: {:?}", s.notice);
        assert!(!setup.data.join("clipboard.json").exists(), "the launcher does not write clipboard.json");
        l.quit();
    }

    #[test]
    fn two_reset_groups_share_one_notice() {
        let _one = serial();
        let setup = Setup::new("two-resets");
        setup.write_settings();
        write(&setup, "actions.json", "garbage");
        write(&setup, "preferences.json", r#"{"v":2,"data":{}}"#);
        let l = setup.start_as_written();
        let s = l.wait("the startup notice", |s| s.notice.as_deref().is_some_and(|n| n.contains("设置无法读取")));
        let notice = s.notice.unwrap();
        assert!(notice.contains("「动作」「个性化」设置无法读取"), "{notice}");
        let names = kept(&setup.data);
        assert_eq!(names.len(), 2, "{names:?}");
        for n in &names {
            assert!(notice.contains(n.as_str()), "{n} in {notice}");
        }
        assert_eq!(runs(&l.state(), Group::Actions), Value::default_for(Group::Actions));
        assert_eq!(runs(&l.state(), Group::Preferences), Value::default_for(Group::Preferences));
        l.quit();
    }

    #[test]
    fn a_userdata_json_unreadable_at_start_is_named() {
        let _one = serial();
        let setup = Setup::new("userdata-reset");
        setup.write_settings();
        write(&setup, "userdata.json", "garbage");
        let l = setup.start_as_written();
        let s = l.wait("the startup notice", |s| s.notice.as_deref().is_some_and(|n| n.contains("自添条目")));
        let notice = s.notice.unwrap();
        assert!(notice.contains("「自添条目、别名、固定与使用历史」无法读取，现在是空的"), "{notice}");
        assert!(notice.contains("userdata.json.unreadable-"), "{notice}");
        l.quit();
    }

    #[test]
    fn preferences_json_applies_while_running() {
        let _one = serial();
        let setup = Setup::new("prefs-live");
        let l = setup.start();
        assert_eq!(runs(&l.state(), Group::Preferences), Value::default_for(Group::Preferences));
        write(&setup, "preferences.json", DARK);
        let dark = decode(Group::Preferences, DARK).unwrap();
        l.wait("the hand edit applies", |s| s.settings.get("preferences").and_then(|t| decode(Group::Preferences, t).ok()) == Some(dark.clone()));
        write(&setup, "preferences.json", "{ broken");
        assert!(
            wait_until(WAIT, || l.log_text().contains("preferences file changed but could not be used")),
            "the log names the broken edit"
        );
        assert_eq!(runs(&l.state(), Group::Preferences), dark, "the last good value stays");
        l.quit();
    }

    #[test]
    fn a_bad_form_hotkey_is_unavailable_and_the_rest_applies() {
        let _one = serial();
        let mut setup = Setup::new("bad-launcher");
        setup.settings = Settings { hotkey: BAD, pinned_limit: 7, ..setup.settings.clone() };
        let l = setup.start();
        let s = l.wait("the bad-form notice", |s| s.notice.as_deref().is_some_and(|n| n.contains("不是可用的组合")));
        let notice = s.notice.clone().unwrap();
        assert!(notice.contains(&format!("保存的呼出快捷键 {BAD_TEXT} 不是可用的组合")), "{notice}");
        assert_eq!(runs(&s, Group::Launcher), Value::Launcher(setup.settings.clone()), "pinned 7 and the stored hotkey");
        assert!(l.log_text().contains(&format!("hotkey {BAD_TEXT} cannot be registered")) && l.log_text().contains("not registered"));
        l.quit();

        let mut setup = Setup::new("bad-history");
        setup.history_hotkey = BAD;
        // A setting away from its default that must survive beside the bad hotkey: 默认取用动作 is 仅复制.
        setup.copy_only = true;
        let l = setup.start();
        let s = l.wait("the bad-form notice", |s| s.notice.as_deref().is_some_and(|n| n.contains("不是可用的组合")));
        let notice = s.notice.clone().unwrap();
        assert!(notice.contains(&format!("保存的剪贴板历史快捷键 {BAD_TEXT} 不是可用的组合")), "{notice}");
        assert_eq!(runs(&s, Group::Clipboard), file_value(&setup, Group::Clipboard), "the stored history hotkey");
        // Codex 7: a group reset around the kept hotkey would run this, without 仅复制.
        let hotkey_only = format!(
            r#"{{ "v": 1, "data": {{ "hotkey": {{ "ctrl": true, "alt": true, "shift": true, "win": false, "virtual_key": {} }} }} }}"#,
            BAD.virtual_key
        );
        assert_ne!(runs(&s, Group::Clipboard), decode(Group::Clipboard, &hotkey_only).unwrap(), "仅复制 survives: the group is kept");
        assert!(l.log_text().contains(&format!("history hotkey {BAD_TEXT} cannot be registered")));
        l.quit();
    }

    /// Finding 11: at start, the held bad-form notice is joined after the "taken" notice placed meanwhile.
    #[test]
    fn a_bad_form_launcher_hotkey_and_a_taken_history_hotkey_are_both_named() {
        let _one = serial();
        let held = hold_chord(CTRL_ALT_SHIFT, 0x7A);
        assert!(held.granted, "the test could take Ctrl+Alt+Shift+F11 first");
        let mut setup = Setup::new("bad-and-taken");
        setup.settings.hotkey = BAD;
        let l = setup.start();
        let both = |n: &str| n.contains(&format!("保存的呼出快捷键 {BAD_TEXT} 不是可用的组合")) && n.contains("Ctrl+Alt+Shift+F11 已被其他程序占用");
        l.wait("both notices", |s| s.notice.as_deref().is_some_and(both));
        l.quit();
    }

    /// Codex 3: both hotkeys taken by another program and one group reset at start: the launcher's notice, the
    /// history's, and the report are all in the joined notice, in that order.
    #[test]
    fn two_taken_hotkeys_and_a_reset_are_all_named() {
        let _one = serial();
        let launcher = hold_chord(CTRL_ALT_SHIFT, 0x78);
        let history = hold_chord(CTRL_ALT_SHIFT, 0x7A);
        assert!(launcher.granted && history.granted, "the test could take Ctrl+Alt+Shift+F9 and F11 first");
        let setup = Setup::new("two-taken");
        setup.write_settings();
        write(&setup, "preferences.json", "garbage");
        let l = setup.start_as_written();
        let parts = ["Ctrl+Alt+Shift+F9 已被其他程序占用，暂时无法用它呼出输入窗", "Ctrl+Alt+Shift+F11 已被其他程序占用，暂时无法用它呼出剪贴板历史", "「个性化」设置无法读取"];
        let s = l.wait("the joined notice", |s| s.notice.as_deref().is_some_and(|n| parts.iter().all(|p| n.contains(p))));
        let notice = s.notice.unwrap();
        let at: Vec<usize> = parts.iter().map(|p| notice.find(p).unwrap()).collect();
        assert!(at.windows(2).all(|w| w[0] < w[1]), "in order: {notice}");
        l.quit();
    }

    /// v3 finding 5: one drain applies a bad-form launcher hotkey, and 01 retries the history, whose "taken" notice is
    /// placed in the same drain: both are named.
    #[test]
    fn a_bad_form_launcher_edit_and_a_taken_history_retry_are_both_named() {
        let _one = serial();
        let held = hold_chord(CTRL_ALT_SHIFT, 0x7A);
        assert!(held.granted, "the test could take Ctrl+Alt+Shift+F11 first");
        let mut setup = Setup::new("bad-edit-retry");
        setup.settings.hotkey = kit::HISTORY_HOTKEY;
        let l = setup.start();
        std::fs::write(setup.data.join(SETTINGS_FILE), encode_settings(&Settings { hotkey: BAD, ..setup.settings.clone() })).unwrap();
        let both = |n: &str| {
            n.contains(&format!("保存的呼出快捷键 {BAD_TEXT} 不是可用的组合")) && n.contains("Ctrl+Alt+Shift+F11 已被其他程序占用，暂时无法用它呼出剪贴板历史")
        };
        l.wait("both notices", |s| s.notice.as_deref().is_some_and(both));
        l.quit();
    }

    /// The owner's gap 4: the longest joined notice a test can make without a race, on screen. Equal bad-form
    /// hotkeys give the held launcher notice and the "equal" notice placed meanwhile; three files reset at start add
    /// the report with its userdata clause. The notice window must lie inside its monitor's work area and hold its
    /// wrapped text, measured from this process with the program's font at the window's DPI. The window's rectangle
    /// alone is saved for the owner to look at, and only when no other window lies over the notice: the test fails,
    /// naming the covering window's class and process, when one does at the capture.
    #[test]
    fn the_longest_joined_notice_fits_its_monitor() {
        let _one = serial();
        let mut setup = Setup::new("longest-notice");
        setup.settings.hotkey = BAD;
        setup.history_hotkey = BAD;
        setup.write_settings();
        write(&setup, "actions.json", "garbage");
        write(&setup, "preferences.json", "garbage");
        write(&setup, "userdata.json", "garbage");
        let l = setup.start_as_written();
        let parts = [
            format!("剪贴板历史的快捷键 {BAD_TEXT} 与输入窗的呼出快捷键相同"),
            format!("保存的呼出快捷键 {BAD_TEXT} 不是可用的组合"),
            "「动作」「个性化」设置无法读取".to_string(),
            "「自添条目、别名、固定与使用历史」无法读取".to_string(),
            "preferences.json.unreadable-".to_string(),
        ];
        let s = l.wait("the joined notice", |s| s.notice.as_deref().is_some_and(|n| parts.iter().all(|p| n.contains(p.as_str()))));
        let notice = s.notice.unwrap();
        let chars = notice.chars().count();
        assert!(chars >= 330, "{chars} characters: {notice}");
        assert!(wait_until(WAIT, || l.notice_shown()), "the notice is on screen");
        let window = windows_of_process("FinalTools.Notice", l.pid()).into_iter().find(|h| is_shown(*h)).expect("the notice window");
        let fit = measure(window, &notice);
        println!("notice of {chars} characters: {fit:?}");
        let inside = |r: RECT| r.left >= fit.work.left && r.top >= fit.work.top && r.right <= fit.work.right && r.bottom <= fit.work.bottom;
        assert!(inside(fit.window), "the notice window lies inside its monitor's work area: {fit:?}");
        assert_eq!(fit.window.bottom - fit.window.top, fit.place_height + 2 * fit.margin, "this process measures as the program does: {fit:?}");
        assert_eq!(fit.paint_lines, fit.place_lines, "the frame changes no line break: {fit:?}");
        assert!(fit.margin + fit.paint_height <= fit.client_height, "the client area holds the wrapped text: {fit:?}");
        // Each run keeps its own capture.
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ft-captures").join(format!("longest-joined-notice-{secs}-{}.bmp", std::process::id()));
        let (w, h) = (fit.window.right - fit.window.left, fit.window.bottom - fit.window.top);
        // The client area, in the capture's coordinates, 2 px in from the frame.
        let inner = RECT {
            left: fit.client.left - fit.window.left + 2,
            top: fit.client.top - fit.window.top + 2,
            right: fit.client.right - fit.window.left - 2,
            bottom: fit.client.bottom - fit.window.top - 2,
        };
        let mut pixels = Vec::new();
        // Painted: the client area holds the background and the text, more than one colour.
        // The capture shows the notice only if no other window lies over it, just before and just after.
        let painted = wait_until(WAIT, || {
            assert_uncovered(window, fit.window, "before the capture");
            pixels = window_pixels(fit.window.left, fit.window.top, w, h);
            assert_uncovered(window, fit.window, "after the capture");
            painted(&pixels, w, inner)
        });
        assert!(painted, "the notice window's text was painted");
        save_bmp(&path, w, h, &pixels);
        println!("the notice window's rectangle, {w} x {h} at DPI {}, is saved as {}", fit.dpi, path.display());
        l.quit();
    }

    /// The notice window as this process measures it, in physical pixels.
    #[derive(Debug)]
    struct Fit {
        dpi: u32,
        window: RECT,
        work: RECT,
        client_height: i32,
        /// The client area, in screen coordinates.
        client: RECT,
        /// The top margin the program paints with.
        margin: i32,
        /// The text's height and lines wrapped at the width the program paints with (the client area's).
        paint_height: i32,
        paint_lines: i32,
        /// The same at the width the program measured with when it sized the window (the window's).
        place_height: i32,
        place_lines: i32,
    }

    fn measure(window: HWND, text: &str) -> Fit {
        use ft_launcher_win::windows::Win32::Graphics::Gdi::{
            ClientToScreen, CreateCompatibleDC, CreateFontW, DeleteDC, DeleteObject, DrawTextW, GetMonitorInfoW, GetTextMetricsW, MonitorFromWindow, SelectObject,
            CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DT_CALCRECT, DT_NOPREFIX, DT_WORDBREAK, MONITORINFO,
            MONITOR_DEFAULTTONEAREST, OUT_DEFAULT_PRECIS, TEXTMETRICW,
        };
        use ft_launcher_win::windows::Win32::UI::HiDpi::GetDpiForWindow;
        use ft_launcher_win::windows::Win32::UI::WindowsAndMessaging::GetClientRect;
        // SAFETY: queries on a window of the launcher, and a memory device context and font made and freed here.
        unsafe {
            let dpi = GetDpiForWindow(window).max(96);
            let px = |dip: u32| Dpi(dpi).px(dip);
            let rect = rect_of(window);
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            assert!(GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool(), "the notice's monitor");
            let mut client = RECT::default();
            GetClientRect(window, &mut client).expect("the notice's client area");
            let mut origin = POINT::default();
            assert!(ClientToScreen(window, &mut origin).as_bool(), "the notice's client origin");
            // The program's notice font (app.rs `set_edit_font`).
            let font = CreateFontW(
                -px(20),
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                ft_launcher_win::render::FONT,
            );
            let dc = CreateCompatibleDC(None);
            let old = SelectObject(dc, font.into());
            let mut tm = TEXTMETRICW::default();
            let _ = GetTextMetricsW(dc, &mut tm);
            let wrapped = |width: i32| {
                let mut rc = RECT { left: 0, top: 0, right: width, bottom: 0 };
                let mut wide: Vec<u16> = text.encode_utf16().collect();
                DrawTextW(dc, &mut wide, &mut rc, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX);
                rc.bottom
            };
            let paint_height = wrapped(client.right - 2 * px(16));
            let place_height = wrapped(rect.right - rect.left - 2 * px(16));
            SelectObject(dc, old);
            let _ = DeleteDC(dc);
            let _ = DeleteObject(font.into());
            let line = tm.tmHeight.max(1);
            Fit {
                dpi,
                window: rect,
                work: mi.rcWork,
                client_height: client.bottom,
                client: RECT { left: origin.x, top: origin.y, right: origin.x + client.right, bottom: origin.y + client.bottom },
                margin: px(12),
                paint_height,
                paint_lines: paint_height / line,
                place_height,
                place_lines: place_height / line,
            }
        }
    }

    /// Points of a window's rectangle, in screen coordinates: three across, on its top edge, a quarter down, its
    /// middle and its bottom row.
    fn probe_points(r: RECT) -> Vec<POINT> {
        let xs = [r.left, (r.left + r.right) / 2, r.right - 1];
        let ys = [r.top, r.top + (r.bottom - r.top) / 4, (r.top + r.bottom) / 2, r.bottom - 1];
        ys.iter().flat_map(|&y| xs.iter().map(move |&x| POINT { x, y })).collect()
    }

    /// Fails, naming the window by its class and process, when a window other than `window` is the top window at
    /// any of `probe_points(rect)`: a capture of the rectangle would show that window, not the notice.
    fn assert_uncovered(window: HWND, rect: RECT, when: &str) {
        use ft_launcher_win::windows::Win32::UI::WindowsAndMessaging::{GetAncestor, GA_ROOT};
        for p in probe_points(rect) {
            let at = window_at(p.x, p.y);
            // SAFETY: plain query.
            let root = if at.is_invalid() { at } else { unsafe { GetAncestor(at, GA_ROOT) } };
            assert!(
                root == window,
                "{when}: at ({}, {}) the top window is {}, not the notice window {:?}; the capture would not show the notice",
                p.x,
                p.y,
                describe_window(root),
                window.0
            );
        }
    }

    /// The screen's pixels in this rectangle, 32 bits each, top row first.
    fn window_pixels(x: i32, y: i32, w: i32, h: i32) -> Vec<u8> {
        use ft_launcher_win::windows::Win32::Graphics::Gdi::{
            BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SelectObject, BITMAPINFO,
            BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, SRCCOPY,
        };
        assert!(w > 0 && h > 0, "an empty rectangle: {w} x {h}");
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buf = vec![0u8; (w * h * 4) as usize];
        // SAFETY: device contexts and a bitmap made and released here; the buffer is sized for the bitmap, which is
        // out of its device context when its bits are read.
        let lines = unsafe {
            let screen = GetDC(None);
            let mem = CreateCompatibleDC(Some(screen));
            let bmp = CreateCompatibleBitmap(screen, w, h);
            let old = SelectObject(mem, bmp.into());
            let copied = BitBlt(mem, 0, 0, w, h, Some(screen), x, y, SRCCOPY).is_ok();
            SelectObject(mem, old);
            let lines = if copied { GetDIBits(mem, bmp, 0, h as u32, Some(buf.as_mut_ptr() as *mut _), &mut info, DIB_RGB_COLORS) } else { 0 };
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
            lines
        };
        assert_eq!(lines, h, "the capture of the notice window read {lines} of {h} lines");
        buf
    }

    /// Whether the area `inner` of a capture `width` pixels wide, 32 bits a pixel, holds more than one colour.
    fn painted(pixels: &[u8], width: i32, inner: RECT) -> bool {
        let at = |x: i32, y: i32| {
            let i = ((y * width + x) * 4) as usize;
            &pixels[i..i + 3]
        };
        let first = at(inner.left, inner.top);
        (inner.top..inner.bottom).any(|y| (inner.left..inner.right).any(|x| at(x, y) != first))
    }

    /// Codex 5, with no window: a blank notice inside a frame of another colour is not painted; one text pixel is.
    #[test]
    fn the_painted_check_needs_more_than_the_frame() {
        let (w, h) = (40, 20);
        let mut pixels = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let frame = x == 0 || y == 0 || x == w - 1 || y == h - 1;
                pixels.extend_from_slice(if frame { &[0, 0, 0, 0] } else { &[255, 255, 255, 0] });
            }
        }
        let inner = RECT { left: 3, top: 3, right: w - 3, bottom: h - 3 };
        assert!(!painted(&pixels, w, inner), "a blank client area inside a frame");
        assert!(painted(&pixels, w, RECT { left: 0, top: 0, right: w, bottom: h }), "the old check, over the frame, passed it");
        let i = ((10 * w + 10) * 4) as usize;
        pixels[i..i + 3].copy_from_slice(&[0, 0, 0]);
        assert!(painted(&pixels, w, inner), "one text pixel");
    }

    /// With no window: the points the covering check looks at lie inside the rectangle, and its top edge is among them.
    #[test]
    fn the_covering_check_looks_at_the_top_edge() {
        let r = RECT { left: 100, top: 50, right: 820, bottom: 632 };
        let points = probe_points(r);
        assert_eq!(points.len(), 12);
        assert!(points.iter().all(|p| p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom), "inside: {points:?}");
        assert_eq!(points.iter().filter(|p| p.y == r.top).count(), 3, "three on the top edge: {points:?}");
        assert!(points.iter().any(|p| p.y == r.bottom - 1), "the bottom row: {points:?}");
    }

    /// A 32-bit top-down BMP file of these pixels.
    fn save_bmp(path: &Path, w: i32, h: i32, pixels: &[u8]) {
        let image = pixels.len() as u32;
        let mut out = Vec::with_capacity(54 + pixels.len());
        out.extend_from_slice(b"BM");
        out.extend_from_slice(&(54 + image).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&54u32.to_le_bytes());
        out.extend_from_slice(&40u32.to_le_bytes());
        out.extend_from_slice(&w.to_le_bytes());
        out.extend_from_slice(&(-h).to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&image.to_le_bytes());
        out.extend_from_slice(&[0u8; 16]);
        out.extend_from_slice(pixels);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, out).unwrap();
    }
}
