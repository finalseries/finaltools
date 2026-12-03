//! Desktop tests: the real launcher window driven with injected input. Run with
//! `cargo test --features desktop-tests --test desktop -- --test-threads=1`. Each test uses a temporary data
//! folder, injected source folders, the hotkey Ctrl+Alt+Shift+F9 and an editor probe, and puts the foreground
//! window and the pointer back.

#[path = "desktop/kit.rs"]
mod kit;

use std::time::{Duration, Instant};

use ft_launcher_core::catalog::EntryKey;
use ft_launcher_core::settings::{InputRetention, SummonPosition};
use ft_launcher_core::user::UserData;
use ft_launcher_win::windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_SHIFT, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_RETURN,
};
use ft_launcher_win::windows::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, GWL_EXSTYLE, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW};
use kit::*;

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
        close(h);
    }
}

/// S-01 and S-02.
#[test]
fn s01_s02_summon_takes_the_first_keys_and_toggles_back() {
    let _one = serial();
    let desk = Desk::new();
    let setup = Setup::new("s01");
    let l = setup.start();
    desk.focus_editor();
    l.summon();
    type_text("abc");
    l.wait("S-01 text", |s| s.text == "abc");
    assert_eq!(desk.editor_text(), "", "S-01: the editor got none of the characters");
    hotkey();
    l.wait("S-02 hidden", |s| !s.visible);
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
    l.wait("S-03 cleared, still shown", |s| s.text.is_empty() && s.visible);
    press(VK_ESCAPE);
    l.wait("S-04 hidden", |s| !s.visible);
}

/// S-05: a click in another application hides the window.
#[test]
fn s05_a_click_elsewhere_hides() {
    let _one = serial();
    let desk = Desk::new();
    let setup = Setup::new("s05");
    let l = setup.start();
    l.summon();
    click_client(desk.editor, 200, 100, false);
    l.wait("S-05 hidden", |s| !s.visible);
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
        l.wait("hidden", |s| !s.visible);
        l.summon();
        let s = l.wait(id, |s| s.visible);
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
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_finaltools")).arg("--data-dir").arg(&setup.data).arg("--no-packaged").status().unwrap();
    assert!(status.success());
    l.wait("S-08 shown", |s| s.visible);
    assert!(wait_until(WAIT, || foreground() == l.hwnd), "S-08: the window has the focus");
    let title = ft_launcher_win::instance::window_title(&setup.data);
    assert_eq!(windows_of(ft_launcher_win::instance::CLASS, &title).len(), 1, "S-08: one window");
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
    assert!(l.alive(), "S-09: the launcher keeps running");
    // SAFETY: releasing the hotkey taken above.
    unsafe {
        let _ = UnregisterHotKey(None, 0x3F00);
    }
}

/// S-10: a tool window, so no taskbar button and no Alt+Tab entry.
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
    let s = l.wait("S-11 committed", |s| !s.text.is_empty());
    assert!(s.visible, "S-11: the window stays");
    std::thread::sleep(Duration::from_millis(700));
    assert!(record(&setup).is_none(), "S-11: nothing was opened");
    press(VK_ESCAPE);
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
    let at = mons.place_input();
    let m = &mons.infos[at.pointer_monitor];
    let w = &m.work;
    assert!(rc.left >= w.left && rc.top >= w.top && rc.right <= w.right && rc.bottom <= w.bottom, "D-01 inside the work area: {rc:?} {w:?}");
    let centre = (rc.left + rc.right) - (w.left + w.right);
    assert!(centre.abs() <= 2, "D-01 centred within 1 px");
    assert_eq!(rc.right - rc.left, m.dpi.px(640).min(w.width()), "W x scale");
    assert_eq!((s.rect.2, s.rect.3), (rc.right - rc.left, rc.bottom - rc.top));
}

/// D-06: remember-position mode shows the window where it was last dropped. Before any drag it is centred on
/// the primary monitor's work area (the code owner's answer of 2026-12-03, the WIN-07 fallback).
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
    l.wait("hidden", |s| !s.visible);
    l.summon();
    let again = rect_of(l.hwnd);
    assert_eq!((again.left, again.top), (after.0, after.1), "D-06 the same place");
}

/// O-01 (and K-06 on a real window): Enter hides at once and the app comes to the front.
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
    press(VK_RETURN);
    l.wait("O-01 hidden", |s| !s.visible);
    let hidden = t.elapsed();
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
    let l = setup.start();
    l.summon();
    l.search("资料夹O3");
    press(VK_RETURN);
    l.wait("hidden", |s| !s.visible);
    assert!(wait_until(Duration::from_secs(5), || !windows_of("CabinetWClass", "资料夹O3").is_empty()), "O-03: a file manager window");
    for h in windows_of("CabinetWClass", "资料夹O3") {
        close(h);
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
    assert!(l.alive());
    l.summon();
    l.clear();
    let s = l.state();
    assert!(s.section("Recent").is_empty(), "O-05: nothing new in the recent area: {s:#?}");
    assert!(record(&setup).is_none());
}

