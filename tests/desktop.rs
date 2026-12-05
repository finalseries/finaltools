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
