//! PR B: the update through the real launcher, against a server of the test's own on 127.0.0.1 that stands in for
//! GitHub (`update-test.txt` in the data folder points the test build at it; a normal build never reads that file).
//! The manifests are signed with a key pair made in the test, never the owner's. Nothing here reaches the internet,
//! starts an installer (a test build records what it would start in `desk-handed.txt`) or opens a browser (the
//! address is recorded in the state). Each test runs its own data folder and holds the driven desktop (`Desk`).
//! Unlike the rest of the suite, these tests work the GPUI input window by hand: `open_page` summons it by its
//! hotkey, types the pinyin of 设置 and presses Enter, then drives the management centre through `WM_TEST_FORM` and
//! `WM_TEST_SETTINGS` and reads its state lines.

use std::collections::BTreeMap;
use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use ft_launcher_win::app::update_core::manifest::{self, Manifest};
use ft_launcher_win::app::update_core::record::{self, Record, Switches};
use ft_launcher_win::app::update_core::{base64, hex, installer, text};
use ft_launcher_win::app::update_win::crypto::{self, KeyPair};
use ft_launcher_win::app::{UPDATE_TEST_FILE, WM_TEST_FORM, WM_TEST_SETTINGS};
use ft_launcher_win::centre::general::{ID_AUTO_CHECK, ID_AUTO_INSTALL};
use ft_launcher_win::centre::more::ids;
use ft_launcher_win::windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use ft_launcher_win::windows::Win32::UI::Input::KeyboardAndMouse::VK_RETURN;
use ft_launcher_win::windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::kit::*;

const QUERY: usize = 5;
const CLOSE: usize = 3;
const CLICK: usize = 0;
const CLASS: &str = ft_launcher_win::centre::CLASS;
/// The version the test server offers: above any version this program will carry for a while.
const NEW: &str = "9.9.9";
const MANIFEST_PATH: &str = "/releases/latest/download/FinalTools-update.json";
const INSTALLER_PATH: &str = "/releases/download/v9.9.9/FinalTools-9.9.9-Setup.exe";

// ------------------------------------------------------------------------------------------------ the server

/// One canned answer: a status and a body.
#[derive(Clone)]
pub struct Answer {
    status: u32,
    body: Vec<u8>,
}

impl Answer {
    pub fn ok(body: impl Into<Vec<u8>>) -> Answer {
        Answer { status: 200, body: body.into() }
    }
    fn missing() -> Answer {
        Answer { status: 404, body: b"not found".to_vec() }
    }
}

/// A server on a loopback port whose answers the test swaps between steps, keeping every request's head.
pub struct Server {
    port: u16,
    routes: Arc<Mutex<Vec<(String, Answer)>>>,
    requests: Arc<Mutex<Vec<String>>>,
}

impl Server {
    pub fn start(routes: Vec<(&str, Answer)>) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
        let port = listener.local_addr().unwrap().port();
        let routes = Arc::new(Mutex::new(routes.into_iter().map(|(p, a)| (p.to_string(), a)).collect::<Vec<_>>()));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let (r, q) = (routes.clone(), requests.clone());
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let (r, q) = (r.clone(), q.clone());
                thread::spawn(move || serve(&mut stream, &r, &q));
            }
        });
        Server { port, routes, requests }
    }

    /// The releases address the launcher is pointed at.
    pub fn releases(&self) -> String {
        format!("http://127.0.0.1:{}/releases", self.port)
    }

    pub fn set(&self, routes: Vec<(&str, Answer)>) {
        *self.routes.lock().unwrap() = routes.into_iter().map(|(p, a)| (p.to_string(), a)).collect();
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }

    /// The paths asked for, in order.
    pub fn paths(&self) -> Vec<String> {
        self.requests().iter().map(|h| h.split_whitespace().nth(1).unwrap_or("").to_string()).collect()
    }
}