/// O-08 through the real item menu: the file manager opens the target's folder.
#[test]
fn o08_open_location_through_the_menu() {
    let _one = serial();
    let _desk = Desk::new();
    let setup = Setup::new("o08");
    let exe = setup.root.0.join("Apps").join("ChromeO8").join("chrome.exe");
    probe_copy(&exe);
    make_lnk(&setup.start_menu.join("Google Chrome.lnk"), &exe, "", None);
    let l = setup.start();
    l.summon();
    l.search("chrome");
    let items = l.choose("打开所在位置");
    assert!(items.contains(&"以管理员身份运行".to_string()), "REQ-71: run as administrator for an executable");
    assert!(wait_until(Duration::from_secs(5), || !windows_of("CabinetWClass", "ChromeO8").is_empty()), "O-08: the folder opens");
    let folder = windows_of("CabinetWClass", "ChromeO8")[0];
    let mut selected = None;
    let found = wait_until(Duration::from_secs(5), || {
        selected = selected_in_folder_window(folder);
        selected.as_ref().is_some_and(|s| !s.is_empty())
    });
    assert!(found, "O-08: a selection in the folder window; got {selected:?}");
    let same = |p: &std::path::Path| p.to_string_lossy().to_lowercase() == exe.to_string_lossy().to_lowercase();
    assert!(selected.as_ref().is_some_and(|s| s.len() == 1 && same(&s[0])), "O-08: the target file selected; got {selected:?}");
    for h in windows_of("CabinetWClass", "ChromeO8") {
        close(h);
    }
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
    l.wait("menu closed", |s| s.menu.is_none() && s.visible);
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
    assert!(r.contains(&format!("cwd\t{}\n", work.display())), "O-10 start directory: {r}");
    assert!(r.contains("args\t--safe\n"), "O-10 arguments: {r}");
    close_targets();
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
    assert!(r.contains(&format!("cwd\t{}\n", tools.display())), "O-11: {r}");
    close_targets();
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
    l.wait("L-05 gone", |s| s.visible && s.rows.is_empty());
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
    l.wait("prompt closed", |s| s.visible && s.menu.is_none());
    assert!(wait_until(WAIT, || foreground() == l.hwnd), "back to the launcher");
    l.clear();
    let s = l.search("bjq");
    assert_eq!(s.names(), vec!["Visual Studio Code"], "L-02");
    assert_eq!(s.rows[0].alias, "编辑器", "L-02: the alias shows");
    l.clear();
    let s = l.search("vsc");
    assert_eq!(s.names(), vec!["Visual Studio Code"], "L-03");
    l.choose("固定");
    l.wait("pinned", |s| s.visible && s.menu.is_none());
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
    l.wait("REQ-58 recent empty", |s| s.visible && s.menu.is_none() && s.section("Recent").is_empty());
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
    let s = l.summon();
    let _ = s;
    l.search("tool");
    let dpi = ft_launcher_win::monitors::enumerate().infos[0].dpi;
    click_client(l.hwnd, dpi.px(200), dpi.px(56 + 22), false);
    l.wait("hidden", |s| !s.visible);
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
    std::fs::write(setup.data.join(ft_launcher_core::persist::SETTINGS_FILE), ft_launcher_core::persist::encode_settings(&setup.settings)).unwrap();
    let state = setup.data.join("test-state.txt");
    let child = std::process::Command::new(env!("CARGO_BIN_EXE_finaltools"))
        .arg("--data-dir")
        .arg(&setup.data)
        .arg("--state-file")
        .arg(&state)
        .arg("--start-menu-user")
        .arg(&setup.start_menu)
        .args(["--start-menu-common", "none", "--desktop-common", "none", "--no-ime"])
        .arg("--desktop-user")
        .arg(&setup.desktop)
        .spawn()
        .unwrap();
    let title = ft_launcher_win::instance::window_title(&setup.data);
    let t = Instant::now();
    assert!(wait_until(WAIT, || find(ft_launcher_win::instance::CLASS, &title).is_some()));
    hotkey();
    assert!(wait_until(WAIT, || std::fs::read_to_string(&state).is_ok_and(|s| s.contains("visible\t1"))), "U-05 summoned");
    println!("U-05: shown {:?} after start", t.elapsed());
    type_text("tool");
    assert!(wait_until(WAIT, || std::fs::read_to_string(&state).is_ok_and(|s| s.contains("text\ttool") && s.contains("\tTool\t"))), "U-05: found");
    com();
    let calc = ft_launcher_win::sources::display_name(&ft_launcher_win::sources::app_parsing_name("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App")).unwrap();
    press(VK_ESCAPE);
    type_text(&calc.to_lowercase());
    assert!(
        wait_until(Duration::from_secs(10), || std::fs::read_to_string(&state).is_ok_and(|s| s.contains(&format!("\t{calc}\t")))),
        "U-05: the packaged app is found once ready"
    );
    let hwnd = find(ft_launcher_win::instance::CLASS, &title).unwrap();
    close(hwnd);
    let mut child = child;
    let _ = child.wait();
}

/// PERF-08: 20 characters typed fast are all taken, and the final view is for the whole input.
#[test]
fn perf08_twenty_fast_characters() {
    let _one = serial();
    let _desk = Desk::new();
    let setup = Setup::new("perf08");
    let exe = setup.root.0.join("Apps").join("Tool").join("tool.exe");
    probe_copy(&exe);
    make_lnk(&setup.start_menu.join("abcdefghij klmnopqrst.lnk"), &exe, "", None);
    let l = setup.start();
    l.summon();
    let q = "abcdefghij klmnopqrs";
    assert_eq!(q.chars().count(), 20);
    type_text(q);
    let s = l.wait("PERF-08", |s| s.text == q);
    assert_eq!(s.names(), vec!["abcdefghij klmnopqrst"]);
    assert_eq!(text_of(l.edit()), q);
}