fn serve(stream: &mut TcpStream, routes: &Mutex<Vec<(String, Answer)>>, seen: &Mutex<Vec<String>>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut head = Vec::new();
    let mut buf = [0u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let Ok(n) = stream.read(&mut buf) else { return };
        if n == 0 {
            return;
        }
        head.extend_from_slice(&buf[..n]);
    }
    let head = String::from_utf8_lossy(&head).to_string();
    seen.lock().unwrap().push(head.clone());
    let path = head.split_whitespace().nth(1).unwrap_or("/").to_string();
    let answer = routes.lock().unwrap().iter().find(|(p, _)| *p == path).map(|(_, a)| a.clone()).unwrap_or_else(Answer::missing);
    let out = format!("HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", answer.status, answer.body.len());
    let _ = stream.write_all(out.as_bytes());
    let _ = stream.write_all(&answer.body);
    let _ = stream.flush();
}

/// A manifest for [`NEW`] over `installer`'s bytes, signed by `pair`.
fn signed(pair: &KeyPair, installer: &[u8]) -> String {
    let file = format!("FinalTools-{NEW}-Setup.exe");
    let sha = hex::encode(&crypto::sha256(installer).unwrap());
    let line = manifest::signing_line(NEW, &file, installer.len() as u64, &sha);
    let sig = pair.sign(&crypto::sha256(&line).unwrap()).unwrap();
    manifest::encode(&Manifest { v: 1, version: NEW.into(), file, size: installer.len() as u64, sha256: sha, sig: base64::encode(&sig) })
}

fn installer_bytes() -> Vec<u8> {
    (0..120_000u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect()
}

/// The test file that points the launcher at `server` with `pair`'s public key, plus `extra` lines (`fast`,
/// `installed`).
fn point_at(setup: &Setup, server: &Server, pair: &KeyPair, extra: &[&str]) {
    let mut text = format!("url\t{}\nkey\t{}\n", server.releases(), hex::encode(&pair.public().unwrap()));
    for e in extra {
        text.push_str(e);
        text.push('\n');
    }
    std::fs::write(setup.data.join(UPDATE_TEST_FILE), text).unwrap();
}

fn write_record(setup: &Setup, switches: Switches) {
    write_full_record(setup, Record { switches, ..Record::default() });
}

fn write_full_record(setup: &Setup, record: Record) {
    std::fs::write(setup.data.join(record::FILE), record::encode(&record)).unwrap();
}

/// The installer `bytes` in the updates folder under its release name, as a download leaves it.
fn place_installer(setup: &Setup, bytes: &[u8]) -> std::path::PathBuf {
    let folder = setup.data.join(installer::FOLDER);
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join(format!("FinalTools-{NEW}-Setup.exe"));
    std::fs::write(&file, bytes).unwrap();
    file
}

fn read_record(setup: &Setup) -> Option<Record> {
    record::decode(&std::fs::read_to_string(setup.data.join(record::FILE)).ok()?).ok()
}

// ------------------------------------------------------------------------------------------------ the launcher

/// The `update` line of the state file: 自动检查更新, 退出时自动安装更新, the phase, the three buttons and the status
/// line.
#[derive(Clone, Debug, PartialEq, Eq)]
struct UpdateLine {
    auto_check: bool,
    install_on_exit: bool,
    phase: String,
    check: bool,
    install: bool,
    page: bool,
    line: String,
}

fn update_line(setup: &Setup) -> Option<UpdateLine> {
    let text = std::fs::read_to_string(setup.state_file()).ok()?;
    if !text.lines().any(|l| l.starts_with("catalog\t")) {
        return None;
    }
    let f: Vec<&str> = text.lines().find(|l| l.starts_with("update\t"))?.split('\t').collect();
    (f.len() >= 8).then(|| UpdateLine {
        auto_check: f[1] == "on",
        install_on_exit: f[2] == "on",
        phase: f[3].to_string(),
        check: f[4] == "1",
        install: f[5] == "1",
        page: f[6] == "1",
        line: unescape(&f[7..].join("\t")),
    })
}

/// Waits until the update line passes `pred`, asking the launcher for its state through the settings query when a
/// settings window is up, so a line changed by a thread's result is seen without input.
fn wait_update(l: &Launcher, setup: &Setup, what: &str, pred: impl Fn(&UpdateLine) -> bool) -> UpdateLine {
    wait_update_for(l, setup, WAIT, what, pred)
}

fn wait_update_for(l: &Launcher, setup: &Setup, within: Duration, what: &str, pred: impl Fn(&UpdateLine) -> bool) -> UpdateLine {
    let mut last = None;
    let ok = wait_until(within, || {
        if windows_of_process(CLASS, l.pid()).into_iter().any(is_shown) {
            l.command(WM_TEST_SETTINGS, QUERY);
        }
        last = update_line(setup);
        last.as_ref().is_some_and(&pred)
    });
    assert!(ok, "{what}: not reached; last update line {last:?}\n{}", desk_report());
    last.unwrap()
}

/// The state file's and `desk-handed.txt`'s escapes undone.
fn unescape(v: &str) -> String {
    let mut out = String::new();
    let mut chars = v.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some(o) => out.push(o),
            None => out.push('\\'),
        }
    }
    out
}

/// The settings lines of one complete state file, as PR 9's tests read them.
fn lines_of(setup: &Setup) -> Option<BTreeMap<String, String>> {
    let text = std::fs::read_to_string(setup.state_file()).ok()?;
    if !text.lines().any(|l| l.starts_with("catalog\t")) {
        return None;
    }
    Some(text.lines().filter_map(|l| l.strip_prefix("settings_")).filter_map(|l| l.split_once('\t')).map(|(k, v)| (k.to_string(), unescape(v))).collect())
}

pub fn query(l: &Launcher, setup: &Setup, what: &str, pred: impl Fn(&BTreeMap<String, String>) -> bool) -> BTreeMap<String, String> {
    let mut last = None;
    let ok = wait_until(WAIT, || {
        assert_eq!(l.command(WM_TEST_SETTINGS, QUERY), 1, "the launcher answered the query");
        last = lines_of(setup);
        last.as_ref().is_some_and(&pred)
    });
    assert!(ok, "{what}: not reached; last settings lines {last:?}\n{}", desk_report());
    last.unwrap()
}

fn line<'a>(m: &'a BTreeMap<String, String>, key: &str) -> &'a str {
    m.get(key).map_or("", String::as_str)
}

/// Whether a line of the page shown says `text` (`settings_text_<n>` in the state).
pub fn says(m: &BTreeMap<String, String>, text: impl AsRef<str>) -> bool {
    m.iter().any(|(k, v)| k.starts_with("text_") && v == text.as_ref())
}

fn picked(s: &State) -> Option<&str> {
    match s.pick.as_ref()? {
        (list, i) if list == "row" => s.rows.get(*i).map(|r| r.name.as_str()),
        (list, i) if list == "action" => s.actions.get(*i).map(|a| a.name.as_str()),
        _ => None,
    }
}

/// Runs 设置 from a summon, then shows the page titled `title`.
pub fn open_page(l: &Launcher, setup: &Setup, title: &str) -> HWND {
    l.summon();
    l.search("shezhi");
    l.wait("设置 selected", |s| picked(s) == Some("FinalTools 设置"));
    assert!(wait_until(WAIT, || l.input_window().is_some_and(|h| foreground() == h)), "the input window in front before Enter\n{}", desk_report());
    press(VK_RETURN);
    let mut hwnd = HWND::default();
    assert!(
        wait_until(WAIT, || {
            hwnd = windows_of_process(CLASS, l.pid()).into_iter().find(|h| is_shown(*h)).unwrap_or_default();
            !hwnd.is_invalid() && foreground() == hwnd && !l.shown()
        }),
        "the settings window in front\n{}",
        desk_report()
    );
    show_page(l, setup, title);
    hwnd
}

pub fn show_page(l: &Launcher, setup: &Setup, title: &str) -> BTreeMap<String, String> {
    let m = query(l, setup, "the page list", |m| m.contains_key("pages"));
    let row = line(&m, "pages").split(',').position(|t| t == title).unwrap_or_else(|| panic!("{title} is not listed: {}", line(&m, "pages")));
    assert_eq!(l.command(WM_TEST_SETTINGS, 6 | (row << 16)), 1);
    query(l, setup, title, |m| line(m, "page") == title)
}

/// Posts a click on control `id` (a form button of 关于, or an update switch of 常规).
pub fn click(l: &Launcher, id: u32) {
    assert_eq!(pid_of(l.hwnd), l.pid(), "this test's launcher");
    let wp = id as usize | (CLICK << 16);
    // SAFETY: posting a message with no pointers to this test's own launcher window.
    unsafe { PostMessageW(Some(l.hwnd), WM_TEST_FORM, WPARAM(wp), LPARAM(0)) }.expect("the post");
}

pub fn close_settings(l: &Launcher) {
    assert_eq!(l.command(WM_TEST_SETTINGS, CLOSE), 1);
    assert!(wait_until(WAIT, || windows_of_process(CLASS, l.pid()).into_iter().all(|h| !is_shown(h))), "the settings window closed");
}

fn handed(setup: &Setup) -> String {
    std::fs::read_to_string(setup.data.join("desk-handed.txt")).unwrap_or_default()
}

/// The request heads that asked for the manifest.
fn manifest_requests(s: &Server) -> Vec<String> {
    s.requests().into_iter().filter(|h| h.starts_with(&format!("GET {MANIFEST_PATH} "))).collect()
}

// ------------------------------------------------------------------------------------------------ the tests

/// The two pages show the update (decision 10): the switches on 常规 with their file, and on 关于 the note that
/// replaced 本程序不联网, the program's version (the binary's, not the library's), the status and the buttons. The
/// check at start (decision 20) is one request, naming the program and nothing else; the switches make none;
/// 检查更新 is one more; 打开下载页面 hands the release's page to the browser seam. Not an installed copy: told, offered
/// the page, no 重新启动以更新, nothing downloaded.
#[test]
fn u01_the_pages_show_the_update_and_a_manual_check_asks_once() {
    let _one = serial();
    let _desk = Desk::new();
    let pair = KeyPair::generate().unwrap();
    let bytes = installer_bytes();
    let server = Server::start(vec![(MANIFEST_PATH, Answer::ok(signed(&pair, &bytes))), (INSTALLER_PATH, Answer::ok(bytes))]);
    let version = manifest::decode(&signed(&pair, &installer_bytes())).unwrap().version;
    let setup = Setup::new("update-u01");
    point_at(&setup, &server, &pair, &[]);
    let l = setup.start_test_build();

    // The check at start: one request, the release found, this copy told it is not installed.
    let expected = format!("{}{}", text::found(&version), text::NOT_INSTALLED);
    let u = wait_update(&l, &setup, "the check at start", |u| u.phase == "found");
    assert_eq!(u.line, expected);
    assert_eq!(manifest_requests(&server).len(), 1, "one request at start: {:?}", server.paths());

    // 常规: the defaults (decisions 5 and 20), each switch a click, each click in the file, no request from any.
    open_page(&l, &setup, "常规");
    let u = wait_update(&l, &setup, "the defaults", |u| u.phase == "found");
    assert!(u.auto_check && u.install_on_exit, "{u:?}");
    click(&l, ID_AUTO_INSTALL);
    wait_update(&l, &setup, "退出时自动安装更新 off", |u| u.auto_check && !u.install_on_exit);
    assert!(wait_until(WAIT, || read_record(&setup).is_some_and(|r| r.switches == Switches { auto_check: true, install_on_exit: false })), "update.json follows the click");
    click(&l, ID_AUTO_CHECK);
    wait_update(&l, &setup, "自动检查 off", |u| !u.auto_check && !u.install_on_exit);
    assert!(wait_until(WAIT, || read_record(&setup).is_some_and(|r| r.switches == Switches { auto_check: false, install_on_exit: false })), "update.json follows the second click");
    click(&l, ID_AUTO_INSTALL);
    click(&l, ID_AUTO_CHECK);
    wait_update(&l, &setup, "both back", |u| u.auto_check && u.install_on_exit);
    assert_eq!(server.paths(), vec![MANIFEST_PATH.to_string()], "no request from the switches");

    // 关于: the note, the version, the status; then one more check.
    show_page(&l, &setup, "关于");
    let m = query(&l, &setup, "关于 shown", |m| says(m, &expected));
    assert!(says(&m, text::ABOUT_NOTE), "the note: {m:?}");
    assert!(says(&m, format!("版本 {}", env!("CARGO_PKG_VERSION"))), "the version: {m:?}");
    let u = update_line(&setup).unwrap();
    assert!(u.check && !u.install && u.page, "{u:?}");
    click(&l, ids::CHECK_UPDATE);
    assert!(wait_until(WAIT, || manifest_requests(&server).len() == 2), "the second request: {:?}", server.paths());
    query(&l, &setup, "the new version found again", |m| says(m, &expected));
    let u = update_line(&setup).unwrap();
    assert!(u.check && !u.install && u.page, "{u:?}");
    let heads = manifest_requests(&server);
    for head in &heads {
        let headers: Vec<(String, String)> = head.lines().skip(1).filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_lowercase(), v.trim().to_string())).collect();
        assert!(headers.contains(&("user-agent".to_string(), format!("FinalTools/{}", env!("CARGO_PKG_VERSION")))), "{head}");
        for (k, _) in &headers {
            assert!(matches!(k.as_str(), "user-agent" | "host" | "connection" | "accept" | "accept-encoding" | "cache-control" | "pragma"), "an unexpected header {k} in {head}");
        }
    }
    assert!(wait_until(WAIT, || read_record(&setup).is_some_and(|r| r.last_check.is_some() && matches!(r.last_result, Some(record::LastResult::Found { ref version }) if version == NEW))), "the result is recorded");
    // The page: the release's own.
    click(&l, ids::OPEN_RELEASE);
    let page = format!("{}/tag/v{NEW}", server.releases());
    l.wait("the download page handed to the browser seam", |s| s.opened.contains(&page));
    query(&l, &setup, "the page said opened", |m| says(m, text::OPENED));
    close_settings(&l);
    assert_eq!(manifest_requests(&server).len(), 2, "two requests in all: {:?}", server.paths());
    assert!(!setup.data.join(installer::FOLDER).exists(), "nothing downloaded: not an installed copy");
    l.quit();
    assert!(!handed(&setup).contains("install"), "nothing started at exit: not an installed copy\n{}", handed(&setup));
}

/// A check on its own (decisions 5 and 20): at start, once, and a copy that is not installed is told once in a
/// notice that points at 关于, and not again after a restart. With 自动检查更新 off there is no request at all
/// (decision 1: off means offline).
#[test]
fn u02_a_check_on_its_own_tells_once_and_off_means_no_request() {
    let _one = serial();
    let _desk = Desk::new();
    let pair = KeyPair::generate().unwrap();
    let bytes = installer_bytes();
    let server = Server::start(vec![(MANIFEST_PATH, Answer::ok(signed(&pair, &bytes))), (INSTALLER_PATH, Answer::ok(bytes))]);
    let version = manifest::decode(&signed(&pair, &installer_bytes())).unwrap().version;

    // On (the default), with the clock in seconds: one request, one notice.
    let setup = Setup::new("update-u02-on");
    point_at(&setup, &server, &pair, &["fast"]);
    let l = setup.start_test_build();
    l.wait_notice("told once", &text::notice(&version));
    assert!(wait_until(WAIT, || manifest_requests(&server).len() == 1), "{:?}", server.paths());
    // Three more seconds (six ticks): no second request, no download (not an installed copy).
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(server.paths(), vec![MANIFEST_PATH.to_string()], "one request in all");
    let u = wait_update(&l, &setup, "found, waiting for the person", |u| u.phase == "found");
    assert_eq!(u.line, format!("{}{}", text::found(&version), text::NOT_INSTALLED));
    assert!(wait_until(WAIT, || read_record(&setup).is_some_and(|r| r.last_check.is_some() && r.notified.as_deref() == Some(NEW))), "update.json written, the notice remembered");
    l.quit();

    // Off: nothing leaves the program.
    let setup = Setup::new("update-u02-off");
    point_at(&setup, &server, &pair, &["fast"]);
    write_record(&setup, Switches { auto_check: false, install_on_exit: true });
    let l = setup.start_test_build();
    std::thread::sleep(Duration::from_secs(5));
    assert_eq!(manifest_requests(&server).len(), 1, "no request from the launcher with the switch off: {:?}", server.paths());
    let u = wait_update(&l, &setup, "idle", |u| u.phase == "idle");
    assert!(!u.auto_check && u.line == text::NEVER, "{u:?}");
    assert!(l.state().notice.as_deref().is_none_or(|n| !n.contains("有新版本")), "no notice");
    l.quit();
}

/// An installed copy (decision 20): the installer is downloaded and verified in the background, the person told
/// once, and nothing is started while FinalTools runs (rule 5); 重新启动以更新 starts it at once, a test build
/// recording the start with the silent command line of decision 15 instead. An installer that does not close the
/// program within its time counts as failed, and the file waits; 退出 then starts it with `/NOSTART=1`
/// (退出时自动安装更新 on by default).
#[test]
fn u03_an_installed_copy_downloads_in_the_background_and_installs_on_the_button_or_at_exit() {
    let _one = serial();
    let _desk = Desk::new();
    let pair = KeyPair::generate().unwrap();
    let bytes = installer_bytes();
    let server = Server::start(vec![(MANIFEST_PATH, Answer::ok(signed(&pair, &bytes))), (INSTALLER_PATH, Answer::ok(bytes.clone()))]);
    let version = manifest::decode(&signed(&pair, &bytes)).unwrap().version;
    let setup = Setup::new("update-u03");
    point_at(&setup, &server, &pair, &["fast", "installed"]);
    let l = setup.start_test_build();
    let u = wait_update_for(&l, &setup, Duration::from_secs(10), "downloaded and verified", |u| u.phase == "ready");
    assert_eq!(u.line, text::ready(&version, true));
    assert!(u.check && u.install && u.page, "{u:?}");
    l.wait_notice("told once that it is downloaded", &text::notice_ready(&version));
    let file = setup.data.join(installer::FOLDER).join(format!("FinalTools-{NEW}-Setup.exe"));
    assert_eq!(std::fs::read(&file).ok().as_deref(), Some(bytes.as_slice()), "the installer on disk is what the server sent");
    assert_eq!(server.paths(), vec![MANIFEST_PATH.to_string(), INSTALLER_PATH.to_string()]);
    assert!(wait_until(WAIT, || read_record(&setup).is_some_and(|r| r.pending.as_ref().is_some_and(|m| m.version == NEW) && r.pending_starts == 0)), "the waiting installer is in update.json");
    std::thread::sleep(Duration::from_secs(2));
    assert!(!handed(&setup).contains("install"), "nothing started while FinalTools runs:\n{}", handed(&setup));

    // The button: started at once, with the silent command line.
    open_page(&l, &setup, "关于");
    query(&l, &setup, "关于 shows the waiting update", |m| says(m, text::ready(&version, true)));
    click(&l, ids::INSTALL_UPDATE);
    assert!(wait_until(WAIT, || handed(&setup).contains("install\t")), "the installer start recorded:\n{}", handed(&setup));
    let log_file = setup.data.join(installer::FOLDER).join(installer::LOG);
    let want = format!("install\t{}\t{}\n", file.display(), installer::args(&log_file).join("\t")).replace('\\', "\\\\");
    assert!(handed(&setup).contains(&want), "the silent command line:\n{}\nwanted {want}", handed(&setup));
    query(&l, &setup, "installing", |m| says(m, text::installing(&version)));
    assert_eq!(handed(&setup).matches("install\t").count(), 1, "started once");
    // The test build does not close: after the install wait the policy says so, and the file still waits.
    let u = wait_update_for(&l, &setup, Duration::from_secs(12), "the install given up", |u| u.phase == "ready");
    assert_eq!(u.line, text::INSTALL_FAILED);
    assert!(u.check && u.install, "{u:?}");
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(handed(&setup).matches("install\t").count(), 1, "not started again on its own");
    assert!(file.is_file(), "the file waits");
    close_settings(&l);

    // 退出: the installer started as FinalTools exits, told not to start it again.
    l.quit();
    let want = format!("install-at-exit\t{}\t{}\n", file.display(), installer::args_at_exit(&log_file).join("\t")).replace('\\', "\\\\");
    assert!(handed(&setup).contains(&want), "the start at exit:\n{}\nwanted {want}", handed(&setup));
    assert!(want.contains(installer::NO_START));
}

/// What is refused and how it is said: a manifest signed with another key is not downloaded and the page is offered;
/// a download whose hash is not the manifest's is deleted and said; no release at all is 已是最新版本. Each a manual
/// check (自动检查更新 off, so rule 1 keeps the download for the button), so no notice.
#[test]
fn u04_a_bad_signature_a_wrong_hash_and_no_release_each_say_so() {
    let _one = serial();
    let _desk = Desk::new();
    let pair = KeyPair::generate().unwrap();
    let other = KeyPair::generate().unwrap();
    let bytes = installer_bytes();
    let mut wrong = bytes.clone();
    wrong[7] ^= 0x55;
    let server = Server::start(vec![(MANIFEST_PATH, Answer::ok(signed(&other, &bytes)))]);
    let version = manifest::decode(&signed(&pair, &bytes)).unwrap().version;
    let setup = Setup::new("update-u04");
    point_at(&setup, &server, &pair, &["installed"]);
    write_record(&setup, Switches { auto_check: false, install_on_exit: true });
    let l = setup.start_test_build();
    open_page(&l, &setup, "关于");
    assert!(server.requests().is_empty(), "no request at start with the switch off: {:?}", server.paths());

    // 1. Another key's signature.
    click(&l, ids::CHECK_UPDATE);
    query(&l, &setup, "unverifiable", |m| says(m, text::UNVERIFIABLE));
    let u = update_line(&setup).unwrap();
    assert!(u.check && !u.install && u.page, "{u:?}");
    assert!(wait_until(WAIT, || read_record(&setup).is_some_and(|r| r.failed_version.as_deref() == Some(NEW) && r.last_result == Some(record::LastResult::Unverifiable))), "recorded as unverifiable");

    // 2. A good manifest, an installer whose bytes are not the manifest's: the button downloads, checks, deletes,
    // says.
    server.set(vec![(MANIFEST_PATH, Answer::ok(signed(&pair, &bytes))), (INSTALLER_PATH, Answer::ok(wrong))]);
    click(&l, ids::CHECK_UPDATE);
    let found = format!("{}{}", text::found(&version), text::CLICK_TO_INSTALL);
    query(&l, &setup, "found again", |m| says(m, &found));
    let u = update_line(&setup).unwrap();
    assert!(u.check && u.install && u.page, "{u:?}");
    assert!(wait_until(WAIT, || read_record(&setup).is_some_and(|r| r.failed_version.is_none())), "the check forgave the version");
    click(&l, ids::INSTALL_UPDATE);
    query(&l, &setup, "the hash failure", |m| says(m, text::HASH_FAILED));
    let folder = setup.data.join(installer::FOLDER);
    assert!(wait_until(WAIT, || std::fs::read_dir(&folder).map(|d| d.count() == 0).unwrap_or(true)), "nothing kept in the updates folder");
    assert!(!handed(&setup).contains("install"), "nothing started");
    assert!(wait_until(WAIT, || read_record(&setup).is_some_and(|r| r.failed_version.as_deref() == Some(NEW) && r.pending.is_none())), "the version is held back, nothing waits");

    // 3. No release: up to date.
    server.set(vec![]);
    click(&l, ids::CHECK_UPDATE);
    query(&l, &setup, "up to date", |m| says(m, text::up_to_date(0)));
    let u = update_line(&setup).unwrap();
    assert!(u.check && !u.install && !u.page, "{u:?}");
    assert!(l.state().notice.as_deref().is_none_or(|n| !n.contains("有新版本")), "no notice from manual checks");
    assert_eq!(server.paths(), vec![MANIFEST_PATH, MANIFEST_PATH, INSTALLER_PATH, MANIFEST_PATH]);
    close_settings(&l);
    l.quit();
    assert!(!handed(&setup).contains("install"), "nothing started at exit either");
}

/// A test build without `update-test.txt` (the policy's rule 2): a development build to the update, it reaches no
/// network at all, says so on 关于 with no 检查更新 and no 重新启动以更新, and still offers the real download page.
#[test]
fn u05_without_its_server_file_a_test_build_reaches_nothing_and_offers_the_page() {
    let _one = serial();
    let _desk = Desk::new();
    let setup = Setup::new("update-u05");
    assert!(!setup.data.join(UPDATE_TEST_FILE).exists());
    let l = setup.start_test_build();
    let u = wait_update(&l, &setup, "a development build", |u| u.phase == "idle");
    assert_eq!(u.line, text::DEV_BUILD);
    assert!(!u.check && !u.install && u.page, "{u:?}");
    open_page(&l, &setup, "关于");
    query(&l, &setup, "关于 says so", |m| says(m, text::DEV_BUILD));
    click(&l, ids::OPEN_RELEASE);
    let page = manifest::release_page(manifest::RELEASES, None);
    l.wait("the real latest-release page handed to the browser seam", |s| s.opened.contains(&page));
    // A moment later: the state has not moved, nothing is downloaded, no notice.
    std::thread::sleep(Duration::from_secs(3));
    let u = update_line(&setup).unwrap();
    assert_eq!(u.phase, "idle");
    assert!(!setup.data.join(installer::FOLDER).exists());
    assert!(l.state().notice.as_deref().is_none_or(|n| !n.contains("有新版本")), "no notice");
    close_settings(&l);
    l.quit();
}

/// A downloaded installer that waited through a session's end (decision 20): the next start installs it before
/// anything else and ends, at most twice (rule 4); the third start runs as usual with the file waiting again. With
/// 退出时自动安装更新 off, 退出 starts nothing.
#[test]
fn u06_a_waiting_installer_is_installed_at_the_next_start_at_most_twice_and_not_at_an_exit_switched_off() {
    let _one = serial();
    let _desk = Desk::new();
    let pair = KeyPair::generate().unwrap();
    let bytes = installer_bytes();
    let server = Server::start(vec![(MANIFEST_PATH, Answer::ok(signed(&pair, &bytes))), (INSTALLER_PATH, Answer::ok(bytes.clone()))]);
    let release = manifest::decode(&signed(&pair, &bytes)).unwrap();
    let setup = Setup::new("update-u06");
    point_at(&setup, &server, &pair, &["installed"]);
    setup.write_settings();
    let file = place_installer(&setup, &bytes);
    write_full_record(&setup, Record { pending: Some(release.to_manifest()), ..Record::default() });
    let log_file = setup.data.join(installer::FOLDER).join(installer::LOG);
    let want = format!("install-at-start\t{}\t{}\n", file.display(), installer::args(&log_file).join("\t")).replace('\\', "\\\\");

    // Two starts: each installs and ends, no window, no request.
    for n in 1..=2u32 {
        let mut child = ChildGuard::spawn(&mut setup.command());
        assert_eq!(child.wait_for(Duration::from_secs(20)), Some(0), "start {n} ends on its own");
        assert_eq!(handed(&setup).matches(&want).count(), n as usize, "start {n}:\n{}\nwanted {want}", handed(&setup));
        let r = read_record(&setup).expect("update.json");
        assert_eq!(r.pending_starts, n);
        assert!(r.pending.as_ref().is_some_and(|m| m.version == NEW), "the file still waits");
        assert!(server.requests().is_empty(), "no request from an install at start: {:?}", server.paths());
    }

    // The third start runs: the file is checked and waits again; the check at start finds the same release.
    let l = setup.start_test_build();
    let u = wait_update(&l, &setup, "the file waits again", |u| u.phase == "ready");
    assert_eq!(u.line, text::ready(&release.version, true));
    assert!(wait_until(WAIT, || manifest_requests(&server).len() == 1), "the check at start: {:?}", server.paths());
    let u = wait_update(&l, &setup, "still ready after the check", |u| u.phase == "ready");
    assert_eq!(u.line, text::ready(&release.version, true));
    assert_eq!(handed(&setup).matches("install-at-start").count(), 2, "not installed at this start");
    assert!(file.is_file());

    // 退出时自动安装更新 off: 退出 starts nothing; the file and the record stay for the button or the next start.
    open_page(&l, &setup, "常规");
    click(&l, ID_AUTO_INSTALL);
    let u = wait_update(&l, &setup, "退出时自动安装更新 off", |u| !u.install_on_exit);
    assert_eq!(u.line, text::ready(&release.version, false));
    close_settings(&l);
    l.quit();
    assert!(!handed(&setup).contains("install-at-exit"), "nothing started at exit:\n{}", handed(&setup));
    assert!(!handed(&setup).contains("install\t"), "nothing started at all:\n{}", handed(&setup));
    assert!(file.is_file(), "the file waits");
    let r = read_record(&setup).expect("update.json");
    assert!(r.pending.as_ref().is_some_and(|m| m.version == NEW) && r.pending_starts == 2, "{r:?}");
}
